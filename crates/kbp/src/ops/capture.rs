//! 投入と、その片付け。

use std::collections::BTreeSet;

use kbp_rules::change::State;
use kbp_rules::entry::{self, Capture};
use kbp_rules::objects::Obj;
use kbp_rules::refs::{Ref, Target};
use kbp_rules::visibility::{Ai, External, Permit, Provider, Scope};
use kbp_store::{ChangeError, Looked, StoreError};
use serde_json::{Value, json};

use crate::call::Call;
use crate::documents::{self, look};
use crate::input::{self, Fields};
use crate::old;
use crate::ops::page;
use crate::ops::read::MOST;
use crate::ops::written::written;
use crate::proposal_file::tidy;
use crate::refusal::Refusal;
use crate::reply::{Reply, ai_json};
use crate::stamp::{NewIds, rfc3339};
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
    old::refuse(&store, &request.given.named()?.reader, own.basis.iter())?;
    let git = look(
        call,
        &store,
        &request.given.named()?.reader,
        &own.basis,
        false,
    )?;
    let basis = own.basis.iter().map(|own| git.full(own)).collect();
    let refs = own.refs.into_iter().map(|own| call.kept(own)).collect();
    let own = Capture { basis, refs, ..own };
    let records: Vec<_> = own.basis.iter().map(|own| (own.clone(), false)).collect();
    let mut looked = Looked {
        git,
        ..Looked::default()
    };
    let (mut ids, mut unread) = (NewIds::new(request.at)?, Vec::new());
    let done = call.asking(&store, &records, |answers| {
        looked.records = answers;
        store.change(&request, &input, |now| {
            // 鍵を取ってから読む。待っている間に、会話が読んだものも合わせるため
            let talk = now.talk(ValueFile::read(&now.caller.named.reader).conversation)?;
            unread = now.view().with(&looked).unread_basis(&own.basis)??;
            now.check_sources(&own.basis)?;
            now.use_documents(&own.basis, &looked.git)?;
            now.use_records(&own.basis, &looked.records)?;
            let mut next = || ids.next();
            entry::capture(&mut next, &request, &own, talk, |own| {
                now.known(own).map_err(ChangeError::from)
            })
        })
    })??;
    let before = |_: &Ai, _: &Ai, name: &Provider| own.own.ai.of(name) == Permit::Deny;
    let mut reply = written(done, before);
    let told = documents::unread(&looked.git, &own.basis, &unread);
    reply.warnings.extend(told);
    Ok(reply)
}

fn refs(fields: &mut Fields, name: &'static str) -> Result<Vec<Ref>, Refusal> {
    let texts = |own: &Value| {
        let all = own.as_array()?.iter();
        all.map(|own| own.as_str().map(String::from)).collect()
    };
    let all: Vec<String> = fields.read(name, texts)?.unwrap_or_default();
    input::refs(name, &all)
}

/// 片付ける投入の、引数の呼び名
pub const ENTRIES: &str = "entries";

/// 使わないことにした投入を、不要にする
pub fn drop(call: &Call) -> Result<Reply, Refusal> {
    let mut all = BTreeSet::new();
    for own in input::refs("引数", &call.args.values(ENTRIES))? {
        match own {
            Ref::Object {
                kind: Target::KbpEntry,
                id,
                version: None,
                spot: None,
            } => all.insert(id),
            _ => return Err(Refusal::invalid("投入は、kbp:entry/<ID> で指す")),
        };
    }
    if all.len() > MOST {
        return Err(Refusal::invalid("投入は、一度に50件まで"));
    }
    let mut fields = call.fields()?;
    let names: Vec<String> = all.iter().map(|own| Obj::entry(*own).to_string()).collect();
    let input = json!({"entries": names, "to": fields.value()});
    let reason = tidy(&fields.text("reason")?.unwrap_or_default());
    fields.finish()?;
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    let mut ids = NewIds::new(request.at)?;
    let done = store.change(&request, &input, |now| -> Result<_, ChangeError> {
        let talk = now.talk(ValueFile::read(&now.caller.named.reader).conversation)?;
        let all = all.iter().map(|id| Ok((*id, now.entry(*id)?)));
        let all = all.collect::<Result<Vec<_>, StoreError>>()?;
        Ok(entry::drop(
            &mut || ids.next(),
            &request,
            &all,
            &reason,
            talk,
        )?)
    })?;
    Ok(written(done, |_, _, _| false))
}

/// 投入の一覧。省けば、未処理のもの
pub fn list(call: &Call) -> Result<Reply, Refusal> {
    let of = |own: &str| {
        let all = [State::Unhandled, State::Used, State::Dropped];
        all.into_iter().find(|state| state.name() == own)
    };
    let state = call.args.read("state", of)?.unwrap_or(State::Unhandled);
    page::list(
        call,
        |view, after, limit| view.entries(state, after, limit),
        |(obj, own)| {
            let item = json!({
                "ref": obj.to_string(), "title": entry::title(&own.body), "state": own.state.name(),
                "rev": own.rev, "created_at": rfc3339(own.at), "ai": ai_json(&own.value.ai),
            });
            (*obj, &own.value, item)
        },
    )
}
