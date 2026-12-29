//! 参照を開く（`resolve`、`show`）、逆に引く（`links`）。今あるのは、投入、資料、知識、変更案、取り込み元の文書。

use std::collections::BTreeSet;

use kbp_rules::actors::{Actors, By};
use kbp_rules::entry::title;
use kbp_rules::knowledge::Relation;
use kbp_rules::material::Class;
use kbp_rules::objects::Obj;
use kbp_rules::reason::Reason;
use kbp_rules::refs::{Ref, Target};
use kbp_rules::visibility::{Ai, Scope};
use kbp_store::{Entry, Found, Known, Linked, Looked, Proposed, Shown, Sourced, StoreError, View};
use serde_json::{Value, json};

use crate::call::Call;
use crate::documents::look;
use crate::input;
use crate::old::{self, Old, Table};
use crate::ops::plan::{self, Hiding, Whole};
use crate::ops::proposal::with_similar;
use crate::ops::search::short;
use crate::reading::{self, Closed, Paper, Papers};
use crate::refusal::Refusal;
use crate::reply::{Reply, actor, ai_json, by_ref};
use crate::stamp::rfc3339;
use crate::value_file::{ValueFile, limited};

/// 開く参照の、引数の呼び名
pub const REFS: &str = "refs";
/// 一度に受ける参照の数
pub const MOST: usize = 50;

enum Answer {
    Open(Box<Open>),
    /// `status` と `note`
    Closed(&'static str, Option<String>),
    /// 二つ以上に当たる旧い参照。当たった今の参照と値
    Apart(Vec<(String, Ai)>),
}

/// 開けたもの
struct Open {
    ai: Ai,
    /// 会話の値のファイルに書く参照。渡された参照に版がなければ、開いた版を付ける
    told: String,
    item: Value,
    /// 変更案の全体。`ai` と `told` も、ここから取る
    plan: Option<Whole>,
}

impl Open {
    /// 会話の値のファイルに書く、参照と値のすべて
    fn all_told(&self) -> impl Iterator<Item = (&str, &Ai)> {
        let more = self.plan.iter().flat_map(|own| &own.told[1..]);
        let more = more.map(|(name, ai)| (&**name, ai));
        [(&*self.told, &self.ai)].into_iter().chain(more)
    }
}

pub fn resolve(call: &Call) -> Result<Reply, Refusal> {
    items(call, false)
}

pub fn show(call: &Call) -> Result<Reply, Refusal> {
    items(call, true)
}

/// 渡された文字のままの参照と、読んだもの
fn targets(call: &Call) -> Result<(Vec<String>, Vec<Ref>), Refusal> {
    let given = call.args.values(REFS);
    if given.len() > MOST {
        return Err(Refusal::invalid("参照は、一度に50件まで"));
    }
    let refs = input::refs("引数", &given)?;
    Ok((given, refs))
}

/// 渡された参照に、開いた版を付けたもの
fn opened(own: &Ref, obj: Obj) -> Ref {
    let mut own = own.clone();
    if let Ref::Object { version, .. } = &mut own {
        *version = obj.part();
    }
    own
}

/// 旧い参照の答え。今の参照を開いたものに、移ったことを足す
fn moved(
    view: &View,
    given: &str,
    own: &Old,
    whole: Option<&Actors>,
    papers: &Papers,
) -> Result<Answer, StoreError> {
    let closed = |status, note: &str| Ok(Answer::Closed(status, Some(note.into())));
    let found = match own {
        Old::Found(own) => own,
        Old::Report(to, _) => {
            return Ok(match papers.of(to) {
                _ if view.hides(to)? => Answer::Closed("withheld", None),
                Some(Ok(found)) if found.class.is_some() => {
                    Answer::Open(Box::new(reported(view, given, to, found, whole)?))
                }
                Some(Err(Closed::Unread(why))) => Answer::Closed("unavailable", Some(why.clone())),
                _ => Answer::Closed("unavailable", Some("報告を読めない".into())),
            });
        }
        Old::Missing(note) => return closed("not_found", note),
        Old::Unread => return closed("unavailable", old::UNREAD),
        Old::Withheld => return Ok(Answer::Closed("withheld", None)),
        Old::Ambiguous(all) => return Ok(Answer::Apart(all.clone())),
    };
    for to in &found.reports {
        if !view.hides(to)?
            && let Some(Ok(paper)) = papers.of(to)
            && paper.class.is_some()
        {
            let own = reported(view, given, to, paper, whole)?;
            return Ok(Answer::Open(Box::new(own)));
        }
    }
    let mut open = source(given, &found.to, &found.found, whole.is_some());
    open.item["updated_at"] = rfc3339(found.at).into();
    Ok(Answer::Open(Box::new(archived(open, given, &found.to))))
}

/// 旧い参照を、報告として返す。値は、報告の値
fn reported(
    view: &View,
    given: &str,
    to: &Ref,
    found: &Paper,
    whole: Option<&Actors>,
) -> Result<Open, StoreError> {
    let value = view.pointed(to)?;
    let value = value.as_ref().unwrap_or(&found.value);
    let own = paper(given, to, found, value, whole);
    Ok(archived(own, given, to))
}

/// `to` に置き換わった、旧い参照の返事にする
fn archived(mut open: Open, given: &str, to: &Ref) -> Open {
    for name in ["version", "current_version"] {
        open.item[name] = Value::Null;
    }
    open.item["state"] = "archived".into();
    open.item["changed"] = false.into();
    open.item["replaced_by"] = to.to_string().into();
    open.told = given.into();
    open
}

/// `whole` があれば、全体を付ける
fn answer(
    view: &View,
    given: &str,
    own: &Ref,
    whole: Option<&Actors>,
    file: &ValueFile,
    papers: &Papers,
    table: Option<&Table>,
) -> Result<Answer, StoreError> {
    let closed = |status, note: &str| {
        let note = (!note.is_empty()).then(|| note.into());
        Ok(Answer::Closed(status, note))
    };
    let answered = |found| {
        Ok(match found {
            Found::Shown(own) => Answer::Open(Box::new(own)),
            Found::Withheld => Answer::Closed("withheld", None),
            Found::Pending => Answer::Closed("unavailable", Some(crate::call::PENDING.into())),
            Found::Missing => Answer::Closed("not_found", None),
            Found::Lost(now) => {
                let note = format!("控えから戻したときに失われた。今の版は第{now}版");
                Answer::Closed("lost", Some(note))
            }
        })
    };
    match own {
        Ref::Object {
            kind: Target::KbpEntry,
            id,
            version: None,
            ..
        } => {
            let bare = file.is_missing();
            answered(view.entry(*id)?.map(|own| entry(given, &own, whole, bare)))
        }
        Ref::Object {
            kind: Target::KbpSource,
            id,
            version,
            ..
        } => answered(view.source(*id, *version)?.map(|found| {
            let mut open = source(given, &opened(own, found.obj), &found, whole.is_some());
            // 写しの日時は、最後の記録のもの
            if found.own.class == Class::Archive
                && let Some(copied) = table.and_then(|own| own.copied(*id))
            {
                open.item["updated_at"] = rfc3339(copied.last_at).into();
            }
            open
        })),
        Ref::Object {
            kind: Target::KbpKnowledge,
            id,
            version,
            ..
        } => {
            let bare = file.is_missing();
            let shown =
                |found: Known| knowledge(given, &opened(own, found.obj), &found, whole, bare);
            answered(view.knowledge(*id, *version)?.map(shown))
        }
        Ref::Object {
            kind: Target::KbpProposal,
            id,
            version,
            ..
        } => {
            let shown = |found: &Proposed| proposal(given, &opened(own, found.obj), found);
            answered(match whole {
                None => view.proposal(*id, *version)?.map(|found| shown(&found)),
                Some(actors) => {
                    let found = plan::read(view, actors, file, *id, *version)?;
                    found.map(|plan| {
                        let mut own = shown(&plan.head);
                        own.ai.clone_from(&plan.told[0].1);
                        own.plan = Some(plan);
                        own
                    })
                }
            })
        }
        own if own.is_foreign() => closed("foreign", ""),
        // 読んだ後に、登録が変わっていることもある
        own if own.is_git() && view.hides(own)? => closed("withheld", ""),
        own if own.is_git() => match papers.of(own) {
            Some(Ok(found)) => {
                let value = view.pointed(own)?;
                let value = value.as_ref().unwrap_or(&found.value);
                let open = paper(given, own, found, value, whole);
                Ok(Answer::Open(Box::new(open)))
            }
            Some(Err(Closed::Withheld)) => closed("withheld", ""),
            Some(Err(Closed::Unregistered)) => closed("not_found", reading::UNREGISTERED),
            Some(Err(Closed::Ambiguous)) => closed("not_found", Reason::AmbiguousCommit.message()),
            Some(Err(Closed::Unread(why))) => closed("unavailable", why),
            Some(Err(Closed::Missing)) | None => closed("not_found", ""),
        },
        _ => closed("not_found", ""),
    }
}

fn items(call: &Call, whole: bool) -> Result<Reply, Refusal> {
    let (given, refs) = targets(call)?;
    let (store, actors, reader) = call.opened()?;
    let whole = whole.then_some(&actors);
    let file = ValueFile::read(&reader);
    // 変更案の全体では、挙げた文書を確かめた結果も返す
    let proposals = refs.iter().filter_map(|own| match own {
        Ref::Object {
            kind: Target::KbpProposal,
            id,
            version,
            ..
        } if whole.is_some() => Some((*id, *version)),
        _ => None,
    });
    let cited = store.view(&reader, |view| {
        let all = proposals.map(|own| view.outside(own.0, own.1));
        all.collect::<Result<Vec<_>, _>>()
    })?;
    let (cited, records): (Vec<_>, Vec<_>) = cited.into_iter().unzip();
    let looked = Looked {
        git: look(call, &store, &reader, &cited.concat(), true)?,
        records: call.records(&store, &records.concat())?,
    };
    let asked = refs.iter().filter(|own| own.is_git());
    let asked: Vec<_> = asked.map(|own| (own.clone(), true)).collect();
    // 旧い参照と、写しの日時を引くのに要るときだけ読む
    let copies = |own: &Ref| {
        let source = matches!(
            own,
            Ref::Object {
                kind: Target::KbpSource,
                ..
            }
        );
        source || own.is_old()
    };
    let table = match refs.iter().any(copies) {
        true => Some(Table::load(&store, &reader)?),
        false => None,
    };
    let former = refs.iter().map(|own| {
        let table = table.as_ref().filter(|_| own.is_old());
        table.map(|table| table.find(own)).transpose()
    });
    let former: Vec<Option<Old>> = former.collect::<Result<_, _>>()?;
    let mut asked = asked;
    let reports = former.iter().flat_map(|own| match own {
        Some(Old::Found(own)) => own.reports.clone(),
        Some(Old::Report(to, _)) => vec![to.clone()],
        _ => Vec::new(),
    });
    asked.extend(reports.map(|own| (own, true)));
    // 今も読めるかを示すので、索引だけでは答えない
    let papers = reading::read(call, &store, &reader, &asked, true)?;
    let mut answers = store.view_with(&reader, &looked, |view| {
        let all = given.iter().zip(&refs).zip(&former);
        let all = all.map(|((given, own), old)| match old {
            Some(old) => moved(view, given, old, whole, &papers),
            None => answer(view, given, own, whole, &file, &papers, table.as_ref()),
        });
        all.collect::<Result<Vec<_>, _>>()
    })?;
    let mut warnings = Vec::new();
    for (given, own) in given.iter().zip(&former) {
        if let Some(Old::Found(own)) = own
            && let Some(message) = &own.passed
        {
            warnings.push(json!({"code": "not_in_archive", "message": message, "ref": given}));
        }
    }
    let shown = answers.iter().flat_map(|own| {
        let (open, apart) = match own {
            Answer::Open(own) => (Some(own.all_told()), None),
            Answer::Apart(all) => (None, Some(all)),
            Answer::Closed(..) => (None, None),
        };
        let apart = apart.into_iter().flatten();
        let apart = apart.map(|(name, ai)| (&**name, ai));
        open.into_iter().flatten().chain(apart)
    });
    if !file.tell(shown, &mut warnings) {
        for own in &mut answers {
            let closes = match own {
                Answer::Open(own) => own.all_told().any(|own| limited(own.1)),
                Answer::Apart(all) => all.iter().any(|own| limited(&own.1)),
                Answer::Closed(..) => false,
            };
            if closes {
                *own = Answer::Closed("unavailable", None);
            }
        }
    }
    let mut omitted = 0;
    for own in &mut answers {
        if let Answer::Open(own) = own
            && let Some(plan) = own.plan.take()
        {
            let mut part = Reply {
                warnings: std::mem::take(&mut warnings),
                ..Reply::new(plan.data)
            };
            with_similar(call, &mut part, &reader, Some(plan.near));
            // 伏せた項目の名前は、件の直下だけに示す
            let data = part.data.as_object_mut();
            if let Some(hidden) = data.and_then(|own| own.remove("hidden")) {
                own.item["hidden"] = hidden;
            }
            (own.item["detail"], warnings) = (part.data, part.warnings);
            omitted += plan.withheld;
        }
    }
    let withheld = answers
        .iter()
        .filter(|own| matches!(own, Answer::Closed("withheld", _)));
    let withheld = withheld.count() + omitted;
    let items = given
        .iter()
        .zip(answers)
        .map(|(given, answer)| match answer {
            Answer::Open(own) => own.item,
            Answer::Apart(all) => {
                let names: Vec<&str> = all.iter().map(|own| &*own.0).collect();
                let mut note = "二つ以上に当たるので、選べない".to_string();
                if !names.is_empty() {
                    note = format!("{note}：{}", names.join("、"));
                }
                json!({"ref": given, "status": "unavailable", "note": note})
            }
            Answer::Closed(status, None) => json!({"ref": given, "status": status}),
            Answer::Closed(status, note) => {
                json!({"ref": given, "status": status, "note": note})
            }
        });
    Ok(Reply {
        warnings,
        withheld,
        ..Reply::new(json!({"items": items.collect::<Vec<_>>()}))
    })
}

/// `bare` は、会話の値のファイルがないか
fn entry(given: &str, own: &Entry, whole: Option<&Actors>, bare: bool) -> Open {
    let mut hiding = Hiding::new(&own.value.ai, bare);
    let at = rfc3339(own.at);
    let mut item = json!({
        "ref": given, "status": "ok", "title": title(&own.body), "summary": null,
        "state": own.state.name(), "version": null, "current_version": null, "changed": false,
        "rev": own.rev, "replaced_by": null, "updated_at": rfc3339(own.changed), "ai": ai_json(&own.value.ai),
        "external": own.value.external.name(),
    });
    if let Some(actors) = whole {
        let hidden = &mut hiding.hidden;
        let refs = hidden.many("refs", own.refs.iter().map(Option::as_ref));
        let refs: Vec<_> = refs.iter().map(ToString::to_string).collect();
        let source = hidden.one("source", &own.source);
        let by = own.by.map(|by| writer(by, actors));
        if by.is_none() {
            hidden.add("created_by");
        }
        item["detail"] = json!({
            "body": own.body, "refs": refs, "source": source,
            "created_by": by, "created_at": at, "used_in": hidden.one("used_in", &own.used_in),
            "dropped_reason": hiding.text("dropped_reason".into(), &own.dropped),
        });
    }
    hiding.hidden.put(&mut item);
    Open {
        ai: hiding.ai,
        told: given.into(),
        item,
        plan: None,
    }
}

/// `bare` は、[`entry`] と同じ
fn knowledge(given: &str, told: &Ref, found: &Known, whole: Option<&Actors>, bare: bool) -> Open {
    let mut hiding = Hiding::new(&found.value.ai, bare);
    let (own, value, version) = (&found.own, &found.value, found.obj.part());
    let mut item = json!({
        "ref": given, "status": "ok", "title": own.title, "summary": own.summary,
        "state": found.state.name(), "version": version, "current_version": found.newest,
        "changed": version != Some(found.newest), "rev": found.rev,
        "replaced_by": hiding.hidden.one("replaced_by", &found.replaced_by),
        "updated_at": rfc3339(found.at), "ai": ai_json(&value.ai),
        "external": value.external.name(),
    });
    if let Some(actors) = whole {
        let relations = found.relations.iter();
        let relations = relations.map(|(kind, to)| Some(relation(*kind, to.as_ref()?)));
        let relations = hiding.hidden.many("relations", relations);
        let proofs = found.proofs.iter();
        let proofs = proofs.map(|(role, count)| (role.name().to_owned(), (*count).into()));
        let text = |own: &Option<String>| own.clone().unwrap_or_default();
        item["detail"] = json!({
            "kind": own.sort.name(), "applies_when": text(&own.applies_when),
            "not_when": text(&own.not_when), "env_note": text(&own.env_note),
            "exceptions": own.exceptions, "checked_scope": own.checked_scope, "body": own.body,
            "works": own.works.iter().map(|own| own.name()).collect::<Vec<_>>(),
            "topics": own.topics, "cues": own.cues, "support": own.support.name(),
            "impact": own.impact.name(), "marks": marks(found), "relations": relations,
            "evidence_counts": Value::Object(proofs.collect()),
            "created_by": writer(found.by, actors), "created_at": rfc3339(found.created),
        });
        // 件数も示さないように、伏せる文の例は、並びから省く
        let mut examples = Vec::new();
        for own in &found.examples {
            let text = own
                .as_ref()
                .map(|own| (own.own.text.clone(), own.value.ai.clone()));
            let text = hiding.text("examples".into(), &Some(text));
            if let (Some(own), false) = (own, text.is_null()) {
                let id = own.own.id.to_string();
                examples.push(json!({"id": id, "kind": own.own.side.name(), "text": text}));
            }
        }
        if !examples.is_empty() {
            item["detail"]["examples"] = examples.into();
        }
        let notes = found.marks.iter().enumerate().map(|(at, own)| {
            let reason = hiding.text(format!("mark_notes.{at}.reason"), &own.reason);
            json!({"kind": own.kind.name(), "reason": reason, "by": own.by.map(|own| writer(own, actors)),
                   "at": rfc3339(own.at)})
        });
        let notes: Vec<_> = notes.collect();
        if !notes.is_empty() {
            item["detail"]["mark_notes"] = notes.into();
        }
    }
    hiding.hidden.put(&mut item);
    Open {
        ai: hiding.ai,
        told: told.to_string(),
        item,
        plan: None,
    }
}

pub fn relation(kind: Relation, to: &Shown) -> Value {
    json!({"kind": kind.name(), "ref": to.to_string()})
}

/// 消していない印の種類を、重ねずに
pub fn marks(found: &Known) -> Vec<&'static str> {
    let all: BTreeSet<_> = found.marks.iter().map(|own| own.kind).collect();
    all.into_iter().map(|own| own.name()).collect()
}

fn proposal(given: &str, told: &Ref, own: &Proposed) -> Open {
    let (version, value) = (own.obj.part(), &own.value);
    let item = json!({
        "ref": given, "status": "ok", "title": own.title, "summary": own.about,
        "state": own.state.name(), "version": version, "current_version": own.newest,
        "changed": version != Some(own.newest), "rev": own.rev, "replaced_by": null,
        "updated_at": rfc3339(own.at), "ai": ai_json(&value.ai), "external": value.external.name(),
    });
    Open {
        ai: value.ai.clone(),
        told: told.to_string(),
        item,
        plan: None,
    }
}

/// 書いた人の参照
pub fn writer(by: By, actors: &Actors) -> String {
    match by {
        By::Name(id) => actor(actors, id),
        by => by_ref(by, None),
    }
}

/// 取り込み元の文書か、コミットの全体。`updated_at` は、索引が最後に読んだコミットの日時
/// `value` は、今の登録で決まる値
fn paper(given: &str, to: &Ref, found: &Paper, value: &Scope, whole: Option<&Actors>) -> Open {
    let commit = Ref::parse(&found.name);
    let told = match commit {
        Some(Ref::Git { commit, .. }) => to.with_commit(&commit).to_string(),
        _ => given.into(),
    };
    let summary = Some(&found.summary).filter(|own| !own.is_empty());
    let mut item = json!({
        "ref": given, "status": "ok", "title": short(&found.title), "summary": summary,
        "state": "available", "version": null, "current_version": null,
        "changed": found.newer.is_some(), "rev": null, "replaced_by": null,
        "updated_at": rfc3339(found.at), "ai": ai_json(&value.ai),
        "external": value.external.name(),
    });
    match &found.newer {
        None => {}
        Some(Some(newer)) => item["note"] = format!("今の版は {newer}").into(),
        Some(None) => item["note"] = "今の枝にはない".into(),
    }
    if whole.is_some() {
        // 本文は大きいことがあるので、`open` で段ごとに返す
        let class = found.class.map(|own| own.name());
        item["detail"] = json!({"collection": found.collection, "class": class});
    }
    Open {
        ai: value.ai.clone(),
        told,
        item,
        plan: None,
    }
}

/// `updated_at` は、今の版を書いた日時
fn source(given: &str, told: &Ref, found: &Sourced, whole: bool) -> Open {
    let (own, value, newest) = (&found.own, &found.value, found.newest);
    let version = found.obj.part();
    let mut item = json!({
        "ref": given, "status": "ok", "title": own.title, "summary": own.summary,
        "state": "available", "version": version, "current_version": newest,
        "changed": version != Some(newest), "rev": null, "replaced_by": null,
        "updated_at": rfc3339(found.at), "ai": ai_json(&value.ai), "external": value.external.name(),
    });
    if whole {
        let toc = own.toc.iter();
        let toc = toc.map(|[heading, place]| json!({"heading": heading, "place": place}));
        let files = own.files.iter();
        let files =
            files.map(|own| json!({"name": own.name, "sha256": own.sha256, "bytes": own.bytes}));
        item["detail"] = json!({
            "class": own.class.name(), "place": own.place, "caution": own.caution,
            "terms": own.terms, "own": own.own, "version_check": own.version_check,
            "toc": toc.collect::<Vec<_>>(), "files": files.collect::<Vec<_>>(),
        });
    }
    Open {
        ai: value.ai.clone(),
        told: told.to_string(),
        item,
        plan: None,
    }
}

pub fn links(call: &Call) -> Result<Reply, Refusal> {
    let (given, refs) = targets(call)?;
    let [same_version, all] = ["same_version", "show_restricted"].map(|own| call.args.has(own));
    let (store, _, reader) = call.opened()?;
    let found = store.view(&reader, |view| {
        let mut closed = Vec::new();
        for (given, own) in given.iter().zip(&refs) {
            if view.hides(own)? {
                closed.push(given.clone());
            }
        }
        if !closed.is_empty() {
            return Ok(Err(closed));
        }
        let all = refs.iter().map(|own| view.linked(own, same_version));
        all.collect::<Result<Vec<_>, _>>().map(Ok)
    })?;
    // 件数だけでも、使われているかが分かるので、渡されたものの一つでも送れなければ、全体を断る
    let found = found.map_err(|refs| Refusal {
        refs,
        ..Reason::RefWithheld.into()
    })?;
    let file = ValueFile::read(&reader);
    // 参照ごとに、返すものと、題を出さずに分けるもの
    let split = |apart: &dyn Fn(&Ai) -> bool| -> Vec<(Vec<&Linked>, Vec<&Linked>)> {
        let rows = found.iter().map(|(rows, _)| rows);
        rows.map(|rows| rows.iter().partition(|own| !apart(&own.value.ai)))
            .collect()
    };
    let mut parts = split(&|ai| file.sets_apart(ai, all));
    let shown: Vec<_> = parts.iter().flat_map(|(own, _)| own).collect();
    let names: Vec<String> = shown.iter().map(|own| own.obj.to_string()).collect();
    let shown = names
        .iter()
        .zip(&shown)
        .map(|(name, own)| (&**name, &own.value.ai));
    let mut warnings = Vec::new();
    if !file.tell(shown, &mut warnings) {
        parts = split(&|ai| limited(ai) || file.sets_apart(ai, all));
    }
    // 知識の版を元に挙げても、根拠の指す先の不可は引き継がれない。指す先も、別に知らせる
    let stricter = parts.iter().flat_map(|(own, _)| own);
    let stricter: Vec<_> = stricter
        .filter_map(|own| Some((own.to.to_string(), &own.stricter.as_ref()?.ai)))
        .collect();
    let stricter = stricter.iter().map(|(to, ai)| (&**to, *ai));
    file.cite(stricter, &mut warnings);
    let results = given.iter().zip(&parts).map(|(own, (items, apart))| {
        let items = items.iter().map(|own| {
            json!({"ref": own.obj.to_string(), "role": own.role, "title": own.title,
                   "state": own.state.name(), "to": own.to.to_string(), "match": own.how.name(),
                   "other_version": own.other_version, "impact": own.impact.map(|own| own.name()),
                   "excerpt_bytes": own.excerpt,
                   "ai": ai_json(&own.value.ai), "external": own.value.external.name()})
        });
        let mut apart: Vec<_> = apart.iter().map(|own| (own.obj, &own.value.ai)).collect();
        apart.sort();
        apart.dedup();
        let apart = apart.iter().map(|(own, ai)| json!({"ref": own.to_string(), "ai": ai_json(ai)}));
        json!({"ref": own, "items": items.collect::<Vec<_>>(), "restricted": apart.collect::<Vec<_>>()})
    });
    Ok(Reply {
        warnings,
        withheld: found.iter().map(|(_, withheld)| withheld).sum(),
        ..Reply::new(json!({"results": results.collect::<Vec<_>>()}))
    })
}
