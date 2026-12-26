//! 資料の台帳の、読み込みと保存。どの版が今のもので、どの版が失われたかも、ここで決める。

use kbp_rules::ids::{Time, Ulid};
use kbp_rules::material::{Archived, Class, Current, File, Material};
use kbp_rules::objects::{Kind, Obj};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use crate::change::{broken, id, id_or_none, internal, words, write};
use crate::changes::unsigned;
use crate::revs::{Counter, next_number};
use crate::{StoreError, scopes};

pub(crate) fn object(id: Ulid, version: u64) -> Result<Obj, StoreError> {
    Obj::new(Kind::Source, id, Some(version)).ok_or_else(broken)
}

/// 今の版。資料がなければ `None`
pub(crate) fn newest(conn: &Connection, own: Ulid) -> Result<Option<u64>, StoreError> {
    let sql = "SELECT max(version) FROM source_versions WHERE id = ?1";
    let mut found = conn.prepare_cached(sql)?;
    Ok(found.query_row([own.to_string()], |row| row.get(0))?)
}

/// 改訂を決めるときに読むもの
pub(crate) fn current(conn: &Connection, own: Ulid) -> Result<Option<Current>, StoreError> {
    let Some(version) = newest(conn, own)? else {
        return Ok(None);
    };
    let value = scopes::value(conn, object(own, version)?)?;
    Ok(Some(Current {
        version,
        value: value.ok_or_else(broken)?,
        next: next_number(conn, Counter::Version(Kind::Source, own))?,
        archive: conn
            .prepare_cached("SELECT old IS NOT NULL FROM source_versions WHERE id = ?1")?
            .query_row([own.to_string()], |row| row.get(0))?,
    }))
}

/// 版を書く。中の文章は、先に書いておく。版の行は最後に書く。先に書くと、DBが、目次とファイルを断る
pub(crate) fn save(
    tx: &Transaction,
    obj: Obj,
    own: &Material<Ulid>,
    op: &str,
) -> Result<(), StoreError> {
    let version = obj.part().ok_or_else(|| internal("版のない資料"))?;
    let (id, text) = (obj.id().to_string(), |own: &Ulid| own.to_string());
    for ([heading, place], at) in own.toc.iter().zip(1_u32..) {
        let sql = "INSERT INTO source_toc(id, version, n, heading, place)
                   VALUES (?1, ?2, ?3, ?4, ?5)";
        write(tx, sql, (&id, version, at, text(heading), text(place)))?;
    }
    for (own, at) in own.files.iter().zip(1_u32..) {
        let sql = "INSERT INTO source_files(id, version, n, name, sha256, bytes)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
        let bytes = i64::try_from(own.bytes).map_err(|_| internal("大きすぎるファイル"))?;
        let row = (&id, version, at, text(&own.name), &own.sha256, bytes);
        write(tx, sql, row)?;
    }
    write(
        tx,
        "INSERT INTO source_versions(id, version, class, title, summary, place, caution, terms,
                                     version_check, self_made, op_id, old, records)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            id,
            version,
            own.class.name(),
            text(&own.title),
            text(&own.summary),
            text(&own.place),
            own.caution.as_ref().map(text),
            own.terms.as_ref().map(text),
            own.version_check.as_ref().map(text),
            own.own,
            op,
            own.archive.as_ref().map(|own| text(&own.old)),
            own.archive.as_ref().map(|own| own.records as i64)
        ],
    )
}

/// 版を書いた日時
pub(crate) fn written_at(conn: &Connection, obj: Obj) -> Result<Time, StoreError> {
    let sql = "SELECT at FROM source_versions JOIN operations USING (op_id)
               WHERE id = ?1 AND version = ?2";
    let mut found = conn.prepare_cached(sql)?;
    let row = (obj.id().to_string(), obj.part());
    Ok(Time(found.query_row(row, |row| Ok(unsigned(row, 0)))??))
}

/// 版の中身。行がなければ `None`
pub(crate) fn load(conn: &Connection, obj: Obj) -> Result<Option<Material>, StoreError> {
    let key = (obj.id().to_string(), obj.part());
    let sql = "SELECT class, title, summary, place, caution, terms, version_check, self_made,
                      old, records
               FROM source_versions WHERE id = ?1 AND version = ?2";
    let read = |row: &Row| -> Result<Material<Ulid>, StoreError> {
        let class = Class::from_name(&row.get::<_, String>(0)?).ok_or_else(broken)?;
        Ok(Material {
            class,
            title: id(row, 1)?,
            summary: id(row, 2)?,
            place: id(row, 3)?,
            caution: id_or_none(row, 4)?,
            terms: id_or_none(row, 5)?,
            version_check: id_or_none(row, 6)?,
            own: row.get(7)?,
            toc: Vec::new(),
            files: Vec::new(),
            archive: match id_or_none(row, 8)? {
                Some(old) => Some(Archived {
                    old,
                    records: unsigned(row, 9)?,
                }),
                None => None,
            },
        })
    };
    let mut found = conn.prepare_cached(sql)?;
    let found = found.query_row((&key.0, key.1), |row| Ok(read(row)));
    let Some(mut own) = found.optional()?.transpose()? else {
        return Ok(None);
    };
    let sql = "SELECT heading, place FROM source_toc WHERE id = ?1 AND version = ?2 ORDER BY n";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query((&key.0, key.1))?;
    while let Some(row) = rows.next()? {
        own.toc.push([id(row, 0)?, id(row, 1)?]);
    }
    let sql =
        "SELECT name, sha256, bytes FROM source_files WHERE id = ?1 AND version = ?2 ORDER BY n";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query((&key.0, key.1))?;
    while let Some(row) = rows.next()? {
        own.files.push(File {
            name: id(row, 0)?,
            sha256: row.get(1)?,
            bytes: unsigned(row, 2)?,
        });
    }
    own.try_map(|_, id| words(conn, id)).map(Some)
}
