//! `visibility` の、指した対象を読む所と、返事に並べるもの。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::change::{Item, State};
use kbp_rules::ids::Ulid;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::scope::Pointed;
use kbp_rules::visibility::{Reader, Scope};
use rusqlite::{Connection, Transaction};

use crate::change::broken;
use crate::scopes::{self, Values};
use crate::{Reply, StoreError, View, knowledge, mark, material, proposal, revs};

/// 今の版。版のない種類なら、そのもの。なければ `None`
pub(crate) fn current(conn: &Connection, kind: Kind, id: Ulid) -> Result<Option<Obj>, StoreError> {
    let newest = match kind {
        Kind::Knowledge => knowledge::newest(conn, id)?,
        Kind::Proposal => proposal::newest(conn, id)?,
        Kind::Source => material::newest(conn, id)?,
        _ => None,
    };
    Ok(Obj::new(kind, id, newest))
}

/// 返事に出す状態。操作の行がまだないこともあるので、状態だけを読む
fn state(view: &View, own: Obj) -> Result<Option<State>, StoreError> {
    let conn = view.tx;
    match own.kind() {
        Kind::Knowledge => mark::beside(conn, own.id()).map(|own| own.state),
        Kind::Proposal => proposal::state(conn, own.id()),
        Kind::Entry => {
            let value = scopes::value(conn, own)?.ok_or_else(broken)?;
            Ok(Some(view.handling((own, &value))?.state))
        }
        Kind::Source => Ok(Some(State::Available)),
        _ => Ok(None),
    }
}

/// 指した対象の、今の値。版を省けば、すべての版。ないか、失われていれば `None`
pub(crate) fn pointed(
    view: &View,
    kind: Kind,
    id: Ulid,
    version: Option<u64>,
) -> Result<Option<Pointed>, StoreError> {
    let conn = view.tx;
    let head = match version {
        Some(_) => Obj::new(kind, id, version),
        None => current(conn, kind, id)?,
    };
    let Some(head) = head else {
        return Ok(None);
    };
    let all: BTreeMap<_, _> = match version {
        None => {
            let all = scopes::values_of(conn, &format!("{}/{id}", kind.name()))?;
            all.into_iter().collect()
        }
        Some(_) => {
            let own = scopes::value(conn, head)?;
            own.into_iter().map(|own| (head, own)).collect()
        }
    };
    if all.is_empty() {
        return Ok(None);
    }
    let state = state(view, head)?.ok_or_else(broken)?;
    let mut makers = BTreeMap::new();
    for own in proposal::makers(conn, id, version)? {
        let own = format!("{}/{own}", Kind::Proposal.name());
        makers.extend(scopes::values_of(conn, &own)?);
    }
    Ok(Some(Pointed {
        head,
        state,
        all,
        makers,
    }))
}

/// 指した対象の後に、値の変わったものを、参照の文字の順に並べる。知識は版ごとに、変更案は今の版の1件にし、抜粋、補足、理由は、持っている
/// 対象として並べる。版を省いて指したものの、ほかの版は、指した1件に含める。
///
/// 印の付いた知識 `marked` も、値の変わったものと同じに並べる。二度は並べず、二度は数えない。同義語を送れなくなって出なくなる知識
/// `muted` は、同義語を足した変更案の版が、変わる前に送れたときだけ並べる。送れないものとのつながりを示さないため。
///
/// 終わりに、作ったか、直したか、取り下げた「元に戻す」変更案 `asked` を、対象の知識と一緒に渡されたとおりに並べる。伝わって値が
/// 変わっただけのものとしては、並べない。送れるかは、その知識で見る。
///
/// 送れるかは、変わる前の値で決め、送れないものは件数にする。文章だけが変わった持ち主は、変わった文章のどれかも送れるときだけ並べる。返事と一緒に残すので、送り直しでも同じになる
pub(crate) fn complete(
    conn: &Transaction,
    reader: &Reader,
    values: &Values,
    (marked, muted): (&[Ulid], &[(Ulid, Obj)]),
    asked: Vec<(Item, Obj)>,
    reply: &mut Reply,
) -> Result<(), StoreError> {
    // 直に指した変更案も、この操作で取り下げたなら、終わりに一度だけ並べる
    let same = |own: Obj| asked.iter().any(|item| item.0.obj == own);
    reply.items.retain(|own| !same(own.obj));
    let heads: BTreeSet<Obj> = reply.items.iter().map(|own| own.obj).collect();
    let whole = |all: &BTreeSet<Obj>, own: Obj| {
        let mut all = all.iter();
        all.any(|one| (one.kind(), one.id()) == (own.kind(), own.id()))
    };
    let (texts, changed): (Vec<_>, Vec<_>) = values
        .own()
        .into_iter()
        .partition(|own| own.kind() == Kind::Text);
    let marked = marked.iter().map(|own| mark::object(conn, *own));
    let mut more: BTreeSet<Obj> = marked.collect::<Result<_, _>>()?;
    for own in changed {
        let within = values.is_direct(own) && whole(&heads, own);
        if own.kind() == Kind::Proposal {
            // 直に指した変更案の、変わっていない今の版は足さない
            let now = current(conn, own.kind(), own.id())?.filter(|own| !same(*own));
            more.extend(now.filter(|now| *now == own || !whole(&heads, own)));
        } else if !within {
            more.insert(own);
        }
    }
    // 文章だけが変わった持ち主。どの文章も送れなければ、送れない資料とつながっていることを示さない
    let mut holders: BTreeMap<Obj, bool> = BTreeMap::new();
    for text in texts {
        let known = values.before(text);
        let known = known.is_some_and(|was| was.ai.readable_by(reader));
        for (kind, id, _) in revs::holders(conn, text.id(), None)? {
            let own = current(conn, kind, id)?.ok_or_else(broken)?;
            if !whole(&heads, own) && !whole(&more, own) {
                *holders.entry(own).or_default() |= known;
            }
        }
    }
    for (known, of) in muted {
        let own = mark::object(conn, *known)?;
        if !whole(&heads, own) && !whole(&more, own) {
            let was = values.before(*of);
            *holders.entry(own).or_default() |= was.is_some_and(|was| was.ai.readable_by(reader));
        }
    }
    more.extend(holders.keys());
    for own in &mut reply.items {
        own.ai = scopes::value(conn, own.obj)?.map(|own| own.ai);
        own.rev = revs::rev(conn, own.obj)?;
    }
    let sent = |obj: Obj, now: &Scope| {
        let was = values.before(obj).unwrap_or(now);
        was.ai.readable_by(reader)
    };
    let mut more: Vec<&Obj> = more.difference(&heads).collect();
    more.sort_by_cached_key(|own| own.to_string());
    for obj in more {
        let now = scopes::value(conn, *obj)?.ok_or_else(broken)?;
        if !sent(*obj, &now) || holders.get(obj) == Some(&false) {
            reply.withheld += 1;
            continue;
        }
        reply.items.push(Item {
            obj: *obj,
            state: state(&View::new(conn, reader), *obj)?,
            rev: revs::rev(conn, *obj)?,
            made: false,
            ai: Some(now.ai),
            restored_from: None,
        });
    }
    for (item, target) in asked {
        if !sent(target, &scopes::value(conn, target)?.ok_or_else(broken)?) {
            reply.withheld += 1;
            continue;
        }
        let ai = scopes::value(conn, item.obj)?.map(|own| own.ai);
        reply.asked.push((item.obj, target));
        reply.items.push(Item { ai, ..item });
    }
    Ok(())
}
