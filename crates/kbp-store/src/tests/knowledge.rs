//! 知識の版、根拠、関係、更新番号の保存の試験。

use std::collections::BTreeMap;

use kbp_rules::actors::By;
use kbp_rules::change::{Change, Item, Operation, Outcome, Request, State};
use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::*;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::refs::Ref;
use kbp_rules::visibility::{Conversation, Scope};
use serde_json::json;

use super::change::{applied, dump, fresh, owner, request};
use super::scopes::{deny, loosen, now, obj, reread, rows, rows_of, tighten};
use super::*;
use crate::{ChangeError, Done, Now, Reply};

/// どの文章にも `mark` が入る中身
pub fn draft(mark: &str) -> Draft {
    let text = |own: &str| format!("{mark}{own}");
    Draft {
        sort: Some(Sort::Method),
        title: text("の題"),
        summary: text("の要点"),
        applies_when: text("の場面"),
        not_when: text("のほか"),
        env_note: text("の環境"),
        exceptions: vec![text("の例外")],
        checked_scope: text("の範囲"),
        body: text("の本文\n二行目"),
        works: vec![Work::Fix, Work::Build],
        topics: vec![text("の対象")],
        cues: vec![text("の語")],
        support: Some(Support::Confirmed),
        impact: Some(Impact::High),
    }
}

pub fn write(mark: &str, own: Scope, basis: &[Obj]) -> Write {
    Write {
        draft: draft(mark),
        basis: basis.iter().map(|own| to(*own)).collect(),
        also: Vec::new(),
        own,
        author: By::Wmh(Ulid::from_bits(5)),
    }
}

/// 対象を指す、文字のない参照。版の要る相手の記録には、版を付ける
pub fn to(own: Obj) -> Ref {
    let version = if own.kind() == Kind::WmhDoc { "@1" } else { "" };
    Ref::parse(&format!("{own}{version}")).unwrap()
}

pub fn evidence(own: Obj, mark: &str, role: Proof) -> NewEvidence {
    let body = format!("{mark}の抜粋");
    NewEvidence {
        to: to(own),
        role,
        depth: Depth::Checked,
        excerpt: Some(Excerpt { body, copied: true }),
        note: Some(format!("{mark}の補足")),
    }
}

pub fn talk() -> Option<Conversation> {
    Some(Conversation::NoFile)
}

/// 採用の代わりに、部品の返した変更を、一つの操作で当てる
pub fn adopt(
    store: &Store,
    make: impl FnOnce(&Now, &Request) -> Result<Vec<Change>, ChangeError>,
) -> Result<Done, ChangeError> {
    let own = Request {
        op: fresh(),
        ..request(Operation::Capture, Some(owner()))
    };
    store.change(&own, &json!({}), |now| {
        let changes = make(now, &own)?;
        let made = changes.iter().filter_map(|own| match own {
            Change::Knowledge { obj, .. } => Some(*obj),
            _ => None,
        });
        let items = made.map(|obj| Item {
            obj,
            state: Some(State::Current),
            rev: Some(1),
            made: obj.part() == Some(1),
            ai: None,
        });
        Ok::<_, ChangeError>(Outcome {
            items: items.collect(),
            changes,
            ..Outcome::default()
        })
    })
}

pub fn made(store: &Store, own: &Write) -> Obj {
    let done = adopt(store, |_, asked| {
        Ok(create(&mut fresh, asked, own, talk())?.1)
    });
    applied(done).items[0].obj
}

/// `from` の中身を写した、次の版
pub fn revised(store: &Store, from: Obj, own: &Write) -> Reply {
    applied(adopt(store, |now, asked| {
        let next = now.knowledge(from.id())?.unwrap().next;
        let at = (from.id(), next, from.part().unwrap());
        Ok(revise(&mut fresh, asked, at, own, talk())?.1)
    }))
}

pub fn prove(store: &Store, of: Obj, all: &[NewEvidence]) -> Result<Done, ChangeError> {
    adopt(store, |now, asked| {
        let now = now.knowledge(of.id())?;
        Ok(add_evidence(
            &mut fresh,
            asked,
            of,
            now.as_ref(),
            all,
            talk(),
        )?)
    })
}

/// 更新番号のあるものの、番号と、番号が上がるはずの中身
pub fn revs(conn: &Connection) -> BTreeMap<String, (u32, String)> {
    let values = |keys: &str| {
        format!(
            "(SELECT group_concat(key || ai || external, ' ' ORDER BY key) FROM scopes WHERE {keys})"
        )
    };
    let own = values("key > 'kbp:knowledge/' || k.id AND key < 'kbp:knowledge/' || k.id || 'A'");
    let apart = values(
        "key IN (SELECT 'kbp:text/' || value FROM evidence, json_each(json_array(excerpt, note, reason))
                  WHERE knowledge = k.id AND value IS NOT NULL)",
    );
    let entry = values("key = 'kbp:entry/' || id");
    let sql = format!(
        "SELECT 'kbp:knowledge/' || id || '|' || rev || '|' || concat_ws(' ', state, replaced_by,
           (SELECT group_concat(id || ifnull(cancelled, ''), ' ' ORDER BY id) FROM evidence
            WHERE knowledge = k.id),
           (SELECT group_concat(id || ifnull(removed, ''), ' ' ORDER BY id) FROM relations
            WHERE knowledge = k.id), {own}, {apart}) FROM knowledge AS k
         UNION ALL SELECT 'kbp:entry/' || id || '|' || rev || '|' || {entry} FROM entries"
    );
    let split = |own: String| {
        let mut parts = own.splitn(3, '|').map(String::from);
        let (key, rev) = (parts.next().unwrap(), parts.next().unwrap());
        (key, (rev.parse().unwrap(), parts.next().unwrap()))
    };
    rows_of(conn, &sql).into_iter().map(split).collect()
}

fn rev(root: &Path, own: Obj) -> u32 {
    let key = format!("{}/{}", own.kind().name(), own.id());
    revs(&raw(root))[&key].0
}

/// KBP-2、KBP-30。文章は `texts` にだけある。版は書き換わらず、確定した版には、子の行も、元も、使った参照も
/// 足せない。更新番号と、番号で変わる列は、別々には変えられない
#[test]
fn kbp_2_versions_of_knowledge_never_change() {
    let dir = TempDir::new("knowledge");
    let root = super::made(&dir, "root");
    let store = patient(&root);
    let report = obj(Kind::WmhReport, 1);
    reread(&store, 1, report, deny(&[]));
    let own = write("目印", deny(&[]), &[report]);
    let one = made(&store, &own);
    let reply = revised(&store, one, &own);
    let two = reply.items[0].obj;
    assert_eq!(
        (two.part(), reply.items[0].rev, reply.items[0].made),
        (Some(2), Some(2), false)
    );
    applied(prove(
        &store,
        two,
        &[evidence(report, "目印", Proof::Origin)],
    ));
    let other = made(&store, &own);
    let tie = [(Relation::Premise, other)];
    applied(adopt(&store, |_, _| {
        Ok(relate(&mut fresh, two, None, &tie)?)
    }));
    for row in dump(&store) {
        assert!(!row.contains("目印") || row.starts_with("texts "), "{row}");
    }
    let conn = raw(&root);
    conn.execute_batch("PRAGMA foreign_keys = 1").unwrap();
    let before = dump(&store);
    let op = "(SELECT max(op_id) FROM operations)";
    for (edit, why) in [
        ("UPDATE knowledge_versions SET kind = 'finding'", "足すだけ"),
        ("UPDATE version_words SET n = n + 5", "足すだけ"),
        ("DELETE FROM version_works", "消せない"),
        ("DELETE FROM evidence", "消せない"),
        (
            "INSERT INTO version_works(id, version, n, work) SELECT id, version, 9, 'test' FROM knowledge_versions",
            "確定した版",
        ),
        (
            "INSERT INTO version_words(id, version, kind, n, word) SELECT id, version, 'cue', 9, title FROM knowledge_versions",
            "確定した版",
        ),
        (
            "INSERT INTO version_exceptions(id, version, n, body) SELECT id, version, 9, title FROM knowledge_versions",
            "確定した版",
        ),
        (
            "INSERT INTO basis(item, source, op_id) SELECT own, 'wmh:report/x', op_id FROM knowledge_versions",
            "作るときにだけ",
        ),
        (
            "INSERT INTO refs(obj, role, n, ref, op_id) SELECT own, 'basis', 9, 'x', op_id FROM knowledge_versions",
            "作るときにだけ",
        ),
        ("UPDATE evidence SET role = 'case'", "一度だけ"),
        ("UPDATE relations SET kind = 'general'", "一度だけ"),
        ("UPDATE knowledge SET state = 'retired'", "1つだけ"),
        (
            "UPDATE knowledge SET rev = rev + 1 WHERE rev = 1",
            "1つだけ",
        ),
        (&format!("UPDATE knowledge SET changed = {op}"), "1つだけ"),
    ] {
        let error = conn.execute(edit, []).map_err(|own| own.to_string());
        assert!(
            error.as_ref().is_err_and(|own| own.contains(why)),
            "{edit} {error:?}"
        );
    }
    assert!(dump(&store) == before);
}

/// KBP-8〜10。元が厳しくなれば、知識、次の版、それを元にした投入、抜粋に伝わる。どれも、操作ごとに番号が1つ
/// だけ上がる。根拠の値は、知識の値を変えない
#[test]
fn kbp_10_a_denial_reaches_versions_entries_and_excerpts() {
    let dir = TempDir::new("knowledge-spread");
    let root = super::made(&dir, "root");
    let store = patient(&root);
    let [report, other] = [1, 2].map(|at| obj(Kind::WmhReport, at));
    for own in [report, other] {
        reread(&store, 1, own, deny(&[]));
    }
    // 本文の元、次の版（元は書かれていない）、抜粋だけ、抜粋のない根拠だけ
    let one = made(&store, &write("元", deny(&[]), &[report]));
    let two = revised(&store, one, &write("次", deny(&[]), &[])).items[0].obj;
    let [quoted, plain] = [(); 2].map(|()| made(&store, &write("別", deny(&[]), &[])));
    let bare = |own| NewEvidence {
        excerpt: None,
        note: None,
        ..evidence(own, "", Proof::Case)
    };
    let both = [
        evidence(report, "一", Proof::Origin),
        evidence(report, "二", Proof::Case),
    ];
    applied(prove(&store, quoted, &both));
    applied(prove(&store, plain, &[bare(report), bare(other)]));
    let entry = applied(super::entry::put_on(&store, &[to(two)])).items[0].obj;
    let all = [one, quoted, plain, entry];
    assert_eq!(all.map(|own| rev(&root, own)), [2, 2, 2, 1]);

    let codex = deny(&["codex"]);
    let changed = reread(&store, 1, report, codex.clone());
    assert_eq!(changed.len(), 5, "{changed:?}");
    assert_eq!(all.map(|own| rev(&root, own)), [3, 3, 2, 2]);
    let denied = |own: Obj| now(&store, own).unwrap().ai == codex.ai;
    assert_eq!(
        [one, two, entry, quoted, plain].map(denied),
        [true, true, true, false, false]
    );
    let sql =
        "SELECT count(*) || '' FROM scopes JOIN evidence ON text = excerpt WHERE ai LIKE '%codex%'";
    assert_eq!(rows(&store, sql), ["2"]);
    // 最後に変えた操作は、番号と一緒に進む
    let sql = "SELECT count(DISTINCT changed) || '' FROM (SELECT changed FROM entries UNION ALL
               SELECT changed FROM knowledge WHERE rev = 3)";
    assert_eq!(rows(&store, sql), ["1"]);
    // 同じ値の読み直しでは、上がらない
    reread(&store, 1, report, codex.clone());
    assert_eq!(all.map(|own| rev(&root, own)), [3, 3, 2, 2]);

    // KBP-9。元の版を人が緩めても、次の版は緩まない。元の版が厳しくなれば、伝わる
    loosen(&root, one, &deny(&[]));
    assert!(!denied(one) && denied(two));
    let agy = tighten([(one, deny(&["agy"]))]);
    applied(super::scopes::change(&store, fresh(), agy));
    assert_eq!(now(&store, two), Some(deny(&["agy", "codex"])));
    assert_eq!(rev(&root, one), 4);
}

/// 一つの操作で、版、根拠、関係、有効性をまとめて変えても、番号は1つだけ上がる
#[test]
fn one_operation_raises_a_number_once() {
    let dir = TempDir::new("knowledge-rev");
    let root = super::made(&dir, "root");
    let store = patient(&root);
    let report = obj(Kind::WmhReport, 1);
    reread(&store, 1, report, deny(&[]));
    let own = write("元", deny(&[]), &[]);
    let old = made(&store, &own);
    let new = [evidence(report, "一", Proof::Origin)];
    // 新規の採用：作り、根拠を結び、前の知識を置き換える
    let done = applied(adopt(&store, |_, asked| {
        let (obj, mut all) = create(&mut fresh, asked, &own, talk())?;
        all.extend(add_evidence(&mut fresh, asked, obj, None, &new, talk())?);
        all.extend(relate(
            &mut fresh,
            obj,
            None,
            &[(Relation::Supersedes, old)],
        )?);
        all.extend(set_state(old.id(), State::Superseded, Some(obj.id()))?);
        Ok(all)
    }));
    let next = done.items[0].obj;
    assert_eq!(
        (rev(&root, old), rev(&root, next), done.items[0].rev),
        (2, 1, Some(1))
    );

    let held = |own: Obj| {
        let mut held = None;
        applied(adopt(&store, |now, _| {
            held = now.knowledge(own.id())?;
            Ok(vec![])
        }));
        held.unwrap()
    };
    let now = held(next);
    assert_eq!(
        (now.version, now.next, now.rev, now.evidence.len()),
        (1, 2, 1, 1)
    );
    assert_eq!(held(old).state, State::Superseded);
    let again = prove(&store, next, &new).unwrap_err();
    assert!(matches!(again, ChangeError::Refused(own) if own.reason == Reason::EvidenceRepeated));
    // 取り消し、外し、同じものを足し直し、有効に戻し、新しい版を作る
    let done = adopt(&store, |_, asked| {
        let mut all = cancel_evidence(&mut fresh, asked, &now, now.evidence[0].0, "誤り", talk())?;
        all.extend(unrelate(&now, now.relations[0].0)?);
        all.extend(add_evidence(&mut fresh, asked, next, None, &new, talk())?);
        all.extend(revise(&mut fresh, asked, (next.id(), now.next, 1), &own, talk())?.1);
        all.extend(set_state(old.id(), State::Current, None)?);
        Ok(all)
    });
    assert_eq!(applied(done).items[0].rev, Some(2));
    assert_eq!((rev(&root, old), rev(&root, next)), (3, 2));
    let now = held(next);
    assert_eq!(
        (now.version, now.evidence.len(), now.relations.len()),
        (2, 1, 0)
    );

    // 値を知らない相手とは、結べない
    let far = [evidence(obj(Kind::WmhReport, 9), "遠", Proof::Case)];
    let error = prove(&store, next, &far).unwrap_err();
    assert!(matches!(error, ChangeError::Refused(own) if own.reason == Reason::SourceUnknown));
    let lost = Obj::new(Kind::Knowledge, old.id(), Some(9)).unwrap();
    let error = adopt(&store, |_, _| {
        Ok(relate(
            &mut fresh,
            next,
            None,
            &[(Relation::General, lost)],
        )?)
    });
    assert!(matches!(error, Err(ChangeError::Refused(own)) if own.reason == Reason::NoKnowledge));
}
