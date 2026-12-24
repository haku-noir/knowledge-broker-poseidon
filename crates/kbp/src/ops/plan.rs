//! 変更案の全体（`proposal show` と `show`）。変更の前と後、根拠、検査の結果、判断の記録を返す。

use kbp_rules::actors::Actors;
use kbp_rules::ids::Ulid;
use kbp_rules::proposal::Action;
use kbp_rules::reason::Reason;
use kbp_rules::refs::{Ref, Target};
use kbp_rules::review::Act;
use kbp_rules::visibility::Ai;
use kbp_store::{Apart, Found, Plan, Proposed, Similar, StoreError, View};
use serde_json::{Map, Value, json};

use crate::call::Call;
use crate::diff::unified;
use crate::input;
use crate::ops::proposal::{checks, fill, similar, with_similar};
use crate::ops::read::writer;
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
    let found = store.view(&reader, |view| read(view, &actors, &file, id, version))?;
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
    let found = view.plan(id, version)?;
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
    pub hidden: Vec<String>,
    /// 返した根拠の、指す先と値
    told: Vec<(String, Ai)>,
}

impl Hiding {
    pub fn new(ai: &Ai, bare: bool) -> Self {
        Self {
            ai: ai.clone(),
            bare,
            hidden: Vec::new(),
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
        self.hidden.push(name);
        Value::Null
    }
}

/// `bare` は、[`Hiding`] と同じ
pub fn whole(own: Plan, actors: &Actors, bare: bool, near: Vec<Similar>) -> Whole {
    let masked = ["needed", "why"].into_iter().filter(|_| own.masked);
    let mut hiding = Hiding::new(&own.head.value.ai, bare);
    hiding.hidden.extend(masked.map(String::from));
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
            json!({"decided_by": by, "recorded_by": by, "channel": own.channel,
                   "source": own.source.as_ref().map(ToString::to_string), "at": rfc3339(own.at),
                   "op": own.op.to_string(), "reason": reason})
        });
        decisions.push(json!({
            "result": own.result.name(), "decided_by": writer(own.decided.unwrap_or(own.by), actors),
            "recorded_by": writer(own.by, actors),
            "channel": own.channel, "source": own.source.as_ref().map(ToString::to_string),
            "at": rfc3339(own.at), "op": own.op.to_string(), "withdrawn": withdrawn, "proxy": proxy,
            "reason": hiding.text(format!("decisions.{at}.reason"), &own.reason),
            "by_author": own.by_author, "record": own.id.to_string(),
        }));
    }
    // 終わった変更案は、知識が先へ進んでも、直すことはない
    let behind = |base| own.examined.is_some() && own.current != base;
    let target = own.own.target.map(|base| {
        json!({"ref": base.to_string(), "base_version": base.part(),
               "current_version": own.current, "stale": behind(base.part())})
    });
    let basis = own.basis.iter();
    let basis = basis.map(|(to, ai)| json!({"ref": to.to_string(), "ai": ai_json(ai)}));
    let checks = checks(own.examined.as_ref());
    let replaces = own.own.replaces.iter().map(ToString::to_string);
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
    if !hiding.hidden.is_empty() {
        data["hidden"] = hiding.hidden.into();
    }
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
    if let Some(content) = own.own.draft.content() {
        let basis = own.basis[..own.cited].iter().map(|own| own.0.to_string());
        fill(&mut after, content, &basis.collect::<Vec<_>>());
    }
    if let Some((content, basis)) = &own.base {
        let basis: Vec<_> = basis.iter().map(ToString::to_string).collect();
        fill(&mut before, content.clone(), &basis);
    }
    let mut all = Vec::new();
    let mut put = |field, before, after| {
        all.push(json!({"field": field, "before": before, "after": after}));
    };
    for (name, _) in proposal_file::names() {
        let old = before.remove(name).unwrap_or_default();
        if let Some(new) = after.remove(name).filter(|new| *new != old) {
            put(name, old, new);
        }
    }
    if own.own.action == Action::Retire {
        put("state", json!("current"), json!("retired"));
        if let Some(next) = own.own.replaced_by {
            put("replaced_by", Value::Null, json!(next.to_string()));
        }
    }
    if let Some((now, then)) = &own.scope {
        if now.ai != then.ai {
            put("ai", ai_json(&now.ai), ai_json(&then.ai));
        }
        if now.external != then.external {
            let names = [now, then].map(|own| json!(own.external.name()));
            let [now, then] = names;
            put("external", now, then);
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
                hiding.hidden.extend(["ref", "role", "reason"].map(name));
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
    if own.own.relations.len() + own.removed.len() > 0 {
        let gone = own.removed.iter().map(|(id, kind, to)| {
            json!({"id": id.to_string(), "kind": kind.name(), "ref": to.to_string()})
        });
        let new = own.own.relations.iter();
        let new = new.map(|(kind, to)| json!({"kind": kind.name(), "ref": to.to_string()}));
        let (gone, new) = (gone.collect::<Vec<_>>(), new.collect::<Vec<_>>());
        all.push(json!({"field": "relations", "before": gone, "after": new}));
    }
    all
}
