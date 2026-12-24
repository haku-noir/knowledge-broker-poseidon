//! 公開範囲を変える操作と、緩める変更案の、保存の試験。値、印、「元に戻す」変更案は、操作の前と後の値から、別に求めて比べる。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::actors::Claim;
use kbp_rules::change::{Operation, Request, State};
use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::{Draft, Impact};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::{Action, Proposal};
use kbp_rules::reason::Reason;
use kbp_rules::scope::{self, Wanted};
use kbp_rules::visibility::{Provider, Reader, Scope};
use serde_json::json;

use super::after::{VALUES, values_of};
use super::change::{applied, fresh, owner, request};
use super::knowledge::{made, revs, talk, write};
use super::proposal::{accept, decide, draft_of, propose, stopped_anywhere, turn_down, withdraw};
use super::review::{cancel, join, record_at, recorder};
use super::scopes::{deny, dice, now, obj, reread, rows, rows_of, scope as any_scope};
use super::*;
use crate::{ChangeError, Done};

/// 持ち主が本人として（`agent` なら、エージェントが）、公開範囲を変える。知識は、版を省いて指す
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
        let version = own.part().filter(|_| own.kind() != Kind::Knowledge);
        let all = [now.pointed(own.kind(), own.id(), version)?];
        let (wanted, why) = (Wanted { ai, external }, "甲の話、乙の話");
        let done = scope::set(&mut fresh, asked, &now.caller, &all, &wanted, why, talk())?;
        Ok::<_, ChangeError>(now.with_hidden(&mut fresh, done, why)?)
    })
}

/// エージェントが、codex に送れなくする
pub fn hide(store: &Store, own: Obj, op: Ulid) -> Result<Done, ChangeError> {
    set(store, own, &deny(&["codex"]), true, op)
}

/// 中身の行まであって、実際の操作で値を変えられるもの
pub fn whole(store: &Store) -> Vec<Obj> {
    let sql = "SELECT own FROM entries UNION SELECT own FROM proposal_versions
               UNION SELECT own FROM source_versions";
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

/// 「元に戻す」変更案は、人でも取り下げられない。人が採用するか、差し戻すか、却下する。知識が変わっていて採用できなければ、
/// 却下する
pub fn answer(store: &Store, own: Obj, how: u32) {
    let gone = withdraw(store, own).unwrap_err();
    assert!(matches!(gone, ChangeError::Refused(own) if own.reason == Reason::RestoringStays));
    let to = match how {
        0 => State::Returned,
        1 => State::Rejected,
        _ => match accept(store, own, fresh()) {
            Err(ChangeError::Refused(own)) => {
                use Reason::{KnowledgeMoved, NotCurrent, NothingToLoosen, RefMissing};
                let moved = [KnowledgeMoved, NotCurrent, NothingToLoosen, RefMissing];
                assert!(moved.contains(&own.reason), "{own:?}");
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
    let last = stopped_anywhere(&dir, &base, ("hide", entry), hide, "1 0 0 1open 0 0 2");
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
    let plan = applied(propose(
        &store,
        &draft_of("次", Some(k), &[entry], &[]),
        None,
    ));
    let plan = plan.items[0].obj;
    let run = |store: &Store, own, op| record_at(store, own, op);
    let expected = "2 1 0 2accepted,1open 0 1 3";
    let last = stopped_anywhere(&dir, &base, ("record", plan), run, expected);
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
    let expected = "1 1 0 4returned,1open 0 2";
    let last = stopped_anywhere(&dir, &base, ("review", plan), cancel, expected);
    assert!(last > 10);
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

/// 有効な知識の、今の版と、影響が「大」か
type Live = BTreeMap<Ulid, (Obj, bool)>;

fn live(conn: &rusqlite::Connection) -> Live {
    let sql = "SELECT concat_ws(' ', 'kbp:knowledge/' || id || '@' || max(version), impact)
               FROM knowledge JOIN knowledge_versions USING (id)
               WHERE state = 'current' GROUP BY id";
    let read = |own: String| {
        let (obj, impact) = own.split_once(' ').unwrap();
        let obj = Obj::parse(obj).unwrap();
        (obj.id(), (obj, impact == "high"))
    };
    rows_of(conn, sql).into_iter().map(read).collect()
}

/// 新しく送れなくなったAIがあるか
fn denied(was: &[u8; 5], is: &[u8; 5]) -> bool {
    (1..5).any(|at| is[at] < was[at])
}

/// 代理の採用の控え：変更案、採用の時の値、採用で有効でなくなったか、改訂された知識の版
type Record = (Obj, Values, Vec<(Obj, bool)>);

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
/// 人が本人として指したものと、人が採用した緩める変更案の対象だけで、書いたときからの差だけが緩む。伝わった知識には印が付く。
/// **影響が「大」で有効な知識の今の版が、操作の前より狭まっていれば、尋ねる変更案があるか、本人として行った操作である**
#[test]
fn kbp_9_only_the_person_loosens_in_any_history() {
    // 人が直に緩めた、採用で緩んだ、断られた、伏せて尋ねた、印が付いた
    let sums = histories("visible", false);
    assert!(sums[..5].iter().all(|sum| *sum > 3), "{sums:?}");
}

/// 同じ決まりを、知識を改訂、置き換え、廃止する変更案の採用と、代理の採用の取り消しも混ぜて確かめる。取り消しで戻った知識は、採用の
/// 時の値と比べる
#[test]
fn kbp_7_nothing_important_is_hidden_unasked_in_any_history() {
    // 伏せて尋ねた、採用で尋ねた、取り消しで尋ねた、本人が狭めた
    let sums = histories("adopting", true);
    assert!(
        sums[3] > 1 && sums[5..].iter().all(|sum| *sum > 1),
        "{sums:?}"
    );
}

fn histories(name: &str, adopts: bool) -> [usize; 8] {
    let dir = TempDir::new(name);
    let counts = std::thread::scope(|scope| {
        let rounds = [0, 1, 2].map(|round| {
            let root = super::made(&dir, &round.to_string());
            scope.spawn(move || history(&root, &mut dice(round), adopts))
        });
        rounds.map(|own| own.join().unwrap())
    });
    std::array::from_fn(|at| counts.iter().map(|own| own[at]).sum())
}

fn history(root: &Path, roll: &mut impl FnMut(u32) -> u32, adopts: bool) -> [usize; 8] {
    let store = patient(root);
    let reader = reader(root);
    join(&store);
    let report = obj(Kind::WmhReport, 1);
    reread(&store, 1, report, deny(&[]));
    if adopts {
        let entry = applied(super::entry::put_on(&store, &[])).items[0].obj;
        applied(hide(&store, entry, fresh()));
    }
    let mut counts = [0; 8];
    let mut records: Vec<Record> = vec![];
    for step in 0..if adopts { 50 } else { 45_u32 } {
        let read = || values_of(&rows_of(&reader, VALUES));
        let (was, before) = (read(), revs(&reader));
        let live_was = live(&reader);
        let last = "SELECT op_id FROM operations ORDER BY rowid DESC LIMIT 1";
        let last_was = rows_of(&reader, last);
        // 尋ねるはずの、有効な今の版
        let mut expected = BTreeSet::new();
        let from = store.position().unwrap();
        let all = |kind| {
            was.keys()
                .copied()
                .filter(|own| own.kind() == kind)
                .collect::<Vec<_>>()
        };
        let known = all(Kind::Knowledge);
        let mut own = all(Kind::Entry);
        own.extend(all(Kind::Proposal).into_iter().chain(known.iter().copied()));
        let count = |sql: &str| rows_of(&reader, sql)[0].parse::<usize>().unwrap();
        let marked = "SELECT count(*) || '' FROM review_marks WHERE kind = 'scope'";
        let marks = count(marked);
        // 緩んでよいものと、直に、人が本人として指した知識
        let (mut may, mut itself, mut direct) = (Vec::new(), None, None);
        let open = "SELECT 'kbp:proposal/' || id || '@' || max(version) FROM proposals
                    JOIN proposal_versions USING (id) WHERE state = 'open' AND action = 'scope' GROUP BY id
                    ORDER BY id";
        let plans = open.replace("= 'scope'", "<> 'scope'");
        let [open, plans] = [open, &plans].map(|sql| -> Vec<Obj> {
            let all = rows_of(&reader, sql);
            all.iter().filter_map(|own| Obj::parse(own)).collect()
        });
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
            _ if known.len() < 2 || step % 9 == 0 => {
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
                    let (plan, then, olds) = records.remove(at);
                    let done = applied(cancel(&store, plan, fresh()));
                    let (is, live_is) = (read(), live(&reader));
                    if done.items[0].state == Some(State::Returned) {
                        for (old, high) in olds {
                            let now = live_is.get(&old.id());
                            let back = now.filter(|own| live_was.get(&old.id()) != Some(*own));
                            if let Some((now, _)) = back
                                && high
                                && denied(&then[&old], &is[&old])
                            {
                                expected.insert(*now);
                            }
                        }
                    }
                    counts[6] += expected.len();
                }
                2 if !plans.is_empty() => {
                    // 古い変更案は、知識が進んでいて採用できないことが多い
                    let (plan, proxy) = (*plans.last().unwrap(), roll(3) > 0);
                    let done = match proxy {
                        true => record_at(&store, plan, fresh()),
                        false => accept(&store, plan, fresh()),
                    };
                    if let Err(ChangeError::Refused(own)) = &done {
                        use Reason::{KnowledgeMoved, NotCurrent, RefWithheld};
                        assert!([KnowledgeMoved, NotCurrent, RefWithheld].contains(&own.reason));
                        counts[2] += 1;
                        // 片付けて、次の変更案へ進む
                        applied(turn_down(&store, plan, State::Rejected));
                    } else {
                        let made = applied(done).items[1].obj;
                        let (is, live_is) = (read(), live(&reader));
                        let gone = live_was
                            .iter()
                            .filter(|own| live_is.get(own.0) != Some(own.1));
                        let gone: Vec<(Obj, bool)> = gone.map(|own| *own.1).collect();
                        // 影響が「大」のものがあれば、それだけと比べる
                        let any = gone.iter().any(|own| own.1);
                        let olds = gone
                            .iter()
                            .filter(|own| own.1 || !any)
                            .map(|own| was[&own.0]);
                        let old = olds.reduce(|a, b| std::array::from_fn(|at| a[at].min(b[at])));
                        let high = live_is.get(&made.id()).is_some_and(|own| own.1);
                        if old.is_some_and(|old| high && denied(&old, &is[&made])) {
                            match proxy {
                                true => drop(expected.insert(made)),
                                false => counts[7] += 1,
                            }
                        }
                        counts[5] += expected.len();
                        if proxy {
                            records.push((plan, was.clone(), gone));
                        } else {
                            itself = Some(made);
                        }
                    }
                }
                _ => {
                    let current: Vec<Obj> = live_was.values().map(|own| own.0).collect();
                    // 伏せられていない知識に、伏せられたものを挙げることを、多くする
                    let shut = |shut: bool, all: &[Obj]| -> Vec<Obj> {
                        let all = all.iter().filter(|own| was[*own][2..].contains(&0) == shut);
                        all.copied().collect()
                    };
                    let mut near = |shut: Vec<Obj>, all: &[Obj]| {
                        let some = !shut.is_empty() && roll(4) > 0;
                        pick(roll, if some { &shut } else { all })
                    };
                    let basis = [near(shut(true, &own), &own)];
                    let target = near(shut(false, &current), &current);
                    let mut new =
                        draft_of("元", Some(target), &basis[usize::from(roll(4) == 0)..], &[]);
                    new.draft.impact =
                        Some([Impact::High, Impact::High, Impact::Normal][roll(3) as usize]);
                    match roll(4) {
                        0 => new = retiring(target),
                        1 => {
                            let given = new;
                            new = draft_of("元", None, &[], &[]);
                            new.basis = given.basis;
                            new.draft = given.draft;
                            let more = current.iter().copied().filter(|own| *own != target);
                            new.replaces = [target].into_iter().chain(more.take(1)).collect();
                        }
                        _ => {}
                    }
                    drop(applied(propose(&store, &new, None)));
                }
            },
            _ => match roll(8) {
                0..3 => {
                    let (mut obj, mut to, agent) =
                        (pick(roll, &own), any_scope(roll), roll(2) == 0);
                    // 代理が廃止か改訂をした知識も、よく選ぶ
                    let gone = records.last().and_then(|own| own.2.first());
                    if adopts {
                        // 記録する担当（claude）が、続けて読めるようにする
                        to = deny(&[["codex", "agy"][roll(2) as usize]]);
                        obj = gone.filter(|_| roll(3) > 0).map_or(obj, |own| own.0);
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
                            direct = Some(obj);
                            itself =
                                Some(obj).filter(|own| !agent && own.kind() == Kind::Knowledge);
                            may.extend(
                                Some(obj).filter(|own| !agent && own.kind() != Kind::Knowledge),
                            );
                            counts[0] += usize::from(!loosened(&was, &read()).is_empty());
                        }
                    }
                }
                3 if !adopts => drop(reread(&store, 1, report, any_scope(roll))),
                4 | 5 if !open.is_empty() => {
                    let own = pick(roll, &open);
                    let (to, sql) = (
                        roll(4),
                        format!("SELECT target FROM proposals WHERE id = '{}'", own.id()),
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
                            use Reason::{
                                KnowledgeMoved, NotCurrent, NothingToLoosen, ScopeNeedsPerson,
                            };
                            let reasons = [
                                ScopeNeedsPerson,
                                NothingToLoosen,
                                KnowledgeMoved,
                                NotCurrent,
                            ];
                            // 代理では、送れるかを先に見る
                            let closed = to == 2 && own.reason == Reason::RefWithheld;
                            assert!(closed || reasons.contains(&own.reason), "{own:?}");
                            counts[2] += 1;
                        }
                        done => {
                            applied(done);
                            let target = Ulid::parse(&rows_of(&reader, &sql)[0]).unwrap();
                            may.extend(known.iter().filter(|own| own.id() == target));
                            assert_ne!(to, 2);
                            counts[1] += usize::from(state == State::Accepted);
                        }
                    }
                }
                _ => {
                    let k = pick(roll, &known);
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
        let is = read();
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
        // 読み直しからは、まだ印も変更案も作らない
        let by_hand = rows(
            &store,
            "SELECT name FROM operations ORDER BY rowid DESC LIMIT 1",
        ) == ["visibility"];
        let live_is = live(&reader);
        // 有効な知識の今の版だけ
        let hit = |own: &&Obj| {
            let newest = live_is.get(&own.id()).is_some_and(|now| now.0 == **own);
            newest && by_hand && !may.contains(own)
        };
        let direct = direct.filter(|_| by_hand);
        let same = |own: &Obj, other: Option<Obj>| other.map(|own| own.id()) == Some(own.id());
        if by_hand {
            let high = |own: &&Obj| live_is[&own.id()].1 && denied(&was[*own], &is[*own]);
            let hidden = moved.iter().filter(hit).filter(high);
            expected.extend(hidden.filter(|own| !same(own, itself)));
            counts[3] += expected.len();
        }
        // 伝わった知識にだけ、印が付いている
        let own = direct.map(|own| own.id().to_string()).unwrap_or_default();
        let live = "SELECT knowledge FROM review_marks WHERE kind = 'scope' AND cleared IS NULL";
        let live = rows_of(&reader, live);
        let mut derived = moved.iter().filter(hit).filter(|obj| !same(obj, direct));
        assert!(
            derived.all(|own| live.contains(&own.id().to_string())),
            "{step}"
        );
        let sql = format!(
            "SELECT count(*) || '' FROM review_marks WHERE kind = 'scope' AND knowledge = '{own}'
             AND op_id = (SELECT op_id FROM operations ORDER BY rowid DESC LIMIT 1)"
        );
        assert_eq!(count(&sql), 0, "{step}");
        // 断られて、何も残さないこともある
        let last = rows_of(&reader, last);
        let last = last.iter().find(|_| last != last_was);
        let last = last.map_or("none", |own| own);
        let asked = format!(
            "SELECT 'kbp:knowledge/' || target || '@' || base FROM proposal_versions
             WHERE restores = 1 AND version = 1 AND op_id = '{last}'"
        );
        let asked = rows_of(&reader, &asked);
        assert!(
            asked.len() == expected.len(),
            "{step}: {asked:?} {expected:?}"
        );
        let asked: BTreeSet<Obj> = asked.iter().map(|own| Obj::parse(own).unwrap()).collect();
        assert_eq!(asked, expected, "{step}");
        // どの操作でも、狭まったままにしない。読み直しと、試験だけの操作は除く
        let name = rows_of(
            &reader,
            "SELECT name FROM operations ORDER BY rowid DESC LIMIT 1",
        );
        for (id, (obj, high)) in live_is.iter().filter(|_| name != ["reread"]) {
            let narrower = live_was
                .get(id)
                .is_some_and(|old| denied(&was[&old.0], &is[obj]));
            let person = same(obj, itself) || name == ["review"];
            assert!(
                !(narrower && *high) || asked.contains(obj) || person,
                "{step}: {obj}"
            );
        }
        counts[4] += count(marked) - marks;
    }
    counts
}
