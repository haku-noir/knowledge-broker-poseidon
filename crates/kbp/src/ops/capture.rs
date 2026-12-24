//! 投入。

use kbp_rules::entry::{self, Capture};
use kbp_rules::refs::Ref;
use kbp_rules::visibility::{Ai, External, Permit, Provider, Scope};
use serde_json::Value;

use crate::call::Call;
use crate::input::{self, Fields};
use crate::ops::written::written;
use crate::refusal::Refusal;
use crate::reply::Reply;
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
        entry::capture(&mut next, &request, &own, file.conversation, |own| {
            now.known(own).map_err(kbp_store::ChangeError::from)
        })
    })?;
    let before = |_: &Ai, _: &Ai, name: &Provider| own.own.ai.of(name) == Permit::Deny;
    Ok(written(done, before))
}

fn refs(fields: &mut Fields, name: &'static str) -> Result<Vec<Ref>, Refusal> {
    let texts = |own: &Value| {
        let all = own.as_array()?.iter();
        all.map(|own| own.as_str().map(String::from)).collect()
    };
    let all: Vec<String> = fields.read(name, texts)?.unwrap_or_default();
    input::refs(name, &all)
}
