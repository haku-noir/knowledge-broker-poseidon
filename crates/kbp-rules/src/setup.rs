//! 最初の人、担当を足す、担当を結ぶ。どれも、人が本人として行う。

use crate::actors::{
    Actor, ActorKind, Actors, Answer, By, Caller, Found, Name, Origin, check_source,
};
use crate::change::{Change, Event, EventKind, Field, NewText, Outcome, Request};
use crate::ids::Ulid;
use crate::objects::Obj;
use crate::reason::{Place, Reason, Reject};
use crate::secrets;

/// 渡されたWMHのActorと、WMHの答え
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Checked {
    pub id: Ulid,
    pub answer: Answer,
}

impl Checked {
    fn known(self, actors: &Actors) -> Result<ActorKind, Reason> {
        let own = actors.all.get(&self.id).map(|own| own.kind);
        own.map_or(self.answer.map(|own| own.kind), Ok)
    }

    /// これから操作する人は、活動を終えていてはいけない
    fn working(self) -> Answer {
        match self.answer? {
            own if own.active => Ok(own),
            _ => Err(Reason::ActorRetired),
        }
    }

    fn must_be(self, kind: ActorKind, actors: &Actors) -> Result<(), Reason> {
        match self.known(actors)? == kind {
            true => Ok(()),
            false => Err(Reason::WrongKind),
        }
    }
}

/// `init` の最初の人
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum First {
    /// KBPだけで使う
    Name(Name),
    /// WMHにつなぐ。`automation` は、WMHを読む自動処理の担当
    Wmh { admin: Checked, automation: Checked },
}

/// 最初の人を作る。操作する人は、その本人になる
pub fn init(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    first: &First,
) -> Result<(By, Outcome), Reject> {
    request.given.named()?.for_init()?;
    check_source(request)?;
    let mut outcome = Outcome::default();
    let by = match first {
        First::Name(name) => {
            check_name(request, name, "admin_name")?;
            add_name(&mut outcome, ids, request, name, ActorKind::Person)
        }
        First::Wmh { admin, automation } => {
            let nobody = Actors::default();
            admin.must_be(ActorKind::Person, &nobody)?;
            let found = admin.working()?;
            automation.must_be(ActorKind::Automation, &nobody)?;
            if admin.id == automation.id {
                return Err(Reason::WrongKind.into());
            }
            outcome.add_actor(request, Actor::from_wmh(admin.id, found, request));
            connect(&mut outcome, request, &nobody, automation.id);
            By::Wmh(admin.id)
        }
    };
    outcome.reply_actor(by.id(), true);
    Ok((by, outcome))
}

/// `actor add` で足す担当
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NewActor {
    Name(Name, ActorKind),
    Wmh(Checked),
}

pub fn add(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    actors: &Actors,
    caller: &Caller,
    new: &NewActor,
) -> Result<Outcome, Reject> {
    caller.person()?;
    let mut outcome = Outcome::default();
    let id = match new {
        NewActor::Name(..) if actors.connected() => return Err(Reason::NameAfterConnect.into()),
        NewActor::Wmh(_) if !actors.connected() => return Err(Reason::NotConnected.into()),
        NewActor::Name(name, _) if actors.named(name).is_some() => {
            return Err(Reason::AlreadyAdded.into());
        }
        // もう `begin` が足した。この操作で新しく作ったことに変わりはない
        NewActor::Wmh(own) if caller.just_added(own.id) => own.id,
        NewActor::Wmh(own) if actors.all.contains_key(&own.id) => {
            return Err(Reason::AlreadyAdded.into());
        }
        NewActor::Name(name, kind) => {
            check_name(request, name, "name")?;
            add_name(&mut outcome, ids, request, name, *kind).id()
        }
        NewActor::Wmh(own) => {
            outcome.add_actor(request, Actor::from_wmh(own.id, own.answer?, request));
            own.id
        }
    };
    outcome.reply_actor(id, true);
    Ok(outcome)
}

/// `actor link` で結ぶもの
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub name: Name,
    pub to: Checked,
    /// WMHを読む自動処理の担当。まだつないでいない領域でだけ渡す
    pub automation: Option<Checked>,
}

pub fn link(
    request: &Request,
    actors: &Actors,
    caller: &Caller,
    link: &Link,
) -> Result<Outcome, Reason> {
    caller.person()?;
    let name = actors.named(&link.name).ok_or(Reason::NotFound)?;
    if !actors.connected() && caller.by != By::Name(name.id) {
        return Err(Reason::FirstLinkNotSelf);
    }
    let taken = actors
        .all
        .keys()
        .any(|own| actors.linked(*own) == Some(link.to.id));
    if taken || actors.linked(name.id).is_some() {
        return Err(Reason::AlreadyLinked);
    }
    // 担当がなければWMHに尋ねられないので、種別より先に確かめる
    if !actors.connected() && link.automation.is_none() {
        return Err(Reason::MissingAutomation);
    }
    let kind = link.to.known(actors)?;
    if kind != name.kind {
        return Err(Reason::KindDiffers);
    }
    let mut outcome = Outcome::default();
    let new = !actors.all.contains_key(&link.to.id);
    if new {
        let found = match actors.connected() {
            true => link.to.answer?,
            false => link.to.working()?,
        };
        outcome.add_actor(request, Actor::from_wmh(link.to.id, found, request));
    }
    match (actors.connected(), link.automation) {
        (true, Some(_)) => return Err(Reason::AutomationAlreadySet),
        (true, None) => {}
        (false, None) => return Err(Reason::MissingAutomation),
        (false, Some(own)) => {
            own.must_be(ActorKind::Automation, actors)?;
            if own.id == link.to.id {
                return Err(Reason::WrongKind);
            }
            connect(&mut outcome, request, actors, own.id);
        }
    }
    outcome.changes.extend([
        Change::Link {
            name: name.id,
            to: link.to.id,
        },
        Change::Event(Event {
            kind: EventKind::ActorLinked,
            obj: Obj::actor(name.id),
            source: name.source.clone(),
        }),
    ]);
    outcome.reply_actor(name.id, false);
    outcome.reply_actor(link.to.id, new || caller.just_added(link.to.id));
    Ok(outcome)
}

/// WMHを読む自動処理の担当を付け替える。今の担当と同じでもよい。`to` と操作する人は、`to` を名乗って `show` で尋ねた、今の答えで決める
pub fn replace(
    request: &Request,
    actors: &Actors,
    caller: &Caller,
    to: Checked,
) -> Result<Outcome, Reason> {
    caller.person()?;
    if !actors.connected() {
        return Err(Reason::NoAutomation);
    }
    let found = to.answer?;
    if (found.kind, found.active) != (ActorKind::Automation, true) {
        return Err(Reason::CannotReadWmh);
    }
    if !request.checked?.admin.ok_or(Reason::KindUnknown)? {
        return Err(Reason::NotAdmin);
    }
    let mut outcome = Outcome::default();
    connect(&mut outcome, request, actors, to.id);
    outcome.reply_actor(to.id, !actors.all.contains_key(&to.id));
    Ok(outcome)
}

/// WMHを読む自動処理の担当を決める
fn connect(outcome: &mut Outcome, request: &Request, actors: &Actors, automation: Ulid) {
    if !actors.all.contains_key(&automation) {
        // 自動処理の担当として、WMHを読めた
        let found = Found {
            kind: ActorKind::Automation,
            active: true,
            admin: None,
            before: None,
        };
        outcome.add_actor(request, Actor::from_wmh(automation, found, request));
    }
    outcome.changes.push(Change::Automation(automation));
}

/// 新しく保存する名前に、鍵の形の文字列がないか。断る文には、項目だけを示し、名前は出さない
fn check_name(request: &Request, name: &Name, item: &'static str) -> Result<(), Reject> {
    match request.secret_checked {
        true => Ok(()),
        false => secrets::text(name.as_str(), |_| Place::Named(item)),
    }
}

fn add_name(
    outcome: &mut Outcome,
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    name: &Name,
    kind: ActorKind,
) -> By {
    let (id, text) = (ids(), ids());
    outcome.changes.push(Change::Text(NewText {
        id: text,
        obj: Obj::actor(id),
        field: Field::Name,
        body: name.as_str().into(),
    }));
    let own = Actor {
        id,
        kind,
        origin: Origin::Kbp {
            text,
            name: Some(name.clone()),
            linked: None,
        },
        seen: None,
        source: request.source.clone(),
    };
    outcome.add_actor(request, own);
    By::Name(id)
}
