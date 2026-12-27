//! 変更案の採否を、実際のコマンドで決める。決める人の細かい決まりは `kbp-rules`、途中の停止は `kbp-store` の試験で
//! 確かめる。
//!
//! `proposal-accept.restore`、`proposal-accept.withheld`、`proposal-accept.proxy-loosen` は `scope.rs`、`proposal-accept.examples*` は
//! `trial.rs` で比べる。流さない約束の例：`proposal-accept.source-unknown`（採用の前に
//! 相手の製品の値を読み直すことが、まだない。値の分からないものは、変更案を出すときに `unsupported` で断る）。
//! `links.thread` は `knowledge.rs` で比べる。

mod common;

use common::example::{example, replaced, same, same_with_file, write_ai_file};
use common::world::{self, ADMIN, AGENT, OTHER, add, deny_codex, plan, propose, prove, version};
use common::{Caller, Place, at_once};
use kbp_rules::knowledge::{Impact, Proof, Relation, cancel_evidence, relate};
use kbp_rules::objects::Obj;
use kbp_rules::visibility::Conversation;
use regex::Regex;
use serde_json::{Value, json};

const REPORT: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCVF";
const DOC: &str = "wmh:doc/01QAP5DRJ0PYFMEZVD8D8HC5AV";
const TURN: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=17";
const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];
/// 利用者が答えたTurn
const ANSWER: &str = "acz:thread/01QAP30VM0P3WHJWZ8S2GTZJ0Y#turn=21";
const PROXY: [&str; 4] = ["--decided-by", ADMIN, "--source", ANSWER];

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    for own in [REPORT, DOC, TURN] {
        world::read_from_peer(&place, own, None);
    }
    place
}

fn agent<'a>(place: &'a Place, who: &str, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", who), ("KBP_FOR", reader)])
}

/// 影響が通常の知識
fn known(place: &Place, mark: &str) -> String {
    version(place, None, mark, Impact::Normal)
}

/// 変わった対象の、参照、状態、更新番号
fn items(reply: &Value) -> Vec<(String, String, u64)> {
    let text = |own: &Value| own.as_str().unwrap().to_owned();
    let all = reply["data"]["items"].as_array().unwrap().iter();
    let rev = |own: &Value| own["rev"].as_u64().unwrap();
    all.map(|own| (text(&own["ref"]), text(&own["state"]), rev(own)))
        .collect()
}

/// 採用が、`code` で断られることを確かめる
fn refused(own: &Caller, plan: &str, code: &str) -> Value {
    own.refused("proposal accept", &[plan, "--expect", "1"], None, code)
}

fn accept(own: &Caller, plan: &str) -> Value {
    own.ok("proposal accept", &[plan, "--expect", "1"], None)
}

fn show(own: &Caller, known: &str) -> Value {
    own.ok("show", &[known], None)["data"]["items"][0].clone()
}

fn next(own: &str) -> String {
    own.replace("@1", "@2")
}

/// 約束の例。案の版、更新番号、知識の版は、例と同じになるように作る
#[test]
fn judgments_match_the_examples() {
    let place = place();
    let author = agent(&place, AGENT, "ai:claude");
    let other = agent(&place, OTHER, "ai:claude");
    let k1 = known(&place, "撮影日");
    let summary = json!({"target": k1, "summary": "短い要点", "exceptions": []});
    let stale = propose(&other, "revise", "撮影日", summary);
    let k1 = version(&place, Some(&k1), "撮影日", Impact::Normal);
    let roles = [Proof::Origin, Proof::Case, Proof::Support, Proof::Applied];
    for role in roles {
        prove(&place, &k1, &[(REPORT, role, "", None)]);
    }
    let k3 = version(&place, None, "元の写真", Impact::High);
    for role in &roles[..2] {
        prove(&place, &k3, &[(REPORT, *role, "", None)]);
    }
    let revise = json!({
        "target": k1, "exceptions": ["撮影日の例外", "回転した写真：回転する前の記録を読む"], "basis": [TURN],
        "evidence": [{"ref": TURN, "role": "由来", "depth": "原文と照合", "excerpt": "場所が違った。"}],
    });
    let [p1, back] = [(); 2].map(|()| propose(&author, "revise", "撮影日", revise.clone()));
    let retire = plan("retire", "", json!({"target": k3}));
    let p2 = add(&other, &[], &retire);
    other.ok("proposal revise", &[&p2], Some(&retire.to_string()));
    let person = place.with(&[]);
    let theirs = add(&person, &PERSON, &plan("new", "人の案", json!({})));

    const P1: &str = "01QAP8B4V0PA7TBGHJ8K8T0XH7";
    const P2: &str = "01QAP8CZE0CQCG8T4KDM7D87J7";
    const K1: &str = "01QAP6EQ80VG2FJF7161CT8TCR";
    const K3: &str = "01QAP5WDA0RTFV0V8ZCQZMGR7F";
    const P4: &str = "01QAP8ET10X1EY15PYQ9FPT0B1";
    const P5: &str = "01QAP8GMM071X6NCQJJY3PNZWS";
    const P6: &str = "01QAP711608Q4501D3AJ2JVEKR";
    let run = |name: &str, ids: &[(&str, &str)]| {
        let id = |own: &'_ str| own.split(['/', '@']).nth(1).unwrap().to_owned();
        let mut own = example(name);
        for (from, to) in ids {
            own = replaced(&own, &[(*from, &id(to))]);
        }
        match own["ai_file"].is_null() {
            true => same(&person, &own),
            false => same_with_file(&person, &own),
        }
    };
    run("proposal-accept.stale", &[(P6, &stale), (K1, &k1)]);
    run("proposal-accept.own", &[(P1, &p1)]);
    run("proposal-return.no-reason", &[(P1, &p1)]);
    run("proposal-return.ok", &[(P1, &back)]);
    run("proposal-reject.persons", &[(P5, &theirs)]);
    run("proposal-reject.ok", &[(P4, &theirs)]);
    run("proposal-accept.conflict", &[(P2, &p2)]);
    run("proposal-accept.proxy-for-agent", &[(P1, &p1)]);
    run("proposal-accept.proxy-no-source", &[(P2, &p2)]);
    // 人が要る訳が、断る文から分かる
    let got = run("proposal-accept.needs-person", &[(P2, &p2), (K3, &k3)]);
    let told = got["error"]["message"].as_str().unwrap();
    assert!(told.contains("影響が「大」") && !told.contains("写真"));
    let done = run("proposal-accept.agent", &[(P1, &p1), (K1, &k1)]);
    // 送り直しには、同じ結果を返す（KBP-5）
    assert_eq!(run("proposal-accept.agent", &[(P1, &p1), (K1, &k1)]), done);
    // 同じ変更案を、代理が採用した領域と、本人が採用した領域
    let copy = Place::new();
    common::copy_folder(&place.dir, &copy.dir);
    let mut own = example("proposal-accept.by-proxy");
    for (from, to) in [(P2, &p2), (K3, &k3)] {
        let to = to.split(['/', '@']).nth(1).unwrap();
        own = replaced(&own, &[(from, to)]);
    }
    let done = same_with_file(&copy.with(&[]), &own);
    assert_eq!(same_with_file(&copy.with(&[]), &own), done);
    run("proposal-accept.person", &[(P2, &p2), (K3, &k3)]);
}

/// KBP-6、7、31。代わりに記録すれば、自分の案でも、人だけが決める変更でも決まる。だれが判断し、だれが、どの発言から記録したか
/// が残り、確かめるまで「未確認」と示される。`--dry-run` では残らず、判断した人を変えた送り直しは断る
#[test]
fn kbp_31_a_proxy_record_tells_who_decided_and_who_recorded() {
    let place = place();
    let author = agent(&place, AGENT, "ai:claude");
    let high = version(&place, None, "大きい", Impact::High);
    let retire = propose(&author, "retire", "", json!({"target": high}));
    let base = [&*retire, "--expect", "1"];
    let error = author.refused("proposal accept", &base, None, "not_permitted");
    assert_eq!(error["rule"], "KBP-6");
    let all = [&base[..], &PROXY].concat();
    let state = || author.ok("resolve", &[&retire], None)["data"]["items"][0]["state"].clone();
    author.ok(
        "proposal accept",
        &[&all[..], &["--dry-run"]].concat(),
        None,
    );
    assert_eq!(state(), "open");
    // 自分を書けば、自分の判断として断る。ほかのエージェント、自動処理、会話、いない名前の判断にはできない
    let thread = ANSWER.split('#').next().unwrap();
    for (own, code) in [
        (AGENT, "not_permitted"),
        (OTHER, "not_permitted"),
        (world::AUTOMATION, "not_permitted"),
        (thread, "not_permitted"),
        ("name:だれか", "not_found"),
        ("だれか", "invalid_input"),
        // WMHに尋ねられず、覚えてもいない
        ("wmh:actor/01QAP8QZ00YYPN7BZNJT28ZW04", "unavailable"),
    ] {
        let args = [&base[..], &["--decided-by", own, "--source", ANSWER]].concat();
        author.refused("proposal accept", &args, None, code);
    }
    // 人は、ほかの人の判断を、代わりに記録しない
    let person = place.with(&[]);
    let theirs = "wmh:actor/01QAP8QZ00YYPN7BZNJT28ZW04";
    let args = [
        &base[..],
        &["--decided-by", theirs, "--source", ANSWER],
        &PERSON,
    ]
    .concat();
    let error = person.refused("proposal accept", &args, None, "not_permitted");
    assert_eq!(error["rule"], "KBP-31");
    let args = [&base[..], &PROXY[..2]].concat();
    let error = author.refused("proposal accept", &args, None, "invalid_input");
    assert_eq!(error["missing"][0]["field"], "source");
    let key = format!("wp:sk-{}", "a1B2".repeat(12));
    let args = [&args[..], &["--source", &key]].concat();
    let error = author.refused("proposal accept", &args, None, "blocked");
    assert_eq!(error["rule"], "KBP-30");

    const OP: [&str; 2] = ["--op", "01QAP8QZ00YYPN7BZNJT28ZW04"];
    let sent = [&all[..], &OP].concat();
    let done = author.ok("proposal accept", &sent, None);
    assert_eq!(items(&done)[1].1, "retired");
    assert_eq!(done["warnings"][0]["code"], "proxy_unreviewed");
    assert_eq!(author.ok("proposal accept", &sent, None), done);
    let args = [&base[..], &OP].concat();
    author.refused("proposal accept", &args, None, "op_mismatch");

    // 差し戻しと却下も同じ。発端は `KBP_SOURCE` でもよい
    let spoken = agent(&place, OTHER, "ai:claude").set("KBP_SOURCE", ANSWER);
    let theirs = add(&person, &PERSON, &plan("new", "人の案", json!({})));
    let args = [&*theirs, "--expect", "1", "--reason", "訳"];
    spoken.refused("proposal reject", &args, None, "not_permitted");
    let args = [&args[..], &PROXY[..2]].concat();
    let done = spoken.ok("proposal reject", &args, None);
    assert_eq!(done["warnings"][0]["code"], "proxy_unreviewed");
    let told = |own: &str| {
        let got = author.ok("proposal show", &[own], None)["data"]["decisions"][0].clone();
        let names = [
            "decided_by",
            "recorded_by",
            "source",
            "proxy",
            "by_author",
            "withdrawn",
        ];
        names.map(|name| got[name].clone())
    };
    let expected = |by: &str, author: bool| {
        let own = json!([ADMIN, by, ANSWER, "unreviewed", author, null]);
        own.as_array().unwrap().clone()
    };
    assert_eq!(told(&retire).to_vec(), expected(AGENT, true));
    assert_eq!(told(&theirs).to_vec(), expected(OTHER, false));

    // 発端からは、代理の記録も引ける。前の版への記録も残る。本人の判断の発端は返さない
    let back = add(&author, &[], &plan("new", "戻す案", json!({})));
    let args = [&[&*back, "--expect", "1", "--reason", "訳"], &PROXY[..]].concat();
    author.ok("proposal return", &args, None);
    let next = plan("new", "直した案", json!({})).to_string();
    author.ok("proposal revise", &[&back], Some(&next));
    let last = back.replace("@1", "@2");
    let args = [&[&*last, "--expect", "3", "--source", ANSWER], &PERSON[..]].concat();
    person.ok("proposal accept", &args, None);
    let got = author.ok("links", &[thread], None);
    let rows = got["data"]["results"][0]["items"].as_array().unwrap();
    let rows: Vec<_> = rows
        .iter()
        .map(|own| (&own["ref"], &own["role"], &own["to"]))
        .collect();
    let (role, to) = (json!("source"), json!(ANSWER));
    let expected = [json!(retire), json!(theirs), json!(back)];
    assert_eq!(rows, expected.each_ref().map(|own| (own, &role, &to)));
}

/// KBP-31。発端は、どの参照でもよい。Gitの参照からも、代理の記録を引ける。変更案と同じ発端なら、重ねない
#[test]
fn kbp_31_a_record_is_found_from_any_kind_of_source() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let git = "git:1111aaaa@2222bbbb:議事/一回目.md#sec=決定";
    let find = |from: &str| -> Vec<(String, String)> {
        let got = own.ok("links", &[from], None);
        let rows = got["data"]["results"][0]["items"].as_array().unwrap();
        let text = |own: &Value| own.as_str().unwrap().to_owned();
        rows.iter()
            .map(|own| (text(&own["ref"]), text(&own["to"])))
            .collect()
    };
    let mut made = Vec::new();
    for (from, source) in [
        (None, git),
        (Some(git), git),
        (None, "wp:goal/1"),
        (None, REPORT),
    ] {
        let args: Vec<_> = from.iter().flat_map(|own| ["--source", *own]).collect();
        let plan = add(&own, &args, &plan("new", "案", json!({})));
        let args = [
            &plan,
            "--expect",
            "1",
            "--decided-by",
            ADMIN,
            "--source",
            source,
        ];
        let done = own.ok("proposal accept", &args, None);
        assert_eq!(done["warnings"][0]["code"], "proxy_unreviewed");
        made.push((plan, source.to_owned()));
    }
    let both = made[..2].to_vec();
    for from in [git, "git:1111aaaa@2222bbbb:議事/一回目.md"] {
        assert_eq!(find(from), both, "{from}");
    }
    assert!(find("git:1111aaaa@2222bbbb:ほか.md").is_empty());
    assert_eq!(find(REPORT), made[3..]);
}

/// KBP-6、7、31。判断した人に自分を書けば、本人の判断になる。発端は要らず、代理の印も知らせも付かず、`inbox` にも出ない。
/// ふつうの採否の決まりが、そのまま効く
#[test]
fn kbp_31_writing_oneself_is_ones_own_decision() {
    let place = place();
    let (own, person) = (agent(&place, AGENT, "ai:claude"), place.with(&[]));
    let itself = |who| ["--expect", "1", "--decided-by", who];
    let new = || add(&own, &[], &plan("new", "案", json!({})));
    let plan = new();
    let args = [&[&*plan][..], &itself(AGENT)].concat();
    let error = own.refused("proposal accept", &args, None, "not_permitted");
    assert_eq!(error["rule"], "KBP-6");
    let args = [&[&*plan][..], &itself(ADMIN), &PERSON[..2]].concat();
    let error = person.refused("proposal accept", &args, None, "needs_person");
    assert_eq!(error["rule"], "KBP-7");

    let k = known(&place, "元");
    deny_codex(&place, ADMIN, &k);
    let ai = json!({"all": "allow", "except": {}});
    let scope = propose(&own, "scope", "", json!({"target": k, "ai": ai}));
    let other = agent(&place, OTHER, "ai:claude");
    for (caller, plan, who, more) in [
        (&other, &plan, OTHER, &[][..]),
        (&person, &new(), ADMIN, &PERSON),
        (&person, &scope, ADMIN, &PERSON),
    ] {
        let args = [&[&**plan][..], &itself(who), more].concat();
        let done = caller.ok("proposal accept", &args, None);
        assert_eq!(done["warnings"], json!([]));
        let shown = own.ok("proposal show", &[plan], None)["data"]["decisions"][0].clone();
        assert_eq!(
            (&shown["decided_by"], &shown["recorded_by"], &shown["proxy"]),
            (&json!(who), &json!(who), &Value::Null)
        );
    }
    assert_eq!(show(&own, &k)["ai"], ai);
    assert_eq!(
        person.ok("inbox", &PERSON, None)["data"]["items"],
        json!([])
    );
}

/// KBP-31。WMHにつなぐ前は、名前だけの人の判断を記録できる。結んだ後は、同じ人のWMHのActorの記録として残る
#[test]
fn kbp_31_a_named_person_can_be_recorded_before_connecting() {
    let place = Place::new();
    place.init();
    let owner = format!("name:{}", common::OWNER);
    let person = ["--as", &*owner, "--for", "human"];
    let own = place.with(&[]);
    for name in ["甲", "乙"] {
        let args = [&person[..], &["--name", name, "--kind", "agent"]].concat();
        own.ok("actor add", &args, None);
    }
    let agent = place.with(&[("KBP_ACTOR", "name:甲"), ("KBP_FOR", "ai:claude")]);
    let made = add(&agent, &[], &plan("new", "案", json!({})));
    let base = [&*made, "--expect", "1", "--source", ANSWER, "--decided-by"];
    for (by, code) in [
        ("name:甲", "not_permitted"),
        ("name:乙", "not_permitted"),
        (ADMIN, "not_permitted"),
    ] {
        agent.refused("proposal accept", &[&base[..], &[by]].concat(), None, code);
    }
    agent.ok("proposal accept", &[&base[..], &[&*owner]].concat(), None);
    let got = agent.ok("proposal show", &[&made], None)["data"]["decisions"][0].clone();
    assert_eq!(
        (&got["decided_by"], &got["recorded_by"], &got["proxy"]),
        (&json!(owner), &json!("name:甲"), &json!("unreviewed"))
    );
}

/// KBP-1。確認待ち、差し戻し、却下、取り下げの案の中身は、検索、照合、置き換える知識を開いた返事に出ない
#[test]
fn kbp_1_a_plan_is_not_found_by_its_words() {
    let place = place();
    let author = agent(&place, AGENT, "ai:claude");
    let other = agent(&place, OTHER, "ai:claude");
    let old = known(&place, "前");
    let new = plan("new", "新しい", json!({"replaces": [old]}));
    let plans = [(); 4].map(|()| add(&author, &[], &new));
    for (op, plan) in ["proposal return", "proposal reject"]
        .iter()
        .zip(&plans[1..])
    {
        other.ok(op, &[plan, "--expect", "1", "--reason", "理由"], None);
    }
    author.ok("proposal withdraw", &[&plans[3]], None);
    // 文で引く口。案の、題、本文、対象の語で引く
    let by_words = || {
        let found = author.ok("search", &["新しいの本文"], None)["data"]["knowledge"].clone();
        let text = "新しいの題と、新しいの対象と、新しいの語の話";
        let matched = author.ok("match", &["--text", text], None)["data"]["items"].clone();
        [found, matched].map(|own| own.to_string().contains("新しいの"))
    };
    assert_eq!(by_words(), [false, false]);
    let opened = author.ok("open", &[&old], None)["data"].to_string();
    assert!(!opened.contains("新しい"), "{opened}");
    accept(&other, &plans[0]);
    // 採用すれば、同じ引き方で出る
    assert_eq!(by_words(), [true, true]);
}

/// 種類ごとに、書いたとおりに知識が変わる。KBP-1：採用するまで、案の中身は知識として出ない。KBP-15：置き換えと廃止の後も、
/// 元のIDから、置き換え先と当時の本文を開ける
#[test]
fn kbp_1_knowledge_changes_only_by_adoption() {
    let place = place();
    let author = agent(&place, AGENT, "ai:claude").set("KBP_SOURCE", TURN);
    let other = agent(&place, OTHER, "ai:claude");
    let [old, near] = ["前", "隣"].map(|mark| known(&place, mark));
    let more = json!({
        "basis": [REPORT], "replaces": [old], "relations": [{"kind": "前提", "ref": near}],
        "evidence": [{"ref": format!("{DOC}@2"), "role": "由来", "depth": "原文と照合", "excerpt": "抜粋", "note": "補足"}],
    });
    let new = plan("new", "新しい", more);
    let plans = [(); 4].map(|()| add(&author, &[], &new));
    for (op, plan) in ["proposal return", "proposal reject"]
        .iter()
        .zip(&plans[1..])
    {
        other.ok(op, &[plan, "--expect", "1", "--reason", "理由"], None);
    }
    author.ok("proposal withdraw", &[&plans[3]], None);
    let similar = || {
        std::fs::write(place.path("a.json"), new.to_string()).unwrap();
        let got = author.ok("proposal check", &["--input", "a.json"], None);
        got["data"]["similar"].to_string()
    };
    let rows = |asked: &str| -> Vec<(String, u64)> {
        let got = author.ok("links", &[asked], None);
        let all = got["data"]["results"][0]["items"]
            .as_array()
            .unwrap()
            .iter();
        let text = |own: &Value| own.as_str().unwrap().to_owned();
        let all = all.filter(|own| text(&own["ref"]).contains("knowledge"));
        all.map(|own| (text(&own["role"]), own["excerpt_bytes"].as_u64().unwrap()))
            .collect()
    };
    let before = [show(&author, &old), show(&author, &near)];
    assert!(!format!("{before:?}{}", similar()).contains("新しい"));
    assert_eq!(rows(REPORT).len() + rows(DOC).len(), 0);

    let done = items(&accept(&other, &plans[0]));
    let made = done[1].0.clone();
    let row = |own: &str, state: &str, rev| (own.to_owned(), state.to_owned(), rev);
    let expected = [
        row(&plans[0], "accepted", 2),
        row(&made, "current", 1),
        row(&old, "superseded", 2),
    ];
    assert_eq!(done, expected);
    let got = show(&author, &made);
    for name in ["title", "summary"] {
        assert_eq!(got[name], new[name]);
    }
    let own = &got["detail"];
    for name in "applies_when exceptions checked_scope body topics cues".split(' ') {
        assert_eq!(own[name], new[name]);
    }
    let ties = json!([{"kind": "premise", "ref": near}, {"kind": "supersedes", "ref": old}]);
    assert_eq!(
        (&own["relations"], &own["created_by"]),
        (&ties, &json!(AGENT))
    );
    // 本文の元は、書き手が挙げたものだけ。置き換えた知識は、関係で分かる
    assert_eq!(rows(REPORT), [("basis".into(), 0)]);
    assert_eq!(rows(DOC), [("origin".into(), 6)]);
    assert_eq!(rows(&old), []);
    let was = show(&author, &old);
    assert_eq!(
        (&was["replaced_by"], &was["detail"]["body"]),
        (&json!(made), &json!("前の本文"))
    );
    assert!(similar().contains("新しい"));

    // 廃止。置き換え先を付ける
    let more = json!({"target": made, "replaced_by": near});
    let done = items(&accept(&other, &propose(&author, "retire", "", more)));
    assert_eq!(done[1], row(&made, "retired", 2));
    let was = show(&author, &made);
    assert_eq!(
        (&was["state"], &was["replaced_by"]),
        (&json!("retired"), &json!(near))
    );
    // 有効でなくなった知識への案は、直しても採用できない
    let proof = json!([{"ref": REPORT, "role": "事例", "depth": "未照合"}]);
    let late = propose(&author, "revise", "新しい", json!({"target": near}));
    accept(
        &other,
        &propose(&author, "retire", "", json!({"target": near})),
    );
    refused(&other, &late, "blocked");
    // 根拠を足すだけなら、有効でなくても、作成者が決められる
    let more = json!({"target": near, "evidence": proof});
    let done = items(&accept(&author, &propose(&author, "link", "", more)));
    assert_eq!(done[1], row(&near, "retired", 3));
}

/// KBP-6、7。作成者が決められるのは、誤字の直しと根拠だけ。誤字の直しは続けられない。人は、本人としてだけ、自分の案も
/// 決められる。書き手が確かめた鍵の形の文字列は、採用する人には求めない
#[test]
fn kbp_6_an_author_decides_only_small_changes() {
    let place = place();
    let author = agent(&place, AGENT, "ai:claude");
    let k = known(&place, "目印");
    let slip = |target: &str, title: &str| {
        let more = json!({"target": target, "title": title});
        propose(&author, "revise", "目印", more)
    };
    let done = items(&accept(&author, &slip(&k, "目印の代")));
    assert_eq!(done[1], (next(&k), "current".into(), 2));
    let again = slip(&next(&k), "目印の台");
    let error = refused(&author, &again, "not_permitted");
    assert_eq!(
        (&error["rule"], &error["refs"]),
        (&json!("KBP-6"), &json!([again]))
    );

    let person = place.with(&[]);
    let key = format!("{}{}", "sk-ant-", "a1B2".repeat(6));
    let more = json!({"target": next(&k), "body": key});
    let args = [&PERSON[..], &["--secret-checked"]].concat();
    let own = add(&person, &args, &plan("revise", "目印", more));
    let asked = [&*own, "--expect", "1"];
    let alone = [&asked[..], &["--as", ADMIN]].concat();
    let error = person.refused("proposal accept", &alone, None, "needs_person");
    assert!(error["message"].as_str().unwrap().contains("--for human"));
    let full = [&asked[..], &PERSON].concat();
    let noted = [&full[..], &["--note", &key]].concat();
    person.refused("proposal accept", &noted, None, "blocked");
    person.refused("proposal accept", &full[..1], None, "invalid_input");
    let done = person.ok("proposal accept", &full, None);
    assert_eq!(items(&done)[1].0, k.replace("@1", "@3"));
}

/// KBP-4〜7。作るのと一緒に採用すれば、分けて採用したのと同じ知識になる。採用できなければ、変更案も残らない。送り直しには
/// 同じ結果を返し、`--dry-run` では何も残さない
#[test]
fn kbp_4_adding_and_accepting_is_one_operation() {
    let place = place();
    let author = agent(&place, AGENT, "ai:claude");
    let person = place.with(&[]);
    let count = || {
        let all = ["open", "accepted"].map(|state| {
            let args = [&PERSON[..], &["--state", state]].concat();
            let got = person.ok("proposal list", &args, None);
            got["data"]["items"].as_array().unwrap().len()
        });
        all[0] + all[1]
    };
    let once = |own: &Caller, more: &[&str], input: &Value| {
        let args = [&["--accept"], more].concat();
        own.call("proposal add", &args, Some(&input.to_string()))
    };
    let k = known(&place, "元");
    let new = plan("new", "新しい", json!({"basis": [REPORT]}));
    let target = json!({"target": k});
    for (own, more, input, code) in [
        (&author, &[][..], &new, "not_permitted"),
        (&author, &[], &plan("retire", "", target), "not_permitted"),
        (&person, &PERSON[..2], &new, "needs_person"),
        (&person, &["--as", world::AUTOMATION], &new, "not_permitted"),
    ] {
        let error = once(own, more, input)["error"].clone();
        assert_eq!((&error["code"], &error["refs"]), (&json!(code), &json!([])));
        let next = match more {
            [] => json!(["proposal add"]),
            _ => json!([]),
        };
        assert_eq!(error["next"], next);
    }
    let dry = [&PERSON[..], &["--dry-run"]].concat();
    assert_eq!(items(&once(&person, &dry, &new)).len(), 2);
    assert_eq!(count(), 0);

    // 会話の値も、分けたときと同じに引き継ぐ
    let file = |own: &Caller| {
        let own = own.clone().set("KBP_AI", "@run/thread-K/ai.jsonl");
        let ai = json!({"all": "deny", "except": {"claude": "allow", "agy": "allow"}});
        write_ai_file(&own, &[json!({"ai": ai})]);
    };
    file(&author);
    let author = author.set("KBP_AI", "@run/thread-K/ai.jsonl");
    let slip = |k: &str| plan("revise", "元", json!({"target": k, "title": "元の台"}));
    let other = known(&place, "元");
    let split = accept(&author, &add(&author, &[], &slip(&other)));
    const OP: [&str; 2] = ["--op", "01QAP8QZ00YYPN7BZNJT28ZW04"];
    let done = once(&author, &OP, &slip(&k));
    assert_eq!(once(&author, &OP, &slip(&k)), done);
    let input = slip(&k).to_string();
    author.refused("proposal add", &OP, Some(&input), "op_mismatch");
    let (made, was) = (items(&done), items(&split));
    assert_eq!((&*made[0].1, made[0].2), ("accepted", 1));
    assert_eq!((&made[1].0, &was[1].0), (&next(&k), &next(&other)));
    let [made, was] = [&next(&k), &next(&other)].map(|own| {
        let mut own = show(&author, own);
        (own["ref"], own["updated_at"]) = Default::default();
        own["detail"]["created_at"] = Value::Null;
        own
    });
    assert_eq!(made, was);
    assert_eq!(made["ai"]["all"], "deny");

    let done = once(&person, &PERSON, &new);
    assert_eq!(items(&done)[1].1, "current");
    // 似た知識に、いま作ったものは出ない
    assert!(!done["data"]["similar"].to_string().contains("新しい"));
    assert_eq!(count(), 3);
}

/// 根拠を足すだけなら、作成者がその場で決められる。行を指せば、抜粋を写す。版が古ければ、何も残さずに断る
#[test]
fn evidence_is_added_in_one_step() {
    let place = place();
    let author = agent(&place, AGENT, "ai:claude");
    let k = known(&place, "目印");
    let entry = author.ok("capture", &["--body", "一行目\n二行目"], None);
    let entry = entry["data"]["items"][0]["ref"]
        .as_str()
        .unwrap()
        .to_owned();
    let line = format!("{entry}#line=2");
    let error = author.refused("evidence add", &[&k, "--ref", &line], None, "invalid_input");
    let missing = error["missing"].as_array().unwrap().iter();
    let missing: Vec<&Value> = missing.map(|own| &own["field"]).collect();
    assert_eq!(missing, ["role", "depth"]);
    let run = |k: &str, role: &str| {
        let args = [k, "--ref", &line, "--role", role, "--depth", "checked"];
        author.call("evidence add", &args, None)
    };
    let done = items(&run(&k, "事例"));
    assert_eq!(
        (&*done[0].1, &done[1]),
        ("accepted", &(k.clone(), "current".into(), 2))
    );
    let plan = author.ok("proposal show", &[&done[0].0], None)["data"].clone();
    assert_eq!(plan["evidence"][0]["excerpt"], "二行目");
    assert!(
        [&plan["summary"], &plan["reason"]]
            .iter()
            .all(|own| **own != "")
    );
    assert_eq!(run(&k, "事例")["error"]["code"], "invalid_input");
    version(&place, Some(&k), "目印", Impact::Normal);
    assert_eq!(run(&k, "由来")["error"]["code"], "conflict");
    assert_eq!(
        run(&k.replace("@1", ""), "由来")["error"]["code"],
        "invalid_input"
    );
    let input = json!({"ref": REPORT, "role": "support", "depth": "summary", "reason": "訳", "note": "補足"});
    author.ok("evidence add", &[&next(&k)], Some(&input.to_string()));
    let got = author.ok("proposal list", &["--state", "accepted"], None);
    assert_eq!(got["data"]["items"].as_array().unwrap().len(), 2);
}

/// 版を上げない採用は、足すものがぶつからなければ、どちらも通る。見ていた更新番号は変更案のものなので変わらず、知識の
/// 番号は、採用ごとに1つ上がる。ぶつかれば、直し方を示して断る
#[test]
fn links_that_do_not_collide_are_both_accepted() {
    let place = place();
    let author = agent(&place, AGENT, "ai:claude");
    let other = agent(&place, OTHER, "ai:claude");
    let k = known(&place, "目印");
    let doc = format!("{DOC}@1");
    let [one, two, same] = [REPORT, &doc, REPORT].map(|to| {
        let proof = json!([{"ref": to, "role": "事例", "depth": "未照合"}]);
        propose(&author, "link", "", json!({"target": k, "evidence": proof}))
    });
    for (own, rev) in [(one, 2), (two, 3)] {
        assert_eq!(
            items(&accept(&other, &own))[1],
            (k.clone(), "current".into(), rev)
        );
    }
    let error = refused(&other, &same, "conflict");
    assert_eq!(
        (&error["next"], &error["refs"]),
        (&json!(["proposal revise"]), &json!([k]))
    );
    assert_eq!(
        show(&other, &k)["detail"]["evidence_counts"],
        json!({"case": 2})
    );
}

/// KBP-3。同じ変更案を二人が、同じ知識への二つの変更案を二人が、別のプロセスから同時に採用する。通るのは一方だけで、
/// もう一方は食い違いになり、案は残る
#[test]
fn kbp_3_only_one_of_two_adoptions_at_once_succeeds() {
    let place = place();
    let author = agent(&place, AGENT, "ai:claude");
    let other = agent(&place, OTHER, "ai:claude");
    let person = place.with(&[]);
    let mut k = known(&place, "目印");
    let mut won = [0; 2];
    for round in 1..=6 {
        let write = |mark: &str| {
            let more = json!({"target": k, "body": format!("{mark}{round}の、新しい本文")});
            propose(&author, "revise", "目印", more)
        };
        let one = write("甲");
        let two = (round % 2 == 0).then_some("乙");
        let two = two.map_or(one.clone(), write);
        let run = |own: &Caller, plan: &str, more: &[&str]| {
            let args = [&[plan, "--expect", "1"], more].concat();
            own.call("proposal accept", &args, None)
        };
        let done = std::thread::scope(|scope| {
            let ours = scope.spawn(|| run(&other, &one, &[]));
            let theirs = scope.spawn(|| run(&person, &two, &PERSON));
            [ours, theirs].map(|own| own.join().unwrap())
        });
        let at = usize::from(done[0]["ok"] != true);
        assert_eq!(
            (&done[at]["ok"], &done[1 - at]["error"]["code"]),
            (&json!(true), &json!("conflict"))
        );
        won[at] += 1;
        let (now, version) = (items(&done[at])[1].clone(), round + 1);
        assert_eq!(
            (now.0.ends_with(&format!("@{version}")), now.2),
            (true, version)
        );
        k = now.0;
        if one != two {
            let left = if at == 0 { &two } else { &one };
            let got = author.ok("resolve", &[left], None);
            assert_eq!(got["data"]["items"][0]["state"], "open");
        }
    }
    assert_eq!(won.iter().sum::<u32>(), 6);
}

/// KBP-11。読む相手に送れない、今の版、取り消す根拠の指す先、矛盾の相手の中身だけが違っても、採否の返事も、
/// 変更案の全体も同じ
#[test]
fn kbp_11_a_judgment_does_not_reveal_what_is_withheld() {
    let replies = |other: bool| {
        let place = place();
        let author = agent(&place, AGENT, "ai:claude");
        let codex = agent(&place, OTHER, "ai:codex");
        let ulid = Regex::new("[0-9A-HJKMNP-TV-Z]{26}|2[0-9]{3}-[0-9T:.-]+Z").unwrap();
        // 案を出した後に、codex に送れない今の版ができる
        let k = known(&place, "見える");
        let more = json!({"target": k, "body": "別の、長く書き直した本文"});
        let revise = propose(&author, "revise", "見える", more);
        let retire = |k: &str| propose(&author, "retire", "", json!({"target": k}));
        let mut plans = vec![revise, retire(&k)];
        let (mark, impact) = match other {
            true => ("目印乙", Impact::High),
            false => ("目印甲", Impact::Normal),
        };
        deny_codex(&place, ADMIN, &version(&place, Some(&k), mark, impact));
        // 送れない知識からの矛盾。矛盾があることだけは、断る訳として分かる
        let near = known(&place, "隣");
        let hidden = known(&place, mark);
        deny_codex(&place, ADMIN, &hidden);
        let [from, to] = [&hidden, &near].map(|own| Obj::parse(own).unwrap());
        world::adopt(&place, |_, _| {
            let mut ids = || kbp_rules::ids::Ulid::from_bits(9);
            Ok(relate(&mut ids, from, None, &[(Relation::Conflict, to)])?)
        });
        plans.push(retire(&near));
        // 取り消す根拠の指す先だけを送れない
        let last = known(&place, "三つ目");
        prove(&place, &last, &[(&hidden, Proof::Case, "", None)]);
        let mut id = String::new();
        world::adopt(&place, |now, _| {
            let own = now.knowledge(Obj::parse(&last).unwrap().id())?.unwrap();
            id = own.evidence[0].0.to_string();
            Ok(vec![])
        });
        let cancel = json!({"target": last, "cancel_evidence": [{"id": id, "reason": "誤り"}]});
        plans.push(propose(&author, "link", "", cancel));
        let mut all = Vec::new();
        for own in &plans {
            for (op, more) in [
                ("proposal accept", vec!["--expect", "2"]),
                ("proposal accept", vec!["--expect", "1"]),
                ("proposal accept", [&["--expect", "1"], &PROXY[..]].concat()),
                ("proposal return", vec!["--expect", "1", "--reason", "理由"]),
                ("proposal show", vec![]),
                ("show", vec![]),
            ] {
                let got = codex
                    .call(op, &[&[&**own], &more[..]].concat(), None)
                    .to_string();
                assert!(!got.contains("目印"), "{got}");
                all.push(ulid.replace_all(&got, "U").into_owned());
            }
        }
        all
    };
    let [one, two] = std::thread::scope(|scope| {
        let replies = &replies;
        let all = [false, true].map(|other| scope.spawn(move || replies(other)));
        all.map(|own| own.join().unwrap())
    });
    assert_eq!(one, two);
    let code = |own: &String| {
        let own: Value = serde_json::from_str(own).unwrap();
        own["error"]["code"].as_str().unwrap_or("ok").to_owned()
    };
    let codes: Vec<String> = one.iter().map(code).collect();
    let expected = "withheld withheld withheld ok ok ok withheld withheld withheld ok ok ok \
                    conflict needs_person ok conflict ok ok withheld withheld withheld ok ok ok";
    assert_eq!(codes.join(" "), expected);
}

/// KBP-8、29。採用した知識は、案と同じだけ厳しい。採用する人の会話の値は、一言にだけ付く。採用の後に、案の根拠の元が
/// 厳しくなれば、知識にも伝わる
#[test]
fn kbp_8_adopted_knowledge_follows_what_the_proposal_showed() {
    let place = place();
    let author = agent(&place, AGENT, "ai:claude");
    let file = ("KBP_AI", "@run/thread-K/ai.jsonl");
    let other = agent(&place, OTHER, "ai:claude").set(file.0, file.1);
    let proof = json!([{"ref": REPORT, "role": "事例", "depth": "未照合"}]);
    let own = propose(&author, "new", "目印", json!({"evidence": proof}));
    let narrow = json!({"all": "deny", "except": {"claude": "allow"}});
    write_ai_file(&other, &[json!({"ai": narrow})]);
    let args = [&*own, "--expect", "1", "--note", "一言"];
    let done = other.ok("proposal accept", &args, None);
    let made = &done["data"]["items"][1];
    assert_eq!(made["ai"], json!({"all": "allow", "except": {}}));
    world::read_from_peer(&place, REPORT, Some("codex"));
    let known = made["ref"].as_str().unwrap();
    assert_eq!(
        show(&author, known)["ai"]["except"],
        json!({"codex": "deny"})
    );
}

/// 統合。置き換える知識の、取り消していない根拠は、案を出した後に足されたものも、採用する人に送れないものも、すべて
/// 引き継ぐ。参照と役割が同じものは1つだけで、案が挙げたものを先に使う。送れないものがあることは、採用する人に示さない
#[test]
fn kbp_11_a_merge_takes_over_every_piece_of_evidence() {
    const HIDDEN: &str = "wmh:doc/01QAP54KK05PG9W7XCE7RJAZGE@1";
    let place = place();
    world::read_from_peer(&place, "wmh:doc/01QAP54KK05PG9W7XCE7RJAZGE", Some("codex"));
    let author = agent(&place, AGENT, "ai:claude");
    let [one, two] = ["甲", "乙"].map(|mark| known(&place, mark));
    let doc = format!("{DOC}@1");
    prove(
        &place,
        &one,
        &[(REPORT, Proof::Origin, "甲の抜粋", Some("甲の補足"))],
    );
    prove(&place, &one, &[(&doc, Proof::Case, "落ちる方の抜粋", None)]);
    prove(
        &place,
        &two,
        &[(REPORT, Proof::Origin, "重なる方の、長い抜粋", None)],
    );
    let gone = [(TURN, Proof::Case, "取り消す", None)];
    prove(&place, &two, &gone);
    world::adopt(&place, |now, asked| {
        let own = now.knowledge(Obj::parse(&two).unwrap().id())?.unwrap();
        let mut next = 1 << 70;
        let mut ids = || {
            next += 1;
            kbp_rules::ids::Ulid::from_bits(next)
        };
        let id = own.evidence[1].0;
        let talk = Some(Conversation::NoFile);
        Ok(cancel_evidence(&mut ids, asked, &own, id, "誤り", talk)?)
    });
    let proof = json!([{"ref": doc, "role": "事例", "depth": "summary", "excerpt": "案の"}]);
    let more = json!({"replaces": [one, two], "evidence": proof});
    let plan = propose(&author, "new", "統合", more);
    // 案を出した後に足す
    prove(&place, &one, &[(REPORT, Proof::Support, "後から", None)]);
    prove(
        &place,
        &two,
        &[(HIDDEN, Proof::Counter, "隠れた抜粋", Some("隠れた補足"))],
    );

    let codex = agent(&place, OTHER, "ai:codex").set("KBP_AI", "@run/thread-K/ai.jsonl");
    let narrow = json!({"all": "deny", "except": {"codex": "allow"}});
    write_ai_file(&codex, &[json!({"ai": narrow})]);
    let done = accept(&codex, &plan);
    assert_eq!(
        (&done["warnings"], &done["more"]["withheld"]),
        (&json!([]), &json!(0))
    );
    let made = items(&done)[1].0.clone();
    assert_eq!(items(&done).len(), 4);
    assert_eq!(
        done["data"]["items"][1]["ai"],
        json!({"all": "allow", "except": {}})
    );
    // 役割と、抜粋の大きさ
    let rows = |own: &Caller, asked: &str| -> Vec<(String, u64)> {
        let got = own.ok("links", &[asked, "--show-restricted"], None);
        let all = got["data"]["results"][0]["items"]
            .as_array()
            .unwrap()
            .iter();
        let all = all.filter(|own| own["ref"] == *made);
        all.map(|own| {
            (
                own["role"].as_str().unwrap().into(),
                own["excerpt_bytes"].as_u64().unwrap(),
            )
        })
        .collect()
    };
    let row = |role: &str, excerpt: &str| (role.to_owned(), excerpt.len() as u64);
    let report = [row("origin", "甲の抜粋"), row("support", "後から")];
    // 採用した人の会話の値は付かないので、claude にも抜粋が見える
    assert_eq!(rows(&author, REPORT), report);
    assert_eq!(rows(&author, &doc), [row("case", "案の")]);
    assert_eq!(rows(&author, TURN), []);
    assert_eq!(rows(&author, HIDDEN), [row("counter", "隠れた抜粋")]);
    let plain = agent(&place, OTHER, "ai:codex");
    plain.refused("links", &[HIDDEN], None, "withheld");
    let counts = |own: &Caller| show(own, &made)["detail"]["evidence_counts"].clone();
    let all = json!({"origin": 1, "support": 1, "case": 1, "counter": 1});
    assert_eq!(counts(&author), all);
    assert_eq!(
        counts(&plain),
        json!({"origin": 1, "support": 1, "case": 1})
    );

    // 元の資料が厳しくなり、また可に戻っても、写した抜粋は不可のまま。元の抜粋と同じになる
    for denied in [Some("codex"), None] {
        world::read_from_peer(&place, REPORT, denied);
    }
    assert_eq!(
        rows(&plain, REPORT),
        [row("origin", ""), row("support", "")]
    );
    assert_eq!(rows(&author, REPORT), report);
    assert_eq!(show(&plain, &made)["status"], "ok");
}

/// KBP-11。断る返事には、渡された参照と、送れる対象の参照だけを出す。送れない対象は、件数だけにする。人には、全部を出す
#[test]
fn kbp_11_a_refusal_names_only_what_was_given_or_can_be_sent() {
    let place = place();
    let writer = agent(&place, AGENT, "ai:claude");
    let codex = agent(&place, OTHER, "ai:codex");
    let person = place.with(&[]);
    let hide = |own: &str| {
        let args = [&[own, "--ai", "allow,codex=deny"][..], &PERSON].concat();
        person.ok("visibility", &args, None);
    };
    let whole = |own: &str| own.split('@').next().unwrap().to_owned();
    // 初めの版は送れて、今の版は送れない
    let k = known(&place, "元");
    version(&place, Some(&k), "次", Impact::Normal);
    hide(&next(&k));
    let open = known(&place, "見える");
    version(&place, Some(&open), "次", Impact::Normal);
    let plan_of = |own: &str| propose(&writer, "new", own, json!({}));
    let [p, moved] = ["一つ目", "二つ目"].map(plan_of);
    let again = |own: &str| plan("new", own, json!({})).to_string();
    for own in [&p, &moved] {
        writer.ok("proposal revise", &[own], Some(&again("直し")));
    }
    hide(&next(&p));
    let tool = |title: &str| {
        json!({"class": "tool", "title": title, "summary": "用途", "place": "tool"}).to_string()
    };
    let made = writer.ok("source add", &[], Some(&tool("道具")));
    let s = made["data"]["items"][0]["ref"].as_str().unwrap().to_owned();
    writer.ok("source version", &[&s], Some(&tool("直した道具")));
    hide(&next(&s));
    let replaces = plan("new", "まとめ", json!({"replaces": [next(&k)]})).to_string();
    let cited = || vec![p.clone()];
    // 操作、引数、入力、記号、出す参照、示していない対象があるか
    #[rustfmt::skip]
    let cases = [
        ("mark add", format!("{k} --reason 訳"), None, "withheld", vec![k.clone()], false),
        ("mark add", format!("{} --reason 訳", whole(&k)), None, "withheld", vec![], true),
        ("mark add", format!("{open} --reason 訳"), None, "conflict", vec![next(&open)], false),
        ("proposal accept", format!("{p} --expect 1"), None, "withheld", cited(), false),
        ("proposal accept", format!("{p} --expect 1 {}", PROXY.join(" ")), None, "withheld", cited(), false),
        ("proposal return", format!("{p} --expect 1 --reason 訳"), None, "withheld", cited(), false),
        ("proposal accept", format!("{moved} --expect 1"), None, "conflict", vec![next(&moved)], false),
        ("proposal revise", p.clone(), Some(again("別")), "withheld", cited(), false),
        ("proposal withdraw", p.clone(), None, "withheld", cited(), false),
        ("proposal add", "--show-restricted".into(), Some(replaces), "withheld", vec![next(&k)], false),
        ("visibility", format!("{} --ai deny", whole(&k)), None, "withheld", vec![], true),
        ("source version", s.clone(), Some(tool("別")), "conflict", vec![], true),
    ];
    for (op, args, input, code, shown, hidden) in cases {
        let args: Vec<&str> = args.split(' ').collect();
        let error = codex.refused(op, &args, input.as_deref(), code);
        assert_eq!(error["refs"], json!(shown), "{op} {args:?}");
        let told = error["message"].as_str().unwrap();
        // 件数も、`--for human` も示さない
        let ended = told.ends_with("（示していない対象がある）");
        assert_eq!(ended, hidden, "{op} {args:?} {told}");
        assert!(hidden || !told.contains("示していない"), "{told}");
        assert!(!told.contains("--for"), "{told}");
    }
    let args = [&[&*s], &PERSON[..]].concat();
    let error = person.refused("source version", &args, Some(&tool("別")), "conflict");
    assert_eq!(error["refs"], json!([next(&s)]));
}

/// 片方だけが通り、もう片方が断られたことを確かめ、通った方の番号と、断った記号を返す
fn only_one(done: &[Value; 2]) -> (usize, &str) {
    let at = usize::from(done[0]["ok"] != true);
    let code = done[1 - at]["error"]["code"].as_str();
    assert_eq!(done[at]["ok"], true, "{done:?}");
    (at, code.expect("両方が通った"))
}

/// 本人が、同時に採用する
fn accept_at_once(person: &Caller, one: &str, two: &str) -> [Value; 2] {
    let run = |own: &str| {
        let args = [&[own, "--expect", "1"], &PERSON[..]].concat();
        person.call("proposal accept", &args, None)
    };
    at_once(|| run(one), || run(two))
}

/// KBP-3。同じ知識を置き換える二つの新しい知識を同時に採用すると、一方だけが通り、通った方の中身が入る
#[test]
fn kbp_3_two_replacements_adopted_at_once_do_not_both_succeed() {
    let place = place();
    let author = agent(&place, AGENT, "ai:claude");
    let person = place.with(&[]);
    for round in 1..=2 {
        let k = known(&place, &format!("元{round}"));
        let marks = [format!("甲{round}"), format!("乙{round}")];
        let replace = |mark: &String| propose(&author, "new", mark, json!({"replaces": [k]}));
        let [one, two] = [&marks[0], &marks[1]].map(replace);
        let done = accept_at_once(&person, &one, &two);
        // 置き換える相手が、もう置き換え済みになっている
        let (won, code) = only_one(&done);
        assert_eq!(code, "blocked", "{done:?}");
        let new = items(&done[won]).into_iter().find(|own| {
            own.0.starts_with("kbp:knowledge/") && own.0.split('@').next() != k.split('@').next()
        });
        let shown = show(&person, &new.unwrap().0).to_string();
        assert!(shown.contains(&marks[won]), "{shown}");
    }
}

/// KBP-3。版を上げない二つの変更案を同時に採用すると、両方が通り、どちらの中身も残る
#[test]
fn kbp_3_two_links_adopted_at_once_are_both_kept() {
    let place = place();
    let author = agent(&place, AGENT, "ai:claude");
    let person = place.with(&[]);
    let doc = format!("{DOC}@1");
    for round in 1..=2 {
        let k = known(&place, &format!("目印{round}"));
        let [one, two] = [REPORT, &doc].map(|to| {
            let proof = json!([{"ref": to, "role": "事例", "depth": "未照合"}]);
            propose(&author, "link", "", json!({"target": k, "evidence": proof}))
        });
        let done = accept_at_once(&person, &one, &two);
        assert!(done.iter().all(|own| own["ok"] == true), "{done:?}");
        let counts = &show(&person, &k)["detail"]["evidence_counts"];
        assert_eq!(counts, &json!({"case": 2}));
    }
}

/// KBP-3。案の直しと採用が同時に来ると、一方だけが通る。直しが先なら、古い版の採用は断られる
#[test]
fn kbp_3_a_revision_and_an_adoption_at_once_do_not_both_succeed() {
    let place = place();
    let author = agent(&place, AGENT, "ai:claude");
    let person = place.with(&[]);
    for round in 1..=2 {
        let k = known(&place, &format!("目印{round}"));
        let more = |body: &str| json!({"target": k, "body": body});
        let own = propose(&author, "revise", "目印", more("甲の、長く書き直した本文"));
        let again = plan("revise", "目印", more("乙の、長く書き直した本文")).to_string();
        let accept = || {
            let args = [&[&*own, "--expect", "1"], &PERSON[..]].concat();
            person.call("proposal accept", &args, None)
        };
        let revise = || author.call("proposal revise", &[&own], Some(&again));
        // 採用が先なら、案はもう終わっている。直しが先なら、版が違う
        let done = at_once(accept, revise);
        let (won, code) = only_one(&done);
        assert_eq!(code, ["blocked", "conflict"][won], "{done:?}");
    }
}

/// KBP-16。互いに逆向きの前提を足す二つの変更案を同時に採用すると、一方だけが通る
#[test]
fn kbp_16_opposite_premises_adopted_at_once_do_not_make_a_loop() {
    let place = place();
    let author = agent(&place, AGENT, "ai:claude");
    let person = place.with(&[]);
    for round in 1..=2 {
        let [a, b] = ["甲", "乙"].map(|mark| known(&place, &format!("{mark}{round}")));
        let [one, two] = [(&a, &b), (&b, &a)].map(|(from, to)| {
            let relations = json!([{"kind": "前提", "ref": to}]);
            let more = json!({"target": from, "relations": relations});
            propose(&author, "link", "", more)
        });
        let done = accept_at_once(&person, &one, &two);
        assert_eq!(only_one(&done).1, "conflict", "{done:?}");
    }
}

/// KBP-6。ほかの担当が直した変更案は、最初に書いた担当も、直した担当も、採用できない
#[test]
fn kbp_6_everyone_who_wrote_a_plan_is_its_author() {
    let place = place();
    let [first, second] = [AGENT, OTHER].map(|who| agent(&place, who, "ai:claude"));
    let made = propose(&first, "new", "二人", json!({}));
    let more = plan("new", "直した二人", json!({})).to_string();
    second.ok("proposal revise", &[&made], Some(&more));
    let last = [&*next(&made), "--expect", "2"];
    for own in [&first, &second] {
        let error = own.refused("proposal accept", &last, None, "not_permitted");
        assert_eq!(error["rule"], "KBP-6");
    }
    place
        .with(&[])
        .ok("proposal accept", &[&last[..], &PERSON].concat(), None);
}
