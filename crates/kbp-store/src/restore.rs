//! 控えから戻す（docs/detail.md 9章）。何をどこから直すかは、`kbp-rules` の `restore` が決める。
//!
//! 控えの写しを直し終えてから、今のDBへ一度に書き戻す。今のDBが読めなければ、そのファイルを
//! `backups/` へ移し、写しをDBの名前に変える。どこで止まっても、同じ操作を送り直せば続けられる。

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kbp_rules::actors::{self, Actor, Actors, By, Name, Named};
use kbp_rules::change::Request;
use kbp_rules::collection::{Back, Collection, restored};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::{Reason, Reject};
use kbp_rules::redact::whole as erased_whole;
use kbp_rules::restore::{Contents, Fix, Given, Gone, Later, Plan, Text, fix, plan, restorer};
use kbp_rules::visibility::{Reader, Scope};
use rusqlite::backup::{Backup as Copying, StepResult};
use rusqlite::types::Value as Cell;
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params_from_iter,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::after::{self, After, Done, Kept, Known, Tightened, known, unwritten, use_number};
use crate::backup::{Progress, UNFINISHED, damage, date, problems};
use crate::change::{Entry, Key, broken, by_kind, millis, read_actors, read_by, seen_text, write};
use crate::changes::position;
use crate::collection::carry;
use crate::config::sync_folder;
use crate::erasures::{self, Mark, mark_json};
use crate::error::is_damage;
use crate::lock::Lock;
use crate::redact;
use crate::revs::Revised;
use crate::schema::tables;
use crate::scopes::{self, Saved, Values, whole};
use crate::store::{
    BESIDE, Store, beside, configure, connect, damaged, exists, remove_database, remove_unfinished,
    set_journal_mode, unavailable,
};
use crate::value::read_scope;
use crate::{Backup, ChangeError, Position, StoreError, Warning, documents};

/// 一度に書き戻すページの数。すべて書き終えるまで、読む側には前の内容が見える
const PAGES: i32 = 64;

/// どの控えから戻すか
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which<'a> {
    /// 控えの場所にあるもの
    Id(Ulid),
    /// ほかの場所へ写した控えのファイル。絶対パスで渡す
    File(&'a Path),
}

/// 戻す前に示すこと
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub backup: Backup,
    /// 今のDBを読めるか。読めなければ、失われるものは分からない
    pub readable: bool,
    /// 今のDBのファイルがないか
    pub missing: bool,
    /// 失われる、KBPのもの
    pub lost: Vec<Obj>,
    /// 失われる設定：控えにないか、控えではまだ結んでいない担当と、自動処理の担当
    pub lost_actors: Vec<Obj>,
    /// 控えの値から、厳しくするもの
    pub tightened: Vec<Obj>,
    /// 控えの内容から、消した所を直す文章
    pub redacted: Vec<Ulid>,
    /// 当て直せない対象と文章。控えの後に厳しくしたことと消したことが、あっても元に戻る（KBP-34）
    pub unknown: Vec<Obj>,
    pub unknown_texts: Vec<Ulid>,
    pub carried: bool,
    /// 当て直す不可を、全体と、すべての型に当てる取り込み元の名前。厳しすぎることがある
    pub spread: Vec<String>,
}

/// 戻した結果
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    pub backup: Origin,
    /// 戻した後の位置
    pub position: Position,
    /// 番号を、前のDBから正確に引き継いだか。偽なら、飛ばした
    pub carried: bool,
    /// 控えの値から、厳しくしたKBPのものと、消した所を直した文章の数
    pub tightened: u64,
    pub redacted: u64,
    /// 当て直した不可を、全体と、すべての型に当てた取り込み元
    pub spread: Vec<Ulid>,
    /// `spread` の、戻した時点の名前。返事の行には、文字を残さない（KBP-21）
    pub names: Vec<String>,
    /// 戻す前の内容の控えか、読めなかったDBのファイルを移したフォルダ。DBがなかったなら `None`
    pub previous: Option<PathBuf>,
    /// 再送では、今のDBが読めないまま戻したことだけを知らせる
    pub warnings: Vec<Warning>,
}

/// 返事に出す、控え一つ
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub id: Ulid,
    pub at: Time,
    pub by: Option<By>,
    /// 名前だけの担当が作ったものなら、その名前。消去してあれば `None`
    pub by_name: Option<Name>,
    pub path: PathBuf,
    pub schema: u32,
    pub position: Position,
    pub objects: u64,
}

/// 控えか、今のDBの、ある時点の内容
struct Side {
    contents: Contents,
    rows: BTreeMap<Obj, Saved>,
    actors: Actors,
    known: Known,
    generation: Ulid,
    progress: Progress,
    unwritten: Later,
    /// 文章のIDと、中身を持つ
    collections: Vec<Collection<(Ulid, String)>>,
    /// 残っている操作。反映していない行があり得るときだけ読む
    done: Done,
}

impl Side {
    /// 取り込み元の登録。`erased` の文章は、全体を消したものとして読む
    fn registered(&self, erased: impl Fn(&Ulid) -> bool) -> Vec<Collection> {
        let text = |(id, own): (Ulid, String)| match erased(&id) {
            true => erased_whole(&own),
            false => own,
        };
        let all = self.collections.iter().cloned();
        all.map(|own| own.worded(text)).collect()
    }

    fn read(conn: &Connection) -> Result<Self, StoreError> {
        for table in tables() {
            if !conn.table_exists(None, table)? {
                return Err(damaged("あるはずの表がない"));
            }
        }
        let (rows, ledger) = whole(conn)?;
        let known = known(conn)?;
        let mut done = Done::new();
        if known.gap.is_some() {
            let mut found = conn.prepare("SELECT op_id FROM operations")?;
            let mut all = found.query([])?;
            while let Some(row) = all.next()? {
                done.insert(crate::change::id(row, 0)?);
            }
        }
        let mut texts = BTreeMap::new();
        let mut found = conn.prepare("SELECT id, erasures, body FROM texts")?;
        let mut all = found.query([])?;
        while let Some(row) = all.next()? {
            let body = row.get_ref(2)?.as_str().map_err(|_| broken())?;
            let own = Text {
                erasures: row.get(1)?,
                body: Sha256::digest(body).into(),
            };
            texts.insert(crate::change::id(row, 0)?, own);
        }
        let mut numbers = BTreeMap::new();
        let mut found = conn.prepare("SELECT key, last FROM numbers")?;
        let mut all = found.query([])?;
        while let Some(row) = all.next()? {
            numbers.insert(row.get(0)?, row.get(1)?);
        }
        Ok(Self {
            contents: Contents {
                numbers,
                ledger,
                texts,
                number: known.number,
            },
            rows,
            actors: read_actors(conn)?,
            generation: position(conn)?.generation,
            progress: Progress::read(conn)?,
            unwritten: unwritten(conn)?.unwrap_or_default(),
            collections: crate::collection::all_as(conn, |id, own| (id, own))?,
            known,
            done,
        })
    }
}

/// 戻す操作の名で「消した」と知らせた対象と、代わりに知らせた消去
type Told = (Vec<Mark>, Vec<Ulid>);

/// 判断と、戻すのに要るもの
struct Weighed {
    /// 控えの接続。ある一つの時点の内容が見え続ける
    conn: Connection,
    backup: Backup,
    held: Side,
    current: Option<Side>,
    kept: Kept,
    /// 記録の読める行と、控えの場所の控えにある、消した文章
    gone: after::Redacted,
    by: By,
    plan: Plan,
    collections: Vec<Back>,
    /// 控えにあるGitの文書の、戻した後の登録から決まる値
    documents: BTreeMap<Obj, Scope>,
}

impl Weighed {
    fn spread(&self) -> impl Iterator<Item = &Back> {
        self.collections.iter().filter(|own| own.spread)
    }
}

impl Store {
    /// 戻すと何が失われ、何を当て直せないかを調べる。鍵を取らず、何も変えない
    pub fn preview_restore(&self, request: &Request, which: Which) -> Result<Preview, ChangeError> {
        let current = self.current(self.deadline())?;
        let all = self.backups_in(&self.backups)?;
        let missing =
            current.is_none() && self.position().is_err_and(|own| own == StoreError::Missing);
        let own = self.weigh(request, request.given.named()?, which, current, &all)?;
        if own.kept.passed(request.op) {
            return Err(Reason::MayBeRestored.into());
        }
        let mut lost_actors = Vec::new();
        if let Some(now) = &own.current {
            let held = &own.held.actors;
            let changed = now.actors.all.values();
            // 最後に確かめた状態は、次に尋ねれば戻るので、失われたうちに入れない
            let same = |a: &Actor, b: &Actor| {
                Actor {
                    seen: a.seen,
                    ..b.clone()
                } == *a
            };
            let kept = |own: &&Actor| held.all.get(&own.id).is_some_and(|was| same(own, was));
            let changed = changed.filter(|own| !kept(own));
            lost_actors.extend(changed.map(|own| Obj::actor(own.id)));
            let automation = now
                .actors
                .automation
                .filter(|own| held.automation != Some(*own));
            lost_actors.extend(automation.map(Obj::actor));
            lost_actors.sort();
            lost_actors.dedup();
        }
        let ledger = &own.held.contents.ledger;
        let values = own.plan.values.iter();
        let tightened = values.filter(|(obj, to)| ledger.value(obj) != Some(&to.ours));
        Ok(Preview {
            spread: own.spread().map(|own| own.name.clone()).collect(),
            readable: own.current.is_some(),
            missing,
            lost_actors,
            tightened: tightened.map(|(obj, _)| *obj).collect(),
            redacted: own.plan.texts.keys().copied().collect(),
            backup: own.backup,
            lost: own.plan.lost,
            unknown: own.plan.unknown,
            unknown_texts: own.plan.unknown_texts,
            carried: own.plan.carried,
        })
    }

    /// 同じ操作で、もう戻してあれば、最初の返事。何も変えない。試すときも、済んだかが分かるようにする
    pub fn restored(
        &self,
        request: &Request,
        which: Which,
        accept_loss: bool,
    ) -> Result<Option<Restored>, ChangeError> {
        let (named, input) = (request.given.named()?, given(which, accept_loss)?);
        let readable = self.current(self.deadline())?.is_some();
        let all = self.backups_in(&self.backups)?;
        self.replayed(request, &named, &input, readable, &all)
    }

    /// 控えから戻す。人が本人として行う。`generation` は、新しい世代で、送り直しでも毎回新しく作る。
    ///
    /// 当て直せないものがあれば、`accept_loss` がない限り、何も変えずに断る（KBP-34）
    pub fn restore(
        &self,
        request: &Request,
        generation: Ulid,
        which: Which,
        accept_loss: bool,
    ) -> Result<Restored, ChangeError> {
        let named = request.given.named()?;
        let input = given(which, accept_loss)?;
        fs::create_dir_all(&self.folder)?;
        let deadline = self.deadline();
        let _lock = Lock::acquire(&self.folder.join("lock"), deadline)?;
        // 読めないDBには、書く接続を開かない
        if self.read_until(deadline, |tx| redact::is_left(tx)) == Ok(true) {
            self.keep_going(&mut self.open_to_write(deadline)?, Duration::ZERO)?;
        }
        let current = self.current(deadline)?;
        let all = self.backups_in(&self.backups)?;
        if let Some(own) = self.replayed(request, &named, &input, current.is_some(), &all)? {
            // 書き戻した後で止まっていれば、作りかけが残っている。消せなくても、もう戻し終えている
            let _ = remove_unfinished(&self.backups, UNFINISHED);
            return Ok(own);
        }
        let own = self.weigh(request, named.clone(), which, current, &all)?;
        if own.kept.passed(request.op) {
            return Err(Reason::MayBeRestored.into());
        }
        let Plan {
            unknown,
            unknown_texts,
            ..
        } = &own.plan;
        if !accept_loss && !(unknown.is_empty() && unknown_texts.is_empty()) {
            let person = named.reader == Reader::Human;
            return Err(Reject {
                refs: unknown.clone(),
                shown: unknown.iter().filter(|_| person).copied().collect(),
                ..Reason::CannotReapply.into()
            }
            .into());
        }
        let key = Key::new(request, &named, Some(own.by), &input);
        let new = self.backups.join(format!("{UNFINISHED}{generation}"));
        let mut mine = false;
        let done = self.carry_out(request, generation, &key, &own, (&new, &mut mine), deadline);
        if mine {
            // 残っても控えには見えず、次の控えのときに消える
            let _ = remove_database(&new);
        }
        let done = done?;
        // 控えを開いたままだと、直したものに入れ替えられない
        drop(own);
        let _ = self.after_restored(request);
        // もう戻したので、確かめられないだけの失敗を `busy` とは返さない
        match self.position() {
            Ok(found) if found.generation == generation => Ok(done),
            _ => Err(unavailable("戻したDBを確かめられない。もう戻せているかもしれない").into()),
        }
    }

    /// 済んだ消去の行を足し、消去の片付けを行う。済まなくても、もう戻し終えている
    fn after_restored(&self, request: &Request) -> Result<(), StoreError> {
        let mut conn = self.open_to_write(self.deadline())?;
        After::ready(&mut conn, self, request.op, request.at, false)?;
        self.keep_going(&mut conn, self.wait)
    }

    /// 今の内容を残し、`new` に直した写しを作り、DBの名前へ移す。`mine` は、`new` をここで作ったか
    fn carry_out(
        &self,
        request: &Request,
        generation: Ulid,
        key: &Key,
        own: &Weighed,
        (new, mine): (&Path, &mut bool),
        deadline: Instant,
    ) -> Result<Restored, ChangeError> {
        let (op, at) = (request.op, request.at);
        let (mut live, mut after, previous) = match &own.current {
            Some(_) => {
                let mut conn = self.open_to_write(deadline)?;
                let after = After::ready(&mut conn, self, op, at, true)?;
                if after.warnings.contains(&Warning::NoteFailed) {
                    return Err(Reason::RestoreNotNoted.into());
                }
                let made = self.back_up_before(request, generation, own.by, after.note())?;
                #[cfg(test)]
                crate::stop::at("restore:kept");
                (Some(conn), Some(after), Some(made.path))
            }
            None => {
                fs::create_dir_all(&self.backups)?;
                remove_unfinished(&self.backups, UNFINISHED)?;
                (None, None, self.aside(at)?)
            }
        };

        File::create_new(new)?;
        *mine = true;
        let mut conn = connect(new, OpenFlags::SQLITE_OPEN_READ_WRITE, deadline)?;
        // 落ちたら捨てるファイルなので、復旧用のジャーナルは要らない
        set_journal_mode(&conn, "memory")?;
        copy(&own.conn, &mut conn, "restore:copying")?;
        configure(&conn)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // 続きの番号の始まりと、世代は、記録を新しく始めるときにも使う
        let clear = "DELETE FROM backup; DELETE FROM unwritten; DELETE FROM positions;
                     DELETE FROM named_records;
                     DELETE FROM erasing; DELETE FROM copying; DELETE FROM unpacked;
                     UPDATE meta SET note_lost = 0, note_gap = NULL;";
        tx.execute_batch(clear)?;
        use_number(&tx, own.plan.floor)?;
        let sql = "UPDATE meta SET generation = ?1, floor = max(floor, ?2)";
        write(&tx, sql, (generation.to_string(), own.plan.floor))?;
        let held = &own.held.contents.numbers;
        for (key, last) in &own.plan.numbers {
            if held.get(key) != Some(last) {
                let sql = "INSERT INTO numbers(key, last) VALUES (?1, ?2)
                           ON CONFLICT(key) DO UPDATE SET last = excluded.last";
                write(&tx, sql, (key, last))?;
            }
        }
        if let Some(live) = &live {
            keep_copies(live, &tx)?;
        }
        // 控えの後に、活動を終えたと分かったことも引き継ぐ。時計が戻っていることもあるので、時刻によらない
        for own in own.current.iter().flat_map(|own| own.actors.all.values()) {
            if let Some((standing, at)) = own.seen {
                let sql = "UPDATE actors SET standing = ?2, checked_at = ?3
                           WHERE id = ?1 AND (?2 <> 'active' OR checked_at < ?3)";
                tx.execute(sql, (own.id.to_string(), standing.name(), millis(at)?))?;
            }
        }
        let (tightened, redacted, erased) = self.fix(&tx, op, at, own, live.as_ref())?;
        let (told, covers) = redacted.1;

        let mut alone = own.plan.alone.clone();
        alone.extend(carry(&tx, op, at, &own.collections)?);

        let after = match &mut after {
            Some(after) => after,
            None => after.insert(After::resume(&tx, self, op, at, own.kept.read.clone())?),
        };
        // 控えに残っていた、前に書けなかった分も、ここで書く
        let mut noted = own.held.unwritten.clone();
        noted.add(&Tightened::new(), &alone, &erased);
        if !after.append(&tx, Some(op), noted, known(&tx)?.number)? {
            return Err(Reason::RestoreNotNoted.into());
        }
        #[cfg(test)]
        crate::stop::at("restore:noted");
        let mut done = Restored {
            backup: (&own.backup).into(),
            position: position(&tx)?,
            carried: own.plan.carried,
            tightened,
            redacted: redacted.0,
            spread: own.spread().map(|own| own.id).collect(),
            names: Vec::new(),
            previous,
            warnings: live
                .is_none()
                .then_some(Warning::RestoredUnread)
                .into_iter()
                .collect(),
        };
        let entry = Entry {
            op,
            operation: request.operation.name(),
            key: Some(key),
            by: Some(own.by),
            channel: Some(request.channel),
            source: request.source.as_ref(),
            at: millis(at)?,
        };
        let mut reply: Value = serde_json::from_str(&done.text()).map_err(|_| broken())?;
        // 消したことをほかで知らせてあっても、この操作の消し始めた行を、済んだものと分かるようにする
        let erases = !(told.is_empty() && erased.is_empty());
        if erases {
            let covers = covers.iter().map(Ulid::to_string).collect::<Vec<_>>();
            (reply["told"], reply["covers"]) =
                (told.iter().map(mark_json).collect(), covers.into());
        }
        entry.write_text(&tx, &reply.to_string())?;
        if erases {
            redact::finished(&tx, op)?;
        }
        redact::after_restore(self, &tx, live.as_ref(), own.kept.lines(), &own.gone)?;
        done.names = crate::collection::names_at(&tx, &done.spread, op)?;
        tx.commit()?;
        if !problems(&conn, &own.backup)?.is_empty() {
            return Err(unavailable("控えを直した写しが壊れている").into());
        }
        done.warnings.append(&mut after.warnings);
        match &mut live {
            Some(live) => {
                #[cfg(test)]
                crate::stop::at("restore:ready");
                copy(&conn, live, "restore:writing")?;
                #[cfg(test)]
                crate::stop::at("restore:written");
            }
            None => {
                set_journal_mode(&conn, "wal")?;
                conn.close().map_err(|(_, error)| error)?;
                File::options().write(true).open(new)?.sync_all()?;
                #[cfg(test)]
                crate::stop::at("restore:ready");
                self.replace(new, done.previous.as_deref())?;
            }
        }
        Ok(done)
    }

    /// 写しの中の値と文章を、決めたとおりに直し、変化に残す。`live` は、今のDB。
    /// 控えの値から厳しくなったKBPのものと、直した文章の数と、戻す操作で知らせたことと、全体を消した文章を返す
    fn fix(
        &self,
        tx: &Transaction,
        op: Ulid,
        at: Time,
        own: &Weighed,
        live: Option<&Connection>,
    ) -> Result<(u64, (u64, Told), after::Redacted), ChangeError> {
        let mut values = Values::new(tx, op.to_string(), millis(at)?);
        let current = own.current.as_ref().map(|own| &own.rows);
        let held = own.held.rows.clone();
        values.restore(held, current, &own.plan.values, &own.documents)?;

        let (mut fixed, mut erased) = (Vec::new(), after::Redacted::new());
        let noted = |id| own.gone.get(id).map_or(0, |own: &Gone| own.erasures.into());
        for (own, fix) in &own.plan.texts {
            let id = own.to_string();
            let read = |conn: &Connection| {
                let sql = "SELECT body, erasures FROM texts WHERE id = ?1";
                conn.query_row(sql, [&id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })
            };
            let held = read(tx)?;
            let now = live.and_then(|live| read(live).optional().transpose());
            let (body, erasures) = match (fix, now.transpose()?) {
                (Fix::Current, now) => now.ok_or_else(broken)?,
                // どちらで消した回数よりも、記録よりも、多くする。残りまで消したことが、次に戻すときも分かる
                (Fix::Erase, now) => {
                    let most = held.1.max(now.map_or(0, |own| own.1)).max(noted(own));
                    (erased_whole(&held.0), most + 1)
                }
            };
            if body == held.0 && erasures <= held.1 {
                continue;
            }
            let of = redact::owners(tx, *own)?;
            let obj = text_of(tx, *own)?.ok_or_else(broken)?;
            if *fix == Fix::Erase {
                let of = if of.is_empty() { vec![obj] } else { of.clone() };
                let erasures = erasures.try_into().map_err(|_| broken())?;
                erased.insert(*own, Gone { erasures, of });
            }
            fixed.push((obj, of));
            redact::erase(tx, *own, &body, erasures)?;
        }
        let mut objs: Vec<Obj> = fixed.iter().map(|own| own.0).collect();
        let count = objs.len() as u64;
        let copies = self.settle_copies(tx, live, own.kept.lines())?;
        fixed.extend(copies.into_iter().map(|own| (own, Vec::new())));
        let told = tell_erased(tx, op, own, live, fixed, &mut objs)?;
        tell_shut(tx, op, own, live)?;
        // 番号は、もう引き継いである。失われた分の番号とも、重ならない。控えのファイルをもう直してあるものも、
        // 控えの番号のままでは、消す前に読んだ番号で書き戻せるので、上げる
        let all = values.own().into_iter().chain(objs).collect();
        Revised::default().settle(tx, &op.to_string(), all)?;
        let (changed, _) = values.record()?;
        Ok((changed.len() as u64, (count, told), erased))
    }

    /// 読めなかったDBのファイルを `aside` へ移し、`new` をDBの名前に変える。
    ///
    /// 本体を先に移す。WALを先に移すと、途中で止まったときに、残った古い本体が、読める今のDBに見える
    fn replace(&self, new: &Path, aside: Option<&Path>) -> Result<(), StoreError> {
        if let Some(aside) = aside {
            fs::create_dir(aside)?;
            for end in [""].into_iter().chain(BESIDE) {
                let from = beside(&self.db, end);
                let name = from.file_name().ok_or_else(broken)?;
                match fs::rename(&from, aside.join(name)) {
                    Err(error) if error.kind() != ErrorKind::NotFound => {
                        // 本体を動かせなければ、フォルダは空のまま。消せなくても、元の失敗を伝える
                        let _ = fs::remove_dir(aside);
                        return Err(error.into());
                    }
                    _ => {}
                }
                #[cfg(test)]
                if end.is_empty() {
                    crate::stop::at("restore:aside");
                }
            }
            sync_folder(aside)?;
            sync_folder(&self.folder)?;
        }
        #[cfg(test)]
        crate::stop::at("restore:cleared");
        // 鍵を取らない操作が、間にファイルを置いたかもしれない
        if self.check_files() != Err(StoreError::Missing) {
            return Err(unavailable("戻している間に、DBのファイルが置かれた"));
        }
        fs::rename(new, &self.db)?;
        sync_folder(&self.folder)?;
        #[cfg(test)]
        crate::stop::at("restore:placed");
        Ok(())
    }

    /// 読めなかったDBのファイルを移す、まだないフォルダ。移すものがなければ `None`
    fn aside(&self, at: Time) -> Result<Option<PathBuf>, StoreError> {
        let mut any = false;
        for end in [""].into_iter().chain(BESIDE) {
            any |= exists(&beside(&self.db, end))?;
        }
        if !any {
            return Ok(None);
        }
        let local = (self.local)(at);
        let (hour, minute) = local.clock();
        let first = format!("broken-{}-{hour:02}{minute:02}", date(local));
        let mut to = self.backups.join(&first);
        for again in 2.. {
            if !exists(&to)? {
                break;
            }
            to = self.backups.join(format!("{first}-{again}"));
        }
        Ok(Some(to))
    }

    /// 今のDBの内容。ないか、壊れていれば `None`。ほかの理由（形が新しい、OSが開かせない、メモリが
    /// 足りないなど）で読めないなら、誤りとして返す。読めるDBを、壊れたものとして移さないため
    fn current(&self, deadline: Instant) -> Result<Option<Side>, StoreError> {
        let read = self.read_until(deadline, |tx| match damage(tx)?.is_empty() {
            true => Side::read(tx),
            false => Err(damaged("SQLiteの検査で、壊れていると分かった")),
        });
        match read {
            Ok(own) => Ok(Some(own)),
            Err(StoreError::Missing | StoreError::Damaged(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// 控えを開いて確かめ、何をどこから直すかを決める。何も変えない。`all` は、控えの場所にある控え
    fn weigh(
        &self,
        request: &Request,
        named: Named,
        which: Which,
        current: Option<Side>,
        all: &[Backup],
    ) -> Result<Weighed, ChangeError> {
        // 開けない控えを飛ばすと、先に進んだ控えや、記録を指す控えを見落とす。壊れたものは、待っても読めないので飛ばす
        let mut unread = self.backup_reads()?.into_iter().filter_map(Result::err);
        if unread.any(|error| !is_damage(&error)) {
            return Err(StoreError::Busy.into());
        }
        let path = match which {
            Which::Id(id) => all.iter().find(|own| own.id == id).map(|own| &*own.path),
            Which::File(path) => Some(path).filter(|path| path.is_absolute() && path.is_file()),
        };
        let path = path.ok_or(Reason::BackupNotFound)?;
        let (conn, backup) = self.open_backup(path).map_err(not_whole)?;
        if !problems(&conn, &backup).map_err(not_whole)?.is_empty() {
            return Err(Reason::BackupBroken.into());
        }
        let held = Side::read(&conn).map_err(not_whole)?;
        let actors = current.as_ref().map(|own| &own.actors);
        let by = restorer(actors, &held.actors, named, request)?;

        let note = current.as_ref().map(|own| own.known.note.as_ref());
        let kept = Kept::find(self, note, all)?;
        let later = backup.note.as_ref();
        let later = later.and_then(|note| kept.later(note, held.known.gap, &held.done));
        // 今のDBも読めなければ、使える記録でなくても、読める行を当てる。それで確かめられたことにはしない
        let rest = later.is_none() && current.is_none();
        let rest = rest.then(|| kept.rest(backup.note.as_ref(), held.known.gap));
        let partial = rest.is_some() || held.known.gap == Some(1);
        let later = later.or(rest);
        // 同じ世代の中では、何も減らない。控えにあるものが今のDBになければ、今のDBの方が古い
        let erased = redact::erased_in(self, all)?;
        let times = |all: &after::Redacted, id: &Ulid| all.get(id).map_or(0, |own| own.erasures);
        let seen = current.as_ref().map(|own| {
            let (now, then) = (&own.contents, &held.contents);
            let older = own.generation == held.generation
                && !(then
                    .ledger
                    .keys()
                    .all(|obj| now.ledger.value(obj).is_some())
                    && then.texts.keys().all(|id| now.texts.contains_key(id)));
            // 始め直した記録には、前の行がない。手元に残る控えからも、古いことに気づける
            let outrun = all.iter().any(|new| new.progress.outruns(&own.progress));
            // 控えは、消した後に直してある。今のDBの方が少なければ、消す前の写しに替わっている
            let mut texts = own.contents.texts.iter();
            let outrun = outrun || texts.any(|(id, own)| times(&erased, id) > own.erasures);
            let note = own.known.note.as_ref();
            let noted = note.map(|note| kept.unseen(note, own.known.gap, &own.done, outrun));
            let (noted, doubtful) = noted.unwrap_or((outrun.then(Later::default), outrun));
            (noted.or_else(|| older.then(Later::default)), doubtful)
        });
        let (mut unseen, doubtful) = seen.unwrap_or_default();
        let none = Tightened::new();
        if let Some(own) = &mut unseen {
            own.add(&none, &none, &erased);
        }
        let unwritten = current.as_ref().map(|own| own.unwritten.tightened.clone());
        let mut noted = Later::default();
        for own in later.iter().chain(&unseen) {
            noted.add(&own.tightened, &own.alone, &own.redacted);
        }
        let all_noted = [&noted.tightened, &noted.alone].map(|own| own.iter());
        let mut denied = Tightened::new();
        for (obj, own) in all_noted.into_iter().flatten() {
            let sum = denied.entry(*obj).or_insert(Scope::OPEN);
            *sum = sum.combine(own);
        }
        // 消した文字のある登録から決めると、足す行で戻り、値も緩む。今のDBが古ければ、今のDBの登録も同じ
        let mut gone = kept.sum();
        gone.add(&none, &none, &erased);
        let gone = gone.redacted;
        let late = |id: &Ulid| unseen.as_ref().map_or(0, |own| times(&own.redacted, id));
        let texts = current.as_ref().map(|own| &own.contents.texts);
        let fixed = |id: &Ulid| {
            let own = held.contents.texts.get(id)?;
            fix(
                own,
                texts.and_then(|all| all.get(id)),
                late(id),
                times(&gone, id),
            )
        };
        let registered = held.registered(|id| fixed(id).is_some());
        let now = current.as_ref().map(|own| {
            let known = |id: &Ulid| own.contents.texts.get(id).map_or(0, |own| own.erasures);
            own.registered(|id| late(id) > known(id))
        });
        let old = unseen.is_some();
        let collections = restored(&registered, now.as_deref(), &denied, old);
        let mut documents = BTreeMap::new();
        for (obj, of, path) in documents::all(&conn).map_err(not_whole)? {
            let new = collections.iter().find(|own| own.id == of);
            let new = new.and_then(|own| own.new.as_ref());
            let own = new.or(registered.iter().find(|own| own.id == of));
            let settings = &own.ok_or_else(broken)?.settings;
            let path = path.filter(|own| fixed(own).is_none());
            documents.insert(obj, documents::value(&conn, settings, path)?);
        }
        let limits = all.iter().map(|own| own.limit);
        let limits = limits.chain(current.as_ref().map(|own| own.known.limit));
        let given = Given {
            backup: held.contents.clone(),
            current: current.as_ref().map(|own| own.contents.clone()),
            later,
            redacted: gone.clone(),
            // 記録を始め直す前の行は、もう分からない
            partial,
            unseen,
            doubtful,
            documents: documents.clone(),
            unwritten: unwritten.unwrap_or_default(),
            limit: limits.fold(backup.limit.max(kept.limit), u64::max),
            made: backup.at,
            now: request.at,
        };
        Ok(Weighed {
            plan: plan(&given)?,
            collections,
            documents,
            conn,
            backup,
            held,
            current,
            kept,
            gone,
            by,
        })
    }

    /// 同じ操作の、最初の返事。別の控えに戻すと、今のDBからは消えるので、控えの場所の控えも見る
    fn replayed(
        &self,
        request: &Request,
        named: &Named,
        input: &Value,
        readable: bool,
        all: &[Backup],
    ) -> Result<Option<Restored>, ChangeError> {
        let find = |conn: &Connection| -> Result<Option<Restored>, ChangeError> {
            let actors = read_actors(conn)?;
            let Ok(caller) = actors.caller(named.clone(), request.checked) else {
                return Ok(None);
            };
            let key = Key::new(request, named, Some(caller.by), input);
            let text = seen_text(conn, request.op, &key)?;
            let read = |text: String| Restored::read(&text, &actors).ok_or_else(broken);
            let mut found = text.map(read).transpose()?;
            if let Some(own) = &mut found {
                own.names = crate::collection::names_at(conn, &own.spread, request.op)?;
            }
            Ok(found)
        };
        if readable && let Some(own) = self.read_until(self.deadline(), |tx| find(tx))? {
            return Ok(Some(own));
        }
        for own in all {
            let found = self.open_backup(&own.path).map_err(ChangeError::from);
            match found.and_then(|(conn, _)| find(&conn)) {
                Ok(None) => {}
                // 壊れた控えが一つあっても、ほかの控えからは戻せるようにする
                Err(ChangeError::Store(_)) => {}
                found => return found,
            }
        }
        Ok(None)
    }
}

/// 同じ内容の送り直しかを比べる、入力
fn given(which: Which, accept_loss: bool) -> Result<Value, Reason> {
    let (id, file) = match which {
        Which::Id(id) => (Some(id.to_string()), None),
        Which::File(path) => (None, Some(path.to_str().ok_or(Reason::BackupNotFound)?)),
    };
    Ok(json!({"backup": id, "place": file, "accept_loss": accept_loss}))
}

/// 文章の対象。文章がなければ `None`
fn text_of(tx: &Transaction, id: Ulid) -> Result<Option<Obj>, StoreError> {
    let sql = "SELECT obj FROM texts WHERE id = ?1";
    let mut found = tx.prepare_cached(sql)?;
    let own: Option<String> = found
        .query_row([id.to_string()], |row| row.get(0))
        .optional()?;
    own.map(|own| Obj::parse(&own).ok_or_else(broken))
        .transpose()
}

/// 控えの後に消したことを、変化に足す（約束5章）。済んだ記録があれば元の操作で、なければ戻す操作の名で。戻す操作で
/// 知らせた対象と、代わりに知らせた消去を返す。新しく知らせた対象は、`changed` にも足す
fn tell_erased(
    tx: &Transaction,
    op: Ulid,
    own: &Weighed,
    live: Option<&Connection>,
    mut rest: Vec<Mark>,
    changed: &mut Vec<Obj>,
) -> Result<Told, StoreError> {
    let lines = own.kept.lines();
    let all = erasures::known(live, lines)?;
    let heir = [by_kind(own.by).to_owned(), own.by.id().to_string()];
    let told = erasures::carry(tx, live, &all, &heir, &own.gone)?;
    let mut covers = Vec::new();
    // 今のDBが新しいと分かっていれば、そこに記録のない消去は、確定していない
    let unsure = live.is_none() || !own.plan.carried;
    let from = own.backup.note.as_ref().map_or(0, |own| own.n);
    let later = lines
        .iter()
        .filter(|own| unsure && own.n > from)
        .filter(|own| !(own.redacted.is_empty() && own.copies.is_empty()));
    for (line, gone) in later.filter_map(|own| Some((own, own.op?))) {
        if all.contains_key(&gone) || all.values().any(|own| own.covers().any(|own| own == gone)) {
            continue;
        }
        covers.push(gone);
        for (id, own) in &line.redacted {
            match text_of(tx, *id)? {
                Some(obj) => rest.push((obj, own.of.clone())),
                None => rest.extend(own.of.iter().map(|own| (*own, Vec::new()))),
            }
        }
    }
    let copied = redact::copied_since(&own.conn)?.into_iter();
    rest.extend(copied.map(|own| (own, Vec::new())));
    // 控えのファイルを直した後で、記録も失っていることがある
    for (id, of) in redact::erased_since(&own.conn)? {
        rest.push((text_of(tx, id)?.ok_or_else(broken)?, of));
    }
    rest.retain(|own| !told.contains(&own.0));
    for (obj, of) in &rest {
        for own in erasures::shown(tx, *obj, of)? {
            if !told.contains(&own) {
                erasures::tell(tx, op, own, None)?;
            }
        }
    }
    changed.extend(told.into_iter().chain(rest.iter().map(|own| own.0)));
    Ok((rest, covers))
}

/// 控えの後に厳しくしたもののうち、戻した内容にないものを、公開範囲の変化に足す（約束5章）。戻した内容からは分からず、写しを持つ製品が、
/// 送り続けるため。今のDBが新しいと分かっていて、人が緩め直してあれば、足さない
fn tell_shut(
    tx: &Transaction,
    op: Ulid,
    own: &Weighed,
    live: Option<&Connection>,
) -> Result<(), StoreError> {
    let mut all = Tightened::new();
    let mut add = |obj: Obj, denied: &Scope| {
        if *denied == Scope::OPEN {
            return;
        }
        let sum = all.entry(obj).or_insert(Scope::OPEN);
        *sum = sum.combine(denied);
    };
    for line in own.kept.lines() {
        line.tightened.iter().for_each(|own| add(*own.0, own.1));
        // 今のDBを読めずに戻すと、戻した後の値の全部が入る。`external` は、初めから `none` のものと見分けられないので、数えない
        for (obj, denied) in &line.alone {
            let ai = denied.ai.clone();
            add(*obj, &Scope { ai, ..Scope::OPEN });
        }
    }
    if let Some(live) = live {
        let sql = "SELECT key, before, after FROM scope_changes WHERE key GLOB 'kbp:*'";
        let mut found = live.prepare(sql)?;
        let mut rows = found.query([])?;
        while let Some(row) = rows.next()? {
            let own = |at| Ok::<_, StoreError>(read_scope(&row.get::<_, String>(at)?));
            let (before, after) = own(1)?.zip(own(2)?).ok_or_else(broken)?;
            let obj = Obj::parse(&row.get::<_, String>(0)?).ok_or_else(broken)?;
            add(obj, &after.denied_since(&before));
        }
    }
    let told = |conn: &Connection, obj: Obj| -> Result<bool, StoreError> {
        let sql = "SELECT 1 FROM events WHERE kind = 'visibility' AND obj = ?1";
        Ok(conn.prepare_cached(sql)?.exists([obj.to_string()])?)
    };
    let kinds = [Kind::Knowledge, Kind::Proposal, Kind::Source, Kind::Entry];
    for (obj, denied) in all {
        if !kinds.contains(&obj.kind()) || scopes::value(tx, obj)?.is_some() || told(tx, obj)? {
            continue;
        }
        let tells = match live.filter(|_| own.plan.carried) {
            None => true,
            Some(now) => match scopes::value(now, obj)? {
                Some(now) => now.loosest(&denied) != Scope::OPEN,
                // 前に戻したときに失われた。そのときに決めたとおりにする
                None => told(now, obj)?,
            },
        };
        if tells {
            let sql = "INSERT INTO events(kind, obj, op_id) VALUES ('visibility', ?1, ?2)";
            write(tx, sql, [obj.to_string(), op.to_string()])?;
        }
    }
    Ok(())
}

/// ほかの場所へ写したことを、今のDBから引き継ぐ。戻しても、写したファイルは残っている
fn keep_copies(from: &Connection, to: &Transaction) -> Result<(), StoreError> {
    let sql = "SELECT op_id, kind, place, name, done, at, generation, who, sha256 FROM copies";
    let mut found = from.prepare(sql)?;
    let mut rows = found.query([])?;
    while let Some(row) = rows.next()? {
        let own = (0..9).map(|at| row.get::<_, Cell>(at));
        let own = own.collect::<Result<Vec<_>, _>>()?;
        let sql = "UPDATE copies SET done = max(done, ?2), sha256 = coalesce(sha256, ?3)
                   WHERE op_id = ?1";
        if to.execute(sql, [&own[0], &own[4], &own[8]])? == 0 {
            let sql =
                "INSERT INTO copies(op_id, kind, place, name, done, at, generation, who, sha256)
                       VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)";
            write(to, sql, params_from_iter(own))?;
        }
    }
    Ok(())
}

/// 控えの中身の誤りは、控えが壊れているとして断る
fn not_whole(error: StoreError) -> ChangeError {
    match error {
        StoreError::Damaged(_) => Reason::BackupBroken.into(),
        other => other.into(),
    }
}

/// `from` の内容の全部を、一つの取引で `to` に写す。確定するまで、`to` を読む側には前の内容が見える
///
/// `_point` は、写している途中で止める試験のためのもの
pub(crate) fn copy(from: &Connection, to: &mut Connection, _point: &str) -> Result<(), StoreError> {
    let copying = Copying::new(from, to)?;
    loop {
        match copying.step(PAGES)? {
            StepResult::Done => return Ok(()),
            StepResult::More => {
                #[cfg(test)]
                crate::stop::at(_point);
            }
            _ => return Err(StoreError::Busy),
        }
    }
}

impl From<&Backup> for Origin {
    fn from(own: &Backup) -> Self {
        Self {
            id: own.id,
            at: own.at,
            by: own.by,
            by_name: own.by_name.clone(),
            path: own.path.clone(),
            schema: own.schema,
            position: own.position,
            objects: own.objects,
        }
    }
}

impl Restored {
    /// `operations` に残す形。ほかの操作の返事としても読める
    fn text(&self) -> String {
        let own = &self.backup;
        let by = own.by.map(|by| (by_kind(by), by.id().to_string()));
        let origin = json!({"id": own.id.to_string(), "at": own.at.0, "by": by, "path": own.path,
            "schema": own.schema, "position": own.position.to_string(), "objects": own.objects});
        let restored = json!({"backup": origin, "position": self.position.to_string(),
            "carried": self.carried, "tightened": self.tightened, "redacted": self.redacted,
            "previous": self.previous,
            "spread": self.spread.iter().map(Ulid::to_string).collect::<Vec<_>>(),
            "unread": self.warnings.contains(&Warning::RestoredUnread)});
        json!({"items": [], "settings": null, "restored": restored}).to_string()
    }

    /// 名前は残していないので、`actors` から引く
    fn read(text: &str, actors: &Actors) -> Option<Self> {
        let all: Value = serde_json::from_str(text).ok()?;
        let (all, own) = (&all["restored"], &all["restored"]["backup"]);
        let by = match own["by"].is_null() {
            true => None,
            false => Some(read_by(
                own["by"][0].as_str()?,
                Ulid::parse(own["by"][1].as_str()?)?,
            )?),
        };
        let maker = by.and_then(|by| actors.all.get(&by.id()));
        let by_name = maker.and_then(|own| match &own.origin {
            actors::Origin::Kbp { name, .. } => name.clone(),
            actors::Origin::Wmh => None,
        });
        Some(Self {
            backup: Origin {
                id: Ulid::parse(own["id"].as_str()?)?,
                at: Time(own["at"].as_u64()?),
                by,
                by_name,
                path: own["path"].as_str()?.into(),
                schema: own["schema"].as_u64()?.try_into().ok()?,
                position: Position::parse(own["position"].as_str()?)?,
                objects: own["objects"].as_u64()?,
            },
            position: Position::parse(all["position"].as_str()?)?,
            carried: all["carried"].as_bool()?,
            tightened: all["tightened"].as_u64()?,
            redacted: all["redacted"].as_u64()?,
            names: Vec::new(),
            previous: all["previous"].as_str().map(PathBuf::from),
            spread: {
                let all = all["spread"].as_array()?.iter();
                all.map(|own| Ulid::parse(own.as_str()?))
                    .collect::<Option<_>>()?
            },
            warnings: all["unread"]
                .as_bool()?
                .then_some(Warning::RestoredUnread)
                .into_iter()
                .collect(),
        })
    }
}
