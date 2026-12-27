//! 控えから戻す試験。試験の側で、起きたことの履歴を別に持ち、戻した後の内容と比べる。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};

use kbp_rules::actors::{ActorKind, Claim, Name};
use kbp_rules::change::{Change, EventKind, Field, NewText, Operation, Request, State};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::knowledge::{
    Draft, Proof, Relation, Work, add_evidence, cancel_evidence, relate, revise, set_state,
    unrelate,
};
use kbp_rules::matching::{Axis, KINDS};
use kbp_rules::material::{Given, Material};
use kbp_rules::objects::{Kind, LARGEST, Obj};
use kbp_rules::proposal::{Action, Edit};
use kbp_rules::reason::Reason;
use kbp_rules::restore::{Gone, Later};
use kbp_rules::review::Act;
use kbp_rules::setup::{NewActor, add};
use kbp_rules::visibility::{Permit, Provider, Reader, Scope};
use rusqlite::TransactionBehavior;
use serde_json::json;

use super::after::{VALUES, file, read, set_writable, values_of};
use super::change::{OP, applied, dump, fresh, id, init_with, owner, request};
use super::changes::Followers;
use super::documents::Used;
use super::knowledge::{
    adopt, evidence, made as made_knowledge, prove, revised as revised_knowledge, revs,
    revs_in_backup, talk, to, write,
};
use super::material::{given, made as made_one, put as put_source, status as opened};
use super::proposal::{added, decide, draft_of, propose, turn_down, withdraw};
use super::scopes::{
    change, deny, dice, levels, loosen, new, note, now, obj, reading_in, rows, rows_of, scope,
    tighten,
};
use super::*;
use crate::after::After;
use crate::entry;
use crate::{Backup, ChangeError, Restored, Warning, Which};

const NOW: u64 = 1_797_000_000_000;
type Levels = [u8; 5];
const OPEN: Levels = [2, 1, 1, 1, 1];

fn asked(op: Ulid) -> Request {
    let own = request(Operation::BackupRestore, Some(owner()));
    Request {
        op,
        at: tick(),
        ..own
    }
}

/// 呼ぶたびに進む時刻。どの控えが最も新しいかが決まるようにする
fn tick() -> Time {
    static COUNT: AtomicU64 = AtomicU64::new(NOW);
    Time(COUNT.fetch_add(1, Ordering::Relaxed) + LATER.get())
}

thread_local! {
    /// 進めた時計。無作為の履歴は、一つずつ別のスレッドで流れる
    static LATER: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub fn restore(
    store: &Store,
    op: Ulid,
    which: Which,
    accept: bool,
) -> Result<Restored, ChangeError> {
    store.restore(&asked(op), fresh(), which, accept)
}

pub fn back_up(store: &Store, to: Option<&Path>) -> Backup {
    let own = request(Operation::BackupCreate, Some(owner()));
    let own = Request { at: tick(), ..own };
    store.back_up(&own, to).unwrap().backup
}

fn knowledge(number: u128, version: u64) -> Obj {
    Obj::new(Kind::Knowledge, Ulid::from_bits(number), Some(version)).unwrap()
}

fn numbers_of(all: Vec<String>) -> BTreeMap<String, u64> {
    let split = |own: String| {
        let (key, last) = own.split_once(' ').unwrap();
        (key.to_owned(), last.parse().unwrap())
    };
    all.into_iter().map(split).collect()
}

/// 番号の表の、版のものの鍵
fn key(own: Obj) -> String {
    format!("{}/{}@", own.kind().name(), own.id())
}

/// 控えを直す前に止まった消去。記録に書いてから、文章の一部を消して確定するだけで、控えは直さない。その部分が
/// なければ偽
fn redact(store: &Store, text: Ulid, part: &str) -> bool {
    let (_lock, mut conn) = store.hold(false).unwrap();
    let mut after = After::ready(&mut conn, store, fresh(), Time(NOW), false).unwrap();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate);
    let tx = tx.unwrap();
    let sql = "UPDATE texts SET body = replace(body, ?2, '［消去］'), erasures = erasures + 1
               WHERE id = ?1 AND instr(body, ?2) > 0";
    let found = tx.execute(sql, [&text.to_string(), part]).unwrap() == 1;
    if found {
        let sql = "SELECT erasures FROM texts WHERE id = ?1";
        let erasures = tx.query_row(sql, [text.to_string()], |row| row.get(0));
        let gone = Gone {
            erasures: erasures.unwrap(),
            of: Vec::new(),
        };
        let redacted = [(text, gone)].into();
        let own = Later {
            redacted,
            ..Later::default()
        };
        assert!(after.append(&tx, None, own, 0).unwrap());
        tx.commit().unwrap();
    }
    found
}

fn with_text(own: Obj, value: Scope, basis: &[Obj], text: Ulid, body: &str) -> Vec<Change> {
    let (obj, field, body) = (own, Field::Reason, body.to_owned());
    let text = NewText {
        id: text,
        obj,
        field,
        body,
    };
    vec![
        Change::Create([(own, new(value, basis))].into()),
        Change::Text(text),
    ]
}

/// DBを読めなくする。先頭を壊す、半分に切る、表の中身を壊す、消してWALだけを残す
pub fn ruin(root: &Path, how: u32) {
    let mut bytes = fs::read(db(root)).unwrap();
    let half = bytes.len() / 2;
    match how {
        0 => bytes[..100].fill(7),
        1 => bytes.truncate(half),
        2 => bytes[4096..].fill(7),
        _ => return fs::rename(db(root), wal(root)).unwrap(),
    }
    fs::write(db(root), bytes).unwrap();
}

/// DBの本体。WALの内容も、すべて入れる
pub fn body(root: &Path) -> Vec<u8> {
    let sql = "PRAGMA wal_checkpoint(TRUNCATE)";
    raw(root).query_row(sql, [], |_| Ok(())).unwrap();
    fs::read(db(root)).unwrap()
}

/// 本体だけを、前に取っておいたものに替える
pub fn put(root: &Path, bytes: &[u8]) {
    for end in crate::store::BESIDE {
        let _ = fs::remove_file(crate::store::beside(&db(root), end));
    }
    fs::write(db(root), bytes).unwrap();
}

fn min(own: &mut Levels, other: &Levels) {
    own.iter_mut()
        .zip(other)
        .for_each(|(own, other)| *own = *other.min(own));
}

/// `after` で新しく不可になった分だけの値
fn denied(before: &Levels, after: &Levels) -> Levels {
    std::array::from_fn(|at| {
        if after[at] < before[at] {
            after[at]
        } else {
            OPEN[at]
        }
    })
}

/// 起きたこと一つ
struct Past {
    root: Obj,
    denied: Levels,
    alone: bool,
    /// 確定し、記録にも書けた。偽なら、戻した後に効いても効かなくてもよい
    sure: bool,
    /// 確定したが、記録にはまだ書けていない
    late: bool,
    /// 今のDBに反映していない行がある。真なら、確かに反映していない
    gone: Option<bool>,
}

/// ある時点の内容。控えから読む
#[derive(Clone)]
struct Shot {
    own: Backup,
    /// ここまでの履歴は、控えに入っている
    from: usize,
    /// それより前で、反映していないもの
    gone: Vec<usize>,
    /// どの記録の時のものか
    epoch: u32,
    /// 古いと分かり、その後の行のあった記録を失ったDBから作ったか
    partial: bool,
    values: BTreeMap<Obj, Levels>,
    links: BTreeMap<Obj, Vec<Obj>>,
    texts: BTreeSet<String>,
    numbers: BTreeMap<String, u64>,
    revs: BTreeMap<String, (u64, String)>,
}

/// 版の番号と、更新番号
const NUMBERS: &str = "SELECT key || ' ' || last FROM numbers";
const LINKS: &str = "SELECT item || ' ' || source FROM basis";
const TEXTS: &str = "SELECT id FROM texts";

impl Shot {
    fn new(own: Backup, from: usize, gone: Vec<usize>, epoch: u32, partial: bool) -> Self {
        let conn = Connection::open(&own.path).unwrap();
        let mut links: BTreeMap<Obj, Vec<Obj>> = BTreeMap::new();
        for own in rows_of(&conn, LINKS) {
            let (item, source) = own.split_once(' ').unwrap();
            let [item, source] = [item, source].map(|own| Obj::parse(own).unwrap());
            links.entry(item).or_default().push(source);
        }
        let values = values_of(&rows_of(&conn, VALUES));
        let texts = rows_of(&conn, TEXTS).into_iter().collect();
        let numbers = numbers_of(rows_of(&conn, NUMBERS));
        Self {
            own,
            from,
            gone,
            epoch,
            partial,
            values,
            links,
            texts,
            numbers,
            revs: revs_in_backup(&conn),
        }
    }

    /// 控えの後に起きたことを、元を素朴にたどって当てた値。`all` なら、確かでないものも当てる
    fn later(&self, obj: Obj, past: &[Past], all: bool) -> Levels {
        let more = self.gone.iter().map(|at| &past[*at]);
        let past = past[self.from..].iter().chain(more);
        self.follow(obj, self.values[&obj], past.filter(|own| own.sure || all))
    }

    fn follow<'a>(
        &self,
        obj: Obj,
        mut value: Levels,
        past: impl Iterator<Item = &'a Past>,
    ) -> Levels {
        let (mut sources, mut waiting) = (BTreeSet::new(), vec![obj]);
        while let Some(own) = waiting.pop() {
            if sources.insert(own) {
                waiting.extend(self.links.get(&own).into_iter().flatten());
            }
        }
        for own in past {
            if own.root == obj || (!own.alone && sources.contains(&own.root)) {
                min(&mut value, &own.denied);
            }
        }
        value
    }
}

/// 本当の履歴
struct Truth {
    past: Vec<Past>,
    shots: Vec<Shot>,
    epoch: u32,
    /// 控えの場所の、最も新しい控えが指す記録
    newest: u32,
    /// 対象と番号の組と、それを作った操作
    used: BTreeMap<Obj, String>,
    /// 対象ごとの、最後に使った番号。戻しても、減りも、飛びもしない
    numbers: BTreeMap<String, u64>,
    /// 前の操作の後の、更新番号と中身。DBを直に変えた後は、`None`
    revs: Option<BTreeMap<String, (u64, String)>>,
    /// 消した、文章の一部
    erased: BTreeSet<(String, String)>,
    /// 相手から最後に読んだ値
    theirs: BTreeMap<Obj, Levels>,
    /// 戻した後、まだ読み直していない相手の記録
    restored: BTreeSet<Obj>,
    /// 前に取っておいた、DBの本体
    old: Option<Old>,
    /// 確定の前に落ちて、今のDBが覚えていなかった行がある
    gapped: bool,
    /// 今のDBに反映していない行がある。戻すと、今のDBの方が古いとみなされる
    stale: bool,
    /// 今のDBが古く、その後の行のあった記録を失っている。今のDBにあるものも、確かめられない
    doubtful: bool,
    /// 本体が古い写しに替わったまま。戻すまでは、消した文章も見え、番号も戻っている
    swapped: bool,
    /// DBを替えたときの、知識の更新番号。その後に変わっていない知識では、伏せられていても、まだ尋ねていないことがある
    replaced: BTreeMap<String, u64>,
    counts: [usize; 24],
    /// 登録した取り込み元の、使った文書
    documents: Used,
    /// 補えないものがあるまま戻したことがある
    unknown: bool,
}

/// DBの本体と、そのときの内容
#[derive(Clone)]
struct Old {
    bytes: Vec<u8>,
    shot: Shot,
    theirs: BTreeMap<Obj, Levels>,
    restored: BTreeSet<Obj>,
}

impl Truth {
    fn shot(&self, own: Backup) -> Shot {
        let all = self.past.iter().enumerate();
        let gone = all.filter(|(_, own)| own.gone.is_some());
        let gone = gone.map(|(at, _)| at).collect();
        Shot::new(own, self.past.len(), gone, self.epoch, self.doubtful)
    }

    /// 控えを作り、控えの場所のものなら、そのときのDBの本体も取っておく
    fn back_up(&mut self, root: &Path, to: Option<&Path>) {
        let shot = self.shot(back_up(&patient(root), to));
        if to.is_none() {
            self.newest = self.epoch;
            self.old = Some(Old {
                bytes: body(root),
                shot: shot.clone(),
                theirs: self.theirs.clone(),
                restored: self.restored.clone(),
            });
        }
        self.shots.push(shot);
    }

    /// ほかの場所へ写した控えがあるか
    fn copied(&self, root: &Path) -> bool {
        let mut all = self.shots.iter();
        all.any(|own| !own.own.path.starts_with(folder(root)))
    }

    /// 承知の上か、記録が失われて、戻ってきた文章は、消したものから外す
    fn forget_erased(&mut self, store: &Store) {
        let back = rows(store, "SELECT id || ' ' || body FROM texts");
        self.erased.retain(|own| {
            let same = |text: &String| text.starts_with(&own.0) && text.contains(&own.1);
            !back.iter().any(same)
        });
    }

    /// どの操作の後にも成り立つこと
    fn check(&mut self, root: &Path, store: &Store, why: &str) {
        // KBP-33。中身が変わったものは、最後に使った番号の次に、1つだけ上がる。ほかは変わらない
        let found = revs(&raw(root));
        for (key, (rev, content)) in &found {
            let last = self.numbers.get(key).copied().unwrap_or(0);
            if let Some(all) = &self.revs {
                let expected = match all.get(key) {
                    Some((before, same)) if same == content => *before,
                    _ => last + 1,
                };
                assert_eq!(*rev, expected, "{why}: {key} の更新番号");
            }
            self.numbers.insert(key.clone(), last.max(*rev));
        }
        self.revs = Some(found);
        let mut now = BTreeSet::new();
        for own in rows(
            store,
            "SELECT key || ' ' || op_id FROM scopes WHERE side = 'own'",
        ) {
            let (obj, op) = own.split_once(' ').unwrap();
            let first = self
                .used
                .entry(Obj::parse(obj).unwrap())
                .or_insert(op.into());
            assert_eq!(first, op, "{why}: {obj} が別の内容で出てきた");
            let obj = Obj::parse(obj).unwrap();
            now.insert(obj);
            if let Some(part) = obj.part() {
                let last = self.numbers.entry(key(obj)).or_default();
                *last = part.max(*last);
            }
        }
        assert_eq!(numbers_of(rows(store, NUMBERS)), self.numbers, "{why}");
        // 本体が古ければ、失われた版も、まだない版に見える
        let written = |own: &&Obj| match own.kind() {
            Kind::Source | Kind::Proposal => true,
            // 値の行だけの知識もある
            Kind::Knowledge => self.numbers.contains_key(&own.to_string()[..40]),
            _ => false,
        };
        let all = self.used.keys().filter(written);
        let all: Vec<Obj> = all.filter(|_| !self.swapped).copied().collect();
        for (obj, found) in all.iter().zip(opened(store, &all)) {
            let any = now.iter().any(|own| own.id() == obj.id());
            let expected = match now.contains(obj) {
                true => None,
                false if any => Some("lost"),
                false => Some("not_found"),
            };
            assert_eq!(found, expected, "{why}: {obj}");
            self.counts[10] += usize::from(expected == Some("lost"));
        }
        for own in rows(store, "SELECT id || ' ' || body FROM texts") {
            if self.swapped {
                break;
            }
            let (id, body) = own.split_once(' ').unwrap();
            let back = self
                .erased
                .iter()
                .find(|own| own.0 == id && body.contains(&own.1));
            assert_eq!(back, None, "{why}: 消した文章が戻った");
        }
        // 片付けが済んでいれば、控えの中にもない
        let waits = "SELECT text FROM erasing UNION ALL SELECT what FROM unpacked";
        if self.swapped || self.erased.is_empty() || !rows(store, waits).is_empty() {
            return;
        }
        for own in store.backups().unwrap() {
            let conn = Connection::open(&own.path).unwrap();
            let all = rows_of(&conn, "SELECT id || ' ' || body FROM texts");
            for (id, part) in &self.erased {
                let has = |text: &String| text.starts_with(id) && text.contains(part);
                assert!(!all.iter().any(has), "{why}: 消した文章が控えに残った");
            }
        }
    }

    /// 番号は、どの対象でも、使ったことのあるものより大きい
    fn next(&self, store: &Store, number: u128) -> Obj {
        let id = Ulid::from_bits(number);
        let deadline = Instant::now() + Duration::from_secs(60);
        let of = crate::revs::Counter::Version(Kind::Knowledge, id);
        let next = |tx: &rusqlite::Transaction| crate::revs::next_number(tx, of);
        let next = store.read_until(deadline, next).unwrap();
        let own = knowledge(number, next);
        let last = self.used.range(..knowledge(number, LARGEST)).next_back();
        assert!(
            last.is_none_or(|(last, _)| last.id() != id || *last < own),
            "{own:?} {last:?}"
        );
        own
    }

    /// 戻し、値と、断るかどうかが、履歴から決まるものと同じかを確かめる。`late` は、書けていない分が
    /// あるか
    fn restore(
        &mut self,
        root: &Path,
        at: usize,
        crash: Option<&'static str>,
        late: bool,
        why: &str,
    ) {
        // 番号が進むのは、平均で1秒に10まで。一度戻すと、途中で落ちた分も入れて、上限が2000まで進む
        LATER.set(LATER.get() + 210_000);
        let (store, op) = (patient(root), fresh());
        let readable = store.position().is_ok() && dump_or_none(&store).is_some();
        // 読めないDBのファイルは、開いたままだと移せない
        let mut held = readable.then(|| super::reader(root));
        let before = readable.then(|| {
            let texts: BTreeSet<_> = rows(&store, TEXTS).into_iter().collect();
            (values_of(&rows(&store, VALUES)), texts, dump(&store))
        });
        let registered = readable.then(|| super::documents::registered(&store).settings);
        let mut behind = readable && self.stale;
        let shot = &self.shots[at];
        let which = match shot.own.path.starts_with(folder(root)) {
            true => Which::Id(shot.own.id),
            false => Which::File(&shot.own.path),
        };
        // 最も新しい控えが別の記録を指していれば、記録は使われない
        let known = (shot.epoch == self.epoch && self.newest == self.epoch && !shot.partial)
            || !self.doubtful
                && before.as_ref().is_some_and(|(values, texts, _)| {
                    shot.values.keys().all(|obj| values.contains_key(obj))
                        && shot.texts.is_subset(texts)
                });
        let shown = store.preview_restore(&asked(op), which).unwrap();
        assert_eq!(
            shown.unknown.is_empty() && shown.unknown_texts.is_empty(),
            known,
            "{why}"
        );
        assert_eq!(shown.readable, readable, "{why}");
        if !known {
            let refused = restore(&store, op, which, false);
            assert!(
                matches!(refused, Err(ChangeError::Refused(own)) if own.reason == Reason::CannotReapply)
            );
            let left = readable.then(|| dump(&store));
            assert_eq!(left, before.as_ref().map(|own| own.2.clone()), "{why}");
        }
        let mut done = None;
        let mut run = || done = Some(restore(&store, op, which, !known).unwrap());
        let point = crash.unwrap_or("claim:written");
        if crash_at(point, &mut run) {
            self.counts[6] += 1;
            // 前に書けなかった分は、戻す前に足す
            let same = |own: &Vec<String>| {
                let known = |own: &&String| !own.starts_with("unwritten");
                own.iter()
                    .filter(known)
                    .eq(dump(&store).iter().filter(known))
            };
            let left = before.as_ref().is_none_or(|own| same(&own.2));
            assert!(left || point == "restore:written", "{why} {point}");
            // 書き戻した後なら、最初の返事が返る。記録に行を足した後なら、その行は反映していない
            behind |= readable
                && match point {
                    "restore:written" => false,
                    "restore:kept" => late && self.gapped,
                    _ => true,
                };
            run();
        }
        let done = done.unwrap();
        held.get_or_insert_with(|| super::reader(root));
        assert_eq!(done.carried, readable && known && !behind, "{why}");
        let told = done.warnings.contains(&Warning::RestoredUnread);
        assert_eq!(told, !readable, "{why}");
        let again = restore(&store, op, which, !known).unwrap();
        let told = told.then_some(Warning::RestoredUnread).into_iter();
        let warnings = told.collect();
        let first = Restored {
            warnings,
            ..done.clone()
        };
        assert_eq!(again, first);

        let after = values_of(&rows(&store, VALUES));
        assert!(after.keys().eq(shot.values.keys()), "{why}");
        // 文書は、戻した後の登録のとおり。前に読んだ値を引き継げなければ、すべて可から始めたのと同じに伝わる
        self.documents.extend(super::documents::paths(&store));
        super::documents::check(&store, &self.documents, why);
        let sure = known && !behind;
        if sure && let Some(own) = &registered {
            assert_eq!(super::documents::registered(&store).settings, *own, "{why}");
        }
        let anew = self.documents.keys().filter_map(|obj| {
            let kept = before
                .as_ref()
                .filter(|own| sure && own.0.contains_key(obj));
            let kept = kept.map_or(OPEN, |_| self.theirs[obj]);
            let denied = denied(&kept, after.get(obj)?);
            Some(Past {
                root: *obj,
                denied,
                alone: false,
                sure: true,
                late: false,
                gone: None,
            })
        });
        let anew: Vec<Past> = anew.collect();
        let mut more = Vec::new();
        for (obj, value) in &after {
            let now = before.as_ref().and_then(|own| own.0.get(obj));
            let document = self.documents.contains_key(obj);
            match now {
                // 登録がそのまま残れば、値も同じ。そうでなければ、確かに起きた不可が、すべて効いている
                _ if document && sure => assert!(now.is_none_or(|now| now == value), "{why}"),
                Some(now) => {
                    // 今のDBが古ければ、その後に起きたことも当ててから比べる
                    let gone = |sure: bool| {
                        let lost = self.past.iter().filter(|own| own.gone.is_some());
                        let lost = lost.filter(|own| !sure || (own.sure && own.gone == Some(true)));
                        shot.follow(*obj, *now, lost)
                    };
                    let [mut sure, mut all] = match behind {
                        true => [gone(true), gone(false)],
                        false => [*now; 2],
                    };
                    min(&mut sure, &shot.values[obj]);
                    min(&mut all, &shot.values[obj]);
                    for own in [&mut sure, &mut all] {
                        *own = shot.follow(*obj, *own, anew.iter());
                    }
                    let fits = (0..5).all(|at| (all[at]..=sure[at]).contains(&value[at]));
                    assert!(fits, "{why}: {obj} は、控えと今の厳しい方ではない");
                }
                None if known => {
                    // 確かなものはすべて効き、起きていないことでは厳しくならない
                    let sure = shot.later(*obj, &self.past, false);
                    let all = shot.later(*obj, &self.past, true);
                    let [sure, all] = [sure, all].map(|own| shot.follow(*obj, own, anew.iter()));
                    let fits = (0..5).all(|at| (all[at]..=sure[at]).contains(&value[at]));
                    assert!(fits, "{why}: {obj} {value:?} {all:?} {sure:?}");
                    self.counts[0] += 1;
                }
                None => self.counts[1] += 1,
            }
            let denied = denied(now.filter(|_| !behind).unwrap_or(&OPEN), value);
            more.push(Past {
                root: *obj,
                denied,
                alone: true,
                sure: true,
                late: false,
                gone: None,
            });
        }
        // 補えないものがあるか、今のDBが古ければ、今のDBにある記録も、すべて可から始める
        let kept = |obj: &Obj, own: &Levels| {
            let known =
                known && !behind && before.as_ref().is_some_and(|own| own.0.contains_key(obj));
            (*obj, if known { *own } else { OPEN })
        };
        let theirs = after.keys().filter(|obj| !obj.kind().is_own());
        self.theirs = theirs
            .map(|obj| match self.documents.contains_key(obj) {
                true => (*obj, after[obj]),
                false => kept(obj, self.theirs.get(obj).unwrap_or(&OPEN)),
            })
            .collect();
        let sql = "SELECT key || ' ' || their_external || ' ' || their_ai FROM scopes
                   WHERE side = 'peer'";
        assert_eq!(values_of(&rows(&store, sql)), self.theirs, "{why}");
        let peers = self.theirs.keys().copied();
        self.restored = peers
            .filter(|own| !self.documents.contains_key(own))
            .collect();
        // 今のDBを引き継げば、番号は飛ばない。飛ぶのは、今のDBで分からない対象だけ
        let floor: u64 = rows(&store, "SELECT floor || '' FROM meta")[0]
            .parse()
            .unwrap();
        if !readable {
            self.numbers.clear();
        }
        if !done.carried {
            self.numbers.values_mut().for_each(|last| *last = floor);
        }
        for key in shot.numbers.keys() {
            self.numbers.entry(key.clone()).or_insert(floor);
        }
        self.revs = Some(shot.revs.clone());
        // 承知で失ったものは、戻ってよい
        if !known {
            self.forget_erased(&store);
            self.unknown = true;
        }
        self.counts[2 + usize::from(readable)] += 1;
        // 読めないまま、使える記録もなければ、新しく始まる
        self.epoch += u32::from(done.warnings.contains(&Warning::NoteRestarted));
        // 戻す前の控えも、これから戻す控えになる
        if let (true, Some(path)) = (readable, &done.previous) {
            let own = store
                .backups()
                .unwrap()
                .into_iter()
                .find(|own| own.path == *path)
                .unwrap();
            self.shots.push(self.shot(own));
            self.newest = self.epoch;
        }
        self.counts[9] += usize::from(readable && self.swapped);
        (self.gapped, self.stale, self.swapped) = (false, false, false);
        self.doubtful = false;
        self.past.iter_mut().for_each(|own| own.gone = None);
        self.past.extend(more);
    }
}

fn dump_or_none(store: &Store) -> Option<()> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let read =
        |tx: &rusqlite::Transaction| Ok::<_, StoreError>(crate::backup::damage(tx)?.is_empty());
    store
        .read_until(deadline, read)
        .ok()
        .filter(|sound| *sound)
        .map(drop)
}

/// 子のプロセスで行うこと
pub fn child(store: &Store, root: &Path, task: &str) {
    if task == "others" {
        // ほかの製品の値の読み直しと、取り込み元の登録の変更で、交互に厳しくする
        let mut names = Vec::new();
        for at in (1u32..).take_while(|_| !root.join("止める").exists()) {
            names.push(format!("p{at}"));
            let denied = deny(&names.iter().map(String::as_str).collect::<Vec<_>>());
            // 一つ目の記録は積み上げる。回ごとの記録は、後の回で埋め直さないので、落ちれば分かる
            let name = format!("p{at}");
            let each = (at <= EACH).then(|| (each_record(at), deny(&[&name])));
            for (peer, to) in [(obj(Kind::WmhReport, 1), denied.clone())]
                .into_iter()
                .chain(each)
            {
                loop {
                    // 戻す操作が間に入ると、尋ね直しを求められる
                    let read = [reading_in(peer, note(store, peer), to.clone(), [1, 1])];
                    let done = store.reread(fresh(), Time(u64::from(at)), &read);
                    if done.unwrap().again.is_empty() {
                        break;
                    }
                }
            }
            applied(super::documents::set(store, fresh(), &registration(denied)));
            fs::write(root.join("済み"), at.to_string()).unwrap();
        }
        println!("finished");
        return;
    }
    if task == "numbers" {
        // 版を作り続け、版と、返った更新番号を残す
        let text = fs::read_to_string(root.join("対象")).unwrap();
        let known = Obj::parse(&text).unwrap();
        let mut made = String::new();
        while !root.join("止める").exists() {
            let own = write("甲の話、乙の話", deny(&[]), &[]);
            let item = revised_knowledge(store, known, &own).items.remove(0);
            let (version, rev) = (item.obj.part().unwrap(), item.rev.unwrap());
            made.push_str(&format!("{version} {rev}\n"));
            fs::write(root.join("番号"), &made).unwrap();
        }
        println!("finished");
        return;
    }
    if let Some(path) = task.strip_prefix("file:") {
        let op = Ulid::from_bits(1);
        let done = store.restore(&asked(op), fresh(), Which::File(Path::new(path)), false);
        println!("result={}", done.is_ok());
        return;
    }
    if task != "write" {
        let done = store.restore(&asked(id(OP)), fresh(), Which::Id(id(task)), false);
        println!("result={}", done.is_ok());
        return;
    }
    // 一つの操作で、同じ不可を二つのものに足す。時々、控えも作る
    let both = [1, 2].map(|at| knowledge(at, 1));
    for at in (1..).take_while(|_| !root.join("止める").exists()) {
        let name = format!("p{at}");
        applied(change(
            store,
            fresh(),
            tighten(both.map(|own| (own, deny(&[&name])))),
        ));
        if at % 5 == 0 {
            let _ = fs::remove_file(back_up(store, None).path);
        }
        fs::write(root.join("済み"), at.to_string()).unwrap();
    }
    println!("finished");
}

/// 取り込み元の全体の、AIの値だけを変える
fn registration(to: Scope) -> kbp_rules::collection::Edit {
    kbp_rules::collection::Edit {
        scope: kbp_rules::scope::Wanted {
            ai: Some(to.ai),
            external: None,
        },
        ..Default::default()
    }
}

/// 回ごとに一度だけ厳しくする記録の数
const EACH: u32 = 8;

fn each_record(at: u32) -> Obj {
    obj(Kind::WmhReport, 100 + u128::from(at))
}

/// KBP-34。ほかの製品の値の読み直しと取り込み元の登録の変更が続く間に戻しても、どちらで厳しくした分も残る
#[test]
fn kbp_34_a_restore_beside_rereading_and_registering_loosens_nothing() {
    use super::documents::{begin, check, known, registered};
    let dir = TempDir::new("others-overlap");
    let root = made(&dir, "root");
    let store = patient(&root);
    let used = begin(&store);
    let peer = obj(Kind::WmhReport, 1);
    let peers: Vec<_> = [peer]
        .into_iter()
        .chain((1..=EACH).map(each_record))
        .collect();
    for own in &peers {
        super::scopes::reread(&store, 1, *own, deny(&[]));
    }
    let from_peer = [(knowledge(1, 1), new(deny(&[]), &peers))];
    applied(change(
        &store,
        fresh(),
        vec![Change::Create(from_peer.into())],
    ));
    let from_document = known(&store, "docs/a.md");
    let own = back_up(&store, None);
    let mut child = Process::start(&root, None, Some(("restore", "others")));
    let done = || {
        let text = fs::read_to_string(root.join("済み")).unwrap_or_default();
        text.parse::<u32>().unwrap_or(0)
    };
    for _ in 0..2 {
        let before = done();
        let started = Instant::now();
        while done() < before + 1 {
            assert!(started.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(5));
        }
        restore(&store, fresh(), Which::Id(own.id), false).unwrap();
    }
    fs::write(root.join("止める"), "").unwrap();
    child.wait_for("finished");
    let names: Vec<_> = (1..=done()).map(|at| format!("p{at}")).collect();
    let all = deny(&names.iter().map(String::as_str).collect::<Vec<_>>()).ai;
    for own in [peer, knowledge(1, 1), from_document] {
        let kept = now(&store, own).unwrap().ai;
        assert_eq!(kept, all, "{own}");
    }
    assert_eq!(registered(&store).settings.scope.ai, all);
    for at in 1..=done().min(EACH) {
        let kept = now(&store, each_record(at)).unwrap().ai;
        assert_eq!(kept, deny(&[&format!("p{at}")]).ai, "{at}");
    }
    check(&store, &used, "戻した後");
}

const SECRET: &str = "架空の秘密";

/// 知識1に文章を付け、控えを取り、知識2とその先を作り、もう一つ控えを取り、消して、厳しくした。
/// `size` は、文章の長さ。途中で止める試験では、一度に写しきれない大きさにする
fn prepared(root: &Path, size: usize) -> [Backup; 2] {
    let store = patient(root);
    let peer = obj(Kind::WmhReport, 1);
    super::scopes::reread(&store, 1, peer, deny(&[]));
    let body = SECRET.to_owned() + &"長い文章".repeat(size);
    let made = with_text(knowledge(1, 1), deny(&[]), &[peer], id(OP), &body);
    applied(change(&store, fresh(), made));
    let old = back_up(&store, None);
    let made = [
        (knowledge(1, 2), &peer),
        (knowledge(2, 1), &knowledge(1, 1)),
    ];
    let made = made.map(|(own, basis)| (own, new(deny(&[]), &[*basis])));
    applied(change(&store, fresh(), vec![Change::Create(made.into())]));
    let newer = back_up(&store, None);
    assert!(redact(&store, id(OP), SECRET));
    applied(change(
        &store,
        fresh(),
        tighten([(knowledge(1, 2), deny(&["claude"]))]),
    ));
    let used = Change::Create([(knowledge(1, 3), new(deny(&[]), &[]))].into());
    applied(change(&store, fresh(), vec![used]));
    [old, newer]
}

fn bodies(store: &Store) -> Vec<String> {
    rows(
        store,
        "SELECT replace(body, '長い文章', '') FROM texts WHERE field = 'reason'",
    )
}

/// 古い控えに戻し、その後で新しい控えに戻す。`docs/detail.md` 9章の、直すもののすべて
#[test]
fn kbp_34_an_old_backup_then_a_newer_one_keeps_denials_and_numbers() {
    let dir = TempDir::new("twice");
    for broken in [false, true] {
        let root = made(&dir, &format!("twice-{broken}"));
        let store = patient(&root);
        let [old, newer] = prepared(&root, 1);
        let name = Claim::Name(Name::new("後の人").unwrap());
        let person = NewActor::Name(Name::new("後の人").unwrap(), ActorKind::Person);
        let own = request(Operation::ActorAdd, Some(owner()));
        let add = |now: &crate::Now| add(&mut fresh, &own, &now.actors, &now.caller, &person);
        applied(store.change(&own, &json!({}), add));

        let shown = store
            .preview_restore(&asked(fresh()), Which::Id(old.id))
            .unwrap();
        let versions = [1, 2, 3].map(|at| knowledge(1, at));
        assert_eq!(shown.lost, [versions[1], versions[2], knowledge(2, 1)]);
        assert_eq!((shown.lost_actors.len(), shown.redacted), (1, vec![id(OP)]));
        assert_eq!((shown.unknown, shown.carried), (vec![], true));
        // 控えにいない人と、エージェントは戻せない
        let mut other = asked(fresh());
        other.given.actor_arg = Some(name);
        let refused = |own: &Request| store.restore(own, fresh(), Which::Id(old.id), true);
        assert_eq!(refused(&other), Err(Reason::RestorerNotInBackup.into()));
        let mut agent = asked(fresh());
        agent.given.reader_env = Some(Reader::parse("ai:claude").unwrap());
        assert_eq!(refused(&agent), Err(Reason::RestoreNeedsPerson.into()));

        let (peer, first) = (obj(Kind::WmhReport, 1), fresh());
        let (late, before) = (note(&store, peer), store.position().unwrap());
        let once = restore(&store, first, Which::Id(old.id), false).unwrap();
        assert_eq!((once.redacted, once.carried), (1, true));
        assert_eq!(bodies(&store), ["［消去］"]);
        assert_eq!(
            rows(
                &store,
                "SELECT count(*) || '' FROM operations WHERE input IS NULL"
            ),
            ["2"]
        );
        // 前の位置と、戻す前に尋ねた答えは使えない
        let all = std::num::NonZeroU32::MAX;
        let changes = |from| store.changes(from, &[EventKind::Redacted], all);
        assert_eq!(changes(before), Err(Reason::Resync.into()));
        let from = crate::Position {
            seq: old.position.seq,
            ..once.position
        };
        assert_eq!(changes(from).unwrap().items[0].op, first);
        let late = crate::Reads {
            count: note(&store, peer).count,
            ..late
        };
        let read = [reading_in(peer, late, deny(&[]), [1, 1])];
        assert_eq!(
            store.reread(fresh(), Time(NOW), &read).unwrap().again,
            [peer]
        );

        // 失われた番号は、DBも受けない
        let use_ = |own| {
            change(
                &store,
                fresh(),
                vec![Change::Create([(own, new(deny(&[]), &[]))].into())],
            )
        };
        for used in [versions[1], versions[2], knowledge(2, 1)] {
            assert!(use_(used).is_err(), "{used}");
        }
        applied(use_(knowledge(1, 4)));
        super::scopes::reread(&store, 1, peer, deny(&["codex"]));
        if broken {
            ruin(&root, 1);
        }
        let twice = restore(&store, fresh(), Which::Id(newer.id), false).unwrap();
        assert_eq!(twice.carried, !broken);
        assert_eq!(now(&store, versions[0]), Some(deny(&["codex"])));
        assert_eq!(now(&store, versions[1]), Some(deny(&["claude", "codex"])));
        // 今のDBになく、今のDBにある知識を元にしたもの
        assert_eq!(now(&store, knowledge(2, 1)), Some(deny(&["codex"])));
        assert_eq!(bodies(&store), ["［消去］"]);
        let next = rows(&store, "SELECT floor || '' FROM meta").remove(0);
        assert_eq!(next, if broken { "1000" } else { "4" });
        // 読めれば、対象ごとに続きから。初めの控えに戻して対象ごと失われた間も、番号は残っている
        let last = |own| numbers_of(rows(&store, NUMBERS))[&key(own)];
        let expected = if broken { [1000; 2] } else { [4, 1] };
        assert_eq!([versions[0], knowledge(2, 1)].map(last), expected);
        if broken {
            // 失われたかもしれない対象では、`floor` までの版を作れない。新しい対象は、1から続けてよい
            for number in [2, 1000] {
                assert!(use_(knowledge(3, number)).is_err(), "{number}");
            }
            applied(use_(knowledge(3, 1)));
            applied(use_(knowledge(3, 2)));
        } else {
            // 別の控えに戻した後でも、前の操作を送り直せば、最初の返事が返る
            let again = restore(&store, first, Which::Id(old.id), false).unwrap();
            assert_eq!(again.position, once.position);
            assert_eq!(store.position().unwrap(), twice.position);
        }
    }
}

/// KBP-33、34。決めた所のすべてで強制終了する。今のDBが読めれば、戻す前のままか、戻し終えている。
/// 読めなければ、読めないままか、戻し終えている。どちらも、送り直せば戻し終わり、二度は戻さない
#[test]
fn kbp_34_stopped_anywhere_a_restore_can_be_sent_again() {
    let dir = TempDir::new("restore-stop");
    let base = made(&dir, "base");
    let [_, newer] = prepared(&base, 25_000);
    std::thread::scope(|scope| {
        for broken in [false, true] {
            let moved = ["restore:aside", "restore:cleared", "restore:placed"];
            let live = ["restore:kept", "restore:writing", "restore:written"];
            for point in POINTS.iter().filter(|own| {
                let used = ["restore:", "backup:", "note:written", "note:synced"];
                let skipped = ["backup:noted", "backup:removed"];
                used.iter().any(|start| own.starts_with(start))
                    && !skipped.contains(own)
                    && !(if broken { &live } else { &moved }).contains(own)
                    && !(broken && own.starts_with("backup:"))
            }) {
                let root = dir.join(format!("{broken}-{}", point.replace(':', "-")));
                copy_to(&base, &root);
                // 記録に、動かした先の場所を書く
                applied(change(&patient(&root), fresh(), vec![]));
                if broken {
                    // 本体だけなら読めて、最後の変更がない。壊れているのは、WALの中だけ
                    let conn = raw(&root);
                    let sql =
                        "PRAGMA wal_checkpoint(TRUNCATE); PRAGMA ignore_check_constraints = 1;";
                    conn.execute_batch(sql).unwrap();
                    applied(change(
                        &patient(&root),
                        fresh(),
                        tighten([(knowledge(1, 1), deny(&["gpt"]))]),
                    ));
                    conn.execute("UPDATE meta SET generation = 'x'", [])
                        .unwrap();
                }
                scope.spawn(move || {
                    let store = patient(&root);
                    let before = (!broken).then(|| dump(&store));
                    let task = newer.id.to_string();
                    let mut child = Process::start(&root, Some(point), Some(("restore", &task)));
                    child.wait_for(REACHED);
                    child.kill();
                    let done = ["restore:written", "restore:placed"].contains(point);
                    if done || !broken {
                        assert_eq!(before == Some(dump(&store)), !done, "{point}");
                    } else {
                        assert!(store.position().is_err(), "{point}");
                        assert!(
                            init_with(&store, OTHER_GENERATION, fresh()).is_err(),
                            "{point}"
                        );
                    }
                    let position = store.position();
                    let again = |op| restore(&store, op, Which::Id(newer.id), false).unwrap();
                    let own = again(id(OP));
                    // 記録に行を足した後なら、今のDBの方が古いのと見分けられず、番号を飛ばす
                    let noted = [
                        "note:written",
                        "note:synced",
                        "restore:noted",
                        "restore:ready",
                    ];
                    let noted = noted.contains(point) || *point == "restore:writing";
                    assert_eq!(position.as_ref() == Ok(&own.position), done, "{point}");
                    assert_eq!(
                        (again(id(OP)).position, own.carried),
                        (own.position, !broken && !noted)
                    );
                    assert_eq!(bodies(&store), ["［消去］"], "{point}");
                    assert_eq!(now(&store, knowledge(1, 2)), Some(deny(&["claude"])));
                    let last = now(&store, knowledge(1, 1)).unwrap();
                    assert_eq!(last, deny(if broken { &["gpt"] } else { &[] }), "{point}");
                    // 続けて変更でき、作りかけは残らない
                    applied(change(
                        &store,
                        fresh(),
                        tighten([(knowledge(1, 1), deny(&["agy"]))]),
                    ));
                    let left = contents(&root).into_iter().map(|own| own.0);
                    assert!(!left.into_iter().any(|own| own.contains("new-")), "{point}");
                    // 移し終えてから止まっていれば、移すものはもうない
                    let moved = own.previous.map(|own| own.is_dir());
                    let expected = (*point != "restore:cleared").then_some(broken);
                    assert_eq!(moved, expected, "{point}");
                });
            }
        }
    });
}

/// 戻している間に、ほかのプロセスが変更と控えを続け、読み続ける。混ざった内容も、直す前の内容も
/// 見えず、確定した不可は一つも消えない
#[test]
fn kbp_34_a_restore_overlaps_changes_backups_and_readers() {
    let dir = TempDir::new("restore-overlap");
    let root = made(&dir, "root");
    let store = patient(&root);
    let both = [1, 2].map(|at| knowledge(at, 1));
    let body = SECRET.to_owned() + &"長い文章".repeat(25_000);
    let mut made = with_text(both[0], deny(&[]), &[], id(OP), &body);
    made.push(Change::Create([(both[1], new(deny(&[]), &[]))].into()));
    applied(change(&store, fresh(), made));
    let old = back_up(&store, None);
    applied(change(
        &store,
        fresh(),
        tighten(both.map(|own| (own, deny(&["first"])))),
    ));
    assert!(redact(&store, id(OP), SECRET));

    let mut child = Process::start(&root, None, Some(("restore", "write")));
    let stop = root.join("止める");
    let reads = AtomicU64::new(0);
    // 書いている途中なら、空に見える
    let written = || {
        let own = fs::read_to_string(root.join("済み")).unwrap_or_default();
        own.parse::<u64>().unwrap_or(0)
    };
    std::thread::scope(|scope| {
        let reading = scope.spawn(|| {
            let (mut seen, mut last) = (BTreeSet::new(), 0);
            while !stop.exists() {
                let sql = "SELECT meta.generation || ' ' || group_concat(ai, ' ') || ' ' ||
                                  (SELECT min(substr(body, 1, 5)) FROM texts WHERE field = 'reason')
                           FROM meta, scopes";
                let all = rows(&store, sql).remove(0);
                let all: Vec<_> = all.split(' ').collect();
                assert_eq!((all[1], all[3]), (all[2], "［消去］長"), "{:?}", &all[3..]);
                assert!(all[1].contains("first"));
                // 不可は、減らない
                let count = all[1].matches("deny").count();
                assert!(count >= last);
                (last, _) = (count, seen.insert(all[0].to_owned()));
                reads.fetch_add(1, Ordering::Relaxed);
            }
            seen.len()
        });
        for _ in 0..5 {
            restore(&store, fresh(), Which::Id(old.id), false).unwrap();
            // 混んでいても、戻すたびに、書く側も読む側も進むようにする
            let (wrote, read) = (written(), reads.load(Ordering::Relaxed));
            let started = Instant::now();
            while written() <= wrote || reads.load(Ordering::Relaxed) < read + 2 {
                assert!(!reading.is_finished() && started.elapsed() < Duration::from_secs(60));
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        fs::write(&stop, "").unwrap();
        child.wait_for("finished");
        assert!(reading.join().unwrap() > 3);
    });
    let count = written() as usize;
    assert!(count >= 5, "{count}");
    let ai = now(&store, both[0]).unwrap().ai;
    assert_eq!(ai.except().count(), count + 1);
}

/// 壊れたDBは、どの壊れ方でも、ファイルを残して戻せる。形が新しいDBと、壊れた控えでは断り、何も
/// 変えない。途中で切れた記録は使わない。控えがあってDBがなければ、`init` を断る
#[test]
fn kbp_34_what_cannot_be_trusted_is_not_used() {
    let dir = TempDir::new("untrusted");
    let base = made(&dir, "base");
    let [old, newer] = prepared(&base, 2_000);
    let copy = |name: &str| {
        let root = dir.join(name);
        copy_to(&base, &root);
        // 記録に、動かした先の場所を書く
        applied(change(&patient(&root), fresh(), vec![]));
        (patient(&root), root)
    };
    let refused =
        |store: &Store, reason: Reason| match restore(store, fresh(), Which::Id(old.id), false) {
            Err(ChangeError::Refused(own)) => assert_eq!(own.reason, reason),
            other => panic!("{other:?}"),
        };
    for how in 0..4 {
        let (store, root) = copy(&format!("ruined-{how}"));
        ruin(&root, how);
        let left =
            [db(&root), wal(&root)].map(|own| fs::read(own).ok().filter(|own| !own.is_empty()));
        assert!(init_with(&store, OTHER_GENERATION, fresh()).is_err());
        let own = restore(&store, fresh(), Which::Id(old.id), false).unwrap();
        assert_eq!(
            (own.carried, own.warnings),
            (false, vec![Warning::RestoredUnread])
        );
        let moved = ["kbp.sqlite3", "kbp.sqlite3-wal"]
            .map(|own_| own.previous.as_ref().unwrap().join(own_));
        assert!(moved.map(|own| fs::read(own).ok().filter(|own| !own.is_empty())) == left);
        assert_eq!(bodies(&store), ["［消去］"]);
    }

    let (store, root) = copy("newer");
    set_newer(&Connection::open(db(&root)).unwrap());
    let before = contents(&root);
    let own = restore(&store, fresh(), Which::Id(old.id), true);
    assert!(matches!(
        own,
        Err(ChangeError::Store(StoreError::NewerSchema { .. }))
    ));
    assert!(contents(&root) == before);

    let (store, root) = copy("backup");
    let path = folder(&root)
        .join("backups")
        .join(old.path.file_name().unwrap());
    let mut bytes = fs::read(&path).unwrap();
    let at = bytes.len() - 8192;
    bytes[at..].fill(7);
    fs::write(&path, bytes).unwrap();
    refused(&store, Reason::BackupBroken);
    // ほかの控えからは戻せる
    restore(&store, fresh(), Which::Id(newer.id), false).unwrap();

    // 新しい控えが指す行がなくなった記録。DBがなければ、何が失われたか分からない
    let (store, root) = copy("cut");
    let lines = fs::read_to_string(file(&root)).unwrap();
    let n = usize::try_from(newer.note.as_ref().unwrap().n).unwrap();
    let cut: Vec<_> = lines.split_inclusive('\n').take(n).collect();
    fs::write(file(&root), cut.concat()).unwrap();
    fs::remove_file(db(&root)).unwrap();
    assert_eq!(
        init_with(&store, OTHER_GENERATION, fresh()),
        Err(Reason::BackupsLeft.into())
    );
    refused(&store, Reason::CannotReapply);

    // 何もない場所へ、写した控えから戻す
    let out = dir.join("out");
    fs::create_dir(&out).unwrap();
    let copied = back_up(&patient(&base), Some(&out));
    let store = patient(&dir.join("fresh"));
    let which = Which::File(&copied.path);
    let own = restore(&store, fresh(), which, false);
    assert!(own.is_err() && store.position() == Err(StoreError::Missing));
    let own = restore(&store, fresh(), which, true).unwrap();
    assert_eq!((own.previous, own.carried), (None, false));
    let floor: u64 = rows(&store, "SELECT floor || '' FROM meta")[0]
        .parse()
        .unwrap();
    assert!(floor >= (NOW - 1_767_225_600_000) / 100, "{floor}");
    applied(change(&store, fresh(), vec![]));
}

/// 報告を元にした知識が一つと、その文章だけの、小さい領域
fn small(dir: &TempDir, name: &str) -> (Store, PathBuf) {
    let root = made(dir, name);
    let (store, peer) = (patient(&root), obj(Kind::WmhReport, 1));
    super::scopes::reread(&store, 1, peer, deny(&[]));
    let own = with_text(
        knowledge(1, 1),
        deny(&[]),
        &[peer],
        id(OP),
        "甲の話、乙の話",
    );
    applied(change(&store, fresh(), own));
    (store, root)
}

pub fn again(store: &Store, own: &Backup) -> Restored {
    restore(store, fresh(), Which::Id(own.id), false).unwrap()
}

/// 世代のない文書でも、戻した後の最初の読み直しでは、保った不可を消さない
#[test]
fn kbp_34_a_document_keeps_its_denial_after_a_restore() {
    let dir = TempDir::new("document");
    let (store, _) = small(&dir, "root");
    let doc = obj(Kind::Document, 1);
    let read = |value: &Scope| drop(super::scopes::reread(&store, 1, doc, value.clone()));
    let (open, closed) = (deny(&[]), deny(&["codex"]));
    read(&open);
    let own = back_up(&store, None);
    read(&closed);
    again(&store, &own);
    read(&open);
    assert_eq!(now(&store, doc), Some(closed.clone()));
    // その後は、文書の側で変わったとおりにする
    read(&closed);
    read(&open);
    assert_eq!(now(&store, doc), Some(open));
}

/// 外へ写した場所は、戻しても残り、写した操作の送り直しにも、最初と同じものを返す
#[test]
fn kbp_21_copies_elsewhere_are_kept_after_a_restore() {
    let dir = TempDir::new("copies");
    let (store, _) = small(&dir, "root");
    let [out, other] = ["out", "other"].map(|own| dir.join(own));
    fs::create_dir(&out).unwrap();
    fs::create_dir(&other).unwrap();
    let own = back_up(&store, None);
    let asked = request(Operation::BackupCreate, Some(owner()));
    let first = store.back_up(&asked, Some(&out)).unwrap();
    for _ in 0..2 {
        again(&store, &own);
        assert_eq!(rows(&store, "SELECT place || done FROM copies").len(), 1);
        assert_eq!(store.back_up(&asked, Some(&out)).as_ref(), Ok(&first));
        for to in [Some(&*other), None] {
            assert_eq!(store.back_up(&asked, to), Err(Reason::OpMismatch.into()));
        }
    }
}

/// 本体だけが古い写しに替わっていても、記録にある、その後の不可と消去は消えない
#[test]
fn kbp_34_an_older_database_does_not_undo_what_was_noted() {
    let dir = TempDir::new("older-body");
    let (store, root) = small(&dir, "root");
    let (own, k, old) = (back_up(&store, None), knowledge(1, 1), body(&root));
    applied(change(&store, fresh(), tighten([(k, deny(&["codex"]))])));
    assert!(redact(&store, id(OP), "甲"));
    put(&root, &old);
    let done = again(&store, &own);
    assert_eq!(now(&store, k), Some(deny(&["codex"])));
    assert_eq!(bodies(&store), ["［消去］"]);
    assert_eq!(
        (done.carried, rows(&store, "SELECT floor || '' FROM meta")),
        (false, vec!["1000".into()])
    );

    // 記録に行が増えていなくても、同じ世代の控えにあるものが今のDBになければ、今のDBの方が古い
    let old = body(&root);
    let made = Change::Create([(knowledge(2, 1), new(deny(&[]), &[]))].into());
    applied(change(&store, fresh(), vec![made]));
    let own = back_up(&store, None);
    put(&root, &old);
    assert!(!again(&store, &own).carried);
}

fn restore_at(store: &Store, at: u64, which: Which, accept: bool) -> Result<Restored, ChangeError> {
    let own = Request {
        at: Time(at),
        ..asked(fresh())
    };
    store.restore(&own, fresh(), which, accept)
}

/// KBP-7、34。戻すと、不可は残り、人が認めた範囲と変更案は、控えのものになる。戻す操作では尋ねず、戻した後に変わった知識から尋ねる。
/// 控えの後に、本人が伏せると決めたことは失われるので、それも尋ねる
#[test]
fn kbp_7_after_a_restore_a_changed_knowledge_is_asked_again() {
    use super::visible::{hide, set, unsettled};
    let dir = TempDir::new("restore-asks");
    let root = made(&dir, "root");
    let store = patient(&root);
    super::review::join(&store);
    let write = || super::knowledge::made(&store, &super::knowledge::write("元", deny(&[]), &[]));
    let [one, two] = [write(), write()];
    let shot = back_up(&store, None);
    applied(hide(&store, one, fresh()));
    applied(set(&store, two, &deny(&["codex"]), false, fresh()));
    let left = || -> Vec<Ulid> {
        let all = unsettled(&raw(&root)).into_iter();
        all.map(|own| own.0).collect()
    };
    assert_eq!(left(), []);
    restore(&store, fresh(), Which::Id(shot.id), false).unwrap();
    for own in [one, two] {
        assert_eq!(now(&store, own), Some(deny(&["codex"])));
    }
    assert_eq!(left(), [one.id(), two.id()]);
    applied(set(&store, one, &deny(&["agy"]), true, fresh()));
    assert_eq!(left(), [two.id()]);
    let add = kbp_rules::mark::Act::Add;
    applied(super::mark::put(&store, two.id(), add));
    assert_eq!(left(), []);
    let open = "SELECT count(*) || '' FROM proposals WHERE restores = 1 AND state = 'open'";
    assert_eq!(rows(&store, open), ["2"]);
}

/// 戻すこと自体で不可に戻った登録が、その後に、緩めた後の控えから戻しても緩まないか。`twice` は、間に、DBがもう一度壊れるのでなく、
/// 古い写しに替わる。`lacks` は、今のDBが古い写しに替わり、初めの控えには登録がない
fn a_closed_registration_stays(name: &str, twice: bool, lacks: bool) {
    use super::documents::{registered, set};
    let own = |names: &[&str]| kbp_rules::collection::Edit {
        scope: kbp_rules::scope::Wanted {
            ai: Some(deny(names).ai),
            external: None,
        },
        ..Default::default()
    };
    let dir = TempDir::new(name);
    let root = &made(&dir, "root");
    let store = patient(root);
    let first = back_up(&store, None);
    applied(super::collection::register(&store, fresh(), "a"));
    let early = body(root);
    applied(set(&store, fresh(), &own(&["codex"])));
    let closed = back_up(&store, None);
    applied(set(&store, fresh(), &own(&[])));
    let open = back_up(&store, None);
    let late = body(root);
    let is_closed = || registered(&store).settings.scope == deny(&["codex"]);
    assert!(!is_closed());

    if lacks {
        put(root, &early);
    } else {
        ruin(root, 0);
    }
    let from = if lacks { &first } else { &closed };
    restore(&store, fresh(), Which::Id(from.id), false).unwrap();
    assert!(is_closed());

    if twice {
        put(root, &late);
    } else {
        ruin(root, 0);
    }
    restore(&store, fresh(), Which::Id(open.id), false).unwrap();
    assert!(is_closed(), "緩んだ");
}

/// KBP-34。取り込み元の登録も、戻すこと自体で不可に戻れば、その後に新しい控えから戻しても、緩まない
#[test]
fn kbp_34_a_registration_closed_by_a_restore_stays_closed() {
    a_closed_registration_stays("registration", false, false);
}

/// KBP-34。その後に、DBが古い写しに替わったときも同じ
#[test]
fn kbp_34_a_registration_closed_by_a_restore_outlives_an_older_database() {
    a_closed_registration_stays("registration-old", true, false);
}

/// KBP-34。古い写しに替わったDBにだけある登録に、記録の不可を当てたときも同じ
#[test]
fn kbp_34_a_registration_missing_from_the_backup_stays_closed() {
    a_closed_registration_stays("registration-only", false, true);
}

/// KBP-33。写した控えだけから戻し、改訂し、同じ日のうちに、DBも記録も失って、同じ写しからもう一度戻しても、
/// 同じ番号は別の内容に付かない。時計が控えより前なら、番号を決められないので、何も変えない
#[test]
fn kbp_33_a_second_restore_from_the_same_copy_uses_new_numbers() {
    let dir = TempDir::new("second");
    let root = made(&dir, "root");
    let store = patient(&root);
    let report = obj(Kind::WmhReport, 1);
    super::scopes::reread(&store, 1, report, deny(&[]));
    let written = write("元", deny(&[]), &[report]);
    let k = made_knowledge(&store, &written);
    let s = made_one(put_source(&store, None, &given("元", &deny(&[]))));
    let p = applied(propose(&store, &draft_of("元", None, &[report], &[]), None));
    let p = p.items[0].obj;
    let out = dir.join("out");
    fs::create_dir(&out).unwrap();
    let own = back_up(&store, Some(&out));
    let which = Which::File(&own.path);

    let place = dir.join("fresh");
    let store = patient(&place);
    let early = restore_at(&store, own.at.0 - 1, which, true);
    assert_eq!(early, Err(Reason::ClockBehind.into()));
    assert_eq!(store.position(), Err(StoreError::Missing));
    let mut used: BTreeMap<String, u64> = BTreeMap::new();
    for minute in [1, 2, 3] {
        // DBも、控えの場所の記録と控えも、すべて失う
        let _ = fs::remove_dir_all(folder(&place));
        restore_at(&store, own.at.0 + minute * 60_000, which, true).unwrap();
        revised_knowledge(&store, k, &written);
        made_one(put_source(&store, Some(s), &given("次", &deny(&[]))));
        applied(propose(
            &store,
            &draft_of("次", None, &[report], &[]),
            Some(p),
        ));
        let now = numbers_of(rows(&store, NUMBERS));
        for own in [k, s, p].map(key) {
            // 版と、資料のほかは更新番号も
            for key in [own.clone(), own.trim_end_matches('@').into()] {
                let Some(last) = now.get(&key) else {
                    assert!(key.starts_with("kbp:source"), "{key}");
                    continue;
                };
                let before = used.insert(key.clone(), *last);
                assert!(
                    before.is_none_or(|own| own < *last),
                    "{key} {before:?} {last}"
                );
            }
        }
    }
    assert_eq!(used.len(), 5);
}

/// KBP-33。作った日時の違う二つの写しを、古い方から順に戻しても、番号は後へ進む。どちらの写しから戻しても、同じ
/// 基準から始まる
#[test]
fn kbp_33_copies_made_at_different_times_share_one_scale() {
    let dir = TempDir::new("two-copies");
    let root = made(&dir, "root");
    let store = patient(&root);
    let written = write("元", deny(&[]), &[]);
    let k = made_knowledge(&store, &written);
    let copies = ["old", "newer"].map(|name| {
        let to = dir.join(name);
        fs::create_dir(&to).unwrap();
        let own = back_up(&store, Some(&to));
        LATER.set(LATER.get() + 9 * DAY);
        own
    });
    let place = dir.join("fresh");
    let store = patient(&place);
    // 番号が32ビットに入らない年まで進める
    let start = copies[1].at.0 + 20 * 365 * DAY;
    let mut last = 0;
    for (at, own) in [0, 1, 0].into_iter().enumerate() {
        let _ = fs::remove_dir_all(folder(&place));
        let time = start + at as u64 * 1000;
        restore_at(&store, time, Which::File(&copies[own].path), true).unwrap();
        let now = revised_knowledge(&store, k, &written).items[0].obj;
        assert!(now.part().unwrap() > last, "{at}: {now} {last}");
        assert!(now.part().unwrap() > u64::from(u32::MAX), "{now}");
        assert_eq!(opened(&store, &[now]), [None]);
        last = now.part().unwrap();
    }
}

/// KBP-33、34。本体が古い写しに替わり、記録の途中も欠けていれば、読める行から古いと分かる。承知しなければ断り、
/// 承知しても番号を引き継がない。間に別の操作が入っても、戻す途中で止まっても、忘れない
#[test]
fn kbp_34_an_older_database_is_noticed_from_a_broken_record() {
    let dir = TempDir::new("older-broken");
    for how in ["direct", "changed", "stopped"] {
        let (store, root) = small(&dir, how);
        let (own, old) = (back_up(&store, None), body(&root));
        let k = |version| knowledge(1, version);
        let new = |own| Change::Create([(own, new(deny(&[]), &[]))].into());
        applied(change(&store, fresh(), vec![new(k(2))]));
        for name in ["codex", "agy", "gpt"] {
            super::scopes::reread(&store, 1, obj(Kind::WmhReport, 1), deny(&[name]));
        }
        let text = fs::read_to_string(file(&root)).unwrap();
        let mut lines: Vec<_> = text.split_inclusive('\n').collect();
        lines.remove(lines.len() - 2);
        fs::write(file(&root), lines.concat()).unwrap();
        put(&root, &old);
        if how == "changed" {
            applied(change(&store, fresh(), vec![]));
        }
        let which = Which::Id(own.id);
        let shown = store.preview_restore(&asked(fresh()), which).unwrap();
        assert!(shown.unknown.contains(&k(1)) && !shown.carried, "{how}");
        let refused = restore(&store, fresh(), which, false);
        assert!(
            matches!(refused, Err(ChangeError::Refused(own)) if own.reason == Reason::CannotReapply),
            "{how}"
        );
        let op = fresh();
        if how == "stopped" {
            let run = || drop(restore(&store, op, which, true));
            assert!(crash_at("restore:kept", run));
        }
        let done = restore(&store, op, which, true).unwrap();
        assert!(!done.carried, "{how}");
        assert!(change(&store, fresh(), vec![new(k(2))]).is_err(), "{how}");
        if how == "direct" {
            // 読める行の不可は、当て直す
            assert!(now(&store, k(1)).unwrap().ai.except().count() > 0);
        }
    }
}

/// 承知しなければ断り、承知しても番号を引き継がない
fn needs_consent(store: &Store, which: Which, why: &str) {
    let refused = restore(store, fresh(), which, false);
    assert!(
        matches!(&refused, Err(ChangeError::Refused(own)) if own.reason == Reason::CannotReapply),
        "{why}: {refused:?}"
    );
    let done = restore(store, fresh(), which, true).unwrap();
    assert!(!done.carried, "{why}");
}

fn version_two() -> Vec<Change> {
    vec![Change::Create(
        [(knowledge(1, 2), new(deny(&[]), &[]))].into(),
    )]
}

/// KBP-33、34。記録が始め直されていても、手元に残る新しい控えから、今のDBが古いと分かる。間に別の操作が入っても、
/// 控えを作っても忘れない。版を作っただけで、変化の残らない場面でも同じ
#[test]
fn kbp_34_an_older_database_is_noticed_from_a_newer_backup() {
    let dir = TempDir::new("older-backup");
    for how in ["direct", "created", "changed", "backed-up"] {
        let (store, root) = small(&dir, how);
        let (own, old) = (back_up(&store, None), body(&root));
        applied(change(&store, fresh(), version_two()));
        if how != "created" {
            let codex = tighten([(knowledge(1, 1), deny(&["codex"]))]);
            applied(change(&store, fresh(), codex));
        }
        fs::remove_file(file(&root)).unwrap();
        applied(change(&store, fresh(), vec![]));
        back_up(&store, None);
        put(&root, &old);
        match how {
            // 操作が増えて、数では分からなくなっても
            "changed" => {
                for _ in 0..5 {
                    applied(change(&store, fresh(), vec![]));
                }
            }
            "backed-up" => drop(back_up(&store, None)),
            _ => {}
        }
        needs_consent(&store, Which::Id(own.id), how);
        assert!(
            change(&store, fresh(), version_two()).is_err(),
            "{how}: 使った番号"
        );
    }
}

/// 控えを使用中にする。返した接続を閉じるまで、読めない
fn hold(path: &Path) -> rusqlite::Connection {
    let own = rusqlite::Connection::open(path).unwrap();
    own.execute_batch("BEGIN EXCLUSIVE").unwrap();
    own
}

/// KBP-34。記録を始め直すときに、先に進んだ控えが使用中でも壊れていても、今のDBが古いかもしれないことを忘れない
#[test]
fn kbp_34_a_newer_backup_that_cannot_be_read_is_still_counted() {
    let dir = TempDir::new("older-unread");
    for how in ["busy", "broken"] {
        let (store, root) = small(&dir, how);
        let (own, old) = (back_up(&store, None), body(&root));
        applied(change(&store, fresh(), version_two()));
        let codex = tighten([(knowledge(1, 1), deny(&["codex"]))]);
        applied(change(&store, fresh(), codex));
        let newer = back_up(&store, None).path;
        put(&root, &old);
        fs::remove_file(file(&root)).unwrap();
        let held = (how == "busy").then(|| hold(&newer));
        if how == "broken" {
            let whole = fs::read(&newer).unwrap();
            fs::write(&newer, &whole[..50]).unwrap();
        }
        let quick = super::store(&root, Duration::from_millis(100));
        applied(change(&quick, fresh(), vec![]));
        drop(held);
        // 古いDBで作業が進み、数では新しい控えに追いつく
        applied(change(&store, fresh(), version_two()));
        let claude = tighten([(knowledge(1, 1), deny(&["claude"]))]);
        applied(change(&store, fresh(), claude));
        needs_consent(&store, Which::Id(own.id), how);
    }
}

/// KBP-34。使用中の控えがあれば、承知があっても、何も変えずに `busy` で断る
#[test]
fn kbp_34_a_restore_is_refused_while_a_backup_is_busy() {
    let dir = TempDir::new("busy-backup");
    let (store, root) = small(&dir, "root");
    let own = back_up(&store, None);
    applied(change(&store, fresh(), version_two()));
    let other = back_up(&store, None).path;
    let quick = super::store(&root, Duration::from_millis(100));
    let before = (dump(&store), store.backups().unwrap());
    let held = hold(&other);
    let refused = restore(&quick, fresh(), Which::Id(own.id), true);
    assert!(
        matches!(refused, Err(ChangeError::Store(StoreError::Busy))),
        "{refused:?}"
    );
    drop(held);
    assert_eq!((dump(&store), store.backups().unwrap()), before);
    restore(&store, fresh(), Which::Id(own.id), true).unwrap();
}

/// KBP-34。控えの一覧を読めなければ、先に進んだ控えがあるとみなす。名前の形が控えのファイルは、
/// 印がなくても、壊れた控えとみなす。控えがないか、ほかの名前のファイルだけなら、ないとする
#[test]
fn kbp_34_an_unlisted_backups_folder_counts_as_newer() {
    let dir = TempDir::new("unlisted");
    let root = made(&dir, "root");
    let store = patient(&root);
    let conn = rusqlite::Connection::open(db(&root)).unwrap();
    let backups = folder(&root).join("backups");
    fs::create_dir_all(&backups).unwrap();
    assert!(!store.outrun(&conn).unwrap());
    fs::write(backups.join("メモ.txt"), "控えではない").unwrap();
    assert!(!store.outrun(&conn).unwrap());
    fs::write(backups.join("kbp-20260101-0000.sqlite3"), "壊れた").unwrap();
    assert!(store.outrun(&conn).unwrap());
    fs::remove_dir_all(&backups).unwrap();
    assert!(!store.outrun(&conn).unwrap());
    fs::write(&backups, "フォルダではない").unwrap();
    assert!(store.outrun(&conn).unwrap());
}

/// KBP-33。記録が続いていれば、今のDBが古くても値は確かめられるので、承知は要らない。番号は引き継がない
#[test]
fn kbp_33_an_older_database_with_its_record_only_skips_numbers() {
    let dir = TempDir::new("older-noted");
    let (store, root) = small(&dir, "root");
    let (own, old) = (back_up(&store, None), body(&root));
    applied(change(&store, fresh(), version_two()));
    back_up(&store, None);
    put(&root, &old);
    assert!(!again(&store, &own).carried);
    assert!(change(&store, fresh(), version_two()).is_err());
}

/// KBP-34。古いと分かったDBから作った控えでは、その後の記録がすべてあっても、確かめられたことにならない。
/// 今のDBが読めなければ、分かる分の不可を当てる
#[test]
fn kbp_34_a_backup_of_an_older_database_is_never_whole() {
    let dir = TempDir::new("older-made");
    for readable in [true, false] {
        let (store, root) = small(&dir, &format!("made-{readable}"));
        let old = body(&root);
        applied(change(&store, fresh(), version_two()));
        for name in ["codex", "agy", "gpt"] {
            super::scopes::reread(&store, 1, obj(Kind::WmhReport, 1), deny(&[name]));
        }
        lose_a_line(&root);
        put(&root, &old);
        let made = back_up(&store, None);
        if !readable {
            ruin(&root, 1);
        }
        needs_consent(&store, Which::Id(made.id), &readable.to_string());
        let left = now(&store, knowledge(1, 1)).unwrap();
        assert!(left.ai.except().count() > 0, "{readable}");
    }
}

/// 終わりから2行目を失った記録にする
fn lose_a_line(root: &Path) {
    let text = fs::read_to_string(file(root)).unwrap();
    let mut lines: Vec<_> = text.split_inclusive('\n').collect();
    lines.remove(lines.len() - 2);
    fs::write(file(root), lines.concat()).unwrap();
}

/// KBP-34。壊れた記録から読めた不可と消去は、記録を始め直しても残る。始め直した所で止まっても、もう一度壊れても、
/// 間に別の操作が入っても同じ
#[test]
fn kbp_34_what_a_broken_record_told_is_kept_when_it_starts_again() {
    let dir = TempDir::new("told");
    for how in [
        "changed",
        "note:aside",
        "note:ready",
        "note:placed",
        "twice",
    ] {
        let (store, root) = small(&dir, &how.replace(':', "-"));
        let (own, old) = (back_up(&store, None), body(&root));
        let codex = tighten([(knowledge(1, 1), deny(&["codex"]))]);
        applied(change(&store, fresh(), codex));
        assert!(redact(&store, id(OP), "甲"));
        // 上限だけの行と、途中を失う行
        for version in [900, 1800] {
            let new = Change::Create([(knowledge(1, version), new(deny(&[]), &[]))].into());
            applied(change(&store, fresh(), vec![new]));
        }
        lose_a_line(&root);
        put(&root, &old);
        let none = || drop(applied(change(&store, fresh(), vec![])));
        match how {
            "changed" => none(),
            "twice" => {
                none();
                for name in ["agy", "gpt"] {
                    let more = tighten([(knowledge(1, 1), deny(&[name]))]);
                    applied(change(&store, fresh(), more));
                }
                lose_a_line(&root);
                none();
            }
            point => {
                assert!(crash_at(point, none), "{how}");
                none();
            }
        }
        needs_consent(&store, Which::Id(own.id), how);
        let left = now(&store, knowledge(1, 1)).unwrap().ai;
        assert_eq!(
            left.of(&Provider::new("codex").unwrap()),
            Permit::Deny,
            "{how}"
        );
        assert_eq!(bodies(&store), ["［消去］"], "{how}");
    }
}

/// KBP-34。記録に書けなかった不可は、使える記録がなくても、今のDBから、控えから戻ってくるものへ伝える
#[test]
fn kbp_34_what_could_not_be_noted_reaches_what_comes_back() {
    let dir = TempDir::new("unwritten");
    let root = made(&dir, "root");
    let store = patient(&root);
    let [a, b, c] = [1, 2, 3].map(|number| knowledge(number, 1));
    let make = |own, value: &Scope, basis: &[Obj]| {
        let new = Change::Create([(own, new(value.clone(), basis))].into());
        applied(change(&store, fresh(), vec![new]));
    };
    let codex = deny(&["codex"]);
    make(a, &codex, &[]);
    let old = back_up(&store, None);
    make(b, &deny(&[]), &[a]);
    loosen(&root, b, &deny(&[]));
    make(c, &deny(&[]), &[b]);
    let newer = back_up(&store, None);
    again(&store, &old);
    loosen(&root, a, &deny(&[]));
    set_writable(&root, false);
    applied(change(&store, fresh(), tighten([(a, codex.clone())])));
    set_writable(&root, true);
    fs::remove_file(file(&root)).unwrap();
    restore(&store, fresh(), Which::Id(newer.id), true).unwrap();
    for own in [a, b, c] {
        assert_eq!(now(&store, own).unwrap().ai, codex.ai, "{own}");
    }
}

/// KBP-10。控えから戻ってきた、次の版、抜粋、変更案、投入にも、今のDBに残る元の不可が伝わる。戻すときに厳しく
/// した分は記録に残り、その後に今のDBを読めなくても緩まない。記録がなくても、今のDBで分かる分は伝える
#[test]
fn kbp_10_what_comes_back_takes_the_denial_of_its_source() {
    let dir = TempDir::new("revived");
    for noted in [true, false] {
        let root = made(&dir, &format!("noted-{noted}"));
        let store = patient(&root);
        let source = made_knowledge(&store, &write("元", deny(&[]), &[]));
        let old = back_up(&store, None);
        let next = revised_knowledge(&store, source, &write("次", deny(&[]), &[]));
        let quoting = made_knowledge(&store, &write("別", deny(&[]), &[]));
        applied(prove(
            &store,
            quoting,
            &[evidence(source, "一", Proof::Case)],
        ));
        let plan = draft_of("案", None, &[source], &[]);
        let plan = applied(propose(&store, &plan, None)).items[0].obj;
        let entry = applied(super::entry::put_on(&store, &[to(plan)])).items[0].obj;
        let newer = back_up(&store, None);
        let codex = deny(&["codex"]);
        applied(change(&store, fresh(), tighten([(source, codex.clone())])));
        again(&store, &old);
        if !noted {
            fs::remove_file(file(&root)).unwrap();
            applied(change(&store, fresh(), vec![]));
        }
        let back = |accept| {
            restore(&store, fresh(), Which::Id(newer.id), accept).unwrap();
            for own in [source, next.items[0].obj, plan, entry] {
                assert_eq!(now(&store, own).unwrap().ai, codex.ai, "{noted} {own}");
            }
            let sql = "SELECT ai FROM scopes JOIN evidence ON text = excerpt";
            assert!(rows(&store, sql)[0].contains("codex"), "{noted}");
        };
        back(!noted);
        if noted {
            ruin(&root, 1);
            back(false);
        }
    }
}

/// 二か所を別々に消した文章は、控えをどう行き来しても、どちらも戻らない
#[test]
fn kbp_34_text_erased_twice_never_comes_back() {
    let dir = TempDir::new("erased-twice");
    for broken in [false, true] {
        let (store, root) = small(&dir, &format!("erased-{broken}"));
        let mut all = vec![back_up(&store, None)];
        for part in ["甲", "乙"] {
            assert!(redact(&store, id(OP), part));
            all.push(back_up(&store, None));
        }
        for at in [0, 2, 1, 0] {
            if broken && at != 0 {
                ruin(&root, 1);
            }
            again(&store, &all[at]);
            let body = bodies(&store).remove(0);
            assert!(!body.contains('甲') && !body.contains('乙'), "{at} {body}");
        }
    }
}

/// 途中の行が欠けた記録では、上限の行も欠けているかもしれない。今のDBが読めなければ、使わずに断り、承知で
/// 続けるときも、使ったことのある番号より先から始める
#[test]
fn kbp_33_a_record_with_a_missing_line_is_not_a_limit() {
    let dir = TempDir::new("missing-line");
    for readable in [true, false] {
        let (store, root) = small(&dir, &format!("line-{readable}"));
        let own = back_up(&store, None);
        for version in [2, 900, 2600] {
            let new = Change::Create([(knowledge(1, version), new(deny(&[]), &[]))].into());
            applied(change(&store, fresh(), vec![new]));
        }
        let text = fs::read_to_string(file(&root)).unwrap();
        let mut lines: Vec<_> = text.split_inclusive('\n').collect();
        assert!(lines.len() > 3);
        lines.remove(lines.len() - 2);
        fs::write(file(&root), lines.concat()).unwrap();
        if !readable {
            ruin(&root, 1);
            let refused = restore(&store, fresh(), Which::Id(own.id), false);
            assert!(
                matches!(refused, Err(ChangeError::Refused(own)) if own.reason == Reason::CannotReapply)
            );
        }
        let done = restore(&store, fresh(), Which::Id(own.id), !readable).unwrap();
        assert_eq!(done.carried, readable);
        let last = numbers_of(rows(&store, NUMBERS))[&key(knowledge(1, 1))];
        assert!(if readable { last == 2600 } else { last > 2600 }, "{last}");
    }
}

/// 入れ替えの途中で止まった後、次の戻す操作が断られても、`init` は空のDBを作らない
#[test]
fn kbp_34_a_refused_restore_does_not_clear_the_way_for_init() {
    let dir = TempDir::new("refused-after");
    for point in ["restore:aside", "restore:cleared"] {
        let (store, root) = small(&dir, &point.replace(':', "-"));
        let own = back_up(&store, None);
        ruin(&root, 1);
        assert!(crash_at(point, || drop(restore(
            &store,
            fresh(),
            Which::Id(own.id),
            false
        ))));
        let mut agent = asked(fresh());
        agent.given.reader_env = Some(Reader::parse("ai:claude").unwrap());
        for (asked, which) in [
            (asked(fresh()), Which::Id(fresh())),
            (agent, Which::Id(own.id)),
        ] {
            assert!(store.restore(&asked, fresh(), which, true).is_err());
            // 本体だけを移した所なら、残っているWALのために断る
            assert!(init_with(&store, OTHER_GENERATION, fresh()).is_err());
            assert!(store.position().is_err(), "{point}");
        }
        again(&store, &own);
    }
}

/// 本体が古いことは、戻す途中で止まっても、別の操作を挟んでも、記録が新しく始まっても忘れない。
/// 確定の前に落ちた操作は、送り直して済んでいれば、古いことにはならない
#[test]
fn kbp_34_lines_not_in_the_database_are_remembered() {
    let dir = TempDir::new("gap");
    let (store, root) = small(&dir, "root");
    let (own, old) = (back_up(&store, None), body(&root));
    let k = knowledge(1, 1);
    let used = Change::Create([(knowledge(1, 2), new(deny(&[]), &[]))].into());
    applied(change(&store, fresh(), vec![used]));
    applied(change(&store, fresh(), tighten([(k, deny(&["codex"]))])));
    assert!(redact(&store, id(OP), "甲"));
    let which = Which::Id(own.id);
    let none = |store: &Store| drop(applied(change(store, fresh(), vec![])));
    for how in ["stopped", "changed", "backed-up", "restarted"] {
        let root_ = dir.join(how);
        copy_to(&root, &root_);
        let store = patient(&root_);
        none(&store);
        put(&root_, &old);
        let op = fresh();
        let mut from = which;
        let made;
        match how {
            "stopped" => {
                let crashed = crash_at("restore:kept", || {
                    let _ = restore(&store, op, which, false);
                });
                assert!(crashed);
            }
            "changed" => none(&store),
            "backed-up" => {
                // 古いまま作った控えにも、反映していない行があることが残る
                none(&store);
                made = back_up(&store, None);
                ruin(&root_, 1);
                from = Which::Id(made.id);
            }
            _ => {
                none(&store);
                fs::remove_file(file(&root_)).unwrap();
                none(&store);
            }
        }
        // 記録が新しく始まれば、前の行は分からないので、承知しなければ戻さない
        let lost = how == "restarted";
        if lost {
            assert!(restore(&store, fresh(), from, false).is_err());
        }
        let done = restore(&store, op, from, lost).unwrap();
        let floor: u64 = rows(&store, "SELECT floor || '' FROM meta")[0]
            .parse()
            .unwrap();
        assert!(!done.carried && floor >= 1000, "{how} {floor}");
        if how != "restarted" {
            assert_eq!(now(&store, k), Some(deny(&["codex"])), "{how}");
            assert_eq!(bodies(&store), ["［消去］"], "{how}");
        }
        // 戻し終えれば、正確に引き継ぐ
        assert!(again(&store, &own).carried, "{how}");
    }

    for sent in [true, false] {
        let op = fresh();
        let more = deny(&[if sent { "agy" } else { "gpt" }]);
        let send = || drop(applied(change(&store, op, tighten([(k, more.clone())]))));
        assert!(crash_at("note:synced", send));
        if sent {
            send();
        }
        none(&store);
        assert_eq!(again(&store, &own).carried, sent);
    }
}

/// 控えの後の記録が古いものに替わっていれば、使わない。最も新しい控えが、別の記録を指している
#[test]
fn kbp_34_an_older_record_is_not_used() {
    let dir = TempDir::new("older-record");
    let (store, root) = small(&dir, "root");
    let own = back_up(&store, None);
    let old = fs::read(file(&root)).unwrap();
    fs::remove_file(file(&root)).unwrap();
    applied(change(
        &store,
        fresh(),
        tighten([(knowledge(1, 1), deny(&["codex"]))]),
    ));
    back_up(&store, None);
    fs::write(file(&root), old).unwrap();
    ruin(&root, 1);
    let refused = restore(&store, fresh(), Which::Id(own.id), false);
    assert!(
        matches!(refused, Err(ChangeError::Refused(own)) if own.reason == Reason::CannotReapply)
    );
}

/// 控えの後の記録で、知識を `names` に不可にする
fn close(store: &Store, names: &[&str]) {
    let own = tighten([(knowledge(1, 1), deny(names))]);
    applied(change(store, fresh(), own));
}

/// 知識が `name` に不可か
fn is_closed(store: &Store, name: &str) -> bool {
    let own = now(store, knowledge(1, 1)).unwrap().ai;
    own.of(&Provider::new(name).unwrap()) == Permit::Deny
}

/// `day` 日目に作った控え
fn back_up_on(store: &Store, day: u64) -> Backup {
    let own = request(Operation::BackupCreate, Some(owner()));
    let at = Time(NOW + day * DAY);
    store.back_up(&Request { at, ..own }, None).unwrap().backup
}

const DAY: u64 = 86_400_000;

/// KBP-34。記録を始め直した後に、本体が始め直す前の写しに替わっても、今の記録にある不可は、知らせなく消えない。
/// 戻す前に別の操作をしても、その途中で止まっても同じ
#[test]
fn kbp_34_a_database_from_before_the_record_restarted_is_noticed() {
    let dir = TempDir::new("before-restart");
    for how in ["direct", "changed", "note:placed"] {
        let (store, root) = small(&dir, &how.replace(':', "-"));
        let (own, old) = (back_up(&store, None), body(&root));
        fs::remove_file(file(&root)).unwrap();
        close(&store, &["codex"]);
        let new = Change::Create([(knowledge(1, 5000), new(deny(&[]), &[]))].into());
        applied(change(&store, fresh(), vec![new]));
        let limit = read(&root).last.limit;
        put(&root, &old);
        let none = || drop(applied(change(&store, fresh(), vec![])));
        if how == "note:placed" {
            assert!(crash_at(how, none));
        }
        if how != "direct" {
            none();
            // よけた記録の番号は、もう使ったかもしれない
            assert_eq!(read(&root).last.limit, limit, "{how}");
        }
        needs_consent(&store, Which::Id(own.id), how);
        assert!(is_closed(&store, "codex"), "{how}");
        assert!(again(&store, &own).carried, "{how}: 戻し終えた後");
    }
}

/// KBP-34。同じ番号の記録でも、今のDBが覚えている行の所で中身が違えば、別に進んだもの。どこから分かれたかは分からない
/// ので、すべての行の不可を当てる。覚えている行より前で終わっていれば、古いのは記録の方なので、今のDBは疑わない
#[test]
fn kbp_34_a_record_that_went_another_way_makes_the_database_doubtful() {
    let dir = TempDir::new("another-way");
    for (how, changed) in [
        ("forked", false),
        ("forked", true),
        ("short", false),
        ("short", true),
    ] {
        let (store, root) = small(&dir, &format!("{how}-{changed}"));
        let own = back_up(&store, None);
        let early = fs::read(file(&root)).unwrap();
        let other = dir.join(format!("other-{changed}"));
        if how == "forked" {
            copy_to(&root, &other);
            for name in ["codex", "agy", "gpt"] {
                close(&patient(&other), &[name]);
            }
        }
        for name in ["claude", "p1"] {
            close(&store, &[name]);
        }
        match how {
            "forked" => drop(fs::copy(file(&other), file(&root)).unwrap()),
            _ => fs::write(file(&root), early).unwrap(),
        }
        if changed {
            let done = applied(change(&store, fresh(), vec![]));
            assert_eq!(done.warnings, [Warning::NoteRestarted]);
        }
        if how == "forked" {
            needs_consent(&store, Which::Id(own.id), how);
            assert!(
                ["codex", "agy", "gpt"]
                    .iter()
                    .all(|own| is_closed(&store, own))
            );
        } else {
            assert!(again(&store, &own).carried);
        }
        assert!(is_closed(&store, "claude") && is_closed(&store, "p1"));
    }
}

/// KBP-34。時計が進んでいた間に作った控えが、前の記録を指していても、使い続けている記録を使う。前の記録に替わって
/// いれば使わない。どの記録が新しいかは、日時で決めない
#[test]
fn kbp_34_the_record_in_use_does_not_depend_on_the_clock() {
    let dir = TempDir::new("clock-back");
    for (replaced, restored) in [(false, false), (true, false), (false, true), (true, true)] {
        let (store, root) = small(&dir, &format!("{replaced}-{restored}"));
        let first = back_up_on(&store, 10);
        let old = fs::read(file(&root)).unwrap();
        if restored {
            // 世代が変わり、番号の上限も進む
            ruin(&root, 1);
            restore_at(&store, NOW + DAY, Which::Id(first.id), false).unwrap();
        }
        fs::remove_file(file(&root)).unwrap();
        applied(change(&store, fresh(), vec![]));
        let second = back_up_on(&store, 1);
        close(&store, &["codex"]);
        if replaced {
            fs::write(file(&root), &old).unwrap();
        }
        ruin(&root, 1);
        let from = if replaced { &first } else { &second };
        // 時計が控えより前なら、ほかの理由で断る
        let day = if replaced { 11 } else { 2 };
        let own = restore_at(&store, NOW + day * DAY, Which::Id(from.id), false);
        if replaced {
            let refused = matches!(&own, Err(ChangeError::Refused(own)) if own.reason == Reason::CannotReapply);
            assert!(refused, "{restored}: {own:?}");
        } else {
            own.unwrap();
            assert!(is_closed(&store, "codex"), "{restored}");
        }
    }
}

/// 後の記録を指す控えは、同じ世代なら始めた回数と進み具合で、違えば番号の上限で分かる。日時は、上限が同じときだけ見る。
/// 言い切れなければ、後とはしない
#[test]
fn kbp_34_a_later_record_is_told_from_the_backups() {
    let dir = TempDir::new("later-record");
    let (store, root) = small(&dir, "root");
    let restart = || {
        fs::remove_file(file(&root)).unwrap();
        applied(change(&store, fresh(), vec![]));
    };
    let (first, old) = (back_up_on(&store, 10), body(&root));
    close(&store, &["codex"]);
    let ahead = back_up_on(&store, 9);
    restart();
    let second = back_up_on(&store, 1);
    let after = |all: &[&Backup], old: &Backup| Backup::any_after(all, old);
    assert!(after(&[&second], &first) && after(&[&second], &ahead));
    assert!(!after(&[&first], &second) && !after(&[&first, &ahead], &second));
    assert!(!after(&[], &first));

    // 古い写しに替わった本体が始めた記録は、始めた回数が多くても、先に進んだ控えより後とは言えない
    put(&root, &old);
    restart();
    let behind = back_up_on(&store, 20);
    assert!(after(&[&behind], &first) && !after(&[&behind], &ahead));
    assert!(!after(&[&behind], &second) && !after(&[&second], &behind));

    // 世代が違うとき
    let other = |limit, day: u64| {
        let mut own = second.clone();
        (own.position.generation, own.limit) = (fresh(), first.limit + limit);
        own.at = Time(NOW + day * DAY);
        own
    };
    assert!(after(&[&other(1, 1)], &first) && !after(&[&first], &other(1, 1)));
    assert!(after(&[&other(0, 11)], &first) && !after(&[&other(0, 9)], &first));
    assert!(!after(&[&other(0, 11), &other(0, 9)], &first));
}

/// KBP-34。使える記録がなく、今のDBも読めなければ、承知の上でも、残っている記録の読める行の不可を当てる
#[test]
fn kbp_34_what_is_left_of_a_record_is_applied_even_with_consent() {
    let dir = TempDir::new("left");
    for how in ["other", "broken"] {
        let (store, root) = small(&dir, how);
        let own = back_up(&store, None);
        if how == "other" {
            fs::remove_file(file(&root)).unwrap();
        }
        for name in ["codex", "agy", "gpt"] {
            close(&store, &[name]);
        }
        if how == "broken" {
            lose_a_line(&root);
        }
        ruin(&root, 1);
        needs_consent(&store, Which::Id(own.id), how);
        assert!(is_closed(&store, "codex"), "{how}");
        // 戻した後に、もう一度壊れても残る
        ruin(&root, 1);
        restore(&store, fresh(), Which::Id(own.id), true).unwrap();
        assert!(is_closed(&store, "codex"), "{how}");
    }
}

/// KBP-34。止まらず、ファイルも入れ替えなければ、どの操作の後でも、どの控えからでも、承知なしに戻せる
#[test]
fn kbp_34_ordinary_use_never_needs_consent() {
    let dir = TempDir::new("ordinary");
    let (store, mut root) = small(&dir, "root");
    let mut store = store;
    let first = back_up(&store, None);
    let out = dir.join("out");
    fs::create_dir(&out).unwrap();
    for (at, how) in [
        "close",
        "refused",
        "copy",
        "restore",
        "close",
        "back up",
        "ruin",
        "loosen",
        "move",
        "erase",
        "restore",
        "read-only",
        "back up",
        "ruin",
        "close",
    ]
    .into_iter()
    .enumerate()
    {
        let why = format!("{at} {how}");
        match how {
            "close" => close(&store, &["codex", "agy"][at % 2..]),
            "refused" => {
                let (name, to) = (fresh(), fresh());
                let wrong = change(&store, fresh(), vec![Change::Link { name, to }]);
                assert!(wrong.is_err());
            }
            "copy" => drop(back_up(&store, Some(&out))),
            "back up" => drop(back_up(&store, None)),
            "restore" => assert!(again(&store, &first).carried, "{why}"),
            "ruin" => {
                ruin(&root, 1);
                again(&store, &first);
            }
            "loosen" => loosen(&root, knowledge(1, 1), &deny(&[])),
            "erase" => drop(redact(&store, id(OP), "甲")),
            "read-only" => {
                set_writable(&root, false);
                close(&store, &["gpt"]);
                set_writable(&root, true);
                applied(change(&store, fresh(), vec![]));
            }
            _ => {
                let to = dir.join("moved");
                fs::rename(&root, &to).unwrap();
                (store, root) = (patient(&to), to);
                applied(change(&store, fresh(), vec![]));
            }
        }
        assert_eq!(
            rows(&store, "SELECT note_gap FROM meta WHERE note_gap > 0").len(),
            0,
            "{why}"
        );
        for own in store.backups().unwrap() {
            let shown = store.preview_restore(&asked(fresh()), Which::Id(own.id));
            let shown = shown.unwrap();
            assert!(shown.carried && shown.unknown.is_empty(), "{why}");
            assert!(shown.unknown_texts.is_empty(), "{why}");
        }
    }
    let names = fs::read_dir(folder(&root).join("backups")).unwrap();
    let mut names = names.map(|own| own.unwrap().file_name().into_string().unwrap());
    assert!(!names.any(|own| own.starts_with("after.jsonl.old")));
}

/// 戻すときに文章の全体を消したことも、記録に残る。一部だけを消した控えに戻しても、残りは戻らない
#[test]
fn kbp_34_text_erased_by_a_restore_stays_erased() {
    let dir = TempDir::new("erased-whole");
    let (store, root) = small(&dir, "root");
    let whole = back_up(&store, None);
    assert!(redact(&store, id(OP), "甲"));
    let part = back_up(&store, None);
    for own in [whole, part] {
        ruin(&root, 1);
        again(&store, &own);
        assert_eq!(bodies(&store), ["［消去］"]);
    }
}

/// KBP-39。控えの後に消したことと、厳しくしたことは、戻した後の変化に、一度ずつ残る。控えのときの続きから読める
#[test]
fn kbp_39_what_a_restore_applies_again_is_told_once() {
    let dir = TempDir::new("told-again");
    told_again(&dir, None);
}

/// KBP-39。戻す操作を途中で止めて送り直しても、当て直した変化は、一度ずつ返る。DBに書き戻している途中と、
/// 書き戻した後
#[test]
fn kbp_39_a_restore_stopped_while_writing_tells_once() {
    told_again(&TempDir::new("told-writing"), Some("restore:writing"));
}

#[test]
fn kbp_39_a_restore_stopped_before_its_reply_tells_once() {
    told_again(&TempDir::new("told-written"), Some("restore:written"));
}

fn told_again(dir: &TempDir, stop: Option<&str>) {
    let root = made(dir, &stop.unwrap_or("whole").replace(':', "-"));
    let (store, own) = (patient(&root), knowledge(1, 1));
    let known = made_knowledge(&store, &write("甲の話、乙の話", deny(&[]), &[]));
    let texts = rows(&store, "SELECT body FROM knowledge_versions");
    applied(change(
        &store,
        fresh(),
        with_text(own, deny(&[]), &[], fresh(), "丙"),
    ));
    let (whole, from) = (back_up(&store, None), store.position().unwrap());
    assert!(redact(&store, id(&texts[0]), "甲"));
    let mut denied = deny(&[]);
    denied.ai = kbp_rules::visibility::Ai::new(Permit::Deny, []);
    applied(change(&store, fresh(), tighten([(own, denied)])));
    match stop {
        None => drop(again(&store, &whole)),
        Some(point) => {
            let task = whole.id.to_string();
            let mut child = Process::start(&root, Some(point), Some(("restore", &task)));
            child.wait_for(REACHED);
            child.kill();
            restore(&store, id(OP), Which::Id(whole.id), false).unwrap();
        }
    }
    let now = store.position().unwrap();
    assert_ne!(now.generation, from.generation);
    let from = crate::Position {
        seq: from.seq,
        ..now
    };
    // どこにも送れなくなったものも、`index` には、参照だけを返す
    for reader in [Reader::Index, Reader::Human] {
        let (mut at, mut found) = (from, Vec::new());
        loop {
            let page = store.changes_for(&reader, at, &super::changes::KINDS, 1);
            let page = page.unwrap();
            found.extend(page.items.iter().map(|own| (own.obj, own.kind.name())));
            at = page.position;
            if page.limited == 0 {
                break;
            }
        }
        let mut wanted = vec![(own, "visibility"), (known, "redacted")];
        wanted.sort();
        found.sort();
        assert_eq!((found, at), (wanted, now));
    }
}

/// 読めないまま戻したことは、再送でも知らせる。その後に別の操作をし、最初の返事も失われていれば、
/// 古い送り直しでは戻さない
#[test]
fn kbp_5_an_old_resend_does_not_restore_again() {
    let dir = TempDir::new("old-resend");
    let (store, root) = small(&dir, "root");
    let (own, op) = (back_up(&store, None), fresh());
    let send = |op| restore(&store, op, Which::Id(own.id), false);
    ruin(&root, 1);
    let first = send(op).unwrap();
    assert_eq!(first.warnings, [Warning::RestoredUnread]);
    assert_eq!(send(op), Ok(first));
    applied(change(
        &store,
        fresh(),
        tighten([(knowledge(1, 1), deny(&["codex"]))]),
    ));
    ruin(&root, 1);
    assert_eq!(send(op), Err(Reason::MayBeRestored.into()));
    send(fresh()).unwrap();
}

/// 空のジャーナルは、ないものとして扱い、新しい形のDBは、ジャーナルがあっても移さない。表の欠けた
/// DBは、壊れたものとして移す。自分が作っていないファイルは、名前が合っても消さない
#[test]
fn kbp_34_only_a_broken_database_is_moved() {
    let dir = TempDir::new("moved");
    let (store, root) = small(&dir, "root");
    let own = back_up(&store, None);
    fs::write(journal(&root), "").unwrap();
    applied(change(&store, fresh(), vec![]));
    assert!(again(&store, &own).carried);

    let left = folder(&root)
        .join("backups")
        .join(format!("kbp-backup.new-{OP}"));
    fs::write(&left, "人のファイル").unwrap();
    assert!(
        store
            .restore(&asked(fresh()), id(OP), Which::Id(own.id), false)
            .is_err()
    );
    assert_eq!(fs::read_to_string(left).unwrap(), "人のファイル");

    let sql = "PRAGMA foreign_keys = OFF; DROP TABLE unwritten";
    raw(&root).execute_batch(sql).unwrap();
    let done = again(&store, &own);
    assert!(!done.carried && done.previous.unwrap().is_dir());

    set_newer(&Connection::open(db(&root)).unwrap());
    for text in ["", "途中"] {
        fs::write(journal(&root), text).unwrap();
        let before = contents(&root);
        let refused = restore(&store, fresh(), Which::Id(own.id), true);
        assert!(matches!(
            refused,
            Err(ChangeError::Store(StoreError::NewerSchema { .. }))
        ));
        assert!(contents(&root) == before);
    }
}

/// KBP-33、34。作る、資料を登録して改訂する、変更案を書き、採否を決める、代理の採用を取り消す、見直しの印を付けて消す、読み直す、厳しくする、人が緩める、消す、控えを作る、写す、戻す、DBが読めなくなる、本体が古い写しに替わる、
/// 写しのほかをすべて失う、記録を書けない、記録が失われる、途中で落ちる、を無作為に行う
#[test]
fn kbp_34_random_histories_survive_any_restore() {
    let dir = TempDir::new("histories");
    // 長く流すときは、最初の種を変え、数を増やす
    let given = |name, own| std::env::var(name).map_or(own, |own| own.parse().unwrap());
    let from: u32 = given("KBP_RESTORE_FROM", 0);
    let rounds = from..from + given("KBP_RESTORE_ROUNDS", 8);
    let counts = std::thread::scope(|scope| {
        let rounds: Vec<_> = rounds
            .map(|round| {
                let dir = &dir;
                scope.spawn(move || history(dir, round, 50, None))
            })
            .collect();
        rounds
            .into_iter()
            .map(|own| own.join().unwrap())
            .collect::<Vec<_>>()
    });
    // いつもの種では、どの場面も、十分に起きている
    let sums =
        std::array::from_fn::<_, 24, _>(|at| counts.iter().map(|own| own[at]).sum::<usize>());
    assert!(from > 0 || sums.iter().all(|sum| *sum > 3), "{sums:?}");
}

/// KBP-39。同じ列の間に、件数の上限を変えて少しずつ読んでも、変化は、どれも一度ずつ返る。控えから戻した後は、断られてから、今の位置
/// から続けられる
fn followed(round: u32) {
    let (dir, mut own) = (TempDir::new(&format!("followed-{round}")), None);
    history(&dir, round, 16, Some(&mut own));
    let counts = own.unwrap().counts;
    assert!(counts.iter().all(|own| *own > 0), "{counts:?}");
}

macro_rules! rounds {
    ($($name:ident = $round:expr,)*) => {$(
        #[test]
        fn $name() {
            followed($round);
        }
    )*};
}

// 文章だけの変化と、控えから戻すことの、どちらも起きる種
rounds! {
    kbp_39_changes_are_read_once_one = 200,
    kbp_39_changes_are_read_once_two = 202,
    kbp_39_changes_are_read_once_three = 214,
    kbp_39_changes_are_read_once_four = 215,
    kbp_39_changes_are_read_once_five = 220,
    kbp_39_changes_are_read_once_six = 224,
    kbp_39_changes_are_read_once_seven = 233,
    kbp_39_changes_are_read_once_eight = 235,
}

/// 手で広く探すときに、`KBP_SEEDS=<初め>-<終わり>` で流す。列の長さは `KBP_STEPS`
#[test]
#[ignore = "広く探すときだけ"]
fn kbp_39_changes_are_read_once_widely() {
    let own = std::env::var("KBP_SEEDS").unwrap();
    let (from, to) = own.split_once('-').unwrap();
    for round in from.parse().unwrap()..=to.parse().unwrap() {
        let dir = TempDir::new("widely");
        let mut own = None;
        let steps = std::env::var("KBP_STEPS").map_or(50, |own| own.parse().unwrap());
        history(&dir, round, steps, Some(&mut own));
        println!("{round} {:?}", own.unwrap().counts);
    }
}

/// 投入を作るか、未処理のものを不要にする。不要にしたら真
fn tidy(store: &Store, roll: &mut dyn FnMut(u32) -> u32) -> bool {
    let sql = format!(
        "SELECT own FROM entries WHERE {} = 'unhandled'",
        entry::STATE
    );
    let left = rows(store, &sql);
    if left.is_empty() || roll(2) == 0 {
        applied(super::entry::put_on(store, &[to(obj(Kind::WmhReport, 1))]));
        return false;
    }
    let left = left.iter().take(1 + roll(2) as usize);
    let left: Vec<Obj> = left.map(|own| Obj::parse(own).unwrap()).collect();
    applied(super::entry::drop(store, &left));
    // 片付けたものは、もう不要にできない
    let again = super::entry::drop(store, &left[..1]).unwrap_err();
    assert!(matches!(again, ChangeError::Refused(own) if own.reason == Reason::EntryHandled));
    true
}

/// 辞書を、判断と取り消しだけから、した順にたどり直したもの：足した変更案の版と、`結ぶ先=語`。初めの語には、版がない
fn plain_words(store: &Store) -> BTreeSet<(String, String)> {
    let texts = "SELECT concat_ws('|', 'kbp:proposal/' || s.id || '@' || s.version, s.field,
                                  ifnull(s.work, b.body) || '=' || w.body)
                 FROM proposal_texts AS s JOIN texts AS w ON w.id = s.body
                 LEFT JOIN proposal_texts AS t
                   ON (t.id, t.version, t.field, t.n) = (s.id, s.version, 'topic', s.topic)
                 LEFT JOIN texts AS b ON b.id = t.body WHERE s.field IN ('synonym', 'cut')";
    let texts = rows(store, texts);
    let texts = texts.iter().map(|own| own.split('|').collect::<Vec<_>>());
    let texts: Vec<_> = texts.collect();
    let of = |plan: &str, field: &str| -> BTreeSet<String> {
        let all = texts.iter().filter(|own| own[..2] == [plan, field]);
        all.map(|own| own[2].into()).collect()
    };
    let acts = "SELECT act || 'kbp:proposal/' || proposal || '@' || version FROM (
                  SELECT '+' AS act, op_id, proposal, version FROM decisions WHERE result = 'accepted'
                  UNION ALL SELECT '-', r.op_id, proposal, version FROM decision_reviews AS r
                    JOIN decisions AS d ON d.id = decision WHERE restored = 1 AND result = 'accepted'
                ) JOIN operations USING (op_id) ORDER BY operations.rowid";
    let first = KINDS.iter().flat_map(|own| {
        let all = own.words();
        all.map(|word| (String::new(), format!("{}={word}", own.work.name())))
    });
    let (mut live, mut gone): (BTreeSet<_>, _) = (first.collect(), BTreeMap::new());
    let mut undone = BTreeSet::new();
    for act in rows(store, acts) {
        let (act, plan) = act.split_at(1);
        if act == "+" {
            let cuts = of(plan, "cut");
            let cut: Vec<_> = live
                .iter()
                .filter(|own| cuts.contains(&own.1))
                .cloned()
                .collect();
            live.retain(|own| !cut.contains(own));
            gone.insert(plan.to_owned(), cut);
            live.extend(
                of(plan, "synonym")
                    .into_iter()
                    .map(|own| (plan.into(), own)),
            );
            continue;
        }
        undone.insert(plan.to_owned());
        live.retain(|own| own.0 != plan);
        let back = gone.remove(plan).unwrap_or_default().into_iter();
        live.extend(back.filter(|own| !undone.contains(&own.0)));
    }
    // 消した跡のある語は、使わない
    live.retain(|own| !own.1.contains("［消去］"));
    live
}

/// 辞書が [`plain_words`] と同じで、変更案で足した語の値は、その版の今の値
pub fn check_words(store: &Store, why: &str) {
    let read = |view: &crate::View| {
        let all = view.dictionary()?;
        let first = all.works.iter();
        let first = first.map(|own| (String::new(), format!("{}={}", own.0.name(), own.1.word)));
        let more = all.synonyms.iter().chain(&all.taught);
        let words = more.clone().map(|own| {
            let word = format!("{}={}", own.topic, own.word.word);
            (own.of.to_string(), word)
        });
        let values: Vec<_> = more.map(|own| (own.of, own.ai.clone())).collect();
        Ok((first.chain(words).collect::<BTreeSet<_>>(), values))
    };
    let (found, values) = store.view(&Reader::Human, read).unwrap();
    let expected = plain_words(store);
    let odd: Vec<_> = found.symmetric_difference(&expected).collect();
    assert!(odd.is_empty(), "{why}: {odd:?}");
    let same = |own: &(Obj, _)| now(store, own.0).unwrap().ai == own.1;
    assert!(values.iter().all(same), "{why}");
}

/// 使用済みなのは、採用した版の元か根拠に挙げた投入のすべてで、使った変更案は、初めに採用したもの。片付けた記録とは別に、
/// 判断からたどって比べる。使用済みの件数を返す
pub fn check_entries(store: &Store, why: &str) -> usize {
    let sql = "SELECT ref || ' kbp:proposal/' || d.proposal || '@' || d.version
               FROM decisions AS d JOIN operations USING (op_id) JOIN (
                 SELECT id, version, ref FROM proposal_evidence WHERE act = 'add' UNION
                 SELECT id, version, ref FROM proposal_versions
                   JOIN refs ON obj = own AND role = 'basis' AND n <= cited
               ) AS c ON c.id = d.proposal AND c.version = d.version
               WHERE result = 'accepted'
                 AND d.id NOT IN (SELECT decision FROM decision_reviews WHERE restored = 1)
                 AND ref GLOB 'kbp:entry/*' ORDER BY d.rowid DESC";
    let split = |own: &String| own.split_once(' ').map(|own| (own.0.into(), own.1.into()));
    let expected: BTreeMap<String, String> = rows(store, sql).iter().filter_map(split).collect();
    let page = |state| {
        let all = store.view(&Reader::Human, |view| view.entries(state, None, 1000));
        all.unwrap().unwrap().items.into_iter()
    };
    let used = page(State::Used).map(|(obj, own)| {
        assert!(own.dropped.is_none());
        (obj.to_string(), own.used_in.flatten().unwrap().to_string())
    });
    assert_eq!(used.collect::<BTreeMap<_, _>>(), expected, "{why}");
    for (obj, own) in page(State::Dropped).chain(page(State::Unhandled)) {
        let state = own.state == State::Dropped;
        assert_eq!(
            (own.dropped.is_some(), own.used_in),
            (state, None),
            "{why} {obj}"
        );
    }
    expected.len()
}

/// 今ある同義語を外し、作業の種類を拾う語を足すか外す変更案を出す。断られれば、何もしない
fn rewords(store: &Store, roll: &mut dyn FnMut(u32) -> u32) {
    let read = |view: &crate::View| Ok(view.dictionary()?.clone());
    let all = store.view(&Reader::Human, read).unwrap();
    let mut own = draft_of("甲の話、乙の話", None, &[], &[]);
    (own.draft, own.show, own.hide) = Default::default();
    own.action = Action::Words;
    let mut edit = |to, add: Option<&str>, cut: Option<&str>| {
        let [add, cut] = [add, cut].map(|own| own.map(String::from).into_iter().collect());
        own.edits.push(Edit { to, add, cut });
    };
    let used = |topic: &str| {
        let mut all = all.known.iter().flat_map(|own| &own.topics);
        all.any(|own| own.even == topic)
    };
    let mut live = all.synonyms.iter().filter(|own| used(&own.topic));
    if let Some(own) = live.nth(roll(3) as usize) {
        edit(Axis::Topic(own.topic.clone()), None, Some(&own.word.word));
    }
    match (roll(3), all.taught.first()) {
        (0, Some(own)) => {
            let work = Work::from_name(&own.topic).unwrap();
            edit(Axis::Work(work), None, Some(&own.word.word));
        }
        (1, _) => edit(Axis::Work(all.works[0].0), None, Some(&all.works[0].1.word)),
        _ => {
            let word = format!("甲の話の癖{}", all.taught.len());
            edit(Axis::Work(Work::Fix), Some(&word), None);
        }
    }
    match propose(store, &own, None) {
        Err(ChangeError::Refused(_)) => {}
        done => drop(applied(done)),
    }
}

/// 変更案を作るか、直すか、取り下げるか、採否を決める。挙げるのは、`own` のどれか。採用したら真
fn plan(store: &Store, roll: &mut dyn FnMut(u32) -> u32, own: &[Obj], old: bool) -> bool {
    let kinds = [Kind::Entry, Kind::Source, Kind::Proposal];
    let near = own.iter().filter(|own| kinds.contains(&own.kind()));
    let near: Vec<Obj> = near.copied().chain([obj(Kind::WmhReport, 1)]).collect();
    let mark = "甲の話、乙の話";
    let open = "SELECT 'kbp:proposal/' || id || '@' || max(version) FROM proposal_versions
                JOIN proposals USING (id) WHERE state = 'open' GROUP BY id
                ORDER BY action <> 'words', proposals.rowid";
    let open = rows(store, open);
    let last = open.first().filter(|_| !old && roll(5) > 0);
    let Some(last) = last.map(|own| Obj::parse(own).unwrap()) else {
        if !old && roll(3) == 0 {
            rewords(store, roll);
            return false;
        }
        let mut pick = || near[roll(near.len() as u32) as usize];
        let (basis, proof) = (pick(), pick());
        let role = [Proof::Case, Proof::Counter][roll(2) as usize];
        let mut proof = evidence(proof, mark, role);
        // 一部を消した後にも、原本にある
        proof.excerpt.as_mut().unwrap().body = "の話".into();
        let known = "SELECT 'kbp:knowledge/' || id || '@' || max(version) FROM knowledge
                     JOIN knowledge_versions USING (id) WHERE state = 'current' GROUP BY id";
        let known = rows(store, known);
        let known: Vec<Obj> = known.iter().map(|own| Obj::parse(own).unwrap()).collect();
        let near = &known[known.len().saturating_sub(2)..];
        let known = known.last().copied().filter(|_| !old);
        let target = known.filter(|_| roll(3) > 0);
        // 投入は少ないので、選ばれやすくする
        let entry = own.iter().rfind(|own| own.kind() == Kind::Entry);
        let basis = match roll(3) {
            0 => basis,
            _ => entry.copied().unwrap_or(basis),
        };
        let mut made = draft_of(mark, target, &[basis], &[proof]);
        // どれも同じ語に足すので、重ならない
        let words = ["甲の話、乙の話の別名", "甲の話の略"];
        made.words = added(&made.draft.topics[0], &words[own.len() % 3..]);
        match target {
            // 二つまでを統合する
            None if known.is_some_and(|_| roll(2) == 0) => made.replaces = near.into(),
            None => {}
            // 根拠を足すだけの変更
            Some(_) if roll(3) == 0 => {
                (made.action, made.draft, made.basis) = (Action::Link, Draft::default(), vec![]);
                made.words.clear();
            }
            Some(_) => {}
        }
        match propose(store, &made, None) {
            Err(ChangeError::Refused(own)) if own.reason == Reason::QuoteUnlike => {
                // 全体を消した原本には、抜粋の文もない
                let erased = "SELECT id FROM texts WHERE body = '［消去］'";
                assert!(!rows(store, erased).is_empty());
            }
            Err(ChangeError::Refused(own)) => assert_eq!(own.reason, Reason::EvidenceRepeated),
            done => drop(applied(done)),
        }
        return false;
    };
    let is = |action: &str| {
        let sql = "SELECT id FROM proposals WHERE action = '";
        rows(store, &format!("{sql}{action}'")).contains(&last.id().to_string())
    };
    if is("scope") {
        // 答えた後で、ほかの変更案も進める
        super::visible::answer(store, last, roll(4));
        return plan(store, roll, own, old);
    }
    match roll(7) {
        // 数が少ないので、必ず採用に進める
        _ if is("words") => return adopted(store, last, roll(4) > 0),
        0 => drop(applied(withdraw(store, last))),
        3 if is("new") => {
            let made = draft_of(mark, None, &[obj(Kind::WmhReport, 1)], &[]);
            drop(applied(propose(store, &made, Some(last))));
        }
        1 => drop(applied(turn_down(store, last, State::Rejected))),
        2 => drop(applied(turn_down(store, last, State::Returned))),
        _ => return adopted(store, last, roll(4) > 0),
    }
    false
}

/// まだ確かめていない、代理の記録
fn unreviewed(store: &Store) -> Vec<String> {
    let open = "SELECT id FROM decisions WHERE decided_id IS NOT NULL
                AND id NOT IN (SELECT decision FROM decision_reviews) ORDER BY id";
    rows(store, open)
}

/// 代理の採用を一つ、取り消す。前の版の中身で作った版は、前の版と同じ値になる
fn undo(store: &Store, roll: &mut dyn FnMut(u32) -> u32) {
    let open = unreviewed(store);
    let record = id(&open[roll(open.len() as u32) as usize]);
    let done = applied(super::review::review(
        store,
        &[(record, Act::Cancel)],
        fresh(),
    ));
    for own in &done.items {
        if let Some(from) = own.restored_from {
            assert_eq!(now(store, own.obj), now(store, from));
        }
    }
}

/// 採用する。作った版の値は、変更案、本文の元、元の版のどれよりも緩くない。挙げた根拠とも、変更案だけを人が緩めて
/// いなければ、同じ
fn adopted(store: &Store, own: Obj, proxy: bool) -> bool {
    let by = proxy.then(super::review::recorder);
    let done = match decide(store, own, State::Accepted, fresh(), by) {
        // 記録する担当に送れなければ、本人が決める
        Err(ChangeError::Refused(error)) if proxy && error.reason == Reason::RefWithheld => {
            return adopted(store, own, false);
        }
        // 出した後に、知識が変わったか、戻して失われた
        Err(ChangeError::Refused(own)) => {
            let moved = [
                Reason::KnowledgeMoved,
                Reason::NotCurrent,
                Reason::RefMissing,
                Reason::WordsGone,
                Reason::QuoteMoved,
                Reason::TextErased,
            ];
            assert!(moved.contains(&own.reason), "{own:?}");
            return false;
        }
        done => applied(done),
    };
    // `words` では、変わる知識がない
    let Some(made) = done.items.get(1).filter(|own| own.ai.is_some()) else {
        return true;
    };
    let made = made.obj;
    let values = values_of(&rows(store, VALUES));
    let within = |a: &Obj, b: &Obj| values[a].iter().zip(&values[b]).all(|(a, b)| a <= b);
    let sql = format!("SELECT source FROM basis WHERE item = '{made}'");
    let sources: Vec<Obj> = rows(store, &sql)
        .iter()
        .map(|own| Obj::parse(own).unwrap())
        .collect();
    assert!(sources.contains(&own) && sources.iter().all(|own| within(&made, own)));
    if made.part() != Some(1) {
        // 今の版への改訂なので、元の版は、前の番号
        assert!(sources.iter().any(|own| own.id() == made.id()));
    }
    let (id, version) = (own.id(), own.part().unwrap());
    let sql =
        format!("SELECT ref FROM proposal_evidence WHERE id = '{id}' AND version = {version}");
    for proof in rows(store, &sql) {
        let proof = Obj::parse(&proof).unwrap();
        assert!(
            within(&made, &proof) || !within(&own, &proof),
            "{made} {proof}"
        );
    }
    if made.part() == Some(1) {
        merged(store, made, own);
    }
    true
}

/// 新規の採用では、案の根拠と、置き換えた知識の取り消していない根拠が、重ならずに全部ある。写した文章は、元の文章と
/// 同じ中身と値を持つ
fn merged(store: &Store, made: Obj, own: Obj) {
    let made = made.id();
    let active = "SELECT ref || ' ' || role FROM evidence WHERE cancelled IS NULL AND knowledge";
    let found = rows(store, &format!("{active} = '{made}' ORDER BY 1"));
    let mut expected = rows(
        store,
        &format!(
            "{active} IN (SELECT other FROM relations
                          WHERE knowledge = '{made}' AND kind = 'supersedes')"
        ),
    );
    expected.extend(rows(
        store,
        &format!(
            "SELECT ref || ' ' || role FROM proposal_evidence WHERE id = '{}' AND version = {}",
            own.id(),
            own.part().unwrap()
        ),
    ));
    let expected: Vec<String> = BTreeSet::from_iter(expected).into_iter().collect();
    assert_eq!(found, expected);
    let differ = format!(
        "SELECT b.item FROM evidence AS e
         JOIN basis AS b ON b.item IN (excerpt_own, note_own) AND b.source GLOB 'kbp:text/*'
         JOIN scopes AS new ON new.key = b.item JOIN scopes AS old ON old.key = b.source
         JOIN texts AS copy ON copy.id = new.text JOIN texts AS first ON first.id = old.text
         WHERE knowledge = '{made}' AND (new.ai, new.external, copy.body)
                                        <> (old.ai, old.external, first.body)"
    );
    assert_eq!(rows(store, &differ), [""; 0]);
}

/// `of` のどれかの版を元にしたものに、値の行だけで、中身のない知識があるか
fn reaches_bare(store: &Store, of: Obj) -> bool {
    let sql = format!(
        "WITH RECURSIVE r(key) AS (
             SELECT key FROM scopes WHERE key LIKE '{}/{}%'
             UNION SELECT item FROM basis JOIN r ON source = key)
         SELECT key FROM r WHERE key LIKE 'kbp:knowledge/%'
             AND substr(key, 15, 26) NOT IN (SELECT id FROM knowledge)",
        of.kind().name(),
        of.id()
    );
    !rows(store, &sql).is_empty()
}

/// 知識を作るか、版、根拠、関係、有効性を変える。`old` は、本体が古く、番号も戻っているか
fn grow(store: &Store, roll: &mut dyn FnMut(u32) -> u32, own: &[Obj], old: bool) {
    let mark = "甲の話、乙の話";
    let basis: Vec<Obj> = own
        .iter()
        .copied()
        .filter(|own| own.kind() != Kind::Text)
        .collect();
    let report = obj(Kind::WmhReport, 1);
    let mut pick = |all: &[Obj]| match all.is_empty() || roll(3) == 0 {
        true => report,
        false => all[roll(all.len() as u32) as usize],
    };
    let (one, other) = (pick(&basis), pick(&basis));
    let write = write(mark, scope(roll), &[one]);
    let written = "SELECT id || '@' || max(version) FROM knowledge_versions GROUP BY id";
    let written: Vec<Obj> = rows(store, written)
        .iter()
        .map(|own| Obj::parse(&format!("kbp:knowledge/{own}")).unwrap())
        .collect();
    if written.len() < 2 || old || roll(4) == 0 {
        made_knowledge(store, &write);
        return;
    }
    let at = roll(written.len() as u32) as usize;
    let (of, to) = (written[at], written[(at + 1) % written.len()]);
    let role = Proof::ALL[roll(5) as usize];
    let kind = [Relation::General, Relation::Conflict][roll(2) as usize];
    let what = roll(6);
    applied(adopt(store, |now, asked| {
        let next = now.next_version(of.id())?;
        let now = now.knowledge(of.id())?.unwrap();
        let mut all = Vec::new();
        // 一度に二つ以上を変えることもある
        if what < 2 {
            let at = (of.id(), next, now.version);
            all.extend(revise(&mut fresh, asked, at, &write, talk())?.1);
        }
        let new = [evidence(other, mark, role)];
        let more = add_evidence(&mut fresh, asked, of, Some(&now), &new, talk());
        if what > 0
            && what < 4
            && let Ok(more) = more
        {
            all.extend(more);
        }
        if let (3 | 4, Some((id, ..))) = (what, now.evidence.first()) {
            all.extend(cancel_evidence(
                &mut fresh,
                asked,
                &now,
                *id,
                "誤り",
                talk(),
            )?);
        }
        match now.relations.first() {
            Some(own) if what == 5 => all.extend(unrelate(&now, own.0)?),
            None if what == 5 => {
                all.extend(relate(&mut fresh, of, Some(&now), &[(kind, to)])?);
            }
            _ => {}
        }
        if what > 3 {
            all.extend(match now.state {
                State::Current => set_state(of.id(), State::Superseded, Some(to.id()))?,
                _ => set_state(of.id(), State::Current, None)?,
            });
        }
        Ok(all)
    }));
}

/// 記録から当てた対象、承知で失った対象、読めないまま戻した、読めて戻した、読めなくなった、
/// 書けない記録、途中で落ちた、緩めた、今のDBが古い写しに替わった、
/// 替わったまま別の操作をしてから戻した、失われた版を開いた、変更案を書いたか取り下げた、
/// 写しのほかをすべて失った、変更案を採用した、投入を不要にした、使用済みの投入がある、代理の採用を取り消した、
/// 見直しの印を付けたか消した、戻した後にまだ尋ねていない知識があった、取り込み元の登録を変えた、のそれぞれの回数を返す
fn history(
    dir: &TempDir,
    round: u32,
    steps: usize,
    mut follow: Option<&mut Option<Followers>>,
) -> [usize; 24] {
    let root = &made(dir, &format!("history-{round}"));
    let out = dir.join(format!("out-{round}"));
    fs::create_dir(&out).unwrap();
    let (store, mut dice) = (patient(root), dice(104 + round));
    super::review::join(&store);
    super::archive::put(&store, fresh()).unwrap();
    let roll = &mut dice;
    // 読む側の目は、操作の列を変えないように、分けておく
    let mut other = super::scopes::dice(904 + round);
    if let Some(own) = &mut follow {
        **own = Some(Followers::new(&store));
    }
    let peers = [Kind::WmhReport, Kind::Document].map(|kind| obj(kind, 1));
    let mut truth = Truth {
        past: vec![],
        shots: vec![],
        epoch: 0,
        newest: 0,
        used: BTreeMap::new(),
        numbers: BTreeMap::new(),
        revs: None,
        erased: BTreeSet::new(),
        theirs: BTreeMap::new(),
        restored: BTreeSet::new(),
        old: None,
        gapped: false,
        stale: false,
        doubtful: false,
        swapped: false,
        replaced: BTreeMap::new(),
        counts: [0; 24],
        documents: super::documents::begin(&store),
        unknown: false,
    };
    let first = |own: &Obj| (*own, levels(&now(&store, *own).unwrap()));
    truth.theirs = truth.documents.keys().map(first).collect();
    let mut writable = true;
    for step in 0..steps {
        let why = format!("{round}-{step}");
        // 消すか、戻すか、DBを替えると、パスが変わる
        truth.documents.extend(super::documents::paths(&store));
        let mut held = Some(super::reader(root));
        let loosened = || {
            rows(
                &store,
                "SELECT key FROM scope_changes WHERE cause = 'loosen'",
            )
            .len()
        };
        let before = loosened();
        let values = values_of(&rows(&store, VALUES));
        // 作った順に並べる。KBPが作るIDの順は、流すたびに変わる
        let keys = rows(&store, "SELECT key FROM scopes ORDER BY rowid");
        // 写しは、改訂できず、抜粋の文も持たないので、ほかの操作の相手にしない
        let copies = "SELECT own FROM source_versions WHERE class = 'archive'";
        let copies: BTreeSet<String> = rows(&store, copies).into_iter().collect();
        let keys = keys.iter().filter(|own| !copies.contains(*own));
        let keys: Vec<Obj> = keys.filter_map(|own| Obj::parse(own)).collect();
        let own = keys.iter().copied().filter(|own| own.kind().is_own());
        let own: Vec<Obj> = own.collect();
        let pick =
            |roll: &mut dyn FnMut(u32) -> u32, all: &[Obj]| all[roll(all.len() as u32) as usize];
        let mut happen = |root, denied, done| {
            truth.past.push(Past {
                root,
                denied,
                alone: false,
                sure: done && writable,
                late: done && !writable,
                gone: None,
            })
        };
        let late = || !rows(&store, "SELECT op_id FROM unwritten").is_empty();
        let states = || rows(&store, "SELECT id || ' ' || state FROM proposals");
        let (had, was, swapped) = (states(), store.position().unwrap(), truth.swapped);
        match if step < 2 { 3 } else { roll(32) } {
            0..3 if roll(2) == 0 => {
                // 本体が古い間は、番号も戻っているので、改訂しない
                let all = own.iter().filter(|own| own.kind() == Kind::Source);
                let last = all.filter(|own| {
                    let more = |other: &&Obj| other.id() == own.id() && other > own;
                    !truth.swapped && !values.keys().any(|own| more(&own))
                });
                let last: Vec<Obj> = last.copied().collect();
                let last = (!last.is_empty() && roll(3) > 0).then(|| pick(roll, &last));
                let given = given("甲の話、乙の話", &scope(roll));
                let material = Material {
                    caution: None,
                    toc: vec![],
                    ..given.material
                };
                made_one(put_source(&store, last, &Given { material, ..given }));
            }
            0..3 if roll(3) > 0 => grow(&store, &mut |most| roll(most), &own, truth.swapped),
            0..3 => {
                let basis: Vec<_> = (0..roll(3)).map(|_| pick(roll, &keys)).collect();
                // 本体が古い間は、番号も戻っているので、もうある知識の版は作らない
                let some = if truth.swapped {
                    1000 + step as u32
                } else {
                    1 + roll(3)
                };
                let next = truth.next(&store, some.into());
                let made = with_text(next, scope(roll), &basis, fresh(), "甲の話、乙の話");
                applied(change(&store, fresh(), made));
            }
            // 登録を変え、使った文書の値も変える
            3 | 4 if step > 1 => {
                super::documents::change_at_random(&store, roll);
                let to = super::documents::registered(&store).settings;
                for (obj, path) in &truth.documents {
                    // 控えから戻すと、使った文書がなくなることがある
                    if values.contains_key(obj) {
                        let value = levels(&super::documents::plain(&to, path.as_deref()));
                        let last = truth.theirs.insert(*obj, value).unwrap();
                        happen(*obj, denied(&last, &value), true);
                    }
                }
                truth.counts[22] += 1;
            }
            3..6 => {
                let peer = peers[if step < 2 { step } else { roll(2) as usize }];
                let value = if step < 2 { deny(&[]) } else { scope(roll) };
                let read = [reading_in(peer, note(&store, peer), value.clone(), [1, 1])];
                assert_eq!(store.reread(fresh(), Time(NOW), &read).unwrap().again, []);
                if truth.restored.remove(&peer) {
                    // 戻した後の最初の読み直しは、文書でも、厳しくなる向きだけを取り込む
                    let mut both = values[&peer];
                    min(&mut both, &levels(&value));
                    assert_eq!(levels(&now(&store, peer).unwrap()), both, "{why}");
                }
                let last = truth.theirs.insert(peer, levels(&value)).unwrap_or(OPEN);
                let more = denied(&last, &levels(&value));
                happen(peer, more, true);
                // 控えから戻ってきたものも含めて、元にしたすべてに伝わる
                let sql = format!(
                    "WITH RECURSIVE r(key) AS (SELECT '{peer}' UNION
                         SELECT item FROM basis JOIN r ON source = key)
                     {VALUES} JOIN r USING (key)"
                );
                for (obj, mut own) in values_of(&rows(&store, &sql)) {
                    let was = own;
                    min(&mut own, &more);
                    assert_eq!(own, was, "{why}: {obj} に伝わっていない");
                }
            }
            _ if step % 8 == 7 && !truth.swapped && super::visible::widen(&store) => {
                truth.revs = None;
                truth.counts[19] += 1;
            }
            6..8 if !own.is_empty() => {
                // 中身のあるものは、実際の操作で厳しくする
                let mut real = super::visible::whole(&store);
                real.retain(|one| own.contains(one));
                let whole = !real.is_empty() && roll(2) == 0;
                let obj = pick(roll, if whole { &real } else { &own });
                let (to, op) = (scope(roll), fresh());
                let more = denied(&values[&obj], &levels(&to));
                // 値の行だけの知識は、製品では作れない。それに伝わるなら、実際の操作では返事を作れない
                let whole = whole && more != OPEN && !reaches_bare(&store, obj);
                truth.counts[18] += usize::from(whole);
                // 今の版は、版を省いて指すので、すべての版に効く
                let same = |one: &&Obj| (one.kind(), one.id()) == (obj.kind(), obj.id());
                let all = own.iter().filter(same).copied();
                let every = whole && all.clone().all(|one| one <= obj);
                let all: Vec<Obj> = all.filter(|one| every || *one == obj).collect();
                let mut happen = |done| {
                    for one in &all {
                        happen(*one, denied(&values[one], &levels(&to)), done);
                    }
                };
                let send = || {
                    drop(applied(match whole {
                        true => super::visible::set(&store, obj, &to, false, op),
                        false => change(&store, op, tighten([(obj, to.clone())])),
                    }))
                };
                // 時々、確定の前で落ちる。記録には行が残る。送り直せば、その行は反映したことになる
                let point = if roll(4) == 0 {
                    "note:synced"
                } else {
                    "claim:written"
                };
                if crash_at(point, send) {
                    happen(false);
                    let again = roll(3) > 0;
                    if again {
                        send();
                        happen(true);
                    } else {
                        let lost = truth.past.iter_mut().rev().take(all.len());
                        lost.for_each(|own| own.gone = Some(false));
                    }
                    (truth.gapped, truth.stale) = (true, truth.stale || !again);
                } else {
                    happen(true);
                }
            }
            8 | 9 if !own.is_empty() => {
                loosen(root, pick(roll, &own), &deny(&[]));
                truth.revs = None;
                truth.counts[7] += 1;
            }
            10 if writable => {
                // 取り込み元の型と、使った文書のパスも消す
                let parts = [
                    "の本文",
                    "の補足",
                    "の抜粋",
                    "docs/x",
                    "**/a",
                    "更新日",
                    "写真",
                ];
                let part = parts[roll(7) as usize];
                let sql = format!("SELECT id FROM texts WHERE instr(body, '{part}') > 0");
                let texts = rows(&store, &sql);
                // 時々、確定した直後に止まる
                let stops = roll(3) == 0;
                if super::redact::part(&store, part, stops) {
                    let texts = texts.into_iter().map(|own| (own, part.into()));
                    truth.erased.extend(texts);
                    truth.counts[23] += 1;
                    truth.documents.extend(super::documents::paths(&store));
                    let to = super::documents::registered(&store).settings;
                    for (obj, path) in &truth.documents {
                        if values.contains_key(obj) {
                            let value = levels(&super::documents::plain(&to, path.as_deref()));
                            let last = truth.theirs.insert(*obj, value).unwrap();
                            happen(*obj, denied(&last, &value), true);
                        }
                    }
                }
            }
            11 | 12 if writable => {
                let to = (roll(3) == 0).then_some(&*out);
                truth.back_up(root, to);
            }
            13 => {
                writable = !writable;
                set_writable(root, writable);
                if !writable {
                    truth.counts[5] += 1;
                    if let Some(shot) = truth.shots.iter().find(|own| {
                        own.epoch == truth.epoch && own.own.path.starts_with(folder(root))
                    }) {
                        // 書けなければ、戻さない
                        let before = dump(&store);
                        let refused = restore(&store, fresh(), Which::Id(shot.own.id), true);
                        assert_eq!(refused, Err(Reason::RestoreNotNoted.into()));
                        assert!(dump(&store) == before, "{why}");
                    }
                } else {
                    // 書けなかった分は、次の操作で足す。操作のない行なので、反映したかは見分けられない
                    truth.stale |= late() && truth.gapped;
                    applied(change(&store, fresh(), vec![]));
                    for own in truth.past.iter_mut().filter(|own| own.late) {
                        (own.sure, own.late) = (true, false);
                        own.gone = truth.gapped.then_some(false);
                    }
                }
            }
            14 | 15 if writable && roll(3) == 0 => {
                applied(change(&store, fresh(), vec![]));
                fs::remove_file(file(root)).unwrap();
                assert_eq!(
                    applied(change(&store, fresh(), vec![])).warnings,
                    [Warning::NoteRestarted]
                );
                truth.epoch += 1;
                // 前の行はもう当てられない。反映していない行があったことだけが残る
                truth.stale |= truth.gapped;
                truth.doubtful |= truth.gapped;
                truth.past.iter_mut().for_each(|own| own.gone = None);
                truth.forget_erased(&store);
            }
            16..19 if writable && !own.is_empty() => {
                // 本体だけが古い写しに替わる。気づけるのは、記録に行が増えた後
                let more = deny(&[&format!("x{step}")]);
                let n = read(root).last.n;
                let open = own.iter().find(|own| values[*own][1] == 1);
                let open = *open.unwrap_or(&own[0]);
                applied(change(&store, fresh(), tighten([(open, more)])));
                let fits = read(root).last.n > n;
                let old = truth.old.clone();
                let old = old.filter(|own| fits && own.shot.epoch == truth.epoch);
                if old.is_none() {
                    // 替えられるものを、次のために取っておく
                    truth.back_up(root, None);
                }
                if let Some(old) = old {
                    // 替わる前に消したものは、戻した後も、どの控えにも残らない
                    for part in ["の本文", "の補足", "の抜粋"] {
                        let sql = format!("SELECT id FROM texts WHERE instr(body, '{part}') > 0");
                        let texts = rows(&store, &sql).into_iter();
                        if other(3) == 0 && super::redact::part(&store, part, false) {
                            truth.erased.extend(texts.map(|own| (own, part.into())));
                        }
                    }
                    held = None;
                    put(root, &old.bytes);
                    for (at, own) in truth.past.iter_mut().enumerate() {
                        let lost = at >= old.shot.from || old.shot.gone.contains(&at);
                        own.gone = lost.then_some(true);
                    }
                    (truth.theirs, truth.restored) = (old.theirs, old.restored);
                    truth.numbers = old.shot.numbers;
                    truth.doubtful = old.shot.partial;
                    truth.revs = None;
                    (truth.gapped, truth.stale, truth.swapped) = (true, true, true);
                    truth.counts[8] += 1;
                }
            }
            19 | 20 if writable && truth.copied(root) => {
                // DBも、控えの場所のものも失い、どれかの写しから戻す
                held = None;
                fs::remove_dir_all(folder(root)).unwrap();
                truth.epoch += 1;
                truth.old = None;
                truth
                    .shots
                    .retain(|own| !own.own.path.starts_with(folder(root)));
                let at = roll(truth.shots.len() as u32) as usize;
                truth.restore(root, at, None, false, &why);
                // 前に戻した後の番号とも重ならない
                for number in 1..4 {
                    let made =
                        with_text(truth.next(&store, number), scope(roll), &[], fresh(), "甲");
                    applied(change(&store, fresh(), made));
                }
                // その日の最初の変更なので、自動の控えができた
                truth.newest = truth.epoch;
                truth.counts[12] += 1;
            }
            19..26 if !truth.shots.is_empty() => {
                let at = roll(truth.shots.len() as u32) as usize;
                held = None;
                if roll(5) < 2 {
                    ruin(root, roll(4));
                    truth.counts[4] += 1;
                }
                let mut left = false;
                if !writable {
                    set_writable(root, true);
                    writable = true;
                    // 書けなかった分は、読めれば今のDBにあり、読めなければ失われる
                    let readable = dump_or_none(&store).is_some();
                    left = readable && late();
                    for own in truth.past.iter_mut().filter(|own| own.late) {
                        (own.sure, own.late) = (readable, false);
                        own.gone = truth.gapped.then_some(false);
                    }
                }
                let points = [
                    "note:synced",
                    "restore:kept",
                    "restore:noted",
                    "restore:ready",
                    "restore:written",
                    "restore:aside",
                    "restore:cleared",
                ];
                // 落ちるまでに作った控えが、最も新しい控えになると、使える記録が変わる
                let crash = roll(3) == 0 && truth.newest == truth.epoch;
                let crash = crash.then(|| points[roll(7) as usize]);
                truth.restore(root, at, crash, left, &why);
            }
            _ if !truth.swapped && !unreviewed(&store).is_empty() && roll(5) > 0 => {
                undo(&store, roll);
                truth.counts[16] += 1;
            }
            // ほかに何もしない番
            _ if !truth.swapped
                && roll(4) == 0
                && !rows(&store, "SELECT id FROM knowledge").is_empty() =>
            {
                super::mark::any(&store, roll);
                truth.counts[17] += 1;
            }
            _ if !truth.swapped && roll(4) == 0 => {
                truth.counts[14] += usize::from(tidy(&store, roll));
            }
            _ => {
                let done = plan(&store, roll, &own, truth.swapped);
                truth.counts[11] += 1;
                truth.counts[13] += usize::from(done);
                let last = "SELECT action FROM decisions JOIN proposals ON proposals.id = proposal
                            ORDER BY decisions.rowid DESC LIMIT 1";
                truth.counts[21] += usize::from(done && rows(&store, last) == ["words"]);
            }
        }
        let revs = || -> BTreeMap<String, u64> {
            let all = revs(&raw(root)).into_iter();
            all.map(|(key, own)| (key, own.0)).collect()
        };
        if held.is_none() {
            truth.replaced = revs();
        }
        if loosened() > before {
            // 緩んだ知識を対象にした、変更案の番号も上がる
            truth.revs = None;
        }
        held.get_or_insert_with(|| super::reader(root));
        truth.check(root, &store, &why);
        // KBP-39。変更案の状態を変えた操作には、その変更案の `state` の件がある。初めて作って `open` のものと、
        // 戻すことと、本体の差し替えは、除く
        if !(swapped || truth.swapped) && store.position().unwrap().generation == was.generation {
            for own in states().iter().filter(|own| !had.contains(own)) {
                let (of, state) = own.split_once(' ').unwrap();
                if state == "open" && !had.iter().any(|own| own.starts_with(of)) {
                    continue;
                }
                let sql = format!(
                    "SELECT obj FROM events WHERE kind = 'state' AND seq > {}
                     AND obj LIKE 'kbp:proposal/{of}%'",
                    was.seq
                );
                assert!(!rows(&store, &sql).is_empty(), "{why}: {own}");
            }
        }
        if let Some(own) = follow.as_deref_mut().and_then(Option::as_mut) {
            match truth.swapped {
                true => own.forget(&store),
                false => own.step(&store, &mut other, &why),
            }
            // 後の確かめは、読む側のない列で行う
            continue;
        }
        super::documents::check(&store, &truth.documents, &why);
        // 消しても、どの控えから戻しても、写しは台帳と合う。確定した直後に止まり、まだ置いていない間、DBが古い間と、記録も失って外の控えから戻した後は、分からない
        let waits = !rows(&store, "SELECT what FROM unpacked WHERE what = 'archive'").is_empty();
        if !(waits || truth.swapped || truth.stale || truth.unknown) {
            let found = store.verify_copies(&Reader::Human).unwrap().differ;
            let changed: Vec<_> = found.iter().filter(|own| own.changed).collect();
            assert!(changed.is_empty(), "{why}: {changed:?}");
        }
        // 戻した後は、変わった知識から順に、また尋ねる
        for (id, problem) in super::visible::unsettled(&raw(root)) {
            let key = format!("kbp:knowledge/{id}");
            let same = truth.replaced.get(&key) == revs().get(&key);
            assert!(same, "{why}: {key} {problem}");
            truth.counts[20] += 1;
        }
        super::mark::check(&store, &why);
        truth.counts[15] += usize::from(check_entries(&store, &why) > 0);
        // 食い違えば残るので、数手ごとに見る
        if step % 5 == 4 {
            check_words(&store, &why);
        }
    }
    if let Some(own) = follow.and_then(Option::as_mut) {
        own.finish(&store, &mut other, &format!("{round}"));
    }
    truth.counts
}

/// KBP-4。DBのない場所へ戻す途中で止めても、DBはないままか、戻し終えている。送り直せば、一度だけ戻る
#[test]
fn kbp_4_a_restore_to_a_missing_database_stopped_before_it_is_made() {
    stopped_without_a_database("restore:noted");
}

#[test]
fn kbp_4_a_restore_to_a_missing_database_stopped_after_it_is_made() {
    stopped_without_a_database("restore:placed");
}

fn stopped_without_a_database(point: &'static str) {
    let dir = TempDir::new(&format!("missing-{}", point.replace(':', "-")));
    let root = made(&dir, "root");
    let [_, newer] = prepared(&root, 2_000);
    let store = patient(&root);
    for own in [db(&root), wal(&root), folder(&root).join("kbp.sqlite3-shm")] {
        let _ = fs::remove_file(own);
    }
    let task = newer.id.to_string();
    let mut child = Process::start(&root, Some(point), Some(("restore", &task)));
    child.wait_for(REACHED);
    child.kill();
    let done = point == "restore:placed";
    let position = store.position();
    assert_eq!(position.is_ok(), done);
    let own = restore(&store, id(OP), Which::Id(newer.id), false).unwrap();
    // 戻し終えていれば、二度は戻さない。作りかけは、送り直しで残らない
    assert!(!done || position == Ok(own.position));
    let left = contents(&root).into_iter().map(|own| own.0);
    assert!(!left.into_iter().any(|own| own.contains("new-")));
    let again = restore(&store, id(OP), Which::Id(newer.id), false).unwrap();
    assert_eq!(again.position, own.position);
    assert_eq!(bodies(&store), ["［消去］"]);
    assert_eq!(now(&store, knowledge(1, 2)), Some(deny(&["claude"])));
}

/// KBP-5。同じ操作IDの戻す操作を、二つのプロセスが同時に行っても、戻すのは一度だけ
#[test]
fn kbp_5_the_same_restore_sent_twice_at_once_restores_once() {
    let dir = TempDir::new("restore-twice");
    let (store, root) = small(&dir, "root");
    let own = back_up(&store, None);
    applied(change(&store, fresh(), version_two()));
    let before = store.backups().unwrap().len();
    let task = own.id.to_string();
    let start = || Process::start(&root, None, Some(("restore", &task)));
    let mut both = [start(), start()];
    for child in &mut both {
        child.wait_for("result=true");
    }
    // 戻す前の控えは、一つだけ増える
    assert_eq!(store.backups().unwrap().len(), before + 1);
}

/// KBP-33。戻すプロセスを強制終了して送り直した後も、失われた版は `lost` で、その番号は次の版に使わない
#[test]
fn kbp_33_a_stopped_restore_keeps_the_lost_number() {
    let dir = TempDir::new("lost-stopped");
    let root = made(&dir, "root");
    let store = patient(&root);
    let text = |of: &str| write(of, deny(&[]), &[]);
    let known = made_knowledge(&store, &text("甲の話"));
    let own = back_up(&store, None);
    let lost = revised_knowledge(&store, known, &text("乙の話")).items[0].obj;
    let task = own.id.to_string();
    let mut child = Process::start(&root, Some("restore:writing"), Some(("restore", &task)));
    child.wait_for(REACHED);
    child.kill();
    restore(&store, id(OP), Which::Id(own.id), false).unwrap();
    let seen = store.view(&Reader::Human, |view| {
        view.knowledge(known.id(), lost.part())
    });
    assert!(matches!(seen, Ok(crate::Found::Lost(1))));
    let next = revised_knowledge(&store, known, &text("丙の話")).items[0].obj;
    assert!(next.part() > lost.part(), "{next} {lost}");
}

/// KBP-33。版を作り続けるプロセスと、戻す操作が重なっても、版と更新番号は二度使わない
#[test]
fn kbp_33_numbers_are_not_reused_beside_a_restore() {
    let dir = TempDir::new("numbers-overlap");
    let root = made(&dir, "root");
    let store = patient(&root);
    let known = made_knowledge(&store, &write("甲の話、乙の話", deny(&[]), &[]));
    fs::write(root.join("対象"), known.to_string()).unwrap();
    let own = back_up(&store, None);
    let mut child = Process::start(&root, None, Some(("restore", "numbers")));
    let made = || {
        let text = fs::read_to_string(root.join("番号")).unwrap_or_default();
        let line = |own: &str| {
            let (version, rev) = own.split_once(' ')?;
            Some((version.parse::<u64>().ok()?, rev.parse::<u64>().ok()?))
        };
        text.lines().filter_map(line).collect::<Vec<_>>()
    };
    for _ in 0..3 {
        let before = made().len();
        let started = Instant::now();
        while made().len() < before + 2 {
            assert!(started.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(5));
        }
        restore(&store, fresh(), Which::Id(own.id), false).unwrap();
    }
    fs::write(root.join("止める"), "").unwrap();
    child.wait_for("finished");
    let made = made();
    let grew = |own: &[(u64, u64)]| own[0].0 < own[1].0 && own[0].1 < own[1].1;
    assert!(made.windows(2).all(grew), "{made:?}");
}

/// KBP-34。DBが読めなくても、使用中の控えがあれば、何も変えずに `busy` で断る
#[test]
fn kbp_34_an_unreadable_database_waits_for_a_busy_backup() {
    let dir = TempDir::new("busy-unreadable");
    let (store, root) = small(&dir, "root");
    let own = back_up(&store, None);
    applied(change(&store, fresh(), version_two()));
    let other = back_up(&store, None).path;
    ruin(&root, 0);
    let quick = super::store(&root, Duration::from_millis(100));
    let before = contents(&root);
    let held = hold(&other);
    let refused = restore(&quick, fresh(), Which::Id(own.id), true);
    assert!(
        matches!(refused, Err(ChangeError::Store(StoreError::Busy))),
        "{refused:?}"
    );
    drop(held);
    assert!(contents(&root) == before);
}

/// KBP-34。記録の行を書いた所で止まった変更の不可は、間に控えを作っても、その控えから戻すと当たる
#[test]
fn kbp_34_a_backup_after_a_stopped_change_keeps_its_denial() {
    let dir = TempDir::new("stopped-then-backup");
    let (store, _) = small(&dir, "root");
    assert!(crash_at("note:synced", || {
        let codex = tighten([(knowledge(1, 1), deny(&["codex"]))]);
        applied(change(&store, fresh(), codex));
    }));
    let own = back_up(&store, None);
    restore(&store, fresh(), Which::Id(own.id), false).unwrap();
    assert_eq!(now(&store, knowledge(1, 1)), Some(deny(&["codex"])));
}

/// KBP-33、34。PCの時計が戻った後も、前の控えは残り、先に進んだ控えは、日時が前でも、番号で見分ける
#[test]
fn kbp_34_a_clock_that_went_back_loses_no_backup() {
    let dir = TempDir::new("clock-back");
    let (store, root) = small(&dir, "root");
    let (own, old) = (back_up(&store, None), body(&root));
    applied(change(&store, fresh(), version_two()));
    let request = request(Operation::BackupCreate, Some(owner()));
    let past = Request {
        at: Time(1),
        ..request
    };
    let newer = store.back_up(&past, None).unwrap().backup;
    let all = store.backups().unwrap();
    let at = |id| all.iter().position(|one| one.id == id).unwrap();
    assert!(at(newer.id) < at(own.id));
    put(&root, &old);
    fs::remove_file(file(&root)).unwrap();
    needs_consent(&store, Which::Id(own.id), "clock");
}

/// KBP-39。別のプロセスが書いている間に続けて読んでも、どの変化も一度ずつ返る
#[test]
fn kbp_39_changes_are_read_once_while_another_process_writes() {
    let dir = TempDir::new("changes-beside");
    let root = made(&dir, "root");
    let store = patient(&root);
    let both = [1, 2].map(|at| (knowledge(at, 1), new(deny(&[]), &[])));
    applied(change(&store, fresh(), vec![Change::Create(both.into())]));
    let mut followers = Followers::new(&store);
    let mut child = Process::start(&root, None, Some(("restore", "write")));
    let started = Instant::now();
    let (mut turn, mut beside) = (0, 0);
    while !root.join("済み").exists() || beside < 40 {
        assert!(started.elapsed() < Duration::from_secs(60));
        turn += 1;
        beside += followers.read_beside(&store, 1 + turn % 3, "書いている間");
    }
    fs::write(root.join("止める"), "").unwrap();
    child.wait_for("finished");
    followers.finish(&store, &mut |_| 0, "終わり");
}
