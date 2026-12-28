//! 代理の記録を確かめる規則。元に戻す条件の一つずつ、確かめてよい人、一緒に出せない取り消し。

use std::collections::BTreeSet;

use kbp_rules::actors::{Actor, ActorKind, Actors, By, Caller, Claim, Given, Origin, Standing};
use kbp_rules::cause::Cause;
use kbp_rules::change::{Change, Channel, Operation, Outcome, Request, State};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::knowledge::{Depth, Impact, Kept, Knowledge, Proof, Relation, Sort, Support};
use kbp_rules::mark::Mark;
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

/// 後から採用された変更案の版
fn later() -> BTreeSet<Cause> {
    [Cause::one(plan(502, 1))].into()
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
        op_given: true,
        operation: Operation::Review,
        given: Given::default(),
        checked: Err(Reason::KindUnknown),
        channel: Channel::Cli,
        source: None,
        source_failed: None,
        during: None,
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
        changed: BTreeSet::new(),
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
        copied: BTreeSet::new(),
        taught: false,
        examples: if action == Action::Link {
            vec![(id(60), true)]
        } else {
            vec![]
        },
        forgotten: if action == Action::Link {
            vec![id(61)]
        } else {
            vec![]
        },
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
        words: None,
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
        (New, |own| (own.same, own.changed) = ([2].into(), later()), &[Left::Revised, Left::Changed]),
        (New, |own| own.changed = later(), &[Left::Changed]),
        // 改訂を取り消して、中身を戻した版は、作った版と同じに見る
        (New, |own| (own.now, own.same) = (known(9, 3), [3, 1].into()), &[]),
        (New, |own| own.replaced[0].1 = false, &[]),
        (Revise, |_| {}, &[]),
        (Revise, |own| own.state = State::Retired, &[Left::NotCurrent]),
        (Revise, |own| own.same = [3].into(), &[Left::Revised]),
        (Revise, |own| own.same = [5, 4, 2].into(), &[]),
        // 後から根拠だけを足されても、戻せる
        (Revise, |own| own.changed = later(), &[]),
        (Revise, |own| own.evidence[0] = None, &[Left::EvidenceGone]),
        (Revise, |own| own.relations[0].0 = None, &[Left::RelationGone]),
        (Revise, |own| own.cancelled[0].1 = true, &[Left::EvidenceBack]),
        (Revise, |own| own.removed[0].3 = true, &[Left::RelationBack]),
        (Revise, |own| { own.same = [3].into(); own.evidence[0] = None }, &[Left::Revised, Left::EvidenceGone]),
        (Link, |_| {}, &[]),
        // 版が進んでいても、有効でなくても、根拠と関係だけは戻せる
        (Link, |own| (own.now, own.same, own.changed) = (known(9, 7), [7].into(), later()), &[]),
        (Link, |own| own.state = State::Superseded, &[]),
        (Link, |own| own.evidence[0] = None, &[Left::EvidenceGone]),
        (Link, |own| own.relations[0].0 = None, &[Left::RelationGone]),
        (Link, |own| own.cancelled[0].1 = true, &[Left::EvidenceBack]),
        (Link, |own| own.removed[0].3 = true, &[Left::RelationBack]),
        (Link, |own| own.examples[0].1 = false, &[Left::ExampleGone]),
        (Retire, |_| {}, &[]),
        (Retire, |own| (own.state, own.replaced_by) = (State::Current, None), &[Left::Validity]),
        (Retire, |own| own.replaced_by = Some(id(5)), &[Left::Validity]),
        (Retire, |own| own.changed = later(), &[]),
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
            assert_eq!(states, [own_plan(State::Accepted)], "{at}");
            // 知識は変えずに、判断した版と、あれば後の変更をきっかけにした印だけを付ける
            let wanted = own
                .changed
                .iter()
                .map(|own| own.and(&Cause::one(plan(501, 1))));
            let mut wanted: Vec<_> = wanted.collect();
            if wanted.is_empty() {
                wanted.push(Cause::one(plan(501, 1)));
            }
            let marked = done.changes.iter().filter(|own| {
                matches!(own, Change::Mark { knowledge, kind: Mark::Manual, causes, .. }
                         if (*knowledge, &**causes) == (id(9), &wanted[..]))
            });
            assert_eq!((marked.count(), changed), (1, 1), "{at}");
            continue;
        }
        let now = match action {
            New => vec![(own.now, State::Retired), (known(8, 1), State::Current)],
            Revise => vec![(known(9, 3), State::Current)],
            Link => vec![(own.now, own.state)],
            _ => vec![(own.now, State::Current)],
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
        (71, human(), one(), Some(ReviewByOther)),
        (71, human(), named, Some(ReviewByOther)),
        (71, human(), quiet, Some(ReviewByOther)),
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

/// KBP-16。外した前提を戻すと循環するなら、戻さない。ほかの訳があっても、循環を知らせる。一緒に外れるのは、実際に外す関係だけ
#[test]
fn kbp_16_a_relation_that_would_loop_is_not_restored() {
    // 知識9は、一般化30（相手は8）を外し、前提31（相手は7）を戻す
    let edge = |kind, from, to| (kind, id(from), id(to));
    let around = |kind| [edge(kind, 7, 8), edge(kind, 8, 9)];
    let left = |edges: &[Edge], ruin: fn(&mut Since)| {
        let mut own = since(Action::Revise);
        ruin(&mut own);
        let done = sent(&[recorded(1, Some(own))], edges).unwrap();
        done.left
            .into_iter()
            .flat_map(|own| own.1)
            .collect::<Vec<_>>()
    };
    let same = |_: &mut Since| {};
    assert_eq!(left(&around(Relation::Premise)[..1], same), []);
    assert_eq!(left(&around(Relation::Premise), same), [Left::Cycle]);
    // 種類が違えば、循環ではない
    assert_eq!(left(&around(Relation::General), same), []);
    let ruin = |own: &mut Since| (own.same, own.evidence[0]) = ([3].into(), None);
    let all = [Left::Revised, Left::EvidenceGone, Left::Cycle];
    assert_eq!(left(&around(Relation::Premise), ruin), all);
    // 一緒に外す関係を通る循環は、できない。もう外されていて、別の人が足し直したものなら、残る
    let through = |own: &mut Since| {
        own.removed[0].1 = Relation::General;
        own.removed[0].2 = known(9, 1);
        own.now = known(7, 2);
        own.relations[0].2 = known(8, 1);
    };
    let turned = [edge(Relation::General, 9, 7)];
    assert_eq!(left(&turned, through), [Left::Cycle]);
    let swapped =
        |own: &mut Since| own.removed[0] = (id(31), Relation::General, known(8, 2), false);
    let own_edge = [edge(Relation::General, 9, 8)];
    assert_eq!(left(&own_edge, swapped), []);
}

/// 取り消しは1件ずつ。認めるのは、同じ記録でなければ、まとめて出せる
#[test]
fn a_cancellation_is_sent_alone() {
    let [one, two] = [1, 2].map(|at| recorded(at, None));
    let confirm = |own: &(Asked, Option<Recorded>)| {
        let mut own = own.clone();
        own.0.act = Act::Confirm;
        own
    };
    let done = |all: &[(Asked, Option<Recorded>)]| sent(all, &[]).map(|own| own.items.len());
    let alone = Err(Reason::CancelAlone);
    assert_eq!(done(std::slice::from_ref(&one)), Ok(1));
    assert_eq!(done(&[one.clone(), two.clone()]), alone);
    assert_eq!(done(&[confirm(&one), two.clone()]), alone);
    assert_eq!(done(&[confirm(&one), confirm(&two)]), Ok(2));
    let again = [confirm(&one), confirm(&one)];
    assert_eq!(done(&again), Err(Reason::RecordRepeated));
    // 同じ変更案への二つの記録は、変わった対象としては1件
    let mut third = confirm(&two);
    third.1.as_mut().unwrap().now = one.1.as_ref().unwrap().now;
    assert_eq!(done(&[confirm(&one), third]), Ok(1));
}

/// 入れた同義語は、採用を元に戻したときだけ外す
#[test]
fn added_words_are_removed_only_with_their_adoption() {
    for (taught, changed, expected) in [(true, false, 1), (true, true, 0), (false, false, 0)] {
        let mut own = recorded(1, Some(since(Action::New)));
        let read = own.1.as_mut().unwrap();
        let of = read.of;
        let since = read.since.as_mut().unwrap();
        (since.taught, since.changed) = (taught, if changed { later() } else { BTreeSet::new() });
        let done = sent(&[own], &[]).unwrap();
        let gone = done.changes.iter();
        let gone = gone.filter(|own| **own == Change::Unteach(of)).count();
        assert_eq!(gone, expected);
    }
}

/// ほかで使っていない投入は、前の状態に戻る。戻せなければ、使ったまま
#[test]
fn an_entry_is_released_with_its_adoption() {
    let entry = (Obj::entry(id(90)), Some(State::Dropped));
    for (next, expected) in [(Some(id(6)), vec![entry]), (None, vec![])] {
        let mut own = recorded(1, Some(since(Action::Retire)));
        let read = own.1.as_mut().unwrap();
        read.entries = vec![(id(90), State::Dropped)];
        read.since.as_mut().unwrap().replaced_by = next;
        let done = sent(&[own], &[]).unwrap();
        let all = done
            .items
            .iter()
            .filter(|own| own.obj.kind() == Kind::Entry);
        assert_eq!(
            all.map(|own| (own.obj, own.state)).collect::<Vec<_>>(),
            expected
        );
    }
}

/// `words` の採用は、足した語を外してから、外した語を戻す。知識は変わらない。戻せない訳があれば、変更案を指して知らせ、印は付けない
#[test]
fn kbp_32_words_go_back_without_touching_knowledge() {
    let gone = vec![Left::WordGone, Left::WordTaken];
    for (left, state) in [(vec![], State::Returned), (gone, State::Accepted)] {
        let mut own = recorded(1, None);
        let read = own.1.as_mut().unwrap();
        (read.to, read.state, read.before) = (State::Accepted, State::Accepted, State::Returned);
        read.words = Some(left.clone());
        let of = read.of;
        let done = sent(&[own], &[]).unwrap();
        let items: Vec<_> = done.items.iter().map(|own| (own.obj, own.state)).collect();
        assert_eq!(items, [(of, Some(state))]);
        let changed = done.changes.iter().filter(|own| {
            !matches!(
                own,
                Change::Review(_) | Change::Event(_) | Change::Text(_) | Change::Create(_)
            )
        });
        let changed: Vec<_> = changed.cloned().collect();
        if left.is_empty() {
            assert_eq!(changed, [Change::Unteach(of), Change::Relearn(of)]);
            assert_eq!(done.left, []);
        } else {
            assert_eq!((changed, done.left), (vec![], vec![(of, left)]));
        }
    }
}
