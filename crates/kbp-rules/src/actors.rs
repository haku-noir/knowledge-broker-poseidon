//! 操作する人と読む相手の確かめ（`docs/detail.md` の11章）と、担当の一覧。

use alloc::collections::BTreeMap;
use alloc::string::String;

use crate::change::{Change, Operation, Outcome, Request, Source};
use crate::ids::{Time, Ulid};
use crate::names::names;
use crate::reason::{Place, Reason, Reject};
use crate::secrets;
use crate::visibility::Reader;

/// 名前だけの担当の名前。1行120字までで、前後に空白がなく、制御文字がない
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name(String);

impl Name {
    pub fn new(text: &str) -> Result<Self, Reason> {
        // U+2028 と U+2029 は、制御文字ではないが、行を分ける
        let unusable = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
        let fits = (1..=120).contains(&text.chars().count())
            && text.trim() == text
            && !text.contains(unusable);
        match fits {
            true => Ok(Self(text.into())),
            false => Err(Reason::BadActor),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 名乗り。`wmh:actor/<ID>`、`name:<名前>`、`acz:thread/<ID>`
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Claim {
    Wmh(Ulid),
    Name(Name),
    Thread(Ulid),
}

impl Claim {
    pub fn parse(text: &str) -> Result<Self, Reason> {
        let id = |id| Ulid::parse(id).ok_or(Reason::BadActor);
        if let Some(name) = text.strip_prefix("name:") {
            Name::new(name).map(Self::Name)
        } else if let Some(own) = text.strip_prefix("wmh:actor/") {
            id(own).map(Self::Wmh)
        } else if let Some(own) = text.strip_prefix("acz:thread/") {
            id(own).map(Self::Thread)
        } else {
            Err(Reason::BadActor)
        }
    }
}

/// 渡された値。環境変数と引数を、別々に渡す
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Given {
    pub actor_env: Option<Claim>,
    pub actor_arg: Option<Claim>,
    pub reader_env: Option<Reader>,
    pub reader_arg: Option<Reader>,
}

/// 環境変数と引数の食い違いがないと確かめた、名乗りと読む相手
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    claim: Option<Claim>,
    by_env: bool,
    /// 環境変数で渡された読む相手。引数で狭めても、忘れない
    reader_env: Option<Reader>,
    pub reader: Reader,
}

impl Given {
    /// DBを見ずに確かめる。再送に最初の返事を返すより、先に行う（KBP-35）
    pub fn named(&self) -> Result<Named, Reason> {
        if let (Some(env), Some(arg)) = (&self.actor_env, &self.actor_arg)
            && env != arg
        {
            return Err(Reason::OtherActor);
        }
        if let (Some(env), Some(arg)) = (&self.reader_env, &self.reader_arg)
            && env != arg
            && *arg != Reader::AnyAi
        {
            return Err(Reason::OtherReader);
        }
        let reader = self.reader_arg.as_ref().or(self.reader_env.as_ref());
        Ok(Named {
            reader_env: self.reader_env.clone(),
            claim: self.actor_env.as_ref().or(self.actor_arg.as_ref()).cloned(),
            by_env: self.actor_env.is_some(),
            reader: reader.unwrap_or(&Reader::AnyAi).clone(),
        })
    }
}

impl Named {
    /// 人が本人として行う操作とみなせるか。エージェントが動かしたと分かるものは、みなさない
    pub(crate) fn may_be_person(&self) -> Result<(), Reason> {
        match self.by_env || self.is_agent() || matches!(self.reader, Reader::Provider(_)) {
            true => Err(Reason::NeedsPerson),
            false => Ok(()),
        }
    }

    /// 環境変数の読む相手から、人のほかが動かしたと分かるか。環境変数がなければ、本人の端末とみなす
    fn is_agent(&self) -> bool {
        !matches!(self.reader_env, None | Some(Reader::Human))
    }

    /// `init` で確かめること。まだ担当がいないので、名乗りは受けない
    pub fn for_init(&self) -> Result<(), Reason> {
        self.may_be_person()?;
        match (&self.claim, &self.reader) {
            (Some(_), _) => Err(Reason::InitTakesNoActor),
            (None, Reader::Index) => Err(Reason::ReaderNotAllowed),
            (None, _) => Ok(()),
        }
    }
}

names! {
    /// 種別。後から変えられない
    ActorKind {
        Person = "person",
        Agent = "agent",
        Automation = "automation",
    }
}

names! {
    /// WMHのActorの、最後に確かめた状態
    Standing {
        Active = "active",
        Retired = "retired",
        /// WMHにいない。WMHが控えから戻ると、起きることがある
        Missing = "missing",
    }
}

/// WMHにいたActor
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub kind: ActorKind,
    /// 活動を終えていないか
    pub active: bool,
    /// 管理者の印。`show` で尋ねたときだけ分かる
    pub admin: Option<bool>,
    /// 尋ねる前に覚えていた状態
    pub before: Option<(Standing, Time)>,
}

/// WMHのActorについて尋ねた答え。答えがないか、尋ねていなければ [`Reason::KindUnknown`]、約束の版が合わなければ
/// [`Reason::WmhOutdated`] か [`Reason::KbpOutdated`]、WMHにいなければ [`Reason::NotFound`]
pub type Answer = Result<Found, Reason>;

/// 答えから分かる状態。答えがなければ `None`
pub fn standing(answer: Answer) -> Option<Standing> {
    match answer {
        Ok(own) if own.active => Some(Standing::Active),
        Ok(_) => Some(Standing::Retired),
        Err(Reason::NotFound) => Some(Standing::Missing),
        Err(_) => None,
    }
}

/// 操作した人の記録。名前は入れず、名前だけの担当は、KBPが付けたIDで指す
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum By {
    Wmh(Ulid),
    Name(Ulid),
    Thread(Ulid),
}

impl By {
    pub fn id(self) -> Ulid {
        match self {
            Self::Wmh(id) | Self::Name(id) | Self::Thread(id) => id,
        }
    }
}

/// `actors` の行
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Actor {
    pub id: Ulid,
    pub kind: ActorKind,
    pub origin: Origin,
    /// 最後に確かめた状態と、その日時。WMHのActorにだけある
    pub seen: Option<(Standing, Time)>,
    /// この担当を足した操作の発端
    pub source: Option<Source>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    Wmh,
    /// KBPの中だけの名前。`name` は、消去した後は `None`。`linked` は、同じ人のWMHのActor
    Kbp {
        text: Ulid,
        name: Option<Name>,
        linked: Option<Ulid>,
    },
}

/// 確かめた、操作する人と読む相手
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    pub by: By,
    pub kind: ActorKind,
    pub named: Named,
    /// WMHで種別を確かめたが、まだ `actors` にない
    new: bool,
    /// 新しい変更をできない理由。送り直しに最初の返事を返した後で断る
    doubt: Option<Reason>,
    /// 代わりに記録するときの、判断した人。[`Actors::on_behalf`] だけが決める
    behalf: Option<By>,
}

impl Caller {
    /// 初めて来たので、`begin` がこの操作で足した、操作する人自身か
    pub(crate) fn just_added(&self, id: Ulid) -> bool {
        self.new && self.by == By::Wmh(id)
    }

    /// 代わりに記録しているなら、判断した人
    pub(crate) fn behalf(&self) -> Option<By> {
        self.behalf
    }

    /// 人が、本人として判断しているか。`--for human` まで要る
    pub fn is_person_itself(&self) -> bool {
        self.named.reader == Reader::Human && self.person().is_ok()
    }

    /// 人だけが行う操作をしてよいか
    pub fn person(&self) -> Result<(), Reason> {
        self.named.may_be_person()?;
        match self.kind {
            ActorKind::Person => Ok(()),
            _ => Err(self.doubt.unwrap_or(Reason::NeedsPerson)),
        }
    }
}

/// 担当の一覧と、WMHを読む自動処理の担当
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Actors {
    pub all: BTreeMap<Ulid, Actor>,
    pub automation: Option<Ulid>,
}

impl Actors {
    /// WMHにつないだ領域か
    pub fn connected(&self) -> bool {
        self.automation.is_some()
    }

    /// 消去した名前では引けない
    pub fn named(&self, wanted: &Name) -> Option<&Actor> {
        self.all.values().find(
            |own| matches!(&own.origin, Origin::Kbp { name: Some(name), .. } if name == wanted),
        )
    }

    /// 名前の側から見た、同じ人のWMHのActor
    pub(crate) fn linked(&self, name: Ulid) -> Option<Ulid> {
        match self.all.get(&name)?.origin {
            Origin::Kbp { linked, .. } => linked,
            Origin::Wmh => None,
        }
    }

    /// 二つの記録が、同じ人のものか（KBP-6）
    pub fn same_person(&self, a: By, b: By) -> bool {
        let settled = |by| match by {
            By::Name(id) => self.linked(id).map_or(by, By::Wmh),
            other => other,
        };
        settled(a) == settled(b)
    }

    /// 判断した人として挙げられたのが、操作する人自身か。そうなら、代理ではなく、本人の判断とする。知らない担当は、書き方が
    /// 同じときだけ、同じ人とみなす
    pub fn is_itself(&self, caller: &Claim, decided: &Claim) -> bool {
        let by = |own| self.claimed(own).map(|own| own.0);
        caller == decided
            || matches!((by(caller), by(decided)), (Ok(a), Ok(b)) if self.same_person(a, b))
    }

    /// 人だと覚えている担当か
    pub fn is_person(&self, own: &Claim) -> bool {
        matches!(self.claimed(own), Ok((_, Some(ActorKind::Person))))
    }

    /// 名乗りか、挙げられた担当と、覚えている種別。会話は、エージェントとみなす
    fn claimed(&self, own: &Claim) -> Result<(By, Option<ActorKind>), Reason> {
        Ok(match own {
            Claim::Name(name) => {
                let own = self.named(name).ok_or(Reason::NotFound)?;
                (By::Name(own.id), Some(own.kind))
            }
            Claim::Wmh(id) => (By::Wmh(*id), self.all.get(id).map(|own| own.kind)),
            Claim::Thread(id) => (By::Thread(*id), Some(ActorKind::Agent)),
        })
    }

    /// 新しい変更をできないか、判断した人にできない理由
    fn doubt(&self, by: By, checked: Answer) -> Option<Reason> {
        // つないでいない領域のWMHのActorは、確かめられても使えない
        let By::Wmh(id) = by else {
            return None;
        };
        if !self.connected() {
            return None;
        }
        let seen = self.all.get(&id).and_then(|own| own.seen);
        let last = seen.map(|own| own.0);
        // 尋ねている間に、ほかの操作が、終えたかいないと確かめた。どちらの答えが新しいかは分からない
        let late = last.is_some_and(|own| own != Standing::Active)
            && checked.is_ok_and(|own| own.before != seen);
        match standing(checked).filter(|_| !late).or(last) {
            Some(Standing::Active) => None,
            Some(Standing::Retired) => Some(Reason::ActorRetired),
            Some(Standing::Missing) => Some(Reason::NotFound),
            None => Some(checked.err().unwrap_or(Reason::KindUnknown)),
        }
    }

    /// その書き方の担当を、この領域で使えるか
    fn fits(&self, by: By) -> Result<(), Reason> {
        match by {
            By::Name(_) if self.connected() => Err(Reason::NameAfterConnect),
            By::Wmh(_) if !self.connected() => Err(Reason::NotConnected),
            _ => Ok(()),
        }
    }

    /// 人の判断を、エージェントが代わりに記録する（KBP-31）。`decided` は判断した人で、`checked` は、その人についての
    /// WMHの答え。操作する人自身（[`Self::is_itself`]）なら、呼ばない。記録する担当と、初めて知った人を足す変更を返す。[`Self::begin`] の後に行う
    pub fn on_behalf(
        &self,
        caller: &Caller,
        request: &Request,
        decided: &Claim,
        checked: Answer,
    ) -> Result<(Caller, Outcome), Reject> {
        if caller.kind != ActorKind::Agent {
            return Err(Reason::ProxyByOther.into());
        }
        let (by, known) = self.claimed(decided)?;
        // エージェントの名前は、つないだ後も、エージェントとして断る
        let kind = known.or(checked.ok().map(|own| own.kind));
        if kind.is_some_and(|own| own != ActorKind::Person) {
            return Err(Reason::ProxyForAgent.into());
        }
        self.fits(by)?;
        if let Some(reason) = self.doubt(by, checked) {
            return Err(reason.into());
        }
        // 発端は、どの参照でもよい。開けるかは確かめない
        if request.source.is_none() {
            return Err(Reason::ProxyWithoutSource.into());
        }
        let mut outcome = Outcome::default();
        if let (By::Wmh(id), None, Ok(found)) = (by, known, checked) {
            outcome.add_actor(request, Actor::from_wmh(id, found, request));
        }
        let behalf = Some(by);
        let own = caller.clone();
        Ok((Caller { behalf, ..own }, outcome))
    }

    /// 誰の変更の操作かを決める。`checked` は、名乗ったActorについての、WMHの答え。答えがなければ、覚えているもので決める。
    /// 人のほかが動かしたと分かれば、人を名乗る変更は、どれも断る
    pub fn caller(&self, named: Named, checked: Answer) -> Result<Caller, Reason> {
        self.identified(named, checked, true)
    }

    /// `changes` は、変更の操作か
    fn identified(&self, named: Named, checked: Answer, changes: bool) -> Result<Caller, Reason> {
        let claim = named.claim.as_ref().ok_or(Reason::MissingActor)?;
        let (by, known) = self.claimed(claim)?;
        let found = known.or(checked.ok().map(|own| own.kind));
        let kind = found.unwrap_or(ActorKind::Agent);
        let doubt = self.doubt(by, checked);
        let unsure = doubt.filter(|_| found.is_none());
        if named.by_env && kind == ActorKind::Person {
            return Err(Reason::PersonByEnvironment);
        }
        if changes && kind == ActorKind::Person && named.is_agent() {
            return Err(Reason::PersonFromAgent);
        }
        match (&named.reader, kind, unsure) {
            // 環境変数では人を渡せないので、種別が分かっても `human` は使えない
            (Reader::Human, _, Some(reason)) if !named.by_env => Err(reason),
            (Reader::Index, _, Some(reason)) => Err(reason),
            (Reader::Human, ActorKind::Agent | ActorKind::Automation, _)
            | (Reader::Index, ActorKind::Agent | ActorKind::Person, _) => {
                Err(Reason::ReaderNotAllowed)
            }
            _ => Ok(Caller {
                by,
                kind,
                named,
                new: known.is_none() && checked.is_ok(),
                doubt,
                behalf: None,
            }),
        }
    }

    /// 読むだけの操作の、読む相手。操作する人の指定は、`human` と `index` のときだけ要る
    pub fn reader(&self, named: Named, checked: Answer) -> Result<Reader, Reason> {
        match (&named.claim, &named.reader) {
            (None, Reader::Provider(_) | Reader::AnyAi) => Ok(named.reader),
            _ => {
                let own = self.identified(named, checked, false);
                own.map(|own| own.named.reader)
            }
        }
    }

    /// 新しい操作を始めてよいかを確かめ、初めて来たWMHのActorを足す。再送の照合の後に行う
    pub fn begin(&mut self, caller: &Caller, request: &Request) -> Result<Outcome, Reject> {
        let thread = matches!(caller.by, By::Thread(_));
        if thread && request.operation != Operation::Capture {
            return Err(Reason::ThreadOnlyCaptures.into());
        }
        self.fits(caller.by)?;
        if let Some(reason) = caller.doubt {
            return Err(reason.into());
        }
        check_source(request)?;
        let mut outcome = Outcome::default();
        if let (By::Wmh(id), true) = (caller.by, caller.new) {
            let found = Found {
                kind: caller.kind,
                active: true,
                admin: None,
                before: None,
            };
            outcome.add_actor(request, Actor::from_wmh(id, found, request));
        }
        self.apply(&outcome.changes);
        Ok(outcome)
    }

    /// 担当の変更を当てる
    pub fn apply(&mut self, changes: &[Change]) {
        for change in changes {
            match change {
                Change::Actor(own) => {
                    self.all.insert(own.id, own.clone());
                }
                Change::Automation(id) => self.automation = Some(*id),
                Change::Link { name, to } => {
                    if let Some(Origin::Kbp { linked, .. }) =
                        self.all.get_mut(name).map(|own| &mut own.origin)
                    {
                        *linked = Some(*to);
                    }
                }
                _ => {}
            }
        }
    }
}

/// 発端を読めたか、その中に、秘密らしい文字列がないか（KBP-30）
pub(crate) fn check_source(request: &Request) -> Result<(), Reject> {
    if let Some(reason) = request.source_failed {
        return Err(reason.into());
    }
    match request.source.as_ref().filter(|_| !request.secret_checked) {
        Some(own) => secrets::reference(&own.clone().map(|own| own.body), Place::Source),
        None => Ok(()),
    }
}

impl Actor {
    pub(crate) fn from_wmh(id: Ulid, found: Found, request: &Request) -> Self {
        Self {
            id,
            kind: found.kind,
            origin: Origin::Wmh,
            seen: standing(Ok(found)).map(|own| (own, request.at)),
            source: request.source.clone(),
        }
    }

    pub fn by(&self) -> By {
        match self.origin {
            Origin::Wmh => By::Wmh(self.id),
            Origin::Kbp { .. } => By::Name(self.id),
        }
    }
}
