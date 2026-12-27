//! 取り込み元、写し、WMHの記録の読み直し（`docs/detail.md` の7章「読み直し」「読む」「WMHの報告と文書」）。

use std::collections::btree_map::Entry as Slot;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Mutex;
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use kbp_rules::collection::{Class, Collection, Difference, Files, Skipped, WMH};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::reason::Reason;
use kbp_rules::record::Product;
use kbp_rules::refs::{self, Ref};
use kbp_rules::visibility::{Ai, Reader, Scope};
use kbp_store::{
    Damaged, Elsewhere, File, Index, Indexed, Renewed, Settings, Store, StoreError, WmhHeld,
    indexing, nfc, settings,
};
use serde_json::{Map, Value, json};

use crate::call::Call;
use crate::git::{Branch, Entry, Git, Kind, Oid, Tip, Unread};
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
/// 変わったかの確かめを、同時に行う数
const LOOKS: usize = 8;

/// 開いて枝の先頭を見た結果（前に読んだコミットのままなら `None`）と、かかった時間
type Look = (Result<Option<(Git, Tip)>, Unread>, Duration);

/// 一つの取り込み元を読み直した結果
enum Done {
    /// 前と今の違いと、前に読めたコミットと、前に本線のほかから読んだ文書のコミット
    Read(Difference, Option<String>, BTreeMap<String, String>),
    Unchanged,
    /// ほかの `kbp` が読んでいるか、待てる間に終わらない
    Busy,
    Unreadable,
}

/// 読み直せない訳
enum Failed {
    /// 今の索引のまま続ける
    Unread(&'static str),
    /// 読めない枝がある。それぞれの名前と訳
    Branches(Vec<String>),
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
        (own, Done::Unreadable, Some(state)) => Some(unreadable(own, state, &reader)),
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
        valued(self::shown(*own, names, &reader), &reader, &value)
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

/// `until` があれば、合わせた期限とし、終わらなかったものは、何も書かずに `Busy` とする。変わったかの確かめは、[`LOOKS`] まで
/// 同時に行う。読むのと索引に書くのは `chosen` の順に一つずつで、後のものの確かめは待たない
fn every(
    index: &mut Index,
    settings: &Settings,
    ids: &BTreeSet<Ulid>,
    chosen: &[&Collection],
    (rebuild, until): (bool, Option<Instant>),
) -> Result<Vec<Done>, StoreError> {
    index.keep(ids)?;
    let states = index.states()?;
    let (mut jobs, mut looks) = (Vec::new(), Vec::new());
    for own in chosen {
        // 本文を消したものと、一度読めた凍結したものは、`git` を見ない。前の読み直しに失敗していれば、もう一度読む
        let read = ruled(own, states.get(&own.id), rebuild)
            .is_some_and(|own| own.commit.is_some() && own.unread.is_none());
        let asked = !own.settings.is_erased() && !(own.frozen && read);
        looks.push(asked.then(|| {
            let (to, from) = channel();
            jobs.push(((*own, unmoved(own, states.get(&own.id), rebuild)), to));
            from
        }));
    }
    let jobs = Mutex::new(jobs.into_iter());
    let next = || jobs.lock().ok()?.next();
    let work = || {
        while let Some(((own, commit), to)) = next() {
            // 受ける側がいないのは、途中で失敗したときだけ
            let wait = until.map_or(WAIT, |own| own.saturating_duration_since(Instant::now()));
            drop(to.send(look(settings, own, commit, wait)));
        }
    };
    thread::scope(|scope| {
        for _ in 0..LOOKS.min(chosen.len()) {
            scope.spawn(work);
        }
        let mut all = Vec::new();
        for (own, look) in chosen.iter().zip(looks) {
            let lost = (Err(Unread::Broken), Duration::ZERO);
            let look = look.map(|from| from.recv().unwrap_or(lost));
            let done = one(index, own, states.get(&own.id), (rebuild, until), look);
            all.push(match done {
                Ok(done) => done,
                Err(Failed::TimedOut) if until.is_some() => Done::Busy,
                Err(Failed::TimedOut) => {
                    let why = Reason::GitTimedOut.message();
                    index.checked(own.id, now(), Some(why), None)?;
                    Done::Unreadable
                }
                Err(Failed::Unread(why)) => {
                    index.checked(own.id, now(), Some(why), None)?;
                    Done::Unreadable
                }
                Err(Failed::Branches(names)) => {
                    let why = "読めない枝がある";
                    let more = if names.len() > NAMES { "ほか" } else { "" };
                    let names = names[..names.len().min(NAMES)].join("、");
                    let named = format!("{why}：{names}{more}");
                    index.checked(own.id, now(), Some(why), Some(&named))?;
                    Done::Unreadable
                }
                Err(Failed::Store(error)) => return Err(error),
            });
        }
        Ok(all)
    })
}

/// 開いて、枝の先頭を見る。`commit` のままなら、一度の起動で済む
fn look(settings: &Settings, own: &Collection, commit: Option<&str>, wait: Duration) -> Look {
    let (start, branch) = (Instant::now(), &*own.settings.branch);
    let unmoved = commit.map(|commit| (branch, commit));
    let git = Git::open_unless(settings, Path::new(&own.settings.place), wait, unmoved);
    let tip = |git: Git| git.tip(branch).map(|tip| (git, tip));
    let seen = git.and_then(|git| git.map(tip).transpose());
    (seen, start.elapsed())
}

/// 今の規則で読んだ索引の状態。`rebuild` か、規則が変わっていれば、ない
fn ruled<'a>(own: &Collection, before: Option<&'a Indexed>, rebuild: bool) -> Option<&'a Indexed> {
    let indexing = indexing(own);
    before.filter(|own| !rebuild && own.indexing.as_ref() == Some(&indexing))
}

/// 枝の先頭がこのコミットのままなら、読まなくてよい。凍結したものと、手元になかったもの（後から届くことがある）がある
/// ときは、ない
fn unmoved<'a>(own: &Collection, before: Option<&'a Indexed>, rebuild: bool) -> Option<&'a str> {
    let state = ruled(own, before, rebuild).filter(|_| !own.frozen)?;
    let lacking = state.skipped.iter().any(|own| own.1 == Skipped::Missing);
    Some(state.commit.as_ref().filter(|_| !lacking)?.0.as_str())
}

/// 枝の最新のコミットを一度だけ見て、そのコミットだけを読む。読む間に枝が進んでも、混ざらない。凍結したものは、
/// 手元のすべての枝を読み、一度読めたら、次からは読まない
fn one(
    index: &mut Index,
    own: &Collection,
    before: Option<&Indexed>,
    (rebuild, until): (bool, Option<Instant>),
    look: Option<Look>,
) -> Result<Done, Failed> {
    if own.settings.is_erased() {
        return Err(Failed::Unread(Reason::CollectionErased.message()));
    }
    let indexing = indexing(own);
    let last = before.and_then(|own| Some(own.commit.as_ref()?.0.clone()));
    let ruled = ruled(own, before, rebuild);
    let (seen, spent) = look.unwrap_or((Ok(None), Duration::ZERO));
    // 見るものがないのは、一度読めた凍結したものと、前のままと分かったもの
    let Some((mut git, tip)) = seen? else {
        index.checked(own.id, now(), None, None)?;
        return Ok(Done::Unchanged);
    };
    if unmoved(own, before, rebuild) == Some(tip.commit.as_str()) {
        index.checked(own.id, now(), None, None)?;
        return Ok(Done::Unchanged);
    }
    // 確かめた後に、先のものを読むのを待った時間は、上限に数えない
    git.deadline = until.unwrap_or_else(|| Instant::now() + WAIT.saturating_sub(spent));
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
    let branches = match own.frozen {
        false => vec![mainline(&own.settings.branch, &tip.commit, at, None)],
        true => branches(&git, &own.settings.branch, &tip.commit, at)?,
    };
    let (mut now_files, mut skipped, mut entries) = (Files::new(), Vec::new(), Vec::new());
    let mut elsewhere = BTreeMap::new();
    for found in picked(&git, own, &branches)? {
        let Picked {
            entry,
            class,
            branch,
            others,
        } = found;
        let name = entry.name().into_owned();
        let of = &branches[branch];
        // 本線は、初めの枝
        let tip = (branch > 0).then(|| of.commit.as_str().to_owned());
        let written = || refs::file(&own.repo, of.commit.as_str(), &name).is_some();
        let why = entry.skipped();
        match why.or_else(|| (!written()).then_some(Skipped::Unwritable)) {
            Some(why) => skipped.push((name, why, tip)),
            None => {
                let from = tip.map(|commit| Elsewhere {
                    branch: of.name.clone(),
                    commit: (commit, of.at),
                });
                let others = u32::try_from(others.len()).unwrap_or(u32::MAX);
                now_files.insert(name.clone(), (entry.id.as_str().into(), class));
                elsewhere.insert(name, (from, others));
                entries.push(entry);
            }
        }
    }
    let (known, tips) = (index.files(own.id)?, index.tips(own.id)?);
    // 規則が変わったときは、中身が同じでも、題と節が変わり得る。凍結したものは、読んだ枝も変わり得る
    let as_before = |found: &Entry| {
        let path = found.path().unwrap_or_default();
        ruled.is_some() && !own.frozen && known.get(path) == now_files.get(path)
    };
    entries.retain(|own| !as_before(own));
    let mut files = Vec::new();
    for (entry, text) in entries.iter().zip(git.read(&entries)?) {
        let path = entry.name().into_owned();
        let (from, others) = elsewhere.remove(&path).unwrap_or_default();
        match (text, now_files.get(&path)) {
            (Ok(text), Some((blob, class))) => files.push(File {
                blob: blob.clone(),
                class: *class,
                path,
                text,
                elsewhere: from,
                others,
            }),
            (Err(why), _) => {
                now_files.remove(&path);
                skipped.push((path, why, from.map(|own| own.commit.0)));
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
    Ok(Done::Read(changes, last, tips))
}

/// 本線の枝。木の番号が分からなければ、どの枝の木とも同じにならないコミットの番号を置く
fn mainline(name: &str, commit: &Oid, at: Time, tree: Option<Oid>) -> Branch {
    Branch {
        name: name.into(),
        commit: commit.clone(),
        tree: tree.unwrap_or_else(|| commit.clone()),
        at,
    }
}

/// 凍結したもので読む枝。本線を初めに、ほかは新しい順、同じ日時なら名前の順
fn branches(git: &Git, main: &str, tip: &Oid, at: Time) -> Result<Vec<Branch>, Failed> {
    let found = git.branches()?;
    let mut all = found.map_err(|broken| {
        let named = broken
            .iter()
            .map(|own| format!("「{}」（{}）", own.0, own.1));
        Failed::Branches(named.collect())
    })?;
    let listed = all.iter().position(|own| own.name == main);
    let listed = listed.map(|at| all.remove(at));
    all.sort_by(|one, other| (other.at, &one.name).cmp(&(one.at, &other.name)));
    let tree = listed.filter(|own| own.commit == *tip).map(|own| own.tree);
    all.insert(0, mainline(main, tip, at, tree));
    Ok(all)
}

/// 型に当たるパスの、使うファイル
struct Picked {
    entry: Entry,
    class: Class,
    /// 使った枝の番号
    branch: usize,
    /// ほかの枝の先頭にある、中身の違う版
    others: BTreeSet<String>,
}

/// パスごとに、初めの枝のものを使う。型に当たるものだけを持つ
fn picked(git: &Git, own: &Collection, branches: &[Branch]) -> Result<Vec<Picked>, Failed> {
    let mut all: BTreeMap<Vec<u8>, Picked> = BTreeMap::new();
    let mut trees = BTreeSet::new();
    for (branch, of) in branches.iter().enumerate() {
        // 同じ木は、前の枝で見た
        if !trees.insert(of.tree.as_str()) {
            continue;
        }
        let failed = |why: &str| Failed::Branches(vec![format!("「{}」（{why}）", of.name)]);
        let files = git.files(&of.commit).map_err(|why| match why {
            Unread::TimedOut => Failed::TimedOut,
            why if own.frozen => failed(Reason::from(why).message()),
            why => why.into(),
        })?;
        for entry in files {
            let name = entry.name().into_owned();
            let class = match entry.skipped() {
                // 中のファイルの名前は分からないので、型だけで決める
                Some(Skipped::Submodule) => own.settings.rule(&name, nfc).map(|own| own.class),
                _ => own.settings.indexed(&name, nfc),
            };
            let Some(class) = class else {
                continue;
            };
            match all.entry(entry.bytes().to_vec()) {
                Slot::Vacant(slot) => {
                    slot.insert(Picked {
                        entry,
                        class,
                        branch,
                        others: BTreeSet::new(),
                    });
                }
                Slot::Occupied(slot) if slot.get().branch == branch => {
                    if entry.path().is_some() {
                        let why = "同じ名前が二つある木があり、どちらを読むか決められない";
                        return Err(match own.frozen {
                            true => failed(why),
                            false => Failed::Unread(why),
                        });
                    }
                }
                Slot::Occupied(mut slot) => {
                    if entry.kind == Kind::File && entry.id != slot.get().entry.id {
                        slot.get_mut().others.insert(entry.id.as_str().into());
                    }
                }
            }
        }
    }
    Ok(all.into_values().collect())
}

/// 前の索引のまま答えることを知らせる（KBP-17）。枝の名前は、全部のパスを送れる相手にだけ示す
pub fn unreadable(own: &Collection, state: &Indexed, reader: &Reader) -> Value {
    let why = state.why(own.settings.is_open_to(reader));
    let why = why.unwrap_or_default();
    let left = match state.read_at {
        Some(at) => format!("{} の索引のまま残した", rfc3339(at)),
        None => "まだ一度も読めていない".into(),
    };
    let message = format!("「{}」を読めない：{why}。{left}", own.settings.name);
    json!({"code": "collection_unreadable", "message": message})
}

/// 最後に読めたコミットと日時、今読めない訳。`named` は、名前を示してよい相手か
pub fn state(own: Option<&Indexed>, named: bool) -> Map<String, Value> {
    let commit = own.and_then(|own| own.commit.as_ref());
    let time = |own| Value::from(rfc3339(own));
    let all = [
        ("commit", commit.map(|own| own.0.clone().into())),
        ("commit_at", commit.map(|own| time(own.1))),
        ("read_at", own.and_then(|own| own.read_at).map(time)),
        ("checked_at", own.map(|own| time(own.checked_at))),
        (
            "unread",
            own.and_then(|own| own.why(named)).map(Value::from),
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
    if let Done::Read(changes, Some(last), tips) = done {
        let names = changes.removed.iter().take(NAMES);
        let commit = |own: &str| tips.get(own).unwrap_or(last);
        all.extend(names.map(|own| named(true, commit(own), own, true, json!(own))));
    }
    if let Some((state, commit)) = state.and_then(|own| Some((own, own.commit.as_ref()?))) {
        let left = state.skipped.iter().take(NAMES);
        all.extend(left.map(|(name, why, tip)| {
            let file = !matches!(why, Skipped::Link | Skipped::Submodule | Skipped::BadName);
            let item = json!({"name": name, "why": explained(*why)});
            named(false, tip.as_ref().unwrap_or(&commit.0), name, file, item)
        }));
    }
    all
}

/// 件数と名前と、読んだか変わりなしかは、送れない文書があり得るときは、あるかどうかによらず伏せる（KBP-11）。`names` は、
/// 伏せるなら `None`
fn shown((own, done, state): Shown, names: Option<Vec<Named>>, reader: &Reader) -> Value {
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
        Done::Read(own, ..) => own,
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
    let more = self::state(state, own.settings.is_open_to(reader));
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
