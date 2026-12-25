//! 代理の記録を、判断したとされた本人が、認めるか取り消す（`docs/detail.md` の4章「代理の記録」）。
//!
//! 元に戻せるかは、取り消す時点の状態で決める。ほかの判断で採用された変更は、消さない（KBP-32）。

use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::actors::{Actors, By, Caller};
use crate::cause::Cause;
use crate::change::{Change, Field, Item, Outcome, Request, Source, State};
use crate::decision::{item, told};
use crate::ids::Ulid;
use crate::knowledge::{Kept, Knowledge, Relation, copy_evidence, copy_text, restore, set_state};
use crate::mark;
use crate::names::names;
use crate::objects::{Kind, Obj};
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
        ExampleGone = "example_gone",
        WordGone = "word_gone",
        EvidenceBack = "evidence_back",
        RelationBack = "relation_back",
        /// 外した同義語が、ほかの対象の語の同義語か名前になっている
        WordTaken = "word_taken",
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
            Self::ExampleGone => "採用で足した照合例が、もう外されている",
            Self::WordGone => "採用で足した語が、もう辞書から外されている",
            Self::WordTaken => "採用で外した同義語が、ほかの対象の語に結ばれている",
            Self::EvidenceBack => "採用で取り消した根拠と同じものが、足し直されている",
            Self::RelationBack => "採用で外した関係と同じものが、足し直されている",
            Self::Cycle => "外した関係を戻すと、後から足された関係と循環する",
            Self::Validity => "採用の後に、知識の有効性か置き換え先が変わっている",
            Self::Proposal => "判断の後に、変更案が直されたか、ほかの判断をされている",
            Self::Copies => "取り消した根拠の写しが、統合した先の知識に残っている",
        }
    }

    /// 残ったもののすべてを書いた文
    pub fn told(all: &[Self]) -> String {
        let head = match all {
            [Self::Copies] => "取り消して元に戻したが、消していないものがある",
            _ => "取り消したが、元に戻していない",
        };
        let all: Vec<_> = all.iter().map(|own| own.message()).collect();
        format!("{head}：{}", all.join("、"))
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
    /// 採用で使い、ほかの採用では使っていない投入と、戻る状態
    pub entries: Vec<(Ulid, State)>,
    /// 採用だけにある。`words` では、代わりに `words` がある
    pub since: Option<Since>,
    /// `words` の採用の、戻せない訳のすべて
    pub words: Option<Vec<Left>>,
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
    /// 後から採用されて、取り消されていない変更の、変更案の版
    pub changed: BTreeSet<Cause>,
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
    /// 足した照合例と、今もあるか
    pub examples: Vec<(Ulid, bool)>,
    /// 外した照合例
    pub forgotten: Vec<Ulid>,
    /// 置き換えた知識の今の版と、置き換え先が、今もこの知識か
    pub replaced: Vec<(Obj, bool)>,
    /// 足した根拠の写しを持つ、統合した先の知識の今の版
    /// と、その根拠の指す先
    pub copies: Vec<(Obj, BTreeSet<Cause>)>,
    /// 元に戻すと、この知識に戻る、前に取り消した根拠の写しの、指す先
    pub copied: BTreeSet<Cause>,
    /// 改訂なら、採用の前の版
    pub back: Option<Back>,
    /// 辞書に同義語を入れたか
    pub taught: bool,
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
    /// 判断した版
    pub of: Obj,
    /// 元に戻したなら、変更案の新しい状態
    pub to: Option<State>,
    /// 前の版の中身で作った版
    pub made: Option<u64>,
}

impl Since {
    /// 戻せない訳のすべて。`edges` は、今ある前提、一般化、置き換え
    fn left(&self, edges: &[Edge]) -> Vec<Left> {
        let mut all = Vec::new();
        let mut put = |on: bool, own| all.extend(on.then_some(own));
        let writes = matches!(self.action, Action::New | Action::Revise);
        if writes {
            let same = self.made.is_some_and(|own| self.same.contains(&own));
            put(self.state != State::Current, Left::NotCurrent);
            put(!same, Left::Revised);
            let changed = !self.changed.is_empty() && self.action == Action::New;
            put(changed, Left::Changed);
        }
        match self.action {
            Action::Retire => {
                let same = (self.state, self.replaced_by) == (State::Retired, self.next);
                put(!same, Left::Validity);
            }
            Action::New | Action::Scope | Action::Words => {}
            Action::Revise | Action::Link => {
                put(self.evidence.contains(&None), Left::EvidenceGone);
                let gone = self.relations.iter().any(|own| own.0.is_none());
                put(gone, Left::RelationGone);
                put(self.examples.iter().any(|own| !own.1), Left::ExampleGone);
                put(self.cancelled.iter().any(|own| own.1), Left::EvidenceBack);
                put(self.removed.iter().any(|own| own.3), Left::RelationBack);
                put(self.loops(edges), Left::Cycle);
            }
        }
        all
    }

    /// 戻すときに外す、今ある関係。作った知識は廃止で残るので、置き換えだけを外す。足し直すのは `removed`
    fn untied(&self) -> impl Iterator<Item = (Ulid, Relation, Obj)> {
        let all = self.relations.iter();
        let all = all.filter(|own| self.action != Action::New || own.1 == Relation::Supersedes);
        all.filter_map(|(id, kind, to)| Some(((*id)?, *kind, *to)))
    }

    /// 戻した後に、足し直した関係で循環するか
    fn loops(&self, edges: &[Edge]) -> bool {
        let of = self.now.id();
        let gone: Vec<Edge> = self.untied().map(|own| (own.1, of, own.2.id())).collect();
        let kept = edges.iter().copied().filter(|own| !gone.contains(own));
        let back = self.removed.iter().map(|own| (own.1, of, own.2.id()));
        let after: Vec<Edge> = kept.chain(back.clone()).collect();
        let mut back = back.filter(|own| matches!(own.0, Relation::Premise | Relation::General));
        back.any(|(kind, from, to)| reaches(&after, kind, to, from))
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
                changes.extend(set_state(id, State::Retired, None)?);
                items.push(item(self.now, State::Retired));
                for (old, _) in self.replaced.iter().filter(|own| own.1) {
                    changes.extend(set_state(old.id(), State::Current, None)?);
                    items.push(item(*old, State::Current));
                }
            }
            Action::Retire => {
                changes.extend(set_state(id, State::Current, None)?);
                items.push(item(self.now, State::Current));
            }
            Action::Link => items.push(item(self.now, self.state)),
            // `scope` は、代わりには記録できない。`words` は、知識を変えない
            Action::Scope | Action::Words => return Err(Reason::NoRecord.into()),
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
        // 作った知識の根拠と照合例は、廃止した後も残す
        let kept = self.action == Action::New;
        let examples = self.examples.iter().filter(|_| !kept);
        changes.extend(examples.map(|own| Change::Forget(own.0)));
        changes.extend(self.forgotten.iter().map(|own| Change::Recall(*own)));
        let added = self.evidence.iter().flatten();
        for id in added.filter(|_| !kept) {
            let (reason, text) = copy_text(ids, Field::Reason, reason);
            changes.extend(text);
            changes.push(Change::CancelEvidence { id: *id, reason });
        }
        changes.extend(self.untied().map(|own| Change::Unrelate(own.0)));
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
fn checked<'a>(
    actors: &Actors,
    caller: &Caller,
    asked: &Asked,
    own: Option<&'a Recorded>,
) -> Result<&'a Recorded, Reject> {
    let found = own.and_then(|own| Some((own, own.decided?)));
    let (own, decided) = found.ok_or(Reason::NoRecord)?;
    let reason = match asked.act {
        _ if !actors.same_person(decided, caller.by) => Reason::ReviewByOther,
        _ if own.reviewed => Reason::AlreadyReviewed,
        Act::Cancel if asked.reason.trim().is_empty() => {
            let missing = ["reason"].into();
            let own = Reason::Lacking.into();
            return Err(Reject { missing, ..own });
        }
        _ => return Ok(own),
    };
    // 人だけに返すので、参照を出してよい
    let refs = [own.of].into();
    Err(Reject {
        refs,
        ..reason.into()
    })
}

impl Recorded {
    /// 残ったものがある知識に、見直しの印を付ける
    /// `causes` は、残したものを送れない相手には印を見せない知識と、残したもののきっかけ
    fn mark(
        &self,
        ids: &mut dyn FnMut() -> Ulid,
        reason: &Worded,
        causes: &[(Obj, BTreeSet<Cause>)],
        outcome: &mut Outcome,
    ) {
        let known = |own: &&(Obj, _)| own.0.kind() == Kind::Knowledge;
        for own in outcome.left.iter().filter(known) {
            let causes = causes.iter().find(|one| one.0 == own.0);
            let causes = causes.map(|own| &own.1);
            let marked = mark::left(ids, own, self.of, causes, reason);
            outcome.changes.extend(marked);
        }
    }

    /// 取り消す。戻せなければ、変更案の状態も変えない。`reason` は、取り消した理由
    fn cancel(
        &self,
        ids: &mut dyn FnMut() -> Ulid,
        reason: &Worded,
        edges: &[Edge],
        outcome: &mut Outcome,
        done: &mut Review,
    ) -> Result<(), Reject> {
        let left = match (&self.since, &self.words) {
            (Some(own), _) => own.left(edges),
            (None, Some(own)) => own.clone(),
            (None, None) => {
                let moved = (self.now, self.state) != (self.of, self.to);
                moved.then_some(Left::Proposal).into_iter().collect()
            }
        };
        done.to = left.is_empty().then_some(self.before);
        let state = done.to.unwrap_or(self.state);
        outcome.items.push(item(self.now, state));
        // 戻せなくても、代理の記録の取り消しとして知らせる
        outcome.changes.push(changed(self.now, self.source.clone()));
        if done.to.is_none() {
            let of = self.since.as_ref().map_or(self.now, |own| own.now);
            outcome.left.push((of, left));
            // 戻せない訳は、後の変更から決まる。どれも送れなければ、印からも、あることが分からないようにする
            let since = self.since.as_ref().filter(|own| !own.changed.is_empty());
            let later = since.map(|own| (own.now, own.changed.clone()));
            self.mark(ids, reason, later.as_slice(), outcome);
            return Ok(());
        }
        if let Some(since) = &self.since {
            let (changes, items) = since.undo(ids, reason)?;
            outcome.changes.extend(changes);
            if since.taught {
                outcome.changes.push(Change::Unteach(self.of));
            }
            let of = &items[0];
            done.made = of.restored_from.and(of.obj.part());
            let ours = (!since.copied.is_empty()).then(|| (of.obj, since.copied.clone()));
            let copies = ours.into_iter().chain(since.copies.iter().cloned());
            let copies: Vec<_> = copies.collect();
            let left = copies.iter().map(|own| (own.0, [Left::Copies].into()));
            outcome.left.extend(left);
            outcome.items.extend(items);
            self.mark(ids, reason, &copies, outcome);
        }
        if self.words.is_some() {
            let own = [Change::Unteach(self.of), Change::Relearn(self.of)];
            outcome.changes.extend(own);
        }
        for (entry, state) in &self.entries {
            outcome.changes.push(Change::Reopen(*entry));
            outcome.items.push(item(Obj::entry(*entry), *state));
        }
        Ok(())
    }
}

/// 代理の記録を、まとめて認めるか、1件だけ取り消す。一つでも断れば、どれも行わない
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
    // 一緒に戻すと、互いの結果が変わる
    if all.len() > 1 && all.iter().any(|own| own.0.act == Act::Cancel) {
        return Err(Reason::CancelAlone.into());
    }
    let mut once = BTreeSet::new();
    if !all.iter().all(|own| once.insert(own.0.record)) {
        return Err(Reason::RecordRepeated.into());
    }
    let mut outcome = Outcome::default();
    for (asked, own) in all {
        let own = checked(actors, caller, asked, own.as_ref())?;
        let (body, talk) = (&asked.reason, conversation.clone());
        let (reason, text) = told(ids, request, Field::Reason, body, talk)?;
        outcome.changes.extend(text);
        let mut done = Review {
            record: asked.record,
            act: asked.act,
            reason,
            of: own.of,
            to: None,
            made: None,
        };
        if let (Act::Cancel, Some(id)) = (asked.act, reason) {
            let body = body.clone();
            own.cancel(ids, &Worded { id, body }, edges, &mut outcome, &mut done)?;
        } else if !outcome.items.iter().any(|item| item.obj == own.now) {
            outcome.items.push(item(own.now, own.state));
        }
        outcome.changes.push(Change::Review(done));
    }
    Ok(outcome)
}
