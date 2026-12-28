//! 知識の版、根拠、関係の規則。

use kbp_rules::actors::{By, Given};
use kbp_rules::change::{Change, Channel, Operation, Request, State};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::knowledge::*;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::{Place, Reason, Reject};
use kbp_rules::refs::Ref;
use kbp_rules::visibility::{Conversation, Scope};

const DOC: &str = "wmh:doc/01QAP30VM0NM418HTA2QJPQM4A@1#sec=a";
const COMMIT: &str = "git:1111aaaa@2222bbbb";

fn id(number: u128) -> Ulid {
    Ulid::from_bits(number)
}

fn ids() -> impl FnMut() -> Ulid {
    let mut next = 100;
    move || {
        next += 1;
        id(next)
    }
}

fn request() -> Request {
    Request {
        op: id(1),
        op_given: true,
        operation: Operation::Capture,
        given: Given::default(),
        checked: Err(Reason::KindUnknown),
        channel: Channel::Cli,
        source: None,
        at: Time(1),
        source_failed: None,
        during: None,
        secret_checked: false,
        dry_run: false,
    }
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
        exceptions: vec![text("例外一"), text("例外二")],
        checked_scope: text("範囲\n欠落"),
        body: text("## 本文\n\n一行"),
        works: vec![Work::Build],
        topics: vec![text("対象")],
        cues: vec![text("語")],
        support: Some(Support::Confirmed),
        impact: Some(Impact::High),
    }
}

/// 一つの項目を替えた中身。項目の並びは [`PLACES`]
fn with(at: usize, text: &str) -> Draft {
    let mut own = draft();
    let to = match at {
        0 => &mut own.title,
        1 => &mut own.summary,
        2 => &mut own.applies_when,
        3 => &mut own.not_when,
        4 => &mut own.env_note,
        5 => &mut own.checked_scope,
        6 => &mut own.body,
        7 => &mut own.exceptions[1],
        8 => &mut own.topics[0],
        _ => &mut own.cues[0],
    };
    *to = text.into();
    own
}

/// 断る文に出る場所と、長さの上限と、改行できるか
const PLACES: [(&str, usize, bool); 10] = [
    ("title", 120, false),
    ("summary", 240, false),
    ("applies_when", 240, false),
    ("not_when", 240, false),
    ("env_note", 240, false),
    ("checked_scope", 2000, true),
    ("body", 32 * 1024 / 3, true),
    ("exceptions の2番目", 500, false),
    ("topics の1番目", 80, false),
    ("cues の1番目", 80, false),
];

fn refused(own: &Draft) -> (Reason, String) {
    let own = own.checked(&request()).unwrap_err();
    (own.reason, own.place.unwrap().to_string())
}

/// 足りない項目は、一つ目で止めずに、全部を返す。知見では、場面と作業の種類を省ける
#[test]
fn every_lacking_field_is_told_at_once() {
    let lacking = |own: &Draft| {
        let own = own.checked(&request()).unwrap_err();
        assert_eq!(own.reason, Reason::Lacking);
        own.missing
    };
    let always = [
        "title",
        "summary",
        "checked_scope",
        "body",
        "support",
        "impact",
    ];
    let all = lacking(&Draft::default());
    assert_eq!(all, [&["kind"], &always[..]].concat());
    let method = Draft {
        sort: Some(Sort::Method),
        title: " \n".into(),
        ..Draft::default()
    };
    let scenes = ["works", "applies_when", "not_when"];
    assert_eq!(
        lacking(&method),
        [&always[..2], &scenes, &always[2..]].concat()
    );
    let finding = Draft {
        sort: Some(Sort::Finding),
        works: vec![],
        applies_when: String::new(),
        not_when: " ".into(),
        env_note: String::new(),
        ..draft()
    };
    let own = finding.checked(&request()).unwrap();
    assert_eq!(
        (own.applies_when, own.not_when, own.env_note),
        (None, None, None)
    );
}

/// KBP-30。長さ、改行、秘密の検査は、文章のすべてに当たる
#[test]
fn kbp_30_every_text_of_knowledge_is_checked() {
    let key = format!("{}{}", "sk-ant-", "a1B2".repeat(6));
    for (at, (place, most, lines)) in PLACES.into_iter().enumerate() {
        assert!(
            with(at, &"長".repeat(most)).checked(&request()).is_ok(),
            "{place}"
        );
        assert_eq!(
            refused(&with(at, &"長".repeat(most + 1))),
            (Reason::BadKnowledge, place.into())
        );
        let broken = with(at, "a\nb").checked(&request());
        assert_eq!(broken.is_ok(), lines, "{place}");
        let secret = if place == "body" {
            "body の2行目"
        } else {
            place
        };
        let text = if lines {
            format!("一\n{key}")
        } else {
            key.clone()
        };
        assert_eq!(
            refused(&with(at, &text)),
            (Reason::SecretFound, secret.into())
        );
    }
    assert_eq!(
        refused(&with(8, " ")),
        (Reason::BadKnowledge, "topics の1番目".into())
    );
    let works = |all: &[Work]| Draft {
        works: all.into(),
        ..draft()
    };
    let refused = |reason: Reason, own| {
        let place = Some(Place::Named(own));
        Err(Reject {
            place,
            ..reason.into()
        })
    };
    let bad = refused(Reason::BadWorks, "works");
    assert_eq!(works(&[Work::Fix, Work::Fix]).checked(&request()), bad);
    assert_eq!(works(&Work::ALL[..6]).checked(&request()), bad);
    assert!(works(&Work::ALL[..5]).checked(&request()).is_ok());
    let many = Draft {
        cues: vec!["a".into(); 21],
        ..draft()
    };
    let bad = refused(Reason::TooManyItems, "cues");
    assert_eq!(many.checked(&request()), bad);
}

fn write(basis: &[&str], also: &[&str]) -> Write {
    let all = |own: &[&str]| own.iter().map(|own| Ref::parse(own).unwrap()).collect();
    Write {
        draft: draft(),
        basis: all(basis),
        also: all(also),
        own: Scope::OPEN,
        author: By::Wmh(id(3)),
    }
}

/// 元の版と、値だけの資料もつなぐ。どれも、書かれた参照には入れない。値の行は最後に書く
#[test]
fn a_revision_is_tied_to_the_version_it_came_from() {
    let of = |version| Obj::new(Kind::Knowledge, id(9), Some(version)).unwrap();
    let own = write(&[DOC], &["wmh:report/01QAP30VM0NM418HTA2QJPQM4A"]);
    let talk = || Some(Conversation::NoFile);
    let (obj, changes) = revise(&mut ids(), &request(), (id(9), 7, 3), &own, talk()).unwrap();
    assert_eq!(obj, of(7));
    let Some(Change::Create(new)) = changes.last() else {
        panic!("{changes:?}");
    };
    let basis = new[&obj].basis.iter();
    let basis: Vec<String> = basis.map(|own| own.first().unwrap().to_string()).collect();
    let ulid = "01QAP30VM0NM418HTA2QJPQM4A";
    let expected = [
        format!("wmh:doc/{ulid}"),
        format!("wmh:report/{ulid}"),
        of(3).to_string(),
    ];
    assert_eq!(basis, expected);
    let refs = changes.iter().find_map(|own| match own {
        Change::Refs { all, .. } => Some(all.len()),
        _ => None,
    });
    assert_eq!(refs, Some(1));
    let outside = format!("{COMMIT}:docs/%2E./a.md");
    for loose in ["wmh:doc/01QAP30VM0NM418HTA2QJPQM4A", &outside] {
        for own in [write(&[loose], &[]), write(&[], &[loose])] {
            let error = create(&mut ids(), &request(), &own, talk()).unwrap_err();
            let known = [Reason::BadBasis, Reason::NoDocument];
            assert!(known.contains(&error.reason), "{loose}");
        }
    }
    let error = create(&mut ids(), &request(), &own, None).unwrap_err();
    assert_eq!(error.reason, Reason::ConversationUnreadable);
}

#[test]
fn evidence_relations_and_states_are_checked() {
    let of = Obj::new(Kind::Knowledge, id(9), Some(2)).unwrap();
    let new = |to: &str| NewEvidence {
        to: Ref::parse(to).unwrap(),
        role: Proof::Origin,
        depth: Depth::Checked,
        excerpt: None,
        note: None,
    };
    let now = Current {
        version: 2,
        rev: 4,
        state: State::Current,
        evidence: vec![(id(20), Ref::parse(DOC).unwrap(), Proof::Origin)],
        relations: vec![(
            id(30),
            Relation::Premise,
            Obj::new(Kind::Knowledge, id(8), Some(1)).unwrap(),
        )],
    };
    let add = |all: &[NewEvidence]| {
        let talk = Some(Conversation::NoFile);
        add_evidence(&mut ids(), &request(), of, Some(&now), all, talk)
    };
    let refused = |own: Result<Vec<Change>, Reject>| {
        let own = own.unwrap_err();
        (
            own.reason,
            own.place.map(|own| own.to_string()).unwrap_or_default(),
        )
    };
    let other = new("wmh:doc/01QAP30VM0NM418HTA2QJPQM4A@1#sec=b");
    let excerpt = |body: String| Some(Excerpt { body, copied: true });
    let second = "evidence の2番目の ref".to_owned();
    // 箇所か役割が違えば、別の根拠
    let case = NewEvidence {
        role: Proof::Case,
        ..new(DOC)
    };
    assert!(add(&[other.clone(), case]).is_ok());
    assert_eq!(
        refused(add(&[other.clone(), new(DOC)])),
        (Reason::EvidenceRepeated, second.clone())
    );
    assert_eq!(
        refused(add(&[other.clone(), other.clone()])),
        (Reason::EvidenceRepeated, second.clone())
    );
    assert_eq!(
        refused(add(&[other.clone(), new(COMMIT)])),
        (Reason::WholeCommit, second.clone())
    );
    let copied = NewEvidence {
        depth: Depth::Summary,
        excerpt: excerpt("a".into()),
        ..new(COMMIT)
    };
    assert_eq!(
        refused(add(&[other.clone(), copied])),
        (Reason::WholeCommit, second.clone())
    );
    let unknown = NewEvidence {
        depth: Depth::Summary,
        ..new(COMMIT)
    };
    assert!(add(&[other.clone(), unknown]).is_ok());
    let long = NewEvidence {
        excerpt: excerpt("長".repeat(601)),
        ..other.clone()
    };
    assert_eq!(
        refused(add(&[long])),
        (Reason::BadKnowledge, "evidence の1番目の excerpt".into())
    );
    let key = format!("{}{}", "sk-ant-", "a1B2".repeat(6));
    let secret = NewEvidence {
        note: Some(key),
        ..other
    };
    assert_eq!(
        refused(add(&[secret])),
        (Reason::SecretFound, "evidence の1番目の note".into())
    );

    let talk = || Some(Conversation::NoFile);
    let cancel = |id, why: &str| cancel_evidence(&mut ids(), &request(), &now, id, why, talk());
    assert!(cancel(id(20), "違った").is_ok());
    assert_eq!(refused(cancel(id(21), "違った")).0, Reason::NoEvidence);
    assert_eq!(
        refused(cancel(id(20), " ")),
        (Reason::BadKnowledge, "reason".into())
    );

    let to = |number, version| Obj::new(Kind::Knowledge, id(number), Some(version)).unwrap();
    let tie = |kind, to| relate(&mut ids(), of, Some(&now), &[(kind, to)]);
    assert!(tie(Relation::Conflict, to(8, 1)).is_ok());
    for (kind, to) in [(Relation::Premise, to(8, 2)), (Relation::General, to(9, 1))] {
        assert_eq!(
            refused(tie(kind, to)),
            (Reason::BadRelation, "relations の1番目".into())
        );
    }
    assert!(unrelate(&now, id(30)).is_ok());
    assert_eq!(refused(unrelate(&now, id(20))).0, Reason::NoRelation);

    for (state, to, good) in [
        (State::Current, None, true),
        (State::Current, Some(8), false),
        (State::Superseded, Some(8), true),
        (State::Superseded, Some(9), false),
        (State::Superseded, None, false),
        (State::Retired, None, true),
        (State::Retired, Some(8), true),
        (State::Open, None, false),
    ] {
        assert_eq!(
            set_state(id(9), state, to.map(id)).is_ok(),
            good,
            "{state:?} {to:?}"
        );
    }
}
