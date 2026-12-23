//! 一つの変更の、頼みと結果。保存の側は、結果を順に当て、一度に確定する。

use alloc::string::String;
use alloc::vec::Vec;

use crate::actors::{Actor, ActorKind, By, Given};
use crate::ids::{Time, Ulid};
use crate::reason::Reason;

/// 変更の操作
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Init,
    ActorAdd,
    ActorLink,
    Capture,
}

impl Operation {
    pub fn name(self) -> &'static str {
        match self {
            Self::Init => "init",
            Self::ActorAdd => "actor add",
            Self::ActorLink => "actor link",
            Self::Capture => "capture",
        }
    }
}

/// 経路
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Cli,
    Screen,
}

impl Channel {
    pub fn name(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Screen => "screen",
        }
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
        let number = |text: &str| match text.starts_with(|c: char| c.is_ascii_digit()) {
            true if !text.starts_with('0') => text.parse::<u32>().ok(),
            _ => None,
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

/// 変化の種類
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    /// 担当を足した。約束の `changes` にはないので、外へは返さない
    ActorAdded,
    /// 担当を結んだ。同じく、外へは返さない
    ActorLinked,
}

impl EventKind {
    pub const ALL: [Self; 2] = [Self::ActorAdded, Self::ActorLinked];

    pub fn name(self) -> &'static str {
        match self {
            Self::ActorAdded => "actor_added",
            Self::ActorLinked => "actor_linked",
        }
    }
}

/// 文章がどの対象の、どの項目か
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    ActorName,
}

/// `texts` の行
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewText {
    pub id: Ulid,
    pub of: Ulid,
    pub field: Field,
    pub body: String,
}

/// `events` の行。操作した人、操作ID、日時は、操作のもの
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub kind: EventKind,
    pub of: Ulid,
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
    Event(Event),
}

/// 返事に出す、変わった対象
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item {
    pub actor: By,
    /// 新しく作ったか
    pub made: bool,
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
            of: own.id,
            source: request.source.clone(),
        };
        self.changes
            .extend([Change::Actor(own), Change::Event(event)]);
    }
}
