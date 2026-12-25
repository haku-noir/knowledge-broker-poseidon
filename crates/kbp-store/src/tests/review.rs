//! 代理の記録を取り消す試験。戻した後の中身を、採用ごとに、変わった所の前と後を別に控えたものと比べる。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU32, Ordering};

use kbp_rules::actors::{ActorKind, Claim, Name};
use kbp_rules::change::{Operation, State};
use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::{Draft, Proof, Relation, Work};
use kbp_rules::matching::Axis;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::{Action, Edit, Proposal};
use kbp_rules::reason::Reason;
use kbp_rules::review::{Act, Asked, Left, review as decide_review};
use kbp_rules::setup::{NewActor, add};
use kbp_rules::visibility::{Reader, Scope};
use serde_json::json;

use super::change::{applied, fresh, owner, request};
use super::examples::{check_adopted, check_marked, holding};
use super::knowledge::{evidence, made, prove, talk, write};
use super::proposal::{added, decide, draft_of, propose, stopped_anywhere, whole, write_plan};
use super::scopes::{deny, dice, loosen, now, obj, reread, rows, rows_of, tighten};
use super::*;
use crate::{ChangeError, Done, Found, Reply};

/// 代わりに記録するエージェント
pub fn recorder() -> Claim {
    Claim::Name(Name::new("架空の記録係").unwrap())
}

/// 代わりに記録するエージェントを足す
pub fn join(store: &Store) {
    let own = request(Operation::ActorAdd, Some(owner()));
    let new = NewActor::Name(Name::new("架空の記録係").unwrap(), ActorKind::Agent);
    applied(store.change(&own, &json!({}), |now| {
        add(&mut fresh, &own, &now.actors, &now.caller, &new)
    }));
}

/// 持ち主の判断を、代わりに記録する
pub fn record(store: &Store, own: Obj, to: State) -> Result<Done, ChangeError> {
    decide(store, own, to, fresh(), Some(recorder()))
}

/// 持ち主の判断として、代わりに採用する
pub fn record_at(store: &Store, own: Obj, op: Ulid) -> Result<Done, ChangeError> {
    decide(store, own, State::Accepted, op, Some(recorder()))
}

/// 持ち主が、本人として確かめる
pub fn review(store: &Store, all: &[(Ulid, Act)], op: Ulid) -> Result<Done, ChangeError> {
    let mut own = request(Operation::Review, Some(owner()));
    (own.op, own.given.reader_arg) = (op, Some(Reader::Human));
    store.change(&own, &json!({}), |now| -> Result<_, ChangeError> {
        let all = all.iter().map(|(record, act)| {
            let reason = "甲の話、乙の話".into();
            let (record, act) = (*record, *act);
            let asked = Asked {
                record,
                act,
                reason,
            };
            Ok((asked, now.recorded(record)?))
        });
        let all = all.collect::<Result<Vec<_>, StoreError>>()?;
        let (ids, edges) = (&mut fresh, now.edges()?);
        let (actors, caller) = (&now.actors, &now.caller);
        Ok(decide_review(
            ids,
            &own,
            actors,
            caller,
            &all,
            &edges,
            talk(),
        )?)
    })
}

/// 変更案の、最後の判断の番号
fn last_record(store: &Store, own: Obj) -> Ulid {
    let sql = format!(
        "SELECT id FROM decisions WHERE proposal = '{}' ORDER BY rowid DESC",
        own.id()
    );
    Ulid::parse(&rows(store, &sql)[0]).unwrap()
}

/// 変更案の、最後の代理の記録を取り消す
pub fn cancel(store: &Store, own: Obj, op: Ulid) -> Result<Done, ChangeError> {
    review(store, &[(last_record(store, own), Act::Cancel)], op)
}

/// 知識ごとの、比べる部分。根拠は参照と役割、関係は種類と相手を名前にする。本文と抜粋は、採用ごとに違う文章なので、値が同じ
/// なら同じもの。関係には文章がないので、写した元のIDを値に入れて見分ける。辞書の語は、どの知識のものでもないので、IDを0とする
type Parts = BTreeMap<(Ulid, String), String>;

fn parts(store: &Store) -> Parts {
    let sql = "WITH RECURSIVE root(id, first) AS (
                 SELECT id, id FROM relations WHERE copied_from IS NULL
                 UNION ALL SELECT r.id, first FROM relations AS r JOIN root ON copied_from = root.id)
               SELECT id || '|state|' || state || ifnull(replaced_by, '') FROM knowledge
               UNION ALL SELECT knowledge || '|e ' || ref || ' ' || role || '|' || concat_ws(' ', depth,
                 (SELECT body FROM texts WHERE id = excerpt), (SELECT body FROM texts WHERE id = note))
                 FROM evidence WHERE cancelled IS NULL
               UNION ALL SELECT knowledge || '|r ' || kind || ' ' || other || '|' || version || first
                 FROM relations JOIN root USING (id) WHERE removed IS NULL
               UNION ALL SELECT knowledge || '|x ' || e.id || '|' || field || body
                 FROM examples AS e JOIN texts USING (id) WHERE removed IS NULL
               UNION ALL SELECT '00000000000000000000000000|w ' || concat_ws(' ', w.proposal, w.version, w.n)
                   || '|' || ifnull(p.work, b.body) || '=' || t.body
                 FROM topic_words AS w JOIN proposal_texts AS p
                   ON (p.id, p.version, p.field, p.n) = (w.proposal, w.version, 'synonym', w.n)
                 LEFT JOIN proposal_texts AS a
                   ON (a.id, a.version, a.field, a.n) = (p.id, p.version, 'topic', p.topic)
                 LEFT JOIN texts AS b ON b.id = a.body
                 JOIN texts AS t ON t.id = p.body WHERE removed IS NULL
               UNION ALL SELECT '00000000000000000000000000|k ' || work || n || '|' || work || '=' || word
                 FROM work_words WHERE removed IS NULL";
    // 何度も呼ぶので、一度だけ開く
    let read = store.view(&Reader::Human, |view| {
        let split = |own: String| {
            let own: Vec<_> = own.splitn(3, '|').map(String::from).collect();
            let [id, name, value] = own.try_into().unwrap();
            ((Ulid::parse(&id).unwrap(), name), value)
        };
        let mut all: Parts = rows_of(view.tx, sql).into_iter().map(split).collect();
        for id in rows_of(view.tx, "SELECT id FROM knowledge") {
            let id = Ulid::parse(&id).unwrap();
            let Found::Shown(known) = view.knowledge(id, None)? else {
                panic!("開けない");
            };
            let basis = view.basis(known.obj)?;
            let body = format!("{:?} {:?} {basis:?}", known.own, known.by);
            all.insert((id, "body".into()), body);
        }
        Ok(all)
    });
    read.unwrap()
}

/// 変わった部分の、前と後
type Moves = BTreeMap<(Ulid, String), [Option<String>; 2]>;

fn moves(before: &Parts, after: &Parts) -> Moves {
    let keys: BTreeSet<_> = before.keys().chain(after.keys()).cloned().collect();
    let both = keys.into_iter().map(|key| {
        let both = [before, after].map(|own| own.get(&key).cloned());
        (key, both)
    });
    both.filter(|own| own.1[0] != own.1[1]).collect()
}

/// 採用の控え
struct Past {
    /// 代理の記録で、まだ確かめていないなら、番号
    record: Option<Ulid>,
    plan: Ulid,
    action: Action,
    /// `words` では0
    knowledge: Ulid,
    /// 採用の前の版
    before: Option<Obj>,
    moves: Moves,
    undone: bool,
}

impl Past {
    /// この採用で足した、辞書の語か
    fn taught(&self, name: &str) -> bool {
        name.starts_with(&format!("w {} ", self.plan))
    }
}

/// 変えた所だけを、`at` 番目の採用の前に戻した姿。作った知識は消えないので、置き換えの関係を外して、廃止にする。外した語は、足した
/// 採用が取り消されていれば、戻らない
fn reversed(now: &Parts, past: &[Past], at: usize) -> Parts {
    let (mut all, own) = (now.clone(), &past[at]);
    for (key, [before, _]) in &own.moves {
        let made = own.action == Action::New && key.0 == own.knowledge;
        match before {
            Some(_) if past.iter().any(|one| one.undone && one.taught(&key.1)) => {}
            Some(before) => drop(all.insert(key.clone(), before.clone())),
            None if made && key.1 == "state" => drop(all.insert(key.clone(), "retired".into())),
            None if made && !key.1.starts_with("r supersedes") => {}
            None => drop(all.remove(key)),
        }
    }
    all
}

/// 使っている対象の語。試験の変更案には、語が一つだけある
fn used(now: &Parts, topic: &str) -> bool {
    let named = format!("topics: [\"{topic}\"]");
    let mut all = now.iter().filter(|own| own.0.1 == "body");
    all.any(|(key, own)| own.contains(&named) && now[&(key.0, "state".into())] == "current")
}

/// `at` 番目の採用が外した同義語で、戻るもののどれかが、今は、ほかの使っている対象の語に結ばれているか
fn taken(now: &Parts, past: &[Past], at: usize) -> bool {
    let after = reversed(now, past, at);
    let words = |all: &Parts| -> Vec<(String, String)> {
        let all = all.iter().filter(|own| own.0.1.starts_with("w "));
        let all = all.map(|own| own.1.split_once('=').unwrap());
        all.map(|own| (own.0.into(), own.1.into())).collect()
    };
    let back = after.iter().filter(|own| !now.contains_key(own.0));
    let back: Parts = back.map(|own| (own.0.clone(), own.1.clone())).collect();
    let (held, work) = (words(&after), |own: &str| own.is_ascii());
    words(&back).iter().filter(|own| !work(&own.0)).any(|own| {
        let mut others = held.iter().filter(|one| one.1 == own.1 && one.0 != own.0);
        others.any(|one| used(now, &one.0))
    })
}

/// 前提、一般化、置き換えのどれかが、循環しているか。置き換えには、置き換え先も入れる。矢の先のないものを、順に外す
fn looped(own: &Parts) -> bool {
    let id = |own: &str| Ulid::parse(own).unwrap();
    ["premise", "general", "supersedes"].iter().any(|kind| {
        let edges = own.iter().filter_map(|((of, name), value)| {
            if let Some(to) = name.strip_prefix(&format!("r {kind} ")) {
                return Some((*of, id(to)));
            }
            let next = value.trim_start_matches(|own: char| own.is_ascii_lowercase());
            let next = Some(next).filter(|own| *kind == "supersedes" && !own.is_empty());
            next.filter(|_| name == "state").map(|own| (id(own), *of))
        });
        let mut left: Vec<_> = edges.collect();
        loop {
            let from: BTreeSet<_> = left.iter().map(|own| own.0).collect();
            let size = left.len();
            left.retain(|own| from.contains(&own.1));
            if left.len() == size {
                return size > 0;
            }
        }
    })
}

/// 控えから決めた、`at` 番目の採用を戻せるか：変えた所が、どれも、採用の直後のままか
fn free(now: &Parts, all: &[Past], at: usize) -> bool {
    let own = &all[at];
    let words = own.action == Action::Words;
    // 足した同義語が、もうほかで外されていても、改訂と新規は戻せる
    let mut kept = own.moves.iter().filter(|own| words || own.0.0 != NOTHING);
    if kept.any(|(key, both)| now.get(key) != both[1].as_ref()) || words && taken(now, all, at) {
        return false;
    }
    // 作った知識は、後から採用された変更が、一つもないとき
    let later = all[at + 1..].iter().filter(|own| !own.undone);
    let mut later = later.flat_map(|own| own.moves.keys());
    if own.action == Action::New && later.any(|key| key.0 == own.knowledge) {
        return false;
    }
    let writes = matches!(own.action, Action::New | Action::Revise);
    let current = || now[&(own.knowledge, "state".into())] == "current";
    (!writes || current()) && !looped(&reversed(now, all, at))
}

/// 知識のない所の、`Parts` の鍵
const NOTHING: Ulid = Ulid::from_bits(0);

/// 照合例が外れるので断った数
static REFUSED: AtomicU32 = AtomicU32::new(0);

/// 無作為の変更案。断られるものは `None`
fn random(store: &Store, roll: &mut dyn FnMut(u32) -> u32, now: &Parts, n: usize) -> Option<Obj> {
    let mark = format!("印{n}の");
    let mut states = now.iter().filter(|own| own.0.1 == "state");
    let version = |id: Ulid| {
        let sql = format!("SELECT max(version) || '' FROM knowledge_versions WHERE id = '{id}'");
        let version = rows(store, &sql)[0].parse().unwrap();
        Obj::new(Kind::Knowledge, id, Some(version)).unwrap()
    };
    let current = states.clone().filter(|own| own.1 == "current");
    let current: Vec<Obj> = current.map(|own| version(own.0.0)).collect();
    let all: Vec<Obj> = states.by_ref().map(|own| version(own.0.0)).collect();
    let mut pick = |all: &[Obj]| all.get(roll(all.len().max(1) as u32) as usize).copied();
    let (target, any, other) = (pick(&current), pick(&all), pick(&all).unwrap());
    let next = pick(&current).filter(|own| Some(*own) != target);
    let entries = "SELECT 'kbp:entry/' || id FROM entries ORDER BY id";
    let entries: Vec<Obj> = rows(store, entries)
        .iter()
        .filter_map(|own| Obj::parse(own))
        .collect();
    let basis = pick(&entries)
        .into_iter()
        .filter(|_| roll(2) == 0)
        .collect::<Vec<_>>();
    let role = [Proof::Case, Proof::Counter][roll(2) as usize];
    let proof = evidence(obj(Kind::WmhReport, 1 + u128::from(roll(3))), &mark, role);
    let proofs = Vec::from_iter((roll(3) > 0).then_some(proof));

    let action = [
        Action::New,
        Action::Revise,
        Action::Link,
        Action::Link,
        Action::Retire,
        Action::Words,
    ];
    let action = action[roll(6) as usize];
    let target = if action == Action::Link { any } else { target };
    let target = target.filter(|_| ![Action::New, Action::Words].contains(&action));
    let mut own = draft_of(&mark, target, &basis, &proofs);
    own.action = action;
    if [Action::New, Action::Revise].contains(&action) {
        // 同じ同義語を、いくつもの採用が足す。まれに、ほかの語と重なって断られる
        let topic = roll(2);
        let of = if roll(12) == 0 { 1 - topic } else { topic };
        let words = [0, 1, 2].map(|own| format!("別名{of}-{own}"));
        let words: Vec<&str> = words.iter().map(|own| &**own).collect();
        own.draft.topics = vec![format!("共通{topic}")];
        own.words = added(&own.draft.topics[0], &words[roll(3) as usize..]);
    }
    match action {
        Action::New => {
            let old = current.into_iter().filter(|_| roll(3) == 0).take(2);
            own.replaces = old.collect();
        }
        Action::Retire => {
            (own.draft, own.basis, own.evidence) = (Draft::default(), vec![], vec![]);
            own.replaced_by = next.filter(|_| roll(2) == 0);
        }
        Action::Scope => unreachable!(),
        Action::Words => {
            (own.draft, own.evidence, own.show, own.hide) = Default::default();
            let held = |start: &str| -> Vec<&str> {
                let all = now.iter().filter(|own| own.0.1.starts_with(start));
                all.map(|own| &**own.1).collect()
            };
            let mut edit = |of: &str, add: Option<&str>, cut: Option<&str>| {
                let to = Work::from_name(of).map_or_else(|| Axis::Topic(of.into()), Axis::Work);
                let [add, cut] = [add, cut].map(|own| own.map(String::from).into_iter().collect());
                own.edits.push(Edit { to, add, cut });
            };
            // 今ある語を外し、時々、ほかの語へ付け替える
            let all = held("w ");
            if let Some(own) = all.get(roll(all.len() as u32 + 1) as usize) {
                let (of, word) = own.split_once('=').unwrap();
                edit(of, None, Some(word));
                if roll(2) == 0 {
                    edit(&format!("共通{}", roll(2)), Some(word), None);
                }
            }
            match roll(4) {
                0 => edit(
                    ["fix", "test"][roll(2) as usize],
                    Some(&format!("別名{}", roll(2))),
                    None,
                ),
                1 => {
                    let all = held("k ");
                    let (of, word) = all[roll(all.len() as u32) as usize]
                        .split_once('=')
                        .unwrap();
                    edit(of, None, Some(word));
                }
                2 => edit(
                    &format!("共通{}", roll(2)),
                    Some(&format!("別名{}-1", roll(2))),
                    None,
                ),
                _ => {}
            }
        }
        Action::Revise | Action::Link => {
            if action == Action::Link {
                (own.draft, own.basis) = (Draft::default(), vec![]);
            }
            let id = target?.id();
            let first = |roll: &mut dyn FnMut(u32) -> u32, table: &str, rest: &str| {
                let sql = format!("SELECT id FROM {table} WHERE knowledge = '{id}' AND {rest}");
                let all = rows(store, &sql);
                let own = all.get(roll(all.len() as u32 + 1) as usize)?;
                Ulid::parse(own)
            };
            let cut = first(roll, "evidence", "cancelled IS NULL");
            own.cancel = cut.map(|own| (own, "誤り".into())).into_iter().collect();
            let cut = first(
                roll,
                "relations",
                "removed IS NULL AND kind <> 'supersedes'",
            );
            own.remove = cut.into_iter().collect();
            let kind = [Relation::Premise, Relation::General, Relation::Conflict];
            let tie = (roll(3) > 0).then(|| (kind[roll(3) as usize], other));
            own.relations = tie.into_iter().collect();
            if action == Action::Link {
                let cut = first(roll, "examples", "removed IS NULL");
                own.forget = cut.into_iter().collect();
                let topic = roll(2);
                own.show = Vec::from_iter((roll(3) == 0).then(|| format!("{mark}共通{topic}")));
                own.hide = Vec::from_iter((roll(3) == 0).then(|| format!("{mark}別名{topic}-1")));
            }
        }
    }
    match propose(store, &own, None) {
        Ok(done) => Some(applied(Ok(done)).items[0].obj),
        // 出すときに試した結果と、当てた後に試した結果は同じ。断れば、何も変わらない
        Err(ChangeError::Refused(refused)) if refused.reason == Reason::ExamplesFall => {
            let own = applied(write_plan(store, &own, None, false)).items[0].obj;
            let was = super::change::dump(store);
            let done = decide(store, own, State::Accepted, fresh(), None).unwrap_err();
            let same = matches!(done, ChangeError::Refused(own) if own.reason == refused.reason);
            assert!(same && super::change::dump(store) == was);
            REFUSED.fetch_add(1, Ordering::Relaxed);
            None
        }
        Err(ChangeError::Refused(_)) => None,
        other => panic!("{other:?}"),
    }
}

/// 写しが残ったか、戻せないと知らせた知識。`words` では、知識がない
fn told(reply: &Reply) -> BTreeSet<Ulid> {
    let known = reply.left.iter().map(|own| own.0);
    let known = known.filter(|own| own.kind() == Kind::Knowledge);
    known.map(|own| own.id()).collect()
}

/// 控えと文章から決めた、写しが残ったと知らせるはずの知識。`found` は、`at` 番目の採用を取り消した後の姿。同じ文章の根拠は、
/// 写したもの
fn copied(found: &Parts, all: &[Past], at: usize) -> BTreeSet<Ulid> {
    let (own, of) = (&all[at], all[at].knowledge);
    let proofs = |own: &'_ Past, side: usize| -> BTreeSet<String> {
        let all = own.moves.iter().filter(|own| own.0.1.starts_with("e "));
        all.filter_map(|own| own.1[side].clone()).collect()
    };
    // 新規の根拠は、置き換えた知識から写したもので、取り消さない
    let gone = |own: &&Past| own.action != Action::New;
    let before = all.iter().filter(|own| own.undone).filter(gone);
    let before: BTreeSet<String> = before.flat_map(|own| proofs(own, 1)).collect();
    let now = Some(own)
        .filter(gone)
        .map(|own| proofs(own, 1))
        .unwrap_or_default();
    let back = proofs(own, 0);
    let live = found.iter().filter(|((id, name), value)| {
        let ours = match own.action {
            Action::Retire => true,
            _ => back.contains(*value),
        };
        let left = if *id == of {
            ours && before.contains(*value)
        } else {
            now.contains(*value)
        };
        left && name.starts_with("e ") && found[&(*id, "state".into())] != "retired"
    });
    live.map(|own| own.0.0).collect()
}

/// 取り消し、控えと比べる。戻したら真。戻せない訳を `met` に足す
fn undo(
    store: &Store,
    all: &mut [Past],
    at: usize,
    met: &mut BTreeMap<Left, u32>,
    why: &str,
) -> bool {
    let record = all[at].record.take().unwrap();
    let (was, held) = (parts(store), holding(store));
    let op = fresh();
    let reply = applied(review(store, &[(record, Act::Cancel)], op));
    let lefts = reply.left.iter().flat_map(|own| &own.1);
    lefts
        .clone()
        .for_each(|own| *met.entry(*own).or_default() += 1);
    let expected = free(&was, all, at);
    // 残ったものを知らせた知識にだけ、判断した版をきっかけにした印が付く
    let plan = reply.items[0].obj;
    let marked = "SELECT knowledge FROM review_marks WHERE kind = 'manual'";
    let marked = format!("{marked} AND op_id = '{op}' AND ' ' || cause || ' ' GLOB '* {plan} *'");
    check_marked(store, &held, &holding(store), why);
    let marked = rows(store, &marked);
    let marked: BTreeSet<_> = marked.iter().filter_map(|own| Ulid::parse(own)).collect();
    assert_eq!(told(&reply), marked, "{why}");
    let done = lefts.clone().all(|own| *own == Left::Copies);
    assert_eq!(
        done, expected,
        "{why}: {:?} {:?}",
        all[at].action, reply.left
    );
    let found = parts(store);
    let state = if done {
        State::Returned
    } else {
        State::Accepted
    };
    assert_eq!(reply.items[0].state, Some(state), "{why}");
    if !done {
        assert!(found == was, "{why}");
        return false;
    }
    let own = &all[at];
    let action = own.action;
    let restored = reply.items.iter().find_map(|own| own.restored_from);
    assert_eq!(
        restored,
        own.before.filter(|_| action == Action::Revise),
        "{why}"
    );
    assert!(!looped(&found), "{why}");
    assert_eq!(told(&reply), copied(&found, all, at), "{why}");
    let expected = reversed(&was, all, at);
    let own = &mut all[at];
    // 変えた所だけが戻り、ほかの採用の変更は、そのまま残る（KBP-32）
    assert_eq!(moves(&expected, &found), Moves::new(), "{why}: {action:?}");
    own.undone = true;
    true
}

/// KBP-32。採用の間にほかの採用を挟み、代理の記録を、終わりに新しい方から取り消す。初めの組では、代理だけを重ねるので、すべてが
/// 戻る。戻せるのは、変えた所が採用の直後のままのときだけで、戻すと、変えた所だけが採用の前と同じになる
#[test]
fn kbp_32_other_adoptions_survive_cancelling_from_the_newest() {
    histories([0, 3, 6]);
}

/// 同じく、古い方から取り消す
#[test]
fn kbp_32_other_adoptions_survive_cancelling_from_the_oldest() {
    histories([1, 4, 7]);
}

/// 同じく、無作為な順に取り消す
#[test]
fn kbp_32_other_adoptions_survive_cancelling_in_any_order() {
    histories([2, 5, 8]);
}

fn histories(rounds: [u32; 3]) {
    let dir = &TempDir::new(&format!("review-{}", rounds[0]));
    let counts = std::thread::scope(|scope| {
        let rounds = rounds.map(|round| scope.spawn(move || history(dir, round)));
        rounds.map(|own| own.join().unwrap())
    });
    let (mut met, mut undone) = (BTreeMap::new(), BTreeMap::new());
    for (left, done) in counts {
        left.into_iter()
            .for_each(|own| *met.entry(own.0).or_insert(0) += own.1);
        done.into_iter()
            .for_each(|own| *undone.entry(own.0).or_insert(0) += own.1);
    }
    // 戻したものも、戻せなかったものもある。まれな訳は、`kbp-rules` と実際のコマンドの試験で確かめる
    let [done, left]: [u32; 2] = [undone.values().sum(), met.values().sum()];
    let refused = REFUSED.load(Ordering::Relaxed);
    assert!(
        done > 10 && left > 0 && refused > 0,
        "{undone:?} {met:?} {refused}"
    );
}

/// 採用し、控える
fn past(store: &Store, was: &Parts, own: Obj, proxy: bool, why: &str) -> Past {
    let (by, held) = (proxy.then(recorder), holding(store));
    applied(decide(store, own, State::Accepted, fresh(), by));
    let id = last_record(store, own);
    let sql = format!(
        "SELECT action || ' ' || ifnull('kbp:knowledge/' || knowledge || '@' || ifnull(before, made), '')
         FROM decisions JOIN proposals ON proposals.id = proposal WHERE decisions.id = '{id}'"
    );
    let row = rows(store, &sql).remove(0);
    let (action, before) = row.split_once(' ').unwrap();
    let before = Obj::parse(before);
    check_adopted(store, &held, why);
    Past {
        record: proxy.then_some(id),
        plan: own.id(),
        action: Action::from_name(action).unwrap(),
        knowledge: before.map_or(NOTHING, |own| own.id()),
        before,
        moves: moves(was, &parts(store)),
        undone: false,
    }
}

/// 戻せるものも、戻せないものも、照合例で断るものも、どの順でも出る種
const SEED: u32 = 90;

fn history(dir: &TempDir, round: u32) -> (BTreeMap<Left, u32>, BTreeMap<Action, u32>) {
    let root = super::made(dir, &format!("history-{round}"));
    let (store, reader) = (patient(&root), super::reader(&root));
    join(&store);
    for at in 1..4 {
        reread(&store, 1, obj(Kind::WmhReport, at), deny(&[]));
    }
    for _ in 0..3 {
        made(&store, &write("元", deny(&[]), &[]));
        applied(super::entry::put_on(&store, &[]));
    }
    let (start, mut roll) = (parts(&store), dice(SEED + round));
    let (mut all, mut met): (Vec<Past>, _) = (vec![], BTreeMap::new());
    let mut undone: BTreeMap<Action, u32> = BTreeMap::new();
    // 初めの三つの組では、代理だけを、間を挟まずに重ねる
    let pure = round < 3;
    for step in 0..if pure { 14 } else { 20 } {
        let why = format!("{round}-{step}");
        let open: Vec<_> = (0..all.len())
            .filter(|at| all[*at].record.is_some())
            .collect();
        if !pure && !open.is_empty() && roll(4) == 0 {
            let at = open[roll(open.len() as u32) as usize];
            let action = all[at].action;
            if undo(&store, &mut all, at, &mut met, &why) {
                *undone.entry(action).or_default() += 1;
            }
            continue;
        }
        // 印は、戻せるかに関わらない
        if roll(4) == 0 {
            super::mark::any(&store, &mut roll);
        }
        let was = parts(&store);
        let Some(own) = random(&store, &mut roll, &was, step) else {
            continue;
        };
        let proxy = pure || roll(3) > 0;
        all.push(past(&store, &was, own, proxy, &why));
        super::restore::check_entries(&store, &why);
        super::mark::check(&store, &why);
        super::visible::check(&reader, &why);
    }
    // 新規が足した同義語を、`words` で外す。古い方から取り消せば、足した採用を先に取り消すことになる
    let mut own = draft_of("末", None, &[], &[]);
    own.draft.topics = vec!["末の語".into()];
    own.words = added("末の語", &["末の別名"]);
    let mut cut = own.clone();
    (cut.draft, cut.words, cut.show, cut.hide) = Default::default();
    cut.action = Action::Words;
    let (to, add) = (Axis::Topic("末の語".into()), vec![]);
    let words = vec!["末の別名".into()];
    cut.edits = vec![Edit {
        to,
        add,
        cut: words,
    }];
    for own in [own, cut] {
        let was = parts(&store);
        let own = applied(propose(&store, &own, None)).items[0].obj;
        all.push(past(&store, &was, own, true, "末"));
    }
    let last = all.len() - 2;
    super::restore::check_words(&store, "取り消す前");
    let mut open: Vec<_> = (0..all.len())
        .filter(|at| all[*at].record.is_some())
        .collect();
    match round % 3 {
        0 => open.reverse(),
        1 => {}
        _ => open.sort_by_key(|_| roll(100)),
    }
    for at in open {
        let (why, action) = (format!("{round} 終わり {at}"), all[at].action);
        let done = undo(&store, &mut all, at, &mut met, &why);
        // 代理だけを重ねたものは、新しい方から取り消せば、すべて戻る
        assert!(done || !(pure && round == 0) && at < last, "{why}");
        *undone.entry(action).or_default() += u32::from(done);
        super::restore::check_words(&store, &why);
        super::restore::check_entries(&store, &why);
        super::mark::check(&store, &why);
        super::visible::check(&reader, &why);
    }
    if pure && round == 0 {
        let now = parts(&store).into_iter();
        let now: Parts = now.filter(|own| start.contains_key(&own.0)).collect();
        assert!(now == start);
    }
    (met, undone)
}

fn only(reply: &Reply) -> Vec<Left> {
    reply.left.iter().flat_map(|own| own.1.clone()).collect()
}

/// KBP-8、10。戻した版の値は、前の版の今の値で、取り消した版の値も、本文の元の今の値も合わせない。前の版が後から厳しくなれば
/// 伝わる。写した抜粋と補足は、元の文章と同じ値を持ち、元が厳しくなれば伝わる
#[test]
fn kbp_8_a_restored_version_is_as_strict_as_the_one_before() {
    let dir = TempDir::new("review-values");
    let root = super::made(&dir, "root");
    let store = patient(&root);
    join(&store);
    let [report, proof, other] = [1, 2, 3].map(|at| obj(Kind::WmhReport, at));
    for own in [report, proof] {
        reread(&store, 1, own, deny(&[]));
    }
    reread(&store, 1, other, deny(&["agy"]));
    let k = made(&store, &write("元", deny(&[]), &[report]));
    applied(prove(&store, k, &[evidence(proof, "古い", Proof::Case)]));
    let texts = |state: &str| -> Vec<Obj> {
        let sql = format!(
            "SELECT own FROM (SELECT excerpt_own AS own, id FROM evidence WHERE cancelled {state}
             UNION ALL SELECT note_own, id FROM evidence WHERE cancelled {state}) ORDER BY id, own"
        );
        rows(&store, &sql)
            .iter()
            .map(|own| Obj::parse(own).unwrap())
            .collect()
    };
    let note = texts("IS NULL")[1];
    applied(super::scopes::change(
        &store,
        fresh(),
        tighten([(note, deny(&["x"]))]),
    ));
    // 元の報告に合わせて厳しくなった後、人が、第1版だけを緩める
    reread(&store, 1, report, deny(&["codex"]));
    loosen(&root, k, &deny(&[]));

    let mut own = draft_of("次", Some(k), &[other], &[]);
    let held = rows(&store, "SELECT id FROM evidence").remove(0);
    own.cancel = vec![(Ulid::parse(&held).unwrap(), "誤り".into())];
    let own = applied(propose(&store, &own, None)).items[0].obj;
    let two = applied(record(&store, own, State::Accepted)).items[1].obj;
    let ai = |own: Obj| now(&store, own).unwrap().ai;
    assert_eq!(ai(two), deny(&["agy"]).ai);
    let was = texts("IS NOT NULL").map_values(&store);
    let reply = applied(cancel(&store, own, fresh()));
    assert_eq!(only(&reply), []);
    let three = reply.items[1].obj;
    assert_eq!(
        (three.part(), reply.items[1].restored_from),
        (Some(3), Some(k))
    );
    assert_eq!(now(&store, three), Some(deny(&[])));
    let copies = texts("IS NULL");
    assert_eq!(copies.map_values(&store), was);
    assert!(was.iter().any(|own| own.ai == deny(&["x"]).ai));

    reread(&store, 1, proof, deny(&["codex"]));
    let codex = |own: Vec<Scope>| {
        own.iter()
            .filter(|own| own.ai == deny(&["codex"]).ai)
            .count()
    };
    assert_eq!(codex(copies.map_values(&store)), 1);
    applied(super::scopes::change(
        &store,
        fresh(),
        tighten([(k, deny(&["codex"]))]),
    ));
    assert_eq!(ai(three), deny(&["codex"]).ai);
    assert_eq!(ai(two), deny(&["agy", "codex"]).ai);
}

trait Values {
    fn map_values(&self, store: &Store) -> Vec<Scope>;
}

impl Values for Vec<Obj> {
    fn map_values(&self, store: &Store) -> Vec<Scope> {
        self.iter().map(|own| now(store, *own).unwrap()).collect()
    }
}

/// 根拠か関係を、足すか外す変更案を、代理が採用する。`edit` は、変更案を直す
fn linked(store: &Store, of: Obj, edit: impl FnOnce(&mut Proposal)) -> Obj {
    let mut own = draft_of("変更", Some(of), &[], &[]);
    (own.action, own.draft) = (Action::Link, Draft::default());
    edit(&mut own);
    adopted(store, &own)
}

fn adopted(store: &Store, own: &Proposal) -> Obj {
    let own = applied(propose(store, own, None)).items[0].obj;
    applied(record(store, own, State::Accepted));
    own
}

/// 今ある根拠か関係の、最後に足したもの
fn newest(store: &Store, table: &str, of: Obj) -> Ulid {
    let end = if table == "evidence" {
        "cancelled"
    } else {
        "removed"
    };
    let id = of.id();
    let sql = format!("SELECT id FROM {table} WHERE knowledge = '{id}' AND {end} IS NULL");
    Ulid::parse(rows(store, &sql).last().unwrap()).unwrap()
}

/// 初めの姿を写し、`all` を、すべての順で、1件ずつ取り消す。`check` は、順、それぞれの返事、終わりの領域を受け取る
fn in_every_order(
    dir: &TempDir,
    base: &Path,
    all: &[Obj],
    check: impl Fn(&str, Vec<Reply>, &Store) + Sync,
) {
    let mut orders: Vec<Vec<usize>> = vec![vec![]];
    for _ in all {
        orders = orders
            .iter()
            .flat_map(|own| {
                let left = (0..all.len()).filter(|at| !own.contains(at));
                left.map(|at| [&own[..], &[at]].concat())
            })
            .collect();
    }
    std::thread::scope(|scope| {
        for order in &orders {
            let (why, check) = (format!("{order:?}"), &check);
            scope.spawn(move || {
                let name = order.iter().map(ToString::to_string).collect::<Vec<_>>();
                let root = dir.join(format!("{}-{}", all[0].id(), name.concat()));
                copy_to(base, &root);
                let store = patient(&root);
                let replies = order.iter().map(|at| {
                    let done = applied(cancel(&store, all[*at], fresh()));
                    assert!(!looped(&parts(&store)), "{why}");
                    done
                });
                let replies = replies.collect();
                check(&why, replies, &store);
            });
        }
    });
}

/// KBP-16。続けて取り消すと循環ができる組を、どの順で1件ずつ取り消しても、循環しない。循環する所は戻さず、そう知らせる
#[test]
fn kbp_16_no_order_of_cancelling_makes_a_loop() {
    let dir = TempDir::new("review-loops");
    let tie = |to: Obj| vec![(Relation::Premise, to)];
    let base = |name: &str| {
        let root = super::made(&dir, name);
        let store = patient(&root);
        join(&store);
        (root, store)
    };
    let new = |store: &Store| made(store, &write("元", deny(&[]), &[]));
    let untie = |store: &Store, of: Obj| {
        let held = newest(store, "relations", of);
        linked(store, of, |own| own.remove = vec![held])
    };
    let loops = |replies: &[Reply]| {
        replies
            .iter()
            .filter(|own| only(own).contains(&Left::Cycle))
            .count()
    };

    // 作った知識Gの前提（G→B）は、Gの採用を取り消しても残る。外したB→AとA→Gを両方戻すと、循環する
    let (root, store) = base("made");
    let [a, b] = [(); 2].map(|()| new(&store));
    linked(&store, b, |own| own.relations = tie(a));
    let one = untie(&store, b);
    let mut own = draft_of("作る", None, &[], &[]);
    own.relations = tie(b);
    let two = adopted(&store, &own);
    let g = rows(&store, "SELECT max(id) FROM knowledge").remove(0);
    let g = Obj::new(Kind::Knowledge, Ulid::parse(&g).unwrap(), Some(1)).unwrap();
    linked(&store, a, |own| own.relations = tie(g));
    let three = untie(&store, a);
    in_every_order(&dir, &root, &[one, two, three], |why, replies, _| {
        assert_eq!(loops(&replies), 1, "{why}");
    });

    // Aは、前提をCからBに替えた。その採用は、C→Aが後から足されたので戻せない。残ったA→Bと、戻すB→Dが、D→Aと循環する
    let (root, store) = base("kept");
    let [a, b, c, d] = [(); 4].map(|()| new(&store));
    linked(&store, a, |own| own.relations = tie(c));
    let held = newest(&store, "relations", a);
    let one = linked(&store, a, |own| {
        (own.remove, own.relations) = (vec![held], tie(b))
    });
    linked(&store, c, |own| own.relations = tie(a));
    linked(&store, b, |own| own.relations = tie(d));
    let two = untie(&store, b);
    linked(&store, d, |own| own.relations = tie(a));
    in_every_order(&dir, &root, &[one, two], |why, replies, _| {
        assert_eq!(loops(&replies), 2, "{why}");
    });
}

/// 根拠の追加と、統合した先で写しを外した採用か、写しを持つ知識の廃止を、どの順で取り消しても、終わりに写しが残っていれば、その
/// 知識を知らせている
#[test]
fn a_copy_left_at_the_end_is_told_in_any_order() {
    let dir = TempDir::new("review-copies");
    for retires in [false, true] {
        let root = super::made(&dir, &format!("base-{retires}"));
        let store = patient(&root);
        join(&store);
        let report = obj(Kind::WmhReport, 1);
        reread(&store, 1, report, deny(&[]));
        let old = made(&store, &write("元", deny(&[]), &[]));
        let proofs = vec![evidence(report, "目印", Proof::Case)];
        let one = linked(&store, old, |own| own.evidence = proofs);
        let mut own = draft_of("統合", None, &[], &[]);
        own.replaces = vec![old];
        let own = applied(propose(&store, &own, None)).items[0].obj;
        let merged = applied(super::proposal::accept(&store, own, fresh())).items[1].obj;
        let held = newest(&store, "evidence", merged);
        let two = linked(&store, merged, |own| match retires {
            true => own.action = Action::Retire,
            false => own.cancel = vec![(held, "誤り".into())],
        });
        in_every_order(&dir, &root, &[one, two], |why, replies, store| {
            let left = "SELECT knowledge FROM evidence WHERE cancelled IS NULL";
            assert_eq!(rows(store, left), [merged.id().to_string()], "{why}");
            let all: Vec<_> = replies.iter().flat_map(told).collect();
            assert_eq!(all, [merged.id()], "{retires} {why}");
        });
    }
}

/// 差し戻しと却下の取り消しは、判断の前の状態に戻す。取り消された差し戻しは、なかったものとする。直した版が出ているか、ほかの
/// 判断があれば、そのままにする
#[test]
fn a_cancelled_refusal_returns_to_the_state_before_it() {
    use State::{Accepted, Open, Rejected, Returned};
    let dir = TempDir::new("review-states");
    let store = patient(&super::made(&dir, "root"));
    join(&store);
    let new = || applied(propose(&store, &draft_of("案", None, &[], &[]), None)).items[0].obj;
    let judge = |own: Obj, to: State| {
        applied(record(&store, own, to));
        last_record(&store, own)
    };
    let undo = |own: Ulid| {
        let reply = applied(review(&store, &[(own, Act::Cancel)], fresh()));
        (reply.items[0].state.unwrap(), only(&reply))
    };
    for to in [Returned, Rejected] {
        assert_eq!(undo(judge(new(), to)), (Open, vec![]));
    }
    // 新しい方から
    let own = new();
    let [one, two] = [judge(own, Returned), judge(own, Rejected)];
    assert_eq!((undo(two), undo(one)), ((Returned, vec![]), (Open, vec![])));
    // 古い方から
    let own = new();
    let [one, two] = [judge(own, Returned), judge(own, Rejected)];
    assert_eq!(undo(one), (Rejected, vec![Left::Proposal]));
    assert_eq!(undo(two), (Open, vec![]));
    // 戻した採用は、差し戻しになっている
    let own = new();
    let one = judge(own, Accepted);
    assert_eq!(undo(one).0, Returned);
    let two = judge(own, Rejected);
    assert_eq!(undo(two), (Returned, vec![]));
    // 直した版
    let own = new();
    let one = judge(own, Returned);
    applied(propose(&store, &draft_of("直", None, &[], &[]), Some(own)));
    assert_eq!(undo(one), (Open, vec![Left::Proposal]));
}

/// KBP-4、5、33。取り消しの途中のどこで強制終了しても、何も残らず、送り直せば一度だけ反映される
#[test]
fn kbp_4_a_cancellation_stopped_midway_is_saved_once() {
    let dir = TempDir::new("review-stop");
    let base = super::made(&dir, "base");
    let store = patient(&base);
    join(&store);
    let own = whole(&store);
    applied(record(&store, own, State::Accepted));
    let last = stopped_anywhere(
        &dir,
        &base,
        ("review", own),
        cancel,
        "3 1 1 3returned 1 2 3 0 0 1",
    );
    assert!(last > 30);
}

/// 同じく、`words` の取り消し。足した語が外れ、外した語と、初めの語が戻る
#[test]
fn kbp_4_putting_words_back_stopped_midway_is_saved_once() {
    let dir = TempDir::new("words-back-stop");
    let base = super::made(&dir, "base");
    let store = patient(&base);
    join(&store);
    let own = super::proposal::rewording(&store);
    let before = parts(&store);
    applied(record(&store, own, State::Accepted));
    let expected = "1 2 0 2accepted,3returned 0 3 1 2 0";
    let last = stopped_anywhere(&dir, &base, ("review", own), cancel, expected);
    assert!(last > 10);
    applied(cancel(&store, own, fresh()));
    assert!(moves(&before, &parts(&store)).is_empty());
}

/// KBP-33。控えから戻すと、取り消しも戻る。もう一度取り消せ、中身は採用の前と同じになり、版の番号は前に使ったものと重ならない
#[test]
fn kbp_33_a_record_can_be_cancelled_again_after_a_restore() {
    let dir = TempDir::new("review-restore");
    let store = patient(&super::made(&dir, "root"));
    join(&store);
    let own = whole(&store);
    let before = parts(&store);
    applied(record(&store, own, State::Accepted));
    let backup = super::restore::back_up(&store, None);
    let one = applied(cancel(&store, own, fresh())).items[1].obj;
    assert!(moves(&before, &parts(&store)).is_empty());
    super::restore::again(&store, &backup);
    let two = applied(cancel(&store, own, fresh())).items[1].obj;
    assert!(moves(&before, &parts(&store)).is_empty());
    assert!(one.id() == two.id() && one < two);
    let again = cancel(&store, own, fresh()).unwrap_err();
    let reason = kbp_rules::reason::Reason::AlreadyReviewed;
    assert!(matches!(again, ChangeError::Refused(own) if own.reason == reason));
}
