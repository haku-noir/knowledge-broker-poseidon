//! 変化の記録を、位置の後から順に読む所と、読む相手に返すものを決める所（`docs/detail.md` の4章「見えない変化」、8章「変化を返す」）。

use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroU32;

use kbp_rules::actors::By;
use kbp_rules::cause::Cause;
use kbp_rules::change::{Event, EventKind};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::visibility::Reader;
use rusqlite::{Connection, OptionalExtension, Row};

use crate::change::{broken, id, read_by, source};
use crate::revs::holders;
use crate::value::read_scope;
use crate::visible::current;
use crate::{ChangeError, Shown, Store, StoreError, View, scopes};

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

/// 読む相手に返す、変化の1件
pub struct Told {
    pub kind: EventKind,
    /// 抜粋、補足、理由だけの変化なら、それを持つ対象の、今の版
    pub obj: Obj,
    /// 対象の発端
    pub source: Option<Option<Shown>>,
    /// 操作した人がいなければ `None`。担当のない会話は、投入しかできないので、ここには入らない
    pub by: Option<By>,
    pub op: Ulid,
    pub at: Time,
}

/// 読む相手に返す変化
pub struct Tolds {
    pub items: Vec<Told>,
    /// 続きを読むときに渡す位置。上限で切れたら、返した所まで
    pub position: Position,
    /// 上限のために返さなかった、返せるものの件数
    pub limited: usize,
    /// 位置までにあった、見せられないものの件数
    pub withheld: usize,
}

/// 一つの操作で変わった文章の、持ち主
struct Holder {
    /// 持ち主の今の版
    obj: Obj,
    /// 変わった文章のうち、最後のものの番号。持ち主の1件は、ここに置く。読む相手によらずに決まるので、分けて読んでも重ならない
    seq: u64,
    causes: Vec<Cause>,
}

impl Store {
    /// `after` の後の変化のうち、`kinds` のもので、`reader` に返すもの。件数の上限と残りは、返すものだけで数える。
    ///
    /// 一つの文章の変化から二つを返すときは、位置で分けられないので、同じ回に返す。上限が1のときだけ、2件になる
    pub fn changes_for(
        &self,
        reader: &Reader,
        after: Position,
        kinds: &[EventKind],
        limit: usize,
    ) -> Result<Tolds, ChangeError> {
        self.read_until(self.deadline(), |tx| {
            View::new(tx, reader)
                .for_changes()
                .changes(after, kinds, limit)
        })
    }
}

impl View<'_> {
    fn changes(
        &self,
        after: Position,
        kinds: &[EventKind],
        limit: usize,
    ) -> Result<Tolds, ChangeError> {
        let all = changes(self.tx, after, kinds, NonZeroU32::MAX)?;
        let mut told = Tolds {
            items: Vec::new(),
            position: all.position,
            limited: 0,
            withheld: 0,
        };
        let (mut last, mut unseen) = (after.seq, 0);
        let mut texts = None;
        for own in &all.items {
            let all = self.fates(own, &mut texts)?;
            let shown = all.iter().filter(|own| own.1).count();
            unseen += all.len() - shown;
            if shown == 0 {
                continue;
            }
            let full = !told.items.is_empty() && told.items.len() + shown > limit;
            if full || told.limited > 0 {
                told.limited += shown;
                continue;
            }
            told.withheld += std::mem::take(&mut unseen);
            last = own.seq;
            for (obj, _) in all.into_iter().filter(|own| own.1) {
                told.items.push(self.told_of(obj, own)?);
            }
        }
        match told.limited {
            0 => told.withheld += unseen,
            _ => told.position.seq = last,
        }
        Ok(told)
    }

    /// 変化を、どの対象の1件として扱い、見せるか。見せないものは件数にする。空なら、件数にも入れない。採用した変更案の
    /// 文章は、知識も使うので、二つになることがある。
    ///
    /// `texts` には、文章の変わった操作の、持ち主を覚えておく
    fn fates(
        &self,
        own: &Recorded,
        texts: &mut Option<((Ulid, EventKind), Vec<Holder>)>,
    ) -> Result<Vec<(Obj, bool)>, StoreError> {
        let obj = own.event.obj;
        match obj.kind() {
            Kind::Knowledge | Kind::Proposal | Kind::Source | Kind::Entry => {
                return Ok(vec![(obj, self.tells(obj, own.op)?)]);
            }
            Kind::Text => {}
            // 照合例、担当、取り込み元、発端の中の文字の変化は、約束の `changes` にない
            _ => return Ok(Vec::new()),
        }
        let key = (own.op, own.event.kind);
        if texts.as_ref().is_none_or(|own| own.0 != key) {
            *texts = Some((key, self.holders(own.op, own.event.kind)?));
        }
        let all = texts.iter().flat_map(|own| &own.1);
        let mut seen = Vec::new();
        for holder in all.filter(|holder| holder.seq == own.seq) {
            let value = scopes::value(self.tx, holder.obj)?.ok_or_else(broken)?;
            // `index` は製品が受け、写しを直すので、きっかけによらず返す
            let mut sent = *self.reader == Reader::Index;
            for cause in &holder.causes {
                sent = sent || self.sends(cause, (holder.obj, &value))?;
            }
            if sent {
                seen.push((holder.obj, self.tells(holder.obj, own.op)?));
            }
        }
        Ok(seen)
    }

    /// 一つの操作で変わった文章の、持ち主のすべて。持ち主も同じように変わり、それを見せるなら、二度は並べないように除く
    fn holders(&self, op: Ulid, kind: EventKind) -> Result<Vec<Holder>, StoreError> {
        // 種類を文に書くと、`events_visibility` で引ける
        let sql = format!(
            "SELECT seq, obj FROM events WHERE op_id = ?1 AND kind = '{}' ORDER BY seq",
            kind.name()
        );
        let mut found = self.tx.prepare_cached(&sql)?;
        let mut rows = found.query([op.to_string()])?;
        let (mut all, mut whole) = (BTreeMap::new(), Vec::new());
        while let Some(row) = rows.next()? {
            let (seq, obj) = (unsigned(row, 0)?, row.get::<_, String>(1)?);
            let obj = Obj::parse(&obj).ok_or_else(broken)?;
            if obj.kind() != Kind::Text {
                if obj.kind().is_own() && self.tells(obj, op)? {
                    whole.push((obj.kind(), obj.id()));
                }
                continue;
            }
            for (kind, id, cause) in holders(self.tx, obj.id(), Some(op))? {
                let own = all.entry((kind, id)).or_insert((seq, Vec::new()));
                own.0 = seq;
                own.1.push(cause);
            }
        }
        let all = all.into_iter().filter(|own| !whole.contains(&own.0));
        let all = all.map(|((kind, id), (seq, causes))| {
            let obj = current(self.tx, kind, id)?.ok_or_else(broken)?;
            Ok(Holder { obj, seq, causes })
        });
        all.collect()
    }

    /// 対象の変化を見せてよいか。今の値で決める。
    ///
    /// `index` には、どこにも送れない対象のものも、参照だけで見せる。初めからどこにも送れない対象を作った操作のものは除く。
    ///
    /// 控えから戻して失われた対象も、消した変化だけは指す。値が分からないので、AIには見せない
    fn tells(&self, obj: Obj, op: Ulid) -> Result<bool, StoreError> {
        let Some(value) = scopes::value(self.tx, obj)? else {
            return Ok(matches!(self.reader, Reader::Index | Reader::Human));
        };
        if self.readable(&value) || *self.reader != Reader::Index {
            return Ok(self.readable(&value));
        }
        let first = Obj::new(obj.kind(), obj.id(), obj.part().map(|_| 1)).ok_or_else(broken)?;
        let sql = "SELECT (SELECT before FROM scope_changes AS own JOIN events USING (op_id)
                           WHERE own.key = scopes.key AND kind = 'visibility' AND obj = own.key
                           ORDER BY seq LIMIT 1)
                   FROM scopes WHERE key = ?1 AND op_id = ?2";
        let mut found = self.tx.prepare_cached(sql)?;
        let made = found.query_row([first.to_string(), op.to_string()], |row| {
            row.get::<_, Option<String>>(0)
        });
        Ok(match made.optional()? {
            // ほかの操作で作った
            None => true,
            // 作ってから、値が変わっていない
            Some(None) => false,
            Some(Some(born)) => self.readable(&read_scope(&born).ok_or_else(broken)?),
        })
    }

    /// 発端は、どのAIにも送れるときだけ返す。この1件には値を付けず、読んだ会話の値も厳しくしないため。失われた対象では返さない。
    /// `index` でも `external` は見ない。会話の `external` はいつも `none` で、他製品が変化を追うための参照は、外への公開でないため
    fn told_of(&self, obj: Obj, own: &Recorded) -> Result<Told, StoreError> {
        let from = match own.event.obj.kind() {
            _ if scopes::value(self.tx, obj)?.is_none() => None,
            Kind::Text => {
                let sql = "SELECT source FROM scopes JOIN operations USING (op_id) WHERE key = ?1";
                let mut found = self.tx.prepare_cached(sql)?;
                found.query_row([obj.to_string()], |row| Ok(source(self.tx, row, 0)))??
            }
            _ => own.event.source.clone(),
        };
        let from = from.map(|own| own.map(|own| own.body));
        let reader = match self.reader {
            Reader::Provider(_) | Reader::Index => &Reader::AnyAi,
            own => own,
        };
        let source = from.map(|own| View::new(self.tx, reader).for_changes().send(own));
        Ok(Told {
            kind: own.event.kind,
            obj,
            source: source.transpose()?,
            by: own.by,
            op: own.op,
            at: own.at,
        })
    }
}
