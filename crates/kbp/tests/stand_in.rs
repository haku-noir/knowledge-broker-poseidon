//! WMHに種別を尋ねる操作を、代役のWMHで確かめる。
//!
//! この試験の実行ファイルを `wmh` の名前で写すと、代役になる。渡された環境変数しか見えないので、
//! 振る舞いは隣の `mode` で決め、呼ばれ方を隣の `asked` に残す。試験の一覧と `main` を、自分で持つ。

mod common;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use common::example::{example, replaced, same, same_with_file};
use common::world::{ADMIN, AGENT, AUTOMATION, read_from_peer};
use common::{Caller, OWNER, Place};
use serde_json::{Value, json};

/// 代役も知らない
const UNKNOWN: &str = "wmh:actor/01QAP34GT0EBFWZC64E2P2AQ6Y";
const OP: &str = "01QAP8QZ00YYPN7BZNJT28ZW04";
const TURN: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=17";
/// 代役の返事のどこかに入れる、断る文に出てはいけない文字
const SECRET: &str = "代役の中身";

fn main() -> ExitCode {
    let program = std::env::current_exe().unwrap();
    match program.file_stem().unwrap().to_str().unwrap() {
        "wmh" => return stand_in(program.parent().unwrap()),
        "acz" => return stand_in_acz(),
        _ => {}
    }
    // 一覧はないので、全体で1件として流される（`tools/check.py`）
    if std::env::args().any(|own| own == "--list") {
        return ExitCode::SUCCESS;
    }
    let tests: [fn(); 12] = [
        a_person_who_decided_is_asked_for_as_they_are_now,
        a_change_asks_for_the_actor_as_it_is_now,
        without_wmh_only_remembered_actors_change_anything,
        init_matches_the_example,
        actors_wmh_does_not_confirm_match_the_examples,
        an_actor_wmh_will_not_accept_is_told_from_no_answer,
        a_wmh_actor_is_added_only_when_the_kind_is_known,
        names_are_linked_one_to_one,
        actors_match_the_examples,
        only_the_chosen_environment_is_passed,
        an_answer_that_cannot_be_used_is_refused,
        the_program_is_found_only_where_it_is_told,
    ];
    std::thread::scope(|scope| tests.into_iter().for_each(|test| drop(scope.spawn(test))));
    ExitCode::SUCCESS
}

// ---- 代役 ----

fn stand_in(folder: &Path) -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let env: serde_json::Map<String, Value> = std::env::vars()
        .map(|(name, own)| (name, own.into()))
        .collect();
    let mut asked = fs::File::options()
        .create(true)
        .append(true)
        .open(folder.join("asked"))
        .unwrap();
    writeln!(asked, "{}", json!({"args": args, "env": env})).unwrap();

    let mode = fs::read_to_string(folder.join("mode")).unwrap();
    // `retired <担当>` なら活動を終えていて、`gone <担当>` ならいない
    let (mode, target) = mode.split_once(' ').unwrap_or((&mode, ""));
    let known = |own: &str| match own {
        _ if mode == "gone" && own == target => None,
        ADMIN => Some("person"),
        AUTOMATION => Some("automation"),
        AGENT => Some("agent"),
        _ => None,
    };
    let state = |own: &str| match mode == "retired" && own == target {
        true => "retired",
        false => "active",
    };
    // 実際の `wmh` と同じに、`index` で読めるのは、いる自動処理の担当だけ
    let refusal = match known(&args[2]) {
        _ if mode == "refused" => Some("internal"),
        None => Some("not_found"),
        Some("automation") if state(&args[2]) == "active" => None,
        Some(_) => Some("not_permitted"),
    };
    let refs = args[1..].iter().skip_while(|own| *own != "index").skip(1);
    let items = refs
        .take_while(|own| *own != "--space")
        .map(|own| match known(own) {
            Some(_) if mode == "kind" => json!({"ref": own, "status": "ok", "actor_kind": SECRET}),
            Some(_) if mode == "withheld" => json!({"ref": own, "status": "withheld"}),
            Some(kind) => json!({"ref": own, "status": "ok", "actor_kind": kind,
                                 "state": state(own), "title": SECRET}),
            None => json!({"ref": own, "status": "not_found"}),
        });
    let contract = match mode {
        "old" => "0.8",
        "new" => "0.10",
        "patch" => "0.9.7",
        _ => "0.9",
    };
    let items: Vec<Value> = items.collect();
    let mut reply = json!({"contract": contract, "ok": true, "data": {"items": items}});
    if let Some(code) = refusal {
        reply =
            json!({"contract": contract, "ok": false, "error": {"code": code, "message": SECRET}});
    }
    match mode {
        "large" => reply["more"] = json!("多".repeat(3 << 20)),
        "slow" => {
            std::thread::sleep(Duration::from_millis(900));
            fs::write(folder.join("survived"), "").unwrap();
        }
        "endless" => loop {
            if std::io::stdout().write_all(&[b'x'; 1 << 16]).is_err() {
                return ExitCode::FAILURE;
            }
        },
        _ => {}
    }
    let text = reply.to_string();
    let text = match mode {
        "torn" => &text[..text.len() / 2],
        "words" => SECRET,
        "twice" => &text.replacen('{', "{\"ok\":true,", 1),
        _ => &text,
    };
    println!("{text}");
    ExitCode::from(match refusal {
        Some("internal") => 4,
        Some(_) => 1,
        None if mode == "crash" => 3,
        None => 0,
    })
}

/// 変化がなく、どのTurnも送れると答える `acz`
fn stand_in_acz() -> ExitCode {
    let refs = std::env::args().filter(|own| own.starts_with("acz:"));
    let items = refs.map(|own| {
        json!({"ref": own, "status": "ok", "state": "completed", "external": "none",
               "ai": {"all": "allow", "except": {}}})
    });
    let items: Vec<Value> = items.collect();
    let data = json!({"items": items, "position": format!("{OP}:0")});
    let more = json!({"limited": 0, "withheld": 0, "next": null});
    let reply = json!({"contract": "0.9", "ok": true, "data": data, "more": more});
    println!("{reply}");
    ExitCode::SUCCESS
}

/// 代役を `folder` に置く
fn put_stand_in(folder: &Path, mode: &str) -> PathBuf {
    fs::create_dir_all(folder).unwrap();
    let to = folder.join(format!("wmh{}", std::env::consts::EXE_SUFFIX));
    let from = std::env::current_exe().unwrap();
    if fs::hard_link(&from, &to).is_err() {
        fs::copy(from, &to).unwrap();
    }
    fs::write(folder.join("mode"), mode).unwrap();
    to
}

/// `kbp.toml` に、代役の場所と、待つ上限を書いた場所。`KBP_FOR` などは、呼ぶ側が渡す
fn with_stand_in<'a>(place: &'a Place, mode: &str) -> Caller<'a> {
    let program = put_stand_in(&place.dir.join("bin"), mode);
    let wait = if mode == "slow" || mode == "endless" {
        "0.4"
    } else {
        "20"
    };
    let text = format!("wmh = {}\npeer_wait_seconds = {wait}\n", json!(program));
    let config = place.root_of("APPDATA");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("kbp.toml"), text).unwrap();
    place.with(&[])
}

/// 代役が呼ばれた記録
fn asked(place: &Place) -> Vec<Value> {
    let text = fs::read_to_string(place.dir.join("bin/asked")).unwrap_or_default();
    text.lines()
        .map(|own| serde_json::from_str(own).unwrap())
        .collect()
}

const INIT: [&str; 4] = ["--admin", ADMIN, "--automation", AUTOMATION];

/// エージェントから渡されたものは、代役から一つも見えない。名乗りは、自動処理の担当になる
fn only_the_chosen_environment_is_passed() {
    let place = Place::new();
    let own = with_stand_in(&place, "");
    own.ok("init", &INIT, None);
    let mut agent = own.set("KBP_ACTOR", AGENT).set("KBP_FOR", "ai:claude");
    let given = ["WMH", "KBP", "ACZ"]
        .map(|own| ["ACTOR", "FOR", "AI", "SOURCE", "KEY"].map(|name| format!("{own}_{name}")));
    for name in given
        .iter()
        .flatten()
        .filter(|own| !own.starts_with("KBP_"))
    {
        agent = agent.set(name, SECRET);
    }
    for name in [
        "ANTHROPIC_API_KEY",
        "GITHUB_TOKEN",
        "AWS_SECRET_ACCESS_KEY",
        "RUST_LOG",
        "WMH_SPACE",
    ] {
        agent = agent.set(name, SECRET);
    }
    agent.ok("capture", &["--body", "気づき"], None);
    let all = asked(&place);
    // `init` は二人をまとめて尋ね、投入は、初めて来た担当だけを尋ねる
    assert_eq!(all.len(), 2);
    for (own, refs) in all.iter().zip([vec![ADMIN, AUTOMATION], vec![AGENT]]) {
        let wanted = [
            vec!["resolve", "--as", AUTOMATION, "--for", "index"],
            refs,
            vec!["--space", "main", "--json"],
        ];
        assert_eq!(own["args"], json!(wanted.concat()));
        for (name, value) in own["env"].as_object().unwrap() {
            let name = name.to_uppercase();
            let wanted = match &*name {
                "WMH_DATA" => place.root_of("LOCALAPPDATA"),
                "WMH_CONFIG" => place.root_of("APPDATA"),
                "SYSTEMROOT" | "TEMP" | "TMP" | "TMPDIR" | "TZ" => continue,
                // macOSが、起動するプロセスに自分で足す
                "__CF_USER_TEXT_ENCODING" => continue,
                _ => panic!("渡してはいけない環境変数: {name}"),
            };
            assert_eq!(Path::new(value.as_str().unwrap()), wanted);
        }
        assert!(own["env"]["WMH_DATA"].is_string() && own["env"]["WMH_CONFIG"].is_string());
    }
    // 変更のたびに、今の状態を尋ねる。読むだけなら、もう覚えた担当は尋ねない
    agent.ok("capture", &["--body", "続き"], None);
    assert_eq!(asked(&place).len(), 3);
    agent.ok("actor list", &[], None);
    assert_eq!(asked(&place).len(), 3);
}

/// 遅い、落ちる、形が違う、版が違う、大量に出す。使えなければ `unavailable` で、版が違えば `unsupported` で断る。
/// 何も作らず、返事の中身も出さない（KBP-20）
fn an_answer_that_cannot_be_used_is_refused() {
    let modes = [
        "slow", "endless", "crash", "torn", "words", "twice", "refused", "kind", "withheld", "old",
        "new", "patch", "large",
    ];
    std::thread::scope(|scope| {
        for mode in modes {
            scope.spawn(move || {
                let place = Place::new();
                let own = with_stand_in(&place, mode);
                if mode == "patch" || mode == "large" {
                    own.ok("init", &INIT, None);
                    return;
                }
                let start = Instant::now();
                let outdated = mode == "old" || mode == "new";
                let code = if outdated {
                    "unsupported"
                } else {
                    "unavailable"
                };
                let args = [&INIT[..], &["--op", OP]].concat();
                let error = own.refused("init", &args, None, code);
                let took = start.elapsed();
                let message = error["message"].as_str().unwrap();
                assert!(!error.to_string().contains(SECRET), "{mode}: {error}");
                let update = ["WMH を更新", "KBP を更新"].map(|own| message.contains(own));
                assert_eq!(update, [mode == "old", mode == "new"], "{mode}: {message}");
                assert_eq!(message.contains("送り直せる"), !outdated, "{message}");
                assert_eq!(error["next"] == json!([]), outdated, "{error}");
                assert!(
                    !place.db().exists() && !place.root_of("APPDATA").join("cosmos.toml").exists()
                );
                if mode == "slow" {
                    // 上限で止めたので、続きを行っていない
                    std::thread::sleep(Duration::from_millis(1200).saturating_sub(took));
                    assert!(!place.dir.join("bin/survived").exists());
                    // 二度は尋ねない。PCが混んでいると、代役が記録を書く前に、上限で止まることがある
                    assert!(asked(&place).len() <= 1);
                }
                if outdated {
                    // 版が戻れば、同じ操作IDで通る
                    set_mode(&place, "");
                    own.ok("init", &args, None);
                    return;
                }
                // WMHを使わない操作は動く
                own.ok("init", &["--admin-name", OWNER], None);
            });
        }
    });
}

/// 今のフォルダの `wmh` と、相対パスの `PATH` は使わない。設定に書いた場所になければ、ほかを探さない
fn the_program_is_found_only_where_it_is_told() {
    let place = Place::new();
    put_stand_in(&place.dir, "");
    let own = place.with(&[]);
    for path in ["", ".", "bin", "./"] {
        own.clone()
            .set("PATH", path)
            .refused("init", &INIT, None, "unavailable");
    }
    own.clone()
        .unset("PATH")
        .refused("init", &INIT, None, "unavailable");
    let found = place.dir.join("bin");
    put_stand_in(&found, "");
    let paths = std::env::join_paths([Path::new("."), &place.dir.join("none"), &found]).unwrap();
    let own = own.set("PATH", paths.to_str().unwrap());
    let config = place.root_of("APPDATA");
    fs::create_dir_all(&config).unwrap();
    let missing = format!("wmh = {}\n", json!(place.dir.join("none/wmh")));
    fs::write(config.join("kbp.toml"), missing).unwrap();
    own.refused("init", &INIT, None, "unavailable");
    fs::remove_file(config.join("kbp.toml")).unwrap();
    own.ok("init", &INIT, None);
}

// ---- 操作 ----

fn init_matches_the_example() {
    let place = Place::new();
    let ours = place.path("ours").replace('\\', "/");
    let config = place.root_of("APPDATA");
    fs::create_dir_all(&config).unwrap();
    let text = format!("data_root = \"{ours}\"\n");
    fs::write(config.join("cosmos.toml"), &text).unwrap();
    let own = replaced(&example("init.ok"), &[("D:/cosmos", &ours)]);
    let first = same(&with_stand_in(&place, ""), &own);
    fs::remove_file(config.join("kbp.toml")).unwrap();
    // KBP-5。一度できていれば、WMHに届かなくても、再送には最初の返事を返す
    assert_eq!(same(&place.with(&[]), &own), first);
}

/// 約束の例。WMHにいない担当、終えた担当、尋ねられない間の担当
fn actors_wmh_does_not_confirm_match_the_examples() {
    let place = Place::new();
    let own = with_stand_in(&place, "");
    let ours = place.path("ours").replace('\\', "/");
    for (name, mode) in [
        ("init.admin-unknown", ""),
        ("init.automation-is-agent", ""),
        ("init.wmh-mismatch", "old"),
    ] {
        set_mode(&place, mode);
        same(&own, &replaced(&example(name), &[("D:/cosmos", &ours)]));
        assert!(!place.dir.join("ours").exists());
    }
    set_mode(&place, "");
    own.ok("init", &INIT, None);
    read_from_peer(&place, TURN, None);
    // 例は、ACZには届く場面
    let wmh = place
        .dir
        .join("bin")
        .join(format!("wmh{}", std::env::consts::EXE_SUFFIX));
    let acz = wmh.with_file_name(format!("acz{}", std::env::consts::EXE_SUFFIX));
    fs::copy(&wmh, &acz).unwrap();
    let config = place.root_of("APPDATA").join("kbp.toml");
    let text = fs::read_to_string(&config).unwrap() + &format!("acz = {}\n", json!(acz));
    fs::write(&config, text).unwrap();
    // 担当を覚えてから、尋ねられなくする
    capturing(&own, AGENT).ok("capture", &[], Some(BODY));
    set_mode(&place, "refused");
    let got = same_with_file(&own, &example("capture.actor-remembered"));
    assert_eq!(got["warnings"][0]["code"], "stale_source");
    same(&own, &example("capture.actor-unverified"));
    set_mode(&place, "old");
    same(&own, &example("capture.wmh-mismatch"));
    set_mode(&place, "");
    same(&own, &example("capture.actor-unknown"));
    set_mode(&place, &format!("retired {AGENT}"));
    same(&own, &example("capture.actor-retired"));
}

fn set_mode(place: &Place, mode: &str) {
    fs::write(place.dir.join("bin/mode"), mode).unwrap();
}

/// 例の投入を、担当 `actor` のエージェントが行う呼び出し
fn capturing<'a>(own: &Caller<'a>, actor: &str) -> Caller<'a> {
    let own = own.clone().set("KBP_ACTOR", actor);
    own.set("KBP_FOR", "ai:claude").set("KBP_SOURCE", TURN)
}

const BODY: &str = r#"{"body": "回転した写真で、日付が読めないことがある。"}"#;

/// 約束3章。WMHの今の答えに従う。終えたことは、WMHが止まっても覚えている。戻れば、次に尋ねたときに戻る。
/// 送り直しには、今の状態によらず、最初の返事を返す（KBP-5）
fn a_change_asks_for_the_actor_as_it_is_now() {
    let place = Place::new();
    let own = connected(&place);
    let op = ["--op", OP];
    let unknown = capturing(&own, UNKNOWN);
    let error = unknown.refused("capture", &op, Some(BODY), "not_found");
    assert_eq!(error["next"], json!([]));

    let agent = capturing(&own, AGENT);
    let first = agent.ok("capture", &op, Some(BODY));
    let alone = capturing(&without_stand_in(&place), AGENT);
    for (mode, code) in [("retired", "not_permitted"), ("gone", "not_found")] {
        set_mode(&place, &format!("{mode} {AGENT}"));
        // 試すだけなら、断るが、覚えない
        agent.refused("capture", &["--dry-run"], Some(BODY), code);
        alone.ok("capture", &[], Some(BODY));
        for own in [&agent, &alone] {
            own.refused("capture", &[], Some(BODY), code);
            own.refused("backup create", &[], None, code);
            assert_eq!(own.ok("capture", &op, Some(BODY)), first);
        }
        // 読むだけなら、変わらない
        agent.ok("actor list", &[], None);
        set_mode(&place, "");
        agent.ok("capture", &[], Some(BODY));
        alone.ok("capture", &[], Some(BODY));
    }

    // 人も、自動処理の担当も同じ。自動処理の担当が使えなければ、ほかの担当は、覚えている状態で決める
    for (actor, env) in [(ADMIN, false), (AUTOMATION, true)] {
        let back_up = |code: Option<&str>| {
            let (own, args) = match env {
                true => (own.clone().set("KBP_ACTOR", actor), vec![]),
                false => (own.clone(), vec!["--as", actor]),
            };
            match code {
                Some(code) => drop(own.refused("backup create", &args, None, code)),
                None => drop(own.ok("backup create", &args, None)),
            }
        };
        set_mode(&place, &format!("retired {actor}"));
        back_up(Some("not_permitted"));
        let out = agent.run(
            &["capture", "--input", "-", "--json"],
            Some(BODY.as_bytes()),
        );
        let told = out.json()["warnings"].to_string();
        assert_eq!(
            told.contains("自動処理の担当"),
            actor == AUTOMATION,
            "{told}"
        );
        set_mode(&place, "");
        back_up(None);
    }
}

/// KBP-20、31。判断した人も、記録のたびにWMHに尋ねる。いないか終えていれば断り、尋ねられなければ、前に確かめた人だけを、覚えて
/// いる状態で受ける
fn a_person_who_decided_is_asked_for_as_they_are_now() {
    let place = Place::new();
    let own = connected(&place);
    let agent = capturing(&own, AGENT);
    let alone = capturing(&without_stand_in(&place), AGENT);
    let new = r#"{"action": "new", "kind": "finding", "title": "題", "summary": "要点", "reason": "理由",
                  "checked_scope": "範囲", "body": "本文", "support": "hypothesis", "impact": "normal"}"#;
    let record = |own: &Caller, by: &str, more: &[&str]| {
        let made = agent.ok("proposal add", &[], Some(new));
        let made = made["data"]["items"][0]["ref"].as_str().unwrap().to_owned();
        let args = [&[&*made, "--expect", "1", "--decided-by", by], more].concat();
        own.call("proposal accept", &args, None)
    };
    let code = |own: Value| own["error"]["code"].as_str().unwrap_or("ok").to_owned();
    assert_eq!(code(record(&agent, UNKNOWN, &[])), "not_found");
    let error = record(&alone, UNKNOWN, &["--op", OP])["error"].clone();
    assert_eq!(error["code"], "unavailable");
    let next = format!("proposal accept --op {OP}");
    assert_eq!(error["next"], json!([next]));
    for (mode, refused) in [("retired", "not_permitted"), ("gone", "not_found")] {
        assert_eq!(code(record(&agent, ADMIN, &[])), "ok");
        // 覚えている状態で決めたことは、約束の形と照らす呼び出しでは除かれるので、直に見る
        let made = agent.ok("proposal add", &[], Some(new));
        let made = made["data"]["items"][0]["ref"].as_str().unwrap();
        let args = ["proposal", "accept", made, "--expect", "1", "--decided-by"];
        let told = alone.run(&[&args[..], &[ADMIN, "--json"]].concat(), None);
        let told = told.json()["warnings"].to_string();
        assert!(told.contains("判断した人は") && told.contains("操作する人は"));
        set_mode(&place, &format!("{mode} {ADMIN}"));
        assert_eq!(code(record(&agent, ADMIN, &[])), refused);
        // 終えたことは、WMHが止まっても覚えている
        assert_eq!(code(record(&alone, ADMIN, &[])), refused);
        set_mode(&place, "");
    }
}

/// 約束3章、KBP-20。WMHに尋ねられない間は、前に確かめた担当だけが、覚えている状態で変更できる。ほかは断り、同じ
/// 操作IDで、後から送り直せる
fn without_wmh_only_remembered_actors_change_anything() {
    let place = Place::new();
    let own = connected(&place);
    set_mode(&place, "refused");
    let agent = capturing(&own, AGENT);
    let error = agent.refused("capture", &["--op", OP], Some(BODY), "unavailable");
    assert_eq!(error["next"], json!([format!("capture --op {OP}")]));
    assert!(error["message"].as_str().unwrap().contains("送り直せる"));
    // 人かどうかも分からない
    capturing(&own, UNKNOWN).refused("capture", &[], Some(BODY), "unavailable");
    // 約束の版が合わなければ、送り直しても通らないので、分けて断る。足す担当も、`human` として読む人も同じ
    for (mode, update) in [("old", "WMH を更新"), ("new", "KBP を更新")] {
        set_mode(&place, mode);
        let person = own.clone().set("KBP_FOR", "human");
        for mut error in [
            agent.refused("capture", &["--op", OP], Some(BODY), "unsupported"),
            own.refused(
                "actor add",
                &["--as", ADMIN, "--actor", AGENT],
                None,
                "unsupported",
            ),
            person.refused("actor list", &["--as", UNKNOWN], None, "unsupported"),
        ] {
            let message = error["message"].take();
            let message = message.as_str().unwrap();
            assert!(
                message.contains(update) && !message.contains("送り直せる"),
                "{message}"
            );
            let rest = json!({"code": "unsupported", "message": null, "rule": null, "refs": [],
                              "missing": [], "next": []});
            assert_eq!(error, rest);
        }
        assert!(!listed(&own).to_string().contains(AGENT));
    }
    // 版が戻れば、同じ操作IDで通る
    set_mode(&place, "");
    agent.ok("capture", &["--op", OP], Some(BODY));

    let told = |own: &Caller| {
        let out = own.run(
            &["capture", "--input", "-", "--json"],
            Some(BODY.as_bytes()),
        );
        out.json()["warnings"].clone()
    };
    assert_eq!(told(&agent), json!([]));
    for (mode, code, part) in [
        ("refused", "stale_source", "WMHに届かない"),
        ("old", "product_mismatch", "WMH を更新"),
        ("new", "product_mismatch", "KBP を更新"),
    ] {
        set_mode(&place, mode);
        let told = told(&agent);
        assert_eq!(told[0]["code"], code, "{told}");
        // 最後に確かめた日時を示す
        let message = told[0]["message"].as_str().unwrap();
        assert!(
            message.contains(part) && message.contains("Z に確かめた"),
            "{message}"
        );
        assert!(!message.contains(SECRET) && told[1].is_null(), "{told}");
    }
    // 人は、覚えている種別で、環境変数では渡せない
    capturing(&own, ADMIN).refused("capture", &[], Some(BODY), "invalid_input");
}

/// WMHが答えたのに通らない担当は、待っても通らないので、`unavailable` にしない。何も作らず、直せば通る
fn an_actor_wmh_will_not_accept_is_told_from_no_answer() {
    let place = Place::new();
    let own = with_stand_in(&place, "");
    let cases = [
        (ADMIN, AGENT, "invalid_input"),
        (ADMIN, ADMIN, "invalid_input"),
        (AGENT, AUTOMATION, "invalid_input"),
        (UNKNOWN, AUTOMATION, "not_found"),
        (ADMIN, UNKNOWN, "not_found"),
        (UNKNOWN, UNKNOWN, "not_found"),
    ];
    for (admin, automation, code) in cases {
        let args = ["--admin", admin, "--automation", automation, "--op", OP];
        let error = own.refused("init", &args, None, code);
        assert!(!error.to_string().contains(SECRET), "{error}");
        assert!(!place.db().exists() && !place.root_of("APPDATA").join("cosmos.toml").exists());
    }
    // 活動を終えた人は、最初の人になれない
    let args = [&INIT[..], &["--op", OP]].concat();
    for (gone, code) in [(ADMIN, "not_permitted"), (AUTOMATION, "invalid_input")] {
        set_mode(&place, &format!("retired {gone}"));
        own.refused("init", &args, None, code);
    }
    set_mode(&place, "");
    own.ok("init", &args, None);

    // 最初の `actor link` でも同じ
    let place = Place::new();
    place.init();
    let own = with_stand_in(&place, "");
    let me = format!("name:{OWNER}");
    for (actor, automation, code) in cases {
        let link = ["--as", &me, "--name", OWNER, "--actor", actor];
        let link = [&link[..], &["--automation", automation, "--op", OP]].concat();
        // 人でない相手に、人の名前は結べない
        let code = if actor == AGENT { "blocked" } else { code };
        own.refused("actor link", &link, None, code);
    }
    let link = ["--as", &me, "--name", OWNER, "--actor", ADMIN, "--op", OP];
    let link = [&link[..], &["--automation", AUTOMATION]].concat();
    for (mode, code) in [
        ("old", "unsupported"),
        ("new", "unsupported"),
        ("refused", "unavailable"),
    ] {
        set_mode(&place, mode);
        own.refused("actor link", &link, None, code);
    }
    set_mode(&place, "");
    own.ok("actor link", &link, None);
}

/// 設定ファイルを別の場所にし、代役を見つけられなくした呼び出し
fn without_stand_in(place: &Place) -> Caller<'_> {
    let data = place.root_of("LOCALAPPDATA");
    place.with(&[
        ("KBP_CONFIG", &place.path("empty")),
        ("KBP_DATA", data.to_str().unwrap()),
    ])
}

fn listed(own: &Caller) -> Value {
    own.ok("actor list", &[], None)["data"]["items"].take()
}

/// WMHにつないだ領域と、代役
fn connected(place: &Place) -> Caller<'_> {
    let own = with_stand_in(place, "");
    own.ok("init", &INIT, None);
    own
}

fn a_wmh_actor_is_added_only_when_the_kind_is_known() {
    let place = Place::new();
    let own = connected(&place);
    // 代役を外した呼び出し
    let alone = without_stand_in(&place);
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
    own.refused("actor add", &args, None, "not_found");
    alone.refused("actor add", &args, None, "unavailable");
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
        let own = env
            .iter()
            .fold(alone.clone(), |own, (name, value)| own.set(name, value));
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

/// KBPだけを使う領域で担当を足し、後からWMHにつなぐ
fn actors_match_the_examples() {
    let place = Place::new();
    place.init();
    let own = with_stand_in(&place, "");
    let me = format!("name:{OWNER}");
    for name in ["add.automation", "add.taken", "list.alone", "link.first"] {
        let example = example(&format!("actor-{name}"));
        same(&own, &replaced(&example, &[("利用者", OWNER)]));
    }
    let agent = ["--name", "架空の担当", "--kind", "agent"];
    let place = Place::new();
    place.init();
    let own = place.with(&[]);
    own.ok("actor add", &[&agent[..], &["--as", &me]].concat(), None);
    same(&own, &example("actor-add.agent"));
}

fn names_are_linked_one_to_one() {
    let place = Place::new();
    place.init();
    let own = with_stand_in(&place, "");
    let me = format!("name:{OWNER}");
    let link = ["--as", &me, "--name", OWNER, "--actor", ADMIN, "--op", OP];
    let error = own.refused("actor link", &link, None, "invalid_input");
    assert_eq!(error["missing"][0]["field"], "automation");
    let link = [&link[..], &["--automation", AUTOMATION]].concat();
    let alone = without_stand_in(&place);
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
