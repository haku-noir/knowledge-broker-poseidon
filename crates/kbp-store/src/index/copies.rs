//! 廃止した製品の記録の写しの節（`docs/detail.md` の7章「読む」）。文書とは別の表に入れ、取り込み元の読み直しと、外す処理が触れないようにする。

use std::collections::BTreeMap;

use kbp_rules::archive::Sections;
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::search::{Kinds, Part, Query};

use super::{Documents, Index, left, named, told};
use crate::change::millis;
use crate::{StoreError, evened};

/// 索引に入っている写し
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copied {
    row: i64,
    /// 読んだファイルの照合値。台帳と違えば、使わない
    pub sha256: String,
    /// 最後の記録の日時
    pub last_at: Time,
}

fn all(conn: &rusqlite::Connection) -> rusqlite::Result<BTreeMap<Ulid, Copied>> {
    let mut found = conn.prepare("SELECT source, id, sha256, last_at FROM copies")?;
    let all = found.query_map([], |row| {
        let own = Copied {
            row: row.get(1)?,
            sha256: row.get(2)?,
            last_at: Time(row.get::<_, i64>(3)?.unsigned_abs()),
        };
        Ok((named(row.get::<_, String>(0)?, Ulid::parse)?, own))
    })?;
    all.collect()
}

impl Documents {
    /// 資料のIDごとの、索引に入っている写し
    pub fn copies(&self) -> Result<BTreeMap<Ulid, Copied>, StoreError> {
        left(told(all(&self.0)))
    }

    /// `known` に、写しの本文にある語を足す。読むのは、この写しの節だけ
    pub fn within_copy(
        &self,
        own: &Copied,
        query: &Query,
        mut known: Kinds,
    ) -> Result<Kinds, StoreError> {
        left(told((|| {
            let sql =
                "SELECT e.body FROM copy_sections AS s JOIN copy_evened AS e ON e.section = s.id
                       WHERE s.copy = ?1 ORDER BY s.n";
            let mut found = self.0.prepare_cached(sql)?;
            let mut rows = found.query([own.row])?;
            while !query.is_whole(known) {
                let Some(row) = rows.next()? else {
                    break;
                };
                known = query.within(row.get_ref(0)?.as_str()?, known);
            }
            Ok(known)
        })()))
    }

    /// 写しの節のすべて。文は、節を示す文
    pub fn copy_parts(&self, own: &Copied) -> Result<Vec<Part>, StoreError> {
        left(told((|| {
            let sql = "SELECT first, last, body FROM copy_sections WHERE copy = ?1 ORDER BY n";
            let mut found = self.0.prepare_cached(sql)?;
            let all = found.query_map([own.row], |row| {
                Ok(Part {
                    heading: None,
                    lines: (row.get(0)?, row.get(1)?),
                    text: row.get(2)?,
                })
            })?;
            all.collect()
        })()))
    }
}

impl Index {
    /// 資料のIDごとの、索引に入っている写し
    pub(crate) fn copies(&self) -> Result<BTreeMap<Ulid, Copied>, StoreError> {
        told(all(&self.conn))
    }

    /// 台帳にない写しを外す
    pub(crate) fn drop_copies(&mut self, all: &[Ulid]) -> Result<(), StoreError> {
        if all.is_empty() {
            return Ok(());
        }
        self.write(|tx| {
            for own in all {
                tx.prepare_cached("DELETE FROM copies WHERE source = ?1")?
                    .execute([own.to_string()])?;
            }
            Ok(())
        })
    }

    /// 写し一つを、入れるか入れ替える
    pub(crate) fn put_copy(
        &mut self,
        source: Ulid,
        sha256: &str,
        own: &Sections,
    ) -> Result<(), StoreError> {
        let (source, last_at) = (source.to_string(), millis(own.last_at)?);
        self.write(|tx| {
            tx.prepare_cached("DELETE FROM copies WHERE source = ?1")?
                .execute([&source])?;
            tx.prepare_cached("INSERT INTO copies(source, sha256, last_at) VALUES (?1, ?2, ?3)")?
                .execute((&source, sha256, last_at))?;
            let copy = tx.last_insert_rowid();
            for (section, n) in own.all.iter().zip(1i64..) {
                tx.prepare_cached(
                    "INSERT INTO copy_sections(copy, n, first, last, body) VALUES (?1, ?2, ?3, ?4, ?5)",
                )?
                .execute((copy, n, section.lines.0, section.lines.1, &section.text))?;
                tx.prepare_cached("INSERT INTO copy_evened(section, body) VALUES (?1, ?2)")?
                    .execute((tx.last_insert_rowid(), evened(&section.bodies)))?;
                for key in &section.marks {
                    tx.prepare_cached(
                        "INSERT INTO old_refs(copy, key, n) VALUES (?1, ?2, ?3)",
                    )?
                    .execute((copy, key, n))?;
                }
            }
            Ok(())
        })
    }
}
