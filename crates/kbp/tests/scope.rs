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
const PROXY: [&str; 4] = [
    "--decided-by",
    ADMIN,
    "--source",
    "acz:thread/01QAP30VM0P3WHJWZ8S2GTZJ0Y#turn=21",
];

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

/// 約束の例。採用は人の番で、代わりには記録できない。送れない変更案では、対象の知識を示さない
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
    let withheld = replaced(&example("proposal-accept.withheld"), &ids[..1]);
    same_with_file(&person, &withheld);
    let open = version(&place, None, "預かり", Impact::Normal);
    deny_codex(&place, ADMIN, &open);
    let loosen = wide(&own, &open, except("allow", &[]));
    let open = [
        ("01QAP76GZ0B3BKJWNZQ4Q4XSH7", bare(&loosen)),
        ("01QAP6SPT0GGHTZ1X9J5EK0YYZ", bare(&open)),
    ];
    let refused = replaced(&example("proposal-accept.proxy-loosen"), &open);
    same_with_file(&person, &refused);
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

/// KBP-7、11。緩める変更案の採用は、代わりには記録できない。送れるかを先に見て、送れない変更案では、何の変更案かも、対象の知識も示さない
#[test]
fn kbp_7_a_loosening_is_never_accepted_for_someone() {
    let place = place();
    let (own, person) = (agent(&place, OTHER), place.with(&[]));
    let plan = |ai: &str| {
        let k = version(&place, None, "位置", Impact::High);
        let done = person.ok(
            "visibility",
            &[&[&k, "--ai", ai][..], &PERSON].concat(),
            None,
        );
        assert_eq!(done["data"]["items"].as_array().unwrap().len(), 1);
        let new = json!({"action": "scope", "target": k, "ai": {"all": "allow", "except": {}}, "reason": "戻す"});
        (add(&person, &PERSON, &new), k)
    };
    let refused = |plan: &str, rev: &str, code: &str| {
        let args = [&[plan, "--expect", rev], &PROXY[..]].concat();
        own.refused("proposal accept", &args, None, code)
    };
    let (closed, k) = plan("deny");
    for rev in ["1", "9"] {
        let error = refused(&closed, rev, "withheld");
        assert_eq!(
            (&error["rule"], &error["refs"], &error["next"]),
            (&json!("KBP-11"), &json!([closed]), &json!([]))
        );
        assert!(!error.to_string().contains(bare(&k)));
    }
    // 人が変更案だけを緩めても、対象の知識は示さない
    let args = [&[&*closed, "--ai", "allow"][..], &PERSON].concat();
    person.ok("visibility", &args, None);
    let error = refused(&closed, "2", "withheld");
    assert!(!error.to_string().contains(bare(&k)));

    let (open, k) = plan("allow,codex=deny");
    refused(&open, "9", "conflict");
    let error = refused(&open, "1", "needs_person");
    assert_eq!(
        (&error["rule"], &error["refs"], &error["next"]),
        (&json!("KBP-7"), &json!([k]), &json!(["inbox"]))
    );
    assert_eq!(accept(&place, &open, "1")["ok"], true);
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

/// 伏せて、返事と、作った変更案を返す。作らなければ `None`
fn hide(own: &Caller, known: &str, args: &[&str]) -> (Value, Option<String>) {
    let done = own.ok("visibility", &[&[known], args].concat(), None);
    let items = done["data"]["items"].as_array().unwrap().iter();
    let mut made = items.filter(|own| own["made"] == true);
    let made = made.next().map(|own| own["ref"].as_str().unwrap().into());
    let told = done["warnings"].to_string().contains("restore_proposed");
    assert_eq!(told, made.is_some(), "{done}");
    (done, made)
}

/// KBP-7。「元に戻す」変更案は、伏せたエージェントも、ほかのエージェントも、採用、差し戻し、却下、直し、取り下げのどれも
/// できない。人が却下すれば伏せたまま、採用すれば戻る。知識が先に改訂されていれば、人が直して採用する
#[test]
fn kbp_7_only_a_person_answers_whether_to_restore() {
    let place = place();
    let person = place.with(&[]);
    let hider = agent(&place, OTHER);
    let k = version(&place, None, "元", Impact::High);
    let codex = except("allow", &[("codex", "deny")]);
    let (_, plan) = hide(&hider, &k, &["--ai", "allow,codex=deny"]);
    let plan = plan.unwrap();
    let judge = [&*plan, "--expect", "1", "--reason", "不要"];
    let fix = json!({"action": "scope", "target": k, "reason": "狭める", "external": "public"})
        .to_string();
    for who in [&hider, &agent(&place, AGENT)] {
        who.refused("proposal accept", &judge[..3], None, "needs_person");
        let error = who.refused("proposal return", &judge, None, "needs_person");
        assert_eq!(error["next"], json!(["inbox"]));
        who.refused("proposal reject", &judge, None, "needs_person");
        who.refused("proposal revise", &[&plan], Some(&fix), "needs_person");
        who.refused("proposal withdraw", &[&plan], None, "blocked");
    }
    person.refused(
        "proposal withdraw",
        &[&[&*plan][..], &PERSON].concat(),
        None,
        "blocked",
    );
    person.ok("proposal reject", &[&judge[..], &PERSON].concat(), None);
    assert_eq!(values(&place, &k).0, codex);

    // 重ねて伏せると、新しく不可になった分だけを尋ねる
    let (_, first) = hide(&hider, &k, &["--ai", "allow,agy=deny"]);
    let (_, second) = hide(&hider, &k, &["--ai", "allow,gpt-5=deny"]);
    assert_eq!(accept(&place, &first.unwrap(), "2")["ok"], true);
    assert_eq!(
        values(&place, &k).0,
        except("allow", &[("codex", "deny"), ("gpt-5", "deny")])
    );
    let next = propose(&hider, "revise", "次", json!({"target": k, "impact": "大"}));
    person.ok(
        "proposal accept",
        &[&[&*next, "--expect", "1"][..], &PERSON].concat(),
        None,
    );
    let second = second.unwrap();
    assert_eq!(
        accept(&place, &second, "1")["error"]["next"],
        json!(["proposal revise"])
    );
    let k = k.replace("@1", "@2");
    let fix = json!({"action": "scope", "target": k, "reason": "戻す", "ai": codex}).to_string();
    person.ok(
        "proposal revise",
        &[&[&*second][..], &PERSON].concat(),
        Some(&fix),
    );
    let inbox = person.ok("inbox", &PERSON, None)["data"]["items"].take();
    assert_eq!(
        (inbox.as_array().unwrap().len(), &inbox[0]["why"]),
        (1, &json!("hidden_high_impact"))
    );
    assert_eq!(accept(&place, &second.replace("@1", "@2"), "2")["ok"], true);
    assert_eq!(values(&place, &k).0, codex);
}

/// 元から伝わった知識には `scope` の印が付く。影響が「大」なら、きっかけと理由を書いて尋ね、値は、きっかけのすべてに合わせる
#[test]
fn a_denial_from_a_source_marks_and_asks() {
    let place = place();
    let (own, other) = (agent(&place, AGENT), agent(&place, OTHER));
    let entries = [(); 5].map(|()| {
        let made = own.ok("capture", &["--body", "話"], None);
        made["data"]["items"][0]["ref"].as_str().unwrap().to_owned()
    });
    let known = |impact: &str| {
        let new = json!({"impact": impact, "basis": entries});
        let plan = propose(&own, "new", impact, new);
        let done = other.ok("proposal accept", &[&plan, "--expect", "1"], None);
        done["data"]["items"][1]["ref"].as_str().unwrap().to_owned()
    };
    let [high, low] = ["大", "通常"].map(known);
    // 一つの資料だけが agy に送れず、知識は人が緩めてある
    own.ok("visibility", &[&entries[4], "--ai", "allow,agy=deny"], None);
    world::loosen(&place, &high);
    let all: Vec<&str> = entries.iter().map(|own| &**own).collect();
    let args = [
        &all[1..],
        &["--ai", "allow,codex=deny", "--reason", "外の話"],
    ]
    .concat();
    let (done, plan) = hide(&own, all[0], &args);
    let plan = plan.unwrap();
    let shown = own.ok("proposal show", &[&plan], None)["data"].take();
    let wanted = format!(
        "元にした {}、ほか2件 が厳しくなった。理由：外の話",
        all[..3].join("、")
    );
    assert_eq!(
        (&shown["reason"], &shown["why"]),
        (&json!(wanted), &json!("hidden_high_impact"))
    );
    assert_eq!(
        shown["ai"],
        except("allow", &[("agy", "deny"), ("codex", "deny")])
    );
    let change = json!([{"field": "ai", "before": except("allow", &[("codex", "deny")]), "after": except("allow", &[])}]);
    assert_eq!(shown["changes"], change);
    assert_eq!(
        done["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|own| own["made"] == true)
            .count(),
        1
    );
    for k in [&high, &low] {
        let shown = own.ok("show", &[k], None)["data"]["items"][0]["detail"].take();
        assert_eq!(
            (&shown["marks"], &shown["mark_notes"][0]["reason"]),
            (&json!(["scope"]), &Value::Null)
        );
    }
}

/// 尋ねないのは、人が本人として直に伏せたとき、`external` だけのとき、影響が「通常」のとき、今の版でないとき。読む相手に
/// 送れなかった知識のことは、件数だけにする
#[test]
fn whether_to_ask_depends_on_who_and_what_was_hidden() {
    let place = place();
    let (own, person) = (agent(&place, AGENT), place.with(&[]));
    let high = |mark: &str| version(&place, None, mark, Impact::High);
    let deny = |more: &[&'static str]| [&["--ai", "allow,codex=deny"][..], more].concat();
    let plain = ["--as", ADMIN, "--for", "ai:claude"];
    let old = high("元");
    let new = version(&place, Some(&old), "次", Impact::High);
    let normal = version(&place, None, "元", Impact::Normal);
    for (who, known, args, asks) in [
        (&person, high("甲"), deny(&PERSON), false),
        (&person, high("乙"), deny(&plain), true),
        (&own, high("丙"), vec!["--external", "none"], false),
        (&own, normal, deny(&[]), false),
        (&own, new, deny(&[]), true),
        // もう不可なので、伝わる先はない
        (&own, old, deny(&[]), false),
    ] {
        assert_eq!(
            hide(who, &known, &args).1.is_some(),
            asks,
            "{known} {args:?}"
        );
    }

    let made = own.ok("capture", &["--body", "話"], None);
    let entry = made["data"]["items"][0]["ref"].as_str().unwrap();
    let plan = propose(&own, "new", "隠", json!({"impact": "大", "basis": [entry]}));
    let done = agent(&place, OTHER).ok("proposal accept", &[&plan, "--expect", "1"], None);
    let k = done["data"]["items"][1]["ref"].as_str().unwrap();
    hide(&own, k, &["--ai", "allow,codex=deny"]);
    // codex には、知識も、それを元に戻す変更案も、件数だけになる。人が元を伏せても、伝わった知識では尋ねる
    let codex = own.clone().set("KBP_FOR", "ai:codex");
    let (done, plan) = hide(&codex, entry, &["--ai", "allow,agy=deny"]);
    assert_eq!(
        (plan, done["warnings"].to_string().contains(k)),
        (None, false)
    );
    assert_eq!(done["more"]["withheld"], 3);
    assert!(!done.to_string().contains(bare(k)));
    let args = [&["--ai", "allow,gpt-5=deny"][..], &PERSON].concat();
    assert!(hide(&person, entry, &args).1.is_some());
}
