//! 一つの操作の照合と、結果をDBに当てる所。

use std::fmt;

use kbp_rules::actors::{Actor, ActorKind, Actors, By, Name, Named, Origin};
use kbp_rules::change::{Change, Item, Outcome, Request, Source, State};
use kbp_rules::ids::Ulid;
use kbp_rules::objects::Obj;
use kbp_rules::reason::Reason;
use kbp_rules::visibility::Reader;
use rusqlite::{Connection, OptionalExtension, Params, Row, Transaction, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::value::{ai_text, read_ai};
use crate::{CosmosFile, StoreError};

/// 操作の返事。再送には、残しておいた最初のものを返す
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub items: Vec<Item>,
    /// `init` が、`cosmos.toml` にしたこと
    pub settings: Option<CosmosFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    /// 今回、保存した
    Applied(Reply),
    /// 前に保存してあった。何も変えていない（KBP-5）
    Replayed(Reply),
}

/// 変更できなかった理由。どれも、何も変えていない。
///
/// ただし、`Store` の `Unavailable` では、確定できたかが分からないことがある。同じ操作IDで
/// 送り直せば、確定していれば最初の返事が、していなければ今回の結果が返る
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeError {
    Refused(Reason),
    Store(StoreError),
}

impl fmt::Display for ChangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(reason) => f.write_str(reason.message()),
            Self::Store(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ChangeError {}

impl From<Reason> for ChangeError {
    fn from(reason: Reason) -> Self {
        Self::Refused(reason)
    }
}

impl From<StoreError> for ChangeError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// 二つの照合値。文章が入り得るのは `input` だけで、消去のときは、そちらだけを消す
pub(crate) struct Key {
    who: [u8; 32],
    input: [u8; 32],
}

impl Key {
    /// `by` は、`init` では `None`。最初の人は、再送のときにはもういるが、初めはいなかったため
    pub(crate) fn new(request: &Request, named: &Named, by: Option<By>, input: &Value) -> Self {
        let reader = match &named.reader {
            Reader::Human => "human".into(),
            Reader::Index => "index".into(),
            Reader::AnyAi => "ai".into(),
            Reader::Provider(own) => format!("ai:{}", own.as_str()),
        };
        let by = by.map(|by| (by_kind(by), by.id().to_string()));
        Self {
            who: digest(json!([request.operation.name(), by, reader])),
            input: digest(input.clone()),
        }
    }
}

/// 項目の並び順は問わない
fn digest(mut content: Value) -> [u8; 32] {
    content.sort_all_objects();
    Sha256::digest(content.to_string()).into()
}

/// 同じ操作IDの記録があれば、最初の返事を返す。内容が違えば断る
pub(crate) fn seen(conn: &Connection, op: Ulid, key: &Key) -> Result<Option<Reply>, ChangeError> {
    let sql = "SELECT who, input, reply FROM operations WHERE op_id = ?1";
    let found: Option<([u8; 32], Option<[u8; 32]>, String)> = conn
        .query_row(sql, [op.to_string()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()
        .map_err(StoreError::from)?;
    match found {
        None => Ok(None),
        // 消去で入力の照合値を消した操作は、内容を比べられない。何も書かないので、最初の返事を返す
        Some((who, input, reply)) if who == key.who && input.is_none_or(|own| own == key.input) => {
            Ok(Some(read_reply(&reply).ok_or_else(broken)?))
        }
        Some(_) => Err(Reason::OpMismatch.into()),
    }
}

/// 記録、変更、返事のすべてを書く。一つでも書けなければ、呼んだ側が全部を取り消す
pub(crate) fn apply(
    tx: &Transaction,
    request: &Request,
    key: &Key,
    by: Option<By>,
    outcome: Outcome,
    settings: Option<CosmosFile>,
) -> Result<Reply, StoreError> {
    let reply = Reply {
        items: outcome.items,
        settings,
    };
    let (op, text) = (request.op.to_string(), reply_text(&reply));
    let source = |own: &Option<Source>| own.as_ref().map(|own| own.as_str().to_owned());
    let at = i64::try_from(request.at.0).map_err(|_| internal("大きすぎる時刻"))?;
    write(
        tx,
        "INSERT INTO operations(op_id, name, who, input, reply, by_kind, by_id, channel, source, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            op,
            request.operation.name(),
            key.who,
            key.input,
            text,
            by.map(by_kind),
            by.map(|by| by.id().to_string()),
            request.channel.name(),
            source(&request.source),
            at
        ],
    )?;
    for change in &outcome.changes {
        #[cfg(test)]
        crate::stop::part();
        match change {
            Change::Text(own) => write(
                tx,
                "INSERT INTO texts(id, obj, field, body, op_id) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    own.id.to_string(),
                    own.obj.to_string(),
                    own.field.name(),
                    own.body,
                    op
                ],
            ),
            Change::Actor(own) => {
                let (home, text) = match &own.origin {
                    Origin::Wmh => ("wmh", None),
                    Origin::Kbp { text, .. } => ("kbp", Some(text.to_string())),
                };
                write(
                    tx,
                    "INSERT INTO actors(id, home, kind, name_text, op_id)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![own.id.to_string(), home, own.kind.name(), text, op],
                )
            }
            Change::Link { name, to } => write(
                tx,
                "UPDATE actors SET linked_to = ?2 WHERE id = ?1",
                [name.to_string(), to.to_string()],
            ),
            Change::Automation(id) => {
                write(tx, "UPDATE meta SET automation = ?1", [id.to_string()])
            }
            Change::Event(own) => write(
                tx,
                "INSERT INTO events(kind, obj, source, op_id) VALUES (?1, ?2, ?3, ?4)",
                params![
                    own.kind.name(),
                    own.obj.to_string(),
                    source(&own.source),
                    op
                ],
            ),
        }?;
    }
    Ok(reply)
}

/// 1行を書く。書けた行が1行でなければ、続けない
fn write(tx: &Transaction, sql: &str, parameters: impl Params) -> Result<(), StoreError> {
    match tx.prepare(sql)?.execute(parameters)? {
        1 => Ok(()),
        _ => Err(internal("書き換える行がない")),
    }
}

pub(crate) fn read_actors(conn: &Connection) -> Result<Actors, StoreError> {
    let mut actors = Actors {
        automation: conn
            .query_row("SELECT automation FROM meta", [], |r| Ok(id_or_none(r, 0)))??,
        ..Actors::default()
    };
    let mut all = conn.prepare(
        "SELECT a.id, a.kind, a.name_text, a.linked_to, o.source, t.body, t.erasures
         FROM actors AS a JOIN operations AS o USING (op_id) LEFT JOIN texts AS t ON t.id = name_text",
    )?;
    let mut rows = all.query([])?;
    while let Some(row) = rows.next()? {
        let kind: String = row.get(1)?;
        let origin = match id_or_none(row, 2)? {
            None => Origin::Wmh,
            Some(text) => {
                let (body, erasures): (String, i64) = (row.get(5)?, row.get(6)?);
                let name = (erasures == 0).then(|| Name::new(&body)).transpose();
                Origin::Kbp {
                    text,
                    name: name.map_err(|_| broken())?,
                    linked: id_or_none(row, 3)?,
                }
            }
        };
        let own = Actor {
            id: id(row, 0)?,
            kind: ActorKind::from_name(&kind).ok_or_else(broken)?,
            origin,
            source: source(row, 4)?,
        };
        actors.all.insert(own.id, own);
    }
    Ok(actors)
}

pub(crate) fn id_or_none(row: &Row, at: usize) -> Result<Option<Ulid>, StoreError> {
    let text: Option<String> = row.get(at)?;
    text.map(|text| Ulid::parse(&text).ok_or_else(broken))
        .transpose()
}

pub(crate) fn id(row: &Row, at: usize) -> Result<Ulid, StoreError> {
    id_or_none(row, at)?.ok_or_else(broken)
}

pub(crate) fn source(row: &Row, at: usize) -> Result<Option<Source>, StoreError> {
    let text: Option<String> = row.get(at)?;
    let read = |text: String| Source::parse(&text).map_err(|_| broken());
    text.map(read).transpose()
}

fn by_kind(by: By) -> &'static str {
    match by {
        By::Wmh(_) => "wmh",
        By::Name(_) => "name",
        By::Thread(_) => "thread",
    }
}

pub(crate) fn read_by(kind: &str, id: Ulid) -> Option<By> {
    [By::Wmh(id), By::Name(id), By::Thread(id)]
        .into_iter()
        .find(|by| by_kind(*by) == kind)
}

fn settings_name(own: CosmosFile) -> &'static str {
    match own {
        CosmosFile::Created => "created",
        CosmosFile::Same => "same",
    }
}

/// `operations` に残す返事。人が書いた文章は入れず、名前だけの担当もIDで指す
fn reply_text(reply: &Reply) -> String {
    let items = reply.items.iter().map(|own| {
        json!({"obj": own.obj.to_string(), "state": own.state.map(State::name), "rev": own.rev,
               "made": own.made, "ai": own.ai.as_ref().map(ai_text)})
    });
    let items: Vec<_> = items.collect();
    json!({"items": items, "settings": reply.settings.map(settings_name)}).to_string()
}

fn read_reply(text: &str) -> Option<Reply> {
    /// `null` なら `None`。値があるのに読めなければ、全体を読めないとする
    fn optional<T>(own: &Value, read: impl Fn(&Value) -> Option<T>) -> Option<Option<T>> {
        match own.is_null() {
            true => Some(None),
            false => read(own).map(Some),
        }
    }
    let value: Value = serde_json::from_str(text).ok()?;
    let item = |own: &Value| {
        Some(Item {
            obj: Obj::parse(own["obj"].as_str()?)?,
            state: optional(&own["state"], |own| State::from_name(own.as_str()?))?,
            rev: optional(&own["rev"], |own| own.as_u64()?.try_into().ok())?,
            made: own["made"].as_bool()?,
            ai: optional(&own["ai"], |own| read_ai(own.as_str()?))?,
        })
    };
    let settings = |own: &Value| {
        let mut all = [CosmosFile::Created, CosmosFile::Same].into_iter();
        all.find(|file| Some(settings_name(*file)) == own.as_str())
    };
    let items = value["items"].as_array()?.iter().map(item);
    Some(Reply {
        items: items.collect::<Option<_>>()?,
        settings: optional(&value["settings"], settings)?,
    })
}

fn internal(why: &str) -> StoreError {
    StoreError::Internal(why.into())
}

/// 保存の値が、決まった形でない
pub(crate) fn broken() -> StoreError {
    internal("保存の値の形が違う")
}
