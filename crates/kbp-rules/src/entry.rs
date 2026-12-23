//! 投入。書いた後は、消去のほかに書き換えない（KBP-2）。

use alloc::string::String;
use alloc::vec::Vec;

use crate::change::{Change, Field, Item, NewText, Outcome, Request, State, Stricter};
use crate::ids::Ulid;
use crate::objects::Obj;
use crate::reason::{Place, Reason, Reject};
use crate::refs::{Ref, Role, Worded};
use crate::secrets;
use crate::visibility::{Conversation, Scope, written_value};
use crate::written::{New, written};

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

/// 投入する。`conversation` は、会話の値のファイルを読めなければ `None`。`known` は、対象の今の値
pub fn capture<E: From<Reject>>(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    own: &Capture,
    conversation: Option<Conversation>,
    mut known: impl FnMut(Obj) -> Result<Option<Scope>, E>,
) -> Result<Outcome, E> {
    own.check(request)?;
    let conversation = conversation.ok_or(Reject::from(Reason::ConversationUnreadable))?;
    let mut basis = Vec::new();
    for (own, at) in own.basis.iter().zip(1..) {
        let of = |reason: Reason| Reject {
            place: Some(Place::Basis(at)),
            ..reason.into()
        };
        basis.push(own.basis().map_err(of)?.ok_or(of(Reason::SourceUnknown))?);
    }
    let obj = Obj::entry(ids());
    let new = New {
        own: own.own.clone(),
        conversation: conversation.clone(),
        basis,
    };
    let new = [(obj, new)].into();
    let value = written(&new, &mut known)?.remove(&obj);
    let ai = value.map(|own| own.value.ai);

    let mut stricter = Vec::new();
    let mut note = |basis, value: Scope| {
        let denied = value.denied_since(&own.own);
        if denied != Scope::OPEN {
            stricter.push(Stricter { basis, denied });
        }
    };
    note(None, written_value(&own.own, [], &conversation));
    let basis = &new[&obj].basis;
    for (at, own_basis) in basis.iter().enumerate() {
        // 箇所だけが違うものも、同じ元とみなす
        if basis[..at].contains(own_basis) {
            continue;
        }
        let mut sum = own.own.clone();
        for source in own_basis.objects() {
            sum = known(source)?.map_or(sum.clone(), |own| sum.combine(&own));
        }
        note(Some(at), sum);
    }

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
    };
    Ok(Outcome {
        changes,
        items: [item].into(),
        stricter,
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
