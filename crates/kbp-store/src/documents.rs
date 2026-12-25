//! 元か根拠に使った、Gitの文書（`docs/detail.md` の7章「知識の元と根拠に使う」）。取り込み元とパスごとにIDを付け、公開範囲の
//! 値は、いつも今の登録から決まるものにする。

use kbp_rules::change::{Field, NewText};
use kbp_rules::collection::{Collection, Document, Settings};
use kbp_rules::ids::Ulid;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::refs::Ref;
use kbp_rules::visibility::Scope;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::change::{broken, id, id_or_none, millis, write, write_words};
use crate::changes::position;
use crate::scopes::{Reading, Reads, Values, reads};
use crate::store::{Now, hashed_id};
use crate::{StoreError, collection};

fn object(id: Ulid) -> Result<Obj, StoreError> {
    Obj::new(Kind::Document, id, None).ok_or_else(broken)
}

/// 覚えている文書。まだ使っていなければ `None`
pub(crate) fn find(conn: &Connection, own: &Document) -> Result<Option<Obj>, StoreError> {
    let sql = "SELECT d.id FROM documents AS d JOIN collections AS c ON c.id = d.collection
               LEFT JOIN texts AS t ON t.id = d.path
               WHERE c.repo = ?1 AND ((?2 IS NULL AND d.path IS NULL)
                                      OR (t.body = ?2 AND t.erasures = 0))";
    let mut found = conn.prepare_cached(sql)?;
    let row = found.query_row((own.repo.as_str(), &own.path), |row| Ok(id(row, 0)));
    row.optional()?.map(|own| object(own?)).transpose()
}

/// 登録から決まる値。取り込み元に登録したことがなければ `None`
pub(crate) fn scope(all: &[Collection], own: &Document) -> Option<Scope> {
    let found = all.iter().find(|one| one.repo == own.repo)?;
    Some(found.settings.scope_at(own.path.as_deref()))
}

/// 使った文書のすべてと、取り込み元、パスの文章のID。コミットの全体なら、パスは `None`
pub(crate) fn all(conn: &Connection) -> Result<Vec<(Obj, Ulid, Option<Ulid>)>, StoreError> {
    let mut found = conn.prepare("SELECT id, collection, path FROM documents ORDER BY id")?;
    let mut rows = found.query([])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        all.push((object(id(row, 0)?)?, id(row, 1)?, id_or_none(row, 2)?));
    }
    Ok(all)
}

/// 一つの文書の値。消したパスは、どのファイルか分からないので、コミットの全体と同じにする
pub(crate) fn value(
    conn: &Connection,
    settings: &Settings,
    path: Option<Ulid>,
) -> Result<Scope, StoreError> {
    let sql = "SELECT body FROM texts WHERE id = ?1 AND erasures = 0";
    let mut found = conn.prepare_cached(sql)?;
    let path = path.map(|own| own.to_string());
    let path: Option<String> = found.query_row([path], |row| row.get(0)).optional()?;
    Ok(settings.scope_at(path.as_deref()))
}

/// 登録を変えた後の、その取り込み元の、使った文書の値
pub(crate) fn readings(conn: &Connection, of: Ulid) -> Result<Vec<Reading>, StoreError> {
    let own = collection::all(conn)?.into_iter().find(|own| own.id == of);
    let settings = own.ok_or_else(broken)?.settings;
    let generation = position(conn)?.generation;
    let mut read = Vec::new();
    for (obj, _, path) in all(conn)?.into_iter().filter(|own| own.1 == of) {
        let count = reads(conn, obj)?;
        read.push(Reading {
            obj,
            reads: Reads { generation, count },
            seen: None,
            value: value(conn, &settings, path)?,
        });
    }
    Ok(read)
}

impl Now<'_> {
    /// 登録してある取り込み元の文書を、この操作で使うものとして覚える。もう覚えていれば、何もしない。
    /// 使えるかは、見ない。断る操作では、一緒に取り消される
    pub fn use_documents<'a>(
        &self,
        refs: impl IntoIterator<Item = &'a Ref>,
    ) -> Result<(), StoreError> {
        let mut registered = None;
        for own in refs.into_iter().filter(|own| own.is_git()) {
            let Some(own) = own.document() else {
                continue;
            };
            let all = match &registered {
                Some(own) => own,
                None => registered.insert(self.collections()?),
            };
            let found = all.iter().find(|one| one.repo == own.repo);
            if let (Some(of), None) = (found, find(self.tx, &own)?) {
                put(self.tx, &own, of, (self.op, self.at))?;
            }
        }
        Ok(())
    }
}

fn put(
    tx: &Transaction,
    own: &Document,
    of: &Collection,
    (op, at): (Ulid, kbp_rules::ids::Time),
) -> Result<(), StoreError> {
    // パスからは決めない。消した後に、照合値から言い当てられないようにするため
    let sql = "SELECT count(*) FROM documents";
    let count: u64 = tx.query_row(sql, [], |row| row.get(0))?;
    let named = |what| hashed_id(at, &format!("document {op} {what} {count}"));
    let obj = object(named("id"))?;
    let path = own.path.as_ref().map(|body| NewText {
        id: named("path"),
        obj,
        field: Field::Reference,
        body: body.clone(),
    });
    if let Some(own) = &path {
        write_words(tx, own, op)?;
    }
    let sql = "INSERT INTO documents(id, collection, path, op_id) VALUES (?1, ?2, ?3, ?4)";
    let path = path.map(|own| own.id.to_string());
    let row = params![
        obj.id().to_string(),
        of.id.to_string(),
        path,
        op.to_string()
    ];
    write(tx, sql, row)?;
    let value = of.settings.scope_at(own.path.as_deref());
    Values::new(tx, op.to_string(), millis(at)?).begin(obj, value)
}
