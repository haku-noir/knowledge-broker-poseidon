//! 代理の記録を、判断したとされた本人が、認めるか取り消す（`docs/detail.md` の4章「代理の記録」）。
//!
//! 元に戻せるかは、取り消す時点の状態で決める。ほかの判断で採用された変更は、消さない（KBP-32）。

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

use crate::actors::{Actors, By, Caller};
use crate::change::{Change, Field, Item, Outcome, Request, Source, State};
use crate::decision::{item, told};
use crate::ids::Ulid;
use crate::knowledge::{Kept, Knowledge, Relation, copy_evidence, copy_text, restore, set_state};
use crate::names::names;
use crate::objects::Obj;
use crate::proposal::{Action, Edge, changed, reaches};
use crate::reason::{Reason, Reject};
use crate::refs::{Ref, Worded};
use crate::visibility::{Conversation, Scope};

names! {
    Act {
        /// 自分の判断として認める
        Confirm = "confirm",
        Cancel = "cancel",
    }
    /// 取り消したが、元に戻せなかった訳。[`Self::Copies`] だけは、戻したうえで残ったもの
    Left {
        Revised = "revised",
        /// 有効でなくなっている
        NotCurrent = "not_current",
        /// 新しく作った知識に、後から採用された変更がある
        Changed = "changed",
        EvidenceGone = "evidence_gone",
        RelationGone = "relation_gone",
        EvidenceBack = "evidence_back",
        RelationBack = "relation_back",
        Cycle = "cycle",
        /// 廃止した知識の、有効性か置き換え先が違う
        Validity = "validity",
        /// 変更案が、直されたか、ほかの状態になっている
        Proposal = "proposal",
        /// 取り消した根拠の写しが、統合した先に残っている
        Copies = "copies",
    }
}

impl Left {
    /// 何が変わっていたか。対象の中身は入れない
    pub fn message(self) -> &'static str {
        match self {
            Self::Revised => "採用の後に、知識が改訂されている",
            Self::NotCurrent => "採用の後に、知識が廃止か置き換え済みになっている",
            Self::Changed => "作った知識に、後から採用された変更がある",
            Self::EvidenceGone => "採用で足した根拠が、もう取り消されている",
            Self::RelationGone => "採用で足した関係が、もう外されている",
            Self::EvidenceBack => "採用で取り消した根拠と同じものが、足し直されている",
            Self::RelationBack => "採用で外した関係と同じものが、足し直されている",
            Self::Cycle => "外した関係を戻すと、後から足された関係と循環する",
            Self::Validity => "採用の後に、知識の有効性か置き換え先が変わっている",
            Self::Proposal => "判断の後に、変更案が直されたか、ほかの判断をされている",
            Self::Copies => "取り消した根拠の写しが、統合した先の知識に残っている",
        }
    }
}

/// 確かめる記録の一つ
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub record: Ulid,
    pub act: Act,
    pub reason: String,
}

/// 確かめる記録の、判断と、今の状態
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recorded {
    /// 判断した版
    pub of: Obj,
    pub to: State,
    /// 代理の記録でなければ `None`
    pub decided: Option<By>,
    pub reviewed: bool,
    /// 変更案の今の版と状態、今の版の発端
    pub now: Obj,
    pub state: State,
    pub source: Option<Source>,
    /// 判断の前の状態。取り消された判断は、なかったものとする
    pub before: State,
    /// 採用で使った投入と、戻る状態、ほかに使っている採用
    pub entries: Vec<(Ulid, State, Vec<Ulid>)>,
    /// 採用だけにある
    pub since: Option<Since>,
}

/// 採用で変えた知識の、今の状態。取り消しで足し直したものは、元のものと同じとみなす
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Since {
    pub action: Action,
    /// 今の版
    pub now: Obj,
    pub state: State,
    pub replaced_by: Option<Ulid>,
    /// 今の版と、取り消しで中身を写したなら、その元をたどった版
    pub same: BTreeSet<u64>,
    /// 採用で作った版
    pub made: Option<u64>,
    /// 後から採用されて、取り消されていない変更があるか
    pub changed: bool,
    /// 廃止で付けた置き換え先
    pub next: Option<Ulid>,
    /// 足した根拠。もうなければ `None`
    pub evidence: Vec<Option<Ulid>>,
    /// 足した関係。同じく
    pub relations: Vec<(Option<Ulid>, Relation, Obj)>,
    /// 取り消した根拠と、同じものが足し直されているか
    pub cancelled: Vec<(Kept, bool)>,
    /// 外した関係。同じく
    pub removed: Vec<(Ulid, Relation, Obj, bool)>,
    /// 置き換えた知識の今の版と、置き換え先が、今もこの知識か
    pub replaced: Vec<(Obj, bool)>,
    /// 足した根拠の写しを持つ、統合した先の知識の今の版
    pub copies: Vec<Obj>,
    /// 改訂なら、採用の前の版
    pub back: Option<Back>,
}

/// 中身を戻す版と、これから作る版の番号
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Back {
    pub from: Obj,
    pub next: u64,
    pub own: Knowledge,
    /// 本文の元
    pub basis: Vec<Ref>,
    pub author: By,
    /// 今の値
    pub value: Scope,
}

/// `decision_reviews` の行と、一緒に変わる状態
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub record: Ulid,
    pub act: Act,
    /// 文章のID
    pub reason: Option<Ulid>,
    pub proposal: Ulid,
    /// 元に戻したなら、変更案の新しい状態
    pub to: Option<State>,
    /// 前の版の中身で作った版
    pub made: Option<u64>,
}

impl Since {
    /// 循環のほかの、戻せない訳のすべて
    fn left(&self) -> Vec<Left> {
        let mut all = Vec::new();
        let mut put = |on: bool, own| all.extend(on.then_some(own));
        let writes = matches!(self.action, Action::New | Action::Revise);
        if writes {
            let same = self.made.is_some_and(|own| self.same.contains(&own));
            put(self.state != State::Current, Left::NotCurrent);
            put(!same, Left::Revised);
            put(
                same && self.changed && self.action == Action::New,
                Left::Changed,
            );
        }
        match self.action {
            Action::Retire => {
                let same = (self.state, self.replaced_by) == (State::Retired, self.next);
                put(!same, Left::Validity);
            }
            Action::New => {}
            Action::Revise | Action::Link => {
                put(self.evidence.contains(&None), Left::EvidenceGone);
                let gone = self.relations.iter().any(|own| own.0.is_none());
                put(gone, Left::RelationGone);
                put(self.cancelled.iter().any(|own| own.1), Left::EvidenceBack);
                put(self.removed.iter().any(|own| own.3), Left::RelationBack);
            }
        }
        all
    }

    /// 戻すときの、循環を見る関係の動き。外すものと足すもの
    fn edges(&self) -> [Vec<Edge>; 2] {
        let edge = |(kind, to): (Relation, Obj)| (kind, self.now.id(), to.id());
        let gone = self.relations.iter().map(|own| edge((own.1, own.2)));
        let back = self.removed.iter().map(|own| edge((own.1, own.2)));
        let looped = |own: &Edge| matches!(own.0, Relation::Premise | Relation::General);
        [gone.collect(), back.filter(looped).collect()]
    }

    /// 関わる知識：変えた知識、置き換えた知識、足したか外した関係の相手
    fn touched(&self) -> impl Iterator<Item = Ulid> {
        let ties = self.relations.iter().map(|own| own.2.id());
        let ties = ties.chain(self.removed.iter().map(|own| own.2.id()));
        ties.chain([self.now.id()])
    }

    /// 元に戻す変更と、変わった知識。`reason` は、取り消した理由
    fn undo(
        &self,
        ids: &mut dyn FnMut() -> Ulid,
        reason: &Worded,
    ) -> Result<(Vec<Change>, Vec<Item>), Reject> {
        let id = self.now.id();
        let (mut changes, mut items) = (Vec::new(), Vec::new());
        match self.action {
            Action::New => {
                let ties = self.relations.iter();
                let ties = ties.filter(|own| own.1 == Relation::Supersedes);
                changes.extend(ties.filter_map(|own| own.0).map(Change::Unrelate));
                changes.extend(set_state(id, State::Retired, None)?);
                items.push(item(self.now, State::Retired));
                for (old, _) in self.replaced.iter().filter(|own| own.1) {
                    changes.extend(set_state(old.id(), State::Current, None)?);
                    items.push(item(*old, State::Current));
                }
                return Ok((changes, items));
            }
            Action::Retire => {
                changes.extend(set_state(id, State::Current, None)?);
                items.push(item(self.now, State::Current));
                return Ok((changes, items));
            }
            Action::Link => items.push(item(self.now, self.state)),
            Action::Revise => {
                let back = self.back.as_ref().ok_or(Reason::NoKnowledge)?;
                let (made, new) = restore(ids, back)?;
                changes.extend(new);
                items.push(Item {
                    ai: Some(back.value.ai.clone()),
                    restored_from: Some(back.from),
                    ..item(made, State::Current)
                });
            }
        }
        let of = items[0].obj;
        for id in self.evidence.iter().flatten() {
            let (reason, text) = copy_text(ids, Field::Reason, reason);
            changes.extend(text);
            changes.push(Change::CancelEvidence { id: *id, reason });
        }
        let ties = self.relations.iter();
        changes.extend(ties.filter_map(|own| own.0).map(Change::Unrelate));
        for (own, _) in &self.cancelled {
            changes.extend(copy_evidence(ids, of, own));
        }
        for (from, kind, to, _) in &self.removed {
            changes.push(Change::Relate {
                id: ids(),
                knowledge: id,
                kind: *kind,
                to: *to,
                copied_from: Some(*from),
            });
        }
        Ok((changes, items))
    }
}

/// 確かめる記録を、本人が確かめてよいか。`None` は、記録がない
fn checked(
    actors: &Actors,
    caller: &Caller,
    asked: &Asked,
    own: Option<&Recorded>,
) -> Result<(), Reject> {
    let found = own.and_then(|own| Some((own, own.decided?)));
    let (own, decided) = found.ok_or(Reason::NoRecord)?;
    let reason = match asked.act {
        _ if !actors.same_person(decided, caller.by) => Reason::ReviewNeedsPerson,
        _ if own.reviewed => Reason::AlreadyReviewed,
        Act::Cancel if asked.reason.trim().is_empty() => {
            let missing = ["reason"].into();
            let own = Reason::Lacking.into();
            return Err(Reject { missing, ..own });
        }
        _ => return Ok(()),
    };
    // 人だけに返すので、参照を出してよい
    let refs = [own.of].into();
    Err(Reject {
        refs,
        ..reason.into()
    })
}

/// 同じ知識か変更案に関わる取り消しと、同じ記録を、一緒に出していないか
fn apart(all: &[(Asked, Option<Recorded>)]) -> bool {
    let (mut records, mut touched) = (BTreeSet::new(), BTreeSet::new());
    all.iter().all(|(asked, own)| {
        let own = own.iter().filter(|_| asked.act == Act::Cancel);
        let ids = own.flat_map(|own| {
            let since = own.since.iter().flat_map(Since::touched);
            since.chain([own.of.id()])
        });
        let ids: BTreeSet<Ulid> = ids.collect();
        records.insert(asked.record) && ids.into_iter().all(|own| touched.insert(own))
    })
}

/// 取り消しごとの、戻せない訳。`edges` は、今ある前提、一般化、置き換え。一つずつ戻すときと、一緒に戻すときで、循環するかが
/// 違えば断る。順によって、結果が変わるため
fn lefts(all: &[(Asked, Option<Recorded>)], edges: &[Edge]) -> Result<Vec<Vec<Left>>, Reject> {
    let after = |all: &[&Since]| -> Vec<Edge> {
        let moved: Vec<_> = all.iter().map(|own| own.edges()).collect();
        let kept = edges.iter().filter(|own| {
            let mut gone = moved.iter().flat_map(|own| &own[0]);
            !gone.any(|edge| edge == *own)
        });
        let back = moved.iter().flat_map(|own| &own[1]);
        kept.chain(back).copied().collect()
    };
    let mut found = Vec::new();
    for (asked, own) in all {
        let own = own.iter().filter(|_| asked.act == Act::Cancel);
        found.extend(own.map(|own| match &own.since {
            Some(since) => (Some(since), since.left()),
            None => {
                let moved = (own.now, own.state) != (own.of, own.to);
                (None, moved.then_some(Left::Proposal).into_iter().collect())
            }
        }));
    }
    let fit = found.iter().filter(|own| own.1.is_empty());
    let together = after(&fit.filter_map(|own| own.0).collect::<Vec<_>>());
    for (since, left) in &mut found {
        let Some(since) = since.filter(|_| left.is_empty()) else {
            continue;
        };
        let [_, back] = since.edges();
        let looped = |edges: &[Edge]| {
            let mut back = back.iter();
            back.any(|(kind, from, to)| reaches(edges, *kind, *to, *from))
        };
        let alone = looped(&after(&[since]));
        if alone != looped(&together) {
            return Err(Reason::ReviewTogether.into());
        }
        left.extend(alone.then_some(Left::Cycle));
    }
    Ok(found.into_iter().map(|own| own.1).collect())
}

/// 代理の記録を、まとめて認めるか取り消す。一つでも断れば、どれも行わない
#[allow(clippy::too_many_arguments, reason = "どれも、呼ぶ側が別々に読む")]
pub fn review(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    actors: &Actors,
    caller: &Caller,
    all: &[(Asked, Option<Recorded>)],
    edges: &[Edge],
    conversation: Option<Conversation>,
) -> Result<Outcome, Reject> {
    if !caller.is_person_itself() {
        return Err(Reason::ReviewNeedsPerson.into());
    }
    for (asked, own) in all {
        checked(actors, caller, asked, own.as_ref())?;
    }
    if !apart(all) {
        return Err(Reason::ReviewTogether.into());
    }
    let mut lefts = lefts(all, edges)?.into_iter();

    let mut outcome = Outcome::default();
    let mut proposals: BTreeMap<Obj, State> = BTreeMap::new();
    let (mut knowledge, mut undone) = (Vec::new(), BTreeSet::new());
    for (asked, own) in all {
        let own = own.as_ref().ok_or(Reason::NoRecord)?;
        let talk = conversation.clone();
        let (reason, text) = told(ids, request, Field::Reason, &asked.reason, talk)?;
        outcome.changes.extend(text);
        let (mut to, mut made) = (None, None);
        if asked.act == Act::Cancel {
            let left = lefts.next().unwrap_or_default();
            if let (true, Some(id)) = (left.is_empty(), reason) {
                undone.insert(asked.record);
                to = Some(own.before);
                if let Some(since) = &own.since {
                    let body = asked.reason.clone();
                    let (changes, items) = since.undo(ids, &Worded { id, body })?;
                    outcome.changes.extend(changes);
                    let new = items.iter().find(|own| own.restored_from.is_some());
                    made = new.and_then(|own| own.obj.part());
                    knowledge.extend(items);
                    let copies = since.copies.iter();
                    outcome
                        .left
                        .extend(copies.map(|own| (*own, [Left::Copies].into())));
                }
            } else {
                let of = own.since.as_ref().map_or(own.now, |own| own.now);
                outcome.left.push((of, left));
            }
            // 戻せなくても、代理の記録の取り消しとして知らせる
            outcome.changes.push(changed(own.now, own.source.clone()));
            proposals.insert(own.now, to.unwrap_or(own.state));
        } else {
            proposals.entry(own.now).or_insert(own.state);
        }
        outcome.changes.push(Change::Review(Review {
            record: asked.record,
            act: asked.act,
            reason,
            proposal: own.of.id(),
            to,
            made,
        }));
    }
    let used = all.iter().filter(|own| undone.contains(&own.0.record));
    let used = used.flat_map(|own| own.1.iter().flat_map(|own| &own.entries));
    let mut entries = BTreeMap::new();
    for (entry, state, others) in used {
        if others.iter().all(|own| undone.contains(own)) {
            entries.insert(*entry, *state);
        }
    }
    outcome
        .changes
        .extend(entries.keys().map(|own| Change::Reopen(*own)));
    let entries = entries.iter().map(|own| item(Obj::entry(*own.0), *own.1));
    let proposals = proposals.iter().map(|own| item(*own.0, *own.1));
    outcome.items = proposals.chain(knowledge).chain(entries).collect();
    Ok(outcome)
}
