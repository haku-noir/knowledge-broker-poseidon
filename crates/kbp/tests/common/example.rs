//! 約束の例を、そのまま呼んで比べる。

use std::fs;

use kbp_rules::knowledge::{Draft, Impact, Sort, Support, Work};
use regex::Regex;
use serde_json::Value;

use super::{Caller, contract};

pub fn example(name: &str) -> Value {
    contract(&format!("kbp-io/examples/{name}.json"))
}

/// 例の `show` の返事から、同じ中身を作る
pub fn draft_of(item: &Value) -> Draft {
    let own = &item["detail"];
    let text = |own: &Value| own.as_str().unwrap().to_owned();
    let texts = |own: &Value| own.as_array().unwrap().iter().map(text).collect::<Vec<_>>();
    let works = texts(&own["works"]).into_iter();
    Draft {
        sort: Sort::from_name(own["kind"].as_str().unwrap()),
        title: text(&item["title"]),
        summary: text(&item["summary"]),
        applies_when: text(&own["applies_when"]),
        not_when: text(&own["not_when"]),
        env_note: text(&own["env_note"]),
        exceptions: texts(&own["exceptions"]),
        checked_scope: text(&own["checked_scope"]),
        body: text(&own["body"]),
        works: works.map(|own| Work::from_name(&own).unwrap()).collect(),
        topics: texts(&own["topics"]),
        cues: texts(&own["cues"]),
        support: Support::from_name(own["support"].as_str().unwrap()),
        impact: Impact::from_name(own["impact"].as_str().unwrap()),
    }
}

/// 例の中の文字を、すべての場所で置き換える
pub fn replaced(example: &Value, pairs: &[(&str, &str)]) -> Value {
    let mut text = example.to_string();
    for (from, to) in pairs {
        assert!(text.contains(from), "{from}");
        text = text.replace(from, to);
    }
    serde_json::from_str(&text).unwrap()
}

/// 会話の値のファイル
const AI_FILE: &str = "run/thread-K/ai.jsonl";

/// 会話の値のファイルを、例の `when`（`before` か `after`）の行にする
pub fn write_ai_file(own: &Caller, lines: &[Value]) {
    let path = own.place.dir.join(AI_FILE);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let lines = lines.iter().map(|own| format!("{own}\n"));
    fs::write(path, lines.collect::<String>()).unwrap();
}

pub fn ai_file(own: &Caller) -> Vec<Value> {
    let text = fs::read_to_string(own.place.dir.join(AI_FILE)).unwrap();
    text.lines()
        .map(|own| serde_json::from_str(own).unwrap())
        .collect()
}

/// 会話の値のファイルを、例の呼ぶ前の行にしてから、例のとおりに呼ぶ。呼んだ後の行も比べる
pub fn same_with_file(own: &Caller, example: &Value) -> Value {
    same_with_both(own, example, None)
}

/// 標準入力も渡す
pub fn same_with_both(own: &Caller, example: &Value, given: Option<&str>) -> Value {
    let lines = |when: &str| example["ai_file"][when].as_array().unwrap();
    write_ai_file(own, lines("before"));
    let got = same_given(own, example, given);
    assert_eq!(&ai_file(own), lines("after"), "{}", example["name"]);
    got
}

/// 例のとおりに呼び、決まらない値のほかを比べて、返事を返す。形、終了コード、標準エラーは、いつも確かめる
pub fn same(own: &Caller, example: &Value) -> Value {
    same_given(own, example, None)
}

/// 標準入力に、例の `input` でなく、`given` を渡す
pub fn same_given(own: &Caller, example: &Value, given: Option<&str>) -> Value {
    same_after(own, example, given, |_| {})
}

/// KBPだけが返す項目を試験側で確かめてから、残りを例と比べる。
pub fn same_after(
    own: &Caller,
    example: &Value,
    given: Option<&str>,
    check: impl FnOnce(&mut Value),
) -> Value {
    let mut own = own.clone();
    for (name, value) in example["env"].as_object().unwrap() {
        own = own.set(name, value.as_str().unwrap());
    }
    let argv = example["argv"].as_array().unwrap()[1..].iter();
    let argv: Vec<&str> = argv.map(|own| own.as_str().unwrap()).collect();
    let input = Some(&example["input"]).filter(|own| !own.is_null());
    let input = given.map(String::from).or(input.map(Value::to_string));
    let got = own.reply(example["op"].as_str().unwrap(), &argv, input.as_deref());
    let mut compared = got.clone();
    check(&mut compared);
    let (mut even, mut wanted) = (even(compared), even(example["stdout"].clone()));
    if example["op"] == "proposal show" {
        plan(&mut even["data"], &mut wanted["data"]);
    }
    if example["op"] == "capture" {
        // 投入のIDは、呼ぶたびに新しい
        for own in [&mut even, &mut wanted] {
            if let Some(Value::String(own)) = own.pointer_mut("/data/items/0/ref") {
                *own = form(own);
            }
        }
    }
    assert_eq!(even, wanted, "{}", example["name"]);
    got
}

/// 変更案の全体のうち、例が一部だけを書いた並びを、例にあるものにそろえる。`own` は実際の返事
fn plan(own: &mut Value, wanted: &mut Value) {
    let all = |own: &mut Value| own.take().as_array().unwrap().clone();
    // 足りない項目は、例にはない
    let [mut checks, mut known] = [&mut own["checks"], &mut wanted["checks"]].map(all);
    checks.retain(|own| known.iter().any(|one| one["code"] == own["code"]));
    let told = checks.iter_mut().chain(&mut known);
    told.for_each(|own| {
        assert_ne!(own["message"].take(), "");
        own.as_object_mut().unwrap().remove("missing");
    });
    // 検査の並びは、決めていない
    for all in [&mut checks, &mut known] {
        all.sort_by_key(|own| own["code"].to_string());
    }
    (own["checks"], wanted["checks"]) = (checks.into(), known.into());
    let mut changes = all(&mut own["changes"]);
    let known = wanted["changes"].as_array().unwrap();
    changes.retain(|own| known.iter().any(|one| one["field"] == own["field"]));
    own["changes"] = changes.into();
    // ほかの製品の記録が今も同じかは、まだ読み直せない
    for own in wanted["evidence"].as_array_mut().unwrap() {
        if !own["ref"].as_str().unwrap().starts_with("git:") {
            own["now"] = "unknown".into();
        }
    }
    // 例にない項目
    for own in own["similar"].as_array_mut().unwrap() {
        own.as_object_mut().unwrap().remove("ai");
    }
    for name in ["not_checked", "not_checked_at", "restricted", "examples"] {
        own.as_object_mut().unwrap().remove(name);
    }
}

/// 決まらない値をそろえる。文は、空でないことだけを見る。控えの番号、日時、場所、位置は、書き方だけを、
/// 件数は、数であることだけを見る
fn even(mut reply: Value) -> Value {
    for at in ["/error/message", "/warnings/0/message"] {
        if let Some(own) = reply.pointer_mut(at) {
            assert_ne!(own.as_str().unwrap(), "");
            *own = Value::Null;
        }
    }
    // 外れる照合例を示す文も、言い回しは決めていない
    let missing = reply.pointer_mut("/error/missing");
    for own in missing.and_then(Value::as_array_mut).into_iter().flatten() {
        if own["field"] == "examples" {
            assert_ne!(own["message"].take(), "");
        }
    }
    if let Some(data) = reply.get_mut("data") {
        loosen(data);
    }
    reply
}

fn loosen(own: &mut Value) {
    for own in own.as_array_mut().into_iter().flatten() {
        loosen(own);
    }
    for (key, own) in own.as_object_mut().into_iter().flatten() {
        match (&**key, &mut *own) {
            (
                "id" | "at" | "op" | "record" | "place" | "position" | "previous_place"
                | "updated_at" | "created_at" | "indexed_at" | "since",
                Value::String(text),
            ) => {
                *text = form(text);
            }
            ("objects" | "visibility" | "redacted" | "bytes", Value::Number(_)) => *own = 0.into(),
            ("sha256", Value::String(text)) => *own = text.len().into(),
            _ => loosen(own),
        }
    }
}

/// IDを `U`、数字の並びを `N` にする。同じ分に作った控えの、名前の終わりの番号は除く
fn form(text: &str) -> String {
    let replace = |text: &str, from, to| {
        let from = Regex::new(from).unwrap();
        from.replace_all(text, to).into_owned()
    };
    let text = replace(text, "[0-9A-HJKMNP-TV-Z]{26}", "U");
    let text = replace(&text, "[0-9]+", "N");
    replace(&text, "-N-N-N", "-N-N")
}
