//! 変更案の採否（`docs/detail.md` の4章「誰が決めるか」「採否の操作」）。

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::ToString;
use alloc::vec::Vec;

use crate::actors::{ActorKind, Actors, By, Caller};
use crate::cause::Cause;
use crate::change::{Change, Field, Item, Outcome, Request, State, Stricter};
use crate::entry::Handled;
use crate::ids::Ulid;
use crate::knowledge::{
    self, Depth, Evidence, Impact, Kept, Knowledge, Relation, Work, Write, copy_evidence, create,
    first, relate, revise, set_state,
};
use crate::matching::Side;
use crate::names::names;
use crate::objects::{Kind, Obj};
use crate::proposal::{Action, Check, Current, Proposal, Revised, Seen, Target, Version, changed};
use crate::reason::{Place, Reason, Reject};
use crate::refs::Ref;
use crate::visibility::{Conversation, Scope};
use crate::written::{Basis, New, written};

names! {
    /// 要る判断
    Needed {
        /// 作成者が、自分で決められる
        Author = "author",
        /// その変更案の版を、一つも書いていないエージェントか、人
        Other = "other",
        Person = "person",
    }
    /// 人が決める訳。両方に当たれば、初めの方
    Why {
        /// 影響が「大」の知識を弱める
        HighImpact = "high_impact",
        /// 新しい根拠のない、矛盾の決着
        Conflict = "conflict",
        /// 公開範囲を緩める
        Loosen = "loosen",
        /// 影響が「大」の知識が伏せられたので、元に戻すかを決める
        HiddenHighImpact = "hidden_high_impact",
    }
}

/// 対象か、置き換える知識の、決める人を選ぶのに要る今の状態。読む相手によらず、全部を入れる
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub obj: Obj,
    pub own: Target,
    /// 相手の側から、矛盾の関係で結んだ知識の、今の版
    pub opposed: Vec<Obj>,
    /// この版が、誤字の直しでできたか
    pub slip: bool,
}

/// 変更案に関わる知識の、今の状態
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Around {
    /// `new` のほかにある
    pub target: Option<Held>,
    pub replaces: Vec<Held>,
    /// `words` で外す同義語の対象の語を使う、影響が「大」の知識と、読む相手に送れるか
    pub narrowed: Vec<(Obj, bool)>,
}

/// 要る判断と、人が決める訳、その元になった知識
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Judgment {
    pub needed: Needed,
    pub why: Option<Why>,
    pub of: Vec<Obj>,
    /// 影響と矛盾のために人が決めるなら、当てはまる訳のすべてと、それぞれのきっかけ
    pub causes: Vec<(Why, Cause)>,
}

/// 採否を決めるときに読むもの。`seen` には、送れないものがあることも入る
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adoption {
    pub now: Current,
    /// 今の版
    pub saved: Version,
    pub seen: Seen,
    pub around: Around,
    /// 置き換える知識の、取り消していない根拠。読む相手に送れないものも入る
    pub kept: Vec<Kept>,
    /// 挙げた投入のうち、操作する人から見て、もう使用済みのもの
    pub used: Vec<Ulid>,
    /// 読む相手に送れない関係も合わせると、循環するか
    pub loops_unseen: bool,
    /// 知識に入る文章に、消去したものがあるか
    pub erased: bool,
}

/// `decisions` の行。`reason` は、文章のID
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    pub id: Ulid,
    /// 判断した版
    pub of: Obj,
    pub to: State,
    pub reason: Option<Ulid>,
    /// 操作した人が、版を一つでも書いたか
    pub by_author: bool,
    /// 代わりに記録したなら、判断した人。ほかは、操作した人が判断した
    pub decided: Option<By>,
    /// 採用だけにある
    pub adopted: Option<Adopted>,
}

/// 採用で要った判断と、変えた知識
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adopted {
    pub needed: Needed,
    pub why: Option<Why>,
    /// [`Judgment::causes`]
    pub causes: Vec<(Why, Cause)>,
    /// `words` のほかにある
    pub knowledge: Option<Ulid>,
    /// 作った版
    pub made: Option<u64>,
    /// 採用の前の版。新規にはない
    pub before: Option<u64>,
}

impl Held {
    /// 矛盾の関係で結ばれた相手
    fn conflicts(&self) -> impl Iterator<Item = Obj> {
        let own = self.own.now.relations.iter();
        let own = own.filter(|own| own.1 == Relation::Conflict);
        self.opposed.iter().copied().chain(own.map(|own| own.2))
    }

    /// 相手を送れない矛盾と、指す先を送れない根拠を、ないものとする
    pub fn hide<E>(&mut self, mut sent: impl FnMut(&Cause) -> Result<bool, E>) -> Result<(), E> {
        let mut kept = Vec::new();
        for own in core::mem::take(&mut self.own.now.evidence) {
            kept.extend(sent(&pointing(&own.1))?.then_some(own));
        }
        self.own.now.evidence = kept;
        let mut kept = Vec::new();
        for own in core::mem::take(&mut self.opposed) {
            kept.extend(sent(&Cause::one(own))?.then_some(own));
        }
        self.opposed = kept;
        let mut kept = Vec::new();
        for own in core::mem::take(&mut self.own.now.relations) {
            if own.1 != Relation::Conflict || sent(&Cause::one(own.2))? {
                kept.push(own);
            }
        }
        self.own.now.relations = kept;
        Ok(())
    }

    /// 影響が「大」の知識を、`own` への改訂で弱めるか
    fn weakened_by(&self, own: &Proposal) -> bool {
        let (old, new) = (&self.own.own, &own.draft);
        let lost = |old: &[_], new: &[_]| old.iter().any(|own| !new.contains(own));
        new.impact != Some(Impact::High)
            || lost(&old.exceptions, &new.exceptions)
            || lost(&old.topics, &new.topics)
            || lost(&old.cues, &new.cues)
            || narrowed(&old.works, &new.works)
    }

    /// 誤字の直しか：題、要点、本文の、合わせて20字以下の、数字に触れない変更だけ
    fn slipped_by(&self, own: &Proposal) -> bool {
        let basis = own.basis.iter().map(Ref::to_string).collect();
        let old = &self.own.own;
        // 数字に触れない短い変更でも、「してはならない」を「してもよい」にできる
        let high = old.impact == Impact::High;
        // 同義語を足すと、ほかの知識の出方も変わる
        let words = !own.words.is_empty();
        if high || self.slip || words || own.touches_parts() || self.own.basis != basis {
            return false;
        }
        let Ok(new) = own.draft.checked_as(true) else {
            return false;
        };
        let pairs = [
            (&old.title, &new.title),
            (&old.summary, &new.summary),
            (&old.body, &new.body),
        ];
        let sizes = pairs.map(|(old, new)| replaced(old, new));
        let rest = Knowledge {
            title: old.title.clone(),
            summary: old.summary.clone(),
            body: old.body.clone(),
            ..new.clone()
        };
        let size = sizes.into_iter().sum::<Option<usize>>();
        rest == *old && size.is_some_and(|own| own <= 20)
    }
}

/// 種類を付けていない知見は、種類を問わずに出る
fn narrowed(old: &[Work], new: &[Work]) -> bool {
    match (old, new) {
        (_, []) => false,
        ([], _) => true,
        _ => old.iter().any(|own| !new.contains(own)),
    }
}

/// 同じ始まりと終わりを除いた、変わった所の字数。長い方で数える。変わった所か、その両隣の1字に、数字があれば `None`
fn replaced(old: &str, new: &str) -> Option<usize> {
    let [old, new]: [Vec<char>; 2] = [old, new].map(|own| own.chars().collect());
    if old == new {
        return Some(0);
    }
    let same = |(a, b): &(&char, &char)| a == b;
    let head = old.iter().zip(&new).take_while(same).count();
    let tails = old[head..].iter().rev().zip(new[head..].iter().rev());
    let tail = tails.take_while(same).count();
    let near = |own: &[char]| {
        let end = (own.len() - tail + 1).min(own.len());
        own[head.saturating_sub(1)..end].iter().any(is_digit)
    };
    let size = old.len().max(new.len()) - head - tail;
    (!near(&old) && !near(&new)).then_some(size)
}

/// 全角、丸数字、漢数字も数字とする
fn is_digit(own: &char) -> bool {
    own.is_numeric() || "〇零一二三四五六七八九十百千万億兆壱弐参拾".contains(*own)
}

/// 根拠の指す先。Gitの文書は、比べる相手と同じ値になるので、いつも送れるとみなす
fn pointing(to: &Ref) -> Cause {
    match to.basis() {
        Ok(Some(Basis::Objects { first, last })) => Cause::turns(first, last),
        _ => Cause::always(),
    }
}

/// 要る判断。どれも、採用するときと見せるときの、今の状態で決める
pub fn needed(own: &Proposal, around: &Around) -> Judgment {
    use Action::{Link, New, Retire, Revise};
    let target = around.target.iter();
    if own.action == Action::Scope {
        return Judgment {
            needed: Needed::Person,
            why: Some(match own.scope.restores {
                true => Why::HiddenHighImpact,
                false => Why::Loosen,
            }),
            of: target.map(|own| own.obj).collect(),
            causes: Vec::new(),
        };
    }
    if !around.narrowed.is_empty() {
        let all = around.narrowed.iter();
        return Judgment {
            needed: Needed::Person,
            why: Some(Why::HighImpact),
            of: all.clone().filter(|own| own.1).map(|own| own.0).collect(),
            causes: all
                .map(|own| (Why::HighImpact, Cause::one(own.0)))
                .collect(),
        };
    }
    let all = || target.clone().chain(&around.replaces);
    let known = |to: &Ref| -> BTreeSet<Cause> {
        let all = all().flat_map(|own| &own.own.now.evidence);
        let all = all.filter(|own| own.1.same_source(to));
        all.map(|own| pointing(&own.1)).collect()
    };
    // 写した根拠や、箇所だけを変えた根拠は、新しい根拠ではない。新しくないことは、前からの根拠を送れる相手にだけ分かる
    let proofs = own.evidence.iter();
    let proofs = proofs.filter(|own| own.depth == Depth::Checked);
    let stale = proofs.map(|own| known(&own.to));
    let stale = stale.fold(BTreeSet::from([Cause::always()]), |sum, own| {
        let both = |a: &Cause| own.iter().map(|b| a.and(b)).collect::<Vec<_>>();
        sum.iter().flat_map(both).collect()
    });
    let proven = stale.is_empty();

    let weakened = all().filter(|held| {
        let weakened = match own.action {
            New | Retire => true,
            Revise => held.weakened_by(own),
            Link => {
                let mut all = held.own.examples.iter();
                all.any(|one| one.side == Side::Show && own.forget.contains(&one.id))
            }
            Action::Scope | Action::Words => false,
        };
        weakened && held.own.own.impact == Impact::High
    });
    let settled = all().map(|held| -> (Obj, Vec<Obj>) {
        let others = match own.action {
            New | Retire => held.conflicts().collect(),
            Revise | Link | Action::Scope | Action::Words => {
                let all = held.own.now.relations.iter();
                let all =
                    all.filter(|tie| tie.1 == Relation::Conflict && own.remove.contains(&tie.0));
                all.map(|tie| tie.2).collect()
            }
        };
        (held.obj, others)
    });
    let settled = settled.filter(|own| !proven && !own.1.is_empty());
    let weakened: Vec<Obj> = weakened.map(|own| own.obj).collect();
    let settled: Vec<(Obj, Vec<Obj>)> = settled.collect();
    // 弱める知識は、変更案が挙げたもの。矛盾の相手は、送れないことがある
    let ours = weakened
        .iter()
        .take(1)
        .map(|_| (Why::HighImpact, Cause::always()));
    let theirs = settled.iter().flat_map(|own| &own.1);
    let theirs = theirs.flat_map(|own| {
        let all = stale.iter().map(|old| old.and(&Cause::one(*own)));
        all.map(|own| (Why::Conflict, own))
    });
    let causes: Vec<_> = ours.chain(theirs).collect();
    let settled = settled.iter().map(|own| own.0).collect();
    for (why, of) in [(Why::HighImpact, weakened), (Why::Conflict, settled)] {
        if !of.is_empty() {
            let (needed, why) = (Needed::Person, Some(why));
            return Judgment {
                needed,
                why,
                of,
                causes,
            };
        }
    }
    let changed = own.cancel.len() + own.relations.len() + own.remove.len() + own.forget.len() > 0;
    let slipped = target.clone().any(|held| held.slipped_by(own));
    Judgment {
        needed: match own.action {
            Link if !changed => Needed::Author,
            Revise if slipped => Needed::Author,
            _ => Needed::Other,
        },
        why: None,
        of: Vec::new(),
        causes: Vec::new(),
    }
}

/// 採用で作る版と比べる、前の値。改訂では対象の値、置き換えでは、置き換える知識のどれかで可の所を可にした値。比べるものが
/// なければ `None`
pub fn value_before(own: &Proposal, around: &Around) -> Option<Scope> {
    let all: Vec<&Held> = match own.action {
        Action::Revise => around.target.iter().collect(),
        Action::New => around.replaces.iter().collect(),
        _ => return None,
    };
    let mut all = all.into_iter().map(|own| &own.own.value);
    let first = all.next()?.clone();
    Some(all.fold(first, |sum, own| sum.loosest(own)))
}

/// 今、採用したら、作る版の値になるもの。[`accept`] と同じ計算をする。`of` は、変更案の版
pub fn value_after(own: &Proposal, of: Obj, around: &Around) -> New {
    let cited = own.basis.iter().filter_map(|own| own.basis().ok()?);
    let target = around.target.iter().map(|own| own.obj);
    let more = [of].into_iter().chain(target).map(Basis::one);
    New {
        own: first(),
        conversation: Conversation::Copied,
        basis: cited.chain(more).collect(),
    }
}

fn refused(reason: Reason, refs: Vec<Obj>) -> Reject {
    Reject {
        refs,
        ..reason.into()
    }
}

/// 判断できる変更案と、判断する人が書いた版があるか。送れるか、見ていた版と更新番号か、状態、決めてよい人か、の順に
/// 見る
fn judged<'a>(
    actors: &Actors,
    caller: &Caller,
    last: &'a Revised,
    expect: u64,
    to: State,
) -> Result<(Obj, &'a Current, bool), Reject> {
    let now = last.now.as_ref().ok_or(Reason::NoProposal)?;
    let of = Obj::new(Kind::Proposal, last.id, Some(now.version)).ok_or(Reason::NoProposal)?;
    if !now.readable {
        // 今の版の番号も示さない
        let given = Obj::new(Kind::Proposal, last.id, Some(last.seen));
        return Err(refused(Reason::RefWithheld, given.into_iter().collect()));
    }
    let reason = match now.state {
        _ if (now.version, now.rev) != (last.seen, expect) => Some(Reason::ProposalChanged),
        State::Open => None,
        State::Returned if to == State::Rejected => None,
        State::Returned => Some(Reason::ProposalReturned),
        _ => Some(Reason::ProposalFinished),
    };
    let own = |by: &By| actors.same_person(*by, caller.by);
    let by_author = now.authors.iter().any(own);
    let person = |by: &By| {
        let own = actors.all.get(&by.id());
        own.is_some_and(|own| own.kind == ActorKind::Person)
    };
    let reason = reason.or(match caller.kind {
        ActorKind::Automation => Some(Reason::AutomationJudges),
        ActorKind::Person if !caller.is_person_itself() => Some(Reason::JudgeAsPerson),
        // 直せる担当がいないので、差し戻すと、だれにも尋ねていないのと同じになる
        ActorKind::Person if now.restores.is_some() && to == State::Returned => {
            Some(Reason::RestoringStays)
        }
        ActorKind::Person => None,
        // 伏せたことに本人が気づかないまま、終わりにできないようにする。代わりにも記録できない
        ActorKind::Agent if now.restores.is_some() && to != State::Accepted => {
            Some(Reason::RestoringNeedsPerson)
        }
        // 判断したのは人なので、エージェントの決まりは当てない
        ActorKind::Agent if caller.behalf().is_some() => None,
        ActorKind::Agent if by_author && to != State::Accepted => Some(Reason::OwnJudged),
        ActorKind::Agent if to == State::Rejected && now.authors.iter().any(person) => {
            Some(Reason::PersonsProposal)
        }
        ActorKind::Agent => None,
    });
    match reason {
        // 採用を断るときと同じに、対象の知識を示す
        Some(reason @ Reason::RestoringNeedsPerson) => {
            Err(refused(reason, now.restores.into_iter().collect()))
        }
        Some(reason) => Err(refused(reason, [of].into())),
        None => Ok((of, now, by_author)),
    }
}

/// 一言か理由の文章。書かれていなければ `None`。会話の値のファイルが要るのは、書くときだけ
pub(crate) fn told(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    field: Field,
    body: &str,
    conversation: Option<Conversation>,
) -> Result<(Option<Ulid>, Vec<Change>), Reject> {
    if body.trim().is_empty() {
        return Ok((None, Vec::new()));
    }
    let conversation = conversation.ok_or(Reason::ConversationUnreadable)?;
    let (checked, place) = (request.secret_checked, Place::Item(field));
    let (id, changes) = knowledge::reason(ids, checked, place, body, conversation)?;
    Ok((Some(id), changes))
}

/// 返事に出す、変わった対象
pub fn item(obj: Obj, state: State) -> Item {
    Item {
        obj,
        state: Some(state),
        rev: Some(1),
        made: false,
        ai: None,
        restored_from: None,
    }
}

/// 差し戻すか、却下する。`expect` は、見ていた更新番号
#[allow(clippy::too_many_arguments, reason = "どれも、呼ぶ側が別々に読む")]
pub fn turn_down(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    actors: &Actors,
    caller: &Caller,
    last: &Revised,
    expect: u64,
    to: State,
    why: &str,
    conversation: Option<Conversation>,
) -> Result<Outcome, Reject> {
    let (of, now, by_author) = judged(actors, caller, last, expect, to)?;
    let (reason, mut changes) = told(ids, request, Field::Reason, why, conversation)?;
    if reason.is_none() {
        let missing = ["reason"].into();
        let own = Reason::Lacking.into();
        return Err(Reject { missing, ..own });
    }
    let id = ids();
    changes.push(Change::Decide(Decision {
        id,
        of,
        to,
        reason,
        by_author,
        decided: caller.behalf(),
        adopted: None,
    }));
    changes.push(changed(of, now.source.clone()));
    Ok(Outcome {
        changes,
        items: [item(of, to)].into(),
        ..Outcome::default()
    })
}

impl Adoption {
    /// 公開範囲を緩める変更案なら、採用した後の、対象の値
    fn loosened(&self) -> Option<Scope> {
        let own = Some(&self.saved.own).filter(|own| own.action == Action::Scope)?;
        Some(own.scope.on(&self.seen.target.as_ref()?.value))
    }

    /// 変更案を出した後に外れた検査を、断る理由にする。保存のときは通っていたので、根拠、関係、版の食い違いは、知識が変わったため。
    /// 鍵の形の文字列は、書き手が、保存するときに確かめている
    fn refuse(&self, (check, own): (Check, Reject)) -> Reject {
        use Reason::*;
        let moved = match own.reason {
            KnowledgeChanged | NoEvidence | EvidenceRepeated | NoRelation | BadRelation => true,
            NoExample | TooManyItems | LastExample | NoExamples => true,
            SynonymTaken | TopicTaken => {
                let reason = WordsMoved;
                return Reject { reason, ..own };
            }
            TopicUnused | WordMissing => {
                let reason = WordsGone;
                return Reject { reason, ..own };
            }
            // 保存のときは合っていたので、書き方の誤りではない
            QuoteUnlike => {
                let reason = QuoteMoved;
                return Reject { reason, ..own };
            }
            _ => check == Check::Cycle,
        };
        let newest = |own: Obj| {
            let version = self.seen.newest.get(&own.id()).map(|own| own.0);
            Obj::new(Kind::Knowledge, own.id(), version).unwrap_or(own)
        };
        let target = self.saved.own.target;
        let target = target.filter(|_| moved && own.refs.is_empty());
        let refs = own.refs.iter().copied().chain(target);
        let refs = refs.map(newest).collect();
        Reject {
            reason: if moved { KnowledgeMoved } else { own.reason },
            refs,
            ..own
        }
    }
}

/// 採用する。`next` は、作る版の番号。`known` は、元の今の値
#[allow(clippy::too_many_arguments, reason = "どれも、呼ぶ側が別々に読む")]
pub fn accept<E: From<Reject>>(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    actors: &Actors,
    caller: &Caller,
    (id, seen, expect): (Ulid, u64, u64),
    read: Option<&Adoption>,
    next: Option<u64>,
    note: &str,
    conversation: Option<Conversation>,
    known: impl FnMut(&Basis) -> Result<BTreeMap<Obj, Scope>, E>,
) -> Result<Outcome, E> {
    let read = read.ok_or(Reject::from(Reason::NoProposal))?;
    let now = Some(read.now.clone());
    let last = Revised { id, seen, now };
    // 挙げたものに送れないものがあれば、中身を比べた答えを、何も返さない（KBP-11）
    let failed = read.saved.own.examine(true, &read.seen).into_iter().next();
    let withheld = |own: &(Check, Reject)| own.1.reason == Reason::RefWithheld;
    if read.now.readable && failed.as_ref().is_some_and(withheld) {
        return Err(Reject::from(Reason::RefWithheld).into());
    }
    let to = State::Accepted;
    let (of, now, by_author) = judged(actors, caller, &last, expect, to)?;
    let own = &read.saved.own;
    // 値を緩めるのは、ここを通った、人が本人として行うものだけ。代わりにもできない（KBP-7）
    if own.action == Action::Scope && !caller.is_person_itself() {
        let target = own.target.into_iter().collect();
        return Err(refused(Reason::ScopeNeedsPerson, target).into());
    }
    let judgment = needed(own, &read.around);
    let alone = caller.kind == ActorKind::Agent && caller.behalf().is_none();
    if alone && judgment.needed != Needed::Author {
        let (reason, refs) = match judgment.why {
            _ if by_author => (Some(Reason::OwnProposal), [of].into()),
            // 送れるもののためでも、同じ文にする。違えば、送れないもののためだと分かる
            Some(Why::Conflict) => (Some(Reason::PersonDecides), judgment.of),
            Some(Why::HighImpact) if own.action == Action::Words => {
                (Some(Reason::PersonDecides), judgment.of)
            }
            Some(Why::HighImpact) => (Some(Reason::ImpactNeedsPerson), judgment.of),
            Some(Why::Loosen | Why::HiddenHighImpact) => {
                (Some(Reason::ScopeNeedsPerson), judgment.of)
            }
            None => (None, judgment.of),
        };
        if let Some(reason) = reason {
            return Err(refused(reason, refs).into());
        }
    }
    if read.erased {
        return Err(Reject::from(Reason::TextErased).into());
    }
    if let Some(own) = failed {
        return Err(read.refuse(own).into());
    }
    if read.loops_unseen {
        let around = read.around.target.iter().chain(&read.around.replaces);
        let refs = around.map(|own| own.obj).collect();
        return Err(refused(Reason::PersonDecides, refs).into());
    }
    if let Some(place) = read.seen.unread.first().copied() {
        let own = Reject::from(Reason::DocumentUnread);
        let place = Some(place);
        return Err(Reject { place, ..own }.into());
    }

    let (reason, mut changes) = told(ids, request, Field::Note, note, conversation)?;
    let mut items = Vec::from([item(of, to)]);
    let (knowledge, made) = adopt(ids, request, read, of, next)?;
    changes.extend(knowledge);
    if own.synonyms().next().is_some() {
        changes.push(Change::Teach(of));
    }
    let before = own.target.and_then(|own| own.part());
    // `words` では、知識は変わらない
    let target = made.or(own.target);
    let state = match (own.action, &read.around.target) {
        (Action::Retire, _) => State::Retired,
        (Action::Link, Some(held)) => held.own.now.state,
        _ => State::Current,
    };
    // 値は、案の版と、元の版と、本文の元から決まる。採用する人の会話の値は、書いた一言にだけ付く
    let new = changes.iter().find_map(|own| match own {
        Change::Create(new) if new.keys().next().copied() == made => Some(new),
        _ => None,
    });
    let value = new.map(|own| written(own, known)).transpose()?;
    let value = value.and_then(|mut own| own.remove(&target?));
    let value = value.map(|own| own.value).or(read.loosened());
    let mut stricter = Vec::new();
    if let (Some(after), Some(before)) = (&value, value_before(own, &read.around)) {
        let denied = after.denied_since(&before);
        if denied != Scope::OPEN {
            let (basis, made) = (None, target);
            stricter.push(Stricter {
                basis,
                made,
                denied,
            });
        }
    }
    items.extend(target.map(|target| Item {
        made: own.action == Action::New,
        ai: value.map(|own| own.ai),
        ..item(target, state)
    }));
    let replaced = own.replaces.iter();
    items.extend(replaced.map(|own| item(*own, State::Superseded)));
    let id = ids();
    changes.push(Change::Decide(Decision {
        id,
        of,
        to,
        reason,
        by_author,
        decided: caller.behalf(),
        adopted: Some(Adopted {
            needed: judgment.needed,
            why: judgment.why,
            causes: judgment.causes,
            knowledge: target.map(|own| own.id()),
            made: made.and_then(|own| own.part()),
            before,
        }),
    }));
    for entry in own.entries() {
        let how = Handled::Used(id);
        changes.push(Change::Handle { entry, how });
        if !read.used.contains(&entry) {
            items.push(item(Obj::entry(entry), State::Used));
        }
    }
    changes.push(changed(of, now.source.clone()));
    Ok(Outcome {
        changes,
        items,
        stricter,
        ..Outcome::default()
    })
}

/// これから保存する変更案の、版と、保存した直後の状態。`made` は、[`crate::proposal::write`] の結果
pub fn unsaved(made: &Outcome, request: &Request, caller: &Caller) -> Option<(Current, Version)> {
    let mut changes = made.changes.iter();
    let saved = changes.find_map(|own| match own {
        Change::Proposal { own, .. } => Some(Version::clone(own)),
        _ => None,
    })?;
    let ai = made.items.first()?.ai.as_ref()?;
    let now = Current {
        version: saved.obj.part()?,
        rev: 1,
        state: State::Open,
        action: saved.own.action,
        target: saved.own.target.map(|own| own.id()),
        authors: [saved.author].into(),
        source: request.source.clone(),
        readable: ai.readable_by(&caller.named.reader),
        restores: None,
    };
    Some((now, saved))
}

/// 新しい変更案を、作るのと一緒に採用する。`made` は、作る変更。採用できなければ、作りもしない
#[allow(clippy::too_many_arguments, reason = "どれも、呼ぶ側が別々に読む")]
pub fn accept_new<E: From<Reject>>(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    actors: &Actors,
    caller: &Caller,
    mut made: Outcome,
    read: &Adoption,
    next: Option<u64>,
    mut known: impl FnMut(&Basis) -> Result<BTreeMap<Obj, Scope>, E>,
) -> Result<Outcome, E> {
    // まだ保存していない変更案の値
    let mut new = BTreeMap::new();
    for own in &made.changes {
        if let Change::Create(own) = own {
            new.extend(written(own, &mut known)?);
        }
    }
    let of = read.saved.obj;
    let unsaved = |own: &Basis| new.get_key_value(&own.first()?);
    let known = |own: &Basis| match unsaved(own) {
        Some((obj, value)) => Ok([(*obj, value.value.clone())].into()),
        None => known(own),
    };
    let at = (of.id(), read.now.version, read.now.rev);
    let done = accept(
        ids,
        request,
        actors,
        caller,
        at,
        Some(read),
        next,
        "",
        None,
        known,
    )?;
    for own in &mut made.changes {
        if let Change::Proposal { state, .. } = own {
            *state = State::Accepted;
        }
    }
    made.changes.extend(done.changes);
    made.stricter.extend(done.stricter);
    // 変更案は、作ったものとして、一度だけ返す
    made.items
        .iter_mut()
        .for_each(|own| own.state = Some(State::Accepted));
    made.items
        .extend(done.items.into_iter().filter(|own| own.obj != of));
    Ok(made)
}

/// 知識に当てる変更と、作った版。根拠は、案のIDと文章をそのまま引き継ぐ
fn adopt(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    read: &Adoption,
    of: Obj,
    next: Option<u64>,
) -> Result<(Vec<Change>, Option<Obj>), Reject> {
    let (own, saved) = (&read.saved.own, &read.saved);
    if own.action == Action::Words {
        // 外してから足すので、付け替えられる
        return Ok(([Change::Unlearn(of), Change::Teach(of)].into(), None));
    }
    // 書き手が、保存するときに確かめている
    let checked = Request {
        secret_checked: true,
        ..request.clone()
    };
    let write = Write {
        draft: own.draft.clone(),
        basis: own.basis.clone(),
        also: Ref::parse(&of.to_string()).into_iter().collect(),
        own: first(),
        author: saved.author,
    };
    let talk = Some(Conversation::Copied);
    let target = own.target.map(|own| (own.id(), own.part()));
    let (made, mut changes) = match (own.action, target, next) {
        (Action::New, ..) => create(ids, &checked, &write, talk)?,
        (Action::Revise, Some((id, Some(from))), Some(next)) => {
            revise(ids, &checked, (id, next, from), &write, talk)?
        }
        (_, Some(_), _) => (of, Vec::new()),
        _ => return Err(Reason::NoKnowledge.into()),
    };
    let made = (made != of).then_some(made);
    let Some(to) = made.or(own.target) else {
        return Err(Reason::NoKnowledge.into());
    };
    // 取り消してから足す。同じ参照と役割のものを、入れ替えられる
    let cancel = saved.cancel.iter();
    changes.extend(cancel.map(|(id, reason)| Change::CancelEvidence {
        id: *id,
        reason: *reason,
    }));
    changes.extend(own.remove.iter().map(|own| Change::Unrelate(*own)));
    changes.extend(saved.evidence.iter().map(|own| {
        Change::Evidence(Evidence {
            knowledge: to.id(),
            ..own.clone()
        })
    }));
    // 置き換える知識の根拠は、案を出した後に足されたものも含めて、すべて引き継ぐ。送れないものがあっても、示さない
    let given = own.evidence.iter();
    let mut given: BTreeSet<_> = given.map(|own| (own.to.to_string(), own.role)).collect();
    for own in &read.kept {
        if given.insert((own.to.to_string(), own.role)) {
            changes.extend(copy_evidence(ids, to, own));
        }
    }
    changes.extend(relate(ids, to, None, &own.relations)?);
    changes.extend(own.forget.iter().map(|own| Change::Forget(*own)));
    let examples = saved.texts.iter();
    let examples = examples.filter(|own| matches!(own.0, Field::Show | Field::Hide));
    changes.extend(examples.map(|own| Change::Exemplify {
        knowledge: to.id(),
        id: own.2,
    }));
    let replaces = own.replaces.iter().map(|own| (Relation::Supersedes, *own));
    changes.extend(relate(ids, to, None, &replaces.collect::<Vec<_>>())?);
    for old in &own.replaces {
        changes.extend(set_state(old.id(), State::Superseded, Some(to.id()))?);
    }
    if let Some(value) = read.loosened() {
        let (to, reason) = ([(to, value)].into(), None);
        changes.push(Change::Loosen { to, reason });
    }
    if own.action == Action::Retire {
        let next = own.replaced_by.map(|own| own.id());
        changes.extend(set_state(to.id(), State::Retired, next)?);
    }
    Ok((changes, made))
}
