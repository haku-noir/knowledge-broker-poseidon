//! 取り込み元の登録の保存の試験。途中の停止、書き換えの禁止、控えの後の記録。

use kbp_rules::change::Operation;
use kbp_rules::collection::{Collection, Edit, Looked, Settings, add, edit, first_rules};
use kbp_rules::ids::Ulid;
use kbp_rules::refs::Repo;
use kbp_rules::scope::Wanted;
use serde_json::json;

use super::change::{OP, applied, dump, fresh, id, owner, request};
use super::scopes::deny;
use super::*;
use crate::{ChangeError, Done};

pub fn register(store: &Store, op: Ulid, repo: &str) -> Result<Done, ChangeError> {
    let mut own = request(Operation::CollectionAdd, Some(owner()));
    own.op = op;
    let new = Settings {
        name: format!("取り込み元 {repo}"),
        place: "/架空".into(),
        branch: "main".into(),
        scope: deny(&[]),
        rules: first_rules(),
    };
    let looked = Looked {
        place: new.place.clone(),
        branch: new.branch.clone(),
        repo: Ok(Repo::parse(repo).unwrap()),
        assigned: false,
    };
    store.change(&own, &json!([repo]), |now| {
        let done = add(
            &mut fresh,
            &own,
            &now.caller,
            &now.collections()?,
            &new,
            &looked,
        );
        done.map(|own| own.1).map_err(ChangeError::from)
    })
}

fn tighten(store: &Store, name: &str) {
    let own = request(Operation::CollectionEdit, Some(owner()));
    let wanted = Wanted {
        ai: Some(deny(&["codex"]).ai),
        external: None,
    };
    let to = Edit {
        scope: wanted,
        ..Edit::default()
    };
    applied(store.change(&own, &json!([]), |now| {
        let all = now.collections()?;
        let done = edit(&mut fresh, &own, &now.caller, &all, name, &to, None);
        done.map(|own| own.1).map_err(ChangeError::from)
    }));
}

/// KBP-4、KBP-5。どこで止めても、全部あるか、何もない。送り直せば、一つだけできる
#[test]
fn kbp_4_a_registration_stopped_anywhere_is_whole_or_absent() {
    let dir = TempDir::new("collection-stop");
    // 書く行は、文章7つ、取り込み元、型4つ、内容、操作の、14
    let parts = (1..=14).map(|at| format!("change:part:{at}"));
    let named = ["change:applied", "note:synced", "change:committed"].map(String::from);
    let points: Vec<_> = named.into_iter().chain(parts).collect();
    let run = |points: &[String]| {
        for point in points {
            let root = made(&dir, &point.replace(':', "-"));
            let store = patient(&root);
            let before = dump(&store);
            let mut child = Process::start(&root, Some(point), Some(("collection", "")));
            let stopped = child.reaches(REACHED);
            child.kill();
            let saved = !stopped || point == "change:committed";
            assert!(stopped || point == "note:synced", "{point}");
            assert_eq!(dump(&store) == before, !saved, "{point}");
            let again = register(&store, id(OP), "a").unwrap();
            assert_eq!(matches!(again, Done::Replayed(_)), saved, "{point}");
            let all = store.collections().unwrap();
            assert_eq!((all.len(), all[0].settings.rules.len()), (1, 4), "{point}");
        }
    };
    std::thread::scope(|scope| {
        points
            .chunks(3)
            .for_each(|own| drop(scope.spawn(|| run(own))));
    });
}

/// 前の行は残り、書き換えられない。厳しくした分だけが、控えの後の記録に残る
#[test]
fn kbp_34_every_registration_is_kept_and_a_denial_is_noted() {
    let dir = TempDir::new("collection");
    let root = made(&dir, "root");
    let store = patient(&root);
    applied(register(&store, fresh(), "a"));
    applied(register(&store, fresh(), "b"));
    let note = || fs::read_to_string(folder(&root).join("backups/after.jsonl")).unwrap();
    assert!(!note().contains("collection/"));
    let before = store.collections().unwrap();
    tighten(&store, "取り込み元 a");
    let now = store.collections().unwrap();
    let version = |all: &[Collection]| all.iter().map(|own| own.version).collect::<Vec<_>>();
    assert_eq!((version(&before), version(&now)), (vec![1, 1], vec![2, 1]));
    let line = format!(
        r#""tighten":[{{"obj":"collection/{}","ai":{{"all":"allow","except":{{"codex":"deny""#,
        now[0].id
    );
    assert!(note().contains(&line), "{}", note());

    let conn = raw(&root);
    for table in ["collections", "collection_versions", "collection_rules"] {
        for sql in [
            format!("DELETE FROM {table}"),
            format!("UPDATE {table} SET id = id"),
        ] {
            assert!(conn.execute(&sql, []).is_err(), "{sql}");
        }
    }
    for sql in [
        // 確定した版に型は足せず、番号は続きだけ。ほかの対象の文章は指せない
        "INSERT INTO collection_rules SELECT id, version, 9, pattern, class, ai, external
         FROM collection_rules LIMIT 1",
        "INSERT INTO collection_versions SELECT id, 9, active, assigned, name, place, branch, scope, op_id
         FROM collection_versions LIMIT 1",
        "INSERT INTO collection_versions SELECT id, 2, 1, 0, (SELECT name_text FROM actors), place, branch,
         scope, op_id FROM collection_versions GROUP BY id HAVING count(*) = 1",
    ] {
        assert!(conn.execute(sql, []).is_err(), "{sql}");
    }
}
