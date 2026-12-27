//! Gitの文書を、知識の元と根拠に使う。架空のリポジトリを一時フォルダに作り、コマンドを起動して確かめる。

mod common;

use std::fs;

use common::example::{example, replaced, same, same_with_file};
use common::repos::{commit, configure, file, git};
use common::world::{self, ADMIN, AGENT, OTHER, add, plan};
use common::{Caller, Place, copy_folder};
use serde_json::{Value, json};

/// codex に送れない文書と、送れる文書
const CLOSED: &str = "docs/secret/a.md";
const OPEN: &str = "docs/b.md";
const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    configure(&place, "");
    let files = [
        file(
            CLOSED,
            "# 閉じた題\n\n閉じた目印の文。\n\n## 節\n\n節の文。\n",
        ),
        file(OPEN, "# 開いた題\n\n開いた目印の文。\n"),
        file("src/a.rs", "fn a() {}\n"),
    ];
    commit(&place, "甲", "main", "", &files);
    place
}

/// 枝 `main` の今のコミット
fn head(place: &Place) -> String {
    git(place, &["-C", "甲", "rev-parse", "main"])
}

fn agent<'a>(place: &'a Place, who: &str, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", who), ("KBP_FOR", reader)])
}

fn person(place: &Place, op: &str, args: &[&str], input: &Value) -> Value {
    let input = (!input.is_null()).then(|| input.to_string());
    place
        .with(&[])
        .ok(op, &[args, &PERSON].concat(), input.as_deref())
}

fn codex() -> Value {
    json!({"all": "allow", "except": {"codex": "deny"}})
}

/// 閉じたフォルダだけを、codex に送れない型
fn rules() -> Value {
    json!([{"pattern": "docs/secret/**", "class": "document", "ai": codex()},
           {"pattern": "**", "class": "document"}])
}

/// リポジトリを `a` として登録する
fn register(place: &Place, rules: Value) {
    let own = json!({"name": "甲", "place": place.path("甲"), "repo_id": "a",
                     "ai": {"all": "allow"}, "rules": rules});
    person(place, "collection add", &[], &own);
}

fn open_rules() -> Value {
    json!([{"pattern": "**", "class": "document"}])
}

fn edit(place: &Place, more: Value) -> Value {
    person(place, "collection edit", &["甲"], &more)
}

fn made(own: &Value) -> String {
    own["data"]["items"][0]["ref"].as_str().unwrap().into()
}

fn capture(own: &Caller, body: &str, basis: &[&str]) -> Value {
    let input = json!({"body": body, "basis": basis}).to_string();
    own.ok("capture", &[], Some(&input))
}

/// KBP-11。どのパスも送れない取り込み元を指す参照を渡した相手には、`withheld` で断り、中身を出さない
#[test]
fn kbp_11_a_reference_into_a_closed_collection_is_withheld() {
    let place = place();
    register(&place, open_rules());
    edit(&place, json!({"ai": codex()}));
    let own = agent(&place, OTHER, "ai:codex");
    let to = format!("git:a@{}:{CLOSED}", head(&place));
    let item = own.ok("resolve", &[&to], None);
    assert_eq!(item["data"]["items"][0]["status"], "withheld", "{item}");
    let got = [
        item,
        own.refused("open", &[&to], None, "withheld"),
        own.refused("links", &[&to], None, "withheld"),
    ];
    assert!(got.iter().all(|own| !own.to_string().contains("閉じた")));
}

/// 約束の例。`3333…` のコミットは作れないので、実際の番号に替える
#[test]
fn commits_match_the_examples() {
    const REPO: &str = "9f1c2d3e4b5a69788796a5b4c3d2e1f00f1e2d3c";
    const COMMIT: &str = "3333cccc4444dddd5555eeee6666ffff7777aaaa";
    let place = place();
    let own = json!({"name": "写真整理アプリ", "place": place.path("甲"), "repo_id": REPO,
                     "ai": {"all": "allow"}, "rules": rules()});
    person(&place, "collection add", &[], &own);
    let head = head(&place);
    let run = |name: &str, more: &[(&str, &str)]| {
        let ids = [&[(COMMIT, &*head)], more].concat();
        replaced(&example(name), &ids)
    };
    let to = format!("git:{REPO}@{head}");
    let title = "撮影日の読み方を変えたら、並べ替えも確かめる";
    let more = json!({
        "title": title, "about": "読む順を変えると、並び順も変わる", "basis": [to],
        "reason": "読む順を変えたコミットの後に、並び順が変わったため",
        "evidence": [{"ref": to, "role": "事例", "depth": "未照合"}],
    });
    let author = agent(&place, AGENT, "ai:claude");
    let made = add(&author, &[], &plan("new", "例", more));
    let id = made.split(['/', '@']).nth(1).unwrap();
    person(&place, "sync", &[], &Value::Null);
    let whole = run(
        "proposal-show.commit-evidence",
        &[("01QAP8M9T00ZJDWYXAWA6G201J", id)],
    );
    // 例にない検査の結果と、本文の見出し
    same_with_file(&place.with(&[]), &whole);
    same(
        &place.with(&[]),
        &run("links.commit", &[("01QAP8M9T00ZJDWYXAWA6G201J", id)]),
    );
    // 例にある投入は、根拠に挙げる前の状態
    same_with_file(&place.with(&[]), &run("capture.commit", &[]));
}

/// 登録を変える前に、閉じる文書と開いた文書のそれぞれから、直接にも間接にも作ったもの
struct Made {
    /// 閉じる文書から作った、投入、知識、変更案
    closed: Vec<String>,
    open: Vec<String>,
}

fn derived(place: &Place) -> Made {
    let author = agent(place, AGENT, "ai:claude");
    let head = head(place);
    let run = |path: &str, mark: &str| {
        let to = format!("git:a@{head}:{path}");
        let entry = made(&capture(&author, &format!("{mark}の投入"), &[&to]));
        let evidence = |note: &str| {
            json!([{"ref": to, "role": "裏付け", "depth": "原文と照合",
                                            "excerpt": format!("{mark}目印の文。"), "note": note}])
        };
        let more = json!({"impact": "大", "basis": [to], "evidence": evidence("補足"),
                          "words": [{"topic": format!("{mark}の対象"), "add": [format!("{mark}別名")]}],
                          "show": [format!("{mark}の対象の作業")]});
        let first = add(&author, &[], &plan("new", mark, more));
        let accepted = person(
            place,
            "proposal accept",
            &[&first, "--expect", "1"],
            &Value::Null,
        );
        let known = accepted["data"]["items"][1]["ref"]
            .as_str()
            .unwrap()
            .to_owned();
        let more = json!({"impact": "大", "target": known, "basis": [known], "summary": format!("{mark}の次")});
        let next = add(&author, &[], &plan("revise", mark, more));
        let far = made(&capture(&author, &format!("{mark}の先"), &[&known]));
        vec![entry, known, first, next, far]
    };
    Made {
        closed: run(CLOSED, "閉じた"),
        open: run(OPEN, "開いた"),
    }
}

/// codex に見える所のすべて
fn seen_by_codex(place: &Place, made: &[String]) -> Vec<String> {
    let own = agent(place, OTHER, "ai:codex");
    let refs: Vec<&str> = made.iter().map(|own| &**own).collect();
    let mut all = Vec::new();
    let text = "閉じた別名と開いた別名、閉じたの対象、開いたの対象の作業";
    for (op, args) in [
        ("show", refs),
        ("match", vec!["--text", text]),
        ("entry list", vec![]),
        ("proposal list", vec![]),
        ("proposal list", vec!["--state", "accepted"]),
        ("example test", vec![]),
    ] {
        all.push(own.ok(op, &args, None).to_string());
    }
    // 一つでも送れなければ、全体を断る
    for one in made.chunks(5) {
        let known = own.call("open", &[&one[1], "--level", "4", "--all"], None);
        all.push(known.to_string());
        let one: Vec<&str> = one.iter().map(|own| &**own).collect();
        all.push(own.call("links", &one, None).to_string());
    }
    all
}

/// KBP-7、KBP-10。型の値、型の並び、全体の値のどれを厳しくしても、その操作の終わりには、元にしたどれも、送れなくなった相手に
/// 出ない。影響が「大」の知識は、戻すかを尋ねる。関係のないパスを元にしたものは変わらず、緩めても、元にしたものは戻らない
#[test]
fn kbp_10_a_stricter_registration_reaches_everything_at_once() {
    let base = place();
    register(
        &base,
        json!([{"pattern": "docs/secret/**", "class": "document"},
                           {"pattern": "**", "class": "document", "ai": {"all": "allow"}}]),
    );
    let made = derived(&base);
    let all: Vec<String> = made.closed.iter().chain(&made.open).cloned().collect();
    let refs: Vec<&str> = all.iter().map(|own| &**own).collect();
    let before = agent(&base, OTHER, "ai:codex").ok("show", &refs, None);
    let before = before.to_string();
    assert!(before.contains("閉じた目印") && before.contains("開いた目印"));
    let ways = [
        json!({"rules": [{"pattern": "docs/secret/**", "class": "document", "ai": codex()},
                         {"pattern": "**", "class": "document", "ai": {"all": "allow"}}]}),
        json!({"rules": [{"pattern": "docs/b.md", "class": "document"},
                         {"pattern": "**", "class": "document", "ai": codex()}]}),
        json!({"ai": codex()}),
    ];
    std::thread::scope(|scope| {
        for way in ways {
            let (base, made, all) = (&base, &made, &all);
            scope.spawn(move || {
                let place = Place::new();
                copy_folder(&base.dir, &place.dir);
                let done = edit(&place, way);
                let codes: Vec<_> = done["warnings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|own| &own["code"])
                    .collect();
                assert_eq!(codes, ["restore_proposed"]);
                let items = done["data"]["items"].as_array().unwrap();
                let refs: Vec<_> = items
                    .iter()
                    .map(|own| own["ref"].as_str().unwrap())
                    .collect();
                assert_eq!(
                    (refs[0], refs[1], refs.len()),
                    ("collection:甲", &*made.closed[1], 3),
                    "{done}"
                );
                let inbox = person(&place, "inbox", &[], &Value::Null).to_string();
                assert!(inbox.contains("hidden_high_impact") && inbox.contains(refs[2]));

                let after = seen_by_codex(&place, all).concat();
                assert!(
                    !after.contains("閉じた") && after.contains("開いた目印"),
                    "{after}"
                );
                let shown = agent(&place, OTHER, "ai:codex");
                let shown = shown.ok(
                    "resolve",
                    &all.iter().map(|own| &**own).collect::<Vec<_>>(),
                    None,
                );
                let shown = shown["data"]["items"].as_array().unwrap().iter();
                let shown: Vec<_> = shown.map(|own| own["status"] == "ok").collect();
                assert_eq!(shown, [vec![false; 5], vec![true; 5]].concat());
                // 緩めると、文書だけが戻る
                let own = agent(&place, OTHER, "ai:codex");
                let to = format!("git:a@{}:{CLOSED}", head(&place));
                own.refused("links", &[&to], None, "withheld");
                edit(
                    &place,
                    json!({"ai": {"all": "allow"}, "rules": open_rules()}),
                );
                own.ok("links", &[&to], None);
                own.refused("links", &[&made.closed[1]], None, "withheld");
            });
        }
    });
}

/// 登録していないか、外したリポジトリの文書は使えない。入れ直せば使え、間に厳しくした分も伝わる
#[test]
fn only_registered_documents_can_be_used() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let to = format!("git:a@{}:{CLOSED}", head(&place));
    let input = json!({"body": "気づき", "basis": [to]}).to_string();
    let refused = || {
        let error = own.refused("capture", &[], Some(&input), "not_found");
        let told = error["message"].as_str().unwrap().to_owned();
        assert!(
            told.contains("basis の1番目") && !told.contains("secret"),
            "{told}"
        );
        let evidence = json!([{"ref": to, "role": "事例", "depth": "未照合"}]);
        let input = plan("new", "甲", json!({"evidence": evidence})).to_string();
        own.refused("proposal add", &[], Some(&input), "not_found");
    };
    refused();
    register(&place, open_rules());
    let entry = made(&own.ok("capture", &[], Some(&input)));
    person(&place, "collection remove", &["甲"], &Value::Null);
    refused();
    register(&place, rules());
    own.ok("capture", &[], Some(&input));
    let codex = agent(&place, OTHER, "ai:codex");
    let item = codex.ok("resolve", &[&entry], None);
    assert_eq!(item["data"]["items"][0]["status"], "withheld");
}

/// KBP-11。まだ使っていない文書でも、送れない文書の参照は、読めるものの中に出ない。書き方を変えても、外した後でも同じ
#[test]
fn kbp_11_references_to_unsendable_documents_are_hidden() {
    let place = place();
    register(&place, rules());
    let head = head(&place);
    let secret = [
        format!("git:a@{head}:{CLOSED}"),
        format!("git:a@{head}:docs/%73ecret/a.md#sec=閉じた題"),
        format!("git:a@{head}:docs/../docs/secret/a.md"),
        format!("git:%61@{head}:secret"),
        format!("git:a@XYZ:{CLOSED}"),
        format!("git:a@{head}"),
    ];
    let open = [
        format!("git:a@{head}:{OPEN}"),
        format!("git:b@{head}:docs/c.md"),
    ];
    let refs: Vec<&String> = secret.iter().chain(&open).collect();
    let input = json!({"body": "開いた投入", "refs": refs}).to_string();
    let author = agent(&place, AGENT, "ai:claude").set("KBP_SOURCE", &secret[0]);
    let entry = made(&author.ok("capture", &[], Some(&input)));
    // 変更案の全体を読めても、根拠と本文の元は読めないようにする
    let more = json!({"basis": [secret[0], entry], "evidence": [
        {"ref": secret[0], "role": "事例", "depth": "未照合"}, {"ref": open[0], "role": "事例", "depth": "未照合"}]});
    let plan = add(&author, &[], &plan("new", "開いた", more));
    world::loosen(&place, &plan);
    let codex = agent(&place, OTHER, "ai:codex");
    let look = || {
        let shown = codex.ok("show", &[&entry, &plan], None);
        let item = &shown["data"]["items"][0];
        assert_eq!(item["detail"]["refs"], json!(open));
        assert_eq!(item["hidden"], json!(["refs", "source"]));
        let whole = codex.ok("proposal show", &[&plan], None);
        assert_eq!(
            (
                &whole["data"]["evidence"][0]["ref"],
                &whole["more"]["withheld"]
            ),
            (&json!(open[0]), &json!(1))
        );
        let links = codex.ok("links", &[&open[0], &entry], None);
        let text = [shown, whole, links].map(|own| own.to_string()).concat();
        assert!(!text.contains("secret/") && !text.contains("XYZ"), "{text}");
        for own in &secret {
            let error = codex.refused("links", &[own], None, "withheld");
            assert!(!error["message"].as_str().unwrap().contains("secret/"));
        }
        let input = json!({"body": "a", "basis": [secret[0]]}).to_string();
        codex.call("capture", &[], Some(&input))
    };
    // 知らせにも、パスは出ない
    let done = look();
    assert_eq!(done["warnings"][0]["ref"], format!("git:a@{head}"));
    person(&place, "collection remove", &["甲"], &Value::Null);
    assert_eq!(look()["error"]["code"], "not_found");
    // 人と、送れる相手には、そのまま返す
    let whole = author.ok("show", &[&entry], None);
    assert_eq!(whole["data"]["items"][0]["detail"]["refs"], json!(refs));
}

/// `git` の場所の設定を、ないものに替える
fn lose_git(place: &Place) {
    let config = place.root_of("APPDATA").join("kbp.toml");
    let none = json!(place.path("ない/git.exe"));
    fs::write(config, format!("git = {none}\n")).unwrap();
}

fn proof(to: &str, excerpt: Option<&str>) -> Value {
    let mut own = json!({"ref": to, "role": "事例", "depth": "原文と照合"});
    if let Some(text) = excerpt {
        own["excerpt"] = text.into();
    }
    own
}

/// 検査の結果のうち、外れたものの記号と、確かめられなかったものの場所
fn checked(own: &Caller, input: &Value) -> (Vec<String>, Value) {
    let done = own.ok("proposal check", &[], Some(&input.to_string()));
    let bad = done["data"]["checks"].as_array().unwrap().iter();
    let bad = bad
        .filter(|own| own["ok"] == false)
        .map(|own| own["code"].as_str().unwrap().into());
    (bad.collect(), done["data"]["not_checked_at"].clone())
}

/// 行と見出しで示した箇所を写し、渡された抜粋と引用を、その箇所だけと照らす。投入の本文でも同じ
#[test]
fn excerpts_and_quotes_are_compared_with_the_place_they_name() {
    let place = place();
    let body = "\u{feff}# 題\r\n\r\n一つの文。\r\n\r\n## 節\r\n\r\n節の文。\r\n\r\n### 下\r\n\r\n下の文。\r\n\r\n\
                ## 同じ\r\n\r\n甲\r\n\r\n## 同じ\r\n\r\n乙\r\n";
    commit(
        &place,
        "甲",
        "main",
        "refs/heads/main",
        &[file("docs/c.md", body)],
    );
    register(&place, open_rules());
    let own = agent(&place, AGENT, "ai:claude");
    let entry = made(&capture(&own, body, &[]));
    let git = format!("git:a@{}:docs/c.md", head(&place));
    for of in [&git, &entry] {
        let at = |spot: &str| format!("{of}#{spot}");
        let quote = format!("[Quote] 「節の文。」（{}）", at("sec=節"));
        let good = json!({"basis": [of], "body": quote, "evidence": [
            proof(&at("sec=節"), None), proof(&at("line=3"), None), proof(&at("sec=%E5%90%8C%E3%81%98"), None),
            proof(of, Some("下の文。")), proof(&at("sec=%E4%B8%8B"), Some("下の文。"))]});
        let good = plan("new", "例", good);
        assert_eq!(checked(&own, &good), (vec![], json!({})), "{of}");
        let shown = own.ok("proposal show", &[&add(&own, &[], &good)], None);
        let texts = shown["data"]["evidence"].as_array().unwrap().iter();
        let texts: Vec<_> = texts
            .map(|own| own["excerpt"].as_str().unwrap_or("-").replace('\r', ""))
            .collect();
        let expected = [
            "節の文。\n\n### 下\n\n下の文。",
            "一つの文。",
            "-",
            "下の文。",
            "下の文。",
        ];
        assert_eq!(texts, expected);
        let bad = [
            ("sec=節", "一つの文。", "事例"),
            ("sec=節", "節の 文。", "由来"),
            ("sec=同じ", "甲", "事例"),
            ("sec=ない", "一つの文。", "事例"),
            ("line=1-2", "一つの文。", "事例"),
        ];
        let evidence = bad.map(|(spot, text, role)| {
            let mut own = proof(&at(spot), Some(text));
            own["role"] = role.into();
            own
        });
        let body = bad.map(|(spot, text, _)| format!("[Quote] 「{text}」（{}）", at(spot)));
        let more = json!({"basis": [of], "body": body.join("\n"), "evidence": evidence});
        let found = checked(&own, &plan("new", "例", more));
        assert_eq!(found.0, ["quote"; 10], "{of}");
    }
    let code = format!("git:a@{}:src/a.rs#sec=a", head(&place));
    let bad = plan("new", "例", json!({"evidence": [proof(&code, None)]}));
    assert_eq!(checked(&own, &bad).0, ["refs"]);
}

/// 番号が `7b2d87d` で始まる、二つのコミットを作る
fn twins(place: &Place) {
    for number in ["27800", "41401"] {
        let who = "架空 <a@example.invalid> 1900000000 +0900";
        let tree = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
        let body = format!("tree {tree}\nauthor {who}\ncommitter {who}\n\n{number}\n");
        fs::write(place.dir.join("twin"), body).unwrap();
        let args = ["-C", "甲", "hash-object", "-w", "-t", "commit", "../twin"];
        assert!(git(place, &args).starts_with("7b2d87d"));
    }
}

/// コミットにないものは断る。短い番号は、全体に直して残す。中身を比べられないだけのファイルは、使える
#[test]
fn only_files_in_the_commit_can_be_used() {
    let place = place();
    let (first, large) = (head(&place), "大きい\n".repeat(300_000));
    let files = [
        ("120000", "docs/link.md", Some(&b"b.md"[..])),
        ("160000", "docs/module", Some(first.as_bytes())),
        ("100644", "docs/bytes.md", Some(&b"# \xff\n"[..])),
        file("docs/large.md", &large),
        file("docs/:(top)*.md", "# 記号\n\n記号の文。\n"),
    ];
    commit(&place, "甲", "main", "refs/heads/main", &files);
    twins(&place);
    git(&place, &["-C", "甲", "tag", "-a", "-m", "印", "印"]);
    let tag = git(&place, &["-C", "甲", "rev-parse", "印"]);
    register(&place, open_rules());
    let (own, head) = (agent(&place, AGENT, "ai:claude"), head(&place));
    let at = |path: &str| format!("git:a@{head}:{path}");
    let absent = [
        at("docs/none.md"),
        at("docs"),
        at("docs/link.md"),
        at("docs/module"),
        at("docs/B.md"),
        at("docs/./b.md"),
        format!("git:a@{first}:docs/large.md"),
        format!("git:a@{}", "1".repeat(9)),
        format!("git:a@{tag}"),
        "git:a@7b2d87d".into(),
    ];
    let all = absent
        .each_ref()
        .map(|to| json!({"ref": to, "role": "事例", "depth": "未照合"}));
    let input = plan("new", "例", json!({"evidence": all})).to_string();
    let done = own.ok("proposal check", &[], Some(&input));
    let checks = done["data"]["checks"].as_array().unwrap().iter();
    let refs = checks
        .filter(|own| own["code"] == "refs")
        .map(|own| own["message"].as_str().unwrap());
    let refs: Vec<&str> = refs.collect();
    for (at, message) in refs.iter().enumerate() {
        let what = if at == 9 {
            "二つ以上のコミット"
        } else {
            "ファイルがない"
        };
        let place = format!("evidence の{}番目の ref", at + 1);
        assert!(
            message.contains(what) && message.contains(&place),
            "{message}"
        );
    }
    assert_eq!(refs.len(), absent.len());
    for (at, code) in [(0, "not_found"), (9, "invalid_input")] {
        let input = json!({"body": "a", "basis": [absent[at]]}).to_string();
        let error = own.refused("capture", &[], Some(&input), code);
        assert!(!error.to_string().contains("kbp-cli-"), "{error}");
    }
    // 中身を比べられないものは、場所を示して、使える
    let odd = at("docs/%3A(top)%2A.md");
    let more = json!({"basis": [at("docs/bytes.md"), at("docs/large.md")], "evidence": [
        proof(&at("docs/bytes.md"), Some("何か")), proof(&at("docs/large.md"), Some("大きい")),
        proof(&odd, Some("記号の文。")), proof(&format!("git:a@{}:{OPEN}", &first[..9]), None)]});
    let input = plan("new", "例", more);
    let places = json!({"quote": ["evidence の1番目の excerpt", "evidence の2番目の excerpt"]});
    assert_eq!(checked(&own, &input), (vec![], places));
    let made = add(&own, &[], &input);
    let shown = own.ok("proposal show", &[&made], None);
    assert_eq!(
        shown["data"]["evidence"][3]["ref"],
        format!("git:a@{first}:{OPEN}")
    );
    person(
        &place,
        "proposal accept",
        &[&made, "--expect", "1"],
        &Value::Null,
    );
}

/// KBP-11。送れない文書は、あるかも読まない。ない文書でも、`git` を起こせなくても、返事は同じ
#[test]
fn kbp_11_whether_an_unsendable_document_exists_is_not_told() {
    let place = place();
    register(&place, rules());
    let head = head(&place);
    let codex = agent(&place, OTHER, "ai:codex");
    let ask = |path: &str| {
        let to = format!("git:a@{head}:{path}");
        let same = |own: Value| {
            let own = own.to_string().replace(path, "P");
            // 投入のIDと操作IDは、呼ぶたびに新しい
            regex::Regex::new("[0-9A-HJKMNP-TV-Z]{26}")
                .unwrap()
                .replace_all(&own, "U")
                .into_owned()
        };
        let capture = same(capture(&codex, "a", &[&to]));
        assert!(capture.contains("collection_unreadable"), "{capture}");
        let short =
            json!({"body": "a", "basis": [format!("git:a@{}:{path}", &head[..9])]}).to_string();
        let short = codex.refused("capture", &[], Some(&short), "unavailable");
        let input = plan("new", "例", json!({"basis": [to]}));
        let done = codex.ok("proposal check", &[], Some(&input.to_string()));
        assert_eq!(
            done["data"]["not_checked_at"],
            json!({"refs": ["basis の1番目"]})
        );
        let input = plan("new", "例", json!({"evidence": [proof(&to, None)]})).to_string();
        let evidence = codex.refused("proposal add", &[], Some(&input), "withheld");
        let quote = format!("[Quote] 「閉じた」（{to}）");
        let input = plan("new", "例", json!({"basis": [to], "body": quote})).to_string();
        let quote = codex.refused("proposal add", &[], Some(&input), "withheld");
        [
            capture,
            same(short),
            same(done),
            same(evidence),
            same(quote),
        ]
    };
    let known = ask(CLOSED);
    assert_eq!(ask("docs/secret/none.md"), known);
    lose_git(&place);
    assert_eq!(ask(CLOSED), known);
    configure(&place, "");
    // 対象の知識が挙げている文書かも、答えの違いから分からない
    let author = agent(&place, AGENT, "ai:claude");
    let cited = format!("git:a@{head}:{CLOSED}");
    let first = add(&author, &[], &plan("new", "例", json!({"basis": [cited]})));
    let accept = [&*first, "--expect", "1"];
    let done = person(&place, "proposal accept", &accept, &Value::Null);
    let of = done["data"]["items"][1]["ref"].as_str().unwrap().to_owned();
    world::loosen(&place, &of);
    let revise = |path: &str| {
        let to = format!("git:a@{head}:{path}");
        let input = plan(
            "revise",
            "例",
            json!({"target": of, "basis": [to], "summary": "次"}),
        );
        checked(&codex, &input)
    };
    assert_eq!(revise(CLOSED), revise("docs/secret/none.md"));
}

/// 読めない間は、確かめずに保存でき、採用は待つ。直れば採用でき、その後で読めなくなるか外しても、知識は改訂できる
fn waits(spoil: fn(&Place), mend: fn(&Place)) {
    let place = place();
    let own = json!({"name": "甲", "place": place.path("甲"), "ai": {"all": "allow"}, "rules": open_rules()});
    let done = person(&place, "collection add", &[], &own);
    let repo = done["data"]["items"][0]["repo_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (own, head) = (agent(&place, AGENT, "ai:claude"), head(&place));
    let to = format!("git:{repo}@{head}:{OPEN}");
    spoil(&place);
    let done = capture(&own, "a", &[&to]);
    assert_eq!(done["warnings"][0]["code"], "collection_unreadable");
    let short = json!({"body": "a", "basis": [format!("git:{repo}@{}", &head[..9])]}).to_string();
    let short = own.refused("capture", &[], Some(&short), "unavailable");
    let quote = format!("[Quote] 「開いた目印の文。」（{to}）");
    let more = json!({"basis": [to], "body": quote, "evidence": [proof(&to, Some("開いた目印"))]});
    let input = plan("new", "例", more);
    place.with(&[]).refused(
        "proposal add",
        &["--accept", "--as", ADMIN, "--for", "human"],
        Some(&input.to_string()),
        "unavailable",
    );
    let made = add(&own, &[], &input);
    let shown = own.ok("proposal show", &[&made], None);
    let places = json!({"refs": ["basis の1番目", "evidence の1番目の ref"],
                        "quote": ["body の1行目", "evidence の1番目の excerpt"]});
    assert_eq!(shown["data"]["not_checked_at"], places);
    let accept = [&made, "--expect", "1", "--as", ADMIN, "--for", "human"];
    let error = place
        .with(&[])
        .refused("proposal accept", &accept, None, "unavailable");
    let text = [done, short, shown, error]
        .map(|own| own.to_string())
        .concat();
    assert!(!text.contains("kbp-cli-"), "{text}");
    mend(&place);
    let shown = own.ok("show", &[&made], None);
    assert_eq!(
        shown["data"]["items"][0]["detail"]["not_checked_at"],
        json!({})
    );
    let done = person(&place, "proposal accept", &accept[..3], &Value::Null);
    let known = done["data"]["items"][1]["ref"].as_str().unwrap().to_owned();

    // もう挙げている参照は、断らない。新しく足したものだけを確かめる
    let revise = |mark: &str, basis: &[&str]| {
        plan(
            "revise",
            "例",
            json!({"target": known, "basis": basis, "body": quote, "summary": mark}),
        )
    };
    let late = add(&own, &[], &revise("外す前", &[&to]));
    spoil(&place);
    assert_eq!(checked(&own, &revise("壊れた", &[&to])).0, [""; 0]);
    person(&place, "collection remove", &["甲"], &Value::Null);
    let more = format!("git:{repo}@{head}:src/a.rs");
    let error = revise("足す", &[&to, &more]).to_string();
    let error = own.refused("proposal add", &[], Some(&error), "not_found");
    assert!(
        error["message"].as_str().unwrap().contains("basis の2番目"),
        "{error}"
    );
    add(&own, &[], &revise("外した", &[&to]));
    person(
        &place,
        "proposal accept",
        &[&late, "--expect", "1"],
        &Value::Null,
    );
}

fn renamed(place: &Place, from: &str, to: &str) {
    fs::rename(place.dir.join(from), place.dir.join(to)).unwrap();
}

#[test]
fn a_document_waits_while_the_folder_is_gone() {
    waits(
        |own| renamed(own, "甲", "乙"),
        |own| renamed(own, "乙", "甲"),
    );
}

#[test]
fn a_document_waits_while_the_branch_is_gone() {
    fn branch(own: &Place, from: &str, to: &str) {
        git(own, &["-C", "甲", "branch", "-m", from, to]);
    }
    waits(
        |own| branch(own, "main", "other"),
        |own| branch(own, "other", "main"),
    );
}

#[test]
fn a_document_waits_while_git_is_gone() {
    waits(lose_git, |own| configure(own, ""));
}

/// 同じ場所が、別のリポジトリに替わったとき
#[test]
fn a_document_waits_while_another_repository_is_there() {
    waits(
        |own| {
            renamed(own, "甲", "乙");
            commit(own, "甲", "main", "", &[file("docs/b.md", "別のもの\n")]);
        },
        |own| {
            renamed(own, "甲", "別");
            renamed(own, "乙", "甲");
        },
    );
}

/// 新しいコミットのある文書を挙げた変更案と、`old` のコミットの文書を指す根拠
fn aged() -> (Place, String) {
    let place = place();
    let large = "大きい\n".repeat(300_000);
    let first = [
        file("docs/same.md", "同じ\n"),
        file("docs/gone.md", "消える\n"),
        file("docs/large.md", &large),
    ];
    commit(&place, "甲", "main", "refs/heads/main", &first);
    register(&place, open_rules());
    let old = head(&place);
    let next = [file(OPEN, "変わった\n"), ("100644", "docs/gone.md", None)];
    commit(&place, "甲", "main", "refs/heads/main", &next);
    let own = agent(&place, AGENT, "ai:claude");
    let paths = [
        "docs/same.md",
        OPEN,
        "docs/gone.md",
        "src/a.rs",
        "docs/large.md",
    ];
    let refs = paths.map(|own| format!("git:a@{old}:{own}")).into_iter();
    let refs = refs.chain([format!("git:a@{old}"), format!("git:a@{}", head(&place))]);
    let all = refs.map(|to| json!({"ref": to, "role": "事例", "depth": "未照合"}));
    let made = add(
        &own,
        &[],
        &plan("new", "例", json!({"evidence": all.collect::<Vec<_>>()})),
    );
    (place, made)
}

/// 根拠ごとの、今も同じか
fn now(place: &Place, made: &str) -> Vec<String> {
    let shown = agent(place, AGENT, "ai:claude").ok("proposal show", &[made], None);
    let all = shown["data"]["evidence"].as_array().unwrap().iter();
    all.map(|own| own["now"].as_str().unwrap().into()).collect()
}

const UNKNOWN: [&str; 7] = ["unknown"; 7];
const AGED: [&str; 7] = [
    "same", "changed", "missing", "unknown", "unknown", "changed", "same",
];

/// 根拠が今も同じかは、索引とだけ比べ、`git` は呼ばない
#[test]
fn what_is_newer_is_told_from_the_index() {
    let (place, made) = aged();
    assert_eq!(now(&place, &made), UNKNOWN);
    person(&place, "sync", &[], &Value::Null);
    assert_eq!(now(&place, &made), AGED);
    lose_git(&place);
    assert_eq!(now(&place, &made), AGED);
    fs::write(place.db().with_file_name("index.sqlite3"), "壊れた").unwrap();
    assert_eq!(now(&place, &made), UNKNOWN);
}

/// 比べられるのは、今の登録の型で読んだものだけ。公開範囲だけを変えたなら、比べられる
#[test]
fn an_index_made_with_other_patterns_is_not_compared() {
    let (place, made) = aged();
    person(&place, "sync", &[], &Value::Null);
    let same = json!([{"pattern": "**", "class": "document", "ai": codex()}]);
    edit(&place, json!({"rules": same, "external": "public"}));
    assert_eq!(now(&place, &made), AGED);
    edit(
        &place,
        json!({"rules": [{"pattern": "docs/**", "class": "document"}]}),
    );
    assert_eq!(now(&place, &made), UNKNOWN);
    person(&place, "sync", &[], &Value::Null);
    assert_eq!(now(&place, &made), AGED);
}

/// KBP-10。`git` を読んだ後、鍵を待つ間に登録が変わっても、緩い値は残らない
#[test]
fn kbp_10_a_registration_changed_while_writing_is_not_missed() {
    let place = place();
    register(&place, open_rules());
    let to = format!("git:a@{}:{CLOSED}", head(&place));
    let lock = fs::File::options()
        .write(true)
        .open(place.db().with_file_name("lock"))
        .unwrap();
    for own in [open_rules(), rules()] {
        lock.lock().unwrap();
        let entries = std::thread::scope(|scope| {
            let (place, to) = (&place, &to);
            let writing = [(); 2].map(|()| {
                scope
                    .spawn(move || made(&capture(&agent(place, AGENT, "ai:claude"), "待つ", &[to])))
            });
            let change = json!({"rules": own, "external": "public"});
            let changing = scope.spawn(move || edit(place, change));
            // どちらが先に鍵を取っても、終わりには不可になる
            std::thread::sleep(std::time::Duration::from_millis(1500));
            lock.unlock().unwrap();
            changing.join().unwrap();
            writing.map(|own| own.join().unwrap())
        });
        let codex = agent(&place, OTHER, "ai:codex");
        let shown = codex.ok("resolve", &[&entries[0], &entries[1]], None);
        let closed = shown["data"]["items"].as_array().unwrap().iter();
        let closed = closed.filter(|own| own["status"] == "withheld").count();
        assert_eq!(closed, if own == rules() { 2 } else { 0 });
    }
}

/// 取り込み元の登録を厳しくして、同義語が送れなくなったときも、その語で出なくなる知識に印を付け、返事に並べる
#[test]
fn a_stricter_registration_marks_what_a_synonym_brought() {
    let place = place();
    register(&place, open_rules());
    let to = format!("git:a@{}:{CLOSED}", head(&place));
    let args = ["--accept"];
    let more = json!({"topics": ["撮影日"], "impact": "大"});
    let done = person(&place, "proposal add", &args, &plan("new", "一", more));
    let known = &done["data"]["items"][1]["ref"];
    let words = json!([{"topic": "撮影日", "add": ["撮った日"]}]);
    let words = plan("words", "", json!({"words": words, "basis": [to]}));
    person(&place, "proposal add", &args, &words);
    let done = edit(&place, json!({"rules": rules()}));
    assert_eq!(done["data"]["items"][1]["ref"], *known);
    let shown = person(&place, "show", &[known.as_str().unwrap()], &Value::Null);
    assert_eq!(
        shown["data"]["items"][0]["detail"]["marks"],
        json!(["scope"])
    );
}

/// 長いパスがいくつあっても、`git` を起こせる長さに分けて調べる。ない文書は、ないと分かる
#[test]
fn long_paths_do_not_stop_the_others() {
    let place = place();
    register(&place, open_rules());
    let head = head(&place);
    let to = |path: &str| format!("git:a@{head}:{path}");
    // 引用符は、引数にするときに2字になる
    let long = (0..10).map(|n| to(&format!("docs/{n}{}", "\"".repeat(1880))));
    let all = [&[to(OPEN)], &long.collect::<Vec<_>>()[..]].concat();
    let input = json!({"body": "投入", "basis": all}).to_string();
    let own = agent(&place, AGENT, "ai:claude");
    let error = own.refused("capture", &[], Some(&input), "not_found");
    let message = error["message"].as_str().unwrap();
    assert!(message.contains("basis の2番目"), "{message}");
}

/// KBP-11。`--same-version` でも、送れない根拠は、版を比べずに数える。版を変えて引いても、どの版のものかは分からない
#[test]
fn kbp_11_a_hidden_version_is_not_told_by_links() {
    let place = place();
    let first = head(&place);
    commit(
        &place,
        "甲",
        "main",
        "main",
        &[file("src/a.rs", "fn b() {}\n")],
    );
    let [first, last] = [first, head(&place)].map(|own| format!("git:a@{own}"));
    register(&place, rules());
    let proof = json!([{"ref": format!("{last}:{CLOSED}"), "role": "由来", "depth": "未照合"}]);
    let input = plan("new", "一", json!({"evidence": proof}));
    person(&place, "proposal add", &["--accept"], &input);
    let own = agent(&place, OTHER, "ai:codex");
    let left = |to: &str| {
        let args = [&*format!("{to}:{OPEN}"), "--same-version"];
        own.ok("links", &args, None)["more"]["withheld"].clone()
    };
    assert_eq!([left(&first), left(&last)], [2, 2]);
}
