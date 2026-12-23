//! 資料・道具・スキルの台帳。

use kbp_rules::ids::Ulid;
use kbp_rules::material::{self, Class, File, Given, Material};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::refs::{Ref, Target};
use kbp_rules::visibility::{Ai, External, Permit, Provider};
use kbp_store::{ChangeError, Listed, Now};
use serde_json::{Value, json};

use crate::call::Call;
use crate::input::{self, Fields};
use crate::ops::written::written;
use crate::refusal::Refusal;
use crate::reply::{Reply, ai_json};
use crate::stamp::NewIds;
use crate::value_file::{ValueFile, limited};

/// 改訂する資料の、引数の呼び名。発端の指定（`source`）とは別のもの
pub const REVISED: &str = "revised";
/// 一覧で返す件数。省いたときと、上限
const PAGE: (usize, usize) = (10, 50);

pub fn add(call: &Call) -> Result<Reply, Refusal> {
    save(call, None)
}

pub fn version(call: &Call) -> Result<Reply, Refusal> {
    let given = call.args.value(REVISED).unwrap_or_default();
    match input::refs("引数", &[given.into()])?.pop() {
        Some(Ref::Object {
            kind: Target::KbpSource,
            id,
            version: Some(version),
            spot: None,
        }) => save(call, Some((id, version))),
        _ => Err(Refusal::invalid(
            "改訂する資料は、kbp:source/<ID>@<今の版> で指す",
        )),
    }
}

/// `revised` は、改訂する資料と、見ていた版。登録では `None`
fn save(call: &Call, revised: Option<(Ulid, u32)>) -> Result<Reply, Refusal> {
    let mut fields = call.fields()?;
    let mut input = fields.value();
    if let Some(own) = revised.and_then(|(id, version)| Obj::new(Kind::Source, id, Some(version))) {
        input = json!({"revised": own.to_string(), "to": input});
    }
    let given = given(&mut fields)?;
    fields.finish()?;
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    let mut ids = NewIds::new(request.at)?;
    let done = store.change(&request, &input, |now: &Now| {
        // 鍵を取ってから読む。待っている間に、会話が読んだものも合わせるため
        let read = ValueFile::read(&now.caller.named.reader).conversation;
        let mut next = || ids.next();
        let outcome = match revised {
            None => material::add(&mut next, &request, &given, read),
            Some(own) => {
                let last = now.material(own.0)?;
                material::revise(&mut next, &request, &now.caller, own, last, &given, read)
            }
        };
        outcome.map_err(ChangeError::from)
    })?;
    // 改訂では、前の版の値を引き継ぐことがある。厳しくした元は会話だけなので、新しく不可になって
    // いない不可は、どれも前からのもの
    let before = |denied: &Ai, now: &Ai, name: &Provider| {
        now.of(name) == Permit::Deny && denied.of(name) == Permit::Allow
    };
    Ok(written(done, before))
}

fn given(fields: &mut Fields) -> Result<Given, Refusal> {
    let lacking = |name| move || Refusal::lacking(name, "資料の登録に要る項目がない");
    let text = |own: &Value| own.as_str().map(String::from);
    let toc = |own: &Value| {
        let all = own.as_array()?.iter();
        all.map(|own| {
            let keys = own.as_object()?.len();
            let own = [text(&own["heading"])?, text(&own["place"])?];
            (keys == 2).then_some(own)
        })
        .collect::<Option<Vec<_>>>()
    };
    let files = |own: &Value| {
        let all = own.as_array()?.iter();
        all.map(|own| {
            let sha256 = own["sha256"].as_str()?.to_ascii_lowercase();
            let hex = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit());
            let bytes = own["bytes"].as_i64()?.try_into().ok()?;
            let name = text(&own["name"])?;
            (hex && own.as_object()?.len() == 3).then_some(File {
                name,
                sha256,
                bytes,
            })
        })
        .collect::<Option<Vec<_>>>()
    };
    let class = fields.read("class", class)?;
    let material = Material {
        class: class.ok_or_else(lacking("class"))?,
        title: fields.text("title")?.ok_or_else(lacking("title"))?,
        summary: fields.text("summary")?.ok_or_else(lacking("summary"))?,
        place: fields.text("place")?.ok_or_else(lacking("place"))?,
        caution: fields.text("caution")?,
        terms: fields.text("terms")?,
        version_check: fields.text("version_check")?,
        own: fields.read("own", Value::as_bool)?.unwrap_or(false),
        toc: fields.read("toc", toc)?.unwrap_or_default(),
        files: fields.read("files", files)?.unwrap_or_default(),
    };
    Ok(Given {
        material,
        ai: fields.read("ai", input::ai)?,
        external: fields.read("external", |own| External::from_name(own.as_str()?))?,
        homes: homes(),
    })
}

/// このPCの利用者のフォルダ
pub fn homes() -> Vec<String> {
    let homes = ["USERPROFILE", "HOME"].map(std::env::var_os).into_iter();
    let homes = homes.flatten().chain(std::env::home_dir().map(Into::into));
    homes.map(|own| own.to_string_lossy().into()).collect()
}

fn class(own: &Value) -> Option<Class> {
    Class::from_name(own.as_str()?)
}

pub fn list(call: &Call) -> Result<Reply, Refusal> {
    let class = call.args.read("class", Class::from_name)?;
    let after = call.args.read("after", Ulid::parse)?;
    let count = |own: &str| own.parse().ok().filter(|own| (1..=PAGE.1).contains(own));
    let limit = call.args.read("limit", count)?.unwrap_or(PAGE.0);
    let all = call.args.has("show_restricted");
    let (store, _, reader) = call.opened()?;
    let page = store.view(&reader, |view| view.sources(class, after, limit))?;
    let file = ValueFile::read(&reader);
    let split = |apart: &dyn Fn(&Ai) -> bool| -> (Vec<&Listed>, Vec<&Listed>) {
        let items = page.items.iter();
        items.partition(|own| !apart(&own.value.ai))
    };
    let mut parts = split(&|ai| file.sets_apart(ai, all));
    let names: Vec<String> = parts.0.iter().map(|own| own.obj.to_string()).collect();
    let shown = names.iter().zip(&parts.0);
    let shown = shown.map(|(name, own)| (&**name, &own.value.ai));
    let mut warnings = Vec::new();
    if !file.tell(shown, &mut warnings) {
        parts = split(&|ai| limited(ai) || file.sets_apart(ai, all));
    }
    let items = parts.0.iter().map(|Listed { obj, value, own }| {
        json!({"ref": obj.to_string(), "class": own.class.name(), "title": own.title,
               "summary": own.summary, "terms": own.terms, "ai": ai_json(&value.ai)})
    });
    let apart = parts.1.iter();
    let apart = apart.map(|own| json!({"ref": own.obj.to_string(), "ai": ai_json(&own.value.ai)}));
    let last = page.items.last().filter(|_| page.limited > 0);
    Ok(Reply {
        warnings,
        limited: page.limited,
        withheld: page.withheld,
        next: last.map(|own| own.obj.id().to_string()),
        ..Reply::new(json!({"items": items.collect::<Vec<_>>(),
                            "restricted": apart.collect::<Vec<_>>()}))
    })
}
