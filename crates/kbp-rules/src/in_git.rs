//! Gitの参照を、変更の鍵を取る前に調べた結果（`docs/detail.md` の7章「知識の元と根拠に使う」）。読むのは、呼ぶ側が行う。

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};

use crate::collection::is_markdown;
use crate::quote::Text;
use crate::reason::Reason;
use crate::refs::{Hex, Ref};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sought {
    Found {
        /// 全体の番号
        commit: Hex,
        /// ファイルの、中身の照合値。コミットの全体なら `None`
        blob: Option<String>,
        /// ファイルの中身。大きすぎるか、UTF-8でないか、手元になければ `None`
        text: Option<Text>,
    },
    /// コミットか、その中のファイルがない
    Missing,
    /// 短い番号が、二つ以上のコミットに当たる
    Ambiguous,
    Unread(Reason),
}

/// 調べた参照と、結果。読む相手に送れないものは、調べないので入らない
#[derive(Clone, Debug, Default)]
pub struct InGit(BTreeMap<String, Sought>);

impl InGit {
    pub fn put(&mut self, to: &Ref, own: Sought) {
        if let Sought::Found { commit, .. } = &own {
            let full = to.with_commit(commit).without_spot();
            self.0.insert(full.to_string(), own.clone());
        }
        self.0.insert(to.without_spot().to_string(), own);
    }

    pub fn of(&self, to: &Ref) -> Option<&Sought> {
        self.0.get(&to.without_spot().to_string())
    }

    /// 短いコミットの番号を、分かれば全体に直した参照
    pub fn full(&self, to: &Ref) -> Ref {
        match self.of(to) {
            Some(Sought::Found { commit, .. }) => to.with_commit(commit),
            _ => to.clone(),
        }
    }

    /// 元か根拠に使えるか。確かめられなかっただけなら使え、`false` を返す
    pub fn verify(&self, to: &Ref) -> Result<bool, Reason> {
        let path = to.document().and_then(|own| own.path);
        if to.section().is_some() && !path.is_some_and(|own| is_markdown(&own)) {
            return Err(Reason::NotMarkdown);
        }
        match self.of(to) {
            Some(Sought::Found { .. }) => Ok(true),
            Some(Sought::Missing) => Err(Reason::NoDocument),
            Some(Sought::Ambiguous) => Err(Reason::AmbiguousCommit),
            Some(Sought::Unread(_)) | None if to.is_pinned() => Ok(false),
            Some(Sought::Unread(_)) | None => Err(Reason::ShortCommit),
        }
    }
}
