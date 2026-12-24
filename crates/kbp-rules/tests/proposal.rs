//! 変更案の規則。機械検査、直しと取り下げの順、値の元。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::actors::{Actor, ActorKind, Actors, By, Claim, Given, Origin, Standing};
use kbp_rules::change::{Change, Channel, EventKind, Field, Operation, Outcome, Request, State};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::knowledge::{
    self, Depth, Draft, Excerpt, Impact, NewEvidence, Proof, Relation, Sort, Support, Work,
};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::*;
use kbp_rules::reason::{Place, Reason, Reject};
use kbp_rules::refs::Ref;
use kbp_rules::visibility::{Conversation, Reader, Scope};
use kbp_rules::written::Basis;

const DOC: &str = "wmh:doc/01QAP30VM0NM418HTA2QJPQM4A@1";
const REPORT: &str = "wmh:report/01QAP30VM0NM418HTA2QJPQM4A";

fn id(number: u128) -> Ulid {
    Ulid::from_bits(number)
}

fn known(number: u128, version: u64) -> Obj {
    Obj::new(Kind::Knowledge, id(number), Some(version)).unwrap()
}

fn to(own: &str) -> Ref {
    Ref::parse(own).unwrap()
}

fn key() -> String {
    format!("{}{}", "sk-ant-", "a1B2".repeat(6))
}

fn draft() -> Draft {
    let text = String::from;
    Draft {
        sort: Some(Sort::Method),
        title: text("題"),
        summary: text("要点"),
        applies_when: text("場面"),
        not_when: text("ほかの場面"),
        env_note: text("環境"),
        exceptions: vec![text("例外")],
        checked_scope: text("範囲\n欠落"),
        body: text("## 本文\n\n一行"),
        works: vec![Work::Build],
        topics: vec![text("対象")],
        cues: vec![text("語")],
        support: Some(Support::Confirmed),
        impact: Some(Impact::High),
    }
}

fn proof(own: &str, role: Proof) -> NewEvidence {
    let body = "抜粋".into();
    NewEvidence {
        to: to(own),
        role,
        depth: Depth::Checked,
        excerpt: Some(Excerpt {
            body,
            copied: false,
        }),
        note: Some("補足".into()),
    }
}

/// `on` のときだけ、1件の並び
fn some<T>(on: bool, own: T) -> Vec<T> {
    on.then_some(own).into_iter().collect()
}

/// 種類ごとの、すべての検査を通る変更案。対象は、知識9の第2版
fn good(action: Action) -> Proposal {
    let new = action == Action::New;
    let ties = matches!(action, Action::Revise | Action::Link);
    let mut draft = draft();
    match action {
        Action::New => {}
        Action::Revise => draft.title = "新しい題".into(),
        Action::Link | Action::Retire => draft = Draft::default(),
    }
    Proposal {
        action,
        draft,
        about: if new { "" } else { "何を変えるか" }.into(),
        reason: "一行目\n理由".into(),
        target: (!new).then(|| known(9, 2)),
        replaces: some(new, known(8, 1)),
        replaced_by: (action == Action::Retire).then(|| known(8, 1)),
        basis: some(ties || new, to(DOC)),
        evidence: some(ties, proof(REPORT, Proof::Case)),
        cancel: some(ties, (id(20), "誤り".into())),
        relations: some(ties, (Relation::General, known(7, 1))),
        remove: some(ties, id(30)),
        show: some(new, "出る作業".into()),
        hide: some(new, "出ない作業".into()),
    }
}

/// 知識9の第2版には、根拠20と、知識8への関係30（前提）と31（置き換え）がある
fn seen() -> Seen {
    let state = State::Current;
    Seen {
        closed: vec![],
        target: Some(Target {
            now: knowledge::Current {
                version: 2,
                rev: 4,
                state,
                evidence: vec![(id(20), to(REPORT), Proof::Case)],
                relations: vec![
                    (id(30), Relation::Premise, known(8, 1)),
                    (id(31), Relation::Supersedes, known(6, 1)),
                ],
            },
            own: draft().checked(&request()).unwrap(),
            basis: [DOC.to_owned()].into(),
        }),
        newest: [(id(9), (2, state)), (id(8), (1, state))].into(),
        edges: vec![
            (Relation::Premise, id(9), id(8)),
            (Relation::Supersedes, id(9), id(6)),
        ],
    }
}

fn request() -> Request {
    Request {
        op: id(1),
        operation: Operation::ProposalAdd,
        given: Given::default(),
        checked: Err(Reason::KindUnknown),
        channel: Channel::Cli,
        source: None,
        at: Time(1),
        source_failed: None,
        secret_checked: false,
        dry_run: false,
    }
}

fn failed(own: &Proposal, seen: &Seen) -> Vec<(Check, Reason, String)> {
    let all = own.examine(false, seen).into_iter();
    all.map(|(check, own)| {
        let place = own.place.map(|own| own.to_string());
        (check, own.reason, place.unwrap_or_default())
    })
    .collect()
}

fn long(size: usize) -> String {
    "長".repeat(size)
}

fn newest(seen: &mut Seen, number: u128, version: u64, state: State) {
    seen.newest.insert(id(number), (version, state));
}

/// 根拠と関係を、足しも取り消しもしない
fn bare(own: &mut Proposal) {
    (own.evidence, own.cancel, own.relations, own.remove) = Default::default();
}

/// 通る変更案を一か所だけ壊すと、その検査だけが、壊した場所を示して外れる
#[test]
fn each_check_fails_alone() {
    use Action::*;
    use Check::*;
    type Break = fn(&mut Proposal, &mut Seen);
    for action in Action::ALL {
        assert_eq!(failed(&good(action), &seen()), [], "{action:?}");
    }
    // 種類、壊し方、外れる検査、理由、場所
    #[rustfmt::skip]
    let cases: &[(Action, Break, Check, Reason, &str)] = &[
        (New, |own, _| own.reason = " \n".into(), Fields, Reason::Lacking, ""),
        (New, |own, _| own.show.clear(), Fields, Reason::Lacking, ""),
        (New, |own, _| own.draft.title = long(121), Fields, Reason::BadKnowledge, "title"),
        (New, |own, _| own.show[0] = long(241), Fields, Reason::BadKnowledge, "show の1番目"),
        (New, |own, _| own.hide.push(String::new()), Fields, Reason::BadKnowledge, "hide の2番目"),
        (New, |own, _| own.hide = vec!["例".into(); 21], Fields, Reason::TooManyItems, "hide"),
        (New, |own, _| own.draft.works = vec![Work::Fix; 2], Fields, Reason::BadWorks, "works"),
        (New, |own, _| own.draft.checked_scope = "一\n## 本文".into(), Fields, Reason::HeadingInText, "checked_scope"),
        (New, |own, _| own.draft.not_when = "## 例外".into(), Fields, Reason::HeadingInText, "not_when"),
        (New, |own, _| own.replaces.push(known(8, 1)), Fields, Reason::BadRelation, "replaces の2番目"),
        (New, |own, _| own.replaces[0] = known(8, 2), Base, Reason::KnowledgeChanged, "replaces の1番目"),
        (New, |_, seen| newest(seen, 8, 1, State::Superseded), Base, Reason::NotCurrent, "replaces の1番目"),
        (New, |own, _| own.draft.body = format!("一\n{}", key()), Secret, Reason::SecretFound, "body の2行目"),
        (New, |own, _| own.hide[0] = key(), Secret, Reason::SecretFound, "hide の1番目"),
        (New, |own, _| own.basis.push(to(&format!("{DOC}#sec={}", key()))), Secret, Reason::SecretFound, "basis の2番目"),
        (Revise, |own, _| own.about.clear(), Fields, Reason::Lacking, ""),
        (Revise, |own, _| own.about = "a\nb".into(), Fields, Reason::BadKnowledge, "about"),
        (Revise, |own, _| own.reason = long(1001), Fields, Reason::BadKnowledge, "reason"),
        (Revise, |own, _| own.cancel.clear(), Fields, Reason::EvidenceRepeated, "evidence の1番目の ref"),
        (Revise, |own, _| own.cancel.push(own.cancel[0].clone()), Fields, Reason::NoEvidence, "cancel_evidence の2番目"),
        (Revise, |own, _| own.cancel[0].1 = long(1001), Fields, Reason::BadKnowledge, "cancel_evidence の1番目の reason"),
        (Revise, |own, _| own.cancel[0].1 = key(), Secret, Reason::SecretFound, "cancel_evidence の1番目の reason"),
        (Revise, |own, _| own.evidence[0].note = Some(key()), Secret, Reason::SecretFound, "evidence の1番目の note"),
        (Revise, |own, _| own.evidence[0].note = Some(long(1001)), Fields, Reason::BadKnowledge, "evidence の1番目の note"),
        (Revise, |own, _| own.remove[0] = id(99), Fields, Reason::NoRelation, "remove_relations の1番目"),
        (Revise, |own, _| own.remove[0] = id(31), Fields, Reason::UseReplaces, "remove_relations の1番目"),
        (Revise, |own, _| own.relations[0].0 = Relation::Supersedes, Fields, Reason::UseReplaces, "relations の1番目"),
        (Revise, |own, _| own.relations[0].1 = known(9, 1), Fields, Reason::BadRelation, "relations の1番目"),
        (Revise, |own, _| { bare(own); own.draft = draft() }, Fields, Reason::NoChange, ""),
        (Revise, |_, seen| newest(seen, 9, 3, State::Current), Base, Reason::KnowledgeChanged, "target"),
        (Revise, |_, seen| newest(seen, 9, 2, State::Retired), Base, Reason::NotCurrent, "target"),
        (Link, |own, _| bare(own), Fields, Reason::NoChange, ""),
        (Link, |_, seen| seen.edges.push((Relation::General, id(7), id(9))), Cycle, Reason::Cycle, "relations の1番目"),
        (Retire, |own, _| own.replaced_by = Some(known(9, 2)), Fields, Reason::BadState, "replaced_by"),
        (Retire, |own, _| own.target = None, Fields, Reason::Lacking, ""),
        (Retire, |_, seen| newest(seen, 8, 1, State::Retired), Base, Reason::NotCurrent, "replaced_by"),
        (Retire, |_, seen| seen.edges.push((Relation::Supersedes, id(9), id(8))), Cycle, Reason::Cycle, "replaced_by"),
    ];
    for (at, (action, ruin, check, reason, place)) in cases.iter().enumerate() {
        let (mut own, mut seen) = (good(*action), seen());
        ruin(&mut own, &mut seen);
        let found = failed(&own, &seen);
        assert_eq!(found, [(*check, *reason, (*place).to_owned())], "{at}");
        // 確かめた印は、秘密の検査だけを外す
        let checked = own.examine(true, &seen);
        assert_eq!(checked.is_empty(), *check == Secret, "{at}");
    }
    // 根拠と関係を足すだけなら、置き換え済みでもよい
    let mut old = seen();
    old.newest.insert(id(9), (2, State::Superseded));
    assert_eq!(failed(&good(Link), &old), []);
    // 本文の元だけを直すのも、変わる所になる
    let mut own = good(Revise);
    own.draft = draft();
    bare(&mut own);
    assert_eq!(failed(&own, &seen()).len(), 1);
    own.basis.clear();
    assert_eq!(failed(&own, &seen()), []);
}

/// 外れたものは、一つ目で止めずに全部を返し、並びは、いつも検査の順
#[test]
fn every_failure_is_told_in_order() {
    let mut own = good(Action::New);
    own.draft = Draft {
        summary: long(241),
        body: key(),
        title: String::new(),
        ..own.draft
    };
    (own.reason, own.show) = Default::default();
    own.replaces[0] = known(8, 2);
    let all = own.examine(false, &seen());
    assert_eq!(all[0].1.missing, ["title", "reason", "show"]);
    let codes: Vec<_> = all.iter().map(|own| own.0.name()).collect();
    assert_eq!(codes, ["fields", "fields", "base", "secret"]);
    let link = Proposal {
        reason: String::new(),
        about: String::new(),
        target: None,
        cancel: vec![],
        remove: vec![],
        ..good(Action::Link)
    };
    let all = link.examine(false, &Seen::default());
    assert_eq!(all[0].1.missing, ["target", "about", "reason"]);
}

/// KBP-11。使えない参照があれば、対象と比べた結果は、何も言わない。中身を言い当てられるため
#[test]
fn kbp_11_a_closed_reference_hides_every_comparison() {
    let mut own = good(Action::Revise);
    own.draft = draft();
    own.cancel[0].0 = id(77);
    own.remove[0] = id(78);
    let closed = (Place::Named("target"), Reason::RefWithheld, own.target);
    let hidden = Seen {
        closed: vec![closed],
        edges: seen().edges,
        ..Seen::default()
    };
    let expected = (Check::Refs, Reason::RefWithheld, "target".to_owned());
    assert_eq!(failed(&own, &hidden), [expected]);
    assert_eq!(own.examine(false, &hidden)[0].1.refs, [known(9, 2)]);
}

/// 外れた所は、同じ種類の誤りでも、場所ごとに全部を返す
#[test]
fn every_place_of_a_failure_is_told() {
    let mut own = good(Action::Revise);
    own.about.clear();
    own.draft.works = vec![Work::Fix; 2];
    for all in [
        &mut own.draft.exceptions,
        &mut own.draft.topics,
        &mut own.draft.cues,
    ] {
        *all = vec!["語".into(); 21];
    }
    // 1番目は、取り消した根拠と同じなので足せる
    own.evidence = vec![proof(REPORT, Proof::Case); 3];
    own.relations = vec![own.relations[0]; 3];
    own.basis = vec![to(DOC); 51];
    own.remove = vec![id(30); 51];
    let all = failed(&own, &seen());
    let of = |reason| {
        let all = all.iter().filter(|own| own.1 == reason);
        all.map(|own| &*own.2).collect::<Vec<_>>()
    };
    assert_eq!(of(Reason::Lacking), [""]);
    assert_eq!(of(Reason::BadWorks), ["works"]);
    let many = ["exceptions", "topics", "cues", "basis", "remove_relations"];
    assert_eq!(of(Reason::TooManyItems), many);
    let second = ["evidence の2番目の ref", "evidence の3番目の ref"];
    assert_eq!(of(Reason::EvidenceRepeated), second);
    let second = ["relations の2番目", "relations の3番目"];
    assert_eq!(of(Reason::BadRelation), second);
}

/// KBP-11。送れない参照があれば、ほかの誤りや、直す変更案との食い違いより先に、それを返す
#[test]
fn kbp_11_a_withheld_reference_is_told_first() {
    let mut own = good(Action::Link);
    own.reason.clear();
    let evidence = Place::Part(Field::Reference, 1);
    let seen = Seen {
        closed: vec![
            (evidence, Reason::SourceUnknown, None),
            (Place::Relation(1), Reason::RefWithheld, None),
        ],
        ..seen()
    };
    let codes: Vec<_> = failed(&own, &seen).into_iter().map(|own| own.1).collect();
    assert_eq!(
        codes,
        [Reason::RefWithheld, Reason::Lacking, Reason::SourceUnknown]
    );
    let last = Revised {
        seen: 1,
        ..last(State::Withdrawn, true)
    };
    for last in [None, Some((&last, 5))] {
        let talk = Some(Conversation::NoFile);
        let known = |own: &Basis| Ok::<_, Reject>(open(own));
        let author = By::Wmh(id(3));
        let done = write(
            &mut ids(),
            &request(),
            author,
            &own,
            last,
            &seen,
            talk,
            known,
        );
        assert_eq!(done.unwrap_err().reason, Reason::RefWithheld);
    }
}

/// 古い版への改訂は、今の版と同じ内容でも、版の食い違いとして断る
#[test]
fn a_stale_revision_is_a_conflict_even_when_nothing_changes() {
    let mut own = good(Action::Revise);
    bare(&mut own);
    (own.draft, own.target) = (draft(), Some(known(9, 1)));
    let expected = (Check::Base, Reason::KnowledgeChanged, "target".to_owned());
    assert_eq!(failed(&own, &seen()), [expected]);
}

/// KBP-16。循環のない関係に足すと循環になるかは、足した後の全体を調べたのと同じ。種類は混ぜない
#[test]
fn kbp_16_a_cycle_is_found_exactly_when_there_is_one() {
    let mut seed = 7_u64;
    let mut roll = |most: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % most
    };
    let kinds = [Relation::Premise, Relation::General, Relation::Supersedes];
    // 矢の先のないものを、順に外す。残れば循環している
    let looped = |edges: &[(Relation, Ulid, Ulid)], kind| {
        let mut left: Vec<_> = edges.iter().filter(|own| own.0 == kind).collect();
        loop {
            let from: BTreeSet<_> = left.iter().map(|own| own.1).collect();
            let before = left.len();
            left.retain(|own| from.contains(&own.2));
            if left.len() == before {
                return before > 0;
            }
        }
    };
    let (mut met, mut free) = (0, 0);
    for _ in 0..3000 {
        let mut edges: Vec<(Relation, Ulid, Ulid)> = Vec::new();
        for _ in 0..roll(12) {
            let mut end = || id(6 + u128::from(roll(5)));
            let (from, to) = (end(), end());
            let edge = (kinds[roll(3) as usize], from, to);
            edges.push(edge);
            if looped(&edges, edge.0) {
                edges.pop();
            }
        }
        let kind = kinds[roll(3) as usize];
        let other = known(6 + u128::from(roll(3)), 1);
        let retire = kind == Relation::Supersedes;
        let mut own = good(if retire { Action::Retire } else { Action::Link });
        let added = match retire {
            true => (kind, other.id(), id(9)),
            false => (kind, id(9), other.id()),
        };
        (own.replaced_by, own.relations) = match retire {
            true => (Some(other), vec![]),
            false => (None, vec![(kind, other)]),
        };
        let mut seen = seen();
        seen.newest.insert(other.id(), (1, State::Current));
        seen.edges.clone_from(&edges);
        edges.push(added);
        let expected = looped(&edges, kind);
        let found = failed(&own, &seen).iter().any(|own| own.0 == Check::Cycle);
        assert_eq!(found, expected, "{edges:?}");
        *if expected { &mut met } else { &mut free } += 1;
    }
    assert!(met > 100 && free > 100, "{met} {free}");
}

fn ids() -> impl FnMut() -> Ulid {
    let mut next = 100;
    move || {
        next += 1;
        id(next)
    }
}

/// 一つだけの元を、どこにも送れるものとする
fn open(own: &Basis) -> BTreeMap<Obj, Scope> {
    [(own.first(), Scope::OPEN)].into()
}

fn written(own: &Proposal, last: Option<&Revised>) -> Result<Outcome, Reject> {
    let talk = Some(Conversation::NoFile);
    let (ids, request, seen) = (&mut ids(), request(), seen());
    let known = |own: &Basis| Ok::<_, Reject>(open(own));
    let last = last.map(|own| (own, 5));
    write(ids, &request, By::Wmh(id(3)), own, last, &seen, talk, known)
}

fn last(state: State, readable: bool) -> Revised {
    let now = Current {
        version: 2,
        state,
        action: Action::Revise,
        target: Some(id(9)),
        authors: vec![By::Name(id(50)), By::Wmh(id(60))],
        source: None,
        readable,
    };
    Revised {
        id: id(40),
        seen: 2,
        now: Some(now),
    }
}

/// 値の元には、対象、置き換える知識、根拠、本文の元、前の版のすべてが入る。`links` で返すのは、本文の元、対象、
/// 置き換える知識だけ。文章は、全部が一度ずつ書かれる
#[test]
fn kbp_8_a_proposal_is_tied_to_everything_it_shows() {
    let sources = |own: &Proposal, last| {
        let changes = written(own, last).unwrap().changes;
        let (mut all, mut cited, mut texts) = (vec![], vec![], vec![]);
        for change in changes {
            match change {
                Change::Create(new) => {
                    for (obj, own) in new.iter().filter(|own| own.0.kind() == Kind::Proposal) {
                        all.extend(own.basis.iter().map(|own| own.first().to_string()));
                        assert_eq!(obj.part(), Some(if last.is_some() { 5 } else { 1 }));
                    }
                }
                // 発端はないので、本文の元だけ
                Change::Refs { all, .. } => cited.extend(all.iter().map(ToString::to_string)),
                Change::Text(own) => texts.push((own.field, own.body)),
                Change::Event(own) => {
                    assert_eq!((own.kind, last.is_some()), (EventKind::State, true))
                }
                _ => {}
            }
        }
        (all, cited, texts)
    };
    let doc = DOC.replace("@1", "");
    let [nine, eight] = [known(9, 2), known(8, 1)].map(|own| own.to_string());
    let (all, cited, texts) = sources(&good(Action::New), None);
    assert_eq!(all, [&*doc, &eight]);
    assert_eq!(cited, [DOC, &*eight]);
    // 何を変えるかを省けば、要点になる
    assert!(texts.contains(&(Field::About, "要点".into())) && texts.len() == 14);
    let open = last(State::Returned, true);
    let (all, cited, _) = sources(&good(Action::Revise), Some(&open));
    let before = format!("kbp:proposal/{}@2", id(40));
    assert_eq!(all, [doc, nine.clone(), REPORT.into(), before]);
    assert_eq!(cited, [DOC, &nine]);
    let (.., texts) = sources(&good(Action::Retire), None);
    assert!(texts.contains(&(Field::Title, "題".into())));
}

/// 直しと取り下げは、送れるか、今の版か、終わっていないか、の順に見る。取り下げは、書いた担当か人だけ
#[test]
fn a_revision_or_withdrawal_is_refused_in_order() {
    let own = good(Action::Revise);
    let old = |own: Revised| Revised { seen: 1, ..own };
    let refused = |last: Revised| written(&own, Some(&last)).unwrap_err().reason;
    let done = State::Withdrawn;
    assert_eq!(refused(old(last(done, false))), Reason::RefWithheld);
    assert_eq!(refused(old(last(done, true))), Reason::ProposalChanged);
    assert_eq!(refused(last(done, true)), Reason::ProposalFinished);
    let mut none = last(done, true);
    none.now = None;
    assert_eq!(refused(none), Reason::NoProposal);
    let other = written(&good(Action::Link), Some(&last(State::Open, true)));
    assert_eq!(other.unwrap_err().reason, Reason::OtherTarget);

    let actor = |number, kind, linked: Option<Ulid>| {
        let (text, name) = (id(1), None);
        let own = Actor {
            id: id(number),
            kind,
            origin: linked.map_or(Origin::Wmh, |own| {
                let linked = Some(own);
                Origin::Kbp { text, name, linked }
            }),
            seen: linked.is_none().then_some((Standing::Active, Time(1))),
            source: None,
        };
        (own.id, own)
    };
    let agents = [51, 60, 61].map(|own| actor(own, ActorKind::Agent, None));
    let more = [
        actor(50, ActorKind::Agent, Some(id(51))),
        actor(70, ActorKind::Person, None),
    ];
    let actors = Actors {
        all: agents.into_iter().chain(more).collect(),
        automation: Some(id(1)),
    };
    let withdraw = |who: u128, last: Revised, reader: Reader| {
        let given = Given {
            actor_arg: Some(Claim::Wmh(id(who))),
            reader_arg: Some(reader),
            ..Given::default()
        };
        let caller = actors
            .caller(given.named().unwrap(), Err(Reason::KindUnknown))
            .unwrap();
        let done = withdraw(&mut ids(), &request(), &actors, &caller, &last, "", None);
        done.map(|own| own.items[0].state).map_err(|own| own.reason)
    };
    let gone = Ok(Some(State::Withdrawn));
    let open = |readable| last(State::Open, readable);
    // 前の版を書いた担当と、名前で書いた後に結んだ同じ人は、読めなくなっていても取り下げられる
    for (who, last, expected) in [
        (60, open(false), gone),
        (51, open(false), gone),
        (61, open(true), Err(Reason::NotAuthor)),
        (61, old(last(done, false)), Err(Reason::RefWithheld)),
        (60, old(last(done, true)), Err(Reason::ProposalChanged)),
        (60, last(done, true), Err(Reason::ProposalFinished)),
    ] {
        assert_eq!(withdraw(who, last, Reader::AnyAi), expected, "{who}");
    }
    assert_eq!(withdraw(70, open(true), Reader::Human), gone);
}
