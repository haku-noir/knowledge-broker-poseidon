//! 約束の例を、そのまま呼んで比べる。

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

/// 例のとおりに呼び、文のほかを比べて、返事を返す。形、終了コード、標準エラーは、いつも確かめる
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

/// 文は、空でないことだけを見る
fn even(mut reply: Value) -> Value {
    let mut mask = |at: &str| {
        if let Some(own) = reply.pointer_mut(at) {
            assert_ne!(own.as_str().unwrap(), "");
            *own = Value::Null;
        }
    };
    mask("/error/message");
    mask("/warnings/0/message");
    reply
}
