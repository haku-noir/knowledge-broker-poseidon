//! 知識に付いた照合例（`docs/detail.md` の5章「照合例」）の、読み込みと保存。

use kbp_rules::ids::Ulid;
use kbp_rules::matching::{Example, Side};
use kbp_rules::objects::Obj;
use kbp_rules::visibility::Ai;
use rusqlite::{Connection, OptionalExtension, Row, Transaction};

use crate::change::{broken, id, words, write};
use crate::{Apart, Found, StoreError, View};

/// 例と、足した変更案の版
fn read(row: &Row) -> Result<(Example, Obj), StoreError> {
    let own = Example {
        id: id(row, 0)?,
        side: Side::from_name(&row.get::<_, String>(1)?).ok_or_else(broken)?,
        text: row.get(2)?,
    };
    let of = Obj::parse(&row.get::<_, String>(3)?).ok_or_else(broken)?;
    Ok((own, of))
}

/// 知識の、外していない例を、足した順に。読む相手によらず、全部を入れる
fn rows(conn: &Connection, own: Ulid) -> Result<Vec<(Example, Obj)>, StoreError> {
    let sql = "SELECT e.id, field, body, obj FROM examples AS e JOIN texts USING (id)
               WHERE knowledge = ?1 AND removed IS NULL ORDER BY e.id";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query([own.to_string()])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        all.push(read(row)?);
    }
    Ok(all)
}

/// [`rows`] の、例だけ
pub(crate) fn all(conn: &Connection, own: Ulid) -> Result<Vec<Example>, StoreError> {
    Ok(rows(conn, own)?.into_iter().map(|own| own.0).collect())
}

/// 文 `own` を、知識の例にする
pub(crate) fn put(tx: &Transaction, of: Ulid, own: Ulid, op: &str) -> Result<(), StoreError> {
    let sql = "INSERT INTO examples(id, knowledge, op_id) VALUES (?1, ?2, ?3)";
    write(tx, sql, (own.to_string(), of.to_string(), op))
}

/// 例を外すか、`op` がなければ戻し、持っている知識を返す
pub(crate) fn turn(tx: &Transaction, own: Ulid, op: Option<&str>) -> Result<Ulid, StoreError> {
    let key = own.to_string();
    write(
        tx,
        "UPDATE examples SET removed = ?2 WHERE id = ?1",
        (&key, op),
    )?;
    let sql = "SELECT knowledge FROM examples WHERE id = ?1";
    tx.query_row(sql, [key], |row| Ok(id(row, 0)))?
}

impl View<'_> {
    /// 知識の、外していない例を、足した順に。送れない文の例は `None`
    pub(crate) fn examples(&self, own: Ulid) -> Result<Vec<(Ulid, Option<Exampled>)>, StoreError> {
        let all = rows(self.tx, own)?.into_iter().map(|(own, of)| {
            let id = own.id;
            let found = self.pass(of, |value| Ok(value.ai))?;
            Ok((
                id,
                match found {
                    Found::Shown(ai) => Some(Exampled { own, of, ai }),
                    _ => None,
                },
            ))
        });
        all.collect()
    }

    /// 外したものも含めた、一つの例の側と文。ない例なら `None`
    pub(crate) fn example(&self, own: Ulid) -> Result<Option<(Side, Apart)>, StoreError> {
        let sql = "SELECT id, field, '', obj FROM examples JOIN texts USING (id) WHERE id = ?1";
        let mut found = self.tx.prepare_cached(sql)?;
        let found = found.query_row([own.to_string()], |row| Ok(read(row)));
        let Some((own, of)) = found.optional()?.transpose()? else {
            return Ok(None);
        };
        let text = self.pass(of, |value| Ok((words(self.tx, own.id)?, value.ai)))?;
        let text = match text {
            Found::Shown(text) => Some(text),
            _ => None,
        };
        Ok(Some((own.side, Some(text))))
    }
}

/// 読む相手に送れる照合例
pub struct Exampled {
    pub own: Example,
    /// 足した変更案の版と、その値。文の値になる
    pub of: Obj,
    pub ai: Ai,
}
