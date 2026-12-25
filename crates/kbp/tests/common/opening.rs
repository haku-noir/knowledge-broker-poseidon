//! `open` の返事をたどる。

use serde_json::{Value, json};

use super::Caller;

pub fn text(own: &Value) -> &str {
    own.as_str().unwrap()
}

pub fn all(own: &Value) -> &Vec<Value> {
    own.as_array().unwrap()
}

/// 段と参照を指して開く
pub fn at(own: &Caller, to: &str, level: u64, more: &[&str]) -> Value {
    let level = level.to_string();
    own.ok("open", &[&[to, "--level", &level], more].concat(), None)
}

pub fn names(own: &Value) -> Vec<&str> {
    all(&own["data"]["parts"])
        .iter()
        .map(|own| text(&own["name"]))
        .collect()
}

/// 続きを最後まで読み、名前ごとにつないだものと、初めの返事
pub fn read(own: &Caller, to: &str, level: u64) -> (Vec<Value>, Value) {
    let first = at(own, to, level, &["--show-restricted"]);
    let mut parts = all(&first["data"]["parts"]).clone();
    let mut after = first["more"]["next"].clone();
    let paged = after.is_string();
    for part in &parts {
        let limit =
            level == 2 || size(std::slice::from_ref(part), level) <= 16 * 1024 || level == 4;
        assert!(limit, "{to}");
    }
    while let Some(place) = after.as_str() {
        let got = at(own, to, level, &["--show-restricted", "--after", place]);
        let [part] = &all(&got["data"]["parts"])[..] else {
            panic!("続きに、節のほかがある: {got}");
        };
        let old = parts.iter_mut().find(|own| own["name"] == part["name"]);
        let old = old.unwrap();
        match part.get("text") {
            Some(own) => old["text"] = (text(&old["text"]).to_owned() + text(own)).into(),
            None => {
                let more = all(&part["items"]).clone();
                old["items"].as_array_mut().unwrap().extend(more);
            }
        }
        after = got["more"]["next"].clone();
    }
    for own in &mut parts {
        let bytes = match own.get("text") {
            Some(own) => text(own).len(),
            None => own["items"].to_string().len(),
        };
        assert!(paged || own["bytes"] == bytes, "{own}");
        own["bytes"] = bytes.into();
    }
    if paged {
        let whole = at(own, to, level, &["--all", "--show-restricted"]);
        assert_eq!(
            (&whole["more"]["next"], &whole["data"]["parts"][0]["bytes"]),
            (&Value::Null, &parts[0]["bytes"])
        );
        let same = |own: &Value| {
            parts
                .iter()
                .all(|part| all(&own["data"]["parts"]).contains(part))
        };
        assert!(same(&whole), "{to} {level}");
    }
    (parts, first)
}

/// `next` の `bytes` と比べる大きさ
pub fn size(parts: &[Value], level: u64) -> usize {
    match level {
        2 => json!(parts).to_string().len(),
        4 => parts[0]["items"].to_string().len(),
        _ => parts.iter().map(|own| text(&own["text"]).len()).sum(),
    }
}

/// `next` のすべてを、たどれるだけ開き、大きさを比べて、開いた参照と段を返す
pub fn follow(own: &Caller, all_of: &[&str]) -> Vec<(String, u64)> {
    let mut seen = Vec::new();
    let mut left: Vec<_> = all_of.iter().map(|to| at(own, to, 1, &[])).collect();
    while let Some(got) = left.pop() {
        for next in all(&got["data"]["next"]) {
            let key = (
                text(&next["ref"]).to_owned(),
                next["level"].as_u64().unwrap(),
            );
            if let Some(bytes) = next["bytes"].as_u64()
                && !seen.contains(&key)
            {
                let (parts, first) = read(own, &key.0, key.1);
                assert_eq!(size(&parts, key.1), bytes as usize, "{key:?}");
                left.push(first);
                seen.push(key);
            }
        }
    }
    seen
}
