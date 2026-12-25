//! 公開範囲を変える操作と、緩める変更案の、保存の試験。「元に戻す」変更案は、DBの今の状態だけから、人が認めた範囲は、だれが何を決めたかから、別に求めて比べる。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::actors::Claim;
use kbp_rules::change::{Operation, Request, State};
use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::{Draft, Impact, Sort};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::{Action, Proposal};
use kbp_rules::reason::Reason;
use kbp_rules::scope::{self, Wanted};
use kbp_rules::visibility::{Permit, Provider, Reader, Scope};
use serde_json::json;

use super::after::{VALUES, values_of};
use super::change::{applied, fresh, owner, request};
use super::knowledge::{made, revs, talk, write};
use super::proposal::{accept, decide, draft_of, propose, stopped_anywhere, turn_down, withdraw};
use super::review::{cancel, join, record_at, recorder};
use super::scopes::{deny, dice, levels, now, obj, reread, rows, rows_of, scope as any_scope};
use super::*;
use crate::value::read_scope;
use crate::{ChangeError, Done, Found};

/// 持ち主が本人として（`agent` なら、エージェントが）、公開範囲を変える。知識と、ほかのものの今の版は、版を省いて指す
pub fn set(
    store: &Store,
    own: Obj,
    to: &Scope,
    agent: bool,
    op: Ulid,
) -> Result<Done, ChangeError> {
    let mut asked = request(Operation::Visibility, Some(owner()));
    (asked.op, asked.given.reader_arg) = (op, Some(Reader::Human));
    if agent {
        let claude = Provider::new("claude").unwrap();
        asked.given.actor_arg = Some(recorder());
        asked.given.reader_arg = Some(Reader::Provider(claude));
    }
    let asked: &Request = &asked;
    let (ai, external) = (Some(to.ai.clone()), Some(to.external));
    store.change(asked, &json!({}), |now| {
        let head = now.pointed(own.kind(), own.id(), None)?.map(|own| own.head);
        let whole = own.kind() == Kind::Knowledge || head == Some(own);
        let version = own.part().filter(|_| !whole);
        let all = [now.pointed(own.kind(), own.id(), version)?];
        let (wanted, why) = (Wanted { ai, external }, "甲の話、乙の話");
        let done = scope::set(&mut fresh, asked, &now.caller, &all, &wanted, why, talk())?;
        Ok::<_, ChangeError>(done)
    })
}

/// エージェントが、codex に送れなくする
pub fn hide(store: &Store, own: Obj, op: Ulid) -> Result<Done, ChangeError> {
    set(store, own, &deny(&["codex"]), true, op)
}

/// 中身の行まであって、実際の操作で値を変えられるものを、作った順に
pub fn whole(store: &Store) -> Vec<Obj> {
    let sql = "SELECT key FROM scopes WHERE key IN (
                 SELECT own FROM entries UNION SELECT own FROM proposal_versions
                 UNION SELECT own FROM source_versions) ORDER BY rowid";
    let all = rows(store, sql);
    all.iter().map(|own| Obj::parse(own).unwrap()).collect()
}

/// どれかのAIに送れない、有効な知識を、変更案を出して緩める。なければ偽
pub fn widen(store: &Store) -> bool {
    let known = "SELECT 'kbp:knowledge/' || id || '@' || max(version) FROM knowledge
                 JOIN knowledge_versions USING (id) WHERE state = 'current' GROUP BY id";
    let known = rows(store, known);
    let mut known = known.iter().filter_map(|own| Obj::parse(own));
    let open = deny(&[]).ai;
    let Some(k) = known.find(|own| now(store, *own).unwrap().ai != open) else {
        return false;
    };
    let new = widening(k);
    let plan = applied(propose(store, &new, None)).items[0].obj;
    applied(accept(store, plan, fresh()));
    assert_eq!(now(store, k).unwrap().ai, open);
    true
}

/// 緩める変更案を、出した後に変わったために採用できない理由
const STALE: [Reason; 5] = [
    Reason::KnowledgeMoved,
    Reason::NotCurrent,
    Reason::NothingToLoosen,
    Reason::ExternalTightened,
    Reason::RefMissing,
];

/// 「元に戻す」変更案は、人でも、取り下げも差し戻しもできない。人が採用するか、却下する。採用できなければ、却下する
pub fn answer(store: &Store, own: Obj, how: u32) {
    let gone = [withdraw(store, own), turn_down(store, own, State::Returned)];
    let stays =
        |own| matches!(own, Err(ChangeError::Refused(own)) if own.reason == Reason::RestoringStays);
    assert!(gone.into_iter().all(stays));
    let to = match how {
        0 | 1 => State::Rejected,
        _ => match accept(store, own, fresh()) {
            Err(ChangeError::Refused(own)) => {
                assert!(STALE.contains(&own.reason), "{own:?}");
                State::Rejected
            }
            done => return drop(applied(done)),
        },
    };
    applied(turn_down(store, own, to));
}

/// すべてのAIに送れるように緩める変更案
fn widening(k: Obj) -> Proposal {
    let mut new = draft_of("緩", Some(k), &[], &[]);
    (new.action, new.draft) = (Action::Scope, Draft::default());
    new.scope.wanted.ai = Some(deny(&[]).ai);
    new
}

/// KBP-4、5。途中のどこで止めても、値、印、「元に戻す」変更案のどれも残らず、送り直せば、一度だけできる
#[test]
fn kbp_4_hiding_stopped_midway_is_saved_once() {
    let dir = TempDir::new("hide-stop");
    let base = super::made(&dir, "base");
    let store = patient(&base);
    join(&store);
    let entry = applied(super::entry::put_on(&store, &[])).items[0].obj;
    made(&store, &write("元", deny(&[]), &[entry]));
    let last = stopped_anywhere(
        &dir,
        &base,
        ("hide", entry),
        hide,
        "1 0 0 1open 0 0 2 0 0 1",
    );
    assert!(last > 15);
}

/// KBP-4、5。伏せる採用と、伏せられた知識を戻す取り消しも、途中で止めれば、版、判断、「元に戻す」変更案のどれも残らない。更新番号と
/// 変化は、1つずつ
#[test]
fn kbp_4_an_adoption_that_asks_stopped_midway_is_saved_once() {
    let dir = TempDir::new("adopt-hide-stop");
    let base = super::made(&dir, "base");
    let store = patient(&base);
    join(&store);
    let entry = applied(super::entry::put_on(&store, &[])).items[0].obj;
    let k = made(&store, &write("元", deny(&[]), &[]));
    applied(set(&store, entry, &deny(&["codex"]), true, fresh()));
    let new = draft_of("次", Some(k), &[entry], &[]);
    let plan = applied(propose(&store, &new, None)).items[0].obj;
    let expected = "2 1 0 2accepted,1open 0 1 3 0 0 0";
    let last = stopped_anywhere(&dir, &base, ("record", plan), record_at, expected);
    assert!(last > 25);
}

/// 同じく、取り消し
#[test]
fn kbp_4_a_cancellation_that_asks_stopped_midway_is_saved_once() {
    let dir = TempDir::new("cancel-hide-stop");
    let base = super::made(&dir, "base");
    let store = patient(&base);
    join(&store);
    let k = made(&store, &write("元", deny(&[]), &[]));
    let plan = applied(propose(&store, &retiring(k), None)).items[0].obj;
    applied(record_at(&store, plan, fresh()));
    applied(hide(&store, k, fresh()));
    let expected = "1 1 0 4returned,1open 0 2 0 0 0";
    let last = stopped_anywhere(&dir, &base, ("review", plan), cancel, expected);
    assert!(last > 10);
}

/// 同じく、もうある「元に戻す」変更案を、改訂に合わせて直すことと、廃止で取り下げること。送り直しても、二度は行わない
#[test]
fn kbp_4_an_answered_question_stopped_midway_is_settled_once() {
    let dir = TempDir::new("settle-stop");
    let base = super::made(&dir, "base");
    let store = patient(&base);
    join(&store);
    let k = made(&store, &write("元", deny(&[]), &[]));
    applied(hide(&store, k, fresh()));
    let run = |name: &str, new: Proposal, expected: &str| {
        let root = dir.join(name);
        copy_to(&base, &root);
        let plan = applied(propose(&patient(&root), &new, None)).items[0].obj;
        let dir = TempDir::new(name);
        let last = stopped_anywhere(&dir, &root, ("record", plan), record_at, expected);
        assert!(last > 15);
    };
    let revise = draft_of("次", Some(k), &[], &[]);
    run("settle-revise", revise, "2 1 0 2open,2accepted 0 2 0 0 0");
    run(
        "settle-retire",
        retiring(k),
        "1 2 0 2withdrawn,2accepted 0 2 0 0 0",
    );
}

fn retiring(k: Obj) -> Proposal {
    let mut new = draft_of("廃", Some(k), &[], &[]);
    (new.action, new.draft) = (Action::Retire, Draft::default());
    new
}

fn pick(roll: &mut dyn FnMut(u32) -> u32, all: &[Obj]) -> Obj {
    all[roll(all.len() as u32) as usize]
}

type Values = BTreeMap<Obj, [u8; 5]>;

/// 知識の、今の版、有効で影響が「大」か（有効でなければ `None`）、認めた範囲、置き換え先
type Known = BTreeMap<Ulid, (Obj, Option<bool>, Scope, Option<Ulid>)>;

fn known(conn: &rusqlite::Connection) -> Known {
    let sql = "SELECT concat_ws(' ', 'kbp:knowledge/' || id || '@' || max(version),
                                iif(state = 'current', impact, '-'), agreed, replaced_by)
               FROM knowledge JOIN knowledge_versions USING (id) GROUP BY id";
    let read = |own: String| {
        let own: Vec<&str> = own.split(' ').collect();
        let obj = Obj::parse(own[0]).unwrap();
        let agreed = read_scope(own[2]).unwrap();
        let next = own.get(3).map(|own| Ulid::parse(own).unwrap());
        let high = (own[1] != "-").then_some(own[1] == "high");
        (obj.id(), (obj, high, agreed, next))
    };
    rows_of(conn, sql).into_iter().map(read).collect()
}

/// KBP-7。**DBの今の状態だけから**、決まりに合わない知識と、その訳を返す：有効で影響が「大」の知識の今の版に、認めた範囲では可で
/// 今は不可のAIがあるときだけ、「元に戻す」変更案が一つだけあり、対象は今の版で、採用すると認めた範囲に戻る。認めた範囲は、いつも今の版の値
/// より厳しくない。操作の種類も、前の値も見ない
pub fn unsettled(conn: &rusqlite::Connection) -> Vec<(Ulid, String)> {
    let plans = "SELECT concat_ws(' ', 'kbp:knowledge/' || p.target || '@' || base, was, wanted)
                 FROM proposals AS p JOIN proposal_versions AS v USING (id)
                 WHERE restores = 1 AND state = 'open'
                   AND version = (SELECT max(version) FROM proposal_versions WHERE id = p.id)";
    let mut plans: Vec<(Obj, Scope, Scope)> = rows_of(conn, plans)
        .iter()
        .map(|own| {
            let own: Vec<&str> = own.split(' ').collect();
            let [was, wanted] = [1, 2].map(|at| read_scope(own[at]).unwrap());
            (Obj::parse(own[0]).unwrap(), was, wanted)
        })
        .collect();
    let mut all = Vec::new();
    for (id, (obj, high, agreed, _)) in known(conn) {
        let value = crate::scopes::value(conn, obj).unwrap().unwrap();
        let (ours, rest) = plans.into_iter().partition(|own| own.0.id() == id);
        plans = rest;
        let ours: Vec<(Obj, Scope, Scope)> = ours;
        let scopes = [&agreed, &value].into_iter();
        let scopes = scopes.chain(ours.iter().flat_map(|own| [&own.1, &own.2]));
        let names: BTreeSet<Provider> = scopes
            .flat_map(|own| own.ai.except().map(|own| own.0.clone()))
            .collect();
        // 一括の値と、名前のあるすべてのプロバイダ
        let table = |own: &Scope| -> Vec<bool> {
            let names = names.iter().map(|name| own.ai.of(name));
            let all = [own.ai.all()].into_iter().chain(names);
            all.map(|own| own == Permit::Allow).collect()
        };
        let [may, now] = [&agreed, &value].map(table);
        let mut fail = |on: bool, why: &str| {
            if on {
                all.push((id, format!("{why}: {agreed:?} {value:?} {ours:?}")));
            }
        };
        let wider = now.iter().zip(&may).any(|(now, may)| now > may);
        fail(
            wider || value.external > agreed.external,
            "認めた範囲の方が厳しい",
        );
        let hidden = high == Some(true) && now.iter().zip(&may).any(|(now, may)| now < may);
        fail(ours.len() != usize::from(hidden), "変更案の数が違う");
        for (target, was, wanted) in &ours {
            let [then, to] = [was, wanted].map(table);
            let back = now.iter().zip(then.iter().zip(&to));
            let back: Vec<bool> = back.map(|(now, (was, to))| *now || (!was && *to)).collect();
            let external = match value.external < was.external {
                true => value.external,
                false => value.external.max(wanted.external),
            };
            fail(*target != obj, "対象が今の版でない");
            let same = (back, external) == (may.clone(), agreed.external);
            fail(!same, "採用しても、認めた範囲に戻らない");
        }
    }
    all.extend(plans.iter().map(|own| (own.0.id(), "知識がない".into())));
    all
}

/// どの操作の後でも成り立つこと。更新番号と `changes` は、操作ごとに1つ
pub fn check(conn: &rusqlite::Connection, why: &str) {
    let twice = "SELECT 'x' FROM events WHERE kind = 'state'
                 GROUP BY op_id, substr(obj, 1, instr(obj, '@')) HAVING count(*) > 1
                 UNION ALL SELECT 'x' FROM proposal_versions GROUP BY op_id, id
                 HAVING count(*) > 1";
    assert!(rows_of(conn, twice).is_empty(), "{why}");
    assert_eq!(unsettled(conn), [], "{why}");
}

/// 認めた範囲を狭める、本人の操作
enum Said {
    /// 今の版を直に伏せた
    Hid(Ulid),
    /// 採用した。作った版と、比べる前の版
    Adopted(Obj, Vec<Obj>),
    /// 「元に戻す」変更案を却下した
    Refused(Ulid),
}

/// 認めた範囲を、だれが何を決めたかだけから進める。DBの `agreed` は見ない。本人が採用で狭めたら真
fn follow(
    book: &mut BTreeMap<Ulid, [u8; 5]>,
    said: Option<&Said>,
    (was, known_was): (&Values, &Known),
    (is, known_is): (&Values, &Known),
) -> bool {
    let old = book.clone();
    for (id, (obj, .., next)) in known_is {
        let own = book.entry(*id).or_insert([0; 5]);
        let widen = |own: &mut [u8; 5], more: &[u8; 5]| {
            own.iter_mut().zip(more).for_each(|(a, b)| *a = *b.max(a));
        };
        widen(own, &is[obj]);
        // `before` から新しく不可になった分
        let narrow = |own: &mut [u8; 5], before: &[u8; 5]| {
            for (at, own) in own.iter_mut().enumerate() {
                if is[obj][at] < before[at] {
                    *own = is[obj][at];
                }
            }
        };
        match said {
            Some(Said::Hid(own_id)) if own_id == id => narrow(own, &was[obj]),
            Some(Said::Refused(own_id)) if own_id == id => *own = is[obj],
            _ => {}
        }
        let Some(next) = next.filter(|own| known_was.get(id).is_none_or(|was| was.3 != Some(*own)))
        else {
            continue;
        };
        // 置き換え先になった知識へ、元の知識の、認めた範囲を足す
        let more = old[id];
        widen(book.entry(next).or_insert([0; 5]), &more);
    }
    let mut narrowed = false;
    if let Some(Said::Adopted(made, olds)) = said
        && was.get(made).is_none()
        && !olds.is_empty()
    {
        let own = book.get_mut(&made.id()).unwrap();
        for at in 0..5 {
            if olds.iter().all(|old| is[made][at] >= was[old][at]) {
                continue;
            }
            (own[at], narrowed) = (is[made][at], true);
        }
    }
    narrowed
}

/// 人が、変更案ごとに、その更新番号のときに初めに見た、公開範囲の動く所。採用なら狭まる所、「元に戻す」変更案の却下なら、戻さない所
#[derive(Default)]
struct Looked(BTreeMap<Ulid, (u64, [bool; 5])>);

impl Looked {
    /// 確認待ちのものを見る。更新番号が同じなら、今決めても、前に見た所のほかは動かない
    fn look(&mut self, store: &Store, plans: &[Obj]) {
        for own in plans {
            let found = store.view(&Reader::Human, |view| view.plan(own.id(), None, true));
            let Found::Shown(plan) = found.unwrap() else {
                panic!("{own}")
            };
            let sides = plan.scope.map(|(a, b)| (levels(&a), levels(&b)));
            let (a, b) = sides.unwrap_or_default();
            let now = (plan.head.rev, std::array::from_fn(|at| a[at] != b[at]));
            let old = self.0.entry(own.id()).or_insert(now);
            if old.0 != now.0 {
                *old = now;
            }
            let more = now.1.iter().zip(old.1).any(|(now, old)| *now && !old);
            assert!(!more, "{own} {old:?} {now:?}");
        }
    }

    /// 本人が `plan` を決めて、認めた範囲から外れた分は、見た所だけ。外れたら真。置き換えでは、元の知識の、認めた範囲と比べる
    fn covers(&self, plan: Obj, said: &Said, was: &Known, is: &Known) -> bool {
        let (to, olds) = match said {
            Said::Adopted(made, olds) => (made.id(), olds.iter().map(Obj::id).collect()),
            Said::Refused(id) | Said::Hid(id) => (*id, vec![*id]),
        };
        let now = levels(&is[&to].2);
        let lost = |at: usize| olds.iter().any(|old| levels(&was[old].2)[at] > now[at]);
        let (lost, shown) = (std::array::from_fn::<_, 5, _>(lost), self.0[&plan.id()].1);
        let more = lost.iter().zip(shown).any(|(lost, shown)| *lost && !shown);
        assert!(!more, "{plan} {lost:?} {shown:?}");
        lost.contains(&true)
    }
}

/// 操作の前と後で、緩んだもの
fn loosened(was: &Values, is: &Values) -> Vec<Obj> {
    let looser = |(obj, now): (&Obj, &[u8; 5])| {
        let was = was.get(obj)?;
        now.iter()
            .zip(was)
            .any(|(now, was)| now > was)
            .then_some(*obj)
    };
    is.iter().filter_map(looser).collect()
}

/// KBP-7、9、10、39。公開範囲を変える、緩める変更案を出して決める、読み直す、を、人、エージェント、代理が無作為に続ける。緩むのは、
/// 人が本人として指したものと、人が採用した緩める変更案の対象だけで、書いたときからの差だけが緩む。伝わった知識には印が付く。どの操作の
/// 後でも、[`unsettled`] が空で、認めた範囲は、[`follow`] で進めたものと同じ。本人の採用と却下で、認めた範囲から外れるのは、本人が、同じ
/// 更新番号のときに見た前と後に出ていた分だけ
#[test]
fn kbp_9_only_the_person_loosens_in_any_history() {
    // 人が直に緩めた、採用で緩んだ、断られた、印が付いた、尋ねた、直した、取り下げた、人が却下した
    let sums = histories("visible", None);
    assert!(sums[..8].iter().all(|sum| *sum > 1), "{sums:?}");
}

/// 同じ決まりを、知識を改訂、置き換え、廃止する変更案の採用と、代理の採用の取り消しも混ぜて確かめる
#[test]
fn kbp_7_nothing_important_is_hidden_unasked_in_any_history() {
    adopting(4);
}

/// 同じく、別の列で確かめる
#[test]
fn kbp_7_nothing_important_is_hidden_unasked_in_other_histories() {
    adopting(8);
}

/// KBP-7。一つの知識を、伏せる、一部か全部を戻す、改訂か置き換える案を出す、本人が決める、を無作為に続ける。本人が、見たときの更新番号で
/// 決めても、認めた範囲から外れるのは、見た分だけ
#[test]
fn kbp_7_a_person_confirms_only_what_was_shown_in_any_history() {
    let dir = TempDir::new("confirming");
    let counts = std::thread::scope(|scope| {
        let rounds = (0..4).map(|round| {
            let root = super::made(&dir, &round.to_string());
            scope.spawn(move || confirming(&root, &mut dice(round)))
        });
        let rounds: Vec<_> = rounds.collect();
        let rounds = rounds.into_iter().map(|own| own.join().unwrap());
        rounds.collect::<Vec<_>>()
    });
    // 却下と採用のどちらでも、外れた
    let sums = [0, 1].map(|at| counts.iter().map(|own| own[at]).sum::<usize>());
    assert!(sums.iter().all(|sum| *sum > 1), "{sums:?}");
}

fn confirming(root: &Path, roll: &mut impl FnMut(u32) -> u32) -> [usize; 2] {
    let (store, reader) = (patient(root), reader(root));
    join(&store);
    made(&store, &write("元", deny(&[]), &[]));
    let (mut looked, mut counts) = (Looked::default(), [0; 2]);
    for step in 0..30 {
        let was = known(&reader);
        let k = was.values().find(|own| own.1.is_some()).unwrap().0;
        let plans = "SELECT 'kbp:proposal/' || id || '@' || max(version) FROM proposals
                     JOIN proposal_versions USING (id) WHERE state = 'open' GROUP BY id
                     ORDER BY restores, proposals.rowid";
        let plans = rows_of(&reader, plans);
        let plans: Vec<Obj> = plans.iter().filter_map(|own| Obj::parse(own)).collect();
        looked.look(&store, &plans);
        let name = ["codex", "agy"][roll(2) as usize];
        match roll(7) {
            0 | 1 => {
                let names = [name, "codex", "agy"];
                // 二つを一度に伏せることが多い。後で、片方だけを戻せる
                let names = &names[if roll(3) > 0 { 1..3 } else { 0..1 }];
                let to = deny(names).combine(&now(&store, k).unwrap());
                // 前の版の方が厳しく、伏せる所がなければ、断られる
                if let Err(ChangeError::Refused(own)) = set(&store, k, &to, true, fresh()) {
                    assert_eq!(own.reason, Reason::AskToLoosen);
                }
            }
            2 | 3 => {
                let mut new = widening(k);
                // 片方だけを戻すことが多い。戻すことにならなければ、断られる
                new.scope.wanted.ai = Some(deny(&[name][..usize::from(roll(4) > 0)]).ai);
                match propose(&store, &new, None) {
                    Err(ChangeError::Refused(_)) => {}
                    done => drop(accept(&store, applied(done).items[0].obj, fresh())),
                }
            }
            4 if plans.len() < 4 => {
                let mut new = draft_of("次", Some(k), &[], &[]);
                if roll(2) == 0 {
                    new = draft_of("次", None, &[], &[]);
                    new.replaces = vec![k];
                }
                applied(propose(&store, &new, None));
            }
            // 「元に戻す」変更案は、終わりに並ぶ
            _ if !plans.is_empty() => {
                let plan = match roll(3) {
                    0 => pick(roll, &plans),
                    _ => *plans.last().unwrap(),
                };
                let restores = format!(
                    "SELECT restores || '' FROM proposals WHERE id = '{}'",
                    plan.id()
                );
                let restores = rows_of(&reader, &restores)[0] == "1";
                if restores && roll(2) == 0 {
                    applied(turn_down(&store, plan, State::Rejected));
                    let said = Said::Refused(k.id());
                    counts[0] += usize::from(looked.covers(plan, &said, &was, &known(&reader)));
                } else if let Err(ChangeError::Refused(own)) = accept(&store, plan, fresh()) {
                    assert!(STALE.contains(&own.reason), "{own:?}");
                    applied(turn_down(&store, plan, State::Rejected));
                } else if !restores {
                    let is = known(&reader);
                    let made = is.values().find(|own| own.1.is_some()).unwrap().0;
                    let said = Said::Adopted(made, vec![k]);
                    counts[1] += usize::from(looked.covers(plan, &said, &was, &is));
                }
            }
            _ => {}
        }
        check(&reader, &step.to_string());
    }
    counts
}

fn adopting(from: u32) {
    // 尋ねた、直した、取り下げた、人が却下した、統合した、取り消して戻した、本人が採用で狭めた、廃止で置き換え先が付いた。採用に合わせて
    // 直すことはまれなので、実際のコマンドの試験で確かめる
    let sums = histories(&format!("adopting-{from}"), Some(from));
    let least = [5, 0, 2, 1, 5, 8, 3, 1];
    assert!(
        sums[4..].iter().zip(least).all(|own| *own.0 >= own.1),
        "{sums:?}"
    );
}

/// `adopting` があれば、その種から、採用も混ぜる
fn histories(name: &str, adopting: Option<u32>) -> [usize; 12] {
    let dir = TempDir::new(name);
    let counts = std::thread::scope(|scope| {
        let from = adopting.unwrap_or(0);
        // 採用を混ぜる列は長いので、種を分けた試験で流す
        let rounds = from..from + if adopting.is_some() { 2 } else { 3 };
        let rounds = rounds.map(|round| {
            let root = super::made(&dir, &round.to_string());
            scope.spawn(move || history(&root, &mut dice(round), adopting.is_some()))
        });
        let rounds: Vec<_> = rounds.collect();
        let rounds = rounds.into_iter().map(|own| own.join().unwrap());
        rounds.collect::<Vec<_>>()
    });
    std::array::from_fn(|at| counts.iter().map(|own| own[at]).sum())
}

fn history(root: &Path, roll: &mut impl FnMut(u32) -> u32, adopts: bool) -> [usize; 12] {
    let store = patient(root);
    let reader = reader(root);
    join(&store);
    let report = obj(Kind::WmhReport, 1);
    reread(&store, 1, report, deny(&[]));
    let hidden = adopts.then(|| {
        let entry = applied(super::entry::put_on(&store, &[])).items[0].obj;
        applied(hide(&store, entry, fresh()));
        entry
    });
    let mut counts = [0; 12];
    // 確かめていない代理の採用と、それで変わった知識
    let mut records: Vec<(Obj, Option<Obj>)> = vec![];
    let mut book = BTreeMap::new();
    let mut looked = Looked::default();
    for step in 0..if adopts { 50 } else { 45_u32 } {
        let read = || values_of(&rows_of(&reader, VALUES));
        let (was, before) = (read(), revs(&reader));
        let known_was = known(&reader);
        let live = known_was.values().filter(|own| own.1.is_some());
        let live: Vec<Obj> = live.map(|own| own.0).collect();
        let from = store.position().unwrap();
        // 作った順に並べる。KBPが作るIDの順は、流すたびに変わるので、選ぶものも変わってしまう
        let keys = rows_of(&reader, "SELECT key FROM scopes ORDER BY rowid");
        let keys: Vec<Obj> = keys.iter().filter_map(|own| Obj::parse(own)).collect();
        let all = |kind| {
            let all = keys.iter().copied().filter(|own| own.kind() == kind);
            all.collect::<Vec<_>>()
        };
        let versions = all(Kind::Knowledge);
        let mut own = all(Kind::Entry);
        own.extend(
            all(Kind::Proposal)
                .into_iter()
                .chain(versions.iter().copied()),
        );
        let count = |sql: &str| rows_of(&reader, sql)[0].parse::<usize>().unwrap();
        let marked = "SELECT count(*) || '' FROM review_marks WHERE kind = 'scope'";
        let marks = count(marked);
        // 緩んでよいものと、人が決めたこと、直に指した知識
        let (mut may, mut said, mut direct) = (Vec::new(), None, None);
        let open = "SELECT 'kbp:proposal/' || id || '@' || max(version) FROM proposals
                    JOIN proposal_versions USING (id) WHERE state = 'open' AND action = 'scope' GROUP BY id
                    ORDER BY proposals.rowid";
        let plans = open.replace("= 'scope'", "<> 'scope'");
        let [open, plans] = [open, &plans].map(|sql| -> Vec<Obj> {
            let all = rows_of(&reader, sql);
            all.iter().filter_map(|own| Obj::parse(own)).collect()
        });
        looked.look(&store, &[&open[..], &plans].concat());
        let mut decided = None;
        match step {
            _ if own.len() < 2 || step % 14 == 0 => {
                drop(applied(super::entry::put_on(
                    &store,
                    &[super::knowledge::to(report)],
                )));
            }
            // 伏せられていない知識が、いつもあるようにする
            _ if adopts && step % 5 == 0 => {
                made(&store, &write("元", deny(&[]), &[]));
            }
            _ if versions.len() < 2 || step % 9 == 0 => {
                let basis = [pick(roll, &own), pick(roll, &own), report];
                let mut new = write("元", deny(&[]), &basis[roll(2) as usize..]);
                new.draft.impact =
                    Some([Impact::High, Impact::High, Impact::Normal][roll(3) as usize]);
                made(&store, &new);
            }
            // 知識を改訂、置き換え、廃止する変更案を出し、本人か代理が採用し、値を変えてから、代理の採用を取り消す
            _ if adopts && step % 5 != 3 => match step % 5 {
                4 if !records.is_empty() => {
                    let at = records.len() - 1 - roll(records.len().min(2) as u32) as usize;
                    let done = applied(cancel(&store, records.remove(at).0, fresh()));
                    counts[9] += usize::from(done.items[0].state == Some(State::Returned));
                }
                2 if !plans.is_empty() => {
                    // 古い変更案は、知識が進んでいて採用できないことが多い
                    let (plan, proxy) = (*plans.last().unwrap(), roll(3) > 0);
                    let done = match proxy {
                        true => record_at(&store, plan, fresh()),
                        false => accept(&store, plan, fresh()),
                    };
                    if let Err(ChangeError::Refused(own)) = &done {
                        let closed = own.reason == Reason::RefWithheld;
                        assert!(closed || STALE.contains(&own.reason), "{own:?}");
                        // 片付けて、次の変更案へ進む
                        applied(turn_down(&store, plan, State::Rejected));
                    } else {
                        let made = applied(done).items[1].obj;
                        let after = known(&reader);
                        let gone = |own: &&Obj| {
                            let now = &after[&own.id()];
                            now.0 != **own || now.1.is_none()
                        };
                        let gone: Vec<Obj> = live.iter().filter(gone).copied().collect();
                        let new = made.part() == Some(1) && !was.contains_key(&made);
                        counts[8] += usize::from(new && gone.len() > 1);
                        counts[11] += usize::from(after[&made.id()].3.is_some() && !new);
                        if proxy {
                            records.push((plan, gone.first().copied()));
                        } else {
                            said = Some(Said::Adopted(made, gone));
                            decided = Some(plan);
                        }
                    }
                }
                _ => {
                    // 伏せられていない知識に、伏せた投入を挙げることが多い
                    let target = *live.last().unwrap();
                    let basis = [hidden.filter(|_| roll(4) > 0).unwrap_or(pick(roll, &own))];
                    let mut new = draft_of("元", Some(target), &basis, &[]);
                    // 知見には、照合例が要らない
                    new.draft.sort = Some(Sort::Finding);
                    if roll(3) == 0 {
                        new.draft.impact = Some(Impact::Normal);
                    }
                    let mut more = live.iter().copied().filter(|own| *own != target);
                    match roll(5) {
                        0 => {
                            new = retiring(target);
                            new.replaced_by = more.next_back().filter(|_| roll(3) > 0);
                        }
                        1 | 2 => {
                            (new.action, new.target) = (Action::New, None);
                            new.replaces = [target].into_iter().chain(more.take(1)).collect();
                        }
                        _ => {}
                    }
                    drop(applied(propose(&store, &new, None)));
                }
            },
            // 尋ねているものがあれば、よく答える
            _ => match if adopts && !open.is_empty() && roll(3) == 0 {
                4
            } else {
                roll(8)
            } {
                0..3 => {
                    let (mut obj, mut to, agent) =
                        (pick(roll, &own), any_scope(roll), roll(2) == 0);
                    if adopts {
                        // 記録する担当（claude）が、続けて読めるようにする。代理が廃止か改訂をした知識を、よく選ぶ
                        to = deny(&[["codex", "agy"][roll(2) as usize]]);
                        let gone = records.last().and_then(|own| own.1);
                        obj = match roll(4) {
                            0 => obj,
                            // もう尋ねている知識を、重ねて伏せる
                            1 => {
                                let mut all = known_was.values();
                                let asked = |own: &&(Obj, Option<bool>, Scope, _)| {
                                    own.1 == Some(true) && levels(&own.2) != was[&own.0]
                                };
                                all.find(asked).map_or(obj, |own| own.0)
                            }
                            _ => gone.unwrap_or(obj),
                        };
                    }
                    let op = fresh();
                    match set(&store, obj, &to, agent, op) {
                        Err(ChangeError::Refused(own)) => {
                            let reasons = [
                                Reason::RefWithheld,
                                Reason::AskToLoosen,
                                Reason::LoosenKnowledge,
                                Reason::LoosenNeedsPerson,
                            ];
                            assert!(reasons.contains(&own.reason), "{own:?}");
                            counts[2] += 1;
                        }
                        done => {
                            let reply = applied(done);
                            let marked = format!(
                                "SELECT 'kbp:knowledge/' || knowledge || '@' || max(version)
                                 FROM review_marks JOIN knowledge_versions ON id = knowledge
                                 WHERE review_marks.op_id = '{op}' GROUP BY knowledge"
                            );
                            let marked = rows_of(&reader, &marked);
                            let marked = marked.iter().map(|own| Obj::parse(own).unwrap());
                            // KBP-11。印の付いた知識は、送れれば1件だけ並び、送れなければ件数にだけ入る
                            let closed = marked.filter(|own| {
                                // エージェントは claude
                                let sent = !agent || was[own][2] == 1;
                                let items = reply.items.iter().filter(|item| item.obj == *own);
                                assert_eq!(items.count(), usize::from(sent), "{own}");
                                !sent
                            });
                            assert!(closed.count() <= reply.withheld);
                            // 「元に戻す」変更案は、今の版が1件だけで、対象の知識を送れるときだけ並ぶ
                            for (plan, of) in &reply.asked {
                                let mut items = reply.items.iter();
                                let ours = items.clone().filter(|own| own.obj == *plan).count();
                                assert!(ours == 1 && (!agent || was[of][2] == 1));
                                assert!(items.any(|own| own.obj == *plan));
                            }
                            direct = Some(obj);
                            let ours = (!agent).then_some(obj);
                            let is_known = |own: &Obj| own.kind() == Kind::Knowledge;
                            said = ours.filter(is_known).map(|own| Said::Hid(own.id()));
                            may.extend(ours.filter(|own| !is_known(own)));
                            counts[0] += usize::from(!loosened(&was, &read()).is_empty());
                        }
                    }
                }
                3 if !adopts => drop(reread(&store, 1, report, any_scope(roll))),
                4 | 5 if !open.is_empty() => {
                    let own = pick(roll, &open);
                    let to = roll(4);
                    let (to, sql) = (
                        // 却下を、よく選ぶ
                        if adopts && to == 1 { 3 } else { to },
                        format!(
                            "SELECT target || ' ' || restores FROM proposals WHERE id = '{}'",
                            own.id()
                        ),
                    );
                    let state = if to == 3 {
                        State::Rejected
                    } else {
                        State::Accepted
                    };
                    // 初めの二つは人が、後は代理が決める
                    let proxy: Option<Claim> = (to == 2).then(recorder);
                    match decide(&store, own, state, fresh(), proxy) {
                        Err(ChangeError::Refused(own)) => {
                            // 代理では、送れるかを先に見る
                            let closed = to == 2 && own.reason == Reason::RefWithheld;
                            let known = own.reason == Reason::ScopeNeedsPerson;
                            assert!(closed || known || STALE.contains(&own.reason), "{own:?}");
                            counts[2] += 1;
                        }
                        done => {
                            applied(done);
                            let found = rows_of(&reader, &sql).remove(0);
                            let (target, restores) = found.split_once(' ').unwrap();
                            let target = Ulid::parse(target).unwrap();
                            assert_ne!(to, 2);
                            if state == State::Accepted {
                                may.extend(versions.iter().filter(|own| own.id() == target));
                                counts[1] += 1;
                            } else if restores == "1" {
                                said = Some(Said::Refused(target));
                                decided = Some(own);
                                counts[7] += 1;
                            }
                        }
                    }
                }
                _ => {
                    let k = pick(roll, &versions);
                    match propose(&store, &widening(k), None) {
                        Err(ChangeError::Refused(own)) => {
                            use Reason::{KnowledgeChanged, NoChange, NotCurrent};
                            assert!([KnowledgeChanged, NoChange, NotCurrent].contains(&own.reason));
                        }
                        done => drop(applied(done)),
                    }
                }
            },
        }
        let (is, known_is) = (read(), known(&reader));
        let looser = loosened(&was, &is)
            .into_iter()
            .filter(|own| own.kind().is_own());
        assert!(
            looser.clone().all(|own| may.contains(&own)),
            "{step}: {may:?}"
        );
        // 変わった対象は、番号も変化も、1つずつ
        let after = revs(&reader);
        let up = |own: &Obj| {
            let key = format!("{}/{}", own.kind().name(), own.id());
            after[&key].0 - before[&key].0
        };
        let moved: Vec<Obj> = was
            .keys()
            .copied()
            .filter(|own| own.kind().is_own() && was[own] != is[own])
            .collect();
        assert!(
            moved
                .iter()
                .filter(|own| own.kind() != Kind::Text)
                .all(|own| up(own) == 1),
            "{step}"
        );
        let events = store.changes(
            from,
            &[kbp_rules::change::EventKind::Visibility],
            std::num::NonZeroU32::MAX,
        );
        let mut events: Vec<Obj> = events
            .unwrap()
            .items
            .iter()
            .map(|own| own.event.obj)
            .collect();
        events.sort();
        assert_eq!(events, moved, "{step}");
        // 伝わった、有効な今の版にだけ、印が付いている。相手の値の読み直しでも同じ
        let hit = |own: &&Obj| {
            let live = |now: &(Obj, Option<bool>, _, _)| now.0 == **own && now.1.is_some();
            known_is.get(&own.id()).is_some_and(live) && !may.contains(own)
        };
        let own = direct.map(|own| own.id().to_string()).unwrap_or_default();
        let live = "SELECT knowledge FROM review_marks WHERE kind = 'scope' AND cleared IS NULL";
        let live = rows_of(&reader, live);
        let same = |own: &Obj| direct.map(|own| own.id()) == Some(own.id());
        let mut derived = moved.iter().filter(hit).filter(|own| !same(own));
        assert!(
            derived.all(|own| live.contains(&own.id().to_string())),
            "{step}"
        );
        let sql = format!(
            "SELECT count(*) || '' FROM review_marks WHERE kind = 'scope' AND knowledge = '{own}'
             AND op_id = (SELECT op_id FROM operations ORDER BY rowid DESC LIMIT 1)"
        );
        assert_eq!(count(&sql), 0, "{step}");
        counts[3] += count(marked) - marks;
        check(&reader, &step.to_string());
        let narrowed = follow(
            &mut book,
            said.as_ref(),
            (&was, &known_was),
            (&is, &known_is),
        );
        let agreed = known_is.iter().map(|(id, own)| (*id, levels(&own.2)));
        assert_eq!(agreed.collect::<BTreeMap<_, _>>(), book, "{step}");
        counts[10] += usize::from(narrowed);
        if let (Some(plan), Some(said)) = (decided, said) {
            looked.covers(plan, &said, &known_was, &known_is);
        }
    }
    for (at, sql) in [
        (4, "version = 1"),
        (5, "version > 1"),
        (6, "state = 'withdrawn' AND version = 1"),
    ] {
        let sql = format!(
            "SELECT count(*) || '' FROM proposal_versions JOIN proposals USING (id)
             WHERE restores = 1 AND {sql}"
        );
        counts[at] = rows_of(&reader, &sql)[0].parse().unwrap();
    }
    counts
}
