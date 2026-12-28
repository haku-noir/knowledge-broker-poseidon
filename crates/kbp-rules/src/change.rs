//! 一つの変更の、頼みと結果。保存の側は、結果を順に当て、一度に確定する。

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::actors::{Actor, Answer, By, Given};
use crate::cause::Cause;
use crate::collection::Collection;
use crate::decision::Decision;
use crate::entry::Handled;
use crate::ids::{Time, Ulid};
use crate::knowledge::{Evidence, Knowledge, Relation};
use crate::mark::Mark;
use crate::material::Material;
use crate::names::names;
use crate::objects::Obj;
use crate::proposal::Version;
use crate::reason::Reason;
use crate::refs::{Ref, Role, Worded};
use crate::review::{Left, Review};
use crate::visibility::{Ai, Scope};
use crate::written::New;

names! {
    /// 変更の操作
    Operation {
        Init = "init",
        ActorAdd = "actor add",
        ActorLink = "actor link",
        ActorAutomation = "actor automation",
        Capture = "capture",
        EntryDrop = "entry drop",
        SourceAdd = "source add",
        SourceVersion = "source version",
        ArchiveAdd = "archive add",
        ProposalAdd = "proposal add",
        ProposalRevise = "proposal revise",
        ProposalWithdraw = "proposal withdraw",
        ProposalAccept = "proposal accept",
        EvidenceAdd = "evidence add",
        ExampleAdd = "example add",
        ProposalReturn = "proposal return",
        ProposalReject = "proposal reject",
        Review = "review",
        MarkAdd = "mark add",
        MarkClear = "mark clear",
        Visibility = "visibility",
        BackupCreate = "backup create",
        BackupRestore = "backup restore",
        Export = "export",
        Redact = "redact",
        CollectionAdd = "collection add",
        CollectionEdit = "collection edit",
        CollectionRemove = "collection remove",
        CollectionFreeze = "collection freeze",
    }
    /// 経路
    Channel {
        Cli = "cli",
        Screen = "screen",
    }
    /// 変化の種類
    EventKind {
        /// 担当を足した。約束の `changes` にはないので、外へは返さない
        ActorAdded = "actor_added",
        /// 担当を結んだ。同じく、外へは返さない
        ActorLinked = "actor_linked",
        /// KBPのものの公開範囲が変わった。値を書く所だけが残す。[`Change::Event`] では渡せない
        Visibility = "visibility",
        /// 変更案の状態が変わったか、直した版が出た
        State = "state",
        /// 文章を消した
        Redacted = "redacted",
    }
    /// 文章が、対象のどの項目か
    Field {
        /// 担当の名前
        Name = "name",
        /// 公開範囲を変えた理由
        Reason = "reason",
        Body = "body",
        /// 参照の中の、パス、見出し、形の分からない参照
        Reference = "reference",
        // 資料
        Title = "title",
        Summary = "summary",
        Place = "place",
        Caution = "caution",
        Terms = "terms",
        VersionCheck = "version_check",
        TocHeading = "toc_heading",
        TocPlace = "toc_place",
        FileName = "file_name",
        // 知識。題、要点、本文は、ほかの対象と同じ
        AppliesWhen = "applies_when",
        NotWhen = "not_when",
        EnvNote = "env_note",
        Exception = "exception",
        CheckedScope = "checked_scope",
        Topic = "topic",
        /// 変更案が、対象の語に足す同義語か、作業の種類に足す語
        Synonym = "synonym",
        /// 変更案が、辞書から外す語
        Cut = "cut",
        Cue = "cue",
        // 根拠
        Excerpt = "excerpt",
        Note = "note",
        // 変更案。何を変えるか、出るべき作業、出るべきでない作業の文
        About = "about",
        Show = "show",
        Hide = "hide",
        // 取り込み元。名前は `title`、場所は `place`
        Branch = "branch",
        Pattern = "pattern",
    }
    /// 返事に出す、対象の状態（`contracts/KBP-IO.md`）
    State {
        // 知識
        Current = "current",
        Superseded = "superseded",
        Retired = "retired",
        // 変更案
        Open = "open",
        Returned = "returned",
        Accepted = "accepted",
        Rejected = "rejected",
        Withdrawn = "withdrawn",
        // 投入
        Unhandled = "unhandled",
        Used = "used",
        Dropped = "dropped",
        // 資料
        Available = "available",
    }
}

/// 操作の発端
pub type Source = Ref<Worded>;

/// 変更の頼み
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub op: Ulid,
    /// 操作IDを渡されたか。渡されていなければ今作ったもので、再送ではない
    pub op_given: bool,
    pub operation: Operation,
    pub given: Given,
    /// 名乗ったのがWMHのActorなら、鍵を取る前に尋ねた、WMHの答え
    pub checked: Answer,
    pub channel: Channel,
    pub source: Option<Source>,
    /// 発端を読めなかった理由。送り直しに最初の返事を返した後で断る
    pub source_failed: Option<Reason>,
    /// `--source` を渡したときの、`KBP_SOURCE` の発端か、それを読めなかった理由。エージェントが書いたものに結ぶだけで、残さない
    pub during: Option<Result<Ref, Reason>>,
    pub at: Time,
    /// 秘密らしい文字列を、秘密ではないと確かめたか
    pub secret_checked: bool,
    /// 決めて当て、返事を作るだけで、確定しない
    pub dry_run: bool,
}

/// `texts` の行
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewText {
    pub id: Ulid,
    pub obj: Obj,
    pub field: Field,
    pub body: String,
}

/// `events` の行。操作した人、操作ID、日時は、操作のもの
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub kind: EventKind,
    pub obj: Obj,
    /// 対象の発端
    pub source: Option<Source>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Text(NewText),
    Actor(Actor),
    Link {
        name: Ulid,
        to: Ulid,
    },
    /// WMHを読む自動処理の担当を決める。これで、WMHにつないだ領域になる
    Automation(Ulid),
    /// KBPのものに、値と元を付ける。値の計算は、保存の側が、元の今の値で行う
    Create(BTreeMap<Obj, New>),
    /// KBPのものを厳しくし、元にしたすべてへ伝える。渡した値を、今の値に合わせる。伝える範囲は、
    /// 保存の側が決める。`reason` は、文章のID。相手の記録の読み直しは、ここには混ぜられない
    Tighten {
        to: BTreeMap<Obj, Scope>,
        reason: Option<Ulid>,
    },
    /// 知識と一緒に、それを作った変更案を厳しくする。直に変えたものではなく、伝わったものとして残す
    Along(BTreeMap<Obj, Scope>),
    /// KBPのものを、人が決めた値に緩める。元にしたものへは伝えない
    Loosen {
        to: BTreeMap<Obj, Scope>,
        reason: Option<Ulid>,
    },
    Event(Event),
    /// 投入の行。`body` は、文章のID
    Entry {
        id: Ulid,
        body: Ulid,
    },
    /// 投入を片付けた記録を足す。状態は、行から決まる
    Handle {
        entry: Ulid,
        how: Handled,
    },
    /// 資料の、一つの版の行。文章は、先に [`Self::Text`] で置く
    Material {
        obj: Obj,
        own: Material<Ulid>,
    },
    /// 知識の、一つの版。第1版なら、知識の行も作る。文章は、先に [`Self::Text`] で置く
    Knowledge {
        obj: Obj,
        own: Knowledge<Ulid>,
        author: By,
    },
    Evidence(Evidence),
    /// `reason` は、文章のID
    CancelEvidence {
        id: Ulid,
        reason: Ulid,
    },
    Relate {
        id: Ulid,
        knowledge: Ulid,
        kind: Relation,
        to: Obj,
        /// 取り消しで足し直したなら、外した元の関係
        copied_from: Option<Ulid>,
    },
    Unrelate(Ulid),
    /// 見直しの印を付ける。同じ種類ときっかけの印が、消されずにあれば、重ねない。反例と矛盾の印は、[`Self::Evidence`] と
    /// [`Self::Relate`] を当てる所で付くので、渡さない
    Mark {
        knowledge: Ulid,
        kind: Mark,
        /// 二つ以上なら、どれか一つを送れる相手に、一つの印として見せる
        causes: Vec<Cause>,
        /// 文章のID。値が厳しくなって付いた印にはない
        reason: Option<Ulid>,
    },
    /// 印の行を消す
    Unmark {
        knowledge: Ulid,
        rows: Vec<u64>,
        reason: Ulid,
    },
    /// 知識の有効性と、置き換え先
    Validity {
        id: Ulid,
        state: State,
        to: Option<Ulid>,
    },
    /// 変更案の、一つの版。第1版なら、変更案の行も `state` で作る。文章は、先に [`Self::Text`] で置く
    Proposal {
        own: Box<Version>,
        state: State,
    },
    /// 変更案の判断。状態も、これで変わる
    Decide(Decision),
    /// 代理の記録を確かめた結果。戻したなら、変更案の状態も、これで変わる
    Review(Review),
    /// 採用した変更案の版にある足す語を、辞書に入れる
    Teach(Obj),
    /// 採用を取り消した変更案の版が入れた語を、辞書から外す。ほかの版が入れたものは残り、もう外してあるものは、そのままにする
    Unteach(Obj),
    /// 採用した変更案の版にある外す語の結び付きを、どの版が入れたものも、すべて外す
    Unlearn(Obj),
    /// 採用を取り消した変更案の版が外した結び付きを戻す。足した採用が取り消されているものは戻さない
    Relearn(Obj),
    /// 採用した変更案の版にある照合例の文 `id` を、知識に付ける
    Exemplify {
        knowledge: Ulid,
        id: Ulid,
    },
    /// 照合例を外す
    Forget(Ulid),
    /// 外した照合例を戻す
    Recall(Ulid),
    /// 採用の取り消しで、使用済みでなくなった投入
    Reopen(Ulid),
    /// 対象が使った参照。[`Self::Create`] より先に当てる。並びの順に残す。中の文字は、先に [`Self::Text`] で置く
    Refs {
        obj: Obj,
        role: Role,
        all: Vec<Ref<Worded>>,
    },
    /// 取り込み元の登録の、新しい行。文章は、先に [`Self::Text`] で置く。`denied` は、前の行から新しく不可になった分
    Collection {
        own: Box<Collection<Ulid>>,
        denied: Scope,
    },
}

/// 返事に出す、変わった対象（約束の `data.items`）。担当では、状態、更新番号、値はない
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub obj: Obj,
    pub state: Option<State>,
    /// 更新番号。`Some` なら、保存の側が、上げた後の番号に替える
    pub rev: Option<u64>,
    /// 新しく作ったか
    pub made: bool,
    pub ai: Option<Ai>,
    /// 前の版の中身に戻したなら、写した版
    pub restored_from: Option<Obj>,
}

/// 書き手が決めた値より、厳しくしたこと
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stricter {
    /// `basis` の何番目に合わせたか。0から数える。会話の値に合わせたなら `None`
    pub basis: Option<usize>,
    /// 採用で、前の版より厳しくなったなら、作った版。`basis` は `None`
    pub made: Option<Obj>,
    /// 新しく不可になった分だけが不可で、ほかは可の値
    pub denied: Scope,
}

/// 操作の結果。`changes` は、並びの順に当てる
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub changes: Vec<Change>,
    pub items: Vec<Item>,
    pub stricter: Vec<Stricter>,
    /// 取り消しで元に戻せなかった知識か変更案と、その訳
    pub left: Vec<(Obj, Vec<Left>)>,
}

impl Outcome {
    pub(crate) fn add_actor(&mut self, request: &Request, own: Actor) {
        let event = Event {
            kind: EventKind::ActorAdded,
            obj: Obj::actor(own.id),
            source: request.source.clone(),
        };
        self.changes
            .extend([Change::Actor(own), Change::Event(event)]);
    }

    pub(crate) fn reply_actor(&mut self, id: Ulid, made: bool) {
        self.reply_whole(Obj::actor(id), made);
    }

    /// 状態、更新番号、値のない対象
    pub(crate) fn reply_whole(&mut self, obj: Obj, made: bool) {
        self.items.push(Item {
            obj,
            state: None,
            rev: None,
            made,
            ai: None,
            restored_from: None,
        });
    }
}
