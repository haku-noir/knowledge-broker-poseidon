//! 取り込み元の読み直し（`docs/detail.md` の7章「読み直し」）。

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

use kbp_rules::collection::{Collection, Difference, Files, Skipped};
use kbp_rules::ids::Ulid;
use kbp_rules::reason::Reason;
use kbp_rules::visibility::Reader;
use kbp_store::{File, Index, Indexed, Renewed, Settings, Store, StoreError, indexing, settings};
use serde_json::{Map, Value, json};

use crate::call::Call;
use crate::git::{Entry, Git, Unread};
use crate::ops::collection::{NAMED, WAIT};
use crate::place::places;
use crate::refusal::Refusal;
use crate::reply::Reply;
use crate::stamp::{now, rfc3339};

/// 一度に示す名前の数
const NAMES: usize = 20;

/// 一つの取り込み元を読み直した結果
enum Done {
    Read(Difference),
    Unchanged,
    /// ほかの `kbp` が読んでいるか、待てる間に終わらない
    Busy,
    Unreadable,
}

/// 読み直せない訳
enum Failed {
    /// 今の索引のまま続ける
    Unread(&'static str),
    TimedOut,
    Store(StoreError),
}

impl From<Unread> for Failed {
    fn from(own: Unread) -> Self {
        Self::Unread(match own {
            Unread::TimedOut => return Self::TimedOut,
            // 登録のときの文は、IDの決め方を示す
            Unread::NoCommit => "リポジトリにコミットがない",
            Unread::Shallow => "浅い複製で、登録したリポジトリかを確かめられない",
            own => Reason::from(own).message(),
        })
    }
}

impl From<StoreError> for Failed {
    fn from(own: StoreError) -> Self {
        Self::Store(own)
    }
}

pub fn sync(call: &Call) -> Result<Reply, Refusal> {
    let (store, _, reader) = call.opened()?;
    let settings = settings(&places(call.args.value("data"))?.config_dir)?;
    let active = || {
        let all = store.collections()?.into_iter().filter(|own| own.active);
        Ok::<Vec<_>, StoreError>(all.collect())
    };
    let (all, names) = (active()?, call.args.values(NAMED));
    let known = |name: &String| all.iter().any(|own| own.settings.name == *name);
    if !names.iter().all(known) {
        return Err(Reason::NoCollection.into());
    }
    let index = store.index()?;
    // 鍵を取った後に読み直す。前に読んだ古い登録で、ほかの `kbp` が作った新しい索引を戻さないため
    let all = active()?;
    let ids = all.iter().map(|own| own.id).collect();
    let chosen = |own: &&Collection| names.is_empty() || names.contains(&own.settings.name);
    let chosen: Vec<_> = all.iter().filter(chosen).collect();

    let mut warnings = Vec::new();
    let (done, states) = match index {
        None => {
            let busy = chosen.iter().map(|_| Done::Busy).collect();
            (busy, store.indexed()?)
        }
        Some(mut index) => {
            let rebuild = call.args.has("rebuild");
            let how = (rebuild, None);
            let done = match every(&mut index, &settings, &ids, &chosen, how) {
                // 読む途中で、壊れていると分かった
                Err(StoreError::Damaged(_)) => {
                    index = index.remake()?;
                    every(&mut index, &settings, &ids, &chosen, how)?
                }
                own => own?,
            };
            if index.remade {
                let message = "索引が壊れていたか、前の形だったので、消して作り直した。読めない取り込み元と、指さなかった取り込み元の文書は、次に読めるまで探せない";
                warnings
                    .push(json!({"code": "index_remade", "message": message, "next": ["sync"]}));
            }
            (done, index.states()?)
        }
    };
    let items = chosen.iter().zip(done).map(|(own, done)| {
        let state = states.get(&own.id);
        if let (Done::Unreadable, Some(state)) = (&done, state) {
            warnings.push(unreadable(own, state));
        }
        shown(own, &done, state, &reader)
    });
    let items: Vec<_> = items.collect();
    Ok(Reply {
        warnings,
        ..Reply::new(json!({"items": items}))
    })
}

/// `search` の前に、最後に確かめてから時間のたったものを、合わせて `reread_wait` まで読み直す。読み直せなかったものを
/// 返す。終わらなければ、索引の状態も変えない。索引が壊れていれば、ここでは直さない
pub fn freshen(
    store: &Store,
    settings: &Settings,
    chosen: impl Fn(&Collection) -> bool,
) -> Result<BTreeSet<Ulid>, StoreError> {
    let (start, at) = (Instant::now(), now());
    let states = match store.indexed() {
        Err(StoreError::Index(_)) => return Ok(BTreeSet::new()),
        own => own?,
    };
    let due = |own: &Collection| {
        let checked = states.get(&own.id).map(|own| own.checked_at.0);
        // 時計が戻されていれば、いつ確かめたかは分からない
        let past = checked.and_then(|own| at.0.checked_sub(own));
        let fresh = past.is_some_and(|own| Duration::from_millis(own) < settings.reread_interval);
        own.active && chosen(own) && !fresh
    };
    let mut late: BTreeSet<Ulid> = store
        .collections()?
        .iter()
        .filter(|own| due(own))
        .map(|own| own.id)
        .collect();
    if late.is_empty() {
        return Ok(late);
    }
    let mut index = match store.index() {
        Ok(Some(own)) => own,
        Ok(None) | Err(StoreError::Busy | StoreError::Index(_)) => return Ok(late),
        Err(other) => return Err(other),
    };
    let mut all = store.collections()?;
    all.retain(|own| own.active);
    let ids = all.iter().map(|own| own.id).collect();
    let chosen: Vec<_> = all.iter().filter(|own| late.contains(&own.id)).collect();
    let how = (false, Some(start + settings.reread_wait));
    let done = match every(&mut index, settings, &ids, &chosen, how) {
        Err(StoreError::Busy | StoreError::Index(_) | StoreError::Damaged(_)) => return Ok(late),
        own => own?,
    };
    // 読んでいる間に外したものは、もう探さない
    let done = chosen.iter().zip(&done);
    let done = done
        .filter(|own| matches!(own.1, Done::Busy))
        .map(|own| own.0.id);
    late = done.collect();
    Ok(late)
}

/// `until` があれば、合わせた期限とし、終わらなかったものは、何も書かずに `Busy` とする
fn every(
    index: &mut Index,
    settings: &Settings,
    ids: &BTreeSet<Ulid>,
    chosen: &[&Collection],
    (rebuild, until): (bool, Option<Instant>),
) -> Result<Vec<Done>, StoreError> {
    index.keep(ids)?;
    let states = index.states()?;
    let mut all = Vec::new();
    for own in chosen {
        let wait = until.map_or(WAIT, |own| own.saturating_duration_since(Instant::now()));
        all.push(
            match one(index, settings, own, states.get(&own.id), rebuild, wait) {
                Ok(done) => done,
                Err(Failed::TimedOut) if until.is_some() => Done::Busy,
                Err(Failed::TimedOut) => {
                    let why = Reason::GitTimedOut.message();
                    index.checked(own.id, now(), Some(why))?;
                    Done::Unreadable
                }
                Err(Failed::Unread(why)) => {
                    index.checked(own.id, now(), Some(why))?;
                    Done::Unreadable
                }
                Err(Failed::Store(error)) => return Err(error),
            },
        );
    }
    Ok(all)
}

/// 枝の最新のコミットを一度だけ見て、そのコミットだけを読む。読む間に枝が進んでも、混ざらない
fn one(
    index: &mut Index,
    settings: &Settings,
    own: &Collection,
    before: Option<&Indexed>,
    rebuild: bool,
    wait: Duration,
) -> Result<Done, Failed> {
    let git = Git::open(settings, Path::new(&own.settings.place), wait)?;
    let (tip, indexing) = (git.tip(&own.settings.branch)?, indexing(&own.settings));
    let before = before.filter(|_| !rebuild);
    let ruled = before.filter(|own| own.indexing.as_ref() == Some(&indexing));
    let same = ruled.is_some_and(|own| {
        let commit = own.commit.as_ref().map(|own| own.0.as_str());
        // 手元になかったものは、後から届くことがある
        let lacking = own.skipped.iter().any(|own| own.1 == Skipped::Missing);
        commit == Some(tip.commit.as_str()) && !lacking
    });
    if same {
        index.checked(own.id, now(), None)?;
        return Ok(Done::Unchanged);
    }
    if !own.assigned {
        let roots = git.roots(&tip.commit)?;
        if !roots.iter().any(|id| id.as_str() == own.repo.as_str()) {
            // 浅い複製で確かめられないのか、別のものかを分ける
            return Err(match git.repository(&tip.commit) {
                Err(why) if why != Unread::ManyRoots => why.into(),
                _ => Failed::Unread("登録したものと別のリポジトリになっている"),
            });
        }
    }

    let (mut now_files, mut skipped, mut entries) = (Files::new(), Vec::new(), Vec::new());
    for entry in git.files(&tip.commit)? {
        let name = entry.name().into_owned();
        let class = match entry.skipped() {
            // 中のファイルの名前は分からないので、型だけで決める
            Some(Skipped::Submodule) => own.settings.rule(&name).map(|own| own.class),
            _ => own.settings.indexed(&name),
        };
        match (class, entry.skipped()) {
            (None, _) => {}
            (Some(_), Some(why)) => skipped.push((name, why)),
            (Some(class), None) => {
                now_files.insert(name, (entry.id.as_str().into(), class));
                entries.push(entry);
            }
        }
    }
    let known = index.files(own.id)?;
    // 規則が変わったときは、中身が同じでも、題と節が変わり得る
    let as_before = |own: &Entry| {
        let path = own.path().unwrap_or_default();
        ruled.is_some() && known.get(path) == now_files.get(path)
    };
    entries.retain(|own| !as_before(own));
    let mut files = Vec::new();
    for (entry, text) in entries.iter().zip(git.read(&entries)?) {
        let path = entry.name().into_owned();
        match (text, now_files.get(&path)) {
            (Ok(text), Some((blob, class))) => files.push(File {
                blob: blob.clone(),
                class: *class,
                path,
                text,
            }),
            (Err(why), _) => {
                now_files.remove(&path);
                skipped.push((path, why));
            }
            (Ok(_), None) => {}
        }
    }
    let changes = Difference::between(&known, &now_files);
    let renewed = Renewed {
        commit: (tip.commit.as_str(), tip.at),
        at: now(),
        indexing: &indexing,
        removed: &changes.removed,
        files: &files,
        skipped: &skipped,
        until: git.deadline,
    };
    if !index.renew(own.id, &renewed)? {
        return Err(Failed::TimedOut);
    }
    Ok(Done::Read(changes))
}

/// 前の索引のまま答えることを知らせる（KBP-17）
pub fn unreadable(own: &Collection, state: &Indexed) -> Value {
    let why = state.unread.as_deref().unwrap_or_default();
    let left = match state.read_at {
        Some(at) => format!("{} の索引のまま残した", rfc3339(at)),
        None => "まだ一度も読めていない".into(),
    };
    let message = format!("「{}」を読めない：{why}。{left}", own.settings.name);
    json!({"code": "collection_unreadable", "message": message})
}

/// 最後に読めたコミットと日時、今読めない訳
pub fn state(own: Option<&Indexed>) -> Map<String, Value> {
    let commit = own.and_then(|own| own.commit.as_ref());
    let time = |own| Value::from(rfc3339(own));
    let all = [
        ("commit", commit.map(|own| own.0.clone().into())),
        ("commit_at", commit.map(|own| time(own.1))),
        ("read_at", own.and_then(|own| own.read_at).map(time)),
        ("checked_at", own.map(|own| time(own.checked_at))),
        (
            "unread",
            own.and_then(|own| own.unread.clone()).map(Value::from),
        ),
    ];
    let all = all.map(|(name, own)| (name.into(), own.unwrap_or(Value::Null)));
    all.into_iter().collect()
}

/// 件数と名前は、送れない文書があり得るときは、あるかどうかによらず伏せる（KBP-11）
fn shown(own: &Collection, done: &Done, state: Option<&Indexed>, reader: &Reader) -> Value {
    let result = match done {
        Done::Read(_) => "read",
        Done::Unchanged => "unchanged",
        Done::Busy => "busy",
        Done::Unreadable => "unreadable",
    };
    let none = Difference::default();
    let changes = match done {
        Done::Read(own) => own,
        _ => &none,
    };
    let skipped = state.map_or(&[][..], |own| &own.skipped);
    let open = own.settings.is_open_to(reader);
    let count = |all: usize| open.then_some(all);
    let removed: Vec<_> = changes.removed.iter().take(NAMES).collect();
    let left = skipped.iter().take(NAMES);
    let left: Vec<_> = left
        .map(|(name, why)| json!({"name": name, "why": explained(*why)}))
        .collect();
    let mut out = json!({
        "name": own.settings.name, "result": result,
        "added": count(changes.added.len()), "changed": count(changes.changed.len()),
        "removed": count(changes.removed.len()), "removed_names": open.then_some(removed),
        "skipped": count(skipped.len()), "skipped_names": open.then_some(left),
    });
    let more = self::state(state);
    out.as_object_mut()
        .into_iter()
        .for_each(|own| own.extend(more.clone()));
    out
}

fn explained(own: Skipped) -> &'static str {
    match own {
        Skipped::Link => "シンボリックリンク",
        Skipped::Submodule => "サブモジュール",
        Skipped::BadName => "名前がUTF-8でない",
        Skipped::TooLarge => "2MBを超える",
        Skipped::NotText => "中身がUTF-8でない",
        Skipped::Missing => "中身が手元にない",
    }
}
