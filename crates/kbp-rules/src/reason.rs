//! 断る理由。渡された値も、読む相手に送れない文章も持たない（KBP-11）。

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::change::Field;
use crate::names::names;
use crate::objects::Obj;
use crate::visibility::Ai;

names! {
    /// 断る理由の記号（約束1章）
    Code {
        InvalidInput = "invalid_input",
        NotFound = "not_found",
        Withheld = "withheld",
        NotPermitted = "not_permitted",
        NeedsPerson = "needs_person",
        Blocked = "blocked",
        Conflict = "conflict",
        OpMismatch = "op_mismatch",
        Resync = "resync",
        Unavailable = "unavailable",
        /// この版では扱えない
        Unsupported = "unsupported",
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
    BadSource,
    /// 発端のファイルを読めない
    SourceUnreadable,
    MissingBody,
    /// 本文か、参照の件数が、上限を超える
    TooLarge,
    /// 指す中身が後から変わるか、形の分からない参照を、本文の元にした
    BadBasis,
    /// 資料の項目が空か、長すぎるか、1行ではない
    BadMaterial,
    ArchiveFixed,
    CopiesRefused,
    /// 資料の目次かファイルが多すぎる
    TooManyParts,
    /// 場所に、利用者のフォルダの絶対パスがある
    HomePath,
    NoMaterial,
    /// 見ていた版が、今の版ではない
    MaterialChanged,
    /// 緩い値で資料を改訂するか、知識のほかを緩められるのは、人だけ
    LoosenNeedsPerson,
    /// 同じく、知識を緩めようとした。変更案なら出せる
    AskToLoosen,
    /// 人が、変更案によらずに知識を緩めようとした
    LoosenKnowledge,
    /// 緩める変更案の値に、今より厳しい所がある
    NotLooser,
    /// 緩める変更案の、緩む所が、もうない
    NothingToLoosen,
    /// 同じく、外部へ公開できる範囲が、書いたときより厳しくなっている
    ExternalTightened,
    /// 緩める変更案を、本人でない担当が採用するか、代わりに記録しようとした
    ScopeNeedsPerson,
    /// 「元に戻す」変更案を、エージェントが差し戻すか、却下するか、直そうとした
    RestoringNeedsPerson,
    /// 「元に戻す」変更案を、人が差し戻すか、直そうとしたか、だれかが取り下げようとした
    RestoringStays,
    /// 知識の必須の項目がない。どれかは [`Reject::missing`]
    Lacking,
    /// 知識か根拠の文章が空か、長すぎるか、1行ではない
    BadKnowledge,
    BadWorks,
    TooManyItems,
    /// コミットの全体を指す参照を、原文と照合した根拠にした
    WholeCommit,
    EvidenceRepeated,
    /// 自分自身への関係か、もうある関係
    BadRelation,
    /// 有効性と置き換え先が合わない
    BadState,
    NoKnowledge,
    NoEvidence,
    NoRelation,
    NoExample,
    /// 同じ文の照合例が、もうあるか、一緒に足されている
    ExampleRepeated,
    /// 方法の、出るべき例か出るべきでない例を、すべて外そうとした
    LastExample,
    /// 照合例のない知見を、方法に変えようとした。どちらの側がないかは [`Reject::missing`]
    NoExamples,
    /// 採用で、通っていた照合例か、作る知識の照合例が外れる
    ExamplesFall,
    /// 同じく、読む相手に送れない例もある
    HiddenExamplesFall,
    /// もう使用済みか、不要にした投入を、不要にしようとした
    EntryHandled,
    /// 変更案に挙げた参照が、読む相手に送れない
    RefWithheld,
    /// 同じく、ないか、失われた
    RefMissing,
    /// 対象か置き換える知識の、見ていた版が、今の版ではない
    KnowledgeChanged,
    /// 有効でない知識を、改訂、廃止、置き換えようとした
    NotCurrent,
    NoChange,
    /// 場面か確認範囲に、見出しの行がある
    HeadingInText,
    /// `topics` にない語に、同義語を足そうとした
    NotTopic,
    /// 足す同義語が、ほかの対象の語の同義語か名前と同じ
    SynonymTaken,
    /// `topics` に、ほかの対象の語の同義語を書いた
    TopicTaken,
    /// 同じ二つが、出すときには見えず、採用のときに見えた
    WordsMoved,
    /// 使っている知識のない対象の語の、同義語を変えようとした
    TopicUnused,
    /// 外す語が、辞書にない
    WordMissing,
    /// 対象の語の名前そのものを、外そうとした
    TopicName,
    /// 同じ語が、同じ作業の種類にもうあるか、同じ変更案の中に二度ある
    WordRepeated,
    /// 外す語か、対象の語を使う知識が、採用のときにはない
    WordsGone,
    /// `[Quote]` の後が、決まった書き方でない
    QuoteForm,
    /// 引用した参照を、本文の元にも根拠にも挙げていない
    QuoteNotCited,
    /// 引用文か抜粋が、示した箇所にない
    QuoteUnlike,
    /// 関係の項目で、置き換えを足すか外そうとした
    UseReplaces,
    Cycle,
    NoProposal,
    /// 見ていた版が、今の版ではない
    ProposalChanged,
    /// 採用、却下、取り下げの後
    ProposalFinished,
    /// 差し戻しの後で、直した版がまだない
    ProposalReturned,
    /// 出した後に知識が変わり、そのままでは採用できない
    KnowledgeMoved,
    /// 出した後に原本が変わり、引用か抜粋が、示した箇所にない
    QuoteMoved,
    /// 出した後に、知識に入る文章が消去された
    TextErased,
    /// 自動処理の担当が、採否を決めようとした
    AutomationJudges,
    /// 人が、`--for human` を付けずに、採否を決めようとした
    JudgeAsPerson,
    /// エージェントが、自分が版を書いた変更案を、採用しようとした
    OwnProposal,
    /// 同じく、差し戻すか却下しようとした
    OwnJudged,
    /// エージェントが、人が書いた変更案を却下しようとした
    PersonsProposal,
    ImpactNeedsPerson,
    /// 矛盾の決着か、送れないものにも関わること。訳は示さない
    PersonDecides,
    /// 人か自動処理の担当が、代わりに記録しようとした
    ProxyByOther,
    /// 人でない担当の判断を、代わりに記録しようとした
    ProxyForAgent,
    /// 代理の記録に、発端がない
    ProxyWithoutSource,
    /// 判断を伴わない操作に、判断した人が渡された
    NothingDecided,
    /// 本人として行う人でない担当が、代理の記録を確かめようとした
    ReviewNeedsPerson,
    /// 判断したとされた人でない人が、同じことをしようとした
    ReviewByOther,
    /// 代理の記録がない。本人が決めた判断も含む
    NoRecord,
    AlreadyReviewed,
    /// 担当が付けた印が、まだある
    MarkHeld,
    /// 消す印がない
    NoMark,
    /// 取り消しを、ほかの記録と一緒に出した
    CancelAlone,
    /// 同じ記録を、一緒に出した
    RecordRepeated,
    NotAuthor,
    /// 種類か対象の知識を変えて直そうとした
    OtherTarget,
    SecretFound,
    /// 会話の値のファイルを読めない
    ConversationUnreadable,
    /// `init` に、操作する人を渡した
    InitTakesNoActor,
    OtherActor,
    OtherReader,
    ReaderNotAllowed,
    PersonByEnvironment,
    PersonFromAgent,
    NeedsPerson,
    ThreadOnlyCaptures,
    NotConnected,
    NameAfterConnect,
    FirstLinkNotSelf,
    AutomationAlreadySet,
    /// WMHにつないでいないので、付け替える自動処理の担当がない
    NoAutomation,
    NotAdmin,
    NotFound,
    AlreadyAdded,
    AlreadyLinked,
    KindDiffers,
    /// 初めの人が人でないか、自動処理の担当が自動処理でない
    WrongKind,
    KindUnknown,
    /// 同じく、WMHとの約束の版が合わない。古い方を更新するまで、送り直しても通らない
    WmhOutdated,
    KbpOutdated,
    /// 操作する人が、WMHで活動を終えている
    ActorRetired,
    /// 渡された自動処理の担当では、WMHを読めない
    CannotReadWmh,
    /// 元にした資料の値を知らない
    SourceUnknown,
    /// 同じく、値を読む所がまだない
    WmhUnread,
    AczUnread,
    /// 相手の製品に、その記録か版がない
    MissingRecord,
    /// 記録か、その実体が失われている。本文の元には、値が分かれば挙げられる
    RecordLost,
    /// 初めて使う記録の値を、尋ねられない
    RecordUnread,
    /// 同じく、約束の版が合わない。古い方を更新するまで、送り直しても通らない
    RecordOutdated,
    TurnOutdated,
    RecordKbpOutdated,
    /// 会話の範囲が長すぎる
    TooManyTurns,
    /// 登録していないか、外したリポジトリの文書
    NotCollected,
    /// コミットか、その中のファイルがない
    NoDocument,
    /// 短いコミットの番号を、全体の番号に直せない
    ShortCommit,
    AmbiguousCommit,
    /// 採用する変更案に、まだ確かめられない文書がある
    DocumentUnread,
    /// Markdownでないファイルを、見出しで指した
    NotMarkdown,
    /// 登録した場所が、別のリポジトリになっている
    RepositoryReplaced,
    /// 登録に、消した跡がある
    CollectionErased,
    OpMismatch,
    Resync,
    /// 使ってよい番号の上限に届き、控えの場所の記録を書けないので、伸ばせない
    NumbersRunOut,
    /// 控えをほかの場所へ写すのは、人だけ
    CopyNeedsPerson,
    /// 全部を書き出すのは、人だけ
    ExportNeedsPerson,
    RedactNeedsPerson,
    /// 短い文字列を、件数を確かめずに消そうとしたか、件数が違う
    CountNeeded,
    /// 消す理由に、消すものが入っている
    ReasonHoldsIt,
    /// 消す操作の発端に、消すものが入っている
    SourceHoldsIt,
    /// 済んだ消去の送り直しなのに、同じものが今もある
    WrittenAgain,
    /// 操作する人自身の、結んでいない名前に当たった
    OwnNameHit,
    /// 消すと、写しの形が崩れる
    CannotRedact,
    /// 指された版に、消す本文がない
    NothingToRedact,
    /// 書き出す先に使えない
    BadFile,
    /// 書き出す先に、もうファイルがある
    FileTaken,
    /// 控えを写す先に使えない
    BadPlace,
    BackupNotFound,
    /// 控えの後の記録を読めないので、一緒に写せない
    RecordNotCopied,
    /// 前の写しか書き出しが途中で止まったか、ファイルが、書いたときのままそろっていない
    CopyIncomplete,
    /// 控えから戻すのは、人だけ
    RestoreNeedsPerson,
    /// 操作する人が、控えの中にいない
    RestorerNotInBackup,
    BackupBroken,
    /// 控えの後に厳しくしたことと消したことを、当て直せない
    CannotReapply,
    /// PCの時刻が、控えを作った時刻より前
    ClockBehind,
    /// 控えの後の記録に書けない
    RestoreNotNoted,
    /// この操作で前に戻し終え、その後に別の操作をしたかもしれない
    MayBeRestored,
    /// DBがないのに、控えの場所に何かある
    BackupsLeft,
    /// 取り込み元の名前、場所、枝の書き方が違う
    BadCollection,
    BadPattern,
    RuleCount,
    /// 取り込み元の公開範囲がない
    ScopeNotGiven,
    NoCollection,
    AlreadyCollected,
    CollectionNameTaken,
    AlreadyFrozen,
    NotFrozen,
    /// 場所と枝を調べた後に、ほかの操作で登録が変わった
    CollectionMoved,
    /// 変えた後の場所と枝が、登録したものと別のリポジトリ
    OtherRepository,
    GitMissing,
    NotRepository,
    NoCommit,
    NoBranch,
    ManyRoots,
    ShallowClone,
    GitTimedOut,
    GitBroken,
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
            Self::BadSource => (InvalidInput, None, "発端の書き方が違う"),
            Self::SourceUnreadable => (Unavailable, None, "発端のファイルを読めない"),
            Self::MissingBody => (InvalidInput, None, "本文がない"),
            Self::TooLarge => (
                InvalidInput,
                None,
                "大きすぎる。本文は32KBまで、refs と basis は50件ずつまで",
            ),
            Self::BadBasis => (
                InvalidInput,
                None,
                "本文の元に使えない参照がある。版、会話のTurn、Gitのコミットまで書く",
            ),
            Self::BadMaterial => (
                InvalidInput,
                None,
                "項目が空か、長さか書き方が合わない。題は120字、要点は240字、注意は4KB、ほかは2,000字まで。注意のほかは1行で書く",
            ),
            Self::TooManyParts => (InvalidInput, None, "目次とファイルは、500件ずつまで"),
            Self::ArchiveFixed => (
                InvalidInput,
                None,
                "写し（archive）は archive add で入れる。source add と source version では、作れず、直せない",
            ),
            Self::CopiesRefused => (InvalidInput, None, "写しを入れられない。何も入れていない"),
            Self::HomePath => (
                InvalidInput,
                None,
                "このPCの利用者のフォルダの絶対パスがある。<home> に置き換えて書く",
            ),
            Self::NoMaterial => (NotFound, None, "その資料はない"),
            Self::MaterialChanged => (
                Conflict,
                None,
                "渡された版は、今の版ではない。読み直してください",
            ),
            Self::LoosenNeedsPerson => (
                NeedsPerson,
                Some(7),
                "公開範囲を緩められるのは、人が本人として行うときだけ",
            ),
            Self::AskToLoosen => (
                NeedsPerson,
                Some(7),
                "公開範囲を緩められるのは、人が本人として行うときだけ。変更案で尋ねる",
            ),
            Self::LoosenKnowledge => (
                Blocked,
                Some(7),
                "知識の公開範囲を緩めるときは、変更案で理由を残す",
            ),
            Self::NotLooser => (
                InvalidInput,
                None,
                "今より厳しい所のある値は、変更案にできない。厳しくするのは visibility で行う",
            ),
            Self::NothingToLoosen => (
                Blocked,
                Some(7),
                "緩む所が、もうない。書いたときに不可だったものは、もう可になっている",
            ),
            Self::ExternalTightened => (
                Blocked,
                Some(7),
                "外部へ公開できる範囲が、変更案を出した後に、もっと厳しくなっているので、緩められない。今の値に合わせて直してください",
            ),
            Self::ScopeNeedsPerson => (
                NeedsPerson,
                Some(7),
                "公開範囲を緩める変更は、利用者が画面かコマンドで決める。代わりには記録できない",
            ),
            Self::RestoringNeedsPerson => (
                NeedsPerson,
                Some(7),
                "伏せられた知識を元に戻すかは、人が本人として決める。エージェントは、差し戻し、却下、直し、取り下げのどれもできず、代わりにも記録できない",
            ),
            Self::RestoringStays => (
                Blocked,
                Some(7),
                "伏せられた知識を元に戻すかを尋ねる変更案は、KBPが今の状態に合わせるので、差し戻し、直し、取り下げはできない。戻すなら採用し、伏せたままにするなら却下する",
            ),
            Self::Lacking => (InvalidInput, None, "必須の項目がない"),
            Self::BadKnowledge => (
                InvalidInput,
                None,
                "文章が空か、長さか書き方が合わない。題は120字、要点、場面、環境は240字、例外は500字、語は80字までの1行。本文は32KB、確認範囲は2,000字、補足と理由は1,000字、抜粋は600字まで",
            ),
            Self::BadWorks => (InvalidInput, None, "作業の種類は、重ねずに5つまで"),
            Self::TooManyItems => (
                InvalidInput,
                None,
                "件数が多すぎる。例外、語、出るべき例、出るべきでない例は20ずつ、根拠、関係、本文の元は、一度に50件ずつまで",
            ),
            Self::WholeCommit => (
                InvalidInput,
                None,
                "コミットの全体を指す参照には該当箇所がないので、原文と照合した根拠にも、引用や抜粋にもできない",
            ),
            Self::EvidenceRepeated => (InvalidInput, None, "同じ参照と役割の根拠が、もうある"),
            Self::BadRelation => (
                InvalidInput,
                None,
                "同じ種類と相手の関係がもうあるか、自分自身への関係",
            ),
            Self::BadState => (InvalidInput, None, "有効性と置き換え先が合わない"),
            Self::NoKnowledge => (NotFound, None, "その知識はない"),
            Self::NoEvidence => (NotFound, None, "その根拠はないか、もう取り消してある"),
            Self::NoRelation => (NotFound, None, "その関係はないか、もう外してある"),
            Self::NoExample => (NotFound, None, "その照合例はないか、もう外してある"),
            Self::ExampleRepeated => (InvalidInput, None, "同じ文の照合例が、もうある"),
            Self::LastExample => (
                InvalidInput,
                None,
                "方法には、出るべき作業と出るべきでない作業の例を、一つずつは残す",
            ),
            Self::NoExamples => (
                InvalidInput,
                None,
                "知見を方法に変えるには、照合例が要る。先に、出るべき作業と出るべきでない作業の例を足す",
            ),
            Self::ExamplesFall | Self::HiddenExamplesFall => {
                (Blocked, Some(14), "この変更で、照合例が外れる")
            }
            Self::EntryHandled => (
                Blocked,
                Some(3),
                "もう変更案に使ったか、不要にした投入がある",
            ),
            Self::RefWithheld => (Withheld, Some(11), "読む相手に送れないものを指している"),
            Self::RefMissing => (NotFound, None, "指しているものがないか、失われた"),
            Self::KnowledgeChanged => (
                Conflict,
                Some(3),
                "見ていた後に、知識が改訂されている。今の版に合わせて直してください",
            ),
            Self::NotCurrent => (
                Blocked,
                Some(3),
                "有効な知識ではないので、改訂、廃止、置き換え、公開範囲の変更はできない",
            ),
            Self::NoChange => (InvalidInput, None, "変わる所がない"),
            Self::HeadingInText => (
                InvalidInput,
                None,
                "場面と確認範囲には、`## ` で始まる行を書けない",
            ),
            Self::NotTopic => (
                InvalidInput,
                None,
                "同義語を足せるのは、この変更案の topics に書いた語だけ",
            ),
            Self::SynonymTaken => (
                InvalidInput,
                None,
                "一つの同義語は、一つの対象の語だけに結ぶ。もう、ほかの対象の語の同義語か名前になっている",
            ),
            Self::TopicTaken => (
                InvalidInput,
                None,
                "ほかの対象の語の同義語は、topics に書けない。結ばれている対象の語を書く",
            ),
            Self::WordsMoved => (
                Conflict,
                None,
                "変更案の対象の語か同義語が、出したときには見えなかった、ほかの対象の語と重なっている。今の状態に合わせて直してください",
            ),
            Self::TopicUnused => (NotFound, None, "その対象の語を使っている、有効な知識がない"),
            Self::WordMissing => (
                NotFound,
                None,
                "外す語が、その対象の語か作業の種類に結ばれていない",
            ),
            Self::TopicName => (
                InvalidInput,
                None,
                "対象の語の名前そのものは、知識の topics なので、ここでは外せない。その語を使う知識を改訂する",
            ),
            Self::WordRepeated => (
                InvalidInput,
                None,
                "同じ語が、同じ作業の種類にもうあるか、この変更案の中に二度ある",
            ),
            Self::WordsGone => (
                Conflict,
                None,
                "外す語が、もう結ばれていないか、対象の語を使っている知識が、もうない。今の状態に合わせて直してください",
            ),
            Self::QuoteForm => (
                InvalidInput,
                None,
                "引用の書き方が違う。`[Quote] 「引用文」（参照）` と書く",
            ),
            Self::QuoteNotCited => (
                InvalidInput,
                Some(8),
                "引用した参照を、同じ変更案の basis か evidence にも挙げる。会話では、引用したTurnのすべてを挙げる",
            ),
            Self::QuoteUnlike => (
                InvalidInput,
                None,
                "引用文か抜粋が、示した箇所にそのままない",
            ),
            Self::UseReplaces => (
                InvalidInput,
                None,
                "置き換えは、関係の項目ではなく、replaces か replaced_by で書く",
            ),
            Self::Cycle => (Blocked, Some(16), "関係が循環する"),
            Self::NoProposal => (NotFound, None, "その変更案はない"),
            Self::ProposalChanged => (
                Conflict,
                Some(3),
                "見ていた後に、変更案が変わっている。読み直してください",
            ),
            Self::ProposalFinished => (Blocked, Some(3), "もう終わった変更案"),
            Self::ProposalReturned => (
                Blocked,
                Some(3),
                "差し戻された変更案。直した版が出てから決める",
            ),
            Self::KnowledgeMoved => (
                Conflict,
                Some(3),
                "変更案を出した後に、知識が変わっている。今の状態に合わせて直してください",
            ),
            Self::QuoteMoved => (
                Conflict,
                Some(3),
                "引用文か抜粋が、今の原本の、示した箇所にない。今の原本に合わせて直してください",
            ),
            Self::TextErased => (
                Conflict,
                Some(3),
                "変更案の文章が消去されている。消した所を直してください",
            ),
            Self::AutomationJudges => (NotPermitted, None, "自動処理の担当は、採否を決められない"),
            Self::JudgeAsPerson => (
                NeedsPerson,
                Some(7),
                "人の判断は、本人として行うとき（--for human）だけ受ける",
            ),
            Self::OwnProposal => (NotPermitted, Some(6), "自分が書いた変更案は採用できない"),
            Self::OwnJudged => (
                NotPermitted,
                Some(6),
                "自分が書いた変更案は、差し戻しも却下もできない。やめるなら取り下げる",
            ),
            Self::PersonsProposal => (
                NotPermitted,
                Some(7),
                "人が書いた変更案は却下できない。差し戻しはできる",
            ),
            Self::ImpactNeedsPerson => (
                NeedsPerson,
                Some(7),
                "影響が「大」の知識を弱める変更（廃止、置き換え、例外、語、出るべき例を減らすこと、影響の引き下げ）は、人が本人として決める",
            ),
            Self::PersonDecides => (NeedsPerson, Some(7), "この変更案は、人が本人として決める"),
            Self::ProxyByOther => (
                NotPermitted,
                Some(31),
                "代わりに記録できるのは、エージェントだけ。人は、本人として決める",
            ),
            Self::ProxyForAgent => (
                NotPermitted,
                Some(31),
                "エージェントと自動処理の判断は、代わりに記録できない。人の判断だけを記録できる",
            ),
            Self::ProxyWithoutSource => (
                InvalidInput,
                Some(31),
                "代わりに記録するときは、判断した人の発言を示す参照が、発端に要る",
            ),
            Self::NothingDecided => (
                InvalidInput,
                None,
                "判断を伴わない操作なので、判断した人（--decided-by）は付けられない",
            ),
            Self::ReviewByOther => (
                NotPermitted,
                Some(31),
                "代理の記録を確かめられるのは、判断したとされた本人だけ",
            ),
            Self::ReviewNeedsPerson => (
                NeedsPerson,
                Some(31),
                "代理の記録を確かめられるのは、判断したとされた本人が、本人として行うときだけ",
            ),
            Self::NoRecord => (NotFound, None, "その代理の記録はない"),
            Self::AlreadyReviewed => (Blocked, Some(31), "もう確かめた代理の記録がある"),
            Self::MarkHeld => (
                Blocked,
                Some(3),
                "消していない manual の印が、もうある。直したら、mark clear で消してから付け直す",
            ),
            Self::NoMark => (NotFound, None, "その種類の、消していない印はない"),
            Self::CancelAlone => (
                InvalidInput,
                None,
                "取り消しは1件ずつ行う。認める記録とも、一緒には出せない",
            ),
            Self::RecordRepeated => (InvalidInput, None, "同じ記録が二度ある"),
            Self::NotAuthor => (
                NotPermitted,
                None,
                "取り下げられるのは、その変更案を書いた担当か、人だけ",
            ),
            Self::OtherTarget => (
                InvalidInput,
                None,
                "直すときに、種類と対象の知識は変えられない。別の変更案にする",
            ),
            Self::SecretFound => (
                Blocked,
                Some(30),
                "鍵の形をした文字列がある。消すか、秘密ではないと確かめてください",
            ),
            Self::ConversationUnreadable => (Unavailable, Some(29), "会話の値のファイルを読めない"),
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
            Self::PersonFromAgent => (
                NeedsPerson,
                None,
                "環境変数の読む相手が人でないので、人を名乗って変更できない。エージェントとして名乗り、人の判断は代わりに記録する",
            ),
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
            Self::NoAutomation => (
                Blocked,
                Some(42),
                "WMHにつないでいないので、付け替える自動処理の担当がない",
            ),
            Self::NotAdmin => (NotPermitted, Some(42), "WMHの今の管理者だけができる"),
            Self::NotFound => (NotFound, None, "その担当はいない"),
            Self::AlreadyAdded => (Blocked, Some(40), "同じ担当がもういる"),
            Self::AlreadyLinked => (Blocked, Some(40), "どちらかが、もう結ばれている"),
            Self::KindDiffers => (Blocked, Some(40), "人、エージェント、自動処理の種別が違う"),
            Self::WrongKind => (InvalidInput, None, "担当の種別が、求められたものと違う"),
            Self::KindUnknown => (Unavailable, None, "担当の種別を、WMHで確かめられない"),
            Self::WmhOutdated => (
                Unsupported,
                None,
                "WMHと約束の版が合わないので、担当を確かめられない。WMH を更新する",
            ),
            Self::KbpOutdated => (
                Unsupported,
                None,
                "WMHと約束の版が合わないので、担当を確かめられない。KBP を更新する",
            ),
            Self::ActorRetired => (NotPermitted, None, "活動を終えた担当は、変更できない"),
            Self::CannotReadWmh => (
                InvalidInput,
                None,
                "渡された自動処理の担当では、WMHを読めない。活動中の、自動処理の担当を渡す",
            ),
            Self::SourceUnknown => (
                Unavailable,
                Some(8),
                "元にした資料の公開範囲を確かめられないので、書けない",
            ),
            Self::WmhUnread => (
                Unsupported,
                None,
                "WMHにつないでいない領域では、WMHの記録の公開範囲を読めないので、元にも根拠にも挙げられない",
            ),
            Self::MissingRecord => (NotFound, None, "挙げられた記録か、その版が、元の製品にない"),
            Self::RecordLost => (
                NotFound,
                None,
                "挙げられた記録の中身が、元の製品で失われているので、根拠にも引用にも挙げられない",
            ),
            Self::RecordUnread => (
                Unavailable,
                Some(8),
                "挙げられた記録の公開範囲を、元の製品に尋ねられず、まだ一度も確かめていない",
            ),
            Self::RecordOutdated => (
                Unsupported,
                None,
                "WMHと約束の版が合わないので、記録を確かめられない。WMH を更新する",
            ),
            Self::TurnOutdated => (
                Unsupported,
                None,
                "ACZと約束の版が合わないので、会話を確かめられない。ACZ を更新する",
            ),
            Self::RecordKbpOutdated => (
                Unsupported,
                None,
                "元の製品と約束の版が合わないので、記録を確かめられない。KBP を更新する",
            ),
            Self::TooManyTurns => (InvalidInput, None, "会話の範囲は、200 Turnまで"),
            Self::AczUnread => (
                Unsupported,
                None,
                "ACZの公開範囲を読めないので、元にも根拠にも挙げられない。読めるのは、WMHにつないだ領域で、acz の場所が分かるときの、会話のTurnだけ",
            ),
            Self::NotCollected => (
                NotFound,
                None,
                "取り込み元に登録していないリポジトリの文書は、公開範囲が決まらないので、元にも根拠にも挙げられない",
            ),
            Self::NoDocument => (
                NotFound,
                None,
                "そのコミットか、その中のファイルがない。フォルダ、リンク、サブモジュールは指せない",
            ),
            Self::ShortCommit => (
                Unavailable,
                None,
                "短いコミットの番号を、全体の番号に直せなかった。全体の番号で渡す",
            ),
            Self::AmbiguousCommit => (
                InvalidInput,
                None,
                "短いコミットの番号が、二つ以上のコミットに当たる。全体の番号で渡す",
            ),
            Self::DocumentUnread => (
                Unavailable,
                None,
                "挙げたGitの文書を、まだ確かめられない。取り込み元を読めるようにしてから、送り直す",
            ),
            Self::NotMarkdown => (
                InvalidInput,
                None,
                "見出し（#sec=）で指せるのは、Markdownのファイルだけ。行（#line=）で指す",
            ),
            Self::RepositoryReplaced => (
                Unavailable,
                None,
                "取り込み元の場所が、登録したものと別のリポジトリになっている",
            ),
            Self::CollectionErased => (
                Unavailable,
                None,
                "登録に「［消去］」がある。collection edit で直すまで、読まない",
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
            Self::RedactNeedsPerson => (
                NeedsPerson,
                Some(2),
                "本文を消せるのは、人が本人として行うときだけ",
            ),
            Self::CountNeeded => (Blocked, Some(21), "消す前に件数を確かめる"),
            Self::ReasonHoldsIt => (
                InvalidInput,
                None,
                "理由に、消すものが入っている。中身を書かずに説明してください",
            ),
            Self::SourceHoldsIt => (
                InvalidInput,
                None,
                "発端に、消すものが入っている。それを含まない発端を渡してください",
            ),
            Self::WrittenAgain => (
                OpMismatch,
                Some(5),
                "この操作IDの消去は終わっている。同じ文字列が、その後にまた書かれている。消すなら、新しい操作IDで行う",
            ),
            Self::OwnNameHit => (
                Blocked,
                Some(21),
                "操作する人自身の名前にも当たる。消すと操作できなくなるので、何も消していない。先に、WMHのActorに結ぶ",
            ),
            Self::CannotRedact => (
                Unsupported,
                None,
                "写しの形を保ったまま、消せない所に当たる。何も消していない",
            ),
            Self::NothingToRedact => (NotFound, None, "その版はないか、消す本文を持たない"),
            Self::ExportNeedsPerson => (
                NeedsPerson,
                Some(37),
                "全部の本文を書き出せるのは、人が本人として行うときだけ",
            ),
            Self::BadFile => (
                InvalidInput,
                None,
                "書き出す先は、KBPのフォルダの外の、今あるフォルダの中のファイルを、絶対パスで渡す",
            ),
            Self::FileTaken => (
                InvalidInput,
                None,
                "書き出す先に、もうファイルか書きかけがある。上書きはしない",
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
                "前に頼んだファイルが、途中で止まったか、そのときのままではない。残ったファイルを確かめて消し、新しい操作IDでやり直す",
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
            Self::ClockBehind => (
                Unavailable,
                Some(33),
                "PCの時刻が、控えを作った時刻より前なので、使ってよい番号を決められず、戻さない。PCの時計を確かめてから送り直す",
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
            Self::BadCollection => (
                InvalidInput,
                None,
                "取り込み元の項目の書き方が違う。どれも1行で、前後に空白を置けない。名前は80字、枝は200字、場所は1,000字まで",
            ),
            Self::BadPattern => (
                InvalidInput,
                None,
                "型の書き方が違う。リポジトリの根元からのパスを `/` で区切り、200字までで書く。`**` は、区切りの間に一つだけで書く。`..`、絶対パス、`\\` は使えない",
            ),
            Self::RuleCount => (InvalidInput, None, "型は、1個から50個まで"),
            Self::ScopeNotGiven => (
                InvalidInput,
                Some(19),
                "取り込み元の公開範囲を決めていない。決まった値はないので、必ず渡す",
            ),
            Self::NoCollection => (NotFound, None, "その名前の取り込み元はない"),
            Self::AlreadyCollected => (
                Blocked,
                Some(41),
                "同じリポジトリが、もう登録してある。複製とworktreeも、同じリポジトリとみなす",
            ),
            Self::CollectionNameTaken => (Blocked, Some(41), "同じ名前の取り込み元がもうある"),
            Self::AlreadyFrozen => (Blocked, Some(41), "もう凍結の印が付いている"),
            Self::NotFrozen => (Blocked, Some(41), "凍結の印は付いていない"),
            Self::CollectionMoved => (
                Conflict,
                None,
                "調べている間に、取り込み元の登録が変わった。今の登録を見てから、送り直す",
            ),
            Self::OtherRepository => (
                Blocked,
                Some(41),
                "変えた後の場所と枝が、登録したものと別のリポジトリになる。割り当てたIDなら、同じ --repo-id を渡す",
            ),
            Self::GitMissing => (
                Unavailable,
                None,
                "git が見つからないか、起こせない。PATH に入れるか、kbp.toml の git に場所を書く",
            ),
            Self::NotRepository => (
                InvalidInput,
                None,
                "場所が、Gitのリポジトリの根元ではない。ほかの利用者が持ち主のものも、読めない",
            ),
            Self::NoCommit => (
                Blocked,
                Some(41),
                "リポジトリにコミットがないので、IDを決められない。--repo-id で割り当てる",
            ),
            Self::NoBranch => (InvalidInput, None, "その枝はない"),
            Self::ManyRoots => (
                Blocked,
                Some(41),
                "初めのコミットが二つ以上あるので、リポジトリIDを決められない。--repo-id で割り当てる",
            ),
            Self::ShallowClone => (
                Blocked,
                Some(41),
                "浅い複製で、初めのコミットが分からないので、リポジトリIDを決められない。履歴を全部取るか、--repo-id で割り当てる",
            ),
            Self::GitTimedOut => (
                Unavailable,
                None,
                "リポジトリを、時間の上限までに読み終えない",
            ),
            Self::GitBroken => (Unavailable, None, "リポジトリが壊れているか、読めない"),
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

    /// 値の分からない元を断る理由。`whose` は、参照か、対象の種類の名前。ほかの製品のものは、尋ねる先がなく、
    /// 送り直しても通らないので、分けて断る
    pub fn unknown_source(whose: &str) -> Self {
        match whose.split(':').next() {
            Some("wmh") => Self::WmhUnread,
            Some("acz") => Self::AczUnread,
            Some("git" | "document") => Self::NotCollected,
            _ => Self::SourceUnknown,
        }
    }

    /// 足りない項目の名前
    pub fn missing(self) -> Option<&'static str> {
        match self {
            Self::MissingActor => Some("as"),
            Self::MissingBody => Some("body"),
            Self::MissingAutomation => Some("automation"),
            Self::ProxyWithoutSource => Some("source"),
            Self::ScopeNotGiven => Some("ai"),
            _ => None,
        }
    }
}

/// 渡されたものの中の場所。何番目か、何行目かは、1から数える
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Body(usize),
    Refs(usize),
    Basis(usize),
    Source,
    /// 資料の項目
    Item(Field),
    /// 並びの中の項目と、何番目か
    Part(Field, usize),
    Relation(usize),
    /// 文章でない項目
    Named(&'static str),
    /// 文章でない並びと、何番目か
    Nth(&'static str, usize),
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Body(line) => write!(f, "body の{line}行目"),
            Self::Refs(at) => write!(f, "refs の{at}番目"),
            Self::Basis(at) => write!(f, "basis の{at}番目"),
            Self::Source => f.write_str("発端"),
            Self::Named(own) => f.write_str(own),
            Self::Nth(own, at) => write!(f, "{own} の{at}番目"),
            Self::Item(field) => f.write_str(field.name()),
            Self::Part(Field::Synonym, at) => write!(f, "words の同義語の{at}番目"),
            Self::Part(Field::Cut, at) => write!(f, "words の外す語の{at}番目"),
            Self::Part(field, at) => {
                let (all, own) = match field {
                    Field::FileName => ("files", " name"),
                    Field::TocHeading => ("toc", " heading"),
                    Field::TocPlace => ("toc", " place"),
                    Field::Exception => ("exceptions", ""),
                    Field::Topic => ("topics", ""),
                    Field::Cue => ("cues", ""),
                    Field::Show => ("show", ""),
                    Field::Hide => ("hide", ""),
                    Field::Reason => ("cancel_evidence", " reason"),
                    Field::Excerpt => ("evidence", " excerpt"),
                    Field::Note => ("evidence", " note"),
                    _ => ("evidence", " ref"),
                };
                let of = if own.is_empty() { "" } else { "の" };
                write!(f, "{all} の{at}番目{of}{own}")
            }
            Self::Relation(at) => write!(f, "relations の{at}番目"),
        }
    }
}

/// 断った結果。何も変えない
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reject {
    pub reason: Reason,
    /// 断る原因になった対象
    pub refs: Vec<Obj>,
    /// `refs` のうち、返事に示してよいもの。渡されたものか、読む相手に送れるものかを、保存の側が確かめて入れる（KBP-11）
    pub shown: Vec<Obj>,
    pub place: Option<Place>,
    /// 足りない項目の名前のすべて
    pub missing: Vec<&'static str>,
    /// 辞書と比べるか、照合例を試して断ったなら、分かること
    pub overlap: Option<Box<Overlap>>,
}

/// 辞書と比べるか、照合例を試して断ったことから分かること。読む相手に送れるものだけ
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Overlap {
    /// 重なる相手の、対象の語
    pub word: Option<String>,
    /// 外れる照合例を、1件ずつ示す文
    pub examples: Vec<String>,
    /// 示すときに、会話の値のファイルに書く参照と値
    pub told: Vec<(Obj, Ai)>,
}

impl From<Reason> for Reject {
    fn from(reason: Reason) -> Self {
        Self {
            reason,
            refs: Vec::new(),
            shown: Vec::new(),
            place: None,
            missing: Vec::new(),
            overlap: None,
        }
    }
}
