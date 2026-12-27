//! 返事の外側と、人向けの表示。

use std::fmt::Write;

use kbp_rules::actors::{Actors, By, Name, Origin};
use kbp_rules::ids::Ulid;
use kbp_rules::visibility::{Ai, Permit};
use kbp_store::Warning;
use serde_json::{Value, json};

use crate::refusal::{EXAMPLES, Refusal};

/// 製品間の約束の版
pub const CONTRACT: &str = "0.9";
/// 扱う領域。一つだけ
pub const SPACE: &str = "main";

/// 操作の返事
pub struct Reply {
    pub data: Value,
    pub warnings: Vec<Value>,
    /// 上限で省いた件数
    pub limited: usize,
    /// 参照を出さなかった対象の件数
    pub withheld: usize,
    /// 送れないものがあることを、件数でも示さない操作か
    pub uncounted: bool,
    /// 続きを読むときに `--after` に渡す値
    pub next: Option<String>,
    /// 人向けの文のうち、`data` を示す所を、項目ごとの行にしないとき
    pub lead: Option<String>,
    /// 人向けの文を、`data` から作らずに決めるとき
    pub text: Option<String>,
}

impl Reply {
    pub fn new(data: Value) -> Self {
        Self {
            data,
            warnings: Vec::new(),
            limited: 0,
            withheld: 0,
            uncounted: false,
            next: None,
            lead: None,
            text: None,
        }
    }

    pub fn json(&self, op: Option<Ulid>) -> Value {
        let withheld = (!self.uncounted).then_some(self.withheld);
        json!({
            "contract": CONTRACT, "ok": true, "space": SPACE, "op": op.map(|op| op.to_string()),
            "data": self.data, "warnings": self.warnings,
            "more": {"limited": self.limited, "withheld": withheld, "next": self.next},
        })
    }

    /// 人向けの文章。返事と同じだけの情報を出す
    pub fn text(&self, op: Option<Ulid>) -> String {
        if let Some(text) = &self.text {
            return plain(text);
        }
        let mut out = String::new();
        match &self.lead {
            Some(own) => out += own,
            None => lines(&self.data, 0, &mut out),
        }
        for warning in &self.warnings {
            let part = |key: &str| warning[key].as_str().unwrap_or_default();
            let _ = writeln!(out, "知らせ: {}（{}）", part("message"), part("code"));
        }
        if let (Some(next), 0) = (&self.next, self.limited) {
            let _ = writeln!(out, "続き: --after {next}");
        } else if let Some(next) = &self.next {
            let _ = writeln!(out, "続き: あと{}件（--after {next}）", self.limited);
        } else if self.limited > 0 {
            let _ = writeln!(out, "ほかに{}件（--limit で増やせる）", self.limited);
        }
        if self.withheld > 0 && !self.uncounted {
            let _ = writeln!(out, "参照を示していない対象の件数: {}", self.withheld);
        }
        if let Some(op) = op {
            let _ = writeln!(out, "操作ID: {op}");
        }
        plain(out.trim_end())
    }
}

impl Refusal {
    pub fn json(&self, space: Option<&str>, op: Option<Ulid>) -> Value {
        json!({
            "contract": CONTRACT, "ok": false, "space": space, "op": op.map(|op| op.to_string()),
            "error": {
                "code": self.code, "message": self.message,
                "rule": self.rule.map(|rule| format!("KBP-{rule}")),
                "missing": self.missing_json(), "next": self.next, "refs": self.refs,
            },
        })
    }

    pub fn missing_json(&self) -> Value {
        let all = self.missing.iter();
        all.map(|(field, message)| json!({"field": field, "message": message}))
            .collect()
    }

    pub fn text(&self) -> String {
        let rule = self.rule.map(|rule| format!("、KBP-{rule}"));
        let mut out = format!(
            "kbp: {}（{}{}）",
            self.message,
            self.code,
            rule.unwrap_or_default()
        );
        for (field, message) in &self.missing {
            let head = match *field {
                EXAMPLES => "照合例".into(),
                _ => format!("足りない項目 {field}"),
            };
            let _ = write!(out, "\n  {head}: {message}");
        }
        for (label, all) in [
            ("次にできること", self.next.join("、")),
            ("対象", self.refs.join("、")),
        ] {
            if !all.is_empty() {
                let _ = write!(out, "\n  {label}: {all}");
            }
        }
        plain(&out)
    }
}

/// 担当の参照
pub fn actor(actors: &Actors, id: Ulid) -> String {
    match actors.all.get(&id).map(|own| &own.origin) {
        Some(Origin::Kbp { name, .. }) => by_ref(By::Name(id), name.as_ref()),
        _ => wmh_actor(id),
    }
}

/// 操作した人の参照。`name` は、名前だけの担当の名前
pub fn by_ref(by: By, name: Option<&Name>) -> String {
    match by {
        By::Wmh(id) => wmh_actor(id),
        // 消去した名前は、消した後の文で示す
        By::Name(_) => format!("name:{}", name.map_or("［消去］", Name::as_str)),
        By::Thread(id) => format!("acz:thread/{id}"),
    }
}

pub fn wmh_actor(id: Ulid) -> String {
    format!("wmh:actor/{id}")
}

pub fn ai_json(ai: &Ai) -> Value {
    let except = ai.except();
    let except = except.map(|(name, own)| (name.as_str().to_owned(), own.name().into()));
    json!({"all": ai.all().name(), "except": Value::Object(except.collect())})
}

/// 送れない相手を、文の続きの形で書く
pub fn cannot(ai: &Ai) -> String {
    whom(ai) + "送れない"
}

/// 送れない相手。文の始めの形
pub fn whom(ai: &Ai) -> String {
    let names: Vec<&str> = ai.except().map(|(name, _)| name.as_str()).collect();
    let names = names.join("、");
    match (ai.all(), &*names) {
        (Permit::Allow, _) => format!("{names} に"),
        (Permit::Deny, "") => "どのAIにも".into(),
        (Permit::Deny, _) => format!("{names} のほかには"),
    }
}

/// 保存の側の知らせを、約束の形にする
pub fn warnings(all: &[Warning]) -> Vec<Value> {
    let written = all.iter().map(|own| {
        let (code, message) = match own {
            Warning::NoteFailed => (
                "backup_note_failed",
                "控えの後の記録を書けなかった。次の操作で足す。その前にDBが壊れると、戻したときに緩む",
            ),
            Warning::NoteRestarted => (
                "backup_note_restarted",
                "控えの後の記録が失われていたので、新しく始めた。この後にDBが壊れると、前の控えには当て直せない",
            ),
            Warning::BackupFailed => (
                "backup_failed",
                "その日の最初の変更の前の控えを作れなかった。次の変更で、また試す",
            ),
            Warning::RestoredUnread => (
                "restore_may_miss",
                "今のDBが読めないまま戻した。厳しくしたことを、前に控えの後の記録へ書けないままになっていれば、その分は戻っていない",
            ),
        };
        json!({"code": code, "message": message})
    });
    written.collect()
}

/// 端末を操作する文字と、文字の向きを変える文字を、見える字に替える。記録の中身で、表示を偽れないようにするため
fn plain(text: &str) -> String {
    let shown = |c: char| match c {
        '\n' | '\t' => c,
        '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {
            '\u{fffd}'
        }
        _ if c.is_control() => '\u{fffd}',
        _ => c,
    };
    text.chars().map(shown).collect()
}

/// 値を、項目ごとに1行で書く。中の並びは字下げする
pub fn lines(value: &Value, depth: usize, out: &mut String) {
    let pad = "  ".repeat(depth);
    let mut put = |head: String, own: &Value| match own {
        Value::Array(all) if all.is_empty() => _ = writeln!(out, "{pad}{head} なし"),
        Value::Object(all) if all.is_empty() => _ = writeln!(out, "{pad}{head} なし"),
        Value::Array(_) | Value::Object(_) => {
            let _ = writeln!(out, "{pad}{}", head.trim_end());
            lines(own, depth + 1, out);
        }
        // 利用条件がないことを、条件なしで使えると読み違えないようにする
        Value::Null if head == "terms:" => _ = writeln!(out, "{pad}{head} 未確認"),
        Value::Null => _ = writeln!(out, "{pad}{head} なし"),
        Value::Bool(own) => {
            _ = writeln!(out, "{pad}{head} {}", if *own { "はい" } else { "いいえ" })
        }
        Value::Number(own) => _ = writeln!(out, "{pad}{head} {own}"),
        Value::String(own) => {
            let own = own.replace('\n', &format!("\n{pad}    "));
            let _ = writeln!(out, "{pad}{head} {own}");
        }
    };
    match value {
        Value::Object(all) => all
            .iter()
            .for_each(|(key, own)| put(format!("{key}:"), own)),
        Value::Array(all) => all.iter().for_each(|own| put("-".into(), own)),
        _ => {}
    }
}
