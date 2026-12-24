//! 変更案を検査する、書く、直す、取り下げる。

use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::{
    Depth, Draft, Excerpt, Impact, NewEvidence, Proof, Relation, Sort, Support, Work,
};
use kbp_rules::material::is_under;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::{self, Action, Check, Proposal, Revised};
use kbp_rules::reason::Reason;
use kbp_rules::refs::{Ref, Target};
use kbp_store::{ChangeError, Now};
use serde_json::{Map, Value, json};

use crate::call::{Call, read_input};
use crate::input::{self, Fields};
use crate::ops::source::homes;
use crate::ops::written::written;
use crate::proposal_file::{self, symbol, tidy};
use crate::refusal::Refusal;
use crate::reply::Reply;
use crate::stamp::NewIds;
use crate::value_file::ValueFile;

/// 直すか取り下げる変更案の、引数の呼び名
pub const REVISED: &str = "revised";

/// その種類で使える項目か。知らない項目は、ここでは断らない
fn usable(action: Action, name: &str) -> bool {
    use Action::{Link, New, Retire, Revise};
    match name {
        "target" => action != New,
        "replaces" | "show" | "hide" => action == New,
        "replaced_by" => action == Retire,
        "evidence" | "relations" => action != Retire,
        "cancel_evidence" | "remove_relations" => matches!(action, Revise | Link),
        "action" | "about" | "reason" => true,
        _ => matches!(action, New | Revise),
    }
}

/// 渡された項目の全体と、読んだ変更案
fn given(call: &Call) -> Result<(Value, Proposal), Refusal> {
    let mut fields = match (call.args.value("file"), call.args.value("input")) {
        (Some(from), None) => Fields::new(proposal_file::read(&read_input(from)?)?),
        (None, Some(from)) => Fields::parse(&read_input(from)?)?,
        _ => return Err(Refusal::invalid("--file か --input の、どちらか一つで渡す")),
    };
    let input = fields.value();
    let own = &mut fields;
    let action = match &*text(own, "action")? {
        "" => return Err(Refusal::lacking("action", "変更案の種類がない")),
        "scope" | "words" => {
            let message = "公開範囲と語の変更案は、この版では扱えない";
            return Err(Refusal::new("unsupported", message));
        }
        name => Action::from_name(name).ok_or_else(|| Refusal::invalid("知らない種類"))?,
    };
    let empty = |own: &Value| own == "" || own.as_array().is_some_and(Vec::is_empty);
    for (name, own) in input.as_object().into_iter().flatten() {
        if !usable(action, name) && !empty(own) {
            let message = format!("{} では使えない項目がある", action.name());
            return Err(Refusal::invalid(message));
        }
    }
    let word = |own: &Value| Some(tidy(own.as_str()?));
    let proposal = Proposal {
        action,
        draft: Draft {
            sort: named(own, "kind", Sort::from_name)?,
            title: text(own, "title")?,
            summary: text(own, "summary")?,
            applies_when: text(own, "applies_when")?,
            not_when: text(own, "not_when")?,
            env_note: text(own, "env_note")?,
            exceptions: list(own, "exceptions", word)?,
            checked_scope: text(own, "checked_scope")?,
            body: text(own, "body")?,
            works: list(own, "works", |own| label("works", own, Work::from_name))?,
            topics: list(own, "topics", word)?,
            cues: list(own, "cues", word)?,
            support: named(own, "support", Support::from_name)?,
            impact: named(own, "impact", Impact::from_name)?,
        },
        about: text(own, "about")?,
        reason: text(own, "reason")?,
        target: named(own, "target", known)?,
        replaces: list(own, "replaces", |own| known(own.as_str()?))?,
        replaced_by: named(own, "replaced_by", known)?,
        basis: input::refs(
            "basis",
            &list(own, "basis", |own| own.as_str().map(Into::into))?,
        )?,
        evidence: list(own, "evidence", evidence)?,
        cancel: list(own, "cancel_evidence", |own| {
            let own = parts(own, &["id", "reason"])?;
            Some((Ulid::parse(own["id"].as_str()?)?, word(&own["reason"])?))
        })?,
        relations: list(own, "relations", |own| {
            let own = parts(own, &["kind", "ref"])?;
            let kind = label("relation", &own["kind"], Relation::from_name)?;
            Some((kind, known(own["ref"].as_str()?)?))
        })?,
        remove: list(own, "remove_relations", |own| Ulid::parse(own.as_str()?))?,
        show: list(own, "show", word)?,
        hide: list(own, "hide", word)?,
    };
    fields.finish()?;
    Ok((input, proposal))
}

fn text(own: &mut Fields, name: &'static str) -> Result<String, Refusal> {
    Ok(tidy(&own.text(name)?.unwrap_or_default()))
}

fn list<T>(
    own: &mut Fields,
    name: &'static str,
    read: impl Fn(&Value) -> Option<T>,
) -> Result<Vec<T>, Refusal> {
    let all = own.read(name, |own| own.as_array()?.iter().map(read).collect())?;
    Ok(all.unwrap_or_default())
}

/// 日本語の名前か記号
fn label<T>(field: &str, own: &Value, read: impl Fn(&str) -> Option<T>) -> Option<T> {
    read(symbol(field, own.as_str()?))
}

/// 空の文字は、渡さなかったのと同じ
fn named<T>(
    own: &mut Fields,
    name: &'static str,
    read: impl Fn(&str) -> Option<T>,
) -> Result<Option<T>, Refusal> {
    let read = |own: &Value| match own.as_str()? {
        "" => Some(None),
        _ => label(name, own, &read).map(Some),
    };
    Ok(own.read(name, read)?.flatten())
}

/// 版まで書いた知識
fn known(own: &str) -> Option<Obj> {
    let own = Obj::parse(own)?;
    (own.kind() == Kind::Knowledge).then_some(own)
}

/// 決まった項目だけのオブジェクト
fn parts<'a>(own: &'a Value, names: &[&str]) -> Option<&'a Map<String, Value>> {
    let own = own.as_object()?;
    let full = names[..2].iter().all(|name| own.contains_key(*name));
    (full && own.keys().all(|own| names.contains(&&**own))).then_some(own)
}

fn evidence(own: &Value) -> Option<NewEvidence> {
    let own = parts(own, &["ref", "role", "depth", "excerpt", "note"])?;
    let text = |name: &str| match own.get(name) {
        None | Some(Value::Null) => Some(None),
        Some(own) => Some(Some(tidy(own.as_str()?)).filter(|own| !own.is_empty())),
    };
    Some(NewEvidence {
        to: Ref::parse(own["ref"].as_str()?)?,
        role: label("role", &own["role"], Proof::from_name)?,
        depth: label("depth", own.get("depth")?, Depth::from_name)?,
        excerpt: text("excerpt")?.map(|body| Excerpt {
            body,
            copied: false,
        }),
        note: text("note")?,
    })
}

/// 文章か、参照の見出しとパスに、利用者のフォルダの絶対パスがあれば、場所を知らせる
fn home_path(own: &Proposal) -> Option<Value> {
    let homes = homes();
    let texts = own.all_texts().into_iter();
    let texts = texts.map(|(place, own)| (place, own.to_owned()));
    let all = texts.chain(own.cited().map(|(place, own)| (place, own.to_string())));
    let all = all.filter(|(_, own)| homes.iter().any(|home| is_under(own, home)));
    let places: Vec<String> = all.map(|own| own.0.to_string()).collect();
    let message = format!(
        "このPCの利用者のフォルダの絶対パスがある。<home> に置き換えて書く（{}）",
        places.join("、")
    );
    (!places.is_empty()).then(|| json!({"code": "home_path", "message": message}))
}

pub fn check(call: &Call) -> Result<Reply, Refusal> {
    let (_, own) = given(call)?;
    let (store, _, reader) = call.opened()?;
    let seen = store.view(&reader, |view| view.seen(&own))?;
    let failed = own.examine(call.args.has("secret_checked"), &seen);
    // 対象と比べられなければ、外れたとも、通ったとも言えない
    let lacking = own.target.is_none() && own.action != Action::New;
    let unread = lacking || !seen.closed.is_empty();
    let (mut checks, mut not_checked) = (Vec::new(), vec!["quote", "examples"]);
    let mut order = Check::ALL;
    // 送れない参照は、初めに示す
    if failed
        .first()
        .is_some_and(|own| own.1.reason == Reason::RefWithheld)
    {
        order.sort_by_key(|own| *own != Check::Refs);
    }
    for check in order {
        let code = check.name();
        let bad = failed.iter().filter(|own| own.0 == check);
        let bad: Vec<_> = bad.map(|own| Refusal::from(own.1.clone())).collect();
        if !bad.is_empty() {
            checks.extend(bad.iter().map(|own| {
                json!({"code": code, "ok": false, "message": own.message,
                       "missing": own.missing_json()})
            }));
        } else if unread && matches!(check, Check::Base | Check::Cycle) {
            not_checked.push(code);
        } else {
            checks.push(json!({"code": code, "ok": true, "message": "通った"}));
        }
    }
    Ok(Reply {
        warnings: home_path(&own).into_iter().collect(),
        ..Reply::new(json!({"checks": checks, "not_checked": not_checked}))
    })
}

pub fn add(call: &Call) -> Result<Reply, Refusal> {
    save(call, None)
}

pub fn revise(call: &Call) -> Result<Reply, Refusal> {
    save(call, Some(revised(call)?))
}

/// 引数の、変更案と、見ていた版
fn revised(call: &Call) -> Result<(Ulid, u32), Refusal> {
    let given = call.args.value(REVISED).unwrap_or_default();
    match input::refs("引数", &[given.into()])?.pop() {
        Some(Ref::Object {
            kind: Target::KbpProposal,
            id,
            version: Some(version),
            spot: None,
        }) => Ok((id, version)),
        _ => Err(Refusal::invalid(
            "変更案は、kbp:proposal/<ID>@<今の版> で指す",
        )),
    }
}

/// 直すか取り下げる変更案の、今の状態
fn looked(now: &Now, (id, seen): (Ulid, u32)) -> Result<Revised, ChangeError> {
    let now = now.proposal(id)?;
    Ok(Revised { id, seen, now })
}

fn save(call: &Call, revised: Option<(Ulid, u32)>) -> Result<Reply, Refusal> {
    let (mut input, own) = given(call)?;
    if let Some((id, seen)) = revised {
        input = json!({"revised": format!("{id}@{seen}"), "to": input});
    }
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    let mut ids = NewIds::new(request.at)?;
    let done = store.change(&request, &input, |now: &Now| {
        // 鍵を取ってから読む。待っている間に、会話が読んだものも合わせるため
        let talk = ValueFile::read(&now.caller.named.reader).conversation;
        let last = revised.map(|own| looked(now, own)).transpose()?;
        let next = last.as_ref().map(|own| now.next_proposal(own.id));
        let last = last.as_ref().zip(next.transpose()?);
        let seen = now.view().seen(&own)?;
        let (by, ids) = (now.caller.by, &mut || ids.next());
        proposal::write(ids, &request, by, &own, last, &seen, talk, |obj| {
            now.value(obj).map_err(ChangeError::from)
        })
    })?;
    let mut reply = written(done, |_, _, _| false);
    reply.warnings.extend(home_path(&own));
    Ok(reply)
}

pub fn withdraw(call: &Call) -> Result<Reply, Refusal> {
    let own = revised(call)?;
    let mut fields = call.fields()?;
    let input = json!({"revised": format!("{}@{}", own.0, own.1), "to": fields.value()});
    let reason = tidy(&fields.text("reason")?.unwrap_or_default());
    fields.finish()?;
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    let mut ids = NewIds::new(request.at)?;
    let done = store.change(&request, &input, |now: &Now| {
        let talk = ValueFile::read(&now.caller.named.reader).conversation;
        let (last, ids) = (looked(now, own)?, &mut || ids.next());
        let (actors, caller) = (&now.actors, &now.caller);
        proposal::withdraw(ids, &request, actors, caller, &last, &reason, talk)
            .map_err(ChangeError::from)
    })?;
    Ok(written(done, |_, _, _| false))
}
