//! 資料の台帳の保存の試験。

use kbp_rules::change::{Operation, Request};
use kbp_rules::material::{self, Class, File, Given, Material};
use kbp_rules::objects::Obj;
use kbp_rules::visibility::{Conversation, Reader, Scope};
use serde_json::json;

use super::change::{applied, dump, fresh, owner, request};
use super::*;
use crate::{ChangeError, Done, Found};

/// どの文章にも `mark` が入る資料
pub fn given(mark: &str, value: &Scope) -> Given {
    let text = |own: &str| format!("{mark}{own}");
    Given {
        material: Material {
            class: Class::Paper,
            title: text("の題"),
            summary: text("の要点"),
            place: text("の場所"),
            caution: Some(text("の注意\n二行目")),
            terms: Some(text("の条件")),
            version_check: Some(text("の確かめ方")),
            own: true,
            toc: vec![[text("の見出し"), text("#page=1")]; 2],
            files: vec![File {
                name: text(".pdf"),
                sha256: "0a".repeat(32),
                bytes: 7,
            }],
        },
        ai: Some(value.ai.clone()),
        external: Some(value.external),
        homes: Vec::new(),
    }
}

/// 登録するか、`last` の次の版を作る
pub fn put(store: &Store, last: Option<Obj>, given: &Given) -> Result<Done, ChangeError> {
    let own = Request {
        op: fresh(),
        ..request(
            last.map_or(Operation::SourceAdd, |_| Operation::SourceVersion),
            Some(owner()),
        )
    };
    let talk = Some(Conversation::NoFile);
    store.change(&own, &json!({}), |now| match last {
        None => Ok(material::add(&mut fresh, &own, given, talk)?),
        Some(last) => {
            let (id, version) = (last.id(), last.part().unwrap());
            let (found, by) = (now.material(id)?, &now.caller);
            let done = material::revise(&mut fresh, &own, by, (id, version), found, given, talk);
            Ok::<_, ChangeError>(done?)
        }
    })
}

pub fn made(done: Result<Done, ChangeError>) -> Obj {
    applied(done).items[0].obj
}

/// 読んだ中身。開けなければ、開けない訳
pub fn read(store: &Store, all: &[Obj]) -> Vec<Result<Material, &'static str>> {
    let found = store.view(&Reader::Human, |view| {
        let all = all.iter().map(|own| view.source(own.id(), own.part()));
        all.collect::<Result<Vec<_>, _>>()
    });
    let found = found.unwrap().into_iter().map(|own| match own {
        Found::Shown(own) => Ok(own.own),
        Found::Withheld => Err("withheld"),
        Found::Missing => Err("not_found"),
        Found::Lost(_) => Err("lost"),
    });
    found.collect()
}

/// KBP-2、KBP-30。文章は `texts` にだけある。改訂しても前の版は変わらず、DBも、書き換え、消すこと、
/// 後から足すことを受けない
#[test]
fn kbp_2_versions_of_a_source_never_change() {
    let dir = TempDir::new("material");
    let root = super::made(&dir, "root");
    let store = patient(&root);
    let first = given("目印", &Scope::OPEN);
    let one = made(put(&store, None, &first));
    let next = given("次の目印", &Scope::OPEN);
    let two = made(put(&store, Some(one), &next));
    assert_eq!((two.id(), two.part()), (one.id(), Some(2)));
    let three = Obj::new(one.kind(), one.id(), Some(3)).unwrap();
    let expected = [Ok(first.material), Ok(next.material), Err("not_found")];
    assert_eq!(read(&store, &[one, two, three]), expected);
    for row in dump(&store) {
        assert!(!row.contains("目印") || row.starts_with("texts "), "{row}");
    }
    let conn = raw(&root);
    conn.execute_batch("PRAGMA foreign_keys = 1").unwrap();
    let before = dump(&store);
    let id = one.id();
    let text = "(SELECT title FROM source_versions WHERE version = 1)";
    let other = "(SELECT op_id FROM source_versions WHERE version = 2)";
    for edit in [
        "UPDATE source_versions SET class = 'tool'".to_owned(),
        "UPDATE source_toc SET n = n + 5".into(),
        "UPDATE source_files SET bytes = 8".into(),
        "DELETE FROM source_versions".into(),
        "DELETE FROM source_toc".into(),
        "DELETE FROM source_files".into(),
        "INSERT OR REPLACE INTO source_files(id, version, n, name, sha256, bytes, op_id)
         SELECT id, version, n, name, sha256, 8, op_id FROM source_files"
            .into(),
        format!(
            "INSERT INTO source_toc(id, version, n, heading, place, op_id)
                 VALUES ('{id}', 1, 9, {text}, {text}, {other})"
        ),
        // ほかの版の文章は指せない
        format!(
            "INSERT INTO source_toc(id, version, n, heading, place, op_id)
                 VALUES ('{id}', 2, 9, {text}, {text}, {other})"
        ),
    ] {
        assert!(conn.execute(&edit, []).is_err(), "{edit}");
    }
    assert!(dump(&store) == before);
}
