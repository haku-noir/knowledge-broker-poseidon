//! 版と更新番号の「次の番号」を決める所と、更新番号を、操作ごとに1つだけ上げる所。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use kbp_rules::change::State;
use kbp_rules::ids::Ulid;
use kbp_rules::objects::{Kind, LARGEST, Obj};
use kbp_rules::reason::Reason;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::after::use_number;
use crate::change::{id_or_none, internal};
use crate::{ChangeError, StoreError, knowledge, proposal};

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
pub(crate) fn last_number(conn: &Connection, own: Counter) -> Result<u64, StoreError> {
    let sql = "SELECT coalesce((SELECT last FROM numbers WHERE key = ?1), floor) FROM meta";
    let mut found = conn.prepare_cached(sql)?;
    Ok(found.query_row([own.to_string()], |row| row.get(0))?)
}

/// 次に付ける番号。書くときだけに使う。番号を使い切っても、今あるものは読める
pub(crate) fn next_number(conn: &Connection, own: Counter) -> Result<u64, StoreError> {
    let next = Some(last_number(conn, own)? + 1).filter(|own| *own <= LARGEST);
    next.ok_or_else(|| internal("番号が尽きた"))
}

/// 更新番号のある表
fn table(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::Knowledge => Some("knowledge"),
        Kind::Entry => Some("entries"),
        Kind::Proposal => Some("proposals"),
        _ => None,
    }
}

/// 一つの操作で変わった、更新番号のある対象。全部を集めてから、1つずつ上げる
#[derive(Default)]
pub(crate) struct Revised {
    /// この操作で作ったもの。番号は1のまま
    made: BTreeSet<(Kind, Ulid)>,
    changed: BTreeSet<(Kind, Ulid)>,
    /// 知識の、終わりの有効性と置き換え先。変更案の、終わりの状態
    states: BTreeMap<(Kind, Ulid), (State, Option<Ulid>)>,
}

impl Revised {
    pub(crate) fn made(&mut self, kind: Kind, id: Ulid) {
        self.made.insert((kind, id));
    }

    pub(crate) fn changed(&mut self, kind: Kind, id: Ulid) {
        self.changed.insert((kind, id));
    }

    pub(crate) fn state(&mut self, kind: Kind, id: Ulid, state: State, to: Option<Ulid>) {
        self.states.insert((kind, id), (state, to));
    }

    /// 作ったか、変わったもの
    pub(crate) fn all(&self, kind: Kind) -> impl Iterator<Item = Ulid> {
        let changed = self.made.iter().chain(&self.changed);
        let all = changed.chain(self.states.keys());
        all.filter(move |own| own.0 == kind).map(|own| own.1)
    }

    /// 決まっていれば、終わりの状態と、置き換え先
    pub(crate) fn end(&self, kind: Kind, id: Ulid) -> Option<(State, Option<Ulid>)> {
        self.states.get(&(kind, id)).copied()
    }

    /// 終わりに置き換え先のある知識と、その置き換え先
    pub(crate) fn replaced(&self) -> impl Iterator<Item = (Ulid, Ulid)> {
        let all = self.states.iter();
        all.filter_map(|((_, id), (_, to))| Some((*id, (*to)?)))
    }

    /// 番号を上げる。`values` は、値が変わったもの。抜粋、補足、理由なら、それを持つ知識と変更案を上げる。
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
            self.changed.extend(holders(tx, obj.id())?);
        }
        for (own @ (kind, id), end) in &self.states {
            let before = match kind {
                // この操作で作ったものは、操作の行がまだないので、状態だけを読む
                Kind::Proposal => {
                    let own = proposal::state(tx, *id)?;
                    (own.ok_or(Reason::NoProposal)?, None)
                }
                _ => {
                    let own = knowledge::whole(tx, *id)?.ok_or(Reason::NoKnowledge)?;
                    (own.state, own.replaced_by)
                }
            };
            if before != *end {
                // 作ったばかりのものは、番号を上げずに変えることになる
                if self.made.contains(own) {
                    return Err(internal("作ったばかりのものの状態を変えた").into());
                }
                self.changed.insert(*own);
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
            match self.states.get(&(*kind, *id)) {
                Some((state, _)) if *kind == Kind::Proposal => {
                    let sql =
                        "UPDATE proposals SET rev = ?2, changed = ?3, state = ?4 WHERE id = ?1";
                    let row = (key, next, op, state.name());
                    tx.prepare_cached(sql)?.execute(row)?
                }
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

/// 別の値を持つ文章（抜粋、補足、理由）を持つ対象
pub(crate) fn holders(conn: &Connection, text: Ulid) -> Result<Vec<(Kind, Ulid)>, StoreError> {
    let sql = "SELECT knowledge, NULL, NULL FROM evidence
                 WHERE excerpt = ?1 OR note = ?1 OR reason = ?1
               UNION SELECT knowledge, NULL, NULL FROM review_marks
                 WHERE reason = ?1 OR cleared_reason = ?1
               UNION SELECT NULL, id, NULL FROM proposal_evidence
                 WHERE excerpt = ?1 OR note = ?1 OR reason = ?1
               UNION SELECT NULL, proposal, NULL FROM decisions WHERE reason = ?1
               UNION SELECT NULL, proposal, NULL FROM decision_reviews AS r
                 JOIN decisions ON decisions.id = decision WHERE r.reason = ?1
               UNION SELECT NULL, NULL, entry FROM entry_results WHERE reason = ?1";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query([text.to_string()])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let kinds = [Kind::Knowledge, Kind::Proposal, Kind::Entry];
        for (at, kind) in kinds.into_iter().enumerate() {
            all.extend(id_or_none(row, at)?.map(|id| (kind, id)));
        }
    }
    Ok(all)
}

/// 対象の今の更新番号
pub(crate) fn rev(conn: &Connection, obj: Obj) -> Result<Option<u64>, StoreError> {
    let Some(table) = table(obj.kind()) else {
        return Ok(None);
    };
    let sql = format!("SELECT rev FROM {table} WHERE id = ?1");
    let mut found = conn.prepare_cached(&sql)?;
    let rev = found.query_row([obj.id().to_string()], |row| row.get(0));
    Ok(rev.optional()?)
}
