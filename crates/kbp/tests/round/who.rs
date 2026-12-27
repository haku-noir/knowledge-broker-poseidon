//! 一人の使い手。送れないはずの文字が、返事のどこにも出ないことを、呼ぶたびに見る。

use serde_json::Value;

use crate::common::Caller;

pub struct Who<'a> {
    pub own: Caller<'a>,
    /// `--as` に渡す担当。空なら、環境変数で名乗っている
    pub name: String,
    /// この使い手の返事に、出てはいけない文字
    pub hidden: Vec<String>,
}

impl<'a> Who<'a> {
    pub fn new(own: Caller<'a>, name: &str) -> Self {
        Self {
            own,
            name: name.into(),
            hidden: Vec::new(),
        }
    }

    /// 呼んで、返事を返す。通ったかは問わない。`input` は標準入力
    pub fn call(&self, op: &str, args: &[&str], input: Option<&str>) -> Value {
        let mut all: Vec<&str> = op.split(' ').chain(args.iter().copied()).collect();
        if !self.name.is_empty() {
            all.extend(["--as", &self.name]);
        }
        all.push("--json");
        let got = self.own.reply(op, &all, input);
        // 参照の中の見出しは、パーセント符号を解いて見る
        let seen = decoded(&got.to_string());
        for own in &self.hidden {
            assert!(!seen.contains(own), "{op} に「{own}」が出る: {got}");
        }
        got
    }

    pub fn ok(&self, op: &str, args: &[&str]) -> Value {
        self.done(op, args, None)
    }

    /// 項目を、JSONで渡す
    pub fn send(&self, op: &str, args: &[&str], input: &Value) -> Value {
        let args = [args, &["--input", "-"]].concat();
        self.done(op, &args, Some(&input.to_string()))
    }

    /// 標準入力を、そのまま渡す（`--file -`、`--match -`）
    pub fn done(&self, op: &str, args: &[&str], input: Option<&str>) -> Value {
        let got = self.call(op, args, input);
        assert_eq!(got["ok"], true, "{op} {args:?}: {got}");
        got
    }

    /// 断られることを確かめ、`error` を返す
    pub fn refused(&self, op: &str, args: &[&str], code: &str) -> Value {
        let got = self.call(op, args, None);
        assert_eq!(got["error"]["code"], code, "{op} {args:?}: {got}");
        got["error"].clone()
    }
}

fn decoded(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut left = text.as_bytes();
    while let Some((first, rest)) = left.split_first() {
        let code = rest.get(..2).and_then(|own| str::from_utf8(own).ok());
        match code.and_then(|own| u8::from_str_radix(own, 16).ok()) {
            Some(own) if *first == b'%' => {
                bytes.push(own);
                left = &rest[2..];
            }
            _ => {
                bytes.push(*first);
                left = rest;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// 文字の値
pub fn text(own: &Value) -> String {
    own.as_str()
        .unwrap_or_else(|| panic!("文字でない: {own}"))
        .into()
}

pub fn rows(own: &Value) -> &[Value] {
    own.as_array()
        .unwrap_or_else(|| panic!("並びでない: {own}"))
}

/// 並びの各行の、`ref`
pub fn refs(own: &Value) -> Vec<String> {
    rows(own).iter().map(|own| text(&own["ref"])).collect()
}

/// 変更の返事の、`kind` を指す1件の参照
pub fn made(own: &Value, kind: &str) -> String {
    let all = refs(&own["data"]["items"]).into_iter();
    let mut all = all.filter(|own| own.starts_with(&format!("kbp:{kind}/")));
    all.next().unwrap_or_else(|| panic!("{kind} がない: {own}"))
}

/// ひな形の、空か、ある項目の行を、`value` にする
pub fn fill(template: &str, name: &str, value: &str) -> String {
    let head = format!("{name}:");
    let mut found = false;
    let lines = template.lines().map(|own| match own.starts_with(&head) {
        true if !found => {
            found = true;
            format!("{name}: {value}")
        }
        _ => own.into(),
    });
    let lines: Vec<String> = lines.collect();
    assert!(found, "ひな形に {name} がない: {template}");
    lines.join("\n") + "\n"
}
