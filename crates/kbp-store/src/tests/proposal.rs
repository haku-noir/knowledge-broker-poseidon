//! 変更案の保存の試験。値の伝わり、更新番号、変化の記録、書き換えの禁止。

use std::sync::atomic::{AtomicU32, Ordering};

use kbp_rules::actors::Claim;
use kbp_rules::change::{EventKind, Operation, Outcome, Request, State};
use kbp_rules::decision;
use kbp_rules::ids::Ulid;
use kbp_rules::in_git::InGit;
use kbp_rules::knowledge::{Draft, NewEvidence, Proof, Relation, Work};
use kbp_rules::matching::Axis;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::{self, Action, Added, Edit, Proposal, Revised};
use kbp_rules::reason::Reason;
use kbp_rules::visibility::{Provider, Reader};
use kbp_rules::written::Basis;
use serde_json::json;

use super::change::{OP, applied, dump, fresh, id, owner, request};
use super::knowledge::{draft, evidence, made, prove, revs, talk, to, write};
use super::scopes::{deny, now, obj, reread, rows};
use super::*;
use crate::{ChangeError, Done, Now};

/// `target` がなければ新規、あれば改訂。どの文章にも `mark` が入る
pub fn draft_of(
    mark: &str,
    target: Option<Obj>,
    basis: &[Obj],
    proofs: &[NewEvidence],
) -> Proposal {
    let text = |own: &str| format!("{mark}{own}");
    let new = target.is_none();
    Proposal {
        action: if new { Action::New } else { Action::Revise },
        draft: Draft {
            // 改訂は、変わる所が要る
            body: text(&format!("の本文{}", fresh())),
            ..draft(mark)
        },
        about: text("の変更"),
        reason: text("の理由"),
        target,
        replaces: vec![],
        replaced_by: None,
        basis: basis.iter().map(|own| to(*own)).collect(),
        evidence: proofs.into(),
        cancel: vec![],
        relations: vec![],
        remove: vec![],
        words: vec![],
        edits: vec![],
        show: new.then(|| text("の語の例")).into_iter().collect(),
        hide: new.then(|| text("の外")).into_iter().collect(),
        forget: vec![],
        scope: Default::default(),
    }
}

fn change(
    store: &Store,
    operation: Operation,
    decide: impl FnOnce(&Now, &Request) -> Result<Outcome, ChangeError>,
) -> Result<Done, ChangeError> {
    judge(store, request(operation, Some(owner())), decide)
}

/// 人が、本人として行う変更
fn judge(
    store: &Store,
    mut own: Request,
    decide: impl FnOnce(&Now, &Request) -> Result<Outcome, ChangeError>,
) -> Result<Done, ChangeError> {
    own.given.reader_arg = Some(Reader::Human);
    store.change(&own, &json!({}), |now| decide(now, &own))
}

fn looked(now: &Now, own: Obj) -> Result<Revised, ChangeError> {
    let (id, seen) = (own.id(), own.part().unwrap());
    let now = now.proposal(id)?;
    Ok(Revised { id, seen, now })
}

/// 変更案を作るか、`last` を直す
pub fn propose(store: &Store, own: &Proposal, last: Option<Obj>) -> Result<Done, ChangeError> {
    write_plan(store, own, last, true)
}

/// `tries` でなければ、照合例を試さずに出す
pub fn write_plan(
    store: &Store,
    own: &Proposal,
    last: Option<Obj>,
    tries: bool,
) -> Result<Done, ChangeError> {
    change(store, Operation::ProposalAdd, |now, asked| {
        let last = last.map(|own| looked(now, own)).transpose()?;
        let next = last.as_ref().map(|own| now.next_proposal(own.id));
        let last = last.as_ref().zip(next.transpose()?);
        let (seen, by) = (now.view().seen(own, tries)?, &now.caller);
        proposal::write(&mut fresh, asked, by, own, last, &seen, talk(), |own| {
            Ok(now.known(own)?)
        })
    })
}

pub fn withdraw(store: &Store, own: Obj) -> Result<Done, ChangeError> {
    change(store, Operation::ProposalWithdraw, |now, asked| {
        let (last, why) = (looked(now, own)?, "甲の話、乙の話");
        let (actors, caller) = (&now.actors, &now.caller);
        let done = proposal::withdraw(&mut fresh, asked, actors, caller, &last, why, talk());
        Ok(done?)
    })
}

/// 採用する
pub fn accept(store: &Store, own: Obj, op: Ulid) -> Result<Done, ChangeError> {
    decide(store, own, State::Accepted, op, None)
}

/// 差し戻すか、却下する
pub fn turn_down(store: &Store, own: Obj, to: State) -> Result<Done, ChangeError> {
    decide(store, own, to, fresh(), None)
}

/// 採否を決める。`proxy` があれば、その担当が、持ち主の判断を代わりに記録する
pub fn decide(
    store: &Store,
    own: Obj,
    to: State,
    op: Ulid,
    proxy: Option<Claim>,
) -> Result<Done, ChangeError> {
    let operation = match to {
        State::Accepted => Operation::ProposalAccept,
        _ => Operation::ProposalReturn,
    };
    let mut asked = request(operation, Some(proxy.clone().unwrap_or_else(owner)));
    (asked.op, asked.given.reader_arg) = (op, Some(Reader::Human));
    if proxy.is_some() {
        let claude = Provider::new("claude").unwrap();
        asked.given.reader_arg = Some(Reader::Provider(claude));
    }
    let asked = &asked;
    store.change(asked, &json!({}), |now| {
        let (actors, ids) = (&now.actors, &mut fresh);
        let caller = match proxy {
            None => now.caller.clone(),
            Some(_) => {
                let unknown = Err(Reason::KindUnknown);
                actors.on_behalf(&now.caller, asked, &owner(), unknown)?.0
            }
        };
        let (caller, why) = (&caller, "甲の話、乙の話");
        if to != State::Accepted {
            let last = looked(now, own)?;
            let rev = last.now.as_ref().unwrap().rev;
            let done = decision::turn_down(ids, asked, actors, caller, &last, rev, to, why, talk());
            return Ok(done?);
        }
        let read = now.adoption(own.id(), &InGit::default())?;
        let saved = read.as_ref().unwrap();
        let expect = (own.id(), own.part().unwrap(), saved.now.rev);
        // 改訂でだけ使われる
        let next = match saved.saved.own.action {
            Action::Revise => Some(now.next_version(saved.now.target.unwrap())?),
            _ => None,
        };
        let known = |own: &Basis| Ok::<_, ChangeError>(now.known(own)?);
        let read = read.as_ref();
        decision::accept(
            ids,
            asked,
            actors,
            caller,
            expect,
            read,
            next,
            "一言",
            talk(),
            known,
        )
    })
}

/// `k` に根拠を足す変更案を、作るのと一緒に採用する
pub fn once(store: &Store, k: Obj, op: Ulid) -> Result<Done, ChangeError> {
    let proofs = [evidence(obj(Kind::WmhReport, 1), "目印", Proof::Case)];
    let mut own = draft_of("目印", Some(k), &[], &proofs);
    (own.action, own.draft) = (Action::Link, Draft::default());
    (own.show, own.hide) = (vec!["目印の例".into()], vec!["目印の外".into()]);
    let asked = Request {
        op,
        ..request(Operation::ProposalAdd, Some(owner()))
    };
    judge(store, asked, |now, asked| {
        let (seen, caller, ids) = (now.view().seen(&own, false)?, &now.caller, &mut fresh);
        let known = |own: &Basis| Ok::<_, ChangeError>(now.known(own)?);
        let made = proposal::write(ids, asked, caller, &own, None, &seen, talk(), known)?;
        let (state, saved) = decision::unsaved(&made, asked, caller).unwrap();
        let (read, actors) = (now.adopting(state, saved, &InGit::default())?, &now.actors);
        decision::accept_new(ids, asked, actors, caller, made, &read, None, known)
    })
}

/// 根拠を反例に入れ替え、関係を足し、本文を変える改訂。採用で書く行の種類が、ほぼ全部そろう
pub fn whole(store: &Store) -> Obj {
    let [report, proof] = [1, 2].map(|at| obj(Kind::WmhReport, at));
    for own in [report, proof] {
        reread(store, 1, own, deny(&[]));
    }
    let [k, near] = [(); 2].map(|()| made(store, &write("元", deny(&[]), &[])));
    applied(prove(store, k, &[evidence(proof, "古い", Proof::Case)]));
    let held = rows(store, "SELECT id FROM evidence").remove(0);
    let proofs = [evidence(proof, "新しい", Proof::Counter)];
    let entry = applied(super::entry::put_on(store, &[to(report)])).items[0].obj;
    let mut own = draft_of("目印", Some(k), &[report, entry], &proofs);
    own.cancel = vec![(Ulid::parse(&held).unwrap(), "誤り".into())];
    own.relations = vec![(Relation::General, near)];
    own.words = added("目印の対象", &["目印の別名", "目印の略"]);
    applied(propose(store, &own, None)).items[0].obj
}

/// 対象の語 `topic` に足す同義語
pub fn added(topic: &str, add: &[&str]) -> Vec<Added> {
    let add = add.iter().map(|own| (*own).into()).collect();
    let topic = topic.into();
    vec![Added { topic, add }]
}

/// KBP-4、KBP-5。採用の途中のどこで強制終了しても、何も残らず、送り直せば一度だけ反映される。保存した直後なら、
/// 最初の返事が返る
#[test]
fn kbp_4_an_adoption_stopped_midway_is_saved_once() {
    let dir = TempDir::new("accept-stop");
    let base = super::made(&dir, "base");
    let own = whole(&patient(&base));
    // 知識の版、文章、根拠、関係、同義語、判断、投入の片付け、状態、変化、値のどれを書く前でも止めた
    let last = stopped_anywhere(
        &dir,
        &base,
        ("accept", own),
        accept,
        "2 1 1 2accepted 1 1 2 2 0 1",
    );
    assert!(last > 35);
}

/// KBP-4、KBP-5。作るのと一緒に採用するときは、変更案だけが残ることもない
#[test]
fn kbp_4_a_proposal_adopted_at_once_is_saved_whole() {
    let dir = TempDir::new("once-stop");
    let base = super::made(&dir, "base");
    let store = patient(&base);
    reread(&store, 1, obj(Kind::WmhReport, 1), deny(&[]));
    let k = made(&store, &write("元", deny(&[]), &[]));
    let last = stopped_anywhere(&dir, &base, ("once", k), once, "1 1 0 1accepted 1 1 0 2 1");
    assert!(last > 15);
}

/// 対象の語「目印の対象」と、その同義語「目印の旧」のある所に、`words` の変更案を出す。語を外し、足し、付け替え、初めの語も外す
pub fn rewording(store: &Store) -> Obj {
    let mut one = draft_of("目印", None, &[], &[]);
    one.words = added("目印の対象", &["目印の旧"]);
    let one = applied(propose(store, &one, None)).items[0].obj;
    applied(accept(store, one, fresh()));
    let mut own = draft_of("変更", None, &[], &[]);
    (own.action, own.draft) = (Action::Words, Draft::default());
    (own.show, own.hide) = (vec![], vec![]);
    let edit = |to, add: &str, cut: &str| {
        let [add, cut] = [add, cut].map(|own| vec![own.to_owned()]);
        Edit { to, add, cut }
    };
    own.edits = vec![
        edit(Axis::Topic("目印の対象".into()), "目印の新", "目印の旧"),
        edit(Axis::Work(Work::Fix), "目印の旧", "直す"),
    ];
    applied(propose(store, &own, None)).items[0].obj
}

/// KBP-4、5。`words` の採用の途中のどこで強制終了しても、辞書は前のままで、送り直せば一度だけ変わる
#[test]
fn kbp_4_a_rewording_stopped_midway_is_saved_once() {
    let dir = TempDir::new("words-stop");
    let base = super::made(&dir, "base");
    let own = rewording(&patient(&base));
    let last = stopped_anywhere(
        &dir,
        &base,
        ("accept", own),
        accept,
        "1 2 0 2accepted,2accepted 0 2 2 1初 2 0",
    );
    assert!(last > 10);
}

/// `task` を、途中のすべての所で止め、送り直す。`expected` は、送り直した後の状態。止めた所の数を返す
pub fn stopped_anywhere(
    dir: &TempDir,
    base: &Path,
    (task, own): (&str, Obj),
    run: fn(&Store, Obj, Ulid) -> Result<Done, ChangeError>,
    expected: &str,
) -> u32 {
    let before = dump(&patient(base));
    let state = "SELECT concat_ws(' ', (SELECT max(version) FROM knowledge_versions),
                   (SELECT count(*) FROM decisions), (SELECT count(*) FROM relations),
                   (SELECT group_concat(rev || state) FROM proposals),
                   (SELECT count(*) FROM evidence WHERE cancelled IS NULL),
                   (SELECT count(*) FROM events WHERE kind = 'state'),
                   (SELECT group_concat(rev) FROM entries),
                   (SELECT count(*) FROM topic_words WHERE removed IS NULL),
                   (SELECT nullif(count(removed), 0) || '初' FROM work_words),
                   (SELECT count(*) FROM examples WHERE removed IS NULL),
                   (SELECT count(*) FROM review_marks))";
    let named = ["change:decided", "change:applied", "change:committed"].map(String::from);
    let (next, last) = (AtomicU32::new(0), AtomicU32::new(0));
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed) as usize;
                    let part = format!("change:part:{}", (at + 1).saturating_sub(named.len()));
                    let point = named.get(at).unwrap_or(&part);
                    let root = dir.join(point.replace(':', "-"));
                    copy_to(base, &root);
                    let value = own.to_string();
                    let mut child = Process::start(&root, Some(point), Some((task, &value)));
                    let stopped = child.reaches(REACHED);
                    child.kill();
                    let store = patient(&root);
                    let saved = !stopped || point == "change:committed";
                    assert_eq!(dump(&store) == before, !saved, "{point}");
                    let again = run(&store, own, id(OP)).unwrap();
                    assert_eq!(matches!(again, Done::Replayed(_)), saved, "{point}");
                    let items = applied_or_replayed(again).items;
                    let first = items[0].rev.unwrap();
                    assert!(expected.contains(&format!(" {first}")));
                    // `words` では、変更案だけが変わる
                    if let Some(own) = items.get(1) {
                        let made = expected.starts_with(&own.obj.part().unwrap().to_string());
                        assert!(made && own.rev > Some(1));
                    }
                    assert_eq!(rows(&store, state), [expected], "{point}");
                    if !stopped {
                        last.fetch_max(at as u32, Ordering::Relaxed);
                        return;
                    }
                }
            });
        }
    });
    last.into_inner()
}

fn applied_or_replayed(own: Done) -> crate::Reply {
    let (Done::Applied(own) | Done::Replayed(own)) = own;
    own
}

/// KBP-2、8〜10、39。挙げたものと前の版が厳しくなれば、変更案に伝わる。番号は操作ごとに1つだけ上がり、変化は、
/// 直した版と取り下げに1件ずつ残る。版は書き換わらず、文章は `texts` にだけある
#[test]
fn kbp_10_a_denial_reaches_every_version_of_a_proposal() {
    let dir = TempDir::new("proposal");
    let root = super::made(&dir, "root");
    let store = patient(&root);
    let [report, proof, other] = [1, 2, 3].map(|at| obj(Kind::WmhReport, at));
    for own in [report, proof, other] {
        reread(&store, 1, own, deny(&[]));
    }
    let k = made(&store, &write("元", deny(&[]), &[]));
    let proofs = [evidence(proof, "目印", Proof::Case)];
    let start = store.position().unwrap();
    let mut own = draft_of("目印", Some(k), &[report], &proofs);
    let near = made(&store, &write("別", deny(&[]), &[]));
    own.relations = vec![(Relation::General, near)];
    let one = applied(propose(&store, &own, None)).items[0].obj;
    let again = draft_of("目印", Some(k), &[other], &[]);
    let two = applied(propose(&store, &again, Some(one))).items.remove(0);
    let told = (two.obj.part(), two.rev, two.made);
    assert_eq!(told, (Some(2), Some(2), false));
    let key = format!("kbp:proposal/{}", one.id());
    let rev = || revs(&raw(&root))[&key].0;
    // 前の版の根拠、対象の知識の順に厳しくする。どちらも、今の版まで伝わる
    let mut denied = vec![];
    for (at, (own, name)) in [(proof, "codex"), (other, "agy")].into_iter().enumerate() {
        reread(&store, 1, own, deny(&[name]));
        denied.insert(0, name);
        assert_eq!(now(&store, two.obj).unwrap().ai, deny(&denied).ai);
        assert_eq!(rev(), 3 + at as u64);
    }
    assert_eq!(now(&store, one).unwrap().ai, deny(&["codex"]).ai);
    let stale = propose(&store, &again, Some(one)).unwrap_err();
    assert!(matches!(stale, ChangeError::Refused(own) if own.reason == Reason::ProposalChanged));
    let gone = applied(withdraw(&store, two.obj)).items.remove(0);
    assert_eq!((gone.rev, rev()), (Some(5), 5));
    let done = withdraw(&store, two.obj).unwrap_err();
    assert!(matches!(done, ChangeError::Refused(own) if own.reason == Reason::ProposalFinished));
    let states = store.changes(start, &[EventKind::State], std::num::NonZeroU32::MAX);
    let states = states.unwrap().items.into_iter();
    let states: Vec<Obj> = states.map(|own| own.event.obj).collect();
    assert_eq!(states, [two.obj, two.obj]);

    let before = dump(&store);
    let mut words = before.iter().filter(|row| row.contains("目印"));
    assert!(words.all(|row| row.starts_with("texts ")));
    let conn = raw(&root);
    let late = [
        ("texts", "field, n, body", "field, 9, body"),
        ("evidence", "act, n, evidence", "act, 9, evidence"),
        ("relations", "act, n", "act, 9"),
    ];
    let late = late.map(|(table, columns, put)| {
        let (table, own) = (format!("proposal_{table}"), "id, version");
        format!("INSERT INTO {table}({own}, {columns}) SELECT {own}, {put} FROM {table}")
    });
    let late = late.iter().map(|own| (&**own, "確定した版"));
    let edits = [
        ("UPDATE proposal_versions SET works = ''", "足すだけ"),
        ("DELETE FROM proposal_texts", "消せない"),
        ("UPDATE decisions SET version = 1", "足すだけ"),
        ("UPDATE proposals SET action = 'link'", "書き換えられない"),
        ("UPDATE proposals SET state = 'open'", "1つだけ"),
    ];
    for (edit, why) in edits.into_iter().chain(late) {
        let error = conn.execute(edit, []).unwrap_err().to_string();
        assert!(error.contains(why), "{edit} {error}");
    }
    assert!(dump(&store) == before);
}

/// 版の対象は、変更案の対象と、どちらもない場合も含めて、いつも同じ
#[test]
fn a_version_cannot_change_the_target_of_a_proposal() {
    let dir = TempDir::new("proposal-target");
    let root = super::made(&dir, "root");
    let store = patient(&root);
    let [one, other] = [(); 2].map(|()| made(&store, &write("元", deny(&[]), &[])));
    for (target, others) in [
        (Some(one), vec![Some(other), None]),
        (None, vec![Some(other)]),
    ] {
        applied(propose(&store, &draft_of("案", target, &[], &[]), None));
        let conn = raw(&root);
        conn.execute_batch("PRAGMA foreign_keys = 0").unwrap();
        let put = |target: Option<Obj>| {
            let sql = "INSERT INTO proposal_versions(id, version, target, base, works, cited, author_kind,
                                                     author_id, op_id)
                       SELECT id, 9, ?1, ?2, works, cited, author_kind, author_id, op_id
                       FROM proposal_versions WHERE version = 1 ORDER BY id DESC LIMIT 1";
            let row = (
                target.map(|own| own.id().to_string()),
                target.and_then(|own| own.part()),
            );
            conn.execute(sql, row).map_err(|own| own.to_string())
        };
        for other in others {
            let error = put(other);
            assert!(
                error.as_ref().is_err_and(|own| own.contains("対象")),
                "{error:?}"
            );
        }
        assert_eq!(put(target), Ok(1));
    }
}
