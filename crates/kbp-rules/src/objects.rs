//! 対象の指し方。`<種類>/<ID>` に、版かTurnを付ける。文章、変化、返事、公開範囲の値で共に使う。

use core::fmt;

use crate::ids::Ulid;
use crate::names::names;

names! {
    /// 対象の種類。足すときは、ここと [`Kind::part`] だけを直す
    Kind {
        /// 担当。値を持たない
        Actor = "actor",
        /// 操作。値を持たない。発端の中の文字の持ち主になる
        Operation = "operation",
        Knowledge = "kbp:knowledge",
        Proposal = "kbp:proposal",
        /// 台帳の資料
        Source = "kbp:source",
        Entry = "kbp:entry",
        /// 照合例
        Example = "kbp:example",
        /// 対象とは別の値を持つ文章。補足や理由
        Text = "kbp:text",
        WmhProject = "wmh:project",
        WmhGoal = "wmh:goal",
        WmhQuestion = "wmh:question",
        WmhTask = "wmh:task",
        WmhRun = "wmh:run",
        WmhReport = "wmh:report",
        WmhArtifact = "wmh:artifact",
        WmhDoc = "wmh:doc",
        Message = "acz:message",
        /// 会話の、Turn一つ
        Turn = "acz:thread",
        /// Gitかフォルダの文書。IDは、取り込み元の側で付ける
        Document = "document",
        /// 取り込み元。値は、登録の行が持つ
        Collection = "collection",
    }
}

impl Kind {
    /// IDの後に付ける番号の書き方。版かTurnごとに分かれない種類なら `None`。
    /// 相手の記録の値は、版によらず一つなので、版を付けない
    fn part(self) -> Option<&'static str> {
        match self {
            Self::Knowledge | Self::Proposal | Self::Source => Some("@"),
            Self::Turn => Some("#turn="),
            _ => None,
        }
    }

    /// KBPの中のもので、公開範囲の値を持つか。DBの表も、同じ見分け方をする
    pub fn is_own(self) -> bool {
        self.name().starts_with("kbp:")
    }

    /// 公開範囲の値を持つか
    pub fn has_value(self) -> bool {
        !matches!(self, Self::Actor | Self::Operation | Self::Collection)
    }

    /// 相手の製品の記録で、控えから戻ると世代が変わるか。Gitとフォルダの文書には、世代がない
    pub fn has_generation(self) -> bool {
        self.name().starts_with("wmh:") || self.name().starts_with("acz:")
    }
}

/// 版、Turn、更新番号の、最も大きい値。JSONの整数として、どの言語でも正しく読める範囲
pub const LARGEST: u64 = (1 << 53) - 1;

/// 対象
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Obj {
    kind: Kind,
    id: Ulid,
    part: Option<u64>,
}

impl Obj {
    /// `part` は、版かTurn。種類に合わないか、大きすぎれば `None`
    pub fn new(kind: Kind, id: Ulid, part: Option<u64>) -> Option<Self> {
        let fits = part.is_some() == kind.part().is_some()
            && part.is_none_or(|own| (1..=LARGEST).contains(&own));
        fits.then_some(Self { kind, id, part })
    }

    pub fn actor(id: Ulid) -> Self {
        Self::whole(Kind::Actor, id)
    }

    pub fn operation(id: Ulid) -> Self {
        Self::whole(Kind::Operation, id)
    }

    pub fn entry(id: Ulid) -> Self {
        Self::whole(Kind::Entry, id)
    }

    pub fn collection(id: Ulid) -> Self {
        Self::whole(Kind::Collection, id)
    }

    /// 別の値を持つ文章
    pub fn text(id: Ulid) -> Self {
        Self::whole(Kind::Text, id)
    }

    /// 版かTurnごとに分かれない種類のもの
    fn whole(kind: Kind, id: Ulid) -> Self {
        let part = None;
        Self { kind, id, part }
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn id(&self) -> Ulid {
        self.id
    }

    /// 版かTurn
    pub fn part(&self) -> Option<u64> {
        self.part
    }

    /// 決まった書き方でなければ `None`
    pub fn parse(text: &str) -> Option<Self> {
        let (kind, rest) = text.split_once('/')?;
        let (id, end) = rest.split_at_checked(26)?;
        let kind = Kind::from_name(kind)?;
        let part = match kind.part() {
            Some(mark) => Some(number(end.strip_prefix(mark)?)?),
            None if end.is_empty() => None,
            None => return None,
        };
        Self::new(kind, Ulid::parse(id)?, part)
    }
}

/// 1から始まる番号。前に0や符号を付けたものと、大きすぎるものは受けない
pub(crate) fn number(text: &str) -> Option<u64> {
    let plain = text.bytes().all(|b| b.is_ascii_digit()) && !text.starts_with('0');
    plain.then(|| text.parse().ok().filter(|own| *own <= LARGEST))?
}

impl fmt::Display for Obj {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.kind.name(), self.id)?;
        match (self.kind.part(), self.part) {
            (Some(mark), Some(part)) => write!(f, "{mark}{part}"),
            _ => Ok(()),
        }
    }
}

impl fmt::Debug for Obj {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
