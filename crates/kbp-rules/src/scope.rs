//! 公開範囲を変える操作と、緩める変更案の値（`docs/detail.md` の11章の `visibility` と、4章）。

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::actors::{ActorKind, Actors, By, Caller};
use crate::change::{Change, Field, Item, Outcome, Request, State};
use crate::decision::{item, told};
use crate::ids::Ulid;
use crate::knowledge::{Draft, Impact, first, text, worded};
use crate::mark::Mark;
use crate::objects::{Kind, Obj};
use crate::proposal::{Action, Check, Proposal, Version};
use crate::reason::{Reason, Reject};
use crate::refs::{Ref, Role};
use crate::visibility::{Ai, Conversation, External, Scope};
use crate::written::{Basis, New};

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
    /// KBPが作った、「元に戻す」もの
    pub restores: bool,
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
            // 外部へ公開できる範囲は、書いたときより厳しくなっていれば変えない
            Some(was) if self.on(now) == *now && now.external < was.external.min(to.external) => {
                Some((Check::Base, Reason::ExternalTightened))
            }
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
    let refused = |reason: Reason, refs: BTreeSet<Obj>| Reject {
        refs: refs.into_iter().collect(),
        ..reason.into()
    };
    let known = || all.iter().flatten();
    let closed = known().filter(|own| !own.all.get(&own.head).is_some_and(shown));
    let closed: BTreeSet<Obj> = closed.map(|own| own.head).collect();
    if !closed.is_empty() {
        return Err(refused(Reason::RefWithheld, closed));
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
            return Err(refused(reason, refs));
        }
    }

    let to = rows().map(|(_, obj, now)| (obj, wanted.on(now)));
    let to: BTreeMap<Obj, Scope> = to.collect();
    let moved = match loosening {
        true => true,
        false => rows().any(|own| tightens(own.2)),
    };
    // 変わる所がなくても、理由を確かめる。送れない版だけが変わることが、断るかどうかから分かるのを防ぐため（KBP-11）
    let (reason, mut changes) = told(ids, request, Field::Reason, why, conversation)?;
    // 何も変えなければ、理由を残す所がない
    let reason = reason.filter(|_| moved);
    if !moved {
        changes.clear();
    }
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

/// 代わりに記録しようとした [`set`] を断る理由。緩めるのは本人だけができ、ほかは判断を伴わない（KBP-7）
pub fn for_someone(done: Result<Outcome, Reject>) -> Reject {
    let own = match done {
        Ok(own) => own,
        Err(own) if own.reason == Reason::LoosenKnowledge => {
            let reason = Reason::AskToLoosen;
            return Reject { reason, ..own };
        }
        Err(own) => return own,
    };
    let mut changes = own.changes.iter();
    match changes.any(|own| matches!(own, Change::Loosen { .. })) {
        true => Reject {
            refs: own.items.iter().map(|own| own.obj).collect(),
            ..Reason::LoosenNeedsPerson.into()
        },
        false => Reason::NothingDecided.into(),
    }
}

/// どのように厳しくなったか。変更案は、判断した版
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// 直に変えた
    Direct,
    /// 元から伝わった
    Derived,
    /// 変更案の採用で、前の版より厳しい版ができた
    Adopted(Obj),
    /// 採用の取り消しで有効に戻るか、中身を写した版が、採用の後に厳しくなっていた
    Returned(Obj),
}

/// 値が厳しくなる、有効な知識の今の版
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub obj: Obj,
    pub title: String,
    pub impact: Impact,
    pub before: Scope,
    pub after: Scope,
    pub how: How,
    /// この知識が直接か間接に元にしたもののうち、直に変わったもの
    pub roots: Vec<Obj>,
}

/// 厳しくした操作
#[derive(Clone, Copy)]
pub struct Cause<'a> {
    /// 「元に戻す」変更案の作成者。WMHを読む自動処理の担当か、いなければ操作した人
    pub author: By,
    pub by: ActorKind,
    /// 人が本人として行ったか。直に指した知識と、採用した知識では、戻すかを本人に尋ねない
    pub itself: bool,
    /// 渡された理由の、文章のIDと中身
    pub reason: Option<(Ulid, &'a str)>,
}

impl Cause<'_> {
    /// 理由は渡されていない
    pub fn new(actors: &Actors, caller: &Caller) -> Self {
        Self {
            author: actors.automation.map_or(caller.by, By::Wmh),
            by: caller.kind,
            itself: caller.is_person_itself(),
            reason: None,
        }
    }
}

/// 理由に並べる、きっかけの参照の数
const NAMED: usize = 3;
/// 変更案の理由の、字数の上限
const LONGEST: usize = 1000;

/// 伝わって厳しくなった知識に付ける印と、伏せられた、影響が「大」の知識を「元に戻す」変更案。厳しくする変更の後に、一つの取引で
/// 当てる。どの道で伏せられても、尋ねるかは、ここだけで決める。返事に出すものは、作った変更案
pub fn hidden(ids: &mut dyn FnMut() -> Ulid, all: &[Hit], cause: &Cause) -> Outcome {
    let mut outcome = Outcome::default();
    for own in all {
        if own.how == How::Derived {
            outcome.changes.push(Change::Mark {
                knowledge: own.obj.id(),
                kind: Mark::Scope,
                cause: Some(&own.roots[..]).and_then(|own| match own {
                    [one] if named(one) => Some(*one),
                    _ => None,
                }),
                reason: None,
            });
        }
        // `external` だけが厳しくなったときは、尋ねない
        let denied = own.after.denied_since(&own.before).ai != Scope::OPEN.ai;
        let known = cause.itself && matches!(own.how, How::Direct | How::Adopted(_));
        if own.impact == Impact::High && denied && !known {
            let (made, changes) = restoring(ids, own, cause);
            outcome.changes.extend(changes);
            outcome.items.push(Item {
                made: true,
                ..item(made, State::Open)
            });
        }
    }
    outcome
}

/// 参照として示せるか。文章と、取り込んだ文書の、中だけのIDは示さない
fn named(own: &Obj) -> bool {
    !matches!(own.kind(), Kind::Text | Kind::Document)
}

/// なぜ伏せられたか。直に伏せたなら、渡された理由だけ
fn why(own: &Hit, given: &str) -> String {
    let mut told = String::new();
    let direct = own.how == How::Direct;
    if let How::Adopted(of) = own.how {
        let what = match own.obj.part() {
            Some(1) => "置き換え",
            _ => "改訂",
        };
        return format!("{what}の採用で、元にした資料か会話の値に合わせて厳しくなった（{of}）");
    }
    if let How::Returned(of) = own.how {
        return format!("採用の取り消しで元に戻したが、採用の後に厳しくなっていた（{of}）");
    }
    if !direct {
        let shown = own.roots.iter().filter(|own| named(own)).take(NAMED);
        let shown: Vec<String> = shown.map(ToString::to_string).collect();
        let rest = own.roots.len() - shown.len();
        let more = match (shown.is_empty(), rest) {
            (_, 0) => String::new(),
            (true, _) => format!("{rest}件の資料"),
            (false, _) => format!("、ほか{rest}件"),
        };
        told = format!("元にした {}{more} が厳しくなった", shown.join("、"));
    }
    told += match (given.is_empty(), direct) {
        (true, true) => "理由を書かずに、AIに送らない設定にされた",
        (true, false) => "",
        (false, true) => given,
        (false, false) => return cut(told + "。理由：" + given),
    };
    cut(told)
}

fn cut(own: String) -> String {
    match own.chars().count() > LONGEST {
        true => own.chars().take(LONGEST - 1).chain(['…']).collect(),
        false => own,
    }
}

/// 厳しくなる前の値に戻す変更案。値は、厳しくなった後の知識、きっかけのすべて、渡された理由のどれよりも緩くない
fn restoring(ids: &mut dyn FnMut() -> Ulid, own: &Hit, cause: &Cause) -> (Obj, Vec<Change>) {
    // 第1版なので、番号は必ず合う
    let id = ids();
    let obj = Obj::new(Kind::Proposal, id, Some(1)).unwrap_or(Obj::entry(id));
    let by_hand = matches!(own.how, How::Direct | How::Derived);
    let about = match cause.by {
        ActorKind::Agent if by_hand => "エージェントが伏せた知識を、元に戻すか",
        _ => "伏せられた知識を、元に戻すか",
    };
    let reason = why(own, cause.reason.map_or("", |own| own.1));
    let (mut changes, mut texts) = (Vec::new(), Vec::new());
    for (field, body) in [
        (Field::Title, own.title.clone()),
        (Field::About, about.into()),
        (Field::Reason, reason.clone()),
    ] {
        let id = ids();
        changes.push(text(id, obj, field, body));
        texts.push((field, 1, id));
    }
    let wanted = own.after.with_loosened(&own.after, &own.before);
    changes.push(Change::Proposal {
        own: Box::new(Version {
            obj,
            own: Proposal {
                action: Action::Scope,
                draft: Draft::default(),
                about: about.into(),
                reason,
                target: Some(own.obj),
                replaces: Vec::new(),
                replaced_by: None,
                basis: Vec::new(),
                evidence: Vec::new(),
                cancel: Vec::new(),
                relations: Vec::new(),
                remove: Vec::new(),
                show: Vec::new(),
                hide: Vec::new(),
                scope: Loosening {
                    wanted: Wanted {
                        ai: Some(wanted.ai),
                        external: Some(wanted.external),
                    },
                    written: Some(own.after.clone()),
                    restores: true,
                },
            },
            texts,
            evidence: Vec::new(),
            cancel: Vec::new(),
            author: cause.author,
        }),
        state: State::Open,
    });
    let all = Ref::parse(&own.obj.to_string())
        .iter()
        .map(|own| worded(ids, own))
        .collect();
    let role = Role::Basis;
    changes.push(Change::Refs { obj, role, all });
    let basis = [own.obj].into_iter().chain(own.roots.iter().copied());
    let basis = basis.chain(cause.reason.map(|own| Obj::text(own.0)));
    // 理由に参照を書くので、変更案の値にも合わせる（KBP-11）
    let basis = basis.chain(match own.how {
        How::Adopted(of) | How::Returned(of) => Some(of),
        How::Direct | How::Derived => None,
    });
    let new = New {
        own: first(),
        conversation: Conversation::NoFile,
        basis: basis.map(Basis::one).collect(),
    };
    changes.push(Change::Create([(obj, new)].into()));
    (obj, changes)
}
