//! 版と更新番号の「次の番号」を決める所と、更新番号を、操作ごとに1つだけ上げる所。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use kbp_rules::change::State;
use kbp_rules::ids::Ulid;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::after::use_number;
use crate::change::{id_or_none, internal};
use crate::{ChangeError, StoreError, knowledge};

/// 番号の数え方。`numbers` の鍵になる
#[derive(Clone, Copy)]
pub(crate) enum Counter {
    Version(Kind, Ulid),
    Rev(Kind, Ulid),
}

impl fmt::Display for Counter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Version(kind, id) => write!(f, "{}/{id}@", kind.name()),
            Self::Rev(kind, id) => write!(f, "{}/{id}", kind.name()),
        }
    }
}

/// 最後に使った番号。これ以下なのに行がない版は、失われた（KBP-33）
pub(crate) fn last_number(conn: &Connection, own: Counter) -> Result<u32, StoreError> {
    let sql = "SELECT coalesce((SELECT last FROM numbers WHERE key = ?1), floor) FROM meta";
    let mut found = conn.prepare_cached(sql)?;
    Ok(found.query_row([own.to_string()], |row| row.get(0))?)
}

/// 次に付ける番号。書くときだけに使う。番号を使い切っても、今あるものは読める
pub(crate) fn next_number(conn: &Connection, own: Counter) -> Result<u32, StoreError> {
    let next = last_number(conn, own)?.checked_add(1);
    next.ok_or_else(|| internal("番号が尽きた"))
}

/// 更新番号のある表
fn table(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::Knowledge => Some("knowledge"),
        Kind::Entry => Some("entries"),
        _ => None,
    }
}

/// 一つの操作で変わった、更新番号のある対象。全部を集めてから、1つずつ上げる
#[derive(Default)]
pub(crate) struct Revised {
    /// この操作で作ったもの。番号は1のまま
    made: BTreeSet<(Kind, Ulid)>,
    changed: BTreeSet<(Kind, Ulid)>,
    /// 知識の、終わりの有効性と置き換え先
    states: BTreeMap<Ulid, (State, Option<Ulid>)>,
}

impl Revised {
    pub(crate) fn made(&mut self, kind: Kind, id: Ulid) {
        self.made.insert((kind, id));
    }

    pub(crate) fn changed(&mut self, kind: Kind, id: Ulid) {
        self.changed.insert((kind, id));
    }

    pub(crate) fn state(&mut self, id: Ulid, state: State, to: Option<Ulid>) {
        self.states.insert(id, (state, to));
    }

    /// 番号を上げる。`values` は、値が変わったもの。抜粋や補足なら、それを持つ知識を上げる。
    ///
    /// 値の行だけがあって、中身の行のないものには、番号がない
    pub(crate) fn settle(
        mut self,
        tx: &Transaction,
        op: &str,
        values: Vec<Obj>,
    ) -> Result<(), ChangeError> {
        for obj in values {
            if obj.kind() != Kind::Text {
                self.changed(obj.kind(), obj.id());
                continue;
            }
            let sql =
                "SELECT knowledge FROM evidence WHERE excerpt = ?1 OR note = ?1 OR reason = ?1";
            let mut found = tx.prepare_cached(sql)?;
            let mut rows = found.query([obj.id().to_string()])?;
            while let Some(row) = rows.next()? {
                self.changed
                    .extend(id_or_none(row, 0)?.map(|id| (Kind::Knowledge, id)));
            }
        }
        for (id, (state, to)) in &self.states {
            let before = knowledge::whole(tx, *id)?.ok_or(Reason::NoKnowledge)?;
            if (before.state, before.replaced_by) != (*state, *to) {
                // 作ったばかりの知識は、番号を上げずに変えることになる
                if self.made.contains(&(Kind::Knowledge, *id)) {
                    return Err(internal("作ったばかりの知識の有効性を変えた").into());
                }
                self.changed.insert((Kind::Knowledge, *id));
            }
        }
        for (kind, id) in self.changed.difference(&self.made) {
            let Some(table) = table(*kind) else {
                continue;
            };
            let key = id.to_string();
            let sql = format!("SELECT 1 FROM {table} WHERE id = ?1");
            let found = tx.prepare_cached(&sql)?.exists([&key])?;
            if !found {
                continue;
            }
            let next = next_number(tx, Counter::Rev(*kind, *id))?;
            use_number(tx, next)?;
            #[cfg(test)]
            crate::stop::part();
            match self.states.get(id).filter(|_| *kind == Kind::Knowledge) {
                Some((state, to)) => {
                    let sql = "UPDATE knowledge SET rev = ?2, changed = ?3, state = ?4,
                                                    replaced_by = ?5 WHERE id = ?1";
                    let to = to.map(|own| own.to_string());
                    tx.prepare_cached(sql)?
                        .execute(params![key, next, op, state.name(), to])?
                }
                None => {
                    let sql = format!("UPDATE {table} SET rev = ?2, changed = ?3 WHERE id = ?1");
                    tx.prepare_cached(&sql)?.execute((key, next, op))?
                }
            };
        }
        Ok(())
    }
}

/// 対象の今の更新番号
pub(crate) fn rev(conn: &Connection, obj: Obj) -> Result<Option<u32>, StoreError> {
    let Some(table) = table(obj.kind()) else {
        return Ok(None);
    };
    let sql = format!("SELECT rev FROM {table} WHERE id = ?1");
    let mut found = conn.prepare_cached(&sql)?;
    let rev = found.query_row([obj.id().to_string()], |row| row.get(0));
    Ok(rev.optional()?)
}
