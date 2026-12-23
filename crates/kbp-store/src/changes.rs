//! 変化の記録を、位置の後から順に読む。

use std::fmt;
use std::num::NonZeroU32;

use kbp_rules::actors::By;
use kbp_rules::change::{Event, EventKind};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::Obj;
use kbp_rules::reason::Reason;
use rusqlite::{Connection, Row};

use crate::change::{broken, id, read_by, source};
use crate::{ChangeError, StoreError};

/// 読んだ所までの位置。DBの世代と、変化の通し番号
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub generation: Ulid,
    pub seq: u64,
}

impl Position {
    /// `<世代>:<通し番号>` でなければ `None`
    pub fn parse(text: &str) -> Option<Self> {
        let (generation, seq) = text.split_once(':')?;
        let digits = seq.bytes().all(|b| b.is_ascii_digit());
        Some(Self {
            generation: Ulid::parse(generation)?,
            seq: digits.then(|| seq.parse().ok())??,
        })
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.generation, self.seq)
    }
}

/// 変化の1件
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    pub seq: u64,
    pub event: Event,
    /// 元の値に合わせて自動で変わり、自動処理の担当もいなければ `None`
    pub by: Option<By>,
    pub op: Ulid,
    pub at: Time,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changes {
    pub items: Vec<Recorded>,
    /// 続きを読むときに渡す位置
    pub position: Position,
    /// 上限のために返さなかった件数
    pub remaining: u64,
}

pub(crate) fn position(conn: &Connection) -> Result<Position, StoreError> {
    let sql = "SELECT generation, (SELECT coalesce(max(seq), 0) FROM events) FROM meta";
    conn.query_row(sql, [], |row| {
        Ok(id(row, 0).and_then(|generation| {
            Ok(Position {
                generation,
                seq: unsigned(row, 1)?,
            })
        }))
    })?
}

/// `after` の後の変化のうち、`kinds` のものを、古い順に `limit` 件まで返す。
///
/// 返す位置は、上限で切れたら返した所まで、切れなければ、種類で除いたものも含めた最後まで。
/// 世代が違うか、まだない番号なら `resync` で断る。空を返すと、変化を見落とすため
pub(crate) fn changes(
    conn: &Connection,
    after: Position,
    kinds: &[EventKind],
    limit: NonZeroU32,
) -> Result<Changes, ChangeError> {
    let now = position(conn)?;
    if after.generation != now.generation || after.seq > now.seq {
        return Err(Reason::Resync.into());
    }
    let read = || -> Result<Changes, StoreError> {
        // `now` 以下なので、`i64` に収まる
        let from = after.seq as i64;
        let kinds: serde_json::Value = kinds.iter().map(|kind| kind.name()).collect();
        let chosen = "FROM events AS e JOIN operations AS o USING (op_id)
             WHERE seq > ?1 AND kind IN (SELECT value FROM json_each(?2))";
        let mut all = conn.prepare(&format!(
            "SELECT seq, kind, obj, e.source, by_kind, by_id, op_id, at {chosen}
             ORDER BY seq LIMIT ?3"
        ))?;
        let mut rows = all.query((from, kinds.to_string(), limit.get()))?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            items.push(recorded(conn, row)?);
        }
        let total = conn.query_row(
            &format!("SELECT count(*) {chosen}"),
            (from, kinds.to_string()),
            |row| Ok(unsigned(row, 0)),
        )??;
        let remaining = total - items.len() as u64;
        let seq = match items.last() {
            Some(last) if remaining > 0 => last.seq,
            _ => now.seq,
        };
        Ok(Changes {
            items,
            position: Position { seq, ..now },
            remaining,
        })
    };
    Ok(read()?)
}

pub(crate) fn unsigned(row: &Row, at: usize) -> Result<u64, StoreError> {
    let value: i64 = row.get(at)?;
    value.try_into().map_err(|_| broken())
}

fn recorded(conn: &Connection, row: &Row) -> Result<Recorded, StoreError> {
    let (kind, obj): (String, String) = (row.get(1)?, row.get(2)?);
    let by: Option<String> = row.get(4)?;
    let by = by.map(|by| read_by(&by, id(row, 5)?).ok_or_else(broken));
    Ok(Recorded {
        seq: unsigned(row, 0)?,
        event: Event {
            kind: EventKind::from_name(&kind).ok_or_else(broken)?,
            obj: Obj::parse(&obj).ok_or_else(broken)?,
            source: source(conn, row, 3)?,
        },
        by: by.transpose()?,
        op: id(row, 6)?,
        at: Time(unsigned(row, 7)?),
    })
}
