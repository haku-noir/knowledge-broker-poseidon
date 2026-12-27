//! 凍結した取り込み元。架空のリポジトリを一時フォルダに作り、コマンドを起動して確かめる。

mod common;

use std::collections::BTreeMap;
use std::fs;

use common::repos::*;
use common::{Caller, Place};
use serde_json::{Value, json};

/// どの文書にもある語
const WORD: &str = "架空の語";

fn doc(title: &str) -> String {
    format!("# {title}\n\n{WORD}。\n")
}

/// `甲` の枝 `branch` に、日時 `at` のコミットを足す。`from` が空なら、初めのコミット
fn put(place: &Place, branch: &str, from: &str, at: u64, files: &[(&str, &str)]) {
    let bodies: Vec<_> = files.iter().map(|own| doc(own.1)).collect();
    let files = files.iter().zip(&bodies);
    let files: Vec<Change> = files.map(|(own, body)| file(own.0, body)).collect();
    commit_at(place, "甲", branch, from, &files, at);
}

fn repo(place: &Place, args: &[&str]) -> String {
    git(place, &[&["-C", "甲"], args].concat())
}

fn with_me(own: &Caller, op: &str, args: &[&str]) -> Value {
    let me = me();
    own.ok(op, &[args, &["--as", &me]].concat(), None)
}

/// 取り込み元が一つのときの `sync` の行
fn sync(own: &Caller, args: &[&str]) -> Value {
    with_me(own, "sync", args)["data"]["items"][0].take()
}

fn counts(own: &Value) -> Value {
    json!([own["result"], own["added"], own["changed"], own["removed"]])
}

/// 欄の文書の、パスごとの、枝と、ほかの版の数
fn found(own: &Caller, column: &str) -> BTreeMap<String, (Value, Value)> {
    let done = with_me(own, "search", &[WORD, "--limit", "50"]);
    let items = done["data"][column]["items"].as_array().unwrap().iter();
    items
        .map(|own| {
            assert_eq!(own["frozen"], json!(column == "past"), "{own}");
            let path = own["ref"].as_str().unwrap().rsplit(':').next().unwrap();
            let of = (own["branch"].clone(), own["other_versions"].clone());
            (path.into(), of)
        })
        .collect()
}

fn expected(all: &[(&str, Option<&str>, u32)]) -> BTreeMap<String, (Value, Value)> {
    let all = all.iter();
    all.map(|(path, branch, others)| ((*path).into(), (json!(branch), json!(others))))
        .collect()
}

/// 本線のほかに、枝にだけある文書、枝で中身の違う文書、本線で消えた文書、同じ日時の枝、本線ではリンクのパス
fn branched(place: &Place) {
    let link: Change = ("120000", "docs/link.md", Some(b"a.md"));
    let body = |title| doc(title);
    let (a, gone) = (body("本線の甲"), body("消える"));
    let first = [file("docs/a.md", &a), file("docs/gone.md", &gone), link];
    commit_at(place, "甲", "main", "", &first, 1_700_000_000);
    #[rustfmt::skip]
    put(place, "old", "main", 1_800_000_000, &[("docs/a.md", "枝の甲"), ("docs/only.md", "前の乙")]);
    #[rustfmt::skip]
    put(place, "new", "main", 1_850_000_000, &[
        ("docs/a.md", "枝の甲"), ("docs/only.md", "後の乙"), ("docs/extra.md", "丙"), ("docs/link.md", "丁"),
    ]);
    let less: [Change; 1] = [("", "docs/gone.md", None)];
    commit_at(place, "甲", "main", "main", &less, 1_700_000_100);
    put(
        place,
        "b-same",
        "main",
        1_760_000_000,
        &[("docs/same.md", "戊の二")],
    );
    put(
        place,
        "a-same",
        "main",
        1_760_000_000,
        &[("docs/same.md", "戊の一")],
    );
    // ネットから取った枝、タグ、それを指すだけの枝は、読まない
    put(
        place,
        "away",
        "main",
        1_880_000_000,
        &[("docs/away.md", "己")],
    );
    repo(place, &["update-ref", "refs/remotes/origin/away", "away"]);
    repo(place, &["tag", "kept", "away"]);
    repo(place, &["branch", "-q", "-D", "away"]);
    repo(
        place,
        &[
            "symbolic-ref",
            "refs/heads/alias",
            "refs/remotes/origin/away",
        ],
    );
}

#[test]
fn every_local_branch_of_a_frozen_collection_is_read() {
    let place = place();
    let own = person(&place);
    branched(&place);
    run(&own, "collection add", &[], new("甲", &place.path("甲")));
    run(&own, "collection freeze", &["甲"], Value::Null);
    let done = sync(&own, &[]);
    assert_eq!(counts(&done), json!(["read", 5, 0, 0]), "{done}");
    assert_eq!(done["skipped"], 1, "{done}");
    assert_eq!(done["commit"], repo(&place, &["rev-parse", "main"]));
    let all = expected(&[
        ("docs/a.md", None, 1),
        ("docs/only.md", Some("new"), 1),
        ("docs/extra.md", Some("new"), 0),
        ("docs/gone.md", Some("new"), 0),
        ("docs/same.md", Some("a-same"), 1),
    ]);
    assert_eq!(found(&own, "past"), all);
    assert_eq!(found(&own, "documents"), BTreeMap::new());
    // 照合には出ない（KBP-25）
    let matched = with_me(&own, "match", &["--text", WORD]);
    assert_eq!(matched["data"]["items"], json!([]), "{matched}");
    assert!(!matched.to_string().contains("git:"), "{matched}");
}

/// 本線の `docs/a.md` と、枝 `new` の、中身の違う `docs/a.md` と `docs/b.md`。凍結して読んだ後
fn frozen(place: &Place) -> Caller<'_> {
    let own = person(place);
    put(place, "main", "", 1_700_000_000, &[("docs/a.md", "甲")]);
    let more = [("docs/a.md", "枝の甲"), ("docs/b.md", "乙")];
    put(place, "new", "main", 1_800_000_000, &more);
    run(&own, "collection add", &[], new("甲", &place.path("甲")));
    run(&own, "collection freeze", &["甲"], Value::Null);
    sync(&own, &[]);
    own
}

/// 参照のコミットは、使った枝の先頭。開いた見出しも同じ
#[test]
fn a_document_of_a_branch_opens_with_its_branch() {
    let place = place();
    let own = frozen(&place);
    let tip = repo(&place, &["rev-parse", "new"]);
    let root = repo(&place, &["rev-list", "--max-parents=0", "main"]);
    let only = format!("git:{root}@{tip}:docs/b.md");
    let done = with_me(&own, "search", &["乙"]);
    assert_eq!(done["data"]["past"]["items"][0]["ref"], only, "{done}");
    let head = with_me(&own, "open", &[&only])["data"]["heading"].take();
    let seen = ["ref", "frozen", "branch", "other_versions", "changed"];
    let seen = seen.map(|name| head[name].clone());
    assert_eq!(json!(seen), json!([only, true, "new", 0, null]), "{head}");
    let listed = place.with(&[("KBP_FOR", "ai:claude")]);
    let listed = listed.ok("collection list", &[], None);
    assert_eq!(listed["data"]["items"][0]["frozen"], true);
}

/// 消す前に示す元の文書は、その枝のコミットで開ける
#[test]
fn kbp_21_a_document_of_a_branch_is_shown_with_its_commit() {
    let place = place();
    let own = frozen(&place);
    let me = me();
    let args = "redact --match - --dry-run --for human --json --as".split(' ');
    let args: Vec<_> = args.chain([&*me]).collect();
    let looked = own.reply("redact", &args, Some("# 乙"));
    let tip = repo(&place, &["rev-parse", "new"]);
    let shown = &looked["data"]["outside"];
    let [one] = &shown.as_array().unwrap()[..] else {
        panic!("{looked}");
    };
    assert_eq!(one["kind"], "original");
    let to = one["place"].as_str().unwrap();
    assert!(to.contains(&tip) && to.ends_with(":docs/b.md"), "{to}");
    with_me(&own, "open", &[to, "--level", "3"]);
}

#[test]
fn a_frozen_collection_is_read_once() {
    let place = place();
    let own = frozen(&place);
    let all = found(&own, "past");
    put(&place, "new", "new", 1_890_000_000, &[("docs/c.md", "丙")]);
    assert_eq!(counts(&sync(&own, &[])), json!(["unchanged", 0, 0, 0]));
    assert_eq!(found(&own, "past"), all);
    let done = sync(&own, &["甲", "--rebuild"]);
    assert_eq!(counts(&done), json!(["read", 1, 0, 0]), "{done}");
    assert_eq!(found(&own, "past").len(), 3);
}

/// 型を変えれば、すべての枝を読み直す
#[test]
fn a_change_of_the_rules_reads_every_branch_again() {
    let place = place();
    let own = frozen(&place);
    let rules = json!([{"pattern": "docs/b.md", "class": "design"}]);
    run(&own, "collection edit", &["甲"], json!({"rules": rules}));
    assert_eq!(sync(&own, &[])["removed"], 1);
    let left = expected(&[("docs/b.md", Some("new"), 0)]);
    assert_eq!(found(&own, "past"), left);
}

/// 公開範囲は、枝の文書にも、読み直さずに効く
#[test]
fn a_change_of_the_scope_hides_a_branch_without_reading() {
    let place = place();
    let own = frozen(&place);
    let denied = json!({"all": "allow", "except": {"codex": "deny"}});
    let rules = json!([
        {"pattern": "docs/b.md", "class": "design", "ai": denied},
        {"pattern": "docs/**", "class": "document"},
    ]);
    run(&own, "collection edit", &["甲"], json!({"rules": rules}));
    let codex = place.with(&[("KBP_FOR", "ai:codex")]);
    let done = codex.ok("search", &[WORD], None);
    let items = done["data"]["past"]["items"].as_array().unwrap();
    assert_eq!(
        (items.len(), &items[0]["title"]),
        (1, &json!("甲")),
        "{done}"
    );
}

/// 外した後は、読み直すまでも、枝にだけある文書を返さない。読み直せば、本線だけになる
#[test]
fn a_thawed_collection_leaves_the_branches() {
    let place = place();
    let own = frozen(&place);
    run(&own, "collection freeze", &["甲", "--undo"], Value::Null);
    let kept = found(&own, "documents");
    assert_eq!(kept.keys().collect::<Vec<_>>(), ["docs/a.md"]);
    assert_eq!(found(&own, "past"), BTreeMap::new());
    let done = sync(&own, &[]);
    assert_eq!(counts(&done), json!(["read", 0, 0, 1]), "{done}");
    assert_eq!(done["removed_names"], json!(["docs/b.md"]));
    let one = expected(&[("docs/a.md", None, 0)]);
    assert_eq!(found(&own, "documents"), one);
}

const BROKEN: [&str; 4] = ["bad..name", "with space", "junk", "gone"];

/// 公開範囲の違う枝を持つ、凍結して読む前の取り込み元
fn secret(place: &Place) -> Caller<'_> {
    let own = person(place);
    put(place, "main", "", 1_700_000_000, &[("docs/a.md", "甲")]);
    let more = [("docs/内/b.md", "乙")];
    put(place, "hidden-topic", "main", 1_800_000_000, &more);
    let denied = json!({"all": "allow", "except": {"codex": "deny"}});
    let rules = json!([
        {"pattern": "docs/内/**", "class": "design", "ai": denied},
        {"pattern": "docs/**", "class": "document"},
    ]);
    let input = with(new("甲", &place.path("甲")), json!({"rules": rules}));
    run(&own, "collection add", &[], input);
    own
}

/// 読めない枝があれば、何も替えず、名前は全部のパスを送れる相手にだけ示す
#[test]
fn an_unreadable_branch_keeps_the_index() {
    let place = place();
    let own = secret(&place);
    sync(&own, &[]);
    run(&own, "collection freeze", &["甲"], Value::Null);
    let head = repo(&place, &["rev-parse", "main"]);
    let refs = place.dir.join("甲/.git/refs/heads");
    let gone = "0123456789012345678901234567890123456789";
    for (name, body) in BROKEN.iter().zip([&head, &head, "壊れた中身", gone]) {
        fs::write(refs.join(name), format!("{body}\n")).unwrap();
    }
    let done = sync(&own, &[]);
    assert_eq!(done["result"], "unreadable", "{done}");
    let named = done["unread"].as_str().unwrap();
    for name in BROKEN {
        assert!(named.contains(&format!("「{name}」")), "{named}");
    }
    let codex = place.with(&[("KBP_FOR", "ai:codex")]);
    for (op, args) in [("collection list", &[][..]), ("search", &[WORD])] {
        let text = codex.ok(op, args, None).to_string();
        assert!(text.contains("読めない枝がある"), "{op} {text}");
        let hidden = BROKEN.iter().chain(&["hidden-topic"]);
        assert!(hidden.clone().all(|own| !text.contains(own)), "{op} {text}");
    }
    // 前の索引のまま
    assert_eq!(found(&own, "past").len(), 1);

    for name in BROKEN {
        fs::remove_file(refs.join(name)).unwrap();
    }
    let done = sync(&own, &[]);
    assert_eq!(counts(&done), json!(["read", 1, 0, 0]), "{done}");
    assert_eq!(found(&own, "past").len(), 2);
}

/// 送れない文書の、枝の名前と件数は示さない
#[test]
fn a_hidden_branch_is_not_told() {
    let place = place();
    let own = secret(&place);
    run(&own, "collection freeze", &["甲"], Value::Null);
    let codex = place.with(&[("KBP_FOR", "ai:codex")]);
    let done = codex.ok("sync", &[], None)["data"]["items"][0].take();
    let seen = [&done["added"], &done["skipped_names"], &done["result"]];
    assert_eq!(json!(seen), json!([null, null, null]), "{done}");
    let done = codex.ok("search", &[WORD], None);
    assert!(!done.to_string().contains("hidden-topic"), "{done}");
    assert_eq!(done["data"]["past"]["items"].as_array().unwrap().len(), 1);
}

/// 手元にない中身があっても、もう一度は読まず、入れなかったものとして示し続ける
#[test]
fn a_frozen_collection_is_not_read_for_what_was_missing() {
    let place = place();
    let own = person(&place);
    put(&place, "main", "", 1_700_000_000, &[("docs/a.md", "甲")]);
    put(
        &place,
        "side",
        "main",
        1_800_000_000,
        &[("docs/b.md", "乙")],
    );
    run(&own, "collection add", &[], new("甲", &place.path("甲")));
    run(&own, "collection freeze", &["甲"], Value::Null);
    let id = repo(&place, &["rev-parse", "side:docs/b.md"]);
    let object = place
        .dir
        .join("甲/.git/objects")
        .join(&id[..2])
        .join(&id[2..]);
    let kept = place.dir.join("kept");
    fs::rename(&object, &kept).unwrap();
    let missing = |done: &Value| json!([done["skipped"], done["skipped_names"][0]["why"]]);
    let done = sync(&own, &[]);
    assert_eq!(missing(&done), json!([1, "中身が手元にない"]), "{done}");
    fs::rename(&kept, &object).unwrap();
    let done = sync(&own, &[]);
    assert_eq!(done["result"], "unchanged", "{done}");
    assert_eq!(missing(&done), json!([1, "中身が手元にない"]), "{done}");
    let done = sync(&own, &["甲", "--rebuild"]);
    assert_eq!((&done["added"], &done["skipped"]), (&json!(1), &json!(0)));
}
