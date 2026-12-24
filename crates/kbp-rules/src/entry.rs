//! 投入。書いた後は、消去のほかに書き換えない（KBP-2）。

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::change::{Change, Field, Item, NewText, Outcome, Request, State};
use crate::decision::item;
use crate::ids::Ulid;
use crate::knowledge;
use crate::objects::Obj;
use crate::reason::{Place, Reason, Reject};
use crate::refs::{Ref, Role, Worded};
use crate::secrets;
use crate::visibility::{Conversation, Scope};
use crate::written::{Basis, New, stricter, written};

/// 本文の上限。UTF-8のバイト数
const LARGEST: usize = 32 * 1024;
/// `refs` と `basis` の、それぞれの件数の上限
const MOST: usize = 50;
const TITLE: usize = 120;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capture {
    pub body: String,
    pub refs: Vec<Ref>,
    /// 本文を書く元にした資料
    pub basis: Vec<Ref>,
    /// 書き手が決めた値。渡さなければ、領域の初期値
    pub own: Scope,
}

/// 題：空でない最初の行の、最初の「。」の前まで
pub fn title(body: &str) -> String {
    let mut lines = body
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .map(str::trim);
    let line = lines.find(|own| !own.is_empty()).unwrap_or_default();
    let first = line.split('。').next().filter(|own| !own.trim().is_empty());
    let own = first.unwrap_or(line);
    let own: String = own
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    match own.chars().count() > TITLE {
        true => own.chars().take(TITLE - 1).chain(['…']).collect(),
        false => own,
    }
}

impl Capture {
    fn check(&self, request: &Request) -> Result<(), Reject> {
        if self.body.trim().is_empty() {
            return Err(Reason::MissingBody.into());
        }
        if self.body.len() > LARGEST || self.refs.len().max(self.basis.len()) > MOST {
            return Err(Reason::TooLarge.into());
        }
        if request.secret_checked {
            return Ok(());
        }
        secrets::text(&self.body, Place::Body)?;
        for (all, place) in [
            (&self.refs, Place::Refs as fn(usize) -> Place),
            (&self.basis, Place::Basis),
        ] {
            for (own, at) in all.iter().zip(1..) {
                secrets::reference(own, place(at))?;
            }
        }
        Ok(())
    }
}

/// 投入する。`conversation` は、会話の値のファイルを読めなければ `None`。`known` は、元の今の値
pub fn capture<E: From<Reject>>(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    own: &Capture,
    conversation: Option<Conversation>,
    mut known: impl FnMut(&Basis) -> Result<BTreeMap<Obj, Scope>, E>,
) -> Result<Outcome, E> {
    own.check(request)?;
    let conversation = conversation.ok_or(Reject::from(Reason::ConversationUnreadable))?;
    let mut basis = Vec::new();
    for (own, at) in own.basis.iter().zip(1..) {
        let of = |reason: Reason| Reject {
            place: Some(Place::Basis(at)),
            ..reason.into()
        };
        let known = own.basis().map_err(of)?;
        basis.push(known.ok_or_else(|| of(own.unknown_source()))?);
    }
    let obj = Obj::entry(ids());
    let new = New {
        own: own.own.clone(),
        conversation,
        basis,
    };
    let new = [(obj, new)].into();
    let value = written(&new, &mut known)?.remove(&obj);
    let ai = value.map(|own| own.value.ai);

    let stricter = stricter(&new[&obj], &mut known)?;
    let body = Worded {
        id: ids(),
        body: own.body.clone(),
    };
    let mut changes = Vec::from([
        text(&body, obj, Field::Body),
        Change::Entry {
            id: obj.id(),
            body: body.id,
        },
    ]);
    let mut cite = |all: &[Ref]| -> Vec<Ref<Worded>> {
        let mut word = |body| Worded { id: ids(), body };
        all.iter().map(|own| own.clone().map(&mut word)).collect()
    };
    for (role, all) in [
        (Role::Cited, cite(&own.refs)),
        (Role::Basis, cite(&own.basis)),
    ] {
        let words = all.iter().flat_map(Ref::words);
        changes.extend(words.map(|own| text(&own, obj, Field::Reference)));
        changes.push(Change::Refs { obj, role, all });
    }
    // 文字は、操作の発端として、もう置いてある
    changes.push(Change::Refs {
        obj,
        role: Role::Source,
        all: request.source.iter().cloned().collect(),
    });
    // 値の行があれば、元と参照は、もう足せない
    changes.push(Change::Create(new));
    let item = Item {
        obj,
        state: Some(State::Unhandled),
        rev: Some(1),
        made: true,
        ai,
        restored_from: None,
    };
    Ok(Outcome {
        changes,
        items: [item].into(),
        stricter,
        ..Outcome::default()
    })
}

fn text(own: &Worded, obj: Obj, field: Field) -> Change {
    Change::Text(NewText {
        id: own.id,
        obj,
        field,
        body: own.body.clone(),
    })
}

/// 投入を片付けた訳。使ったなら採用の判断、不要なら理由の文章の、ID
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handled {
    Used(Ulid),
    Dropped(Ulid),
}

/// 使わないことにした投入を、不要にする。`all` は、投入ごとの、今の状態と、操作する人に送れるか。投入がなければ `None`
pub fn drop(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    all: &[(Ulid, Option<(State, bool)>)],
    why: &str,
    conversation: Option<Conversation>,
) -> Result<Outcome, Reject> {
    // 送れるかを、先に見る
    let wrong = |own: &Option<(State, bool)>| match own {
        Some((_, false)) => Some(Reason::RefWithheld),
        None => Some(Reason::RefMissing),
        Some((state, _)) if *state != State::Unhandled => Some(Reason::EntryHandled),
        _ => None,
    };
    for reason in [
        Reason::RefWithheld,
        Reason::RefMissing,
        Reason::EntryHandled,
    ] {
        let refs = all.iter().filter(|own| wrong(&own.1) == Some(reason));
        let refs: Vec<Obj> = refs.map(|own| Obj::entry(own.0)).collect();
        if !refs.is_empty() {
            return Err(Reject {
                refs,
                readable: reason == Reason::EntryHandled,
                ..reason.into()
            });
        }
    }
    if why.trim().is_empty() {
        return Err(Reject {
            missing: ["reason"].into(),
            ..Reason::Lacking.into()
        });
    }
    let conversation = conversation.ok_or(Reason::ConversationUnreadable)?;
    let (checked, place) = (request.secret_checked, Place::Item(Field::Reason));
    let (reason, mut changes) = knowledge::reason(ids, checked, place, why, conversation)?;
    changes.extend(all.iter().map(|own| Change::Handle {
        entry: own.0,
        how: Handled::Dropped(reason),
    }));
    let items = all
        .iter()
        .map(|own| item(Obj::entry(own.0), State::Dropped));
    Ok(Outcome {
        changes,
        items: items.collect(),
        ..Outcome::default()
    })
}
