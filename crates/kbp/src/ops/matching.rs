//! 照合（`match`）と、作業の種類の一覧（`kinds`）。

use kbp_rules::knowledge::Work;
use kbp_rules::matching::{Asked, KINDS, Picked};
use kbp_rules::refs::Ref;
use kbp_rules::visibility::{Ai, Reader, Scope};
use kbp_store::{Found, Known, StoreError, View, even, word};
use serde_json::{Value, json};

use crate::call::Call;
use crate::input::Fields;
use crate::ops::page;
use crate::ops::read::marks;
use crate::proposal_file::symbol;
use crate::refusal::Refusal;
use crate::reply::{Reply, ai_json, cannot, whom};
use crate::stamp::rfc3339;
use crate::value_file::ValueFile;

pub fn kinds(call: &Call) -> Result<Reply, Refusal> {
    call.opened()?;
    let all = KINDS.iter().map(|own| {
        json!({"code": own.work.name(), "label": own.label, "description": own.about,
               "example": own.example})
    });
    Ok(Reply::new(json!({"kinds": all.collect::<Vec<_>>()})))
}

/// 照らすもの。`env` と `project` は、受けるだけで、結果を変えない
fn asked(mut own: Fields) -> Result<Asked, Refusal> {
    let mut texts = Vec::new();
    for name in ["title", "purpose", "scope", "text"] {
        texts.extend(own.text(name)?);
    }
    texts.retain(|own| !own.trim().is_empty());
    let words = |own: &Value| -> Option<Vec<String>> {
        let all = own.as_array()?.iter();
        all.map(|own| Some(own.as_str()?.trim().into())).collect()
    };
    let mut topics = own.read("topics", words)?.unwrap_or_default();
    topics.retain(|own| !own.is_empty());
    let work = |own: &String| Work::from_name(symbol("works", own));
    let works = own.read("works", |own| words(own)?.iter().map(work).collect())?;
    let works: Vec<Work> = works.unwrap_or_default();
    own.read("env", words)?;
    own.read("project", |own| Ref::parse(own.as_str()?))?;
    own.finish()?;
    if texts.len() + topics.len() + works.len() == 0 {
        return Err(Refusal {
            missing: vec![("title", "照合する文がない".into())],
            ..Refusal::invalid("題、目的、範囲、語のどれかが要る")
        });
    }
    Ok(Asked {
        text: even(&texts.join("\n")),
        works,
        topics: topics.into_iter().map(word).collect(),
    })
}

/// 返すものと、会話の値のファイルに書く参照と値
struct Answer {
    picked: Picked,
    /// 対象の語を拾えなかったか
    lacks: bool,
    items: Vec<Value>,
    limited: usize,
    told: Vec<(String, Ai)>,
}

fn look(view: &View, asked: &Asked, limit: usize, now: &Ai) -> Result<Answer, StoreError> {
    let all = view.dictionary()?;
    let (mut picked, mut found) = all.matched(asked);
    let limited = found.len().saturating_sub(limit);
    found.truncate(limit);
    let mut told: Vec<_> = found.iter().map(|own| (own.own.obj, &own.own.ai)).collect();
    let beside = all.beside(&picked, &found, now);
    told.extend(beside.iter().map(|own| (own.0, &own.1)));
    let told = told.iter().map(|own| (own.0.to_string(), own.1.clone()));
    let told = told.collect();
    let mut items = Vec::new();
    for own in &found {
        let id = own.own.obj.id();
        let Found::Shown(known) = view.knowledge(id, None)? else {
            return Err(StoreError::Internal("照らした知識が読めない".into()));
        };
        let reason =
            |axis: &str, name: &str, word: &str| json!({"axis": axis, "name": name, "word": word});
        let topics = own.topics.iter();
        let topics = topics.map(|own| reason("topic", own, &picked.topics[*own].word));
        let cues = own.cues.iter().map(|own| reason("cue", own, own));
        let works = own.works.iter().map(|own| own.name());
        let works = works.map(|own| reason("work", own, &picked.works[own].word));
        let reasons: Vec<_> = topics.chain(cues).chain(works).collect();
        let env = known.own.env_note.as_deref().unwrap_or_default();
        let unknown = [
            (!own.fits, "work", "作業の種類が合わないか、分からない"),
            (own.own.env, "env", env),
            (
                own.topics.is_empty(),
                "topic",
                "対象の語が合わない。場面の語だけが合った",
            ),
        ];
        let unknown = unknown.iter().filter(|own| own.0);
        let unknown = unknown.map(|own| json!({"axis": own.1, "message": own.2}));
        let mut item = heading(&known);
        item["reasons"] = reasons.into();
        // 大きさは、見出しと理由の分
        let bytes = item.to_string().len();
        item["unknown"] = unknown.collect();
        item["result"] = if own.full { "match" } else { "check" }.into();
        item["bytes"] = bytes.into();
        items.push(item);
    }
    let lacks = picked.topics.is_empty();
    // 拾った語には値がないので、`index` では、どの相手にも送れる知識の語か、渡された語だけを示す
    let open = view.within(&Scope::OPEN, || view.dictionary())?;
    let mut open = open.matched(asked).0;
    picked.topics.retain(|own, _| open.topics.contains_key(own));
    picked.topics.append(&mut open.topics);
    Ok(Answer {
        picked,
        lacks,
        items,
        limited,
        told,
    })
}

/// 知識の見出し（`docs/detail.md` の6章の段1）
pub fn heading(found: &Known) -> Value {
    let (own, version) = (&found.own, found.obj.part());
    json!({
        "ref": found.obj.to_string(), "title": own.title, "summary": own.summary,
        "kind": own.sort.name(), "works": own.works.iter().map(|own| own.name()).collect::<Vec<_>>(),
        "topics": own.topics, "applies_when": own.applies_when.clone().unwrap_or_default(),
        "has_exceptions": !own.exceptions.is_empty(), "has_conflict": found.conflict,
        "support": own.support.name(), "state": found.state.name(), "impact": own.impact.name(),
        "marks": marks(found), "version": version, "current_version": found.newest,
        "updated_at": rfc3339(found.at), "ai": ai_json(&found.value.ai),
        "external": found.value.external.name(),
    })
}

pub fn find(call: &Call) -> Result<Reply, Refusal> {
    let limit = page::limit(call)?;
    let asked = asked(call.fields()?)?;
    let (store, _, reader) = call.opened()?;
    let file = ValueFile::read(&reader);
    let now = file.conversation.as_ref().and_then(|own| own.now());
    let now = now.unwrap_or(Ai::OPEN);
    let mut warnings = Vec::new();
    let mut own = store.view(&reader, |view| look(view, &asked, limit, &now))?;
    let told = own.told.iter().map(|(name, ai)| (&**name, ai));
    if !file.tell(told, &mut warnings) {
        // 制限のある知識も語も、初めからないものとして照らし直す
        own = store.view(&Reader::AnyAi, |view| look(view, &asked, limit, &now))?;
    }
    let stricter = own.told.iter().filter(|own| {
        let talk = file.conversation.as_ref();
        talk.is_some_and(|talk| talk.would_tighten(&own.1))
    });
    warnings.extend(stricter.map(|(name, ai)| {
        let (now, whom) = (cannot(ai), whom(ai));
        let message = format!("{now}。この会話は、これから、{whom}送れなくなる");
        json!({"code": "conversation_stricter", "message": message, "ref": name})
    }));
    let topics: Vec<_> = own.picked.topics.keys().collect();
    if own.lacks {
        let message = "対象の語を拾えなかった。search で探すか、topics で指定してください";
        warnings.push(json!({"code": "no_words", "message": message}));
    }
    let works: Vec<_> = own.picked.works.keys().collect();
    Ok(Reply {
        warnings,
        limited: own.limited,
        uncounted: true,
        ..Reply::new(json!({"picked": {"works": works, "topics": topics}, "items": own.items}))
    })
}
