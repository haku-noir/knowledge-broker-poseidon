//! 変化を続けて読む側の試験（KBP-39）。操作の列の間に、少しずつ読み、変化の表と文章の持ち主から別に決めた並びと比べる。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::change::EventKind;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::visibility::Reader;

use super::scopes::rows;
use crate::{ChangeError, Position, Store, Tolds};

/// 返す種類
pub const KINDS: [EventKind; 3] = [EventKind::Visibility, EventKind::Redacted, EventKind::State];

/// 変化の1件：番号、種類、対象、操作
type Line = (u64, String, String, String);

/// 変化の表と、今の持ち主から決めた、`from` の後の、人に返す並び。文章だけの変化は、持ち主ごとに、最後の文章の所に置く
fn expected(store: &Store, from: Position) -> Vec<Line> {
    let sql = format!(
        "WITH held(text, obj) AS (
           SELECT excerpt, 'knowledge/' || knowledge FROM evidence
           UNION SELECT note, 'knowledge/' || knowledge FROM evidence
           UNION SELECT reason, 'knowledge/' || knowledge FROM evidence
           UNION SELECT reason, 'knowledge/' || knowledge FROM review_marks
           UNION SELECT cleared_reason, 'knowledge/' || knowledge FROM review_marks
           UNION SELECT excerpt, 'proposal/' || id FROM proposal_evidence
           UNION SELECT note, 'proposal/' || id FROM proposal_evidence
           UNION SELECT reason, 'proposal/' || id FROM proposal_evidence
           UNION SELECT reason, 'proposal/' || proposal FROM decisions
           UNION SELECT r.reason, 'proposal/' || proposal FROM decision_reviews AS r
                 JOIN decisions AS d ON d.id = r.decision
           UNION SELECT reason, 'entry/' || entry FROM entry_results)
         SELECT seq || ' ' || kind || ' ' || e.obj || ' ' || op_id || ' ' || ifnull(held.obj, '')
         FROM events AS e LEFT JOIN held ON e.obj = 'kbp:text/' || text
         WHERE seq > {} AND kind IN ('visibility', 'redacted', 'state') ORDER BY seq",
        from.seq
    );
    let (mut all, mut texts, mut whole) = (Vec::new(), BTreeMap::new(), BTreeSet::new());
    for own in rows(store, &sql) {
        let own: Vec<&str> = own.split(' ').collect();
        let [seq, kind, obj, op, held] = own.try_into().unwrap();
        let seq = seq.parse().unwrap();
        let to = |obj: &str| (seq, kind.to_owned(), obj.to_owned(), op.to_owned());
        match Obj::parse(obj).unwrap().kind() {
            Kind::Text if held.is_empty() => {}
            Kind::Text => {
                let key = (op.to_owned(), kind.to_owned(), held.to_owned());
                texts.insert(key, seq);
            }
            Kind::Knowledge | Kind::Proposal | Kind::Source | Kind::Entry => {
                let end = obj.find('@').unwrap_or(obj.len());
                whole.insert((op.to_owned(), kind.to_owned(), obj[4..end].to_owned()));
                all.push(to(obj));
            }
            _ => {}
        }
    }
    let texts = texts.into_iter().filter(|own| !whole.contains(&own.0));
    all.extend(texts.map(|((op, kind, held), seq)| (seq, kind, format!("kbp:{held}"), op)));
    all.sort();
    all
}

/// 続けて読む、一つの相手
struct One {
    reader: Reader,
    /// 読んだ所
    at: Position,
    read: Vec<(String, String, String)>,
    withheld: usize,
}

/// 変化を、少しずつ読む相手のすべて
pub struct Followers {
    /// 読み始めた所
    from: Position,
    all: Vec<One>,
    /// 前に見たときまでの、返るはずの並びと、その終わり。持ち主は後から増えるので、変わったすぐ後に決めておく
    wanted: Vec<Line>,
    upto: Position,
    /// 返るはずだった件数、そのうちの文章だけの変化、控えから戻って断られた回数
    pub counts: [usize; 3],
}

impl Followers {
    pub fn new(store: &Store) -> Self {
        let from = store.position().unwrap();
        let mut own = Self {
            from,
            all: Vec::new(),
            wanted: Vec::new(),
            upto: from,
            counts: [0; 3],
        };
        own.start(from);
        own
    }

    fn start(&mut self, from: Position) {
        let codex = Reader::Provider(kbp_rules::visibility::Provider::new("codex").unwrap());
        let readers = [Reader::Human, Reader::Index, codex];
        let all = readers.into_iter().map(|reader| One {
            reader,
            at: from,
            read: Vec::new(),
            withheld: 0,
        });
        (self.from, self.upto, self.all) = (from, from, all.collect());
        self.wanted.clear();
    }

    /// 本体が、古い写しに替わった。世代が同じなので、前の位置からは読めない
    pub fn forget(&mut self, store: &Store) {
        self.start(store.position().unwrap());
    }

    /// 時々、少しだけ読む。控えから戻っていれば断られるので、今の位置から始め直す
    pub fn step(&mut self, store: &Store, roll: &mut dyn FnMut(u32) -> u32, why: &str) {
        let now = store.position().unwrap();
        if now.generation != self.from.generation {
            for own in &self.all {
                let found = store.changes_for(&own.reader, own.at, &KINDS, 1);
                let refused = ChangeError::from(Reason::Resync);
                assert_eq!(found.map(|_| ()), Err(refused), "{why}");
            }
            // 戻す前に読んだ分にも、抜けも重なりもない
            self.compare(false, why);
            self.counts[2] += 1;
            self.reread(store, roll, why);
            return self.start(now);
        }
        self.note(store);
        if roll(3) > 0 {
            for own in &mut self.all {
                own.page(store, 1 + roll(3) as usize, true, why);
            }
        }
        if roll(8) == 0 {
            self.finish(store, roll, why);
        }
    }

    /// 戻したDBを初めから読む。戻す操作が書いた件も含めて、小分けに読んでも一度に読むのと同じで、対象そのものの件は、
    /// 表のとおりに一度ずつ返る。文章の持ち主は後から増えるので、文章の件は、表とは比べない
    fn reread(&mut self, store: &Store, roll: &mut dyn FnMut(u32) -> u32, why: &str) {
        let start = Position {
            seq: 0,
            ..store.position().unwrap()
        };
        self.start(start);
        for own in &mut self.all {
            let once = store.changes_for(&own.reader, start, &KINDS, usize::MAX);
            let once = once.unwrap();
            while own.page(store, 1 + roll(3) as usize, true, why) > 0 {}
            assert_eq!(own.read, lines(&once), "{why}");
            assert_eq!((own.withheld, own.at), (once.withheld, once.position));
        }
        let sql = "SELECT kind || ' ' || obj || ' ' || op_id FROM events
                   WHERE kind IN ('visibility', 'redacted', 'state')";
        let objects = rows(store, sql);
        let objects: Vec<Vec<&str>> = objects.iter().map(|own| own.split(' ').collect()).collect();
        for own in &objects {
            let kind = Obj::parse(own[1]).unwrap().kind();
            if matches!(
                kind,
                Kind::Knowledge | Kind::Proposal | Kind::Source | Kind::Entry
            ) {
                let read = self.all[0].read.iter();
                let read = read.filter(|read| [&read.0, &read.1, &read.2] == own[..]);
                let written = objects.iter().filter(|other| *other == own);
                assert_eq!(read.count(), written.count(), "{why}: {own:?}");
            }
        }
    }

    /// 書く側が動いている間に、少しずつ読み、相手のすべてが返した件数を返す。終わりの位置は動くので、比べない
    pub fn read_beside(&mut self, store: &Store, limit: usize, why: &str) -> usize {
        let count = |own: &One| own.read.len() + own.withheld;
        let before: usize = self.all.iter().map(count).sum();
        for own in &mut self.all {
            own.page(store, limit, false, why);
        }
        self.all.iter().map(count).sum::<usize>() - before
    }

    fn note(&mut self, store: &Store) {
        self.wanted.extend(expected(store, self.upto));
        self.upto = store.position().unwrap();
    }

    /// 残りを読み、どの変化も、一度ずつ返ったかを見る
    pub fn finish(&mut self, store: &Store, roll: &mut dyn FnMut(u32) -> u32, why: &str) {
        for own in &mut self.all {
            while own.page(store, 1 + roll(5) as usize, true, why) > 0 {}
        }
        self.note(store);
        self.compare(true, why);
        self.start(store.position().unwrap());
    }

    /// 読んだものを、返るはずの並びと比べる。`whole` なら、終わりまで読んである
    fn compare(&mut self, whole: bool, why: &str) {
        let wanted = std::mem::take(&mut self.wanted);
        // 文章だけの変化は、持ち主の、読んだときの版で返る
        let even = |own: &str, bare: bool| match own.split_once('@') {
            Some((own, _)) if bare => own.to_owned(),
            _ => own.to_owned(),
        };
        let [human, index, codex] = &self.all[..] else {
            unreachable!()
        };
        assert!(!whole || human.read.len() == wanted.len(), "{why}");
        assert!(human.read.len() <= wanted.len(), "{why}");
        for ((kind, obj, op), wanted) in human.read.iter().zip(&wanted) {
            let bare = !wanted.2.contains('@');
            let got = (kind, &even(obj, bare), op);
            assert_eq!(got, (&wanted.1, &wanted.2, &wanted.3), "{why}");
        }
        // `index` には、送れないものを件数にして、同じ並びで返る
        let count = index.read.len() + index.withheld;
        assert!(!whole || count == wanted.len(), "{why}");
        let key = |(kind, obj, op): &(String, String, String)| {
            (kind.clone(), even(obj, true), op.clone())
        };
        let line = |own: &Line| key(&(own.1.clone(), own.2.clone(), own.3.clone()));
        let mut all = wanted.iter().map(line);
        let mut some = index.read.iter().map(key);
        assert!(some.all(|own| all.any(|one| one == own)), "{why}");
        // AIには、持ち主の送れない版と一緒に変わった文章を、別の件として返すことがある
        let all: BTreeSet<_> = wanted.iter().map(line).collect();
        assert!(
            codex.read.iter().map(key).all(|own| all.contains(&own)),
            "{why}"
        );
        let once: BTreeSet<_> = codex.read.iter().collect();
        assert_eq!(once.len(), codex.read.len(), "{why}");
        let texts = wanted.iter().filter(|own| {
            let own = &own.2;
            !own.contains('@') && !own.contains("entry/")
        });
        self.counts[1] += texts.count();
        self.counts[0] += wanted.len();
    }
}

/// 返った件の、種類、対象、操作
fn lines(found: &Tolds) -> Vec<(String, String, String)> {
    let all = found.items.iter().map(|own| {
        let (kind, obj) = (own.kind.name().to_owned(), own.obj.to_string());
        (kind, obj, own.op.to_string())
    });
    all.collect()
}

impl One {
    /// 一度に読み、残りの件数を返す。`still` は、読む間に書く側がいないこと
    fn page(&mut self, store: &Store, limit: usize, still: bool, why: &str) -> usize {
        let found = store.changes_for(&self.reader, self.at, &KINDS, limit);
        let found: Tolds = found.unwrap();
        let now = store.position().unwrap();
        assert!(
            !still || found.limited > 0 || found.position == now,
            "{why}"
        );
        assert!(
            found.limited == 0 || found.items.len() + 1 >= limit,
            "{why}"
        );
        assert!(
            found.limited == 0 || found.position.seq > self.at.seq,
            "{why}"
        );
        assert!(found.items.len() <= limit.max(2), "{why}");
        self.read.extend(lines(&found));
        self.withheld += found.withheld;
        self.at = found.position;
        found.limited
    }
}
