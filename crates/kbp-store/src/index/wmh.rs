//! 索引に入れた、WMHの報告と文書（`docs/detail.md` の7章「WMHの報告と文書」）。取り込み元の読み直しと外す処理が触れないように、
//! 別の表に入れる。公開範囲の値は持たない。原本のDBの `scopes` にある。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::ids::{Time, Ulid};
use kbp_rules::markdown::Document;
use kbp_rules::objects::Obj;
use kbp_rules::search::{Found, Kinds, Part, Query};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};

use super::{Documents, Index, left, named, told};
use crate::change::millis;
use crate::{Position, StoreError, even, evened};

/// WMHの変化を読んだ所と、読めた様子
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WmhState {
    pub position: Position,
    /// 全部を並べ直すまで、前の記録を返さないか
    pub reload: bool,
    /// 最後に変化を読めた日時
    pub read_at: Time,
    pub checked_at: Time,
    pub unread: Option<String>,
}

/// 索引に入っている記録
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WmhRecord {
    row: i64,
    pub obj: Obj,
    pub version: Option<u64>,
    pub title: String,
    pub summary: String,
    pub updated_at: Time,
    /// 題を借りている作業
    pub task: Option<Obj>,
}

/// 索引に入れる記録
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WmhFile {
    pub obj: Obj,
    pub version: Option<u64>,
    pub title: String,
    pub summary: String,
    pub updated_at: Time,
    pub task: Option<Obj>,
    pub text: String,
}

/// 索引の、WMHの分
#[derive(Clone, Debug, Default)]
pub struct WmhHeld {
    /// まだ一度も読めていなければ `None`
    pub state: Option<WmhState>,
    pub records: Vec<WmhRecord>,
    /// 読み直すまで返さないもの。真は、並べ直したときのもので、`sync` が読む
    pub due: BTreeMap<Obj, bool>,
}

impl WmhHeld {
    /// `named` に、それか、題を借りている作業があるもの
    pub fn records_of<'a>(&'a self, named: &'a BTreeSet<Obj>) -> impl Iterator<Item = Obj> + 'a {
        let all = self.records.iter();
        let all = all.filter(|own| {
            named.contains(&own.obj) || own.task.is_some_and(|task| named.contains(&task))
        });
        all.map(|own| own.obj)
    }
}

/// 当てた件数と、外した記録
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WmhApplied {
    pub added: usize,
    pub changed: usize,
    pub removed: Vec<Obj>,
}

fn obj(own: String) -> rusqlite::Result<Obj> {
    named(own, Obj::parse)
}

fn held(conn: &Connection) -> rusqlite::Result<WmhHeld> {
    let time = |own: i64| Time(own.unsigned_abs());
    let sql = "SELECT generation, seq, reload, read_at, checked_at, unread FROM wmh_state";
    let state = conn.query_row(sql, [], |row| {
        let position = Position {
            generation: named(row.get(0)?, Ulid::parse)?,
            seq: row.get::<_, i64>(1)?.unsigned_abs(),
        };
        Ok(WmhState {
            position,
            reload: row.get(2)?,
            read_at: time(row.get(3)?),
            checked_at: time(row.get(4)?),
            unread: row.get(5)?,
        })
    });
    let mut found = conn.prepare(
        "SELECT id, obj, version, title, summary, updated_at, task FROM wmh_records ORDER BY id",
    )?;
    let records = found.query_map([], |row| {
        Ok(WmhRecord {
            row: row.get(0)?,
            obj: obj(row.get(1)?)?,
            version: row.get(2)?,
            title: row.get(3)?,
            summary: row.get(4)?,
            updated_at: time(row.get(5)?),
            task: row.get::<_, Option<String>>(6)?.map(obj).transpose()?,
        })
    })?;
    let records = records.collect::<rusqlite::Result<_>>()?;
    let mut found = conn.prepare("SELECT obj, listed FROM wmh_due")?;
    let due = found.query_map([], |row| Ok((obj(row.get(0)?)?, row.get(1)?)))?;
    Ok(WmhHeld {
        state: state.optional()?,
        records,
        due: due.collect::<rusqlite::Result<_>>()?,
    })
}

/// 読み直すまで返さないものに足す。変化で挙がったものは、並べ直したものでも、答える前に読む
fn queue<'a>(
    tx: &Transaction,
    all: impl IntoIterator<Item = &'a Obj>,
    listed: bool,
) -> rusqlite::Result<()> {
    let sql = "INSERT INTO wmh_due(obj, listed) VALUES (?1, ?2)
               ON CONFLICT DO UPDATE SET listed = min(listed, ?2)";
    let mut add = tx.prepare_cached(sql)?;
    for own in all {
        add.execute((own.to_string(), listed))?;
    }
    Ok(())
}

fn move_to(tx: &Transaction, to: Position, at: i64, reload: bool) -> rusqlite::Result<()> {
    let seq = i64::try_from(to.seq).unwrap_or(i64::MAX);
    tx.execute(
        "INSERT OR REPLACE INTO wmh_state(one, generation, seq, reload, read_at, checked_at, unread)
         VALUES (1, ?1, ?2, ?3, ?4, ?4, NULL)",
        (to.generation.to_string(), seq, reload, at),
    )?;
    Ok(())
}

/// 記録を外す。あったかを返す
fn remove(tx: &Transaction, own: Obj) -> rusqlite::Result<bool> {
    let sql = "DELETE FROM wmh_records WHERE obj = ?1";
    Ok(tx.prepare_cached(sql)?.execute([own.to_string()])? > 0)
}

fn put(tx: &Transaction, file: &WmhFile, done: &mut WmhApplied) -> rusqlite::Result<()> {
    let name = file.obj.to_string();
    let task = file.task.map(|own| own.to_string());
    let all = format!(
        "{:?}",
        (
            file.version,
            &file.title,
            &file.summary,
            file.updated_at.0,
            &task,
            &file.text
        )
    );
    let hash = Sha256::digest(all);
    let hash: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    let sql = "SELECT digest FROM wmh_records WHERE obj = ?1";
    let before: Option<String> = tx
        .prepare_cached(sql)?
        .query_row([&name], |row| row.get(0))
        .optional()?;
    match before {
        Some(own) if own == hash => return Ok(()),
        Some(_) => done.changed += 1,
        None => done.added += 1,
    }
    remove(tx, file.obj)?;
    let updated = i64::try_from(file.updated_at.0).unwrap_or(i64::MAX);
    tx.prepare_cached(
        "INSERT INTO wmh_records(obj, version, title, summary, updated_at, task, digest)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![
        name,
        file.version,
        file.title,
        file.summary,
        updated,
        task,
        hash
    ])?;
    let record = tx.last_insert_rowid();
    for (section, n) in Document::parse(&file.text).sections.iter().zip(1i64..) {
        let body = &file.text[section.own.bytes.clone()];
        tx.prepare_cached(
            "INSERT INTO wmh_sections(record, n, depth, heading, first, last, body)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?
        .execute(params![
            record,
            n,
            section.heading.map(|own| own.depth),
            section.heading.map(|own| own.text),
            section.own.lines.0,
            section.own.lines.1,
            body,
        ])?;
        tx.prepare_cached("INSERT INTO wmh_evened(section, body) VALUES (?1, ?2)")?
            .execute((tx.last_insert_rowid(), evened(body)))?;
    }
    Ok(())
}

impl Documents {
    pub fn wmh(&self) -> Result<WmhHeld, StoreError> {
        left(told(held(&self.0)))
    }

    /// 記録の節のすべて
    pub fn wmh_parts(&self, own: &WmhRecord) -> Result<Vec<Part>, StoreError> {
        left(told((|| {
            let sql = "SELECT depth, heading, first, last, body FROM wmh_sections
                       WHERE record = ?1 ORDER BY n";
            let mut found = self.0.prepare_cached(sql)?;
            let all = found.query_map([own.row], |row| {
                let depth: Option<usize> = row.get(0)?;
                Ok(Part {
                    heading: depth.zip(row.get(1)?),
                    lines: (row.get(2)?, row.get(3)?),
                    text: row.get(4)?,
                })
            })?;
            all.collect()
        })()))
    }

    /// 記録に当たった語
    pub fn wmh_found(&self, own: &WmhRecord, query: &Query) -> Result<Found, StoreError> {
        left(told((|| {
            let title = query.within(&even(&own.title), Kinds::default());
            let (mut heads, mut all) = (Kinds::default(), title);
            let sql = "SELECT s.heading, e.body FROM wmh_sections AS s
                       JOIN wmh_evened AS e ON e.section = s.id WHERE s.record = ?1 ORDER BY s.n";
            let mut found = self.0.prepare_cached(sql)?;
            let mut rows = found.query([own.row])?;
            while let Some(row) = rows.next()? {
                if let Some(heading) = row.get::<_, Option<String>>(0)? {
                    heads = query.within(&even(&heading), heads);
                }
                all = query.within(row.get_ref(1)?.as_str()?, all);
            }
            Ok(Found { title, heads, all })
        })()))
    }
}

impl Index {
    pub fn wmh(&self) -> Result<WmhHeld, StoreError> {
        told(held(&self.conn))
    }

    /// 変化を `to` まで読んだ。`named` は、読み直すまで返さない
    pub fn wmh_note(
        &mut self,
        to: Position,
        at: Time,
        named: &BTreeSet<Obj>,
    ) -> Result<(), StoreError> {
        let at = millis(at)?;
        self.write(|tx| {
            queue(tx, named, false)?;
            move_to(tx, to, at, false)
        })
    }

    /// `to` の位置を控えてから、入れるものを `listed` に並べ直した。並ばなかったものは外し、並んだものは、読み直すまで返さない
    pub fn wmh_reload(
        &mut self,
        to: Position,
        at: Time,
        listed: &BTreeSet<Obj>,
    ) -> Result<Vec<Obj>, StoreError> {
        let (all, at) = (self.wmh()?, millis(at)?);
        let gone: Vec<Obj> = all.records.iter().map(|own| own.obj).collect();
        let gone: Vec<Obj> = gone
            .into_iter()
            .filter(|own| !listed.contains(own))
            .collect();
        self.write(|tx| {
            for own in &gone {
                remove(tx, *own)?;
            }
            tx.execute("DELETE FROM wmh_due", [])?;
            queue(tx, listed, true)?;
            move_to(tx, to, at, false)
        })?;
        Ok(gone)
    }

    /// 相手が控えから戻ったので、並べ直すまで、どれも返さない
    pub fn wmh_reset(&mut self) -> Result<(), StoreError> {
        let all = self.wmh()?;
        self.write(|tx| {
            queue(tx, all.records.iter().map(|own| &own.obj), true)?;
            tx.execute("UPDATE wmh_state SET reload = 1", [])?;
            Ok(())
        })
    }

    /// 読めなかったことを書く。まだ一度も読めていなければ、何も書かない
    pub fn wmh_unread(&mut self, at: Time, why: &str) -> Result<(), StoreError> {
        let at = millis(at)?;
        self.write(|tx| {
            tx.execute(
                "UPDATE wmh_state SET checked_at = ?1, unread = ?2",
                (at, why),
            )?;
            Ok(())
        })
    }

    /// 読み直した分を当てる。`files` は入れるか入れ替え、`gone` は外す
    pub fn wmh_apply(&mut self, files: &[WmhFile], gone: &[Obj]) -> Result<WmhApplied, StoreError> {
        let mut done = WmhApplied::default();
        self.write(|tx| {
            for file in files {
                put(tx, file, &mut done)?;
            }
            for own in gone {
                if remove(tx, *own)? {
                    done.removed.push(*own);
                }
            }
            let sql = "DELETE FROM wmh_due WHERE obj = ?1";
            let mut read = tx.prepare_cached(sql)?;
            for own in files.iter().map(|own| &own.obj).chain(gone) {
                read.execute([own.to_string()])?;
            }
            Ok(())
        })?;
        Ok(done)
    }
}
