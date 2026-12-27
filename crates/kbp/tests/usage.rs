//! 引数、環境変数、入力、場所と、`docs/detail.md` の12章の決まりを、コマンドを起動して確かめる。

mod common;

use std::fs;

use common::{OWNER, Place, contract};
use serde_json::{Value, json};

const OP: &str = "01QAP8QZ00YYPN7BZNJT28ZW04";
const OTHER_OP: &str = "01QAP8QZ007SQ6DTPW9R5A2B28";
/// 断りの文に出てはいけない、渡した値
const SECRET: &str = "秘";

fn me() -> String {
    format!("name:{OWNER}")
}

fn place() -> Place {
    let place = Place::new();
    place.init();
    place
}

// ---- 引数と領域 ----

/// 領域が決まる前に断るときは、`space` が `null` になる
#[test]
fn bad_arguments_are_refused_with_the_space_when_it_is_known() {
    let place = Place::new();
    let (main, invalid, unsupported) = (json!("main"), "invalid_input", "unsupported");
    for (env, args, code, space) in [
        ("", "", invalid, &main),
        ("", "version --bogus", invalid, &main),
        ("", "version extra", invalid, &main),
        ("", "version --dry-run", invalid, &main),
        ("", "frobnicate", unsupported, &main),
        ("", "actor frobnicate", unsupported, &main),
        ("", "actor", unsupported, &main),
        ("", "-- version", invalid, &main),
        ("", "--json version", invalid, &main),
        ("", "--space main version --space main", invalid, &main),
        (
            "",
            "--space other version --space main",
            invalid,
            &Value::Null,
        ),
        (
            "",
            "--space=main version --space=other",
            invalid,
            &Value::Null,
        ),
        ("", "version --space", invalid, &Value::Null),
        ("", "version --space other", unsupported, &Value::Null),
        ("", "version --space Main", invalid, &Value::Null),
        ("", "version --space=com1", invalid, &Value::Null),
        ("", "frobnicate --space other", unsupported, &Value::Null),
        ("other", "version", unsupported, &Value::Null),
        ("other", "version --bogus", invalid, &Value::Null),
        ("other", "version --bogus --space main", invalid, &main),
        ("Main", "version", invalid, &Value::Null),
    ] {
        let own = match env {
            "" => place.with(&[]),
            _ => place.with(&[("KBP_SPACE", env)]),
        };
        let all: Vec<&str> = args.split(' ').filter(|own| !own.is_empty()).collect();
        let got = own.reply("version", &[&all[..], &["--json"]].concat(), None);
        let part = (&got["error"]["code"], &got["space"]);
        assert_eq!(part, (&json!(code), space), "{env} {args}");
    }
    let other = place.with(&[("KBP_SPACE", "other")]);
    other.ok("version", &["--space", "main"], None);
}

/// 約束1章。位置で渡すものと指定は、どちらが先でも、間に挟んでも、同じに読む
#[test]
fn positions_and_options_come_in_any_order() {
    let place = place();
    let (own, me) = (place.with(&[]), me());
    let made = own.ok("backup create", &["--as", &me], None);
    let backup = made["data"]["backup"]["id"].as_str().unwrap();
    let [a, b] = ["一つ目", "二つ目"].map(|body| {
        let made = own.ok("capture", &["--as", &me, "--body", body], None);
        let made = made["data"]["items"][0]["ref"].as_str().unwrap();
        made.to_owned()
    });
    for (op, orders) in [
        (
            "resolve",
            vec![
                vec![&*a, &b, "--for", "human", "--as", &me],
                vec!["--for", "human", "--as", &me, &a, &b],
                vec!["--for", "human", &a, &b, "--as", &me],
                vec![&a, "--for", "human", &b, "--as", &me],
            ],
        ),
        (
            "links",
            vec![vec![&*a, "--same-version"], vec!["--same-version", &a]],
        ),
        (
            "backup verify",
            vec![vec![backup, "--for", "ai"], vec!["--for", "ai", backup]],
        ),
    ] {
        let all: Vec<_> = orders.iter().map(|args| own.ok(op, args, None)).collect();
        assert!(all.iter().all(|got| *got == all[0]), "{op}: {all:?}");
    }
    let none = "kbp:proposal/01QAP8QZ00YYPN7BZNJT28ZW04@1";
    for args in [[none, "--as", &me], ["--as", &me, none]] {
        own.refused("proposal withdraw", &args, None, "not_found");
    }
}

/// 約束1章。`--help` は、`--json` があっても、領域もDBもWMHもなくても、人向けの使い方を返す
#[test]
fn help_is_for_people_and_needs_nothing() {
    let place = Place::new();
    let help = |args: &[&str]| {
        let out = place.with(&[("KBP_SPACE", "使えない名前")]).run(args, None);
        assert_eq!((out.code, &*out.stderr), (0, ""), "{args:?}");
        out.stdout
    };
    let whole = help(&["--help"]);
    for part in [
        "kbp version",
        "kbp capture",
        "kbp backup restore",
        "まだ扱えない",
        "proposal accept",
    ] {
        assert!(whole.contains(part), "{part}\n{whole}");
    }
    // 約束の操作は、どれも出る
    for own in contract("kbp-io/ops.json")["ops"].as_array().unwrap() {
        assert!(whole.contains(own["op"].as_str().unwrap()), "{own}");
    }
    assert_eq!(help(&["--json", "--help"]), whole);
    assert_eq!(help(&[SECRET, "--help"]), whole);

    let capture = help(&["capture", "--help"]);
    for part in ["--body", "--basis", "--source", "--dry-run", "--input"] {
        assert!(capture.contains(part), "{part}\n{capture}");
    }
    assert!(!capture.contains("--accept-loss"));
    for args in [
        &["capture", "--json", "--help"][..],
        &["--space", "main", "capture", "--help"],
        &["capture", "--body", SECRET, "--help"],
        &["capture", "--dry-run", SECRET, "--help", "--bogus"],
    ] {
        assert_eq!(help(args), capture, "{args:?}");
    }
    assert!(help(&["resolve", "--help"]).contains("kbp resolve <参照>..."));
    assert!(help(&["source", "check", "--help"]).contains("まだ扱えない"));
    let accept = help(&["proposal", "accept", "--help"]);
    assert!(accept.contains("--expect") && accept.contains("--decided-by"));
    assert!(!help(&["review", "--help"]).contains("--decided-by"));
    assert!(help(&["proposal", "add", "--help"]).contains("--accept"));
    let group = help(&["proposal", "--help"]);
    assert!(group.contains("kbp proposal add") && group.contains("proposal accept"));
    assert!(!group.contains("kbp capture"));
    // 何も作らない
    assert!(!place.root_of("LOCALAPPDATA").exists() && !place.root_of("APPDATA").exists());
}

#[test]
fn every_other_operation_of_the_contract_is_unsupported() {
    let place = Place::new();
    let ops = contract("kbp-io/ops.json");
    for own in ops["ops"].as_array().unwrap() {
        let op = own["op"].as_str().unwrap();
        if [
            "version",
            "init",
            "capture",
            "resolve",
            "show",
            "links",
            "match",
            "search",
            "open",
            "kinds",
            "export",
            "review",
            "inbox",
            "changes",
            "visibility",
            "redact",
        ]
        .contains(&op)
            || op.starts_with("backup ")
            || op.starts_with("proposal ")
        {
            continue;
        }
        let error = place
            .with(&[])
            .refused(op, &["--limit", "1"], None, "unsupported");
        assert!(error["message"].as_str().unwrap().contains(op));
    }
}

/// KBP-11。断る文と標準エラーに、渡された値を出さない
#[test]
fn kbp_11_refusals_never_echo_the_input() {
    let place = place();
    let path = place.path(SECRET);
    let me = me();
    let add = ["actor", "add", "--as", &me];
    let options = [
        "--as",
        "--for",
        "--channel",
        "--source",
        "--op",
        "--data",
        "--input",
        "--kind",
    ];
    let mut all: Vec<Vec<&str>> = options
        .map(|name| [&add[..], &[name, SECRET]].concat())
        .into();
    let missing = format!("@{path}");
    let (option, space) = (format!("--{SECRET}"), format!("--space={SECRET}"));
    let named = format!("name:{SECRET}");
    all.extend([
        vec![SECRET],
        vec!["actor", SECRET],
        vec!["version", SECRET],
        vec!["version", &option],
        vec!["version", &space],
        vec!["version", "--space", SECRET],
        vec!["version", "--", SECRET],
        [
            &add[..],
            &["--name", "名前", "--kind", "agent", "--source", &missing],
        ]
        .concat(),
        [&add[..], &["--input", &path]].concat(),
        vec![
            "actor", "add", "--as", &named, "--name", SECRET, "--kind", "agent",
        ],
        vec![
            "actor", "link", "--as", &me, "--name", SECRET, "--actor", SECRET,
        ],
        vec!["actor", "list", "--as", &named, "--for", "human"],
        vec!["actor", "list", "--data", &path],
        vec!["backup", "create", "--as", &me, "--to", &path],
        vec!["backup", "verify", SECRET],
        vec!["backup", "restore", "--as", &me, "--backup", SECRET],
        vec!["backup", "restore", "--as", &me, "--place", &path],
    ]);
    let mut envs = vec![vec![]];
    for name in [
        "KBP_ACTOR",
        "KBP_FOR",
        "KBP_SPACE",
        "KBP_DATA",
        "KBP_CONFIG",
        "KBP_SOURCE",
    ] {
        envs.push(vec![(name, SECRET)]);
    }
    let list = vec![
        "actor", "add", "--as", &me, "--name", "係", "--kind", "agent",
    ];
    let runs = all.iter().map(|args| (&envs[0], args));
    for (env, args) in runs.chain(envs[1..].iter().map(|env| (env, &list))) {
        for json in [&[][..], &["--json"]] {
            let out = place.with(env).run(&[args, json].concat(), None);
            assert!([1, 2, 3].contains(&out.code), "{env:?} {args:?}");
            let text = out.stdout + &out.stderr;
            assert!(!text.contains(SECRET), "{env:?} {args:?}: {text}");
        }
    }
}

// ---- 入力 ----

#[test]
fn wrong_input_is_refused_without_echoing_it() {
    let place = place();
    let long = SECRET.repeat(121);
    let mut inputs: Vec<String> = vec![
        r#"{"name": "名前", "kind": "agent", "秘": 1}"#.into(),
        r#"{"name": "名前", "name": "秘", "kind": "agent"}"#.into(),
        r#"{"name": ["秘"], "kind": "agent"}"#.into(),
        r#"{"name": "名前", "kind": "秘"}"#.into(),
        r#"{"name": "秘"}"#.into(),
        r#"{"kind": "agent"}"#.into(),
        r#"{"actor": "name:秘"}"#.into(),
        r#"{"name": "秘", "kind": "agent", "actor": "wmh:actor/01QAP30VM0M9AH7HZ0YVNAG2HK"}"#
            .into(),
        r#"["秘"]"#.into(),
        r#"{"name": "秘"} 秘"#.into(),
        "秘".into(),
        "".into(),
    ];
    for name in [r"秘\n秘", " 秘", "", &long] {
        inputs.push(format!(r#"{{"name": "{name}", "kind": "agent"}}"#));
    }
    for input in &inputs {
        let own = place.with(&[]);
        let error = own.refused("actor add", &["--as", &me()], Some(input), "invalid_input");
        assert!(!error.to_string().contains(SECRET), "{error}");
    }
    for input in [
        "{}",
        r#"{"admin": "wmh:actor/01QAP30VM0M9AH7HZ0YVNAG2HK"}"#,
        r#"{"automation": "wmh:actor/01QAP386009DMAPE27ZVD7TV32"}"#,
        r#"{"admin_name": "名前", "admin": "wmh:actor/01QAP30VM0M9AH7HZ0YVNAG2HK"}"#,
    ] {
        place
            .with(&[])
            .refused("init", &[], Some(input), "invalid_input");
    }
}

/// KBP-5。渡し方が違っても、同じ内容なら、同じ操作の再送になる
#[test]
fn kbp_5_a_resend_returns_the_first_reply() {
    let place = place();
    let (own, me) = (place.with(&[]), me());
    let args = ["--as", &me, "--op", OP];
    let first = own.ok(
        "actor add",
        &[&args[..], &["--name", "係", "--kind", "agent"]].concat(),
        None,
    );
    assert_eq!(first["data"]["items"][0]["ref"], "name:係");
    fs::write(
        place.dir.join("in.json"),
        "\u{feff}{\"kind\": \"agent\", \"name\": \"係\"}",
    )
    .unwrap();
    let file = [&args[..], &["--input", "in.json"]].concat();
    assert_eq!(own.ok("actor add", &file, None), first);
    let split = [&args[..], &["--name", "係"]].concat();
    assert_eq!(
        own.ok("actor add", &split, Some(r#"{"kind": "agent"}"#)),
        first
    );
    own.refused(
        "actor add",
        &split,
        Some(r#"{"name": "係", "kind": "agent"}"#),
        "invalid_input",
    );

    let other = r#"{"name": "ほかの係", "kind": "agent"}"#;
    let error = own.refused("actor add", &args, Some(other), "op_mismatch");
    assert_eq!(error["rule"], "KBP-5");
    let args = ["actor", "add", "--as", &me, "--input", "-", "--json"];
    let out = own.run(&args, Some(b"{\"name\": \"\xff\"}"));
    assert_eq!(out.json()["error"]["code"], "invalid_input");
}

// ---- 場所 ----

/// 場所を決める環境変数がないか、空なら、ほかの場所を推し量らずに断る
#[test]
fn a_missing_place_is_refused() {
    let place = Place::new();
    let (data, config) = match () {
        () if cfg!(windows) => (vec!["LOCALAPPDATA"], vec!["APPDATA"]),
        () if cfg!(target_os = "macos") => (vec!["HOME"], vec!["HOME"]),
        () => (
            vec!["XDG_DATA_HOME", "HOME"],
            vec!["XDG_CONFIG_HOME", "HOME"],
        ),
    };
    for names in [data, config] {
        for value in [None, Some(""), Some("here")] {
            let own = names.iter().fold(place.with(&[]), |own, name| match value {
                None => own.unset(name),
                Some(value) => own.set(name, value),
            });
            for (op, args) in [("init", &["--admin-name", "名前"][..]), ("actor list", &[])] {
                let got = own.call(op, args, None);
                let part = (&got["error"]["code"], &got["space"]);
                assert_eq!(
                    part,
                    (&json!("unavailable"), &Value::Null),
                    "{op} {value:?}"
                );
            }
        }
    }
    assert_eq!(fs::read_dir(&place.dir).unwrap().count(), 0);

    // 両方を渡せば、OSごとの場所は要らない
    let mut own = place.with(&[("KBP_CONFIG", &place.path("conf"))]);
    for name in common::PLACES {
        own = own.unset(name);
    }
    let args = ["--admin-name", "名前", "--data", &place.path("data")];
    own.ok("init", &args, None);
    // `cosmos.toml` が場所を決めた後は、`--data` も要らない
    own.ok("actor list", &[], None);
    let elsewhere = own.set("KBP_DATA", &place.path("other"));
    elsewhere.refused("actor list", &[], None, "unavailable");
    elsewhere.ok("actor list", &["--data", &place.path("data")], None);
}

/// 断ったときは、設定ファイルも作らない
#[test]
fn init_is_refused_before_anything_is_written() {
    let place = Place::new();
    let (one, two) = (place.path("one"), place.path("two"));
    let own = place.with(&[("KBP_DATA", &one)]);
    let args = ["--admin-name", "名前", "--op", OP, "--data"];
    own.refused(
        "init",
        &[&args[..], &[&two]].concat(),
        None,
        "invalid_input",
    );
    own.refused("init", &["--admin-name", " "], None, "invalid_input");
    own.refused(
        "init",
        &["--admin-name", "名前", "--dry-run"],
        None,
        "unsupported",
    );
    own.refused(
        "init",
        &["--admin-name", "名前", "--as", "name:名前"],
        None,
        "invalid_input",
    );
    // 種別を確かめられない
    let wmh = [
        "--admin",
        "wmh:actor/01QAP30VM0M9AH7HZ0YVNAG2HK",
        "--automation",
        "wmh:actor/01QAP386009DMAPE27ZVD7TV32",
    ];
    own.refused("init", &wmh, None, "unavailable");
    for env in [("KBP_ACTOR", "name:名前"), ("KBP_FOR", "ai:claude")] {
        let own = own.clone().set(env.0, env.1);
        own.refused("init", &["--admin-name", "名前"], None, "needs_person");
    }
    let error = own.clone().refused("actor list", &[], None, "unavailable");
    assert_eq!(error["next"], json!(["init"]));
    assert_eq!(fs::read_dir(&place.dir).unwrap().count(), 0);

    let args = [&args[..], &[&one]].concat();
    let first = own.ok("init", &args, None);
    assert_eq!(first["data"]["settings"], "created");
    assert_eq!(own.ok("init", &args, None), first);
    own.refused("init", &["--admin-name", "名前"], None, "blocked");
}

/// 知らない形のDBには、何も書かない
#[test]
fn a_newer_database_is_left_alone() {
    let place = place();
    let mut bytes = fs::read(place.db()).unwrap();
    bytes[60..64].copy_from_slice(&2_u32.to_be_bytes());
    fs::write(place.db(), &bytes).unwrap();
    let add = ["--as", &me(), "--name", "係", "--kind", "agent"];
    for (op, args) in [("actor list", &[][..]), ("actor add", &add)] {
        place.with(&[]).refused(op, args, None, "unsupported");
    }
    assert_eq!(fs::read(place.db()).unwrap(), bytes);
}

// ---- 担当 ----

#[test]
fn actors_are_added_by_a_person_and_listed() {
    let place = place();
    let (own, me) = (place.with(&[]), me());
    let add = ["--name", "係", "--kind", "agent"];
    let error = own.refused("actor add", &add, None, "invalid_input");
    assert_eq!(error["missing"][0]["field"], "as");
    let add = [&["--as", &*me][..], &add].concat();
    let dry = own.ok("actor add", &[&add[..], &["--dry-run"]].concat(), None);
    assert_eq!(dry["data"]["items"][0]["ref"], "name:係");
    own.ok("actor add", &add, None);
    // KBP-40
    let error = own.refused("actor add", &add, None, "blocked");
    assert_eq!(error["rule"], "KBP-40");
    let other = ["--name", "ほかの係", "--kind", "agent"];
    for (env, code) in [
        (vec![("KBP_ACTOR", "name:係")], "needs_person"),
        (vec![("KBP_ACTOR", &*me)], "invalid_input"),
        (
            vec![("KBP_ACTOR", "acz:thread/01QAP30VM0NM418HTA2QJPQM4A")],
            "not_permitted",
        ),
        (
            vec![("KBP_ACTOR", "wmh:actor/01QAP30VM0M9AH7HZ0YVNAG2HK")],
            "not_permitted",
        ),
    ] {
        place.with(&env).refused("actor add", &other, None, code);
    }
    let claude = place.with(&[("KBP_FOR", "ai:claude")]);
    claude.refused(
        "actor add",
        &[&["--as", &*me][..], &other].concat(),
        None,
        "needs_person",
    );
    // KBP-35。読むだけの操作でも、再送でも、先に確かめる
    let env = place.with(&[("KBP_ACTOR", "name:係"), ("KBP_FOR", "ai:claude")]);
    for args in [["--as", &*me], ["--for", "human"]] {
        let error = env.refused("actor list", &args, None, "not_permitted");
        assert_eq!(error["rule"], "KBP-35");
    }
    env.ok("actor list", &["--for", "ai"], None);

    let all = own.ok("actor list", &[], None)["data"]["items"].take();
    let row = |own: &str, kind: &str| json!({"ref": own, "actor_kind": kind, "linked_to": null, "automation": false});
    assert_eq!(all, json!([row(&me, "person"), row("name:係", "agent")]));
}

/// 人向けの表示。操作IDの行は同じで、断りは標準エラーに出す
#[test]
fn people_see_as_much_as_the_json_has() {
    let place = place();
    let (own, me) = (place.with(&[]), me());
    let version = own.run(&["version"], None).stdout;
    let wanted = format!("kbp {}（約束 0.9、DBの形 1）\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(version, wanted);
    let add = [
        "actor", "add", "--as", &me, "--name", "係", "--kind", "agent", "--op",
    ];
    let out = own.run(&[&add[..], &[OP]].concat(), None);
    assert_eq!((out.code, &*out.stderr), (0, &*format!("op: {OP}\n")));
    assert!(out.stdout.contains("name:係") && out.stdout.contains(OP));
    let out = own.run(&[&add[..], &[OTHER_OP]].concat(), None);
    assert_eq!((out.code, &*out.stdout), (1, ""));
    let lines: Vec<&str> = out.stderr.lines().collect();
    assert_eq!(lines[0], format!("op: {OTHER_OP}"));
    assert!(lines[1].contains("blocked、KBP-40"), "{lines:?}");
}

/// 変更はできたが、控えと記録を書けなかった
#[test]
fn warnings_of_the_store_are_shown() {
    let place = place();
    fs::write(
        place.db().with_file_name("backups"),
        "架空の、フォルダではないもの",
    )
    .unwrap();
    let add = ["--as", &me(), "--name", "係", "--kind", "agent"];
    let got = place.with(&[]).ok("actor add", &add, None);
    let codes = got["warnings"].as_array().unwrap().iter();
    let codes: Vec<&str> = codes.map(|own| own["code"].as_str().unwrap()).collect();
    assert!(codes.contains(&"backup_failed"), "{codes:?}");
    assert!(codes.contains(&"backup_note_failed"), "{codes:?}");
}

/// 人向けの表示では、端末を操作する文字と、文字の向きを変える文字を、見える字に替える。`--json` では、そのまま返す
#[test]
fn text_for_people_cannot_disguise_itself() {
    let place = place();
    let turns = "\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}\u{200e}\u{200f}\u{61c}";
    let body = format!("前{turns}\u{1b}後\u{200d}");
    let me = me();
    let person = ["--as", &*me, "--for", "human"];
    let input = json!({"body": body}).to_string();
    let made = place.with(&[]).ok("capture", &person, Some(&input));
    let entry = made["data"]["items"][0]["ref"].as_str().unwrap();
    let args = [&["show", entry], &person[..]].concat();
    let shown = place.run(&args).stdout;
    let wanted = format!("前{}後\u{200d}", "\u{fffd}".repeat(13));
    assert!(shown.contains(&wanted), "{shown:?}");
    assert!(!shown.contains(|own| turns.contains(own)), "{shown:?}");
    let shown = place.with(&[]).ok("show", &args[1..], None);
    assert_eq!(shown["data"]["items"][0]["detail"]["body"], *body);
    let args = [&["search", &*body, "--in", turns], &person[..]].concat();
    assert!(!place.run(&args).stderr.contains(|own| turns.contains(own)));
}
