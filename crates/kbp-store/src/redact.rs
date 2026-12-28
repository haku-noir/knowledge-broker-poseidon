//! 本文を消す（docs/detail.md 9章「消去」）。
//!
//! DBの文章を書き換えて確定した後、控え、索引、DBの空き領域、WALを片付ける。控えの中で直す文章は、確定と同時に
//! 表（`erasing`）に残し、片付けはこの表だけを見る。消したい文字列は、直す文章を決めることと、最後の確かめにだけ
//! 使うので、途中で止まり、次に別の文字列を消す操作が来ても、混ざらない。

mod clean;
mod copies;
mod look;
mod original;

pub(crate) use clean::{hides_index, is_left};
pub(crate) use copies::copied_since;

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::actors::{Actors, By, Origin};
use kbp_rules::change::{Field, NewText, Operation, Request};
use kbp_rules::ids::Ulid;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::redact::{Words, check_reason, is_marked, whole};
use kbp_rules::refs::Ref;
use kbp_rules::restore::{Gone, Later};
use kbp_rules::visibility::Reader;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;

use crate::after::{self, After, Line};
use crate::asked::Who;
use crate::change::{
    Entry, Key, Work, broken, cited, id, millis, read_actors, seen_text, write, write_words,
};
use crate::erasures::{Erasure, Mark, Place, known, places, tell};
use crate::error::is_damage;
use crate::revs::holders;
use crate::store::{Store, hashed_id};
use crate::visible::current;
use crate::{Backup, ChangeError, StoreError, Warning, documents};

use look::Looked;

/// 渡された文字列を、探せる形にする。消せないものなら `None`
pub fn words(given: &str) -> Option<Words> {
    Words::new(given, |own| [own.nfc().collect(), own.nfd().collect()])
}

/// 何を消すか
pub enum What<'a> {
    /// 同じ文字列のすべて。短いものは、一覧で見た件数も要る
    Words {
        words: &'a Words,
        count: Option<u64>,
    },
    /// その版の、本文の全体。写しなら、行の範囲にかかる記録だけにもできる
    Target(Obj, Option<(u64, u64)>),
}

impl What<'_> {
    fn words(&self) -> Option<&Words> {
        match self {
            Self::Words { words, .. } => Some(words),
            Self::Target(..) => None,
        }
    }
}

/// KBPから消えない所の種類
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OutsideKind {
    BackupCopy,
    Export,
    Broken,
    /// 写した元
    Original,
    /// 文章が書かれた会話か記録
    Source,
}

impl OutsideKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::BackupCopy => "backup_copy",
            Self::Export => "export",
            Self::Broken => "broken",
            Self::Original => "original",
            Self::Source => "source",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outside {
    pub kind: OutsideKind,
    pub place: String,
    /// ミリ秒。分からなければ `None`
    pub at: Option<u64>,
}

/// 台帳にない写しの、当たった行
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loose {
    /// 旧い参照。当たる部分があれば伏せる
    pub old: String,
    pub line: u64,
    pub count: u64,
}

/// 消した結果
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Redacted {
    pub found: Vec<Place>,
    pub loose: Vec<Loose>,
    pub erased: bool,
    /// まだ残っている場所。空でなければ、済んでいない。次の操作で続ける
    pub remaining: Vec<String>,
    /// 書き換えた控えの数
    pub backups: u64,
    pub outside: Vec<Outside>,
    /// 文章でない所（プロバイダの名前、控えを写した場所など）に、同じ文字列がある。消せない
    pub elsewhere: bool,
    /// 索引を開けないか、まだ読んでいないものがあり、取り込み元とWMHの記録に、同じ文字列があるかを調べきれていない
    pub unsearched: bool,
    /// 送り直しだが、最初の結果が失われている。空の項目は、なかったという意味ではない
    pub lost: bool,
    /// 控えの場所で起きたこと。残さないので、再送では、その時のもの
    pub warnings: Vec<Warning>,
    /// 消した文章を書いた操作の、発端（`operations` の列の形）と日時
    sources: Vec<(String, i64)>,
    /// 消した抜粋の参照先。同じく、列の形
    quoted: Vec<String>,
    /// 消す前の索引で当たったもの。消すと索引からなくなるので、操作の返事に残して、送り直しにも返す
    indexed: Vec<Outside>,
}

/// 控えの中で直す文章。本文がなければ、全体を消す
struct Task {
    text: Ulid,
    erasures: i64,
    body: Option<String>,
}

impl Store {
    /// 消す所の一覧だけを見る。何も変えない。空き領域は、ファイルを変えないと確かめきれない
    pub fn look_to_redact(&self, request: &Request, what: &What) -> Result<Redacted, ChangeError> {
        self.read_until(self.deadline(), |tx| {
            person(tx, request)?;
            let lines = after::lines(&self.backups)?;
            let looked = self.look(tx, what, &lines, request.op)?;
            let actors = read_actors(tx)?;
            own_name(
                &actors,
                actors.caller(request.given.named()?, request.checked)?.by,
                &looked,
            )?;
            let mut own = looked.result();
            own.backups = 0;
            own.masked(tx, what.words())?;
            if clean::is_left(tx)? {
                own.remaining.push("backups".into());
            }
            self.search_index(tx, what, &mut own)?;
            self.show_outside(tx, what, &lines, &mut own)?;
            Ok(own)
        })
    }

    /// 本文を消す。人が本人として、読む相手を人にして行う（KBP-2、KBP-21）。
    ///
    /// 同じ操作の再送では、残った片付けを進めてから、最初の返事を返す。渡されたものがまだ見つかれば断る。消すもの
    /// がなくても、空き領域とWALを片付けて確かめ、操作IDを残す。送り直しで、後から書いた文章を消さないため
    pub fn redact(
        &self,
        request: &Request,
        what: &What,
        reason: Option<&str>,
    ) -> Result<Redacted, ChangeError> {
        let (_lock, mut conn) = self.hold(false)?;
        // 誰の操作かを、探すより先に確かめる。後にすると、断り方で、あるかどうかが分かる
        person(&conn, request)?;
        if let Some(reason) = reason {
            check_reason(request, reason)?;
        }
        self.keep_going(&mut conn, self.wait)?;
        // 前に直した写しをまだ置けていなければ、混ぜない
        if copies::waits(&conn)? {
            return Err(StoreError::Busy.into());
        }
        let mut after = After::ready(&mut conn, self, request.op, request.at, true)?;
        let lines = after.lines();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut actors = read_actors(&tx)?;
        let caller = actors.caller(request.given.named()?, request.checked)?;
        let input = json!({"target": match what {
            What::Words { .. } => None,
            What::Target(own, None) => Some(own.to_string()),
            What::Target(own, Some((from, to))) => Some(format!("{own}#line={from}-{to}")),
        }, "reason": reason});
        let key = Key::new(request, &caller.named, Some(caller.by), &input);
        let looked = match self.look(&tx, what, &lines, request.op) {
            // 済んだ後に、対象ごと失われていることがある
            Err(ChangeError::Refused(own)) if own.reason == Reason::NothingToRedact => None,
            looked => Some(looked?),
        };
        let missing = looked.is_none();
        let mut looked = looked.unwrap_or_default();
        let left = looked.hits.iter().any(|own| own.live || own.fixable)
            || !looked.copies.files.is_empty();

        let first = match seen_text(&tx, request.op, &key)? {
            Some(own) => Some(serde_json::from_str(&own).map_err(|_| broken())?),
            // DBが読めなくなったか、古い写しに替わって、操作の記録を失った
            None => match known(None, &lines)?.remove(&request.op) {
                Some(own) if own.is_by(&key.who) => Some(own.reply().clone()),
                Some(_) => return Err(Reason::OpMismatch.into()),
                None => None,
            },
        };
        if let Some(first) = first {
            let mut done = Redacted::read(&tx, &first)?;
            if left {
                return Err(Reason::WrittenAgain.into());
            }
            self.search_index(&tx, what, &mut done)?;
            tx.rollback()?;
            done.warnings = after.warnings;
            return self.finish(&mut conn, what, &lines, done);
        }

        // 済んだ記録はないのに、消し始めた行があれば、確定する前に止まったか、確定した記録を失ったか
        let begun = begun(&lines, request.op);
        let (mut lost, mut gone) = (false, false);
        if !begun.is_empty() {
            match left {
                // 消し始めた文章に残っていれば、確定していないので、いつもどおり消す。ほかの所だけにあれば、後から
                // 書いたものか、違う文字列
                true if !begun.is_in(&looked) => {
                    return Err(Reason::WrittenAgain.into());
                }
                true => {}
                false => {
                    let all = reached(&tx, &begun)?;
                    lost = !all.iter().all(|own| *own == Some(false));
                    gone = lost && all.contains(&Some(true));
                    looked.hits.clear();
                    looked.copies = Default::default();
                }
            }
        } else if missing {
            return Err(Reason::NothingToRedact.into());
        }
        let source = request.source.as_ref().map(ToString::to_string);
        if source.is_some_and(|own| what.words().is_some_and(|words| words.is_in(&own))) {
            return Err(Reason::SourceHoldsIt.into());
        }
        let begin = actors.begin(&caller, request)?;
        let mut done = looked.result();
        (done.lost, done.erased) = (lost, gone || !looked.is_empty());
        own_name(&actors, caller.by, &looked)?;
        check(what, reason, &looked, &done)?;
        self.search_index(&tx, what, &mut done)?;
        // 旧い参照は、記録に書く前に伏せる
        done.masked(&tx, what.words())?;

        // 直した写しは、確定する前に、別のフォルダに書いておく
        self.stage_copies(&looked.copies.files)?;
        #[cfg(test)]
        crate::stop::at("redact:staged");

        let mut work = Work::new(&tx, request.op, request.at)?;
        for change in &begin.changes {
            work.put(change)?;
        }
        let entry = Entry {
            op: request.op,
            operation: Operation::Redact.name(),
            key: Some(&key),
            by: Some(caller.by),
            channel: Some(request.channel),
            source: request.source.as_ref(),
            at: millis(request.at)?,
        };
        let who = Who {
            author: Some(actors.automation.map_or(caller.by, By::Wmh)),
            agent: false,
            itself: true,
            origin: Vec::new(),
        };
        let (redacted, tightened) = erase_all(work, request, &looked, (reason, what.words()), who)?;
        let (reply, texts) = done.text(request, what.words());
        entry.write_text(&tx, &reply)?;
        for own in &texts {
            write_words(&tx, own, request.op)?;
        }
        add_tasks(&tx, &looked.stale)?;
        copies::add_tasks(&tx, &looked.copies.tasks)?;
        copies::add_tasks(&tx, &looked.copies.stale)?;
        if !looked.copies.is_empty() {
            copies::wait(&tx)?;
        }
        clean::begin(&tx)?;
        // 消したことは、確定する前に記録する。後にすると、止まるのとDBが壊れるのが重なったときに、元に戻る
        let own = after::Entry {
            op: request.op,
            tightened,
            redacted,
            copies: looked.copies.noted(),
        };
        after.settle(&tx, Some(own))?;
        #[cfg(test)]
        crate::stop::at("redact:noted");
        finished(&tx, request.op)?;
        if looked.is_empty() {
            // 何も消さないので、確定する前に書いてよい。確定した後に止まっても、失われない
            after.say_erased(&tx)?;
        }
        after.told(&tx)?;
        tx.commit()?;
        #[cfg(test)]
        crate::stop::at("redact:committed");

        // もう確定したので、この後の失敗は、消せなかったことにしない。表が残り、次の操作が続ける
        let _ = say(&mut conn, &mut after);
        #[cfg(test)]
        crate::stop::at("redact:said");
        let lines = after.lines();
        done.warnings = after.warnings;
        self.finish(&mut conn, what, &lines, done)
    }

    /// 片付けて、渡された文字列で確かめ直し、残りと、消えない所を示す
    fn finish(
        &self,
        conn: &mut Connection,
        what: &What,
        lines: &[Line],
        mut done: Redacted,
    ) -> Result<Redacted, ChangeError> {
        let left = self.clean_up(conn, self.wait, true);
        done.remaining = left.unwrap_or_else(|_| vec!["ocean".into()]);
        self.show_outside(conn, what, lines, &mut done)?;
        done.masked(conn, what.words())?;
        if let Some(words) = what.words() {
            let (left, foreign) = self.remains(conn, words)?;
            done.remaining.extend(left);
            for own in foreign {
                if !done.outside.contains(&own) {
                    done.outside.push(own);
                }
            }
        }
        #[cfg(test)]
        crate::stop::at("redact:done");
        done.outside.sort_by_key(|own| own.kind);
        done.remaining.sort();
        done.remaining.dedup();
        // まだ直せていない控えは、数えない
        let left = done.remaining.iter();
        let left = left.filter(|own| own.starts_with("backups/") && own.ends_with(".sqlite3"));
        done.backups = done.backups.saturating_sub(left.count() as u64);
        Ok(done)
    }
}

impl Store {
    fn search_index(
        &self,
        conn: &Connection,
        what: &What,
        own: &mut Redacted,
    ) -> Result<(), StoreError> {
        if let Some(words) = what.words() {
            let (found, whole) = self.indexed_originals(conn, words)?;
            // 送り直しでは、残したものに足す。同じ場所は、`show_outside` が1件にする
            own.indexed.extend(found);
            own.unsearched = !whole;
        }
        Ok(())
    }

    /// KBPから消えない所を並べる。当たる部分は伏せる
    fn show_outside(
        &self,
        conn: &Connection,
        what: &What,
        lines: &[Line],
        own: &mut Redacted,
    ) -> Result<(), StoreError> {
        let mut all = self.left_outside(conn, lines)?;
        let sources = own
            .sources
            .iter()
            .map(|own| (&own.0, own.1.try_into().ok()));
        let sources = sources.map(|own| (OutsideKind::Source, own));
        let quoted = own
            .quoted
            .iter()
            .map(|own| (OutsideKind::Original, (own, None)));
        for (kind, (column, at)) in sources.chain(quoted) {
            all.extend(source(conn, column).map(|place| Outside { kind, place, at }));
        }
        all.append(&mut own.indexed);
        if !own.loose.is_empty() || own.found.iter().any(|own| own.line.is_some()) {
            all.push(Outside {
                kind: OutsideKind::Original,
                place: original::RETIRED.into(),
                at: None,
            });
        }
        if let Some(words) = what.words() {
            all.iter_mut()
                .for_each(|own| own.place = words.erase(&own.place).0);
        }
        // 一つの会話で、いくつも書くことがある。抜粋の参照先が、索引でも当たることもある。新しい日時の1件にする
        all.sort_by_key(|own| (own.kind, std::cmp::Reverse(own.at)));
        let mut once = BTreeSet::new();
        all.retain(|own| once.insert((own.kind, own.place.clone())));
        // DBを失った後に、コミットまでしか分からなくなった場所は、パスのあるものがあれば要らない
        all.retain(|own| {
            let more = (OutsideKind::Original, format!("{}:", own.place));
            let next = once.range(more.clone()..).next();
            !own.place.starts_with("git:")
                || next.is_none_or(|own| own.0 != more.0 || !own.1.starts_with(&more.1))
        });
        own.outside = all;
        Ok(())
    }
}

/// 人が本人として、読む相手を人にして行っているか。一覧には、公開範囲によらず、すべての所が出るため
fn person(conn: &Connection, request: &Request) -> Result<(), ChangeError> {
    let caller = read_actors(conn)?.caller(request.given.named()?, request.checked)?;
    caller.person().map_err(|own| match own {
        Reason::NeedsPerson => Reason::RedactNeedsPerson,
        other => other,
    })?;
    match caller.named.reader {
        Reader::Human => Ok(()),
        _ => Err(Reason::RedactNeedsPerson.into()),
    }
}

/// 操作する人自身の、WMHのActorに結んでいない名前を消すと、だれも操作できなくなり得る
fn own_name(actors: &Actors, by: By, looked: &Looked) -> Result<(), ChangeError> {
    let By::Name(id) = by else {
        return Ok(());
    };
    let own = actors.all.get(&id).map(|own| &own.origin);
    let tied = matches!(
        own,
        Some(Origin::Kbp {
            linked: Some(_),
            ..
        })
    );
    match !tied && looked.hits.iter().any(|own| own.obj == Obj::actor(id)) {
        true => Err(Reason::OwnNameHit.into()),
        false => Ok(()),
    }
}

fn check(
    what: &What,
    reason: Option<&str>,
    looked: &Looked,
    done: &Redacted,
) -> Result<(), ChangeError> {
    if looked.is_empty() {
        return Ok(());
    }
    let count = done.found.iter().map(|own| own.count);
    let count: u64 = count.chain(done.loose.iter().map(|own| own.count)).sum();
    if let What::Words { words, count: seen } = what
        && *seen != Some(count)
        && (words.is_short() || seen.is_some())
    {
        return Err(ChangeError::Unconfirmed(count));
    }
    let held = |reason: &str| match what.words() {
        Some(words) => words.is_in(reason),
        None => {
            let copies = looked.copies.hits.iter();
            let copies = copies.filter_map(|own| own.spot.old.as_deref());
            let old = looked.hits.iter().map(|own| &*own.old).chain(copies);
            let mut old = old.map(str::trim);
            old.any(|own| !own.is_empty() && reason.contains(own))
        }
    };
    match reason.is_some_and(held) {
        true => Err(Reason::ReasonHoldsIt.into()),
        false => Ok(()),
    }
}

/// 文章、値、更新番号、変化、理由、控えの中で直す文章を書く。控えの後の記録に書く分を返す
fn erase_all(
    mut work: Work,
    request: &Request,
    looked: &Looked,
    (reason, words): (Option<&str>, Option<&Words>),
    who: Who,
) -> Result<(after::Redacted, after::Tightened), ChangeError> {
    let tx = work.tx;
    let (op, mut gone) = (request.op.to_string(), after::Redacted::new());
    let mut objs: BTreeMap<Obj, bool> = BTreeMap::new();
    for own in &looked.hits {
        if own.live {
            erase(tx, own.id, &own.body, own.erasures)?;
        }
        *objs.entry(own.obj).or_default() |= own.live;
        let of = match own.of.is_empty() {
            true => vec![own.obj],
            false => own.of.clone(),
        };
        let erasures = own.erasures.try_into().map_err(|_| broken())?;
        gone.insert(own.id, Gone { erasures, of });
        // 控えの中にだけあるものも、写しを持つ相手に知らせる
        match own.live || own.of.is_empty() {
            true => _ = tell(tx, request.op, own.obj, words)?,
            false => {
                for own in &own.of {
                    tell(tx, request.op, *own, words)?;
                }
            }
        }
    }
    for own in &looked.copies.tasks {
        copies::fix(tx, own)?;
    }
    let of = looked.copies.hits.iter().filter_map(|own| own.of);
    let of = of.chain(
        looked
            .copies
            .tasks
            .iter()
            .flat_map(|own| own.of.iter().copied()),
    );
    let here: BTreeSet<Obj> = copies::rows(tx)?.iter().map(|own| own.of).collect();
    for own in of.collect::<BTreeSet<_>>() {
        tell(tx, request.op, own, words)?;
        *objs.entry(own).or_default() |= here.contains(&own);
    }
    for (n, (obj, _)) in objs.iter().filter(|own| *own.1).enumerate() {
        if let Some(reason) = reason.filter(|_| obj.kind().is_own()) {
            let id = hashed_id(request.at, &format!("redact {op} {n}"));
            let sql = "INSERT INTO texts(id, obj, field, body, op_id) VALUES (?1, ?2, ?3, ?4, ?5)";
            let field = Field::Reason.name();
            write(
                tx,
                sql,
                (id.to_string(), obj.to_string(), field, reason, &op),
            )?;
        }
    }
    // 消す前に読んだ番号のまま、消した本文を書き戻せないようにする
    let live = objs.into_iter().filter(|own| own.1).map(|own| own.0);
    let live: Vec<Obj> = live.collect();
    // 型かパスが消えた文書の値を、登録から決め直す。厳しくなるだけで、`collection edit` と同じに伝える
    let mut registered = BTreeSet::new();
    for own in &live {
        match own.kind() {
            Kind::Collection => _ = registered.insert(own.id()),
            Kind::Document => {
                let sql = "SELECT collection FROM documents WHERE id = ?1";
                let key = [own.id().to_string()];
                registered.insert(tx.query_row(sql, key, |row| Ok(id(row, 0)))??);
            }
            _ => {}
        }
    }
    for own in registered {
        work.values.reread(&documents::readings(tx, own)?)?;
    }
    work.revised.moved(tx, live)?;
    work.settle(&[], &[], who)?;
    let (_, tightened) = work.values.record()?;
    let tasks = looked.hits.iter().map(|own| Task {
        text: own.id,
        erasures: own.erasures,
        body: Some(own.body.clone()),
    });
    add_tasks(tx, &tasks.collect::<Vec<_>>())?;
    Ok((gone, tightened))
}

/// 元の記録で消された抜粋の全体を消し、変化、持ち主の更新番号、控えの中で直す分を書く。記録に書く分と、知らせることを返す。空き領域と
/// 控えは、次の変更の操作が片付ける。回数は、記録にあるほかの操作のものより多くする。今のDBが古い写しに替わっていても、控えに勝つ
pub(crate) fn erase_excerpts(
    work: &mut Work,
    op: Ulid,
    all: &[Ulid],
    lines: &[Line],
) -> Result<(after::Redacted, Vec<Mark>), ChangeError> {
    let (tx, mut gone, mut told) = (work.tx, after::Redacted::new(), Vec::new());
    let mut tasks = Vec::new();
    for id in all {
        let sql = "SELECT body, erasures FROM texts WHERE id = ?1";
        let read = |row: &rusqlite::Row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?));
        let (body, now) = tx.query_row(sql, [id.to_string()], read)?;
        let noted = lines.iter().filter(|own| own.op != Some(op));
        let noted = noted.filter_map(|own| own.redacted.get(id));
        let most = noted.map(|own| own.erasures.into()).max().unwrap_or(0);
        let (body, erasures) = (whole(&body), now.max(most) + 1);
        let (obj, of) = (Obj::text(*id), owners(tx, *id)?);
        erase(tx, *id, &body, erasures)?;
        tell(tx, op, obj, None)?;
        let own = Gone {
            erasures: erasures.try_into().map_err(|_| broken())?,
            of: of.clone(),
        };
        gone.insert(*id, own);
        told.push((obj, of));
        tasks.push(Task {
            text: *id,
            erasures,
            body: Some(body),
        });
    }
    if !tasks.is_empty() {
        let objs = told.iter().map(|own| own.0).collect();
        work.revised.moved(tx, objs)?;
        add_tasks(tx, &tasks)?;
        clean::pack(tx)?;
    }
    Ok((gone, told))
}

/// 一つの文章を書き換え、その対象に変化を残したか、返事に挙げた操作の、入力の照合値を消す。文章を足さなかった
/// 操作の入力にも、同じ文章が入っていることがあるため
pub(crate) fn erase(
    conn: &Connection,
    id: Ulid,
    body: &str,
    erasures: i64,
) -> Result<(), StoreError> {
    let text = id.to_string();
    let sql = "UPDATE texts SET body = ?2, erasures = ?3 WHERE id = ?1";
    conn.execute(sql, (&text, body, erasures))?;
    let sql = "SELECT obj FROM texts WHERE id = ?1";
    let obj: String = conn.query_row(sql, [&text], |row| row.get(0))?;
    let obj = Obj::parse(&obj).ok_or_else(broken)?;
    let of = owners(conn, id)?;
    let sql = "UPDATE operations SET input = NULL WHERE input IS NOT NULL
                 AND op_id = (SELECT op_id FROM texts WHERE id = ?1)";
    conn.execute(sql, [&text])?;
    [obj]
        .iter()
        .chain(&of)
        .try_for_each(|own| forget_input(conn, *own))
}

/// `own` に変化を残したか、返事に挙げた操作の、入力の照合値を消す
fn forget_input(conn: &Connection, own: Obj) -> Result<(), StoreError> {
    let sql = "UPDATE operations SET input = NULL WHERE input IS NOT NULL AND (
                 op_id IN (SELECT op_id FROM events WHERE instr(obj, ?1) > 0)
                 OR instr(reply, ?1) > 0)";
    conn.execute(sql, [&own.id().to_string()])?;
    Ok(())
}

/// 別の値を持つ文章を持つ対象の、今の版
pub(crate) fn owners(conn: &Connection, text: Ulid) -> Result<Vec<Obj>, StoreError> {
    let all = holders(conn, text, None)?.into_iter();
    let mut all = all
        .map(|(kind, id, _)| current(conn, kind, id)?.ok_or_else(broken))
        .collect::<Result<Vec<_>, _>>()?;
    all.sort();
    all.dedup();
    Ok(all)
}

/// 控えの中で直す文章を足す。もうあれば、多く消した方を残す
fn add_tasks(tx: &Connection, all: &[Task]) -> Result<(), StoreError> {
    for own in all {
        let sql = "INSERT INTO erasing(text, erasures, body) VALUES (?1, ?2, ?3)
                   ON CONFLICT(text) DO UPDATE SET erasures = ?2, body = ?3 WHERE erasures < ?2";
        tx.execute(sql, (own.text.to_string(), own.erasures, &own.body))?;
    }
    Ok(())
}

/// 済んだ消去を、控えの後の記録に足す分に入れる。確定と同じ取引なので、足す前に止まっても、次の操作が足す
pub(crate) fn finished(tx: &Transaction, op: Ulid) -> Result<(), StoreError> {
    let own = Erasure::of(tx, op)?;
    let sql = "INSERT INTO unwritten(op_id, tightened, erased) VALUES (?1, '[]', ?2)
               ON CONFLICT(op_id) DO UPDATE SET erased = ?2";
    write(tx, sql, (op.to_string(), own.json().to_string()))
}

fn say(conn: &mut Connection, after: &mut After) -> Result<(), StoreError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    after.say_erased(&tx)?;
    Ok(tx.commit()?)
}

/// 控え `conn` を作った後に、控えのファイルの中で消した文章と、別の値を持つ文章なら、その持ち主
pub(crate) fn erased_since(conn: &Connection) -> Result<Vec<(Ulid, Vec<Obj>)>, StoreError> {
    let all = clean::tasks(conn, clean::ERASING)?.into_iter();
    all.map(|own| Ok((own.text, owners(conn, own.text)?)))
        .collect()
}

/// 消し始めたと記録にある文章と写しのファイルと、何回目の消去になるか
struct Begun {
    texts: BTreeMap<Ulid, i64>,
    copies: BTreeMap<String, i64>,
}

impl Begun {
    fn is_empty(&self) -> bool {
        self.texts.is_empty() && self.copies.is_empty()
    }

    fn is_in(&self, looked: &Looked) -> bool {
        let mut texts = looked.hits.iter().filter(|own| own.count > 0);
        let mut copies = looked.copies.hits.iter();
        texts.any(|own| self.texts.contains_key(&own.id))
            || copies.any(|own| self.copies.contains_key(&own.file))
    }
}

/// `op` が消し始めたもの
fn begun(lines: &[Line], op: Ulid) -> Begun {
    let own = || lines.iter().filter(|own| own.op == Some(op));
    let texts = own().flat_map(|own| &own.redacted);
    let copies = own().flat_map(|own| &own.copies);
    Begun {
        texts: texts.map(|(id, own)| (*id, own.erasures.into())).collect(),
        copies: copies
            .map(|own| (own.file.clone(), own.erasures.into()))
            .collect(),
    }
}

/// 消し始めたもののそれぞれの、今のDBでの回数が、足りているか。今のDBになければ `None`
fn reached(conn: &Connection, begun: &Begun) -> Result<Vec<Option<bool>>, StoreError> {
    let rows = copies::rows(conn)?;
    let copies = begun.copies.iter().map(|(file, to)| {
        let mut rows = rows.iter().filter(|own| own.file == *file);
        // 台帳に合うと認めないファイルの回数は、残らない
        rows.next()
            .filter(|_| *to > 0)
            .map(|own| own.erasures >= *to)
    });
    let copies: Vec<_> = copies.map(Ok).collect();
    let sql = "SELECT erasures >= ?2 FROM texts WHERE id = ?1";
    let all = begun.texts.iter().map(|(id, to)| {
        let own = conn.query_row(sql, (id.to_string(), to), |row| row.get(0));
        Ok(own.optional()?)
    });
    all.chain(copies).collect()
}

/// 控えの場所の控え `all` にある、文章ごとの、消した回数の最も大きいもの。控えは消した後に直すので、記録も失ったときに、
/// 消したことがここから分かる。壊れて開けないものは飛ばす
pub(crate) fn erased_in(store: &Store, all: &[Backup]) -> Result<after::Redacted, StoreError> {
    let mut sum = Later::default();
    for own in all {
        let conn = match store.open_backup(&own.path) {
            Err(error) if is_damage(&error) => continue,
            own => own?.0,
        };
        let sql = "SELECT id, erasures, NULL FROM texts WHERE erasures > 0";
        for own in clean::tasks(&conn, sql)? {
            let erasures = own.erasures.try_into().map_err(|_| broken())?;
            let own = [(
                own.text,
                Gone {
                    erasures,
                    of: Vec::new(),
                },
            )];
            sum.add(&BTreeMap::new(), &BTreeMap::new(), &own.into());
        }
    }
    Ok(sum.redacted)
}

/// 控えから戻した写しに、直した後も続ける片付けを入れる。`lines` は、使い続けている記録の行。`gone` は、記録と控えにある、
/// 消した文章
pub(crate) fn after_restore(
    store: &Store,
    tx: &Transaction,
    live: Option<&Connection>,
    lines: &[Line],
    gone: &after::Redacted,
) -> Result<(), StoreError> {
    let sql = "SELECT id, erasures, body FROM texts WHERE erasures > 0";
    let mut all = clean::tasks(tx, sql)?;
    if let Some(live) = live {
        all.extend(clean::tasks(live, clean::ERASING)?);
    }
    // 戻した内容にない文章は、消した後の本文が分からないので、全体を消す。今のDBが古い写しに替わっていれば、戻す前に残した
    // 控えにも、まだある
    let known = "SELECT 1 FROM texts WHERE id = ?1 AND erasures >= ?2";
    for (id, own) in gone {
        let has = |conn: &Connection, least| {
            let mut found = conn.prepare_cached(known)?;
            Ok::<_, StoreError>(found.exists((id.to_string(), least))?)
        };
        if live.map(|live| has(live, own.erasures)).transpose()? != Some(true) && !has(tx, 0)? {
            all.push(Task {
                text: *id,
                erasures: own.erasures.into(),
                body: None,
            });
        }
    }
    let copies = store.continue_copies(tx, live, lines)?;
    if all.is_empty() && !copies {
        return Ok(());
    }
    add_tasks(tx, &all)?;
    clean::begin(tx)
}

impl Redacted {
    /// 名前と旧い参照の、当たる部分を伏せる
    fn masked(&mut self, conn: &Connection, words: Option<&Words>) -> Result<(), StoreError> {
        if let Some(words) = words {
            for own in &mut self.loose {
                own.old = words.erase(&own.old).0;
            }
        }
        look::name(conn, words, &mut self.found)
    }

    /// `operations` に残す形と、`texts` に置く文字。ほかの操作の返事としても読める。消した文字列は残さない。参照は、当たる部分を伏せて
    /// 残す。索引で当たったGitの場所の文字は、発端と同じにIDで指し、後の消去で見つかるようにする。控えの後の記録に書く、コミットまでの
    /// 場所も並べる
    fn text(&self, request: &Request, words: Option<&Words>) -> (String, Vec<NewText>) {
        let kept = |own: &String| words.map_or_else(|| own.clone(), |words| kept(words, own));
        let sources = self.sources.iter().map(|own| (kept(&own.0), own.1));
        let found: Vec<_> = self.found.iter().map(Place::json).collect();
        let loose = self.loose.iter();
        let loose: Vec<_> = loose
            .map(|own| json!([own.old, own.line, own.count]))
            .collect();
        let mut texts = Vec::new();
        let mut word = |body| {
            let id = format!("redact place {} {}", request.op, texts.len());
            let (id, obj) = (hashed_id(request.at, &id), Obj::operation(request.op));
            let field = Field::Reference;
            texts.push(NewText {
                id,
                obj,
                field,
                body,
            });
            id
        };
        let indexed = self.indexed.iter().map(|own| {
            let place = kept(&own.place);
            let Some(to @ Ref::Git { .. }) = Ref::parse(&own.place) else {
                return json!([place, own.at, place]);
            };
            let place = Ref::parse(&place).unwrap_or(Ref::Unknown(place));
            let whole = kept(&to.whole().to_string());
            json!([place.map(&mut word).to_string(), own.at, whole])
        });
        let indexed: Vec<_> = indexed.collect();
        let own = json!({"found": found, "loose": loose, "erased": self.erased, "backups": self.backups,
            "elsewhere": self.elsewhere, "lost": self.lost,
            "sources": sources.collect::<Vec<_>>(),
            "quoted": self.quoted.iter().map(kept).collect::<Vec<_>>(), "indexed": indexed});
        let own = json!({"items": [], "settings": null, "redacted": own});
        (own.to_string(), texts)
    }

    fn read(conn: &Connection, own: &Value) -> Result<Self, StoreError> {
        let own = &own["redacted"];
        let read = || {
            let sources = own["sources"].as_array()?.iter();
            let loose = own["loose"].as_array()?.iter();
            let quoted = own["quoted"].as_array()?.iter();
            let indexed = own["indexed"].as_array()?.iter();
            Some(Self {
                indexed: indexed
                    .map(|own| {
                        let place = own[0].as_str()?;
                        // 控えから戻して、文字を失っていれば、コミットまで
                        let whole = || Some(own[2].as_str().unwrap_or(place).into());
                        Some(Outside {
                            kind: OutsideKind::Original,
                            place: source(conn, place).or_else(whole)?,
                            at: own[1].as_u64(),
                        })
                    })
                    .collect::<Option<_>>()?,
                quoted: quoted
                    .map(|own| Some(own.as_str()?.into()))
                    .collect::<Option<_>>()?,
                loose: loose
                    .map(|own| {
                        Some(Loose {
                            old: own[0].as_str()?.into(),
                            line: own[1].as_u64()?,
                            count: own[2].as_u64()?,
                        })
                    })
                    .collect::<Option<_>>()?,
                erased: own["erased"].as_bool()?,
                backups: own["backups"].as_u64()?,
                elsewhere: own["elsewhere"].as_bool()?,
                lost: own["lost"].as_bool()?,
                sources: sources
                    .map(|own| Some((own[0].as_str()?.into(), own[1].as_i64()?)))
                    .collect::<Option<_>>()?,
                ..Self::default()
            })
        };
        let read = read().ok_or_else(broken)?;
        Ok(Self {
            found: places(&own["found"])?,
            ..read
        })
    }
}

/// 残してよい形にした、列の形の参照。文章のIDは、そのまま
pub(crate) fn kept(words: &Words, column: &str) -> String {
    match Ulid::parse(column) {
        Some(_) => column.into(),
        None => words.erase(column).0,
    }
}

/// 発端の、今の書き方。文字の所が、もうなければ `None`。伏せて残したものでは、箇所とパスを除く
fn source(conn: &Connection, column: &str) -> Option<String> {
    if is_marked(column) {
        return Some(Ref::parse(column)?.whole().to_string());
    }
    Some(cited(conn, column).ok()?.map(|own| own.body).to_string())
}
