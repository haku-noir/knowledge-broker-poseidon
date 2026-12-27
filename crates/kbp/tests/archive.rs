//! 廃止した製品の記録の写しを入れる操作と、ファイルを確かめる操作。見本は架空のもの（`archive/sample/`）。

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::copies::{EXAMPLE_TALK, as_copied, example_talk, folder, put, python};
use common::example::{ai_file, example, replaced, same_with_file, write_ai_file};
use common::repos::{commit, configure, file, git};
use common::world::{self, ADMIN, AGENT, AUTOMATION, OTHER, draft, knows, plan, prove, write};
use common::{Caller, OWNER, Place};
use kbp_rules::knowledge::Proof;
use kbp_rules::visibility::{Ai, Permit, Provider};
use serde_json::{Value, json};

/// 読むのも人
const HUMAN: [(&str, &str); 1] = [("KBP_FOR", "human")];
const OP: &str = "01QAP8QZ00YYPN7BZNJT28ZW04";
const TALK: &str = "ad-thread/0a1b2c3d4e5f.md";
const GOAL: &str = "wp-goal/g-0123456789abcdef01234567.md";

fn here(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(name)
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn sample() -> String {
    text(&here("../../archive/sample")).into()
}

/// 見本の一覧と全部のファイルを、`to` に写す
fn sample_to(to: &Path) {
    common::copy_folder(Path::new(&sample()), to);
}

/// 架空の会話の写し
fn talk(old: &str, title: &str, body: &str) -> String {
    format!(
        "---\narchive: ad-thread\nold: \"{old}\"\ntitle: {title}\n---\n\
         <!-- ad seq=1 from=user at=2030-04-01T09:00:00.000Z -->\n{body}\n\n"
    )
}

/// 人の指定。名前だけの担当の領域の、最初の人
fn me() -> String {
    format!("name:{OWNER}")
}

/// `more` に `--as` がなければ、最初の人が入れる
fn add(own: &Caller, folder: &str, ai: &str, more: &[&str]) -> Value {
    let me = me();
    let mut args = [&["--place", folder, "--ai", ai], more].concat();
    if !more.contains(&"--as") {
        args.extend(["--as", &me]);
    }
    own.call("archive add", &args, None)
}

fn added(own: &Caller, folder: &str, ai: &str) -> Value {
    let done = add(own, folder, ai, &[]);
    assert_eq!(done["ok"], true, "{done}");
    done["data"].clone()
}

/// 置く2か所
fn places(place: &Place) -> [PathBuf; 2] {
    let ocean = place.db().parent().unwrap().to_path_buf();
    [ocean.join("archive"), ocean.join("backups/archive")]
}

fn lines(manifest: &Path) -> Vec<Value> {
    let text = fs::read_to_string(manifest).unwrap();
    let mut all: Vec<Value> = text
        .lines()
        .map(|own| serde_json::from_str(own).unwrap())
        .collect();
    all.sort_by_key(|own| own["file"].to_string());
    all
}

/// 人として読む
fn asked(own: &Caller, op: &str, args: &[&str]) -> Value {
    let me = me();
    own.ok(op, &[args, &["--as", &me]].concat(), None)
}

fn verified(own: &Caller) -> Value {
    asked(own, "archive verify", &[])["data"].clone()
}

fn clean(checked: u64) -> Value {
    json!({"checked": checked, "items": [], "unlisted": []})
}

fn listed(own: &Caller) -> usize {
    let all = asked(own, "source list", &["--class", "archive"]);
    all["data"]["items"].as_array().unwrap().len()
}

fn made(done: &Value) -> Vec<bool> {
    let all = done["items"].as_array().unwrap().iter();
    all.map(|own| own["made"] == true).collect()
}

#[test]
fn the_sample_goes_in_once() {
    let place = Place::new();
    place.init();
    let own = place.with(&HUMAN);
    let given = place.dir.join("given");
    sample_to(&given);
    let done = add(&own, text(&given), "allow", &["--op", OP]);
    assert_eq!(made(&done["data"]), [true, true], "{done}");
    assert_eq!(done["data"]["skipped"], 0);
    for root in places(&place) {
        for name in [TALK, GOAL] {
            let want = fs::read(given.join(name)).unwrap();
            assert_eq!(fs::read(root.join(name)).unwrap(), want);
        }
        let want = lines(&given.join("manifest.jsonl"));
        assert_eq!(lines(&root.join("manifest.jsonl")), want);
    }
    // 送り直しは、元のフォルダがなくても、同じ返事
    fs::remove_dir_all(&given).unwrap();
    assert_eq!(add(&own, text(&given), "allow", &["--op", OP]), done);

    let again = add(&own, &sample(), "allow,codex=deny", &[]);
    assert_eq!(made(&again["data"]), [false, false], "{again}");
    assert_eq!(again["data"]["skipped"], 2);
    assert_eq!(again["warnings"][0]["code"], "archive_held");
    let value = |own: &Value| own["items"][0]["ai"].clone();
    assert_eq!(value(&again["data"]), value(&done["data"]));
    assert_eq!(verified(&own), clean(2));
}

/// KBP-25。写しは、`source list` では `--class archive` でだけ並び、ほかの操作では作れず、直せない
#[test]
fn kbp_25_copies_stay_apart_from_other_sources() {
    let place = Place::new();
    place.init();
    let own = place.with(&HUMAN);
    let done = added(&own, &sample(), "allow");
    let all = asked(&own, "source list", &[]);
    assert_eq!(all["data"]["items"], json!([]), "{all}");
    assert_eq!(listed(&own), 2);
    let found = asked(&own, "search", &["日付の読み取り"]);
    let body = found.to_string();
    assert!(!body.contains("src/"), "{found}");

    let input = json!({"class": "archive", "title": "題", "summary": "要点", "place": "x"});
    let me = me();
    own.refused(
        "source add",
        &["--as", &me],
        Some(&input.to_string()),
        "invalid_input",
    );
    let first = done["items"][0]["ref"].as_str().unwrap();
    let first = first.split('@').next().unwrap();
    let input = json!({"title": "別の題"});
    let args = [first, "--expect", "1", "--as", &me];
    own.refused(
        "source version",
        &args,
        Some(&input.to_string()),
        "invalid_input",
    );
}

/// 作った壊れた見本を、`kind` ごとに試すだけで入れる。返るのは、断ったものの番号
fn tried(kind: &str) -> (usize, Vec<usize>) {
    let place = Place::new();
    place.init();
    let own = place.with(&HUMAN);
    let out = place.path("壊れた見本");
    let count: usize = python(&["broken", &out]).parse().unwrap();
    let refused = (0..count).filter(|at| {
        let folder = format!("{out}/{kind}-{at}");
        let done = add(&own, &folder, "allow", &["--dry-run"]);
        let said = done.to_string();
        assert!(
            !said.contains("ghp_") && !said.contains("壊れた見本"),
            "{said}"
        );
        let refused = done["ok"] == false;
        if refused {
            assert_eq!(done["error"]["missing"][0]["field"], "place", "{said}");
        }
        refused
    });
    let refused: Vec<_> = refused.collect();
    assert_eq!(listed(&own), 0);
    assert!(!places(&place)[0].exists());
    (count, refused)
}

#[test]
fn every_sample_broken_after_it_was_made_is_refused() {
    let (count, refused) = tried("damaged");
    assert_eq!(refused, (0..count).collect::<Vec<_>>());
}

/// 一覧まで作り直したもの。本文の書き換え、発言の欠け、ファイルの欠けは、一覧と合うので、ここでは分からない
/// （`check_archive.py` に元の一覧を渡して見つける）
#[test]
fn a_remade_list_is_refused_where_the_files_tell() {
    let (count, refused) = tried("remade");
    assert_eq!(refused, (3..count).collect::<Vec<_>>());
}

#[test]
fn lost_or_changed_files_are_told_and_put_back() {
    let place = Place::new();
    place.init();
    let own = place.with(&HUMAN);
    added(&own, &sample(), "allow");
    let [first, second] = places(&place);
    let one = |wanted: &str, at: &str| {
        let found = verified(&own);
        assert_eq!(found["items"].as_array().unwrap().len(), 1, "{found}");
        let found = &found["items"][0];
        assert_eq!(
            [&found["problem"], &found["place"]],
            [wanted, at],
            "{found}"
        );
        found["next"][0].as_str().unwrap().to_string()
    };

    fs::remove_file(first.join(TALK)).unwrap();
    let next = one("missing", "ocean/archive");
    assert!(
        next.contains("<データの根元>/main/ocean/backups/archive のフォルダ"),
        "{next}"
    );
    let done = added(&own, text(&second), "allow");
    assert_eq!(made(&done), [false, false]);
    assert_eq!(verified(&own), clean(2));

    // 違うファイルは書き換えない。よけてから入れ直す
    fs::write(second.join(GOAL), "違う中身\n").unwrap();
    let next = one("changed", "ocean/backups/archive");
    assert!(
        next.contains("<データの根元>/main/ocean/archive のフォルダ"),
        "{next}"
    );
    let refused = add(&own, text(&first), "allow", &[]);
    assert_eq!(refused["error"]["code"], "conflict", "{refused}");
    assert_eq!(fs::read_to_string(second.join(GOAL)).unwrap(), "違う中身\n");
    fs::remove_file(second.join(GOAL)).unwrap();
    added(&own, text(&first), "allow");
    assert_eq!(verified(&own), clean(2));

    // 両方の場所に違いがあれば、どちらからも入れ直せない
    fs::remove_file(first.join(TALK)).unwrap();
    fs::remove_file(second.join(GOAL)).unwrap();
    let found = verified(&own);
    let next: Vec<_> = found["items"].as_array().unwrap().iter().collect();
    assert_eq!(next.len(), 2, "{found}");
    assert!(
        next.iter()
            .all(|own| own["next"][0].as_str().unwrap().contains("元の写しの")),
        "{found}"
    );
    added(&own, &sample(), "allow");
    assert_eq!(verified(&own), clean(2));
}

/// 戻すと、台帳にないファイルが残る。控えの側の写しから、入れ直せる
#[test]
fn a_restore_leaves_files_that_are_put_back() {
    let place = Place::new();
    place.init();
    let own = place.with(&HUMAN);
    let me = me();
    let before = own.ok("backup create", &["--as", &me], None);
    let before = before["data"]["backup"]["id"].as_str().unwrap();
    added(&own, &sample(), "allow");
    own.ok("backup restore", &["--as", &me, "--backup", before], None);
    let found = verified(&own);
    assert_eq!(
        [&found["checked"], &found["items"]],
        [&json!(0), &json!([])]
    );
    let unlisted = found["unlisted"].as_array().unwrap();
    assert_eq!(unlisted.len(), 4, "{found}");

    let [_, second] = places(&place);
    let done = added(&own, text(&second), "allow");
    assert_eq!(made(&done), [true, true]);
    assert_eq!(verified(&own), clean(2));
}

/// KBP-11、KBP-28。エージェントには、送れる写しだけを数え、名前を返す前に値を知らせる
#[test]
fn kbp_11_an_agent_learns_only_of_copies_it_may_read() {
    let place = Place::new();
    world::connected(&place);
    let person = place.with(&[]);
    let limited = talk("ad:thread/aaaa", "一つ目", "本文");
    let hidden = talk("ad:thread/bbbb", "二つ目", "本文");
    for (name, body, ai) in [
        ("ad-thread/aaaa.md", &limited, "allow,agy=deny"),
        ("ad-thread/bbbb.md", &hidden, "allow,codex=deny"),
    ] {
        let given = folder(&place, &ai.replace([',', '='], "-"), &[(name, body)]);
        let done = add(&person, &given, ai, &["--as", ADMIN]);
        assert_eq!(done["ok"], true, "{done}");
    }
    for name in ["ad-thread/aaaa.md", "ad-thread/bbbb.md"] {
        fs::remove_file(places(&place)[0].join(name)).unwrap();
    }
    let values = place.path("ai.jsonl");
    let empty = json!({"ai": {"all": "allow", "except": {}}});
    fs::write(&values, format!("{empty}\n")).unwrap();
    let agent = place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", "ai:codex")]);
    let told = agent.clone().set("KBP_AI", &format!("@{values}"));
    let found = told.ok("archive verify", &[], None);
    let data = &found["data"];
    assert_eq!(data["checked"], 1, "{found}");
    assert_eq!(data.get("unlisted"), None);
    assert_eq!(found["more"]["withheld"], Value::Null, "{found}");
    assert!(!found.to_string().contains("bbbb"), "{found}");
    let shown = data["items"][0]["ref"].as_str().unwrap();
    assert!(fs::read_to_string(&values).unwrap().contains(shown));

    let blind = agent.clone().set("KBP_AI", "@ない/ai.jsonl");
    let found = blind.ok("archive verify", &[], None);
    assert_eq!(found["data"]["items"], json!([]), "{found}");

    // `index` では、受け取った側が絞れるように、`external` も付ける
    let index = place.with(&[("KBP_ACTOR", AUTOMATION), ("KBP_FOR", "index")]);
    let found = index.ok("archive verify", &[], None);
    let all = found["data"]["items"].as_array().unwrap();
    assert!(
        all.len() == 2 && all.iter().all(|own| own["external"] == "none"),
        "{found}"
    );

    // 入れるのは人だけ。断るときは、示された場所を読まない
    let args = ["--place", &place.path("ない"), "--ai", "allow"];
    agent.refused("archive add", &args, None, "needs_person");
}

/// 断る文にも、知らせにも、秘密らしい文字列と、渡された場所を出さない
#[test]
fn refusals_tell_neither_secrets_nor_folders() {
    let place = Place::new();
    place.init();
    let own = place.with(&HUMAN);
    let secret = format!("ghp_{}", "a1".repeat(18));
    let body = talk("ad:thread/aaaa", "題", &secret);
    let given = folder(&place, "渡す所", &[("ad-thread/aaaa.md", &body)]);
    let done = add(&own, &given, "allow", &[]);
    assert_eq!(done["error"]["code"], "blocked", "{done}");
    let said = done.to_string();
    assert!(
        !said.contains(&secret) && !said.contains("渡す所"),
        "{said}"
    );
    let done = add(&own, &given, "allow", &["--secret-checked"]);
    assert_eq!(done["ok"], true, "{done}");

    // 同じ旧い参照の、違う中身
    let other = talk("ad:thread/aaaa", "題", "違う本文");
    let other = folder(&place, "別の所", &[("ad-thread/aaaa.md", &other)]);
    let done = add(&own, &other, "allow", &[]);
    assert_eq!(done["error"]["code"], "conflict", "{done}");
    assert!(!done.to_string().contains("別の所"), "{done}");
    for given in ["渡す所", &place.path("ない")] {
        let done = add(&own, given, "allow", &[]);
        assert_eq!(done["error"]["code"], "invalid_input", "{done}");
        let said = done["error"].to_string();
        assert!(!said.contains(&*place.dir.to_string_lossy()), "{said}");
    }
}

/// フォルダの外を指すものは、一覧の名前でも、置いてあるリンクでも、読まない
#[test]
fn nothing_outside_the_folder_is_read() {
    let place = Place::new();
    place.init();
    let own = place.with(&HUMAN);
    let outside = place.dir.join("外");
    sample_to(&outside);
    let refused = |given: &str| {
        let done = add(&own, given, "allow", &[]);
        assert_eq!(done["error"]["code"], "invalid_input", "{done}");
    };
    let list = fs::read_to_string(outside.join("manifest.jsonl")).unwrap();
    for name in ["../外/", "/", "C:/"] {
        let given = place.dir.join("指す");
        fs::create_dir_all(&given).unwrap();
        let other = list.replace("\"ad-thread/", &format!("\"{name}ad-thread/"));
        fs::write(given.join("manifest.jsonl"), other).unwrap();
        refused(text(&given));
    }
    let linked = place.dir.join("リンク");
    fs::create_dir_all(&linked).unwrap();
    fs::write(linked.join("manifest.jsonl"), &list).unwrap();
    for name in ["ad-thread", "wp-goal"] {
        link(&outside.join(name), &linked.join(name));
    }
    refused(text(&linked));
    assert_eq!(listed(&own), 0);
    for name in ["ad-thread", "wp-goal"] {
        // リンクだけを消す。指す先は消えない
        let own = linked.join(name);
        fs::remove_dir(&own)
            .or_else(|_| fs::remove_file(&own))
            .unwrap();
    }
}

/// フォルダを指すリンク。Windowsでは、権限の要らないジャンクション
fn link(to: &Path, at: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).unwrap();
    #[cfg(windows)]
    {
        let own = |path: &Path| text(path).replace('/', "\\");
        let out = Command::new("cmd")
            .args(["/C", "mklink", "/J", &own(at), &own(to)])
            .output()
            .unwrap();
        assert!(out.status.success());
    }
}

#[test]
fn long_titles_are_cut_and_text_outside_the_records_is_refused() {
    let place = Place::new();
    place.init();
    let own = place.with(&HUMAN);
    let long = talk("ad:thread/aaaa", &"長".repeat(121), "");
    let given = folder(&place, "長い題", &[("ad-thread/aaaa.md", &long)]);
    added(&own, &given, "allow");
    let all = asked(&own, "source list", &["--class", "archive"]);
    let title = all["data"]["items"][0]["title"].as_str().unwrap();
    assert_eq!(title, format!("{}…", "長".repeat(119)));

    let outside = talk("ad:thread/bbbb", "題", "本文");
    let outside = outside.replacen("---\n<!--", "---\n外の文\n<!--", 1);
    let given = folder(&place, "外の文", &[("ad-thread/bbbb.md", &outside)]);
    let done = add(&own, &given, "allow", &[]);
    assert_eq!(done["error"]["code"], "invalid_input", "{done}");
}

#[test]
fn two_adds_at_once_put_each_copy_in_once() {
    let place = Place::new();
    place.init();
    let own = place.with(&HUMAN);
    let sample = sample();
    let done: Vec<Value> = std::thread::scope(|scope| {
        let both = [(); 2].map(|()| scope.spawn(|| added(&own, &sample, "allow")));
        both.map(|own| own.join().unwrap()).into()
    });
    let skipped = |own: &Value| own["skipped"].as_u64().unwrap();
    assert_eq!(skipped(&done[0]) + skipped(&done[1]), 2, "{done:?}");
    assert_eq!(verified(&own), clean(2));
    assert_eq!(listed(&own), 2);
}

/// 前に英字があるので鍵ではないが、鍵の始まりが何度も現れる長い行。時間が長さの2乗になれば、終わらない
#[test]
fn a_long_line_of_near_keys_is_checked_in_time() {
    let place = Place::new();
    place.init();
    let own = place.with(&HUMAN);
    let line = "ask-ant-".repeat(250_000);
    let body = talk("ad:thread/aaaa", "大きい", &line);
    let given = folder(&place, "長い行", &[("ad-thread/aaaa.md", &body)]);
    added(&own, &given, "allow");
    assert_eq!(verified(&own), clean(1));
}

/// `search` の「過去の記録」の欄
fn past(found: &Value) -> Vec<Value> {
    found["data"]["past"]["items"].as_array().unwrap().clone()
}

fn warned(done: &Value) -> Vec<&str> {
    let all = done["warnings"].as_array().unwrap().iter();
    all.map(|own| own["code"].as_str().unwrap()).collect()
}

/// KBP-25。写しは、`sync` で索引に入り、「過去の記録」の欄にだけ出る。題に当たるものが先で、話し手の呼び名には当たらない
#[test]
fn kbp_25_copies_are_found_only_as_past_records() {
    let place = Place::new();
    place.init();
    let own = place.with(&HUMAN);
    let done = added(&own, &sample(), "allow");
    let talk = done["items"][0]["ref"].as_str().unwrap();

    let found = asked(&own, "search", &["日付"]);
    assert_eq!(past(&found), [] as [Value; 0], "{found}");
    assert_eq!(warned(&found), ["index_stale"]);
    let read = asked(&own, "sync", &[]);
    assert_eq!(warned(&read), [] as [&str; 0], "{read}");

    let found = asked(&own, "search", &["日付"]);
    assert_eq!(warned(&found), [] as [&str; 0], "{found}");
    for column in ["knowledge", "documents"] {
        assert_eq!(found["data"][column]["items"], json!([]), "{found}");
    }
    let all = past(&found);
    assert_eq!(all.len(), 2, "{found}");
    let first = &all[0];
    let want = json!({
        "ref": talk, "class": "archive", "title": "日付の読み取りの相談",
        "summary": "日付は、ファイルの更新日でよいですか。", "state": "available",
        "collection": null, "updated_at": "2030-04-01T09:09:00.000Z", "frozen": false,
        "branch": null, "other_versions": 0, "ai": first["ai"], "external": "none",
        "hit": {"ref": format!("{talk}#line=8-31"), "heading": null,
                "excerpt": first["hit"]["excerpt"], "bytes": first["hit"]["bytes"]},
    });
    assert_eq!(first, &want);
    let excerpt = first["hit"]["excerpt"].as_str().unwrap();
    assert!(excerpt.starts_with("［利用者］日付は"), "{excerpt}");
    assert!(
        all[1]["hit"]["ref"]
            .as_str()
            .unwrap()
            .ends_with("#line=8-12")
    );

    let chosen = |args: &[&str]| past(&asked(&own, "search", args)).len();
    assert_eq!(chosen(&["日付", "--class", "archive"]), 2);
    assert_eq!(chosen(&["日付", "--in", "past"]), 2);
    assert_eq!(chosen(&["日付", "--in", "knowledge,documents"]), 0);
    assert_eq!(chosen(&["日付", "--class", "report"]), 0);
    assert_eq!(chosen(&["利用者"]), 0);
    // 照合には出ない
    let text = "日付の読み取りの相談。日付は、ファイルの更新日でよいですか。";
    let matched = asked(&own, "match", &["--text", text]);
    assert_eq!(matched["data"]["items"], json!([]), "{matched}");
    assert!(!matched.to_string().contains("kbp:source/"), "{matched}");
    // 続きの位置は、欄の中で数える
    let one = asked(&own, "search", &["日付", "--in", "past", "--limit", "1"]);
    let next = one["data"]["past"]["next"].as_str().unwrap();
    let args = ["日付", "--in", "past", "--limit", "1", "--after", next];
    assert_eq!(past(&asked(&own, "search", &args)), all[1..]);
}

/// KBP-18。読めない写しは知らせて、前に入れた分を残す。索引を消して作り直せば、同じ結果になる
#[test]
fn kbp_18_a_copy_that_cannot_be_read_is_told_and_the_rest_stays() {
    let place = Place::new();
    place.init();
    let own = place.with(&HUMAN);
    added(&own, &sample(), "allow");
    asked(&own, "sync", &[]);
    let found = || past(&asked(&own, "search", &["日付"]));
    let first = found();
    let [original, second] = places(&place);
    fs::write(original.join(TALK), "違う中身\n").unwrap();
    // 読んであるものは、読み直さない
    let done = asked(&own, "sync", &[]);
    assert_eq!(warned(&done), [] as [&str; 0], "{done}");
    let done = asked(&own, "sync", &["--rebuild"]);
    assert_eq!(warned(&done), ["archive_damaged"], "{done}");
    let told = &done["warnings"][0];
    assert_eq!(told["ref"], first[0]["ref"]);
    assert!(told["message"].as_str().unwrap().contains(TALK), "{told}");
    assert_eq!(found(), first);

    let ocean = place.db().parent().unwrap().to_path_buf();
    let index = ["", "-wal", "-shm"].map(|end| ocean.join(format!("index.sqlite3{end}")));
    for own in index.iter().filter(|own| own.exists()) {
        fs::remove_file(own).unwrap();
    }
    let done = asked(&own, "sync", &[]);
    assert_eq!(warned(&done), ["archive_damaged"], "{done}");
    assert_eq!(found().len(), 1);

    fs::remove_file(original.join(TALK)).unwrap();
    added(&own, text(&second), "allow");
    asked(&own, "sync", &[]);
    assert_eq!(found(), first);
}

/// KBP-11。送れない写しは、読めていないことも、読めないことも、探した結果でも示さない
#[test]
fn kbp_11_copies_that_cannot_be_sent_leave_no_trace_in_search() {
    let place = Place::new();
    world::connected(&place);
    let person = place.with(&[]);
    let put = |id: &str, ai: &str| {
        let body = talk(&format!("ad:thread/{id}"), "相談", "合言葉の話");
        let name = format!("ad-thread/{id}.md");
        let given = folder(&place, id, &[(&name, &body)]);
        let done = add(&person, &given, ai, &["--as", ADMIN]);
        assert_eq!(done["ok"], true, "{done}");
        done["data"]["items"][0]["ref"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let open = put("aaaa", "allow");
    let values = place.path("ai.jsonl");
    let empty = json!({"ai": {"all": "allow", "except": {}}});
    fs::write(&values, format!("{empty}\n")).unwrap();
    let agent = place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", "ai:codex")]);
    let agent = agent.set("KBP_AI", &format!("@{values}"));
    agent.ok("sync", &[], None);
    let search = || {
        let mut found = agent.ok("search", &["合言葉"], None);
        found["data"]["indexed_at"].take();
        found
    };
    let alone = search();
    assert_eq!(past(&alone)[0]["ref"], *open);

    let hidden = put("bbbb", "allow,codex=deny");
    assert_eq!(search(), alone);
    fs::remove_file(places(&place)[0].join("ad-thread/bbbb.md")).unwrap();
    let done = agent.ok("sync", &[], None);
    assert_eq!(warned(&done), [] as [&str; 0], "{done}");
    assert!(!done.to_string().contains(&hidden), "{done}");
    assert_eq!(search(), alone);

    // 送れるが会話を厳しくするものは、参照だけを返す
    let limited = put("cccc", "allow,agy=deny");
    agent.ok("sync", &[], None);
    let found = search();
    assert_eq!(past(&found).len(), 1, "{found}");
    let apart = &found["data"]["restricted"];
    assert_eq!(apart[0]["ref"], *limited, "{found}");
    assert_eq!(found["more"]["withheld"], Value::Null, "{found}");
}

fn as_admin(own: &Caller, op: &str, args: &[&str]) -> Value {
    own.ok(op, &[args, &["--as", ADMIN]].concat(), None)
}

/// 約束の例の、旧い会話の参照を開く
#[test]
fn old_references_open_as_the_examples() {
    let place = Place::new();
    world::connected(&place);
    let talk = put(&place, &[(EXAMPLE_TALK, &example_talk())], "allow").remove(0);
    let person = place.with(&[("KBP_FOR", "human")]);
    as_admin(&person, "sync", &[]);
    let own = place.with(&[]);
    same_with_file(&own, &as_copied(&example("open.old-ref"), &talk));
    same_with_file(&own, &as_copied(&example("open.old-ref-no-talk"), &talk));
}

/// 約束の例の `resolve.old-refs`。実行のIDは、読める報告があれば報告に、なければ写しの記録になる
#[test]
fn old_references_resolve_as_the_example() {
    resolves_as_the_example(true);
}

/// 印に `report=` がなくても、索引にある報告の実行のIDで、同じ報告になる
#[test]
fn a_run_id_leads_to_the_indexed_report_without_a_mark() {
    resolves_as_the_example(false);
}

fn resolves_as_the_example(marked: bool) {
    const REPO: &str = "7c6b5a49382716055f4e3d2c1b0a99887766554a";
    const THERE: &str = "9999bbbb0000cccc1111dddd2222eeee3333ffff";
    const REPORT: &str = "docs/ai-context/x-0123456789abcdef/RESULT.md";
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    configure(&place, "");
    let body = "# 日付の読み取りを試す\n\n写真20枚で、更新日から日付を決めた\n";
    commit(&place, "甲", "main", "", &[file(REPORT, body)]);
    let head = git(&place, &["-C", "甲", "rev-parse", "main"]);
    let person = place.with(&[("KBP_FOR", "human")]);
    let repo = json!({"name": "写真整理アプリ", "place": place.path("甲"), "repo_id": REPO,
                      "ai": {"all": "allow"}, "rules": [{"pattern": "**", "class": "report"}]});
    let made = person.ok("collection add", &["--as", ADMIN], Some(&repo.to_string()));
    assert_eq!(made["ok"], true, "{made}");
    let report = match marked {
        true => format!(" report=git:{REPO}@{head}:{REPORT}"),
        false => String::new(),
    };
    let goal = format!(
        "---\narchive: wp-goal\nold: \"wp:goal/photo/g-0123456789abcdef01234567\"\ntitle: 撮った日で写真を探せる\n\
         project: photo\nstate: closed\n---\n\
         <!-- wp id=x-0123456789abcdef kind=run state=succeeded at=2030-04-01T09:01:00.000Z\
         {report} -->\n写真20枚で、日付を読めた。\n\n"
    );
    let files = [
        (EXAMPLE_TALK, &*example_talk()),
        ("wp-goal/g-0123456789abcdef01234567.md", &*goal),
    ];
    let talk = put(&place, &files, "allow").remove(0);
    as_admin(&person, "sync", &[]);

    let wanted = as_copied(&example("resolve.old-refs"), &talk);
    same_with_file(&place.with(&[]), &replaced(&wanted, &[(THERE, &head)]));
    let found = as_admin(&person, "open", &["x-0123456789abcdef", "--level", "1"]);
    let data = &found["data"];
    assert_eq!(
        data["heading"]["ref"],
        *format!("git:{REPO}@{head}:{REPORT}"),
        "{found}"
    );
    assert_eq!(data["old_ref"], "x-0123456789abcdef", "{found}");
}

/// 旧い参照の答え：参照ごとの、状態と今の参照
fn answered(found: &Value) -> Vec<(&str, &str)> {
    let all = found["data"]["items"].as_array().unwrap().iter();
    all.map(|own| {
        let to = own["replaced_by"].as_str().or(own["note"].as_str());
        (own["status"].as_str().unwrap(), to.unwrap_or_default())
    })
    .collect()
}

/// 旧い参照は、写し全体か、記録を含む節に当たる。二つ以上に当たれば選ばず、写しにないものと区別する
#[test]
fn old_references_hit_copies_and_records() {
    let place = Place::new();
    place.init();
    let own = place.with(&HUMAN);
    let done = added(&own, &sample(), "allow");
    let [talk, goal] = [0, 1].map(|n| done["items"][n]["ref"].as_str().unwrap());
    let run = "x-0123456789abcdef";

    // 読むまでは、引けない
    let found = asked(&own, "resolve", &[run]);
    assert_eq!(answered(&found)[0].0, "unavailable", "{found}");
    let me = me();
    let args = [run, "--level", "1", "--as", &me];
    own.refused("open", &args, None, "unavailable");
    asked(&own, "sync", &[]);

    let decision = "d-0123456789abcdef01234569";
    let found = asked(
        &own,
        "resolve",
        &[
            "wp:goal/photo/g-0123456789abcdef01234567",
            "g-0123456789abcdef01234567",
            decision,
            run,
            "ad:thread/0a1b2c3d4e5f",
            "ad:thread/ffff00001111",
            "kh:note/1",
        ],
    );
    let (line, last) = (format!("{goal}#line=18-22"), format!("{goal}#line=26-28"));
    // 報告の登録がないので、実行は写しの記録になる
    let want = [
        ("ok", goal),
        ("ok", goal),
        ("ok", &line),
        ("ok", &last),
        ("ok", talk),
        ("not_found", "この会話は、写しに入れていない"),
        ("not_found", "写しにない"),
    ];
    assert_eq!(answered(&found), want, "{found}");

    // 同じ記録を持つ写しがもう一つあると、選べない
    let other = format!(
        "---\narchive: wp-goal\nold: \"wp:goal/other/g-aaaa\"\ntitle: 別の目標\nproject: other\n\
         state: closed\n---\n<!-- wp id={decision} kind=decision state=current \
         at=2030-04-01T09:02:00.000Z -->\n同じ決定\n\n"
    );
    let given = folder(&place, "other", &[("wp-goal/g-aaaa.md", &other)]);
    let other = added(&own, &given, "allow");
    let other = other["items"][0]["ref"].as_str().unwrap();
    asked(&own, "sync", &[]);
    let found = asked(&own, "resolve", &[decision]);
    let (status, note) = answered(&found)[0];
    assert_eq!(status, "unavailable", "{found}");
    assert!(note.contains(goal) && note.contains(other), "{note}");
    let args = [decision, "--level", "1", "--as", &me];
    let refused = own.refused("open", &args, None, "invalid_input");
    assert_eq!(refused["refs"].as_array().unwrap().len(), 2, "{refused}");
}

/// KBP-11。送れない写しに当たる旧い参照は、断るが、短いIDでは、あることを示さない
#[test]
fn kbp_11_old_references_to_copies_that_cannot_be_sent() {
    let place = Place::new();
    world::connected(&place);
    let entry = |id: &str| {
        format!(
            "---\narchive: wp-goal\nold: \"wp:goal/photo/g-{id}\"\ntitle: 目標\nproject: photo\n\
             state: closed\n---\n<!-- wp id=d-{id} kind=decision state=current \
             at=2030-04-01T09:00:00.000Z -->\n決定\n\n\
             <!-- wp id=d-5a3e0000 kind=decision state=current at=2030-04-01T09:00:00.000Z -->\n決定\n\n"
        )
    };
    let open = put(
        &place,
        &[("wp-goal/g-aaaaaaaa.md", &entry("aaaaaaaa"))],
        "allow",
    )
    .remove(0);
    put(
        &place,
        &[("wp-goal/g-bbbbbbbb.md", &entry("bbbbbbbb"))],
        "allow,codex=deny",
    );
    let body = talk("ad:thread/cccc", "相談", "本文");
    put(&place, &[("ad-thread/cccc.md", &body)], "allow,codex=deny");
    let values = place.path("ai.jsonl");
    let empty = json!({"ai": {"all": "allow", "except": {}}});
    fs::write(&values, format!("{empty}\n")).unwrap();
    let agent = place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", "ai:codex")]);
    let agent = agent.set("KBP_AI", &format!("@{values}"));
    agent.ok("sync", &[], None);

    // 送れない写しは、旧い参照の全体が合ったときだけ、あることを示す
    let whole = "wp:goal/photo/g-bbbbbbbb";
    #[rustfmt::skip]
    let refs = ["ad:thread/cccc", "g-bbbbbbbb", "d-bbbbbbbb", "d-5a3e0000", whole,
                "wp:g-bbbbbbbb", "wp:goal/q/g-bbbbbbbb", "wp:d-bbbbbbbb", "wp:d-5a3e0000"];
    let found = agent.ok("resolve", &refs, None);
    let want = format!("{open}#line=11-13");
    let want = [
        ("withheld", ""),
        ("not_found", "写しにない"),
        ("not_found", "写しにない"),
        ("ok", &*want),
        ("withheld", ""),
        ("not_found", "写しにない"),
        ("not_found", "写しにない"),
        ("not_found", "写しにない"),
        ("ok", &*want),
    ];
    assert_eq!(answered(&found), want, "{found}");
    assert!(!found.to_string().contains("bbbbbbbb.md"), "{found}");
    let refused = agent.refused("open", &[refs[0], "--level", "1"], None, "withheld");
    assert_eq!(refused["refs"], json!([refs[0]]), "{refused}");
    agent.refused("open", &[refs[1], "--level", "1"], None, "not_found");
}

/// KBP-11。索引を作る相手には、二つ以上に当たっても、どの相手にも送れる写しだけを候補に並べる。写しの external は、
/// 初めは none
#[test]
fn kbp_11_the_index_is_told_only_copies_open_to_all() {
    let place = Place::new();
    world::connected(&place);
    let entry = |id: &str| {
        format!(
            "---\narchive: wp-goal\nold: \"wp:goal/photo/g-{id}\"\ntitle: 目標\nproject: photo\n\
             state: closed\n---\n<!-- wp id=d-5a3e0000 kind=decision state=current \
             at=2030-04-01T09:00:00.000Z -->\n決定\n\n"
        )
    };
    let files = [
        ("wp-goal/g-aaaaaaaa.md", &*entry("aaaaaaaa")),
        ("wp-goal/g-bbbbbbbb.md", &*entry("bbbbbbbb")),
    ];
    let copy = put(&place, &files, "allow").remove(0);
    let index = place.with(&[("KBP_ACTOR", AUTOMATION), ("KBP_FOR", "index")]);
    index.ok("sync", &[], None);
    let told = |listed: &[&str]| {
        let found = index.ok("resolve", &["d-5a3e0000"], None);
        let (status, note) = answered(&found)[0];
        assert_eq!(status, "unavailable", "{found}");
        let names = listed.iter().map(|own| format!("：{own}"));
        let want = format!(
            "二つ以上に当たるので、選べない{}",
            names.collect::<String>()
        );
        assert_eq!(note, want, "{found}");
        let args = ["d-5a3e0000", "--level", "1"];
        let refused = index.refused("open", &args, None, "invalid_input");
        assert_eq!(refused["refs"], json!(listed), "{refused}");
    };
    told(&[]);
    let args = [
        &*copy,
        "--external",
        "public",
        "--reason",
        "架空",
        "--for",
        "human",
    ];
    as_admin(&place.with(&[]), "visibility", &args);
    told(&[&copy]);
}

fn part(found: &Value, n: usize) -> (&str, &str) {
    let own = &found["data"]["parts"][n];
    (
        own["name"].as_str().unwrap(),
        own["ref"].as_str().unwrap_or_default(),
    )
}

/// 写しを段1～5で開く。行を指せば、かかる記録を丸ごと返し、返した範囲を参照に書く
#[test]
fn copies_open_level_by_level() {
    let place = Place::new();
    place.init();
    let own = place.with(&HUMAN);
    let done = added(&own, &sample(), "allow");
    let talk = done["items"][0]["ref"].as_str().unwrap();
    let at = |lines: &str| format!("{talk}#line={lines}");
    let open = |to: &str, level: &str| asked(&own, "open", &[to, "--level", level]);
    let me = me();
    let refused = |to: &str, code: &str| {
        let args = [to, "--level", "3", "--as", &me];
        let error = own.refused("open", &args, None, code);
        error["message"].as_str().unwrap().to_string()
    };

    let found = open(talk, "1");
    assert_eq!(found["data"]["parts"], json!([]), "{found}");
    assert_eq!(found["data"]["next"][0]["level"], 2, "{found}");
    let found = open(talk, "2");
    let toc = &found["data"]["parts"];
    let toc = toc
        .as_array()
        .unwrap()
        .iter()
        .find(|own| own["name"] == "toc");
    let toc = toc.unwrap()["items"].as_array().unwrap();
    let listed: Vec<_> = toc.iter().map(|own| own["ref"].as_str().unwrap()).collect();
    assert_eq!(listed, [at("8-31"), at("32-41")], "{found}");
    assert_eq!(toc[0]["heading"], "日付は、ファイルの更新日でよいですか。");

    assert!(refused(talk, "invalid_input").contains("節が二つ以上"));
    let found = open(&at("9-9"), "3");
    assert_eq!(part(&found, 0), ("section", &*at("8-10")), "{found}");
    assert_eq!(found["data"]["next"][0]["label"], "会話の目次", "{found}");
    assert!(refused(&at("99-99"), "not_found").contains("41行"));
    refused(&at("1-3"), "not_found");
    refused(&format!("{talk}#sec=x"), "invalid_input");

    let found = open(&at("8-31"), "5");
    assert_eq!(part(&found, 0), ("section", &*at("8-31")), "{found}");
    assert_eq!(part(&found, 1), ("after", &*at("32-41")), "{found}");
    let found = open(talk, "5");
    assert_eq!(part(&found, 0), ("whole", talk), "{found}");
    let want = fs::read_to_string(here("../../archive/sample").join(TALK)).unwrap();
    assert_eq!(found["data"]["parts"][0]["text"], *want);
}

/// 長い写しは、続きから読める。段4の件数は、指した箇所で変わらない
#[test]
fn long_copies_are_paged_and_citing_knowledge_is_counted_over_the_whole() {
    let place = Place::new();
    world::connected(&place);
    let lines = "架空の一行\n".repeat(1500);
    let long = talk("ad:thread/aaaa", "長い相談", &lines);
    let copy = put(&place, &[("ad-thread/aaaa.md", &long)], "allow").remove(0);
    let person = place.with(&[("KBP_FOR", "human")]);
    let whole = as_admin(&person, "open", &[&copy, "--level", "5"]);
    let text = |own: &Value| {
        own["data"]["parts"][0]["text"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let next = whole["more"]["next"].as_str().unwrap();
    let rest = as_admin(&person, "open", &[&copy, "--level", "5", "--after", next]);
    assert_eq!(rest["more"]["next"], Value::Null, "{rest}");
    assert_eq!(text(&whole) + &text(&rest), long);

    let codex = Ai::new(
        Permit::Allow,
        [(Provider::new("codex").unwrap(), Permit::Deny)],
    );
    for (mark, ai) in [("甲", Ai::new(Permit::Allow, [])), ("乙", codex)] {
        let k = knows(&place, None, &write(&draft(mark), ai, &[]));
        prove(&place, &k, &[(&copy, Proof::Case, "", None)]);
    }
    let agent = place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", "ai:codex")]);
    let values = place.path("ai.jsonl");
    let empty = json!({"ai": {"all": "allow", "except": {}}});
    fs::write(&values, format!("{empty}\n")).unwrap();
    let agent = agent.set("KBP_AI", &format!("@{values}"));
    // 索引を作る相手にも、写しの値より厳しくない知識は返し、厳しいものは数える
    let index = place.with(&[("KBP_ACTOR", AUTOMATION), ("KBP_FOR", "index")]);
    for reader in [&agent, &index] {
        for to in [copy.clone(), format!("{copy}#line=6-8")] {
            let found = reader.ok("open", &[&to, "--level", "4"], None);
            assert_eq!(
                found["data"]["parts"][0]["items"].as_array().unwrap().len(),
                1
            );
            assert_eq!(found["more"]["withheld"], 1, "{found}");
            assert!(!found.to_string().contains("乙"), "{found}");
        }
    }
}

/// 旧い参照は、根拠、`basis`、`[Quote]` に使えず、今の参照を示す。引用と抜粋は、写しの記録の本文と照らす
#[test]
fn grounds_take_current_references_and_quotes_match_the_copy() {
    let place = Place::new();
    world::connected(&place);
    let talk = put(&place, &[(EXAMPLE_TALK, &example_talk())], "allow").remove(0);
    let person = place.with(&[("KBP_FOR", "human")]);
    as_admin(&person, "sync", &[]);
    let values = place.path("ai.jsonl");
    let empty = json!({"ai": {"all": "allow", "except": {}}});
    fs::write(&values, format!("{empty}\n")).unwrap();
    let agent = place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", "ai:claude")]);
    let agent = agent.set("KBP_AI", &format!("@{values}"));
    let old = "ad:thread/0a1b2c3d4e5f#seq=11762..11765";
    let now = format!("{talk}#line=12-17");

    let input = json!({"body": "本文", "basis": [old]}).to_string();
    let refused = agent.refused("capture", &[], Some(&input), "invalid_input");
    assert_eq!(refused["refs"], json!([now]), "{refused}");
    assert_eq!(refused["next"], json!(["resolve"]), "{refused}");

    let line = "日付は、ファイルの更新日でよいですか。";
    let checked = |to: &str, text: &str| {
        let more = json!({
            "body": format!("一\n[Quote] 「{text}」（{to}）"),
            "evidence": [{"ref": to, "role": "事例", "depth": "原文と照合", "excerpt": text}],
        });
        let input = plan("new", "例", more).to_string();
        agent.ok("proposal check", &[], Some(&input))
    };
    fn failed(reply: &Value) -> Vec<(&str, String)> {
        let all = reply["data"]["checks"].as_array().unwrap().iter();
        let all = all.filter(|own| own["ok"] == false);
        let all = all.map(|own| (own["code"].as_str().unwrap(), own["message"].to_string()));
        all.collect::<Vec<_>>()
    }
    let got = checked(old, line);
    let all = failed(&got);
    let told = all.iter().find(|own| own.0 == "refs").unwrap();
    assert!(told.1.contains(&now), "{got}");

    let got = checked(&now, line);
    assert_eq!(failed(&got), [], "{got}");
    assert_eq!(got["data"]["not_checked_at"], json!({}), "{got}");
    // 呼び名は、記録の本文ではない
    let got = checked(&now, &format!("［利用者］{line}"));
    let codes: Vec<_> = failed(&got)
        .into_iter()
        .map(|own| own.0.to_string())
        .collect();
    assert_eq!(codes, ["quote", "quote"], "{got}");
    // 指した行にない文は、当たらない
    let got = checked(&format!("{talk}#line=6-8"), line);
    assert_eq!(failed(&got).len(), 2, "{got}");
}

/// KBP-28。旧い参照に当たる今の参照を示す返事（断り方と `proposal check`）は、返す前に、会話の値のファイルに書く。書けなければ、
/// 制限のある参照は示さない
#[test]
fn kbp_28_the_current_reference_is_written_before_it_is_shown() {
    let place = Place::new();
    world::connected(&place);
    let talk = put(
        &place,
        &[(EXAMPLE_TALK, &example_talk())],
        "allow,codex=deny",
    )
    .remove(0);
    as_admin(&place.with(&[("KBP_FOR", "human")]), "sync", &[]);
    let agent = place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", "ai:claude")]);
    let agent = agent.set("KBP_AI", "@run/thread-K/ai.jsonl");
    let open = json!({"ai": {"all": "allow", "except": {}}});
    let now = format!("{talk}#line=12-17");
    let line = json!({"ref": now, "ai": {"all": "allow", "except": {"codex": "deny"}}});
    let old = "ad:thread/0a1b2c3d4e5f#seq=11762..11765";
    let input = json!({"body": "本文", "basis": [old]}).to_string();
    let proof = json!([{"ref": old, "role": "事例", "depth": "未照合"}]);
    let proposed = plan("new", "例", json!({"evidence": proof})).to_string();
    let told = |op: &str, input: &str| {
        write_ai_file(&agent, std::slice::from_ref(&open));
        let out = agent.call(op, &[], Some(input)).to_string();
        let written = ai_file(&agent).contains(&line);
        (out.contains(&now), written)
    };
    assert_eq!(told("capture", &input), (true, true));
    assert_eq!(told("proposal check", &proposed), (true, true));
    std::fs::write(place.dir.join("run/thread-K/ai.jsonl"), "{").unwrap();
    for (op, input) in [("capture", &input), ("proposal check", &proposed)] {
        let out = agent.call(op, &[], Some(input)).to_string();
        assert!(!out.contains(&now), "{out}");
    }
}

/// KBP-27。登録した報告が読めなければ、実行のIDは写しの記録になる。写しの旧い参照で、箇所の書き方が違えば、理由を示す
#[test]
fn kbp_27_the_record_answers_when_the_report_cannot_be_read() {
    let place = Place::new();
    place.init();
    configure(&place, "");
    commit(&place, "甲", "main", "", &[file("docs/a.md", "# 別\n")]);
    let own = place.with(&HUMAN);
    // 見本の実行の印が指す報告の、コミットがないリポジトリ
    let repo = json!({"name": "甲", "place": place.path("甲"), "repo_id": "7c6b5a49382716055f4e3d2c1b0a99887766554a",
                      "ai": {"all": "allow"}, "rules": [{"pattern": "**", "class": "report"}]});
    own.ok("collection add", &["--as", &me()], Some(&repo.to_string()));
    let done = added(&own, &sample(), "allow");
    let goal = done["items"][1]["ref"].as_str().unwrap();
    asked(&own, "sync", &[]);
    let run = "x-0123456789abcdef";
    let lines = [
        "wp:goal/photo/g-0123456789abcdef01234567#line=1",
        "ad:thread/0a1b2c3d4e5f#line=1",
    ];
    let found = asked(&own, "resolve", &[run, lines[0], lines[1]]);
    let want = [
        ("ok", &*format!("{goal}#line=26-28")),
        ("not_found", "箇所の書き方が違う"),
        ("not_found", "箇所は #seq=<番号>..<番号> で書く"),
    ];
    assert_eq!(answered(&found), want, "{found}");
    let opened = asked(&own, "open", &[run, "--level", "1"]);
    let to = opened["data"]["heading"]["ref"].as_str().unwrap();
    assert!(to.starts_with(goal), "{opened}");
}
