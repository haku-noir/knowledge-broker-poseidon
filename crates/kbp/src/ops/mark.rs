//! 見直しの印を付ける、消す。

use kbp_rules::ids::Ulid;
use kbp_rules::mark::{Act, Mark, mark};
use kbp_rules::refs::{Ref, Target};
use kbp_store::ChangeError;
use serde_json::json;

use crate::call::Call;
use crate::input;
use crate::ops::written::written;
use crate::proposal_file::tidy;
use crate::refusal::Refusal;
use crate::reply::Reply;
use crate::stamp::NewIds;
use crate::value_file::ValueFile;

/// 印を付けるか消す知識の、引数の呼び名
pub const MARKED: &str = "marked";

pub fn add(call: &Call) -> Result<Reply, Refusal> {
    run(call, false)
}

pub fn clear(call: &Call) -> Result<Reply, Refusal> {
    run(call, true)
}

/// 引数の、参照と、その知識と、書かれていれば、見ていた版
fn target(call: &Call) -> Result<(Ref, Ulid, Option<u64>), Refusal> {
    let given = call.args.value(MARKED).unwrap_or_default();
    match input::refs("引数", &[given.into()])?.pop() {
        Some(
            own @ Ref::Object {
                kind: Target::KbpKnowledge,
                id,
                version,
                spot: None,
            },
        ) => Ok((own, id, version)),
        _ => Err(Refusal::invalid(
            "知識は、kbp:knowledge/<ID> か kbp:knowledge/<ID>@<今の版> で指す",
        )),
    }
}

fn run(call: &Call, clears: bool) -> Result<Reply, Refusal> {
    let (given, id, seen) = target(call)?;
    let mut fields = call.fields()?;
    let input = json!({"marked": given.to_string(), "to": fields.value()});
    let act = match clears {
        true => Act::Clear(fields.read("kind", |own| Mark::from_name(own.as_str()?))?),
        false => Act::Add,
    };
    let reason = tidy(&fields.text("reason")?.unwrap_or_default());
    fields.finish()?;
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    let mut ids = NewIds::new(request.at)?;
    let done = store.change(&request, &input, |now| -> Result<_, ChangeError> {
        let talk = now.talk(ValueFile::read(&now.caller.named.reader).conversation)?;
        let (now, ids) = (now.marked(id)?, &mut || ids.next());
        Ok(mark(ids, &request, now.as_ref(), seen, act, &reason, talk)?)
    })?;
    Ok(written(done, |_, _, _| false))
}
