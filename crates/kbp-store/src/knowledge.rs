//! 知識の版、根拠、関係の、読み込みと保存。

use std::collections::BTreeSet;

use kbp_rules::actors::By;
use kbp_rules::cause::Cause;
use kbp_rules::change::State;
use kbp_rules::decision::Held;
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::knowledge::{
    Current, Depth, Evidence, Impact, Kept, Knowledge, Proof, Relation, Sort, Support, Work,
};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::Target;
use kbp_rules::reason::{Reason, Reject};
use kbp_rules::refs::{Ref, Worded};
use rusqlite::{Connection, OptionalExtension, Row, ToSql, Transaction, params};

use crate::change::{broken, by_kind, cited, id, id_or_none, internal, read_by, words, write};
use crate::changes::unsigned;
use crate::{ChangeError, StoreError, cause, examples, records, scopes};

pub(crate) fn object(id: Ulid, version: u64) -> Result<Obj, StoreError> {
    Obj::new(Kind::Knowledge, id, Some(version)).ok_or_else(broken)
}

/// 今の版。知識がなければ `None`
pub(crate) fn newest(conn: &Connection, own: Ulid) -> Result<Option<u64>, StoreError> {
    let sql = "SELECT max(version) FROM knowledge_versions WHERE id = ?1";
    let mut found = conn.prepare_cached(sql)?;
    Ok(found.query_row([own.to_string()], |row| row.get(0))?)
}

/// 知識の行
pub(crate) struct Whole {
    pub(crate) state: State,
    pub(crate) replaced_by: Option<Ulid>,
    pub(crate) rev: u64,
}

/// ない知識なら `None`
pub(crate) fn whole(conn: &Connection, own: Ulid) -> Result<Option<Whole>, StoreError> {
    let sql = "SELECT state, replaced_by, rev FROM knowledge WHERE id = ?1";
    let read = |row: &Row| {
        Ok(Whole {
            state: State::from_name(&row.get::<_, String>(0)?).ok_or_else(broken)?,
            replaced_by: id_or_none(row, 1)?,
            rev: row.get(2)?,
        })
    };
    let mut found = conn.prepare_cached(sql)?;
    let found = found.query_row([own.to_string()], |row| Ok(read(row)));
    found.optional()?.transpose()
}

/// 採用を決めるときに読むもの
pub(crate) fn current(conn: &Connection, own: Ulid) -> Result<Option<Current>, StoreError> {
    let Some(version) = newest(conn, own)? else {
        return Ok(None);
    };
    let whole = whole(conn, own)?.ok_or_else(broken)?;
    Ok(Some(Current {
        version,
        rev: whole.rev,
        state: whole.state,
        evidence: evidence(conn, own)?,
        relations: relations(conn, own)?,
    }))
}

/// 取り消していない根拠を、足した順に
pub(crate) fn evidence(
    conn: &Connection,
    own: Ulid,
) -> Result<Vec<(Ulid, Ref, Proof)>, StoreError> {
    let mut all = Vec::new();
    let sql = "SELECT id, ref, role FROM evidence WHERE knowledge = ?1 AND cancelled IS NULL
               ORDER BY id";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query([own.to_string()])?;
    while let Some(row) = rows.next()? {
        let to = cited(conn, &row.get::<_, String>(1)?)?;
        let role = Proof::from_name(&row.get::<_, String>(2)?).ok_or_else(broken)?;
        all.push((id(row, 0)?, to.map(|own| own.body), role));
    }
    Ok(all)
}

/// 根拠の中身を、足した順に。`op` がなければ取り消していないもの、あれば、その操作で取り消したもの。読む相手によらず、全部を
/// 入れる
pub(crate) fn kept(
    conn: &Connection,
    own: Ulid,
    op: Option<&str>,
) -> Result<Vec<Kept>, StoreError> {
    let sql = "SELECT ref, role, depth, excerpt, note, id FROM evidence
               WHERE knowledge = ?1 AND cancelled IS ?2 ORDER BY id";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query((own.to_string(), op))?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let text = |at| -> Result<Option<Worded>, StoreError> {
            let own = id_or_none(row, at)?;
            own.map(|id| {
                let body = words(conn, id)?;
                Ok(Worded { id, body })
            })
            .transpose()
        };
        all.push(Kept {
            id: id(row, 5)?,
            to: cited(conn, &row.get::<_, String>(0)?)?.map(|own| own.body),
            role: Proof::from_name(&row.get::<_, String>(1)?).ok_or_else(broken)?,
            depth: Depth::from_name(&row.get::<_, String>(2)?).ok_or_else(broken)?,
            excerpt: text(3)?,
            note: text(4)?,
        });
    }
    Ok(all)
}

/// 前提、一般化、置き換えのすべて。置き換えには、置き換え先も入れる
pub(crate) fn edges(conn: &Connection) -> Result<Vec<(Relation, Ulid, Ulid)>, StoreError> {
    let sql = "SELECT kind, knowledge, other FROM relations
                 WHERE removed IS NULL AND kind IN ('premise', 'general', 'supersedes')
               UNION SELECT 'supersedes', replaced_by, id FROM knowledge
                 WHERE replaced_by IS NOT NULL";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query([])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let kind = Relation::from_name(&row.get::<_, String>(0)?).ok_or_else(broken)?;
        all.push((kind, id(row, 1)?, id(row, 2)?));
    }
    Ok(all)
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

/// 外したものも含めた、一つの関係
pub(crate) fn relation(conn: &Connection, own: Ulid) -> Result<(Ulid, Relation, Obj), StoreError> {
    let sql = "SELECT kind, other, version FROM relations WHERE id = ?1";
    let read = |row: &Row| {
        let kind = Relation::from_name(&row.get::<_, String>(0)?).ok_or_else(broken)?;
        Ok((own, kind, object(id(row, 1)?, row.get(2)?)?))
    };
    conn.query_row(sql, [own.to_string()], |row| Ok(read(row)))?
}

/// 取り消したものも含めた、一つの根拠の、参照の列と役割
pub(crate) fn proof(conn: &Connection, own: Ulid) -> Result<(String, Proof), StoreError> {
    let sql = "SELECT ref, role FROM evidence WHERE id = ?1";
    let read = |row: &Row| {
        let role = Proof::from_name(&row.get::<_, String>(1)?).ok_or_else(broken)?;
        Ok((row.get(0)?, role))
    };
    conn.query_row(sql, [own.to_string()], |row| Ok(read(row)))?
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
        let sql = "INSERT INTO knowledge(id, state, rev, changed, shown, shown_rev, op_id)
                   VALUES (?1, 'current', 1, ?2, ?2, 1, ?2)";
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

/// 根拠を足す。抜粋がなくても、指す先のすべての値が分からなければ断る（KBP-8）
pub(crate) fn save_evidence(
    tx: &Transaction,
    own: &Evidence,
    op: &str,
    at: Time,
) -> Result<(), ChangeError> {
    let to = own.to.clone().map(|own| own.body);
    let basis = to.basis()?.ok_or_else(|| to.unknown_source())?;
    if let Some(own) = basis.unknown(&scopes::known(tx, &basis)?) {
        let refs = own.obj.into_iter().collect();
        let own = Reject::from(own.reason);
        return Err(Reject { refs, ..own }.into());
    }
    write(
        tx,
        "INSERT INTO evidence(id, knowledge, ref, role, depth, excerpt, note, copied_from, op_id,
                              cause)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            own.id.to_string(),
            own.knowledge.to_string(),
            own.to.column(),
            own.role.name(),
            own.depth.name(),
            own.excerpt.map(|own| own.to_string()),
            own.note.map(|own| own.to_string()),
            own.copied_from.map(|own| own.to_string()),
            op,
            cause::of(tx, &to)?.column()
        ],
    )?;
    Ok(records::taken(tx, own, &to, at)?)
}

fn refused(reason: Reason, obj: Obj) -> ChangeError {
    let refs = vec![obj];
    let own = reason.into();
    Reject { refs, ..own }.into()
}

/// 操作の全部を当てた後に、取り消していない根拠の、参照と役割が重なっていないか。参照の中の文字は、書くたびに
/// 別のIDになるので、文字に戻して比べる
pub(crate) fn check_evidence(conn: &Connection, own: Ulid) -> Result<(), ChangeError> {
    let mut once = BTreeSet::new();
    let mut all = evidence(conn, own)?.into_iter();
    match all.all(|(_, to, role)| once.insert((to.to_string(), role))) {
        true => Ok(()),
        false => Err(Reason::EvidenceRepeated.into()),
    }
}

pub(crate) fn relate(
    tx: &Transaction,
    (id, own, kind, to): (Ulid, Ulid, Relation, Obj),
    copied_from: Option<Ulid>,
    op: &str,
) -> Result<(), ChangeError> {
    if scopes::value(tx, to)?.is_none() {
        return Err(refused(Reason::NoKnowledge, to));
    }
    let held = relations(tx, own)?;
    if held
        .iter()
        .any(|(_, old, at)| *old == kind && at.id() == to.id())
    {
        return Err(Reason::BadRelation.into());
    }
    let sql = "INSERT INTO relations(id, knowledge, kind, other, version, copied_from, op_id)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
    let from = copied_from.map(|own| own.to_string());
    let [id, own, other] = [id, own, to.id()].map(|own| own.to_string());
    Ok(write(
        tx,
        sql,
        (id, own, kind.name(), other, to.part(), from, op),
    )?)
}

/// 取り消したものも含めた、根拠の指す先
pub(crate) fn pointing(conn: &Connection, own: Ulid) -> Result<Cause, StoreError> {
    let mut found = conn.prepare_cached("SELECT cause FROM evidence WHERE id = ?1")?;
    let own: String = found.query_row([own.to_string()], |row| row.get(0))?;
    cause::read(&own)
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

/// 版の中身。文章は、IDのまま
pub(crate) fn load(conn: &Connection, obj: Obj) -> Result<Knowledge<Ulid>, StoreError> {
    let key = (obj.id().to_string(), obj.part());
    let texts = |sql: &str| -> Result<Vec<Ulid>, StoreError> {
        let mut found = conn.prepare_cached(sql)?;
        let mut rows = found.query((&key.0, key.1))?;
        let mut all = Vec::new();
        while let Some(row) = rows.next()? {
            all.push(id(row, 0)?);
        }
        Ok(all)
    };
    let word = |kind: &str| {
        texts(&format!(
            "SELECT word FROM version_words
             WHERE id = ?1 AND version = ?2 AND kind = '{kind}' ORDER BY n"
        ))
    };
    let (topics, cues) = (word("topic")?, word("cue")?);
    let sql = "SELECT body FROM version_exceptions WHERE id = ?1 AND version = ?2 ORDER BY n";
    let exceptions = texts(sql)?;
    let sql = "SELECT work FROM version_works WHERE id = ?1 AND version = ?2 ORDER BY n";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query((&key.0, key.1))?;
    let mut works = Vec::new();
    while let Some(row) = rows.next()? {
        works.push(Work::from_name(&row.get::<_, String>(0)?).ok_or_else(broken)?);
    }
    let sql = "SELECT kind, title, summary, applies_when, not_when, env_note, checked_scope, body,
                      support, impact
               FROM knowledge_versions WHERE id = ?1 AND version = ?2";
    let read = |row: &Row| -> Result<_, StoreError> {
        let name = |at: usize| row.get::<_, String>(at);
        Ok(Knowledge {
            sort: Sort::from_name(&name(0)?).ok_or_else(broken)?,
            title: id(row, 1)?,
            summary: id(row, 2)?,
            applies_when: id_or_none(row, 3)?,
            not_when: id_or_none(row, 4)?,
            env_note: id_or_none(row, 5)?,
            exceptions,
            checked_scope: id(row, 6)?,
            body: id(row, 7)?,
            works,
            topics,
            cues,
            support: Support::from_name(&name(8)?).ok_or_else(broken)?,
            impact: Impact::from_name(&name(9)?).ok_or_else(broken)?,
        })
    };
    let mut found = conn.prepare_cached(sql)?;
    let found = found.query_row((&key.0, key.1), |row| Ok(read(row)));
    found.optional()?.ok_or_else(broken)?
}

/// 版 `?2` と、取り消しで中身を写したなら、その元をたどった版
pub(crate) const SAME: &str = "WITH RECURSIVE same(version) AS (
      VALUES (?2) UNION SELECT before FROM same
        JOIN decision_reviews AS r ON r.made = same.version
        JOIN decisions ON decisions.id = r.decision AND knowledge = ?1)";

/// 版の、本文の元。読む相手によらず、全部を入れる
pub(crate) fn basis(conn: &Connection, obj: Obj) -> Result<Vec<Ref>, StoreError> {
    let sql = "SELECT ref FROM refs WHERE obj = ?1 AND role = 'basis' ORDER BY n";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query([obj.to_string()])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        all.push(cited(conn, &row.get::<_, String>(0)?)?.map(|own| own.body));
    }
    Ok(all)
}

/// 相手の側から、矛盾の関係で結んだ知識の、今の版。読む相手によらず、全部を入れる
pub(crate) fn opposed(conn: &Connection, own: Ulid) -> Result<Vec<Obj>, StoreError> {
    let sql = "SELECT knowledge FROM relations
               WHERE other = ?1 AND kind = 'conflict' AND removed IS NULL ORDER BY id";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query([own.to_string()])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let own = id(row, 0)?;
        all.push(object(own, newest(conn, own)?.ok_or_else(broken)?)?);
    }
    Ok(all)
}

/// 版の中身と、版によらない今の状態。読む相手によらず、全部を入れる
pub(crate) fn held(conn: &Connection, obj: Obj) -> Result<Held, StoreError> {
    let exists = |sql: &str, given: &[&dyn ToSql]| conn.prepare_cached(sql)?.exists(given);
    let id = obj.id().to_string();
    let basis = basis(conn, obj)?.iter().map(Ref::to_string).collect();
    // 取り消しで戻した版は、中身を写した元の版と同じに見る
    let slip = format!(
        "{SAME} SELECT 1 FROM decisions JOIN same ON made = same.version
         WHERE knowledge = ?1 AND needed = 'author'"
    );
    Ok(Held {
        obj,
        own: Target {
            now: current(conn, obj.id())?.ok_or_else(broken)?,
            own: load(conn, obj)?.try_map(|_, id| words(conn, id))?,
            value: scopes::value(conn, obj)?.ok_or_else(broken)?,
            basis,
            examples: examples::all(conn, obj.id())?,
            unseen: Vec::new(),
        },
        opposed: opposed(conn, obj.id())?,
        slip: exists(&slip, &[&id, &obj.part()])?,
    })
}

/// 版を書いた人と、日時
pub(crate) fn written(conn: &Connection, own: Obj) -> Result<(By, u64), StoreError> {
    let sql = "SELECT author_kind, author_id, at FROM knowledge_versions
               JOIN operations USING (op_id) WHERE id = ?1 AND version = ?2";
    let read = |row: &Row| {
        let by = read_by(&row.get::<_, String>(0)?, id(row, 1)?).ok_or_else(broken)?;
        Ok((by, unsigned(row, 2)?))
    };
    let mut found = conn.prepare_cached(sql)?;
    let key = (own.id().to_string(), own.part());
    let found = found.query_row(key, |row| Ok(read(row)));
    found.optional()?.ok_or_else(broken)?
}

/// 版の案を書いた人。操作の行がまだなくても読める
pub(crate) fn author(conn: &Connection, own: Obj) -> Result<By, StoreError> {
    let sql =
        "SELECT author_kind, author_id FROM knowledge_versions WHERE id = ?1 AND version = ?2";
    let read = |row: &Row| read_by(&row.get::<_, String>(0)?, id(row, 1)?).ok_or_else(broken);
    let mut found = conn.prepare_cached(sql)?;
    let key = (own.id().to_string(), own.part());
    found.query_row(key, |row| Ok(read(row)))?
}
