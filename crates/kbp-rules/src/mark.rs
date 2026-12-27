//! 見直しの印（`docs/detail.md` の4章「見直しの印」）。反例と矛盾の印は、根拠と関係を書く所で、保存の側が付ける。

use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::cause::Cause;
use crate::change::{Change, Field, Outcome, Request, State};
use crate::decision::item;
use crate::ids::Ulid;
use crate::knowledge::{apart, check, first};
use crate::names::names;
use crate::objects::Obj;
use crate::reason::{Place, Reason, Reject};
use crate::refs::Worded;
use crate::review::Left;
use crate::visibility::Conversation;
use crate::written::{Basis, New};

names! {
    /// 印の種類
    Mark {
        /// 元の資料が厳しくなり、値が変わった
        Scope = "scope",
        /// 反例の根拠が足された
        Counter = "counter",
        /// 矛盾の関係が足された
        Conflict = "conflict",
        SourceChanged = "source_changed",
        SourceLost = "source_lost",
        /// 照合例が外れた
        Example = "example",
        /// 担当が付けたか、代理の記録の取り消しで残ったものがある
        Manual = "manual",
    }
}

/// 印を付けるか消す知識の、今の状態
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marked {
    /// 今の版
    pub obj: Obj,
    pub state: State,
    /// 今の版を、操作する人に送れるか
    pub readable: bool,
    /// 消していない印のうち、操作する人に見せるもの：種類と、送れるきっかけの行
    pub live: Vec<(Mark, Vec<u64>)>,
}

/// 印を付けるか、消す
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// `manual` の印を付ける
    Add,
    /// その種類の印を消す。省けば、全部
    Clear(Option<Mark>),
}

/// 印を付けるか、消す。`now` は、知識がなければ `None`。`seen` は、版まで指したときの、見ていた版
pub fn mark(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    now: Option<&Marked>,
    seen: Option<u64>,
    act: Act,
    why: &str,
    conversation: Option<Conversation>,
) -> Result<Outcome, Reject> {
    let now = now.ok_or(Reason::NoKnowledge)?;
    let live = |kind| now.live.iter().any(|own| own.0 == kind);
    let reason = match act {
        // 送れるかを、先に見る
        _ if !now.readable => Some(Reason::RefWithheld),
        _ if seen.is_some_and(|own| Some(own) != now.obj.part()) => Some(Reason::KnowledgeChanged),
        Act::Add => live(Mark::Manual).then_some(Reason::MarkHeld),
        Act::Clear(kind) => {
            let found = kind.map_or(!now.live.is_empty(), live);
            (!found).then_some(Reason::NoMark)
        }
    };
    if let Some(reason) = reason {
        // 送れなければ、渡された版で示す。今の版の番号も示さない
        let given = Obj::new(now.obj.kind(), now.obj.id(), seen).filter(|_| !now.readable);
        return Err(Reject {
            refs: [given.unwrap_or(now.obj)].into(),
            ..reason.into()
        });
    }
    if why.trim().is_empty() {
        return Err(Reject {
            missing: ["reason"].into(),
            ..Reason::Lacking.into()
        });
    }
    let conversation = conversation.ok_or(Reason::ConversationUnreadable)?;
    let place = Place::Item(Field::Reason);
    let body = check(request.secret_checked, place, why.into())?;
    // 人が書いた理由には制限が付かないので、前の版だけを送れる相手に、今の版の中身が分かることがある
    let (reason, text) = told(ids, body, conversation, [now.obj].into());
    let knowledge = now.obj.id();
    let mut changes = Vec::from(text);
    changes.push(match act {
        Act::Add => Change::Mark {
            knowledge,
            kind: Mark::Manual,
            causes: [Cause::always()].into(),
            reason: Some(reason),
        },
        // 見えない印は、残ることも示さない
        Act::Clear(kind) => {
            let all = now.live.iter();
            let all = all.filter(|own| kind.is_none_or(|kind| kind == own.0));
            Change::Unmark {
                knowledge,
                rows: all.flat_map(|own| own.1.iter().copied()).collect(),
                reason,
            }
        }
    });
    Ok(Outcome {
        changes,
        items: [item(now.obj, now.state)].into(),
        ..Outcome::default()
    })
}

/// 理由の文章。値は、`basis` のどれよりも緩くない
fn told(
    ids: &mut dyn FnMut() -> Ulid,
    body: String,
    conversation: Conversation,
    basis: Vec<Obj>,
) -> (Ulid, [Change; 2]) {
    let new = New {
        own: first(),
        conversation,
        basis: basis.into_iter().map(Basis::one).collect(),
    };
    let id = ids();
    (id, apart(id, Field::Reason, body, new))
}

/// 代理の記録の取り消しで、残ったものがある知識 `of` の印。`left` は、写しの残った根拠の指す先か、後から採用された
/// 変更案の版。印は、判断した版 `cause` と、`left` のどれかを送れる相手に見せる。理由は、`cause`、印の付く版、取り消した理由 `why` の、どれか一つでも送れない相手には伏せる
pub(crate) fn left(
    ids: &mut dyn FnMut() -> Ulid,
    (of, all): &(Obj, Vec<Left>),
    cause: Obj,
    left: Option<&BTreeSet<Cause>>,
    why: &Worded,
) -> Vec<Change> {
    let body = format!("{}。取り消した理由：{}", Left::told(all), why.body);
    let basis = [cause, *of, Obj::text(why.id)].into();
    let (reason, text) = told(ids, body, Conversation::Copied, basis);
    let mut changes = Vec::from(text);
    changes.push(Change::Mark {
        knowledge: of.id(),
        kind: Mark::Manual,
        causes: match left {
            None => [Cause::one(cause)].into(),
            Some(all) => all.iter().map(|own| own.and(&Cause::one(cause))).collect(),
        },
        reason: Some(reason),
    });
    changes
}
