//! 代理の記録を確かめる規則。元に戻す条件の一つずつ、確かめてよい人、一緒に出せない取り消し。

use std::collections::BTreeSet;

use kbp_rules::actors::{Actor, ActorKind, Actors, By, Caller, Claim, Given, Origin, Standing};
use kbp_rules::change::{Change, Channel, Operation, Outcome, Request, State};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::knowledge::{Depth, Impact, Kept, Knowledge, Proof, Relation, Sort, Support};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::{Action, Edge};
use kbp_rules::reason::Reason;
use kbp_rules::refs::Ref;
use kbp_rules::review::*;
use kbp_rules::visibility::{Conversation, Reader, Scope};

fn id(number: u128) -> Ulid {
    Ulid::from_bits(number)
}

fn known(number: u128, version: u64) -> Obj {
    Obj::new(Kind::Knowledge, id(number), Some(version)).unwrap()
}

fn plan(number: u128, version: u64) -> Obj {
    Obj::new(Kind::Proposal, id(number), Some(version)).unwrap()
}

/// 70は人で、72はつなぐ前の名前。71は別の人、60はエージェント、80は自動処理
fn actors() -> Actors {
    let actor = |number, kind, linked: Option<Ulid>| {
        let (text, name) = (id(1), None);
        let own = Actor {
            id: id(number),
            kind,
            origin: linked.map_or(Origin::Wmh, |_| Origin::Kbp { text, name, linked }),
            seen: linked.is_none().then_some((Standing::Active, Time(1))),
            source: None,
        };
        (own.id, own)
    };
    let all = [
        actor(60, ActorKind::Agent, None),
        actor(70, ActorKind::Person, None),
        actor(71, ActorKind::Person, None),
        actor(72, ActorKind::Person, Some(id(70))),
        actor(80, ActorKind::Automation, None),
    ];
    Actors {
        all: all.into(),
        automation: Some(id(80)),
    }
}

fn called(who: u128, reader: Reader) -> Caller {
    let given = Given {
        actor_arg: Some(Claim::Wmh(id(who))),
        reader_arg: Some(reader),
        ..Given::default()
    };
    let named = given.named().unwrap();
    actors().caller(named, Err(Reason::KindUnknown)).unwrap()
}

fn request() -> Request {
    Request {
        op: id(1),
        operation: Operation::Review,
        given: Given::default(),
        checked: Err(Reason::KindUnknown),
        channel: Channel::Cli,
        source: None,
        source_failed: None,
        at: Time(1),
        secret_checked: false,
        dry_run: false,
    }
}

/// 戻せる採用。知識9の第2版を作ったか、変え、根拠20と関係30を足し、根拠21と関係31（知識7が前提）を外した。`new` は、知識8を
/// 置き換えた
fn since(action: Action) -> Since {
    let (new, retire) = (action == Action::New, action == Action::Retire);
    let version = if new { 1 } else { 2 };
    let ties = matches!(action, Action::Revise | Action::Link);
    let text = String::from;
    let own = Knowledge {
        sort: Sort::Finding,
        title: text("前の題"),
        summary: text("前の要点"),
        applies_when: None,
        not_when: None,
        env_note: None,
        exceptions: vec![],
        checked_scope: text("範囲"),
        body: text("本文"),
        works: vec![],
        topics: vec![],
        cues: vec![],
        support: Support::Confirmed,
        impact: Impact::High,
    };
    let kept = Kept {
        id: id(21),
        to: Ref::parse("wmh:report/01QAP30VM0NM418HTA2QJPQM4A").unwrap(),
        role: Proof::Case,
        depth: Depth::Checked,
        excerpt: None,
        note: None,
    };
    let kind = if new {
        Relation::Supersedes
    } else {
        Relation::General
    };
    Since {
        action,
        now: known(9, version),
        state: if retire {
            State::Retired
        } else {
            State::Current
        },
        replaced_by: retire.then(|| id(6)),
        same: [version].into(),
        made: (!retire && action != Action::Link).then_some(version),
        changed: false,
        next: retire.then(|| id(6)),
        evidence: if ties { vec![Some(id(20))] } else { vec![] },
        relations: if retire {
            vec![]
        } else {
            vec![(Some(id(30)), kind, known(8, 1))]
        },
        cancelled: if ties { vec![(kept, false)] } else { vec![] },
        removed: match ties {
            true => vec![(id(31), Relation::Premise, known(7, 1), false)],
            false => vec![],
        },
        replaced: if new {
            vec![(known(8, 1), true)]
        } else {
            vec![]
        },
        copies: vec![],
        back: (action == Action::Revise).then(|| Back {
            from: known(9, 1),
            next: 3,
            own,
            basis: vec![],
            author: By::Wmh(id(60)),
            value: Scope::OPEN,
        }),
    }
}

/// 番号 `record` の、70の判断の代理の記録
fn recorded(record: u128, since: Option<Since>) -> (Asked, Option<Recorded>) {
    let accepted = since.is_some();
    let to = if accepted {
        State::Accepted
    } else {
        State::Rejected
    };
    let own = Recorded {
        of: plan(record + 500, 1),
        to,
        decided: Some(By::Wmh(id(70))),
        reviewed: false,
        now: plan(record + 500, 1),
        state: to,
        source: None,
        before: if accepted {
            State::Returned
        } else {
            State::Open
        },
        entries: vec![],
        since,
    };
    let asked = Asked {
        record: id(record),
        act: Act::Cancel,
        reason: "決めていない".into(),
    };
    (asked, Some(own))
}

fn run(
    caller: &Caller,
    all: &[(Asked, Option<Recorded>)],
    edges: &[Edge],
) -> Result<Outcome, Reason> {
    let mut next = 1000;
    let mut ids = || {
        next += 1;
        id(next)
    };
    let talk = Some(Conversation::NoFile);
    let done = review(&mut ids, &request(), &actors(), caller, all, edges, talk);
    done.map_err(|own| own.reason)
}

/// 本人が、一緒に出す
fn sent(all: &[(Asked, Option<Recorded>)], edges: &[Edge]) -> Result<Outcome, Reason> {
    run(&called(70, Reader::Human), all, edges)
}

/// 設計書の「元に戻せるか」の表。条件を一つずつ外すと、その訳だけで戻せなくなり、知識は何も変わらない
#[test]
fn kbp_32_each_condition_alone_keeps_the_adoption() {
    use Action::*;
    type Break = fn(&mut Since);
    #[rustfmt::skip]
    let cases: &[(Action, Break, &[Left])] = &[
        (New, |_| {}, &[]),
        (New, |own| own.state = State::Superseded, &[Left::NotCurrent]),
        (New, |own| own.state = State::Retired, &[Left::NotCurrent]),
        (New, |own| (own.now, own.same) = (known(9, 2), [2].into()), &[Left::Revised]),
        (New, |own| own.changed = true, &[Left::Changed]),
        // 改訂を取り消して、中身を戻した版は、作った版と同じに見る
        (New, |own| (own.now, own.same) = (known(9, 3), [3, 1].into()), &[]),
        (New, |own| own.replaced[0].1 = false, &[]),
        (Revise, |_| {}, &[]),
        (Revise, |own| own.state = State::Retired, &[Left::NotCurrent]),
        (Revise, |own| own.same = [3].into(), &[Left::Revised]),
        (Revise, |own| own.same = [5, 4, 2].into(), &[]),
        // 後から根拠だけを足されても、戻せる
        (Revise, |own| own.changed = true, &[]),
        (Revise, |own| own.evidence[0] = None, &[Left::EvidenceGone]),
        (Revise, |own| own.relations[0].0 = None, &[Left::RelationGone]),
        (Revise, |own| own.cancelled[0].1 = true, &[Left::EvidenceBack]),
        (Revise, |own| own.removed[0].3 = true, &[Left::RelationBack]),
        (Revise, |own| { own.same = [3].into(); own.evidence[0] = None }, &[Left::Revised, Left::EvidenceGone]),
        (Link, |_| {}, &[]),
        // 版が進んでいても、有効でなくても、根拠と関係だけは戻せる
        (Link, |own| (own.now, own.same, own.changed) = (known(9, 7), [7].into(), true), &[]),
        (Link, |own| own.state = State::Superseded, &[]),
        (Link, |own| own.evidence[0] = None, &[Left::EvidenceGone]),
        (Link, |own| own.relations[0].0 = None, &[Left::RelationGone]),
        (Link, |own| own.cancelled[0].1 = true, &[Left::EvidenceBack]),
        (Link, |own| own.removed[0].3 = true, &[Left::RelationBack]),
        (Retire, |_| {}, &[]),
        (Retire, |own| (own.state, own.replaced_by) = (State::Current, None), &[Left::Validity]),
        (Retire, |own| own.replaced_by = Some(id(5)), &[Left::Validity]),
        (Retire, |own| own.changed = true, &[]),
    ];
    for (at, (action, ruin, expected)) in cases.iter().enumerate() {
        let mut own = since(*action);
        ruin(&mut own);
        let done = sent(&[recorded(1, Some(own.clone()))], &[]).unwrap();
        let left: Vec<Left> = done.left.iter().flat_map(|own| own.1.clone()).collect();
        assert_eq!(left, *expected, "{at}");
        let states: Vec<_> = done
            .items
            .iter()
            .map(|own| (own.obj, own.state.unwrap()))
            .collect();
        let touches = |own: &&Change| {
            !matches!(
                own,
                Change::Review(_) | Change::Event(_) | Change::Text(_) | Change::Create(_)
            )
        };
        let changed = done.changes.iter().filter(touches).count();
        // 変更案の状態は、判断の行と一緒に、一度だけ変わる
        let own_plan = |state| (plan(501, 1), state);
        if !expected.is_empty() {
            assert_eq!(
                (states, changed),
                (vec![own_plan(State::Accepted)], 0),
                "{at}"
            );
            continue;
        }
        let now = match action {
            New => vec![(own.now, State::Retired), (known(8, 1), State::Current)],
            Revise => vec![(known(9, 3), State::Current)],
            Link => vec![(own.now, own.state)],
            Retire => vec![(own.now, State::Current)],
        };
        let kept = own.replaced.iter().filter(|own| own.1).count() + 1;
        let now = now.into_iter().take(if *action == New { kept } else { 1 });
        let now: Vec<_> = [own_plan(State::Returned)].into_iter().chain(now).collect();
        assert_eq!(states, now, "{at}");
        assert!(changed > 0, "{at}");
    }
}

/// 足したものを取り消し、外したものを新しいIDで足し直す。写したことが、元のIDから分かる
#[test]
fn what_was_removed_comes_back_as_a_copy() {
    let done = sent(&[recorded(1, Some(since(Action::Link)))], &[]).unwrap();
    let mut seen = [None; 4];
    for own in &done.changes {
        match own {
            Change::CancelEvidence { id, .. } => seen[0] = Some(*id),
            Change::Unrelate(id) => seen[1] = Some(*id),
            Change::Evidence(own) => seen[2] = own.copied_from,
            Change::Relate { copied_from, .. } => seen[3] = *copied_from,
            _ => {}
        }
    }
    assert_eq!(seen, [20, 30, 21, 31].map(|own| Some(id(own))));
}

/// KBP-31。確かめられるのは、判断したとされた本人が、本人として行うときだけ。つなぐ前の名前の記録も、同じ人のもの
#[test]
fn kbp_31_only_the_person_who_decided_reviews() {
    use Reason::*;
    let one = || recorded(1, Some(since(Action::Link)));
    let edited = |edit: fn(&mut (Asked, Option<Recorded>))| {
        let mut own = one();
        edit(&mut own);
        own
    };
    let named = edited(|own| own.1.as_mut().unwrap().decided = Some(By::Name(id(72))));
    let alone = edited(|own| own.1.as_mut().unwrap().decided = None);
    let done = edited(|own| own.1.as_mut().unwrap().reviewed = true);
    let mute = edited(|own| own.0.reason = " ".into());
    let quiet = edited(|own| (own.0.act, own.0.reason) = (Act::Confirm, String::new()));
    let human = || Reader::Human;
    let cases = [
        (70, human(), one(), None),
        (70, human(), named.clone(), None),
        (70, human(), quiet.clone(), None),
        (71, human(), one(), Some(ReviewNeedsPerson)),
        (71, human(), named, Some(ReviewNeedsPerson)),
        (71, human(), quiet, Some(ReviewNeedsPerson)),
        // 本人でも、`--for human` がなければ受けない
        (70, Reader::AnyAi, one(), Some(ReviewNeedsPerson)),
        (60, Reader::AnyAi, one(), Some(ReviewNeedsPerson)),
        (80, Reader::Index, one(), Some(ReviewNeedsPerson)),
        // エージェントには、記録があるかも示さない
        (60, Reader::AnyAi, (one().0, None), Some(ReviewNeedsPerson)),
        (70, human(), (one().0, None), Some(NoRecord)),
        (70, human(), alone, Some(NoRecord)),
        (70, human(), done, Some(AlreadyReviewed)),
        (70, human(), mute, Some(Lacking)),
    ];
    for (at, (who, reader, own, expected)) in cases.into_iter().enumerate() {
        let done = run(&called(who, reader), &[own], &[]);
        assert_eq!(done.err(), expected, "{at}");
    }
}

/// KBP-16。外した前提を戻すと循環するなら、戻さない。一つずつなら循環しないか、ほかの取り消しで循環が解けるなら、分けて行うように
/// 断る
#[test]
fn kbp_16_a_relation_that_would_loop_is_not_restored() {
    // 知識 `from` が前提とした `to` を外した採用
    let untied = |record, from, to| {
        let own = Since {
            now: known(from, 1),
            evidence: vec![],
            relations: vec![],
            cancelled: vec![],
            removed: vec![(id(31), Relation::Premise, known(to, 1), false)],
            ..since(Action::Link)
        };
        recorded(record, Some(own))
    };
    // 知識 `from` に、前提 `to` を足した採用
    let tied = |record, from, to| {
        let own = Since {
            now: known(from, 1),
            evidence: vec![],
            relations: vec![(Some(id(32)), Relation::Premise, known(to, 1))],
            cancelled: vec![],
            removed: vec![],
            ..since(Action::Link)
        };
        recorded(record, Some(own))
    };
    let edge = |from, to| (Relation::Premise, id(from), id(to));
    let left = |own: Result<Outcome, Reason>| {
        own.map(|own| {
            own.left
                .into_iter()
                .flat_map(|own| own.1)
                .collect::<Vec<_>>()
        })
    };
    let one = || untied(1, 10, 11);
    assert_eq!(left(sent(&[one()], &[edge(11, 12)])), Ok(vec![]));
    let around = [edge(11, 12), edge(12, 10)];
    assert_eq!(left(sent(&[one()], &around)), Ok(vec![Left::Cycle]));
    // 種類が違えば、循環ではない
    let other = around.map(|own| (Relation::General, own.1, own.2));
    assert_eq!(left(sent(&[one()], &other)), Ok(vec![]));
    // 10→11、12→13 を一緒に戻すと、11→12、13→10 と合わせて循環する
    let half = [edge(11, 12), edge(13, 10)];
    let both = [one(), untied(2, 12, 13)];
    assert_eq!(left(sent(&both, &half)), Err(Reason::ReviewTogether));
    assert_eq!(left(sent(&both, &half[..1])), Ok(vec![]));
    // 12→13 を足した採用を一緒に取り消せば、循環しない
    let whole = [edge(11, 12), edge(12, 13), edge(13, 10)];
    let both = [one(), tied(2, 12, 13)];
    assert_eq!(left(sent(&both, &whole)), Err(Reason::ReviewTogether));
}

/// 同じ記録、同じ変更案、同じ知識（置き換えたものと、関係の相手も）に関わる取り消しは、一緒に出せない。認めるだけなら出せる
#[test]
fn cancellations_that_touch_each_other_are_sent_apart() {
    let at = |record, action, number| {
        let mut own = since(action);
        own.now = known(number, 2);
        recorded(record, Some(own))
    };
    let apart = Err(Reason::ReviewTogether);
    let done = |all: &[(Asked, Option<Recorded>)]| sent(all, &[]).map(|own| own.left.len());
    let retire = || at(1, Action::Retire, 40);
    assert_eq!(done(&[retire(), at(2, Action::Retire, 41)]), Ok(0));
    assert_eq!(done(&[retire(), retire()]), apart);
    assert_eq!(done(&[retire(), at(2, Action::Retire, 40)]), apart);
    // 知識9の採用は、知識7と8に関わる
    for number in [9, 8, 7] {
        let all = [at(1, Action::Link, 9), at(2, Action::Retire, number)];
        assert_eq!(done(&all), apart, "{number}");
    }
    let all = [at(1, Action::New, 9), at(2, Action::Retire, 8)];
    assert_eq!(done(&all), apart);
    let (mut one, two) = (recorded(1, None), recorded(2, None));
    assert_eq!(done(&[one.clone(), two.clone()]), Ok(0));
    one.1.as_mut().unwrap().of = two.1.as_ref().unwrap().of;
    assert_eq!(done(&[one.clone(), two.clone()]), apart);
    one.0.act = Act::Confirm;
    assert_eq!(done(&[one, two]), Ok(0));
}

/// 使った投入は、ほかの採用で使っていなければ、前の状態に戻る。ほかの採用も一緒に取り消すなら、戻る
#[test]
fn an_entry_is_released_by_its_last_adoption() {
    let used = |record, number, others: &[u128]| {
        let mut own = since(Action::Retire);
        own.now = known(number, 2);
        let mut own = recorded(record, Some(own));
        let others = others.iter().map(|own| id(*own)).collect();
        own.1.as_mut().unwrap().entries = vec![(id(90), State::Dropped, others)];
        own
    };
    let entries = |all: &[(Asked, Option<Recorded>)]| -> BTreeSet<(Obj, Option<State>)> {
        let done = sent(all, &[]).unwrap();
        let all = done
            .items
            .iter()
            .filter(|own| own.obj.kind() == Kind::Entry);
        all.map(|own| (own.obj, own.state)).collect()
    };
    let back = BTreeSet::from([(Obj::entry(id(90)), Some(State::Dropped))]);
    assert_eq!(entries(&[used(1, 40, &[])]), back);
    assert_eq!(entries(&[used(1, 40, &[2])]), BTreeSet::new());
    assert_eq!(entries(&[used(1, 40, &[2]), used(2, 41, &[1])]), back);
    // 戻せなければ、使ったまま
    let mut left = used(1, 40, &[]);
    let since = left.1.as_mut().unwrap().since.as_mut().unwrap();
    since.replaced_by = None;
    assert_eq!(entries(&[left]), BTreeSet::new());
}
