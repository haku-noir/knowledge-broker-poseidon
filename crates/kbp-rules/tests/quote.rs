//! 引用と抜粋の照合。書き方の読み取り、原本との比べ、写し、挙げ方、前の版からの引用。

use std::collections::BTreeMap;

use kbp_rules::actors::{Actors, Claim, Given};
use kbp_rules::change::{Change, Field};
use kbp_rules::ids::Ulid;
use kbp_rules::objects::Obj;
use kbp_rules::proposal::{Check, Proposal, Seen};
use kbp_rules::quote::*;
use kbp_rules::reason::{Place, Reason};
use kbp_rules::refs::Ref;
use kbp_rules::visibility::Scope;
use proptest::prelude::*;

const ENTRY: &str = "kbp:entry/01QAP30VM0NM418HTA2QJPQM4A";

fn to(own: &str) -> Ref {
    Ref::parse(own).unwrap()
}

fn open(body: &str, others: &[&str], partial: bool) -> Original {
    Original::Open(Words {
        body: String::from(body).into(),
        others: others.iter().map(|own| (*own).into()).collect(),
        partial,
    })
}

/// 読めた引用は「行:引用文」、書き方の違うものは「行?」
fn read(body: &str) -> String {
    let all = quotes(body).into_iter().map(|own| match own {
        Ok(own) => {
            assert!(own.to.to_string().starts_with("kbp:entry"));
            format!("{}:{}", own.line, own.text)
        }
        Err(line) => format!("{line}?"),
    });
    all.collect::<Vec<_>>().join(" ")
}

#[test]
fn quotes_are_read_only_outside_code() {
    let one = |text: &str| format!("[Quote] 「{text}」（{ENTRY}）");
    let good = one("甲");
    #[rustfmt::skip]
    let cases = [
        (good.clone(), "1:甲"),
        (format!("一\r\n\n- {good}。{}", one("彼は「はい「乙」」（笑）と\n言う")), "3:甲 3:彼は「はい「乙」」（笑）と\n言う"),
        (good.replace("] ", "]"), "1:甲"),
        (format!("[Quote] 「甲」（{ENTRY}#sec=節（一））"), "1:甲"),
        (one("`甲` ```"), "1:`甲` ```"),
        // 書き方の違うもの
        ("[Quote]".into(), "1?"),
        (one(" \n"), "1?"),
        (format!("[Quote] 「甲（{ENTRY}）\n\n{good}"), "1? 3:甲"),
        (format!("[Quote] 甲（{ENTRY}）"), "1?"),
        ("[Quote] 「甲」（どこか）".into(), "1?"),
        (good.replace("」（", "」 （"), "1?"),
        ("[Quote](new:x) 「甲」".into(), "1?"),
        // コードの囲み
        (format!("`{good}` ``a`{good}`` {good}"), "1:甲"),
        (format!("```md\n{good}\n``\n````  \n{good}"), "5:甲"),
        (format!("- 一\n    ```\n    {good}\n    ```\n{good}"), "5:甲"),
        (format!("```\n{good}"), ""),
        // 閉じていない「`」と、行をまたぐ「`」は、囲みではない
        (format!("` {good}\n`"), "1:甲"),
        (format!("```a``` {good}"), "1:甲"),
        (format!("\\`{good}`"), "1:甲"),
        ("[quote] [Summary] 「甲」".into(), ""),
    ];
    for (body, expected) in cases {
        assert_eq!(read(&body), expected, "{body}");
    }
}

#[test]
fn a_quote_must_be_in_the_place_as_it_is() {
    use Match::*;
    let body = "一行目 です\r\n二行目\n\n四　行目 の終わり";
    let own = open(body, &["題の文", "要点の文"], false);
    #[rustfmt::skip]
    let cases = [
        ("", "一行目\n です 二行目", Same),
        ("", "二行目\r\n\r\n 四 行目", Same),
        ("", "一行目です", Unlike),
        ("", "一行目 です。", Unlike),
        ("", "題の文", Same),
        // 項目をまたいでは、合わない
        ("", "題の文 要点の文", Unlike),
        ("#line=1-2", "です 二行目", Same),
        ("#line=1", "です 二行目", Unlike),
        ("#line=2", "一行目", Unlike),
        ("#line=1", "題の文", Unlike),
        ("#%6Cine=4", "四 行目", Same),
        ("#line=3", "四", Unlike),
        ("#line=9-9999999999", "四", Unlike),
        ("#sec=どこか", "二行目", Unlike),
    ];
    for (spot, text, expected) in cases {
        let to = to(&format!("{ENTRY}{spot}"));
        assert_eq!(own.matches(&to, text), expected, "{spot} {text}");
    }
    // 見出しの指定では、下の見出しの節までを探す。選べない見出しでは、どこにも合わない
    let own = open(
        "# 一\n甲\n## 二\n乙\n### 三\n丙\n## 二、続き\n丁\n# 同じ\n# 同じ\n戊",
        &["題の文"],
        false,
    );
    for (spot, text, expected) in [
        ("二", "乙 ### 三 丙", Same),
        ("%E4%BA%8C", "丙", Same),
        ("二", "丁", Unlike),
        ("二", "二", Same),
        ("二", "題の文", Unlike),
        ("同じ", "戊", Unlike),
    ] {
        let to = to(&format!("{ENTRY}#sec={spot}"));
        assert_eq!(own.matches(&to, text), expected, "{spot} {text}");
    }
    // 論文の中身は、台帳にはない
    let ledger = open("", &["題の文"], true);
    assert_eq!(ledger.matches(&to(ENTRY), "題の文"), Same);
    assert_eq!(ledger.matches(&to(ENTRY), "論文の中身"), Unread);
    let chapter = to(&format!("{ENTRY}#sec=2"));
    assert_eq!(ledger.matches(&chapter, "題の文"), Same);
}

/// 照合と写しを、1文字ずつ比べる単純な判定と比べる
fn naive(body: &str, lines: Option<(usize, usize)>, text: &str) -> bool {
    let words = |own: &str| -> Vec<char> {
        let mut out: Vec<char> = Vec::new();
        for c in own.chars() {
            let c = if "\r\n\u{3000}".contains(c) { ' ' } else { c };
            if c != ' ' || out.last().is_some_and(|last| *last != ' ') {
                out.push(c);
            }
        }
        out.pop_if(|own| *own == ' ');
        out
    };
    let mut part = String::new();
    for (at, line) in body.split('\n').enumerate() {
        if lines.is_none_or(|(from, to)| from <= at + 1 && at < to) {
            part += line;
            part.push('\n');
        }
    }
    let (part, text) = (words(&part), words(text));
    (0..=part.len()).any(|at| part[at..].starts_with(&text))
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 3000,
        failure_persistence: None,
        rng_seed: proptest::test_runner::RngSeed::Fixed(8),
        ..ProptestConfig::default()
    })]

    #[test]
    fn matching_agrees_with_a_naive_reading(
        body in "[甲乙 \u{3000}\n「]{0,24}", other in "[甲乙 \n]{1,5}",
        cut in (0..24_usize, 1..8_usize), lines in proptest::option::of((1..5_usize, 0..4_usize)),
    ) {
        // 半分は、原本から切り取ったもの
        let cut: String = body.chars().skip(cut.0).take(cut.1).collect();
        let lines = lines.map(|(from, more)| (from, from + more));
        let spot = lines.map_or(String::new(), |(from, last)| format!("#line={from}-{last}"));
        let (to, own) = (to(&format!("{ENTRY}{spot}")), open(&body, &[], false));
        for text in [cut, other] {
            if text.trim().is_empty() {
                continue;
            }
            let found = own.matches(&to, &text) == Match::Same;
            prop_assert_eq!(found, naive(&body, lines, &text), "{:?} {:?}", body, text);
        }
    }
}

/// 対象の版の本文が `base` で、`body` に直す変更案
fn revision(base: Option<&str>, body: &str, basis: &[&str]) -> (Proposal, Seen) {
    let mut own = finding(body);
    own.basis = basis.iter().map(|own| to(own)).collect();
    let mut seen = Seen::default();
    if let Some(base) = base {
        let target = Obj::parse("kbp:knowledge/01QAP30VM0NM418HTA2QJPQM4A@1").unwrap();
        own.action = kbp_rules::proposal::Action::Revise;
        (own.about, own.target) = ("直す".into(), Some(target));
        let state = kbp_rules::change::State::Current;
        seen.newest.insert(target.id(), (1, state));
        seen.target = Some(kbp_rules::proposal::Target {
            now: kbp_rules::knowledge::Current {
                version: 1,
                rev: 1,
                state,
                evidence: vec![],
                relations: vec![],
            },
            own: finding(base).draft.content().unwrap(),
            value: Scope::OPEN,
            basis: Default::default(),
            examples: vec![],
            unseen: vec![],
        });
    }
    (own, seen)
}

fn finding(body: &str) -> Proposal {
    use kbp_rules::knowledge::{Draft, Impact, Sort, Support};
    Proposal {
        action: kbp_rules::proposal::Action::New,
        draft: Draft {
            sort: Some(Sort::Finding),
            title: "題".into(),
            summary: "要点".into(),
            checked_scope: "範囲".into(),
            body: body.into(),
            support: Some(Support::Hypothesis),
            impact: Some(Impact::Normal),
            ..Draft::default()
        },
        about: String::new(),
        reason: "理由".into(),
        target: None,
        replaces: vec![],
        replaced_by: None,
        basis: vec![],
        evidence: vec![],
        cancel: vec![],
        relations: vec![],
        remove: vec![],
        words: vec![],
        edits: vec![],
        show: vec![],
        hide: vec![],
        forget: vec![],
        scope: Default::default(),
    }
}

/// 外れた理由と場所、照らせなかった場所
fn examined(own: &Proposal, seen: &Seen) -> (Vec<(Reason, String)>, Vec<Place>) {
    let all = own.examined(false, seen);
    assert_eq!(all.skipped.contains(&Check::Quote), !all.unread.is_empty());
    let failed = all.failed.into_iter().map(|(check, own)| {
        assert_eq!(check, Check::Quote);
        (own.reason, own.place.unwrap().to_string())
    });
    (failed.collect(), all.unread)
}

/// 会話の値はTurnごとなので、引用したTurnのすべてを挙げる。ほかは、箇所が違ってもよい
#[test]
fn kbp_8_a_quoted_source_must_be_cited() {
    let turn = |own: &str| format!("acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn={own}");
    let git = |own: &str| format!("git:{}@{}{own}", "1".repeat(40), "2".repeat(40));
    let source = |own: u8| format!("kbp:source/01QAP30VM0NM418HTA2QJPQM4A@{own}");
    let (six, line) = (turn("6"), format!("{ENTRY}#line=1"));
    #[rustfmt::skip]
    let cases = [
        (line.clone(), vec![ENTRY.into()], None),
        (ENTRY.into(), vec![], Some(Reason::QuoteNotCited)),
        (source(2), vec![source(1)], Some(Reason::QuoteNotCited)),
        (turn("5-7"), vec![turn("7-9"), turn("4-5"), six.clone()], None),
        (turn("5-7"), vec![turn("7-9"), turn("4-5")], Some(Reason::QuoteNotCited)),
        (turn("5"), vec![turn("9")], Some(Reason::QuoteNotCited)),
        (six.split('#').next().unwrap().into(), vec![six], Some(Reason::QuoteNotCited)),
        (git(":a.md#sec=x"), vec![git(":a.md")], None),
        (git(":a.md"), vec![git(":b.md")], Some(Reason::QuoteNotCited)),
        (git(""), vec![git("")], Some(Reason::WholeCommit)),
    ];
    for (quoted, basis, expected) in cases {
        let basis: Vec<&str> = basis.iter().map(|own| &**own).collect();
        let body = format!("一\n[Quote] 「甲」（{quoted}）");
        let (own, seen) = revision(None, &body, &basis);
        let (failed, unread) = examined(&own, &seen);
        let place = "body の2行目".to_owned();
        let expected: Vec<_> = expected
            .into_iter()
            .map(|own| (own, place.clone()))
            .collect();
        assert_eq!(unread.is_empty(), !expected.is_empty(), "{quoted}");
        assert_eq!(failed, expected, "{quoted}");
    }
}

/// 前の版から文も参照も変えていない引用は、挙げていなくても、外れても、原本を送れなくても、断らない。直した引用と
/// 新しい引用は、外れなら断る
#[test]
fn an_unchanged_quote_never_stops_a_revision() {
    let old = format!("[Quote] 「甲」（{ENTRY}）");
    let states = [
        (open("甲", &[], false), None),
        (open("［消去］", &[], false), Some(Reason::QuoteUnlike)),
        (Original::Withheld, Some(Reason::RefWithheld)),
        (Original::Unread, None),
    ];
    for (original, refused) in states {
        let body = format!("直した本文\n{old}");
        let (own, mut seen) = revision(Some(&old), &body, &[]);
        let read = original == open("甲", &[], false);
        seen.originals = [(ENTRY.into(), original.clone())].into();
        let left = if read { vec![] } else { vec![Place::Body(2)] };
        assert_eq!(examined(&own, &seen), (vec![], left));
        // 文を直すか、版にない引用なら、挙げることも要る
        for base in [old.replace('甲', "乙"), "ほか".into()] {
            let (own, more) = revision(Some(&base), &body, &[]);
            let seen = Seen {
                originals: seen.originals.clone(),
                ..more
            };
            assert_eq!(examined(&own, &seen).0[0].0, Reason::QuoteNotCited);
            let own = Proposal {
                basis: vec![to(ENTRY)],
                ..own
            };
            let found = examined(&own, &seen).0.into_iter().map(|own| own.0);
            assert_eq!(found.collect::<Vec<_>>(), Vec::from_iter(refused));
        }
    }
}

/// 原本にある抜粋と、KBPが写した行は、指す先の値だけに合わせる。ほかは、会話の値にも合わせる（KBP-29）
#[test]
fn kbp_29_only_text_found_in_the_original_escapes_the_conversation() {
    use kbp_rules::knowledge::{Depth, Excerpt, NewEvidence, Proof};
    use kbp_rules::visibility::{Ai, Conversation, External, Permit, Scope};
    let key = format!("{}{}", "sk-ant-", "a1B2".repeat(6));
    let long = "長".repeat(700);
    // 切ると、鍵の始まりだけが残る
    let split = format!("{}{key}", "長".repeat(580));
    let body = format!("一行目\n  二行目  \n\n{long}\n{split}");
    let short = "長".repeat(600);
    #[rustfmt::skip]
    let cases = [
        (open(&body, &[], false), "#line=2", None, Ok(Some(("二行目", true)))),
        (open(&body, &[], false), "#line=1-2", None, Ok(Some(("一行目\n  二行目", true)))),
        (open(&body, &[], false), "#line=4", None, Ok(Some((&*short, true)))),
        (open(&body, &[], false), "#line=5", None, Ok(None)),
        (open(&body, &[], false), "#line=3", None, Ok(None)),
        (open(&body, &[], false), "#line=9", None, Ok(None)),
        (open(&body, &[], false), "", None, Ok(None)),
        (open(&body, &[], false), "", Some("一行目 二行目"), Ok(Some(("一行目 二行目", true)))),
        (open(&body, &[], false), "#line=1", Some("二行目"), Err(Reason::QuoteUnlike)),
        (open("", &["題"], true), "", Some("題"), Ok(Some(("題", true)))),
        (open("", &["題"], true), "", Some("中身"), Ok(Some(("中身", false)))),
        (Original::Unread, "#line=1", Some("二行目"), Ok(Some(("二行目", false)))),
        (Original::Unread, "#line=1", None, Ok(None)),
    ];
    let narrow = Conversation::from_lines([Ai::new(Permit::Deny, [])]).unwrap();
    for (at, (original, spot, excerpt, expected)) in cases.into_iter().enumerate() {
        let (mut own, mut seen) = revision(None, "本文", &[]);
        let to = to(&format!("{ENTRY}{spot}"));
        seen.originals = [(to.to_string(), original)].into();
        own.evidence = vec![NewEvidence {
            to,
            role: Proof::Case,
            depth: Depth::Checked,
            excerpt: excerpt.map(|body| Excerpt {
                body: body.into(),
                copied: false,
            }),
            note: None,
        }];
        let mut next = 0;
        let mut ids = || {
            next += 1;
            Ulid::from_bits(next)
        };
        let given = Given {
            actor_arg: Some(Claim::Thread(Ulid::from_bits(9))),
            ..Given::default()
        };
        let by = Actors::default().caller(given.named().unwrap(), Err(Reason::KindUnknown));
        let by = &by.unwrap();
        let known = |own: &kbp_rules::written::Basis| {
            let ai = Ai::new(Permit::Allow, []);
            let external = External::None;
            Ok::<_, kbp_rules::reason::Reject>(BTreeMap::from([(
                own.first().unwrap(),
                Scope { ai, external },
            )]))
        };
        let talk = Some(narrow.clone());
        let done =
            kbp_rules::proposal::write(&mut ids, &request(), by, &own, None, &seen, talk, known);
        let found = done.map_err(|own| own.reason).map(|done| {
            let mut all = done.changes.iter();
            let text = all.find_map(|own| match own {
                Change::Text(own) if own.field == Field::Excerpt => Some(own.clone()),
                _ => None,
            })?;
            let talk = done.changes.iter().find_map(|own| match own {
                Change::Create(new) => new.get(&text.obj).map(|own| own.conversation.clone()),
                _ => None,
            });
            Some((text.body, talk == Some(Conversation::Copied)))
        });
        let expected = expected.map(|own| own.map(|(body, copied)| (body.to_owned(), copied)));
        assert_eq!(found, expected, "{at}");
    }
}

fn request() -> kbp_rules::change::Request {
    kbp_rules::change::Request {
        op: Ulid::from_bits(1),
        op_given: true,
        operation: kbp_rules::change::Operation::ProposalAdd,
        given: Default::default(),
        checked: Err(Reason::KindUnknown),
        channel: kbp_rules::change::Channel::Cli,
        source: None,
        at: kbp_rules::ids::Time(1),
        source_failed: None,
        during: None,
        secret_checked: false,
        dry_run: false,
    }
}

/// 大きな原本を何百回照らしても、行と見出しは一度しか調べず、本文も写さない
#[test]
fn a_large_text_is_looked_through_once() {
    let body: String = (1..=100_000).map(|n| format!("# 節{n}\n文{n}\n")).collect();
    let own = open(&body, &[], false);
    let copy = own.clone();
    let (Original::Open(own), Original::Open(copy)) = (&own, &copy) else {
        unreachable!()
    };
    assert!(std::ptr::eq(own.body.as_str(), copy.body.as_str()));
    let own = Original::Open(copy.clone());
    let look = |n: usize| {
        for spot in [
            format!("#line={}", 2 * n),
            format!("#sec=節{n}"),
            String::new(),
        ] {
            let to = to(&format!("{ENTRY}{spot}"));
            assert_eq!(own.matches(&to, &format!("文{n}")), Match::Same);
        }
    };
    let time = |all: std::ops::Range<usize>| {
        let start = std::time::Instant::now();
        all.for_each(look);
        start.elapsed()
    };
    let first = time(1..2);
    assert!(time(2..500) < first * 100);
}
