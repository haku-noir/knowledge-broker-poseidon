//! 投入の、読み込みと片付け。状態は持たず、`entry_results` の行から決める。

use kbp_rules::change::State;
use kbp_rules::entry::Handled;
use kbp_rules::ids::Ulid;
use rusqlite::{Connection, OptionalExtension, Row, Transaction};

use crate::StoreError;
use crate::change::{broken, id, id_or_none, words, write};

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

/// 今の状態、初めに採用した、使った変更案の版、今、不要であるならその理由の文章
pub(crate) fn results(
    conn: &Connection,
    own: Ulid,
) -> Result<(State, Option<String>, Option<Ulid>), StoreError> {
    let state = state(conn, own)?.ok_or_else(broken)?;
    let sql = "SELECT 'kbp:proposal/' || proposal || '@' || version, entry_results.reason
               FROM entry_results LEFT JOIN decisions ON decisions.id = decision
               WHERE entry = ?1 AND act = ?2
                 AND ifnull(decision, '') NOT IN (SELECT decision FROM decision_reviews
                                                  WHERE restored = 1)
               ORDER BY n LIMIT 1";
    let mut found = conn.prepare_cached(sql)?;
    let read = |row: &Row| Ok((row.get(0)?, id_or_none(row, 1)));
    let found = found.query_row([&own.to_string(), state.name()], read);
    let (used_in, reason) = found.optional()?.unwrap_or((None, Ok(None)));
    Ok((state, used_in, reason?))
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
