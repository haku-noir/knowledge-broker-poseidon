//! 写しを入れる途中の停止の試験。見本は架空のもの（`archive/sample/`）。

use kbp_rules::change::Operation;
use kbp_rules::ids::Ulid;
use kbp_rules::visibility::Reader;
use serde_json::json;

use super::change::{OP, dump, fresh, id, owner, request};
use super::scopes::deny;
use super::*;
use crate::{CopyError, Done, read_copies};

pub fn put(store: &Store, op: Ulid) -> Result<Done, CopyError> {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../archive/sample");
    let mut own = request(Operation::ArchiveAdd, Some(owner()));
    own.op = op;
    let read = read_copies(&from, false);
    let value = deny(&[]);
    store.add_copies(&own, &json!(["写し"]), &from, read, &mut fresh, &value)
}

/// 2か所のファイルと一覧が、台帳の2件とそろっているか
fn whole(store: &Store, root: &Path, point: &str) {
    let found = store.verify_copies(&Reader::Human).unwrap();
    assert_eq!(found.checked, 2, "{point}");
    assert_eq!((found.differ, found.unlisted), (vec![], vec![]), "{point}");
    for place in ["archive", "backups/archive"] {
        let list = fs::read_to_string(folder(root).join(place).join("manifest.jsonl"));
        assert_eq!(list.unwrap().lines().count(), 2, "{point}: {place}");
    }
}

/// KBP-4、KBP-5。ファイルを置く前、置いた後、DBに書く前、後のどこで止めても、台帳は全部あるか、何もない。
/// 送り直せば、2か所のファイルと台帳がそろう
#[test]
fn kbp_4_adding_copies_stopped_anywhere_is_finished_by_sending_again() {
    let dir = TempDir::new("archive-stop");
    let points = [
        "archive:staged",
        "archive:placed",
        "archive:listed",
        "change:part:1",
        "change:part:9",
        "change:applied",
        "change:committed",
    ];
    let run = |points: &[&str]| {
        for point in points {
            let root = made(&dir, &point.replace(':', "-"));
            let store = patient(&root);
            let before = dump(&store);
            let mut child = Process::start(&root, Some(point), Some(("archive", "")));
            child.wait_for(REACHED);
            child.kill();
            let saved = *point == "change:committed";
            assert_eq!(dump(&store) == before, !saved, "{point}");
            let again = put(&store, id(OP)).unwrap();
            assert_eq!(matches!(again, Done::Replayed(_)), saved, "{point}");
            whole(&store, &root, point);
        }
    };
    std::thread::scope(|scope| {
        points
            .chunks(2)
            .for_each(|own| drop(scope.spawn(|| run(own))));
    });
}
