//! 代理の記録を、本人が確かめる操作。条件の一つずつは `kbp-rules`、無作為の列、値、途中の停止、控えから戻した後は `kbp-store` の
//! 試験で確かめる。

mod common;

use std::collections::BTreeSet;
use std::thread;
use std::time::Duration;

use common::example::{example, replaced, same, same_with_file, write_ai_file};
use common::world::{self, ADMIN, AGENT, OTHER, add, deny_codex, plan, propose, prove, version};
use common::{Caller, OWNER, Place, at_once};
use kbp_rules::knowledge::{Impact, Proof};
use kbp_rules::objects::Obj;
use regex::Regex;
use serde_json::{Value, json};

const REPORT: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCVF";
const TURN: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=9";
const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];
const PROXY: [&str; 4] = [
    "--decided-by",
    ADMIN,
    "--source",
    "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=10",
];

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    for own in [REPORT, TURN] {
        world::read_from_peer(&place, own, None);
    }
    place
}

fn agent<'a>(place: &'a Place, who: &str, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", who), ("KBP_FOR", reader)])
}

fn known(place: &Place, mark: &str) -> String {
    version(place, None, mark, Impact::Normal)
}

fn bare(own: &str) -> String {
    own.split(['/', '@']).nth(1).unwrap().into()
}

/// 変わった対象の、参照、状態、更新番号
fn items(reply: &Value) -> Vec<(String, String, u64)> {
    let text = |own: &Value| own.as_str().unwrap().to_owned();
    let all = reply["data"]["items"].as_array().unwrap().iter();
    all.map(|own| {
        (
            text(&own["ref"]),
            text(&own["state"]),
            own["rev"].as_u64().unwrap(),
        )
    })
    .collect()
}

/// `own` が、利用者の判断として採用する
fn record(own: &Caller, plan: &str) -> Vec<(String, String, u64)> {
    items(&own.ok(
        "proposal accept",
        &[&[plan, "--expect", "1"], &PROXY[..]].concat(),
        None,
    ))
}

fn decisions(own: &Caller, plan: &str) -> Vec<Value> {
    let got = own.ok("proposal show", &[plan], None);
    got["data"]["decisions"].as_array().unwrap().clone()
}

/// 最後の判断の番号
fn number(own: &Caller, plan: &str) -> String {
    decisions(own, plan).pop().unwrap()["record"]
        .as_str()
        .unwrap()
        .into()
}

fn asked(records: &[&str], action: &str) -> String {
    let one = |own: &&str| json!({"record": own, "action": action, "reason": "まだ決めていない"});
    json!({"items": records.iter().map(one).collect::<Vec<_>>()}).to_string()
}

/// 本人が、最後の判断を取り消す。知らせの文も返す
fn cancel(place: &Place, plan: &str) -> (Value, String) {
    let own = agent(place, AGENT, "ai:claude");
    let input = asked(&[&number(&own, plan)], "cancel");
    let got = place.with(&[]).ok("review", &PERSON, Some(&input));
    let told = got["warnings"].as_array().unwrap().iter();
    let told = told.map(|own| {
        assert_eq!(own["code"], "not_restored");
        own["message"].as_str().unwrap().to_owned()
    });
    let told = told.collect::<Vec<_>>().join(" ");
    (got, told)
}

fn show(own: &Caller, known: &str) -> Value {
    own.ok("show", &[known], None)["data"]["items"][0].clone()
}

/// 約束の例。版と更新番号は、例と同じになるように作る
#[test]
fn reviews_match_the_examples() {
    let place = place();
    let author = agent(&place, AGENT, "ai:claude");
    let k = known(&place, "撮影日");
    for role in [Proof::Origin, Proof::Case, Proof::Support, Proof::Applied] {
        prove(&place, &k, &[(REPORT, role, "", None)]);
    }
    let more = json!({"target": k, "summary": "加えた要点"});
    let made = propose(&author, "revise", "撮影日", more);
    record(&author, &made);
    let copy = Place::new();
    common::copy_folder(&place.dir, &copy.dir);
    let record_id = number(&author, &made);
    let run = |place: &Place, name: &str| {
        let ids = [
            ("01QAP89A800HNWAYHQNJND7EWF", &*record_id),
            ("01QAP85N20EQQAQWJ11MN8KJYA", &*bare(&made)),
            ("01QAP6EQ80VG2FJF7161CT8TCR", &*bare(&k)),
        ];
        let mut own = example(name);
        let text = own.to_string();
        let ids: Vec<_> = ids.into_iter().filter(|own| text.contains(own.0)).collect();
        own = replaced(&own, &ids);
        match own["ai_file"].is_null() {
            true => same(&place.with(&[]), &own),
            false => same_with_file(&place.with(&[]), &own),
        }
    };
    run(&place, "review.agent");
    run(&place, "review.by-proxy");
    let done = run(&place, "review.confirm");
    assert_eq!(run(&place, "review.confirm"), done);
    assert_eq!(decisions(&author, &made)[0]["proxy"], "confirmed");
    run(&copy, "review.cancel");

    // 採用の後に、別の改訂がある。知識の更新番号も、例と同じになる
    let k = known(&place, "取り込み");
    let made = propose(
        &author,
        "revise",
        "取り込み",
        json!({"target": k, "summary": "加えた要点"}),
    );
    record(&author, &made);
    let next = version(&place, Some(&k.replace("@1", "@2")), "次", Impact::Normal);
    for role in [Proof::Origin, Proof::Case] {
        prove(&place, &next, &[(REPORT, role, "", None)]);
    }
    let ids = [
        ("01QAP7TNG0YGJC8JVPM93RFFQ6", &*number(&author, &made)),
        ("01QAP7Q0A09TJSZCGEGEAHZ85D", &*bare(&made)),
        ("01QAP63QP0RW8FGP0885WWP7PX", &*bare(&k)),
    ];
    let done = same(
        &place.with(&[]),
        &replaced(&example("review.cancel-later"), &ids),
    );
    let note = show(&author, &next)["detail"]["mark_notes"][0].take();
    let why = note["reason"].as_str().unwrap();
    assert!(
        why.contains("改訂されている") && why.ends_with("続け方は決めていない"),
        "{why}"
    );
    assert_eq!(
        (&note["kind"], &note["by"]),
        (&json!("manual"), &json!(ADMIN))
    );
    let told = done["warnings"][0]["message"].as_str().unwrap();
    assert!(told.ends_with("見直しの印を付けた"), "{told}");

    // 会話から作り、画面で取り消した。似た知識が出ないように、別の領域で行う
    let place = self::place();
    let author = agent(&place, AGENT, "ai:claude");
    let title = "一覧の色分けは、三つまでにする";
    let more = json!({
        "title": title, "about": "四つ以上では、見分けにくい", "reason": "一覧で取り違えたため", "basis": [TURN],
        "evidence": [{"ref": TURN, "role": "由来", "depth": "原文と照合", "excerpt": "四色では、二つを取り違えた。"}],
    });
    let new = propose(&author, "new", "色", more);
    let made = record(&author, &new)[1].0.clone();
    let reason = "まだ決めていない。ほかの人にも見てもらう";
    let input =
        json!({"items": [{"record": number(&author, &new), "action": "cancel", "reason": reason}]});
    let args = [&PERSON[..], &["--channel", "screen"]].concat();
    let done = place
        .with(&[])
        .ok("review", &args, Some(&input.to_string()));
    assert_eq!(items(&done)[1], (made, "retired".into(), 2));
    let ids = [("01QAP7FNY006WFRZ7X27VEE3JM", &*bare(&new))];
    same_with_file(
        &place.with(&[]),
        &replaced(&example("proposal-show.withdrawn"), &ids),
    );
}

/// KBP-32。種類ごとに、採用して取り消すと、知識の中身、有効性、置き換え先、根拠の件数、関係が、採用の前と同じになる。更新番号は
/// 進む。`changes` に出す変化も1件残り、送り直しには同じ返事を返す
#[test]
fn kbp_32_a_cancelled_adoption_leaves_nothing() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let [k, near, old] = ["元", "隣", "前"].map(|mark| known(&place, mark));
    prove(&place, &k, &[(REPORT, Proof::Case, "抜粋", Some("補足"))]);
    let entry = own.ok("capture", &["--body", "気づき"], None);
    let entry = items(&entry)[0].0.clone();
    let mut held = String::new();
    world::adopt(&place, |now, _| {
        let own = now.knowledge(Obj::parse(&k).unwrap().id())?.unwrap();
        held = own.evidence[0].0.to_string();
        Ok(vec![])
    });
    let look = || {
        let all = [&k, &near, &old, &entry].map(|own| own.split('@').next().unwrap());
        let mut all = own.ok("show", &all, None)["data"]["items"].take();
        for own in all.as_array_mut().unwrap() {
            for name in ["rev", "version", "current_version", "updated_at"] {
                own[name] = Value::Null;
            }
            // 採用で付いた印は、残す
            for name in ["marks", "mark_notes"] {
                own["detail"][name] = Value::Null;
            }
        }
        // 根拠の、役割と抜粋の大きさ。変更案の行は、取り消しても残る
        let mut links = own.ok("links", &[REPORT], None)["data"]["results"][0]["items"].take();
        let ours = |own: &Value| own["ref"].as_str().unwrap().starts_with("kbp:knowledge/");
        links.as_array_mut().unwrap().retain(ours);
        let version = Regex::new("@[0-9]+").unwrap();
        version
            .replace_all(&format!("{all}{links}"), "@N")
            .into_owned()
    };
    let before = look();
    let proof = |to: &str| json!([{"ref": to, "role": "反例", "depth": "要約だけ"}]);
    let ties = json!({
        "target": k, "body": "書き直した本文", "basis": [entry], "evidence": proof(REPORT),
        "cancel_evidence": [{"id": held, "reason": "誤り"}], "relations": [{"kind": "矛盾", "ref": near}],
    });
    let link = json!({"target": k, "evidence": proof(&entry)});
    let new = json!({"replaces": [old, near], "basis": [entry]});
    let person = place.with(&[]);
    for (action, more, count) in [
        ("retire", json!({"target": near, "replaced_by": old}), 2),
        ("link", link, 3),
        ("new", new, 5),
        // 版が進むので、終わりに試す
        ("revise", ties, 3),
    ] {
        let made = propose(&own, action, "元", more);
        record(&own, &made);
        assert_ne!(look(), before, "{action}");
        let input = asked(&[&number(&own, &made)], "cancel");
        let dry = [&PERSON[..], &["--dry-run"]].concat();
        let was = look();
        person.ok("review", &dry, Some(&input));
        assert_eq!(look(), was, "{action}");
        let op =
            kbp_rules::ids::Ulid::from_bits(u128::from(action.as_bytes()[2]) << 70).to_string();
        let args = [&PERSON[..], &["--op", &op]].concat();
        let done = person.ok("review", &args, Some(&input));
        assert_eq!(
            (items(&done).len(), &done["warnings"]),
            (count, &json!([])),
            "{action}"
        );
        assert_eq!(items(&done)[0], (made.clone(), "returned".into(), 3));
        assert_eq!(look(), before, "{action}");
        assert_eq!(person.ok("review", &args, Some(&input)), done);
        let error = person.refused("review", &PERSON, Some(&input), "blocked");
        assert_eq!(error["rule"], "KBP-31");
        // 差し戻しと同じに、直した版が出せる
        let told = decisions(&own, &made).remove(0);
        assert_eq!(
            (&told["proxy"], &told["withdrawn"]["op"]),
            (&json!("rejected"), &json!(op))
        );
    }
    let got = show(&own, &k.replace("@1", "@3"));
    assert_eq!((&got["version"], &got["status"]), (&json!(3), &json!("ok")));
    assert_eq!(got["detail"]["marks"], json!(["counter", "conflict"]));
}

/// KBP-16、32。戻せなければ、何が変わっていたかを知らせ、ほかの採用の変更を残す。ほかの採用も取り消せば、`restored_from` は、実際に
/// 中身を写した版になる
#[test]
fn kbp_32_what_changed_since_is_told() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let other = agent(&place, OTHER, "ai:claude");
    let accept = |plan: &str| drop(other.ok("proposal accept", &[plan, "--expect", "1"], None));
    let [k, near] = ["元", "隣"].map(|mark| known(&place, mark));
    let revise = |target: &str, body: &str| {
        propose(
            &own,
            "revise",
            "元",
            json!({"target": target, "body": format!("{body}の、長い新しい本文")}),
        )
    };
    let one = revise(&k, "一つ目");
    record(&own, &one);
    let two = revise(&k.replace("@1", "@2"), "二つ目");
    record(&own, &two);
    let three = revise(&k.replace("@1", "@3"), "三つ目");
    accept(&three);
    let body = || show(&own, &k.replace("@1", ""))["detail"]["body"].clone();
    let last = body();
    let (_, told) = cancel(&place, &two);
    assert!(
        told.contains("戻していない") && told.contains("改訂されている"),
        "{told}"
    );
    assert_eq!(body(), last);
    assert_eq!(
        show(&own, &k.replace("@1", ""))["detail"]["marks"],
        json!(["manual"])
    );
    // 改訂が代理だけなら、新しい方から取り消せる
    let k = known(&place, "別");
    let made = [1, 2].map(|at| {
        let target = k.replace("@1", &format!("@{at}"));
        let made = revise(&target, &format!("{at}つ目"));
        record(&own, &made);
        made
    });
    for (plan, from) in [(&made[1], 2), (&made[0], 1)] {
        let (got, told) = cancel(&place, plan);
        assert_eq!(told, "");
        let from = k.replace("@1", &format!("@{from}"));
        assert_eq!(got["data"]["items"][1]["restored_from"], json!(from));
    }
    assert_eq!(body(), last);

    // 外した前提を戻すと、後から採用された前提と循環する
    let tie = |of: &str, name: &str, own_: Value| {
        propose(&own, "link", "", json!({"target": of, name: own_}))
    };
    let next = known(&place, "次");
    let premise = |to: &str| json!([{"kind": "前提", "ref": to}]);
    accept(&tie(&next, "relations", premise(&near)));
    let mut held = String::new();
    world::adopt(&place, |now, _| {
        held = now
            .knowledge(Obj::parse(&next).unwrap().id())?
            .unwrap()
            .relations[0]
            .0
            .to_string();
        Ok(vec![])
    });
    let cut = tie(&next, "remove_relations", json!([held]));
    record(&own, &cut);
    let back = tie(&near, "relations", premise(&next));
    record(&own, &back);
    let (_, told) = cancel(&place, &cut);
    assert!(told.contains("循環"), "{told}");
    assert_eq!(show(&own, &next)["detail"]["relations"], json!([]));
    assert_eq!(cancel(&place, &back).1, "");
}

/// 統合で写された根拠は、残ったことを知らせる。同じ参照と役割でも、統合した案が自分で挙げたものと、後から別の人が足したものは、
/// 写したものとみなさない
#[test]
fn a_copy_left_in_a_merged_knowledge_is_told() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let other = agent(&place, OTHER, "ai:claude");
    let proof = json!([{"ref": REPORT, "role": "事例", "depth": "要約だけ", "note": "補足"}]);
    for how in ["写した", "案が挙げた", "後から足した"] {
        let old = known(&place, "前");
        let link = propose(&own, "link", "", json!({"target": old, "evidence": proof}));
        if how == "後から足した" {
            // 統合したときには、まだない
            let more = json!({"replaces": [old]});
            let merge = propose(&own, "new", "統合", more);
            let made = other.ok("proposal accept", &[&*merge, "--expect", "1"], None);
            let made = items(&made)[1].0.clone();
            record(&own, &link);
            let args = [
                &*made, "--ref", REPORT, "--role", "case", "--depth", "summary",
            ];
            other.ok("evidence add", &args, None);
            let (_, told) = cancel(&place, &link);
            assert_eq!(told, "", "{how}");
            assert_eq!(
                show(&own, &made)["detail"]["evidence_counts"],
                json!({"case": 1})
            );
            continue;
        }
        record(&own, &link);
        let mut more = json!({"replaces": [old]});
        if how == "案が挙げた" {
            more["evidence"] = proof.clone();
        }
        let merge = propose(&own, "new", "統合", more);
        let made = other.ok("proposal accept", &[&*merge, "--expect", "1"], None);
        let made = items(&made)[1].0.clone();
        let (got, told) = cancel(&place, &link);
        assert_eq!(items(&got)[0].1, "returned");
        let copied = how == "写した";
        assert_eq!(told.contains("写し"), copied, "{how}: {told}");
        if copied {
            assert_eq!(got["warnings"][0]["ref"], json!(made));
            assert_eq!(show(&own, &made)["detail"]["marks"], json!(["manual"]));
        }
        // どれも、統合した先の根拠は消さない
        assert_eq!(
            show(&own, &made)["detail"]["evidence_counts"],
            json!({"case": 1})
        );
        assert_eq!(show(&own, &old)["detail"]["evidence_counts"], json!({}));
    }
}

/// KBP-7、31、34、37。本人だけが行う操作は、代わりには記録できない。自分を書いても同じ。判断を伴わない操作には、判断した人を付けられない
#[test]
fn kbp_7_what_only_the_person_does_is_never_done_for_them() {
    let place = place();
    let k = known(&place, "元");
    deny_codex(&place, ADMIN, &k);
    let own = agent(&place, AGENT, "ai:claude");
    let made = own.ok("capture", &["--body", "話", "--ai", "deny"], None);
    let entry = made["data"]["items"][0]["ref"].as_str().unwrap();
    let new = place.path("新しい");
    let tool = json!({"class": "tool", "title": "道具", "summary": "用途", "place": "tool",
                      "ai": {"all": "deny", "except": {}}});
    let tool = own.ok("source add", &[], Some(&tool.to_string()));
    let tool = tool["data"]["items"][0]["ref"].as_str().unwrap();
    #[rustfmt::skip]
    let revised = [tool, "--class", "tool", "--title", "道具", "--summary", "用途", "--place", "t"];
    let loose = [&revised[..], &["--ai", "allow"]].concat();
    let confirm = asked(&["01QAP89A800HNWAYHQNJND7EWF"], "confirm");
    let decided = json!({"decided_by": ADMIN}).to_string();
    let none = Value::Null;
    #[rustfmt::skip]
    let cases = [
        ("review", vec![], Some(&*confirm), "needs_person", json!("KBP-31")),
        ("export", vec!["--to", &new], None, "needs_person", json!("KBP-37")),
        ("backup create", vec!["--to", &new], None, "needs_person", json!("KBP-37")),
        ("backup create", vec![], None, "invalid_input", none.clone()),
        ("backup restore", vec!["--place", &new], None, "needs_person", json!("KBP-34")),
        ("actor add", vec!["--actor", OTHER], None, "needs_person", none.clone()),
        ("actor link", vec!["--name", "甲", "--actor", OTHER], None, "needs_person", none.clone()),
        ("actor automation", vec!["--actor", OTHER], None, "needs_person", none.clone()),
        ("init", vec!["--admin-name", "甲"], None, "needs_person", none.clone()),
        ("visibility", vec![&k, "--ai", "allow"], None, "needs_person", json!("KBP-7")),
        ("visibility", vec![&k, "--ai", "deny"], None, "invalid_input", none.clone()),
        ("visibility", vec![&k, "--ai", "allow,codex=deny"], None, "invalid_input", none.clone()),
        ("source version", loose, None, "needs_person", json!("KBP-7")),
        ("source version", revised.into(), None, "invalid_input", none.clone()),
        ("capture", vec!["--body", "話"], None, "invalid_input", none.clone()),
        ("evidence add", vec![&k, "--ref", REPORT], None, "invalid_input", none.clone()),
        ("mark add", vec![&k, "--reason", "訳"], None, "invalid_input", none.clone()),
        ("redact", vec!["--target", &k, "--reason", "訳"], None, "needs_person", json!("KBP-2")),
        ("archive add", vec!["--place", &new, "--ai", "deny"], None, "needs_person", none.clone()),
        ("collection add", vec![], None, "needs_person", none.clone()),
        ("collection edit", vec!["甲"], None, "needs_person", none.clone()),
        ("collection remove", vec!["甲"], None, "needs_person", none.clone()),
        ("collection freeze", vec!["甲"], None, "needs_person", none.clone()),
    ];
    let person = place.with(&[]);
    for (op, args, input, code, rule) in cases {
        for (caller, who) in [(&own, &[][..]), (&person, &PERSON)] {
            let args = [&args[..], who, &PROXY].concat();
            let error = caller.refused(op, &args, input, code);
            assert_eq!(error["rule"], rule, "{op} {args:?}");
            if op == "review" {
                let rest = ["refs", "missing", "next"].map(|name| error[name].clone());
                assert_eq!(rest, [json!([]), json!([]), json!([])]);
            }
        }
    }
    // 知識のほかも、`--input` で渡したときも、同じ
    let loosen = [&[entry, "--ai", "allow"][..], &PERSON].concat();
    person.refused("visibility", &loosen, Some(&decided), "needs_person");
    person.refused("export", &PERSON, Some(&decided), "needs_person");
    person.ok("visibility", &loosen, None);
    assert!(!place.dir.join("新しい").exists());
}

/// 変更の操作の名前。操作の一覧（`--help`）のうち、`--op` を受けるもの
fn changing(place: &Place) -> BTreeSet<String> {
    let whole = place.run(&["--help"]).stdout;
    let named = whole.lines().filter_map(|own| own.strip_prefix("  kbp "));
    let named = named.map(|own| own.split([' ', '<', '[']).take(2).collect::<Vec<_>>());
    let named = named.map(|own| own.join(" ").trim().to_owned());
    let help = |own: &str| place.run(&own.split(' ').chain(["--help"]).collect::<Vec<_>>());
    named
        .filter(|own| help(own).stdout.contains("  --op "))
        .collect()
}

/// KBP-7、19、31、35、37。`KBP_FOR` が `human` のほかなら、人を渡した変更は、`--for ai` で狭めても、`--dry-run` でも、送り直しでも、
/// すべて断る。変更の操作を足したら、ここにも足す
#[test]
fn kbp_35_no_change_is_made_as_a_person_from_an_agent() {
    let place = place();
    let (person, k) = (place.with(&[]), known(&place, "元"));
    let first = |done: Value| done["data"]["items"][0]["ref"].as_str().unwrap().to_owned();
    #[rustfmt::skip]
    let sent = ["--body", "話", "--as", ADMIN, "--op", "01QAP8QZ00YYPN7BZNJT28ZW04"];
    let entry = first(person.ok("capture", &sent, None));
    let kept = person.ok("backup create", &PERSON, None);
    let kept = kept["data"]["backup"]["id"].as_str().unwrap();
    let new = place.path("新しい");
    #[rustfmt::skip]
    let tool = ["--class", "tool", "--title", "道具", "--summary", "用途", "--place", "tool"];
    let source = first(person.ok("source add", &[&tool[..], &PERSON].concat(), None));
    let loose = [&[&*source], &tool[..], &["--external", "public"]].concat();
    let confirm = asked(&["01QAP89A800HNWAYHQNJND7EWF"], "confirm");
    let plan = plan("new", "案", json!({}));
    let (p, plan) = (add(&person, &PERSON, &plan), plan.to_string());
    let judge = vec![&*p, "--expect", "1", "--reason", "訳"];
    let marked = vec![&*k, "--reason", "訳"];
    #[rustfmt::skip]
    let cases = [
        ("init", vec!["--admin-name", "甲"]), ("actor add", vec!["--actor", OTHER]),
        ("actor link", vec!["--name", "甲", "--actor", OTHER]),
        ("actor automation", vec!["--actor", OTHER]),
        ("archive add", vec!["--place", &new, "--ai", "deny"]),
        ("backup create", vec![]), ("backup restore", vec!["--backup", kept]),
        ("capture", sent[..2].to_vec()), ("collection freeze", vec!["甲"]),
        ("collection add", vec!["--name", "甲", "--place", &new, "--ai", "deny"]),
        ("collection edit", vec!["甲", "--ai", "allow"]),
        ("collection remove", vec!["甲"]), ("entry drop", vec![&entry, "--reason", "訳"]),
        ("evidence add", vec![&k, "--ref", &entry, "--role", "由来", "--depth", "未照合"]),
        ("example add", vec![&k, "--show", "話"]), ("export", vec!["--to", &new]),
        ("mark add", marked.clone()), ("mark clear", marked),
        ("proposal accept", judge[..3].to_vec()), ("proposal add", vec![]),
        ("proposal reject", judge.clone()), ("proposal return", judge),
        ("proposal revise", vec![&p]), ("proposal withdraw", vec![&p]),
        ("redact", vec!["--target", &k, "--reason", "訳"]), ("review", vec![]),
        ("source add", tool.to_vec()), ("source version", loose.clone()),
        ("visibility", vec![&entry, "--ai", "deny"]),
    ];
    assert_eq!(
        changing(&place),
        cases.iter().map(|own| own.0.into()).collect()
    );
    for (reader, more) in [
        ("ai:claude", &[][..]),
        ("ai:claude", &["--for", "ai"]),
        ("ai", &["--dry-run"]),
        ("index", &[]),
        ("index", &["--for", "ai"]),
    ] {
        let own = place.with(&[("KBP_FOR", reader)]);
        for (op, args) in &cases {
            if *op == "init" && more == ["--dry-run"] {
                continue;
            }
            let input = match *op {
                "review" => Some(&*confirm),
                "proposal add" | "proposal revise" => Some(&*plan),
                _ => None,
            };
            let args = [&args[..], &PERSON[..2], more].concat();
            own.refused(op, &args, input, "needs_person");
        }
        own.refused("capture", &sent, None, "needs_person");
        // 読む操作は変えない。`index` で読めるのは、自動処理だけ
        let read = own.call("show", &[&k, "--as", ADMIN], None);
        assert_eq!(read["ok"], reader != "index", "{read}");
    }
    // 環境変数がなければ、引数で `ai` にしても、本人の端末とみなす
    let args = [&loose[..], &PERSON[..2], &["--for", "ai"]].concat();
    person.ok("source version", &args, None);
}

/// KBP-31。確かめられるのは、本人だけ。一つでも断れば、どれも行わない。本人が決めた判断は、確かめる記録ではない
#[test]
fn kbp_31_only_the_person_named_can_review() {
    let place = Place::new();
    place.init();
    let owner = format!("name:{OWNER}");
    let owner = ["--as", &*owner, "--for", "human"];
    let own = place.with(&[]);
    for (name, kind) in [("甲", "agent"), ("ほかの人", "person")] {
        own.ok(
            "actor add",
            &[&owner[..], &["--name", name, "--kind", kind]].concat(),
            None,
        );
    }
    let agent = place.with(&[("KBP_ACTOR", "name:甲"), ("KBP_FOR", "ai:claude")]);
    let proxy = [&["--decided-by", owner[1]], &PROXY[2..]].concat();
    let made = [(); 3].map(|()| add(&agent, &[], &plan("new", "案", json!({}))));
    for own in &made[..2] {
        agent.ok(
            "proposal accept",
            &[&[&**own, "--expect", "1"], &proxy[..]].concat(),
            None,
        );
    }
    own.ok(
        "proposal accept",
        &[&[&*made[2], "--expect", "1"], &owner[..]].concat(),
        None,
    );
    let ids = made.each_ref().map(|own| number(&agent, own));
    let [one, two, third] = ids.each_ref().map(|own| &**own);
    let both = asked(&[one, two], "confirm");
    let theirs = ["--as", "name:ほかの人", "--for", "human"];
    for (caller, args, code) in [
        (&agent, &[][..], "needs_person"),
        // ほかの人。`--for human` がなければ、本人でも同じに断る
        (&own, &theirs[..], "not_permitted"),
        (&own, &theirs[..2], "needs_person"),
        (&own, &owner[..2], "needs_person"),
    ] {
        let error = caller.refused("review", args, Some(&both), code);
        assert_eq!(error["rule"], "KBP-31");
    }
    let run = |input: &str, code: &str| own.refused("review", &owner, Some(input), code);
    let none = "01QAP8QZ00YYPN7BZNJT28ZW04";
    run(&asked(&[one, none], "confirm"), "not_found");
    run(&asked(&[one, third], "confirm"), "not_found");
    run(&asked(&[one, one], "confirm"), "invalid_input");
    run(&asked(&[one; 51], "confirm"), "invalid_input");
    let mute = json!({"items": [{"record": one, "action": "cancel"}]}).to_string();
    let error = run(&mute, "invalid_input");
    assert_eq!(error["missing"][0]["field"], "reason");
    // 取り消しは、認めるのとも、ほかの取り消しとも、一緒に出せない
    let mixed = json!({"items": [
        {"record": one, "action": "confirm"}, {"record": two, "action": "cancel", "reason": "訳"},
    ]});
    for input in [&asked(&[one, two], "cancel"), &mixed.to_string()] {
        let error = run(input, "invalid_input");
        assert!(error["message"].as_str().unwrap().contains("1件ずつ"));
    }
    for wrong in [
        r#"{}"#,
        r#"{"items": []}"#,
        r#"{"items": [{"record": "x", "action": "confirm"}]}"#,
    ] {
        run(wrong, "invalid_input");
    }
    let extra = json!({"items": [{"record": one, "action": "confirm", "note": "a"}]});
    run(&extra.to_string(), "invalid_input");
    let state = |own: &str| decisions(&agent, own)[0]["proxy"].clone();
    assert_eq!(
        [state(&made[0]), state(&made[1])],
        [json!("unreviewed"), json!("unreviewed")]
    );

    let states =
        |done: &Value| -> Vec<String> { items(done).into_iter().map(|own| own.1).collect() };
    let done = own.ok("review", &owner, Some(&both));
    assert_eq!(states(&done), ["accepted", "accepted"]);
    assert_eq!(
        [state(&made[0]), state(&made[1])],
        [(); 2].map(|()| json!("confirmed"))
    );
}

/// KBP-11。判断した版を送れない相手には、取り消した理由も伏せる。だれが、いつ取り消したかは、中身によらず同じに見える
#[test]
fn kbp_11_a_reason_for_cancelling_is_hidden_with_its_version() {
    let replies = [
        ("目印甲", "目印の訳"),
        ("目印の、長い乙", "目印の、もっと長い訳"),
    ]
    .map(|(mark, why)| {
        let place = place();
        let own = agent(&place, AGENT, "ai:claude");
        let codex = agent(&place, AGENT, "ai:codex");
        let hidden = known(&place, mark);
        deny_codex(&place, ADMIN, &hidden);
        let k = known(&place, "見える");
        let more = json!({"target": k, "body": "送れる、別の長い本文"});
        let first = propose(&own, "revise", "見える", more);
        // 直した版から送れない
        let more = json!({"target": k, "body": mark, "basis": [hidden]});
        let next = plan("revise", "見える", more).to_string();
        own.ok("proposal revise", &[&first], Some(&next));
        let last = first.replace("@1", "@2");
        own.ok(
            "proposal accept",
            &[&[&*last, "--expect", "2"], &PROXY[..]].concat(),
            None,
        );
        let input =
            json!({"items": [{"record": number(&own, &first), "action": "cancel", "reason": why}]});
        place
            .with(&[])
            .ok("review", &PERSON, Some(&input.to_string()));
        let ids = Regex::new("[0-9A-HJKMNP-TV-Z]{26}|2[0-9]{3}-[0-9T:.-]+Z").unwrap();
        let all = ["proposal show", "show"].map(|op| {
            let got = codex.ok(op, &[&first], None);
            let item = got["data"].pointer("/items/0").unwrap_or(&got["data"]);
            assert_eq!(item["hidden"], json!(["decisions.0.withdrawn.reason"]));
            let told = &item.get("detail").unwrap_or(item)["decisions"][0];
            assert_eq!(told["withdrawn"]["reason"], Value::Null);
            assert_eq!(
                (&told["decided_by"], &told["proxy"]),
                (&json!(ADMIN), &json!("rejected"))
            );
            assert!(!got.to_string().contains("目印"), "{got}");
            ids.replace_all(&got.to_string(), "U").into_owned()
        });
        // 送れる相手には、理由が見える。会話の値のファイルにも、その値を書く
        let file = own.clone().set("KBP_AI", "@run/thread-K/ai.jsonl");
        write_ai_file(&file, &[json!({"ai": {"all": "allow", "except": {}}})]);
        assert_eq!(decisions(&file, &first)[0]["withdrawn"]["reason"], why);
        let told = common::example::ai_file(&file);
        assert_eq!(told[1]["ai"]["except"]["codex"], "deny");
        all
    });
    assert_eq!(replies[0], replies[1]);
}

/// KBP-32。代理の採用の取り消しと、同じ知識の改訂の採用が同時に来ても、通った改訂の中身は消えない
#[test]
fn kbp_32_cancelling_and_revising_at_once_keeps_the_adopted_body() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let person = place.with(&[]);
    // 一回目は取り消しを、二回目は改訂の採用を、少し遅らせて、どちらの順も通す
    for round in 1..=2 {
        let later = |late: bool| {
            if late {
                thread::sleep(Duration::from_millis(400));
            }
        };
        let k = known(&place, &format!("目印{round}"));
        let more = |k: &str, body: &str| json!({"target": k, "body": body});
        let first = propose(&own, "revise", "目印", more(&k, "甲の、長く書き直した本文"));
        let args = [&[&*first, "--expect", "1"], &PROXY[..]].concat();
        own.ok("proposal accept", &args, None);
        let next = k.replace("@1", "@2");
        let second = propose(
            &own,
            "revise",
            "目印",
            more(&next, "乙の、長く書き直した本文"),
        );
        let record = asked(&[&number(&own, &first)], "cancel");
        let cancel = || {
            later(round == 1);
            person.call("review", &PERSON, Some(&record))
        };
        let accept = || {
            later(round == 2);
            let args = [&[&*second, "--expect", "1"], &PERSON[..]].concat();
            person.call("proposal accept", &args, None)
        };
        let [cancelled, accepted] = at_once(cancel, accept);
        assert_eq!(cancelled["ok"], true, "{cancelled}");
        let current = k.split('@').next().unwrap();
        let body = person
            .ok("open", &[current, "--level", "3"], None)
            .to_string();
        let kept = accepted["ok"] == true;
        assert_eq!(body.contains("乙の、長く"), kept, "{accepted} {body}");
        assert!(!body.contains("甲の、長く"), "{body}");
    }
}
