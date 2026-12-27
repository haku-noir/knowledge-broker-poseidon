//! 見直しの印を、`docs/detail.md` の4章「見直しの印」と12章の決まりで確かめる。無作為の列と、番号の上がり方は、`kbp-store` の
//! 試験で確かめる。

mod common;

use common::example::{ai_file, write_ai_file};
use common::world::{self, ADMIN, AGENT, OTHER, deny_codex, propose, version};
use common::{Caller, Place};
use kbp_rules::knowledge::Impact;
use serde_json::{Value, json};

const REPORT: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCVF";
const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    world::read_from_peer(&place, REPORT, None);
    place
}

fn agent<'a>(place: &'a Place, who: &str, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", who), ("KBP_FOR", reader)])
}

fn known(place: &Place, mark: &str) -> String {
    version(place, None, mark, Impact::Normal)
}

fn bare(own: &str) -> &str {
    own.split('@').next().unwrap()
}

fn show(own: &Caller, known: &str) -> Value {
    own.ok("show", &[known], None)["data"]["items"][0].take()
}

/// 印の種類と、更新番号
fn marks(own: &Caller, known: &str) -> (Value, u64) {
    let mut got = show(own, known);
    (got["detail"]["marks"].take(), got["rev"].as_u64().unwrap())
}

/// 別の担当が採用し、返事の、知識の参照を返す
fn accept(place: &Place, plan: &str) -> Vec<String> {
    let other = agent(place, OTHER, "ai:claude");
    let got = other.ok("proposal accept", &[plan, "--expect", "1"], None);
    let all = got["data"]["items"].as_array().unwrap()[1..].iter();
    all.map(|own| own["ref"].as_str().unwrap().into()).collect()
}

/// 反例と矛盾にだけ付く。採用と同じ操作なので、番号は1つだけ上がる。統合で写った反例にも付き、消すまで重ならない
#[test]
fn counters_and_conflicts_are_marked() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let [k, near, plain] = ["元", "隣", "無印"].map(|mark| known(&place, mark));
    let link = |of: &str, more: Value| {
        let mut all = json!({"target": of});
        all.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        accept(&place, &propose(&own, "link", "", all))
    };
    let proof =
        |role: &str| json!({"evidence": [{"ref": REPORT, "role": role, "depth": "要約だけ"}]});
    let tie = |kind: &str| json!({"relations": [{"kind": kind, "ref": near}]});
    // 付かない場面
    link(&plain, proof("裏付け"));
    link(&plain, tie("前提"));
    assert_eq!(marks(&own, &plain), (json!([]), 3));
    assert_eq!(show(&own, &plain)["detail"]["mark_notes"], Value::Null);
    assert_eq!(marks(&own, &near), (json!([]), 1));
    // 付く場面
    assert_eq!(link(&k, proof("反例")), [&*k]);
    assert_eq!(marks(&own, &k), (json!(["counter"]), 2));
    assert_eq!(link(&k, tie("矛盾")), [&*k, &*near]);
    assert_eq!(marks(&own, &k), (json!(["counter", "conflict"]), 3));
    assert_eq!(marks(&own, &near), (json!(["conflict"]), 2));
    let notes = show(&own, &k)["detail"]["mark_notes"].take();
    let note = &notes[0];
    assert_eq!(
        (&note["kind"], &note["reason"], &note["by"]),
        (&json!("counter"), &Value::Null, &json!(OTHER))
    );
    assert_eq!(notes.as_array().unwrap().len(), 2);

    // 同じ反例を取り消して足し直しても、重ならない。消してから足せば、また付く
    let again = |place: &Place| {
        let mut held = String::new();
        world::adopt(place, |now, _| {
            let own = kbp_rules::objects::Obj::parse(&k).unwrap();
            held = now.knowledge(own.id())?.unwrap().evidence[0].0.to_string();
            Ok(vec![])
        });
        link(
            &k,
            json!({"cancel_evidence": [{"id": held, "reason": "誤り"}]}),
        );
        link(&k, proof("反例"));
        show(&own, &k)["detail"]["mark_notes"]
            .as_array()
            .unwrap()
            .len()
    };
    assert_eq!(again(&place), 2);
    own.ok("mark clear", &[bare(&k), "--reason", "直した"], None);
    assert_eq!(marks(&own, &k), (json!([]), 6));
    assert_eq!(again(&place), 1);

    let old = known(&place, "旧");
    link(&old, proof("反例"));
    for (old, kinds) in [(plain, json!([])), (old, json!(["counter"]))] {
        let merge = propose(&own, "new", "統合", json!({"replaces": [old]}));
        assert_eq!(marks(&own, &accept(&place, &merge)[0]), (kinds, 1));
    }
}

/// だれでも付けて消せる。担当が付けた印が残っていれば、理由を黙って替えずに断る。印は、改訂しても残る
#[test]
fn anyone_can_mark_and_clear_with_a_reason() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let k = known(&place, "元");
    let add = [&*k, "--reason", "古い環境だけで確かめた"];
    own.refused("mark clear", &add, None, "not_found");
    let dry = [&add[..], &["--dry-run"]].concat();
    own.ok("mark add", &dry, None);
    let op = "01QAP8QZ00YYPN7BZNJT28ZW04";
    let once = [&add[..], &["--op", op]].concat();
    let done = own.ok("mark add", &once, None);
    assert_eq!(
        done["data"]["items"],
        json!([{"ref": k, "state": "current", "version": 1, "rev": 2, "made": false}])
    );
    assert_eq!(own.ok("mark add", &once, None), done);
    let person = place.with(&[]);
    let theirs = [&add[..], &PERSON].concat();
    assert_eq!(
        person.refused("mark add", &theirs, None, "blocked")["rule"],
        "KBP-3"
    );
    let next = propose(&own, "revise", "次", json!({"target": k}));
    let next = accept(&place, &next).remove(0);
    let note = show(&own, &next)["detail"]["mark_notes"][0].take();
    assert_eq!(
        (&note["kind"], &note["reason"], &note["by"]),
        (&json!("manual"), &json!(add[2]), &json!(AGENT))
    );

    // 見ていた版が古い、理由がない、知識でない、箇所がある、知らない種類、ない知識
    let error = own.refused("mark clear", &add, None, "conflict");
    assert_eq!(error["refs"], json!([next]));
    let error = own.refused("mark clear", &[&next], None, "invalid_input");
    assert_eq!(error["missing"][0]["field"], "reason");
    for wrong in [REPORT, &format!("{next}#sec=本文")] {
        own.refused(
            "mark add",
            &[wrong, "--reason", "訳"],
            None,
            "invalid_input",
        );
    }
    let of = |kind| [&*next, "--reason", "直した", "--kind", kind];
    own.refused("mark clear", &of("other"), None, "invalid_input");
    own.refused("mark clear", &of("counter"), None, "not_found");
    let none = "kbp:knowledge/01QAP8QZ00YYPN7BZNJT28ZW04";
    own.refused("mark add", &[none, "--reason", "訳"], None, "not_found");
    // 見つかるべき見本は、実行時に組み立てる
    let key = format!("sk-{}", "a1B2".repeat(12));
    let error = own.refused("mark clear", &[&next, "--reason", &key], None, "blocked");
    assert_eq!(error["rule"], "KBP-30");
    let cleared = [&of("manual")[..], &PERSON].concat();
    person.ok("mark clear", &cleared, None);
    assert_eq!(marks(&own, &next), (json!([]), 4));
}

/// KBP-11、28。印を付けたときの版を送れない相手には、理由だけを伏せ、種類は見せる。中身によらず、同じに見える
#[test]
fn kbp_11_a_reason_for_a_mark_is_hidden_with_its_version() {
    let shown = ["目印甲", "目印の、もっと長い乙"].map(|why| {
        let place = place();
        let [own, codex] = ["ai:claude", "ai:codex"].map(|own| agent(&place, AGENT, own));
        let k = known(&place, "元");
        let next = version(&place, Some(&k), "次", Impact::Normal);
        deny_codex(&place, ADMIN, &next);
        codex.refused("mark add", &[bare(&k), "--reason", why], None, "withheld");
        let args = [&[bare(&k), "--reason", why][..], &PERSON].concat();
        place.with(&[]).ok("mark add", &args, None);
        // 前の版は送れる
        let got = show(&codex, &k);
        assert!(!got.to_string().contains("目印"), "{got}");
        let detail = &got["detail"];
        assert_eq!(
            (&detail["marks"], &got["hidden"]),
            (&json!(["manual"]), &json!(["mark_notes.0.reason"]))
        );
        assert_eq!(
            (
                &detail["mark_notes"][0]["reason"],
                &detail["mark_notes"][0]["by"]
            ),
            (&Value::Null, &json!(ADMIN))
        );
        // 送れる相手には見せ、その値を、会話の値のファイルに書く
        let file = own.clone().set("KBP_AI", "@run/thread-K/ai.jsonl");
        write_ai_file(&file, &[json!({"ai": {"all": "allow", "except": {}}})]);
        assert_eq!(show(&file, &k)["detail"]["mark_notes"][0]["reason"], why);
        assert_eq!(ai_file(&file)[1]["ai"]["except"]["codex"], "deny");
        // ファイルがなければ、版を元に挙げても引き継がれないので伏せる
        assert_eq!(show(&own, &k)["hidden"], json!(["mark_notes.0.reason"]));
        got["detail"]["mark_notes"][0]["reason"].clone()
    });
    assert_eq!(shown[0], shown[1]);
}

/// KBP-29。印を付ける理由と消す理由、公開範囲を変える理由、取り下げる理由は、会話の値より緩くならない
#[test]
fn kbp_29_a_reason_is_no_looser_than_the_conversation() {
    let place = place();
    let plain = agent(&place, AGENT, "ai:claude");
    let [marked, narrowed] = ["元", "別"].map(|mark| known(&place, mark));
    let plan = propose(&plain, "new", "案", json!({}));
    let own = plain.set("KBP_AI", "@run/thread-K/ai.jsonl");
    write_ai_file(
        &own,
        &[json!({"ai": {"all": "allow", "except": {"codex": "deny"}}})],
    );
    let marked = bare(&marked);
    #[rustfmt::skip]
    let cases = [
        ("mark add", vec![marked], "目印の付ける理由"),
        ("mark clear", vec![marked], "目印の消す理由"),
        ("visibility", vec![&*narrowed, "--ai", "allow,antigravity=deny"], "目印の狭める理由"),
        ("proposal withdraw", vec![&*plan], "目印の取り下げる理由"),
    ];
    for (op, args, why) in cases {
        own.ok(op, &[&args[..], &["--reason", why]].concat(), None);
        let sql = "SELECT s.ai FROM texts AS t JOIN scopes AS s ON s.key = t.own WHERE t.body = ?1";
        let db = rusqlite::Connection::open(place.db()).unwrap();
        let ai: String = db.query_row(sql, [why], |row| row.get(0)).unwrap();
        let ai: Value = serde_json::from_str(&ai).unwrap();
        assert_eq!(ai["except"]["codex"], "deny", "{op}: {ai}");
    }
}
