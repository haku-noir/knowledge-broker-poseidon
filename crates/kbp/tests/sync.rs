//! 取り込み元の読み直し。架空のリポジトリを一時フォルダに作り、コマンドを起動して確かめる。

mod common;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use common::example::{ai_file, write_ai_file};
use common::repos::*;
use common::world::ruin;
use common::{Caller, End, Place};
use rusqlite::Connection;
use serde_json::{Value, json};

/// 索引の中身のうち、同じコミットと登録から決まるもの
fn dump(path: &Path) -> Vec<String> {
    let conn = Connection::open(path).unwrap();
    let mut all = Vec::new();
    for sql in [
        "SELECT concat_ws('|', collection, path, blob, class, title, summary, size, n, depth, heading,
                          first, last, s.body, e.body)
         FROM documents AS d LEFT JOIN sections AS s ON s.document = d.id
         LEFT JOIN evened AS e ON e.section = s.id ORDER BY collection, path, n",
        "SELECT concat_ws('|', collection, path, why) FROM skipped ORDER BY 1",
        "SELECT concat_ws('|', collection, commit_id, commit_at, indexing) FROM index_state ORDER BY 1",
    ] {
        let mut found = conn.prepare(sql).unwrap();
        let rows = found.query_map([], |row| row.get(0)).unwrap();
        all.extend(rows.map(Result::<String, _>::unwrap));
    }
    all
}

/// 索引にある文書の、パス、分類、題
fn documents(place: &Place) -> Vec<String> {
    let conn = Connection::open(index(place)).unwrap();
    let sql = "SELECT concat_ws(' ', path, class, title) FROM documents ORDER BY collection, path";
    let mut found = conn.prepare(sql).unwrap();
    let rows = found.query_map([], |row| row.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

/// 今の索引が、消して作り直したものと同じか（KBP-18）
fn same_as_made_again(place: &Place) {
    let (own, kept) = (index(place), place.dir.join("kept"));
    fs::rename(&own, &kept).unwrap();
    sync(&person(place), &[]);
    assert_eq!(dump(&kept), dump(&own));
    fs::remove_file(&own).unwrap();
    fs::rename(&kept, &own).unwrap();
}

/// 取り込み元ごとの返事と、知らせの記号
fn synced(own: &Caller, args: &[&str]) -> (Vec<Value>, Vec<Value>) {
    let done = own.ok("sync", args, None);
    let codes = done["warnings"].as_array().unwrap().iter();
    let codes = codes.map(|own| own["code"].clone()).collect();
    (done["data"]["items"].as_array().unwrap().clone(), codes)
}

/// 取り込み元が一つのときの、結果と、足した、変えた、外した件数
fn sync(own: &Caller, args: &[&str]) -> (String, [Value; 3]) {
    let me = me();
    let args = [args, &["--as", &me]].concat();
    let item = &synced(own, &args).0[0];
    let counts = ["added", "changed", "removed"].map(|name| item[name].clone());
    (item["result"].as_str().unwrap().into(), counts)
}

fn read(added: u32, changed: u32, removed: u32) -> (String, [Value; 3]) {
    ("read".into(), [added, changed, removed].map(Value::from))
}

fn unchanged() -> (String, [Value; 3]) {
    ("unchanged".into(), [0, 0, 0].map(Value::from))
}

#[test]
fn only_what_changed_is_read_again() {
    let place = place();
    let own = person(&place);
    let make = |branch, from, files: &[Change]| commit(&place, "甲", branch, from, files);
    #[rustfmt::skip]
    make("main", "", &[
        file("README.md", "# 甲\n"), file("docs/a.md", "# 一\n"), file("docs/design/b.md", "本文"),
        file("src/c.md", "# 型の外\n"), file("docs/d.txt", "# Markdownでない\n"),
    ]);
    run(&own, "collection add", &[], new("甲", &place.path("甲")));
    assert_eq!(sync(&own, &[]), read(3, 0, 0));
    let first = [
        "README.md document 甲",
        "docs/a.md document 一",
        "docs/design/b.md design b.md",
    ];
    assert_eq!(documents(&place), first);
    assert_eq!(sync(&own, &["甲"]), unchanged());

    // 足す、変える、名前を変える
    make(
        "main",
        "main",
        &[
            file("docs/a.md", "# 二\n"),
            file("docs/e.md", "# 五\n"),
            ("", "docs/design/b.md", None),
            file("docs/design/f.md", "本文"),
        ],
    );
    assert_eq!(sync(&own, &[]), read(2, 1, 1));
    // 別の枝に替え、そこで消す。枝を、強制的に戻す
    make("side", "main", &[("", "docs/e.md", None)]);
    run(&own, "collection edit", &["甲"], json!({"branch": "side"}));
    assert_eq!(sync(&own, &[]), read(0, 0, 1));
    git(
        &place,
        &["-C", "甲", "branch", "-q", "-f", "side", "main~1"],
    );
    assert_eq!(sync(&own, &[]), read(1, 1, 1));
    assert_eq!(documents(&place), first);
}

/// コミットが同じでも、型が変われば読み直す。公開範囲と名前だけなら、読み直さない
#[test]
fn a_changed_registration_is_followed() {
    let place = place();
    let own = person(&place);
    #[rustfmt::skip]
    let files = [file("README.md", "a"), file("docs/a.md", "a"), file("docs/design/b.md", "a"), file("src/c.md", "a")];
    commit(&place, "甲", "main", "", &files);
    run(&own, "collection add", &[], new("甲", &place.path("甲")));
    assert_eq!(sync(&own, &[]), read(3, 0, 0));
    let rules =
        json!([{"pattern": "docs/**", "class": "report"}, {"pattern": "src/*", "class": "design"}]);
    run(&own, "collection edit", &["甲"], json!({"rules": rules}));
    assert_eq!(sync(&own, &[]), read(1, 2, 1));
    same_as_made_again(&place);
    run(
        &own,
        "collection edit",
        &["甲"],
        json!({"name": "乙", "external": "public"}),
    );
    assert_eq!(sync(&own, &["乙"]), unchanged());
    assert_eq!(sync(&own, &["--rebuild"]), read(0, 0, 0));

    // 外すと、次の読み直しで消える。入れ直せる
    run(&own, "collection remove", &["乙"], Value::Null);
    let me = me();
    own.refused("sync", &["乙", "--as", &me], None, "not_found");
    assert_eq!(documents(&place).len(), 3);
    assert_eq!(synced(&own, &["--as", &me]), (vec![], vec![]));
    assert_eq!(dump(&index(&place)), [""; 0]);
    run(&own, "collection add", &[], new("甲", &place.path("甲")));
    assert_eq!(sync(&own, &[]), read(3, 0, 0));
}

/// KBP-17。入れなかったものは、件数と名前と訳を示す。もう索引にあれば、外す
#[test]
fn kbp_17_what_is_left_out_is_told() {
    let place = place();
    let own = person(&place);
    let over = vec![b'a'; (2 << 20) + 1];
    let names = ["a", "b", "c", "d"].map(|own| format!("docs/{own}.md"));
    let first = names.each_ref().map(|own| file(own, "# 題\n"));
    commit(&place, "甲", "main", "", &first);
    run(&own, "collection add", &[], new("甲", &place.path("甲")));
    assert_eq!(sync(&own, &[]), read(4, 0, 0));
    #[rustfmt::skip]
    let next = [
        ("100644", "docs/a.md", Some(&over[..])), ("100644", "docs/b.md", Some(b"\xff")),
        ("120000", "docs/c.md", Some(b"d.md")), ("160000", "docs/module", Some("1".repeat(40).leak().as_bytes())),
        ("100644", "\"docs/\\377.md\"", Some(b"a")), ("100644", "a.bin", Some(b"\xff")),
        ("160000", "other", Some("1".repeat(40).leak().as_bytes())), ("120000", "docs/link", Some(b"d.md")),
    ];
    commit(&place, "甲", "main", "main", &next);
    let me = me();
    let item = &synced(&own, &["--as", &me]).0[0];
    let expected = json!([
        {"name": "docs/a.md", "why": "2MBを超える"}, {"name": "docs/b.md", "why": "中身がUTF-8でない"},
        {"name": "docs/c.md", "why": "シンボリックリンク"}, {"name": "docs/module", "why": "サブモジュール"},
        {"name": "docs/\u{fffd}.md", "why": "名前がUTF-8でない"},
    ]);
    assert_eq!(
        (&item["skipped"], &item["skipped_names"]),
        (&json!(5), &expected)
    );
    assert_eq!(
        item["removed_names"],
        json!(["docs/a.md", "docs/b.md", "docs/c.md"])
    );
    assert_eq!(documents(&place), ["docs/d.md document 題"]);
    same_as_made_again(&place);
    // 変わりがなくても、入れなかったものは示し続ける。名前は20件まで
    let item = &synced(&own, &["--as", &me]).0[0];
    assert_eq!(
        (&item["result"], &item["skipped"]),
        (&json!("unchanged"), &json!(5))
    );
    let many: Vec<_> = (0..25).map(|n| format!("docs/x{n}.md")).collect();
    let many: Vec<Change> = many
        .iter()
        .map(|own| ("120000", &own[..], Some(&b"a"[..])))
        .collect();
    commit(&place, "甲", "main", "main", &many);
    let item = &synced(&own, &["--as", &me]).0[0];
    let shown = item["skipped_names"].as_array().unwrap().len();
    assert_eq!((&item["skipped"], shown), (&json!(30), 20));
}

/// 一部だけの複製で、手元にない中身は、届いた後に、コミットが同じでも入る
#[test]
fn what_arrives_later_is_read() {
    let place = place();
    let own = person(&place);
    commit(
        &place,
        "甲",
        "main",
        "",
        &[file("docs/a.md", "# 一\n"), file("docs/b.md", "# 二\n")],
    );
    let id = git(&place, &["-C", "甲", "rev-parse", "main:docs/b.md"]);
    let object = place
        .dir
        .join("甲/.git/objects")
        .join(&id[..2])
        .join(&id[2..]);
    git(&place, &["-C", "甲", "repack", "-q", "-a", "-d"]);
    git(&place, &["-C", "甲", "config", "core.compression", "0"]);
    // まとめたものから、一つだけ欠けた写しを作る
    let pack = git(
        &place,
        &[
            "-C",
            "甲",
            "rev-parse",
            "HEAD^{commit}",
            "HEAD^{tree}",
            "HEAD:docs",
            "HEAD:docs/a.md",
        ],
    );
    let bodies: Vec<_> = pack
        .lines()
        .map(|id| {
            let kind = git(&place, &["-C", "甲", "cat-file", "-t", id]);
            (kind, id.to_owned())
        })
        .collect();
    git(&place, &["init", "-q", "-b", "main", "写し"]);
    for (kind, id) in bodies {
        let mut from = Command::new("git")
            .current_dir(place.dir.join("甲"))
            .args(["cat-file", &kind, &id])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let done = Command::new("git")
            .current_dir(place.dir.join("写し"))
            .args(["hash-object", "-w", "--stdin", "--literally", "-t", &kind])
            .stdin(from.stdout.take().unwrap())
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(from.wait().unwrap().success() && done.success());
    }
    let tip = git(&place, &["-C", "甲", "rev-parse", "main"]);
    git(
        &place,
        &["-C", "写し", "update-ref", "refs/heads/main", &tip],
    );
    run(
        &own,
        "collection add",
        &[],
        new("写し", &place.path("写し")),
    );
    let me = me();
    let item = &synced(&own, &["--as", &me]).0[0];
    assert_eq!(
        item["skipped_names"],
        json!([{"name": "docs/b.md", "why": "中身が手元にない"}])
    );
    assert_eq!(sync(&own, &[]), read(0, 0, 0));
    fs::write(place.dir.join("b"), "# 二\n").unwrap();
    git(&place, &["-C", "写し", "hash-object", "-w", "../b"]);
    assert!(!object.exists());
    assert_eq!(sync(&own, &[]), read(1, 0, 0));
    assert_eq!(sync(&own, &[]), unchanged());
}

/// KBP-18。でたらめな変更の列の後で、差分だけを読んだ索引は、作り直したものと同じ
#[test]
fn kbp_18_reading_differences_equals_reading_everything() {
    changed_at_random(0x9e37_79b9_7f4a_7c15);
}

#[test]
fn kbp_18_holds_for_another_run_of_changes() {
    changed_at_random(0x2545_f491_4f6c_dd1d);
}

fn changed_at_random(mut seed: u64) {
    let mut next = |most: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % most as u64).unwrap()
    };
    let place = place();
    let own = person(&place);
    commit(&place, "甲", "main", "", &[file("README.md", "# 甲\n")]);
    run(&own, "collection add", &[], new("甲", &place.path("甲")));
    let paths = [
        "README.md",
        "docs/a.md",
        "docs/b.MD",
        "docs/design/a.md",
        "docs/design/deep/c.markdown",
        "x/d.md",
    ];
    let bodies: [&[u8]; 6] = [
        b"",
        b"# A\n\ntext\n## B\n",
        "前の文\n# 題\n".as_bytes(),
        b"\xff\xfe",
        b"---\ntitle: T\n---\nbody\n",
        "# Ａ\n```\n# 中\n".as_bytes(),
    ];
    let kinds = ["100644", "100644", "100755", "120000"];
    let rules = [
        json!([{"pattern": "**", "class": "report"}]),
        json!([{"pattern": "docs/design/**", "class": "design"}, {"pattern": "docs/*", "class": "document"}]),
        json!([{"pattern": "x/*", "class": "design"}, {"pattern": "**/a.md", "class": "report"}]),
    ];
    for step in 0..6 {
        let mut changes = BTreeMap::new();
        for _ in 0..=next(4) {
            let path = paths[next(paths.len())];
            // ないものを消しても、何も起こらない
            let body = (next(4) > 0).then(|| bodies[next(bodies.len())]);
            changes.insert(path, (kinds[next(kinds.len())], path, body));
        }
        let from = if next(4) == 0 && step > 1 {
            "main~1"
        } else {
            "main"
        };
        commit(
            &place,
            "甲",
            "main",
            from,
            &changes.into_values().collect::<Vec<_>>(),
        );
        if next(3) == 0 {
            let input = json!({"rules": rules[next(rules.len())]}).to_string();
            own.call("collection edit", &["甲", "--as", &me()], Some(&input));
        }
        sync(&own, &[]);
        if step % 2 == 1 {
            same_as_made_again(&place);
        }
    }
}

/// 二つの取り込み元を読んだ後の、文書と、一つ目の状態
struct Two {
    place: Place,
    documents: Vec<String>,
    good: Value,
}

impl Two {
    fn new() -> Self {
        let place = place();
        for name in ["甲", "乙"] {
            commit(&place, name, "main", "", &[file("README.md", name)]);
            let input = new(name, &place.path(name));
            run(&person(&place), "collection add", &[], input);
        }
        let good = synced(&person(&place), &["--as", &me()]).0[0].take();
        let documents = documents(&place);
        assert_eq!(documents.len(), 2);
        Self {
            place,
            documents,
            good,
        }
    }

    /// 一つ目を読めない訳を示し、文書と、最後に読めたコミットは残す
    fn keeps(&self, why: &str, args: &[&str]) -> Vec<Value> {
        let me = me();
        let args = [args, &["--as", &me]].concat();
        let (items, codes) = synced(&person(&self.place), &args);
        assert_eq!(items[0]["result"], "unreadable", "{why}");
        assert!(codes.contains(&json!("collection_unreadable")), "{why}");
        let told = items[0]["unread"].as_str().unwrap();
        assert!(told.contains(why), "{told}");
        assert_eq!(documents(&self.place), self.documents, "{why}");
        for name in ["commit", "commit_at", "read_at"] {
            assert_eq!(items[0][name], self.good[name], "{why}");
        }
        items
    }
}

/// KBP-17。読めない取り込み元からは、何も外れない。ほかは読める
#[test]
fn kbp_17_a_lost_or_replaced_folder_keeps_its_documents() {
    let own = Two::new();
    let place = &own.place;
    let (folder, hidden) = (place.dir.join("甲"), place.dir.join("移した"));
    fs::rename(&folder, &hidden).unwrap();
    commit(place, "乙", "main", "main", &[file("README.md", "乙")]);
    let items = own.keeps("根元ではない", &[]);
    assert_eq!(items[1]["result"], "read");
    let me = me();
    let list = person(place).ok("collection list", &["--as", &me], None);
    let now = &list["data"]["items"][0];
    assert_eq!(
        (&now["commit"], &now["unread"], &now["checked_at"]),
        (
            &own.good["commit"],
            &items[0]["unread"],
            &items[0]["checked_at"]
        )
    );
    // 全部を読み直すときも残す
    own.keeps("根元ではない", &["甲", "--rebuild"]);
    commit(place, "甲", "main", "", &[file("README.md", "別")]);
    own.keeps("別のリポジトリ", &["甲"]);
    fs::remove_dir_all(&folder).unwrap();
    git(place, &["init", "-q", "-b", "main", "甲"]);
    own.keeps("コミットがない", &["甲"]);
}

/// KBP-17。リポジトリはあるのに、読めない場合
#[test]
fn kbp_17_a_broken_repository_keeps_its_documents() {
    let own = Two::new();
    let place = &own.place;
    git(place, &["-C", "甲", "branch", "-q", "-m", "main", "other"]);
    own.keeps("その枝はない", &["甲"]);
    git(place, &["-C", "甲", "branch", "-q", "-m", "other", "main"]);
    // 新しいコミットの、ファイルの一覧がない
    commit(place, "甲", "main", "main", &[file("docs/a.md", "# 後\n")]);
    let tree = git(place, &["-C", "甲", "rev-parse", "main^{tree}"]);
    let object = place.dir.join("甲/.git/objects").join(&tree[..2]);
    let object = object.join(&tree[2..]);
    let hidden = place.dir.join("移した");
    fs::rename(&object, &hidden).unwrap();
    own.keeps("壊れている", &["甲"]);
    fs::rename(&hidden, &object).unwrap();

    let config = place.root_of("APPDATA").join("kbp.toml");
    let before = fs::read(&config).unwrap();
    fs::write(&config, format!("git = {}\n", json!(place.path("ない")))).unwrap();
    let items = own.keeps("git が見つからない", &[]);
    assert_eq!(items[1]["result"], "unreadable");
    fs::write(&config, before).unwrap();
    // 読めるようになれば、続きから読む
    let me = me();
    let item = synced(&person(place), &["甲", "--as", &me]).0[0].take();
    assert_eq!((&item["added"], &item["unread"]), (&json!(1), &Value::Null));
}

/// KBP-11。型の値は、読み直さなくても効く。送れないものがあり得れば、件数も名前も、あるかによらず伏せる
#[test]
fn kbp_11_agents_see_neither_the_place_nor_the_names() {
    let place = place();
    let own = person(&place);
    #[rustfmt::skip]
    let files = [file("README.md", "a"), file("docs/secret.md", "a"), ("120000", "docs/link.md", Some(&b"a"[..]))];
    commit(&place, "甲", "main", "", &files);
    run(&own, "collection add", &[], new("甲", &place.path("甲")));
    let agent = place.with(&[("KBP_FOR", "ai:codex")]);
    let all = |own: &Caller| {
        let done = own.ok("sync", &[], None);
        assert!(
            !done
                .to_string()
                .contains(&json!(place.path("甲")).to_string()),
            "{done}"
        );
        done["data"]["items"][0].clone()
    };
    let item = all(&agent);
    assert_eq!(item["added"], 2);
    assert_eq!(
        (&item["skipped"], &item["skipped_names"][0]["name"]),
        (&json!(1), &json!("docs/link.md"))
    );
    let rules = json!([{"pattern": "none/**", "class": "report", "ai": {"all": "allow", "except": {"codex": "deny"}}},
                       {"pattern": "**", "class": "document"}]);
    run(&own, "collection edit", &["甲"], json!({"rules": rules}));
    commit(
        &place,
        "甲",
        "main",
        "main",
        &[("", "docs/secret.md", None)],
    );
    let hidden = |item: &Value, result: Value| {
        assert_eq!(item["result"], result);
        for name in [
            "added",
            "changed",
            "removed",
            "removed_names",
            "skipped",
            "skipped_names",
        ] {
            assert_eq!(item[name], Value::Null, "{name}");
        }
        assert!(item["commit"].is_string());
    };
    // 読んだか変わりなしかも示さない。送れない文書の中身が手元になければ、変わりがなくても読むため
    hidden(&all(&agent), Value::Null);
    hidden(&all(&agent), Value::Null);
    let list = agent.ok("collection list", &[], None)["data"]["items"][0].take();
    assert!(list["commit"].is_string() && list.get("place").is_none());
    let claude = place.with(&[("KBP_FOR", "ai:claude")]);
    assert_eq!(all(&claude)["skipped"], 1);
    run(
        &own,
        "collection edit",
        &["甲"],
        json!({"ai": {"all": "deny"}}),
    );
    hidden(&all(&claude), Value::Null);
    // 読めない訳にも、場所は出ない
    fs::rename(place.dir.join("甲"), place.dir.join("移した")).unwrap();
    hidden(&all(&claude), json!("unreadable"));
    // どのパスも送れない相手には、取り込み元があることも示さない
    let done = agent.ok("sync", &[], None);
    assert_eq!(
        (&done["data"]["items"], &done["warnings"]),
        (&json!([]), &json!([]))
    );
}

/// 同時に読み直しても、結果は一つと同じ。ほかが読んでいる間は、待たずに返る。リポジトリは変わらない（KBP-38）
#[test]
fn two_processes_do_not_mix() {
    let place = place();
    let own = person(&place);
    commit(
        &place,
        "甲",
        "main",
        "",
        &[file("docs/a.md", "# 0\n"), file("docs/b.md", "# 0\n")],
    );
    run(&own, "collection add", &[], new("甲", &place.path("甲")));
    let held = File::create(index(&place).with_file_name("index.lock")).unwrap();
    held.lock().unwrap();
    let (result, _) = sync(&own, &[]);
    assert_eq!(result, "busy");
    drop(held);

    // 読む間に、コミットが進み続ける。どの索引も、一つのコミットの中身だけでできている
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| {
            for n in 1.. {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let body = format!("# {n}\n");
                commit(
                    &place,
                    "甲",
                    "main",
                    "main",
                    &[file("docs/a.md", &body), file("docs/b.md", &body)],
                );
            }
        });
        let work = || {
            let (result, _) = sync(&own, &[]);
            assert!(
                ["read", "unchanged", "busy"].contains(&&*result),
                "{result}"
            );
        };
        for _ in 0..3 {
            let two = [scope.spawn(work), scope.spawn(work)];
            let done = two.map(thread::ScopedJoinHandle::join);
            let title = |own: &String| own.rsplit(' ').next().unwrap().to_owned();
            let titles: Vec<_> = documents(&place).iter().map(title).collect();
            if done.iter().any(Result::is_err) || titles.len() != 2 || titles[0] != titles[1] {
                stop.store(true, Ordering::Relaxed);
                panic!("{titles:?}");
            }
        }
        stop.store(true, Ordering::Relaxed);
    });
    let state = || {
        let folder = place.dir.join("甲/.git");
        let all = fs::read_dir(&folder).unwrap().map(|own| own.unwrap());
        let mut all: Vec<_> = all
            .map(|own| {
                (
                    own.path(),
                    fs::metadata(own.path()).unwrap().modified().unwrap(),
                )
            })
            .collect();
        all.sort();
        (all, git(&place, &["-C", "甲", "count-objects", "-v"]))
    };
    let before = state();
    sync(&own, &["--rebuild"]);
    assert_eq!(state(), before);
    same_as_made_again(&place);
}

/// 控えから戻すと、登録と索引が食い違う。次の読み直しで、戻した登録のとおりになる
#[test]
fn an_index_follows_a_restored_registration() {
    let place = place();
    let own = person(&place);
    let me = me();
    let args = ["--as", &me];
    let files = [file("README.md", "a"), file("x/a.md", "a")];
    commit(&place, "甲", "main", "", &files);
    run(&own, "collection add", &[], new("甲", &place.path("甲")));
    let made = own.ok("backup create", &args, None);
    let backup = made["data"]["backup"]["id"].as_str().unwrap();
    let rules = json!([{"pattern": "x/*", "class": "report"}]);
    run(&own, "collection edit", &["甲"], json!({"rules": rules}));
    assert_eq!(sync(&own, &[]), read(1, 0, 0));
    assert_eq!(documents(&place), ["x/a.md report a.md"]);
    ruin(&place);
    own.ok("backup restore", &["--as", &me, "--backup", backup], None);
    assert_eq!(sync(&own, &[]), read(1, 0, 1));
    assert_eq!(documents(&place), ["README.md document README.md"]);
}

#[test]
fn a_broken_index_is_made_again_and_a_newer_one_is_left() {
    let place = place();
    let own = person(&place);
    let me = me();
    let args = ["--as", &me];
    commit(
        &place,
        "甲",
        "main",
        "",
        &[file("README.md", &"# 甲\n本文\n".repeat(3000))],
    );
    run(&own, "collection add", &[], new("甲", &place.path("甲")));
    synced(&own, &args);
    let good = dump(&index(&place));
    let list = || {
        let own = own.ok("collection list", &args, None);
        (
            own["data"]["items"][0]["commit"].is_string(),
            own["warnings"][0]["code"].clone(),
        )
    };
    assert_eq!(list(), (true, Value::Null));
    let whole = fs::read(index(&place)).unwrap();
    let mut torn = whole.clone();
    torn[4096..].fill(7);
    for (body, args) in [
        (&b"broken"[..], &args[..]),
        (&torn, &["--rebuild", "--as", &me]),
    ] {
        fs::write(index(&place), body).unwrap();
        assert_eq!(list(), (false, json!("index_unavailable")));
        let (items, codes) = synced(&own, args);
        assert_eq!(
            (&items[0]["result"], codes),
            (&json!("read"), vec![json!("index_remade")])
        );
        assert_eq!(dump(&index(&place)), good);
    }
    let conn = Connection::open(index(&place)).unwrap();
    conn.pragma_update(None, "user_version", 99).unwrap();
    drop(conn);
    let before = fs::read(index(&place)).unwrap();
    let error = own.refused("sync", &args, None, "unavailable");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("新しい kbp を使う")
    );
    assert_eq!(list(), (false, json!("index_unavailable")));
    assert_eq!(fs::read(index(&place)).unwrap(), before);
}

/// KBP-17。Gitの中身のために読めないなら、その取り込み元だけを、訳を付けて「読めない」とし、`search` も止まらない
fn spoiled(why: &str, spoil: impl FnOnce(&Place)) {
    let own = Two::new();
    let place = &own.place;
    spoil(place);
    let items = own.keeps(why, &[]);
    assert_eq!(items[1]["result"], "unchanged");
    configure(place, "reread_interval_seconds = 0\n");
    let done = person(place).ok("search", &["乙", "--as", &me()], None);
    assert_eq!(done["warnings"][0]["code"], "collection_unreadable");
    assert_eq!(done["data"]["documents"]["items"][0]["title"], "README.md");
}

/// 中身をそのまま、オブジェクトとして置き、番号を返す
fn object(place: &Place, kind: &str, body: &[u8]) -> String {
    fs::write(place.dir.join("object"), body).unwrap();
    let args = ["hash-object", "-w", "--literally", "-t", kind, "../object"];
    git(place, &[&["-C", "甲"], &args[..]].concat())
}

#[test]
fn kbp_17_a_date_that_cannot_be_written_stops_only_one() {
    spoiled("日時", |place| {
        let [tree, last] =
            ["main^{tree}", "main"].map(|own| git(place, &["-C", "甲", "rev-parse", own]));
        let who = "x <a@example.invalid> 253402300800 +0000";
        let body = format!("tree {tree}\nparent {last}\nauthor {who}\ncommitter {who}\n\nm\n");
        let made = object(place, "commit", body.as_bytes());
        git(place, &["-C", "甲", "update-ref", "refs/heads/main", &made]);
    });
}

#[test]
fn kbp_17_a_folder_with_the_same_name_twice_stops_only_one() {
    spoiled("同じ名前", |place| {
        let mut body = Vec::new();
        for own in ["一", "二"] {
            let id = object(place, "blob", own.as_bytes());
            body.extend(b"100644 README.md\0");
            let bytes = (0..id.len()).step_by(2);
            body.extend(bytes.map(|at| u8::from_str_radix(&id[at..at + 2], 16).unwrap()));
        }
        let tree = object(place, "tree", &body);
        let made = git(
            place,
            &["-C", "甲", "commit-tree", &tree, "-p", "main", "-m", "m"],
        );
        git(place, &["-C", "甲", "update-ref", "refs/heads/main", &made]);
    });
}

/// KBP-28。外したものと入れなかったものの名前は、値を会話の値のファイルに書いてから返す。書けなければ、制限のある名前を出さない
#[test]
fn kbp_28_names_are_told_before_they_are_shown() {
    let place = place();
    let own = person(&place);
    let secret = "docs/secret/甲.md";
    let link = ("120000", "docs/secret/乙.md", Some(&b"a"[..]));
    commit(
        &place,
        "甲",
        "main",
        "",
        &[file("docs/a.md", "a"), file(secret, "a"), link],
    );
    let codex = json!({"all": "allow", "except": {"codex": "deny"}});
    let rules = json!([{"pattern": "docs/secret/**", "class": "document", "ai": codex},
                       {"pattern": "**", "class": "document"}]);
    let input = with(
        new("甲", &place.path("甲")),
        json!({"rules": rules, "repo_id": "a"}),
    );
    run(&own, "collection add", &[], input);
    sync(&own, &[]);
    let last = git(&place, &["-C", "甲", "rev-parse", "main"]);
    commit(
        &place,
        "甲",
        "main",
        "main",
        &[("", secret, None), ("", "docs/a.md", None)],
    );
    let now = git(&place, &["-C", "甲", "rev-parse", "main"]);

    let own = place.with(&[
        ("KBP_FOR", "ai:claude"),
        ("KBP_AI", "@run/thread-K/ai.jsonl"),
    ]);
    let line = json!({"ref": "new:0", "ai": {"all": "allow", "except": {}}});
    write_ai_file(&own, std::slice::from_ref(&line));
    let item = own.ok("sync", &[], None)["data"]["items"][0].take();
    assert_eq!(item["removed_names"], json!(["docs/a.md", secret]));
    // リンクは、参照では指せない
    let mut told = ai_file(&own);
    told.sort_by_key(|own| own["ref"].to_string());
    let encoded = "docs/secret/%E7%94%B2.md";
    let mut expected = vec![
        json!({"ref": format!("git:a@{now}"), "ai": codex}),
        json!({"ref": format!("git:a@{last}:docs/a.md"), "ai": {"all": "allow", "except": {}}}),
        json!({"ref": format!("git:a@{last}:{encoded}"), "ai": codex}),
        line,
    ];
    expected.sort_by_key(|own| own["ref"].to_string());
    assert_eq!(told, expected);

    fs::write(place.dir.join("run/thread-K/ai.jsonl"), "壊れた行\n").unwrap();
    let done = own.ok("sync", &[], None);
    let item = &done["data"]["items"][0];
    assert_eq!(
        (&item["skipped"], &item["skipped_names"]),
        (&json!(1), &json!([]))
    );
    assert_eq!(done["warnings"][0]["code"], "value_file_failed");
    let bare = place
        .with(&[("KBP_FOR", "ai:claude")])
        .ok("sync", &[], None);
    assert_eq!(bare["warnings"][0]["code"], "cite_source");
}

/// 参照に書けない名前は、索引に入れず、訳を示す。`search` の返す参照は、どれも受け付ける
#[test]
fn a_name_that_cannot_be_referred_to_is_left_out() {
    let place = place();
    let own = person(&place);
    let long = |count| format!("docs/{}.md", "長".repeat(count));
    // 1字が、符号にすると9字になる。行の範囲を付けて、2,000字まで
    let (fits, over) = (long(205), long(220));
    let quoted = ["\"docs/a\\\\b.md\"", "\"docs/a \\\"%41#.md\""];
    let names = [&*fits, &over, quoted[0], quoted[1]];
    commit(
        &place,
        "甲",
        "main",
        "",
        &names.map(|own| file(own, "# 題\n\n目印\n")),
    );
    run(&own, "collection add", &[], new("甲", &place.path("甲")));
    let me = me();
    let item = &synced(&own, &["--as", &me]).0[0];
    let mut left: Vec<_> = item["skipped_names"].as_array().unwrap().clone();
    left.sort_by_key(|own| own["name"].to_string().len());
    let why = "名前が長すぎるか、`\\` があり、参照に書けない";
    let expected = json!([{"name": "docs/a\\b.md", "why": why}, {"name": over, "why": why}]);
    assert_eq!((&json!(left), &item["added"]), (&expected, &json!(2)));
    let found = own.ok("search", &["目印", "--as", &me], None);
    let found = found["data"]["documents"]["items"]
        .as_array()
        .unwrap()
        .clone();
    let refs: Vec<_> = found.iter().map(|own| &own["hit"]["ref"]).collect();
    assert_eq!(refs.len(), 2);
    let input = json!({"body": "投入", "basis": refs}).to_string();
    own.ok("capture", &["--dry-run", "--as", &me], Some(&input));
}

/// 読み直している間の検索は `busy` にならず、どの返事も、一つのコミットの中身だけでできている
#[test]
fn a_search_beside_a_sync_sees_one_commit() {
    let place = place();
    let own = person(&place);
    let write = |n: u32, from: &str| {
        let body = format!("# 目印 {n}\n");
        let files = [file("docs/a.md", &body), file("docs/b.md", &body)];
        commit(&place, "甲", "main", from, &files);
    };
    write(0, "");
    run(&own, "collection add", &[], new("甲", &place.path("甲")));
    sync(&own, &[]);
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| {
            let _end = End(&done);
            for n in 1..=2 {
                write(n, "main");
                sync(&own, &["--rebuild"]);
            }
        });
        let (me, mut searched) = (me(), 0);
        while !done.load(Ordering::SeqCst) || searched < 2 {
            let got = own.ok("search", &["目印", "--as", &me], None);
            let found = got["data"]["documents"]["items"].as_array().unwrap();
            let titles: Vec<_> = found.iter().map(|own| &own["title"]).collect();
            assert!(titles.len() == 2 && titles[0] == titles[1], "{got}");
            searched += 1;
        }
    });
}

/// `sync` と `search` の間に控えと控えから戻す操作を重ねても、どれも通り、検索は同じ文書を返し続ける
#[test]
fn sync_search_backups_and_restores_overlap() {
    let place = place();
    let own = person(&place);
    commit(&place, "甲", "main", "", &[file("docs/a.md", "# 目印\n")]);
    run(&own, "collection add", &[], new("甲", &place.path("甲")));
    sync(&own, &[]);
    let me = me();
    let made = own.ok("backup create", &["--as", &me], None);
    let id = made["data"]["backup"]["id"].as_str().unwrap().to_owned();
    let found = |got: &Value| got["data"]["documents"]["items"].as_array().unwrap().len();
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let _end = End(&done);
        scope.spawn(|| {
            while !done.load(Ordering::SeqCst) {
                sync(&own, &["--rebuild"]);
            }
        });
        scope.spawn(|| {
            while !done.load(Ordering::SeqCst) {
                let got = own.ok("search", &["目印", "--as", &me], None);
                assert_eq!(found(&got), 1, "{got}");
            }
        });
        own.ok("backup create", &["--as", &me], None);
        own.ok("backup restore", &["--as", &me, "--backup", &id], None);
    });
    let got = own.ok("search", &["目印", "--as", &me], None);
    assert_eq!(found(&got), 1, "{got}");
}
