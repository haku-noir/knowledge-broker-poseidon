//! 会話の値のファイル（`KBP_AI`）。ほかの製品から渡され、エージェントが読んだものの値が並ぶ。

use std::fs;
use std::path::PathBuf;

use kbp_rules::visibility::{Conversation, Reader};

use crate::input;

pub struct ValueFile {
    /// 読めなければ `None`
    pub conversation: Option<Conversation>,
}

impl ValueFile {
    /// 読む相手がAIでなければ、渡されていても使わない。
    ///
    /// 指定の形が違うときと読めないときは、断らずに「読めない」とする。何を断るかは、操作ごとに違う
    pub fn read(reader: &Reader) -> Self {
        let given = std::env::var_os("KBP_AI")
            .filter(|_| matches!(reader, Reader::Provider(_) | Reader::AnyAi));
        let Some(given) = given else {
            return Self {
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
            conversation: lines.and_then(|own| Conversation::from_lines(own).ok()),
        }
    }
}
