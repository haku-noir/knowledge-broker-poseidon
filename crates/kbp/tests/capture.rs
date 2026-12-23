//! 投入を、約束の例と、`docs/detail.md` の12章の決まりで確かめる。
//!
//! `capture.*` の例のうち、`capture.commit` だけは流さない。取り込み元の値が要るが、取り込み元の表が
//! まだない。ACZの会話の値は、読んだものとして、保存の側で直に入れる。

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
    for unknown in [
        "kbp:entry/01QAP30VM0NM418HTA2QJPQM4A",
        "git:1111aaaa@2222bbbb",
        "wp:goal/g-1",
        "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=17-18",
    ] {
        let error = own.refused(
            "capture",
            &["--body", "a", "--basis", unknown],
            None,
            "unavailable",
        );
        assert_eq!(error["rule"], "KBP-8", "{unknown}");
    }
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
