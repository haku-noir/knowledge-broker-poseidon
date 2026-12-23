//! 控えから戻す試験。試験の側で、起きたことの履歴を別に持ち、戻した後の内容と比べる。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::actors::{ActorKind, Claim, Name};
use kbp_rules::change::{Change, EventKind, Field, NewText, Operation, Request};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::restore::Later;
use kbp_rules::setup::{NewActor, add};
use kbp_rules::visibility::{Reader, Scope};
use rusqlite::TransactionBehavior;
use serde_json::json;

use super::after::{VALUES, file, set_writable, values_of};
use super::change::{OP, applied, dump, fresh, id, init_with, owner, request};
use super::scopes::{
    change, deny, dice, levels, loosen, new, note, now, obj, reading_in, rows, rows_of, scope,
    tighten,
};
use super::*;
use crate::after::After;
use crate::{Backup, ChangeError, Restored, Warning, Which};

const NOW: u64 = 1_797_000_000_000;
type Levels = [u8; 5];
const OPEN: Levels = [2, 1, 1, 1, 1];

fn asked(op: Ulid) -> Request {
    let own = request(Operation::BackupRestore, Some(owner()));
    Request { op, ..own }
}

fn restore(store: &Store, op: Ulid, which: Which, accept: bool) -> Result<Restored, ChangeError> {
    store.restore(&asked(op), fresh(), which, accept)
}

fn back_up(store: &Store, to: Option<&Path>) -> Backup {
    let request = request(Operation::BackupCreate, Some(owner()));
    store.back_up(&request, to).unwrap().backup
}

fn knowledge(number: u128, version: u32) -> Obj {
    Obj::new(Kind::Knowledge, Ulid::from_bits(number), Some(version)).unwrap()
}

/// 消す操作は、まだない。記録に書いてから、文章の一部を消して確定する。その部分がなければ偽
fn redact(store: &Store, text: Ulid, part: &str) -> bool {
    let (_lock, mut conn) = store.hold().unwrap();
    let mut after = After::ready(&mut conn, store, fresh(), Time(NOW), false).unwrap();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate);
    let tx = tx.unwrap();
    let sql = "UPDATE texts SET body = replace(body, ?2, '［消去］'), erasures = erasures + 1
               WHERE id = ?1 AND instr(body, ?2) > 0";
    let found = tx.execute(sql, [&text.to_string(), part]).unwrap() == 1;
    if found {
        let redacted = [text].into();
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
fn ruin(root: &Path, how: u32) {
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
}

/// ある時点の内容。控えから読む
struct Shot {
    own: Backup,
    /// ここまでの履歴は、控えに入っている
    from: usize,
    /// どの記録の時のものか
    epoch: u32,
    values: BTreeMap<Obj, Levels>,
    links: BTreeMap<Obj, Vec<Obj>>,
    texts: BTreeSet<String>,
}

const LINKS: &str = "SELECT item || ' ' || source FROM basis";
const TEXTS: &str = "SELECT id FROM texts";

impl Shot {
    fn new(own: Backup, from: usize, epoch: u32) -> Self {
        let conn = Connection::open(&own.path).unwrap();
        let mut links: BTreeMap<Obj, Vec<Obj>> = BTreeMap::new();
        for own in rows_of(&conn, LINKS) {
            let (item, source) = own.split_once(' ').unwrap();
            let [item, source] = [item, source].map(|own| Obj::parse(own).unwrap());
            links.entry(item).or_default().push(source);
        }
        let values = values_of(&rows_of(&conn, VALUES));
        let texts = rows_of(&conn, TEXTS).into_iter().collect();
        Self {
            own,
            from,
            epoch,
            values,
            links,
            texts,
        }
    }

    /// 控えの後に起きたことを、元を素朴にたどって当てた値。`all` なら、確かでないものも当てる
    fn later(&self, obj: Obj, past: &[Past], all: bool) -> Levels {
        let (mut sources, mut waiting) = (BTreeSet::new(), vec![obj]);
        while let Some(own) = waiting.pop() {
            if sources.insert(own) {
                waiting.extend(self.links.get(&own).into_iter().flatten());
            }
        }
        let mut value = self.values[&obj];
        for own in past[self.from..].iter().filter(|own| own.sure || all) {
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
    /// 対象と番号の組と、それを作った操作
    used: BTreeMap<Obj, String>,
    /// 消した、文章の一部
    erased: BTreeSet<(String, String)>,
    /// 相手から最後に読んだ値
    theirs: BTreeMap<Obj, Levels>,
    counts: [usize; 8],
}

impl Truth {
    /// どの操作の後にも成り立つこと
    fn check(&mut self, store: &Store, why: &str) {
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
        }
        for own in rows(store, "SELECT id || ' ' || body FROM texts") {
            let (id, body) = own.split_once(' ').unwrap();
            let back = self
                .erased
                .iter()
                .find(|own| own.0 == id && body.contains(&own.1));
            assert_eq!(back, None, "{why}: 消した文章が戻った");
        }
    }

    /// 番号は、どの対象でも、使ったことのあるものより大きい
    fn next(&self, store: &Store, number: u128) -> Obj {
        let id = Ulid::from_bits(number);
        let all = rows(store, "SELECT key FROM scopes").into_iter();
        let all = all
            .filter_map(|own| Obj::parse(&own))
            .filter(|own| own.id() == id);
        let last = all.filter_map(|own| own.part()).max().unwrap_or(0);
        let deadline = Instant::now() + Duration::from_secs(60);
        let next = store
            .read_until(deadline, |tx| crate::after::next_number(tx, last))
            .unwrap();
        let own = knowledge(number, next);
        let last = self.used.range(..knowledge(number, u32::MAX)).next_back();
        assert!(
            last.is_none_or(|(last, _)| last.id() != id || *last < own),
            "{own:?} {last:?}"
        );
        own
    }

    /// 戻し、値と、断るかどうかが、履歴から決まるものと同じかを確かめる
    fn restore(&mut self, root: &Path, at: usize, crash: Option<&'static str>, why: &str) {
        let (store, op) = (patient(root), fresh());
        let readable = store.position().is_ok() && dump_or_none(&store).is_some();
        let before = readable.then(|| {
            let texts: BTreeSet<_> = rows(&store, TEXTS).into_iter().collect();
            (values_of(&rows(&store, VALUES)), texts, dump(&store))
        });
        let shot = &self.shots[at];
        let which = match shot.own.path.starts_with(folder(root)) {
            true => Which::Id(shot.own.id),
            false => Which::File(&shot.own.path),
        };
        let has = |obj| before.as_ref().and_then(|own| own.0.get(obj));
        let known = shot.epoch == self.epoch
            || before.as_ref().is_some_and(|(values, texts, _)| {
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
            // 書き戻した後なら、最初の返事が返る
            run();
        }
        let done = done.unwrap();
        assert_eq!(done.carried, readable && known, "{why}");
        let told = done.warnings.contains(&Warning::RestoredUnread);
        assert_eq!(told, !readable, "{why}");
        let again = restore(&store, op, which, !known).unwrap();
        assert_eq!(
            again,
            Restored {
                warnings: vec![],
                ..done.clone()
            }
        );

        let after = values_of(&rows(&store, VALUES));
        assert!(after.keys().eq(shot.values.keys()), "{why}");
        let mut more = Vec::new();
        for (obj, value) in &after {
            match has(obj) {
                Some(now) => {
                    let mut both = shot.values[obj];
                    min(&mut both, now);
                    assert_eq!(*value, both, "{why}: {obj} は、控えと今の厳しい方ではない");
                }
                None if known => {
                    // 確かなものはすべて効き、起きていないことでは厳しくならない
                    let sure = shot.later(*obj, &self.past, false);
                    let all = shot.later(*obj, &self.past, true);
                    let fits = (0..5).all(|at| (all[at]..=sure[at]).contains(&value[at]));
                    assert!(fits, "{why}: {obj} {value:?} {all:?} {sure:?}");
                    self.counts[0] += 1;
                }
                None => self.counts[1] += 1,
            }
            let denied = denied(has(obj).unwrap_or(&OPEN), value);
            more.push(Past {
                root: *obj,
                denied,
                alone: true,
                sure: true,
                late: false,
            });
        }
        // 補えないものがあれば、今のDBにある記録も、すべて可から始める
        let kept = |obj: &Obj, own: &Levels| {
            let known = known && before.as_ref().is_some_and(|own| own.0.contains_key(obj));
            (*obj, if known { *own } else { OPEN })
        };
        let theirs = after.keys().filter(|obj| !obj.kind().is_own());
        self.theirs = theirs
            .map(|obj| kept(obj, self.theirs.get(obj).unwrap_or(&OPEN)))
            .collect();
        let sql = "SELECT key || ' ' || their_external || ' ' || their_ai FROM scopes
                   WHERE side = 'peer'";
        assert_eq!(values_of(&rows(&store, sql)), self.theirs, "{why}");
        // 承知で失ったものは、戻ってよい
        if !known {
            let back = rows(&store, "SELECT id || ' ' || body FROM texts");
            self.erased.retain(|own| {
                !back
                    .iter()
                    .any(|text| text.starts_with(&own.0) && text.contains(&own.1))
            });
        }
        let from = self.past.len();
        self.past.extend(more);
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
            self.shots.push(Shot::new(own, from, self.epoch));
        }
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

const SECRET: &str = "架空の秘密";

/// 知識1に文章を付け、控えを取り、知識2とその先を作り、もう一つ控えを取り、消して、厳しくした。
/// 途中で止める試験のために、写しに時間のかかる大きさにする
fn prepared(root: &Path) -> [Backup; 2] {
    let store = patient(root);
    let peer = obj(Kind::WmhReport, 1);
    super::scopes::reread(&store, 1, peer, deny(&[]));
    let body = SECRET.to_owned() + &"長い文章".repeat(25_000);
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
        let [old, newer] = prepared(&root);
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
        assert!(use_(versions[2]).is_err());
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
        if !broken {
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
    let [_, newer] = prepared(&base);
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
                    assert_eq!(position.as_ref() == Ok(&own.position), done, "{point}");
                    assert_eq!(
                        (again(id(OP)).position, own.carried),
                        (own.position, !broken)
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
            }
            seen.len()
        });
        for _ in 0..8 {
            restore(&store, fresh(), Which::Id(old.id), false).unwrap();
            std::thread::sleep(Duration::from_millis(30));
        }
        fs::write(&stop, "").unwrap();
        child.wait_for("finished");
        assert!(reading.join().unwrap() > 3);
    });
    let count: usize = fs::read_to_string(root.join("済み"))
        .unwrap()
        .parse()
        .unwrap();
    assert!(count > 8, "{count}");
    let ai = now(&store, both[0]).unwrap().ai;
    assert_eq!(ai.except().count(), count + 1);
}

/// 壊れたDBは、どの壊れ方でも、ファイルを残して戻せる。形が新しいDBと、壊れた控えでは断り、何も
/// 変えない。途中で切れた記録は使わない。控えがあってDBがなければ、`init` を断る
#[test]
fn kbp_34_what_cannot_be_trusted_is_not_used() {
    let dir = TempDir::new("untrusted");
    let base = made(&dir, "base");
    let [old, newer] = prepared(&base);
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
    assert_eq!(rows(&store, "SELECT floor || '' FROM meta"), ["101000"]);
    applied(change(&store, fresh(), vec![]));
}

/// KBP-33、34。作る、読み直す、厳しくする、人が緩める、消す、控えを作る、写す、戻す、DBが読めなくなる、
/// 記録を書けない、記録が失われる、途中で落ちる、を無作為に行う
#[test]
fn kbp_34_random_histories_survive_any_restore() {
    let dir = TempDir::new("histories");
    // 長く流すときは、最初の種を変え、数を増やす
    let given = |name, own| std::env::var(name).map_or(own, |own| own.parse().unwrap());
    let from: u32 = given("KBP_RESTORE_FROM", 0);
    let rounds = from..from + given("KBP_RESTORE_ROUNDS", 6);
    let counts = std::thread::scope(|scope| {
        let rounds: Vec<_> = rounds
            .map(|round| {
                let dir = &dir;
                scope.spawn(move || history(dir, round))
            })
            .collect();
        rounds
            .into_iter()
            .map(|own| own.join().unwrap())
            .collect::<Vec<_>>()
    });
    // どの場面も、十分に起きている
    let sums = std::array::from_fn::<_, 8, _>(|at| counts.iter().map(|own| own[at]).sum::<usize>());
    assert!(sums.iter().all(|sum| *sum > 5), "{sums:?}");
}

/// 記録から当てた対象、承知で失った対象、読めないまま戻した、読めて戻した、読めなくなった、
/// 書けない記録、途中で落ちた、緩めた、のそれぞれの回数を返す
fn history(dir: &TempDir, round: u32) -> [usize; 8] {
    let root = &made(dir, &format!("history-{round}"));
    let out = dir.join(format!("out-{round}"));
    fs::create_dir(&out).unwrap();
    let (store, mut dice) = (patient(root), dice(100 + round));
    let roll = &mut dice;
    let peers = [1, 2].map(|at| obj(Kind::WmhReport, at));
    let mut truth = Truth {
        past: vec![],
        shots: vec![],
        epoch: 0,
        used: BTreeMap::new(),
        erased: BTreeSet::new(),
        theirs: BTreeMap::new(),
        counts: [0; 8],
    };
    let mut writable = true;
    for step in 0..40 {
        let why = format!("{round}-{step}");
        let values = values_of(&rows(&store, VALUES));
        let own: Vec<Obj> = values
            .keys()
            .copied()
            .filter(|own| own.kind().is_own())
            .collect();
        let pick =
            |roll: &mut dyn FnMut(u32) -> u32, all: &[Obj]| all[roll(all.len() as u32) as usize];
        let mut happen = |root, denied, done| {
            truth.past.push(Past {
                root,
                denied,
                alone: false,
                sure: done && writable,
                late: done && !writable,
            })
        };
        match if step < 2 { 3 } else { roll(20) } {
            0..3 => {
                let known: Vec<Obj> = values.keys().copied().collect();
                let basis: Vec<_> = (0..roll(3)).map(|_| pick(roll, &known)).collect();
                let next = truth.next(&store, 1 + u128::from(roll(3)));
                let made = with_text(next, scope(roll), &basis, fresh(), "甲の話、乙の話");
                applied(change(&store, fresh(), made));
            }
            3..6 => {
                let peer = peers[if step < 2 { step } else { roll(2) as usize }];
                let value = if step < 2 { deny(&[]) } else { scope(roll) };
                let read = [reading_in(peer, note(&store, peer), value.clone(), [1, 1])];
                assert_eq!(store.reread(fresh(), Time(NOW), &read).unwrap().again, []);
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
            6..9 if !own.is_empty() => {
                let (obj, to) = (pick(roll, &own), scope(roll));
                // 時々、確定の前で落ちる。記録にだけ残ることがある
                let mut done = false;
                let crashed = match roll(4) {
                    0 => crash_at("note:synced", || {
                        done = change(&store, fresh(), tighten([(obj, to.clone())])).is_ok()
                    }),
                    _ => {
                        applied(change(&store, fresh(), tighten([(obj, to.clone())])));
                        done = true;
                        false
                    }
                };
                assert_ne!(done, crashed);
                happen(obj, denied(&values[&obj], &levels(&to)), done);
            }
            9 | 10 if !own.is_empty() => {
                loosen(root, pick(roll, &own), &deny(&[]));
                truth.counts[7] += 1;
            }
            11 if writable => {
                let texts = rows(&store, TEXTS);
                if !texts.is_empty() {
                    let text = texts[roll(texts.len() as u32) as usize].clone();
                    let part = ["甲", "乙"][roll(2) as usize];
                    if redact(&store, id(&text), part) {
                        truth.erased.insert((text, part.into()));
                    }
                }
            }
            12 | 13 if writable => {
                let to = (roll(3) == 0).then_some(&*out);
                let made = back_up(&store, to);
                truth
                    .shots
                    .push(Shot::new(made, truth.past.len(), truth.epoch));
            }
            14 => {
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
                    // 書けなかった分は、次の操作で足す
                    applied(change(&store, fresh(), vec![]));
                    truth.past.iter_mut().for_each(|own| own.sure |= own.late);
                }
            }
            15 if writable && roll(3) == 0 => {
                fs::remove_file(file(root)).unwrap();
                assert_eq!(
                    applied(change(&store, fresh(), vec![])).warnings,
                    [Warning::NoteRestarted]
                );
                truth.epoch += 1;
            }
            16.. if !truth.shots.is_empty() => {
                let at = roll(truth.shots.len() as u32) as usize;
                if roll(3) == 0 {
                    ruin(root, roll(4));
                    truth.counts[4] += 1;
                }
                if !writable {
                    set_writable(root, true);
                    writable = true;
                    // 書けなかった分は、読めれば今のDBにあり、読めなければ失われる
                    let readable = dump_or_none(&store).is_some();
                    for own in &mut truth.past {
                        own.sure |= own.late && readable;
                        own.late = false;
                    }
                }
                let points = [
                    "note:synced",
                    "restore:noted",
                    "restore:ready",
                    "restore:written",
                    "restore:aside",
                    "restore:cleared",
                ];
                let crash = (roll(3) == 0).then(|| points[roll(6) as usize]);
                truth.restore(root, at, crash, &why);
            }
            _ => {}
        }
        truth.check(&store, &why);
    }
    truth.counts
}
