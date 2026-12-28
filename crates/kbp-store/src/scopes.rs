//! 公開範囲の値の、読み込みと保存。
//!
//! 変わるものを元にした範囲を決めるのも、計算の結果を書くのも、ここだけで行う。範囲が足りないと、
//! 不可が伝わらないまま、次の読み直しでも見つからない。

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use kbp_rules::ids::Ulid;
use kbp_rules::objects::Obj;
use kbp_rules::restore::Value;
use kbp_rules::visibility::{Ai, Conversation, Event, External, Ledger, LedgerBuilder, Scope};
use kbp_rules::written::{Basis, New, Written, written};
use rusqlite::{Connection, OptionalExtension, Row, ToSql, Transaction, params};

use crate::after::Tightened;
use crate::change::{broken, id_or_none, internal, write};
use crate::changes::position;
use crate::value::{ai_text, read_ai, scope_text};
use crate::{ChangeError, StoreError, Warning, documents};

/// 相手の `changes` の世代。値を尋ねる前と、尋ねた後に見たもの
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub before: Ulid,
    pub after: Ulid,
}

/// 相手の記録を読んだ回数。KBPのDBの世代と組にし、控えから戻す前に尋ねた答えを見分ける
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reads {
    pub(crate) generation: Ulid,
    /// まだ読んだことがなければ `None`
    pub(crate) count: Option<u64>,
}

/// 相手の記録を一つ読んだもの
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    pub obj: Obj,
    /// 尋ねる前に控えた、読んだ回数
    pub reads: Reads,
    /// 世代のない種類（Gitの文書）では `None`
    pub seen: Option<Seen>,
    pub value: Scope,
    /// 送れなくしたのに、もう開けないか。読んだ値のほかに、どのAIにも送らないものにする
    pub shut: bool,
}

/// 読み直しの結果
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reread {
    /// 値が変わった、KBPのもの
    pub changed: Vec<Obj>,
    /// 間に別の読み取りが入ったので、尋ね直す対象
    pub again: Vec<Obj>,
    pub warnings: Vec<Warning>,
}

/// `scopes` の行
#[derive(Clone, PartialEq)]
pub(crate) struct Saved {
    value: Scope,
    /// 相手の記録だけが持つ
    peer: Option<Peer>,
}

/// 相手から最後に読んだ値、それを尋ねる前に見た世代、読んだ回数、確かめた日時。日時が0なら、発端に使っただけで、値を一度も
/// 確かめていない
#[derive(Clone, PartialEq)]
struct Peer {
    theirs: Scope,
    generation: Option<Ulid>,
    reads: i64,
    at: i64,
    /// 控えから戻した後、まだ読み直していない
    restored: bool,
}

impl Saved {
    fn own(value: Scope) -> Self {
        Self { value, peer: None }
    }

    /// 値が分かっているか
    fn is_confirmed(&self) -> bool {
        self.peer.as_ref().is_none_or(|own| own.at > 0)
    }

    /// KBPが使う値と、相手の値。変わったかは、これで決める
    fn scopes(&self) -> (&Scope, Option<&Scope>) {
        (&self.value, self.peer.as_ref().map(|own| &own.theirs))
    }
}

const COLUMNS: &str = "key, ai, external, their_ai, their_external, generation, reads, checked_at,
                       restored";

/// 行を読む。同じ文字の値は多いので、一度だけ解釈する
#[derive(Default)]
struct Reader(HashMap<String, Ai>);

impl Reader {
    fn scope(&mut self, row: &Row, at: usize) -> Result<Option<Scope>, StoreError> {
        let [text, external] = [text(row, at)?, text(row, at + 1)?];
        let (Some(text), Some(external)) = (text, external) else {
            return Ok(None);
        };
        if !self.0.contains_key(text) {
            let ai = read_ai(text).ok_or_else(broken)?;
            self.0.insert(text.to_owned(), ai);
        }
        let ai = self.0[text].clone();
        let external = External::from_name(external).ok_or_else(broken)?;
        Ok(Some(Scope { ai, external }))
    }

    fn saved(&mut self, row: &Row) -> Result<(Obj, Saved), StoreError> {
        let peer = match self.scope(row, 3)? {
            None => None,
            Some(theirs) => Some(Peer {
                theirs,
                generation: id_or_none(row, 5)?,
                reads: row.get(6)?,
                at: row.get(7)?,
                restored: row.get(8)?,
            }),
        };
        let value = self.scope(row, 1)?.ok_or_else(broken)?;
        let own = Saved { value, peer };
        Ok((obj(row, 0)?, own))
    }
}

fn text<'a>(row: &'a Row, at: usize) -> Result<Option<&'a str>, StoreError> {
    row.get_ref(at)?.as_str_or_null().map_err(|_| broken())
}

fn obj(row: &Row, at: usize) -> Result<Obj, StoreError> {
    let own = text(row, at)?.and_then(Obj::parse);
    own.ok_or_else(broken)
}

fn row(conn: &Connection, obj: Obj) -> Result<Option<Saved>, StoreError> {
    let sql = format!("SELECT {COLUMNS} FROM scopes WHERE key = ?1");
    let found = conn
        .prepare_cached(&sql)?
        .query_row([obj.to_string()], |row| Ok(Reader::default().saved(row)))
        .optional()?;
    Ok(found.transpose()?.map(|(_, own)| own))
}

/// 相手の記録の、覚えている値
pub(crate) struct Mirrored {
    pub(crate) theirs: Scope,
    pub(crate) ours: Scope,
    pub(crate) reads: u64,
    pub(crate) restored: bool,
    /// 値を一度でも確かめたか
    pub(crate) confirmed: bool,
}

/// 覚えていないか、KBPのものなら `None`
pub(crate) fn mirrored(conn: &Connection, obj: Obj) -> Result<Option<Mirrored>, StoreError> {
    let found = row(conn, obj)?.and_then(|own| Some((own.value, own.peer?)));
    let read = |(ours, peer): (Scope, Peer)| {
        Ok(Mirrored {
            theirs: peer.theirs,
            ours,
            reads: peer.reads.try_into().map_err(|_| broken())?,
            restored: peer.restored,
            confirmed: peer.at > 0,
        })
    };
    found.map(read).transpose()
}

/// KBPが使う値。知らなければ `None`
pub(crate) fn value(conn: &Connection, obj: Obj) -> Result<Option<Scope>, StoreError> {
    Ok(row(conn, obj)?.map(|own| own.value))
}

/// 値が分かっているか。発端に使っただけの会話のTurnは、尋ねるまで分からない
pub(crate) fn is_confirmed(conn: &Connection, obj: Obj) -> Result<bool, StoreError> {
    Ok(row(conn, obj)?.is_some_and(|own| own.is_confirmed()))
}

/// 元の中の、値の分かるものと、KBPが使う値。範囲の長さによらず、知っているTurnの数だけを読む
pub(crate) fn known(conn: &Connection, own: &Basis) -> Result<BTreeMap<Obj, Scope>, StoreError> {
    let (first, last) = match own {
        Basis::Objects { first, last } => (*first, *last),
        Basis::Before(own) => (*own, own.part()),
        Basis::Document(own) => match documents::find(conn, own)? {
            Some(own) => (own, None),
            None => return Ok(BTreeMap::new()),
        },
    };
    if first.part() == last {
        let own = row(conn, first)?.filter(Saved::is_confirmed);
        return Ok(own.map(|own| (first, own.value)).into_iter().collect());
    }
    let whole = format!("{}/{}", first.kind().name(), first.id());
    let all = rows_of(conn, &whole)?.into_iter();
    let all =
        all.filter(|(obj, own)| (first.part()..=last).contains(&obj.part()) && own.is_confirmed());
    Ok(all.map(|(obj, own)| (obj, own.value)).collect())
}

/// 対象の、版かTurnごとの値のすべて。`whole` は、版もTurnも付けない鍵
pub(crate) fn values_of(conn: &Connection, whole: &str) -> Result<Vec<(Obj, Scope)>, StoreError> {
    let all = rows_of(conn, whole)?.into_iter();
    Ok(all.map(|(obj, own)| (obj, own.value)).collect())
}

fn rows_of(conn: &Connection, whole: &str) -> Result<Vec<(Obj, Saved)>, StoreError> {
    // `#` と `@` は、`A` より前に並ぶ
    let sql = format!(
        "SELECT {COLUMNS} FROM scopes WHERE key = ?1 OR (key >= ?1 || '#' AND key < ?1 || 'A')"
    );
    let (mut reader, mut all) = (Reader::default(), Vec::new());
    let mut found = conn.prepare_cached(&sql)?;
    let mut rows = found.query([whole])?;
    while let Some(row) = rows.next()? {
        all.push(reader.saved(row)?);
    }
    Ok(all)
}

/// 相手の記録を、これまでに読んだ回数
pub(crate) fn reads(conn: &Connection, obj: Obj) -> Result<Option<u64>, StoreError> {
    must_be_peer(obj)?;
    let peer = row(conn, obj)?.and_then(|own| own.peer);
    peer.map(|own| own.reads.try_into().map_err(|_| broken()))
        .transpose()
}

fn must_be_peer(obj: Obj) -> Result<(), StoreError> {
    match obj.kind().is_own() || !obj.kind().has_value() {
        true => Err(internal("相手の記録ではない対象")),
        false => Ok(()),
    }
}

/// 新しく書くものの値
pub(crate) fn values(
    conn: &Connection,
    new: &BTreeMap<Obj, New>,
) -> Result<BTreeMap<Obj, Written>, ChangeError> {
    written(new, |own| Ok(known(conn, own)?))
}

/// 鍵の並び。SQLには、JSONの配列で渡す
fn keys(all: impl IntoIterator<Item = Obj>) -> String {
    // 鍵に、引用符や、加工の要る文字は入らない
    let all: Vec<String> = all.into_iter().map(|obj| format!("\"{obj}\"")).collect();
    format!("[{}]", all.join(","))
}

/// `roots` と、それを直接か間接に元にしたすべての行と、その間のつながり。
///
/// 値を見ずにたどるので、間のものが先に不可になっていても、その先まで届く
fn reached(
    conn: &Connection,
    roots: impl IntoIterator<Item = Obj>,
) -> Result<(BTreeMap<Obj, Saved>, Ledger<Obj>), StoreError> {
    const REACHED: &str = "WITH RECURSIVE reached(key) AS (
        SELECT value FROM json_each(?1)
        UNION SELECT item FROM basis JOIN reached ON source = key)";
    load(
        conn,
        &format!("{REACHED} SELECT {COLUMNS} FROM reached JOIN scopes USING (key)"),
        &format!("{REACHED} SELECT item, source FROM reached JOIN basis ON source = key"),
        &[&keys(roots)],
    )
}

/// `roots` から伝わる、KBPのものの値
pub(crate) fn told_by(conn: &Connection, roots: Vec<Obj>) -> Result<Vec<Scope>, StoreError> {
    if roots.is_empty() {
        return Ok(Vec::new());
    }
    let all = reached(conn, roots)?.0.into_iter();
    let own = all.filter(|(obj, _)| obj.kind().is_own());
    Ok(own.map(|(_, own)| own.value).collect())
}

/// すべての行と、つながり
pub(crate) fn whole(conn: &Connection) -> Result<(BTreeMap<Obj, Saved>, Ledger<Obj>), StoreError> {
    let rows = format!("SELECT {COLUMNS} FROM scopes");
    load(conn, &rows, "SELECT item, source FROM basis", &[])
}

/// 行と、つながりを、台帳にする
fn load(
    conn: &Connection,
    rows: &str,
    links: &str,
    given: &[&dyn ToSql],
) -> Result<(BTreeMap<Obj, Saved>, Ledger<Obj>), StoreError> {
    let (mut all, mut reader) = (BTreeMap::new(), Reader::default());
    let mut found = conn.prepare(rows)?;
    let mut rows = found.query(given)?;
    while let Some(row) = rows.next()? {
        let (obj, own) = reader.saved(row)?;
        all.insert(obj, own);
    }
    let mut sources: BTreeMap<Obj, Vec<Obj>> = BTreeMap::new();
    let mut found = conn.prepare(links)?;
    let mut rows = found.query(given)?;
    while let Some(row) = rows.next()? {
        let (item, source) = (obj(row, 0)?, obj(row, 1)?);
        sources.entry(item).or_default().push(source);
    }

    let mut builder = LedgerBuilder::default();
    for (obj, own) in &all {
        match &own.peer {
            Some(peer) => builder.insert_record(*obj, peer.theirs.clone(), &own.value),
            None => {
                let sources = sources.remove(obj).unwrap_or_default();
                builder.insert_item(*obj, own.value.clone(), sources)
            }
        }
        .map_err(|_| broken())?;
    }
    let ledger = builder.build();
    // 使う値が、相手の値より緩い行はない
    let same = |(obj, own): (&Obj, &Saved)| ledger.value(obj) == Some(&own.value);
    match all.iter().all(same) {
        true => Ok((all, ledger)),
        false => Err(broken()),
    }
}

/// `roots` が変わったときに、値が変わり得るもの全部の台帳
pub(crate) fn ledger(conn: &Connection, roots: &[Obj]) -> Result<Ledger<Obj>, StoreError> {
    Ok(reached(conn, roots.iter().copied())?.1)
}

/// 一つの操作の中の、値の変更
pub(crate) struct Values<'a> {
    tx: &'a Transaction<'a>,
    op: String,
    at: i64,
    made: BTreeSet<Obj>,
    /// 直接変えた対象と、そのきっかけと理由。ほかの変わったものは、ここから伝わったもの
    causes: BTreeMap<Obj, (&'static str, Option<String>)>,
    /// 変わったものの、操作の前と今
    touched: BTreeMap<Obj, (Saved, Saved)>,
    /// 直接変えた対象ごとの、先へ伝えた分。使う値が変わらなくても、伝えたものは入る
    tightened: Tightened,
}

impl<'a> Values<'a> {
    pub(crate) fn new(tx: &'a Transaction<'a>, op: String, at: i64) -> Self {
        Self {
            tx,
            op,
            at,
            made: BTreeSet::new(),
            causes: BTreeMap::new(),
            touched: BTreeMap::new(),
            tightened: Tightened::new(),
        }
    }

    /// 読んだ回数と、確かめた日時のほかに、変わったものがあるか
    pub(crate) fn changed(&self) -> bool {
        !self.made.is_empty() || !self.touched.is_empty()
    }

    /// 値の変わった、KBPのもの。この操作で作ったものは除く
    pub(crate) fn own(&self) -> Vec<Obj> {
        let changed = self.touched.iter().filter(|(obj, (before, after))| {
            obj.kind().is_own() && !self.made.contains(obj) && before.scopes() != after.scopes()
        });
        changed.map(|(obj, _)| *obj).collect()
    }

    /// 値の緩んだ、KBPのもの
    pub(crate) fn loosened(&self) -> Vec<Obj> {
        let mut all = self.own();
        all.retain(|own| {
            let (before, after) = &self.touched[own];
            before.value.combine(&after.value) != after.value
        });
        all
    }

    /// 変わったものの、操作の前の値
    pub(crate) fn before(&self, own: Obj) -> Option<&Scope> {
        self.touched.get(&own).map(|(before, _)| &before.value)
    }

    /// 先へ伝えたもの。直に変わったものと、それと一緒に厳しくしたもの
    pub(crate) fn roots(&self) -> impl Iterator<Item = Obj> {
        self.tightened.keys().copied()
    }

    /// 伝わったのではなく、直に変えたか
    pub(crate) fn is_direct(&self, own: Obj) -> bool {
        self.causes.contains_key(&own)
    }

    /// KBPのものを、値と元を付けて作る。書いたものには、発端 `origin` も結ぶ。発端から引き継ぐのは `ai` だけ。会話の `external`
    /// は、いつも `none` のため
    pub(crate) fn create(
        &mut self,
        new: &BTreeMap<Obj, New>,
        origin: &[Basis],
    ) -> Result<(), ChangeError> {
        for (obj, mut own) in values(self.tx, new)? {
            let written = new.get(&obj).map(|own| &own.conversation);
            let copied = written == Some(&Conversation::Copied);
            for turn in origin
                .iter()
                .filter(|_| !copied)
                .flat_map(|own| own.objects())
            {
                let known = self.expect(turn)?;
                own.value.ai = own.value.ai.combine(&known.ai);
                own.sources.insert(turn);
            }
            // 値の行があれば、元は、もう足せない
            for source in own.sources {
                let sql = "INSERT INTO basis(item, source, op_id) VALUES (?1, ?2, ?3)";
                let (item, source) = (obj.to_string(), source.to_string());
                write(self.tx, sql, (item, source, &self.op))?;
            }
            self.insert(obj, &Saved::own(own.value))?;
        }
        Ok(())
    }

    /// 発端のTurnの、覚えている値。まだなければ、可から始まる、尋ね直していないものとして覚える
    fn expect(&mut self, turn: Obj) -> Result<Scope, StoreError> {
        if let Some(own) = value(self.tx, turn)? {
            return Ok(own);
        }
        let value = Scope {
            ai: Ai::OPEN,
            external: External::None,
        };
        let peer = Some(Peer {
            theirs: value.clone(),
            // 尋ねるまで、相手の世代は分からない。尋ねたときに入る
            generation: Ulid::parse(&self.op),
            reads: 1,
            at: 0,
            restored: false,
        });
        let own = Saved { value, peer };
        self.insert(turn, &own)?;
        let sql = "UPDATE scopes SET due = 1 WHERE key = ?1";
        write(self.tx, sql, [turn.to_string()])?;
        Ok(own.value)
    }

    /// 初めて使う文書か記録を、決まった値で覚える。`generation` は、記録を尋ねる前に見た、相手の世代
    pub(crate) fn begin(
        &mut self,
        obj: Obj,
        value: Scope,
        generation: Option<Ulid>,
    ) -> Result<(), StoreError> {
        let peer = Peer {
            theirs: value.clone(),
            generation,
            reads: 1,
            at: self.at,
            restored: false,
        };
        let peer = Some(peer);
        self.insert(obj, &Saved { value, peer })
    }

    /// KBPのものを厳しくし、元にしたすべてへ伝える。`why` は、理由の文章。直に変えたものでなければ `None`
    pub(crate) fn tighten(
        &mut self,
        to: &BTreeMap<Obj, Scope>,
        why: Option<Option<Ulid>>,
    ) -> Result<(), StoreError> {
        let (all, ledger) = reached(self.tx, to.keys().copied())?;
        let events = to.iter().map(|(obj, to)| Event::Tighten(*obj, to.clone()));
        let update = ledger.apply(events);
        let update = update.map_err(|_| internal("KBPのものではない対象"))?;
        for (obj, to) in to {
            // 今の値を何も変えない指定は、きっかけではない。前のきっかけと理由を残す
            let now = &all.get(obj).ok_or_else(broken)?.value;
            if let (true, Some(reason)) = (now.combine(to) != *now, why) {
                let reason = reason.map(|id| id.to_string());
                self.causes.insert(*obj, ("tighten", reason));
            }
        }
        self.spread(update.spread);
        let items = update.items.into_iter();
        self.save(
            all,
            items.map(|(obj, own)| (obj, Saved::own(own))).collect(),
        )
    }

    /// KBPのものを、人が決めた値に緩める。値を緩めるのは、ここと、相手の側で緩んだ記録の読み直しだけ。元にしたものへも、控えの
    /// 後の記録へも、伝えない
    pub(crate) fn loosen(
        &mut self,
        to: &BTreeMap<Obj, Scope>,
        reason: Option<Ulid>,
    ) -> Result<(), StoreError> {
        let (mut all, mut after) = (BTreeMap::new(), BTreeMap::new());
        for (obj, to) in to {
            let now = row(self.tx, *obj)?.filter(|own| own.peer.is_none());
            let now = now.ok_or_else(|| internal("KBPのものではない対象"))?;
            let to = now.value.loosened_by_person(to.clone());
            let to = to.map_err(|_| internal("今より厳しい所のある値に、緩めようとした"))?;
            if to != now.value {
                let reason = reason.map(|id| id.to_string());
                self.causes.insert(*obj, ("loosen", reason));
            }
            after.insert(*obj, Saved::own(to));
            all.insert(*obj, now);
        }
        self.save(all, after)
    }

    /// 読んだ値を取り込み、元にしたすべてへ伝える。尋ね直す対象を返す
    pub(crate) fn reread(&mut self, read: &[Reading]) -> Result<Vec<Obj>, StoreError> {
        let mut once = BTreeSet::new();
        for own in read {
            must_be_peer(own.obj)?;
            if !once.insert(own.obj) {
                return Err(internal("一つの読み直しに、同じ対象が二度ある"));
            }
            if own.obj.kind().has_generation() != own.seen.is_some() {
                return Err(internal("対象の種類と、世代の有無が合わない"));
            }
        }
        let (all, ledger) = reached(self.tx, once)?;
        let peer = |obj| all.get(&obj)?.peer.as_ref();
        let reads = |obj| peer(obj).map(|own| own.reads);
        // 覚えている世代と、尋ねる前か後のどちらかが違えば、相手は控えから戻った。KBPが戻した後の
        // 最初の読み直しも、同じに扱う。世代のない文書でも、保った不可を消さないため
        let restored = |own: &Reading| {
            let peer = peer(own.obj);
            let other = match (peer.and_then(|own| own.generation), own.seen) {
                (Some(known), Some(seen)) => seen.before != known || seen.after != known,
                _ => false,
            };
            other || peer.is_some_and(|own| own.restored)
        };
        let generation = position(self.tx)?.generation;
        let (fresh, late): (Vec<_>, Vec<_>) = read.iter().partition(|own| {
            let count = own.reads.count.map(|reads| i64::try_from(reads).ok());
            own.reads.generation == generation && count == reads(own.obj).map(Some)
        });
        let shut = fresh.iter().filter(|own| own.shut);
        let read = fresh.iter().map(|own| match restored(own) {
            true => Event::Resync(own.obj, own.value.clone()),
            false => Event::Reread(own.obj, own.value.clone()),
        });
        let update = ledger.apply(read.chain(shut.map(|own| Event::Shut(own.obj))));
        let mut update = update.map_err(|_| broken())?;
        self.spread(std::mem::take(&mut update.spread));

        let mut after = BTreeMap::new();
        for read in fresh {
            let obj = read.obj;
            let before = all.get(&obj);
            // 値が同じでも、回数は進める
            let (theirs, value) = match (update.records.remove(&obj), before.map(Saved::scopes)) {
                (Some(now), _) => (now.theirs().clone(), now.ours().clone()),
                (None, Some((ours, Some(theirs)))) => (theirs.clone(), ours.clone()),
                (None, _) => return Err(broken()),
            };
            let peer = Some(Peer {
                theirs,
                // 後の方を覚えると、尋ねている間に相手が戻ったときに、次の読み直しで不可が消える
                generation: read.seen.map(|seen| seen.before),
                reads: reads(obj).unwrap_or(0) + 1,
                at: self.at,
                restored: false,
            });
            let own = Saved { value, peer };
            if before.is_some_and(|before| before.scopes() != own.scopes()) {
                let cause = if restored(read) { "resync" } else { "reread" };
                self.causes.insert(obj, (cause, None));
            }
            after.insert(obj, own);
        }
        let items = update.items.into_iter();
        after.extend(items.map(|(obj, own)| (obj, Saved::own(own))));
        self.save(all, after)?;
        Ok(late.into_iter().map(|own| own.obj).collect())
    }

    /// 控えの値 `all` を、決めた値にする。`current` は、今のDBの値。値が変わったものには、戻したことを
    /// きっかけとして残す。
    ///
    /// 相手の記録には、戻した印を付ける。次の読み直しは、相手が控えから戻ったときと同じ扱いになり、
    /// 厳しくなる向きだけを取り込む。登録から値を決め直した文書 `settled` には、付けない
    pub(crate) fn restore(
        &mut self,
        all: BTreeMap<Obj, Saved>,
        current: Option<&BTreeMap<Obj, Saved>>,
        to: &BTreeMap<Obj, Value>,
        settled: &BTreeMap<Obj, Scope>,
    ) -> Result<(), StoreError> {
        let mut after = BTreeMap::new();
        for (obj, before) in &all {
            let to = to.get(obj).ok_or_else(broken)?;
            let mut own = Saved::own(to.ours.clone());
            if let (Some(peer), Some(theirs)) = (&before.peer, &to.theirs) {
                let now = current.and_then(|all| all.get(obj)?.peer.as_ref());
                own.peer = Some(Peer {
                    theirs: theirs.clone(),
                    generation: peer.generation,
                    reads: peer.reads + 1,
                    at: now.unwrap_or(peer).at,
                    restored: !settled.contains_key(obj),
                });
            }
            if before.scopes() != own.scopes() {
                self.causes.insert(*obj, ("restore", None));
            }
            if own != *before {
                after.insert(*obj, own);
            }
        }
        self.save(all, after)
    }

    fn spread(&mut self, more: Tightened) {
        for (obj, own) in more {
            let sum = self.tightened.entry(obj).or_insert(Scope::OPEN);
            *sum = sum.combine(&own);
        }
    }

    fn save(
        &mut self,
        mut all: BTreeMap<Obj, Saved>,
        after: BTreeMap<Obj, Saved>,
    ) -> Result<(), StoreError> {
        self.update(&after)?;
        for (obj, after) in after {
            let Some(before) = all.remove(&obj) else {
                self.insert(obj, &after)?;
                continue;
            };
            if let Some(own) = &after.peer {
                let sql = "UPDATE scopes SET their_ai = ?2, their_external = ?3, generation = ?4,
                                             reads = ?5, checked_at = ?6, restored = ?7
                           WHERE key = ?1";
                let row = params![
                    obj.to_string(),
                    ai_text(&own.theirs.ai),
                    own.theirs.external.name(),
                    own.generation.map(|id| id.to_string()),
                    own.reads,
                    own.at,
                    own.restored
                ];
                write(self.tx, sql, row)?;
            }
            if before.scopes() == after.scopes() {
                continue;
            }
            match self.touched.entry(obj) {
                Entry::Occupied(mut own) => own.get_mut().1 = after,
                Entry::Vacant(own) => drop(own.insert((before, after))),
            }
        }
        Ok(())
    }

    fn insert(&mut self, obj: Obj, own: &Saved) -> Result<(), StoreError> {
        self.made.insert(obj);
        let peer = own.peer.as_ref();
        write(
            self.tx,
            "INSERT INTO scopes(key, ai, external, their_ai, their_external, generation, reads,
                                checked_at, op_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                obj.to_string(),
                ai_text(&own.value.ai),
                own.value.external.name(),
                peer.map(|own| ai_text(&own.theirs.ai)),
                peer.map(|own| own.theirs.external.name()),
                peer.and_then(|own| own.generation).map(|id| id.to_string()),
                peer.map(|own| own.reads),
                peer.map(|own| own.at),
                self.op,
            ],
        )
    }

    /// KBPが使う値を書き換える。伝わった先は同じ値になりやすいので、値ごとにまとめて書く
    fn update(&self, after: &BTreeMap<Obj, Saved>) -> Result<(), StoreError> {
        let mut same: BTreeMap<_, Vec<Obj>> = BTreeMap::new();
        for (obj, own) in after {
            same.entry(&own.value).or_default().push(*obj);
        }
        for (value, all) in same {
            let sql = "UPDATE scopes SET ai = ?2, external = ?3
                       WHERE key IN (SELECT value FROM json_each(?1))";
            #[cfg(test)]
            crate::stop::part();
            self.tx
                .execute(sql, (keys(all), ai_text(&value.ai), value.external.name()))?;
        }
        Ok(())
    }

    /// 変わったものごとに、前と後の値と、KBPのものなら変化の記録を残す。変わったKBPのものと、
    /// 先へ伝えた分を返す。
    /// 一つの操作で何度変わっても1件にし、この操作で作ったものには残さない。
    ///
    /// 伝わって変わったものには、直接変えた対象が一つだけなら、それをきっかけとして残す。
    /// 二つ以上なら、どれから伝わったかを決めずに空にする
    pub(crate) fn record(self) -> Result<(Vec<Obj>, Tightened), StoreError> {
        let (mut own, mut same) = (Vec::new(), BTreeMap::<_, Vec<Obj>>::new());
        let root = self.causes.keys().next().filter(|_| self.causes.len() == 1);
        let derived = ("derived", None);
        for (obj, (before, after)) in &self.touched {
            let (before, after) = (before.scopes(), after.scopes());
            if self.made.contains(obj) || before == after {
                continue;
            }
            let direct = self.causes.get(obj);
            let root = root.filter(|_| direct.is_none());
            let row = (before, after, direct.unwrap_or(&derived), root);
            same.entry(row).or_default().push(*obj);
            if obj.kind().is_own() {
                own.push(*obj);
            }
        }
        for ((before, after, (cause, reason), root), all) in same {
            #[cfg(test)]
            crate::stop::part();
            self.tx.execute(
                "INSERT INTO scope_changes(op_id, key, before, after, their_before, their_after,
                                           cause, root, reason)
                 SELECT ?1, value, ?3, ?4, ?5, ?6, ?7, ?8, ?9 FROM json_each(?2)",
                params![
                    self.op,
                    keys(all),
                    scope_text(before.0),
                    scope_text(after.0),
                    before.1.map(scope_text),
                    after.1.map(scope_text),
                    cause,
                    root.map(|obj| obj.to_string()),
                    reason
                ],
            )?;
        }
        if own.is_empty() {
            return Ok((own, self.tightened));
        }
        // 伝わって厳しくなったものも入れる。当て直しても、きっかけから伝わる分と同じで、戻して失われたときに、知らせる相手が分かる
        let mut tightened = self.tightened;
        for obj in &own {
            let (before, after) = &self.touched[obj];
            let denied = after.value.denied_since(&before.value);
            if denied != Scope::OPEN {
                let sum = tightened.entry(*obj).or_insert(Scope::OPEN);
                *sum = sum.combine(&denied);
            }
        }
        #[cfg(test)]
        crate::stop::part();
        // 対象の発端は、対象を作った操作のもの
        let written = self.tx.execute(
            "INSERT INTO events(kind, obj, source, op_id)
             SELECT 'visibility', key, made.source, own.op_id
             FROM scope_changes AS own JOIN scopes USING (key)
                                       JOIN operations AS made ON made.op_id = scopes.op_id
             WHERE own.op_id = ?1 AND side = 'own' ORDER BY key",
            [&self.op],
        )?;
        if written != own.len() {
            return Err(internal("変化の記録の数が、変わったものと違う"));
        }
        Ok((own, tightened))
    }
}
