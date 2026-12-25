//! 変更案の全体（`proposal show` と `show`）。変更の前と後、根拠、検査の結果、判断の記録を返す。

use kbp_rules::actors::Actors;
use kbp_rules::ids::Ulid;
use kbp_rules::matching::Axis;
use kbp_rules::proposal::{Action, Edit};
use kbp_rules::reason::Reason;
use kbp_rules::refs::{Ref, Target};
use kbp_rules::review::Act;
use kbp_rules::visibility::Ai;
use kbp_store::{Apart, Found, Looked, Plan, Proposed, Shown, Similar, StoreError, View};
use serde_json::{Map, Value, json};

use crate::call::Call;
use crate::diff::unified;
use crate::documents::look;
use crate::input;
use crate::ops::page::Hidden;
use crate::ops::proposal::{checks, fill, similar, told, with_similar};
use crate::ops::read::{relation, writer};
use crate::proposal_file;
use crate::refusal::Refusal;
use crate::reply::{Reply, ai_json};
use crate::stamp::rfc3339;
use crate::value_file::{ValueFile, limited};

/// 開く変更案の、引数の呼び名
pub const SHOWN: &str = "proposal";

pub struct Whole {
    pub head: Proposed,
    pub data: Value,
    /// 会話の値のファイルに書く、参照と値。初めは変更案で、値には、返した理由などの値も合わせる
    pub told: Vec<(String, Ai)>,
    /// 送れずに省いた根拠の件数
    pub withheld: usize,
    pub near: Vec<Similar>,
}

pub fn show(call: &Call) -> Result<Reply, Refusal> {
    let given = call.args.value(SHOWN).unwrap_or_default();
    let Some(Ref::Object {
        kind: Target::KbpProposal,
        id,
        version,
        spot: None,
    }) = input::refs("引数", &[given.into()])?.pop()
    else {
        let message = "変更案は、kbp:proposal/<ID> か kbp:proposal/<ID>@<版> で指す";
        return Err(Refusal::invalid(message));
    };
    let (store, actors, reader) = call.opened()?;
    let file = ValueFile::read(&reader);
    let (refs, records) = store.view(&reader, |view| view.outside(id, version))?;
    let looked = Looked {
        git: look(call, &store, &reader, &refs, true)?,
        records: call.records(&store, &records)?,
    };
    let found = store.view_with(&reader, &looked, |view| {
        read(view, &actors, &file, id, version)
    })?;
    let own = match found {
        Found::Shown(own) => own,
        Found::Withheld => return Err(Reason::RefWithheld.into()),
        Found::Missing => return Err(Reason::NoProposal.into()),
        Found::Lost(_) => return Err(Reason::RefMissing.into()),
    };
    let mut warnings = Vec::new();
    let told = own.told.iter().map(|(name, ai)| (&**name, ai));
    if !file.tell(told, &mut warnings) && own.told.iter().any(|own| limited(&own.1)) {
        let message = "会話の値のファイルに書き足せないので、制限のある変更案は返さない";
        return Err(Refusal::new("unavailable", message));
    }
    let mut reply = Reply {
        warnings,
        withheld: own.withheld,
        ..Reply::new(own.data)
    };
    with_similar(call, &mut reply, &reader, Some(own.near));
    Ok(reply)
}

pub fn read(
    view: &View,
    actors: &Actors,
    file: &ValueFile,
    id: Ulid,
    version: Option<u64>,
) -> Result<Found<Whole>, StoreError> {
    let found = view.plan(id, version, true)?;
    let near = match &found {
        // 終わった変更案では探さない。採用でできた知識そのものが、似たものになる
        Found::Shown(own) if own.examined.is_some() => similar(view, &own.own, &[])?,
        _ => None,
    };
    let near = near.unwrap_or_default();
    Ok(found.map(|own| whole(own, actors, file.is_missing(), near)))
}

/// 送れない文章を伏せて、項目の名前を残す
pub struct Hiding {
    /// 変更案の値に、返した文章の値を合わせたもの
    pub ai: Ai,
    /// 会話の値のファイルがないか。変更案を元に挙げるだけでは、文章の不可を引き継げないので、変更案より
    /// 厳しいものを伏せる
    bare: bool,
    pub hidden: Hidden,
    /// 返した根拠の、指す先と値
    told: Vec<(String, Ai)>,
}

impl Hiding {
    pub fn new(ai: &Ai, bare: bool) -> Self {
        Self {
            ai: ai.clone(),
            bare,
            hidden: Hidden::default(),
            told: Vec::new(),
        }
    }

    pub fn text(&mut self, name: String, own: &Apart) -> Value {
        match own {
            None => return Value::Null,
            Some(Some((body, ai))) => {
                let both = self.ai.combine(ai);
                if !self.bare || both == self.ai {
                    self.ai = both;
                    return json!(body);
                }
            }
            Some(None) => {}
        }
        self.hidden.add(name);
        Value::Null
    }
}

/// `bare` は、[`Hiding`] と同じ
pub fn whole(own: Plan, actors: &Actors, bare: bool, near: Vec<Similar>) -> Whole {
    let masked = ["needed", "why"].into_iter().filter(|_| own.masked);
    let mut hiding = Hiding::new(&own.head.value.ai, bare);
    masked.for_each(|name| hiding.hidden.add(name));
    let mut evidence = Vec::new();
    for (at, own) in own.evidence.iter().enumerate() {
        hiding.told.push((own.to.to_string(), own.ai.clone()));
        let mut text = |name, own| hiding.text(format!("evidence.{at}.{name}"), own);
        evidence.push(json!({
            "id": own.id.to_string(), "ref": own.to.to_string(), "role": own.role.name(),
            "depth": own.depth.name(), "excerpt": text("excerpt", &own.excerpt),
            "note": text("note", &own.note), "now": own.now, "ai": ai_json(&own.ai),
        }));
    }
    let changes = changes(&own, &mut hiding);
    let mut decisions = Vec::new();
    for (at, own) in own.decisions.iter().enumerate() {
        let proxy = own
            .decided
            .map(|_| match own.review.as_ref().map(|own| own.act) {
                None => "unreviewed",
                Some(Act::Confirm) => "confirmed",
                Some(Act::Cancel) => "rejected",
            });
        let cancel = own.review.as_ref().filter(|own| own.act == Act::Cancel);
        let withdrawn = cancel.map(|own| {
            let by = writer(own.by, actors);
            let reason = hiding.text(format!("decisions.{at}.withdrawn.reason"), &own.reason);
            let name = format!("decisions.{at}.withdrawn.source");
            let source = hiding.hidden.one(name, &own.source);
            json!({"decided_by": by, "recorded_by": by, "channel": own.channel,
                   "source": source, "at": rfc3339(own.at),
                   "op": own.op.to_string(), "reason": reason})
        });
        decisions.push(json!({
            "result": own.result.name(), "decided_by": writer(own.decided.unwrap_or(own.by), actors),
            "recorded_by": writer(own.by, actors),
            "channel": own.channel,
            "source": hiding.hidden.one(format!("decisions.{at}.source"), &own.source),
            "at": rfc3339(own.at), "op": own.op.to_string(), "withdrawn": withdrawn, "proxy": proxy,
            "reason": hiding.text(format!("decisions.{at}.reason"), &own.reason),
            "by_author": own.by_author, "record": own.id.to_string(),
        }));
    }
    // 終わった変更案は、知識が先へ進んでも、直すことはない
    let behind = |base| own.examined.is_some() && own.current != base;
    let hidden = &mut hiding.hidden;
    let target = match hidden.one("target", &own.head.target) {
        Value::Null => Value::Null,
        to => {
            let base = own.own.target.and_then(|own| own.part());
            json!({"ref": to, "base_version": base, "current_version": own.current,
                   "stale": behind(base)})
        }
    };
    let basis = hidden.many("basis", own.basis.iter().map(Option::as_ref));
    let basis = basis.iter();
    let basis = basis.map(|(to, ai)| json!({"ref": to.to_string(), "ai": ai_json(ai)}));
    let replaces = hidden.many("replaces", own.replaces.iter().map(Option::as_ref));
    let replaces = replaces.iter().map(ToString::to_string);
    let checks = checks(own.examined.as_ref());
    hiding.told.extend(told(own.examined.as_ref()));
    let authors = own.authors.iter().map(|by| writer(*by, actors));
    let head = own.head;
    let mut data = json!({
        "ref": head.obj.to_string(), "state": head.state.name(), "rev": head.rev,
        "version": head.obj.part(), "title": head.title, "summary": head.about,
        "action": head.action.name(), "needed": own.needed.name(),
        "why": own.why.map(|own| own.name()), "target": target,
        "replaces": replaces.collect::<Vec<_>>(), "changes": changes, "reason": own.own.reason,
        "authors": authors.collect::<Vec<_>>(), "evidence": evidence,
        "basis": basis.collect::<Vec<_>>(), "checks": checks["checks"],
        "not_checked": checks["not_checked"], "not_checked_at": checks["not_checked_at"],
        "decisions": decisions, "ai": ai_json(&head.value.ai), "external": head.value.external.name(),
    });
    if head.action == Action::New {
        data["examples"] = json!({"show": own.own.show, "hide": own.own.hide});
    }
    hiding.hidden.put(&mut data);
    let told = [(head.obj.to_string(), hiding.ai)].into_iter();
    Whole {
        data,
        told: told.chain(hiding.told).collect(),
        withheld: own.withheld,
        near,
        head,
    }
}

/// 変わる項目の、前と後。`new` では項目の全部
fn changes(own: &Plan, hiding: &mut Hiding) -> Vec<Value> {
    let (mut before, mut after) = (Map::new(), Map::new());
    let text = |own: Option<&Shown>| own.map(ToString::to_string);
    let shown = |all: &[Option<String>]| all.iter().flatten().cloned().collect::<Vec<_>>();
    // 本文の元の、前と後。伏せたものは `None`
    let (mut was, mut now) = (Vec::new(), Vec::new());
    if let Some(content) = own.own.draft.content() {
        let basis = own.basis[..own.cited].iter();
        now.extend(basis.map(|own| text(own.as_ref().map(|own| &own.0))));
        fill(&mut after, content, &shown(&now));
    }
    if let Some((content, basis)) = &own.base {
        was.extend(basis.iter().map(|own| text(own.as_ref())));
        fill(&mut before, content.clone(), &shown(&was));
    }
    // 前からある同義語は、変更案からは分からないので、足すものだけを並べる
    let words = own.own.words.iter().filter(|own| !own.add.is_empty());
    let words = words.map(|own| json!({"topic": own.topic, "add": own.add}));
    let words: Vec<_> = words.collect();
    if own.own.action == Action::Words {
        let side = |name: &str, all: fn(&Edit) -> &Vec<String>| {
            let own = own.own.edits.iter().filter(|own| !all(own).is_empty());
            let own = own.map(|own| match &own.to {
                Axis::Topic(to) => json!({"topic": to, name: all(own)}),
                Axis::Work(to) => json!({"work": to.name(), name: all(own)}),
            });
            Value::from(own.collect::<Vec<_>>())
        };
        before.insert("words".into(), side("remove", |own| &own.cut));
        after.insert("words".into(), side("add", |own| &own.add));
    } else if !words.is_empty() {
        before.insert("words".into(), json!([]));
        after.insert("words".into(), words.into());
    }
    let mut all: Vec<Value> = Vec::new();
    let put = |all: &mut Vec<Value>, field, before, after| {
        all.push(json!({"field": field, "before": before, "after": after}));
    };
    for (name, _) in proposal_file::names() {
        let old = before.remove(name).unwrap_or_default();
        // 伏せたものだけが変わったときも、変わったことは示す
        let moved = |new: &Value| *new != old || name == "basis" && was != now;
        if let Some(new) = after.remove(name).filter(moved) {
            if name == "basis" {
                let at = all.len();
                hiding.hidden.many(
                    &format!("changes.{at}.before"),
                    was.iter().map(Option::as_ref),
                );
                hiding.hidden.many(
                    &format!("changes.{at}.after"),
                    now.iter().map(Option::as_ref),
                );
            }
            put(&mut all, name, old, new);
        }
    }
    if own.own.action == Action::Retire {
        put(&mut all, "state", json!("current"), json!("retired"));
        if own.replaced_by.is_some() {
            let name = format!("changes.{}.after", all.len());
            let next = hiding.hidden.one(name, &own.replaced_by);
            put(&mut all, "replaced_by", Value::Null, next);
        }
    }
    if let Some((now, then)) = &own.scope {
        if now.ai != then.ai {
            put(&mut all, "ai", ai_json(&now.ai), ai_json(&then.ai));
        }
        if now.external != then.external {
            let names = [now, then].map(|own| json!(own.external.name()));
            let [now, then] = names;
            put(&mut all, "external", now, then);
        }
    }
    for change in &mut all {
        if let (Some(old), Some(new)) = (change["before"].as_str(), change["after"].as_str())
            && (old.contains('\n') || new.contains('\n'))
        {
            change["unified"] = unified(old, new).into();
        }
    }
    // 前には取り消すものと外すもの、後には足すものだけを並べる。改訂で足す根拠は、`evidence` だけに出す
    if !own.cancelled.is_empty() || own.own.action == Action::Link && !own.evidence.is_empty() {
        let mut gone = Vec::new();
        for (at, (id, shown)) in own.cancelled.iter().enumerate() {
            let name = |part| format!("changes.{}.before.{at}.{part}", all.len());
            let Some((to, ai, role, reason)) = shown else {
                let names = ["ref", "role", "reason"].map(name);
                names.into_iter().for_each(|own| hiding.hidden.add(own));
                gone.push(json!({"id": id.to_string(), "ref": null, "role": null, "reason": null}));
                continue;
            };
            hiding.told.push((to.to_string(), ai.clone()));
            let reason = hiding.text(name("reason"), reason);
            gone.push(
                json!({"id": id.to_string(), "ref": to.to_string(), "role": role.name(),
                             "reason": reason}),
            );
        }
        let new = own.evidence.iter().map(|own| {
            json!({"id": own.id.to_string(), "ref": own.to.to_string(), "role": own.role.name(),
                   "depth": own.depth.name()})
        });
        let new: Vec<_> = new.collect();
        all.push(json!({"field": "evidence", "before": gone, "after": new}));
    }
    if own.relations.len() + own.removed.len() > 0 {
        let gone = own.removed.iter().map(|(id, kind, to)| {
            let mut own = relation(*kind, to.as_ref()?);
            own["id"] = id.to_string().into();
            Some(own)
        });
        let new = own.relations.iter();
        let new = new.map(|(kind, to)| Some(relation(*kind, to.as_ref()?)));
        let gone = hiding
            .hidden
            .many(&format!("changes.{}.before", all.len()), gone);
        let new = hiding
            .hidden
            .many(&format!("changes.{}.after", all.len()), new);
        all.push(json!({"field": "relations", "before": gone, "after": new}));
    }
    let new = own.own.examples().into_iter();
    let new = new.flat_map(|(side, all)| all.iter().map(move |own| (side, own)));
    let new = new.map(|(side, own)| json!({"kind": side.name(), "text": own}));
    let new: Vec<_> = new.filter(|_| own.own.action == Action::Link).collect();
    if own.forgotten.len() + new.len() > 0 {
        let gone = own.forgotten.iter().enumerate();
        let gone = gone.map(|(at, (id, side, text))| {
            let text = hiding.text(format!("changes.{}.before.{at}.text", all.len()), text);
            json!({"id": id.to_string(), "kind": side.name(), "text": text})
        });
        let gone: Vec<_> = gone.collect();
        all.push(json!({"field": "examples", "before": gone, "after": new}));
    }
    all
}
