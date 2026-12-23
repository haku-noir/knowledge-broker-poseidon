//! 参照を開く（`resolve`、`show`）、逆に引く（`links`）。今あるのは、投入だけ。

use kbp_rules::actors::{Actors, By};
use kbp_rules::entry::title;
use kbp_rules::refs::{Ref, Target};
use kbp_rules::visibility::{Ai, Reader};
use kbp_store::{Entry, Found, Linked, Shown, Store, StoreError, View};
use serde_json::{Value, json};

use crate::call::Call;
use crate::input;
use crate::refusal::Refusal;
use crate::reply::{Reply, actor, ai_json, by_ref};
use crate::stamp::rfc3339;
use crate::value_file::{ValueFile, limited};

/// 開く参照の、引数の呼び名
pub const REFS: &str = "refs";
/// 一度に受ける参照の数
const MOST: usize = 50;

enum Answer {
    Open(Box<Entry>),
    /// `status` と `note`
    Closed(&'static str, Option<&'static str>),
}

pub fn resolve(call: &Call) -> Result<Reply, Refusal> {
    items(call, false)
}

pub fn show(call: &Call) -> Result<Reply, Refusal> {
    items(call, true)
}

/// 渡された文字のままの参照と、読んだもの
fn targets(call: &Call) -> Result<(Vec<String>, Vec<Ref>), Refusal> {
    let given = call.args.values(REFS);
    if given.len() > MOST {
        return Err(Refusal::invalid("参照は、一度に50件まで"));
    }
    let refs = input::refs("引数", &given)?;
    Ok((given, refs))
}

fn opened(call: &Call) -> Result<(Store, Actors, Reader), Refusal> {
    let store = call.store()?;
    let actors = store.actors()?;
    let reader = call.reader(&actors)?;
    Ok((store, actors, reader))
}

fn answer(view: &View, own: &Ref) -> Result<Answer, StoreError> {
    let closed = |status, note| Ok(Answer::Closed(status, note));
    match own {
        Ref::Object {
            kind: Target::KbpEntry,
            id,
            version: None,
            ..
        } => Ok(match view.entry(*id)? {
            Found::Shown(own) => Answer::Open(own.into()),
            Found::Withheld => Answer::Closed("withheld", None),
            Found::Missing => Answer::Closed("not_found", None),
        }),
        own if own.is_foreign() => closed("foreign", None),
        own if own.is_git() => closed(
            "unavailable",
            Some("取り込み元の登録を、この版では扱えないので、確かめられない"),
        ),
        own if own.is_old() => closed(
            "unavailable",
            Some("旧い参照の対応表を、この版では扱えないので、確かめられない"),
        ),
        _ => closed("not_found", None),
    }
}

fn items(call: &Call, whole: bool) -> Result<Reply, Refusal> {
    let (given, refs) = targets(call)?;
    let (store, actors, reader) = opened(call)?;
    let mut answers = store.view(&reader, |view| {
        let all = refs.iter().map(|own| answer(view, own));
        all.collect::<Result<Vec<_>, _>>()
    })?;
    let mut warnings = Vec::new();
    let shown = given
        .iter()
        .zip(&answers)
        .filter_map(|(own, answer)| match answer {
            Answer::Open(entry) => Some((&**own, &entry.value.ai)),
            Answer::Closed(..) => None,
        });
    if !ValueFile::read(&reader).tell(shown, &mut warnings) {
        for own in &mut answers {
            if matches!(own, Answer::Open(entry) if limited(&entry.value.ai)) {
                *own = Answer::Closed("unavailable", None);
            }
        }
    }
    let withheld = answers
        .iter()
        .filter(|own| matches!(own, Answer::Closed("withheld", _)));
    let withheld = withheld.count();
    let items = given
        .iter()
        .zip(&answers)
        .map(|(own, answer)| match answer {
            Answer::Open(entry) => item(own, entry, whole.then_some(&actors)),
            Answer::Closed(status, None) => json!({"ref": own, "status": status}),
            Answer::Closed(status, note) => json!({"ref": own, "status": status, "note": note}),
        });
    Ok(Reply {
        warnings,
        withheld,
        ..Reply::new(json!({"items": items.collect::<Vec<_>>()}))
    })
}

/// `whole` があれば、全体を付ける
fn item(given: &str, own: &Entry, whole: Option<&Actors>) -> Value {
    let at = rfc3339(own.at);
    let mut item = json!({
        "ref": given, "status": "ok", "title": title(&own.body), "summary": null,
        "state": "unhandled", "version": null, "current_version": null, "changed": false,
        "rev": own.rev, "replaced_by": null, "updated_at": at, "ai": ai_json(&own.value.ai),
        "external": own.value.external.name(),
    });
    if let Some(actors) = whole {
        let by = match own.by {
            By::Name(id) => actor(actors, id),
            by => by_ref(by, None),
        };
        item["detail"] = json!({
            "body": own.body, "refs": own.refs.iter().map(Shown::to_string).collect::<Vec<_>>(),
            "source": own.source.as_ref().map(Shown::to_string), "created_by": by, "created_at": at,
            "used_in": null, "dropped_reason": null,
        });
    }
    item
}

pub fn links(call: &Call) -> Result<Reply, Refusal> {
    let (given, refs) = targets(call)?;
    let [same_version, all] = ["same_version", "show_restricted"].map(|own| call.args.has(own));
    let (store, _, reader) = opened(call)?;
    let found = store.view(&reader, |view| {
        let all = refs.iter().map(|own| view.linked(own, same_version));
        all.collect::<Result<Vec<_>, _>>()
    })?;
    let file = ValueFile::read(&reader);
    // 参照ごとに、返すものと、題を出さずに分けるもの
    let split = |apart: &dyn Fn(&Ai) -> bool| -> Vec<(Vec<&Linked>, Vec<&Linked>)> {
        let rows = found.iter().map(|(rows, _)| rows);
        rows.map(|rows| rows.iter().partition(|own| !apart(&own.value.ai)))
            .collect()
    };
    let mut parts = split(&|ai| file.sets_apart(ai, all));
    let shown: Vec<_> = parts.iter().flat_map(|(own, _)| own).collect();
    let names: Vec<String> = shown.iter().map(|own| own.obj.to_string()).collect();
    let shown = names
        .iter()
        .zip(&shown)
        .map(|(name, own)| (&**name, &own.value.ai));
    let mut warnings = Vec::new();
    if !file.tell(shown, &mut warnings) {
        parts = split(&|ai| limited(ai) || file.sets_apart(ai, all));
    }
    let results = given.iter().zip(&parts).map(|(own, (items, apart))| {
        let items = items.iter().map(|own| {
            json!({"ref": own.obj.to_string(), "role": own.role.name(), "title": own.title,
                   "state": "unhandled", "to": own.to.to_string(), "match": own.how.name(),
                   "other_version": own.other_version, "impact": null, "excerpt_bytes": 0,
                   "ai": ai_json(&own.value.ai)})
        });
        let mut apart: Vec<_> = apart.iter().map(|own| (own.obj, &own.value.ai)).collect();
        apart.sort();
        apart.dedup();
        let apart = apart.iter().map(|(own, ai)| json!({"ref": own.to_string(), "ai": ai_json(ai)}));
        json!({"ref": own, "items": items.collect::<Vec<_>>(), "restricted": apart.collect::<Vec<_>>()})
    });
    Ok(Reply {
        warnings,
        withheld: found.iter().map(|(_, withheld)| withheld).sum(),
        ..Reply::new(json!({"results": results.collect::<Vec<_>>()}))
    })
}
