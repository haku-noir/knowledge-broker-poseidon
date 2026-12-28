//! 投入を、約束の例と、`docs/detail.md` の12章の決まりで確かめる。
//!
//! `capture.*` の例のうち、`capture.actor-*` と `capture.wmh-mismatch` は、`stand_in.rs` で比べる。`capture.commit` だけは流さない。
//! コミットの値を読む、取り込み元の登録がまだないので、今は `unsupported` で断る。ACZの会話の値は、読んだものとして、保存の側で直に入れる。

mod common;

use std::fs;

use common::example::{example, replaced, same, same_with_file, write_ai_file};
use common::world::{self, ADMIN, AGENT};
use common::{Caller, Place};
use serde_json::{Value, json};

const TURN: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=17";
const OP: &str = "01QAP8QZ00YYPN7BZNJT28ZW04";

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    world::read_from_peer(&place, TURN, None);
    place
}

#[test]
fn captures_match_the_examples() {
    let place = place();
    let own = place.with(&[]);
    for name in ["capture.ok", "capture.thread", "capture.conversation-value"] {
        let own = &own;
        let first = same_with_file(own, &example(name));
        // KBP-5。知らせも含めて、最初の返事が返る
        assert_eq!(same_with_file(own, &example(name)), first);
    }
    same(&own, &example("capture.no-actor"));

    // 同じ操作IDを、先に別の内容で使う
    let mismatch = example("capture.op-mismatch");
    let mut used = mismatch.clone();
    used["input"]["body"] = json!("別の気づき");
    used["stdout"] = example("capture.ok")["stdout"].clone();
    used["stdout"]["op"] = mismatch["stdout"]["op"].clone();
    same_with_file(&own, &used);
    same_with_file(&own, &mismatch);

    let key = format!("鍵は {}{}", "sk-ant-", "a1B2".repeat(6));
    let secret = replaced(&example("capture.secret"), &[("（鍵を含む本文）", &key)]);
    let got = same_with_file(&own, &secret);
    assert_eq!(
        got["error"]["message"],
        secret["stdout"]["error"]["message"]
    );

    let unreadable = example("capture.value-file-unreadable");
    let file = place.dir.join("run/thread-K/ai.jsonl");
    for text in [
        "",
        "{\"ai\":",
        "{\"ai\":{\"all\":\"allow\"}}\n{\"ref\":\"x\"}\n",
        "{\"ai\":{\"all\":\"allow\",\"all\":\"deny\"}}",
    ] {
        fs::write(&file, text).unwrap();
        same(&own, &unreadable);
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
    }
    fs::remove_file(&file).unwrap();
    same(&own, &unreadable);

    let settings = place.root_of("APPDATA");
    fs::create_dir_all(&settings).unwrap();
    fs::write(settings.join("kbp.toml"), "lock_wait_seconds = 0\n").unwrap();
    let lock = fs::File::options()
        .write(true)
        .open(place.db().with_file_name("lock"))
        .unwrap();
    lock.lock().unwrap();
    same_with_file(&own, &example("capture.busy"));
}

fn claude(place: &Place) -> Caller<'_> {
    place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", "ai:claude")])
}

fn ai_of(reply: &Value) -> Value {
    reply["data"]["items"][0]["ai"].clone()
}

/// KBP-8、KBP-29。渡した値、元、会話のどれよりも緩くしない。引数でも `--input` でも、同じ内容になる
#[test]
fn kbp_8_a_capture_takes_the_strictest_value() {
    let place = place();
    let own = claude(&place);
    let codex = json!({"all": "allow", "except": {"codex": "deny"}});
    let args = [
        "--body",
        "気づき",
        "--ai",
        "allow,codex=deny",
        "--refs",
        "new:a",
        "--refs",
        "wp:b",
        "--op",
        OP,
    ];
    let first = own.ok("capture", &args, None);
    assert_eq!(
        (ai_of(&first), &first["warnings"]),
        (codex.clone(), &json!([]))
    );
    let input = json!({"body": "気づき", "ai": codex, "refs": ["new:a", "wp:b"]}).to_string();
    assert_eq!(own.ok("capture", &["--op", OP], Some(&input)), first);

    let entry = first["data"]["items"][0]["ref"].as_str().unwrap();
    let other = own.clone().set("KBP_AI", "@run/thread-K/ai.jsonl");
    write_ai_file(
        &other,
        &[json!({"ai": {"all": "deny", "except": {"claude": "allow", "codex": "allow"}}})],
    );
    let got = other.ok(
        "capture",
        &["--body", "続き", "--basis", entry, "--basis", TURN],
        None,
    );
    assert_eq!(
        ai_of(&got),
        json!({"all": "deny", "except": {"claude": "allow"}})
    );
    let told: Vec<_> = got["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|own| (&own["code"], &own["ref"]))
        .collect();
    let code = &json!("stricter_applied");
    assert_eq!(told, [(code, &Value::Null), (code, &json!(entry))]);
    // 人が読む相手なら、渡されたファイルは使わない
    let person = place.with(&[("KBP_AI", "壊れた指定")]);
    let got = person.ok(
        "capture",
        &["--as", ADMIN, "--for", "human", "--body", "人の気づき"],
        None,
    );
    assert_eq!(ai_of(&got), json!({"all": "allow", "except": {}}));

    // 送れないものも、元に挙げられる。値を知らないものは、挙げられない
    let codex = place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", "ai:codex")]);
    codex.ok("capture", &["--body", "a", "--basis", entry], None);
    for (unknown, told) in [
        ("kbp:entry/01QAP30VM0NM418HTA2QJPQM4A", None),
        ("wp:goal/g-1", None),
        // WMHにつないであるが、届かない
        ("wmh:report/01QAP30VM0NM418HTA2QJPQM4A", None),
        (
            "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=17-18",
            Some("ACZ"),
        ),
    ] {
        // ACZの値は、読む所がまだない。送り直せば通るようには見せない
        let code = told.map_or("unavailable", |_| "unsupported");
        let args = ["--body", "a", "--basis", unknown];
        let error = own.refused("capture", &args, None, code);
        match told {
            Some(own) => assert!(error["message"].as_str().unwrap().contains(own), "{error}"),
            None => assert_eq!(error["rule"], "KBP-8", "{unknown}"),
        }
    }
}

/// KBP-30。プロバイダの名前は後で消せないので、鍵の形のものは、渡した値でも、会話の値でも受けない
#[test]
fn kbp_30_a_key_is_never_kept_as_a_provider() {
    let place = place();
    let key = format!("{}{}", "sk-ant-", "a1b2".repeat(6));
    let own = claude(&place).set("KBP_AI", "@run/thread-K/ai.jsonl");
    write_ai_file(&own, &[json!({"ai": {"all": "allow"}})]);
    let ai = format!("allow,{key}=deny");
    let args = ["--body", "a", "--ai", &ai, "--secret-checked"];
    let error = own.refused("capture", &args, None, "invalid_input");
    assert!(!error.to_string().contains(&key));
    let value = json!({"all": "allow", "except": {&*key: "deny"}});
    let input = json!({"body": "a", "ai": value}).to_string();
    own.refused("capture", &[], Some(&input), "invalid_input");
    write_ai_file(&own, &[json!({"ai": value})]);
    own.refused("capture", &["--body", "a"], None, "unavailable");
    let reader = place.with(&[("KBP_FOR", &format!("ai:{key}"))]);
    reader.refused("actor list", &[], None, "invalid_input");
}

/// KBP-30。担当の名前も、鍵の形なら、確かめた印がなければ保存しない。断る文に、名前を出さない
#[test]
fn kbp_30_a_key_shaped_name_is_not_kept_without_a_check() {
    let place = Place::new();
    let key = format!("{}{}", "sk-ant-", "a1B2".repeat(6));
    let own = place.with(&[]);
    let refused = |op: &str, args: &[&str]| {
        let error = own.refused(op, args, None, "blocked");
        assert!(!error.to_string().contains(&key), "{error}");
        assert_eq!(error["next"], json!([format!("{op} --secret-checked")]));
    };
    refused("init", &["--admin-name", &key]);
    assert!(!place.db().exists());
    own.ok("init", &["--admin-name", &key, "--secret-checked"], None);
    let me = format!("name:{key}");
    let other = format!("{key}x");
    let args = ["--name", &other, "--kind", "agent", "--as", &me];
    refused("actor add", &args);
    own.ok(
        "actor add",
        &[&args[..], &["--secret-checked"]].concat(),
        None,
    );
}

/// KBP-11、KBP-30。断る文は、場所だけを知らせる。発端の中も調べ、確かめた印があれば通す
#[test]
fn refusals_name_the_place_and_never_echo_the_words() {
    let place = place();
    let own = claude(&place);
    let key = format!("{}{}", "sk-ant-", "a1B2".repeat(6));
    let source = format!("new:{key}");
    for (args, code, told) in [
        (
            vec!["--body", "一\n二", "--refs", "new:a", "--refs", &source],
            "blocked",
            "refs の2番目",
        ),
        (
            vec!["--body", &key, "--refs", "new:a"],
            "blocked",
            "body の1行目",
        ),
        (vec!["--body", "a", "--source", &source], "blocked", "発端"),
        (
            vec!["--body", "a", "--basis", "wmh:project/目印"],
            "invalid_input",
            "basis の1番目",
        ),
        (
            vec!["--body", "a", "--refs", "目印"],
            "invalid_input",
            "refs の1番目",
        ),
        (
            vec!["--body", "a", "--source", "目印"],
            "invalid_input",
            "発端",
        ),
        (vec!["--body", " "], "invalid_input", "本文"),
        (
            vec!["--body", "a", "--ai", "allow,目印=deny"],
            "invalid_input",
            "--ai",
        ),
        (
            vec!["--body", "a", "--ai", "allow,codex=deny,codex=allow"],
            "invalid_input",
            "--ai",
        ),
        (
            vec!["--body", "a", "--external", "目印"],
            "invalid_input",
            "external",
        ),
    ] {
        let error = own.refused("capture", &args, None, code);
        let text = error.to_string();
        assert!(error["message"].as_str().unwrap().contains(told), "{text}");
        assert!(!text.contains("目印") && !text.contains(&key), "{text}");
        if code == "blocked" {
            assert_eq!(error["next"], json!(["capture --secret-checked"]));
            own.ok(
                "capture",
                &[&args[..], &["--secret-checked"]].concat(),
                None,
            );
        }
    }
    let add = ["--as", ADMIN, "--actor", ADMIN, "--source", &source];
    let error = place.with(&[]).refused("actor add", &add, None, "blocked");
    assert_eq!(error["next"], json!(["actor add --secret-checked"]));
}

/// 知らせは、新しく送れなくなった相手を書き、決まった値と食い違わない。同じ元は、一度だけ知らせる
#[test]
fn the_notice_tells_who_can_no_longer_read_it() {
    let place = place();
    let own = claude(&place);
    let entry = |ai: &str| {
        let made = own.ok(
            "capture",
            &["--body", "元", "--ai", ai, "--external", "none"],
            None,
        );
        made["data"]["items"][0]["ref"].as_str().unwrap().to_owned()
    };
    let (closed, only_claude, agy) = (
        entry("deny"),
        entry("deny,claude=allow"),
        entry("allow,agy=deny"),
    );
    let place_in = format!("{closed}#line=1");
    for (basis, args, expected) in [
        (
            vec![&closed, &closed, &place_in],
            ["--ai", "allow,codex=deny"],
            vec!["どのAIにも送れない値にした（codex には、前から送れない）"],
        ),
        (
            vec![&only_claude],
            ["--ai", "allow,codex=deny"],
            vec!["claude のほかには送れない値にした（codex には、前から送れない）"],
        ),
        (
            vec![&only_claude, &closed],
            ["--ai", "allow"],
            vec!["どのAIにも送れない値にした"; 2],
        ),
        (
            vec![&agy],
            ["--external", "public"],
            vec!["agy に送れない値にした。外部へ公開できる範囲を狭めた"],
        ),
        (vec![&closed], ["--ai", "deny"], vec![]),
    ] {
        let mut all = vec!["--body", "続き", args[0], args[1]];
        basis.iter().for_each(|own| all.extend(["--basis", own]));
        let got = own.ok("capture", &all, None);
        let told = got["warnings"].as_array().unwrap().iter();
        let told: Vec<_> = told.map(|own| own["message"].as_str().unwrap()).collect();
        let expected: Vec<_> = expected
            .iter()
            .map(|own| format!("元にした資料に合わせ、{own}"))
            .collect();
        assert_eq!(told, expected);
    }
}

/// KBP-5。発端のファイルがなくなっても、壊れても、送り直しには最初の返事を返す。新しい操作では断る
#[test]
fn kbp_5_a_resend_does_not_need_the_source_file() {
    let place = place();
    let own = claude(&place).set("KBP_SOURCE", "@turn.txt");
    let file = place.dir.join("turn.txt");
    // 除くのは、末尾の改行だけ
    fs::write(&file, "new:発端 \r\n").unwrap();
    let args = ["--body", "気づき", "--op", OP];
    let first = own.ok("capture", &args, None);
    let entry = first["data"]["items"][0]["ref"].as_str().unwrap();
    let shown = own.ok("show", &[entry], None);
    assert_eq!(shown["data"]["items"][0]["detail"]["source"], "new:発端 ");
    fs::write(&file, "\n目印").unwrap();
    assert_eq!(own.ok("capture", &args, None), first);
    own.refused("capture", &["--body", "気づき"], None, "invalid_input");
    fs::remove_file(&file).unwrap();
    assert_eq!(own.ok("capture", &args, None), first);
    own.refused("capture", &["--body", "気づき"], None, "unavailable");
    own.refused(
        "capture",
        &["--body", "別", "--op", OP],
        None,
        "op_mismatch",
    );
    // 名乗りの確かめは、発端より先
    let other = own.clone().refused(
        "capture",
        &["--as", ADMIN, "--body", "a"],
        None,
        "not_permitted",
    );
    assert_eq!(other["rule"], "KBP-35");
    // 直接渡した文字は、変えない
    let own = own.unset("KBP_SOURCE");
    own.refused(
        "capture",
        &["--body", "a", "--source", " new:b"],
        None,
        "invalid_input",
    );
    let made = own.ok("capture", &["--body", "a", "--source", "new:b "], None);
    let made = made["data"]["items"][0]["ref"].as_str().unwrap();
    let shown = own.ok("show", &[made], None);
    assert_eq!(shown["data"]["items"][0]["detail"]["source"], "new:b ");
}

/// KBP-29。書き込みが鍵を待つ間に会話の値のファイルへ足された行も、投入の値に合わせる
#[test]
fn kbp_29_a_value_added_while_waiting_to_write_is_counted() {
    // ほかの製品の記録を覚えていない場所にする。覚えていると、書き込みより前の読み直しで鍵を待つ
    let place = Place::new();
    world::connected(&place);
    let own = claude(&place).set("KBP_AI", "@run/thread-K/ai.jsonl");
    write_ai_file(&own, &[json!({"ai": {"all": "allow"}})]);
    // 組み立てた直後の実行ファイルは、初めの起動が遅いことがある。待つ前に足さないように、先に一度起動する
    own.run(&["--help"], None);
    let lock = fs::File::options()
        .write(true)
        .open(place.db().with_file_name("lock"))
        .unwrap();
    lock.lock().unwrap();
    let got = std::thread::scope(|scope| {
        let waiting = scope.spawn(|| own.ok("capture", &["--body", "気づき", "--op", OP], None));
        std::thread::sleep(std::time::Duration::from_secs(2));
        assert!(!waiting.is_finished());
        let later = json!({"ai": {"all": "allow", "except": {"codex": "deny"}}});
        write_ai_file(&own, &[json!({"ai": {"all": "allow"}}), later]);
        lock.unlock().unwrap();
        waiting.join().unwrap()
    });
    assert_eq!(
        ai_of(&got),
        json!({"all": "allow", "except": {"codex": "deny"}})
    );
}
