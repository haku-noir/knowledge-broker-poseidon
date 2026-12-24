//! `visibility` の、指した対象を読む所と、返事に並べるもの。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::change::{Change, Item, State};
use kbp_rules::ids::Ulid;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::scope::{Hit, How, Pointed};
use kbp_rules::visibility::{Event, Reader, Scope};
use rusqlite::Connection;

use crate::change::{broken, words};
use crate::scopes::{self, Values};
use crate::{Reply, StoreError, entry, knowledge, mark, material, proposal, revs};

/// 今の版。版のない種類なら、そのもの。なければ `None`
fn current(conn: &Connection, kind: Kind, id: Ulid) -> Result<Option<Obj>, StoreError> {
    let newest = match kind {
        Kind::Knowledge => knowledge::newest(conn, id)?,
        Kind::Proposal => proposal::newest(conn, id)?,
        Kind::Source => material::newest(conn, id)?,
        _ => None,
    };
    Ok(Obj::new(kind, id, newest))
}

/// 返事に出す状態。操作の行がまだないこともあるので、状態だけを読む
fn state(conn: &Connection, own: Obj) -> Result<Option<State>, StoreError> {
    match own.kind() {
        Kind::Knowledge => mark::beside(conn, own.id()).map(|own| own.state),
        Kind::Proposal => proposal::state(conn, own.id()),
        Kind::Entry => entry::state(conn, own.id()),
        Kind::Source => Ok(Some(State::Available)),
        _ => Ok(None),
    }
}

/// 指した対象の、今の値。知識の版を省けば、すべての版。ないか、失われていれば `None`
pub(crate) fn pointed(
    conn: &Connection,
    kind: Kind,
    id: Ulid,
    version: Option<u64>,
) -> Result<Option<Pointed>, StoreError> {
    let head = match version {
        Some(_) => Obj::new(kind, id, version),
        None => current(conn, kind, id)?,
    };
    let Some(head) = head else {
        return Ok(None);
    };
    let all: BTreeMap<_, _> = match (kind, version) {
        (Kind::Knowledge, None) => {
            let all = scopes::values_of(conn, &format!("{}/{id}", kind.name()))?;
            all.into_iter().collect()
        }
        _ => {
            let own = scopes::value(conn, head)?;
            own.into_iter().map(|own| (head, own)).collect()
        }
    };
    if all.is_empty() {
        return Ok(None);
    }
    let state = state(conn, head)?.ok_or_else(broken)?;
    Ok(Some(Pointed { head, state, all }))
}

/// `events` で値が厳しくなる、有効な知識の今の版。`direct` は、直に変わるもの。値を書く前に求める
pub(crate) fn hits(
    conn: &Connection,
    events: Vec<Event<Obj>>,
    direct: &BTreeSet<Obj>,
) -> Result<Vec<Hit>, StoreError> {
    let roots: Vec<Obj> = direct.iter().copied().collect();
    let ledger = scopes::ledger(conn, &roots)?;
    let update = ledger.apply(events).map_err(|_| broken())?;
    let mut all = Vec::new();
    for (obj, after) in update.items {
        let newest =
            obj.kind() == Kind::Knowledge && current(conn, obj.kind(), obj.id())? == Some(obj);
        if !newest || state(conn, obj)? != Some(State::Current) {
            continue;
        }
        let own = knowledge::load(conn, obj)?;
        let sources = ledger.sources_of(&obj);
        all.push(Hit {
            title: words(conn, own.title)?,
            impact: own.impact,
            before: ledger.value(&obj).ok_or_else(broken)?.clone(),
            after,
            how: match direct.contains(&obj) {
                true => How::Direct,
                false => How::Derived,
            },
            roots: roots
                .iter()
                .copied()
                .filter(|own| sources.contains(own))
                .collect(),
            obj,
        });
    }
    Ok(all)
}

/// `made` が、`changes` で作った「元に戻す」変更案なら、対象の知識
pub(crate) fn asked(changes: &[Change], made: Obj) -> Option<Obj> {
    changes.iter().find_map(|own| match own {
        Change::Proposal { own, .. } if own.obj == made && own.own.scope.restores => own.own.target,
        _ => None,
    })
}

/// 指した対象の後に、値の変わったものを、参照の文字の順に並べる。知識は版ごとに、変更案は今の版の1件にし、抜粋、補足、理由は、持っている
/// 対象として並べる。版を省いて指した知識の、ほかの版は、指した1件に含める。
///
/// 印の付いた知識 `marked` も、値の変わったものと同じに並べる。二度は並べず、二度は数えない。
///
/// 終わりに、作った「元に戻す」変更案を並べる。送れるかは、その知識で見る。
///
/// 送れるかは、変わる前の値で決め、送れないものは件数にする。文章だけが変わった持ち主は、変わった文章のどれかも送れるときだけ並べる。返事と一緒に残すので、送り直しでも同じになる
pub(crate) fn complete(
    conn: &Connection,
    reader: &Reader,
    values: &Values,
    marked: &[Ulid],
    changes: &[Change],
    reply: &mut Reply,
) -> Result<(), StoreError> {
    let (made, items) = std::mem::take(&mut reply.items)
        .into_iter()
        .partition(|own| own.made);
    let made: Vec<Item> = made;
    reply.items = items;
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
        let within = own.kind() == Kind::Knowledge && values.is_direct(own) && whole(&heads, own);
        if own.kind() == Kind::Proposal {
            // 直に指した変更案の、変わっていない今の版は足さない
            let now = current(conn, own.kind(), own.id())?;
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
        for (kind, id) in revs::holders(conn, text.id())? {
            let own = current(conn, kind, id)?.ok_or_else(broken)?;
            if !whole(&heads, own) && !whole(&more, own) {
                *holders.entry(own).or_default() |= known;
            }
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
            state: state(conn, *obj)?,
            rev: revs::rev(conn, *obj)?,
            made: false,
            ai: Some(now.ai),
            restored_from: None,
        });
    }
    for item in made {
        let target = asked(changes, item.obj).ok_or_else(broken)?;
        if !sent(target, &scopes::value(conn, target)?.ok_or_else(broken)?) {
            reply.withheld += 1;
            continue;
        }
        let ai = scopes::value(conn, item.obj)?.map(|own| own.ai);
        reply.items.push(Item { ai, ..item });
        reply.hidden.push(target);
    }
    Ok(())
}
