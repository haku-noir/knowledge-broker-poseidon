//! 投入の片付けを、実際のコマンドで行う。長い操作の列と途中の停止は、`kbp-store` の試験で確かめる。

mod common;

use common::example::{ai_file, write_ai_file};
use common::world::{self, ADMIN, AGENT, OTHER, deny_codex, plan};
use common::{Caller, Place};
use serde_json::{Value, json};

const AI_FILE: (&str, &str) = ("KBP_AI", "@run/thread-K/ai.jsonl");

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    place
}

fn agent<'a>(place: &'a Place, who: &str, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", who), ("KBP_FOR", reader)])
}

fn capture(own: &Caller, body: &str) -> String {
    let made = own.ok("capture", &["--body", body], None);
    made["data"]["items"][0]["ref"].as_str().unwrap().into()
}

/// 変わった対象の、参照、状態、更新番号
fn items(reply: &Value) -> Vec<(&str, &str, u64)> {
    let all = reply["data"]["items"].as_array().unwrap().iter();
    all.map(|own| {
        let [name, state] = ["ref", "state"].map(|at| own[at].as_str().unwrap());
        (name, state, own["rev"].as_u64().unwrap())
    })
    .collect()
}

/// 投入の、状態、更新番号、使った変更案、不要の理由
fn seen(own: &Caller, entry: &str) -> (String, u64, Value, Value) {
    let got = own.ok("show", &[entry], None)["data"]["items"][0].clone();
    let resolved = own.ok("resolve", &[entry], None)["data"]["items"][0].clone();
    assert_eq!(
        (&got["state"], &got["rev"]),
        (&resolved["state"], &resolved["rev"])
    );
    let detail = &got["detail"];
    let state = got["state"].as_str().unwrap().into();
    let rev = got["rev"].as_u64().unwrap();
    (
        state,
        rev,
        detail["used_in"].clone(),
        detail["dropped_reason"].clone(),
    )
}

/// 不要にしたものも、後で採用すれば使用済みになる。使った変更案は、初めに採用したもの。使用済みと不要のものは、不要に
/// できない。一覧は、状態で分かれる
#[test]
fn entries_are_dropped_or_used() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let other = agent(&place, OTHER, "ai:claude");
    let all = ["一", "二", "三", "四"].map(|body| capture(&own, body));
    let [one, two, three, four] = all.each_ref().map(|own| &**own);
    let list = |args: &[&str]| -> Vec<String> {
        let got = own.ok("entry list", args, None);
        let all = got["data"]["items"].as_array().unwrap().iter();
        all.map(|own| own["title"].as_str().unwrap().into())
            .collect()
    };
    assert_eq!(list(&["--limit", "3"]), ["四", "三", "二"]);
    let error = own.refused("entry drop", &[one], None, "invalid_input");
    assert_eq!(error["missing"][0]["field"], "reason");
    let why = ["--reason", "もう要らない"];
    let args = [two, one, two, why[0], why[1]];
    own.ok("entry drop", &[&args[..], &["--dry-run"]].concat(), None);
    assert_eq!(
        seen(&own, one),
        ("unhandled".into(), 1, Value::Null, Value::Null)
    );
    let resend = [&args[..], &["--op", "01QAP8QZ00YYPN7BZNJT28ZW04"]].concat();
    let done = own.ok("entry drop", &resend, None);
    assert_eq!(items(&done), [(one, "dropped", 2), (two, "dropped", 2)]);
    assert_eq!(own.ok("entry drop", &resend, None), done);
    assert_eq!(
        seen(&own, two),
        ("dropped".into(), 2, Value::Null, json!(why[1]))
    );
    let error = own.refused("entry drop", &[three, one, why[0], why[1]], None, "blocked");
    assert_eq!(error["refs"], json!([one]));
    assert_eq!(
        (list(&[]), list(&["--state", "dropped"])),
        (
            vec!["四".into(), "三".into()],
            vec!["二".into(), "一".into()]
        )
    );

    // 本文の元と根拠の両方が、使用済みになる。二つ目の採用では、何も変わらない
    let proof = json!([{"ref": format!("{three}#line=1"), "role": "事例", "depth": "未照合"},
                       {"ref": two, "role": "由来", "depth": "未照合"}]);
    let input = plan("new", "案", json!({"basis": [two], "evidence": proof}));
    let mut made = Vec::new();
    for _ in 0..2 {
        let own = world::add(&own, &[], &input);
        let done = other.ok("proposal accept", &[&own, "--expect", "1"], None);
        made.push((own, done));
    }
    let ([(first, done), (_, again)], used) = (&made[..], "used") else {
        unreachable!()
    };
    assert_eq!(items(done)[2..], [(two, used, 3), (three, used, 2)]);
    assert_eq!(items(again).len(), 2);
    assert_eq!(seen(&own, two), (used.into(), 3, json!(first), Value::Null));
    assert_eq!(
        seen(&own, three),
        (used.into(), 2, json!(first), Value::Null)
    );
    assert_eq!(list(&["--state", "used"]), ["三", "二"]);
    own.refused("entry drop", &[three, why[0], why[1]], None, "blocked");
    // 差し戻しと却下では、変わらない
    let input = plan("new", "案", json!({"basis": [four]}));
    let back = world::add(&own, &[], &input);
    other.ok(
        "proposal reject",
        &[&back, "--expect", "1", why[0], why[1]],
        None,
    );
    assert_eq!(seen(&own, four).0, "unhandled");
    // 投入を元にした投入の、逆引きの状態
    let made = own.ok("capture", &["--body", "五", "--basis", four], None);
    let five = made["data"]["items"][0]["ref"].as_str().unwrap();
    own.ok("entry drop", &[five, why[0], why[1]], None);
    let got = own.ok("links", &[four], None);
    assert!(
        got["data"]["results"][0]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|own| own["ref"] == *five && own["state"] == "dropped")
    );
    for wrong in [&*first.replace("@1", ""), &format!("{four}#line=1")] {
        own.refused(
            "entry drop",
            &[wrong, why[0], why[1]],
            None,
            "invalid_input",
        );
    }
}

/// KBP-11、29。不要の理由は、会話の値を持つ。送れない相手には、理由だけを伏せ、項目の名前を示す。送れない投入は、使用済みか
/// 不要かによらず、同じに断り、採用の返事でも件数だけにする
#[test]
fn kbp_11_a_reason_and_an_entry_are_hidden_apart() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude").set(AI_FILE.0, AI_FILE.1);
    let codex = agent(&place, OTHER, "ai:codex");
    let [dropped, used, open] = ["一", "二", "三"].map(|body| capture(&codex, body));
    let narrow = json!({"ai": {"all": "allow", "except": {"codex": "deny"}}});
    write_ai_file(&own, &[narrow]);
    own.ok("entry drop", &[&dropped, "--reason", "秘めた訳"], None);
    let got = codex.ok("show", &[&dropped], None);
    let detail = &got["data"]["items"][0]["detail"];
    assert_eq!(
        (&detail["body"], &got["data"]["items"][0]["hidden"]),
        (&json!("一"), &json!(["dropped_reason"]))
    );
    assert!(!got.to_string().contains("秘めた訳"));
    // 会話の値のファイルがあれば、返した理由の値も書く。なければ、元に挙げても不可を引き継げないので伏せる
    write_ai_file(&own, &[json!({"ai": {"all": "allow", "except": {}}})]);
    assert_eq!(seen(&own, &dropped).3, "秘めた訳");
    let told = common::example::ai_file(&own);
    assert!(
        told.iter()
            .any(|own| own["ref"] == *dropped && own["ai"]["except"]["codex"] == "deny")
    );
    assert_eq!(
        seen(&agent(&place, AGENT, "ai:claude"), &dropped).3,
        Value::Null
    );

    let author = agent(&place, AGENT, "ai:claude");
    let made = world::add(&author, &[], &plan("new", "案", json!({"basis": [used]})));
    let accept = [
        &*made,
        "--expect",
        "1",
        "--op",
        "01QAP8QZ00YYPN7BZNJT28ZW04",
    ];
    let done = codex.ok("proposal accept", &accept, None);
    assert_eq!(
        (items(&done).len(), &done["more"]["withheld"]),
        (3, &json!(0))
    );
    let all = [dropped, used, open];
    all.iter().for_each(|own| deny_codex(&place, ADMIN, own));
    let again = codex.ok("proposal accept", &accept, None);
    assert_eq!(
        (items(&again).len(), &again["more"]["withheld"]),
        (2, &json!(1))
    );
    let refused = all.iter().map(|own| {
        let error = codex.refused("entry drop", &[own, "--reason", "訳"], None, "withheld");
        // 渡された参照だけを返す
        assert_eq!(error["refs"], json!([own]));
        error["message"].clone()
    });
    let refused: Vec<Value> = refused.collect();
    assert!(refused.iter().all(|own| *own == refused[0]));
    for state in ["unhandled", "used", "dropped"] {
        let got = codex.ok("entry list", &["--state", state], None);
        assert_eq!(
            (&got["data"]["items"], &got["more"]["withheld"]),
            (&json!([]), &Value::Null)
        );
    }
    assert_eq!(codex.ok("entry list", &[], None)["more"]["withheld"], 3);
}

/// KBP-36。一覧は、会話の今の値より厳しい投入を、参照と値だけに分けて、書き足さない。選んで返すときは、書き足す
#[test]
fn kbp_36_the_entry_list_sets_apart_what_would_tighten() {
    let place = place();
    let narrow = json!({"all": "allow", "except": {"codex": "deny"}});
    let open = json!({"all": "allow", "except": {}});
    let writer = agent(&place, AGENT, "ai:claude");
    let args = ["--body", "目印", "--ai", "allow,codex=deny"];
    let made = writer.ok("capture", &args, None);
    let entry = made["data"]["items"][0]["ref"].clone();
    let own = writer.clone().set(AI_FILE.0, AI_FILE.1);
    write_ai_file(&own, &[json!({"ai": open})]);
    let got = own.ok("entry list", &[], None)["data"].take();
    let apart = json!([{"ref": entry, "ai": narrow}]);
    assert_eq!((&got["items"], &got["restricted"]), (&json!([]), &apart));
    assert_eq!(ai_file(&own), [json!({"ai": open})]);
    let got = own.ok("entry list", &["--show-restricted"], None);
    assert_eq!(got["data"]["items"][0]["ref"], entry, "{got}");
    assert_eq!(ai_file(&own)[1..], [json!({"ref": entry, "ai": narrow})]);
}
