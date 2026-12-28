//! 一つの操作の照合と、結果をDBに当てる所。

use std::collections::BTreeSet;
use std::fmt;
use std::path::PathBuf;

use kbp_rules::actors::{Actor, ActorKind, Actors, By, Name, Named, Origin, Standing};
use kbp_rules::cause::Cause;
use kbp_rules::change::{
    Change, Channel, EventKind, Field, Item, NewText, Operation, Outcome, Request, Source, State,
    Stricter,
};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::knowledge::{Proof, Relation};
use kbp_rules::mark::Mark;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::{Reason, Reject};
use kbp_rules::refs::{Ref, Worded};
use kbp_rules::review::Left;
use kbp_rules::scope;
use kbp_rules::visibility::{Reader, Scope};
use kbp_rules::written::Basis;
use rusqlite::{Connection, OptionalExtension, Params, Row, Transaction, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::after::{Tightened, use_number};
use crate::asked::{self, Who};
use crate::changes::unsigned;
use crate::erasures;
use crate::revs::{self, Revised};
use crate::scopes::{self, Values};
use crate::store::{damaged, hashed_id};
use crate::value::{ai_text, read_ai, read_scope, scope_text};
use crate::{
    CosmosFile, Shown, StoreError, documents, examples, knowledge, mark, proposal, visible,
};

/// 操作の返事。再送には、残しておいた最初のものを返す
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reply {
    pub items: Vec<Item>,
    /// 書き手が決めた値より、厳しくしたこと
    pub stricter: Vec<Stricter>,
    /// 取り消しで元に戻せなかったものと、その訳
    pub left: Vec<(Obj, Vec<Left>)>,
    /// `items` の中の、作ったか、直したか、取り下げた「元に戻す」変更案と、対象の知識。送れないものは入れない
    pub asked: Vec<(Obj, Obj)>,
    /// `stricter` のそれぞれの、元の参照。残さずに、読む相手に合わせて作る
    pub cited: Vec<Option<Shown>>,
    /// 読む相手に送れないので、`items` から省いた件数。残すのは `visibility` だけで、ほかでは、返すたびに数える
    pub withheld: usize,
    /// `init` が、`cosmos.toml` にしたこと
    pub settings: Option<CosmosFile>,
    /// 今回、知らせること。残さないので、再送では、その時のものになる
    pub warnings: Vec<Warning>,
}

/// 変更はできたが、知らせること
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warning {
    /// 控えの後の記録を書けなかった（`backup_note_failed`）。厳しくしたことは、次の操作で足す
    NoteFailed,
    /// 控えの後の記録が失われていたので、新しく始めた。DBが壊れると、前の控えには当て直せない
    NoteRestarted,
    /// その日の最初の変更の前の控えを作れなかった。次の変更で、また試す
    BackupFailed,
    /// 今のDBが読めないまま、控えから戻した。前に、厳しくしたことを記録に書けないままになっていた分
    /// （[`Self::NoteFailed`]）があれば、それは戻っていない
    RestoredUnread,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    /// 今回、保存した
    Applied(Reply),
    /// 前に保存してあった。何も変えていない（KBP-5）
    Replayed(Reply),
}

/// 変更できなかった理由。どれも、何も変えていない。
///
/// ただし、`Store` の `Unavailable` では、確定できたかが分からないことがある。同じ操作IDで
/// 送り直せば、確定していれば最初の返事が、していなければ今回の結果が返る
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeError {
    Refused(Reject),
    /// 前の写しがそろっていないので、断った（[`Reason::CopyIncomplete`]）。何にも触れていない。
    /// 人が確かめて消せるように、残した名前を返す
    CopyIncomplete(Vec<PathBuf>),
    /// 消す文字列が短いか、渡された件数が違うので、消さなかった。今の件数を返す
    Unconfirmed(u64),
    /// ほかの製品に尋ねてから保存するまでの間に、別の `kbp` が、その製品の変化を読んだ。尋ね直せば通る（`busy`）
    Again,
    Store(StoreError),
}

impl fmt::Display for ChangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(own) => f.write_str(own.reason.message()),
            Self::CopyIncomplete(_) => f.write_str(Reason::CopyIncomplete.message()),
            Self::Unconfirmed(_) => f.write_str(Reason::CountNeeded.message()),
            Self::Again => f.write_str("ほかの操作が、ほかの製品の変化を続けて読んでいる"),
            Self::Store(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ChangeError {}

impl From<Reason> for ChangeError {
    fn from(reason: Reason) -> Self {
        Self::Refused(reason.into())
    }
}

impl From<rusqlite::Error> for ChangeError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Store(error.into())
    }
}

impl From<std::io::Error> for ChangeError {
    fn from(error: std::io::Error) -> Self {
        Self::Store(error.into())
    }
}

impl From<Reject> for ChangeError {
    fn from(reject: Reject) -> Self {
        Self::Refused(reject)
    }
}

impl From<StoreError> for ChangeError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// 二つの照合値。文章が入り得るのは `input` だけで、消去のときは、そちらだけを消す
pub(crate) struct Key {
    pub(crate) who: [u8; 32],
    input: [u8; 32],
}

impl Key {
    /// `by` は、`init` では `None`。最初の人は、再送のときにはもういるが、初めはいなかったため
    pub(crate) fn new(request: &Request, named: &Named, by: Option<By>, input: &Value) -> Self {
        let reader = match &named.reader {
            Reader::Human => "human".into(),
            Reader::Index => "index".into(),
            Reader::AnyAi => "ai".into(),
            Reader::Provider(own) => format!("ai:{}", own.as_str()),
        };
        Self {
            who: digest(json!([request.operation.name(), null_by(by), reader])),
            input: digest(input.clone()),
        }
    }
}

fn null_by(by: Option<By>) -> Value {
    json!(by.map(|by| (by_kind(by), by.id().to_string())))
}

/// 項目の並び順は問わない
fn digest(mut content: Value) -> [u8; 32] {
    content.sort_all_objects();
    Sha256::digest(content.to_string()).into()
}

/// 同じ操作IDの記録があれば、最初の返事を返す。内容が違えば断る
pub(crate) fn seen(conn: &Connection, op: Ulid, key: &Key) -> Result<Option<Reply>, ChangeError> {
    let text = seen_text(conn, op, key)?;
    Ok(text
        .map(|text| read_reply(&text).ok_or_else(broken))
        .transpose()?)
}

/// 残しておいた形のままの返事
pub(crate) fn seen_text(
    conn: &Connection,
    op: Ulid,
    key: &Key,
) -> Result<Option<String>, ChangeError> {
    let sql = "SELECT who, input, reply FROM operations WHERE op_id = ?1";
    let found: Option<([u8; 32], Option<[u8; 32]>, String)> = conn
        .query_row(sql, [op.to_string()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()
        .map_err(StoreError::from)?;
    match found {
        None => Ok(None),
        // 消去で入力の照合値を消した操作は、内容を比べられない。何も書かないので、最初の返事を返す
        Some((who, input, reply)) if who == key.who && input.is_none_or(|own| own == key.input) => {
            Ok(Some(reply))
        }
        Some(_) => Err(Reason::OpMismatch.into()),
    }
}

/// `operations` の行
pub(crate) struct Entry<'a> {
    pub(crate) op: Ulid,
    pub(crate) operation: &'static str,
    /// 相手の記録の読み直しなら、送り直しがないので `None`
    pub(crate) key: Option<&'a Key>,
    pub(crate) by: Option<By>,
    pub(crate) channel: Option<Channel>,
    pub(crate) source: Option<&'a Source>,
    pub(crate) at: i64,
}

impl Entry<'_> {
    pub(crate) fn write(&self, tx: &Transaction, reply: &Reply) -> Result<(), StoreError> {
        self.write_text(tx, &reply_text(reply))
    }

    pub(crate) fn write_text(&self, tx: &Transaction, reply: &str) -> Result<(), StoreError> {
        let nobody = || digest(json!([self.operation, null_by(self.by), null_by(None)]));
        write(
            tx,
            "INSERT INTO operations(op_id, name, who, input, reply, by_kind, by_id, channel,
                                    source, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                self.op.to_string(),
                self.operation,
                self.key.map_or_else(nobody, |key| key.who),
                self.key.map(|key| key.input),
                reply,
                self.by.map(by_kind),
                self.by.map(|by| by.id().to_string()),
                self.channel.map(Channel::name),
                self.source.map(Source::column),
                self.at
            ],
        )?;
        // 発端の中の文字は、操作を持ち主にする
        for Worded { id, body } in self.source.into_iter().flat_map(Source::words) {
            let (obj, field) = (Obj::operation(self.op), Field::Reference);
            let own = NewText {
                id,
                obj,
                field,
                body,
            };
            write_words(tx, &own, self.op)?;
        }
        Ok(())
    }
}

pub(crate) fn write_words(tx: &Transaction, own: &NewText, op: Ulid) -> Result<(), StoreError> {
    write(
        tx,
        "INSERT INTO texts(id, obj, field, body, op_id) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            own.id.to_string(),
            own.obj.to_string(),
            own.field.name(),
            own.body,
            op.to_string()
        ],
    )
}

pub(crate) fn millis(at: Time) -> Result<i64, StoreError> {
    i64::try_from(at.0).map_err(|_| internal("大きすぎる時刻"))
}

/// 版か更新番号のうち、最も大きいもの。値だけがあって返事に出ないものも、番号は使っている
fn largest_number(outcome: &Outcome) -> u64 {
    let made = outcome.changes.iter().filter_map(|own| match own {
        Change::Create(new) => Some(new.keys()),
        _ => None,
    });
    let items = outcome.items.iter();
    let versions = made.flatten().chain(items.clone().map(|own| &own.obj));
    let versions = versions.filter(|obj| obj.kind().is_own());
    let versions = versions.filter_map(Obj::part);
    versions
        .chain(items.filter_map(|own| own.rev))
        .max()
        .unwrap_or(0)
}

/// 一つの操作の間の、変更を当てる所
pub(crate) struct Work<'a> {
    pub(crate) tx: &'a Transaction<'a>,
    id: Ulid,
    op: String,
    at: Time,
    pub(crate) revised: Revised,
    pub(crate) values: Values<'a>,
    /// 書いたものに結ぶ、発端の会話のTurn
    origin: Vec<Basis>,
    /// 根拠を足した知識
    proven: BTreeSet<Ulid>,
    /// 新しく印の付いた知識
    pub(crate) marked: Vec<Ulid>,
    /// 同義語が新しく不可になって、その語で出なくなる知識と、同義語を足した変更案の版
    pub(crate) muted: Vec<(Ulid, Obj)>,
}

impl<'a> Work<'a> {
    pub(crate) fn new(tx: &'a Transaction<'a>, op: Ulid, at: Time) -> Result<Self, StoreError> {
        Ok(Self {
            tx,
            id: op,
            op: op.to_string(),
            at,
            revised: Revised::default(),
            values: Values::new(tx, op.to_string(), millis(at)?),
            origin: Vec::new(),
            proven: BTreeSet::new(),
            marked: Vec::new(),
            muted: Vec::new(),
        })
    }

    pub(crate) fn put(&mut self, change: &Change) -> Result<(), ChangeError> {
        let Self {
            tx,
            id,
            op,
            at,
            revised,
            values,
            origin,
            proven,
            marked,
            ..
        } = self;
        let (tx, op) = (*tx, &*op);
        // 新しく付いた印だけを数える
        let mut put = |revised: &mut Revised, own, kind, causes: &[Cause], reason| {
            let made = mark::put(tx, own, kind, causes, reason, op)?;
            marked.extend((!made.is_empty()).then_some(own));
            for cause in made {
                revised.touched(Kind::Knowledge, own, cause);
            }
            Ok::<_, StoreError>(())
        };
        match change {
            Change::Create(new) => {
                values.create(new, origin)?;
                Ok(())
            }
            Change::Tighten { to, reason } => values.tighten(to, Some(*reason)),
            Change::Along(to) => values.tighten(to, None),
            Change::Loosen { to, reason } => values.loosen(to, *reason),
            Change::Text(own) => write_words(tx, own, *id),
            Change::Entry { id, body } => {
                revised.made(Kind::Entry, *id);
                let sql = "INSERT INTO entries(id, body, op_id, changed) VALUES (?1, ?2, ?3, ?3)";
                write(tx, sql, (id.to_string(), body.to_string(), op))
            }
            Change::Handle { entry, how } => {
                if crate::entry::handle(tx, *entry, *how, op)? {
                    revised.changed(Kind::Entry, *entry);
                }
                Ok(())
            }
            Change::Knowledge { obj, own, author } => {
                match obj.part() {
                    Some(1) => revised.made(Kind::Knowledge, obj.id()),
                    _ => revised.changed(Kind::Knowledge, obj.id()),
                }
                knowledge::save(tx, *obj, own, *author, op)
            }
            Change::Evidence(own) => {
                proven.insert(own.knowledge);
                knowledge::save_evidence(tx, own, op, *at)?;
                let cause = knowledge::pointing(tx, own.id)?;
                if own.role == Proof::Counter {
                    let causes = std::slice::from_ref(&cause);
                    put(revised, own.knowledge, Mark::Counter, causes, None)?;
                }
                revised.touched(Kind::Knowledge, own.knowledge, cause);
                Ok(())
            }
            Change::CancelEvidence { id, reason } => {
                let own = knowledge::end(tx, "evidence", *id, op, Some(*reason))?;
                revised.touched(Kind::Knowledge, own, knowledge::pointing(tx, *id)?);
                Ok(())
            }
            Change::Relate {
                id,
                knowledge: own,
                kind,
                to,
                copied_from,
            } => {
                revised.changed(Kind::Knowledge, *own);
                knowledge::relate(tx, (*id, *own, *kind, *to), *copied_from, op)?;
                if *kind == Relation::Conflict {
                    let from = mark::object(tx, *own)?;
                    put(revised, *own, Mark::Conflict, &[Cause::one(*to)], None)?;
                    put(revised, to.id(), Mark::Conflict, &[Cause::one(from)], None)?;
                }
                Ok(())
            }
            Change::Unrelate(id) => {
                let own = knowledge::end(tx, "relations", *id, op, None)?;
                revised.changed(Kind::Knowledge, own);
                Ok(())
            }
            Change::Mark {
                knowledge,
                kind,
                causes,
                reason,
            } => put(revised, *knowledge, *kind, causes, *reason),
            Change::Unmark {
                knowledge,
                rows,
                reason,
            } => {
                for cause in mark::clear(tx, *knowledge, rows, *reason, op)? {
                    revised.touched(Kind::Knowledge, *knowledge, cause);
                }
                Ok(())
            }
            Change::Validity { id, state, to } => {
                revised.state(Kind::Knowledge, *id, *state, *to);
                Ok(())
            }
            Change::Proposal { own, state } => {
                let id = own.obj.id();
                match own.obj.part() {
                    Some(1) => revised.made(Kind::Proposal, id),
                    _ => {
                        revised.changed(Kind::Proposal, id);
                        revised.state(Kind::Proposal, id, State::Open, None);
                    }
                }
                proposal::save(tx, own, *state, op, *at)
            }
            Change::Decide(own) => {
                revised.state(Kind::Proposal, own.of.id(), own.to, None);
                proposal::decide(tx, own, op)
            }
            Change::Review(own) => {
                revised.changed(Kind::Proposal, own.of.id());
                if let Some(to) = own.to {
                    revised.state(Kind::Proposal, own.of.id(), to, None);
                }
                proposal::review(tx, own, op)
            }
            Change::Teach(of) => crate::matching::teach(tx, *of, op),
            Change::Unteach(of) => crate::matching::unteach(tx, *of, op),
            Change::Unlearn(of) => crate::matching::unlearn(tx, *of, op),
            Change::Relearn(of) => crate::matching::relearn(tx, *of),
            Change::Exemplify { knowledge, id } => {
                revised.changed(Kind::Knowledge, *knowledge);
                examples::put(tx, *knowledge, *id, op)
            }
            Change::Forget(id) => {
                let own = examples::turn(tx, *id, Some(op))?;
                revised.changed(Kind::Knowledge, own);
                Ok(())
            }
            Change::Recall(id) => {
                revised.changed(Kind::Knowledge, examples::turn(tx, *id, None)?);
                Ok(())
            }
            Change::Reopen(entry) => {
                revised.changed(Kind::Entry, *entry);
                Ok(())
            }
            Change::Material { obj, own } => crate::material::save(tx, *obj, own, op),
            Change::Refs { obj, role, all } => {
                for (own, at) in all.iter().zip(1_u32..) {
                    let sql =
                        "INSERT INTO refs(obj, role, n, ref, op_id) VALUES (?1, ?2, ?3, ?4, ?5)";
                    let row = (obj.to_string(), role.name(), at, own.column(), op);
                    write(tx, sql, row)?;
                }
                Ok(())
            }
            Change::Actor(own) => {
                let (home, text) = match &own.origin {
                    Origin::Wmh => ("wmh", None),
                    Origin::Kbp { text, .. } => ("kbp", Some(text.to_string())),
                };
                let (standing, at) = own.seen.unzip();
                let at = at.map(millis).transpose()?;
                write(
                    tx,
                    "INSERT INTO actors(id, home, kind, name_text, standing, checked_at, op_id)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        own.id.to_string(),
                        home,
                        own.kind.name(),
                        text,
                        standing.map(Standing::name),
                        at,
                        op
                    ],
                )
            }
            Change::Link { name, to } => write(
                tx,
                "UPDATE actors SET linked_to = ?2 WHERE id = ?1",
                [name.to_string(), to.to_string()],
            ),
            // [`apply`] が、操作の行の後に書く。替えてよい操作かを、DBが見るため
            Change::Automation(_) => Ok(()),
            Change::Collection { own, .. } => {
                crate::collection::save(tx, own, op)?;
                // 値は、いつも今の登録と同じなので、尋ね直すものはない
                values.reread(&documents::readings(tx, own.id)?).map(drop)
            }
            Change::Event(own) if own.kind == EventKind::Visibility => {
                Err(internal("公開範囲の変化は、値を書く所だけが残す"))
            }
            Change::Event(own) => write(
                tx,
                "INSERT INTO events(kind, obj, source, op_id) VALUES (?1, ?2, ?3, ?4)",
                params![
                    own.kind.name(),
                    own.obj.to_string(),
                    own.source.as_ref().map(Source::column),
                    op
                ],
            ),
        }?;
        Ok(())
    }

    /// 相手の記録を読み直した操作を終える。`told` は、消した抜粋。値も印も抜粋も変わらなければ、操作としては残さない。変わったKBPの
    /// ものと、伝えた分を返す
    pub(crate) fn reread(
        mut self,
        told: &[erasures::Mark],
    ) -> Result<(Vec<Obj>, Tightened), ChangeError> {
        if self.values.changed() || !self.marked.is_empty() || !told.is_empty() {
            let automation = read_actors(self.tx)?.automation.map(By::Wmh);
            let who = Who {
                author: automation,
                ..Who::default()
            };
            self.settle(&[], &[], who)?;
            let entry = Entry {
                op: self.id,
                operation: "reread",
                key: None,
                by: automation,
                channel: None,
                source: None,
                at: millis(self.at)?,
            };
            let mut reply: Value =
                serde_json::from_str(&reply_text(&Reply::default())).map_err(|_| broken())?;
            if !told.is_empty() {
                // 控えから戻した後も、消したことを、この操作の名で知らせる
                reply["told"] = told.iter().map(erasures::mark_json).collect();
            }
            entry.write_text(self.tx, &reply.to_string())?;
        }
        Ok(self.values.record()?)
    }

    /// すべてを当てた後に、変わった知識の、人が認めた範囲と「元に戻す」変更案をそろえ、更新番号を上げる。作ったか、直したか、取り下げた変更案と、
    /// 対象の知識を返す。どの操作も、相手の値の読み直しも、ここを通る
    pub(crate) fn settle(
        &mut self,
        changes: &[Change],
        stricter: &[Stricter],
        who: Who,
    ) -> Result<Vec<(Item, Obj)>, ChangeError> {
        let tx = self.tx;
        let given = changes.iter().find_map(|own| match own {
            Change::Tighten { reason, .. } => *reason,
            _ => None,
        });
        let given = given.map(|id| Ok::<_, StoreError>((id, words(tx, id)?)));
        let given = given.transpose()?;
        let (mut asked, mut later) = (Vec::new(), Vec::new());
        for own in asked::settling(self, changes, stricter, &who)? {
            let (op, at, mut n) = (self.op.clone(), self.at, 0);
            // 時刻は操作のもので、残りは、操作と知識と、何番目かから決まる
            let mut ids = || {
                n += 1;
                hashed_id(at, &format!("settle {op} {} {n}", own.obj.id()))
            };
            let reason = given.as_ref().map(|own| (own.0, &*own.1));
            let (agreed, done) = scope::settle(&mut ids, &own, who.agent, reason);
            if agreed != own.agreed {
                let sql = "UPDATE knowledge SET agreed = ?2 WHERE id = ?1";
                write(tx, sql, (own.obj.id().to_string(), scope_text(&agreed)))?;
            }
            use_number(tx, own.asked.map_or(1, |own| own.next))?;
            let made = done.items.iter().any(|own| own.made);
            asked.extend(done.items.into_iter().map(|item| (item, own.obj)));
            for change in done.changes {
                match change {
                    // 却下したものの状態を書いてから作る。DBは、一つだけを許す
                    change if made && !matches!(change, Change::Mark { .. }) => later.push(change),
                    change => self.put(&change)?,
                }
            }
        }
        self.muted = crate::matching::muted(tx, &self.values)?;
        let before = self.marked.len();
        for (knowledge, of) in self.muted.clone() {
            self.put(&Change::Mark {
                knowledge,
                kind: Mark::Scope,
                causes: [Cause::one(of)].into(),
                reason: None,
            })?;
        }
        // 返事には、`muted` として並べる
        self.marked.truncate(before);
        // 緩んだ知識を見て決める変更案は、狭まる所が増え得るので、見直してもらう
        for own in self.values.loosened() {
            for id in proposal::watching(tx, own.id())? {
                // 緩んだ知識を送れない相手には、変わったことを見せない
                self.revised.touched(Kind::Proposal, id, Cause::one(own));
            }
        }
        let revised = std::mem::take(&mut self.revised);
        revised.settle(tx, &self.op, self.values.own())?;
        for change in &later {
            self.put(change)?;
        }
        Ok(asked)
    }
}

/// 記録、変更、返事のすべてを書き、控えの後の記録に書くことを返す。一つでも書けなければ、呼んだ側が全部を取り消す
pub(crate) fn apply(
    tx: &Transaction,
    request: &Request,
    key: &Key,
    by: By,
    who: Who,
    outcome: Outcome,
    settings: Option<CosmosFile>,
) -> Result<(Reply, Tightened), ChangeError> {
    use_number(tx, largest_number(&outcome))?;
    let mut reply = Reply {
        items: outcome.items,
        stricter: outcome.stricter,
        left: outcome.left,
        settings,
        ..Reply::default()
    };
    let entry = Entry {
        op: request.op,
        operation: request.operation.name(),
        key: Some(key),
        by: Some(by),
        channel: Some(request.channel),
        source: request.source.as_ref(),
        at: millis(request.at)?,
    };
    let before = examples::before(tx, &outcome.changes)?;
    let mut work = Work::new(tx, request.op, request.at)?;
    work.origin.clone_from(&who.origin);
    for change in &outcome.changes {
        work.put(change)?;
    }
    for own in &work.proven {
        knowledge::check_evidence(tx, *own)?;
    }
    if let Some(before) = before {
        let reader = request.given.named()?.reader;
        examples::examine(&mut work, &before, &outcome.changes, &reader)?;
    }
    let asked = work.settle(&outcome.changes, &reply.stricter, who)?;
    let (values, mut marked, muted) = (work.values, work.marked, work.muted);
    if request.operation == Operation::Visibility {
        let reader = request.given.named()?.reader;
        visible::complete(tx, &reader, &values, (&marked, &muted), asked, &mut reply)?;
    } else {
        // 印だけが付いた知識も、変わったものとして返す。送れるかは、この後の `cite` で見る
        let reader = request.given.named()?.reader;
        let mut unseen = BTreeSet::new();
        for (own, of) in muted {
            // 同義語を足した変更案を、変わる前から送れなければ、つながりを示さずに、件数だけにする
            let was = values.before(of);
            match was.is_some_and(|was| was.ai.readable_by(&reader)) {
                true => marked.push(own),
                false => _ = unseen.insert(own),
            }
        }
        let told = |own: &Ulid| {
            let mut items = reply.items.iter();
            marked.contains(own) || items.any(|item| item.obj.id() == *own)
        };
        reply.withheld += unseen.iter().filter(|own| !told(own)).count();
        for own in marked {
            if !reply.items.iter().any(|item| item.obj.id() == own) {
                reply.items.push(mark::beside(tx, own)?);
            }
        }
        for (item, target) in asked {
            let ai = scopes::value(tx, item.obj)?.map(|own| own.ai);
            reply.asked.push((item.obj, target));
            reply.items.push(Item { ai, ..item });
        }
    }
    for item in reply.items.iter_mut().filter(|own| own.rev.is_some()) {
        item.rev = revs::rev(tx, item.obj)?.or(item.rev);
    }
    entry.write(tx, &reply)?;
    let (_, mut tightened) = values.record()?;
    for change in &outcome.changes {
        // 取り込み元の値は、登録の行にあるので、控えの後の記録に書く分だけを足す
        if let Change::Collection { own, denied } = change
            && *denied != Scope::OPEN
        {
            tightened.insert(Obj::collection(own.id), denied.clone());
        }
        if let Change::Automation(id) = change {
            let sql = "UPDATE meta SET automation = ?1, automation_op = ?2";
            write(tx, sql, [id.to_string(), request.op.to_string()])?;
        }
    }
    for item in &reply.items {
        let saved = scopes::value(tx, item.obj)?.map(|own| own.ai);
        if item.ai.is_some() && item.ai != saved {
            return Err(internal("返事の値が、保存した値と違う").into());
        }
    }
    Ok((reply, tightened))
}

/// 1行を書く。書けた行が1行でなければ、続けない
pub(crate) fn write(
    tx: &Transaction,
    sql: &str,
    parameters: impl Params,
) -> Result<(), StoreError> {
    #[cfg(test)]
    crate::stop::part();
    match tx.prepare_cached(sql)?.execute(parameters)? {
        1 => Ok(()),
        _ => Err(internal("書き換える行がない")),
    }
}

pub(crate) fn read_actors(conn: &Connection) -> Result<Actors, StoreError> {
    let mut actors = Actors {
        automation: conn
            .query_row("SELECT automation FROM meta", [], |r| Ok(id_or_none(r, 0)))??,
        ..Actors::default()
    };
    let mut all = conn.prepare(
        "SELECT a.id, a.kind, a.name_text, a.linked_to, o.source, t.body, t.erasures,
                a.standing, a.checked_at
         FROM actors AS a JOIN operations AS o USING (op_id) LEFT JOIN texts AS t ON t.id = name_text",
    )?;
    let mut rows = all.query([])?;
    while let Some(row) = rows.next()? {
        let kind: String = row.get(1)?;
        let origin = match id_or_none(row, 2)? {
            None => Origin::Wmh,
            Some(text) => {
                let (body, erasures): (String, i64) = (row.get(5)?, row.get(6)?);
                let name = (erasures == 0).then(|| Name::new(&body)).transpose();
                Origin::Kbp {
                    text,
                    name: name.map_err(|_| broken())?,
                    linked: id_or_none(row, 3)?,
                }
            }
        };
        let seen = match &origin {
            Origin::Kbp { .. } => None,
            Origin::Wmh => {
                let standing = Standing::from_name(&row.get::<_, String>(7)?);
                Some((standing.ok_or_else(broken)?, Time(unsigned(row, 8)?)))
            }
        };
        let own = Actor {
            seen,
            id: id(row, 0)?,
            kind: ActorKind::from_name(&kind).ok_or_else(broken)?,
            origin,
            source: source(conn, row, 4)?,
        };
        actors.all.insert(own.id, own);
    }
    Ok(actors)
}

/// すべての行を読んで集める
pub(crate) fn gather<T, C: FromIterator<T>>(
    conn: &Connection,
    sql: &str,
    key: impl Params,
    mut read: impl FnMut(&Row) -> Result<T, StoreError>,
) -> Result<C, StoreError> {
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query(key)?;
    let mut next = || rows.next()?.map(&mut read).transpose();
    std::iter::from_fn(|| next().transpose()).collect()
}

pub(crate) fn id_or_none(row: &Row, at: usize) -> Result<Option<Ulid>, StoreError> {
    let text: Option<String> = row.get(at)?;
    text.map(|text| Ulid::parse(&text).ok_or_else(broken))
        .transpose()
}

pub(crate) fn id(row: &Row, at: usize) -> Result<Ulid, StoreError> {
    id_or_none(row, at)?.ok_or_else(broken)
}

pub(crate) fn source(
    conn: &Connection,
    row: &Row,
    at: usize,
) -> Result<Option<Source>, StoreError> {
    let text: Option<String> = row.get(at)?;
    text.map(|text| cited(conn, &text)).transpose()
}

/// 列の形の参照に、`texts` の文字を入れる
pub(crate) fn cited(conn: &Connection, column: &str) -> Result<Ref<Worded>, StoreError> {
    let own = Ref::from_column(column).ok_or_else(broken)?;
    let whole = matches!(own, Ref::Unknown(_));
    own.try_map(|id| {
        let mut body = words(conn, id)?;
        // 全体を消した参照は、参照の形をしていない
        if whole && Ref::parse(&body).is_none() {
            body.insert_str(0, "erased:");
        }
        Ok(Worded { id, body })
    })
}

/// 文章の今の中身
pub(crate) fn words(conn: &Connection, id: Ulid) -> Result<String, StoreError> {
    let sql = "SELECT body FROM texts WHERE id = ?1";
    let mut found = conn.prepare_cached(sql)?;
    let body = found.query_row([id.to_string()], |row| row.get(0));
    body.optional()?.ok_or_else(broken)
}

pub(crate) fn by_kind(by: By) -> &'static str {
    match by {
        By::Wmh(_) => "wmh",
        By::Name(_) => "name",
        By::Thread(_) => "thread",
    }
}

pub(crate) fn read_by(kind: &str, id: Ulid) -> Option<By> {
    [By::Wmh(id), By::Name(id), By::Thread(id)]
        .into_iter()
        .find(|by| by_kind(*by) == kind)
}

fn settings_name(own: CosmosFile) -> &'static str {
    match own {
        CosmosFile::Created => "created",
        CosmosFile::Same => "same",
    }
}

/// `operations` に残す返事。人が書いた文章は入れず、名前だけの担当もIDで指す
pub(crate) fn reply_text(reply: &Reply) -> String {
    let items = reply.items.iter().map(|own| {
        json!({"obj": own.obj.to_string(), "state": own.state.map(State::name), "rev": own.rev,
               "made": own.made, "ai": own.ai.as_ref().map(ai_text),
               "from": own.restored_from.map(|own| own.to_string())})
    });
    let items: Vec<_> = items.collect();
    let stricter = reply.stricter.iter();
    let stricter = stricter.map(|own| {
        let made = own.made.map(|own| own.to_string());
        json!([own.basis, scope_text(&own.denied), made])
    });
    let left = reply.left.iter().map(|(obj, all)| {
        let all: Vec<_> = all.iter().map(|own| own.name()).collect();
        json!([obj.to_string(), all])
    });
    let asked = reply.asked.iter();
    let asked = asked.map(|(own, of)| json!([own.to_string(), of.to_string()]));
    json!({"items": items, "left": left.collect::<Vec<_>>(), "settings": reply.settings.map(settings_name),
           "stricter": stricter.collect::<Vec<_>>(), "withheld": reply.withheld,
           "asked": asked.collect::<Vec<_>>()})
    .to_string()
}

pub(crate) fn read_reply(text: &str) -> Option<Reply> {
    /// `null` なら `None`。値があるのに読めなければ、全体を読めないとする
    fn optional<T>(own: &Value, read: impl Fn(&Value) -> Option<T>) -> Option<Option<T>> {
        match own.is_null() {
            true => Some(None),
            false => read(own).map(Some),
        }
    }
    let value: Value = serde_json::from_str(text).ok()?;
    let item = |own: &Value| {
        Some(Item {
            obj: Obj::parse(own["obj"].as_str()?)?,
            state: optional(&own["state"], |own| State::from_name(own.as_str()?))?,
            rev: optional(&own["rev"], Value::as_u64)?,
            made: own["made"].as_bool()?,
            ai: optional(&own["ai"], |own| read_ai(own.as_str()?))?,
            restored_from: optional(&own["from"], |own| Obj::parse(own.as_str()?))?,
        })
    };
    let settings = |own: &Value| {
        let mut all = [CosmosFile::Created, CosmosFile::Same].into_iter();
        all.find(|file| Some(settings_name(*file)) == own.as_str())
    };
    let stricter = |own: &Value| {
        Some(Stricter {
            basis: optional(&own[0], |own| own.as_u64()?.try_into().ok())?,
            denied: read_scope(own[1].as_str()?)?,
            made: optional(&own[2], |own| Obj::parse(own.as_str()?))?,
        })
    };
    let left = |own: &Value| {
        let all = own[1].as_array()?.iter();
        let all = all.map(|own| Left::from_name(own.as_str()?));
        Some((Obj::parse(own[0].as_str()?)?, all.collect::<Option<_>>()?))
    };
    let items = value["items"].as_array()?.iter().map(item);
    let asked = value["asked"].as_array().into_iter().flatten();
    let pair = |own: &Value| Some((Obj::parse(own[0].as_str()?)?, Obj::parse(own[1].as_str()?)?));
    let lefts = value["left"].as_array().into_iter().flatten().map(left);
    let all = value["stricter"].as_array().into_iter().flatten();
    Some(Reply {
        items: items.collect::<Option<_>>()?,
        stricter: all.map(stricter).collect::<Option<_>>()?,
        left: lefts.collect::<Option<_>>()?,
        settings: optional(&value["settings"], settings)?,
        asked: asked.map(pair).collect::<Option<_>>()?,
        withheld: value["withheld"].as_u64().unwrap_or(0).try_into().ok()?,
        ..Reply::default()
    })
}

pub(crate) fn internal(why: &str) -> StoreError {
    StoreError::Internal(why.into())
}

/// 保存の値が、決まった形でない
pub(crate) fn broken() -> StoreError {
    damaged("保存の値の形が違う")
}
