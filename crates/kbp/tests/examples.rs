//! 約束の例（`contracts/kbp-io/examples/`）を、そのまま呼んで比べる。WMHの要る `init.ok`、`init.admin-unknown`、
//! `init.automation-is-agent`、`init.wmh-mismatch` は、`stand_in.rs` で比べる。

mod common;

use common::Place;
use common::example::{example, replaced, same};
use serde_json::json;

#[test]
fn version_matches_the_example() {
    let mut own = example("version.ok");
    own["stdout"]["data"]["product"] = json!(env!("CARGO_PKG_VERSION"));
    same(&Place::new().with(&[]), &own);
}

#[test]
fn init_matches_the_examples() {
    let place = Place::new();
    let ours = place.path("ours").replace('\\', "/");
    let other = place.path("other").replace('\\', "/");
    let made = replaced(&example("init.alone"), &[("D:/cosmos", &ours)]);
    let to = [("D:/cosmos", &*other), ("E:/cosmos", &*ours)];
    let refused = replaced(&example("init.other-place"), &to);
    same(&place.with(&[]), &made);
    let got = same(&place.with(&[]), &refused);
    // 約束が場所を示す所は、文も比べる
    let (got, wanted) = (&got["error"]["message"], &refused["stdout"]["error"]);
    assert_eq!(*got, wanted["message"]);
    assert!(!place.dir.join("other").exists());
}
