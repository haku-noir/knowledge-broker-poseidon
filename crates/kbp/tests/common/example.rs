//! 約束の例を、そのまま呼んで比べる。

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
    let (even, wanted) = (even(got.clone()), even(example["stdout"].clone()));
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
            ("id" | "at" | "place" | "position" | "previous_place", Value::String(text)) => {
                *text = form(text);
            }
            ("objects" | "visibility" | "redacted", Value::Number(_)) => *own = 0.into(),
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
