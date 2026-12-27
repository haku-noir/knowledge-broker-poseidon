//! 取り込み元、写し、WMHの記録の読み直し（`docs/detail.md` の7章「読み直し」「読む」「WMHの報告と文書」）。

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

use kbp_rules::collection::{Collection, Difference, Files, Skipped, WMH};
use kbp_rules::ids::Ulid;
use kbp_rules::reason::Reason;
use kbp_rules::record::Product;
use kbp_rules::refs::{self, Ref};
use kbp_rules::visibility::{Ai, Reader, Scope};
use kbp_store::{
    Damaged, File, Index, Indexed, Renewed, Settings, Store, StoreError, WmhHeld, indexing, nfc,
    settings,
};
use serde_json::{Map, Value, json};

use crate::call::Call;
use crate::git::{Entry, Git, Unread};
use crate::ops::collection::{NAMED, WAIT};
use crate::ops::page::valued;
use crate::place::places;
use crate::records::{Refreshed, Reread, unfinished};
use crate::refusal::Refusal;
use crate::reply::Reply;
use crate::stamp::{now, rfc3339};
use crate::value_file::{ValueFile, limited};

/// 一度に示す名前の数
const NAMES: usize = 20;

/// 一つの取り込み元を読み直した結果
enum Done {
    /// 前と今の違いと、前に読めたコミット
    Read(Difference, Option<String>),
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

/// 返す名前と、書き足す参照と値
struct Named {
    /// 外したものか、入れなかったものか
    removed: bool,
    to: String,
    ai: Ai,
    item: Value,
}

pub fn sync(call: &Call) -> Result<Reply, Refusal> {
    let (store, actors, reader) = call.opened()?;
    let settings = settings(&places(call.args.value("data"))?.config_dir)?;
    let active = || {
        let all = store.collections()?.into_iter().filter(|own| own.active);
        Ok::<Vec<_>, StoreError>(all.collect())
    };
    let (all, names) = (active()?, call.args.values(NAMED));
    // 送れる文書のあり得ない取り込み元は、読んでも、あることを示さない（KBP-11）
    let known = |own: &Collection| own.settings.is_known_to(&reader);
    let named = |name: &String| {
        let mut all = all.iter();
        all.any(|own| known(own) && own.settings.name == *name)
    };
    // WMHにつないだ領域では、`WMH` も挙げられる
    let automation = actors.automation;
    let is_wmh = |name: &String| automation.is_some() && name == WMH;
    if !names.iter().all(|own| named(own) || is_wmh(own)) {
        return Err(Reason::NoCollection.into());
    }
    let wmh = automation.filter(|_| names.is_empty() || names.iter().any(is_wmh));
    let mut refreshed = None;
    let index = store.index()?;
    // 鍵を取った後に読み直す。前に読んだ古い登録で、ほかの `kbp` が作った新しい索引を戻さないため
    let all = active()?;
    let ids = all.iter().map(|own| own.id).collect();
    let named = |own: &Collection| known(own) && names.contains(&own.settings.name);
    let chosen = |own: &&Collection| names.is_empty() || named(own);
    let chosen: Vec<_> = all.iter().filter(chosen).collect();

    let mut warnings = Vec::new();
    let (done, states, damaged) = match index {
        None => {
            let busy = chosen.iter().map(|_| Done::Busy).collect();
            (busy, store.indexed()?, Vec::new())
        }
        Some(mut index) => {
            let rebuild = call.args.has("rebuild");
            // 原本が壊れているのを、索引の壊れと取り違えないように、先に読む
            let copies = store.held_copies()?;
            let read = |index: &mut Index| {
                let done = every(index, &settings, &ids, &chosen, (rebuild, None))?;
                Ok((done, store.index_copies(index, &copies, rebuild)?))
            };
            let (done, damaged) = match read(&mut index) {
                // 読む途中で、壊れていると分かった
                Err(StoreError::Damaged(_)) => {
                    index = index.remake()?;
                    read(&mut index)?
                }
                own => own?,
            };
            if let Some(by) = wmh {
                call.peer(Product::Wmh)?.allow(WAIT);
                let how = Reread::All(rebuild);
                refreshed = Some(call.reread_index(&store, Some(&mut index), by, how)?);
            }
            if index.remade {
                let message = "索引が壊れていたか、前の形だったので、消して作り直した。読めない取り込み元と、指さなかった取り込み元の文書は、次に読めるまで探せない";
                warnings
                    .push(json!({"code": "index_remade", "message": message, "next": ["sync"]}));
            }
            (done, index.states()?, damaged)
        }
    };
    tell_damaged(damaged, &store, &reader, &mut warnings)?;
    let shown = chosen.iter().zip(&done).filter(|own| known(own.0));
    let shown: Vec<_> = shown
        .map(|(own, done)| (*own, done, states.get(&own.id)))
        .collect();
    let left = shown.iter().filter_map(|own| match own {
        (own, Done::Unreadable, Some(state)) => Some(unreadable(own, state)),
        _ => None,
    });
    warnings.extend(left);
    let open = shown
        .iter()
        .map(|own| own.0.settings.is_open_to(&reader).then(|| listed(*own)));
    let mut open: Vec<_> = open.collect();
    // 名前からも、中身が分かることがある
    let all = open.iter().flatten().flatten();
    let all = all.map(|own| (&*own.to, &own.ai));
    if !ValueFile::read(&reader).tell(all, &mut warnings) {
        for own in open.iter_mut().flatten() {
            own.retain(|own| !limited(&own.ai));
        }
    }
    let items = shown.iter().zip(open);
    let items = items.map(|(own, names)| {
        let value = own.0.settings.known();
        valued(self::shown(*own, names), &reader, &value)
    });
    let mut items: Vec<_> = items.collect();
    if wmh.is_some() {
        let held = store.documents()?.map(|own| own.wmh()).transpose()?;
        let held = held.unwrap_or_default();
        match &refreshed {
            Some(Refreshed {
                unread: Some(why), ..
            }) => {
                let why = why.about_records(Product::Wmh).1;
                let message = format!("「{WMH}」を読めない：{why}");
                warnings.push(json!({"code": "collection_unreadable", "message": message}));
            }
            Some(done) => {
                let told = store.view(&reader, |view| unfinished(view, &reader, &held, done))?;
                warnings.extend(told);
            }
            None => {}
        }
        let row = wmh_row(&reader, &held, refreshed.as_ref());
        items.push(valued(row, &reader, &Scope::OPEN));
    }
    Ok(Reply {
        warnings,
        ..Reply::new(json!({"items": items}))
    })
}

/// WMHの行。送れない記録はいつもあり得るので、件数と名前と、読んだか変わりなしかは、人にだけ返す（KBP-11）。`done` は、
/// ほかが読んでいれば `None`
fn wmh_row(reader: &Reader, held: &WmhHeld, done: Option<&Refreshed>) -> Value {
    let open = *reader == Reader::Human;
    let applied = done.map(|own| own.done.clone()).unwrap_or_default();
    let changed = applied.added + applied.changed + applied.removed.len() > 0;
    let result = match done {
        None => Some("busy"),
        Some(own) if own.unread.is_some() => Some("unreadable"),
        Some(_) => open.then_some(if changed { "read" } else { "unchanged" }),
    };
    let count = |own: usize| open.then_some(own);
    let removed: Vec<_> = applied.removed.iter().map(ToString::to_string).collect();
    let state = held.state.as_ref();
    let time = |own| rfc3339(own);
    json!({
        "name": WMH, "result": result,
        "added": count(applied.added), "changed": count(applied.changed),
        "removed": count(removed.len()), "removed_names": open.then_some(removed),
        "skipped": count(0), "skipped_names": open.then(Vec::<Value>::new),
        "commit": null, "commit_at": null, "read_at": state.map(|own| time(own.read_at)),
        "checked_at": state.map(|own| time(own.checked_at)),
        "unread": state.and_then(|own| own.unread.clone()),
    })
}

/// 読めなかった写しを知らせる。送れないものは、あることも示さない
fn tell_damaged(
    damaged: Vec<Damaged>,
    store: &Store,
    reader: &Reader,
    warnings: &mut Vec<Value>,
) -> Result<(), StoreError> {
    // 知らせには値がないので、そこに出せるものだけにする
    let mut all = store.view(reader, |view| {
        let mut shown = Vec::new();
        for own in damaged {
            let to = Ref::parse(&own.obj.to_string());
            if to.map_or(Ok(false), |to| view.shows_bare(&to))? {
                shown.push(own);
            }
        }
        Ok(shown)
    })?;
    all.truncate(NAMES);
    if all.is_empty() {
        return Ok(());
    }
    let names: Vec<_> = all.iter().map(|own| own.obj.to_string()).collect();
    let told = names.iter().zip(&all).map(|(name, own)| (&**name, &own.ai));
    let written = ValueFile::read(reader).tell(told, warnings);
    let why = "ファイルがないか、照合値が違うので、索引に入れていない。archive verify で確かめる";
    let one = |message, name: Option<&str>| {
        let mut to = json!({"code": "archive_damaged", "message": message,
                            "next": ["archive verify"]});
        if let Some(name) = name {
            to["ref"] = name.into();
        }
        to
    };
    let shown = names.iter().zip(&all);
    let shown = shown.filter(|own| written || !limited(&own.1.ai));
    warnings.extend(shown.map(|(name, own)| one(format!("写し {}：{why}", own.file), Some(name))));
    // 名前を書けなくても、読めないものがあることは知らせる
    if !written && all.iter().any(|own| limited(&own.ai)) {
        warnings.push(one(format!("ほかの写し：{why}"), None));
    }
    Ok(())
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
    if own.settings.is_erased() {
        return Err(Failed::Unread(Reason::CollectionErased.message()));
    }
    let git = Git::open(settings, Path::new(&own.settings.place), wait)?;
    let (tip, indexing) = (git.tip(&own.settings.branch)?, indexing(&own.settings));
    let last = before.and_then(|own| Some(own.commit.as_ref()?.0.clone()));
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

    let at = tip.at.ok_or(Failed::Unread(
        "枝の最新のコミットの日時が、扱える範囲にない",
    ))?;
    let (mut now_files, mut skipped, mut entries) = (Files::new(), Vec::new(), Vec::new());
    let mut names = BTreeSet::new();
    for entry in git.files(&tip.commit)? {
        let name = entry.name().into_owned();
        let class = match entry.skipped() {
            // 中のファイルの名前は分からないので、型だけで決める
            Some(Skipped::Submodule) => own.settings.rule(&name, nfc).map(|own| own.class),
            _ => own.settings.indexed(&name, nfc),
        };
        if class.is_some() && entry.path().is_some() && !names.insert(name.clone()) {
            let why = "同じ名前が二つある木があり、どちらを読むか決められない";
            return Err(Failed::Unread(why));
        }
        let written = || refs::file(&own.repo, tip.commit.as_str(), &name).is_some();
        let why = entry.skipped();
        let why = why.or_else(|| (class.is_some() && !written()).then_some(Skipped::Unwritable));
        match (class, why) {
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
        commit: (tip.commit.as_str(), at),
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
    Ok(Done::Read(changes, last))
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

type Shown<'a> = (&'a Collection, &'a Done, Option<&'a Indexed>);

/// 外したものと、入れなかったものの、示す名前
fn listed((own, done, state): Shown) -> Vec<Named> {
    let named = |removed, commit: &str, path: &str, writable, item| {
        // 参照に書けないものと、参照で指せないものは、コミットの全体で示す
        let to = refs::file(&own.repo, commit, path).filter(|_| writable);
        Named {
            removed,
            to: to.unwrap_or_else(|| format!("git:{}@{commit}", own.repo.as_str())),
            ai: own.settings.scope_of(path, nfc).ai,
            item,
        }
    };
    let mut all = Vec::new();
    if let Done::Read(changes, Some(last)) = done {
        let names = changes.removed.iter().take(NAMES);
        all.extend(names.map(|own| named(true, last, own, true, json!(own))));
    }
    if let Some((state, commit)) = state.and_then(|own| Some((own, own.commit.as_ref()?))) {
        let left = state.skipped.iter().take(NAMES);
        all.extend(left.map(|(name, why)| {
            let file = !matches!(why, Skipped::Link | Skipped::Submodule | Skipped::BadName);
            let item = json!({"name": name, "why": explained(*why)});
            named(false, &commit.0, name, file, item)
        }));
    }
    all
}

/// 件数と名前と、読んだか変わりなしかは、送れない文書があり得るときは、あるかどうかによらず伏せる（KBP-11）。`names` は、
/// 伏せるなら `None`
fn shown((own, done, state): Shown, names: Option<Vec<Named>>) -> Value {
    let open = names.is_some();
    let result = match done {
        // 送れない文書の中身が手元になければ、変わりがなくても読む
        Done::Read(..) | Done::Unchanged if !open => None,
        Done::Read(..) => Some("read"),
        Done::Unchanged => Some("unchanged"),
        Done::Busy => Some("busy"),
        Done::Unreadable => Some("unreadable"),
    };
    let none = Difference::default();
    let changes = match done {
        Done::Read(own, _) => own,
        _ => &none,
    };
    let count = |all: usize| open.then_some(all);
    let (removed, left): (Vec<_>, Vec<_>) = names
        .into_iter()
        .flatten()
        .partition(|own: &Named| own.removed);
    let names = |all: Vec<Named>| -> Option<Vec<Value>> {
        open.then(|| all.into_iter().map(|own| own.item).collect())
    };
    let mut out = json!({
        "name": own.settings.name, "result": result,
        "added": count(changes.added.len()), "changed": count(changes.changed.len()),
        "removed": count(changes.removed.len()), "removed_names": names(removed),
        "skipped": count(state.map_or(0, |own| own.skipped.len())), "skipped_names": names(left),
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
        Skipped::Unwritable => "名前が長すぎるか、`\\` があり、参照に書けない",
    }
}
