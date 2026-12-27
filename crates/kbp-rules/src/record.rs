//! ほかの製品の記録を、元と根拠に使うときの決まり（`docs/detail.md` の8章「元と根拠に使う」）。尋ねるのは、呼ぶ側が行う。

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::mark::Mark;
use crate::names::names;
use crate::objects::{Kind, Obj};
use crate::quote::Words;
use crate::reason::Reason;
use crate::refs::Ref;
use crate::visibility::Scope;

names! {
    /// 記録を読む相手の製品。読む製品を足すときは、ここと [`BAD`] と、`kbp` の `peer.rs` を直す
    Product {
        Wmh = "wmh",
        Acz = "acz",
    }
    /// 尋ねた答え
    Status {
        Ok = "ok",
        /// 記録はあるが、控えから戻したか、全文を消したので、その版の中身がない
        Lost = "lost",
        Missing = "not_found",
        Withheld = "withheld",
        /// 届かなかったので、まだ分からない
        Unread = "unread",
    }
    /// 使った版と比べて、今も同じか
    Still {
        Same = "same",
        Changed = "changed",
        Missing = "missing",
        Unknown = "unknown",
    }
}

/// 元か根拠に使っていれば、見直す状態。どの種類かによらず、意味は一つ
const BAD: [&str; 8] = [
    "replaced",
    "rejected",
    "withdrawn",
    "abandoned",
    "cancelled",
    "returned",
    "corrected",
    UNDONE,
];
/// 取り消した会話のTurn。ACZは、状態ではなく、答えの種類で示す
pub const UNDONE: &str = "undone";
/// 記録はあるが、実体が失われた状態
const GONE: &str = "lost";

impl Product {
    /// 文に出す名前
    pub fn label(self) -> &'static str {
        match self {
            Self::Wmh => "WMH",
            Self::Acz => "ACZ",
        }
    }

    /// 記録を読む製品のものか。ACZの依頼や返信は、厳しくなった知らせが出ないので、読まない
    pub fn of(own: Obj) -> Option<Self> {
        let own = own.kind();
        let product = Self::from_name(own.name().split_once(':')?.0)?;
        (own != Kind::Message).then_some(product)
    }
}

/// 使った記録と、版
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Used {
    pub obj: Obj,
    /// 版のない種類（報告）では `None`
    pub version: Option<u64>,
}

impl Used {
    /// 参照が指す記録。会話の範囲は、Turnごとに分ける。元にも根拠にもできない形なら空
    pub fn all(to: &Ref) -> Vec<Self> {
        let Ok(Some(basis)) = to.basis() else {
            return Vec::new();
        };
        let version = to.object().and_then(|own| own.2);
        let all = basis.objects();
        let all = all.filter(|own| Product::of(*own).is_some());
        all.map(|obj| Self { obj, version }).collect()
    }
}

impl fmt::Display for Used {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.version {
            Some(own) => write!(f, "{}@{own}", self.obj),
            None => write!(f, "{}", self.obj),
        }
    }
}

/// 使った版の、最後に確かめた様子。題は持たない
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Condition {
    pub status: Status,
    pub state: Option<String>,
    /// 今の版
    pub newest: Option<u64>,
    /// 後の記録で訂正されたか。受け入れられた報告は、訂正されても、状態が変わらない
    pub corrected: bool,
}

/// 使った版から変わった所：新しい版、見直す状態、訂正されたか
type Changed<'a> = (Option<u64>, Option<&'a str>, bool);

impl Condition {
    /// 答えに、ほかの項目がないもの
    pub fn only(status: Status) -> Self {
        Self {
            status,
            state: None,
            newest: None,
            corrected: false,
        }
    }

    fn changed(&self, version: Option<u64>) -> Changed<'_> {
        let newer = version.zip(self.newest).filter(|own| own.0 != own.1);
        let state = self.state.as_deref().filter(|own| BAD.contains(own));
        (newer.map(|own| own.1), state, self.corrected)
    }

    pub fn still(&self, version: Option<u64>) -> Still {
        match self.status {
            Status::Lost | Status::Missing => Still::Missing,
            Status::Withheld | Status::Unread => Still::Unknown,
            Status::Ok if self.state.as_deref() == Some(GONE) => Still::Missing,
            Status::Ok if self.changed(version) != (None, None, false) => Still::Changed,
            Status::Ok => Still::Same,
        }
    }

    /// 新しい答えを取り込んだ様子。送れなくなったか、届かなかっただけなら、前に確かめたことを残す
    #[must_use]
    pub fn then(&self, new: Self) -> Self {
        let told = |own: &Self| !matches!(own.status, Status::Withheld | Status::Unread);
        if told(self) && !told(&new) {
            self.clone()
        } else {
            new
        }
    }

    /// `before` から変わったので、使っている知識に付ける印。同じ訳では、二度付けない
    pub fn mark(&self, before: &Self, version: Option<u64>) -> Option<Mark> {
        let was = before.still(version);
        match self.still(version) {
            Still::Missing => (was != Still::Missing).then_some(Mark::SourceLost),
            Still::Changed => {
                let same =
                    was == Still::Changed && before.changed(version) == self.changed(version);
                (!same).then_some(Mark::SourceChanged)
            }
            Still::Same | Still::Unknown => None,
        }
    }
}

/// 尋ねた答えの全体
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Told {
    pub condition: Condition,
    /// 答えに値がなければ `None`
    pub value: Option<Scope>,
    /// 引用と抜粋を照らす、原本の文。読んでいなければ `None`
    pub words: Option<Words>,
}

/// 挙げられた記録を、変更の鍵を取る前に尋ねた結果
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Told(Told),
    /// 届かなかったか、答えを使えなかった
    Unread(Reason),
}

impl Answer {
    pub fn told(&self) -> Option<&Told> {
        match self {
            Self::Told(own) => Some(own),
            Self::Unread(_) => None,
        }
    }

    pub fn value(&self) -> Option<&Scope> {
        self.told()?.value.as_ref()
    }

    /// 新しく挙げるときに、断る理由。`known` は、値を覚えているか。`proof` は、根拠か引用か。本文の元なら、失われた記録でも、値が
    /// 分かれば受ける
    pub fn refused(&self, version: Option<u64>, known: bool, proof: bool) -> Option<Reason> {
        let own = match self {
            Self::Unread(why) => return (!known).then_some(*why),
            Self::Told(own) => own,
        };
        if own.condition.status == Status::Missing {
            return Some(Reason::MissingRecord);
        }
        let lost = own.condition.still(version) == Still::Missing;
        let known = known || own.value.is_some();
        (lost && proof || !known).then_some(Reason::RecordLost)
    }
}
