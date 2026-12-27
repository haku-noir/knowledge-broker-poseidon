//! ほかの製品の記録を使うときの決まり（`docs/detail.md` の8章「元と根拠に使う」）。

use kbp_rules::mark::Mark;
use kbp_rules::reason::Reason;
use kbp_rules::record::{Answer, Condition, Status, Still, Told, Used};
use kbp_rules::refs::Ref;
use kbp_rules::visibility::Scope;

const ID: &str = "01QAP85N20TS9V05PV3PMFBCVF";

fn ok(state: &str, newest: Option<u64>) -> Condition {
    Condition {
        state: Some(state.into()),
        newest,
        ..Condition::only(Status::Ok)
    }
}

fn used(text: &str) -> Vec<Used> {
    Used::all(&Ref::parse(&text.replace("ID", ID)).unwrap())
}

/// 尋ねるのは、元か根拠にできる形の記録だけ。箇所は除き、版は残す。会話の範囲は、Turnごとに分ける
#[test]
fn only_records_that_can_be_cited_are_asked_for() {
    let shown = |text| {
        let all = used(text).into_iter();
        let all: Vec<_> = all.map(|own| own.to_string().replace(ID, "ID")).collect();
        (!all.is_empty()).then(|| all.join(" "))
    };
    for (text, asked) in [
        ("wmh:doc/ID@2#sec=甲", Some("wmh:doc/ID@2")),
        ("wmh:task/ID@1", Some("wmh:task/ID@1")),
        ("wmh:report/ID", Some("wmh:report/ID")),
        ("wmh:doc/ID", None),
        ("wmh:report/ID@1", None),
        ("wmh:run/ID", None),
        ("wmh:actor/ID", None),
        ("acz:thread/ID#turn=1", Some("acz:thread/ID#turn=1")),
        (
            "acz:thread/ID#turn=9-10",
            Some("acz:thread/ID#turn=9 acz:thread/ID#turn=10"),
        ),
        ("acz:thread/ID#turn=1-201", None),
        ("acz:thread/ID", None),
        ("acz:message/ID", None),
        ("kbp:entry/ID", None),
        ("git:1111aaaa@2222bbbb:a.md", None),
    ] {
        assert_eq!(shown(text).as_deref(), asked, "{text}");
    }
}

#[test]
fn what_makes_a_cited_version_out_of_date() {
    for (own, version, still) in [
        (ok("current", Some(2)), Some(2), Still::Same),
        (ok("current", Some(3)), Some(2), Still::Changed),
        (ok("draft", None), Some(1), Still::Same),
        (ok("replaced", Some(2)), Some(2), Still::Changed),
        (ok("rejected", Some(1)), Some(1), Still::Changed),
        (ok("withdrawn", Some(1)), Some(1), Still::Changed),
        (ok("abandoned", Some(1)), Some(1), Still::Changed),
        (ok("cancelled", Some(1)), Some(1), Still::Changed),
        (ok("done", Some(1)), Some(1), Still::Same),
        (ok("lost", Some(1)), Some(1), Still::Missing),
        (ok("pending", None), None, Still::Same),
        (ok("accepted", None), None, Still::Same),
        (ok("recorded", None), None, Still::Same),
        (ok("returned", None), None, Still::Changed),
        (ok("corrected", None), None, Still::Changed),
        (ok("undone", None), None, Still::Changed),
        (Condition::only(Status::Lost), None, Still::Missing),
        (Condition::only(Status::Missing), None, Still::Missing),
        (Condition::only(Status::Withheld), None, Still::Unknown),
        (Condition::only(Status::Unread), None, Still::Unknown),
    ] {
        assert_eq!(own.still(version), still, "{own:?}");
    }
    let mut own = ok("accepted", None);
    own.corrected = true;
    assert_eq!(own.still(None), Still::Changed);
}

/// 長い範囲は、Turnの数だけ尋ねて覚えることになるので断る
#[test]
fn a_range_of_turns_has_a_limit() {
    let basis = |to: u64| {
        let to = Ref::parse(&format!("acz:thread/{ID}#turn=2-{to}"));
        to.unwrap().basis().map(|own| own.is_some())
    };
    assert_eq!(basis(201), Ok(true));
    assert_eq!(used("acz:thread/ID#turn=2-201").len(), 200);
    assert_eq!(basis(202), Err(Reason::TooManyTurns));
    assert_eq!(basis((1 << 53) - 1), Err(Reason::TooManyTurns));
}

/// 印は、変わった訳が変わったときだけ付く。送れなかった間は、前に確かめた様子を残し、送れるようになってから比べる
#[test]
fn a_mark_is_put_once_for_each_change() {
    let (changed, lost) = (Some(Mark::SourceChanged), Some(Mark::SourceLost));
    let gone = Condition::only(Status::Missing);
    for (before, now, mark) in [
        (ok("current", Some(1)), ok("current", Some(1)), None),
        (ok("current", Some(1)), ok("current", Some(2)), changed),
        (ok("current", Some(2)), ok("current", Some(2)), None),
        (ok("current", Some(2)), ok("current", Some(3)), changed),
        (ok("current", Some(2)), ok("replaced", Some(2)), changed),
        (ok("current", Some(2)), ok("current", Some(1)), None),
        (ok("current", Some(1)), gone.clone(), lost),
        (gone.clone(), Condition::only(Status::Lost), None),
        (gone.clone(), ok("current", Some(2)), changed),
        (gone, ok("current", Some(1)), None),
        (
            Condition::only(Status::Unread),
            ok("current", Some(2)),
            changed,
        ),
    ] {
        assert_eq!(now.mark(&before, Some(1)), mark, "{before:?} {now:?}");
    }
    let first = ok("current", Some(1));
    let hidden = first.then(Condition::only(Status::Withheld));
    assert_eq!(hidden, first);
    let next = hidden.then(ok("current", Some(2)));
    assert_eq!(next.mark(&hidden, Some(1)), changed);
    let unknown = Condition::only(Status::Unread).then(Condition::only(Status::Withheld));
    assert_eq!(unknown.status, Status::Withheld);
}

/// 失われた記録は、値が分かれば本文の元にはでき、根拠と引用にはできない。届かなければ、値を覚えているものだけを使える
#[test]
fn what_cannot_be_checked_is_refused_by_how_it_is_used() {
    let told = |condition, value| {
        Answer::Told(Told {
            condition,
            value,
            words: None,
        })
    };
    let lost = || Condition::only(Status::Lost);
    let open = Some(Scope::OPEN);
    let no = Some(Reason::RecordLost);
    // 覚えているか、根拠か引用か
    let ways = [(false, false), (false, true), (true, false), (true, true)];
    for (answer, expected) in [
        (told(ok("current", Some(1)), open.clone()), [None; 4]),
        (
            told(Condition::only(Status::Withheld), open.clone()),
            [None; 4],
        ),
        (told(lost(), open.clone()), [None, no, None, no]),
        (told(lost(), None), [no, no, None, no]),
        (told(ok("lost", Some(1)), open), [None, no, None, no]),
        (
            told(Condition::only(Status::Missing), None),
            [Some(Reason::MissingRecord); 4],
        ),
        (
            Answer::Unread(Reason::RecordUnread),
            [
                Some(Reason::RecordUnread),
                Some(Reason::RecordUnread),
                None,
                None,
            ],
        ),
    ] {
        let got = ways.map(|(known, proof)| answer.refused(Some(1), known, proof));
        assert_eq!(got, expected, "{answer:?}");
    }
}
