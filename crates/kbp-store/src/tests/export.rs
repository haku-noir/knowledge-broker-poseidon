//! 全部の表の書き出しの試験。

use std::collections::BTreeMap;

use kbp_rules::actors::Claim;
use kbp_rules::change::{Change, Operation, Request};
use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::{Draft, Proof, Relation, relate};
use kbp_rules::objects::Kind;
use kbp_rules::proposal::{Action, Proposal};
use kbp_rules::reason::Reason;
use rusqlite::types::Value as Cell;
use serde_json::Value;

use super::after::shut;
use super::change::{OP, applied, fresh, id, owner, request};
use super::material::{given, made as made_one, put};
use super::scopes::{change, deny, new, obj, reread, tighten};
use super::*;
use crate::{ChangeError, Exported, StoreError};

pub fn write_to(store: &Store, op: Ulid, to: &Path) -> Result<Exported, ChangeError> {
    let own = Request {
        op,
        ..request(Operation::Export, Some(owner()))
    };
    store.export(&own, to, "0.9")
}

/// 投入、二つの版のある資料と知識、参照、相手の記録、厳しくしたこと、写した控えのあるDB
fn filled(dir: &TempDir, name: &str) -> PathBuf {
    let root = made(dir, name);
    let store = patient(&root);
    applied(entry::put(
        &store,
        fresh(),
        "一行目\n「\"引用\"」\u{0}と\u{1f980}",
    ));
    let own = given("資料", &deny(&["codex"]));
    let last = made_one(put(&store, None, &own));
    made_one(put(&store, Some(last), &own));
    // 二つの版、根拠、関係のある知識
    let known = super::knowledge::write("知識", deny(&[]), &[]);
    let one = super::knowledge::made(&store, &known);
    super::knowledge::revised(&store, one, &known);
    let proof = super::knowledge::evidence(last, "根拠", Proof::Case);
    applied(super::knowledge::prove(&store, one, &[proof]));
    let other = super::knowledge::made(&store, &known);
    let tie = [(Relation::Premise, other)];
    applied(super::knowledge::adopt(&store, |_, _| {
        Ok(relate(&mut fresh, one, None, &tie)?)
    }));
    let link = Proposal {
        action: Action::Link,
        draft: Draft::default(),
        ..super::proposal::draft_of(
            "案",
            Some(other),
            &[],
            &[super::knowledge::evidence(last, "案", Proof::Case)],
        )
    };
    let made = applied(super::proposal::propose(&store, &link, None));
    applied(super::proposal::withdraw(&store, made.items[0].obj));
    let (doc, item) = (obj(Kind::WmhDoc, 1), obj(Kind::Knowledge, 2));
    reread(&store, 1, doc, deny(&["codex"]));
    let made = Change::Create([(item, new(deny(&[]), &[doc]))].into());
    applied(change(&store, fresh(), vec![made]));
    applied(change(&store, fresh(), tighten([(item, deny(&["agy"]))])));
    let out = dir.join(format!("{name}-控え"));
    fs::create_dir(&out).unwrap();
    let copy = request(Operation::BackupCreate, Some(owner()));
    store.back_up(&copy, Some(&out)).unwrap();
    root
}

fn read(path: &Path) -> (Value, BTreeMap<String, Vec<Value>>) {
    let text = fs::read_to_string(path).unwrap();
    let mut lines = text
        .lines()
        .map(|own| serde_json::from_str::<Value>(own).unwrap());
    let head = lines.next().unwrap();
    let mut all = BTreeMap::<_, Vec<_>>::new();
    for own in lines {
        let table = own["table"].as_str().unwrap().to_owned();
        all.entry(table).or_default().push(own["row"].clone());
    }
    (head, all)
}

/// 書き出した値を、DBの型に戻す
fn cell(own: &Value) -> Cell {
    match own {
        Value::Null => Cell::Null,
        Value::Number(own) if own.is_i64() => Cell::Integer(own.as_i64().unwrap()),
        Value::Number(own) => Cell::Real(own.as_f64().unwrap()),
        Value::String(own) => Cell::Text(own.clone()),
        own => {
            let hex = own["hex"].as_str().unwrap();
            let byte = |at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap();
            Cell::Blob((0..hex.len()).step_by(2).map(byte).collect())
        }
    }
}

/// DBの全部の表と行が、型も値もそのままある。表の一覧は、DBから直に取る。後から足した表も漏れない
#[test]
fn every_row_of_every_table_comes_back() {
    let dir = TempDir::new("export");
    let root = filled(&dir, "root");
    let conn = raw(&root);
    // 今の形にない表、型、キーのない表、行のない表
    conn.execute_batch(
        "CREATE TABLE later(b BLOB, r REAL, i INTEGER, t TEXT, x TEXT AS (t || '計算'));
         INSERT INTO later VALUES (x'00ff', 1.0, -9223372036854775808, ''), (x'', 0.1, 9223372036854775807, NULL);
         CREATE TABLE empty(a TEXT PRIMARY KEY) WITHOUT ROWID;",
    )
    .unwrap();
    let to = dir.join("all.jsonl");
    let done = write_to(&patient(&root), id(OP), &to).unwrap();
    let (head, mut all) = read(&to);
    // 書き終えた印だけは、書いた後に付く
    for own in all.get_mut("copies").unwrap() {
        if own["op_id"] == OP {
            assert_eq!(
                (own["done"].take(), own["sha256"].take()),
                (0.into(), Value::Null)
            );
            (own["done"], own["sha256"]) =
                (1.into(), done.file.as_ref().unwrap().sha256.clone().into());
        }
    }
    let sql =
        "SELECT name FROM sqlite_schema WHERE type = 'table' AND substr(name, 1, 7) <> 'sqlite_'";
    let mut names = conn.prepare(sql).unwrap();
    let names: Vec<String> = names
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(
        names.len() == crate::schema::tables().count() + 2 && names.contains(&"later".into()),
        "{names:?}"
    );
    assert_eq!(head["tables"].as_object().unwrap().len(), names.len());
    for name in &names {
        let mut found = conn.prepare(&format!("SELECT * FROM {name}")).unwrap();
        let columns: Vec<String> = found.column_names().map(String::from).collect();
        let hidden = |column: &str| -> bool {
            let sql = "SELECT hidden > 0 FROM pragma_table_xinfo(?1) WHERE name = ?2";
            conn.query_row(sql, [name, column], |row| row.get(0))
                .unwrap()
        };
        let kept: Vec<(usize, &String)> = columns
            .iter()
            .enumerate()
            .filter(|(_, own)| !hidden(own))
            .collect();
        let rows = found.query_map([], |row| {
            Ok(kept
                .iter()
                .map(|(at, _)| row.get::<_, Cell>(*at).unwrap())
                .collect::<Vec<_>>())
        });
        let mut wanted: Vec<_> = rows
            .unwrap()
            .map(Result::unwrap)
            .map(|own| format!("{own:?}"))
            .collect();
        let rows = all.remove(name).unwrap_or_default();
        assert_eq!(head["tables"][name], rows.len(), "{name}");
        let mut got = Vec::new();
        for row in &rows {
            assert_eq!(row.as_object().unwrap().len(), kept.len(), "{name}");
            got.push(format!(
                "{:?}",
                kept.iter()
                    .map(|(_, own)| cell(&row[own.as_str()]))
                    .collect::<Vec<_>>()
            ));
        }
        wanted.sort();
        got.sort();
        assert_eq!(got, wanted, "{name}");
    }
    assert!(all.is_empty());
    assert_eq!((&head["objects"], done.objects), (&6.into(), 6));
    assert_eq!(head["generation"], GENERATION);
}

/// 書いている間も、変更は待たない。書き出すのは、始めた時の内容だけ
#[test]
fn a_change_is_not_held_up_and_not_mixed_in() {
    let dir = TempDir::new("export-during");
    let root = filled(&dir, "root");
    let other = root.clone();
    interrupt("export:reading", move || {
        applied(entry::put(
            &store(&other, Duration::ZERO),
            fresh(),
            "後の目印",
        ));
    });
    let to = dir.join("all.jsonl");
    write_to(&patient(&root), fresh(), &to).unwrap();
    let (head, all) = read(&to);
    for (name, rows) in &all {
        assert_eq!(head["tables"][name], rows.len(), "{name}");
    }
    assert_eq!(all["entries"].len(), 1);
    assert!(!fs::read_to_string(&to).unwrap().contains("後の目印"));
}

/// 途中で止まれば、送り直しは、残ったものを示して断り、触れない。書き終えていれば、最初の返事を返す。
/// 書いた後に変わったファイルには、成功を返さない
#[test]
fn a_stopped_export_is_neither_continued_nor_cleaned() {
    let dir = TempDir::new("export-stop");
    let base = filled(&dir, "base");
    std::thread::scope(|scope| {
        for point in POINTS.iter().filter(|own| own.starts_with("export:")) {
            let root = dir.join(point.replace(':', "-"));
            copy_to(&base, &root);
            scope.spawn(move || {
                let store = patient(&root);
                let to = root.join("外.jsonl");
                let task = ("export", to.to_str().unwrap());
                let mut child = Process::start(&root, Some(point), Some(task));
                child.wait_for(REACHED);
                child.kill();
                let new = root.join("外.jsonl.new");
                let left: Vec<PathBuf> = [&to, &new]
                    .into_iter()
                    .filter(|own| own.exists())
                    .cloned()
                    .collect();
                let bytes: Vec<_> = left.iter().map(|own| fs::read(own).unwrap()).collect();
                let again = write_to(&store, id(OP), &to);
                assert_eq!(
                    again,
                    Err(ChangeError::CopyIncomplete(left.clone())),
                    "{point}"
                );
                assert_eq!(
                    left.iter()
                        .map(|own| fs::read(own).unwrap())
                        .collect::<Vec<_>>(),
                    bytes
                );
                left.iter().for_each(|own| fs::remove_file(own).unwrap());

                let op = fresh();
                let own = write_to(&store, op, &to).unwrap();
                let first = |own: &Exported| (own.at, own.objects, own.file.clone());
                assert_eq!(first(&write_to(&store, op, &to).unwrap()), first(&own));
                // 今ここにあるのは、後の操作のもの。前の操作の残りとしては示さない
                assert_eq!(
                    write_to(&store, id(OP), &to),
                    Err(ChangeError::CopyIncomplete(vec![]))
                );
                let text = fs::read_to_string(&to).unwrap();
                fs::write(&to, text + "\n").unwrap();
                let changed = write_to(&store, op, &to);
                assert!(matches!(changed, Err(ChangeError::CopyIncomplete(_))));
            });
        }
    });
}

/// 今あるファイルと、書いている間に人が置いたファイルは、上書きも削除もしない。人だけが行える（KBP-37）
#[test]
fn kbp_37_an_export_never_replaces_a_file() {
    let dir = TempDir::new("export-taken");
    let root = filled(&dir, "root");
    let store = patient(&root);
    let to = dir.join("all.jsonl");
    let refused = |reason: Reason| Err(ChangeError::Refused(reason.into()));
    for name in ["all.jsonl", "all.jsonl.new"] {
        fs::write(dir.join(name), "人が置いたもの").unwrap();
        assert_eq!(write_to(&store, fresh(), &to), refused(Reason::FileTaken));
        fs::remove_file(dir.join(name)).unwrap();
    }
    let theirs = to.clone();
    interrupt("export:written", move || {
        fs::write(theirs, "人が置いたもの").unwrap()
    });
    assert!(write_to(&store, fresh(), &to).is_err());
    assert_eq!(fs::read_to_string(&to).unwrap(), "人が置いたもの");
    assert!(!dir.join("all.jsonl.new").exists());

    let thread = Request {
        given: kbp_rules::actors::Given {
            actor_arg: Some(Claim::Thread(fresh())),
            ..Default::default()
        },
        ..request(Operation::Export, None)
    };
    let other = dir.join("other.jsonl");
    assert_eq!(
        store.export(&thread, &other, "0.9"),
        refused(Reason::ExportNeedsPerson)
    );
    assert!(!other.exists());
}

/// 書き出したファイルを権限で読めないだけなら、そろっていないとは答えない
#[test]
fn an_export_that_cannot_be_read_for_a_while_is_not_called_incomplete() {
    let dir = TempDir::new("export-shut");
    let root = filled(&dir, "root");
    let store = patient(&root);
    let to = dir.join("外.jsonl");
    let op = fresh();
    let own = write_to(&store, op, &to).unwrap();
    let held = shut(&to);
    let again = write_to(&store, op, &to);
    let unread = matches!(again, Err(ChangeError::Store(StoreError::Unavailable(_))));
    assert!(unread, "{again:?}");
    drop(held);
    assert_eq!(write_to(&store, op, &to).map(|own| own.file), Ok(own.file));
}
