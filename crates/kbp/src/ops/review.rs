//! 代理の記録を、本人が確かめる。

use kbp_rules::ids::Ulid;
use kbp_rules::reason::Reason;
use kbp_rules::review::{self, Act, Asked};
use kbp_store::{ChangeError, StoreError};

use crate::call::Call;
use crate::ops::proposal::parts;
use crate::ops::read::MOST;
use crate::ops::written::written;
use crate::proposal_file::tidy;
use crate::refusal::Refusal;
use crate::reply::Reply;
use crate::stamp::NewIds;
use crate::value_file::ValueFile;

pub fn review(call: &Call) -> Result<Reply, Refusal> {
    let mut fields = call.fields()?;
    fields.alone(Reason::ReviewNeedsPerson)?;
    let input = fields.value();
    let all = fields.read("items", |own| {
        let one = |own| {
            let own = parts(own, &["record", "action", "reason"])?;
            let reason = own.get("reason").map_or(Some(""), |own| own.as_str())?;
            Some(Asked {
                record: Ulid::parse(own["record"].as_str()?)?,
                act: Act::from_name(own["action"].as_str()?)?,
                reason: tidy(reason),
            })
        };
        own.as_array()?.iter().map(one).collect::<Option<Vec<_>>>()
    })?;
    fields.finish()?;
    let all = all.filter(|own| !own.is_empty());
    let all = all.ok_or_else(|| Refusal::lacking("items", "確かめる記録がない"))?;
    if all.len() > MOST {
        return Err(Refusal::invalid("一度に確かめられるのは、50件まで"));
    }
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    let mut ids = NewIds::new(request.at)?;
    let done = store.change(&request, &input, |now| -> Result<_, ChangeError> {
        let talk = ValueFile::read(&now.caller.named.reader).conversation;
        let all = all
            .iter()
            .map(|own| Ok((own.clone(), now.recorded(own.record)?)));
        let all = all.collect::<Result<Vec<_>, StoreError>>()?;
        let (ids, edges) = (&mut || ids.next(), now.edges()?);
        let (actors, caller) = (&now.actors, &now.caller);
        let done = review::review(ids, &request, actors, caller, &all, &edges, talk);
        Ok(done?)
    })?;
    Ok(written(done, |_, _, _| false))
}
