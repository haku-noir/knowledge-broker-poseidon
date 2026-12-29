//! 控えの操作。例（`contracts/kbp-io/examples/backup-*`）との突き合わせと、例にない場面。

mod common;

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

use common::example::{example, replaced, same, same_after};
use common::world::{self, ADMIN, connected, deny_codex, knowledge, ruin};
use common::{Caller, OWNER, Place};
use kbp_rules::knowledge::Impact;
use serde_json::{Value, json};

const OP: &str = "01QAP8QZ00YYPN7BZNJT28ZW04";
const HUMAN: [(&str, &str); 1] = [("KBP_FOR", "human")];

fn me() -> String {
    format!("name:{OWNER}")
}

fn backups(own: &Caller) -> Vec<Value> {
    let all = own.ok("backup list", &[], None)["data"]["backups"].take();
    all.as_array().unwrap().clone()
}

fn id(own: &Value) -> &str {
    own["id"].as_str().unwrap()
}

/// 控えの場所に、新しい控えを作り、その番号を返す
fn back_up(own: &Caller, by: &str) -> String {
    let made = own.ok("backup create", &["--as", by], None);
    id(&made["data"]["backup"]).into()
}

fn folder(place: &Place) -> PathBuf {
    place.db().with_file_name("backups")
}

fn names(folder: &PathBuf) -> BTreeSet<String> {
    let all = fs::read_dir(folder).unwrap();
    all.map(|own| own.unwrap().file_name().into_string().unwrap())
        .collect()
}

/// ファイルを読めないようにする。返したものを捨てるまで続く
#[cfg(windows)]
fn shut(path: &Path) -> impl Drop + use<> {
    use std::os::windows::fs::OpenOptionsExt;
    struct Held(#[allow(dead_code)] File);
    impl Drop for Held {
        fn drop(&mut self) {}
    }
    Held(File::options().read(true).share_mode(6).open(path).unwrap())
}

#[cfg(unix)]
fn shut(path: &Path) -> impl Drop + use<> {
    use std::os::unix::fs::PermissionsExt;
    struct Held(PathBuf);
    impl Drop for Held {
        fn drop(&mut self) {
            fs::set_permissions(&self.0, fs::Permissions::from_mode(0o644)).unwrap();
        }
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
    Held(path.to_owned())
}

/// 控えを一つ作り、返事と、できた控えのファイルを返す
fn first_backup(place: &Place, more: &[&str]) -> (Value, PathBuf) {
    place.init();
    let own = place.with(&[]);
    own.ok("backup list", &[], None);
    let before =
        fs::read_dir(folder(place)).map_or_else(|_| BTreeSet::new(), |_| names(&folder(place)));
    let me = me();
    let args = [&["--as", &me][..], more].concat();
    let made = own.ok("backup create", &args, None);
    let new = names(&folder(place));
    let new: Vec<_> = new
        .difference(&before)
        .filter(|own| own.ends_with(".sqlite3"))
        .collect();
    assert_eq!(new.len(), 1, "{new:?}");
    (made, folder(place).join(new[0]))
}

/// KBP-5。開けない控えがある間、`--op` を渡した作成は、二つ目かもしれないので断る。開ければ、最初の控えを返す
#[test]
fn kbp_5_a_resent_backup_is_refused_while_one_cannot_be_opened() {
    let place = Place::new();
    let (first, path) = first_backup(&place, &["--op", OP]);
    let own = place.with(&[]);
    let me = me();
    let args = ["--as", &me, "--op", OP];
    let all = names(&folder(&place));
    let held = shut(&path);
    for more in [&["--json"][..], &["--json", "--dry-run"]] {
        let sent = [&["backup", "create"][..], &args, more].concat();
        let got = own.reply("backup create", &sent, None);
        assert_eq!(got["error"]["code"], "unavailable", "{got}");
    }
    drop(held);
    assert_eq!(names(&folder(&place)), all);
    assert_eq!(own.ok("backup create", &args, None)["data"], first["data"]);
}

/// `--op` を渡さなければ、送り直しではないので、開けない控えがあっても作る。開けない控えは、そのまま残る
#[test]
fn kbp_5_a_new_backup_is_made_while_one_cannot_be_opened() {
    let place = Place::new();
    let (first, path) = first_backup(&place, &[]);
    let own = place.with(&[]);
    let (me, before) = (me(), fs::read(&path).unwrap());
    let held = shut(&path);
    own.ok("backup create", &["--as", &me, "--dry-run"], None);
    let made = own.ok("backup create", &["--as", &me], None);
    drop(held);
    assert_ne!(id(&made["data"]["backup"]), id(&first["data"]["backup"]));
    assert_eq!(fs::read(&path).unwrap(), before);
}

// ---- 例 ----

/// 例の控えの番号を、実際の番号に替える
fn for_backup(name: &str, id: &str) -> Value {
    replaced(&example(name), &[("01QAP4QSE0PWY8JFT8KC5XTYX2", id)])
}

#[test]
fn reading_and_making_match_the_examples() {
    let place = Place::new();
    connected(&place);
    let own = place.with(&[]);
    same(&own, &example("backup-list.ok"));
    let made = backups(&own);
    same(&own, &for_backup("backup-verify.ok", id(&made[0])));
    same(&own, &example("backup-create.ok"));

    let outside = place.path("外").replace('\\', "/");
    fs::create_dir(&outside).unwrap();
    let to = [("外付けの保存場所", &*outside)];
    let copied = same(&own, &replaced(&example("backup-create.to-by-person"), &to));
    let copied = copied["data"]["backup"]["place"].as_str().unwrap();
    assert!(copied.starts_with(&outside) && fs::exists(copied).unwrap());
}

/// 例の件数は、例の世界にある、知識8、変更案12、投入2、資料4の合計。同じだけ作ると、控えも書き出しも、同じ数になる。版は分けて
/// 数えない
#[test]
fn counts_match_the_examples() {
    let place = Place::new();
    connected(&place);
    let own = place.with(&HUMAN);
    let who = ["--as", ADMIN];
    let all = [(); 8].map(|()| world::version(&place, None, "元", Impact::Normal));
    world::version(&place, Some(&all[0]), "次", Impact::Normal);
    let new = world::plan("new", "案", json!({}));
    (0..12).for_each(|_| drop(world::add(&own, &who, &new)));
    for body in ["一つ目", "二つ目"] {
        own.ok("capture", &[&who[..], &["--body", body]].concat(), None);
    }
    let tool = json!({"class": "tool", "title": "道具", "summary": "用途", "place": "tool"});
    (0..4).for_each(|_| drop(own.ok("source add", &who, Some(&tool.to_string()))));
    let wanted = |name: &str, at: &str| example(name)["stdout"]["data"].pointer(at).cloned();
    let at = "/backup/objects";
    let made = own.ok("backup create", &who, None);
    let made = made["data"].pointer(at).cloned();
    assert_eq!(made, wanted("backup-create.ok", at));
    assert_eq!(made, wanted("backup-create.to-by-person", at));
    let to = place.path("all.jsonl");
    let done = own.ok("export", &[&who[..], &["--to", &to]].concat(), None);
    assert_eq!(
        Some(done["data"]["objects"].clone()),
        wanted("export.ok", "/objects")
    );
}

/// 大きさと照合値は、書いたファイルのもの。人が頼んでも、今あるファイルには触れない
#[test]
fn exporting_matches_the_example() {
    let place = Place::new();
    connected(&place);
    knowledge(&place, ADMIN);
    let own = place.with(&[]);
    let before = back_up(&own, ADMIN);
    let outside = place.path("外").replace('\\', "/");
    fs::create_dir(&outside).unwrap();
    let wanted = replaced(&example("export.ok"), &[("外付けの保存場所", &*outside)]);
    let got = same(&own, &wanted);
    let path = got["data"]["place"].as_str().unwrap();
    assert_eq!(path, wanted["stdout"]["data"]["place"]);
    let bytes = fs::read(path).unwrap();
    let head: Value = serde_json::from_slice(bytes.split(|b| *b == b'\n').next().unwrap()).unwrap();
    let part = [
        &got["data"]["bytes"],
        &got["data"]["objects"],
        &head["objects"],
        &head["contract"],
    ];
    assert_eq!(
        part,
        [&json!(bytes.len()), &json!(1), &json!(1), &json!("0.9")]
    );
    assert_eq!(same(&own, &wanted), got);
    // 書き出す前の控えに戻しても、書き出したことは残っている
    own.ok(
        "backup restore",
        &["--as", ADMIN, "--backup", &before],
        None,
    );
    assert_eq!(same(&own, &wanted), got);

    let person = ["--as", ADMIN, "--to"];
    for (to, code) in [
        (path, "invalid_input"),
        (&*outside, "invalid_input"),
        ("all.jsonl", "invalid_input"),
        (&place.path("ない/all.jsonl"), "invalid_input"),
        (&format!("{outside}/a:b.jsonl"), "invalid_input"),
        (
            folder(&place).join("all.jsonl").to_str().unwrap(),
            "invalid_input",
        ),
    ] {
        let error = own.refused("export", &[&person[..], &[to]].concat(), None, code);
        assert!(!error.to_string().contains("jsonl"), "{error}");
    }
    let error = own.refused("export", &["--as", ADMIN], None, "invalid_input");
    assert_eq!(error["missing"][0]["field"], "to");
    let new = format!("{outside}/new.jsonl");
    let tried = own.ok(
        "export",
        &[&person[..], &[&new, "--dry-run"]].concat(),
        None,
    );
    assert_eq!(
        (&tried["data"]["objects"], &tried["data"]["sha256"]),
        (&json!(1), &Value::Null)
    );
    assert_eq!(names(&outside.into()).len(), 1);
    assert_eq!(fs::read(path).unwrap(), bytes);
}

/// 会話の値のファイルは、読みも書きもしない
#[test]
fn agents_are_refused_as_in_the_examples() {
    let place = Place::new();
    connected(&place);
    let file = place.dir.join("run/thread-K/ai.jsonl");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    for name in [
        "backup-create.to-by-agent",
        "backup-restore.agent",
        "export.agent",
    ] {
        let own = example(name);
        let lines = |at: &str| {
            let all = own["ai_file"][at].as_array().unwrap().iter();
            all.map(|own| format!("{own}\n")).collect::<String>()
        };
        fs::write(&file, lines("before")).unwrap();
        let id = id(&backups(&place.with(&[]))[0]).to_owned();
        match name {
            "backup-restore.agent" => same(&place.with(&[]), &for_backup(name, &id)),
            _ => same(&place.with(&[]), &own),
        };
        assert_eq!(fs::read_to_string(&file).unwrap(), lines("after"), "{name}");
    }
}

#[test]
fn restoring_matches_the_examples() {
    let place = Place::new();
    connected(&place);
    let own = place.with(&[]);
    let first = id(&backups(&own)[0]).to_owned();
    let tried = for_backup("backup-restore.tried", &first);
    same_after(&own, &tried, None, |reply| {
        // 試すだけでも、控えから戻す返事の形に合う。控えの後に足した担当だけが失われる。
        common::shape::check("backup restore", reply, 0);
        let extra = json!({
            "readable": true, "lost": [], "lost_count": 0, "lost_actors": [world::AGENT],
            "unknown": [], "unknown_count": 0, "unknown_texts": 0,
        });
        let data = reply["data"].as_object_mut().unwrap();
        for (name, value) in extra.as_object().unwrap() {
            assert_eq!(data.remove(name).as_ref(), Some(value), "{name}");
        }
    });
    same(&own, &for_backup("backup-restore.ok", &first));
    ruin(&place);
    same(&own, &for_backup("backup-restore.database-broken", &first));
}

/// 例は `refs` が空だが、当て直せない対象を挙げる
#[test]
fn what_cannot_be_reapplied_matches_the_example() {
    let place = Place::new();
    connected(&place);
    let known = knowledge(&place, ADMIN);
    let outside = place.path("外");
    fs::create_dir(&outside).unwrap();
    let own = place.with(&HUMAN);
    let args = ["--as", ADMIN, "--to", &outside];
    let copied = own.ok("backup create", &args, None);
    let copied = copied["data"]["backup"]["place"].as_str().unwrap();
    ruin(&place);
    fs::remove_dir_all(folder(&place)).unwrap();
    let place_in = [("外付けの保存場所/kbp-0325.sqlite3", copied)];
    let mut wanted = replaced(&example("backup-restore.cannot-reapply"), &place_in);
    wanted["stdout"]["error"]["refs"] = json!([known]);
    same(&own, &wanted);

    // 読む相手が人でなければ、あることだけを示す（KBP-11）
    let args = ["--as", ADMIN, "--place", copied];
    let ai = place.with(&[]);
    let error = ai.refused("backup restore", &args, None, "blocked");
    assert_eq!(error["refs"], json!([]));
    let message = error["message"].as_str().unwrap();
    assert!(message.contains("示していない対象がある"));
    let dry = [&args[..], &["--dry-run"]].concat();
    let shown = ai.ok("backup restore", &dry, None)["data"].take();
    let part = ["readable", "numbers", "unknown", "unknown_count"].map(|key| shown[key].clone());
    assert_eq!(json!(part), json!([false, "skipped", [], 1]));
    let accepted = [&args[..], &["--accept-loss"]].concat();
    let done = ai.ok("backup restore", &accepted, None);
    assert_eq!(done["data"]["numbers"], "skipped");
}

/// 扱える操作の例は、この試験か、ほかの試験で、すべて比べている
#[test]
fn every_example_is_compared() {
    let folder = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../contracts/kbp-io/examples"
    );
    let ours = |own: &String| {
        ["version.", "init.", "backup-", "export."]
            .iter()
            .any(|op| own.starts_with(op))
    };
    let all = names(&folder.into()).into_iter().filter(ours);
    let tests = [
        include_str!("backup.rs"),
        include_str!("examples.rs"),
        include_str!("stand_in.rs"),
    ];
    for own in all {
        let name = format!("\"{}\"", own.strip_suffix(".json").unwrap());
        assert!(tests.iter().any(|text| text.contains(&name)), "{name}");
    }
}

// ---- 例にない場面 ----

#[test]
fn backups_show_who_made_them_even_without_the_database() {
    let place = Place::new();
    place.init();
    let (own, me) = (place.with(&[]), me());
    let args = ["--as", &me, "--op", OP];
    let first = own.ok("backup create", &args, None);
    assert_eq!(first["data"]["backup"]["by"], me);
    // KBP-5
    assert_eq!(own.ok("backup create", &args, None), first);
    let add = ["--as", &me, "--name", "係", "--kind", "agent"];
    own.ok("actor add", &add, None);
    place
        .with(&[("KBP_ACTOR", "name:係")])
        .ok("backup create", &[], None);
    // 試すだけなら、下の一覧は増えない
    let dry = own.ok("backup create", &["--as", &me, "--dry-run"], None);
    assert_eq!(dry["data"]["backup"]["by"], me);
    own.refused(
        "backup create",
        &["--as", &me, "--to", "相対"],
        None,
        "invalid_input",
    );
    own.refused("backup list", &["--for", "human"], None, "invalid_input");

    let all = backups(&own);
    let by: Vec<&Value> = all.iter().map(|own| &own["by"]).collect();
    assert_eq!(by, [&json!(me), &json!("name:係")]);
    let text = place.run(&["backup", "list"]).stdout;
    for own in &all {
        assert!(text.contains(id(own)) && text.contains(own["by"].as_str().unwrap()));
    }

    ruin(&place);
    assert_eq!(backups(&own), all);
    let good = own.ok("backup verify", &[id(&all[1]), "--for", "human"], None);
    assert_eq!(good["data"]["good"], true);
    let error = place.with(&[("KBP_FOR", "ai:claude")]).refused(
        "backup list",
        &["--for", "human"],
        None,
        "not_permitted",
    );
    assert_eq!(error["rule"], "KBP-35");
    own.refused("backup verify", &["秘"], None, "invalid_input");
    own.refused("backup verify", &[OP], None, "not_found");
    let named = all[0]["place"].as_str().unwrap();
    let path = place.db().with_file_name(named);
    let whole = fs::read(&path).unwrap();
    // 表の定義や担当のページが壊れると、控えとして開けない。開けるが、壊れていると分かるページを探す
    let mut bad = Value::Null;
    for page in whole.chunks(4096).enumerate().map(|own| own.0).skip(1) {
        let mut bytes = whole.clone();
        bytes[page * 4096..][..4096].fill(7);
        fs::write(&path, bytes).unwrap();
        bad = own.call("backup verify", &[id(&all[0])], None);
        if bad["ok"] == true {
            break;
        }
        assert_eq!(bad["error"]["code"], "not_found");
    }
    assert_eq!(bad["data"]["good"], false);
    assert_ne!(bad["data"]["problems"], json!([]));
}

/// 試すだけなら、何が失われ、何を当て直すかを示し、何も変えない
#[test]
fn kbp_34_a_dry_run_tells_what_a_restore_would_do() {
    let place = Place::new();
    place.init();
    let me = me();
    let (own, human) = (place.with(&[]), place.with(&HUMAN));
    let kept = knowledge(&place, &me);
    let old = back_up(&own, &me);
    let lost = knowledge(&place, &me);
    deny_codex(&place, &me, &kept);
    own.ok(
        "actor add",
        &["--as", &me, "--name", "係", "--kind", "agent"],
        None,
    );
    let before = (fs::read(place.db()).unwrap(), names(&folder(&place)));

    let args = ["--as", &me, "--backup", &old];
    let dry = [&args[..], &["--dry-run"]].concat();
    let shown = human.ok("backup restore", &dry, None);
    let data = &shown["data"];
    assert_eq!(id(&data["backup"]), old);
    let mut rest = data.clone();
    rest.as_object_mut().unwrap().remove("backup");
    let mut wanted = json!({
        "readable": true, "numbers": "carried", "reapplied": {"visibility": 1, "redacted": 0},
        "position": null, "previous_place": null, "database": "readable", "resync": true,
        "lost": [lost], "lost_count": 1, "lost_actors": ["name:係"],
        "unknown": [], "unknown_count": 0, "unknown_texts": 0,
    });
    assert_eq!(rest, wanted);
    assert_eq!(shown["more"]["withheld"], 0);
    // KBP-11
    let shown = own.ok("backup restore", &dry, None);
    wanted["lost"] = json!([]);
    wanted["backup"] = shown["data"]["backup"].clone();
    assert_eq!(
        (&shown["data"], &shown["more"]["withheld"]),
        (&wanted, &json!(1))
    );
    assert_eq!(
        (fs::read(place.db()).unwrap(), names(&folder(&place))),
        before
    );

    let args = [&args[..], &["--op", OP]].concat();
    let done = own.ok("backup restore", &args, None);
    assert_eq!(done["data"]["reapplied"]["visibility"], 1);
    assert_eq!(done["data"]["backup"]["by"], me);
    // KBP-5。試すときも、済んだと分かる
    assert_eq!(own.ok("backup restore", &args, None), done);
    let after = fs::read(place.db()).unwrap();
    let again = [&args[..], &["--dry-run"]].concat();
    assert_eq!(own.ok("backup restore", &again, None), done);
    let more = [&again[..], &["--accept-loss"]].concat();
    own.refused("backup restore", &more, None, "op_mismatch");
    let agent = [&again[..], &["--for", "ai:claude"]].concat();
    own.refused("backup restore", &agent, None, "op_mismatch");
    assert_eq!(fs::read(place.db()).unwrap(), after);
    let agent = [&dry[..], &["--for", "ai:claude"]].concat();
    let error = own.refused("backup restore", &agent, None, "needs_person");
    assert_eq!(error["rule"], "KBP-34");
    for args in [
        vec![],
        vec!["--backup", "秘"],
        vec!["--place", "相対"],
        vec!["--backup", OP, "--place", &place.path("外")],
    ] {
        let args = [&["--as", &*me][..], &args].concat();
        own.refused("backup restore", &args, None, "invalid_input");
    }
    own.refused(
        "backup restore",
        &["--as", &me, "--backup", OP],
        None,
        "not_found",
    );
    // 今のDBが壊れているときと、ないとき
    fs::write(place.db(), "壊れた").unwrap();
    for (database, op) in [
        ("broken", "01QAP8QZ00YYPN7BZNJT28ZW05"),
        ("missing", "01QAP8QZ00YYPN7BZNJT28ZW06"),
    ] {
        let args = ["--as", &me, "--backup", &old, "--dry-run", "--op", op];
        let shown = own.ok("backup restore", &args, None);
        assert_eq!(shown["data"]["database"], database, "{shown}");
        assert_eq!(shown["data"]["readable"], false);
        for end in ["", "-wal", "-shm"] {
            let _ = fs::remove_file(format!("{}{end}", place.db().display()));
        }
    }
}

/// 途中で止まった写しは、残った名前だけを示して断る。渡されたフォルダは出さない（KBP-11）
#[test]
fn an_incomplete_copy_is_told_by_name() {
    let place = Place::new();
    place.init();
    let (own, me, outside) = (place.with(&[]), me(), place.path("秘"));
    fs::create_dir(&outside).unwrap();
    let args = ["--as", &me, "--to", &outside, "--op", OP];
    own.ok("backup create", &args, None);
    let left = names(&PathBuf::from(&outside));
    let record = left
        .iter()
        .find(|own| own.ends_with(".after.jsonl"))
        .unwrap();
    fs::remove_file(PathBuf::from(&outside).join(record)).unwrap();
    let error = own.refused("backup create", &args, None, "unavailable");
    let message = error["message"].as_str().unwrap();
    let backup = left.iter().find(|own| own.ends_with(".sqlite3")).unwrap();
    assert!(
        message.contains(backup) && !message.contains('秘'),
        "{message}"
    );
}

#[test]
fn a_held_lock_is_busy() {
    let place = Place::new();
    place.init();
    fs::create_dir(place.dir.join("conf")).unwrap();
    fs::write(place.dir.join("conf/kbp.toml"), "lock_wait_seconds = 0\n").unwrap();
    let lock = File::open(place.db().with_file_name("lock")).unwrap();
    lock.lock().unwrap();
    let own = place.with(&[("KBP_CONFIG", &place.path("conf"))]);
    own.refused("backup create", &["--as", &me()], None, "busy");
}

/// DBがなく、控えだけが残っていれば、`init` は断って、戻すことを勧める
#[test]
fn init_is_refused_while_backups_are_left() {
    let place = Place::new();
    place.init();
    let own = place.with(&[]);
    back_up(&own, &me());
    for end in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(place.db().with_file_name(format!("kbp.sqlite3{end}")));
    }
    let error = own.refused("init", &["--admin-name", "名前"], None, "blocked");
    assert_eq!(error["next"], json!(["backup restore"]));
}

/// 控えの日付は、PCの暦で決まる。二つの時間帯は、26時間離れているので、いつでも日付が違う
#[test]
fn backups_are_dated_by_the_local_calendar() {
    let place = Place::new();
    place.init();
    let days = ["<+14>-14", "<-12>12"].map(|zone| {
        let own = place.with(&[("TZ", zone)]);
        let made = own.ok("backup create", &["--as", &me()], None);
        let path = made["data"]["backup"]["place"].as_str().unwrap();
        path["backups/kbp-".len()..][..8].to_owned()
    });
    assert!(days[0] > days[1], "{days:?}");
}
