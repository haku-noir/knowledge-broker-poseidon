//! 取り込み元の登録。変えるたびに行を足し、最後の行を今の登録とする。

use std::collections::BTreeMap;

use kbp_rules::change::NewText;
use kbp_rules::collection::{Back, Class, Collection, Rule, Settings};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::Obj;
use kbp_rules::refs::Repo;
use kbp_rules::scope::Wanted;
use kbp_rules::visibility::{External, Scope};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::StoreError;
use crate::change::{broken, id, words, write, write_words};
use crate::changes::unsigned;
use crate::store::{Store, hashed_id};
use crate::value::{ai_text, read_ai, read_scope, scope_text};

impl Store {
    /// 登録したもののすべて。取り外したものも入れる
    pub fn collections(&self) -> Result<Vec<Collection>, StoreError> {
        self.read_until(self.deadline(), |tx| all(tx))
    }

    /// 操作 `op` が書いた版の登録
    pub fn collections_written_by(&self, op: Ulid) -> Result<Vec<Collection>, StoreError> {
        let op = op.to_string();
        self.read_until(self.deadline(), |tx| chosen(tx, Some(&op), |_, own| own))
    }
}

/// 登録の新しい行を書く。型は、先に書く
pub(crate) fn save(tx: &Transaction, own: &Collection<Ulid>, op: &str) -> Result<(), StoreError> {
    let (id, settings) = (own.id.to_string(), &own.settings);
    if own.version == 1 {
        let sql = "INSERT INTO collections(id, repo, op_id) VALUES (?1, ?2, ?3)";
        write(tx, sql, (&id, own.repo.as_str(), op))?;
    }
    for (rule, n) in settings.rules.iter().zip(1_u32..) {
        write(
            tx,
            "INSERT INTO collection_rules(id, version, n, pattern, class, ai, external)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id,
                own.version,
                n,
                rule.pattern.to_string(),
                rule.class.name(),
                rule.wanted.ai.as_ref().map(ai_text),
                rule.wanted.external.map(External::name),
            ],
        )?;
    }
    write(
        tx,
        "INSERT INTO collection_versions(id, version, active, assigned, name, place, branch, scope,
                                         op_id, frozen)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            id,
            own.version,
            own.active,
            own.assigned,
            settings.name.to_string(),
            settings.place.to_string(),
            settings.branch.to_string(),
            scope_text(&settings.scope),
            op,
            own.frozen
        ],
    )
}

pub(crate) fn all(conn: &Connection) -> Result<Vec<Collection>, StoreError> {
    all_as(conn, |_, own| own)
}

/// `text` は、文章のIDと中身から、項目を作る
pub(crate) fn all_as<T>(
    conn: &Connection,
    text: impl Fn(Ulid, String) -> T,
) -> Result<Vec<Collection<T>>, StoreError> {
    chosen(conn, None, text)
}

/// 登録ごとに、最後の版。`by` があれば、その操作が書いた版だけ
fn chosen<T>(
    conn: &Connection,
    by: Option<&str>,
    text: impl Fn(Ulid, String) -> T,
) -> Result<Vec<Collection<T>>, StoreError> {
    let words = |id| Ok::<_, StoreError>(text(id, words(conn, id)?));
    let mut rules: BTreeMap<Ulid, Vec<Rule<T>>> = BTreeMap::new();
    let mut found = conn.prepare(
        "SELECT id, pattern, class, ai, external FROM collection_rules AS own
         WHERE version = (SELECT max(version) FROM collection_versions
                          WHERE id = own.id AND (?1 IS NULL OR op_id = ?1))
         ORDER BY id, n",
    )?;
    let mut rows = found.query([by])?;
    while let Some(row) = rows.next()? {
        let (class, ai): (String, Option<String>) = (row.get(2)?, row.get(3)?);
        let external: Option<String> = row.get(4)?;
        let read = |own: String| External::from_name(&own).ok_or_else(broken);
        let own = Rule {
            pattern: words(id(row, 1)?)?,
            class: Class::from_name(&class).ok_or_else(broken)?,
            wanted: Wanted {
                ai: ai.map(|own| read_ai(&own).ok_or_else(broken)).transpose()?,
                external: external.map(read).transpose()?,
            },
        };
        rules.entry(id(row, 0)?).or_default().push(own);
    }
    let mut found = conn.prepare(
        "SELECT id, repo, max(version), active, assigned, name, place, branch, scope, frozen
         FROM collection_versions AS own JOIN collections USING (id)
         WHERE ?1 IS NULL OR own.op_id = ?1 GROUP BY id ORDER BY id",
    )?;
    let mut rows = found.query([by])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let (own, repo): (_, String) = (id(row, 0)?, row.get(1)?);
        let scope: String = row.get(8)?;
        all.push(Collection {
            id: own,
            version: unsigned(row, 2)?,
            repo: Repo::parse(&repo).ok_or_else(broken)?,
            active: row.get(3)?,
            assigned: row.get(4)?,
            frozen: row.get(9)?,
            settings: Settings {
                name: words(id(row, 5)?)?,
                place: words(id(row, 6)?)?,
                branch: words(id(row, 7)?)?,
                scope: read_scope(&scope).ok_or_else(broken)?,
                rules: rules.remove(&own).unwrap_or_default(),
            },
        });
    }
    Ok(all)
}

/// 操作 `op` の時点の名前（KBP-5）。消した文字は、消したまま
pub(crate) fn names_at(
    conn: &Connection,
    ids: &[Ulid],
    op: Ulid,
) -> Result<Vec<String>, StoreError> {
    let mut found = conn.prepare(
        "SELECT collection_versions.name FROM collection_versions JOIN operations USING (op_id)
         WHERE id = ?1 AND operations.rowid <= (SELECT rowid FROM operations WHERE op_id = ?2)
         ORDER BY version DESC LIMIT 1",
    )?;
    let mut all = Vec::new();
    for own in ids {
        let row = found.query_row([own.to_string(), op.to_string()], |row| Ok(id(row, 0)));
        if let Some(name) = row.optional()? {
            all.push(words(conn, name?)?);
        }
    }
    Ok(all)
}

/// 控えから戻した写しに、直した登録を書く。控えの行から厳しくなった分を返す
pub(crate) fn carry(
    tx: &Transaction,
    op: Ulid,
    at: Time,
    all: &[Back],
) -> Result<BTreeMap<Obj, Scope>, StoreError> {
    let mut denied = BTreeMap::new();
    for own in all {
        let mut n = 0;
        let mut ids = || {
            n += 1;
            hashed_id(at, &format!("carry {op} {} {n}", own.id))
        };
        let mut texts: Vec<NewText> = Vec::new();
        if let Some(new) = &own.new {
            let new = new.clone().placed(&mut ids, |text| texts.push(text));
            for text in &texts {
                write_words(tx, text, op)?;
            }
            save(tx, &new, &op.to_string())?;
        }
        if own.denied != Scope::OPEN {
            denied.insert(Obj::collection(own.id), own.denied.clone());
        }
    }
    Ok(denied)
}
