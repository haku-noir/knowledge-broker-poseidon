//! 変更案の保存の試験。値の伝わり、更新番号、変化の記録、書き換えの禁止。

use kbp_rules::change::{EventKind, Operation, Request};
use kbp_rules::knowledge::{Draft, NewEvidence, Proof, Relation};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::{self, Action, Proposal, Revised};
use kbp_rules::reason::Reason;
use kbp_rules::visibility::Reader;
use serde_json::json;

use super::change::{applied, dump, fresh, owner, request};
use super::knowledge::{draft, evidence, made, revs, talk, to, write};
use super::scopes::{deny, now, obj, reread};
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
        show: new.then(|| text("の例")).into_iter().collect(),
        hide: new.then(|| text("の外")).into_iter().collect(),
    }
}

fn change(
    store: &Store,
    operation: Operation,
    decide: impl FnOnce(&Now, &Request) -> Result<kbp_rules::change::Outcome, ChangeError>,
) -> Result<Done, ChangeError> {
    let mut own = request(operation, Some(owner()));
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
    change(store, Operation::ProposalAdd, |now, asked| {
        let last = last.map(|own| looked(now, own)).transpose()?;
        let next = last.as_ref().map(|own| now.next_proposal(own.id));
        let last = last.as_ref().zip(next.transpose()?);
        let (seen, by) = (now.view().seen(own)?, now.caller.by);
        proposal::write(&mut fresh, asked, by, own, last, &seen, talk(), |obj| {
            Ok(now.value(obj)?)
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
        assert_eq!(rev(), 3 + at as u32);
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
            let sql = "INSERT INTO proposal_versions(id, version, target, base, works, author_kind,
                                                     author_id, op_id)
                       SELECT id, 9, ?1, ?2, works, author_kind, author_id, op_id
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
