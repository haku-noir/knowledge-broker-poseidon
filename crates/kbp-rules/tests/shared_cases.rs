//! 3製品に共通の試験データ（`contracts/kbp-io/visibility-cases.json`）のすべてに合うこと。
//! データに `external` はないので、`public` を入れ、変わらないことも一緒に確かめる。
//! 文字を読む `parse` だけは、読む所のある `kbp-store` の試験で確かめる。

use kbp_rules::visibility::*;
use serde_json::Value;
use std::collections::BTreeMap;

const CASES: &str = include_str!("../../../contracts/kbp-io/visibility-cases.json");

fn permit(value: &Value) -> Permit {
    match value.as_str() {
        Some("allow") => Permit::Allow,
        Some("deny") => Permit::Deny,
        _ => panic!("可でも不可でもない: {value}"),
    }
}

fn scope(value: &Value) -> Scope {
    let except = value["except"].as_object().expect("except");
    let except = except
        .iter()
        .map(|(name, x)| (Provider::new(name).expect("名前"), permit(x)));
    Scope {
        ai: Ai::new(permit(&value["all"]), except),
        external: External::Public,
    }
}

fn scopes(value: &Value) -> BTreeMap<String, Scope> {
    let table = value.as_object().expect("対象ごとの値");
    table.iter().map(|(k, v)| (k.clone(), scope(v))).collect()
}

fn list(value: &Value) -> &Vec<Value> {
    value.as_array().expect("並び")
}

fn text(value: &Value) -> String {
    value.as_str().expect("文字列").to_owned()
}

/// `kind` の試験データを1件ずつ確かめ、件数が `count` と同じことも見る
fn each_case(kind: &str, count: usize, check: impl Fn(&Value)) {
    let data: Value = serde_json::from_str(CASES).expect("JSON");
    let cases = list(&data[kind]);
    assert_eq!(cases.len(), count, "{kind} の件数");
    cases.iter().for_each(check);
}

#[test]
fn data_has_no_unknown_kind() {
    let data: Value = serde_json::from_str(CASES).expect("JSON");
    let kinds = data.as_object().expect("種類").iter();
    let total: usize = kinds.filter_map(|(_, v)| v.as_array()).map(Vec::len).sum();
    assert_eq!(total, 136 + 112 + 120 + 7 + 6 + 4 + 17);
}

#[test]
fn combine() {
    each_case("combine", 136, |case| {
        let values: Vec<_> = list(&case["in"]).iter().map(scope).collect();
        let got = Scope::combine_all(&values[0], &values[1..]);
        assert_eq!(got, scope(&case["out"]), "{case}");
    });
}

#[test]
fn readable() {
    each_case("readable", 112, |case| {
        let reader = Reader::parse(&text(&case["for"])).expect("読む相手");
        let got = scope(&case["value"]).ai.readable_by(&reader);
        assert_eq!(Some(got), case["out"].as_bool(), "{case}");
    });
}

#[test]
fn tighten() {
    each_case("tighten", 120, |case| {
        let ledger = record_and_item(&case["before"], &case["value"]);
        let update = ledger.apply([Event::Reread("R".into(), scope(&case["after"]))]);
        let got = update.expect("相手の記録").after;
        let want = scope(&case["out"]);
        assert_eq!(got.value(&"K".into()), Some(&want), "{case}");
    });
}

/// 相手の記録Rと、それを元に書いたK
fn record_and_item(record: &Value, item: &Value) -> Ledger<String> {
    let start = BTreeMap::from([("R".into(), scope(record)), ("K".into(), scope(item))]);
    ledger(&start, &serde_json::json!({"K": ["R"]}))
}

/// 元のあるものはKBPの中のもの、ないものは相手の記録とする
fn ledger(values: &BTreeMap<String, Scope>, from: &Value) -> Ledger<String> {
    let mut builder = LedgerBuilder::default();
    for (key, value) in values {
        let added = match from.get(key) {
            Some(x) => builder.insert_item(key.clone(), value.clone(), list(x).iter().map(text)),
            None => builder.insert_record(key.clone(), value.clone(), value),
        };
        assert_eq!(added, Ok(()));
    }
    builder.build()
}

#[test]
fn propagate() {
    each_case("propagate", 7, |case| {
        let mut values = scopes(&case["start"]);
        let steps = list(&case["steps"]);
        assert_eq!(steps.len(), list(&case["after"]).len());
        for (step, after) in steps.iter().zip(list(&case["after"])) {
            let (of, new) = (text(&step["of"]), scope(&step["value"]));
            if step["op"] == "person" {
                let loosened = values[&of].loosened_by_person(new);
                values.insert(of, loosened.expect("緩める"));
            } else {
                assert_eq!(step["op"], "source");
                let event = match case["from"].get(&of) {
                    Some(_) => Event::Tighten(of, new),
                    None => Event::Reread(of, new),
                };
                let update = ledger(&values, &case["from"]).apply([event]).expect("対象");
                let records = update.records.into_iter();
                values.extend(records.map(|(k, v)| (k, v.ours().clone())));
                values.extend(update.items);
            }
            assert_eq!(values, scopes(after), "{}: {step}", case["name"]);
        }
    });
}

#[test]
fn session() {
    each_case("session", 6, |case| {
        let lines = list(&case["lines"]).iter().map(|x| scope(&x["ai"]).ai);
        // このデータでは、0行は「ファイルがない」を表す
        let conversation = Conversation::from_lines(lines).unwrap_or(Conversation::NoFile);
        let from: Vec<_> = list(&case["from"]).iter().map(scope).collect();
        let got = written_value(&scope(&case["own"]), &from, &conversation);
        assert_eq!(got, scope(&case["out"]), "{case}");
    });
}

#[test]
fn resync() {
    each_case("resync", 4, |case| {
        let ledger = record_and_item(&case["known"], &case["derived_before"]);
        let update = ledger.apply([Event::Resync("R".into(), scope(&case["now"]))]);
        let got = update.expect("相手の記録").after;
        let (keep, derived) = (scope(&case["keep"]), scope(&case["derived_after"]));
        assert_eq!(got.value(&"R".into()), Some(&keep), "{case}");
        assert_eq!(got.value(&"K".into()), Some(&derived), "{case}");
    });
}
