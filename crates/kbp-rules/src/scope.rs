//! 公開範囲を変える操作と、緩める変更案の値（`docs/detail.md` の11章の `visibility` と、4章）。

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::actors::{By, Caller};
use crate::cause::Cause;
use crate::change::{Change, Field, Item, Outcome, Request, State};
use crate::decision::{self, Decision, item};
use crate::ids::Ulid;
use crate::knowledge::{Draft, Impact, apart, first, text, worded};
use crate::mark::Mark;
use crate::objects::{Kind, Obj};
use crate::proposal::{Action, Check, Proposal, Version, changed};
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
    /// 厳しくするものと、今の値。版を省いて指したものでは、すべての版。緩めるのは `head` だけ
    pub all: BTreeMap<Obj, Scope>,
    /// 知識なら、`all` の版を採用で作った変更案の、すべての版と、今の値
    pub makers: BTreeMap<Obj, Scope>,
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

    // 緩めるのは、指した版（省けば今の版）だけ。一度に全部の版が緩むのを防ぐため
    let aimed = || rows().filter(|(head, obj, _)| !loosening || head == obj);
    let to = aimed().map(|(_, obj, now)| (obj, wanted.on(now)));
    let to: BTreeMap<Obj, Scope> = to.collect();
    let moved = aimed().any(|own| match loosening {
        true => loosens(own.2),
        false => tightens(own.2),
    });
    // 変わる所がなくても、理由を確かめる。送れない版だけが変わることが、断るかどうかから分かるのを防ぐため（KBP-11）
    let (reason, mut changes) = decision::told(ids, request, Field::Reason, why, conversation)?;
    // 何も変えなければ、理由を残す所がない
    let reason = reason.filter(|_| moved);
    if !moved {
        changes.clear();
    }
    changes.push(match loosening {
        true => Change::Loosen { to, reason },
        false => Change::Tighten { to, reason },
    });
    // 知識を作った変更案にも、同じ文が残っている
    let makers = known().filter(|_| !loosening).flat_map(|own| &own.makers);
    let makers: BTreeMap<Obj, Scope> = makers.map(|(obj, now)| (*obj, wanted.on(now))).collect();
    if !makers.is_empty() {
        changes.push(Change::Along(makers));
    }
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

/// 知識を変えた、今回のきっかけ。変更案は、判断した版
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// 直に厳しくした
    Direct,
    /// 元から伝わって厳しくなった。この知識が直接か間接に元にしたもののうち、直に変わったもの
    Derived(Vec<Obj>),
    /// 採用で、版ができたか、ほかの知識の置き換え先になった。前より厳しい版か、影響が「大」に上がったか
    Adopted {
        of: Obj,
        narrowed: bool,
        raised: bool,
    },
    /// 採用の取り消しで、有効に戻ったか、前の版の中身で版ができた
    Returned(Obj),
    /// ほかの `scope` の変更案の採用で緩んだ
    Loosened(Obj),
    Other,
}

/// 確認待ちの、「元に戻す」変更案の今の版
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub obj: Obj,
    pub target: Obj,
    pub scope: Loosening,
    pub reason: String,
    /// 直すときの、次の版の番号
    pub next: u64,
}

/// 一つの操作で変わった知識の、操作の終わりの状態
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settling {
    /// 今の版
    pub obj: Obj,
    pub title: String,
    pub impact: Impact,
    /// 有効か
    pub live: bool,
    /// 今の版の値
    pub value: Scope,
    /// 操作の前の、人が認めた範囲。この操作で作ったものでは、すべて不可
    pub agreed: Scope,
    /// この操作で、この知識に置き換わった知識の、認めた範囲
    pub replaced: Vec<Scope>,
    /// 本人が、この操作で送らないと決めた分だけが不可で、ほかは可の値
    pub refused: Scope,
    pub asked: Option<Asked>,
    pub why: Why,
    /// 変更案の作成者
    pub author: By,
}

/// 操作の終わりに、一つの知識をそろえる。人が認めた範囲の新しい値と、見直しの印、「元に戻す」変更案を作る、直す、取り下げる変更を
/// 返す。**有効で影響が「大」の知識に、認めた範囲では送れて、今は送れないAIがあれば、変更案が一つだけあるようにする。** 操作の種類や
/// 前の値では決めない。分けて行うと、どの操作でも狭まっていないように見えるため。`reason` は、渡された理由の、文章のIDと中身
pub fn settle(
    ids: &mut dyn FnMut() -> Ulid,
    own: &Settling,
    by_agent: bool,
    reason: Option<(Ulid, &str)>,
) -> (Scope, Outcome) {
    let agreed = own
        .replaced
        .iter()
        .fold(own.agreed.clone(), |sum, own| sum.loosest(own));
    let agreed = agreed.loosest(&own.value).combine(&own.refused);
    let agreed = agreed.loosest(&own.value);
    let mut outcome = Outcome::default();
    if let (Why::Derived(roots), true) = (&own.why, own.live) {
        outcome.changes.push(Change::Mark {
            knowledge: own.obj.id(),
            kind: Mark::Scope,
            causes: roots.iter().map(|own| Cause::one(*own)).collect(),
            reason: None,
        });
    }
    // `external` だけが狭まったときは、尋ねない
    let hidden = own.value.denied_since(&agreed).ai != Scope::OPEN.ai;
    let asks = own.live && own.impact == Impact::High && hidden;
    // 書いたときの値が今の値と違えば、却下で、人が見ていない分まで認めたことになる
    let fits = |old: &Asked| {
        let same = old.scope.written.as_ref() == Some(&own.value);
        old.target == own.obj && same && old.scope.on(&own.value) == agreed
    };
    match &own.asked {
        None if !asks => {}
        Some(old) if asks && fits(old) => {}
        Some(old) if !asks => withdraw(ids, own, old, &mut outcome),
        _ => ask(ids, own, &agreed, by_agent, reason, &mut outcome),
    }
    (agreed, outcome)
}

/// 尋ねることがなくなった変更案を取り下げ、訳を残す。訳には、参照を書かない
fn withdraw(ids: &mut dyn FnMut() -> Ulid, own: &Settling, old: &Asked, outcome: &mut Outcome) {
    let why = match (own.live, own.impact) {
        (false, _) => "知識が、廃止か置き換えで、有効でなくなった",
        (_, Impact::Normal) => "知識の影響が、「通常」に下がった",
        _ => "戻す所が、もうなくなった",
    };
    let (reason, to) = (ids(), State::Withdrawn);
    let new = New {
        own: first(),
        conversation: Conversation::Copied,
        // 訳からは、今の版の有効性と影響が分かる（KBP-11）
        basis: [Basis::one(own.obj)].into(),
    };
    let text = apart(reason, Field::Reason, why.into(), new);
    outcome.changes.extend(text);
    outcome.changes.push(Change::Decide(Decision {
        id: ids(),
        of: old.obj,
        to,
        reason: Some(reason),
        by_author: false,
        decided: None,
        adopted: None,
    }));
    outcome.changes.push(changed(old.obj, None));
    outcome.items.push(item(old.obj, to));
}

/// 理由に並べる、きっかけの参照の数
const NAMED: usize = 3;
/// 変更案の理由の、字数の上限。一つのきっかけと、前の版の理由も合わせた全体
const LONGEST: [usize; 2] = [300, 1000];

/// 参照として示せるか。文章と、取り込んだ文書の、中だけのIDは示さない
fn named(own: &Obj) -> bool {
    !matches!(own.kind(), Kind::Text | Kind::Document)
}

/// なぜ尋ねるか。直に伏せたなら、渡された理由だけ
fn told(own: &Settling, given: &str) -> String {
    let roots = match &own.why {
        Why::Direct if given.is_empty() => {
            return "理由を書かずに、AIに送らない設定にされた".into();
        }
        Why::Direct => return given.into(),
        Why::Adopted {
            of,
            narrowed,
            raised,
        } => {
            let what = match own.obj.part() {
                Some(1) => "置き換え",
                _ => "改訂",
            };
            return match (narrowed, raised) {
                (true, _) => {
                    format!("{what}の採用で、元にした資料か会話の値に合わせて厳しくなった（{of}）")
                }
                _ if !own.replaced.is_empty() => {
                    format!("置き換えた知識より、送れるAIが少ない（{of}）")
                }
                (_, true) => format!("伏せられている知識の影響が、「大」に上がった（{of}）"),
                _ => format!("伏せられている知識が改訂された（{of}）"),
            };
        }
        Why::Returned(of) => {
            return format!("採用の取り消しで元に戻したが、AIに送らない設定が残っていた（{of}）");
        }
        Why::Loosened(of) => {
            return format!("別の変更案の採用で、一部だけが元に戻った（{of}）");
        }
        Why::Other => return "人が認めた範囲より、送れるAIが少ない".into(),
        Why::Derived(roots) => roots,
    };
    let shown = roots.iter().filter(|own| named(own)).take(NAMED);
    let shown: Vec<String> = shown.map(ToString::to_string).collect();
    let rest = roots.len() - shown.len();
    let more = match (shown.is_empty(), rest) {
        (_, 0) => String::new(),
        (true, _) => format!("{rest}件の資料"),
        (false, _) => format!("、ほか{rest}件"),
    };
    let told = format!("元にした {}{more} が厳しくなった", shown.join("、"));
    match given.is_empty() {
        true => told,
        false => told + "。理由：" + given,
    }
}

fn cut(own: String, most: usize) -> String {
    match own.chars().count() > most {
        true => own.chars().take(most - 1).chain(['…']).collect(),
        false => own,
    }
}

/// 認めた範囲に戻す変更案を作るか、今の状態に合わせて直す。値は、今の版の知識、きっかけのすべて、渡された理由、前の版のどれよりも
/// 緩くない
fn ask(
    ids: &mut dyn FnMut() -> Ulid,
    own: &Settling,
    agreed: &Scope,
    by_agent: bool,
    reason: Option<(Ulid, &str)>,
    outcome: &mut Outcome,
) {
    let old = own.asked.as_ref();
    let (id, version) = old.map_or_else(|| (ids(), 1), |own| (own.obj.id(), own.next));
    // 番号は、呼ぶ側が、使える範囲で決めている
    let obj = Obj::new(Kind::Proposal, id, Some(version)).unwrap_or(Obj::entry(id));
    let by_hand = matches!(own.why, Why::Direct | Why::Derived(_));
    let reason = reason.filter(|_| by_hand);
    let about = match by_agent && by_hand {
        true => "エージェントが伏せた知識を、元に戻すか",
        false => "伏せられた知識を、元に戻すか",
    };
    let mut why = cut(told(own, reason.map_or("", |own| own.1)), LONGEST[0]);
    if let Some(old) = old {
        why = cut(why + "\n" + &old.reason, LONGEST[1]);
    }
    let (changes, mut texts) = (&mut outcome.changes, Vec::new());
    for (field, body) in [
        (Field::Title, own.title.clone()),
        (Field::About, about.into()),
        (Field::Reason, why.clone()),
    ] {
        let id = ids();
        changes.push(text(id, obj, field, body));
        texts.push((field, 1, id));
    }
    changes.push(Change::Proposal {
        own: Box::new(Version {
            obj,
            own: Proposal {
                action: Action::Scope,
                draft: Draft::default(),
                about: about.into(),
                reason: why,
                target: Some(own.obj),
                replaces: Vec::new(),
                replaced_by: None,
                basis: Vec::new(),
                evidence: Vec::new(),
                cancel: Vec::new(),
                relations: Vec::new(),
                remove: Vec::new(),
                words: Vec::new(),
                edits: Vec::new(),
                forget: Vec::new(),
                show: Vec::new(),
                hide: Vec::new(),
                scope: Loosening {
                    wanted: Wanted {
                        ai: Some(agreed.ai.clone()),
                        external: Some(agreed.external),
                    },
                    written: Some(own.value.clone()),
                    restores: true,
                },
            },
            texts,
            evidence: Vec::new(),
            cancel: Vec::new(),
            author: own.author,
        }),
        state: State::Open,
    });
    let all = Ref::parse(&own.obj.to_string())
        .iter()
        .map(|own| worded(ids, own))
        .collect();
    let role = Role::Basis;
    changes.push(Change::Refs { obj, role, all });
    // 理由に参照を書くので、変更案の値にも合わせる（KBP-11）
    let causes = match &own.why {
        Why::Derived(roots) => roots.clone(),
        Why::Adopted { of, .. } | Why::Returned(of) | Why::Loosened(of) => [*of].into(),
        Why::Direct | Why::Other => Vec::new(),
    };
    let basis = [own.obj].into_iter().chain(causes);
    let basis = basis.chain(reason.map(|own| Obj::text(own.0)));
    let basis = basis.chain(old.map(|own| own.obj));
    let new = New {
        own: first(),
        conversation: Conversation::Copied,
        basis: basis.map(Basis::one).collect(),
    };
    changes.push(Change::Create([(obj, new)].into()));
    if old.is_some() {
        changes.push(changed(obj, None));
    }
    outcome.items.push(Item {
        made: old.is_none(),
        ..item(obj, State::Open)
    });
}
