//! 見直しの印の、読み込みと保存。

use kbp_rules::actors::By;
use kbp_rules::change::{Item, State};
use kbp_rules::decision::item;
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::mark::{Mark, Marked};
use kbp_rules::objects::Obj;
use rusqlite::{Connection, Transaction};

use crate::change::{broken, cited, id, id_or_none, read_by, write};
use crate::changes::unsigned;
use crate::{Apart, Found, StoreError, View, knowledge};

/// 消していない印
pub struct Noted {
    pub kind: Mark,
    /// 理由。KBPが、反例と矛盾の印を付けたときはない
    pub reason: Apart,
    /// 相手の値の読み直しで付き、自動処理の担当もいなければ `None`
    pub by: Option<By>,
    pub at: Time,
}

/// 消していない印の、種類ときっかけ
fn live(conn: &Connection, own: Ulid) -> Result<Vec<(Mark, Option<String>)>, StoreError> {
    let sql = "SELECT kind, cause FROM review_marks WHERE knowledge = ?1 AND cleared IS NULL";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query([own.to_string()])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let kind = Mark::from_name(&row.get::<_, String>(0)?).ok_or_else(broken)?;
        all.push((kind, row.get(1)?));
    }
    Ok(all)
}

/// 印を付け、付けたかを返す。同じ種類ときっかけの、消していない印があれば、重ねない。きっかけの中の文字は、書くたびに
/// 別のIDになるので、文字に戻して比べる
pub(crate) fn put(
    tx: &Transaction,
    own: Ulid,
    kind: Mark,
    cause: Option<&str>,
    reason: Option<Ulid>,
    op: &str,
) -> Result<bool, StoreError> {
    let worded = |own: &str| Ok::<_, StoreError>(cited(tx, own)?.map(|own| own.body).to_string());
    let wanted = cause.map(worded).transpose()?;
    for (_, old) in live(tx, own)?.iter().filter(|own| own.0 == kind) {
        if old.as_deref().map(worded).transpose()? == wanted {
            return Ok(false);
        }
    }
    let sql = "INSERT INTO review_marks(knowledge, n, kind, cause, reason, op_id)
               SELECT ?1, count(*) + 1, ?2, ?3, ?4, ?5 FROM review_marks WHERE knowledge = ?1";
    let reason = reason.map(|own| own.to_string());
    write(tx, sql, (own.to_string(), kind.name(), cause, reason, op))?;
    Ok(true)
}

/// 印を消す。`kind` を省けば、全部
pub(crate) fn clear(
    tx: &Transaction,
    own: Ulid,
    kind: Option<Mark>,
    reason: Ulid,
    op: &str,
) -> Result<(), StoreError> {
    let sql = "UPDATE review_marks SET cleared = ?3, cleared_reason = ?4
               WHERE knowledge = ?1 AND kind = ifnull(?2, kind) AND cleared IS NULL";
    let row = (
        own.to_string(),
        kind.map(Mark::name),
        op,
        reason.to_string(),
    );
    tx.prepare_cached(sql)?.execute(row)?;
    Ok(())
}

impl View<'_> {
    /// 印を付けるか消す知識。なければ `None`
    pub(crate) fn marked(&self, own: Ulid) -> Result<Option<Marked>, StoreError> {
        let Some(newest) = knowledge::newest(self.tx, own)? else {
            return Ok(None);
        };
        let obj = knowledge::object(own, newest)?;
        Ok(Some(Marked {
            obj,
            state: knowledge::whole(self.tx, own)?.ok_or_else(broken)?.state,
            readable: matches!(self.pass(obj, |_| Ok(()))?, Found::Shown(())),
            live: live(self.tx, own)?.into_iter().map(|own| own.0).collect(),
        }))
    }

    /// 消していない印を、付けた順に
    pub(crate) fn notes(&self, own: Ulid) -> Result<Vec<Noted>, StoreError> {
        let sql = "SELECT kind, reason, by_kind, by_id, at FROM review_marks
                   JOIN operations USING (op_id) WHERE knowledge = ?1 AND cleared IS NULL
                   ORDER BY n";
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([own.to_string()])?;
        let mut all = Vec::new();
        while let Some(row) = rows.next()? {
            let by = row.get::<_, Option<String>>(2)?;
            let by = by.map(|kind| read_by(&kind, id(row, 3)?).ok_or_else(broken));
            all.push(Noted {
                kind: Mark::from_name(&row.get::<_, String>(0)?).ok_or_else(broken)?,
                reason: self.apart(id_or_none(row, 1)?)?,
                by: by.transpose()?,
                at: Time(unsigned(row, 4)?),
            });
        }
        Ok(all)
    }
}

/// 印だけが付いた知識。操作の行がまだないので、状態だけを読む
pub(crate) fn beside(conn: &Connection, own: Ulid) -> Result<Item, StoreError> {
    let mut found = conn.prepare_cached("SELECT state FROM knowledge WHERE id = ?1")?;
    let state: String = found.query_row([own.to_string()], |row| row.get(0))?;
    let state = State::from_name(&state).ok_or_else(broken)?;
    Ok(item(object(conn, own)?, state))
}

/// 今の版
pub(crate) fn object(conn: &Connection, own: Ulid) -> Result<Obj, StoreError> {
    knowledge::object(own, knowledge::newest(conn, own)?.ok_or_else(broken)?)
}
