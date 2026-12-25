//! 見直しの印の、読み込みと保存。

use kbp_rules::actors::By;
use kbp_rules::cause::Cause;
use kbp_rules::change::{Item, State};
use kbp_rules::decision::item;
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::mark::{Mark, Marked};
use kbp_rules::objects::Obj;
use kbp_rules::visibility::Scope;
use rusqlite::{Connection, Row, Transaction};

use crate::change::{broken, id, id_or_none, read_by, write};
use crate::changes::unsigned;
use crate::{Apart, Found, StoreError, View, cause, knowledge, scopes};

/// 消していない印
pub struct Noted {
    pub kind: Mark,
    /// 理由。KBPが、反例と矛盾の印を付けたときはない
    pub reason: Apart,
    /// 相手の値の読み直しで付き、自動処理の担当もいなければ `None`
    pub by: Option<By>,
    pub at: Time,
}

/// 印を付け、新しく付いたきっかけを返す。同じ種類ときっかけの、消していない印があれば、重ねない
pub(crate) fn put(
    tx: &Transaction,
    own: Ulid,
    kind: Mark,
    causes: &[Cause],
    reason: Option<Ulid>,
    op: &str,
) -> Result<Vec<Cause>, StoreError> {
    let key = own.to_string();
    let sql = "SELECT count(*) + 1 FROM review_marks WHERE knowledge = ?1";
    let first: u64 = tx
        .prepare_cached(sql)?
        .query_row([&key], |row| row.get(0))?;
    let mut made = Vec::new();
    for cause in causes {
        let column = cause.column();
        let sql = "SELECT 1 FROM review_marks
                   WHERE (knowledge, kind, cause) = (?1, ?2, ?3) AND cleared IS NULL";
        if tx
            .prepare_cached(sql)?
            .exists((&key, kind.name(), &column))?
        {
            continue;
        }
        let sql = "INSERT INTO review_marks(knowledge, n, mark, kind, cause, reason, op_id)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
        let n = first + made.len() as u64;
        let reason = reason.map(|own| own.to_string());
        write(tx, sql, (&key, n, first, kind.name(), column, reason, op))?;
        made.push(cause.clone());
    }
    Ok(made)
}

/// 印の行を消し、それぞれのきっかけを返す
pub(crate) fn clear(
    tx: &Transaction,
    own: Ulid,
    rows: &[u64],
    reason: Ulid,
    op: &str,
) -> Result<Vec<Cause>, StoreError> {
    let mut all = Vec::new();
    for n in rows {
        let key = (own.to_string(), n);
        let sql = "UPDATE review_marks SET cleared = ?3, cleared_reason = ?4
                   WHERE (knowledge, n) = (?1, ?2)";
        write(tx, sql, (&key.0, n, op, reason.to_string()))?;
        let sql = "SELECT cause FROM review_marks WHERE (knowledge, n) = (?1, ?2)";
        let own: String = tx.prepare_cached(sql)?.query_row(key, |row| row.get(0))?;
        all.push(cause::read(&own)?);
    }
    Ok(all)
}

impl View<'_> {
    /// 印を付けるか消す知識。なければ `None`
    pub(crate) fn marked(&self, own: Ulid) -> Result<Option<Marked>, StoreError> {
        let Some(newest) = knowledge::newest(self.tx, own)? else {
            return Ok(None);
        };
        let obj = knowledge::object(own, newest)?;
        let value = scopes::value(self.tx, obj)?.ok_or_else(broken)?;
        Ok(Some(Marked {
            obj,
            state: knowledge::whole(self.tx, own)?.ok_or_else(broken)?.state,
            readable: matches!(self.pass(obj, |_| Ok(()))?, Found::Shown(())),
            live: self.live((obj, &value))?,
        }))
    }

    /// 消していない印のうち、きっかけを送れる行を、印ごとに、付けた順に。`of` は、印の付いた知識の版と、その値
    fn live(&self, of: (Obj, &Scope)) -> Result<Vec<(Mark, Vec<u64>)>, StoreError> {
        let sql = "SELECT n, mark, kind, cause FROM review_marks
                   WHERE knowledge = ?1 AND cleared IS NULL ORDER BY mark, n";
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([of.0.id().to_string()])?;
        let (mut all, mut last) = (Vec::<(Mark, Vec<u64>)>::new(), None);
        while let Some(row) = rows.next()? {
            if !self.sends(&cause::read(&row.get::<_, String>(3)?)?, of)? {
                continue;
            }
            let (n, mark): (u64, u64) = (row.get(0)?, row.get(1)?);
            if last != Some(mark) {
                let kind = Mark::from_name(&row.get::<_, String>(2)?).ok_or_else(broken)?;
                all.push((kind, Vec::new()));
                last = Some(mark);
            }
            all.last_mut().ok_or_else(broken)?.1.push(n);
        }
        Ok(all)
    }

    /// 消していない印のうち、きっかけを送れるものを、付けた順に。`of` は [`Self::live`] と同じ
    pub(crate) fn notes(&self, of: (Obj, &Scope)) -> Result<Vec<Noted>, StoreError> {
        let mut all = Vec::new();
        for (kind, rows) in self.live(of)? {
            let sql = "SELECT reason, by_kind, by_id, at FROM review_marks
                       JOIN operations USING (op_id) WHERE (knowledge, n) = (?1, ?2)";
            let read = |row: &Row| {
                let by = row.get::<_, Option<String>>(1)?;
                let by = by.map(|kind| read_by(&kind, id(row, 2)?).ok_or_else(broken));
                Ok::<_, StoreError>(Noted {
                    kind,
                    reason: self.apart(id_or_none(row, 0)?)?,
                    by: by.transpose()?,
                    at: Time(unsigned(row, 3)?),
                })
            };
            let mut found = self.tx.prepare_cached(sql)?;
            let key = (of.0.id().to_string(), rows.first());
            all.push(found.query_row(key, |row| Ok(read(row)))??);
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
