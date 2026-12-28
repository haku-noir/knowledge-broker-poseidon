//! 参照（約束の2章）、秘密の検査、投入の規則。

use std::collections::BTreeMap;

use kbp_rules::actors::Given;
use kbp_rules::change::{Change, Channel, Operation, Outcome, Request, Stricter};
use kbp_rules::entry::{Capture, capture, title};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::{Place, Reason, Reject};
use kbp_rules::refs::{self, LONGEST, Match, Ref, Repo, Target, Worded};
use kbp_rules::visibility::{Ai, Conversation, External, Permit, Provider, Rejected, Scope};
use kbp_rules::written::Basis;
use proptest::prelude::*;

const ID: &str = "01QAP30VM0NM418HTA2QJPQM4A";
const REPO: &str = "git:9f1c2d3e4b5a69788796a5b4c3d2e1f00f1e2d3c";
const COMMIT: &str = "3333cccc4444dddd5555eeee6666ffff7777aaaa";

fn parse(text: &str) -> Ref {
    Ref::parse(text).unwrap_or_else(|| panic!("{text}"))
}

fn known(own: &Ref) -> bool {
    !matches!(own, Ref::Unknown(_))
}

/// どの書き方でも、書き出すと元の文字に戻る。文字を `texts` のIDに替えても、同じ形に戻る
#[test]
fn a_reference_is_written_back_as_it_was() {
    let mut all: Vec<(String, bool)> = Vec::new();
    for kind in Target::ALL {
        let ends = " @2 #sec=見出し @2#line=10-20 #page=3 #%E6%84%8F #t=509.5-518.7 #t=0.05 #t=1.50 #turn=12-12 #turn=5-3 #line=01-03 #t=0.1234 #line=12345678901";
        all.extend(
            ends.split(' ')
                .map(|end| (format!("{}/{ID}{end}", kind.name()), true)),
        );
        let ends = "@0 @02 @ @x # / x".split(' ');
        all.extend(ends.map(|end| (format!("{}/{ID}{end}", kind.name()), false)));
    }
    let ends = " :docs/設計.md :a%23b.md#sec=x :a:b@1#line=3".split(' ');
    all.extend(ends.map(|end| (format!("{REPO}@{COMMIT}{end}"), true)));
    let others = "wp:goal/g-1 x-0123456789abcdef new:kind/1#a=b wmh:new/1 git:名前@1111aaaa:x git:1111aaaa@2222bbbb:";
    all.extend(others.split(' ').map(|own| (own.into(), false)));
    for (text, expected) in all {
        let own = parse(&text);
        assert_eq!((own.to_string(), known(&own)), (text.clone(), expected));
        let mut next = 0;
        let worded = own.map(|body| {
            next += 1;
            let id = Ulid::from_bits(next);
            Worded { id, body }
        });
        assert_eq!(worded.to_string(), text);
        // 列には、書かれた文字が一つも入らない
        let column = worded.column();
        let plain = |c: char| c.is_ascii_alphanumeric() || ":/#=@.-".contains(c);
        assert!(column.chars().all(plain), "{column}");
        let words: BTreeMap<_, _> = worded
            .words()
            .into_iter()
            .map(|own| (own.id, own.body))
            .collect();
        let back = Ref::from_column(&column)
            .unwrap()
            .map(|id| words[&id].clone());
        assert_eq!(back.to_string(), text);
    }
    let long = format!("new:{}", "あ".repeat(1997));
    for wrong in [
        "",
        "見出し",
        "Wmh:task/1",
        "wmh:",
        ":x",
        "x-12",
        "z-0123456789",
        "new:a\nb",
        "new:a\u{2028}b",
        &long,
    ] {
        assert_eq!(Ref::parse(wrong), None, "{wrong:.20}");
    }
}

proptest! {
    #[test]
    fn any_text_is_refused_or_written_back(text in "(wmh:doc/01QAP30VM0NM418HTA2QJPQM4A|git:1111aaaa@2222bbbb|kh)?[:@#=0-9a-c.%-]{0,8}") {
        if let Some(own) = Ref::parse(&text) {
            prop_assert_eq!(own.to_string(), text);
        }
    }
}

/// 引く参照、結んだ参照、合い方。`-` は合わない、`!` は違う版。`D`、`T`、`C`、`O` は文書、会話、二つのコミット
const LINKS: &str = "
T#turn=12-13 T#turn=13 overlap
T#turn=1-5 T#turn=5-9 overlap
T#turn=1-5 T#turn=6 -
T T#turn=6 object
T#turn=1 T whole
D@1 D@2 object!
D D@2 object
D#sec=x D#line=3 unclear
D#line=3 D#page=3 unclear
D#sec=%E6%84%8F D#sec=意 overlap
D#sec=x D#sec=y -
D#t=1.5-2 D#t=1.25-1.5 overlap
C C object
C C:a.md -
C:a.md C -
C O object!
C:a.md O:a.md#line=2 object!
C:a.md C:b.md -
C:a%20b.md C:a%20b.md object
ad:thread/0a ad:thread/0a#seq=1..2 object
D wmh:task/01QAP30VM0NM418HTA2QJPQM4A -
C git:9f1c2d3e4b5a69788796a5b4c3d2e1f00f1e2d3c@3333cccc object
git:docs@1111aaaa:a.md#line=1-5 git:docs@1111aaaa:a.md#line=5 overlap
git:docs@1111aaaa:a.md git:docs@2222bbbb:a.md#line=5 object!
git:docs@1111aaaa git:docs.v1@1111aaaa -
D#t=0.1234 D#t=0.1-0.2 overlap
D#t=0.1234 D#t=0.12341 -
D#t=0.1234567890123456789 D#t=0.1 unclear
D#line=01-03 D#line=2 overlap
D#line=01-03 D#line=4 -
D#line=%31-3 D#line=2 overlap
D#line=3- D#line=2 unclear
D#line=x D#line=y unclear
D#line=5-3 D#line=5-3 overlap
D#sec=%ff D#sec=%fe -
C:%ff.md C:%fe.md -
C:%ff.md C:%FF.md object";

/// 逆引きの合い方。`contracts/kbp-io/rules.py` の `link_match` に、短く書いたコミットを足したもの
#[test]
fn links_match_by_the_place_they_point_at() {
    let names = [
        ('D', format!("wmh:doc/{ID}")),
        ('T', format!("acz:thread/{ID}")),
        ('C', format!("{REPO}@{COMMIT}")),
        ('O', format!("{REPO}@1111aaaa")),
    ];
    let whole = |text: &str| {
        let found = names.iter().find(|(own, _)| text.starts_with(*own));
        parse(&found.map_or(text.into(), |(own, to)| text.replacen(*own, to, 1)))
    };
    for row in LINKS.trim().lines() {
        let [asked, linked, expected] = row.split(' ').collect::<Vec<_>>()[..] else {
            panic!("{row}");
        };
        let how = |own: Match| own.name() == expected.trim_end_matches('!');
        let expected = Match::ALL
            .into_iter()
            .find(|own| how(*own))
            .map(|own| (own, expected.ends_with('!')));
        assert_eq!(whole(asked).finds(&whole(linked)), expected, "{row}");
    }
}

fn request(source: Option<&str>) -> Request {
    let worded = |body| Worded {
        id: Ulid::from_bits(1),
        body,
    };
    Request {
        op: Ulid::from_bits(2),
        op_given: true,
        operation: Operation::Capture,
        given: Given::default(),
        checked: Err(Reason::KindUnknown),
        channel: Channel::Cli,
        source: source.map(|own| parse(own).map(worded)),
        at: Time(1),
        source_failed: None,
        during: None,
        secret_checked: false,
        dry_run: false,
    }
}

fn plain(body: &str, basis: &[&str]) -> Capture {
    Capture {
        body: body.into(),
        refs: Vec::new(),
        basis: basis.iter().map(|own| parse(own)).collect(),
        own: Scope {
            external: External::None,
            ..Scope::OPEN
        },
    }
}

fn deny(name: &str) -> Ai {
    Ai::new(
        Permit::Allow,
        [(Provider::new(name).unwrap(), Permit::Deny)],
    )
}

fn scope(ai: Ai) -> Scope {
    Scope { ai, ..Scope::OPEN }
}

/// `values` にない対象の値は、知らない
fn run(
    request: &Request,
    own: &Capture,
    conversation: Option<Conversation>,
    values: &[(Obj, Scope)],
) -> Result<Outcome, Reject> {
    let mut next = 100;
    let mut ids = || {
        next += 1;
        Ulid::from_bits(next)
    };
    capture(&mut ids, request, own, conversation, |basis| {
        let Basis::Objects { first, last } = basis else {
            return Ok(BTreeMap::new());
        };
        let within = |own: &Obj| {
            (own.kind(), own.id()) == (first.kind(), first.id())
                && (first.part()..=*last).contains(&own.part())
        };
        Ok(values
            .iter()
            .filter(|own| within(&own.0))
            .cloned()
            .collect())
    })
}

fn refused(own: &Capture) -> (Reason, Option<Place>) {
    let reject = run(&request(None), own, Some(Conversation::NoFile), &[]).unwrap_err();
    (reject.reason, reject.place)
}

#[test]
fn the_title_is_the_first_sentence_of_the_first_line() {
    let long = "長".repeat(121);
    let cut = format!("{}…", "長".repeat(119));
    for (body, expected) in [
        ("一文目。二文目。\n次の行", "一文目"),
        ("\n  \n 題だけ \r\n本文", "題だけ"),
        ("。始まり", "。始まり"),
        ("a\tb\rc", "a b"),
        (&long[3..], &long[3..]),
        (&long, &cut),
    ] {
        assert_eq!(title(body), expected);
    }
}

/// 大きさと、本文の元に使える形。ACZの会話はTurn、版のある種類は版、Gitはコミットまで要る
#[test]
fn a_capture_is_refused_by_size_and_by_loose_basis() {
    assert_eq!(refused(&plain(" \n", &[])), (Reason::MissingBody, None));
    assert_eq!(
        refused(&plain(&"a".repeat(32 * 1024 + 1), &[])).0,
        Reason::TooLarge
    );
    let whole = run(
        &request(None),
        &plain(&"a".repeat(32 * 1024), &[]),
        Some(Conversation::NoFile),
        &[],
    );
    assert!(whole.is_ok());
    assert_eq!(refused(&plain("a", &["wp:goal/1"; 51])).0, Reason::TooLarge);

    let good = "wmh:task/ID@1 wmh:doc/ID@2#sec=x wmh:report/ID kbp:entry/ID kbp:knowledge/ID@1 \
                kbp:source/ID@1 acz:message/ID acz:thread/ID#turn=3 acz:thread/ID#turn=3-3 wp:goal/g-1 \
                w-01234567 git:1111aaaa@2222bbbb git:1111aaaa@2222bbbb:a.md git:docs_v1.0@2222bbbb:a.md";
    let loose = "wmh:task/ID wmh:report/ID@1 wmh:project/ID wmh:run/ID kbp:knowledge/ID kbp:source/ID \
                 kbp:entry/ID@1 acz:thread/ID acz:thread/ID#line=3 acz:thread/ID#turn=5-3 \
                 acz:profile/ID new:kind/1 wmh:new/1 git:名前@2222bbbb:a.md git:docs@main:a.md";
    let first = "kbp:entry/01QAP30VM0WSGZ9J9NX2JTGCT9";
    let value = [(Obj::parse(first).unwrap(), scope(deny("codex")))];
    for (all, bad) in [(good, false), (loose, true)] {
        for own in all.split_whitespace() {
            let own = own.replace("ID", ID);
            let reject = run(
                &request(None),
                &plain("a", &[first, &own]),
                Some(Conversation::NoFile),
                &value,
            );
            let reject = reject.unwrap_err();
            let expected = match own.split(':').next().unwrap() {
                _ if bad => Reason::BadBasis,
                "wmh" => Reason::WmhUnread,
                "acz" => Reason::AczUnread,
                "git" => Reason::NotCollected,
                _ => Reason::SourceUnknown,
            };
            assert_eq!(reject.reason, expected, "{own}");
        }
    }
}

/// KBP-29、KBP-8。値は、会話と元のどれよりも緩くない。何に合わせて厳しくしたかも返す
#[test]
fn kbp_29_a_capture_is_never_looser_than_what_was_read() {
    let turns =
        [3, 4].map(|turn| Obj::new(Kind::Turn, Ulid::parse(ID).unwrap(), Some(turn)).unwrap());
    let values = [
        (turns[0], scope(Ai::new(Permit::Allow, []))),
        (turns[1], scope(deny("agy"))),
    ];
    let own = plain(
        "a",
        &[
            &format!("acz:thread/{ID}#turn=3"),
            &format!("acz:thread/{ID}#turn=3-4"),
        ],
    );
    let lines = [Ai::new(Permit::Allow, []), deny("codex")];
    let conversation = Conversation::from_lines(lines).unwrap();
    let done = run(&request(None), &own, Some(conversation), &values).unwrap();
    assert_eq!(done.items[0].ai, Some(deny("codex").combine(&deny("agy"))));
    let stricter = [(None, "codex"), (Some(1), "agy")].map(|(basis, name)| Stricter {
        basis,
        made: None,
        denied: scope(deny(name)),
    });
    assert_eq!(done.stricter, stricter);

    let unreadable = run(&request(None), &own, None, &values).unwrap_err();
    assert_eq!(unreadable.reason, Reason::ConversationUnreadable);
}

/// KBP-30。見本は、この試験のソースにそのまま現れないように組み立てる
#[test]
fn kbp_30_keys_are_found_wherever_words_are_kept() {
    let body = "a1B2".repeat(12);
    let mut keys: Vec<String> = [
        "sk-ant-",
        "sk-",
        "sk-proj-",
        "sk-svcacct-",
        "github_pat_",
        "AIza",
        "xoxb-",
        "tskey-",
        "glpat-",
        "npm_",
        "sk_live_",
        "sk_test_",
        "rk_live_",
        "sk-or-v1-",
        "hf_",
    ]
    .map(|head| format!("{head}{body}"))
    .into();
    keys.extend(["ghp", "gho", "ghu", "ghs", "ghr"].map(|head| format!("{head}_{}", &body[..36])));
    keys.extend(["AKIA", "ASIA"].map(|head| format!("{head}{}", "Q7".repeat(8))));
    keys.extend(["", "RSA "].map(|kind| format!("-----BEGIN {kind}{} KEY-----", "PRIVATE")));
    for key in &keys {
        let found = |own: &Capture| refused(own);
        let secret = |place| (Reason::SecretFound, Some(place));
        assert_eq!(
            found(&plain(&format!("一行目\n鍵は{key}です"), &[])),
            secret(Place::Body(2)),
            "{key:.8}"
        );
        for before in ["鍵", "_", "1", "x\\n", "x\\t"] {
            let found = found(&plain(&format!("{before}{key}"), &[]));
            assert_eq!(found, secret(Place::Body(1)), "{before}{key:.8}");
        }
        let encoded: String = key.bytes().map(|b| format!("%{b:02X}")).collect();
        assert_eq!(
            found(&plain(&format!("一\n二 {encoded}"), &[])),
            secret(Place::Body(2))
        );
        for text in [
            format!("new:{key}"),
            format!("wmh:doc/{ID}@1#sec={encoded}"),
            format!("{REPO}@{COMMIT}:{encoded}"),
        ] {
            assert_eq!(
                found(&plain(
                    "a",
                    &["kbp:entry/01QAP30VM0WSGZ9J9NX2JTGCT9", &text]
                )),
                secret(Place::Basis(2))
            );
            let refs = Capture {
                refs: vec![parse(&text)],
                ..plain("a", &[])
            };
            assert_eq!(found(&refs), secret(Place::Refs(1)));
            let checked = Request {
                secret_checked: true,
                ..request(None)
            };
            assert!(run(&checked, &refs, Some(Conversation::NoFile), &[]).is_ok());
        }
    }
    let long = "abcdefgh0".repeat(5);
    let capital = "REGIONALOFFICESTAFFLIST";
    let innocent = [
        "sk-short",
        "task-list",
        "ghp_abc",
        "-----BEGIN CERTIFICATE-----",
        "AKIA",
        "%zz sk-%",
        &format!("task-{long}"),
        &format!("disk-{long}"),
        &format!("risk-ant-{long}"),
        &format!("ASIA{capital}"),
        &format!("AKIA{capital}2030"),
    ];
    for own in innocent {
        assert!(
            run(
                &request(None),
                &plain(own, &[]),
                Some(Conversation::NoFile),
                &[]
            )
            .is_ok(),
            "{own}"
        );
    }
}

/// 後で消せない所には、鍵の形のものを入れない。プロバイダの名前は断り、リポジトリIDなら `texts` に置く
#[test]
fn kbp_30_names_are_never_shaped_like_keys() {
    for head in ["sk-ant-", "tskey-", "xoxb-", "glpat-", "x_sk-proj-"] {
        let key = format!("{head}{}", "a1b2".repeat(5));
        assert_eq!(Provider::new(&key), Err(Rejected::ProviderName), "{head}");
        assert!(!known(&parse(&format!("git:{key}@1111aaaa"))), "{head}");
    }
    for name in ["claude", "task-runner-0123456789abcdefghij", "sk-short"] {
        assert!(Provider::new(name).is_ok(), "{name}");
    }
}

/// 参照の中の文字は、`texts` に置くものだけに入る
#[test]
fn words_of_references_are_kept_only_as_texts() {
    let own = Capture {
        refs: vec![
            parse("new:目印"),
            parse(&format!("{REPO}@{COMMIT}:目印.md#sec=目印")),
        ],
        ..plain("本文", &[])
    };
    let done = run(
        &request(Some("new:目印")),
        &own,
        Some(Conversation::NoFile),
        &[],
    )
    .unwrap();
    let mut texts = 0;
    for change in &done.changes {
        match change {
            Change::Text(own) => texts += usize::from(own.body.contains("目印")),
            Change::Refs { all, .. } => {
                assert!(all.iter().all(|own| !own.column().contains("目印")))
            }
            _ => {}
        }
    }
    assert_eq!(texts, 3);
}

/// 索引に入れる名前は、書いた参照を、そのまま読めるものだけ。行の範囲を付けても、長すぎない
#[test]
fn a_name_in_the_index_can_always_be_referred_to() {
    let repo = Repo::parse("a").unwrap();
    let commit = "1".repeat(40);
    let write = |path: &str| refs::file(&repo, &commit, path);
    for path in [
        "README.md",
        "a b/%41#:.md",
        "一\n\"\u{202e}.md",
        ":(glob)*",
        "a/ .md ",
    ] {
        let own = Ref::parse(&write(path).unwrap()).unwrap();
        assert_eq!(own.document().unwrap().path.as_deref(), Some(path));
    }
    let head = write("a").unwrap().len() - 1;
    let most = LONGEST - head - "#line=1234567-1234567".len();
    assert!(write(&"a".repeat(most)).is_some());
    for path in ["a\\b.md", "a/../b.md", "a//b.md", "", &"a".repeat(most + 1)] {
        assert_eq!(write(path), None, "{path}");
    }
}
