//! 変更案のひな形を出す、検査する、書く、直す、取り下げる、並べる、採否を決める。

use kbp_rules::change::State;
use kbp_rules::decision;
use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::{
    Depth, Draft, Excerpt, Impact, Knowledge, NewEvidence, Proof, Relation, Sort, Support, Work,
};
use kbp_rules::material::is_under;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::{self, Action, Check, Proposal, Revised};
use kbp_rules::reason::{Reason, Reject};
use kbp_rules::refs::{Ref, Target};
use kbp_rules::visibility::Reader;
use kbp_store::{ChangeError, Found, Now, Shown, Similar, StoreError, View};
use serde_json::{Map, Value, json};

use crate::call::{Call, read_input};
use crate::input::{self, Fields};
use crate::ops::page;
use crate::ops::source::homes;
use crate::ops::written::written;
use crate::proposal_file::{self, symbol, tidy};
use crate::refusal::Refusal;
use crate::reply::{Reply, ai_json};
use crate::stamp::{NewIds, rfc3339};
use crate::value_file::{ValueFile, limited};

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
            exceptions: many(own, "exceptions", word)?,
            checked_scope: text(own, "checked_scope")?,
            body: text(own, "body")?,
            works: many(own, "works", |own| label("works", own, Work::from_name))?,
            topics: many(own, "topics", word)?,
            cues: many(own, "cues", word)?,
            support: named(own, "support", Support::from_name)?,
            impact: named(own, "impact", Impact::from_name)?,
        },
        about: text(own, "about")?,
        reason: text(own, "reason")?,
        target: named(own, "target", known)?,
        replaces: many(own, "replaces", |own| known(own.as_str()?))?,
        replaced_by: named(own, "replaced_by", known)?,
        basis: input::refs(
            "basis",
            &many(own, "basis", |own| own.as_str().map(Into::into))?,
        )?,
        evidence: many(own, "evidence", evidence)?,
        cancel: many(own, "cancel_evidence", |own| {
            let own = parts(own, &["id", "reason"])?;
            Some((Ulid::parse(own["id"].as_str()?)?, word(&own["reason"])?))
        })?,
        relations: many(own, "relations", |own| {
            let own = parts(own, &["kind", "ref"])?;
            let kind = label("relation", &own["kind"], Relation::from_name)?;
            Some((kind, known(own["ref"].as_str()?)?))
        })?,
        remove: many(own, "remove_relations", |own| Ulid::parse(own.as_str()?))?,
        show: many(own, "show", word)?,
        hide: many(own, "hide", word)?,
    };
    fields.finish()?;
    Ok((input, proposal))
}

fn text(own: &mut Fields, name: &'static str) -> Result<String, Refusal> {
    Ok(tidy(&own.text(name)?.unwrap_or_default()))
}

fn many<T>(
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
    let (checks, not_checked) = checks(Some(&(failed, unread)));
    let mut reply = Reply {
        warnings: home_path(&own).into_iter().collect(),
        ..Reply::new(json!({"checks": checks, "not_checked": not_checked}))
    };
    let near = store.view(&reader, |view| similar(view, &own))?;
    with_similar(call, &mut reply, &reader, near);
    Ok(reply)
}

/// 検査ごとの結果と、見ていない検査。`failed` は、外れたものと、参照が使えずに見られない検査があるか。検査して
/// いなければ `None`
pub fn checks(failed: Option<&(Vec<(Check, Reject)>, bool)>) -> (Vec<Value>, Vec<&'static str>) {
    let mut not_checked = vec!["quote", "examples"];
    let Some((failed, unread)) = failed else {
        not_checked.extend(Check::ALL.map(Check::name));
        return (Vec::new(), not_checked);
    };
    let mut checks = Vec::new();
    let told = |own: &(Check, Reject)| {
        let (code, own) = (own.0.name(), Refusal::from(own.1.clone()));
        json!({"code": code, "ok": false, "message": own.message, "missing": own.missing_json()})
    };
    // 送れない参照だけを先に示し、残りは検査の順に並べる
    let first = |own: &&(Check, Reject)| own.1.reason == Reason::RefWithheld;
    checks.extend(failed.iter().filter(first).map(told));
    for check in Check::ALL {
        let code = check.name();
        let bad: Vec<_> = failed.iter().filter(|own| own.0 == check).collect();
        checks.extend(bad.iter().filter(|own| !first(own)).map(|own| told(own)));
        if !bad.is_empty() {
            continue;
        }
        match *unread && matches!(check, Check::Base | Check::Cycle) {
            true => not_checked.push(code),
            false => checks.push(json!({"code": code, "ok": true, "message": "通った"})),
        }
    }
    (checks, not_checked)
}

/// 似た知識。知識の中身を書かない種類では `None`
pub fn similar(view: &View, own: &Proposal) -> Result<Option<Vec<Similar>>, StoreError> {
    if !matches!(own.action, Action::New | Action::Revise) {
        return Ok(None);
    }
    let text = format!("{}\n{}", own.draft.title, own.draft.summary);
    let but = own.target.map(|own| own.id());
    view.similar(&own.draft.topics, &text, but).map(Some)
}

/// 返事に、似た知識を添える。会話の今の値を厳しくするものは、題を出さずに分ける
pub fn with_similar(call: &Call, reply: &mut Reply, reader: &Reader, all: Option<Vec<Similar>>) {
    let Some(all) = all else {
        return;
    };
    let items = all.iter().map(|own| {
        let item = json!({"ref": own.obj.to_string(), "title": own.title,
                          "ai": ai_json(&own.value.ai)});
        (own.obj, &own.value.ai, item)
    });
    let whole = call.args.has("show_restricted");
    let own = page::split(&ValueFile::read(reader), items.collect(), whole);
    reply.data["similar"] = own.items.into();
    reply.data["restricted"] = own.restricted.into();
    for own in own.warnings {
        // 書き足せないことは、一度だけ知らせる
        if !reply.warnings.contains(&own) {
            reply.warnings.push(own);
        }
    }
}

/// 書き方のひな形。`--target` があれば、その版を指し、改訂なら、その中身も入れる
pub fn template(call: &Call) -> Result<Reply, Refusal> {
    let target = call.args.read("target", known)?;
    let action = call.args.read("action", Action::from_name)?;
    let action = action.unwrap_or(target.map_or(Action::New, |_| Action::Revise));
    if target.is_some() && !usable(action, "target") {
        return Err(Refusal::invalid("新規の変更案には、対象の知識がない"));
    }
    let names = proposal_file::names().filter(|own| usable(action, own.0));
    let mut own: Map<String, Value> = names
        .map(|(name, list)| (name.into(), if list { json!([]) } else { json!("") }))
        .collect();
    own.insert("action".into(), action.name().into());
    let mut warnings = Vec::new();
    if let Some(target) = target {
        let (store, _, reader) = call.opened()?;
        let read = |view: &View| {
            let basis = view.basis(target)?;
            Ok((view.knowledge(target.id(), target.part())?, basis))
        };
        let (found, basis) = store.view(&reader, read)?;
        let found = match found {
            Found::Shown(own) => own,
            Found::Withheld => return Err(Reason::RefWithheld.into()),
            Found::Missing | Found::Lost(_) => return Err(Reason::RefMissing.into()),
        };
        let (name, ai) = (target.to_string(), &found.value.ai);
        let told = [(&*name, ai)].into_iter();
        if !ValueFile::read(&reader).tell(told, &mut warnings) && limited(ai) {
            let message = "会話の値のファイルに書き足せないので、制限のある知識は返さない";
            return Err(Refusal::new("unavailable", message));
        }
        own.insert("target".into(), name.into());
        if action == Action::Revise {
            let basis: Vec<_> = basis.iter().map(Shown::to_string).collect();
            fill(&mut own, found.own, &basis);
        }
    }
    let text = proposal_file::write(&own);
    Ok(Reply {
        warnings,
        text: Some(text.trim_end().into()),
        ..Reply::new(json!({"text": text}))
    })
}

/// 知識の、一つの版の中身を入れる
pub fn fill(to: &mut Map<String, Value>, own: Knowledge, basis: &[String]) {
    let works: Vec<_> = own.works.iter().map(|own| own.name()).collect();
    let all = json!({
        "kind": own.sort.name(), "title": own.title, "summary": own.summary, "works": works,
        "topics": own.topics, "cues": own.cues, "support": own.support.name(),
        "impact": own.impact.name(), "env_note": own.env_note.unwrap_or_default(), "basis": basis,
        "applies_when": own.applies_when.unwrap_or_default(),
        "not_when": own.not_when.unwrap_or_default(), "exceptions": own.exceptions,
        "checked_scope": own.checked_scope, "body": own.body,
    });
    to.extend(all.as_object().cloned().unwrap_or_default());
}

/// 変更案の一覧。省けば、確認待ちと差し戻しの両方
pub fn list(call: &Call) -> Result<Reply, Refusal> {
    use State::{Accepted, Open, Rejected, Returned, Withdrawn};
    let of = |own: &str| {
        let all = [Open, Returned, Accepted, Rejected, Withdrawn];
        all.into_iter().find(|state| state.name() == own)
    };
    let states = call.args.read("state", of)?;
    let states = states.map_or(vec![Open, Returned], |own| vec![own]);
    let action = call.args.read("action", Action::from_name)?;
    page::list(
        call,
        |view, after, limit| view.proposals(&states, action, after, limit),
        |own| {
            let item = json!({
                "ref": own.obj.to_string(), "action": own.action.name(), "title": own.title,
                "summary": own.about, "state": own.state.name(), "rev": own.rev,
                "target": own.target.map(|own| own.to_string()), "updated_at": rfc3339(own.at),
                "ai": ai_json(&own.value.ai),
            });
            (own.obj, &own.value.ai, item)
        },
    )
}

pub fn add(call: &Call) -> Result<Reply, Refusal> {
    save(call, None)
}

pub fn revise(call: &Call) -> Result<Reply, Refusal> {
    save(call, Some(revised(call)?))
}

/// 引数の、変更案と、見ていた版
fn revised(call: &Call) -> Result<(Ulid, u64), Refusal> {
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
fn looked(now: &Now, (id, seen): (Ulid, u64)) -> Result<Revised, ChangeError> {
    let now = now.proposal(id)?;
    Ok(Revised { id, seen, now })
}

fn save(call: &Call, revised: Option<(Ulid, u64)>) -> Result<Reply, Refusal> {
    let (mut input, own) = given(call)?;
    if let Some((id, seen)) = revised {
        input = json!({"revised": format!("{id}@{seen}"), "to": input});
    }
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    let mut ids = NewIds::new(request.at)?;
    let mut near = None;
    let done = store.change(&request, &input, |now: &Now| {
        near = Some((similar(&now.view(), &own)?, now.caller.named.reader.clone()));
        // 鍵を取ってから読む。待っている間に、会話が読んだものも合わせるため
        let talk = ValueFile::read(&now.caller.named.reader).conversation;
        let last = revised.map(|own| looked(now, own)).transpose()?;
        let next = last.as_ref().map(|own| now.next_proposal(own.id));
        let last = last.as_ref().zip(next.transpose()?);
        let seen = now.view().seen(&own)?;
        let (by, ids) = (now.caller.by, &mut || ids.next());
        proposal::write(ids, &request, by, &own, last, &seen, talk, |own| {
            now.known(own).map_err(ChangeError::from)
        })
    })?;
    let mut reply = written(done, |_, _, _| false);
    reply.warnings.extend(home_path(&own));
    // 送り直しでは、書いていないので、今のものを探す
    let (near, reader) = match near {
        Some(own) => own,
        None => {
            let reader = call.reader(&store.actors()?)?;
            (store.view(&reader, |view| similar(view, &own))?, reader)
        }
    };
    with_similar(call, &mut reply, &reader, near);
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

pub fn accept(call: &Call) -> Result<Reply, Refusal> {
    judge(call, State::Accepted, "note")
}

pub fn send_back(call: &Call) -> Result<Reply, Refusal> {
    judge(call, State::Returned, "reason")
}

pub fn reject(call: &Call) -> Result<Reply, Refusal> {
    judge(call, State::Rejected, "reason")
}

/// 採否を決める。`field` は、一言か理由の項目の名前
fn judge(call: &Call, to: State, field: &'static str) -> Result<Reply, Refusal> {
    let (id, seen) = revised(call)?;
    let mut fields = call.fields()?;
    let input = json!({"revised": format!("{id}@{seen}"), "to": fields.value()});
    let number = |own: &Value| own.as_str()?.parse::<u64>().ok();
    let expect = fields.read("expect", number)?;
    let expect = expect.ok_or_else(|| Refusal::lacking("expect", "見ていた更新番号がない"))?;
    let words = tidy(&fields.text(field)?.unwrap_or_default());
    fields.finish()?;
    if to != State::Accepted && words.is_empty() {
        let message = match to {
            State::Returned => "差し戻す理由がない",
            _ => "却下する理由がない",
        };
        return Err(Refusal::lacking("reason", message));
    }
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    let mut ids = NewIds::new(request.at)?;
    let done = store.change(&request, &input, |now: &Now| -> Result<_, ChangeError> {
        // 鍵を取ってから読む。待っている間に、会話が読んだものも合わせるため
        let talk = ValueFile::read(&now.caller.named.reader).conversation;
        let (actors, caller, ids) = (&now.actors, &now.caller, &mut || ids.next());
        if to != State::Accepted {
            let last = looked(now, (id, seen))?;
            let (request, words) = (&request, &words);
            let done =
                decision::turn_down(ids, request, actors, caller, &last, expect, to, words, talk);
            return Ok(done?);
        }
        let read = now.adoption(id)?;
        let own = read.as_ref().map(|own| &own.saved.own);
        let revised = own.filter(|own| own.action == Action::Revise);
        let target = revised.and_then(|own| own.target);
        let next = target.map(|own| now.next_version(own.id())).transpose()?;
        let (read, asked) = (read.as_ref(), (id, seen, expect));
        decision::accept(
            ids,
            &request,
            actors,
            caller,
            asked,
            read,
            next,
            &words,
            talk,
            |own| Ok(now.known(own)?),
        )
    })?;
    Ok(written(done, |_, _, _| false))
}
