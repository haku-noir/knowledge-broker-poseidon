//! 公開範囲の値の、読み込みと保存。
//!
//! 変わるものを元にした範囲を決めるのも、計算の結果を書くのも、ここだけで行う。範囲が足りないと、
//! 不可が伝わらないまま、次の読み直しでも見つからない。

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use kbp_rules::objects::Obj;
use kbp_rules::visibility::{Ai, Event, External, Ledger, LedgerBuilder, Scope};
use kbp_rules::written::{New, Written, written};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use crate::change::{broken, internal, write};
use crate::value::{ai_text, read_ai, scope_text};
use crate::{ChangeError, StoreError};

/// `scopes` の行。`theirs` は、相手から最後に読んだ値と、確かめた日時
#[derive(Clone, PartialEq)]
struct Saved {
    value: Scope,
    theirs: Option<(Scope, i64)>,
}

impl Saved {
    fn own(value: Scope) -> Self {
        let theirs = None;
        Self { value, theirs }
    }

    fn peer(theirs: Scope, ours: Scope) -> Self {
        Self {
            value: ours,
            // 日時は、書く前に決める
            theirs: Some((theirs, 0)),
        }
    }

    /// KBPが使う値と、相手の値。確かめた日時は含まない
    fn scopes(&self) -> (&Scope, Option<&Scope>) {
        (&self.value, self.theirs.as_ref().map(|(own, _)| own))
    }

    /// 元にしたものへ伝わるのは、この値の変化
    fn spreads(&self) -> &Scope {
        self.scopes().1.unwrap_or(&self.value)
    }
}

const COLUMNS: &str = "key, ai, external, their_ai, their_external, checked_at";

/// 行を読む。同じ文字の値は多いので、一度だけ解釈する
#[derive(Default)]
struct Reader(HashMap<String, Ai>);

impl Reader {
    fn scope(&mut self, row: &Row, at: usize) -> Result<Option<Scope>, StoreError> {
        let [text, external] = [text(row, at)?, text(row, at + 1)?];
        let (Some(text), Some(external)) = (text, external) else {
            return Ok(None);
        };
        if !self.0.contains_key(text) {
            let ai = read_ai(text).ok_or_else(broken)?;
            self.0.insert(text.to_owned(), ai);
        }
        let ai = self.0[text].clone();
        let external = External::from_name(external).ok_or_else(broken)?;
        Ok(Some(Scope { ai, external }))
    }

    fn saved(&mut self, row: &Row) -> Result<(Obj, Saved), StoreError> {
        let own = Saved {
            value: self.scope(row, 1)?.ok_or_else(broken)?,
            theirs: self.scope(row, 3)?.zip(row.get(5)?),
        };
        Ok((obj(row, 0)?, own))
    }
}

fn text<'a>(row: &'a Row, at: usize) -> Result<Option<&'a str>, StoreError> {
    row.get_ref(at)?.as_str_or_null().map_err(|_| broken())
}

fn obj(row: &Row, at: usize) -> Result<Obj, StoreError> {
    let own = text(row, at)?.and_then(Obj::parse);
    own.ok_or_else(broken)
}

/// KBPが使う値。知らなければ `None`
pub(crate) fn value(conn: &Connection, obj: Obj) -> Result<Option<Scope>, StoreError> {
    let sql = format!("SELECT {COLUMNS} FROM scopes WHERE key = ?1");
    let found = conn
        .prepare_cached(&sql)?
        .query_row([obj.to_string()], |row| Ok(Reader::default().saved(row)))
        .optional()?;
    Ok(found.transpose()?.map(|(_, own)| own.value))
}

/// 新しく書くものの値
pub(crate) fn values(
    conn: &Connection,
    new: &BTreeMap<Obj, New>,
) -> Result<BTreeMap<Obj, Written>, ChangeError> {
    written(new, |obj| Ok(value(conn, obj)?))
}

/// 鍵の並び。SQLには、JSONの配列で渡す
fn keys(all: impl IntoIterator<Item = Obj>) -> String {
    // 鍵に、引用符や、加工の要る文字は入らない
    let all: Vec<String> = all.into_iter().map(|obj| format!("\"{obj}\"")).collect();
    format!("[{}]", all.join(","))
}

/// `roots` と、それを直接か間接に元にしたすべての行と、その間のつながり。
///
/// 値を見ずにたどるので、間のものが先に不可になっていても、その先まで届く
fn reached(
    conn: &Connection,
    roots: impl IntoIterator<Item = Obj>,
) -> Result<(BTreeMap<Obj, Saved>, Ledger<Obj>), StoreError> {
    const REACHED: &str = "WITH RECURSIVE reached(key) AS (
        SELECT value FROM json_each(?1)
        UNION SELECT item FROM basis JOIN reached ON source = key)";
    let roots = keys(roots);

    let (mut all, mut reader) = (BTreeMap::new(), Reader::default());
    let mut found = conn.prepare(&format!(
        "{REACHED} SELECT {COLUMNS} FROM reached JOIN scopes USING (key)"
    ))?;
    let mut rows = found.query([&roots])?;
    while let Some(row) = rows.next()? {
        let (obj, own) = reader.saved(row)?;
        all.insert(obj, own);
    }
    let mut sources: BTreeMap<Obj, Vec<Obj>> = BTreeMap::new();
    let mut found = conn.prepare(&format!(
        "{REACHED} SELECT item, source FROM reached JOIN basis ON source = key"
    ))?;
    let mut rows = found.query([&roots])?;
    while let Some(row) = rows.next()? {
        let (item, source) = (obj(row, 0)?, obj(row, 1)?);
        sources.entry(item).or_default().push(source);
    }

    let mut builder = LedgerBuilder::default();
    for (obj, own) in &all {
        match &own.theirs {
            Some((theirs, _)) => builder.insert_record(*obj, theirs.clone(), &own.value),
            None => {
                let sources = sources.remove(obj).unwrap_or_default();
                builder.insert_item(*obj, own.value.clone(), sources)
            }
        }
        .map_err(|_| broken())?;
    }
    let ledger = builder.build();
    // 使う値が、相手の値より緩い行はない
    let same = |(obj, own): (&Obj, &Saved)| ledger.value(obj) == Some(&own.value);
    match all.iter().all(same) {
        true => Ok((all, ledger)),
        false => Err(broken()),
    }
}

/// `roots` が変わったときに、値が変わり得るもの全部の台帳
pub(crate) fn ledger(conn: &Connection, roots: &[Obj]) -> Result<Ledger<Obj>, StoreError> {
    Ok(reached(conn, roots.iter().copied())?.1)
}

/// 変わったものの、操作の前の値、今の値、きっかけ
struct Touched {
    before: Saved,
    after: Saved,
    cause: &'static str,
    root: Option<Obj>,
    reason: Option<String>,
}

/// 一つの操作の中の、値の変更
pub(crate) struct Values<'a> {
    tx: &'a Transaction<'a>,
    op: String,
    at: i64,
    made: BTreeSet<Obj>,
    touched: BTreeMap<Obj, Touched>,
}

impl<'a> Values<'a> {
    pub(crate) fn new(tx: &'a Transaction<'a>, op: String, at: i64) -> Self {
        Self {
            tx,
            op,
            at,
            made: BTreeSet::new(),
            touched: BTreeMap::new(),
        }
    }

    /// 確かめた日時のほかに、変わったものがあるか
    pub(crate) fn changed(&self) -> bool {
        !self.made.is_empty() || !self.touched.is_empty()
    }

    /// KBPのものを、値と元を付けて作る
    pub(crate) fn create(&mut self, new: &BTreeMap<Obj, New>) -> Result<(), ChangeError> {
        for (obj, own) in values(self.tx, new)? {
            self.insert(obj, &Saved::own(own.value))?;
            for source in own.sources {
                let sql = "INSERT INTO basis(item, source, op_id) VALUES (?1, ?2, ?3)";
                let (item, source) = (obj.to_string(), source.to_string());
                write(self.tx, sql, (item, source, &self.op))?;
            }
        }
        Ok(())
    }

    /// きっかけを当て、元にしたすべてへ伝えて、変わったものを書く。
    ///
    /// 前に確かめたのより古い読み取りは、最後に読んだ値と合わせてから当て、厳しくなる向きだけを
    /// 取り込む。待たされた読み取りや、戻された時計で、新しく知った不可が消えないようにする。
    /// `Resync` に替えると、相手の値の記録が古い「可」に戻り、次の本当の「可」に気づけない
    pub(crate) fn apply(
        &mut self,
        events: &[Event<Obj>],
        reason: Option<String>,
    ) -> Result<(), StoreError> {
        let mut causes = BTreeMap::new();
        for event in events {
            let (obj, cause) = match event {
                Event::Reread(obj, _) => (*obj, "reread"),
                Event::Resync(obj, _) => (*obj, "resync"),
                Event::Tighten(obj, _) => (*obj, "tighten"),
            };
            causes.insert(obj, cause);
        }
        let (mut all, ledger) = reached(self.tx, causes.keys().copied())?;
        let mut last: BTreeMap<Obj, (Scope, i64)> = causes
            .keys()
            .filter_map(|obj| Some((*obj, all.get(obj)?.theirs.clone()?)))
            .collect();
        let events = events.iter().map(|event| match event {
            Event::Reread(obj, now) => match last.get_mut(obj) {
                Some((theirs, at)) if *at > self.at => {
                    *theirs = theirs.combine(now);
                    Event::Reread(*obj, theirs.clone())
                }
                _ => event.clone(),
            },
            other => other.clone(),
        });
        let update = ledger
            .apply(events)
            .map_err(|_| internal("値を変えられない対象"))?;

        // 値が同じでも、読み直した記録の、確かめた日時は新しくする
        let peers = causes.keys().filter(|obj| !obj.kind().is_own());
        let mut after: BTreeMap<Obj, Saved> = peers
            .filter_map(|obj| Some((*obj, all.get(obj)?.clone())))
            .collect();
        let records = update.records.into_iter();
        after.extend(records.map(|(obj, own)| {
            let (theirs, ours) = (own.theirs().clone(), own.ours().clone());
            (obj, Saved::peer(theirs, ours))
        }));
        let items = update.items.into_iter();
        after.extend(items.map(|(obj, value)| (obj, Saved::own(value))));

        // 新しい不可を伝えたもの。一つに決まるときだけ、ほかのもののきっかけとして残す
        let mut tightened = causes.keys().filter(|obj| {
            let pair = (all.get(obj), after.get(obj));
            matches!(pair, (Some(before), Some(after))
                if before.spreads().combine(after.spreads()) != *before.spreads())
        });
        let root = tightened.next().filter(|_| tightened.next().is_none());
        self.update(&after)?;
        for (obj, mut after) in after {
            if let Some((_, at)) = &mut after.theirs {
                *at = last.get(&obj).map_or(self.at, |own| self.at.max(own.1));
            }
            let Some(before) = all.remove(&obj) else {
                self.insert(obj, &after)?;
                continue;
            };
            if let Some((theirs, at)) = &after.theirs {
                let sql = "UPDATE scopes SET their_ai = ?2, their_external = ?3, checked_at = ?4
                           WHERE key = ?1";
                let (ai, external) = (ai_text(&theirs.ai), theirs.external.name());
                write(self.tx, sql, (obj.to_string(), ai, external, at))?;
            }
            if before.scopes() == after.scopes() {
                continue;
            }
            let cause = causes.get(&obj).copied();
            match self.touched.entry(obj) {
                Entry::Occupied(mut own) => own.get_mut().after = after,
                Entry::Vacant(own) => {
                    own.insert(Touched {
                        before,
                        after,
                        cause: cause.unwrap_or("derived"),
                        root: root.copied().filter(|_| cause.is_none()),
                        reason: reason.clone().filter(|_| cause.is_some()),
                    });
                }
            }
        }
        Ok(())
    }

    fn insert(&mut self, obj: Obj, own: &Saved) -> Result<(), StoreError> {
        self.made.insert(obj);
        let (theirs, at) = own.theirs.as_ref().map(|(own, at)| (own, at)).unzip();
        write(
            self.tx,
            "INSERT INTO scopes(key, ai, external, their_ai, their_external, checked_at, op_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                obj.to_string(),
                ai_text(&own.value.ai),
                own.value.external.name(),
                theirs.map(|own| ai_text(&own.ai)),
                theirs.map(|own| own.external.name()),
                at,
                self.op,
            ],
        )
    }

    /// KBPが使う値を書き換える。伝わった先は同じ値になりやすいので、値ごとにまとめて書く
    fn update(&self, after: &BTreeMap<Obj, Saved>) -> Result<(), StoreError> {
        let mut same: BTreeMap<_, Vec<Obj>> = BTreeMap::new();
        for (obj, own) in after {
            same.entry(&own.value).or_default().push(*obj);
        }
        for (value, all) in same {
            let sql = "UPDATE scopes SET ai = ?2, external = ?3
                       WHERE key IN (SELECT value FROM json_each(?1))";
            #[cfg(test)]
            crate::stop::part();
            self.tx
                .execute(sql, (keys(all), ai_text(&value.ai), value.external.name()))?;
        }
        Ok(())
    }

    /// 変わったものごとに、前と後の値と、KBPのものなら変化の記録を残す。変わったKBPのものを返す。
    /// 一つの操作で何度変わっても1件にし、この操作で作ったものには残さない
    pub(crate) fn record(self) -> Result<Vec<Obj>, StoreError> {
        let (mut own, mut same) = (Vec::new(), BTreeMap::<_, Vec<Obj>>::new());
        for (obj, touched) in &self.touched {
            let (before, after) = (touched.before.scopes(), touched.after.scopes());
            if self.made.contains(obj) || before == after {
                continue;
            }
            let row = (before, after, touched.cause, touched.root, &touched.reason);
            same.entry(row).or_default().push(*obj);
            if obj.kind().is_own() {
                own.push(*obj);
            }
        }
        for ((before, after, cause, root, reason), all) in same {
            #[cfg(test)]
            crate::stop::part();
            self.tx.execute(
                "INSERT INTO scope_changes(op_id, key, before, after, their_before, their_after,
                                           cause, root, reason)
                 SELECT ?1, value, ?3, ?4, ?5, ?6, ?7, ?8, ?9 FROM json_each(?2)",
                params![
                    self.op,
                    keys(all),
                    scope_text(before.0),
                    scope_text(after.0),
                    before.1.map(scope_text),
                    after.1.map(scope_text),
                    cause,
                    root.map(|obj| obj.to_string()),
                    reason
                ],
            )?;
        }
        if own.is_empty() {
            return Ok(own);
        }
        #[cfg(test)]
        crate::stop::part();
        // 対象の発端は、対象を作った操作のもの
        let written = self.tx.execute(
            "INSERT INTO events(kind, obj, source, op_id)
             SELECT 'visibility', key, made.source, own.op_id
             FROM scope_changes AS own JOIN scopes USING (key)
                                       JOIN operations AS made ON made.op_id = scopes.op_id
             WHERE own.op_id = ?1 AND side = 'own' ORDER BY key",
            [&self.op],
        )?;
        if written != own.len() {
            return Err(internal("変化の記録の数が、変わったものと違う"));
        }
        Ok(own)
    }
}
