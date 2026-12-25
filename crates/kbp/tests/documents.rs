//! Gitの文書を、知識の元と根拠に使う。架空のリポジトリを一時フォルダに作り、コマンドを起動して確かめる。

mod common;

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
    for one in made {
        all.push(own.call("links", &[one], None).to_string());
        if one.starts_with("kbp:proposal") {
            all.push(own.call("proposal show", &[one], None).to_string());
        }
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
