//! 資料の台帳の保存の試験。

use kbp_rules::change::{Operation, Request};
use kbp_rules::material::{self, Class, File, Given, Material};
use kbp_rules::objects::{Kind, LARGEST, Obj};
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
            archive: None,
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
        Found::Pending => Err("unavailable"),
        Found::Missing => Err("not_found"),
        Found::Lost(_) => Err("lost"),
    });
    found.collect()
}

/// 開けない訳。知識と変更案でも確かめる
pub fn status(store: &Store, all: &[Obj]) -> Vec<Option<&'static str>> {
    fn why<T>(own: Found<T>) -> Option<&'static str> {
        match own {
            Found::Shown(_) => None,
            Found::Withheld => Some("withheld"),
            Found::Pending => Some("unavailable"),
            Found::Missing => Some("not_found"),
            Found::Lost(_) => Some("lost"),
        }
    }
    let found = store.view(&Reader::Human, |view| {
        let all = all.iter().map(|own| match own.kind() {
            Kind::Source => view.source(own.id(), own.part()).map(why),
            Kind::Proposal => view.proposal(own.id(), own.part()).map(why),
            _ => view.knowledge(own.id(), own.part()).map(why),
        });
        all.collect()
    });
    found.unwrap()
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
    for edit in [
        "UPDATE source_versions SET class = 'tool'",
        "UPDATE source_toc SET n = n + 5",
        "UPDATE source_files SET bytes = 8",
        "DELETE FROM source_versions",
        "DELETE FROM source_toc",
        "DELETE FROM source_files",
        "INSERT OR REPLACE INTO source_files(id, version, n, name, sha256, bytes)
         SELECT id, version, n, name, sha256, 8 FROM source_files",
    ] {
        assert!(conn.execute(edit, []).is_err(), "{edit}");
    }
    // 確定した版には、その版の文章を指していても、目次とファイルを足せない
    for late in [
        "INSERT INTO source_toc(id, version, n, heading, place)
         SELECT id, version, 9, title, place FROM source_versions",
        "INSERT INTO source_files(id, version, n, name, sha256, bytes)
         SELECT id, version, 9, title, printf('%064d', 0), 1 FROM source_versions",
    ] {
        let error = conn.execute(late, []).map_err(|own| own.to_string());
        assert!(error.is_err_and(|own| own.contains("確定した版")), "{late}");
    }
    assert!(dump(&store) == before);
}

/// 番号を使い切っても、今ある版は読める。作れなくなるだけ
#[test]
fn kbp_33_versions_can_be_read_when_numbers_run_out() {
    let dir = TempDir::new("material-end");
    let root = super::made(&dir, "root");
    let store = patient(&root);
    let own = given("道具", &Scope::OPEN);
    let one = made(put(&store, None, &own));
    let end =
        "UPDATE meta SET number = 9007199254740991; UPDATE numbers SET last = 9007199254740991;";
    raw(&root).execute_batch(end).unwrap();
    let [two, last] = [2, LARGEST].map(|at| Obj::new(one.kind(), one.id(), Some(at)).unwrap());
    let expected = [Ok(own.material.clone()), Err("lost"), Err("lost")];
    assert_eq!(read(&store, &[one, two, last]), expected);
    let before = dump(&store);
    assert!(put(&store, Some(one), &own).is_err());
    assert!(dump(&store) == before);
}
