//! 断る理由。渡された値も文章も持たない（KBP-11）。

use alloc::vec::Vec;

use crate::names::names;
use crate::objects::Obj;

names! {
    /// 断る理由の記号（約束1章）
    Code {
        InvalidInput = "invalid_input",
        NotFound = "not_found",
        NotPermitted = "not_permitted",
        NeedsPerson = "needs_person",
        Blocked = "blocked",
        OpMismatch = "op_mismatch",
        Resync = "resync",
        Unavailable = "unavailable",
    }
}

/// 理由の一覧から、`Reason` と `Reason::ALL` を作る
macro_rules! reasons {
    ($($(#[$note:meta])* $name:ident,)+) => {
        /// 断る理由。記号、決まりの番号、文、足りない項目は、これで決まる
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Reason { $($(#[$note])* $name,)+ }

        impl Reason {
            pub const ALL: &[Self] = &[$(Self::$name),+];
        }
    };
}

reasons! {
    MissingActor,
    MissingAutomation,
    /// 操作する人の書き方か、名前だけの担当の名前が使えない
    BadActor,
    /// 参照の表ができるまで扱えない形の発端
    SourceNotYet,
    /// `init` に、操作する人を渡した
    InitTakesNoActor,
    OtherActor,
    OtherReader,
    ReaderNotAllowed,
    PersonByEnvironment,
    NeedsPerson,
    ThreadOnlyCaptures,
    NotConnected,
    NameAfterConnect,
    FirstLinkNotSelf,
    AutomationAlreadySet,
    NotFound,
    AlreadyAdded,
    AlreadyLinked,
    KindDiffers,
    /// 初めの人が人でないか、自動処理の担当が自動処理でない
    WrongKind,
    KindUnknown,
    /// 元にした資料の値を知らない
    SourceUnknown,
    OpMismatch,
    Resync,
    /// 使ってよい番号の上限に届き、控えの場所の記録を書けないので、伸ばせない
    NumbersRunOut,
    /// 控えをほかの場所へ写すのは、人だけ
    CopyNeedsPerson,
    /// 控えを写す先に使えない
    BadPlace,
    BackupNotFound,
    /// 控えの後の記録を読めないので、一緒に写せない
    RecordNotCopied,
    /// 前の写しが途中で止まったか、控えと記録がそろっていない
    CopyIncomplete,
    /// 控えから戻すのは、人だけ
    RestoreNeedsPerson,
    /// 操作する人が、控えの中にいない
    RestorerNotInBackup,
    BackupBroken,
    /// 控えの後に厳しくしたことと消したことを、当て直せない
    CannotReapply,
    /// 控えの後の記録に書けない
    RestoreNotNoted,
    /// この操作で前に戻し終え、その後に別の操作をしたかもしれない
    MayBeRestored,
    /// DBがないのに、控えの場所に何かある
    BackupsLeft,
}

impl Reason {
    fn facts(self) -> (Code, Option<u8>, &'static str) {
        use Code::*;
        match self {
            Self::MissingActor => (InvalidInput, None, "操作する人の指定がない"),
            Self::MissingAutomation => (InvalidInput, None, "WMHを読む自動処理の担当の指定がない"),
            Self::BadActor => (
                InvalidInput,
                None,
                "操作する人の書き方が違う。名前は1行120字までで、前後に空白を置けない",
            ),
            Self::SourceNotYet => (
                InvalidInput,
                None,
                "この形の発端は、今は扱えない。IDと、Turnの範囲だけの参照を渡す",
            ),
            Self::InitTakesNoActor => (InvalidInput, None, "initには、操作する人を渡せない"),
            Self::OtherActor => (
                NotPermitted,
                Some(35),
                "環境変数で渡された操作する人を、引数では替えられない",
            ),
            Self::OtherReader => (
                NotPermitted,
                Some(35),
                "環境変数で渡された読む相手を、引数では替えられない",
            ),
            Self::ReaderNotAllowed => (NotPermitted, Some(11), "操作する人には使えない読む相手"),
            Self::PersonByEnvironment => (InvalidInput, None, "人は、環境変数では渡せない"),
            Self::NeedsPerson => (NeedsPerson, None, "人が本人として行うときだけできる"),
            Self::ThreadOnlyCaptures => {
                (NotPermitted, None, "担当のない会話にできるのは、投入だけ")
            }
            Self::NotConnected => (
                NotPermitted,
                None,
                "WMHにつないでいない領域では、WMHのActorを使えない",
            ),
            Self::NameAfterConnect => (
                NotPermitted,
                None,
                "WMHにつないだ領域では、名前だけの担当を使えない",
            ),
            Self::FirstLinkNotSelf => (
                NotPermitted,
                None,
                "最初に結べるのは、操作する人が自分の名前を、自分のWMHのActorに結ぶときだけ",
            ),
            Self::AutomationAlreadySet => {
                (InvalidInput, None, "自動処理の担当は、もう決まっている")
            }
            Self::NotFound => (NotFound, None, "その担当はいない"),
            Self::AlreadyAdded => (Blocked, Some(40), "同じ担当がもういる"),
            Self::AlreadyLinked => (Blocked, Some(40), "どちらかが、もう結ばれている"),
            Self::KindDiffers => (Blocked, Some(40), "人、エージェント、自動処理の種別が違う"),
            Self::WrongKind => (InvalidInput, None, "担当の種別が、求められたものと違う"),
            Self::KindUnknown => (Unavailable, None, "担当の種別を、WMHで確かめられない"),
            Self::SourceUnknown => (
                Unavailable,
                Some(8),
                "元にした資料の公開範囲を確かめられないので、書けない",
            ),
            Self::OpMismatch => (OpMismatch, Some(5), "この操作IDは、別の内容で使われている"),
            Self::Resync => (Resync, None, "渡された位置は使えない。全体を読み直す"),
            Self::NumbersRunOut => (
                Unavailable,
                Some(33),
                "控えの場所の記録を書けないまま、使ってよい番号の上限に届いた。書けるようにしてから送り直す",
            ),
            Self::CopyNeedsPerson => (
                NeedsPerson,
                Some(37),
                "控えをほかの場所へ書けるのは、人が本人として行うときだけ",
            ),
            Self::BadPlace => (
                InvalidInput,
                None,
                "控えを写す先は、KBPのフォルダの外にある、今あるフォルダの絶対パスで渡す",
            ),
            Self::BackupNotFound => (NotFound, None, "その控えはないか、開けない"),
            Self::RecordNotCopied => (
                Unavailable,
                Some(34),
                "控えの後の記録を読めず、一緒に写せないので、控えを写さない",
            ),
            Self::CopyIncomplete => (
                Unavailable,
                Some(34),
                "前の写しが途中で止まったか、控えと記録がそろっていない。残ったファイルを確かめて消し、新しい操作IDで写し直す",
            ),
            Self::RestoreNeedsPerson => (
                NeedsPerson,
                Some(34),
                "控えから戻せるのは、人が本人として行うときだけ",
            ),
            Self::RestorerNotInBackup => (
                NotPermitted,
                None,
                "操作する人の名前が、控えの中にない。控えにもいる人が戻す",
            ),
            Self::BackupBroken => (Unavailable, None, "その控えは壊れている"),
            Self::CannotReapply => (
                Blocked,
                Some(34),
                "控えの後に厳しくした公開範囲と消した本文を、当て直せない対象がある。元に戻ることを承知の上なら続けられる",
            ),
            Self::RestoreNotNoted => (
                Unavailable,
                Some(34),
                "控えの後の記録に書けないので、戻さない。書けるようにしてから送り直す",
            ),
            Self::MayBeRestored => (
                Blocked,
                Some(5),
                "この操作では、もう戻し終えたかもしれない。もう一度戻すなら、新しい操作IDで行う",
            ),
            Self::BackupsLeft => (
                Blocked,
                Some(34),
                "DBがないのに、控えの場所に控えか記録が残っている。控えから戻すか、残っているものを移してから作る",
            ),
        }
    }

    pub fn code(self) -> Code {
        self.facts().0
    }

    /// `docs/detail.md` の12章の番号
    pub fn rule(self) -> Option<u8> {
        self.facts().1
    }

    pub fn message(self) -> &'static str {
        self.facts().2
    }

    /// 足りない項目の名前
    pub fn missing(self) -> Option<&'static str> {
        match self {
            Self::MissingActor => Some("as"),
            Self::MissingAutomation => Some("automation"),
            _ => None,
        }
    }
}

/// 断った結果。何も変えない
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reject {
    pub reason: Reason,
    /// 断る原因になった対象
    pub refs: Vec<Obj>,
}

impl From<Reason> for Reject {
    fn from(reason: Reason) -> Self {
        Self {
            reason,
            refs: Vec::new(),
        }
    }
}
