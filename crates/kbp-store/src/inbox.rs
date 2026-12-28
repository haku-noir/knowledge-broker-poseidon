//! 人の番を並べる所（`inbox`）。人だけが決める変更案と、確かめていない代理の記録。

use kbp_rules::actors::By;
use kbp_rules::change::State;
use kbp_rules::decision::{Needed, needed};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::{Kind, Obj};
use rusqlite::Row;

use crate::change::{broken, id, id_or_none, read_by};
use crate::changes::unsigned;
use crate::{Found, Plan, Proposed, Shown, StoreError, View, knowledge, proposal};

/// 人だけが決める変更案
pub struct Awaited {
    pub plan: Plan,
    /// 今の版を書いた担当
    pub by: By,
    /// 初めて出した日時
    pub since: Time,
}

/// 確かめていない代理の記録
pub struct Unreviewed {
    pub record: Ulid,
    /// 判断した版
    pub head: Proposed,
    pub result: State,
    pub by_author: bool,
    /// 記録したエージェント
    pub by: By,
    pub at: Time,
    /// 記録した操作
    pub op: Ulid,
    pub source: Option<Option<Shown>>,
    /// 採用なら、変えた知識の、作った版か、採用したときの版。ほかは、変更案の対象
    pub target: Option<Option<Shown>>,
}

impl View<'_> {
    /// 確認待ちで、今の状態では人だけが決める変更案を、出した順に
    pub fn awaited(&self) -> Result<Vec<Awaited>, StoreError> {
        let sql = "SELECT p.id, max(version), author_kind, author_id, at
                   FROM proposals AS p JOIN proposal_versions AS v USING (id)
                   JOIN operations AS o ON o.op_id = p.op_id
                   WHERE state = 'open' GROUP BY p.id ORDER BY p.id";
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([])?;
        let mut all = Vec::new();
        while let Some(row) = rows.next()? {
            let obj = Obj::new(Kind::Proposal, id(row, 0)?, row.get(1)?).ok_or_else(broken)?;
            let own = proposal::version(self.tx, obj)?.own;
            // 全体を読むのは、人の番のものだけにする
            if needed(&own, &self.around(&own, true)?.0).needed != Needed::Person {
                continue;
            }
            if let Found::Shown(plan) = self.plan(obj.id(), obj.part(), false)? {
                all.push(Awaited {
                    plan,
                    by: read_by(&row.get::<_, String>(2)?, id(row, 3)?).ok_or_else(broken)?,
                    since: Time(unsigned(row, 4)?),
                });
            }
        }
        Ok(all)
    }

    /// `mine` が選ぶ人の判断として記録され、確かめていないものを、新しい順に
    pub fn unreviewed(&self, mine: impl Fn(By) -> bool) -> Result<Vec<Unreviewed>, StoreError> {
        let sql = "SELECT id, proposal, version, result, by_author, by_kind, by_id, at, source,
                          knowledge, ifnull(made, before), decided_kind, decided_id, op_id
                   FROM decisions JOIN operations USING (op_id)
                   WHERE decided_id IS NOT NULL
                     AND id NOT IN (SELECT decision FROM decision_reviews)
                   ORDER BY decisions.rowid DESC";
        let by = |row: &Row, at: usize| -> Result<By, StoreError> {
            read_by(&row.get::<_, String>(at)?, id(row, at + 1)?).ok_or_else(broken)
        };
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([])?;
        let mut all = Vec::new();
        while let Some(row) = rows.next()? {
            if !mine(by(row, 11)?) {
                continue;
            }
            let of = Obj::new(Kind::Proposal, id(row, 1)?, row.get(2)?).ok_or_else(broken)?;
            let head = self.pass(of, |value| proposal::load(self, of, value))?;
            let Found::Shown(head) = head else {
                continue;
            };
            let known = id_or_none(row, 9)?;
            let known = known.map(|own| self.object(knowledge::object(own, row.get(10)?)?));
            let source: Option<String> = row.get(8)?;
            all.push(Unreviewed {
                record: id(row, 0)?,
                result: State::from_name(&row.get::<_, String>(3)?).ok_or_else(broken)?,
                by_author: row.get(4)?,
                by: by(row, 5)?,
                at: Time(unsigned(row, 7)?),
                op: id(row, 13)?,
                source: source.map(|own| self.reference(&own)).transpose()?,
                target: known.transpose()?.or_else(|| head.target.clone()),
                head,
            });
        }
        Ok(all)
    }
}
