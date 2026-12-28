//! 控えを作る、並べる、確かめる、控えから戻す。全部を書き出す。

use std::path::{Path, PathBuf};

use kbp_rules::actors::Actors;
use kbp_rules::ids::Ulid;
use kbp_rules::reason::Reason;
use kbp_store::{Origin, Problem, SCHEMA_VERSION, Store, StoreError, Which};
use serde_json::{Value, json};

use crate::call::Call;
use crate::refusal::{Refusal, reference};
use crate::reply::{CONTRACT, Reply, actor, by_ref, warnings};
use crate::stamp::{NewIds, rfc3339};

/// `backup verify` に渡す、控えの番号
pub const ID: &str = "backup-id";

pub fn create(call: &Call) -> Result<Reply, Refusal> {
    let mut fields = call.fields()?;
    let to = fields.text("to")?.map(PathBuf::from);
    fields.alone(match to {
        Some(_) => Reason::CopyNeedsPerson,
        None => Reason::NothingDecided,
    })?;
    fields.finish()?;
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    let made = store.back_up(&request, to.as_deref())?;
    Ok(Reply {
        warnings: warnings(&made.warnings),
        ..Reply::new(json!({"backup": shown(&store, &(&made.backup).into())}))
    })
}

pub fn export(call: &Call) -> Result<Reply, Refusal> {
    let mut fields = call.fields()?;
    fields.alone(Reason::ExportNeedsPerson)?;
    let to = fields.text("to")?.map(PathBuf::from);
    fields.finish()?;
    let to = to.ok_or_else(|| Refusal::lacking("to", "書き出す先の指定がない"))?;
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    let made = store.export(&request, &to, CONTRACT)?;
    let file = made.file.as_ref();
    Ok(Reply {
        warnings: warnings(&made.warnings),
        ..Reply::new(json!({
            "place": place_of(&store, &made.path), "at": rfc3339(made.at), "schema": SCHEMA_VERSION,
            "objects": made.objects, "bytes": file.map(|own| own.bytes),
            "sha256": file.map(|own| &own.sha256),
        }))
    })
}

pub fn list(call: &Call) -> Result<Reply, Refusal> {
    let store = call.store()?;
    check_reader(call, &store)?;
    let all = store.backups()?;
    let all: Vec<_> = all.iter().map(|own| shown(&store, &own.into())).collect();
    Ok(Reply::new(json!({"backups": all})))
}

pub fn verify(call: &Call) -> Result<Reply, Refusal> {
    let id = call.args.value(ID).and_then(Ulid::parse);
    let id = id.ok_or_else(|| Refusal::invalid("控えは、一覧にある番号で渡す"))?;
    let store = call.store()?;
    check_reader(call, &store)?;
    let (backup, problems) = store.verify(id)?;
    let told = problems.iter().map(|own| match own {
        Problem::Damaged => "SQLiteの検査で、壊れていると分かった",
        Problem::Links => "ないものを指している行がある",
        Problem::Count => "KBPのものの数が、作ったときと違う",
    });
    Ok(Reply::new(json!({
        "backup": shown(&store, &(&backup).into()), "good": problems.is_empty(),
        "problems": told.collect::<Vec<_>>(),
    })))
}

pub fn restore(call: &Call) -> Result<Reply, Refusal> {
    let mut fields = call.fields()?;
    fields.alone(Reason::RestoreNeedsPerson)?;
    let id = fields.read("backup", |own| Ulid::parse(own.as_str()?))?;
    let place = fields.text("place")?.map(PathBuf::from);
    let accept_loss = fields.read("accept_loss", Value::as_bool)?;
    fields.finish()?;
    let which = match (id, &place) {
        (Some(id), None) => Which::Id(id),
        (None, Some(path)) if path.is_absolute() => Which::File(path),
        (None, Some(_)) => return Err(Refusal::invalid("絶対パスで渡す: place")),
        (None, None) => return Err(Refusal::lacking("backup", "戻す控えの指定がない")),
        _ => return Err(Refusal::invalid("backup と place は、一緒に渡せない")),
    };
    let store = call.store()?;
    let actors = readable_actors(&store)?;
    let request = call.request(actors.as_ref())?;
    let counts = |visibility, redacted, collections: &[String]| {
        let mut own = json!({"visibility": visibility, "redacted": redacted});
        if !collections.is_empty() {
            own["collections"] = collections.into();
        }
        own
    };
    let accept_loss = accept_loss == Some(true);
    let done = match call.args.dry_run() {
        true => store.restored(&request, which, accept_loss)?,
        false => {
            let generation = NewIds::new(request.at)?.next();
            Some(store.restore(&request, generation, which, accept_loss)?)
        }
    };
    if let Some(done) = done {
        let previous = done.previous.as_deref().map(|own| place_of(&store, own));
        return Ok(Reply {
            warnings: [warnings(&done.warnings), too_strict(&done.names)].concat(),
            ..Reply::new(json!({
                "backup": shown(&store, &done.backup),
                "position": done.position.to_string(), "numbers": numbers(done.carried),
                "reapplied": counts(done.tightened, done.redacted, &done.names), "previous_place": previous,
            }))
        });
    }
    let own = store.preview_restore(&request, which)?;
    let mut withheld = 0;
    let mut refs = |all: &[_]| {
        let shown = all
            .iter()
            .filter(|_| call.for_human())
            .filter_map(reference);
        let shown: Vec<String> = shown.collect();
        withheld += all.len() - shown.len();
        shown
    };
    let (lost, unknown) = (refs(&own.lost), refs(&own.unknown));
    let actors = actors.unwrap_or_default();
    let lost_actors = own.lost_actors.iter().map(|own| actor(&actors, own.id()));
    let tightened = own.tightened.iter().filter(|own| own.kind().is_own());
    let database = match (own.readable, own.missing) {
        (true, _) => "readable",
        (_, true) => "missing",
        _ => "broken",
    };
    Ok(Reply {
        withheld,
        warnings: too_strict(&own.spread),
        ..Reply::new(json!({
            "backup": shown(&store, &(&own.backup).into()), "readable": own.readable,
            // 戻すまで決まらないもの
            "position": null, "previous_place": null, "database": database, "resync": true,
            "numbers": numbers(own.carried),
            "reapplied": counts(tightened.count() as u64, own.redacted.len() as u64, &own.spread),
            "lost": lost, "lost_count": own.lost.len(),
            "lost_actors": lost_actors.collect::<Vec<_>>(),
            // 参照を示さないときも、当て直せないものがあることは、戻す前に分かるようにする（KBP-34）
            "unknown": unknown, "unknown_count": own.unknown.len(), "unknown_texts": own.unknown_texts.len(),
        }))
    })
}

/// 控えの後の記録には、どの型を厳しくしたかがないので、全体と、すべての型に当てる。そのことを人に知らせる
fn too_strict(names: &[String]) -> Vec<Value> {
    let told = names.iter().map(|name| {
        let message = format!(
            "取り込み元「{name}」は、控えの後に不可にした分を当て直す。どの型の分かは残っていないので、\
             全体と、すべての型を不可にする。厳しすぎるなら、戻した後に collection edit で直す"
        );
        json!({"code": "collection_too_strict", "message": message, "next": ["collection edit"]})
    });
    told.collect()
}

fn numbers(carried: bool) -> &'static str {
    if carried { "carried" } else { "skipped" }
}

/// 担当の一覧。今のDBがないか、壊れていれば `None`
fn readable_actors(store: &Store) -> Result<Option<Actors>, Refusal> {
    match store.actors() {
        Ok(own) => Ok(Some(own)),
        Err(StoreError::Missing | StoreError::Damaged(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// 読む相手を確かめる。今のDBが読めなければ、担当の種別は分からないので、替えていないことだけを
/// 確かめる（KBP-35）。控えの情報には、公開範囲の値を持つものはない
fn check_reader(call: &Call, store: &Store) -> Result<(), Refusal> {
    match readable_actors(store)? {
        Some(actors) => call.reader(&actors).map(drop),
        None => Ok(call.given()?.named().map(drop)?),
    }
}

fn shown(store: &Store, own: &Origin) -> Value {
    json!({
        "id": own.id.to_string(), "at": rfc3339(own.at),
        "by": own.by.map(|by| by_ref(by, own.by_name.as_ref())),
        "place": place_of(store, &own.path), "schema": own.schema,
        "position": own.position.to_string(), "objects": own.objects,
    })
}

/// 控えの場所にあれば `backups/<名前>`、ほかの場所なら、渡された場所からのパス。区切りは `/` で書く
fn place_of(store: &Store, path: &Path) -> String {
    let text = match path.strip_prefix(store.backups_folder()) {
        Ok(name) => Path::new("backups")
            .join(name)
            .to_string_lossy()
            .into_owned(),
        Err(_) => path.to_string_lossy().into_owned(),
    };
    match cfg!(windows) {
        true => text.replace('\\', "/"),
        false => text,
    }
}
