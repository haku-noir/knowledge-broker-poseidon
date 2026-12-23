//! WMHで種別を確かめる操作を、代役のWMHで確かめる。
//!
//! 製品に試験だけの入口は作らないので、この試験の実行ファイルが、代役を渡した `kbp` にもなる。
//! 引数を `kbp` と同じにするため、試験の一覧と `main` を自分で持つ。

mod common;

use std::process::ExitCode;

use common::example::{example, replaced, same};
use common::{Caller, OWNER, Place};
use kbp_rules::actors::ActorKind;
use kbp_rules::ids::Ulid;
use serde_json::{Value, json};

/// これがあれば、代役を渡した `kbp` として動く
const AS_KBP: &str = "KBP_TEST_STAND_IN";

const ADMIN: &str = "wmh:actor/01QAP30VM0M9AH7HZ0YVNAG2HK";
const AUTOMATION: &str = "wmh:actor/01QAP386009DMAPE27ZVD7TV32";
const AGENT: &str = "wmh:actor/01QAP36BD0GTZ9MNBP5MRPMC16";
/// 代役も知らない
const UNKNOWN: &str = "wmh:actor/01QAP34GT0EBFWZC64E2P2AQ6Y";
const OP: &str = "01QAP8QZ00YYPN7BZNJT28ZW04";

fn kind_of(id: Ulid) -> Option<ActorKind> {
    match &*format!("wmh:actor/{id}") {
        ADMIN => Some(ActorKind::Person),
        AUTOMATION => Some(ActorKind::Automation),
        AGENT => Some(ActorKind::Agent),
        _ => None,
    }
}

fn main() -> ExitCode {
    if std::env::var_os(AS_KBP).is_some() {
        return kbp::main(kind_of);
    }
    init_matches_the_example();
    a_wmh_actor_is_added_only_when_the_kind_is_known();
    names_are_linked_one_to_one();
    ExitCode::SUCCESS
}

fn with_stand_in(place: &Place) -> Caller<'_> {
    let mut own = place.with(&[(AS_KBP, "1")]);
    own.program = std::env::current_exe().unwrap();
    own
}

fn init_matches_the_example() {
    let place = Place::new();
    let ours = place.path("ours").replace('\\', "/");
    let config = place.root_of("APPDATA");
    std::fs::create_dir_all(&config).unwrap();
    let text = format!("data_root = \"{ours}\"\n");
    std::fs::write(config.join("cosmos.toml"), &text).unwrap();
    let own = replaced(&example("init.ok"), &[("D:/cosmos", &ours)]);
    let first = same(&with_stand_in(&place), &own);
    // KBP-5。一度できていれば、WMHに届かなくても、再送には最初の返事を返す
    assert_eq!(same(&place.with(&[]), &own), first);
}

fn listed(own: &Caller) -> Value {
    own.ok("actor list", &[], None)["data"]["items"].take()
}

/// WMHにつないだ領域と、代役
fn connected(place: &Place) -> Caller<'_> {
    let own = with_stand_in(place);
    let args = ["--admin", ADMIN, "--automation", AUTOMATION];
    own.ok("init", &args, None);
    own
}

fn a_wmh_actor_is_added_only_when_the_kind_is_known() {
    let place = Place::new();
    let own = connected(&place);
    let alone = place.with(&[]);
    let me = ["--as", ADMIN, "--actor"];
    let args = [&me[..], &[AGENT]].concat();
    alone.refused("actor add", &args, None, "unavailable");
    let made = own.ok("actor add", &args, None);
    let wanted =
        json!([{"ref": AGENT, "state": "active", "version": null, "rev": null, "made": true}]);
    assert_eq!(made["data"]["items"], wanted);
    // KBP-40
    let error = own.refused("actor add", &args, None, "blocked");
    assert_eq!(error["rule"], "KBP-40");
    let args = [&me[..], &[UNKNOWN]].concat();
    own.refused("actor add", &args, None, "unavailable");
    let name = ["--as", ADMIN, "--name", "名前", "--kind", "agent"];
    own.refused("actor add", &name, None, "not_permitted");

    // 覚えた種別で、読む相手を確かめる
    for (env, args, code) in [
        (
            vec![("KBP_ACTOR", AUTOMATION), ("KBP_FOR", "index")],
            vec![],
            None,
        ),
        (vec![("KBP_FOR", "human")], vec!["--as", ADMIN], None),
        (vec![("KBP_FOR", "human")], vec![], Some("invalid_input")),
        (
            vec![("KBP_FOR", "human")],
            vec!["--as", AGENT],
            Some("not_permitted"),
        ),
        (
            vec![("KBP_FOR", "index")],
            vec!["--as", AGENT],
            Some("not_permitted"),
        ),
        (
            vec![("KBP_FOR", "human")],
            vec!["--as", UNKNOWN],
            Some("unavailable"),
        ),
        (vec![("KBP_ACTOR", ADMIN)], vec![], Some("invalid_input")),
    ] {
        let own = place.with(&env);
        match code {
            None => drop(own.ok("actor list", &args, None)),
            Some(code) => drop(own.refused("actor list", &args, None, code)),
        }
    }
    let kinds = json!([
        {"ref": ADMIN, "actor_kind": "person", "linked_to": null, "automation": false},
        {"ref": AGENT, "actor_kind": "agent", "linked_to": null, "automation": false},
        {"ref": AUTOMATION, "actor_kind": "automation", "linked_to": null, "automation": true},
    ]);
    assert_eq!(listed(&alone), kinds);
}

fn names_are_linked_one_to_one() {
    let place = Place::new();
    place.init();
    let own = with_stand_in(&place);
    let me = format!("name:{OWNER}");
    let link = ["--as", &me, "--name", OWNER, "--actor", ADMIN, "--op", OP];
    let error = own.refused("actor link", &link, None, "invalid_input");
    assert_eq!(error["missing"][0]["field"], "automation");
    let link = [&link[..], &["--automation", AUTOMATION]].concat();
    let alone = place.with(&[]);
    alone.refused("actor link", &link, None, "unavailable");
    let first = own.ok("actor link", &link, None);
    let refs = [0, 1].map(|at| {
        let own = &first["data"]["items"][at];
        (own["ref"].clone(), own["made"].clone())
    });
    let wanted = [(json!(me), json!(false)), (json!(ADMIN), json!(true))];
    assert_eq!(refs, wanted);
    // KBP-5、KBP-40
    assert_eq!(alone.ok("actor link", &link, None), first);
    let again = ["--as", ADMIN, "--name", OWNER, "--actor", ADMIN];
    let error = own.refused("actor link", &again, None, "blocked");
    assert_eq!(error["rule"], "KBP-40");

    let all = listed(&alone);
    let named = all.as_array().unwrap().iter().find(|own| own["ref"] == me);
    assert_eq!(named.unwrap()["linked_to"], ADMIN);
    // 人向けの表示にも、返したものの参照をすべて出す
    let text = place.run(&["actor", "list"]).stdout;
    for own in [&*me, ADMIN, AUTOMATION] {
        assert!(text.contains(own), "{text}");
    }
}
