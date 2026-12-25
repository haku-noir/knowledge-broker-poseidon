//! 投入の、読み込みと片付け。状態は持たず、`entry_results` の行から決める。

use std::collections::BTreeSet;

use kbp_rules::cause::Cause;
use kbp_rules::change::State;
use kbp_rules::entry::Handled;
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::Obj;
use kbp_rules::visibility::{Reader, Scope};
use rusqlite::{Connection, OptionalExtension, Transaction};

use crate::change::{broken, id, id_or_none, words, write};
use crate::changes::unsigned;
use crate::{StoreError, View};

/// `entries` の行の、今の状態。使ったものは、不要にしたことがあっても、使用済み。取り消して元に戻した採用は、数えない
pub(crate) const STATE: &str =
    "(SELECT CASE WHEN count(CASE WHEN act = 'used' AND decision NOT IN (
                                                SELECT decision FROM decision_reviews
                                                WHERE restored = 1) THEN 1 END) > 0 THEN 'used'
                                            WHEN count(reason) > 0 THEN 'dropped'
                                            ELSE 'unhandled' END
                                 FROM entry_results WHERE entry = entries.id)";

/// ない投入なら `None`
pub(crate) fn state(conn: &Connection, own: Ulid) -> Result<Option<State>, StoreError> {
    let sql = format!("SELECT {STATE} FROM entries WHERE id = ?1");
    let mut found = conn.prepare_cached(&sql)?;
    let found = found.query_row([own.to_string()], |row| row.get::<_, String>(0));
    let found = found.optional()?;
    found
        .map(|own| State::from_name(&own).ok_or_else(broken))
        .transpose()
}

/// 読む相手に見える、片付け方
pub(crate) struct Handling {
    pub(crate) state: State,
    /// 初めに採用した、使った変更案の版
    pub(crate) used_in: Option<Obj>,
    /// 今、不要であるなら、その理由の文章
    pub(crate) reason: Option<Ulid>,
}

impl View<'_> {
    /// 使った変更案の版を送れなければ、使っていないものとする。`of` は、投入と、その値
    pub(crate) fn handling(&self, of: (Obj, &Scope)) -> Result<Handling, StoreError> {
        let sql = "SELECT 'kbp:proposal/' || proposal || '@' || version, entry_results.reason
                   FROM entry_results LEFT JOIN decisions ON decisions.id = decision
                   WHERE entry = ?1
                     AND ifnull(decision, '') NOT IN (SELECT decision FROM decision_reviews
                                                      WHERE restored = 1)
                   ORDER BY n";
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([of.0.id().to_string()])?;
        let mut dropped = None;
        while let Some(row) = rows.next()? {
            let Some(used) = row.get::<_, Option<String>>(0)? else {
                dropped = dropped.or(id_or_none(row, 1)?);
                continue;
            };
            let used = Obj::parse(&used).ok_or_else(broken)?;
            if self.sends(&Cause::one(used), of)? {
                return Ok(Handling {
                    state: State::Used,
                    used_in: Some(used),
                    reason: None,
                });
            }
        }
        Ok(Handling {
            state: dropped.map_or(State::Unhandled, |_| State::Dropped),
            used_in: None,
            reason: dropped,
        })
    }

    /// 投入が、読む相手に見えるもので、最後に変わった日時。使った採用とその取り消しを、した順にたどり、状態の変わった所を見る
    pub(crate) fn handled_at(&self, of: (Obj, &Scope)) -> Result<Time, StoreError> {
        let id = of.0.id().to_string();
        let used = "SELECT 1 FROM entry_results WHERE entry = ?1 AND act = 'used'";
        if *self.reader == Reader::Human || !self.tx.prepare_cached(used)?.exists([&id])? {
            let sql = "SELECT at FROM entries JOIN operations ON operations.op_id = changed
                       WHERE id = ?1";
            let mut found = self.tx.prepare_cached(sql)?;
            return Ok(Time(found.query_row([&id], |row| Ok(unsigned(row, 0)))??));
        }
        // 足した、使った、不要にした、使った採用を取り消した、値か理由の値が変わった
        let sql = "WITH moves(op_id, act, decision) AS (
                     SELECT op_id, 'made', NULL FROM entries WHERE id = ?1
                     UNION ALL SELECT op_id, act, decision FROM entry_results WHERE entry = ?1
                     UNION ALL SELECT op_id, 'back', decision FROM decision_reviews
                       WHERE restored = 1
                         AND decision IN (SELECT decision FROM entry_results WHERE entry = ?1)
                     UNION ALL SELECT op_id, 'value', NULL FROM scope_changes
                       WHERE key = 'kbp:entry/' || ?1
                          OR key IN (SELECT reason_own FROM entry_results WHERE entry = ?1))
                   SELECT act, m.decision, at, 'kbp:proposal/' || proposal || '@' || version
                   FROM moves AS m JOIN operations AS o USING (op_id)
                   LEFT JOIN decisions ON decisions.id = m.decision ORDER BY o.rowid";
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([&id])?;
        let (mut used, mut dropped, mut last) = (BTreeSet::new(), false, Time(0));
        let mut before = State::Unhandled;
        while let Some(row) = rows.next()? {
            let act: String = row.get(0)?;
            let mut moved = matches!(&*act, "made" | "value");
            if let Some(own) = row.get::<_, Option<String>>(1)? {
                let of_plan = Obj::parse(&row.get::<_, String>(3)?).ok_or_else(broken)?;
                if self.sends(&Cause::one(of_plan), of)? {
                    match &*act {
                        "back" => _ = used.remove(&own),
                        _ => _ = used.insert(own),
                    }
                }
            }
            dropped |= act == "dropped";
            let state = match (used.is_empty(), dropped) {
                (false, _) => State::Used,
                (true, true) => State::Dropped,
                (true, false) => State::Unhandled,
            };
            moved |= state != before;
            before = state;
            if moved {
                last = Time(unsigned(row, 2)?);
            }
        }
        Ok(last)
    }
}

pub(crate) fn body(conn: &Connection, own: Ulid) -> Result<String, StoreError> {
    let mut found = conn.prepare_cached("SELECT body FROM entries WHERE id = ?1")?;
    words(
        conn,
        found.query_row([own.to_string()], |row| Ok(id(row, 0)))??,
    )
}

/// 1行を足し、状態が変わったかを返す
pub(crate) fn handle(
    tx: &Transaction,
    own: Ulid,
    how: Handled,
    op: &str,
) -> Result<bool, StoreError> {
    let before = state(tx, own)?;
    let (act, decision, reason) = match how {
        Handled::Used(decision) => ("used", Some(decision.to_string()), None),
        Handled::Dropped(reason) => ("dropped", None, Some(reason.to_string())),
    };
    let sql = "INSERT INTO entry_results(entry, n, act, decision, reason, op_id)
               SELECT ?1, count(*) + 1, ?2, ?3, ?4, ?5 FROM entry_results WHERE entry = ?1";
    write(tx, sql, (own.to_string(), act, decision, reason, op))?;
    Ok(state(tx, own)? != before)
}
