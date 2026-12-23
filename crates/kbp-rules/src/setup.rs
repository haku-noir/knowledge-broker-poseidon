//! 最初の人、担当を足す、担当を結ぶ。どれも、人が本人として行う。

use crate::actors::{Actor, ActorKind, Actors, By, Caller, Name, Origin, check_source};
use crate::change::{Change, Event, EventKind, Field, NewText, Outcome, Request};
use crate::ids::Ulid;
use crate::objects::Obj;
use crate::reason::{Reason, Reject};

/// WMHのActorと、WMHで確かめた種別。確かめられなければ `None`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Checked {
    pub id: Ulid,
    pub kind: Option<ActorKind>,
}

impl Checked {
    fn known(self, actors: &Actors) -> Result<ActorKind, Reason> {
        let own = actors.all.get(&self.id).map(|own| own.kind);
        own.or(self.kind).ok_or(Reason::KindUnknown)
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
        First::Name(name) => add_name(&mut outcome, ids, request, name, ActorKind::Person),
        First::Wmh { admin, automation } => {
            let nobody = Actors::default();
            admin.must_be(ActorKind::Person, &nobody)?;
            automation.must_be(ActorKind::Automation, &nobody)?;
            if admin.id == automation.id {
                return Err(Reason::WrongKind.into());
            }
            let own = Actor::from_wmh(admin.id, ActorKind::Person, request);
            outcome.add_actor(request, own);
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
) -> Result<Outcome, Reason> {
    caller.person()?;
    let mut outcome = Outcome::default();
    let id = match new {
        NewActor::Name(..) if actors.connected() => return Err(Reason::NameAfterConnect),
        NewActor::Wmh(_) if !actors.connected() => return Err(Reason::NotConnected),
        NewActor::Name(name, _) if actors.named(name).is_some() => {
            return Err(Reason::AlreadyAdded);
        }
        // もう `begin` が足した。この操作で新しく作ったことに変わりはない
        NewActor::Wmh(own) if caller.just_added(own.id) => own.id,
        NewActor::Wmh(own) if actors.all.contains_key(&own.id) => {
            return Err(Reason::AlreadyAdded);
        }
        NewActor::Name(name, kind) => add_name(&mut outcome, ids, request, name, *kind).id(),
        NewActor::Wmh(own) => {
            let kind = own.known(actors)?;
            outcome.add_actor(request, Actor::from_wmh(own.id, kind, request));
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
        outcome.add_actor(request, Actor::from_wmh(link.to.id, kind, request));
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

/// WMHを読む自動処理の担当を決める
fn connect(outcome: &mut Outcome, request: &Request, actors: &Actors, automation: Ulid) {
    if !actors.all.contains_key(&automation) {
        let own = Actor::from_wmh(automation, ActorKind::Automation, request);
        outcome.add_actor(request, own);
    }
    outcome.changes.push(Change::Automation(automation));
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
        source: request.source.clone(),
    };
    outcome.add_actor(request, own);
    By::Name(id)
}
