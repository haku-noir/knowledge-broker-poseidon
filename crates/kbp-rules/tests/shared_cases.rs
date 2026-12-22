//! 3製品に共通の試験データ（`contracts/kbp-io/visibility-cases.json`）のすべてに合うこと。
//! データに `external` はないので、`public` を入れ、変わらないことも一緒に確かめる。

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
    assert_eq!(total, 136 + 112 + 120 + 7 + 6 + 4);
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
        let change = Tightening::between(&scope(&case["before"]), &scope(&case["after"]));
        let got = scope(&case["value"]).tighten(&change);
        assert_eq!(got, scope(&case["out"]), "{case}");
    });
}

#[test]
fn propagate() {
    each_case("propagate", 7, |case| {
        let mut values = scopes(&case["start"]);
        let steps = list(&case["steps"]);
        assert_eq!(steps.len(), list(&case["after"]).len());
        for (step, after) in steps.iter().zip(list(&case["after"])) {
            let (of, new) = (text(&step["of"]), scope(&step["value"]));
            let old = values.insert(of.clone(), new.clone()).expect("対象");
            if step["op"] == "person" {
                assert_eq!(old.loosened_by_person(new.clone()), Ok(new));
            } else {
                assert_eq!(step["op"], "source");
                let mut items = Derivations::default();
                for (key, value) in &values {
                    let from = case["from"].get(key).map(list).into_iter().flatten();
                    items
                        .insert(key.clone(), value.clone(), from.map(text))
                        .expect("初めて入れる");
                }
                values.extend(items.propagate(&of, &Tightening::between(&old, &new)));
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
        let mut record = Mirror::first(scope(&case["known"]));
        let change = record.resync(scope(&case["now"]));
        assert_eq!(*record.ours(), scope(&case["keep"]), "{case}");
        assert_eq!(*record.theirs(), scope(&case["now"]), "{case}");
        let derived = scope(&case["derived_before"]).tighten(&change);
        assert_eq!(derived, scope(&case["derived_after"]), "{case}");
    });
}
