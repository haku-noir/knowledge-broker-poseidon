//! 代理の記録を確かめるときに読むもの。採用で足したか外した行は、採用した操作のIDで分かる。

use std::collections::BTreeSet;

use kbp_rules::change::State;
use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::Relation;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::Action;
use kbp_rules::review::{Back, Recorded, Since};
use kbp_rules::scope::{Hit, How};
use kbp_rules::visibility::Scope;
use rusqlite::{Connection, OptionalExtension, Params, Row};

use crate::change::{broken, id, id_or_none, read_by, words};
use crate::revs::{Counter, next_number};
use crate::value::read_scope;
use crate::{StoreError, View, knowledge, proposal, scopes};

/// 採用で変えた知識と、作った版、前の版、採用した操作
struct Adopted {
    knowledge: Ulid,
    made: Option<u64>,
    before: Option<u64>,
    op: String,
}

fn ids(conn: &Connection, sql: &str, row: impl Params) -> Result<Vec<Ulid>, StoreError> {
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query(row)?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        all.push(id(row, 0)?);
    }
    Ok(all)
}

/// 判断がなければ `None`
pub(crate) fn recorded(view: &View, record: Ulid) -> Result<Option<Recorded>, StoreError> {
    let (tx, key) = (view.tx, record.to_string());
    // 判断の前に差し戻されていたか。取り消された差し戻しは数えず、取り消して戻した採用は、差し戻しと数える
    let sql = "SELECT proposal, version, result, decided_kind, decided_id, knowledge, made, before,
                      op_id, EXISTS (SELECT 1 FROM decision_reviews WHERE decision = d.id),
                      EXISTS (SELECT 1 FROM decisions AS old
                              LEFT JOIN decision_reviews AS r ON r.decision = old.id
                              WHERE old.proposal = d.proposal AND old.version = d.version
                                AND old.rowid < d.rowid
                                AND ((old.result = 'returned' AND r.act IS NOT 'cancel')
                                  OR (old.result = 'accepted' AND r.restored = 1)))
               FROM decisions AS d WHERE id = ?1";
    let read = |row: &Row| -> Result<_, StoreError> {
        let of = Obj::new(Kind::Proposal, id(row, 0)?, row.get(1)?).ok_or_else(broken)?;
        let to = State::from_name(&row.get::<_, String>(2)?).ok_or_else(broken)?;
        let decided = row.get::<_, Option<String>>(3)?;
        let decided = decided.map(|kind| read_by(&kind, id(row, 4)?).ok_or_else(broken));
        let op = row.get(8)?;
        let adopted = id_or_none(row, 5)?.map(|knowledge| {
            Ok::<_, StoreError>(Adopted {
                knowledge,
                made: row.get(6)?,
                before: row.get(7)?,
                op,
            })
        });
        let [reviewed, returned] = [9, 10].map(|at| row.get::<_, bool>(at));
        Ok((
            of,
            to,
            decided.transpose()?,
            adopted.transpose()?,
            reviewed?,
            returned?,
        ))
    };
    let found = tx.query_row(sql, [&key], |row| Ok(read(row)));
    let Some(found) = found.optional()? else {
        return Ok(None);
    };
    let (of, to, decided, adopted, reviewed, returned) = found?;
    let now = proposal::current(view, of.id())?.ok_or_else(broken)?;
    let before = match to {
        State::Accepted => State::Returned,
        _ if returned => State::Returned,
        _ => State::Open,
    };
    let since = adopted.map(|own| since(tx, of, now.action, &own));
    Ok(Some(Recorded {
        of,
        to,
        decided,
        reviewed,
        now: Obj::new(Kind::Proposal, of.id(), Some(now.version)).ok_or_else(broken)?,
        state: now.state,
        source: now.source,
        before,
        entries: entries(tx, &key)?,
        since: since.transpose()?,
    }))
}

/// 採用で使い、ほかの採用では使っていない投入と、使う前の状態
fn entries(conn: &Connection, record: &str) -> Result<Vec<(Ulid, State)>, StoreError> {
    let own = "SELECT entry FROM entry_results AS own WHERE decision = ?1 AND NOT EXISTS (
                 SELECT 1 FROM entry_results AS e WHERE e.entry = own.entry AND e.decision <> ?1
                 AND e.decision NOT IN (SELECT decision FROM decision_reviews WHERE restored = 1))";
    let dropped = "SELECT 1 FROM entry_results WHERE entry = ?1 AND act = 'dropped'";
    let mut all = Vec::new();
    for entry in ids(conn, own, [record])? {
        let key = entry.to_string();
        let state = match conn.prepare_cached(dropped)?.exists([&key])? {
            true => State::Dropped,
            false => State::Unhandled,
        };
        all.push((entry, state));
    }
    Ok(all)
}

/// `from` か、取り消しで足し直したその写しのうち、今あるもの。写しは、写した元をたどって見分ける
fn live(conn: &Connection, table: &str, end: &str, from: Ulid) -> Result<Option<Ulid>, StoreError> {
    let sql = format!(
        "WITH RECURSIVE line(own) AS (
           VALUES (?1) UNION SELECT id FROM line JOIN {table} AS e ON copied_from = own
             WHERE knowledge = (SELECT knowledge FROM {table} WHERE id = ?1))
         SELECT id FROM line JOIN {table} ON id = own WHERE {end} IS NULL"
    );
    Ok(ids(conn, &sql, [from.to_string()])?.pop())
}

/// 根拠 `from` が、統合か取り消しで写したもので、写した元をたどると、もう取り消した採用が足したものに着くか
fn stale(conn: &Connection, from: Ulid) -> Result<bool, StoreError> {
    let sql = "WITH RECURSIVE line(own) AS (
                 VALUES (?1) UNION SELECT copied_from FROM line JOIN evidence ON id = own
                   WHERE copied_from IS NOT NULL)
               SELECT 1 FROM line JOIN evidence AS e ON e.id = own
               JOIN decisions AS d ON d.op_id = e.op_id
               JOIN proposals AS p ON p.id = d.proposal AND action <> 'new'
               JOIN decision_reviews ON decision = d.id AND restored = 1";
    Ok(conn.prepare_cached(sql)?.exists([from.to_string()])?)
}

/// 操作 `op` のときの、`obj` の値。後で変わっていれば、初めに変わる前の値
fn value_at(conn: &Connection, obj: Obj, op: &str) -> Result<Scope, StoreError> {
    let sql = "SELECT before FROM operations AS o CROSS JOIN scope_changes AS c
                 ON c.op_id = o.op_id AND key = ?1
               WHERE o.rowid > (SELECT rowid FROM operations WHERE op_id = ?2)
               ORDER BY o.rowid LIMIT 1";
    let mut found = conn.prepare_cached(sql)?;
    let found = found.query_row([&*obj.to_string(), op], |row| row.get::<_, String>(0));
    let was = found.optional()?.map(|own| read_scope(&own));
    match was {
        None => scopes::value(conn, obj)?.ok_or_else(broken),
        Some(own) => own.ok_or_else(broken),
    }
}

fn since(conn: &Connection, of: Obj, action: Action, own: &Adopted) -> Result<Since, StoreError> {
    let (target, op) = (own.knowledge, &*own.op);
    let key = target.to_string();
    let now = knowledge::current(conn, target)?.ok_or_else(broken)?;
    let whole = knowledge::whole(conn, target)?.ok_or_else(broken)?;
    let newest = |own: Ulid| -> Result<Obj, StoreError> {
        knowledge::object(own, knowledge::newest(conn, own)?.ok_or_else(broken)?)
    };

    let mut found =
        conn.prepare_cached(&format!("{} SELECT version FROM same", knowledge::SAME))?;
    let same = found.query_map((&key, now.version), |row| row.get(0))?;
    let same = same.collect::<Result<BTreeSet<u64>, _>>()?;
    let changed = "SELECT 1 FROM decisions WHERE knowledge = ?1 AND op_id <> ?2
                   AND rowid > (SELECT rowid FROM decisions WHERE op_id = ?2)
                   AND id NOT IN (SELECT decision FROM decision_reviews WHERE restored = 1)";
    let changed = conn.prepare_cached(changed)?.exists([&*key, op])?;
    let next = "SELECT next FROM proposal_versions WHERE id = ?1 AND version = ?2";
    let next = conn.query_row(next, (of.id().to_string(), of.part()), |row| {
        Ok(id_or_none(row, 0))
    })??;

    let (mut evidence, mut copies) = (Vec::new(), BTreeSet::new());
    let added = "SELECT id FROM evidence WHERE knowledge = ?1 AND op_id = ?2 ORDER BY id";
    for from in ids(conn, added, [&*key, op])? {
        evidence.push(live(conn, "evidence", "cancelled", from)?);
        let sql = "WITH RECURSIVE line(own) AS (
                     VALUES (?1) UNION SELECT id FROM line JOIN evidence ON copied_from = own)
                   SELECT DISTINCT knowledge FROM line JOIN evidence AS e ON e.id = own
                   JOIN knowledge AS k ON k.id = knowledge
                   WHERE cancelled IS NULL AND k.id <> ?2 AND state <> 'retired'";
        for own in ids(conn, sql, [&from.to_string(), &key])? {
            copies.insert(newest(own)?);
        }
    }
    // 足したものは、これから取り消すので、同じものとは数えない
    let others = now.evidence.iter();
    let others = others.filter(|own| !evidence.contains(&Some(own.0)));
    let others: BTreeSet<_> = others.map(|own| (own.1.to_string(), own.2)).collect();
    let cancelled = knowledge::kept(conn, target, Some(op))?;
    // 戻すと、この知識でまた有効になる根拠
    let mut copied = false;
    for own in cancelled.iter().filter(|_| now.state != State::Retired) {
        copied |= stale(conn, own.id)?;
    }
    for own in now.evidence.iter().filter(|_| action == Action::Retire) {
        copied |= stale(conn, own.0)?;
    }
    let cancelled = cancelled.into_iter().map(|own| {
        let again = others.contains(&(own.to.to_string(), own.role));
        (own, again)
    });
    let cancelled = cancelled.collect();

    let ties = |column: &str| -> Result<Vec<(Ulid, Relation, Obj)>, StoreError> {
        let sql =
            format!("SELECT id FROM relations WHERE knowledge = ?1 AND {column} = ?2 ORDER BY id");
        let all = ids(conn, &sql, [&*key, op])?.into_iter();
        all.map(|own| knowledge::relation(conn, own)).collect()
    };
    let (mut relations, mut replaced) = (Vec::new(), Vec::new());
    for (from, kind, to) in ties("op_id")? {
        relations.push((live(conn, "relations", "removed", from)?, kind, to));
        if kind == Relation::Supersedes {
            let old = knowledge::whole(conn, to.id())?.ok_or_else(broken)?;
            let ours = (old.state, old.replaced_by) == (State::Superseded, Some(target));
            replaced.push((newest(to.id())?, ours));
        }
    }
    let removed = ties("removed")?.into_iter().map(|(from, kind, to)| {
        let mut others = now.relations.iter();
        let again = others.any(|(id, old, at)| {
            let ours = relations.iter().any(|own| own.0 == Some(*id));
            !ours && (*old, at.id()) == (kind, to.id())
        });
        (from, kind, to, again)
    });
    let removed = removed.collect();

    let back = own.before.filter(|_| action == Action::Revise);
    let back = back.map(|version| -> Result<Back, StoreError> {
        let from = knowledge::object(target, version)?;
        let content = knowledge::load(conn, from)?;
        Ok(Back {
            from,
            next: next_number(conn, Counter::Version(Kind::Knowledge, target))?,
            own: content.try_map(|_, id| words(conn, id))?,
            basis: knowledge::basis(conn, from)?,
            author: knowledge::written(conn, from)?.0,
            value: scopes::value(conn, from)?.ok_or_else(broken)?,
        })
    });
    let before = own.before.map(|own| knowledge::object(target, own));
    let returned = match action {
        Action::New => replaced
            .iter()
            .filter(|own| own.1)
            .map(|own| own.0)
            .collect(),
        Action::Retire | Action::Revise => before.into_iter().collect::<Result<Vec<_>, _>>()?,
        Action::Link | Action::Scope => Vec::new(),
    };
    let returned = returned.into_iter().map(|obj| -> Result<Hit, StoreError> {
        let own = knowledge::load(conn, obj)?;
        Ok(Hit {
            obj,
            title: words(conn, own.title)?,
            impact: own.impact,
            before: value_at(conn, obj, op)?,
            after: scopes::value(conn, obj)?.ok_or_else(broken)?,
            how: How::Returned(of),
            roots: Vec::new(),
        })
    });
    let returned = returned.collect::<Result<_, _>>()?;
    Ok(Since {
        action,
        now: knowledge::object(target, now.version)?,
        state: now.state,
        replaced_by: whole.replaced_by,
        same,
        made: own.made,
        changed,
        next,
        evidence,
        relations,
        cancelled,
        removed,
        replaced,
        copies: copies.into_iter().collect(),
        copied,
        back: back.transpose()?,
        returned,
    })
}
