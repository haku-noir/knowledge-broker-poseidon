//! 公開範囲の値の保存の試験。計算は `kbp-rules` のものを使い、期待する値は、全部を持つ台帳か、
//! 元を素朴にたどって求める。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::actors::By;
use kbp_rules::change::{Change, EventKind, Field, NewText, Operation, Outcome, Request};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::{Reason, Reject};
use kbp_rules::visibility::{
    Ai, Conversation, Event, External, Ledger, LedgerBuilder, Permit, Provider, Scope,
};
use kbp_rules::written::{Basis, New};
use serde_json::json;

use super::change::{AUTOMATION, OP, applied, dump, first_link, fresh, id, owner, request};
use super::*;
use crate::scopes::{ledger, value};
use crate::{ChangeError, Done, Position, Reading};

/// すべて可で、`names` だけが不可の値
fn deny(names: &[&str]) -> Scope {
    let except = names
        .iter()
        .map(|own| (Provider::new(own).unwrap(), Permit::Deny));
    Scope {
        ai: Ai::new(Permit::Allow, except),
        external: External::Public,
    }
}

fn obj(kind: Kind, number: u128) -> Obj {
    let id = Ulid::from_bits(number);
    let part = Some(1);
    Obj::new(kind, id, None)
        .or_else(|| Obj::new(kind, id, part))
        .unwrap()
}

fn new(own: Scope, basis: &[Obj]) -> New {
    New {
        own,
        conversation: Conversation::NoFile,
        basis: basis.iter().map(|own| Basis::one(*own)).collect(),
    }
}

/// 値の変更だけの操作。いつも同じ人が、同じ時刻に行う
fn change(store: &Store, op: Ulid, changes: Vec<Change>) -> Result<Done, ChangeError> {
    let own = Request {
        op,
        ..request(Operation::Capture, Some(owner()))
    };
    let items = Vec::new();
    store.change(&own, &json!({}), |_| {
        Ok::<_, Reason>(Outcome { changes, items })
    })
}

fn create(store: &Store, new: impl IntoIterator<Item = (Obj, New)>) -> Result<Done, ChangeError> {
    change(
        store,
        fresh(),
        vec![Change::Create(new.into_iter().collect())],
    )
}

fn tighten(to: impl IntoIterator<Item = (Obj, Scope)>) -> Vec<Change> {
    let (to, reason) = (to.into_iter().collect(), None);
    vec![Change::Tighten { to, reason }]
}

/// 尋ねる前に、読んだ回数を控える
fn note(store: &Store, obj: Obj) -> Option<u64> {
    store.reads(&[obj]).unwrap()[&obj]
}

fn reading(obj: Obj, reads: Option<u64>, value: Scope) -> Reading {
    Reading { obj, reads, value }
}

/// 間にほかの読み取りが入らない読み直し
fn reread(store: &Store, at: u64, obj: Obj, now: Scope) -> Vec<Obj> {
    let read = [reading(obj, note(store, obj), now)];
    let done = store.reread(fresh(), Time(at), &read, false).unwrap();
    assert_eq!(done.again, []);
    done.changed
}

fn view<T>(store: &Store, read: impl FnOnce(&rusqlite::Transaction) -> T) -> T {
    let deadline = Instant::now() + Duration::from_secs(60);
    let read = |tx: &rusqlite::Transaction| Ok::<_, StoreError>(read(tx));
    store.read_until(deadline, read).unwrap()
}

fn now(store: &Store, obj: Obj) -> Option<Scope> {
    view(store, |tx| value(tx, obj).unwrap())
}

fn rows(store: &Store, sql: &str) -> Vec<String> {
    view(store, |tx| {
        let mut all = tx.prepare(sql).unwrap();
        let rows = all.query_map([], |row| row.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    })
}

/// 人が緩めた形。緩める操作は、まだない
fn loosen(root: &Path, obj: Obj, to: &Scope) {
    let sql = "UPDATE scopes SET ai = ?2, external = ?3 WHERE key = ?1";
    let ai = crate::value::ai_text(&to.ai);
    let row = (obj.to_string(), ai, to.external.name());
    assert_eq!(raw(root).execute(sql, row), Ok(1));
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
                FROM scope_changes ORDER BY key";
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
    let keep = |obj, reads, value: &Scope, resync| {
        let (read, before) = ([reading(obj, reads, value.clone())], dump(&store));
        let done = store.reread(fresh(), Time(1), &read, resync).unwrap();
        assert!(done.again.is_empty() || dump(&store) == before);
        done.again.is_empty()
    };
    // まだ読んだことのない記録も、同じ。先に保存した方だけが取り込まれる
    for obj in records {
        assert_eq!(note(&store, obj), None);
        assert!(keep(obj, None, &open, false));
        assert!(!keep(obj, None, &closed, false));
        assert_eq!(note(&store, obj), Some(1));
    }
    let [a, b, c] = records;

    // 不可、`resync` の可、遅れて届いた不可、可。保った不可は消えない
    let late = note(&store, a);
    assert!(keep(a, late, &closed, false));
    assert!(keep(a, note(&store, a), &open, true));
    assert!(!keep(a, late, &closed, false));
    assert!(keep(a, note(&store, a), &open, false));
    assert_eq!(now(&store, a), Some(closed.clone()));

    // 同じ時に尋ねた、不可と可。後から届いた可は取り込まず、尋ね直した可は取り込む
    let same = note(&store, b);
    assert!(keep(b, same, &closed, false));
    assert!(!keep(b, same, &open, false));
    assert_eq!(now(&store, b), Some(closed.clone()));
    assert!(keep(b, note(&store, b), &open, false));
    assert_eq!(now(&store, b), Some(open.clone()));

    // 不可、遅れて届いた `resync` の可、可。可になったことに気づける
    let late = note(&store, c);
    assert!(keep(c, late, &closed, false));
    assert!(!keep(c, late, &open, true));
    assert!(keep(c, note(&store, c), &open, false));
    assert_eq!(now(&store, c), Some(open.clone()));

    // 一つの読み直しに同じ対象が二度あるものと、相手の記録ではないものは断る
    let own = obj(Kind::Entry, 1);
    applied(create(&store, [(own, new(open.clone(), &[]))]));
    let twice = reading(a, note(&store, a), open.clone());
    for wrong in [vec![twice.clone(), twice], vec![reading(own, None, open)]] {
        let refused = store.reread(fresh(), Time(1), &wrong, false);
        let internal = matches!(refused, Err(ChangeError::Store(StoreError::Internal(_))));
        assert!(internal, "{refused:?}");
    }
    assert!(store.reads(&[own]).is_err());
}

/// 相手の本当の履歴。後ろほど新しい。二つ目は、控えから戻ってその値になったか
struct Truth(Vec<([Scope; 3], bool)>);

impl Truth {
    fn now(&self) -> &[Scope; 3] {
        &self.0.last().unwrap().0
    }

    /// 控えから戻った回数
    fn generation(&self) -> usize {
        self.0.iter().filter(|own| own.1).count()
    }

    /// `from` の後、`to` までに、相手の側で本当に緩んだか。戻ったことによる変化は数えない
    fn loosened(&self, record: usize, from: usize, to: usize, level: usize) -> bool {
        let value = |at: usize| levels(&self.0[at].0[record])[level];
        (from + 1..=to).any(|at| !self.0[at].1 && value(at) > value(at - 1))
    }
}

/// 値を、別々に緩み得る所に分けたもの。大きいほど緩い
fn levels(own: &Scope) -> [u8; 5] {
    let of = |name| own.ai.of(&Provider::new(name).unwrap()) as u8;
    let (external, all) = (own.external as u8, own.ai.all() as u8);
    [external, all, of("claude"), of("codex"), of("agy")]
}

/// 読み手の、していること
#[derive(Clone)]
enum Reader {
    Idle,
    /// 回数を控えて、相手の世代を見た
    Noted(Vec<(usize, Option<u64>)>, usize),
    /// 相手が答えた。まだ保存していない。最後は、答えた時の履歴の番号
    Asked(Vec<(usize, Reading)>, usize, usize),
}

/// KBP-9、10。複数の読み手が、尋ねる、待つ、保存する、尋ね直すを、無作為の順で行い、その間に、
/// 相手の側で値が変わり、控えからも戻る。知った不可は、相手の側で本当に可に変わったときだけ消える。
/// すべての読み手が尋ね直し終えれば、最後に読んだ値は、相手の今の値と同じになる
#[test]
fn kbp_9_overlapping_readers_neither_forget_nor_miss() {
    let dir = TempDir::new("readers");
    std::thread::scope(|scope| {
        for round in 0..4 {
            let store = patient(&made(&dir, &round.to_string()));
            scope.spawn(move || overlap(&store, &mut dice(round)));
        }
    });
}

fn overlap(store: &Store, roll: &mut impl FnMut(u32) -> u32) {
    const READERS: usize = 4;
    let records = [Kind::WmhReport, Kind::Message, Kind::Turn].map(|kind| obj(kind, 1));
    let item = obj(Kind::Knowledge, 1);
    for record in records {
        reread(store, 1, record, deny(&[]));
    }
    applied(create(store, [(item, new(deny(&[]), &records))]));

    let mut truth = Truth(vec![([deny(&[]), deny(&[]), deny(&[])], false)]);
    // 記録ごとの、取り込んだ値の履歴の番号と、そのときに見ていた世代
    let mut taken = [(0, 0); 3];
    let mut readers = vec![Reader::Idle; READERS];
    // 相手から変わったと知らされて、まだ誰も尋ね始めていないもの
    let mut waiting = BTreeSet::new();
    // 尋ね直し、`resync`、緩んだ回数
    let mut counts = [0; 3];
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
            } else if roll(3) == 0 {
                let mut next = truth.now().clone();
                let back = roll(12) == 0;
                match back {
                    true => next = truth.0[roll(truth.0.len() as u32) as usize].0.clone(),
                    false => next[roll(3) as usize] = scope(roll),
                }
                truth.0.push((next, back));
                waiting.extend(0..3);
                break;
            }
            let at = roll(READERS as u32) as usize;
            readers[at] = match std::mem::replace(&mut readers[at], Reader::Idle) {
                Reader::Idle => {
                    // 知らせのあったものか、なければ、どれか一つ
                    let some = match (waiting.is_empty(), settling) {
                        (true, true) => continue,
                        (true, false) => vec![roll(3) as usize],
                        (false, _) => {
                            let some = waiting.iter().copied().filter(|_| roll(2) == 0);
                            some.collect::<Vec<_>>()
                        }
                    };
                    waiting.retain(|own| !some.contains(own));
                    let noted = some.iter().map(|own| (*own, note(store, records[*own])));
                    Reader::Noted(noted.collect(), truth.generation())
                }
                Reader::Noted(noted, generation) => {
                    let values = truth.now().clone();
                    let read = noted.into_iter().map(|(own, reads)| {
                        (own, reading(records[own], reads, values[own].clone()))
                    });
                    Reader::Asked(read.collect(), generation, truth.0.len() - 1)
                }
                Reader::Asked(read, generation, asked) => {
                    // 尋ねた後に、世代をもう一度見る
                    let seen = truth.generation();
                    let known = |own: &(usize, Reading)| taken[own.0].1 == seen;
                    let resync = generation != seen || !read.iter().all(known);
                    let before: Vec<_> = records
                        .iter()
                        .map(|own| now(store, *own).unwrap())
                        .collect();
                    let list: Vec<_> = read.iter().map(|own| own.1.clone()).collect();
                    let time = Time(u64::from(roll(9)));
                    let done = store.reread(fresh(), time, &list, resync).unwrap();
                    counts[0] += done.again.len();
                    counts[1] += usize::from(resync);
                    let mut again = Vec::new();
                    for (own, _) in read {
                        if done.again.contains(&records[own]) {
                            assert_eq!(now(store, records[own]).as_ref(), Some(&before[own]));
                            again.push((own, note(store, records[own])));
                            continue;
                        }
                        let after = now(store, records[own]).unwrap();
                        let (from, _) = std::mem::replace(&mut taken[own], (asked, generation));
                        let pairs = levels(&before[own]).into_iter().zip(levels(&after));
                        for (level, (was, is)) in pairs.enumerate() {
                            if is > was {
                                counts[2] += 1;
                                assert!(truth.loosened(own, from, asked, level), "{step}: {own}");
                            }
                        }
                    }
                    // 元にしたものは、緩まず、使う値より緩くない
                    let derived = now(store, item).unwrap();
                    for record in records {
                        let value = now(store, record).unwrap();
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
                assert_eq!(rows(store, &sql), [expected], "{step}");
            }
        }
    }
    assert!(counts.iter().all(|count| *count > 5), "{counts:?}");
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
        store.reread(fresh(), Time(2), &read, false).unwrap()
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
    let before = dump(&store);
    let range = |from, to| New {
        basis: vec![Basis::turns(thread, from, to).unwrap()],
        ..new(deny(&[]), &[])
    };
    let entry = obj(Kind::Entry, 1);
    let actor = Obj::actor(*store.actors().unwrap().all.keys().next().unwrap());
    let doc = obj(Kind::WmhDoc, 1);
    for (own, unknown) in [
        (range(2, u32::MAX), turn(4)),
        (range(1, 3), turn(1)),
        (new(deny(&[]), &[turn(2), doc]), doc),
        (new(deny(&[]), &[actor]), actor),
    ] {
        let refused = create(&store, [(entry, own)]);
        let reject = Reject {
            reason: Reason::SourceUnknown,
            refs: vec![unknown],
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
fn dice(round: u32) -> impl FnMut(u32) -> u32 {
    let mut seed = 0x9e37_79b9_u32.wrapping_mul(round + 1);
    move |sides| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % sides
    }
}

fn scope(roll: &mut impl FnMut(u32) -> u32) -> Scope {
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
    let mut world = World::default();
    let mut counts = [0; 3];
    let thread = Ulid::from_bits(5);
    let mut peers = [Kind::WmhReport, Kind::WmhDoc, Kind::Message, Kind::Document]
        .map(|kind| obj(kind, 5))
        .to_vec();
    peers.extend((1..=4).map(|at| Obj::new(Kind::Turn, thread, Some(at)).unwrap()));
    for step in 0..100 {
        let at = Time(100 + step);
        let from: Position = store.position().unwrap();
        let own: Vec<Obj> = world.items.keys().copied().collect();
        let mut changed = BTreeSet::new();
        match roll(12) {
            // 初めに、相手の記録をすべて読む
            _ if world.records.is_empty() => {
                let read = peers.iter().map(|obj| reading(*obj, None, scope(roll)));
                let read: Vec<_> = read.collect();
                let values = read
                    .iter()
                    .map(|own| (own.obj, (own.value.clone(), own.value.clone())));
                world.records = values.collect();
                store.reread(fresh(), at, &read, false).unwrap();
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
                        let some = match roll(4) {
                            0 => &group,
                            1 => &peers,
                            _ if own.is_empty() => &peers,
                            _ => &own,
                        };
                        sources.insert(some[roll(some.len() as u32) as usize]);
                    }
                    let mut made = new(scope(roll), &sources.iter().copied().collect::<Vec<_>>());
                    if roll(3) == 0 {
                        let (from, more) = (1 + roll(4), roll(4));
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
            4 if !own.is_empty() => {
                let obj = own[roll(own.len() as u32) as usize];
                loosen(root, obj, &deny(&[]));
                world.items.get_mut(&obj).unwrap().0 = deny(&[]);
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
                    .map(|(obj, own)| reading(*obj, note(&store, *obj), own.clone()))
                    .collect();
                // 時々、一つは、間に別の読み取りが入った後に届いたものにする
                let late = peer && roll(3) == 0;
                if late {
                    read[0].reads = read[0].reads.filter(|own| *own > 1).map(|own| own - 1);
                }
                let taken = picked.iter().skip(usize::from(late));
                let events = taken.map(|(obj, own)| match (peer, kind) {
                    (false, _) => Event::Tighten(*obj, own.clone()),
                    (true, 7) => Event::Resync(*obj, own.clone()),
                    (true, _) => Event::Reread(*obj, own.clone()),
                });
                let update = world.ledger().apply(events).unwrap();
                if peer {
                    let done = store.reread(fresh(), at, &read, kind == 7).unwrap();
                    let again: Vec<_> = read.iter().take(usize::from(late)).collect();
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
        let saved = view(&store, |tx| ledger(tx, &all).unwrap());
        assert!(saved == world.ledger(), "{step}");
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
            let read = [reading(r, Some(1), deny(&["claude", "codex"]))];
            return store.reread(id(OP), Time(20), &read, false).map(drop);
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
        fs::create_dir_all(folder(&root)).unwrap();
        for (name, bytes) in contents(&base) {
            fs::write(folder(&root).join(name), bytes).unwrap();
        }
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

    for wrong in [
        r#"{"all":"allow"}"#,
        r#"{"all":"deny","all":"allow","except":{}}"#,
        "",
        "null",
    ] {
        let sql = "UPDATE scopes SET ai = ?1 WHERE key = ?2";
        conn.execute(sql, [wrong, &p.to_string()]).unwrap();
        let read = [reading(r, note(&store, r), deny(&[]))];
        let read = store.reread(fresh(), Time(30), &read, false);
        assert!(read.as_ref().is_err_and(internal), "{read:?}");
        let written = create(&store, [(obj(Kind::Entry, 7), new(deny(&[]), &[p]))]);
        assert!(written.as_ref().is_err_and(internal), "{written:?}");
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
