//! 見直しの印の保存の試験。無作為の列には、`restore.rs` と `review.rs` の試験で混ぜる。

use kbp_rules::change::Operation;
use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::{Proof, Relation, relate};
use kbp_rules::mark::{Act, Mark, mark};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::visibility::Reader;
use serde_json::json;

use super::change::{applied, dump, fresh, owner, request};
use super::knowledge::{adopt, evidence, made, prove, revs, talk, write};
use super::scopes::{deny, obj, reread, rows, tighten};
use super::*;
use crate::{ChangeError, Done};

/// 印を付けるか、消す
pub fn put(store: &Store, of: Ulid, act: Act) -> Result<Done, ChangeError> {
    let operation = match act {
        Act::Add => Operation::MarkAdd,
        Act::Clear(_) => Operation::MarkClear,
    };
    let mut own = request(operation, Some(owner()));
    own.given.reader_arg = Some(Reader::Human);
    store.change(&own, &json!({}), |now| {
        let (now, why) = (now.marked(of)?, "甲の話、乙の話");
        let done = mark(&mut fresh, &own, now.as_ref(), None, act, why, talk());
        done.map_err(ChangeError::from)
    })
}

/// 印を、無作為に付けるか消す
pub fn any(store: &Store, roll: &mut dyn FnMut(u32) -> u32) {
    let all = rows(store, "SELECT id FROM knowledge");
    let of = Ulid::parse(&all[roll(all.len() as u32) as usize]).unwrap();
    let act = match roll(5) {
        0 => Act::Clear(None),
        1 => Act::Clear(Some(Mark::Counter)),
        _ => Act::Add,
    };
    match put(store, of, act) {
        Err(ChangeError::Refused(own)) => {
            assert!([Reason::MarkHeld, Reason::NoMark].contains(&own.reason));
        }
        done => {
            // 控えから戻して狭まっていた知識なら、「元に戻す」変更案も続く
            let done = applied(done);
            let asked: Vec<_> = done.asked.iter().map(|own| (own.0, own.1.id())).collect();
            let more: Vec<_> = done.items[1..].iter().map(|own| (own.obj, of)).collect();
            assert_eq!((done.items[0].obj.id(), more), (of, asked));
        }
    }
}

/// 反例と矛盾の印は、足されたことのある根拠と関係から決めたものと、過不足なく同じ。消していないものは、重ならない
pub fn check(store: &Store, why: &str) {
    let expected = "SELECT knowledge || ' counter ' || cause FROM evidence WHERE role = 'counter'
                    UNION SELECT knowledge || ' conflict kbp:knowledge/' || other FROM relations
                      WHERE kind = 'conflict'
                    UNION SELECT other || ' conflict kbp:knowledge/' || knowledge FROM relations
                      WHERE kind = 'conflict' ORDER BY 1";
    let found = "SELECT DISTINCT knowledge || ' ' || kind || ' ' || CASE kind
                   WHEN 'conflict' THEN substr(cause, 1, instr(cause, '@') - 1) ELSE cause END
                 FROM review_marks WHERE kind IN ('counter', 'conflict') ORDER BY 1";
    assert_eq!(rows(store, found), rows(store, expected), "{why}");
    let twice = "SELECT knowledge FROM review_marks WHERE cleared IS NULL
                 GROUP BY knowledge, kind, cause HAVING count(*) > 1";
    assert_eq!(rows(store, twice), [""; 0], "{why}");
}

/// 一つの操作で、番号は1つだけ上がる。理由の値が厳しくなれば、持っている知識の番号も上がる。消した後は書き換えられない
#[test]
fn marks_raise_the_number_once_and_never_change() {
    let dir = TempDir::new("marks");
    let root = super::made(&dir, "root");
    let store = patient(&root);
    let report = obj(Kind::WmhReport, 1);
    reread(&store, 1, report, deny(&[]));
    let [k, near] = [(); 2].map(|()| made(&store, &write("元", deny(&[]), &[])));
    let all = || {
        let all = revs(&raw(&root));
        [k, near].map(|own| all[&format!("kbp:knowledge/{}", own.id())].0)
    };
    applied(prove(&store, k, &[evidence(report, "反", Proof::Counter)]));
    assert_eq!(all(), [2, 1]);
    // 矛盾の関係は、相手の番号も上げ、相手も、変わったものとして返す
    let tie = [(Relation::Conflict, near)];
    let done = applied(adopt(&store, |_, _| Ok(relate(&mut fresh, k, None, &tie)?)));
    assert_eq!(all(), [3, 2]);
    let items: Vec<_> = done.items.iter().map(|own| (own.obj, own.rev)).collect();
    assert_eq!(items, [(k, Some(3)), (near, Some(2))]);
    check(&store, "付けた後");

    applied(put(&store, k.id(), Act::Add));
    applied(put(&store, k.id(), Act::Clear(None)));
    assert_eq!(all(), [5, 2]);
    let live = "SELECT kind FROM review_marks WHERE cleared IS NULL";
    assert_eq!(rows(&store, live), ["conflict"]);
    applied(put(&store, near.id(), Act::Add));
    let reason = "SELECT max(reason_own) FROM review_marks WHERE cleared IS NULL";
    let reason = Obj::parse(&rows(&store, reason)[0]).unwrap();
    let tight = tighten([(reason, deny(&["codex"]))]);
    applied(super::scopes::change(&store, fresh(), tight));
    assert_eq!(all(), [5, 4]);

    let conn = raw(&root);
    let before = dump(&store);
    for (edit, why) in [
        ("DELETE FROM review_marks", "消せない"),
        ("UPDATE review_marks SET kind = 'scope'", "一度だけ"),
        (
            "UPDATE review_marks SET cleared = NULL, cleared_reason = NULL",
            "一度だけ",
        ),
    ] {
        let error = conn.execute(edit, []).unwrap_err().to_string();
        assert!(error.contains(why), "{edit} {error}");
    }
    assert!(dump(&store) == before);
}
