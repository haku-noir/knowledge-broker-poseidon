//! 投入。

use kbp_rules::entry::{self, Capture};
use kbp_rules::refs::Ref;
use kbp_rules::visibility::{Ai, External, Permit, Scope};
use kbp_store::Done;
use serde_json::{Value, json};

use crate::call::Call;
use crate::input::{self, Fields};
use crate::refusal::Refusal;
use crate::reply::{Reply, ai_json, cannot, warnings};
use crate::stamp::NewIds;
use crate::value_file::ValueFile;

pub fn capture(call: &Call) -> Result<Reply, Refusal> {
    let mut fields = call.fields()?;
    let input = fields.value();
    let external = |own: &Value| External::from_name(own.as_str()?);
    let own = Capture {
        body: fields.text("body")?.unwrap_or_default(),
        refs: refs(&mut fields, "refs")?,
        basis: refs(&mut fields, "basis")?,
        own: Scope {
            ai: fields
                .read("ai", input::ai)?
                .unwrap_or(Ai::new(Permit::Allow, [])),
            external: fields.read("external", external)?.unwrap_or(External::None),
        },
    };
    fields.finish()?;
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    let mut ids = NewIds::new(request.at)?;
    let done = store.change(&request, &input, |now| {
        // 鍵を取ってから読む。待っている間に、会話が読んだものも合わせるため
        let file = ValueFile::read(&now.caller.named.reader);
        let mut next = || ids.next();
        entry::capture(&mut next, &request, &own, file.conversation, |obj| {
            now.value(obj).map_err(kbp_store::ChangeError::from)
        })
    })?;
    let (Done::Applied(done) | Done::Replayed(done)) = done;
    let mut told = warnings(&done.warnings);
    for stricter in &done.stricter {
        let what = match stricter.denied.ai == Scope::OPEN.ai {
            true => "外部へ公開できる範囲を狭めた".into(),
            false => format!("{}値にした", cannot(&stricter.denied.ai)),
        };
        let (from, basis) = match stricter.basis {
            Some(at) => ("元にした資料", own.basis.get(at)),
            None => ("会話で読んだもの", None),
        };
        let mut warning =
            json!({"code": "stricter_applied", "message": format!("{from}に合わせ、{what}")});
        if let Some(basis) = basis {
            warning["ref"] = basis.to_string().into();
        }
        told.push(warning);
    }
    let items = done.items.iter().map(|own| {
        json!({"ref": own.obj.to_string(), "state": own.state.map(|own| own.name()), "version": null,
               "rev": own.rev, "made": own.made, "ai": own.ai.as_ref().map(ai_json)})
    });
    Ok(Reply {
        warnings: told,
        ..Reply::new(json!({"items": items.collect::<Vec<_>>()}))
    })
}

fn refs(fields: &mut Fields, name: &'static str) -> Result<Vec<Ref>, Refusal> {
    let texts = |own: &Value| {
        let all = own.as_array()?.iter();
        all.map(|own| own.as_str().map(String::from)).collect()
    };
    let all: Vec<String> = fields.read(name, texts)?.unwrap_or_default();
    input::refs(name, &all)
}
