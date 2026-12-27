//! 廃止した製品の記録の写しを入れる所と、ファイルを確かめる所。

use std::collections::BTreeSet;
use std::path::Path;

use kbp_rules::archive::{Fault, Sort};
use kbp_rules::reason::{Reason, Reject};
use kbp_rules::visibility::{External, Reader, Scope};
use kbp_store::{CopyError, Differ, ORIGINAL, SECOND, read_copies};
use serde_json::{Value, json};

use crate::call::Call;
use crate::input;
use crate::ops::page::valued;
use crate::ops::written::written;
use crate::refusal::Refusal;
use crate::reply::{Reply, SPACE, ai_json};
use crate::stamp::NewIds;
use crate::value_file::{ValueFile, limited};

pub fn add(call: &Call) -> Result<Reply, Refusal> {
    let mut fields = call.fields()?;
    fields.alone(Reason::NeedsPerson)?;
    let input = fields.value();
    let place = fields.text("place")?;
    let ai = fields.read("ai", input::ai)?;
    fields.finish()?;
    let place = place.ok_or_else(|| Refusal {
        missing: vec![("place", "写しのフォルダの絶対パス".into())],
        ..Refusal::invalid("写しのフォルダがない")
    })?;
    if !Path::new(&place).is_absolute() {
        return Err(Refusal::invalid("絶対パスで渡す: place"));
    }
    let ai = ai.ok_or(Reason::ScopeNotGiven)?;
    let value = Scope {
        ai,
        external: External::None,
    };
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    // 人でなければ断ると分かっているので、示された場所のファイルは読まない
    let actors = store.actors()?;
    let caller = actors.caller(request.given.named()?, request.checked)?;
    caller.person()?;
    let from = Path::new(&place);
    let read = read_copies(from, request.secret_checked);
    let mut ids = NewIds::new(request.at)?;
    let done = store.add_copies(&request, &input, from, read, &mut || ids.next(), &value);
    let done = done.map_err(|own| match own {
        CopyError::Faults(all) => refused(&all),
        CopyError::Change(own) => own.into(),
    })?;
    let mut reply = written(done, |_, _, _| false);
    let items = reply.data["items"].as_array().into_iter().flatten();
    let skipped = items.filter(|own| own["made"] == false).count();
    reply.data["skipped"] = skipped.into();
    if skipped > 0 {
        let message = format!(
            "もう入っている写し {skipped} 件は、飛ばした。--ai は、それらには効かせていない（厳しくするのは visibility）"
        );
        reply
            .warnings
            .push(json!({"code": "archive_held", "message": message}));
    }
    Ok(reply)
}

/// 訳は、`missing` に1件ずつ並べる。名前と行のほかは、ファイルの中身を出さない
fn refused(all: &[Fault]) -> Refusal {
    let secret = all.iter().all(|own| own.sort == Sort::Secret);
    let conflict = all.iter().all(|own| own.sort == Sort::Conflict);
    let mut own = if secret {
        let mut own = Refusal::from(Reject::from(Reason::SecretFound));
        own.message += "（--secret-checked）。何も入れていない";
        own
    } else {
        let mut own = Refusal::from(Reject::from(Reason::CopiesRefused));
        if conflict {
            own.code = "conflict";
        }
        own
    };
    own.missing = all
        .iter()
        .map(|own| {
            let file = own.file.as_ref().map(|own| format!("{own} の "));
            let line = own.line.map(|own| format!("{own}行目"));
            let at = [file.unwrap_or_default(), line.unwrap_or_default()].concat();
            let at = at.trim_end_matches(" の ");
            let colon = if at.is_empty() { "" } else { ": " };
            ("place", format!("{at}{colon}{}", own.why).into())
        })
        .collect();
    own
}

pub fn verify(call: &Call) -> Result<Reply, Refusal> {
    let (store, _, reader) = call.opened()?;
    let found = store.verify_copies(&reader)?;
    let person = reader == Reader::Human;
    let names: Vec<String> = found.differ.iter().map(|own| own.obj.to_string()).collect();
    let shown = names.iter().zip(&found.differ);
    let shown = shown.map(|(name, own)| (&**name, &own.value.ai));
    let mut warnings = Vec::new();
    // 名前を返す前に、参照と値を知らせる。書き足せなければ、制限のあるものは返さない
    let told = ValueFile::read(&reader).tell(shown, &mut warnings);
    let items = found
        .differ
        .iter()
        .filter(|own| told || !limited(&own.value.ai));
    // 読める写しに違いのある置き場所は、そこから入れ直せない
    let dirty: BTreeSet<&str> = found.differ.iter().map(|own| own.place).collect();
    let items: Vec<Value> = items
        .map(|own| valued(differ(own, &dirty), &reader, &own.value))
        .collect();
    let mut data = json!({"checked": found.checked, "items": items});
    if person {
        let unlisted = found.unlisted.iter();
        let unlisted = unlisted.map(|(place, file)| json!({"place": place, "file": file}));
        data["unlisted"] = unlisted.collect::<Vec<_>>().into();
    }
    Ok(Reply {
        warnings,
        // 送れないものがあるかは、件数でも示さない
        uncounted: !person,
        ..Reply::new(data)
    })
}

/// 合わないファイルと、直し方。このPCのフォルダは出さない
fn differ(own: &Differ, dirty: &BTreeSet<&str>) -> Value {
    let other = if own.place == ORIGINAL {
        SECOND
    } else {
        ORIGINAL
    };
    let from = match own.intact && !dirty.contains(other) {
        true => format!("<データの根元>/{SPACE}/{other} のフォルダ"),
        false => "元の写しのフォルダ".into(),
    };
    let mut item = json!({
        "ref": own.obj.to_string(), "file": own.file, "place": own.place,
        "problem": if own.changed { "changed" } else { "missing" },
        "ai": ai_json(&own.value.ai),
        "next": [format!("archive add --place <{from}> --ai <値>")],
    });
    if own.changed {
        item["note"] = "違うファイルは、書き換えない。先によけてから、入れ直す".into();
    }
    item
}
