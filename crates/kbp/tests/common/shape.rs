//! `contracts/kbp-io/kbp.schema.json` との照らし合わせ。そこで使っている書き方だけに対応し、
//! 知らない書き方があれば止まる。

use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex};

use regex::Regex;
use serde_json::Value;

use super::contract;

/// 注記だけの書き方
const NOTES: [&str; 1] = ["description"];

/// 形の定義と、操作の一覧。返事のたびに読み直すと、試験が遅くなる
static KNOWN: LazyLock<[Value; 2]> =
    LazyLock::new(|| ["kbp.schema", "ops"].map(|own| contract(&format!("kbp-io/{own}.json"))));

/// 正規表現も、一度作ったものを使い回す
fn fits(pattern: &str, text: &str) -> bool {
    static MADE: Mutex<BTreeMap<String, Regex>> = Mutex::new(BTreeMap::new());
    let mut made = MADE.lock().unwrap();
    let own = made.entry(pattern.into());
    let own = own.or_insert_with(|| Regex::new(pattern).unwrap()).clone();
    drop(made);
    own.is_match(text)
}

/// 返事の全体が、`op` の形と、終了コードの表に合うか
pub fn check(op: &str, reply: &Value, exit: i32) {
    let [schema, ops] = &*KNOWN;
    let defs = &schema["$defs"];
    let ok = reply["ok"] == true;
    let mut found = Vec::new();
    compare(
        reply,
        &defs[if ok { "ok" } else { "error" }],
        defs,
        "$",
        &mut found,
    );
    let code = if ok {
        "ok"
    } else {
        reply["error"]["code"].as_str().unwrap()
    };
    let listed = ops["exit_codes"][exit.to_string()].as_array();
    if !listed.is_some_and(|all| all.iter().any(|own| own == code)) {
        found.push(format!("終了コード {exit} が、{code} に合わない"));
    }
    let mut known = ops["ops"].as_array().unwrap().iter();
    let known = known.find(|own| own["op"] == op);
    let data = match op {
        // KBPだけの操作。変更の返事は、約束の形にする
        "actor add" | "actor link" | "actor automation" | "source add" | "source version"
        | "proposal add" | "proposal revise" | "proposal withdraw" | "evidence add"
        | "example add" | "entry drop" | "mark add" | "mark clear" | "collection add"
        | "collection edit" | "collection remove" | "collection freeze" | "archive add" => {
            Some("data_changed")
        }
        _ => known.map(|own| own["data"].as_str().unwrap()),
    };
    if let (true, Some(data)) = (ok, data) {
        compare(&reply["data"], &defs[data], defs, "$.data", &mut found);
    }
    if misplaced(&reply["data"], false) {
        wrong(&mut found, "$.data", "hidden が、detail の中にある");
    }
    assert!(found.is_empty(), "{op}: {found:#?}\n{reply}");
}

/// `detail` の中の、どこかの深さに、`hidden` があるか。伏せた項目の名前は、件の直下だけに示す
fn misplaced(own: &Value, within: bool) -> bool {
    match own {
        Value::Array(all) => all.iter().any(|own| misplaced(own, within)),
        Value::Object(all) => all.iter().any(|(name, own)| {
            within && name == "hidden" || misplaced(own, within || name == "detail")
        }),
        _ => false,
    }
}

fn compare(value: &Value, shape: &Value, defs: &Value, at: &str, found: &mut Vec<String>) {
    let empty = Vec::new();
    for (rule, own) in shape.as_object().expect("形の定義がない") {
        match rule.as_str() {
            "$ref" => {
                let name = own.as_str().unwrap().rsplit('/').next().unwrap();
                return compare(value, &defs[name], defs, at, found);
            }
            "anyOf" => {
                let fits = own.as_array().unwrap().iter().any(|shape| {
                    let mut inner = Vec::new();
                    compare(value, shape, defs, at, &mut inner);
                    inner.is_empty()
                });
                if !fits {
                    wrong(found, at, &format!("どの形にも合わない: {value}"));
                }
            }
            "const" if value != own => wrong(found, at, "決まった値ではない"),
            "enum" if !own.as_array().unwrap().contains(value) => wrong(found, at, "選べない値"),
            "type" => {
                let fits = match own.as_str().unwrap() {
                    "object" => value.is_object(),
                    "array" => value.is_array(),
                    "string" => value.is_string(),
                    "boolean" => value.is_boolean(),
                    "null" => value.is_null(),
                    "integer" => value.is_i64() || value.is_u64(),
                    other => panic!("知らない型: {other}"),
                };
                if !fits {
                    return wrong(found, at, &format!("型が違う（{own}）: {value}"));
                }
            }
            "minimum" if value.as_i64() < own.as_i64() => wrong(found, at, "小さすぎる"),
            "minLength" | "maxLength" => {
                let size = value.as_str().unwrap_or_default().chars().count() as u64;
                let limit = own.as_u64().unwrap();
                if (rule == "minLength" && size < limit) || (rule == "maxLength" && size > limit) {
                    wrong(found, at, "長さが合わない");
                }
            }
            "pattern" => {
                let pattern = own.as_str().unwrap();
                if !value.as_str().is_some_and(|text| fits(pattern, text)) {
                    wrong(found, at, &format!("書き方が合わない: {value}"));
                }
            }
            "minItems"
                if (value.as_array().unwrap_or(&empty).len() as u64) < own.as_u64().unwrap() =>
            {
                wrong(found, at, "少なすぎる");
            }
            "items" => {
                for (no, item) in value.as_array().unwrap_or(&empty).iter().enumerate() {
                    compare(item, own, defs, &format!("{at}[{no}]"), found);
                }
                continue;
            }
            "required" => {
                for name in own.as_array().unwrap() {
                    if value.get(name.as_str().unwrap()).is_none() {
                        wrong(found, at, &format!("{name} がない"));
                    }
                }
            }
            "properties" => {
                for (name, shape) in own.as_object().unwrap() {
                    if let Some(value) = value.get(name) {
                        compare(value, shape, defs, &format!("{at}.{name}"), found);
                    }
                }
                continue;
            }
            "additionalProperties" => {
                let known = shape["properties"].as_object();
                for (name, value) in value.as_object().into_iter().flatten() {
                    if known.is_some_and(|known| known.contains_key(name)) {
                        continue;
                    }
                    match own {
                        Value::Bool(true) => {}
                        Value::Bool(false) => found.push(format!("{at}: 知らない項目 {name}")),
                        shape => compare(value, shape, defs, &format!("{at}.{name}"), found),
                    }
                }
                continue;
            }
            "const" | "enum" | "minimum" | "minItems" => {}
            other if NOTES.contains(&other) => {}
            other => panic!("知らない書き方: {other}"),
        }
    }
}

fn wrong(found: &mut Vec<String>, at: &str, why: &str) {
    found.push(format!("{at}: {why}"));
}
