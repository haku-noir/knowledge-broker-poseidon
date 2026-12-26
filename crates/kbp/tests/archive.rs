//! 廃止した製品の記録の写しを入れる操作と、ファイルを確かめる操作。見本は架空のもの（`archive/sample/`）。

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::world::{self, ADMIN, AGENT};
use common::{Caller, OWNER, Place};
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

/// `tools/check.py` からは、それを動かしているPythonを使う
fn python(args: &[&str]) -> String {
    let python = std::env::var_os("PYTHON");
    let python = python.unwrap_or(if cfg!(windows) { "python" } else { "python3" }.into());
    let out = Command::new(python)
        .args(["-I", "-B"])
        .arg(here("tests/archive.py"))
        .arg(here("../../archive"))
        .args(args)
        .output()
        .expect("Python が要る");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    String::from_utf8(out.stdout).unwrap()
}

fn sample() -> String {
    text(&here("../../archive/sample")).into()
}

/// 見本の一覧と全部のファイルを、`to` に写す
fn sample_to(to: &Path) {
    common::copy_folder(Path::new(&sample()), to);
}

/// 渡した名前と中身のファイルと、その一覧を作る
fn folder(place: &Place, name: &str, files: &[(&str, &str)]) -> String {
    let folder = place.dir.join(name);
    for (name, body) in files {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    let folder: String = text(&folder).into();
    python(&["relist", &folder]);
    folder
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
