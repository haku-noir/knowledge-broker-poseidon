//! 投入と、対象が使った参照の保存の試験。

use kbp_rules::change::{Operation, Outcome, Request};
use kbp_rules::entry::{self, Capture, capture};
use kbp_rules::ids::Ulid;
use kbp_rules::refs::Ref;
use kbp_rules::visibility::{Conversation, External, Reader, Scope};
use serde_json::json;

use super::change::{OP, applied, dump, fresh, id, owner, request, source};
use super::*;
use crate::{ChangeError, Done, Found, Shown};

/// 発端と `refs` に、パス、見出し、形の分からない参照のある投入。文字には、どれも `目印` が入る
pub fn put(store: &Store, op: Ulid, body: &str) -> Result<Done, ChangeError> {
    let own = Request {
        op,
        source: Some(source("wp:goal/目印")),
        ..request(Operation::Capture, Some(owner()))
    };
    let refs = [
        "new:目印",
        "git:1111aaaa@2222bbbb:目印.md#sec=目印",
        "wmh:task/01QAP4EMF01XGQQACED87M4S8Q",
    ];
    let given = Capture {
        body: body.into(),
        refs: refs.map(|own| Ref::parse(own).unwrap()).into(),
        basis: Vec::new(),
        own: Scope {
            external: External::None,
            ..Scope::OPEN
        },
    };
    store.change(
        &own,
        &json!({"body": body}),
        |now| -> Result<Outcome, ChangeError> {
            let conversation = Some(Conversation::NoFile);
            capture(&mut fresh, &own, &given, conversation, |own| {
                Ok(now.known(own)?)
            })
        },
    )
}

/// `basis` を元にした投入
pub fn put_on(store: &Store, basis: &[Ref]) -> Result<Done, ChangeError> {
    let own = Request {
        op: fresh(),
        ..request(Operation::Capture, Some(owner()))
    };
    let given = Capture {
        body: "甲の話、気づき".into(),
        refs: Vec::new(),
        basis: basis.into(),
        own: Scope::OPEN,
    };
    store.change(&own, &json!({}), |now| {
        let conversation = Some(Conversation::NoFile);
        capture(&mut fresh, &own, &given, conversation, |own| {
            Ok::<_, ChangeError>(now.known(own)?)
        })
    })
}

/// 人が本人として、不要にする
pub fn drop(store: &Store, all: &[Obj]) -> Result<Done, ChangeError> {
    let mut own = request(Operation::EntryDrop, Some(owner()));
    (own.op, own.given.reader_arg) = (fresh(), Some(Reader::Human));
    store.change(&own, &json!({}), |now| -> Result<Outcome, ChangeError> {
        let all = all.iter().map(|own| Ok((own.id(), now.entry(own.id())?)));
        let all = all.collect::<Result<Vec<_>, StoreError>>()?;
        let talk = Some(Conversation::NoFile);
        Ok(entry::drop(&mut fresh, &own, &all, "乙の話", talk)?)
    })
}

fn rows(store: &Store, table: &str) -> Vec<String> {
    let all = dump(store).into_iter();
    all.filter(|row| row.starts_with(&format!("{table} ")))
        .collect()
}

/// KBP-4、KBP-5。途中のどこで強制終了しても、送り直せば、投入は1件だけ。保存した直後なら、最初の返事が返る
#[test]
fn kbp_5_a_capture_stopped_midway_is_saved_once() {
    let dir = TempDir::new("capture-stop");
    // 書く行は、操作と発端の文字、本文、値、投入、参照の文字3つと参照4つの、12
    let parts = (1..=12).map(|at| format!("change:part:{at}"));
    let named = ["change:decided", "change:applied", "change:committed"].map(String::from);
    std::thread::scope(|scope| {
        for point in parts.chain(named) {
            let root = made(&dir, &point.replace(':', "-"));
            scope.spawn(move || {
                let store = patient(&root);
                let before = dump(&store);
                let mut child = Process::start(&root, Some(&point), Some(("capture", "")));
                child.wait_for(REACHED);
                child.kill();
                let saved = point == "change:committed";
                assert_eq!(dump(&store) == before, !saved, "{point}");
                let again = put(&store, id(OP), "架空の気づき");
                assert_eq!(
                    matches!(again, Ok(Done::Replayed(_))),
                    saved,
                    "{point}: {again:?}"
                );
                let Ok(Done::Applied(reply) | Done::Replayed(reply)) = again else {
                    panic!("{point}");
                };
                let kept = rows(&store, "entries");
                let own = reply.items[0].obj.id().to_string();
                assert!(
                    kept.len() == 1 && kept[0].contains(&own),
                    "{point}: {kept:?}"
                );
            });
        }
    });
}

/// 書かれた文字は `texts` にだけある。投入と参照は、書き換えも消しもできない（KBP-2）
#[test]
fn kbp_2_words_are_only_in_texts_and_entries_never_change() {
    let dir = TempDir::new("capture-words");
    let root = made(&dir, "root");
    let store = patient(&root);
    let entry = applied(put(&store, fresh(), "目印。")).items[0].obj;
    applied(drop(&store, &[entry]));
    for row in dump(&store) {
        assert!(!row.contains("目印") || row.starts_with("texts "), "{row}");
    }
    assert_eq!(
        (rows(&store, "texts").len(), rows(&store, "refs").len()),
        (7, 4)
    );
    let conn = raw(&root);
    let edits = [
        "UPDATE entries SET body = (SELECT id FROM texts LIMIT 1)",
        "UPDATE entries SET id = '01QAP30VM0WSGZ9J9NX2JTGCT9'",
        "UPDATE entries SET rev = 5000",
        "DELETE FROM entries",
        "INSERT OR REPLACE INTO entries(id, body, op_id, changed) SELECT id, body, op_id, changed FROM entries",
        "UPDATE refs SET ref = 'x'",
        "DELETE FROM refs",
        "UPDATE entry_results SET act = 'used'",
        "DELETE FROM entry_results",
        "INSERT OR REPLACE INTO entry_results(entry, n, act, reason, op_id) SELECT entry, n, act, reason, op_id FROM entry_results",
        "INSERT OR REPLACE INTO refs(obj, role, n, ref, op_id) SELECT obj, role, n, ref, op_id FROM refs",
    ];
    let before = dump(&store);
    for edit in edits {
        assert!(conn.execute(edit, []).is_err(), "{edit}");
    }
    assert!(dump(&store) == before);
}

/// 文字を消した投入も開ける。全体を消した参照も、参照の形で返る
#[test]
fn an_entry_with_erased_words_can_be_read() {
    let dir = TempDir::new("capture-erased");
    let root = made(&dir, "root");
    let store = patient(&root);
    let entry = applied(put(&store, fresh(), "目印。")).items[0].obj;
    let erase = "UPDATE texts SET body = '［消去］', erasures = 1 WHERE body LIKE '%目印%'";
    raw(&root).execute(erase, []).unwrap();
    let read = store.view(&Reader::AnyAi, |view| view.entry(entry.id()));
    let Ok(Found::Shown(own)) = read else {
        panic!("開けない");
    };
    let refs = own.refs.iter().flatten().map(Shown::to_string);
    let refs: Vec<String> = refs.collect();
    let git = "git:1111aaaa@2222bbbb:［消去］#［消去］";
    let task = "wmh:task/01QAP4EMF01XGQQACED87M4S8Q";
    assert_eq!(refs, ["erased:［消去］", git, task]);
    assert_eq!(
        (&*own.body, own.source.flatten().unwrap().to_string()),
        ("［消去］", "erased:［消去］".into())
    );
}
