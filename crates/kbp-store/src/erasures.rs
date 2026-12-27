//! 済んだ消去の記録（docs/detail.md 9章「送り直し」「控えから戻す」）。`operations` に残し、控えの後の記録にも、同じ
//! 内容の行を足す。送り直しへの返事と、控えから戻した後の「消した」という変化は、ここから作る。
//!
//! 消した文字列、理由、入力の照合値は入れない。

use std::collections::BTreeMap;

use kbp_rules::change::{EventKind, Field};
use kbp_rules::ids::Ulid;
use kbp_rules::objects::Obj;
use rusqlite::{Connection, Transaction};
use serde_json::{Value, json};

use crate::StoreError;
use crate::after::Line;
use crate::change::{broken, gather, id, write};

/// 消した所の1件
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub obj: Obj,
    /// 別の値を持つ文章（抜粋、補足、理由）なら、それを持つ対象の、今の版
    pub of: Vec<Obj>,
    pub field: Field,
    pub count: u64,
}

impl Place {
    pub(crate) fn json(&self) -> Value {
        let mut own = mark_json(&(self.obj, self.of.clone()));
        (own["field"], own["count"]) = (self.field.name().into(), self.count.into());
        own
    }

    fn read(own: &Value) -> Option<Self> {
        Some(Self {
            obj: Obj::parse(own["obj"].as_str()?)?,
            of: of(own)?,
            field: Field::from_name(own["field"].as_str()?)?,
            count: own["count"].as_u64()?,
        })
    }
}

/// 消した対象と、それが文章のときの持ち主
pub(crate) type Mark = (Obj, Vec<Obj>);

pub(crate) fn mark_json(own: &Mark) -> Value {
    let of: Vec<_> = own.1.iter().map(Obj::to_string).collect();
    json!({"obj": own.0.to_string(), "of": of})
}

fn of(own: &Value) -> Option<Vec<Obj>> {
    let all = own["of"].as_array()?.iter();
    all.map(|own| Obj::parse(own.as_str()?)).collect()
}

pub(crate) fn places(own: &Value) -> Result<Vec<Place>, StoreError> {
    let all = own.as_array().into_iter().flatten();
    all.map(|own| Place::read(own).ok_or_else(broken)).collect()
}

/// `operations` の1行のうち、引き継ぐもの。入力の照合値と発端は、入れない
#[derive(Clone)]
pub(crate) struct Erasure(Value);

impl Erasure {
    /// 今あるDBの、操作の行から
    pub(crate) fn of(conn: &Connection, op: Ulid) -> Result<Self, StoreError> {
        let own = Self::all(conn, &format!("op_id = '{op}'"))?;
        own.into_values().next().ok_or_else(broken)
    }

    fn all(conn: &Connection, filter: &str) -> Result<BTreeMap<Ulid, Self>, StoreError> {
        let sql = format!(
            "SELECT op_id, json_object('name', name, 'who', hex(who), 'by_kind', by_kind,
                      'by_id', by_id, 'channel', channel, 'at', at, 'reply', json(reply))
             FROM operations WHERE {filter}"
        );
        gather(conn, &sql, [], |row| {
            let own: String = row.get(1)?;
            let own = serde_json::from_str(&own).map_err(|_| broken())?;
            Ok((id(row, 0)?, Self(own)))
        })
    }

    /// 控えの後の記録に書く形。戻す操作の返事にある、場所は書かない
    pub(crate) fn json(&self) -> Value {
        let mut own = self.0.clone();
        if let Some(restored) = own["reply"]["restored"].as_object_mut() {
            restored["backup"]["path"] = "".into();
            restored["previous"] = Value::Null;
        }
        own
    }

    pub(crate) fn reply(&self) -> &Value {
        &self.0["reply"]
    }

    pub(crate) fn is_by(&self, who: &[u8; 32]) -> bool {
        let hex: String = who.iter().map(|own| format!("{own:02X}")).collect();
        self.0["who"] == hex
    }
}

/// 今のDBと、控えの後の記録の行にある、済んだ消去のすべて
pub(crate) fn known(
    now: Option<&Connection>,
    lines: &[Line],
) -> Result<BTreeMap<Ulid, Erasure>, StoreError> {
    let noted = lines
        .iter()
        .filter_map(|own| Some((own.op?, Erasure(own.erased.clone()?))));
    let mut all: BTreeMap<Ulid, Erasure> = noted.collect();
    if let Some(conn) = now {
        let sql = "name = 'redact' OR json_type(reply, '$.told') = 'array'";
        all.extend(Erasure::all(conn, sql)?);
    }
    Ok(all)
}

/// 「消した」という変化を、まだなければ足し、足したかを返す
pub(crate) fn tell(tx: &Transaction, op: Ulid, obj: Obj) -> Result<bool, StoreError> {
    let (op, obj, kind) = (op.to_string(), obj.to_string(), EventKind::Redacted.name());
    let sql = "SELECT 1 FROM events WHERE op_id = ?1 AND kind = ?2 AND obj = ?3";
    if tx.prepare_cached(sql)?.exists((&op, kind, &obj))? {
        return Ok(false);
    }
    let sql = "INSERT INTO events(kind, obj, source, op_id) VALUES (?1, ?2,
                 (SELECT source FROM scopes JOIN operations USING (op_id) WHERE key = ?2), ?3)";
    write(tx, sql, (kind, obj, op))?;
    Ok(true)
}
