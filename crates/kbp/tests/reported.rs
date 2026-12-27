//! 旧い参照を、分類が `report` の文書から引く。架空の報告を一時フォルダに作り、コマンドを起動して確かめる。

mod common;

use common::repos::*;
use common::{Caller, Place};
use serde_json::{Value, json};

const RUN: &str = "x-0000aaaa";
const LINE: &str = "x-1111bbbb";
const WORK: &str = "w-2222cccc";
const NONE: &str = "x-9999ffff";

/// 置いたフォルダの実行のIDと、作業と実行の行を持つ報告
fn report(run: &str, work: &str, title: &str) -> (String, String) {
    let path = format!("docs/ai-context/{run}/RESULT.md");
    let body = format!("# {title}\n作業: {work} / 実行: {run}\n\n架空の結果。\n");
    (path, body)
}

/// `name` の `branch` に報告を足す
fn put(place: &Place, name: &str, branch: &str, from: &str, all: &[(String, String)]) {
    let files: Vec<Change> = all.iter().map(|own| file(&own.0, &own.1)).collect();
    commit(place, name, branch, from, &files);
}

/// `name` を取り込み元にする。`hidden` の実行の報告は、`codex` に送れない
fn add(own: &Caller, place: &Place, name: &str, hidden: &str) {
    let denied = json!({"all": "allow", "except": {"codex": "deny"}});
    let rules = json!([
        {"pattern": format!("docs/ai-context/{hidden}/**"), "class": "report", "ai": denied},
        {"pattern": "docs/**", "class": "report"},
    ]);
    let input = with(new(name, &place.path(name)), json!({"rules": rules}));
    run(own, "collection add", &[], input);
}

/// 人が本人として、本人の指定を付けて行う
fn mine(own: &Caller, op: &str, args: &[&str]) -> Value {
    own.ok(op, &[args, &["--as", &me()]].concat(), None)
}

fn sync(own: &Caller) {
    mine(own, "sync", &[]);
}

/// 参照ごとの、状態と、今の参照のコミットを除いた所（引けなければ訳）
fn resolved(done: Value) -> Vec<Value> {
    let items = done["data"]["items"].as_array().unwrap().iter();
    items
        .map(|own| {
            let to = own["replaced_by"].as_str().map(|to| {
                let (_, rest) = to.split_once('@').unwrap();
                rest.split_once(':').unwrap().1
            });
            json!([own["status"], to.map_or(own["note"].clone(), Value::from)])
        })
        .collect()
}

fn found(path: &str) -> Value {
    json!(["ok", path])
}

fn missing() -> Value {
    json!(["not_found", "写しにない"])
}

fn kind(own: &Value) -> &str {
    own[0].as_str().unwrap()
}

#[test]
fn a_report_is_found_by_the_ids_in_its_path_and_lines() {
    let place = place();
    let own = person(&place);
    let (path, _) = report(RUN, WORK, "甲");
    let body = format!("# 甲\n作業: {WORK} / 実行: {LINE}\n\n架空の結果。\n");
    let late = format!(
        "# 乙\n{}作業: w-3333dddd / 実行: {NONE}\n",
        "行\n".repeat(9)
    );
    let late = (String::from("docs/late.md"), late);
    put(&place, "甲", "main", "", &[(path.clone(), body), late]);
    add(&own, &place, "甲", "none");
    sync(&own);
    let asked = [RUN, LINE, WORK, "wp:run/x-0000aaaa", NONE, "w-3333dddd"];
    let all = resolved(mine(&own, "resolve", &asked));
    let report = found(&path);
    let same = [&report, &report, &report, &report];
    assert_eq!(all[..4].iter().collect::<Vec<_>>(), same, "{all:?}");
    assert_eq!(all[4..], [missing(), missing()]);
    let done = mine(&own, "open", &[WORK, "--level", "1"]);
    let data = &done["data"];
    assert_eq!(data["old_ref"], WORK, "{done}");
    let to = data["heading"]["ref"].as_str().unwrap();
    assert!(to.ends_with(&path), "{done}");
    let spot = format!("wp:run/{RUN}#line=1");
    let done = resolved(mine(&own, "resolve", &[&spot]));
    assert_eq!(done, [json!(["not_found", "箇所の書き方が違う"])]);
}

#[test]
fn reports_that_differ_are_listed() {
    let place = place();
    let own = person(&place);
    let one = report(RUN, WORK, "甲");
    let two = report(LINE, WORK, "乙");
    put(&place, "甲", "main", "", &[one.clone(), two.clone()]);
    // 同じ中身の報告は一つにし、違う中身の報告は並べる
    let other = report(LINE, "w-4444eeee", "丙");
    put(&place, "乙", "main", "", &[one.clone(), other]);
    add(&own, &place, "甲", "none");
    add(&own, &place, "乙", "none");
    sync(&own);
    let all = resolved(mine(&own, "resolve", &[RUN, LINE, WORK]));
    assert_eq!(all[0], found(&one.0), "{all:?}");
    for (own, ends) in [(&all[1], &two.0), (&all[2], &one.0)] {
        assert_eq!(kind(own), "unavailable", "{all:?}");
        let note = own[1].as_str().unwrap();
        assert_eq!(note.matches("git:").count(), 2, "{note}");
        assert!(note.contains(ends.as_str()), "{note}");
    }
}

#[test]
fn kbp_11_a_report_that_cannot_be_sent_leaves_no_trace() {
    let place = place();
    let own = person(&place);
    let open = report(RUN, WORK, "甲");
    let hidden = report(LINE, WORK, "乙");
    put(&place, "甲", "main", "", &[open.clone(), hidden.clone()]);
    add(&own, &place, "甲", LINE);
    sync(&own);
    assert_eq!(
        kind(&resolved(mine(&own, "resolve", &[WORK]))[0]),
        "unavailable"
    );
    let codex = place.with(&[("KBP_FOR", "ai:codex")]);
    // 送れない報告は、候補に数えない。裸のIDは、ないときと同じ
    let all = resolved(codex.ok("resolve", &[WORK, LINE, NONE], None));
    assert_eq!(all, [found(&open.0), missing(), missing()]);
    let of = |asked: &str| {
        let out = codex.run(&["open", asked, "--json"], None);
        let done: Value = serde_json::from_str(&out.stdout).unwrap();
        let error = &done["error"];
        json!([
            error["code"],
            error["message"],
            done["warnings"],
            done["refs"]
        ])
    };
    assert_eq!(of(LINE), of(NONE));
    // 終わりのIDだけで当たるものは、`wp:` を付けても、ないときと同じ。送れるものは引ける
    for head in ["wp:", "wp:run/", "wp:q/"] {
        let [hidden, none] = [LINE, NONE].map(|own| format!("{head}{own}"));
        let all = resolved(codex.ok("resolve", &[&hidden, &none], None));
        assert_eq!(all, [missing(), missing()], "{head}");
        assert_eq!(of(&hidden), of(&none));
        let shown = format!("{head}{RUN}");
        assert_eq!(
            resolved(codex.ok("resolve", &[&shown], None)),
            [found(&open.0)]
        );
    }
}

#[test]
fn a_report_of_a_branch_is_found_while_frozen() {
    let place = place();
    let own = person(&place);
    put(&place, "甲", "main", "", &[report(RUN, WORK, "甲")]);
    let side = report(LINE, "w-4444eeee", "乙");
    put(&place, "甲", "side", "main", std::slice::from_ref(&side));
    add(&own, &place, "甲", "none");
    run(&own, "collection freeze", &["甲"], Value::Null);
    sync(&own);
    assert_eq!(resolved(mine(&own, "resolve", &[LINE])), [found(&side.0)]);
    let done = mine(&own, "resolve", &[LINE]);
    let to = done["data"]["items"][0]["replaced_by"].as_str().unwrap();
    let tip = git(&place, &["-C", "甲", "rev-parse", "side"]);
    assert!(to.contains(&tip), "{done}");
    run(&own, "collection freeze", &["甲", "--undo"], Value::Null);
    assert_eq!(resolved(mine(&own, "resolve", &[LINE])), [missing()]);
}
