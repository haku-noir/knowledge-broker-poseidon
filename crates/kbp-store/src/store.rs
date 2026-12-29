//! DBの場所と、作り方、開き方。

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::AtomicBool};
use std::time::{Duration, Instant};

use kbp_rules::actors::{ActorKind, Actors, By, Caller, Standing};
use kbp_rules::backup::Local;
use kbp_rules::change::{Change, EventKind, Operation, Outcome, Request, State};
use kbp_rules::collection::Collection;
use kbp_rules::decision::Adoption;
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::knowledge;
use kbp_rules::mark::Marked;
use kbp_rules::material::Current;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::{self, Edge};
use kbp_rules::reason::Reason;
use kbp_rules::refs::Ref;
use kbp_rules::review::Recorded;
use kbp_rules::scope::Pointed;
use kbp_rules::setup::First;
use kbp_rules::visibility::{Ai, Conversation, Ledger, Scope};
use kbp_rules::written::{Basis, New, Written};
use rusqlite::config::DbConfig;
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::after::{After, Entry, Redacted, Tightened};
use crate::asked::Who;
use crate::change::{Key, Work, apply, millis, read_actors, seen};
use crate::changes::{Changes, Position, changes, position};
use crate::config::{CosmosFile, DataRoot, MAX_WAIT, Space, sync_folder};
use crate::lock::Lock;
use crate::material;
use crate::records::Looked;
use crate::revs::{Counter, next_number};
use crate::schema::schema;
use crate::scopes::{self, Reading, Reads, Reread};
use crate::{ChangeError, Done, Reply, SCHEMA_VERSION, Settings, StoreError, View, Warning};

/// SQLiteのファイルの先頭に書く、KBPの原本だという印（`KBPd`）。
/// 形の版は、同じ先頭の `user_version` にも書く。どちらも、形の版が変わっても動かさない
pub(crate) const APPLICATION_ID: i32 = 0x4b42_5064;

/// DBのファイルの名前
const DB: &str = "kbp.sqlite3";
/// 作っている途中のDBの名前の、世代の前の部分
const UNFINISHED: &str = "kbp.sqlite3.init-";

/// 変更を決めるときに読めるもの。どれも、変更と同じ取引の中の、一つの時点の内容
pub struct Now<'a> {
    pub actors: Actors,
    pub caller: Caller,
    pub(crate) tx: &'a Transaction<'a>,
    pub(crate) op: Ulid,
    pub(crate) at: Time,
    /// 写しのファイルがある所（`ocean/`）
    pub(crate) folder: &'a Path,
    /// エージェントが書くものの発端が、会話のTurnなら、そのTurn
    origin: Vec<Basis>,
}

/// 発端が会話のTurnなら、そのTurn。会話の全体や、ほかのものなら `None`
fn turns(source: &Ref) -> Result<Option<Basis>, Reason> {
    match source.basis() {
        Err(own @ Reason::TooManyTurns) => Err(own),
        Err(_) => Ok(None),
        Ok(own) => {
            let first = |own: &Basis| own.first().map(|own| own.kind());
            Ok(own.filter(|own| first(own) == Some(Kind::Turn)))
        }
    }
}

impl Now<'_> {
    /// 元の中の、公開範囲の値の分かるものと、今の値
    pub fn known(&self, own: &Basis) -> Result<BTreeMap<Obj, Scope>, StoreError> {
        scopes::known(self.tx, own)
    }

    /// エージェントが明示した元と根拠だけを、従来の検査に通した後に確かめる。発端は含めない
    pub fn check_sources<'b>(
        &self,
        refs: impl IntoIterator<Item = &'b Ref>,
    ) -> Result<(), ChangeError> {
        if self.caller.kind == ActorKind::Agent {
            let view = self.view();
            for to in refs {
                if !view.hides(to)? && view.pending_ref(to)? {
                    return Err(Reason::SourceUnknown.into());
                }
            }
        }
        Ok(())
    }

    /// エージェントが書くときの、会話の値。もう分かっている、発端のTurnの値も合わせる。代理の記録では使わない
    pub fn talk(&self, own: Option<Conversation>) -> Result<Option<Conversation>, StoreError> {
        let mut now = Ai::OPEN;
        for own in &self.origin {
            for value in self.known(own)?.values() {
                now = now.combine(&value.ai);
            }
        }
        Ok(own.map(|own| own.with(&now)))
    }

    /// これから書くものの値。`Change::Create` で書くものと、同じ計算をする
    pub fn written(&self, new: &BTreeMap<Obj, New>) -> Result<BTreeMap<Obj, Written>, ChangeError> {
        scopes::values(self.tx, new)
    }

    /// 改訂する資料の、今の版。資料がなければ `None`
    pub fn material(&self, id: Ulid) -> Result<Option<Current>, StoreError> {
        material::current(self.tx, id)
    }

    /// 知識の今の状態。知識がなければ `None`
    pub fn knowledge(&self, id: Ulid) -> Result<Option<knowledge::Current>, StoreError> {
        crate::knowledge::current(self.tx, id)
    }

    /// 知識の次の版の番号。版を作るときだけに求める。番号を使い切っても、ほかの変更はできる
    pub fn next_version(&self, id: Ulid) -> Result<u64, StoreError> {
        next_number(self.tx, Counter::Version(Kind::Knowledge, id))
    }

    /// 操作する人に見える、投入の今の状態と、投入を送れるか。投入がなければ `None`
    pub fn entry(&self, id: Ulid) -> Result<Option<(State, bool)>, StoreError> {
        let obj = Obj::entry(id);
        let Some(value) = scopes::value(self.tx, obj)? else {
            return Ok(None);
        };
        let view = self.view();
        let state = view.handling((obj, &value))?.state;
        Ok(Some((state, view.readable(&value))))
    }

    /// 直すか取り下げる変更案の、今の状態。変更案がなければ `None`
    pub fn proposal(&self, id: Ulid) -> Result<Option<proposal::Current>, StoreError> {
        crate::proposal::current(&self.view(), id)
    }

    /// 確かめる代理の記録。判断がなければ `None`
    pub fn recorded(&self, record: Ulid) -> Result<Option<Recorded>, StoreError> {
        crate::review::recorded(&self.view(), record)
    }

    /// 印を付けるか消す知識。なければ `None`
    pub fn marked(&self, id: Ulid) -> Result<Option<Marked>, StoreError> {
        self.view().marked(id)
    }

    /// 公開範囲を変える対象。ないか、失われていれば `None`
    pub fn pointed(
        &self,
        kind: Kind,
        id: Ulid,
        version: Option<u64>,
    ) -> Result<Option<Pointed>, StoreError> {
        crate::visible::pointed(&self.view(), kind, id, version)
    }

    /// 今ある前提、一般化、置き換え
    pub fn edges(&self) -> Result<Vec<Edge>, StoreError> {
        crate::knowledge::edges(self.tx)
    }

    /// 採用を決めるときに読むもの。変更案がなければ `None`
    pub fn adoption(&self, id: Ulid, looked: &Looked) -> Result<Option<Adoption>, StoreError> {
        crate::proposal::adoption(&self.view().with(looked), id)
    }

    /// [`Self::adoption`] と同じ。変更案は、同じ操作でこれから保存するもの
    pub fn adopting(
        &self,
        now: proposal::Current,
        saved: proposal::Version,
        looked: &Looked,
    ) -> Result<Adoption, StoreError> {
        crate::proposal::adopting(&self.view().with(looked), now, saved)
    }

    /// 変更案の次の版の番号
    pub fn next_proposal(&self, id: Ulid) -> Result<u64, StoreError> {
        next_number(self.tx, Counter::Version(Kind::Proposal, id))
    }

    /// 取り込み元の登録のすべて
    pub fn collections(&self) -> Result<Vec<Collection>, StoreError> {
        crate::collection::all(self.tx)
    }

    /// 操作する人が読む相手として、同じ取引の中を読む
    pub fn view(&self) -> View<'_> {
        let mut view = View::new(self.tx, &self.caller.named.reader);
        view.folder = Some(self.folder);
        view
    }

    /// `roots` が変わったときに、値が変わり得るもの全部の台帳。何が変わるかを、先に調べるのに使う
    pub fn ledger(&self, roots: &[Obj]) -> Result<Ledger<Obj>, StoreError> {
        scopes::ledger(self.tx, roots)
    }
}

/// 一つの領域の保存先。作っただけでは、何も開かない
#[derive(Debug, Clone)]
pub struct Store {
    pub(crate) space: Space,
    pub(crate) folder: PathBuf,
    pub(crate) db: PathBuf,
    pub(crate) backups: PathBuf,
    /// この呼び出しで、確認待ちのために返さなかったものがあるか
    pub pending_scope: Arc<AtomicBool>,
    pub pending_excerpt: Arc<AtomicBool>,
    pub(crate) wait: Duration,
    pub(crate) keep_days: u32,
    pub(crate) local: fn(Time) -> Local,
}

/// 確定の前に、控えの後の記録へ書くこと
#[derive(Default)]
pub(crate) struct Noted {
    pub(crate) tightened: Tightened,
    pub(crate) redacted: Redacted,
}

impl From<Tightened> for Noted {
    fn from(tightened: Tightened) -> Self {
        let redacted = Redacted::new();
        Self {
            tightened,
            redacted,
        }
    }
}

impl Store {
    /// `local` は、時刻を、PCの時刻の暦の日時に直すもの。控えの日と月を数えるのに使う
    pub fn new(
        root: &DataRoot,
        space: &Space,
        settings: &Settings,
        local: fn(Time) -> Local,
    ) -> Self {
        let folder = root.path().join(space.name()).join("ocean");
        Self {
            space: space.clone(),
            db: folder.join(DB),
            backups: folder.join("backups"),
            folder,
            pending_scope: Arc::default(),
            pending_excerpt: Arc::default(),
            wait: settings.lock_wait.min(MAX_WAIT),
            keep_days: settings.backup_keep_days,
            local,
        }
    }

    /// DBを作り、最初の人も一緒に保存する。`generation` は最初の世代、`settings` は、
    /// 先に `claim_data_root` が `cosmos.toml` にしたこと。
    ///
    /// DBがもうあるときは、同じ操作の再送なら最初の返事を返し、ほかは `AlreadyExists` で断る
    pub fn init(
        &self,
        generation: Ulid,
        ids: &mut dyn FnMut() -> Ulid,
        request: &Request,
        input: &Value,
        first: &First,
        settings: CosmosFile,
    ) -> Result<Done, ChangeError> {
        let named = request.given.named()?;
        named.for_init()?;
        let key = Key::new(request, &named, None, input);
        fs::create_dir_all(&self.folder)?;
        let deadline = self.deadline();
        let _lock = Lock::acquire(&self.folder.join("lock"), deadline)?;
        #[cfg(test)]
        crate::stop::at("init:locked");
        match self.read_until(deadline, |tx| seen(tx, request.op, &key)) {
            // 戻す途中で止まったのに、空のDBを作ってしまうのを防ぐ
            Err(ChangeError::Store(StoreError::Missing)) => match fs::read_dir(&self.backups) {
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                left => {
                    if left?.next().is_some() {
                        return Err(Reason::BackupsLeft.into());
                    }
                }
            },
            Err(error) => return Err(error),
            Ok(None) => return Err(StoreError::AlreadyExists.into()),
            Ok(Some(reply)) => return Ok(Done::Replayed(reply)),
        }
        let (by, outcome) = kbp_rules::setup::init(ids, request, first)?;
        remove_unfinished(&self.folder, UNFINISHED)?;
        self.create(&generation.to_string(), deadline, |tx| {
            let who = Who::default();
            apply(tx, request, &key, by, who, outcome, Some(settings)).map(|(reply, _)| reply)
        })
        .map(Done::Applied)
        .inspect_err(|_| {
            // 残っても次の `init` が消すので、元の失敗を伝える
            let _ = remove_unfinished(&self.folder, UNFINISHED);
        })
    }

    /// 一つの変更。鍵と書き込みの権利を取り、`decide` が今の状態から決めた結果を、全部
    /// 保存するか、何も保存しない（KBP-4）。同じ操作の再送には、`decide` を呼ばずに
    /// 最初の返事を返す（KBP-5）。
    ///
    /// `input` は、入力の内容。発端、経路、会話の値、秘密ではないと確かめた印、WMHで確かめた
    /// 種別は、送り直すときに変わり得るので入れない。
    ///
    /// `dry_run` なら、同じように決めて当て、返事を作るが、確定しない
    pub fn change<E: Into<ChangeError>>(
        &self,
        request: &Request,
        input: &Value,
        decide: impl FnOnce(&Now) -> Result<Outcome, E>,
    ) -> Result<Done, ChangeError> {
        let named = request.given.named()?;
        let work = |tx: &Transaction| {
            let mut actors = read_actors(tx)?;
            let caller = actors.caller(named, request.checked)?;
            let (by, key) = (
                caller.by,
                Key::new(request, &caller.named, Some(caller.by), input),
            );
            let reader = caller.named.reader.clone();
            let view = View::new(tx, &reader);
            if let Some(mut reply) = seen(tx, request.op, &key)? {
                if request.operation != Operation::Visibility {
                    view.cite(&mut reply)?;
                }
                return Ok((Done::Replayed(reply), Tightened::new()));
            }
            let mut outcome = actors.begin(&caller, request)?;
            // 人が書いたものと、自動処理が書いたものは、発端が変わっても引き継がない
            let source = request.source.as_ref();
            let source = source.filter(|_| caller.kind == ActorKind::Agent);
            let source = source.map(|own| own.clone().map(|own| own.body));
            let origin = source.as_ref().map(turns).transpose()?.flatten();
            // 発端を渡しても、書いている会話のTurnは結ぶ。渡すのは、書き手が選ぶため
            let during = request.during.clone();
            let during = during.filter(|_| caller.kind == ActorKind::Agent);
            let during = during.map_or(Ok(None), |own| turns(&own?));
            let more = during.as_ref().ok().cloned().flatten();
            let origin: Vec<Basis> = origin.into_iter().chain(more).collect();
            let mut who = Who {
                origin: origin.clone(),
                author: Some(actors.automation.map_or(by, By::Wmh)),
                agent: caller.kind == ActorKind::Agent,
                itself: caller.is_person_itself(),
            };
            let now = Now {
                actors,
                caller,
                tx,
                op: request.op,
                at: request.at,
                folder: &self.folder,
                origin,
            };
            let decided = decide(&now).map_err(|own| view.told(own.into(), input))?;
            outcome.changes.extend(decided.changes);
            outcome.items.extend(decided.items);
            outcome.stricter.extend(decided.stricter);
            outcome.left.extend(decided.left);
            // 本人の判断を代わりに残したものも、引き継がない
            let proxy = |own: &Change| matches!(own, Change::Decide(own) if own.decided.is_some());
            if outcome.changes.iter().any(proxy) {
                who.origin.clear();
            } else {
                during?;
            }
            #[cfg(test)]
            crate::stop::at("change:decided");
            let done = apply(tx, request, &key, by, who, outcome, None);
            let (mut reply, tightened) = done.map_err(|own| view.told(own, input))?;
            // 送れるかは、変わる前の値で、もう決めてある
            if request.operation != Operation::Visibility {
                view.cite(&mut reply)?;
            }
            Ok((Done::Applied(reply), tightened))
        };
        let (done, warnings) = match request.dry_run {
            true => (self.tried(work)?, Vec::new()),
            false => self.locked(request.op, request.at, true, work)?,
        };
        Ok(match done {
            Done::Applied(reply) => Done::Applied(Reply { warnings, ..reply }),
            Done::Replayed(reply) => Done::Replayed(Reply { warnings, ..reply }),
        })
    }

    /// 相手の記録を、これまでに読んだ回数。相手に尋ねる前に控え、[`Reading`] に入れて返す
    pub fn reads(&self, all: &[Obj]) -> Result<BTreeMap<Obj, Reads>, StoreError> {
        self.read_until(self.deadline(), |tx| {
            let generation = position(tx)?.generation;
            let read = |obj: &Obj| {
                let count = scopes::reads(tx, *obj)?;
                Ok((*obj, Reads { generation, count }))
            };
            all.iter().map(read).collect()
        })
    }

    /// 相手の記録を読み直した値を保存し、元にしたすべてへ伝える。見直しの印と「元に戻す」変更案も、ほかの操作と同じにそろえる。
    ///
    /// 尋ねる前に控えた回数から進んでいた対象は、間に別の読み取りが入ったか、控えから戻したので、何も変えずに
    /// [`Reread::again`] で返す。回数を控える所から、尋ね直す。時刻は、順番を決めるのに使わない。
    ///
    /// 人やエージェントの操作ではないので、操作した人は、自動処理の担当か、「いない」になる。
    /// 値が一つも変わらなければ、回数と、確かめた日時だけを新しくし、操作としては残さない。
    ///
    /// 相手が控えから戻ったかは、対象ごとに、覚えている世代と [`Reading::seen`] から決める。
    /// 戻っていれば、厳しくなる向きだけを取り込む
    pub fn reread(&self, op: Ulid, at: Time, read: &[Reading]) -> Result<Reread, ChangeError> {
        let ((changed, again), warnings) = self.locked(op, at, false, |tx| {
            let mut work = Work::new(tx, op, at)?;
            let again = work.values.reread(read)?;
            let (changed, tightened) = work.reread(&[])?;
            Ok(((changed, again), tightened))
        })?;
        Ok(Reread {
            changed,
            again,
            warnings,
        })
    }

    /// 鍵を取って、書く接続を開く。`dry_run` なら、閉じるときも、DBのファイルを変えない
    pub(crate) fn hold(&self, dry_run: bool) -> Result<(Lock, Connection), StoreError> {
        if !exists(&self.folder)? {
            return Err(StoreError::Missing);
        }
        let deadline = self.deadline();
        let lock = Lock::acquire(&self.folder.join("lock"), deadline)?;
        #[cfg(test)]
        crate::stop::at("change:locked");
        let conn = self.open_to_write(deadline)?;
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, dry_run)?;
        Ok((lock, conn))
    }

    /// `work` を行い、確定せずに取り消す。控えも、控えの後の記録も、作らない
    pub(crate) fn tried<T>(
        &self,
        work: impl FnOnce(&Transaction) -> Result<(T, Tightened), ChangeError>,
    ) -> Result<T, ChangeError> {
        let (_lock, mut conn) = self.hold(true)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (done, _) = work(&tx)?;
        tx.rollback()?;
        Ok(done)
    }

    /// 鍵と書き込みの権利を取って `work` を行い、確定する。`work` が断れば、DBには何も残さない。
    ///
    /// 先に、記録を使えるようにし、その日の最初の変更なら控えを作る。`work` が厳しくした分と、消した文章と、使ってよい番号の上限は、
    /// 確定の前に、控えの後の記録へ書く。`tidies` なら、前の消去の片付けが残っていれば、続きを行う。読む操作が行う
    /// 読み直しでは、待つ時間が短いので行わない
    pub(crate) fn locked<T, N: Into<Noted>>(
        &self,
        op: Ulid,
        at: Time,
        tidies: bool,
        work: impl FnOnce(&Transaction) -> Result<(T, N), ChangeError>,
    ) -> Result<(T, Vec<Warning>), ChangeError> {
        let (_lock, mut conn) = self.hold(false)?;
        if tidies {
            self.keep_going(&mut conn, Duration::ZERO)?;
        }
        let due = self.backup_due(at);
        let mut after = After::ready(&mut conn, self, op, at, due)?;
        if due && self.back_up_today(op, at, after.note()).is_err() {
            after.warnings.push(Warning::BackupFailed);
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        #[cfg(test)]
        crate::stop::at("change:begun");
        let (done, noted) = work(&tx)?;
        let noted: Noted = noted.into();
        #[cfg(test)]
        crate::stop::at("change:applied");
        let own = Entry {
            op,
            tightened: noted.tightened,
            redacted: noted.redacted,
            copies: BTreeSet::new(),
        };
        after.settle(&tx, Some(own))?;
        after.told(&tx)?;
        let warnings = after.warnings;
        tx.commit()?;
        #[cfg(test)]
        crate::stop::at("change:committed");
        Ok((done, warnings))
    }

    /// 鍵と書き込みの権利を取って `work` を行い、確定する。控えも、控えの後の記録も作らないので、KBPのものの値と、番号を変えない
    /// ことだけに使う
    pub(crate) fn light<T>(
        &self,
        work: impl FnOnce(&Transaction) -> Result<T, ChangeError>,
    ) -> Result<T, ChangeError> {
        let (_lock, mut conn) = self.hold(false)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let done = work(&tx)?;
        #[cfg(test)]
        crate::stop::at("light:applied");
        tx.commit()?;
        Ok(done)
    }

    /// 鍵とDBを待つ上限を、`wait` までに縮めたもの
    #[must_use]
    pub fn within(&self, wait: Duration) -> Self {
        Self {
            wait: self.wait.min(wait),
            ..self.clone()
        }
    }

    /// 担当の一覧
    pub fn actors(&self) -> Result<Actors, StoreError> {
        self.read_until(self.deadline(), |tx| read_actors(tx))
    }

    /// 覚えているWMHのActorの、状態と日時を新しくする。操作にも変化にも残さず、更新番号も動かさない。
    ///
    /// `before` は、尋ねる前に覚えていたもの。変わっていれば、間にほかの操作が確かめたので、`active` は書かない。
    /// どちらの答えが新しいかは分からず、書くと、終えたことを忘れるかもしれないため。日時の前後は比べない
    pub fn saw(
        &self,
        id: Ulid,
        before: (Standing, Time),
        standing: Standing,
        at: Time,
    ) -> Result<(), StoreError> {
        let (_lock, conn) = self.hold(false)?;
        let sql = "UPDATE actors SET standing = ?2, checked_at = ?3
                   WHERE id = ?1 AND home = 'wmh'
                     AND (?2 <> 'active' OR (checked_at = ?4 AND standing = ?5))";
        let row = (
            id.to_string(),
            standing.name(),
            millis(at)?,
            millis(before.1)?,
            before.0.name(),
        );
        conn.execute(sql, row)?;
        Ok(())
    }

    /// 今の位置。全体を読む前に取っておくと、読んでいる間の変化を落とさない
    pub fn position(&self) -> Result<Position, StoreError> {
        self.read_until(self.deadline(), |tx| position(tx))
    }

    /// `after` の後の変化。`kinds` にない種類は返さないが、返す位置はその先まで進む
    pub fn changes(
        &self,
        after: Position,
        kinds: &[EventKind],
        limit: NonZeroU32,
    ) -> Result<Changes, ChangeError> {
        self.read_until(self.deadline(), |tx| changes(tx, after, kinds, limit))
    }

    pub(crate) fn deadline(&self) -> Instant {
        Instant::now() + self.wait
    }

    /// 一つの時点の内容を読む。鍵は取らない。
    ///
    /// DBの本体、WAL、ジャーナルは、どんな形のDBでも変えない。先頭を見て、
    /// 知らない形なら開かない。開くときも読むだけの接続にし、閉じるときにWALを反映しない
    pub(crate) fn read_until<T, E: From<StoreError>>(
        &self,
        deadline: Instant,
        read: impl FnOnce(&Transaction) -> Result<T, E>,
    ) -> Result<T, E> {
        self.check_files()?;
        let mut conn = connect(
            &self.db,
            OpenFlags::SQLITE_OPEN_READ_ONLY,
            reading(deadline),
        )?;
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
            .map_err(StoreError::from)?;
        let tx = conn.transaction().map_err(StoreError::from)?;
        // 新しい形にした変更が、まだWALにだけあることもある
        check_form(&tx, &self.space)?;
        read(&tx)
    }

    /// 書く接続を開く。鍵を持って呼ぶ。形を確かめ終わるまでは、読むときと同じく何も変えない
    pub(crate) fn open_to_write(&self, deadline: Instant) -> Result<Connection, StoreError> {
        self.check_files()?;
        let conn = connect(&self.db, OpenFlags::SQLITE_OPEN_READ_WRITE, deadline)?;
        let keep_wal = |on| conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, on);
        keep_wal(true)?;
        check_form(&conn, &self.space)?;
        configure(&conn)?;
        keep_wal(false)?;
        Ok(conn)
    }

    /// 開く前に、ファイルだけを見て確かめる
    pub(crate) fn check_files(&self) -> Result<(), StoreError> {
        let beside = |end| exists(&self.folder.join(format!("{DB}{end}")));
        // 本体より先に見る。後に見ると、間にほかのプロセスがDBを作って開いたときに、残り物と見誤る
        // 空のジャーナルには、戻すものがない
        let journal = self.folder.join(format!("{DB}-journal"));
        let journal = match settled(|| fs::metadata(&journal)) {
            Err(error) if error.kind() == ErrorKind::NotFound => false,
            found => found?.len() > 0,
        };
        let wal = beside("-wal")?;
        let header = read_header(&self.db)?;
        if header.is_empty() {
            // 本体が空のまま開くと、SQLiteは、残っているWALを消す
            return Err(if journal || wal {
                damaged("DBの本体がなく、書き込み途中のファイルだけが残っている")
            } else {
                StoreError::Missing
            });
        }
        // 形が新しければ、途中で止まっていても、壊れたものとはみなさない
        match check_header(&header) {
            Err(error @ StoreError::NewerSchema { .. }) => Err(error),
            _ if journal => Err(damaged("書き込みの途中で止まったままになっている")),
            checked => checked,
        }
    }

    /// 別の名前で最後まで作ってから、DBの名前に変える。途中で落ちても、DBの名前では何も残らない
    fn create<T>(
        &self,
        generation: &str,
        deadline: Instant,
        fill: impl FnOnce(&Transaction) -> Result<T, ChangeError>,
    ) -> Result<T, ChangeError> {
        let unfinished = self.folder.join(format!("{UNFINISHED}{generation}"));
        File::create_new(&unfinished)?;
        #[cfg(test)]
        crate::stop::at("init:created");
        let mut conn = connect(&unfinished, OpenFlags::SQLITE_OPEN_READ_WRITE, deadline)?;
        configure(&conn)?;
        // 落ちたら捨てるファイルなので、復旧用のジャーナルは要らない
        set_journal_mode(&conn, "memory")?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.pragma_update(None, "application_id", APPLICATION_ID)?;
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.execute_batch(&schema())?;
        tx.execute(
            "INSERT INTO meta(one, space, schema_version, generation) VALUES (1, ?1, ?2, ?3)",
            (self.space.name(), SCHEMA_VERSION, generation),
        )?;
        crate::matching::fill(&tx)?;
        let filled = fill(&tx)?;
        #[cfg(test)]
        crate::stop::at("init:written");
        tx.commit()?;
        #[cfg(test)]
        crate::stop::at("init:committed");
        set_journal_mode(&conn, "wal")?;
        #[cfg(test)]
        crate::stop::at("init:wal");
        conn.close().map_err(|(_, error)| error)?;

        check_header(&read_header(&unfinished)?)?;
        File::options().write(true).open(&unfinished)?.sync_all()?;
        #[cfg(test)]
        crate::stop::at("init:ready");
        // 鍵を取らない操作が、作っている間にファイルを置いたかもしれない
        if self.check_files() != Err(StoreError::Missing) {
            return Err(unavailable("作っている間に、DBのファイルが置かれた").into());
        }
        #[cfg(test)]
        crate::stop::at("init:checked");
        fs::rename(&unfinished, &self.db)?;
        sync_folder(&self.folder)?;
        #[cfg(test)]
        crate::stop::at("init:placed");
        // もう置いたので、確かめられないだけの失敗を `busy` とは返さない
        match self.position() {
            Ok(found) if found.generation.to_string() == generation => Ok(filled),
            Ok(_) => Err(unavailable("作ったDBに、別のDBの内容が混ざった").into()),
            Err(_) => {
                Err(unavailable("作ったDBを確かめられない。もう作れているかもしれない").into())
            }
        }
    }
}

/// SQLiteが、DBの隣に作るファイルの名前の終わり
pub(crate) const BESIDE: [&str; 3] = ["-journal", "-wal", "-shm"];

/// 途中で落ちたときに残した、`start` にIDを付けた名前のDBを消す。鍵を持って呼ぶ
pub(crate) fn remove_unfinished(folder: &Path, start: &str) -> Result<(), StoreError> {
    for entry in fs::read_dir(folder)? {
        let name = entry?.file_name();
        let id = name.to_str().and_then(|name| name.strip_prefix(start));
        let path = folder.join(&name);
        if id.and_then(Ulid::parse).is_some() && is_unfinished(&path)? {
            remove_database(&path)?;
        }
    }
    Ok(())
}

/// KBPが作りかけたDBだと分かるか。まだ何も届いていないか、KBPの印がある
pub(crate) fn is_unfinished(path: &Path) -> Result<bool, StoreError> {
    let header = read_header(path)?;
    Ok(header.iter().all(|b| *b == 0) || check_mark(&header).is_ok())
}

/// 作りかけのDBを、隣のファイルと一緒に消す。途中で止まっても見分けられるように、本体は最後に消す
pub(crate) fn remove_database(path: &Path) -> io::Result<()> {
    for end in BESIDE.into_iter().chain([""]) {
        match fs::remove_file(beside(path, end)) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn beside(path: &Path, end: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(end);
    name.into()
}

/// `from` から決まるID。送り直しても、同じ時刻なら同じになる
pub(crate) fn hashed_id(at: Time, from: &str) -> Ulid {
    let low = Sha256::digest(from)[..10]
        .iter()
        .fold(0, |sum, b| sum << 8 | u128::from(*b));
    Ulid::from_bits(u128::from(at.0 & 0xffff_ffff_ffff) << 80 | low)
}

pub(crate) fn unavailable(why: &str) -> StoreError {
    StoreError::Unavailable(why.into())
}

/// 中身の誤り。控えから戻すときは、これだけを「今のDBが読めない」とみなす
pub(crate) fn damaged(why: &str) -> StoreError {
    StoreError::Damaged(why.into())
}

/// ファイルを見る。Windowsでは、ほかのプロセスがDBを閉じて、隣のファイルを消している間に触れると、少しの間
/// だけ、アクセスを断られる。使えない場所とみなさないように、短い間、見直す
pub(crate) fn settled<T>(look: impl Fn() -> io::Result<T>) -> io::Result<T> {
    let end = Instant::now() + Duration::from_millis(500);
    loop {
        match look() {
            Err(error)
                if cfg!(windows)
                    && error.kind() == ErrorKind::PermissionDenied
                    && Instant::now() < end =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            other => return other,
        }
    }
}

pub(crate) fn exists(path: &Path) -> Result<bool, StoreError> {
    Ok(settled(|| fs::exists(path))?)
}

/// SQLiteのファイルの先頭の100バイト。ファイルがなければ空
pub(crate) fn read_header(path: &Path) -> Result<Vec<u8>, StoreError> {
    let mut header = Vec::new();
    match settled(|| File::open(path)) {
        Ok(file) => {
            let read = file.take(100).read_to_end(&mut header);
            read.map_err(|_| damaged("先頭を読み取れない"))?
        }
        Err(error) if error.kind() == ErrorKind::NotFound => 0,
        Err(error) => return Err(error.into()),
    };
    Ok(header)
}

/// 先頭だけを見て、KBPの、扱える形のDBかを確かめる
pub(crate) fn check_mark(header: &[u8]) -> Result<(), StoreError> {
    let number = |at: usize| {
        let bytes = header.get(at..at + 4)?.try_into().ok()?;
        Some(i32::from_be_bytes(bytes))
    };
    if header.len() < 100
        || !header.starts_with(b"SQLite format 3\0")
        || number(68) != Some(APPLICATION_ID)
    {
        return Err(damaged("KBPのDBではない"));
    }
    check_version(number(60).unwrap_or_default().into())
}

/// 原本は、WALも使っている。読み方と書き方の版の2がWAL
fn check_header(header: &[u8]) -> Result<(), StoreError> {
    check_mark(header)?;
    match header[18..20] == [2, 2] {
        true => Ok(()),
        false => Err(damaged("DBがWALを使っていない")),
    }
}

fn check_version(found: i64) -> Result<(), StoreError> {
    let known = SCHEMA_VERSION;
    match found.cmp(&known.into()) {
        std::cmp::Ordering::Equal => Ok(()),
        std::cmp::Ordering::Greater => Err(StoreError::NewerSchema { found, known }),
        std::cmp::Ordering::Less => Err(damaged("DBの形の版が正しくない")),
    }
}

/// 開いた後に、WALも含めた今の内容で確かめる
pub(crate) fn check_form(conn: &Connection, space: &Space) -> Result<(), StoreError> {
    let pragma = |name| conn.pragma_query_value(None, name, |r| r.get::<_, i64>(0));
    if pragma("application_id")? != i64::from(APPLICATION_ID) {
        return Err(damaged("KBPのDBではない"));
    }
    check_version(pragma("user_version")?)?;
    let rows = conn
        .prepare("SELECT one, space, schema_version, generation FROM meta LIMIT 2")
        .and_then(|mut all| {
            all.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<Result<Vec<(i64, String, i64, String)>, _>>()
        })
        .map_err(|error| match error.into() {
            // 表か列がない、値の型が違う
            StoreError::Internal(_) => damaged("DBの表の形が違う"),
            other => other,
        })?;
    match rows.as_slice() {
        [(1, found, version, generation)]
            if *version == i64::from(SCHEMA_VERSION) && Ulid::parse(generation).is_some() =>
        {
            match found == space.name() {
                true => Ok(()),
                false => Err(damaged("DBの領域の名前が、置かれている場所と違う")),
            }
        }
        _ => Err(damaged("DBの世代か形の版が正しくない")),
    }
}

/// 読むだけの接続がSQLiteの鍵を待つ期限。待ちの設定が短くても、書く側が接続を閉じる間などに当たって `busy` に
/// ならないように、下限を置く
pub(crate) fn reading(deadline: Instant) -> Instant {
    deadline.max(Instant::now() + Duration::from_secs(1))
}

/// SQLiteの待ちも、`deadline` までにする
pub(crate) fn connect(
    path: &Path,
    access: OpenFlags,
    deadline: Instant,
) -> Result<Connection, StoreError> {
    let conn = Connection::open_with_flags(path, access | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.busy_timeout(deadline.saturating_duration_since(Instant::now()))?;
    Ok(conn)
}

/// 書く接続の設定。効いたことを、読み返して確かめる
pub(crate) fn configure(conn: &Connection) -> Result<(), StoreError> {
    for (name, value) in [
        ("secure_delete", 1), // 消した所を上書きする
        ("foreign_keys", 1),
        // `INSERT OR REPLACE` が、一意の制約に当たった行を消すときも、消せない表の守りを効かせる
        ("recursive_triggers", 1),
        ("synchronous", 2), // FULL。確定した変更を、停電でも失わない
        ("fullfsync", 1),   // macOSで、記憶装置まで届いたことを確かめる
        ("checkpoint_fullfsync", 1),
        ("cache_size", -65536), // 64 MB。一つの操作の変更が、途中で溢れないようにする
    ] {
        conn.pragma_update(None, name, value)?;
        let now: i64 = conn.pragma_query_value(None, name, |r| r.get(0))?;
        if now != value {
            return Err(StoreError::Internal(format!("{name} を設定できない")));
        }
    }
    Ok(())
}

pub(crate) fn set_journal_mode(conn: &Connection, mode: &str) -> Result<(), StoreError> {
    let now: String = conn.pragma_update_and_check(None, "journal_mode", mode, |r| r.get(0))?;
    if now == mode {
        return Ok(());
    }
    Err(unavailable("この場所では、WALを使えない"))
}
