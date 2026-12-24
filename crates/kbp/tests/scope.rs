//! 公開範囲を緩める変更案（`scope`）を、約束の例と、`docs/detail.md` の4章と12章の決まりで確かめる。

mod common;

use std::fs;

use common::example::{example, replaced, same, same_with_file};
use common::world::{self, ADMIN, AGENT, OTHER, add, deny_codex, propose, prove, version};
use common::{Caller, Place};
use kbp_rules::knowledge::{Impact, Proof};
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

fn agent<'a>(place: &'a Place, who: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", who), ("KBP_FOR", "ai:claude")])
}

fn bare(own: &str) -> &str {
    own.split(['/', '@']).nth(1).unwrap()
}

/// 人が見る、今の値
fn values(place: &Place, own: &str) -> (Value, Value) {
    let args = [&[own][..], &PERSON].concat();
    let mut got = place.with(&[]).ok("show", &args, None);
    let own = got["data"]["items"][0].take();
    (own["ai"].clone(), own["external"].clone())
}

fn except(all: &str, names: &[(&str, &str)]) -> Value {
    let names = names
        .iter()
        .map(|(name, own)| ((*name).to_owned(), json!(own)));
    json!({"all": all, "except": Value::Object(names.collect())})
}

fn wide(own: &Caller, target: &str, ai: Value) -> String {
    propose(own, "scope", "", json!({"target": target, "ai": ai}))
}

fn accept(place: &Place, plan: &str, rev: &str) -> Value {
    let args = [&[plan, "--expect", rev][..], &PERSON].concat();
    place.with(&[]).call("proposal accept", &args, None)
}

/// 約束の例。採用は人の番で、代わりには記録できない
#[test]
fn accepting_matches_the_examples() {
    let place = place();
    let k = version(&place, None, "位置", Impact::High);
    for role in [Proof::Origin, Proof::Case] {
        prove(&place, &k, &[(REPORT, role, "", None)]);
    }
    let own = agent(&place, OTHER);
    own.ok("visibility", &[&k, "--ai", "deny"], None);
    let person = place.with(&[]);
    let new = json!({"action": "scope", "target": k, "ai": {"all": "allow", "except": {}}, "reason": "戻す"});
    let plan = add(&person, &PERSON, &new);
    let ids = [
        ("01QAP8ET10X1EY15PYQ9FPT0B1", bare(&plan)),
        ("01QAP602G011MTP3EAJV5HZZJR", bare(&k)),
    ];
    same_with_file(
        &person,
        &replaced(&example("proposal-accept.proxy-loosen"), &ids[1..])
            .to_string()
            .replace(ids[0].0, ids[0].1)
            .parse()
            .unwrap(),
    );
    let done = same(
        &person,
        &replaced(&example("proposal-accept.restore"), &ids),
    );
    assert_eq!(
        same(
            &person,
            &replaced(&example("proposal-accept.restore"), &ids)
        ),
        done
    );
}

/// ひな形に今の値が入り、直して出すと、前と後が、見るときの今の値で出る。緩むのは、その版だけ
#[test]
fn a_loosening_is_written_shown_and_accepted() {
    let place = place();
    let own = agent(&place, AGENT);
    let k = version(&place, None, "元", Impact::Normal);
    let next = propose(&own, "revise", "次", json!({"target": k}));
    deny_codex(&place, ADMIN, &k);
    let got = own.ok(
        "proposal template",
        &["--action", "scope", "--target", &k],
        None,
    );
    let text = got["data"]["text"].as_str().unwrap();
    assert!(
        text.contains("ai: allow,codex=deny\nexternal: none\n"),
        "{text}"
    );
    let text = text
        .replace("ai: allow,codex=deny", "ai: allow")
        .replace("reason:", "reason: 送ってよいと分かった");
    let file = place.path("scope.md");
    fs::write(&file, text).unwrap();
    let checks = own.ok("proposal check", &["--file", &file], None);
    assert!(
        checks["data"]["checks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|own| own["ok"] == true)
    );
    own.refused(
        "proposal add",
        &["--file", &file, "--accept"],
        None,
        "needs_person",
    );
    let made = own.ok("proposal add", &["--file", &file], None);
    let plan = made["data"]["items"][0]["ref"].as_str().unwrap();

    let show = |field: &str| own.ok("proposal show", &[plan], None)["data"][field].take();
    assert_eq!(
        [show("needed"), show("why"), show("summary")],
        ["person", "loosen", "公開範囲を緩める"]
    );
    let change =
        |before: &Value, after: &Value| json!([{"field": "ai", "before": before, "after": after}]);
    let [open, codex] = [except("allow", &[]), except("allow", &[("codex", "deny")])];
    assert_eq!(show("changes"), change(&codex, &open));
    let inbox = || place.with(&[]).ok("inbox", &PERSON, None)["data"]["items"].take();
    let part = ["why", "why_text", "before", "after"].map(|name| inbox()[0][name].clone());
    let wanted = [
        "loosen",
        "公開範囲を緩めるため",
        r#"{"all": "allow", "except": {"codex": "deny"}}"#,
        r#"{"all": "allow", "except": {}}"#,
    ];
    assert_eq!(part, wanted);

    // 案を出した後に、別のプロバイダが不可になる。見ていた更新番号も変わるので、読み直してから決める
    own.ok("visibility", &[&k, "--ai", "allow,agy=deny"], None);
    assert_eq!(accept(&place, plan, "1")["error"]["code"], "conflict");
    let [both, agy] = [
        &[("agy", "deny"), ("codex", "deny")][..],
        &[("agy", "deny")],
    ]
    .map(|own| except("allow", own));
    assert_eq!(show("changes"), change(&both, &agy));
    let done = accept(&place, plan, "2");
    let item = &done["data"]["items"][1];
    assert_eq!(
        (item["ref"].as_str(), &item["ai"], &item["rev"]),
        (Some(&*k), &agy, &json!(4))
    );
    assert_eq!(values(&place, &k).0, agy);
    assert_eq!(values(&place, &next).0, both);
    // 終わった後は、書いたときの値で示す
    assert_eq!(show("changes"), change(&codex, &open));
    assert_eq!(inbox(), json!([]));
}

/// 後から全部が不可になっても、書いたときに不可だったものだけが緩む。`external` も、後から厳しくなっていれば保つ。緩む所が
/// なければ断る
#[test]
fn only_what_the_person_saw_is_loosened() {
    let place = place();
    let own = agent(&place, AGENT);
    let set = |known: &str, args: &[&str]| own.ok("visibility", &[&[known], args].concat(), None);
    let codex = except("deny", &[("claude", "allow"), ("codex", "allow")]);
    for (start, ai, late, want) in [
        (
            "allow,codex=deny",
            except("allow", &[]),
            "deny,claude=allow",
            &codex,
        ),
        (
            "allow,codex=deny,agy=deny",
            except("allow", &[("agy", "deny")]),
            "deny,claude=allow",
            &codex,
        ),
        (
            "allow,codex=deny,agy=deny",
            except("allow", &[("agy", "deny")]),
            "allow,gpt-5=deny",
            &except("allow", &[("agy", "deny"), ("gpt-5", "deny")]),
        ),
    ] {
        let k = version(&place, None, "元", Impact::Normal);
        set(&k, &["--ai", start]);
        let [plan, twin] = [(); 2].map(|()| wide(&own, &k, ai.clone()));
        set(&k, &["--ai", late]);
        let rev = own.ok("resolve", &[&plan], None)["data"]["items"][0]["rev"].to_string();
        assert_eq!(accept(&place, &plan, &rev)["ok"], true);
        assert_eq!(&values(&place, &k).0, want, "{start} {late}");
        let error = accept(&place, &twin, &rev)["error"].take();
        assert_eq!(
            (&error["code"], &error["rule"]),
            (&json!("blocked"), &json!("KBP-7"))
        );
    }
}

/// 厳しい所のある値、何も緩まない値、使えない項目は断る。人は、出すのと一緒に採用できる。直した版では、書いたときの値も新しくなる
#[test]
fn a_loosening_must_loosen() {
    let place = place();
    let (own, person) = (agent(&place, AGENT), place.with(&[]));
    let k = version(&place, None, "元", Impact::Normal);
    let base = json!({"action": "scope", "target": k, "reason": "理由"});
    let with = |more: Value| {
        let mut own = base.clone();
        own.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        own.to_string()
    };
    let codex = json!({"all": "allow", "except": {"codex": "deny"}});
    for more in [
        json!({}),
        json!({"ai": "allow"}),
        json!({"ai": codex}),
        json!({"external": "none"}),
        json!({"external": "public", "basis": [k]}),
    ] {
        own.refused("proposal add", &[], Some(&with(more)), "invalid_input");
    }
    let public = with(json!({"external": "public", "ai": ""}));
    let plan = own.ok("proposal add", &[], Some(&public));
    let plan = plan["data"]["items"][0]["ref"].as_str().unwrap();
    let shown = own.ok("proposal show", &[plan], None);
    let change = json!([{"field": "external", "before": "none", "after": "public"}]);
    assert_eq!(shown["data"]["changes"], change);
    let limited = with(json!({"external": "limited"}));
    person.ok(
        "proposal add",
        &[&["--accept"][..], &PERSON].concat(),
        Some(&limited),
    );
    assert_eq!(values(&place, &k).1, "limited");
    own.ok("proposal revise", &[plan], Some(&public));
    assert_eq!(accept(&place, &plan.replace("@1", "@2"), "2")["ok"], true);
    assert_eq!(values(&place, &k).1, "public");
}
