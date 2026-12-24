//! 公開範囲を変える操作と、緩める変更案の値（`docs/detail.md` の11章の `visibility` と、4章）。

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use crate::actors::Caller;
use crate::change::{Change, Field, Outcome, Request, State};
use crate::decision::{item, told};
use crate::ids::Ulid;
use crate::objects::{Kind, Obj};
use crate::proposal::Check;
use crate::reason::{Reason, Reject};
use crate::visibility::{Ai, Conversation, External, Scope};

/// 渡された値。省いた所は、今の値のままにする
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    pub ai: Option<Ai>,
    pub external: Option<External>,
}

impl Wanted {
    pub fn on(&self, now: &Scope) -> Scope {
        Scope {
            ai: self.ai.clone().unwrap_or_else(|| now.ai.clone()),
            external: self.external.unwrap_or(now.external),
        }
    }
}

/// 公開範囲を緩める変更案（`docs/detail.md` の4章）の、緩めた後の値
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Loosening {
    pub wanted: Wanted,
    /// 書いたときの、対象の値。まだ保存していなければ `None`
    pub written: Option<Scope>,
}

impl Loosening {
    /// 対象の値が `now` のときに、採用した後の値。書いたときの値からの差だけを当てる。案を出した後に不可になった分を、人が見ないまま
    /// 緩めないため
    pub fn on(&self, now: &Scope) -> Scope {
        let from = self.written.as_ref().unwrap_or(now);
        now.with_loosened(from, &self.wanted.on(from))
    }

    /// 対象の今の値に対して、変更案にできないか、採用できない理由
    pub(crate) fn fault(&self, now: &Scope) -> Option<(Check, Reason)> {
        let to = self.wanted.on(now);
        match &self.written {
            Some(_) if self.on(now) == *now => Some((Check::Base, Reason::NothingToLoosen)),
            Some(_) => None,
            None if now.combine(&to) != *now => Some((Check::Fields, Reason::NotLooser)),
            None => (to == *now).then_some((Check::Fields, Reason::NoChange)),
        }
    }
}

/// 指した対象の、今の状態
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pointed {
    /// 版を省いて指したものでは、今の版
    pub head: Obj,
    pub state: State,
    /// 値を変えるものと、今の値。版を省いて指した知識では、すべての版
    pub all: BTreeMap<Obj, Scope>,
}

/// 渡した値を、対象ごとに今の値と合わせる。新しく不可になる所がなく、緩い所だけがあれば、緩める。どちらかは、操作する人に
/// 送れる版だけで決める。送れない版の値が、断り方から分かるのを防ぐため（KBP-11）
pub fn set(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    caller: &Caller,
    all: &[Option<Pointed>],
    wanted: &Wanted,
    why: &str,
    conversation: Option<Conversation>,
) -> Result<Outcome, Reject> {
    let shown = |now: &Scope| now.ai.readable_by(&caller.named.reader);
    let refused = |reason: Reason, refs: BTreeSet<Obj>, readable| Reject {
        refs: refs.into_iter().collect(),
        readable,
        ..reason.into()
    };
    let known = || all.iter().flatten();
    let closed = known().filter(|own| !own.all.get(&own.head).is_some_and(shown));
    let closed: BTreeSet<Obj> = closed.map(|own| own.head).collect();
    if !closed.is_empty() {
        return Err(refused(Reason::RefWithheld, closed, false));
    }
    if all.contains(&None) {
        return Err(Reason::RefMissing.into());
    }

    let rows = || known().flat_map(|own| own.all.iter().map(|(obj, now)| (own.head, *obj, now)));
    let tightens = |now: &Scope| now.combine(&wanted.on(now)) != *now;
    let loosens = |now: &Scope| now.combine(&wanted.on(now)) != wanted.on(now);
    let looser = rows().filter(|own| shown(own.2) && loosens(own.2));
    let looser: BTreeSet<Obj> = looser.map(|own| own.0).collect();
    let tight = rows().any(|own| shown(own.2) && tightens(own.2));
    let loosening = !tight && !looser.is_empty();
    if loosening {
        let is_known = |own: &Obj| own.kind() == Kind::Knowledge;
        let (knowledge, others) = looser.iter().copied().partition(is_known);
        let (knowledge, others): (BTreeSet<_>, BTreeSet<_>) = (knowledge, others);
        let reason = match (caller.is_person_itself(), knowledge.is_empty()) {
            (true, true) => None,
            (true, false) => Some((Reason::LoosenKnowledge, knowledge)),
            (false, false) => Some((Reason::AskToLoosen, knowledge)),
            (false, true) => Some((Reason::LoosenNeedsPerson, others)),
        };
        if let Some((reason, refs)) = reason {
            return Err(refused(reason, refs, true));
        }
    }

    let to = rows().map(|(_, obj, now)| (obj, wanted.on(now)));
    let to: BTreeMap<Obj, Scope> = to.collect();
    let moved = match loosening {
        true => true,
        false => rows().any(|own| tightens(own.2)),
    };
    // 何も変えなければ、理由を残す所がない
    let (reason, mut changes) = match moved {
        true => told(ids, request, Field::Reason, why, conversation)?,
        false => (None, Vec::new()),
    };
    changes.push(match loosening {
        true => Change::Loosen { to, reason },
        false => Change::Tighten { to, reason },
    });
    let mut once = BTreeSet::new();
    let heads = known().filter(|own| once.insert(own.head));
    Ok(Outcome {
        changes,
        items: heads.map(|own| item(own.head, own.state)).collect(),
        ..Outcome::default()
    })
}
