//! 一つの変更の、頼みと結果。保存の側は、結果を順に当て、一度に確定する。

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::actors::{Actor, ActorKind, Given};
use crate::ids::{Time, Ulid};
use crate::names::names;
use crate::objects::{Obj, number};
use crate::reason::Reason;
use crate::visibility::{Ai, Scope};
use crate::written::New;

names! {
    /// 変更の操作
    Operation {
        Init = "init",
        ActorAdd = "actor add",
        ActorLink = "actor link",
        Capture = "capture",
        BackupCreate = "backup create",
        BackupRestore = "backup restore",
    }
    /// 経路
    Channel {
        Cli = "cli",
        Screen = "screen",
    }
    /// 変化の種類
    EventKind {
        /// 担当を足した。約束の `changes` にはないので、外へは返さない
        ActorAdded = "actor_added",
        /// 担当を結んだ。同じく、外へは返さない
        ActorLinked = "actor_linked",
        /// KBPのものの公開範囲が変わった。値を書く所だけが残す。[`Change::Event`] では渡せない
        Visibility = "visibility",
        /// 文章を消した
        Redacted = "redacted",
    }
    /// 文章が、対象のどの項目か
    Field {
        /// 担当の名前
        Name = "name",
        /// 公開範囲を変えた理由
        Reason = "reason",
    }
    /// 返事に出す、対象の状態（`contracts/KBP-IO.md`）
    State {
        // 知識
        Current = "current",
        Superseded = "superseded",
        Retired = "retired",
        // 変更案
        Open = "open",
        Returned = "returned",
        Accepted = "accepted",
        Rejected = "rejected",
        Withdrawn = "withdrawn",
        // 投入
        Unhandled = "unhandled",
        Used = "used",
        Dropped = "dropped",
    }
}

/// 操作の発端。文章の入らない形だけを受ける：3製品の対象のIDと、会話ならTurnの範囲
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source(String);

const KINDS: [&str; 15] = [
    "acz:thread",
    "acz:message",
    "wmh:project",
    "wmh:goal",
    "wmh:question",
    "wmh:task",
    "wmh:run",
    "wmh:report",
    "wmh:artifact",
    "wmh:doc",
    "wmh:actor",
    "kbp:entry",
    "kbp:source",
    "kbp:knowledge",
    "kbp:proposal",
];

impl Source {
    pub fn parse(text: &str) -> Result<Self, Reason> {
        let (whole, turns) = match text.split_once("#turn=") {
            Some((whole, turns)) => (whole, Some(turns)),
            None => (text, None),
        };
        let range = |turns: &str| {
            let (from, to) = turns.split_once('-').unwrap_or((turns, turns));
            number(from)
                .zip(number(to))
                .is_some_and(|(from, to)| from <= to)
        };
        let fits = whole.split_once('/').is_some_and(|(kind, id)| {
            KINDS.contains(&kind)
                && Ulid::parse(id).is_some()
                && turns.is_none_or(|turns| kind == "acz:thread" && range(turns))
        });
        match fits {
            true => Ok(Self(text.into())),
            false => Err(Reason::SourceNotYet),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 変更の頼み
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub op: Ulid,
    pub operation: Operation,
    pub given: Given,
    /// 名乗ったのがWMHのActorなら、鍵を取る前にWMHで確かめた種別。確かめられなければ `None`
    pub checked: Option<ActorKind>,
    pub channel: Channel,
    pub source: Option<Source>,
    pub at: Time,
}

/// `texts` の行
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewText {
    pub id: Ulid,
    pub obj: Obj,
    pub field: Field,
    pub body: String,
}

/// `events` の行。操作した人、操作ID、日時は、操作のもの
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub kind: EventKind,
    pub obj: Obj,
    /// 対象の発端
    pub source: Option<Source>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Text(NewText),
    Actor(Actor),
    Link {
        name: Ulid,
        to: Ulid,
    },
    /// WMHを読む自動処理の担当を決める。これで、WMHにつないだ領域になる
    Automation(Ulid),
    /// KBPのものに、値と元を付ける。値の計算は、保存の側が、元の今の値で行う
    Create(BTreeMap<Obj, New>),
    /// KBPのものを厳しくし、元にしたすべてへ伝える。渡した値を、今の値に合わせる。伝える範囲は、
    /// 保存の側が決める。`reason` は、文章のID。相手の記録の読み直しは、ここには混ぜられない
    Tighten {
        to: BTreeMap<Obj, Scope>,
        reason: Option<Ulid>,
    },
    Event(Event),
}

/// 返事に出す、変わった対象（約束の `data.items`）。担当では、状態、更新番号、値はない
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub obj: Obj,
    pub state: Option<State>,
    /// 更新番号
    pub rev: Option<u32>,
    /// 新しく作ったか
    pub made: bool,
    pub ai: Option<Ai>,
}

/// 操作の結果。`changes` は、並びの順に当てる
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub changes: Vec<Change>,
    pub items: Vec<Item>,
}

impl Outcome {
    pub(crate) fn add_actor(&mut self, request: &Request, own: Actor) {
        let event = Event {
            kind: EventKind::ActorAdded,
            obj: Obj::actor(own.id),
            source: request.source.clone(),
        };
        self.changes
            .extend([Change::Actor(own), Change::Event(event)]);
    }

    pub(crate) fn reply_actor(&mut self, id: Ulid, made: bool) {
        self.items.push(Item {
            obj: Obj::actor(id),
            state: None,
            rev: None,
            made,
            ai: None,
        });
    }
}
