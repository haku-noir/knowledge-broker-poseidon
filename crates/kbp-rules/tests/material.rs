//! 資料の台帳の規則。

use kbp_rules::actors::{self, ActorKind, Actors, Claim, Name};
use kbp_rules::change::{Change, Channel, Field, Operation, Outcome, Request};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::material::*;
use kbp_rules::reason::{Reason, Reject};
use kbp_rules::setup::{First, NewActor, init};
use kbp_rules::visibility::{Ai, Conversation, External, Permit, Provider, Reader, Scope};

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
        operation: Operation::SourceAdd,
        given: actors::Given::default(),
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

fn given() -> Given {
    let text = |own: &str| own.to_owned();
    Given {
        material: Material {
            class: Class::Tool,
            title: text("道具"),
            summary: text("用途"),
            place: text("<home>/tool"),
            caution: Some(text("一行目\n二行目")),
            terms: Some(text("MIT")),
            version_check: Some(text("tool --version")),
            own: false,
            toc: vec![
                [text("一章"), text("#page=1")],
                [text("二章"), text("#page=2")],
            ],
            files: vec![File {
                name: text("a.pdf"),
                sha256: "0".repeat(64),
                bytes: 1,
            }],
            archive: None,
        },
        ai: None,
        external: None,
        homes: Vec::new(),
    }
}

/// 文章の一つだけを、別のものに替える。何番目かは、書かれる順
fn with(at: usize, text: &str) -> Given {
    let (mut own, mut next) = (given(), 0..);
    let material = own.material.try_map(|_, old| {
        let new = if next.next() == Some(at) {
            text.into()
        } else {
            old
        };
        Ok::<_, ()>(new)
    });
    own.material = material.unwrap();
    own
}

fn add_it(own: &Given) -> Result<Outcome, Reject> {
    add(&mut ids(), &request(), own, Some(Conversation::NoFile))
}

/// 断った理由と、場所の文
fn refused(own: &Given) -> (Reason, String) {
    let own = add_it(own).unwrap_err();
    (own.reason, own.place.unwrap().to_string())
}

const PLACES: [&str; 11] = [
    "title",
    "summary",
    "place",
    "caution",
    "terms",
    "version_check",
    "toc の1番目の heading",
    "toc の1番目の place",
    "toc の2番目の heading",
    "toc の2番目の place",
    "files の1番目の name",
];

/// KBP-30。秘密の検査は、文章のすべてに当たる。ほかの表へ渡すのは、文章のIDだけ
#[test]
fn kbp_30_every_text_of_a_source_is_checked_and_kept_as_text() {
    let key = format!("前置き {}{}", "sk-ant-", "a1B2".repeat(6));
    for (at, place) in PLACES.iter().enumerate() {
        let own = with(at, &key);
        assert_eq!(refused(&own), (Reason::SecretFound, (*place).into()));
        let sure = Request {
            secret_checked: true,
            ..request()
        };
        assert!(add(&mut ids(), &sure, &own, Some(Conversation::NoFile)).is_ok());
    }
    let done = add_it(&given()).unwrap();
    let mut kept = Vec::new();
    for change in done.changes {
        match change {
            Change::Text(own) => kept.push((own.id, own.field, own.body)),
            Change::Material { own, .. } => {
                let mut all = kept.iter();
                let same = own.try_map(|_, id| match all.next() {
                    Some((own, _, body)) if *own == id => Ok(body.clone()),
                    _ => Err(()),
                });
                assert_eq!(same, Ok(given().material));
                assert!(all.next().is_none());
            }
            _ => {}
        }
    }
    let fields: Vec<_> = kept.iter().map(|own| own.1).collect();
    assert_eq!((fields.len(), fields[6]), (PLACES.len(), Field::TocHeading));
}

#[test]
fn a_source_is_refused_by_length_and_shape() {
    for (at, place) in PLACES.iter().enumerate() {
        let most = [120, 240].get(at).copied().unwrap_or(2000);
        let caution = *place == "caution";
        let long = if caution {
            "a".repeat(4096)
        } else {
            "長".repeat(most)
        };
        assert!(add_it(&with(at, &long)).is_ok(), "{place}");
        let mut wrong = vec![format!("{long}a")];
        if !caution {
            wrong.extend(["a\nb", "a\u{2028}b", "a\u{85}b"].map(String::from));
        }
        // 省ける項目は、空なら、ないものとする
        if !(3..6).contains(&at) {
            wrong.extend(["".into(), " \u{3000}".into()]);
        }
        for text in wrong {
            let expected = (Reason::BadMaterial, (*place).into());
            assert_eq!(refused(&with(at, &text)), expected, "{text:.9}");
        }
    }
    let blank = add_it(&with(4, " ")).unwrap().changes;
    let terms = blank.iter().find_map(|own| match own {
        Change::Material { own, .. } => Some(own.terms),
        _ => None,
    });
    assert_eq!(terms, Some(None));
    let mut many = given();
    many.material.toc = vec![["a".into(), "b".into()]; 501];
    assert_eq!(add_it(&many), Err(Reason::TooManyParts.into()));
}

/// 利用者のフォルダの絶対パスは、書き方が違っても断る。ほかの人や、途中までが同じ名前のものは通す。
/// パスは、検査に掛からないように、ここで組み立てる
#[test]
fn a_path_under_the_home_folder_is_refused() {
    let windows = ["C:", "Users", "kakuu"].join("\\");
    let unix = ["", "home", "kakuu"].join("/");
    let (to, slash) = (windows.replace('\\', "/"), "/tool/a.exe");
    let below = &to[2..];
    // 名前の前に、`.` や `..` を挟む
    let before = |own: &str, more: &str| own.replace("kakuu", &format!("{more}kakuu"));
    let refused_all = [
        (&windows, windows.clone()),
        (&windows, format!("{windows}\\tool")),
        (&windows, format!("{to}{slash}")),
        (&windows, format!("{}{slash}", to.to_lowercase())),
        (&windows, format!("\"{}\" --x", windows.to_uppercase())),
        (&windows, format!("/c{below}{slash}")),
        (&windows, format!("/mnt/c{below}")),
        (&windows, format!("file:///{to}{slash}")),
        (
            &windows,
            format!("file:///C%3A{}", below.replace('/', "%2F")),
        ),
        (&windows, windows.replace('\\', "\\\\")),
        (&windows, format!("道具は{to}の中")),
        (&windows, before(&to, "./") + slash),
        (&windows, before(&to, "x/../") + slash),
        (&windows, before(&to, "/a/b/../..//.\\")),
        (&windows, to.replace("C:/", "tool C:/../")),
        (&windows, before(&to, "x)/../")),
        (&windows, to.replace("C:/", "/c/./x/%2E%2E/")),
        (&windows, format!("{to}/a/../../b")),
        (&unix, before(&unix, "./x/../")),
        (&unix, unix.replace("/home/", "/../home/")),
        (&unix, unix.replace("/home/", "a/b /../home/")),
        (&unix, format!("{unix}{slash}")),
        (&unix, format!("file://{unix}")),
    ];
    let passed = [
        (&windows, format!("{to}2{slash}")),
        (&windows, format!("{to}.old")),
        (&windows, format!("D:{below}")),
        (&windows, format!("<home>{slash}")),
        (&windows, "C:/tools/a".into()),
        (&windows, "../../a/./b..c/...".into()),
        (&windows, before(&to, "../")),
        (&unix, before(&unix, "../")),
        (&unix, format!("/srv{unix}")),
        (&unix, format!("{unix}-2")),
        (&unix, unix.to_uppercase()),
    ];
    let homes = |home: &str| vec!["/".into(), "C:\\".into(), String::new(), format!("{home}/")];
    for (at, place) in [(2, "place"), (7, PLACES[7]), (10, PLACES[10])] {
        for (home, text) in &refused_all {
            let own = Given {
                homes: homes(home),
                ..with(at, text)
            };
            assert_eq!(refused(&own), (Reason::HomePath, place.into()), "{text}");
        }
        for (home, text) in &passed {
            let own = Given {
                homes: homes(home),
                ..with(at, text)
            };
            assert!(add_it(&own).is_ok(), "{text}");
        }
    }
}

fn deny(names: &[&str]) -> Ai {
    let deny = |own: &&str| (Provider::new(own).unwrap(), Permit::Deny);
    Ai::new(Permit::Allow, names.iter().map(deny))
}

/// KBP-7、KBP-29。省いた値は、前の版の今の値を引き継ぐ。前より緩い所が一つでもあれば、人が本人として行う
/// ときだけ通す
#[test]
fn kbp_7_only_a_person_can_revise_to_a_looser_value() {
    let mut actors = Actors::default();
    let mut next = ids();
    let first = First::Name(Name::new("人").unwrap());
    let (_, outcome) = init(&mut next, &request(), &first).unwrap();
    actors.apply(&outcome.changes);
    let person = Claim::Name(Name::new("人").unwrap());
    let by = |claim: &Claim, reader| actors::Given {
        actor_arg: Some(claim.clone()),
        reader_arg: Reader::parse(reader).ok(),
        ..actors::Given::default()
    };
    let caller = |own: actors::Given| actors.caller(own.named().unwrap(), Err(Reason::KindUnknown));
    let owner = caller(by(&person, "human")).unwrap();
    let new = NewActor::Name(Name::new("係").unwrap(), ActorKind::Agent);
    let made = actors::Actors::clone(&actors);
    let made = kbp_rules::setup::add(&mut next, &request(), &made, &owner, &new).unwrap();
    let mut actors = actors.clone();
    actors.apply(&made.changes);
    let agent = by(&Claim::Name(Name::new("係").unwrap()), "ai:claude");
    let agent = actors
        .caller(agent.named().unwrap(), Err(Reason::KindUnknown))
        .unwrap();
    // 人の名前でも、読む相手がAIなら、本人の操作とみなさない
    let driven = actors.caller(
        by(&person, "ai:claude").named().unwrap(),
        Err(Reason::KindUnknown),
    );
    let driven = driven.unwrap();

    let last = Scope {
        ai: deny(&["codex"]),
        external: External::Limited,
    };
    let talk = |names: &[&str]| Conversation::from_lines([deny(names)]).unwrap();
    let cases = [
        (None, None, talk(&[]), deny(&["codex"]), false),
        (None, None, talk(&["agy"]), deny(&["codex", "agy"]), false),
        (
            Some(deny(&["codex", "agy"])),
            None,
            talk(&[]),
            deny(&["codex", "agy"]),
            false,
        ),
        (
            Some(deny(&[])),
            None,
            talk(&["codex"]),
            deny(&["codex"]),
            false,
        ),
        (Some(deny(&[])), None, talk(&[]), deny(&[]), true),
        (Some(deny(&["agy"])), None, talk(&[]), deny(&["agy"]), true),
        (
            None,
            Some(External::Public),
            talk(&[]),
            deny(&["codex"]),
            true,
        ),
        (
            None,
            Some(External::None),
            talk(&[]),
            deny(&["codex"]),
            false,
        ),
    ];
    for (ai, external, conversation, expected, looser) in cases {
        let own = Given {
            ai,
            external,
            ..given()
        };
        let run = |caller, version, now: Option<u64>| {
            let now = now.map(|version| Current {
                archive: false,
                version,
                value: last.clone(),
                next: 9,
            });
            let talk = Some(conversation.clone());
            revise(
                &mut ids(),
                &request(),
                caller,
                (id(5), version),
                now,
                &own,
                talk,
            )
        };
        for own in [&agent, &driven] {
            match run(own, 3, Some(3)) {
                Ok(done) => assert_eq!(
                    (done.items[0].ai.as_ref(), looser),
                    (Some(&expected), false)
                ),
                Err(own) => assert_eq!((own.reason, looser), (Reason::LoosenNeedsPerson, true)),
            }
        }
        let done = run(&owner, 3, Some(3)).unwrap();
        assert_eq!(done.items[0].ai, Some(expected));
        assert_eq!(
            (done.items[0].obj.part(), done.items[0].made),
            (Some(9), false)
        );
        for (version, now, reason) in [
            (2, Some(3), Reason::MaterialChanged),
            (4, Some(3), Reason::MaterialChanged),
            (3, None, Reason::NoMaterial),
        ] {
            assert_eq!(run(&owner, version, now).unwrap_err().reason, reason);
        }
    }
    let unread = add(&mut ids(), &request(), &given(), None).unwrap_err();
    assert_eq!(unread.reason, Reason::ConversationUnreadable);
}
