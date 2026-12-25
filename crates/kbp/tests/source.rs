//! 資料の台帳を、約束の例と、`docs/detail.md` の7章で確かめる。

mod common;

use std::collections::BTreeSet;

use common::example::{ai_file, example, replaced, same_with_file, write_ai_file};
use common::world::{self, ADMIN, AGENT};
use common::{Caller, Place};
use serde_json::{Value, json};

const OP: &str = "01QAP8QZ00YYPN7BZNJT28ZW04";
const AI_FILE: (&str, &str) = ("KBP_AI", "@run/thread-K/ai.jsonl");
/// 例の道具
const S2: &str = "kbp:source/01QAP3BV60VACMXJJDJ8XR35HH";

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    place
}

fn agent<'a>(place: &'a Place, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", reader)])
}

fn tool(title: &str) -> Value {
    json!({"class": "tool", "title": title, "summary": "用途", "place": "<home>/tool"})
}

fn with(mut own: Value, more: Value) -> Value {
    own.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    own
}

fn made(reply: &Value) -> String {
    reply["data"]["items"][0]["ref"].as_str().unwrap().into()
}

fn add(own: &Caller, input: &Value) -> String {
    made(&own.ok("source add", &[], Some(&input.to_string())))
}

fn revise(own: &Caller, last: &str, input: &Value) -> String {
    made(&own.ok("source version", &[last], Some(&input.to_string())))
}

fn show(own: &Caller, what: &str) -> Value {
    own.ok("show", &[what], None)["data"]["items"][0].clone()
}

#[test]
fn a_tool_matches_the_examples() {
    let place = place();
    let own = agent(&place, "ai:claude");
    let shown = example("show.tool");
    let item = &shown["stdout"]["data"]["items"][0];
    let mut input = with(
        item["detail"].clone(),
        json!({"title": item["title"], "summary": item["summary"]}),
    );
    let first = own.ok("source add", &[], Some(&input.to_string()));
    let state = &first["data"]["items"][0];
    assert_eq!(
        [
            &state["state"],
            &state["version"],
            &state["rev"],
            &state["made"]
        ],
        [&json!("available"), &json!(1), &Value::Null, &json!(true)]
    );
    // 引数で渡しても、同じ
    input
        .as_object_mut()
        .unwrap()
        .retain(|_, own| own.is_string());
    let args: Vec<String> = input
        .as_object()
        .unwrap()
        .iter()
        .flat_map(|(name, own)| {
            [
                format!("--{}", name.replace('_', "-")),
                own.as_str().unwrap().into(),
            ]
        })
        .collect();
    let first_ref = made(&first);
    let args: Vec<&str> = std::iter::once(&first_ref)
        .chain(&args)
        .map(|own| &**own)
        .collect();
    let second = own.ok("source version", &args, None);
    assert_eq!(second["data"]["items"][0]["made"], false);
    let id = made(&first).replace("@1", "");
    let same_as =
        |example: &Value| same_with_file(&place.with(&[]), &replaced(example, &[(S2, &id)]));
    let got = same_as(&shown);
    assert_eq!(got["data"]["items"][0]["detail"], item["detail"]);

    let mut resolved = example("resolve.ok");
    let mine = |own: &Value| own.as_str().unwrap_or_default().starts_with(S2);
    let keep = |own: &mut Value, at: &str, other: &dyn Fn(&Value) -> bool| {
        let all = own.pointer_mut(at).unwrap().as_array_mut().unwrap();
        all.retain(|own| mine(own) || mine(&own["ref"]) || other(own));
    };
    keep(&mut resolved, "/argv", &|own| {
        !own.as_str().unwrap().contains(':')
    });
    keep(&mut resolved, "/stdout/data/items", &|_| false);
    keep(&mut resolved, "/ai_file/after", &|own| own["ref"].is_null());
    resolved["stdout"]["more"]["withheld"] = json!(0);
    same_as(&resolved);
}

/// 版を省けば今の版。値は版ごとに決まり、会話の値のファイルには、開いた版を書く
#[test]
fn each_version_has_its_own_content_and_value() {
    let place = place();
    let own = agent(&place, "ai:claude").set(AI_FILE.0, AI_FILE.1);
    write_ai_file(&own, &[json!({"ai": {"all": "allow"}})]);
    let one = add(&own, &with(tool("一つ目"), json!({"external": "limited"})));
    let codex = json!({"ai": {"all": "allow", "except": {"codex": "deny"}}});
    let more = json!({
        "class": "paper", "caution": "一\n二", "own": true, "external": "limited",
        "toc": [{"heading": "一章", "place": "#page=1"}],
        "files": [{"name": "a.pdf", "sha256": "AB".repeat(32), "bytes": 12}],
    });
    let two = revise(&own, &one, &with(with(tool("二つ目"), more), codex.clone()));
    let whole = one.replace("@1", "");
    let got = show(&own, &format!("{whole}#page=1"));
    assert_eq!(
        (&got["title"], &got["version"], &got["external"]),
        (&json!("二つ目"), &json!(2), &json!("limited"))
    );
    let detail = &got["detail"];
    assert_eq!(
        detail["files"],
        json!([{"name": "a.pdf", "sha256": "ab".repeat(32), "bytes": 12}])
    );
    assert_eq!(
        (
            &detail["class"],
            &detail["own"],
            &detail["caution"],
            &detail["terms"]
        ),
        (
            &json!("paper"),
            &json!(true),
            &json!("一\n二"),
            &Value::Null
        )
    );
    assert_eq!(
        detail["toc"],
        json!([{"heading": "一章", "place": "#page=1"}])
    );
    assert_eq!(ai_file(&own)[1]["ref"], json!(format!("{two}#page=1")));

    // 版ごとの値で絞る。前の版だけが読めても、次の版の中身は出ない
    let other = agent(&place, "ai:codex");
    let got = other.ok("show", &[&one, &two, &whole, &format!("{whole}@3")], None);
    let state = |at: usize| got["data"]["items"][at]["status"].clone();
    assert_eq!(
        [0, 1, 2, 3].map(state),
        ["ok", "withheld", "withheld", "not_found"].map(Value::from)
    );
    assert!(!got.to_string().contains("二つ目"));
    // 値のファイルがなければ、版まで付けて、挙げるように知らせる
    let got = agent(&place, "ai:claude").ok("resolve", &[&whole], None);
    assert_eq!(got["warnings"][0]["ref"], json!(two));

    // 省いた値は、前の版から引き継ぐ。緩めるのは人だけ
    let writer = agent(&place, "ai:claude");
    let three = revise(&writer, &two, &tool("三つ目"));
    let got = show(&writer, &three);
    assert_eq!(
        (&got["ai"], &got["external"]),
        (&codex["ai"], &json!("limited"))
    );
    let loose = with(tool("四つ目"), json!({"ai": {"all": "allow"}})).to_string();
    let error = writer.refused("source version", &[&three], Some(&loose), "needs_person");
    assert_eq!(error["rule"], "KBP-7");
    let person = place.with(&[]);
    let args = ["--as", ADMIN, "--for", "human"];
    let error = person.refused(
        "source version",
        &[&[&*two], &args[..]].concat(),
        Some(&loose),
        "conflict",
    );
    assert_eq!(
        (&error["refs"], &error["next"]),
        (&json!([three]), &json!(["show"]))
    );
    person.ok(
        "source version",
        &[&[&*three], &args[..]].concat(),
        Some(&loose),
    );
    let none = format!("{}@1", "kbp:source/01QAP30VM0NM418HTA2QJPQM4A");
    writer.refused("source version", &[&none], Some(&loose), "not_found");
    for wrong in [
        &*whole,
        "kbp:entry/01QAP30VM0NM418HTA2QJPQM4A",
        &format!("{three}#page=1"),
    ] {
        writer.refused("source version", &[wrong], Some(&loose), "invalid_input");
    }

    // 会話で読んだものより緩くしない。知らせは、送り直しでも同じ
    write_ai_file(
        &own,
        &[json!({"ai": {"all": "deny", "except": {"claude": "allow"}}})],
    );
    let args = [&three.replace("@3", "@4"), "--op", OP];
    let input = with(
        tool("五つ目"),
        json!({"ai": {"all": "allow", "except": {"codex": "deny"}}}),
    )
    .to_string();
    let first = own.ok("source version", &args, Some(&input));
    assert_eq!(
        first["warnings"][0]["message"],
        "会話で読んだものに合わせ、claude のほかには送れない値にした（codex には、前から送れない）"
    );
    assert_eq!(own.ok("source version", &args, Some(&input)), first);
    own.refused(
        "source version",
        &[&three, "--op", OP],
        Some(&input),
        "op_mismatch",
    );
    own.refused("source add", &["--op", OP], Some(&input), "op_mismatch");
}

/// 資料を元か発端にした投入が、通り、引ける。値も伝わる
#[test]
fn entries_can_be_based_on_a_source() {
    let place = place();
    let own = agent(&place, "ai:claude");
    let closed = json!({"ai": {"all": "allow", "except": {"codex": "deny"}}});
    let one = add(&own, &tool("公開"));
    let two = revise(&own, &one, &with(tool("非公開"), closed.clone()));
    let head = format!("{two}#sec=見出し");
    let writer = own.clone().set("KBP_SOURCE", &head);
    let basis =
        |source: &str| made(&writer.ok("capture", &["--body", "気づき", "--basis", source], None));
    let entries = [basis(&one), basis(&two)];
    let ai = |own: &Caller, what: &str| show(own, what)["ai"].clone();
    assert_eq!(ai(&own, &entries[0])["except"], json!({}));
    assert_eq!(ai(&own, &entries[1]), closed["ai"]);
    for loose in [one.replace("@1", ""), one.replace("@1", "@9")] {
        let out = own.call("capture", &["--body", "a", "--basis", &loose], None);
        assert_eq!(out["ok"], false, "{loose}");
    }
    let linked = |own: &Caller, args: &[&str]| -> Vec<(String, String, String)> {
        let got = own.ok("links", args, None);
        let rows = got["data"]["results"][0]["items"]
            .as_array()
            .unwrap()
            .clone();
        let text = |own: &Value| own.as_str().unwrap().to_owned();
        rows.iter()
            .map(|own| (text(&own["ref"]), text(&own["role"]), text(&own["to"])))
            .collect()
    };
    let whole = one.replace("@1", "");
    let role =
        |at: usize, role: &str, to: &str| (entries[at].clone(), role.to_owned(), to.to_owned());
    assert_eq!(
        linked(&own, &[&whole]),
        [
            role(0, "basis", &one),
            role(0, "source", &head),
            role(1, "basis", &two),
            role(1, "source", &head)
        ]
    );
    assert_eq!(
        linked(&own, &[&one, "--same-version"]),
        [role(0, "basis", &one)]
    );
    // KBP-11。版を省けば、今の版で見て断る。前の版で引けば、送れない版に結んだものは件数になる。値の分からない版を指す
    // 参照からは、見出しを除く
    let codex = agent(&place, "ai:codex");
    codex.refused("links", &[&whole], None, "withheld");
    assert_eq!(linked(&codex, &[&one]), [role(0, "basis", &one)]);
    assert_eq!(codex.ok("links", &[&one], None)["more"]["withheld"], 3);
    let far = format!("{whole}@9#sec=見出し");
    let entry = made(&own.ok("capture", &["--body", "a", "--refs", &far], None));
    assert_eq!(
        show(&own, &entry)["detail"]["refs"],
        json!([format!("{whole}@9")])
    );
}

/// KBP-33。控えから戻して失われた版は、`lost` になり、題も値も返さない。次の版は、その続きから付く
#[test]
fn kbp_33_a_lost_version_is_never_reused() {
    let place = place();
    let own = agent(&place, "ai:claude");
    let mut last = add(&own, &tool("道具"));
    let person = place.with(&[]);
    let made = person.ok("backup create", &["--as", ADMIN], None);
    let empty = made["data"]["backup"]["id"].as_str().unwrap().to_owned();
    let lost = add(&own, &tool("失われる道具"));
    for _ in 2..=3 {
        last = revise(&own, &last, &tool("道具"));
    }
    let made = person.ok("backup create", &["--as", ADMIN], None);
    let backup = made["data"]["backup"]["id"].as_str().unwrap().to_owned();
    revise(&own, &last, &tool("失われる版"));
    let restore = |id: &str| {
        let args = ["--as", ADMIN, "--for", "human", "--backup", id];
        let done = person.ok("backup restore", &args, None);
        assert_eq!(done["data"]["numbers"], "carried");
    };
    restore(&backup);

    let example = example("resolve.lost-version");
    let known = "kbp:knowledge/01QAP63QP0RW8FGP0885WWP7PX";
    let whole = last.replace("@3", "");
    let mut example = replaced(&example, &[(known, &whole)]);
    let item = example.pointer_mut("/stdout/data/items/1").unwrap();
    let ours = json!({"title": "道具", "summary": "用途", "state": "available", "rev": null});
    *item = with(item.clone(), ours);
    let got = same_with_file(&person, &example);
    assert_eq!(
        got["data"]["items"][0]["note"],
        example["stdout"]["data"]["items"][0]["note"]
    );
    assert_eq!(revise(&own, &last, &tool("続き")), format!("{whole}@5"));

    // もっと前に戻しても、間の版は失われたもの、対象ごとないものは、ないものになる
    restore(&empty);
    let versions = [1, 2, 5, 6].map(|at| format!("{whole}@{at}"));
    let refs = [
        &versions[0],
        &versions[1],
        &versions[2],
        &versions[3],
        &lost,
    ];
    let got = own.ok("resolve", &refs.map(|own| &**own), None);
    let state = |at: usize| got["data"]["items"][at]["status"].clone();
    let expected = ["ok", "lost", "lost", "not_found", "not_found"];
    assert_eq!([0, 1, 2, 3, 4].map(state), expected.map(Value::from));
    assert_eq!(revise(&own, &versions[0], &tool("続き")), versions[3]);
}

/// KBP-11。指した版の値が分からなければ、どの書き方の参照からも、文字を除く。資料ごと、投入ごと失われても同じ。送れないと
/// 分かっている間は、伏せる
#[test]
fn kbp_11_words_pointing_at_a_lost_version_are_left_out() {
    let place = place();
    let own = agent(&place, "ai:claude");
    let person = place.with(&[("KBP_FOR", "human")]);
    let back_up = || {
        let made = person.ok("backup create", &["--as", ADMIN], None);
        made["data"]["backup"]["id"].as_str().unwrap().to_owned()
    };
    let empty = back_up();
    let one = add(&own, &tool("道具"));
    let whole = one.replace("@1", "");
    let entry = made(&own.ok("capture", &["--body", "a"], None));
    let first = back_up();
    let closed = json!({"ai": {"all": "allow", "except": {"codex": "deny"}}});
    revise(&own, &one, &with(tool("道具"), closed));
    let small = whole.to_lowercase();
    let to_lost = [
        (format!("{whole}@2#sec=目印"), format!("{whole}@2")),
        (format!("{whole}@2/目印"), format!("{whole}@2")),
        (format!("{small}@2#sec=目印"), format!("{whole}@2")),
        (format!("{whole}%402%23sec=目印"), format!("{whole}@2")),
        // 版を読み取れない
        (format!("{whole}@2x/目印"), whole.clone()),
        (format!("{whole}@02#sec=目印"), whole.clone()),
        (format!("{whole}/目印"), whole.clone()),
        (format!("{whole}#sec=目印"), whole.clone()),
    ];
    let to_first = [
        format!("{one}#sec=見出し"),
        format!("{one}/見出し"),
        format!("{small}@1#sec=見出し"),
    ];
    let to_entry = [format!("{entry}#sec=見出し"), format!("{entry}/見出し")];
    // 発端は、一つずつ別の投入で確かめる
    let check = |lost: &dyn Fn(&str) -> bool, known: bool, readers: &[&str]| {
        let mut refs: Vec<(String, String)> = to_lost.to_vec();
        refs.extend(to_first.iter().map(|own| (own.clone(), one.clone())));
        refs.extend(to_entry.iter().map(|own| (own.clone(), entry.clone())));
        let given: Vec<&String> = refs.iter().map(|own| &own.0).collect();
        let expected = |human: bool| -> Vec<String> {
            let rows = refs.iter();
            rows.map(|(given, plain)| match human || !lost(plain) {
                true => given.clone(),
                false => plain.clone(),
            })
            .collect()
        };
        let input = json!({"body": "引く", "refs": given}).to_string();
        let whole = made(&own.ok("capture", &[], Some(&input)));
        let sources: Vec<String> = given[..3]
            .iter()
            .map(|source| {
                let own = own.clone().set("KBP_SOURCE", source);
                made(&own.ok("capture", &["--body", "引く"], None))
            })
            .collect();
        for reader in readers {
            let reading = agent(&place, reader);
            let got = show(&reading, &whole);
            // 書かれた順の、初めのものほど失われている
            let at = refs.iter().filter(|own| known && lost(&own.1)).count();
            assert_eq!(
                got["detail"]["refs"],
                json!(expected(false)[at..]),
                "{reader}"
            );
            for (at, source) in sources.iter().enumerate() {
                let got = show(&reading, source);
                let expected = (!known).then(|| expected(false)[at].clone());
                assert_eq!(got["detail"]["source"], json!(expected), "{reader}");
            }
        }
        let got = person.ok("show", &["--as", ADMIN, &whole], None);
        let shown = &got["data"]["items"][0]["detail"]["refs"];
        assert_eq!(*shown, json!(expected(true)));
    };
    let ends = |own: &str| own.ends_with("@1") || own == entry;
    check(&|own| !ends(own), true, &["ai:codex"]);
    let restore = |id: &str| {
        let args = ["--as", ADMIN, "--backup", id];
        person.ok("backup restore", &args, None);
    };
    restore(&first);
    check(&|own| !ends(own), false, &["ai:codex", "ai:claude", "ai"]);
    restore(&empty);
    check(&|_| true, false, &["ai:codex", "ai:claude", "ai"]);
}

/// 断る文は、場所だけを知らせ、渡されたものを出さない（KBP-11、KBP-30）
#[test]
fn refusals_never_echo_what_was_given() {
    let place = place();
    let home = place.path("架空の家");
    let own = agent(&place, "ai:claude")
        .set("USERPROFILE", &home)
        .set("HOME", &home);
    let key = format!("目印{}{}", "sk-ant-", "a1B2".repeat(6));
    let path = format!("{home}/目印");
    let toc = |heading: &str, place: &str| json!({"toc": [{"heading": heading, "place": place}]});
    let file =
        |name: &str| json!({"files": [{"name": name, "sha256": "a".repeat(64), "bytes": 1}]});
    for (more, code, told) in [
        (json!({"caution": key}), "blocked", "caution に、"),
        (toc(&key, "a"), "blocked", "toc の1番目の heading"),
        (json!({"place": path}), "invalid_input", "<home>"),
        (toc("a", &path), "invalid_input", "toc の1番目の place"),
        (file(&path), "invalid_input", "files の1番目の name"),
        (json!({"title": "目印\n"}), "invalid_input", "title"),
        (json!({"class": "目印"}), "invalid_input", "class"),
        (json!({"class": "design"}), "invalid_input", "class"),
        (json!({"目印": 1}), "invalid_input", "知らない項目"),
        (
            json!({"toc": [{"heading": "目印"}]}),
            "invalid_input",
            "toc",
        ),
        (
            json!({"files": [{"name": "目印", "sha256": "xyz", "bytes": 1}]}),
            "invalid_input",
            "files",
        ),
        (
            json!({"files": [{"name": "目印", "sha256": "a".repeat(64), "bytes": -1}]}),
            "invalid_input",
            "files",
        ),
    ] {
        let input = with(tool("道具"), more).to_string();
        let error = own.refused("source add", &[], Some(&input), code);
        let message = error["message"].as_str().unwrap();
        assert!(
            message.contains(told.trim_end_matches(" に、")),
            "{message}"
        );
        assert!(
            !error.to_string().contains("目印") && !error.to_string().contains("架空の家"),
            "{error}"
        );
        if code == "blocked" {
            assert_eq!(error["next"], json!(["source add --secret-checked"]));
            own.ok("source add", &["--secret-checked"], Some(&input));
        }
    }
    for name in ["class", "title", "summary", "place"] {
        let mut input = tool("道具");
        input.as_object_mut().unwrap().remove(name);
        let error = own.refused("source add", &[], Some(&input.to_string()), "invalid_input");
        assert_eq!(error["missing"][0]["field"], name);
    }
}

/// 一覧は今の版だけを新しい順に返す。続きがあり、会話を厳しくするものは題を出さずに分ける（KBP-36）
#[test]
fn the_list_is_paged_and_never_tightens_the_conversation() {
    let place = place();
    let own = agent(&place, "ai:claude").set(AI_FILE.0, AI_FILE.1);
    write_ai_file(&own, &[json!({"ai": {"all": "allow"}})]);
    let mut all = Vec::new();
    for at in 0..12 {
        let deny = |name: &str| json!({"ai": {"all": "allow", "except": {name: "deny"}}});
        let more = match at {
            3 => deny("codex"),
            4 => deny("claude"),
            5 => json!({"class": "skill", "terms": "MIT"}),
            _ => json!({}),
        };
        all.insert(0, add(&own, &with(tool(&format!("道具{at:02}")), more)));
    }
    // 送れない資料の件数は、続きを読んでも変わらず、種類で絞れば示さない。種類も、登録した順も分からない
    let plain = agent(&place, "ai:claude");
    let hidden = |args: &[&str]| plain.ok("source list", args, None)["more"]["withheld"].clone();
    let after = |at: usize| all[at].replace("kbp:source/", "").replace("@1", "");
    for class in ["tool", "skill", "paper"] {
        assert_eq!(hidden(&["--class", class]), Value::Null, "{class}");
    }
    for args in [
        vec![],
        vec!["--after", &after(0)],
        vec!["--after", &after(11)],
    ] {
        assert_eq!(hidden(&args), 1, "{args:?}");
    }
    let refused = [&*after(7), "01QAP8QZ00YYPN7BZNJT28ZW04"]
        .map(|own| plain.refused("source list", &["--after", own], None, "not_found"));
    assert_eq!(refused[0], refused[1]);
    let last = revise(&own, &all[0], &tool("改めた道具"));
    all[0] = last;
    let list = |own: &Caller, args: &[&str]| own.ok("source list", args, None);
    let refs = |got: &Value, part: &str| -> Vec<String> {
        let rows = got["data"][part].as_array().unwrap().iter();
        rows.map(|own| own["ref"].as_str().unwrap().into())
            .collect()
    };
    let readable: Vec<String> = [&all[..7], &all[8..]].concat();
    let first = list(&own, &[]);
    assert_eq!(
        first["data"]["items"][0],
        json!({
        "ref": all[0], "class": "tool", "title": "改めた道具", "summary": "用途", "terms": null,
        "ai": {"all": "allow", "except": {}}})
    );
    assert_eq!(
        (refs(&first, "items").len(), refs(&first, "restricted")),
        (9, vec![all[8].clone()])
    );
    assert_eq!(first["data"]["restricted"][0].as_object().unwrap().len(), 2);
    assert_eq!(
        (&first["more"]["limited"], &first["more"]["withheld"]),
        (&json!(1), &json!(1))
    );
    let rest = list(&own, &["--after", first["more"]["next"].as_str().unwrap()]);
    assert_eq!(
        (refs(&rest, "items"), &rest["more"]["next"]),
        (vec![all[11].clone()], &Value::Null)
    );
    let told: BTreeSet<String> = ai_file(&own)[1..]
        .iter()
        .map(|own| own["ref"].as_str().unwrap().into())
        .collect();
    assert!(told.len() == 10 && !told.contains(&all[8]));
    let whole = list(&own, &["--limit", "50", "--show-restricted"]);
    assert_eq!(
        (refs(&whole, "items"), refs(&whole, "restricted")),
        (readable, vec![])
    );
    assert_eq!(
        refs(&list(&own, &["--class", "skill"]), "items"),
        [all[6].clone()]
    );
    for wrong in [
        ["--limit", "0"],
        ["--limit", "51"],
        ["--class", "design"],
        ["--after", "x"],
    ] {
        own.refused("source list", &wrong, None, "invalid_input");
    }
    // 読めないファイルでは、制限のあるものをすべて分ける
    write_ai_file(&own, &[json!("壊れた行")]);
    let got = list(&own, &["--limit", "50", "--show-restricted"]);
    assert_eq!(
        (refs(&got, "items").len(), refs(&got, "restricted")),
        (10, vec![all[8].clone()])
    );
    // 利用条件がないものは、人向けの表示では「未確認」とする
    let text = own
        .run(&["source", "list", "--class", "tool", "--limit", "1"], None)
        .stdout;
    assert!(
        text.contains("terms: 未確認") && text.contains("--after"),
        "{text}"
    );
}
