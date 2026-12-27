//! 挙げられたGitの文書を、変更の鍵を取る前に確かめる（`docs/detail.md` の7章「知識の元と根拠に使う」）。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Instant;

use kbp_rules::collection::Collection;
use kbp_rules::in_git::{InGit, Sought};
use kbp_rules::quote::Text;
use kbp_rules::reason::{Place, Reason};
use kbp_rules::refs::{Hex, Ref};
use kbp_rules::visibility::Reader;
use kbp_store::{Settings, Store, nfc, settings};
use serde_json::{Value, json};

use crate::call::Call;
use crate::git::{Git, Named, Oid, Unread};
use crate::place::places;
use crate::refusal::Refusal;

/// 確かめる参照の数の上限。これより多ければ、変更は件数で断られる
const MOST: usize = 500;

/// 登録した取り込み元の文書を読む。`reader` に送れないものは読まない。あるかも、かかる時間から分からないようにするため
/// （KBP-11）。`texts` なら、中身も読む
pub fn look(
    call: &Call,
    store: &Store,
    reader: &Reader,
    refs: &[Ref],
    texts: bool,
) -> Result<InGit, Refusal> {
    let mut looked = InGit::default();
    let mut once = BTreeSet::new();
    let refs = refs.iter().filter(|own| matches!(own, Ref::Git { .. }));
    let refs = refs.filter(|own| matches!(own.basis(), Ok(Some(_))));
    let refs = refs.filter(|own| once.insert(own.without_spot().to_string()));
    let refs: Vec<&Ref> = refs.take(MOST).collect();
    if refs.is_empty() {
        return Ok(looked);
    }
    let settings = settings(&places(call.args.value("data"))?.config_dir)?;
    let until = Instant::now() + settings.git_wait;
    for of in store.collections()?.iter().filter(|own| own.active) {
        let sent = |own: &&Ref| {
            own.document().is_some_and(|own| {
                let value = of.settings.scope_at(own.path.as_deref(), nfc);
                own.repo == of.repo && value.ai.readable_by(reader)
            })
        };
        let refs: Vec<&Ref> = refs.iter().copied().filter(sent).collect();
        if refs.is_empty() {
            continue;
        }
        match read(&settings, of, &refs, texts, until) {
            Ok(all) => refs
                .iter()
                .zip(all)
                .for_each(|(to, own)| looked.put(to, own)),
            Err(why) => refs
                .iter()
                .for_each(|to| looked.put(to, Sought::Unread(why))),
        }
    }
    Ok(looked)
}

/// 一つの取り込み元の文書。返す並びは `refs` と同じ
fn read(
    settings: &Settings,
    of: &Collection,
    refs: &[&Ref],
    texts: bool,
    until: Instant,
) -> Result<Vec<Sought>, Reason> {
    if of.settings.is_erased() {
        return Err(Reason::CollectionErased);
    }
    let left = until.saturating_duration_since(Instant::now());
    let git = Git::open(settings, Path::new(&of.settings.place), left)?;
    let tip = git.tip(&of.settings.branch)?;
    if !of.assigned {
        let mut roots = git.roots(&tip.commit)?.into_iter();
        if !roots.any(|own| own.as_str() == of.repo.as_str()) {
            // 浅い複製で確かめられないのか、別のものかを分ける
            return Err(match git.repository(&tip.commit) {
                Err(why) if why != Unread::ManyRoots => why.into(),
                _ => Reason::RepositoryReplaced,
            });
        }
    }
    let name = |to: &&Ref| match to {
        Ref::Git { commit, .. } => commit.as_str().to_owned(),
        _ => String::new(),
    };
    let names: Vec<String> = refs.iter().map(name).collect();
    let commits = git.commits(&names.iter().map(|own| &**own).collect::<Vec<_>>())?;
    let mut all: Vec<Sought> = Vec::new();
    for (to, own) in refs.iter().zip(&commits) {
        let whole = to.document().is_some_and(|own| own.path.is_none());
        all.push(match own {
            Named::Commit(own) if whole => found(own, None, None)?,
            Named::Ambiguous => Sought::Ambiguous,
            _ => Sought::Missing,
        });
    }
    let ids = commits.iter().filter_map(|own| match own {
        Named::Commit(own) => Some(own),
        _ => None,
    });
    let mut once = BTreeSet::new();
    // 同じ中身は、どのコミットのものでも、一つだけ持つ
    let mut bodies: BTreeMap<String, Option<Text>> = BTreeMap::new();
    for id in ids.filter(|own| once.insert(own.as_str())) {
        let here = commits.iter().enumerate();
        let here = here.filter(|(_, own)| **own == Named::Commit(id.clone()));
        let here = here.filter_map(|(at, _)| Some((at, refs[at].document()?.path?)));
        let here: Vec<(usize, String)> = here.collect();
        let paths: BTreeSet<&str> = here.iter().map(|own| &*own.1).collect();
        let entries = git.find(id, &paths.into_iter().collect::<Vec<_>>())?;
        let mut unread = entries.clone();
        unread.retain(|own| texts && !bodies.contains_key(own.id.as_str()));
        for (own, body) in unread.iter().zip(git.read(&unread)?) {
            // 初めのBOMは、行にも引用にも入れない
            let body = body.map(|own| match own.strip_prefix('\u{feff}') {
                Some(rest) => rest.into(),
                None => own,
            });
            bodies.insert(own.id.as_str().into(), body.ok().map(Text::from));
        }
        for (at, path) in here {
            let mut same = entries.iter();
            if let Some(own) = same.find(|own| own.path() == Some(&*path)) {
                let blob = own.id.as_str();
                let body = bodies.get(blob).cloned().flatten();
                all[at] = found(id, Some(blob.into()), body)?;
            }
        }
    }
    Ok(all)
}

fn found(id: &Oid, blob: Option<String>, text: Option<Text>) -> Result<Sought, Reason> {
    let commit = Hex::parse(id.as_str()).ok_or(Reason::GitBroken)?;
    Ok(Sought::Found { commit, blob, text })
}

/// 確かめずに保存した文書を知らせる。送れない文書では、読んでいないことだけを示す
pub fn unread(looked: &InGit, basis: &[Ref], places: &[Place]) -> Option<Value> {
    let shown: Vec<String> = places.iter().map(ToString::to_string).collect();
    let why = basis.iter().find_map(|own| match looked.of(own) {
        Some(Sought::Unread(why)) => Some(format!("。{}", why.message())),
        _ => None,
    });
    let message = format!(
        "挙げたGitの文書があるかを確かめずに保存した（{}）{}",
        shown.join("、"),
        why.unwrap_or_default()
    );
    (!places.is_empty()).then(|| json!({"code": "collection_unreadable", "message": message}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kbp_rules::collection::{Settings as Registered, first_rules};
    use kbp_rules::ids::Ulid;
    use kbp_rules::refs::Repo;
    use kbp_rules::visibility::Scope;

    /// 上限の時間を過ぎていれば、読まずに、時間切れとする
    #[test]
    fn reading_stops_at_the_deadline() {
        let of = Collection {
            id: Ulid::from_bits(1),
            version: 1,
            repo: Repo::parse("a").unwrap(),
            assigned: true,
            active: true,
            frozen: false,
            settings: Registered {
                name: "架空".into(),
                place: std::env::current_dir().unwrap().to_str().unwrap().into(),
                branch: "main".into(),
                scope: Scope::OPEN,
                rules: first_rules(),
            },
        };
        let to = Ref::parse("git:a@1111111").unwrap();
        let done = read(&Settings::default(), &of, &[&to], false, Instant::now());
        assert_eq!(done, Err(Reason::GitTimedOut));
    }
}
