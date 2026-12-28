//! 公開範囲の値の保存の試験。計算は `kbp-rules` のものを使い、期待する値は、全部を持つ台帳か、
//! 元を素朴にたどって求める。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::actors::By;
use kbp_rules::change::{Change, EventKind, Field, NewText, Operation, Outcome, Request};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::{Kind, LARGEST, Obj};
use kbp_rules::reason::{Reason, Reject};
use kbp_rules::visibility::{
    Ai, Conversation, Event, External, Ledger, LedgerBuilder, Permit, Provider, Scope,
};
use kbp_rules::written::{Basis, New};
use serde_json::json;

use super::change::{AUTOMATION, OP, applied, dump, first_link, fresh, id, owner, request};
use super::*;
use crate::scopes::{ledger, value};
use crate::{ChangeError, Done, Position, Reading, Reads, Seen};

/// すべて可で、`names` だけが不可の値
pub fn deny(names: &[&str]) -> Scope {
    let except = names
        .iter()
        .map(|own| (Provider::new(own).unwrap(), Permit::Deny));
    Scope {
        ai: Ai::new(Permit::Allow, except),
        external: External::Public,
    }
}

pub fn obj(kind: Kind, number: u128) -> Obj {
    let id = Ulid::from_bits(number);
    let part = Some(1);
    Obj::new(kind, id, None)
        .or_else(|| Obj::new(kind, id, part))
        .unwrap()
}

pub fn new(own: Scope, basis: &[Obj]) -> New {
    New {
        own,
        conversation: Conversation::NoFile,
        basis: basis.iter().map(|own| Basis::one(*own)).collect(),
    }
}

/// 値の変更だけの操作。いつも同じ人が、同じ時刻に行う
pub fn change(store: &Store, op: Ulid, changes: Vec<Change>) -> Result<Done, ChangeError> {
    change_at(store, op, Time(1_797_000_000_000), changes)
}

pub fn change_at(
    store: &Store,
    op: Ulid,
    at: Time,
    changes: Vec<Change>,
) -> Result<Done, ChangeError> {
    let own = Request {
        op,
        at,
        ..request(Operation::Capture, Some(owner()))
    };
    let outcome = Outcome {
        changes,
        ..Outcome::default()
    };
    store.change(&own, &json!({}), |_| Ok::<_, Reason>(outcome))
}

fn create(store: &Store, new: impl IntoIterator<Item = (Obj, New)>) -> Result<Done, ChangeError> {
    change(
        store,
        fresh(),
        vec![Change::Create(new.into_iter().collect())],
    )
}

pub fn tighten(to: impl IntoIterator<Item = (Obj, Scope)>) -> Vec<Change> {
    let (to, reason) = (to.into_iter().collect(), None);
    vec![Change::Tighten { to, reason }]
}

/// 尋ねる前に、読んだ回数を控える
pub fn note(store: &Store, obj: Obj) -> Reads {
    store.reads(&[obj]).unwrap()[&obj]
}

/// 相手の世代。1は、初めのもの
fn generation(number: u128) -> Ulid {
    Ulid::from_bits(number)
}

/// 相手が、控えから戻っていないときの読み取り
fn reading(obj: Obj, reads: Reads, value: Scope) -> Reading {
    reading_in(obj, reads, value, [1, 1])
}

/// `seen` は、尋ねる前と後に見た世代。世代のない種類では使わない
pub fn reading_in(obj: Obj, reads: Reads, value: Scope, seen: [u128; 2]) -> Reading {
    let [before, after] = seen.map(generation);
    let seen = obj
        .kind()
        .has_generation()
        .then_some(Seen { before, after });
    Reading {
        shut: false,
        obj,
        reads,
        seen,
        value,
    }
}

/// 間にほかの読み取りが入らない読み直し
pub fn reread(store: &Store, at: u64, obj: Obj, now: Scope) -> Vec<Obj> {
    let read = [reading(obj, note(store, obj), now)];
    let done = store.reread(fresh(), Time(at), &read).unwrap();
    assert_eq!(done.again, []);
    done.changed
}

fn view<T>(store: &Store, read: impl FnOnce(&rusqlite::Transaction) -> T) -> T {
    let deadline = Instant::now() + Duration::from_secs(60);
    let read = |tx: &rusqlite::Transaction| Ok::<_, StoreError>(read(tx));
    store.read_until(deadline, read).unwrap()
}

pub fn now(store: &Store, obj: Obj) -> Option<Scope> {
    view(store, |tx| value(tx, obj).unwrap())
}

pub fn rows(store: &Store, sql: &str) -> Vec<String> {
    view(store, |tx| rows_of(tx, sql))
}

pub fn rows_of(conn: &Connection, sql: &str) -> Vec<String> {
    let mut all = conn.prepare(sql).unwrap();
    let rows = all.query_map([], |row| row.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

/// 人が緩める
pub fn loosen(root: &Path, obj: Obj, to: &Scope) {
    let (to, reason) = ([(obj, to.clone())].into(), None);
    let loosen = Change::Loosen { to, reason };
    applied(change(&patient(root), fresh(), vec![loosen]));
}

/// 報告Rと文書Dから知識K、Kから変更案Pを書いた。Kは先にclaudeが不可で、Pは人が緩めてある
fn denied_between(root: &Path) -> [Obj; 4] {
    let store = patient(root);
    let kinds = [
        Kind::WmhReport,
        Kind::Document,
        Kind::Knowledge,
        Kind::Proposal,
    ];
    let [r, d, k, p] = kinds.map(|kind| obj(kind, 1));
    for record in [r, d] {
        assert_eq!(reread(&store, 10, record, deny(&[])), []);
    }
    applied(create(&store, [(k, new(deny(&["claude"]), &[r, d]))]));
    applied(create(&store, [(p, new(deny(&[]), &[k]))]));
    assert_eq!(now(&store, p), Some(deny(&["claude"])));
    loosen(root, p, &deny(&[]));
    [r, d, k, p]
}

/// KBP-10。間の知識が先に不可になっていても、その先の変更案まで伝える。読むのは変わるものから先
/// だけで、書くのは変わったものだけ
#[test]
fn kbp_10_a_denial_passes_an_already_denied_item() {
    let dir = TempDir::new("between");
    let root = made(&dir, "root");
    let store = patient(&root);
    let [r, d, k, p] = denied_between(&root);
    let read = view(&store, |tx| ledger(tx, &[r]).unwrap());
    let known = [r, d, k, p].map(|obj| read.value(&obj).is_some());
    assert_eq!(known, [true, false, true, true]);

    let before = store.position().unwrap();
    assert_eq!(reread(&store, 20, r, deny(&["claude"])), [p]);
    assert_eq!(now(&store, p), Some(deny(&["claude"])));
    assert_eq!(now(&store, k), Some(deny(&["claude"])));
    let kept = "SELECT concat_ws(' ', key, cause, root, before, after, their_before, their_after)
                FROM scope_changes WHERE cause <> 'loosen' ORDER BY key";
    let [was, is] = [&[][..], &["claude"]].map(|names| crate::value::scope_text(&deny(names)));
    let expected = [
        format!("{p} derived {r} {was} {is}"),
        format!("{r} reread {was} {is} {was} {is}"),
    ];
    assert_eq!(rows(&store, kept), expected);
    let events = store.changes(before, &EventKind::ALL, std::num::NonZeroU32::MAX);
    let events = events.unwrap().items;
    assert_eq!(events.len(), 1);
    assert_eq!((events[0].event.obj, events[0].by), (p, None));
}

/// 値が同じ読み直しは、読んだ回数と、確かめた日時だけを新しくする。つないだ領域では、自動処理の
/// 担当が操作した人になる
#[test]
fn kbp_9_a_reread_that_changes_nothing_is_not_an_operation() {
    let dir = TempDir::new("reread");
    let root = made(&dir, "root");
    let store = patient(&root);
    let [r, _, _, p] = denied_between(&root);
    let checked = || {
        rows(
            &store,
            "SELECT reads || ' ' || checked_at FROM scopes WHERE key GLOB 'wmh:*'",
        )
    };
    let others = || {
        let all = dump(&store).into_iter();
        all.filter(|row| !row.contains(&r.to_string()))
            .collect::<Vec<_>>()
    };
    let before = others();
    assert_eq!(reread(&store, 20, r, deny(&[])), []);
    assert_eq!((checked(), others()), (vec!["2 20".into()], before));

    applied(first_link(&store, id(OP), owner()));
    let from = store.position().unwrap();
    assert_eq!(reread(&store, 30, r, deny(&["claude"])), [p]);
    let events = store.changes(from, &[EventKind::Visibility], std::num::NonZeroU32::MIN);
    assert_eq!(events.unwrap().items[0].by, Some(By::Wmh(id(AUTOMATION))));
    // 相手が緩んでも、元にしたものは緩まない
    assert_eq!(reread(&store, 40, r, deny(&[])), []);
    assert_eq!(now(&store, r), Some(deny(&[])));
    assert_eq!(now(&store, p), Some(deny(&["claude"])));
}

/// KBP-9。読んだ順は、時刻ではなく、尋ねる前に控えた回数で決める。遅れて届いた答えは、不可でも可でも、
/// 控えから戻った後のものでも、何も変えずに尋ね直しになる。時刻は、すべて同じにしてある
#[test]
fn kbp_9_a_late_answer_changes_nothing_and_is_asked_again() {
    let dir = TempDir::new("late");
    let store = patient(&made(&dir, "root"));
    let records = [1, 2, 3].map(|at| obj(Kind::WmhReport, at));
    let (open, closed) = (deny(&[]), deny(&["claude"]));
    let keep = |obj, reads, value: &Scope, seen| {
        let read = [reading_in(obj, reads, value.clone(), [seen, seen])];
        let before = dump(&store);
        let done = store.reread(fresh(), Time(1), &read).unwrap();
        assert!(done.again.is_empty() || dump(&store) == before);
        done.again.is_empty()
    };
    // まだ読んだことのない記録も、同じ。先に保存した方だけが取り込まれる
    for obj in records {
        let unread = note(&store, obj);
        assert_eq!(unread.count, None);
        assert!(keep(obj, unread, &open, 1));
        assert!(!keep(obj, unread, &closed, 1));
        assert_eq!(note(&store, obj).count, Some(1));
    }
    let [a, b, c] = records;

    // 不可、`resync` の可、遅れて届いた不可、可。保った不可は消えない
    let late = note(&store, a);
    assert!(keep(a, late, &closed, 1));
    assert!(keep(a, note(&store, a), &open, 2));
    assert!(!keep(a, late, &closed, 1));
    assert!(keep(a, note(&store, a), &open, 2));
    assert_eq!(now(&store, a), Some(closed.clone()));

    // 同じ時に尋ねた、不可と可。後から届いた可は取り込まず、尋ね直した可は取り込む
    let same = note(&store, b);
    assert!(keep(b, same, &closed, 1));
    assert!(!keep(b, same, &open, 1));
    assert_eq!(now(&store, b), Some(closed.clone()));
    assert!(keep(b, note(&store, b), &open, 1));
    assert_eq!(now(&store, b), Some(open.clone()));

    // 不可、遅れて届いた `resync` の可、可。可になったことに気づける
    let late = note(&store, c);
    assert!(keep(c, late, &closed, 1));
    assert!(!keep(c, late, &open, 2));
    assert!(keep(c, note(&store, c), &open, 1));
    assert_eq!(now(&store, c), Some(open.clone()));

    // 一つの読み直しに同じ対象が二度あるものと、相手の記録ではないもの、
    // 種類と世代の有無が合わないものは断る
    let own = obj(Kind::Entry, 1);
    applied(create(&store, [(own, new(open.clone(), &[]))]));
    let twice = reading(a, note(&store, a), open.clone());
    let doc = obj(Kind::Document, 1);
    let unread = note(&store, doc);
    let doc = reading(doc, unread, open.clone());
    let swapped = [
        Reading {
            shut: false,
            seen: None,
            ..twice.clone()
        },
        Reading {
            shut: false,
            seen: twice.seen,
            ..doc
        },
    ];
    for (wrong, why) in [
        (vec![twice.clone(), twice], "同じ対象が二度"),
        (vec![reading(own, unread, open)], "相手の記録ではない"),
        (swapped[..1].to_vec(), "世代の有無"),
        (swapped[1..].to_vec(), "世代の有無"),
    ] {
        match store.reread(fresh(), Time(1), &wrong) {
            Err(ChangeError::Store(StoreError::Internal(own))) if own.contains(why) => {}
            other => panic!("{why}: {other:?}"),
        }
    }
    assert!(store.reads(&[own]).is_err());
}

/// KBP-9。相手が控えから戻ったかは、一緒に読んでも、記録ごとに決める。戻った後の値をもう読んだ
/// 記録は、本当の「可」に気づき、まだ読んでいない記録は、不可を保つ
#[test]
fn kbp_9_a_restored_peer_is_noticed_record_by_record() {
    let dir = TempDir::new("mixed");
    let store = patient(&made(&dir, "root"));
    let [x, y] = [1, 2].map(|at| obj(Kind::WmhReport, at));
    let (open, closed) = (deny(&[]), deny(&["claude"]));
    let read = |all: &[(Obj, &Scope)], seen| {
        let all = all
            .iter()
            .map(|(obj, value)| reading_in(*obj, note(&store, *obj), (*value).clone(), seen));
        let done = store.reread(fresh(), Time(1), &all.collect::<Vec<_>>());
        assert_eq!(done.unwrap().again, []);
    };
    let both = || [x, y].map(|obj| now(&store, obj).unwrap());
    read(&[(x, &open), (y, &open)], [1, 1]);
    read(&[(x, &closed), (y, &closed)], [1, 1]);
    // 相手が戻り、Xは不可、Yは可。Xだけを読み直した後、Xが本当に可になる
    read(&[(x, &closed)], [2, 2]);
    read(&[(x, &open), (y, &open)], [2, 2]);
    assert_eq!(both(), [open.clone(), closed.clone()]);
    let sql = "SELECT cause FROM scope_changes
               WHERE op_id = (SELECT max(op_id) FROM scope_changes) ORDER BY key";
    assert_eq!(rows(&store, sql), ["reread", "resync"]);

    // 尋ねている間に戻った。覚えるのは前の世代なので、次も戻ったとみなし、不可を保つ
    read(&[(x, &closed), (y, &closed)], [2, 2]);
    read(&[(x, &closed)], [2, 3]);
    read(&[(x, &open), (y, &open)], [3, 3]);
    assert_eq!(both(), [closed.clone(), closed.clone()]);
    // 尋ねる前だけが、覚えている世代と違うときも、戻ったとみなす
    read(&[(x, &closed), (y, &closed)], [3, 3]);
    read(&[(x, &open)], [4, 3]);
    assert_eq!(both(), [closed.clone(), closed.clone()]);
}

/// 重なる読み手の試験で読む、相手の記録の数
const RECORDS: usize = 5;

/// 相手の本当の履歴。後ろほど新しい。二つ目は、控えから戻ってその値になったか
struct Truth(Vec<([Scope; RECORDS], bool)>);

impl Truth {
    fn now(&self) -> &[Scope; RECORDS] {
        &self.0.last().unwrap().0
    }

    /// 今の世代。控えから戻るたびに変わる
    fn generation(&self) -> u128 {
        1 + self.0.iter().filter(|own| own.1).count() as u128
    }

    /// `from` の後、`to` までに、相手の側で本当に緩んだか。戻ったことによる変化は数えない
    fn loosened(&self, record: usize, from: usize, to: usize, level: usize) -> bool {
        let value = |at: usize| levels(&self.0[at].0[record])[level];
        (from + 1..=to).any(|at| !self.0[at].1 && value(at) > value(at - 1))
    }
}

/// 値を、別々に緩み得る所に分けたもの。大きいほど緩い
pub fn levels(own: &Scope) -> [u8; 5] {
    let of = |name| own.ai.of(&Provider::new(name).unwrap()) as u8;
    let (external, all) = (own.external as u8, own.ai.all() as u8);
    [external, all, of("claude"), of("codex"), of("agy")]
}

/// 一つの記録の値を、保存とは別に、単純に計算したもの。相手の値、使う値、覚えている世代
#[derive(Clone, Copy)]
struct Simple {
    theirs: [u8; 5],
    ours: [u8; 5],
    generation: u128,
}

impl Simple {
    /// 採用された読み取りを当てる。戻っていたかを返す
    fn take(&mut self, now: [u8; 5], [before, after]: [u128; 2]) -> bool {
        let restored = before != self.generation || after != self.generation;
        for (level, now) in now.into_iter().enumerate() {
            let (theirs, ours) = (self.theirs[level], &mut self.ours[level]);
            // `external`（初めの一つ）は、相手より厳しくしてあれば、相手が緩んでも保つ
            let keeps = restored || (level == 0 && *ours != theirs);
            if keeps {
                *ours = now.min(*ours);
            } else if now != theirs {
                *ours = now;
            }
        }
        (self.theirs, self.generation) = (now, before);
        restored
    }
}

/// 読み手の、していること
#[derive(Clone)]
enum Reader {
    Idle,
    /// 回数を控えて、相手の世代を見た
    Noted(Vec<(usize, Reads)>, u128),
    /// 相手が答えた。まだ保存していない。最後は、答えた時の履歴の番号
    Asked(Vec<(usize, Reads)>, u128, usize),
}

/// KBP-9、10。複数の読み手が、尋ねる、待つ、保存する、尋ね直すを、無作為の順で行い、その間に、
/// 相手の側で値が変わり、控えからも戻る。知った不可は、相手の側で本当に可に変わったときだけ消える。
/// すべての読み手が尋ね直し終えれば、最後に読んだ値は、相手の今の値と同じになる。使う値は、
/// 採用された読み取りを記録ごとに順に当てた、単純な計算と、いつも同じになる
#[test]
fn kbp_9_overlapping_readers_neither_forget_nor_miss() {
    let dir = TempDir::new("readers");
    let counts = std::thread::scope(|scope| {
        let rounds = [0, 1, 2, 3].map(|round| {
            let store = patient(&made(&dir, &round.to_string()));
            let reader = reader(&dir.join(round.to_string()));
            scope.spawn(move || overlap(&store, &reader, &mut dice(round)))
        });
        rounds.map(|own| own.join().unwrap())
    });
    // どの場面も、十分に起きている
    let sums = [0, 1, 2, 3].map(|at| counts.iter().map(|own| own[at]).sum::<usize>());
    assert!(sums.iter().all(|sum| *sum > 10), "{counts:?}");
}

/// 尋ね直し、戻ったとみなした、緩んだ、一緒に読んだ中で戻ったかが分かれた、のそれぞれの回数を返す
fn overlap(store: &Store, reader: &Connection, roll: &mut impl FnMut(u32) -> u32) -> [usize; 4] {
    const READERS: usize = 3;
    let kinds = [
        Kind::WmhReport,
        Kind::WmhDoc,
        Kind::WmhTask,
        Kind::Message,
        Kind::Turn,
    ];
    let records = kinds.map(|kind| obj(kind, 1));
    let item = obj(Kind::Knowledge, 1);
    for record in records {
        reread(store, 1, record, deny(&[]));
    }
    applied(create(store, [(item, new(deny(&[]), &records))]));

    let mut truth = Truth(vec![(records.map(|_| deny(&[])), false)]);
    // 記録ごとの、取り込んだ値の履歴の番号と、使う値の単純な計算
    let mut taken = [0; RECORDS];
    let start = levels(&deny(&[]));
    let mut simple = [Simple {
        theirs: start,
        ours: start,
        generation: 1,
    }; RECORDS];
    let mut readers = vec![Reader::Idle; READERS];
    // 相手から変わったと知らされて、まだ誰も尋ね始めていないもの
    let mut waiting = BTreeSet::new();
    let mut counts = [0; 4];
    for step in 0..240 {
        // 時々、相手を止めて、すべての読み手に終わらせる
        let settling = step % 40 == 39;
        let mut turns = 0;
        loop {
            if settling {
                let idle = readers.iter().all(|own| matches!(own, Reader::Idle));
                if idle && waiting.is_empty() {
                    break;
                }
                turns += 1;
                assert!(turns < 200, "尋ね直しが終わらない");
            } else if roll(4) == 0 {
                // 変わった記録だけを知らせる。控えから戻れば、すべて
                let (mut next, back) = (truth.now().clone(), roll(4) == 0);
                if back {
                    next = truth.0[roll(truth.0.len() as u32) as usize].0.clone();
                    waiting.extend(0..RECORDS);
                } else {
                    let own = roll(RECORDS as u32) as usize;
                    next[own] = scope(roll);
                    waiting.insert(own);
                }
                truth.0.push((next, back));
                break;
            }
            let at = roll(READERS as u32) as usize;
            readers[at] = match std::mem::replace(&mut readers[at], Reader::Idle) {
                Reader::Idle => {
                    if settling && waiting.is_empty() {
                        continue;
                    }
                    // 知らせのあったものと、なかったものを混ぜて尋ねる。止めた後は、あったものだけ
                    let some = (0..RECORDS).filter(|own| {
                        let wanted = !settling || waiting.contains(own);
                        wanted && roll(2) == 0
                    });
                    let some: Vec<usize> = some.collect();
                    waiting.retain(|own| !some.contains(own));
                    let noted = some.iter().map(|own| (*own, note(store, records[*own])));
                    Reader::Noted(noted.collect(), truth.generation())
                }
                Reader::Noted(noted, before) => Reader::Asked(noted, before, truth.0.len() - 1),
                Reader::Asked(noted, before, asked) => {
                    // 尋ねた後に、世代をもう一度見る
                    let seen = [before, truth.generation()];
                    let values = &truth.0[asked].0;
                    let values_now = || records.map(|own| value(reader, own).unwrap().unwrap());
                    let was = values_now();
                    let read = noted.iter().map(|(own, reads)| {
                        reading_in(records[*own], *reads, values[*own].clone(), seen)
                    });
                    let read: Vec<_> = read.collect();
                    let time = Time(u64::from(roll(9)));
                    let done = store.reread(fresh(), time, &read).unwrap();
                    let is = values_now();
                    counts[0] += done.again.len();
                    let (mut again, mut restored) = (Vec::new(), BTreeSet::new());
                    for (own, _) in noted {
                        if done.again.contains(&records[own]) {
                            again.push((own, note(store, records[own])));
                        } else {
                            restored.insert(simple[own].take(levels(&values[own]), seen));
                            let from = std::mem::replace(&mut taken[own], asked);
                            let pairs = levels(&was[own]).into_iter().zip(levels(&is[own]));
                            for (level, (was, is)) in pairs.enumerate() {
                                if is > was {
                                    counts[2] += 1;
                                    let real = truth.loosened(own, from, asked, level);
                                    assert!(real, "{step}: {own}");
                                }
                            }
                        }
                        assert_eq!(levels(&is[own]), simple[own].ours, "{step}: {own}");
                    }
                    counts[1] += usize::from(restored.contains(&true));
                    counts[3] += usize::from(restored.len() == 2);
                    // 元にしたものは、緩まず、使う値より緩くない
                    let derived = value(reader, item).unwrap().unwrap();
                    for value in is {
                        assert_eq!(derived.combine(&value), derived, "{step}");
                    }
                    match again.is_empty() {
                        true => Reader::Idle,
                        false => Reader::Noted(again, truth.generation()),
                    }
                }
            };
            if !settling {
                break;
            }
        }
        if settling {
            for (own, record) in records.iter().enumerate() {
                let sql =
                    format!("SELECT their_ai || their_external FROM scopes WHERE key = '{record}'");
                let value = &truth.now()[own];
                let expected = crate::value::ai_text(&value.ai) + value.external.name();
                assert_eq!(rows_of(reader, &sql), [expected], "{step}");
            }
        }
    }
    counts
}

/// 直接変えた対象が一つだけなら、伝わったもののきっかけとして残す。二つ以上なら、空にする。
/// 伝わった後に直接厳しくしたものには、直接のきっかけと理由を残す
#[test]
fn the_root_is_kept_only_when_there_is_one() {
    let dir = TempDir::new("root-of");
    let store = patient(&made(&dir, "root"));
    let [a, b] = [1, 2].map(|at| obj(Kind::WmhReport, at));
    let [x, y, z] = [1, 2, 3].map(|at| obj(Kind::Entry, at));
    for record in [a, b] {
        reread(&store, 1, record, deny(&[]));
    }
    applied(create(&store, [(x, new(deny(&[]), &[a]))]));
    applied(create(&store, [(y, new(deny(&[]), &[b]))]));
    applied(create(&store, [(z, new(deny(&[]), &[x]))]));
    let kept = || {
        let sql = "SELECT concat_ws(' ', key, cause, root, body) FROM scope_changes AS own
                   LEFT JOIN texts ON texts.id = reason
                   WHERE own.op_id = (SELECT op_id FROM scope_changes ORDER BY op_id DESC LIMIT 1)
                   ORDER BY key";
        rows(&store, sql)
    };
    let read = |values: [Scope; 2]| {
        let read = [a, b].into_iter().zip(values);
        let read = read.map(|(obj, value)| reading(obj, note(&store, obj), value));
        let read: Vec<_> = read.collect();
        store.reread(fresh(), Time(2), &read).unwrap()
    };
    // 一緒に読んでも、値の変わらなかった記録は、きっかけではない
    read([deny(&["claude"]), deny(&[])]);
    let expected = [
        format!("{x} derived {a}"),
        format!("{z} derived {a}"),
        format!("{a} reread"),
    ];
    assert_eq!(kept(), expected);
    // 片方が緩み、もう片方が厳しくなっても、二つなら決めない
    read([deny(&[]), deny(&["claude"])]);
    let expected = [
        format!("{y} derived"),
        format!("{a} reread"),
        format!("{b} reread"),
    ];
    assert_eq!(kept(), expected);

    // 一つの操作で、xを厳しくしてzに伝わった後、zも直接厳しくする
    let reason = fresh();
    let text = Change::Text(NewText {
        id: reason,
        obj: z,
        field: Field::Reason,
        body: "架空の理由".into(),
    });
    let mut changes = vec![text];
    changes.extend(tighten([(x, deny(&["codex"]))]));
    changes.push(Change::Tighten {
        to: [(z, deny(&["codex", "agy"]))].into(),
        reason: Some(reason),
    });
    applied(change(&store, fresh(), changes));
    let expected = [format!("{x} tighten"), format!("{z} tighten 架空の理由")];
    assert_eq!(kept(), expected);

    // 二つを別々に厳しくしても、伝わったzのきっかけは、片方に決めない
    let mut changes = tighten([(x, deny(&["new-ai"]))]);
    changes.extend(tighten([(y, deny(&["new-ai"]))]));
    applied(change(&store, fresh(), changes));
    let expected = [
        format!("{x} tighten"),
        format!("{y} tighten"),
        format!("{z} derived"),
    ];
    assert_eq!(kept(), expected);
}

/// 何も変えない指定は、きっかけにも理由にもならず、前のものを残す
#[test]
fn a_tightening_that_changes_nothing_is_not_a_cause() {
    let dir = TempDir::new("no-cause");
    let store = patient(&made(&dir, "root"));
    let [x, z, other] = [1, 2, 3].map(|at| obj(Kind::Entry, at));
    applied(create(&store, [(x, new(deny(&[]), &[]))]));
    applied(create(&store, [(z, new(deny(&[]), &[x]))]));
    applied(create(&store, [(other, new(deny(&["agy"]), &[]))]));
    // 一つの操作で、`Tighten` を順に当てる。それぞれに、番号を書いた理由を付ける
    let run = |steps: &[&[(Obj, &str)]]| {
        let mut changes = Vec::new();
        for (at, to) in steps.iter().enumerate() {
            let reason = fresh();
            changes.push(Change::Text(NewText {
                id: reason,
                obj: x,
                field: Field::Reason,
                body: format!("理由{}", at + 1),
            }));
            let to = to.iter().map(|(obj, name)| (*obj, deny(&[*name])));
            changes.push(Change::Tighten {
                to: to.collect(),
                reason: Some(reason),
            });
        }
        let op = fresh();
        applied(change(&store, op, changes));
        let sql = format!(
            "SELECT concat_ws(' ', key, cause, root, body) FROM scope_changes AS own
             LEFT JOIN texts ON texts.id = reason WHERE own.op_id = '{op}' ORDER BY key"
        );
        rows(&store, &sql)
    };
    // 二つ目と三つ目は何も変えない。直接のきっかけは、初めのxだけ
    let kept = run(&[&[(x, "p1")], &[(x, "p1"), (other, "agy")], &[(z, "p1")]]);
    let expected = [format!("{x} tighten 理由1"), format!("{z} derived {x}")];
    assert_eq!(kept, expected);
    // 元とその先を一緒に指定すれば、どちらも直接のもの
    let kept = run(&[&[(x, "p2"), (z, "p2")]]);
    let expected = [format!("{x} tighten 理由1"), format!("{z} tighten 理由1")];
    assert_eq!(kept, expected);
    // その先の指定だけが何も変えなければ、元から伝わったもの
    run(&[&[(z, "p3")]]);
    let kept = run(&[&[(x, "p3"), (z, "p3")]]);
    assert_eq!(kept, [format!("{x} tighten 理由1")]);
    let kept = run(&[&[(x, "p4"), (z, "p3")]]);
    let expected = [format!("{x} tighten 理由1"), format!("{z} derived {x}")];
    assert_eq!(kept, expected);
}

/// 公開範囲の変化は、値を書く所だけが残す。相手の記録は、変更の頼みでは厳しくできない
#[test]
fn a_change_cannot_forge_a_visibility_event() {
    let dir = TempDir::new("forge");
    let store = patient(&made(&dir, "root"));
    let [record, own] = [Kind::WmhReport, Kind::Entry].map(|kind| obj(kind, 1));
    reread(&store, 1, record, deny(&[]));
    applied(create(&store, [(own, new(deny(&[]), &[record]))]));
    let before = dump(&store);
    let forged = Change::Event(kbp_rules::change::Event {
        kind: EventKind::Visibility,
        obj: own,
        source: None,
    });
    for changes in [vec![forged], tighten([(record, deny(&["claude"]))])] {
        let refused = change(&store, fresh(), changes);
        let internal = matches!(refused, Err(ChangeError::Store(StoreError::Internal(_))));
        assert!(internal, "{refused:?}");
        assert!(dump(&store) == before);
    }
}

/// KBP-8。値を知らない資料と、知らないTurnを含む範囲は、元にできない。断れば何も残らない
#[test]
fn kbp_8_an_unknown_source_is_refused() {
    let dir = TempDir::new("unknown");
    let store = patient(&made(&dir, "root"));
    let thread = Ulid::from_bits(9);
    let turn = |at| Obj::new(Kind::Turn, thread, Some(at)).unwrap();
    for at in [2, 3, 5] {
        let own = if at == 3 { deny(&["codex"]) } else { deny(&[]) };
        reread(&store, 1, turn(at), own);
    }
    assert_eq!(Basis::turns(thread, 3, 2), None);
    assert_eq!(Basis::turns(thread, 3, LARGEST + 1), None);
    let before = dump(&store);
    let range = |from, to| New {
        basis: vec![Basis::turns(thread, from, to).unwrap()],
        ..new(deny(&[]), &[])
    };
    let entry = obj(Kind::Entry, 1);
    let actor = Obj::actor(*store.actors().unwrap().all.keys().next().unwrap());
    let doc = obj(Kind::WmhDoc, 1);
    for (own, unknown) in [
        (range(2, LARGEST), turn(4)),
        (range(1, 3), turn(1)),
        (new(deny(&[]), &[turn(2), doc]), doc),
        (new(deny(&[]), &[actor]), actor),
    ] {
        let refused = create(&store, [(entry, own)]);
        let reject = Reject {
            missing: vec![],
            overlap: None,
            reason: Reason::unknown_source(unknown.kind().name()),
            refs: vec![unknown],
            shown: vec![],
            place: None,
        };
        assert_eq!(refused, Err(ChangeError::Refused(reject)));
        assert!(dump(&store) == before);
    }
    applied(create(&store, [(entry, range(2, 3))]));
    assert_eq!(now(&store, entry), Some(deny(&["codex"])));
    // 範囲の中の、どのTurnが変わっても伝わる
    assert_eq!(reread(&store, 2, turn(2), deny(&["agy"])), [entry]);
}

/// 互いを元に作った組は、書く順番によらず、組の外の元もすべて合わせた同じ値になる
#[test]
fn kbp_8_items_written_from_each_other_do_not_depend_on_the_order() {
    let dir = TempDir::new("cycle");
    let store = patient(&made(&dir, "root"));
    let record = obj(Kind::WmhReport, 1);
    reread(&store, 1, record, deny(&["claude"]));
    // 一→二→三→一。三だけが、組の外の記録も元にする。四は、組を元にするが、組の元ではない
    for (round, order) in [[0, 1, 2, 3], [3, 2, 1, 0], [1, 3, 0, 2], [2, 0, 3, 1]]
        .iter()
        .enumerate()
    {
        let [a, b, c, d] = order.map(|at| obj(Kind::Entry, 100 * (round as u128 + 1) + at));
        let group = [
            (a, new(deny(&[]), &[b])),
            (b, new(deny(&["agy"]), &[c])),
            (c, new(deny(&[]), &[a, record])),
            (d, new(deny(&["codex"]), &[a])),
        ];
        applied(create(&store, group));
        for own in [a, b, c] {
            assert_eq!(
                now(&store, own),
                Some(deny(&["claude", "agy"])),
                "{order:?}"
            );
        }
        assert_eq!(now(&store, d), Some(deny(&["claude", "agy", "codex"])));
    }
}

/// 全部を持つ世界。保存とは別に、同じ操作を当てる
#[derive(Default)]
struct World {
    records: BTreeMap<Obj, (Scope, Scope)>,
    /// 記録ごとに覚えている、相手の世代
    generations: BTreeMap<Obj, u128>,
    items: BTreeMap<Obj, (Scope, BTreeSet<Obj>)>,
}

impl World {
    fn ledger(&self) -> Ledger<Obj> {
        let mut all = LedgerBuilder::default();
        for (obj, (theirs, ours)) in &self.records {
            all.insert_record(*obj, theirs.clone(), ours).unwrap();
        }
        for (obj, (value, sources)) in &self.items {
            all.insert_item(*obj, value.clone(), sources.iter().copied())
                .unwrap();
        }
        all.build()
    }

    fn rests_on(&self, own: Obj, source: Obj) -> bool {
        let (mut seen, mut waiting) = (BTreeSet::new(), vec![own]);
        while let Some(own) = waiting.pop() {
            if own == source {
                return true;
            }
            if seen.insert(own) {
                waiting.extend(self.items.get(&own).into_iter().flat_map(|own| &own.1));
            }
        }
        false
    }

    /// 書いたものの値を、一緒に書いた元を素朴にたどって求める
    fn written(&self, group: &BTreeMap<Obj, (New, BTreeSet<Obj>)>, from: Obj) -> Scope {
        let (mut seen, mut waiting) = (BTreeSet::new(), vec![from]);
        let mut sum = deny(&[]);
        while let Some(obj) = waiting.pop() {
            if !seen.insert(obj) {
                continue;
            }
            match group.get(&obj) {
                Some((own, sources)) => {
                    sum = sum.combine(&own.own);
                    if let Conversation::Lines(first, rest) = &own.conversation {
                        let lines = rest.iter().fold(first.clone(), |a, b| a.combine(b));
                        sum.ai = sum.ai.combine(&lines);
                    }
                    waiting.extend(sources);
                }
                None => sum = sum.combine(self.ledger().value(&obj).unwrap()),
            }
        }
        sum
    }
}

/// KBP-8、9、10、29、39。無作為の操作の列を、必要な分だけを読むDBと、全部を持つ台帳の両方に当てると、
/// 値、つながり、変化が、操作のたびに同じになる
#[test]
fn kbp_10_the_database_follows_the_whole_ledger() {
    let dir = TempDir::new("whole");
    let round = |round: u32| follow(&made(&dir, &round.to_string()), &mut dice(round));
    std::thread::scope(|scope| {
        for at in 0..4 {
            scope.spawn(move || round(at));
        }
    });
}

/// 種ごとに決まった、無作為の数
pub fn dice(round: u32) -> impl FnMut(u32) -> u32 {
    let mut seed = 0x9e37_79b9_u32.wrapping_mul(round + 1);
    move |sides| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % sides
    }
}

pub fn scope(roll: &mut (impl FnMut(u32) -> u32 + ?Sized)) -> Scope {
    let names = ["claude", "codex", "agy"].into_iter();
    let except = names
        .filter(|_| roll(4) == 0)
        .map(|own| Provider::new(own).unwrap());
    let except: Vec<_> = except.collect();
    let (all, other) = match roll(6) {
        0 => (Permit::Deny, Permit::Allow),
        _ => (Permit::Allow, Permit::Deny),
    };
    Scope {
        ai: Ai::new(all, except.into_iter().map(|own| (own, other))),
        external: External::ALL[roll(8).min(2) as usize],
    }
}

fn follow(root: &Path, roll: &mut impl FnMut(u32) -> u32) {
    let store = patient(root);
    let reader = reader(root);
    let mut world = World::default();
    let mut counts = [0; 4];
    let thread = Ulid::from_bits(5);
    let mut peers = [Kind::WmhReport, Kind::WmhDoc, Kind::Message, Kind::Document]
        .map(|kind| obj(kind, 5))
        .to_vec();
    peers.extend((1..=4).map(|at| Obj::new(Kind::Turn, thread, Some(at)).unwrap()));
    let used = super::documents::begin(&store);
    let documents: Vec<Obj> = used.keys().copied().collect();
    for step in 0..110 {
        let at = Time(100 + step);
        let from: Position = store.position().unwrap();
        let before = super::after::Snapshot::take(&reader, root);
        let own: Vec<Obj> = world.items.keys().copied().collect();
        let mut changed = BTreeSet::new();
        match roll(14) {
            // 初めに、相手の記録をすべて読む
            _ if world.records.is_empty() => {
                let read = peers
                    .iter()
                    .map(|obj| reading(*obj, note(&store, *obj), scope(roll)));
                let read: Vec<_> = read.collect();
                let values = read
                    .iter()
                    .map(|own| (own.obj, (own.value.clone(), own.value.clone())));
                world.records = values.collect();
                for obj in &documents {
                    let value = now(&store, *obj).unwrap();
                    world.records.insert(*obj, (value.clone(), value));
                }
                world.generations = peers.iter().map(|obj| (*obj, 1)).collect();
                store.reread(fresh(), at, &read).unwrap();
            }
            0..4 => {
                let kinds = [Kind::Knowledge, Kind::Proposal, Kind::Entry, Kind::Example];
                let group: Vec<Obj> = (0..1 + roll(3))
                    .map(|own| {
                        obj(
                            kinds[roll(4) as usize],
                            u128::from(1000 + step * 10 + u64::from(own)),
                        )
                    })
                    .collect();
                let mut all: BTreeMap<Obj, (New, BTreeSet<Obj>)> = BTreeMap::new();
                // 時々、一つ目のものに、別の値を持つ文章を添える
                let text = (roll(3) == 0).then(|| obj(Kind::Text, u128::from(1009 + step * 10)));
                for obj in group.iter().copied().chain(text) {
                    let mut sources = BTreeSet::new();
                    for _ in 0..roll(4) {
                        let some = match roll(5) {
                            0 => &group,
                            1 => &peers,
                            2 => &documents,
                            _ if own.is_empty() => &peers,
                            _ => &own,
                        };
                        sources.insert(some[roll(some.len() as u32) as usize]);
                    }
                    let mut made = new(scope(roll), &sources.iter().copied().collect::<Vec<_>>());
                    if roll(3) == 0 {
                        let [from, more] = [1 + roll(4), roll(4)].map(u64::from);
                        let to = (from + more).min(4);
                        made.basis.push(Basis::turns(thread, from, to).unwrap());
                        sources.extend(&peers[3 + from as usize..4 + to as usize]);
                    }
                    if roll(3) == 0 {
                        let lines = (0..1 + roll(2)).map(|_| scope(roll).ai).collect::<Vec<_>>();
                        made.conversation = Conversation::from_lines(lines).unwrap();
                    }
                    all.insert(obj, (made, sources));
                }
                let mut changes: Vec<_> = text
                    .iter()
                    .map(|text| {
                        Change::Text(NewText {
                            id: text.id(),
                            obj: group[0],
                            field: Field::Reason,
                            body: "架空の補足".into(),
                        })
                    })
                    .collect();
                changes.push(Change::Create(
                    all.iter().map(|(obj, own)| (*obj, own.0.clone())).collect(),
                ));
                applied(change(&store, fresh(), changes));
                let values: Vec<_> = all.keys().map(|obj| world.written(&all, *obj)).collect();
                let made = all.into_iter().zip(values);
                world
                    .items
                    .extend(made.map(|((obj, own), value)| (obj, (value, own.1))));
                counts[0] += 1;
            }
            // 登録を変える。伝わる先は、元を素朴にたどって求める
            12 | 13 => {
                super::documents::change_at_random(&store, roll);
                super::documents::check(&store, &used, &step.to_string());
                let to = super::documents::registered(&store).settings;
                for (obj, path) in &used {
                    let value = super::documents::plain(&to, path.as_deref());
                    let was = world.records.insert(*obj, (value.clone(), value.clone()));
                    let more = value.denied_since(&was.unwrap().0);
                    for own in &own {
                        if !world.rests_on(*own, *obj) {
                            continue;
                        }
                        let now = &mut world.items.get_mut(own).unwrap().0;
                        let next = now.combine(&more);
                        changed.extend((*now != next).then_some(*own));
                        *now = next;
                    }
                }
                counts[3] += usize::from(!changed.is_empty());
            }
            4 if !own.is_empty() => {
                let obj = own[roll(own.len() as u32) as usize];
                loosen(root, obj, &deny(&[]));
                let was = std::mem::replace(&mut world.items.get_mut(&obj).unwrap().0, deny(&[]));
                changed.extend((was != deny(&[])).then_some(obj));
            }
            kind => {
                let peer = kind < 8 || own.is_empty();
                let some = if peer { &peers } else { &own };
                let picked =
                    (0..1 + roll(3)).map(|_| (some[roll(some.len() as u32) as usize], scope(roll)));
                let picked: BTreeMap<_, _> = picked.collect();
                let mut read: Vec<_> = picked
                    .iter()
                    .filter(|_| peer)
                    .map(|(obj, own)| {
                        // 時々、尋ねる前か、尋ねている間に、相手が控えから戻る
                        let known = world.generations[obj];
                        let before = known + u128::from(roll(5) == 0);
                        let after = before + u128::from(roll(5) == 0);
                        reading_in(*obj, note(&store, *obj), own.clone(), [before, after])
                    })
                    .collect();
                // 時々、一つは、間に別の読み取りが入った後に届いたものにする
                let late = peer && roll(3) == 0;
                if late {
                    let count = &mut read[0].reads.count;
                    *count = count.filter(|own| *own > 1).map(|own| own - 1);
                }
                let taken = picked.iter().skip(usize::from(late));
                let events = taken.map(|(obj, own)| {
                    let seen = read.iter().find(|own| own.obj == *obj);
                    let known = world.generations.get(obj).copied().map(generation);
                    match seen.map(|own| own.seen) {
                        None => Event::Tighten(*obj, own.clone()),
                        Some(Some(seen)) if [seen.before, seen.after] != [known.unwrap(); 2] => {
                            Event::Resync(*obj, own.clone())
                        }
                        Some(_) => Event::Reread(*obj, own.clone()),
                    }
                });
                let update = world.ledger().apply(events).unwrap();
                if peer {
                    let done = store.reread(fresh(), at, &read).unwrap();
                    let again: Vec<_> = read.iter().take(usize::from(late)).collect();
                    for own in read.iter().skip(usize::from(late)) {
                        let known = world.generations.get_mut(&own.obj).unwrap();
                        let before = own.seen.map(|seen| seen.before);
                        *known += u128::from(before == Some(generation(*known + 1)));
                    }
                    assert_eq!(
                        done.again,
                        again.iter().map(|own| own.obj).collect::<Vec<_>>()
                    );
                } else {
                    applied(change(&store, fresh(), tighten(picked)));
                }
                counts[1 + usize::from(!peer)] += usize::from(!update.items.is_empty());
                for (obj, own) in update.records {
                    world
                        .records
                        .insert(obj, (own.theirs().clone(), own.ours().clone()));
                }
                for (obj, value) in update.items {
                    world.items.get_mut(&obj).unwrap().0 = value;
                    changed.insert(obj);
                }
            }
        }
        let all: Vec<Obj> = world
            .records
            .keys()
            .chain(world.items.keys())
            .copied()
            .collect();
        let saved = ledger(&reader, &all).unwrap();
        assert!(saved == world.ledger(), "{step}");
        before.assert_explained(&reader, root);
        let events = store.changes(from, &EventKind::ALL, std::num::NonZeroU32::MAX);
        let mut events: Vec<Obj> = events
            .unwrap()
            .items
            .iter()
            .map(|own| own.event.obj)
            .collect();
        events.sort();
        assert_eq!(events, changed.into_iter().collect::<Vec<_>>(), "{step}");
    }
    assert!(counts.iter().all(|count| *count > 3), "{counts:?}");
}

/// 子のプロセスで行うこと。`stop-` は、途中の停止の試験でする一つの操作
pub fn child(store: &Store, task: &str) {
    let race = |at| [Kind::WmhReport, Kind::Entry].map(|kind| obj(kind, at));
    match task {
        "tighten" => {
            for at in 1..=RACES {
                let [record, own] = race(at);
                reread(store, 50, record, deny(&["claude"]));
                applied(change(store, fresh(), tighten([(own, deny(&["codex"]))])));
            }
        }
        "derive" => {
            for at in 1..=RACES {
                let made = (obj(Kind::Knowledge, at), new(deny(&[]), &race(at)));
                applied(create(store, [made]));
            }
        }
        _ => println!("result={}", stopped(store, task).is_ok()),
    }
    println!("finished");
}

const RACES: u128 = 15;

/// 途中の停止の試験でする操作。何度行っても、同じ内容になる
fn stopped(store: &Store, task: &str) -> Result<(), ChangeError> {
    let [r, k] = [Kind::WmhReport, Kind::Knowledge].map(|kind| obj(kind, 1));
    let done = match task {
        "stop-reread" => {
            // もう取り込んであれば、回数が進んでいるので、やり直しても何も変えない
            // もう一度行えば、遅れて届いた答えになる
            let count = Some(1);
            let reads = Reads {
                count,
                ..note(store, r)
            };
            let read = [reading(r, reads, deny(&["claude", "codex"]))];
            return store.reread(id(OP), Time(20), &read).map(drop);
        }
        "stop-tighten" => change(store, id(OP), tighten([(k, deny(&["agy"]))])),
        _ => {
            let group = [
                (obj(Kind::Entry, 2), new(deny(&[]), &[r, k])),
                (obj(Kind::Example, 2), new(deny(&[]), &[k])),
            ];
            change(store, id(OP), vec![Change::Create(group.into())])
        }
    };
    done.map(drop)
}

/// KBP-4。値、伝わった先、変化の記録のどこで止めても、前のままか、全部ある。やり直せば、
/// 止めなかったときと同じ内容になる
#[test]
fn kbp_4_spreading_stopped_midway_leaves_all_or_nothing() {
    let dir = TempDir::new("spread-stop");
    let base = made(&dir, "base");
    denied_between(&base);
    let copy = |name: &str| {
        let root = dir.join(name);
        copy_to(&base, &root);
        root
    };
    let before = dump(&patient(&base));
    std::thread::scope(|scope| {
        for task in ["stop-reread", "stop-tighten", "stop-create"] {
            let (copy, before) = (&copy, &before);
            scope.spawn(move || {
                let whole = copy(task);
                stopped(&patient(&whole), task).unwrap();
                let whole = dump(&patient(&whole));
                let named = POINTS.iter().filter(|point| point.starts_with("change:"));
                let parts = (1..).map(|at| format!("change:part:{at}"));
                let mut reached = 0;
                for point in named.map(|own| own.to_string()).chain(parts) {
                    let root = copy(&format!("{task}-{}", point.replace(':', "-")));
                    let mut child = Process::start(&root, Some(&point), Some(("scopes", task)));
                    if !child.reaches(REACHED) {
                        // 読み直しは、規則に尋ねないので、決めた後の所がない
                        assert!(point == "change:decided" || reached > 9, "{task} {point}");
                        if point == "change:decided" {
                            continue;
                        }
                        break;
                    }
                    reached += 1;
                    child.kill();
                    let store = patient(&root);
                    let left = dump(&store);
                    let expected = if point == "change:committed" {
                        &whole
                    } else {
                        before
                    };
                    assert!(left == *expected, "{task} {point}");
                    stopped(&store, task).unwrap();
                    assert!(dump(&store) == whole, "{task} {point}");
                }
            });
        }
    });
}

/// KBP-10。一方のプロセスが元を厳しくし、もう一方がそれを元に書く。どちらが先でも、緩くならない
#[test]
fn kbp_10_writing_and_tightening_at_the_same_time_leaks_nothing() {
    let dir = TempDir::new("race");
    let root = made(&dir, "root");
    let store = patient(&root);
    for at in 1..=RACES {
        reread(&store, 10, obj(Kind::WmhReport, at), deny(&[]));
        applied(create(
            &store,
            [(obj(Kind::Entry, at), new(deny(&[]), &[]))],
        ));
    }
    let start = |task| Process::start(&root, None, Some(("scopes", task)));
    for mut child in ["tighten", "derive"].map(start) {
        child.wait_for("finished");
    }
    for at in 1..=RACES {
        let own = now(&store, obj(Kind::Knowledge, at));
        assert_eq!(own, Some(deny(&["claude", "codex"])), "{at}");
    }
}

/// 元と、変わった記録は、SQLで直に触っても書き換わらず、後から足せない。文章だけの値には、文章が要る。
/// 読めない値は、可とみなさない
#[test]
fn kbp_2_the_basis_cannot_be_changed_later() {
    let dir = TempDir::new("guards");
    let root = made(&dir, "root");
    let store = patient(&root);
    let [r, d, k, p] = denied_between(&root);
    reread(&store, 20, r, deny(&["claude"]));
    let before = dump(&store);
    let conn = raw(&root);
    let made = "(SELECT op_id FROM operations WHERE name = 'actor add' OR name = 'init')";
    for sql in [
        format!("INSERT INTO basis(item, source, op_id) VALUES ('{p}', '{d}', {made})"),
        "UPDATE basis SET source = item".into(),
        "DELETE FROM basis".into(),
        "INSERT OR REPLACE INTO basis SELECT * FROM basis".into(),
        "UPDATE scope_changes SET cause = 'resync'".into(),
        "DELETE FROM scope_changes".into(),
        "INSERT OR REPLACE INTO scope_changes SELECT * FROM scope_changes".into(),
        format!("UPDATE scopes SET key = 'kbp:entry/x' WHERE key = '{k}'"),
        "DELETE FROM scopes".into(),
        format!("UPDATE scopes SET their_ai = NULL WHERE key = '{r}'"),
        format!("UPDATE scopes SET checked_at = 1 WHERE key = '{k}'"),
        // 読んだ回数を進めずに、相手の値は書き換えられない
        format!("UPDATE scopes SET their_external = 'none' WHERE key = '{r}'"),
        format!("UPDATE scopes SET reads = reads + 2 WHERE key = '{r}'"),
        format!("UPDATE scopes SET generation = op_id WHERE key = '{r}'"),
        format!("UPDATE scopes SET generation = NULL, reads = reads + 1 WHERE key = '{r}'"),
        format!("UPDATE scopes SET generation = op_id, reads = reads + 1 WHERE key = '{d}'"),
        format!("UPDATE scopes SET reads = reads WHERE key = '{r}'"),
        // 公開範囲の変化は、一つの操作と対象に1件だけ
        format!(
            "INSERT INTO events(kind, obj, op_id) SELECT kind, obj, op_id FROM events WHERE obj = '{p}'"
        ),
        format!(
            "INSERT OR REPLACE INTO events(kind, obj, op_id) SELECT kind, obj, op_id FROM events WHERE obj = '{p}'"
        ),
    ] {
        let refused = conn
            .execute(&sql, [])
            .map_err(|own| own.sqlite_error_code());
        let code = rusqlite::ErrorCode::ConstraintViolation;
        assert_eq!(refused, Err(Some(code)), "{sql}");
    }
    let alone = create(&store, [(obj(Kind::Text, 7), new(deny(&[]), &[]))]);
    let internal = |own: &ChangeError| matches!(own, ChangeError::Store(StoreError::Internal(_)));
    assert!(alone.as_ref().is_err_and(internal), "{alone:?}");
    assert!(dump(&store) == before);

    let damaged = |own: &ChangeError| matches!(own, ChangeError::Store(StoreError::Damaged(_)));
    for wrong in [
        r#"{"all":"allow"}"#,
        r#"{"all":"deny","all":"allow","except":{}}"#,
        "",
        "null",
    ] {
        let sql = "UPDATE scopes SET ai = ?1 WHERE key = ?2";
        conn.execute(sql, [wrong, &p.to_string()]).unwrap();
        let read = [reading(r, note(&store, r), deny(&[]))];
        let read = store.reread(fresh(), Time(30), &read);
        assert!(read.as_ref().is_err_and(damaged), "{read:?}");
        let written = create(&store, [(obj(Kind::Entry, 7), new(deny(&[]), &[p]))]);
        assert!(written.as_ref().is_err_and(damaged), "{written:?}");
    }
}

/// 元にしたものが1万件あるときの、一つの読み直しの時間。目標は0.3秒。配布用のビルドで流す：
/// `cargo test --release -p kbp-store --lib ten_thousand -- --ignored --nocapture`
#[test]
#[ignore = "時間を測るときだけ流す"]
fn ten_thousand_derived_items_follow_in_time() {
    let dir = TempDir::new("many");
    let store = patient(&made(&dir, "root"));
    let record = obj(Kind::WmhReport, 1);
    reread(&store, 1, record, deny(&[]));
    // 半分は記録から、半分は、その半分から書く
    let items = (0..10_000_u128).map(|at| {
        let source = if at < 5_000 {
            record
        } else {
            obj(Kind::Entry, at - 5_000)
        };
        (obj(Kind::Entry, at), new(deny(&[]), &[source]))
    });
    applied(create(&store, items));
    for (at, name) in ["claude", "codex", "agy"].into_iter().enumerate() {
        let started = Instant::now();
        let changed = reread(
            &store,
            10 + at as u64,
            record,
            deny(&["claude", "codex", "agy"][..=at]),
        );
        println!("{name}: {:?}", started.elapsed());
        assert_eq!(changed.len(), 10_000);
    }
}
