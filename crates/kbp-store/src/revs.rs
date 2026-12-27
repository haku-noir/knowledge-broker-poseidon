//! 版と更新番号の「次の番号」を決める所と、更新番号を、操作ごとに1つだけ上げる所。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use kbp_rules::cause::Cause;
use kbp_rules::change::State;
use kbp_rules::ids::Ulid;
use kbp_rules::objects::{Kind, LARGEST, Obj};
use kbp_rules::reason::Reason;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::after::use_number;
use crate::change::{broken, internal, write};
use crate::{ChangeError, StoreError, cause, knowledge, proposal};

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
pub(crate) fn table(kind: Kind) -> Option<&'static str> {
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
    /// 変わったものと、日時を見せてよい相手を決める、きっかけのすべて
    changed: BTreeMap<(Kind, Ulid), BTreeSet<Cause>>,
    /// 知識の、終わりの有効性と置き換え先。変更案の、終わりの状態
    states: BTreeMap<(Kind, Ulid), (State, Option<Ulid>)>,
}

impl Revised {
    pub(crate) fn made(&mut self, kind: Kind, id: Ulid) {
        self.made.insert((kind, id));
    }

    /// 対象を送れる相手には、いつも見せる変化
    pub(crate) fn changed(&mut self, kind: Kind, id: Ulid) {
        self.touched(kind, id, Cause::always());
    }

    /// `cause` を送れる相手だけに見せる変化
    pub(crate) fn touched(&mut self, kind: Kind, id: Ulid, cause: Cause) {
        self.changed.entry((kind, id)).or_default().insert(cause);
    }

    pub(crate) fn state(&mut self, kind: Kind, id: Ulid, state: State, to: Option<Ulid>) {
        self.states.insert((kind, id), (state, to));
    }

    /// 作ったか、変わったもの
    pub(crate) fn all(&self, kind: Kind) -> impl Iterator<Item = Ulid> {
        let changed = self.made.iter().chain(self.changed.keys());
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

    /// 値か文章が変わったもの。抜粋、補足、理由なら、それを持つ知識と変更案を変わったものとする
    pub(crate) fn moved(&mut self, tx: &Transaction, all: Vec<Obj>) -> Result<(), StoreError> {
        for obj in all {
            if obj.kind() != Kind::Text {
                self.touched(obj.kind(), obj.id(), Cause::one(obj));
                continue;
            }
            for (kind, id, cause) in holders(tx, obj.id(), None)? {
                self.touched(kind, id, cause);
            }
        }
        Ok(())
    }

    /// 番号を上げる。`values` は、値が変わったもの（[`Self::moved`]）。
    ///
    /// 値の行だけがあって、中身の行のないものには、番号がない
    pub(crate) fn settle(
        mut self,
        tx: &Transaction,
        op: &str,
        values: Vec<Obj>,
    ) -> Result<(), ChangeError> {
        self.moved(tx, values)?;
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
                let causes = self.changed.entry(*own).or_default();
                causes.insert(Cause::always());
            }
        }
        for ((kind, id), causes) in &self.changed {
            if self.made.contains(&(*kind, *id)) {
                continue;
            }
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
                    let row = (&key, next, op, state.name());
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
                    tx.prepare_cached(&sql)?.execute((&key, next, op))?
                }
            };
            // 投入の日時は、片付けた記録から決める
            if *kind == Kind::Entry {
                continue;
            }
            if causes.iter().any(Cause::is_always) {
                let sql = format!("UPDATE {table} SET shown = ?2, shown_rev = rev WHERE id = ?1");
                tx.prepare_cached(&sql)?.execute((&key, op))?;
                continue;
            }
            for cause in causes {
                let sql = "INSERT INTO touches(obj, rev, cause, op_id) VALUES (?1, ?2, ?3, ?4)";
                let obj = format!("{}/{key}", kind.name());
                write(tx, sql, (obj, next, cause.column(), op))?;
            }
        }
        Ok(())
    }
}

/// 別の値を持つ文章（抜粋、補足、理由）を持つ対象と、文章の値が変わったことを見せてよい相手を決める、きっかけ：根拠なら指す先、変更案なら
/// その版、印の理由なら印のきっかけ。採用で、変更案の文章を知識も使うようになるので、
/// `at` を渡せば、その操作の後から使ったものを除く
pub(crate) fn holders(
    conn: &Connection,
    text: Ulid,
    at: Option<Ulid>,
) -> Result<Vec<(Kind, Ulid, Cause)>, StoreError> {
    // 列は、持つ対象、きっかけ
    let sql = "SELECT 'kbp:knowledge/' || knowledge || '@1', cause FROM evidence
                 WHERE (excerpt = ?1 OR note = ?1 OR reason = ?1) AND NOT EXISTS (
                   SELECT 1 FROM operations AS used JOIN operations AS own ON own.op_id = ?2
                   WHERE used.op_id = iif(reason = ?1, cancelled, evidence.op_id)
                     AND used.rowid > own.rowid)
               UNION SELECT 'kbp:knowledge/' || knowledge || '@1', cause FROM review_marks
                 WHERE reason = ?1 OR cleared_reason = ?1
               UNION SELECT 'kbp:proposal/' || id || '@' || version,
                            cause || ' kbp:proposal/' || id || '@' || version
                 FROM proposal_evidence WHERE excerpt = ?1 OR note = ?1 OR reason = ?1
               UNION SELECT 'kbp:proposal/' || proposal || '@' || version,
                            'kbp:proposal/' || proposal || '@' || version
                 FROM decisions WHERE reason = ?1
               UNION SELECT 'kbp:proposal/' || proposal || '@' || version,
                            'kbp:proposal/' || proposal || '@' || version
                 FROM decision_reviews AS r JOIN decisions ON decisions.id = decision
                 WHERE r.reason = ?1
               UNION SELECT 'kbp:entry/' || entry, '' FROM entry_results WHERE reason = ?1";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query((text.to_string(), at.map(|own| own.to_string())))?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let obj = Obj::parse(&row.get::<_, String>(0)?).ok_or_else(broken)?;
        let own = cause::read(&row.get::<_, String>(1)?)?;
        all.push((obj.kind(), obj.id(), own));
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
