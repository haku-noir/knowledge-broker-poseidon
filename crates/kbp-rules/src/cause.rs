//! 見直しの印を付けたか、更新番号を上げた、きっかけ。印と日時を、だれに見せてよいかを決める（`docs/detail.md` の4章「見直しの印」）。

use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::objects::Obj;
use crate::refs::Ref;
use crate::written::Basis;

/// 並べた対象の、**すべてを送れるときだけ**見せる。空なら、いつも見せる。文章は持たず、会話の範囲は、初めと終わりのTurnで持つ。
/// 一つの操作に二つ以上のきっかけがあれば、別々に持ち、どれか一つで見せる
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Cause(BTreeSet<(Obj, Option<u64>)>);

impl Cause {
    /// いつも見せる
    pub fn always() -> Self {
        Self::default()
    }

    pub fn one(own: Obj) -> Self {
        Self([(own, own.part())].into())
    }

    /// 会話の、`first` から、Turnが `last` のものまで
    pub fn turns(first: Obj, last: Option<u64>) -> Self {
        Self([(first, last)].into())
    }

    /// どちらも送れるときだけ見せるもの
    #[must_use]
    pub fn and(&self, other: &Self) -> Self {
        Self(self.0.union(&other.0).copied().collect())
    }

    pub fn is_always(&self) -> bool {
        self.0.is_empty()
    }

    /// 値を見る範囲のすべて
    pub fn all(&self) -> impl Iterator<Item = Basis> {
        let all = self.0.iter();
        all.map(|(first, last)| Basis::Objects {
            first: *first,
            last: *last,
        })
    }

    /// DBの列の形。参照を空白で並べる
    pub fn column(&self) -> String {
        let all = self.0.iter().map(|(first, last)| match last {
            Some(last) if first.part() != Some(*last) => format!("{first}-{last}"),
            _ => first.to_string(),
        });
        all.collect::<Vec<_>>().join(" ")
    }

    /// [`Self::column`] の形でなければ `None`
    pub fn parse(text: &str) -> Option<Self> {
        let one = |own: &str| {
            if let Some(own) = Obj::parse(own) {
                return Some((own, own.part()));
            }
            match Ref::parse(own)?.basis().ok()?? {
                Basis::Objects { first, last } => Some((first, last)),
                Basis::Document(_) | Basis::Before(_) => None,
            }
        };
        let all = text.split(' ').filter(|own| !own.is_empty()).map(one);
        all.collect::<Option<_>>().map(Self)
    }
}
