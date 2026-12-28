//! 済んだ消去の記録（docs/detail.md 9章「送り直し」「控えから戻す」）。`operations` に残し、控えの後の記録にも、同じ
//! 内容の行を足す。送り直しへの返事と、控えから戻した後の「消した」という変化は、ここから作る。
//!
//! 消した文字列、理由、入力の照合値は入れない。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::change::{EventKind, Field};
use kbp_rules::ids::Ulid;
use kbp_rules::objects::Obj;
use kbp_rules::redact::Words;
use rusqlite::types::Value as Cell;
use rusqlite::{Connection, OptionalExtension, Transaction, params_from_iter};
use serde_json::{Value, json};

use crate::StoreError;
use crate::after::{Line, Redacted};
use crate::change::{broken, gather, id, write};
use crate::redact::kept;

/// 消した所の1件
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub obj: Obj,
    /// 別の値を持つ文章（抜粋、補足、理由）なら、それを持つ対象の、今の版
    pub of: Vec<Obj>,
    /// 変化には書かない文章（公開範囲を変えた理由、発端の中の文字）を、一覧で示すための対象の、今の版
    pub near: Vec<Obj>,
    pub field: Field,
    pub count: u64,
    /// 写しなら、当たった行
    pub line: Option<u64>,
    /// 担当か取り込み元の今の名前か、示す対象のない発端の、当たった部分を伏せたもの。返すときに読み、残さない
    pub name: Option<String>,
}

impl Place {
    pub(crate) fn json(&self) -> Value {
        let mut own = mark_json(&(self.obj, self.of.clone()));
        (own["field"], own["count"]) = (self.field.name().into(), self.count.into());
        if let Some(line) = self.line {
            own["line"] = line.into();
        }
        if !self.near.is_empty() {
            let near = self.near.iter().map(Obj::to_string);
            own["near"] = near.collect::<Vec<_>>().into();
        }
        own
    }

    fn read(own: &Value) -> Option<Self> {
        Some(Self {
            obj: Obj::parse(own["obj"].as_str()?)?,
            of: objs(&own["of"])?,
            near: match own.get("near") {
                Some(own) => objs(own)?,
                None => Vec::new(),
            },
            field: Field::from_name(own["field"].as_str()?)?,
            count: own["count"].as_u64()?,
            line: own["line"].as_u64(),
            name: None,
        })
    }
}

/// 消した対象と、それが文章のときの持ち主
pub(crate) type Mark = (Obj, Vec<Obj>);

pub(crate) fn mark_json(own: &Mark) -> Value {
    let of: Vec<_> = own.1.iter().map(Obj::to_string).collect();
    json!({"obj": own.0.to_string(), "of": of})
}

fn objs(own: &Value) -> Option<Vec<Obj>> {
    let all = own.as_array()?.iter();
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

    /// 控えの後の記録に書く形。戻す操作の返事にある、場所は書かない。索引で当たった所は、`texts` のIDの代わりに、コミットまでを書く。
    /// 記録の行は、後から直せないため
    pub(crate) fn json(&self) -> Value {
        let mut own = self.0.clone();
        if let Some(restored) = own["reply"]["restored"].as_object_mut() {
            restored["backup"]["path"] = "".into();
            restored["previous"] = Value::Null;
        }
        let indexed = own.pointer_mut("/reply/redacted/indexed");
        for own in indexed.and_then(Value::as_array_mut).into_iter().flatten() {
            *own = json!([own[2], own[1]]);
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

    /// 消した対象と、それが文章のときの持ち主。戻す操作なら、当て直したことを、代わりに知らせたもの
    fn marks(&self) -> Result<Vec<Mark>, StoreError> {
        let own = self.reply();
        let all = match own["redacted"].is_object() {
            true => &own["redacted"]["found"],
            false => &own["told"],
        };
        let all = all.as_array().into_iter().flatten();
        let read = |own: &Value| Some((Obj::parse(own["obj"].as_str()?)?, objs(&own["of"])?));
        all.map(|own| read(own).ok_or_else(broken)).collect()
    }

    /// 済んだ記録を失った消去のうち、この操作が代わりに知らせたもの
    pub(crate) fn covers(&self) -> impl Iterator<Item = Ulid> {
        let all = self.reply()["covers"].as_array().into_iter().flatten();
        all.filter_map(|own| Ulid::parse(own.as_str()?))
    }

    /// `tx` に、操作の行がなければ足す。した人がいなければ、`heir` の名にする
    fn keep(&self, tx: &Transaction, op: Ulid, heir: &[String; 2]) -> Result<(), StoreError> {
        let op = op.to_string();
        let known = "SELECT 1 FROM operations WHERE op_id = ?1";
        if tx.prepare_cached(known)?.exists([&op])? {
            return Ok(());
        }
        let sql = "INSERT INTO operations(op_id, name, who, by_kind, by_id, channel, at, reply)
                   SELECT ?1, own ->> 'name', unhex(own ->> 'who'), coalesce(actors.home_kind, ?3),
                          coalesce(actors.id, ?4), own ->> 'channel', own ->> 'at', own -> 'reply'
                   FROM (SELECT ?2 AS own) LEFT JOIN
                     (SELECT id, iif(home = 'wmh', 'wmh', 'name') AS home_kind FROM actors) AS actors
                       ON actors.id = own ->> 'by_id'";
        let [kind, id] = heir;
        write(tx, sql, (op, self.0.to_string(), kind, id))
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

/// 「消した」という変化を、まだなければ足し、足したかを返す。対象の発端に `words` があれば、発端は書かない。登録した
/// リポジトリIDは、文字でなく入っているので、消えないため
pub(crate) fn tell(
    tx: &Transaction,
    op: Ulid,
    obj: Obj,
    words: Option<&Words>,
) -> Result<bool, StoreError> {
    let (op, obj, kind) = (op.to_string(), obj.to_string(), EventKind::Redacted.name());
    let sql = "SELECT 1 FROM events WHERE op_id = ?1 AND kind = ?2 AND obj = ?3";
    if tx.prepare_cached(sql)?.exists((&op, kind, &obj))? {
        return Ok(false);
    }
    let sql = "SELECT source FROM scopes JOIN operations USING (op_id) WHERE key = ?1";
    let source: Option<Option<String>> = tx.query_row(sql, [&obj], |row| row.get(0)).optional()?;
    let shown = |own: &String| words.is_none_or(|words| kept(words, own) == *own);
    let source = source.flatten().filter(shown);
    let sql = "INSERT INTO events(kind, obj, source, op_id) VALUES (?1, ?2, ?3, ?4)";
    write(tx, sql, (kind, obj, source, op))?;
    Ok(true)
}

/// 変化に書く対象。別の値を持つ文章のままなら、根拠を送れない相手に見せずに済む。失われた持ち主は、文章からは引けないので、並べて書く
pub(crate) fn shown(tx: &Transaction, obj: Obj, of: &[Obj]) -> Result<Vec<Obj>, StoreError> {
    let mut found = tx.prepare_cached("SELECT 1 FROM scopes WHERE key = ?1")?;
    let mut there = |own: &Obj| found.exists([own.to_string()]);
    let whole = of.is_empty() || there(&obj)?;
    let mut all = Vec::from_iter(whole.then_some(obj));
    for own in of {
        if !whole || !there(own)? {
            all.push(*own);
        }
    }
    Ok(all)
}

/// 控えから戻す写しに、消去の操作と、「消した」という変化を、元の操作のまま足す。控えのファイルも直して
/// あるので、戻した内容からは分からない。何度戻しても、重ならない。新しく知らせた対象を返す。`gone` は、記録と控えにある、消した文章
pub(crate) fn carry(
    tx: &Transaction,
    now: Option<&Connection>,
    all: &BTreeMap<Ulid, Erasure>,
    heir: &[String; 2],
    gone: &Redacted,
) -> Result<BTreeSet<Obj>, StoreError> {
    let mut order: Vec<_> = all.iter().collect();
    order.sort_by_key(|own| own.1.0["at"].as_i64());
    let mut told = BTreeSet::new();
    for (op, own) in order {
        own.keep(tx, *op, heir)?;
        if let Some(now) = now {
            carry_texts(tx, now, *op, gone)?;
        }
        for (obj, of) in own.marks()? {
            for obj in shown(tx, obj, &of)? {
                if tell(tx, *op, obj, None)? {
                    told.insert(obj);
                }
            }
        }
    }
    Ok(told)
}

/// 消した理由と、返事が指す場所の文字。戻す写しに、対象か、指す返事があるときだけ引き継ぐ。今のDBが古い写しに替わっていて、もう
/// 消した文字が戻っていれば、引き継がない
fn carry_texts(
    tx: &Transaction,
    now: &Connection,
    op: Ulid,
    gone: &Redacted,
) -> Result<(), StoreError> {
    let sql = "SELECT id, obj, body, erasures, op_id, field FROM texts
               WHERE op_id = ?1 AND field IN ('reason', 'reference')
                 AND EXISTS (SELECT 1 FROM operations WHERE op_id = ?1 AND name = 'redact')";
    let mut found = now.prepare(sql)?;
    let mut rows = found.query([op.to_string()])?;
    while let Some(row) = rows.next()? {
        let erasures: u32 = row.get(3)?;
        if gone
            .get(&id(row, 0)?)
            .is_some_and(|own| own.erasures > erasures)
        {
            continue;
        }
        let own = (0..6).map(|at| row.get::<_, Cell>(at));
        let own = own.collect::<Result<Vec<_>, _>>()?;
        let sql = "SELECT (EXISTS (SELECT 1 FROM scopes WHERE key = ?2) OR EXISTS (
                        SELECT 1 FROM operations WHERE op_id = ?3 AND instr(reply, ?1)))
                      AND NOT EXISTS (SELECT 1 FROM texts WHERE id = ?1)";
        let fits: Option<bool> = tx
            .query_row(sql, [&own[0], &own[1], &own[4]], |row| row.get(0))
            .optional()?;
        if fits == Some(true) {
            let sql = "INSERT INTO texts(id, obj, body, erasures, op_id, field)
                       VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
            write(tx, sql, params_from_iter(own))?;
        }
    }
    Ok(())
}
