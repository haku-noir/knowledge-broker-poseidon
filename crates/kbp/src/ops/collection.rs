//! 取り込み元の登録、変更、取り外し、一覧。

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use kbp_rules::change::{Outcome, Request};
use kbp_rules::collection::{self, Class, Collection, Edit, Looked, Rule, Settings, first_rules};
use kbp_rules::ids::Ulid;
use kbp_rules::reason::{Reason, Reject};
use kbp_rules::refs::Repo;
use kbp_rules::scope::Wanted;
use kbp_rules::visibility::{External, Reader, Scope};
use kbp_store::{Done, Now, Store, settings};
use serde_json::{Value, json};

use crate::call::Call;
use crate::git::{Git, Unread};
use crate::input::{self, Fields};
use crate::ops::page::valued;
use crate::ops::sync;
use crate::ops::written::written;
use crate::place::places;
use crate::refusal::Refusal;
use crate::reply::{Reply, ai_json};
use crate::stamp::NewIds;

/// 取り込み元の名前の、引数の呼び名
pub const NAMED: &str = "collection";
/// 省いたときの枝
const BRANCH: &str = "main";
/// リポジトリを一つ調べる時間の上限
pub const WAIT: Duration = Duration::from_secs(300);

impl From<Unread> for Reason {
    fn from(own: Unread) -> Self {
        match own {
            Unread::NoGit => Self::GitMissing,
            Unread::NotRepository => Self::NotRepository,
            Unread::NoCommit => Self::NoCommit,
            Unread::NoBranch => Self::NoBranch,
            Unread::ManyRoots => Self::ManyRoots,
            Unread::Shallow => Self::ShallowClone,
            Unread::TimedOut => Self::GitTimedOut,
            Unread::Broken => Self::GitBroken,
        }
    }
}

pub fn add(call: &Call) -> Result<Reply, Refusal> {
    let mut fields = call.fields()?;
    fields.alone(Reason::NeedsPerson)?;
    let input = fields.value();
    let (own, repo) = (edited(&mut fields)?, assigned(&mut fields)?);
    fields.finish()?;
    let lacking = |field, hint: &'static str| Refusal {
        missing: vec![(field, hint.into())],
        ..Refusal::invalid("取り込み元の項目が足りない")
    };
    let ai = own.scope.ai.ok_or(Reason::ScopeNotGiven)?;
    let first = own.rules.is_none();
    let new = Settings {
        name: own
            .name
            .ok_or_else(|| lacking("name", "ほかと重ならない名前"))?,
        place: own
            .place
            .ok_or_else(|| lacking("place", "リポジトリの根元の絶対パス"))?,
        branch: own.branch.unwrap_or_else(|| BRANCH.into()),
        scope: Scope {
            ai,
            external: own.scope.external.unwrap_or(External::None),
        },
        rules: own.rules.unwrap_or_else(first_rules),
    };
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    let looked = look(call, (&store, &request), &new, repo)?;
    let mut reply = change(&store, &request, &input, |ids, now, all| {
        collection::add(ids, &request, &now.caller, all, &new, &looked)
    })
    .map_err(|own| match (own.reason, &looked.repo) {
        (Some(Reason::AlreadyCollected), Ok(repo)) => already(&store, repo, own),
        _ => own,
    })?;
    reply.data["items"][0]["first_rules"] = first.into();
    Ok(reply)
}

/// もう登録してある名前を、文に足す。ここまで来るのは、人だけ
fn already(store: &Store, repo: &Repo, mut own: Refusal) -> Refusal {
    let all = store.collections().unwrap_or_default();
    if let Some(found) = all.iter().find(|own| own.active && own.repo == *repo) {
        own.message += &format!("。登録してある名前は「{}」", found.settings.name);
    }
    own
}

pub fn edit(call: &Call) -> Result<Reply, Refusal> {
    let mut fields = call.fields()?;
    fields.alone(Reason::NeedsPerson)?;
    let input = json!([call.args.value(NAMED), fields.value()]);
    let (own, repo) = (edited(&mut fields)?, assigned(&mut fields)?);
    fields.finish()?;
    if repo.is_some() && own.place.is_none() && own.branch.is_none() {
        let message = "repo_id は、place か branch を変えるときにだけ渡す";
        return Err(Refusal::invalid(message));
    }
    let name = named(call)?;
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    let all = store.collections()?;
    let now = all
        .iter()
        .find(|own| own.active && own.settings.name == name);
    let looked = now.and_then(|now| {
        let (now, new) = (&now.settings, own.on(&now.settings));
        let moved = (&new.place, &new.branch) != (&now.place, &now.branch);
        moved.then(|| look(call, (&store, &request), &new, repo))
    });
    let looked = looked.transpose()?;
    change(&store, &request, &input, |ids, now, all| {
        collection::edit(ids, &request, &now.caller, all, name, &own, looked.as_ref())
    })
}

pub fn remove(call: &Call) -> Result<Reply, Refusal> {
    let mut fields = call.fields()?;
    fields.alone(Reason::NeedsPerson)?;
    fields.finish()?;
    let name = named(call)?;
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    change(&store, &request, &json!([name]), |ids, now, all| {
        collection::remove(ids, &now.caller, all, name)
    })
}

pub fn freeze(call: &Call) -> Result<Reply, Refusal> {
    let mut fields = call.fields()?;
    fields.alone(Reason::NeedsPerson)?;
    let undo = fields.read("undo", Value::as_bool)? == Some(true);
    fields.finish()?;
    let name = named(call)?;
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    change(&store, &request, &json!([name, undo]), |ids, now, all| {
        collection::freeze(ids, &now.caller, all, name, undo)
    })
}

pub fn list(call: &Call) -> Result<Reply, Refusal> {
    let (store, _, reader) = call.opened()?;
    let all = store.collections()?;
    let (indexed, warnings) = match store.indexed() {
        Ok(own) => (own, Vec::new()),
        // 登録は、索引が使えなくても示す
        Err(error) => {
            let message = format!("{error}。最後に読めたコミットを示せない");
            let told = json!({"code": "index_unavailable", "message": message, "next": ["sync"]});
            (BTreeMap::new(), vec![told])
        }
    };
    let all = all.iter().filter(|own| own.active);
    let all = all.filter(|own| own.settings.is_known_to(&reader));
    let all = all.map(|own| {
        let mut out = shown(own, &reader);
        let named = own.settings.is_open_to(&reader);
        let more = sync::state(indexed.get(&own.id), named);
        out.as_object_mut()
            .into_iter()
            .for_each(|own| own.extend(more.clone()));
        valued(out, &reader, &own.settings.known())
    });
    Ok(Reply {
        warnings,
        ..Reply::new(json!({"items": all.collect::<Vec<_>>()}))
    })
}

fn named(call: &Call) -> Result<&str, Refusal> {
    let name = call.args.value(NAMED);
    name.ok_or_else(|| Refusal::invalid("取り込み元の名前がない"))
}

/// 登録と変更で、共に渡せる項目
fn edited(fields: &mut Fields) -> Result<Edit, Refusal> {
    let own = Edit {
        name: fields.text("name")?,
        place: fields.text("place")?,
        branch: fields.text("branch")?,
        scope: wanted(fields)?,
        rules: match fields.read("rules", |own| own.as_array().cloned())? {
            Some(all) => Some(all.into_iter().map(rule).collect::<Result<_, _>>()?),
            None => None,
        },
    };
    match &own.place {
        Some(place) if !Path::new(place).is_absolute() => {
            Err(Refusal::invalid("絶対パスで渡す: place"))
        }
        _ => Ok(own),
    }
}

fn wanted(fields: &mut Fields) -> Result<Wanted, Refusal> {
    Ok(Wanted {
        ai: fields.read("ai", input::ai)?,
        external: fields.read("external", |own| External::from_name(own.as_str()?))?,
    })
}

fn rule(own: Value) -> Result<Rule, Refusal> {
    let bad = || Refusal::invalid("rules には、pattern と class のあるオブジェクトを並べる");
    let Value::Object(own) = own else {
        return Err(bad());
    };
    let mut fields = Fields::new(own);
    let own = Rule {
        pattern: fields.text("pattern")?.ok_or_else(bad)?,
        class: fields
            .read("class", |own| Class::from_name(own.as_str()?))?
            .ok_or_else(bad)?,
        wanted: wanted(&mut fields)?,
    };
    fields.finish()?;
    Ok(own)
}

fn assigned(fields: &mut Fields) -> Result<Option<Repo>, Refusal> {
    fields.read("repo_id", |own| Repo::parse(own.as_str()?))
}

/// 場所と枝を、Gitで調べる。`repo` は、人が割り当てたID。コミットがまだなくても、割り当てれば登録できる
fn look(
    call: &Call,
    (store, request): (&Store, &Request),
    own: &Settings,
    repo: Option<Repo>,
) -> Result<Looked, Refusal> {
    // エージェントが示した場所では、断ると分かっているので、`git` を動かさない
    let caller = store.actors()?;
    let caller = caller.caller(request.given.named()?, request.checked)?;
    caller.person()?;
    let places = places(call.args.value("data"))?;
    let settings = settings(&places.config_dir)?;
    let assigned = repo.is_some();
    let find = || {
        let git = Git::open(&settings, Path::new(&own.place), WAIT)?;
        match (git.tip(&own.branch), repo) {
            (Ok(_) | Err(Unread::NoCommit), Some(repo)) => Ok(repo),
            (tip, _) => {
                let id = git.repository(&tip?.commit)?;
                Repo::parse(id.as_str()).ok_or(Unread::Broken)
            }
        }
    };
    Ok(Looked {
        place: own.place.clone(),
        branch: own.branch.clone(),
        repo: find().map_err(Reason::from),
        assigned,
    })
}

type Decided = Result<(Collection, Outcome), Reject>;

fn change(
    store: &Store,
    request: &Request,
    input: &Value,
    decide: impl FnOnce(&mut dyn FnMut() -> Ulid, &Now, &[Collection]) -> Decided,
) -> Result<Reply, Refusal> {
    let mut ids = NewIds::new(request.at)?;
    let mut made = None;
    let done = store.change(request, input, |now| {
        let (own, outcome) = decide(&mut || ids.next(), now, &now.collections()?)?;
        made = Some(own);
        Ok::<_, kbp_store::ChangeError>(outcome)
    })?;
    let (Done::Applied(own) | Done::Replayed(own)) = &done;
    // 送り直しでは、その操作が書いた版を示す（KBP-5）。消した文字は、消したまま。試すだけのときは、まだ保存していない
    let saved = store.collections_written_by(request.op)?;
    let item = own.items.iter().find_map(|item| {
        let same = |own: &&Collection| own.id == item.obj.id();
        let now = made.as_ref().or(saved.iter().find(same))?;
        let mut out = shown(now, &request.given.named().ok()?.reader);
        let state = if now.active { "active" } else { "removed" };
        let head = json!({"ref": format!("collection:{}", now.settings.name), "state": state,
                          "version": null, "rev": null, "made": item.made});
        out.as_object_mut()?.extend(head.as_object()?.clone());
        Some(out)
    });
    let item = item.ok_or_else(|| Refusal::new("internal", "変えた取り込み元が分からない"))?;
    // 伏せられて、見直しの印が付いた知識と、尋ねる変更案を続ける
    let mut reply = written(done, |_, _, _| false);
    reply.data["items"][0] = item;
    Ok(reply)
}

/// 場所はこのPCだけのもので、値と型からは、送れないものがあることが分かる。どちらも、人にだけ示す（KBP-11）
fn shown(own: &Collection, reader: &Reader) -> Value {
    let settings = &own.settings;
    let classes: Vec<_> = settings.classes().into_iter().map(Class::name).collect();
    let classes = settings.is_open_to(reader).then_some(classes);
    let mut out = json!({"name": settings.name, "form": "git", "branch": settings.branch,
                         "classes": classes, "frozen": own.frozen});
    if *reader == Reader::Human {
        let rules = settings.rules.iter().map(|own| {
            json!({"pattern": own.pattern, "class": own.class.name(),
                   "ai": own.wanted.ai.as_ref().map(ai_json),
                   "external": own.wanted.external.map(External::name)})
        });
        out["place"] = settings.place.clone().into();
        out["repo_id"] = own.repo.as_str().into();
        out["repo_id_assigned"] = own.assigned.into();
        out["ai"] = ai_json(&settings.scope.ai);
        out["external"] = settings.scope.external.name().into();
        out["rules"] = rules.collect();
    }
    out
}
