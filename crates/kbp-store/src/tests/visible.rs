//! 公開範囲を変える操作と、緩める変更案の、保存の試験。値、印、「元に戻す」変更案は、操作の前と後の値から、別に求めて比べる。

use std::collections::BTreeMap;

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
use super::review::{join, recorder};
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

fn pick(roll: &mut dyn FnMut(u32) -> u32, all: &[Obj]) -> Obj {
    all[roll(all.len() as u32) as usize]
}

type Values = BTreeMap<Obj, [u8; 5]>;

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
/// 人が本人として指したものと、人が採用した変更案の対象だけで、書いたときからの差だけが緩む。伝わった知識には印が付き、影響が
/// 「大」なら、尋ねる変更案が1件ずつできる
#[test]
fn kbp_9_only_the_person_loosens_in_any_history() {
    let dir = TempDir::new("visible");
    let counts = std::thread::scope(|scope| {
        let rounds = [0, 1, 2].map(|round| {
            let root = super::made(&dir, &round.to_string());
            scope.spawn(move || history(&root, &mut dice(round)))
        });
        rounds.map(|own| own.join().unwrap())
    });
    // 人が直に緩めた、採用で緩んだ、断られた、尋ねた、印が付いた
    let sums = [0, 1, 2, 3, 4].map(|at| counts.iter().map(|own| own[at]).sum::<usize>());
    assert!(sums.iter().all(|sum| *sum > 3), "{sums:?}");
}

fn history(root: &Path, roll: &mut impl FnMut(u32) -> u32) -> [usize; 5] {
    let store = patient(root);
    let reader = reader(root);
    join(&store);
    let report = obj(Kind::WmhReport, 1);
    reread(&store, 1, report, deny(&[]));
    let mut counts = [0; 5];
    for step in 0..45_u32 {
        let read = || values_of(&rows_of(&reader, VALUES));
        let (was, before) = (read(), revs(&reader));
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
        let asked =
            "SELECT count(*) || '' FROM proposals JOIN proposal_versions USING (id) WHERE restores";
        let marked = "SELECT count(*) || '' FROM review_marks WHERE kind = 'scope'";
        let (asks, marks) = (count(asked), count(marked));
        // 緩んでよいものと、直に、人が本人として指した知識
        let (mut may, mut itself, mut direct) = (Vec::new(), None, None);
        let open = "SELECT 'kbp:proposal/' || id || '@' || max(version) FROM proposals
                    JOIN proposal_versions USING (id) WHERE state = 'open' AND action = 'scope' GROUP BY id";
        let open: Vec<Obj> = rows_of(&reader, open)
            .iter()
            .filter_map(|own| Obj::parse(own))
            .collect();
        match step {
            _ if own.len() < 2 || step % 14 == 0 => {
                drop(applied(super::entry::put_on(
                    &store,
                    &[super::knowledge::to(report)],
                )));
            }
            _ if known.len() < 2 || step % 9 == 0 => {
                let basis = [pick(roll, &own), pick(roll, &own), report];
                let mut new = write("元", deny(&[]), &basis[roll(2) as usize..]);
                new.draft.impact =
                    Some([Impact::High, Impact::High, Impact::Normal][roll(3) as usize]);
                made(&store, &new);
            }
            _ => match roll(8) {
                0..3 => {
                    let (obj, to, agent) = (pick(roll, &own), any_scope(roll), roll(2) == 0);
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
                3 => drop(reread(&store, 1, report, any_scope(roll))),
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
                            let reasons = [Reason::ScopeNeedsPerson, Reason::NothingToLoosen];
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
                        Err(ChangeError::Refused(own)) => assert_eq!(own.reason, Reason::NoChange),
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
        let denied = |own: &Obj| (1..5).any(|at| is[own][at] < was[own][at]);
        let hit = |own: &&Obj| own.kind() == Kind::Knowledge && by_hand && !may.contains(own);
        let high = |own: &&Obj| {
            let sql = format!(
                "SELECT impact FROM knowledge_versions WHERE id = '{}'",
                own.id()
            );
            rows_of(&reader, &sql) == ["high"] && denied(own) && itself != Some(**own)
        };
        // 伝わった知識にだけ、印が付いている
        let own = direct.map(|own| own.id().to_string()).unwrap_or_default();
        let live = "SELECT knowledge FROM review_marks WHERE kind = 'scope' AND cleared IS NULL";
        let live = rows_of(&reader, live);
        let mut derived = moved.iter().filter(hit).filter(|obj| Some(**obj) != direct);
        assert!(
            derived.all(|own| live.contains(&own.id().to_string())),
            "{step}"
        );
        let sql = format!(
            "SELECT count(*) || '' FROM review_marks WHERE kind = 'scope' AND knowledge = '{own}'
             AND op_id = (SELECT op_id FROM operations ORDER BY rowid DESC LIMIT 1)"
        );
        assert_eq!(count(&sql), 0, "{step}");
        let wanted = moved.iter().filter(hit).filter(high).count();
        assert_eq!(count(asked) - asks, wanted, "{step}");
        counts[3] += wanted;
        counts[4] += count(marked) - marks;
    }
    counts
}
