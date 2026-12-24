//! 公開範囲を変える。

use kbp_rules::objects::Kind;
use kbp_rules::reason::Reason;
use kbp_rules::refs::{Ref, Target};
use kbp_rules::scope::{self, Wanted};
use kbp_rules::visibility::External;
use kbp_store::{ChangeError, StoreError};
use serde_json::{Value, json};

use crate::call::Call;
use crate::input;
use crate::ops::read::MOST;
use crate::ops::written::written;
use crate::proposal_file::tidy;
use crate::refusal::Refusal;
use crate::reply::Reply;
use crate::stamp::NewIds;
use crate::value_file::ValueFile;

/// 値を変える対象の、引数の呼び名
pub const CHANGED: &str = "changed";

pub fn visibility(call: &Call) -> Result<Reply, Refusal> {
    let refs = input::refs("引数", &call.args.values(CHANGED))?;
    if refs.len() > MOST {
        return Err(Refusal::invalid("公開範囲は、一度に50件まで変えられる"));
    }
    let known = |own: &Ref| match own {
        Ref::Object {
            kind:
                kind @ (Target::KbpEntry
                | Target::KbpSource
                | Target::KbpKnowledge
                | Target::KbpProposal),
            id,
            version,
            spot: None,
        } => Some((Kind::from_name(kind.name())?, *id, *version)),
        _ => None,
    };
    let bad = "公開範囲を変えられるのは、KBPの投入、資料、知識、変更案だけ。箇所は付けずに指す";
    let all: Option<Vec<_>> = refs.iter().map(known).collect();
    let all = all.ok_or_else(|| Refusal::invalid(bad))?;
    let mut fields = call.fields()?;
    let names: Vec<String> = refs.iter().map(Ref::to_string).collect();
    let input = json!({"refs": names, "to": fields.value()});
    let external = |own: &Value| External::from_name(own.as_str()?);
    let wanted = Wanted {
        ai: fields.read("ai", input::ai)?,
        external: fields.read("external", external)?,
    };
    let proxy = fields.decided();
    let why = tidy(&fields.text("reason")?.unwrap_or_default());
    fields.finish()?;
    if wanted == Wanted::default() {
        return Err(Refusal::lacking("ai", "変える値がない"));
    }
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    let mut ids = NewIds::new(request.at)?;
    let done = store.change(&request, &input, |now| -> Result<_, ChangeError> {
        let talk = ValueFile::read(&now.caller.named.reader).conversation;
        let all = all.iter().map(|own| now.pointed(own.0, own.1, own.2));
        let all = all.collect::<Result<Vec<_>, StoreError>>()?;
        let (ids, caller) = (&mut || ids.next(), &now.caller);
        let done = scope::set(ids, &request, caller, &all, &wanted, &why, talk);
        if proxy {
            return Err(scope::for_someone(done).into());
        }
        Ok(now.with_hidden(ids, done?, &why)?)
    });
    let done = done.map_err(|own| {
        let mut own = Refusal::from(own);
        if own.reason == Some(Reason::ConversationUnreadable) {
            own.message += "ので、理由を残せない。理由を省けば、厳しくできる";
        }
        match proxy {
            true => own.for_someone(),
            false => own,
        }
    })?;
    Ok(written(done, |_, _, _| false))
}
