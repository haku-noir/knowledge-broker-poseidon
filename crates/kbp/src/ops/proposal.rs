//! 変更案のひな形を出す、検査する、書く、直す、取り下げる、並べる、採否を決める。

use kbp_rules::actors::Claim;
use kbp_rules::change::{Outcome, State};
use kbp_rules::decision;
use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::{
    Depth, Draft, Excerpt, Impact, Knowledge, NewEvidence, Proof, Relation, Sort, Support, Work,
};
use kbp_rules::matching::Axis;
use kbp_rules::material::is_under;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::{self, Action, Added, Check, Edit, Examined, Proposal, Revised};
use kbp_rules::reason::{Reason, Reject};
use kbp_rules::refs::{Ref, Target};
use kbp_rules::scope::{Loosening, Wanted};
use kbp_rules::visibility::{Ai, External, Reader};
use kbp_rules::written::Basis;
use kbp_store::{ChangeError, Done, Found, Looked, Now, Outside, Similar, StoreError, View};
use serde_json::{Map, Value, json};

use crate::call::{Call, claim, read_input};
use crate::documents::look;
use crate::input::{self, Fields};
use crate::old;
use crate::ops::page::{self, Hidden};
use crate::ops::source::homes;
use crate::ops::written::written;
use crate::proposal_file::{self, symbol, tidy};
use crate::refusal::{EXAMPLES, Refusal};
use crate::reply::{Reply, ai_json};
use crate::stamp::{NewIds, rfc3339};
use crate::value_file::{ValueFile, limited};

/// 直すか取り下げる変更案の、引数の呼び名
pub const REVISED: &str = "revised";

/// 照合例を試す知識の、引数の呼び名
pub const TESTED: &str = "tested";

/// その種類で使える項目か。知らない項目は、ここでは断らない
fn usable(action: Action, name: &str) -> bool {
    use Action::{Link, New, Retire, Revise, Scope, Words};
    match name {
        "target" => !matches!(action, New | Words),
        "replaces" => action == New,
        "show" | "hide" => matches!(action, New | Link),
        "remove_examples" => action == Link,
        "replaced_by" => action == Retire,
        "ai" | "external" => action == Scope,
        "evidence" | "relations" => !matches!(action, Retire | Scope | Words),
        "words" | "basis" => matches!(action, New | Revise | Words),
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
        name => Action::from_name(name).ok_or_else(|| Refusal::invalid("知らない種類"))?,
    };
    let empty = |own: &Value| own == "" || own.as_array().is_some_and(Vec::is_empty);
    for (name, own) in input.as_object().into_iter().flatten() {
        if !usable(action, name) && !empty(own) {
            let message = format!("{} では使えない項目がある", action.name());
            return Err(Refusal::invalid(message));
        }
    }
    // 種類が `words` なら、外す語も書け、作業の種類も指せる
    let edits = match action {
        Action::Words => many(own, "words", edit)?,
        _ => Vec::new(),
    };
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
        words: many(own, "words", |own| {
            let own = parts(own, &["topic", "add"])?;
            let add = own["add"].as_array()?.iter().map(word);
            Some(Added {
                topic: word(&own["topic"])?,
                add: add.collect::<Option<_>>()?,
            })
        })?,
        edits,
        show: many(own, "show", word)?,
        hide: many(own, "hide", word)?,
        forget: many(own, "remove_examples", |own| Ulid::parse(own.as_str()?))?,
        scope: Loosening {
            wanted: Wanted {
                ai: optional(own, "ai", |own| match own.as_str() {
                    // Markdownでは、引数と同じ形で書く
                    Some(own) => input::ai(&input::ai_argument(own)?),
                    None => input::ai(own),
                })?,
                external: named(own, "external", External::from_name)?,
            },
            ..Loosening::default()
        },
    };
    fields.finish()?;
    Ok((input, proposal))
}

/// 結ぶ先と、足す語、外す語。どちらかはある
fn edit(own: &Value) -> Option<Edit> {
    let own = own.as_object()?;
    let words = |name: &str| match own.get(name) {
        None => Some(Vec::new()),
        Some(own) => own.as_array()?.iter().map(word).collect(),
    };
    let to = match (own.get("topic"), own.get("work")) {
        (Some(own), None) => Axis::Topic(word(own)?),
        (None, Some(own)) => Axis::Work(label("works", own, Work::from_name)?),
        _ => return None,
    };
    let (add, cut) = (words("add")?, words("remove")?);
    let known = ["topic", "work", "add", "remove"];
    let known = own.keys().all(|own| known.contains(&&**own));
    (known && add.len() + cut.len() > 0).then_some(Edit { to, add, cut })
}

fn word(own: &Value) -> Option<String> {
    Some(tidy(own.as_str()?))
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
    optional(own, name, |own| label(name, own, &read))
}

fn optional<T>(
    own: &mut Fields,
    name: &'static str,
    read: impl Fn(&Value) -> Option<T>,
) -> Result<Option<T>, Refusal> {
    let read = |own: &Value| match own == "" {
        true => Some(None),
        false => read(own).map(Some),
    };
    Ok(own.read(name, read)?.flatten())
}

/// 版まで書いた知識
fn known(own: &str) -> Option<Obj> {
    let own = Obj::parse(own)?;
    (own.kind() == Kind::Knowledge).then_some(own)
}

/// 決まった項目だけのオブジェクト
pub fn parts<'a>(own: &'a Value, names: &[&str]) -> Option<&'a Map<String, Value>> {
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
    // 旧い参照は、相手に尋ねる前に見る
    let cited = own.cited().map(|own| own.1.clone());
    let cited: Vec<_> = cited.chain(own.quoted()).collect();
    let current = old::current_of(&store, &reader, cited.iter())?;
    let looked = Looked {
        git: look(call, &store, &reader, &own.git_refs(), true)?,
        records: call.records(&store, &own.records())?,
    };
    let own = own.with_commits(&looked.git);
    let seen = store.view_with(&reader, &looked, |view| view.seen(&own, true))?;
    let examined = own.examined(call.args.has("secret_checked"), &seen);
    let mut data = checks(Some(&examined));
    if let (Some(current), Some(all)) = (current, data["checks"].as_array_mut()) {
        let message = match current.is_empty() {
            true => old::UNUSABLE.into(),
            false => format!("{}（今の参照：{}）", old::UNUSABLE, current.join("、")),
        };
        all.insert(
            0,
            json!({"code": "refs", "ok": false, "message": message, "missing": []}),
        );
    }
    let mut reply = Reply {
        warnings: home_path(&own).into_iter().collect(),
        ..Reply::new(data)
    };
    let warnings = tell(&reader, &told(Some(&examined)))?;
    reply.warnings.extend(warnings);
    let near = store.view(&reader, |view| view.similar(&own, &[]))?;
    with_similar(call, &mut reply, &reader, near);
    Ok(reply)
}

/// 検査ごとの結果、見ていない検査、照らせなかった引用と抜粋の場所。検査していなければ `None`
pub fn checks(own: Option<&Examined>) -> Value {
    let Some(Examined {
        failed,
        skipped,
        unread,
        unread_refs,
        still,
        ..
    }) = own
    else {
        let all = Check::ALL.map(Check::name);
        return json!({"checks": [], "not_checked": all, "not_checked_at": {}});
    };
    let not_checked: Vec<_> = skipped.iter().map(|own| own.name()).collect();
    let mut checks = Vec::new();
    let told = |own: &(Check, Reject)| {
        // 示していない対象があることは、`hidden` で分かる
        let (code, reject) = (own.0.name(), own.1.clone());
        let own = Refusal::from(Reject {
            refs: Vec::new(),
            ..reject
        });
        json!({"code": code, "ok": false, "message": own.message, "missing": own.missing_json()})
    };
    // 送れない参照だけを先に示し、残りは検査の順に並べる
    let first = |own: &&(Check, Reject)| own.1.reason == Reason::RefWithheld;
    checks.extend(failed.iter().filter(first).map(told));
    for check in Check::ALL {
        let code = check.name();
        let bad: Vec<_> = failed.iter().filter(|own| own.0 == check).collect();
        checks.extend(bad.iter().filter(|own| !first(own)).map(|own| told(own)));
        let mut message = String::from("通った");
        if check == Check::Examples && !still.is_empty() {
            let still: Vec<_> = still.iter().map(|own| own.message()).collect();
            message += "。ただし、この知識には、外れている例がある：";
            message += &still.join("、");
        }
        if bad.is_empty() && !skipped.contains(&check) {
            checks.push(json!({"code": code, "ok": true, "message": message}));
        }
    }
    let mut places = Map::new();
    for (check, all) in [(Check::Refs, unread_refs), (Check::Quote, unread)] {
        if !all.is_empty() {
            let all: Vec<_> = all.iter().map(ToString::to_string).collect();
            places.insert(check.name().into(), all.into());
        }
    }
    json!({"checks": checks, "not_checked": not_checked, "not_checked_at": places})
}

/// 検査の結果を返す前に、会話の値のファイルに書く参照と値
pub fn told(own: Option<&Examined>) -> Vec<(String, Ai)> {
    let still = own.into_iter().flat_map(|own| &own.still);
    let still = still.flat_map(|own| &own.told);
    let still = still.chain(own.into_iter().flat_map(|own| &own.told));
    let still = still.map(|own| (own.0.to_string(), own.1.clone()));
    let all = own.into_iter().flat_map(|own| &own.failed);
    all.flat_map(|own| told_by(&own.1)).chain(still).collect()
}

fn told_by(own: &Reject) -> impl Iterator<Item = (String, Ai)> {
    let all = own.overlap.iter().flat_map(|own| &own.told);
    all.map(|own| (own.0.to_string(), own.1.clone()))
}

/// 辞書と比べるか、照合例を試した結果を返す前に、会話の値のファイルに書き、知らせを返す
fn tell(reader: &Reader, told: &[(String, Ai)]) -> Result<Vec<Value>, Refusal> {
    let mut warnings = Vec::new();
    let all = told.iter().map(|(name, ai)| (&**name, ai));
    match ValueFile::read(reader).tell(all, &mut warnings) {
        true => Ok(warnings),
        false => {
            let message =
                "会話の値のファイルに書き足せないので、制限のある語や照合例と比べた結果は返さない";
            Err(Refusal::new("unavailable", message))
        }
    }
}

/// 返事に、似た知識を添える。会話の今の値を厳しくするものは、題を出さずに分ける
pub fn with_similar(call: &Call, reply: &mut Reply, reader: &Reader, all: Option<Vec<Similar>>) {
    let Some(all) = all else {
        return;
    };
    let items = all.iter().map(|own| {
        let item = json!({"ref": own.obj.to_string(), "title": own.title,
                          "ai": ai_json(&own.value.ai)});
        (
            own.obj,
            &own.value.ai,
            page::valued(item, reader, &own.value),
        )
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
        return Err(Refusal::invalid("新規と語の変更案には、対象の知識がない"));
    }
    let names = proposal_file::names().filter(|own| usable(action, own.0));
    let mut own: Map<String, Value> = names
        .map(|(name, list)| (name.into(), if list { json!([]) } else { json!("") }))
        .collect();
    own.insert("action".into(), action.name().into());
    let (mut warnings, mut hidden) = (Vec::new(), Hidden::default());
    let mut item = json!({});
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
            Found::Pending => return Err(Refusal::new("unavailable", crate::call::PENDING)),
            Found::Missing | Found::Lost(_) => return Err(Reason::RefMissing.into()),
        };
        let (name, ai) = (target.to_string(), &found.value.ai);
        let told = [(&*name, ai)].into_iter();
        if !ValueFile::read(&reader).tell(told, &mut warnings) && limited(ai) {
            let message = "会話の値のファイルに書き足せないので、制限のある知識は返さない";
            return Err(Refusal::new("unavailable", message));
        }
        own.insert("target".into(), name.into());
        item = page::valued(item, &reader, &found.value);
        if action == Action::Scope {
            own.insert("ai".into(), input::ai_words(ai).into());
            own.insert("external".into(), found.value.external.name().into());
        }
        if action == Action::Revise {
            let basis = hidden.many("basis", basis.iter().map(Option::as_ref));
            let basis: Vec<_> = basis.iter().map(ToString::to_string).collect();
            fill(&mut own, found.own, &basis);
        }
    }
    let text = proposal_file::write(&own);
    item["text"] = text.clone().into();
    hidden.put(&mut item);
    Ok(Reply {
        warnings,
        text: Some(text.trim_end().into()),
        ..Reply::new(item)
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
            let mut hidden = Hidden::default();
            let mut item = json!({
                "ref": own.obj.to_string(), "action": own.action.name(), "title": own.title,
                "summary": own.about, "state": own.state.name(), "rev": own.rev,
                "target": hidden.one("target", &own.target), "updated_at": rfc3339(own.at),
                "ai": ai_json(&own.value.ai),
            });
            hidden.put(&mut item);
            (own.obj, &own.value, item)
        },
    )
}

pub fn add(call: &Call) -> Result<Reply, Refusal> {
    let (mut input, own) = given(call)?;
    let accept = call.args.has("accept");
    if accept {
        input = json!({"accept": true, "to": input});
    }
    save(call, &input, &own, None, accept)
}

/// 引数の、知識と、見ていた版
fn target(call: &Call) -> Result<Obj, Refusal> {
    let target = match named_target(call)?.pop() {
        Some(Ref::Object {
            kind: Target::KbpKnowledge,
            id,
            version: Some(version),
            spot: None,
        }) => Obj::new(Kind::Knowledge, id, Some(version)),
        _ => None,
    };
    let message = "知識は、kbp:knowledge/<ID>@<今の版> で指す";
    target.ok_or_else(|| Refusal::invalid(message))
}

/// 知識に、何かを足すだけの変更案。`reason` が空なら、理由は `usual`
fn linking(target: Obj, about: &str, reason: String, usual: &str) -> Proposal {
    Proposal {
        action: Action::Link,
        draft: Draft::default(),
        about: about.into(),
        reason: match &*reason {
            "" => usual.into(),
            _ => reason,
        },
        target: Some(target),
        replaces: Vec::new(),
        replaced_by: None,
        basis: Vec::new(),
        evidence: Vec::new(),
        cancel: Vec::new(),
        relations: Vec::new(),
        remove: Vec::new(),
        words: Vec::new(),
        edits: Vec::new(),
        scope: Loosening::default(),
        show: Vec::new(),
        hide: Vec::new(),
        forget: Vec::new(),
    }
}

/// 照合例を足す変更案を、作って採用する
pub fn teach(call: &Call) -> Result<Reply, Refusal> {
    let (target, mut fields) = (target(call)?, call.fields()?);
    let input = json!({"target": target.to_string(), "to": fields.value()});
    let reason = text(&mut fields, "reason")?;
    let usual = "見落としか、余計な提示に気付いたため";
    let own = Proposal {
        show: many(&mut fields, "show", word)?,
        hide: many(&mut fields, "hide", word)?,
        ..linking(target, "照合例を足す", reason, usual)
    };
    fields.finish()?;
    if own.show.is_empty() && own.hide.is_empty() {
        let message = "出るべき作業（show）か、出るべきでない作業（hide）の文がない";
        return Err(Refusal::lacking("show", message));
    }
    save(call, &input, &own, None, true)
}

/// 照合例を試した結果。知識を省けば、外れているものだけ
pub fn test(call: &Call) -> Result<Reply, Refusal> {
    let only = match call.args.value(TESTED) {
        None => None,
        Some(given) => match input::refs("引数", &[given.into()])?.pop() {
            Some(Ref::Object {
                kind: Target::KbpKnowledge,
                id,
                spot: None,
                ..
            }) => Some(id),
            _ => return Err(Refusal::invalid("知識は、kbp:knowledge/<ID> で指す")),
        },
    };
    let (store, _, reader) = call.opened()?;
    let found = store.view(&reader, |view| {
        let known = only.map(|id| view.knowledge(id, None)).transpose()?;
        Ok((known, view.tested(only)?))
    })?;
    match found.0 {
        Some(Found::Withheld) => return Err(Reason::RefWithheld.into()),
        Some(Found::Pending) => return Err(Refusal::new("unavailable", crate::call::PENDING)),
        Some(Found::Missing | Found::Lost(_)) => return Err(Reason::NoKnowledge.into()),
        Some(Found::Shown(own)) if own.state != State::Current => {
            let message = "有効な知識ではないので、照合に出ず、照合例を試せない";
            return Err(Refusal::new("blocked", message));
        }
        _ => {}
    }
    // 文の値は、足した変更案の版の値。知識より厳しければ、変更案の参照で知らせる
    let rows = found.1.iter().map(|own| {
        let value = own.value.combine(&own.own.value);
        let same = value.ai == own.value.ai;
        (own, if same { own.obj } else { own.own.of }, value)
    });
    let rows: Vec<_> = rows.collect();
    let items = rows.iter().map(|(own, of, value)| {
        let example = &own.own.own;
        let item = json!({"ref": own.obj.to_string(), "title": own.title, "id": example.id.to_string(),
                          "kind": example.side.name(), "text": example.text, "ok": own.ok, "ai": ai_json(&value.ai)});
        (*of, &value.ai, page::valued(item, &reader, value))
    });
    let whole = call.args.has("show_restricted");
    let own = page::split(&ValueFile::read(&reader), items.collect(), whole);
    Ok(Reply {
        warnings: own.warnings,
        ..Reply::new(json!({"items": own.items, "restricted": own.restricted}))
    })
}

/// 根拠を1件足す変更案を、作って採用する
pub fn prove(call: &Call) -> Result<Reply, Refusal> {
    let (target, mut fields) = (target(call)?, call.fields()?);
    let input = json!({"target": target.to_string(), "to": fields.value()});
    let mut row = input["to"].clone();
    let missing = ["ref", "role", "depth"].into_iter();
    let missing: Vec<_> = missing.filter(|name| row.get(name).is_none()).collect();
    if !missing.is_empty() {
        return Err(Refusal::from(Reject {
            missing,
            ..Reason::Lacking.into()
        }));
    }
    let reason = text(&mut fields, "reason")?;
    if let Some(row) = row.as_object_mut() {
        row.remove("reason");
    }
    let bad = "根拠の項目の形が違う。ref、role、depth、excerpt、note を見直す";
    let own = Proposal {
        evidence: vec![evidence(&row).ok_or_else(|| Refusal::invalid(bad))?],
        ..linking(target, "根拠を足す", reason, "知識の根拠を足すため")
    };
    save(call, &input, &own, None, true)
}

pub fn revise(call: &Call) -> Result<Reply, Refusal> {
    let (id, seen) = revised(call)?;
    let (input, own) = given(call)?;
    let input = json!({"revised": plan_ref((id, seen)), "to": input});
    save(call, &input, &own, Some((id, seen)), false)
}

/// 名前を付けずに渡された対象
fn named_target(call: &Call) -> Result<Vec<Ref>, Refusal> {
    let given = call.args.value(REVISED).unwrap_or_default();
    input::refs("引数", &[given.into()])
}

/// 引数の、変更案と、見ていた版
fn revised(call: &Call) -> Result<(Ulid, u64), Refusal> {
    match named_target(call)?.pop() {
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

/// 操作の内容として残す、渡された変更案の参照
fn plan_ref((id, seen): (Ulid, u64)) -> String {
    format!("{}/{id}@{seen}", Kind::Proposal.name())
}

/// 直すか取り下げる変更案の、今の状態
fn looked(now: &Now, (id, seen): (Ulid, u64)) -> Result<Revised, ChangeError> {
    let now = now.proposal(id)?;
    Ok(Revised { id, seen, now })
}

/// 採用で作る、次の版の番号。改訂のほかでは要らない
fn next_version(now: &Now, own: &Proposal) -> Result<Option<u64>, StoreError> {
    let target = own.target.filter(|_| own.action == Action::Revise);
    target.map(|own| now.next_version(own.id())).transpose()
}

/// 変更案を作るか、直す。`accept` なら、作るのと一緒に採用する
fn save(
    call: &Call,
    input: &Value,
    own: &Proposal,
    revised: Option<(Ulid, u64)>,
    accept: bool,
) -> Result<Reply, Refusal> {
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    let reader = request.given.named()?.reader;
    let cited = own.cited().map(|own| own.1.clone());
    let cited: Vec<_> = cited.chain(own.quoted()).collect();
    old::refuse(&store, &reader, cited.iter())?;
    let git = look(call, &store, &reader, &own.git_refs(), true)?;
    let own = &own.clone().with_commits(&git);
    let mut outside = Looked {
        git,
        ..Looked::default()
    };
    let mut ids = NewIds::new(request.at)?;
    let (mut near, mut tied) = (None, Vec::new());
    let done = call.asking(&store, &own.records(), |answers| {
        outside.records = answers;
        store.change(&request, input, |now: &Now| -> Result<_, ChangeError> {
            let view = now.view().with(&outside);
            near = Some((view.similar(own, &[])?, now.caller.named.reader.clone()));
            // 鍵を取ってから読む。待っている間に、会話が読んだものも合わせるため
            let talk = now.talk(ValueFile::read(&now.caller.named.reader).conversation)?;
            let last = revised.map(|own| looked(now, own)).transpose()?;
            let next = last.as_ref().map(|own| now.next_proposal(own.id));
            let last = last.as_ref().zip(next.transpose()?);
            let seen = view.seen(own, !accept)?;
            now.use_documents(own.cited().map(|own| own.1), &outside.git)?;
            now.use_records(own.cited().map(|own| own.1), &outside.records)?;
            tied = own.examined(true, &seen).told;
            let (caller, ids) = (&now.caller, &mut || ids.next());
            let known = |own: &Basis| Ok::<_, ChangeError>(now.known(own)?);
            let made = proposal::write(ids, &request, caller, own, last, &seen, talk, known)?;
            now.check_sources(own.basis.iter().chain(&own.quoted()))?;
            let new = decision::unsaved(&made, &request, caller).filter(|_| accept);
            let Some((state, saved)) = new else {
                return Ok(made);
            };
            let of = saved.obj;
            let read = now.adopting(state, saved, &outside)?;
            let next = next_version(now, own)?;
            let actors = &now.actors;
            let done =
                decision::accept_new(ids, &request, actors, caller, made, &read, next, known);
            done.map_err(|mut error| {
                // 保存しなかった変更案は、後から開けない
                if let ChangeError::Refused(own) = &mut error {
                    own.refs.retain(|own| *own != of);
                }
                error
            })
        })
    })?;
    let done = done.map_err(|own| {
        let mut own = refuse(own, near.as_ref().map(|own| &own.1));
        if accept && own.reason == Some(Reason::OwnProposal) {
            own.message += "。--accept を付けずに出して、別の人に決めてもらう";
            own.next = vec!["proposal add".into()];
        }
        if own.missing.iter().any(|own| own.0 == EXAMPLES) {
            // 保存していないので、直すか差し戻す変更案はない
            own.next.clear();
        }
        own
    })?;
    let (Done::Applied(saved) | Done::Replayed(saved)) = &done;
    let made: Vec<Ulid> = saved.items.iter().map(|own| own.obj.id()).collect();
    let mut reply = written(done, |_, _, _| false);
    reply.warnings.extend(home_path(own));
    if let Some((_, reader)) = &near {
        // 外す語が、制限のある変更案から来ていることは、通ったことからも分かる
        let tied: Vec<_> = tied.iter().map(|own| (own.0.to_string(), &own.1)).collect();
        let tied = tied.iter().map(|own| (&*own.0, own.1));
        ValueFile::read(reader).tell(tied, &mut reply.warnings);
    }
    // 送り直しでは、書いていないので、今のものを探す
    let (near, reader) = match near {
        Some(own) => own,
        None => {
            let reader = call.reader(&store.actors()?)?;
            (
                store.view(&reader, |view| view.similar(own, &made))?,
                reader,
            )
        }
    };
    with_similar(call, &mut reply, &reader, near);
    Ok(reply)
}

/// 辞書と比べるか、照合例を試して断ったなら、返す前に、会話の値のファイルに書く。ファイルがなければ、元にするときに挙げるように、文と `refs` で
/// 伝える。`reader` は、読む相手。決まる前に断ったなら `None`
fn refuse(error: ChangeError, reader: Option<&Reader>) -> Refusal {
    let told: Vec<_> = match &error {
        ChangeError::Refused(own) => told_by(own).collect(),
        _ => Vec::new(),
    };
    let mut own = Refusal::from(error);
    match reader.map_or(Ok(Vec::new()), |reader| tell(reader, &told)) {
        Err(closed) => return closed,
        Ok(warnings) => {
            if let Some(first) = warnings.first() {
                own.message += "。";
                own.message += first["message"].as_str().unwrap_or_default();
                own.refs.extend(told.into_iter().map(|own| own.0));
            }
        }
    }
    own
}

pub fn withdraw(call: &Call) -> Result<Reply, Refusal> {
    let own = revised(call)?;
    let mut fields = call.fields()?;
    let input = json!({"revised": plan_ref(own), "to": fields.value()});
    let reason = tidy(&fields.text("reason")?.unwrap_or_default());
    fields.finish()?;
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    let mut ids = NewIds::new(request.at)?;
    let done = store.change(&request, &input, |now: &Now| {
        let talk = now.talk(ValueFile::read(&now.caller.named.reader).conversation)?;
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
    let input = json!({"revised": plan_ref((id, seen)), "to": fields.value()});
    let number = |own: &Value| own.as_str()?.parse::<u64>().ok();
    let expect = fields.read("expect", number)?;
    let expect = expect.ok_or_else(|| Refusal::lacking("expect", "見ていた更新番号がない"))?;
    let words = tidy(&fields.text(field)?.unwrap_or_default());
    let decided = fields.read("decided_by", |own| Claim::parse(own.as_str()?).ok())?;
    fields.finish()?;
    if to != State::Accepted && words.is_empty() {
        let message = match to {
            State::Returned => "差し戻す理由がない",
            _ => "却下する理由がない",
        };
        return Err(Refusal::lacking("reason", message));
    }
    let (store, whose) = (call.store()?, "判断した人");
    let known = store.actors()?;
    let request = call.request(Some(&known))?;
    // 自分を書いたなら、代理ではなく、本人の判断とする
    let itself = |own: &Claim| claim(&request.given).is_some_and(|by| known.is_itself(by, own));
    let decided = decided.filter(|own| !itself(own));
    let checked = call.now_of(decided.as_ref(), whose, request.at, &known)?;
    let named = request.given.named()?.reader;
    let (refs, records) = match to {
        State::Accepted => store.view(&named, |view| view.outside(id, Some(seen)))?,
        _ => Outside::default(),
    };
    let mut outside = Looked {
        git: look(call, &store, &named, &refs, true)?,
        ..Looked::default()
    };
    let (mut ids, mut reader) = (NewIds::new(request.at)?, None);
    let done = call.asking(&store, &records, |answers| {
        outside.records = answers;
        store.change(&request, &input, |now: &Now| -> Result<_, ChangeError> {
            reader = Some(now.caller.named.reader.clone());
            // 鍵を取ってから読む。待っている間に、会話が読んだものも合わせるため
            let talk = ValueFile::read(&now.caller.named.reader).conversation;
            let talk = match &decided {
                // 代理の記録には、発端の値を引き継がない
                Some(_) => talk,
                None => now.talk(talk)?,
            };
            let (actors, ids) = (&now.actors, &mut || ids.next());
            let (caller, mut first) = match &decided {
                Some(own) => actors.on_behalf(&now.caller, &request, own, checked)?,
                None => (now.caller.clone(), Outcome::default()),
            };
            let caller = &caller;
            let mut then = |own: Outcome| {
                first.changes.extend(own.changes);
                let changes = std::mem::take(&mut first.changes);
                Outcome { changes, ..own }
            };
            if to != State::Accepted {
                let last = looked(now, (id, seen))?;
                let (request, words) = (&request, &words);
                let done = decision::turn_down(
                    ids, request, actors, caller, &last, expect, to, words, talk,
                );
                return Ok(then(done?));
            }
            now.use_documents(&refs, &outside.git)?;
            now.use_records(records.iter().map(|own| &own.0), &outside.records)?;
            let read = now.adoption(id, &outside)?;
            let own = read.as_ref().map(|own| &own.saved.own);
            let next = own.map(|own| next_version(now, own)).transpose()?.flatten();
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
            .map(then)
        })
    })?;
    let done = done.map_err(|own| refuse(own, reader.as_ref()))?;
    let mut reply = written(done, |_, _, _| false);
    if decided.is_some() {
        let message = "代理の記録。判断した人が確かめるまで「未確認」と示す";
        let own = reply.data["items"][0]["ref"].clone();
        let own = json!({"code": "proxy_unreviewed", "message": message, "ref": own});
        reply.warnings.insert(0, own);
    }
    Ok(reply)
}
