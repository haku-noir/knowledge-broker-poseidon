//! 会話の値のファイル（`KBP_AI`）。ほかの製品から渡され、エージェントが読んだものの値が並ぶ。
//! エージェントに返す前に、返すものの値を書き足す（KBP-28）。

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;

use kbp_rules::visibility::{Ai, Conversation, Reader};
use serde_json::{Value, json};

use crate::input;
use crate::reply::{ai_json, whom};

pub struct ValueFile {
    /// 書き足す先
    path: Option<PathBuf>,
    /// 最後の行が、改行で終わっているか
    ended: bool,
    /// 読む相手がAIか。ほかの相手には、渡されていても使わない
    used: bool,
    /// 読めなければ `None`
    pub conversation: Option<Conversation>,
}

/// 送れないプロバイダがあるか
pub fn limited(ai: &Ai) -> bool {
    !ai.readable_by(&Reader::AnyAi)
}

impl ValueFile {
    /// 指定の形が違うときと読めないときは、断らずに「読めない」とする。何を断るかは、操作ごとに違う
    pub fn read(reader: &Reader) -> Self {
        let used = matches!(reader, Reader::Provider(_) | Reader::AnyAi);
        let Some(given) = std::env::var_os("KBP_AI").filter(|_| used) else {
            return Self {
                path: None,
                ended: true,
                used,
                conversation: Some(Conversation::NoFile),
            };
        };
        let path = given.to_str().and_then(|own| own.strip_prefix('@'));
        let path = path.map(PathBuf::from);
        let text = path.as_ref().and_then(|own| fs::read_to_string(own).ok());
        let text = text.unwrap_or_default();
        // 空の行には、値がない。ほかの行は、一つでも形が違えば、全体を読めないものとする
        let lines = text.lines().filter(|line| !line.trim().is_empty());
        // 知らない項目は見ない
        let line = |own| input::ai(input::json(own)?.get("ai")?);
        let lines: Option<Vec<_>> = lines.map(line).collect();
        Self {
            path,
            ended: text.ends_with('\n'),
            used,
            conversation: lines.and_then(|own| Conversation::from_lines(own).ok()),
        }
    }

    /// AIに返すのに、ファイルを渡されていないか
    pub fn is_missing(&self) -> bool {
        self.used && self.conversation == Some(Conversation::NoFile)
    }

    /// 一覧で、題を出さずに分けるか。会話の今の値より厳しくなるものを分ける。`all` なら分けない。
    /// ファイルを読めなければ、制限のあるものをすべて分ける
    pub fn sets_apart(&self, ai: &Ai, all: bool) -> bool {
        match &self.conversation {
            Some(own) => !all && own.would_tighten(ai),
            None => limited(ai),
        }
    }

    /// 返すものの参照と値を、返す前に知らせる。偽なら、書き足せなかったので、制限のあるものを返せない
    pub fn tell<'a>(
        &self,
        shown: impl Iterator<Item = (&'a str, &'a Ai)>,
        warnings: &mut Vec<Value>,
    ) -> bool {
        let mut once = BTreeSet::new();
        // 同じ対象でも、根拠の指す先によって値が違うことがある
        let shown: Vec<_> = shown.filter(|own| once.insert(*own)).collect();
        if !self.used || shown.is_empty() {
            return true;
        }
        if self.is_missing() {
            self.cite(shown.into_iter(), warnings);
            return true;
        }
        let written = self.append(&shown);
        if !written {
            let message = "会話の値のファイルに書き足せない。制限のあるものは返さない";
            warnings.push(json!({"code": "value_file_failed", "message": message}));
        }
        written
    }

    /// ファイルがなければ、制限のあるものを、元にして書くときに挙げるように知らせる
    pub fn cite<'a>(
        &self,
        all: impl Iterator<Item = (&'a str, &'a Ai)>,
        warnings: &mut Vec<Value>,
    ) {
        if !self.is_missing() {
            return;
        }
        for (own, ai) in all.filter(|(_, ai)| limited(ai)) {
            let mut whom = whom(ai);
            if whom.ends_with('に') {
                whom.push('は');
            }
            let message =
                format!("{whom}送れない。この内容を元に書くときは、basis に挙げてください");
            let own = json!({"code": "cite_source", "message": message, "ref": own});
            if !warnings.contains(&own) {
                warnings.push(own);
            }
        }
    }

    /// 追記専用で開き、1回の書き込みで足す。ほかのプロセスが同時に足しても、行が欠けない
    fn append(&self, shown: &[(&str, &Ai)]) -> bool {
        // 読めなかったファイルには足さない。切れた行に続けて書くと、渡した側が、足した値を読み落とす
        let (Some(path), Some(_)) = (&self.path, &self.conversation) else {
            return false;
        };
        let mut text = String::from(if self.ended { "" } else { "\n" });
        for (own, ai) in shown {
            text += &json!({"ref": own, "ai": ai_json(ai)}).to_string();
            text.push('\n');
        }
        // なければ作らない。渡した側が読む場所と、違うかもしれないため
        let file = File::options().append(true).open(path);
        let written = file.and_then(|mut file| file.write(text.as_bytes()));
        written.is_ok_and(|size| size == text.len())
    }
}

#[cfg(test)]
mod tests {
    use kbp_rules::visibility::Permit;

    use super::*;

    /// KBP-28。別々に開いて同時に足しても、行が欠けず、混ざらない。プロセスを起こす試験（`tests/read.rs`）
    /// では、書く時がなかなか重ならないので、書く所だけを重ねる
    #[test]
    fn kbp_28_crowded_appends_lose_no_line() {
        let path = std::env::temp_dir().join(format!("kbp-value-file-{}", std::process::id()));
        fs::write(&path, "").unwrap();
        let ai = Ai::new(Permit::Allow, []);
        let own = ValueFile {
            path: Some(path.clone()),
            ended: true,
            used: true,
            conversation: Conversation::from_lines([ai.clone()]).ok(),
        };
        std::thread::scope(|scope| {
            for thread in 0..8 {
                let (own, ai) = (&own, &ai);
                scope.spawn(move || {
                    for at in 0..200 {
                        let name = format!("new:{thread}-{at}");
                        assert!(own.append(&[(&name, ai), (&name, ai)]));
                    }
                });
            }
        });
        let text = fs::read_to_string(&path).unwrap();
        fs::remove_file(&path).unwrap();
        let read = |line: &str| input::json(line).unwrap()["ref"].to_string();
        let names: Vec<String> = text.lines().map(read).collect();
        assert!(names.chunks(2).all(|own| own[0] == own[1]));
        assert_eq!(
            (names.len(), BTreeSet::from_iter(&names).len()),
            (3200, 1600)
        );
    }
}
