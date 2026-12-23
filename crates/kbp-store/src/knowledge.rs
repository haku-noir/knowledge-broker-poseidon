//! 知識の版、根拠、関係の、読み込みと保存。

use kbp_rules::actors::By;
use kbp_rules::change::State;
use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::{Current, Evidence, Knowledge, Proof, Relation};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::{Reason, Reject};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use crate::change::{broken, by_kind, cited, id, internal, write};
use crate::revs::{Counter, next_number};
use crate::{ChangeError, StoreError, scopes};

pub(crate) fn object(id: Ulid, version: u32) -> Result<Obj, StoreError> {
    Obj::new(Kind::Knowledge, id, Some(version)).ok_or_else(broken)
}

/// 今の版。知識がなければ `None`
pub(crate) fn newest(conn: &Connection, own: Ulid) -> Result<Option<u32>, StoreError> {
    let sql = "SELECT max(version) FROM knowledge_versions WHERE id = ?1";
    let mut found = conn.prepare_cached(sql)?;
    Ok(found.query_row([own.to_string()], |row| row.get(0))?)
}

/// 知識の行
pub(crate) struct Whole {
    pub(crate) state: State,
    pub(crate) rev: u32,
}

pub(crate) fn whole(conn: &Connection, own: Ulid) -> Result<Whole, StoreError> {
    let sql = "SELECT state, rev FROM knowledge WHERE id = ?1";
    let read = |row: &Row| {
        Ok(Whole {
            state: State::from_name(&row.get::<_, String>(0)?).ok_or_else(broken)?,
            rev: row.get(1)?,
        })
    };
    let mut found = conn.prepare_cached(sql)?;
    let found = found.query_row([own.to_string()], |row| Ok(read(row)));
    found.optional()?.ok_or_else(broken)?
}

/// 採用を決めるときに読むもの
pub(crate) fn current(conn: &Connection, own: Ulid) -> Result<Option<Current>, StoreError> {
    let Some(version) = newest(conn, own)? else {
        return Ok(None);
    };
    let whole = whole(conn, own)?;
    let mut evidence = Vec::new();
    let sql = "SELECT id, ref, role FROM evidence WHERE knowledge = ?1 AND cancelled IS NULL
               ORDER BY id";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query([own.to_string()])?;
    while let Some(row) = rows.next()? {
        let to = cited(conn, &row.get::<_, String>(1)?)?;
        let role = Proof::from_name(&row.get::<_, String>(2)?).ok_or_else(broken)?;
        evidence.push((id(row, 0)?, to.map(|own| own.body), role));
    }
    Ok(Some(Current {
        version,
        next: next_number(conn, Counter::Version(Kind::Knowledge, own))?,
        rev: whole.rev,
        state: whole.state,
        evidence,
        relations: relations(conn, own)?,
    }))
}

/// 外していない関係を、種類と、足した順に
pub(crate) fn relations(
    conn: &Connection,
    own: Ulid,
) -> Result<Vec<(Ulid, Relation, Obj)>, StoreError> {
    let sql = "SELECT id, kind, other, version FROM relations
               WHERE knowledge = ?1 AND removed IS NULL ORDER BY kind, id";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query([own.to_string()])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let kind = Relation::from_name(&row.get::<_, String>(1)?).ok_or_else(broken)?;
        all.push((id(row, 0)?, kind, object(id(row, 2)?, row.get(3)?)?));
    }
    Ok(all)
}

/// 版を書く。文章は、先に書いておく。版の行は最後に書く。先に書くと、DBが、子の行を断る
pub(crate) fn save(
    tx: &Transaction,
    obj: Obj,
    own: &Knowledge<Ulid>,
    author: By,
    op: &str,
) -> Result<(), StoreError> {
    let version = obj.part().ok_or_else(|| internal("版のない知識"))?;
    let (id, text) = (obj.id().to_string(), |own: &Ulid| own.to_string());
    if version == 1 {
        let sql = "INSERT INTO knowledge(id, state, rev, changed, op_id)
                   VALUES (?1, 'current', 1, ?2, ?2)";
        write(tx, sql, (&id, op))?;
    }
    for (own, at) in own.works.iter().zip(1_u32..) {
        let sql = "INSERT INTO version_works(id, version, n, work) VALUES (?1, ?2, ?3, ?4)";
        write(tx, sql, (&id, version, at, own.name()))?;
    }
    for (kind, all) in [("topic", &own.topics), ("cue", &own.cues)] {
        for (own, at) in all.iter().zip(1_u32..) {
            let sql =
                "INSERT INTO version_words(id, version, kind, n, word) VALUES (?1, ?2, ?3, ?4, ?5)";
            write(tx, sql, (&id, version, kind, at, text(own)))?;
        }
    }
    for (own, at) in own.exceptions.iter().zip(1_u32..) {
        let sql = "INSERT INTO version_exceptions(id, version, n, body) VALUES (?1, ?2, ?3, ?4)";
        write(tx, sql, (&id, version, at, text(own)))?;
    }
    write(
        tx,
        "INSERT INTO knowledge_versions(id, version, kind, title, summary, applies_when, not_when,
                                        env_note, checked_scope, body, support, impact,
                                        author_kind, author_id, op_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            id,
            version,
            own.sort.name(),
            text(&own.title),
            text(&own.summary),
            own.applies_when.as_ref().map(text),
            own.not_when.as_ref().map(text),
            own.env_note.as_ref().map(text),
            text(&own.checked_scope),
            text(&own.body),
            own.support.name(),
            own.impact.name(),
            by_kind(author),
            author.id().to_string(),
            op
        ],
    )
}

pub(crate) fn save_evidence(tx: &Transaction, own: &Evidence, op: &str) -> Result<(), StoreError> {
    write(
        tx,
        "INSERT INTO evidence(id, knowledge, ref, role, depth, excerpt, note, op_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            own.id.to_string(),
            own.knowledge.to_string(),
            own.to.column(),
            own.role.name(),
            own.depth.name(),
            own.excerpt.map(|own| own.to_string()),
            own.note.map(|own| own.to_string()),
            op
        ],
    )
}

pub(crate) fn relate(
    tx: &Transaction,
    (id, own, kind, to): (Ulid, Ulid, Relation, Obj),
    op: &str,
) -> Result<(), ChangeError> {
    if scopes::value(tx, to)?.is_none() {
        return Err(Reject {
            refs: vec![to],
            ..Reason::NoKnowledge.into()
        }
        .into());
    }
    let sql = "INSERT INTO relations(id, knowledge, kind, other, version, op_id)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
    let [id, own, other] = [id, own, to.id()].map(|own| own.to_string());
    Ok(write(
        tx,
        sql,
        (id, own, kind.name(), other, to.part(), op),
    )?)
}

/// 根拠を取り消すか、関係を外し、持っていた知識を返す。印が一度付いたら、変えられない
pub(crate) fn end(
    tx: &Transaction,
    table: &str,
    own: Ulid,
    op: &str,
    reason: Option<Ulid>,
) -> Result<Ulid, StoreError> {
    let key = own.to_string();
    match reason {
        Some(reason) => {
            let sql = "UPDATE evidence SET cancelled = ?2, reason = ?3 WHERE id = ?1";
            write(tx, sql, (&key, op, reason.to_string()))?;
        }
        None => write(
            tx,
            "UPDATE relations SET removed = ?2 WHERE id = ?1",
            (&key, op),
        )?,
    }
    let sql = format!("SELECT knowledge FROM {table} WHERE id = ?1");
    tx.query_row(&sql, [key], |row| Ok(id(row, 0)))?
}
