//! 取り込み元の規則。型の照合、ファイルの公開範囲、控えから戻すとき。

use std::borrow::Cow;
use std::collections::BTreeMap;

use kbp_rules::collection::*;
use kbp_rules::ids::Ulid;
use kbp_rules::objects::Obj;
use kbp_rules::refs::Repo;
use kbp_rules::scope::Wanted;
use kbp_rules::visibility::{Ai, External, Permit, Provider, Reader, Scope};
use proptest::prelude::*;

/// 試験に要る分だけ、文字をそろえる
fn nfc(text: &str) -> Cow<'_, str> {
    text.replace("カ\u{3099}", "ガ").into()
}

fn deny(names: &[&str]) -> Ai {
    let names = names
        .iter()
        .map(|own| (Provider::new(own).unwrap(), Permit::Deny));
    Ai::new(Permit::Allow, names)
}

fn scope(names: &[&str]) -> Scope {
    Scope {
        ai: deny(names),
        external: External::Public,
    }
}

fn rule(pattern: &str, class: Class, ai: Option<Ai>) -> Rule {
    let wanted = Wanted { ai, external: None };
    Rule {
        pattern: pattern.into(),
        class,
        wanted,
    }
}

#[test]
fn patterns_follow_folders() {
    #[rustfmt::skip]
    let cases: [(&str, &[&str], &[&str]); 11] = [
        ("README.md", &["README.md"], &["docs/README.md", "readme.md", "README.mdx"]),
        ("docs/*.md", &["docs/a.md", "docs/.md", "docs/空 白.md"], &["docs/a/b.md", "a.md", "docs"]),
        ("docs/**", &["docs/a", "docs/a/b.md"], &["docs", "docsx/a", "a/docs/b"]),
        ("**/a.md", &["a.md", "b/a.md", "b/c/a.md"], &["ba.md", "a.md/b"]),
        ("a/**/b", &["a/b", "a/x/b", "a/x/y/b"], &["ab", "a/x/bb"]),
        ("**", &["a", "a/b"], &[]),
        ("設計/?.md", &["設計/甲.md"], &["設計/.md", "設計/甲乙.md", "設計//.md"]),
        ("*a*b", &["ab", "xaxb", "aabab"], &["ba", "a/b"]),
        ("**/x/**", &["x/a", "a/x/b/c"], &["x", "a/x"]),
        ("docs/ai-context/*/RESULT.md", &["docs/ai-context/甲/RESULT.md"], &["docs/ai-context/RESULT.md"]),
        ("[a]", &["[a]"], &["a"]),
    ];
    for (pattern, good, bad) in cases {
        good.iter()
            .for_each(|own| assert!(matches(pattern, own), "{pattern} {own}"));
        bad.iter()
            .for_each(|own| assert!(!matches(pattern, own), "{pattern} {own}"));
    }
    // 決まった形の長い型でも、すぐに終わる
    assert!(!matches(&("*a".repeat(100) + "b"), &"a".repeat(5000)));
}

/// 一つずつ試す、素朴な照合
fn naive(pattern: &[&str], path: &[&str]) -> bool {
    fn part(own: &[char], text: &[char]) -> bool {
        match own.split_first() {
            None => text.is_empty(),
            Some(('*', rest)) => (0..=text.len()).any(|at| part(rest, &text[at..])),
            Some((c, rest)) => {
                text.first().is_some_and(|t| *c == '?' || c == t) && part(rest, &text[1..])
            }
        }
    }
    let chars = |own: &str| own.chars().collect::<Vec<_>>();
    match pattern.split_first() {
        None => path.is_empty(),
        Some((&"**", [])) => !path.is_empty(),
        Some((&"**", rest)) => (0..=path.len()).any(|at| naive(rest, &path[at..])),
        Some((own, rest)) => {
            path.first()
                .is_some_and(|text| part(&chars(own), &chars(text)))
                && naive(rest, &path[1..])
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::with_cases(4000) })]

    #[test]
    fn any_pattern_agrees_with_the_naive_one(
        pattern in prop::collection::vec(prop_oneof!["\\*\\*", "[ab日?*]{1,4}"], 1..6),
        path in prop::collection::vec("[ab日]{1,4}", 1..6),
    ) {
        // `**` は、区切りの間に一つだけで書く
        prop_assume!(pattern.iter().all(|own| own == "**" || !own.contains("**")));
        let [own, parts]: [Vec<&str>; 2] = [&pattern, &path].map(|all| all.iter().map(|own| &**own).collect());
        prop_assert_eq!(matches(&pattern.join("/"), &path.join("/")), naive(&own, &parts));
    }
}

fn collection(id: u128, repo: &str, name: &str, whole: &[&str], rules: Vec<Rule>) -> Collection {
    let settings = Settings {
        name: name.into(),
        place: "/tmp/架空".into(),
        branch: "main".into(),
        scope: scope(whole),
        rules,
    };
    let (id, repo) = (Ulid::from_bits(id), Repo::parse(repo).unwrap());
    Collection {
        id,
        version: 1,
        repo,
        assigned: false,
        active: true,
        frozen: false,
        settings,
    }
}

#[test]
fn the_first_matching_rule_decides() {
    let mut rules = first_rules();
    rules.insert(
        0,
        rule("docs/design/内/**", Class::Design, Some(deny(&["codex"]))),
    );
    let own = collection(1, "a", "甲", &["gemini"], rules).settings;
    let names = |path| own.scope_of(path, nfc).ai;
    #[rustfmt::skip]
    let cases = [
        ("docs/design/内/a.md", Some(Class::Design), &["codex"][..]),
        ("docs/design/a.MD", Some(Class::Design), &["gemini"]),
        ("docs/ai-context/甲/RESULT.md", Some(Class::Report), &["gemini"]),
        ("docs/a.markdown", Some(Class::Document), &["gemini"]),
        ("README.md", Some(Class::Document), &["gemini"]),
        // 索引に入れないものにも、値はある
        ("docs/design/内/a.png", None, &["codex"]),
        ("src/main.rs", None, &["gemini"]),
        ("CHANGES.md", None, &["gemini"]),
        ("docs/md", None, &["gemini"]),
    ];
    for (path, class, denied) in cases {
        assert_eq!(
            (own.indexed(path, nfc), names(path)),
            (class, deny(denied)),
            "{path}"
        );
    }
    // 全体か型の一つでも送れなければ、送れないものがあるとみなす
    let open = |name| own.is_open_to(&Reader::parse(name).unwrap());
    let all = ["ai:codex", "ai:gemini", "ai:claude", "ai", "index", "human"].map(open);
    // `index` では、取り込み元の値で後から絞るので、送れる相手のどれかに送れない所があれば、送れないものがあるとする
    assert_eq!(all, [false, false, true, false, false, true]);
    assert_eq!(own.known().ai, Ai::OPEN);
    // 一つでも送れれば、取り込み元があることを示す
    let known = |name| own.is_known_to(&Reader::parse(name).unwrap());
    assert_eq!(
        ["ai:codex", "ai", "index", "human"].map(known),
        [true, false, true, true]
    );
    let closed = collection(1, "a", "甲", &["codex"], first_rules()).settings;
    let known = |name| closed.is_known_to(&Reader::parse(name).unwrap());
    let all = ["ai:codex", "ai", "ai:claude", "index", "human"].map(known);
    assert_eq!(all, [false, false, true, true, true]);
}

/// 型もパスも、文字をそろえてから比べる
#[test]
fn a_rule_meets_both_forms_of_a_name() {
    let (one, two) = ("docs/ガ?/**", "docs/カ\u{3099}?/**");
    for pattern in [one, two] {
        let rules = vec![rule(pattern, Class::Design, Some(deny(&["codex"])))];
        let own = collection(1, "a", "甲", &[], rules).settings;
        for path in ["docs/ガ甲/a.md", "docs/カ\u{3099}甲/a.md"] {
            assert_eq!(
                own.indexed(path, nfc),
                Some(Class::Design),
                "{pattern} {path}"
            );
            assert_eq!(own.scope_of(path, nfc).ai, deny(&["codex"]));
        }
        assert_eq!(own.indexed("docs/カ甲/a.md", nfc), None);
    }
}

/// 控えと今のDBの組み合わせ。残った登録を「名前 全体の不可 型の不可」で比べる
#[test]
fn kbp_34_restoring_keeps_the_registration_or_errs_on_the_strict_side() {
    let one = |id, repo, name, whole: &[&str], own: Option<&[&str]>| {
        collection(
            id,
            repo,
            name,
            whole,
            vec![
                rule("a/**", Class::Design, own.map(deny)),
                rule("**", Class::Report, None),
            ],
        )
    };
    let held = [one(1, "a", "甲", &[], Some(&["codex"]))];
    let noted = BTreeMap::from([(Obj::collection(Ulid::from_bits(1)), scope(&["gemini"]))]);
    let told = |current: Option<&[Collection]>, old| {
        let all = restored(&held, current, &noted, old)
            .into_iter()
            .map(|own| {
                let now = own.new.as_ref().map(|own| {
                    let ai = |ai: &Ai| {
                        ai.except()
                            .map(|own| own.0.as_str())
                            .collect::<Vec<_>>()
                            .join(",")
                    };
                    let own = &own.settings;
                    format!(
                        " {}/{}",
                        ai(&own.scope.ai),
                        own.rules[0].wanted.ai.as_ref().map_or("-".into(), ai)
                    )
                });
                format!(
                    "{}{}{}",
                    own.name,
                    now.unwrap_or_default(),
                    if own.spread { " 広げた" } else { "" }
                )
            });
        all.collect::<Vec<_>>()
    };
    // 今のDBが読めない。どの型の分か分からないので、全体と型の両方に当てる
    assert_eq!(told(None, false), ["甲 gemini/codex,gemini 広げた"]);
    // 今のものを、そのまま引き継ぐ。緩めたものも、控えの後に足したものも
    assert_eq!(told(Some(&held), false), ["甲"]);
    let now = [
        one(1, "a", "丙", &["x"], None),
        one(2, "b", "乙", &[], None),
    ];
    assert_eq!(told(Some(&now), false), ["丙 x/-", "乙 /-"]);
    // 今のDBが古い写しなら、控えと記録の不可も当てる
    assert_eq!(
        told(Some(&now), true),
        ["丙 codex,gemini,x/- 広げた", "乙 /-"]
    );
    // 記録に書く不可。今のDBが読めないか古ければ、残る不可のすべて。今のものを引き継ぐなら、控えから増えた分だけ
    let noted = |current: Option<&[Collection]>, old| {
        let all = restored(&held, current, &BTreeMap::new(), old).into_iter();
        all.map(|own| own.denied.ai).collect::<Vec<_>>()
    };
    assert_eq!(noted(None, false), [deny(&["codex"])]);
    assert_eq!(noted(Some(&held), false), [Ai::OPEN]);
    assert_eq!(noted(Some(&held), true), [deny(&["codex"])]);
    let now = [
        one(1, "a", "甲", &["x"], Some(&["codex"])),
        one(2, "b", "乙", &["y"], None),
    ];
    assert_eq!(noted(Some(&now), false), [deny(&["x"]), Ai::OPEN]);
    assert_eq!(
        noted(Some(&now), true),
        [deny(&["codex", "x"]), deny(&["y"])]
    );
    // 今のDBにないものの名前が使われていれば、外したものとして残す
    let taken = [one(9, "z", "甲", &[], None)];
    let all = restored(&held, Some(&taken), &BTreeMap::new(), false);
    let active: Vec<_> = all
        .iter()
        .map(|own| own.new.as_ref().unwrap().active)
        .collect();
    assert_eq!(active, [false, true]);
}

#[test]
fn report_ids_are_8_to_32_hex_digits() {
    let ids = |path: &str, text: &str| Vec::from_iter(report_ids(path, text));
    let long = "a".repeat(32);
    let path = format!("docs/ai-context/x-{long}/RESULT.md");
    assert_eq!(ids(&path, ""), [format!("x-{long}")]);
    for bad in ["x-1234567", "x-1234567A", "x-1234567g", "w-12345678"] {
        assert!(ids(&format!("{bad}/RESULT.md"), "").is_empty(), "{bad}");
    }
    assert!(ids("x-12345678", "").is_empty());
    let line = "# 題\n作業: w-12345678 / 実行: x-87654321 \n";
    assert_eq!(ids("a.md", line), ["w-12345678", "x-87654321"]);
    let half = "作業: w-12345678 / 実行: なし\n";
    assert!(ids("a.md", half).is_empty());
}
