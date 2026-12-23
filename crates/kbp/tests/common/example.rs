//! 約束の例を、そのまま呼んで比べる。

use std::fs;

use regex::Regex;
use serde_json::Value;

use super::{Caller, contract};

pub fn example(name: &str) -> Value {
    contract(&format!("kbp-io/examples/{name}.json"))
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
    let lines = |when: &str| example["ai_file"][when].as_array().unwrap();
    write_ai_file(own, lines("before"));
    let got = same(own, example);
    assert_eq!(&ai_file(own), lines("after"), "{}", example["name"]);
    got
}

/// 例のとおりに呼び、決まらない値のほかを比べて、返事を返す。形、終了コード、標準エラーは、いつも確かめる
pub fn same(own: &Caller, example: &Value) -> Value {
    let mut own = own.clone();
    for (name, value) in example["env"].as_object().unwrap() {
        own = own.set(name, value.as_str().unwrap());
    }
    let argv = example["argv"].as_array().unwrap()[1..].iter();
    let argv: Vec<&str> = argv.map(|own| own.as_str().unwrap()).collect();
    let input = Some(&example["input"]).filter(|own| !own.is_null());
    let input = input.map(Value::to_string);
    let got = own.reply(example["op"].as_str().unwrap(), &argv, input.as_deref());
    let (mut even, mut wanted) = (even(got.clone()), even(example["stdout"].clone()));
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

/// 決まらない値をそろえる。文は、空でないことだけを見る。控えの番号、日時、場所、位置は、書き方だけを、
/// 件数は、数であることだけを見る
fn even(mut reply: Value) -> Value {
    for at in ["/error/message", "/warnings/0/message"] {
        if let Some(own) = reply.pointer_mut(at) {
            assert_ne!(own.as_str().unwrap(), "");
            *own = Value::Null;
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
                "id" | "at" | "place" | "position" | "previous_place" | "updated_at" | "created_at",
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
