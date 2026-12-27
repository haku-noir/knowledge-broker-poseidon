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
    let plan = hide(&own, &k, &["--ai", "deny"]).1.unwrap();
    let person = place.with(&[]);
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
        // 知識が緩んだので、もう一つの変更案も、見直してから決める
        assert_eq!(accept(&place, &twin, &rev)["error"]["code"], "conflict");
        let rev = own.ok("resolve", &[&twin], None)["data"]["items"][0]["rev"].to_string();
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
    // 知識が緩んだときと、直したときに、更新番号が上がる
    own.ok("proposal revise", &[plan], Some(&public));
    // 後から厳しくなっていれば、そのことを示して断る
    own.ok("visibility", &[&k, "--external", "none"], None);
    let error = accept(&place, &plan.replace("@1", "@2"), "3")["error"].take();
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("もっと厳しくなっている")
    );
    assert_eq!(error["next"], json!(["proposal revise"]));
    let public = with(json!({"external": "public"}));
    own.ok(
        "proposal revise",
        &[&plan.replace("@1", "@2")],
        Some(&public),
    );
    assert_eq!(accept(&place, &plan.replace("@1", "@3"), "4")["ok"], true);
    assert_eq!(values(&place, &k).1, "public");
}

/// 伏せて、返事と、作った変更案を返す。作らなければ `None`
fn hide(own: &Caller, known: &str, args: &[&str]) -> (Value, Option<String>) {
    let done = own.ok("visibility", &[&[known], args].concat(), None);
    let made = asked(&done);
    (done, made)
}

/// 返事の終わりにある、「元に戻す」変更案。作ったか、直したときだけ、知らせがある
fn asked(done: &Value) -> Option<String> {
    let last = done["data"]["items"].as_array().unwrap().last().unwrap();
    let plan = last["ref"].as_str().unwrap();
    let told = done["warnings"].to_string().contains("restore_proposed");
    let open = plan.starts_with("kbp:proposal/") && last["state"] == "open";
    assert!(open || !told, "{done}");
    told.then(|| plan.into())
}

/// 人の番にある「元に戻す」変更案と、その対象の知識
fn waiting(place: &Place) -> Vec<(String, String)> {
    let mut got = place.with(&[]).ok("inbox", &PERSON, None);
    let items = got["data"]["items"].take();
    let items = items.as_array().unwrap().iter();
    let items = items.filter(|own| own["why"] == "hidden_high_impact");
    items
        .map(|own| ["ref", "target"].map(|name| own[name].as_str().unwrap().to_owned()))
        .map(|[plan, of]| (plan, of))
        .collect()
}

/// 代理で採用する
fn record(own: &Caller, plan: &str) -> Value {
    let args = [&[plan, "--expect", "1"][..], &PROXY].concat();
    own.ok("proposal accept", &args, None)
}

/// 本人が、代理の採用を取り消す
fn cancel(place: &Place, plan: &str) -> Value {
    let person = place.with(&[]);
    let shown = person.ok("proposal show", &[&[plan][..], &PERSON].concat(), None);
    let record = &shown["data"]["decisions"][0]["record"];
    let input = json!({"items": [{"record": record, "action": "cancel", "reason": "まだ"}]});
    person.ok("review", &PERSON, Some(&input.to_string()))
}

/// 取り下げた変更案が、返事に1件だけ並び、訳が残っている
fn withdrawn(place: &Place, done: &Value, plan: &str, why: &str) {
    let items = done["data"]["items"].as_array().unwrap().iter();
    let ours: Vec<_> = items.filter(|own| own["ref"] == plan).collect();
    assert_eq!(
        (ours.len(), &ours[0]["state"]),
        (1, &json!("withdrawn")),
        "{done}"
    );
    let args = [&[plan][..], &PERSON].concat();
    let shown = place.with(&[]).ok("proposal show", &args, None);
    let last = shown["data"]["decisions"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(last["result"], "withdrawn");
    assert!(last["reason"].as_str().unwrap().contains(why), "{last}");
}

/// 人の番に、この変更案だけがあり、採用すると、すべてのAIに送れるように戻る
fn restored(place: &Place, plan: &str, k: &str, rev: &str) {
    assert_eq!(waiting(place), [(plan.to_owned(), k.to_owned())]);
    assert_eq!(accept(place, plan, rev)["ok"], true);
    assert_eq!(values(place, k).0, except("allow", &[]));
    assert_eq!(waiting(place), []);
}

/// 伏せる値
const CODEX: [&str; 2] = ["--ai", "allow,codex=deny"];

/// KBP-7。伏せてから置き換えても、新しい知識で尋ね、古い知識のものは取り下げる
#[test]
fn kbp_7_replacing_a_hidden_knowledge_is_still_asked() {
    let place = place();
    let own = agent(&place, AGENT);
    // 伏せてから、置き換える。本人が採用しても、前からの不可なので尋ねる
    for itself in [false, true] {
        let k = version(&place, None, "元", Impact::High);
        let old = hide(&own, &k, &CODEX).1.unwrap();
        let new = json!({"replaces": [k], "impact": "大"});
        let plan = propose(&own, "new", "次", new);
        let done = match itself {
            true => accept(&place, &plan, "1"),
            false => record(&own, &plan),
        };
        let made = done["data"]["items"][1]["ref"].as_str().unwrap();
        assert_eq!(told(&done, "stricter_applied"), []);
        withdrawn(&place, &done, &old, "有効でなくなった");
        let ask = asked(&done).unwrap();
        assert_eq!(told(&done, "restore_proposed")[0].0, made);
        restored(&place, &ask, made, "1");
    }
}

/// KBP-7。影響を下げて伏せてから上げても、本人が戻した代理の改訂を取り消しても、狭まったままなら、今の版で尋ねる
#[test]
fn kbp_7_hiding_between_revisions_is_still_asked() {
    let place = place();
    let own = agent(&place, AGENT);
    // 影響を下げ、伏せ、上げる
    let k = version(&place, None, "元", Impact::High);
    let low = propose(&own, "revise", "元", json!({"target": k}));
    assert_eq!(asked(&record(&own, &low)), None);
    let k = k.replace("@1", "@2");
    assert_eq!(hide(&own, &k, &CODEX).1, None);
    let high = propose(&own, "revise", "元", json!({"target": k, "impact": "大"}));
    let ask = asked(&record(&own, &high)).unwrap();
    let k = k.replace("@2", "@3");
    let shown = own.ok("proposal show", &[&ask], None);
    let why = format!("伏せられている知識の影響が、「大」に上がった（{high}）");
    assert_eq!(shown["data"]["reason"], why);
    restored(&place, &ask, &k, "1");

    // 伏せ、代理が改訂し、本人が戻し、代理の改訂を取り消す
    let k = version(&place, None, "元", Impact::High);
    let first = hide(&own, &k, &CODEX).1.unwrap();
    let next = propose(&own, "revise", "次", json!({"target": k, "impact": "大"}));
    let ask = asked(&record(&own, &next)).unwrap();
    assert_eq!(ask, first.replace("@1", "@2"));
    restored(&place, &ask, &k.replace("@1", "@2"), "2");
    let done = cancel(&place, &next);
    let ask = asked(&done).unwrap();
    let back = k.replace("@1", "@3");
    assert_eq!(
        values(&place, &back).0,
        except("allow", &[("codex", "deny")])
    );
    restored(&place, &ask, &back, "1");
}

/// KBP-7。送れる所の違う知識を統合するか、狭い知識を置き換え先にして廃止すれば、どれかで送れていた分を尋ねる。統合では、採用の前と後にも
/// 示し、前の知識の一つでも送れない相手には、示さない（KBP-11）
#[test]
fn kbp_7_merging_with_a_hidden_knowledge_is_shown_and_asked() {
    let place = place();
    let (own, person) = (agent(&place, AGENT), place.with(&[]));
    let codex = except("allow", &[("codex", "deny")]);
    let pair = || {
        let all = ["甲", "乙"].map(|mark| version(&place, None, mark, Impact::High));
        // 片方は、本人が伏せたと決めている
        let args = [&[&*all[1], "--ai", "allow,codex=deny"][..], &PERSON].concat();
        assert_eq!(asked(&person.ok("visibility", &args, None)), None);
        all
    };
    let ks = pair();
    let plan = propose(&own, "new", "丙", json!({"replaces": ks, "impact": "大"}));
    let change = json!({"field": "ai", "before": except("allow", &[]), "after": codex});
    let shown = |own: &Caller, args: &[&str]| {
        let args = [&[&*plan][..], args].concat();
        let shown = own.ok("proposal show", &args, None);
        let all = shown["data"]["changes"].as_array().unwrap().clone();
        all.into_iter().find(|own| own["field"] == "ai")
    };
    assert_eq!(shown(&own, &[]), Some(change));
    // 人が変更案だけを緩めても、codex には、送れない知識が混ざっていることを示さない
    let args = [&[&*plan, "--ai", "allow"][..], &PERSON].concat();
    person.ok("visibility", &args, None);
    let other = own.clone().set("KBP_FOR", "ai:codex");
    assert_eq!(shown(&other, &[]), None);
    let done = person.ok(
        "proposal accept",
        &[&[&*plan, "--expect", "2"][..], &PERSON].concat(),
        None,
    );
    // 緩めた変更案では狭まらないので、もう一度、代理で確かめる
    let made = done["data"]["items"][1]["ref"].as_str().unwrap();
    assert_eq!(
        (asked(&done), values(&place, made).0),
        (None, except("allow", &[]))
    );

    let ks = pair();
    let plan = propose(&own, "new", "丙", json!({"replaces": ks, "impact": "大"}));
    let done = record(&own, &plan);
    let made = done["data"]["items"][1]["ref"].as_str().unwrap();
    let why = "作った版を、元にした資料か会話の値に合わせ、codex に送れない値にした";
    assert_eq!(told(&done, "stricter_applied"), [(made, why)]);
    let ask = asked(&done).unwrap();
    assert_eq!(waiting(&place), [(ask.clone(), made.to_owned())]);
    // 本人が却下すれば、伏せたままにすると決めたことになる
    let args = [&*ask, "--expect", "1", "--reason", "不要"];
    person.ok("proposal reject", &[&args[..], &PERSON].concat(), None);
    assert_eq!(hide(&own, made, &["--external", "none"]).1, None);
    assert_eq!(waiting(&place), []);

    // 前からある、狭い知識を置き換え先にする。値は変えずに尋ねる。本人の採用でも、前と後に出していないので尋ねる
    let [wide, narrow] = pair();
    let retire = json!({"target": wide, "replaced_by": narrow});
    let plan = propose(&own, "retire", "", retire);
    let done = accept(&place, &plan, "1");
    let ask = asked(&done).unwrap();
    assert_eq!(told(&done, "restore_proposed")[0].0, narrow);
    assert_eq!(values(&place, &narrow).0, codex);
    assert_eq!(waiting(&place), [(ask.clone(), narrow.clone())]);
    let shown = own.ok("proposal show", &[&ask], None);
    let why = format!("置き換えた知識より、送れるAIが少ない（{plan}）");
    assert_eq!(shown["data"]["reason"], why);
}

/// KBP-7。戻す所がなくなれば、KBPが取り下げる：本人が別の変更案で戻す、狭まる改訂を取り消す、廃止する、影響を下げる。伏せるのを重ねても、
/// 変更案は一つで、一度に全部が戻る
#[test]
fn kbp_7_a_question_that_no_longer_applies_is_withdrawn() {
    let place = place();
    let own = agent(&place, AGENT);
    let [codex, agy] = ["allow,codex=deny", "allow,agy=deny"].map(|own| ["--ai", own]);
    let open = except("allow", &[]);
    let k = version(&place, None, "元", Impact::High);
    let first = hide(&own, &k, &codex).1.unwrap();
    // 一部だけを、別の変更案で戻す間は、残りを、今の値に合わせて尋ね続ける
    let second = hide(&own, &k, &agy).1.unwrap();
    assert_eq!(second, first.replace("@1", "@2"));
    let part = wide(&own, &k, except("allow", &[("agy", "deny")]));
    let done = accept(&place, &part, "1");
    let second = second.replace("@2", "@3");
    assert_eq!(asked(&done), Some(second.clone()));
    assert_eq!(waiting(&place), [(second.clone(), k.clone())]);
    let rest = wide(&own, &k, open.clone());
    withdrawn(&place, &accept(&place, &rest, "1"), &second, "戻す所");
    // もう一度伏せれば、新しい変更案が一つだけできる
    let again = hide(&own, &k, &codex).1.unwrap();
    assert_ne!(bare(&again), bare(&first));
    assert_eq!(waiting(&place), [(again.clone(), k.clone())]);
    let plan = propose(&own, "retire", "", json!({"target": k}));
    withdrawn(&place, &record(&own, &plan), &again, "有効でなくなった");
    let done = cancel(&place, &plan);
    let ask = asked(&done).unwrap();
    let low = propose(&own, "revise", "元", json!({"target": k}));
    withdrawn(&place, &record(&own, &low), &ask, "「通常」に下がった");
    assert_eq!(waiting(&place), []);

    // 狭まる改訂を取り消す
    let args = ["--body", "話", "--ai", "allow,codex=deny"];
    let made = own.ok("capture", &args, None);
    let entry = made["data"]["items"][0]["ref"].as_str().unwrap();
    let k = version(&place, None, "元", Impact::High);
    let more = json!({"target": k, "impact": "大", "basis": [entry]});
    let plan = propose(&own, "revise", "次", more);
    let ask = asked(&record(&own, &plan)).unwrap();
    withdrawn(&place, &cancel(&place, &plan), &ask, "戻す所");
    assert_eq!(values(&place, &k.replace("@1", "@3")).0, open);
}

/// 知らせの、参照と文
fn told<'a>(done: &'a Value, code: &str) -> Vec<(&'a str, &'a str)> {
    let all = done["warnings"].as_array().unwrap().iter();
    let all = all.filter(|own| own["code"] == code);
    all.map(|own| ["ref", "message"].map(|name| own[name].as_str().unwrap()))
        .map(|[to, message]| (to, message))
        .collect()
}

/// KBP-7。「元に戻す」変更案は、伏せたエージェントも、ほかのエージェントも、採用、差し戻し、却下、直し、取り下げのどれも
/// できない。人も、差し戻し、直し、取り下げはできず、却下すれば伏せたまま、採用すれば戻る。重ねて伏せるか、知識が改訂されれば、KBPが直す
#[test]
fn kbp_7_only_a_person_answers_whether_to_restore() {
    let place = place();
    let person = place.with(&[]);
    let hider = agent(&place, OTHER);
    let k = version(&place, None, "元", Impact::High);
    let codex = except("allow", &[("codex", "deny")]);
    let (_, plan) = hide(&hider, &k, &["--ai", "allow,codex=deny"]);
    let plan = plan.unwrap();
    let ids = [
        ("01QAP8QZ005WZD39JMVHDJHQZD", bare(&plan)),
        ("01QAP5WDA0RTFV0V8ZCQZMGR7F", bare(&k)),
    ];
    let example = replaced(&example("proposal-reject.proxy-hidden"), &ids);
    same_with_file(&person, &example);
    let judge = [&*plan, "--expect", "1", "--reason", "不要"];
    let fix = json!({"action": "scope", "target": k, "reason": "狭める", "external": "public"})
        .to_string();
    // 利用者の判断としても記録できない。断る返事には、採用と同じに、対象の知識を示す
    let file = place.path("ai.jsonl");
    let line = "{\"ai\": {\"all\": \"allow\", \"except\": {}}}\n";
    fs::write(&file, line).unwrap();
    let hider = hider.set("KBP_AI", &format!("@{file}"));
    let wanted = json!({"rule": "KBP-7", "refs": [k], "missing": [], "next": ["inbox"]});
    let told = |error: &Value| {
        for (name, own) in wanted.as_object().unwrap() {
            assert_eq!(&error[name], own, "{error}");
        }
    };
    for op in ["accept", "return", "reject"].map(|own| format!("proposal {own}")) {
        let given = if op.ends_with("accept") { 3 } else { 5 };
        let args = [&judge[..given], &PROXY].concat();
        let error = hider.refused(&op, &args, None, "needs_person");
        told(&error);
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), line);
    for who in [&hider, &agent(&place, AGENT)] {
        who.refused("proposal accept", &judge[..3], None, "needs_person");
        told(&who.refused("proposal return", &judge, None, "needs_person"));
        told(&who.refused("proposal reject", &judge, None, "needs_person"));
        told(&who.refused("proposal revise", &[&plan], Some(&fix), "needs_person"));
        told(&who.refused("proposal withdraw", &[&plan], None, "needs_person"));
    }
    for (op, args, input) in [
        ("withdraw", &judge[..1], None),
        ("revise", &judge[..1], Some(&*fix)),
        ("return", &judge[..], None),
    ] {
        let args = [args, &PERSON].concat();
        let error = person.refused(&format!("proposal {op}"), &args, input, "blocked");
        let message = error["message"].as_str().unwrap();
        assert!(message.contains("戻すなら採用し、伏せたままにするなら却下する"));
        assert_eq!(error["rule"], "KBP-7");
    }
    person.ok("proposal reject", &[&judge[..], &PERSON].concat(), None);
    assert_eq!(values(&place, &k).0, codex);

    // 重ねて伏せると、同じ変更案を直す。却下した分は、もう尋ねない
    let (_, first) = hide(&hider, &k, &["--ai", "allow,agy=deny", "--reason", "初め"]);
    let (done, second) = hide(&hider, &k, &["--ai", "allow,gpt-5=deny", "--reason", "次"]);
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_eq!(second, first.replace("@1", "@2"));
    let items = done["data"]["items"].as_array().unwrap();
    let last = items.last().unwrap();
    assert_eq!((&last["made"], &last["rev"]), (&json!(false), &json!(2)));
    let shown = person.ok("proposal show", &[&[&*second][..], &PERSON].concat(), None);
    assert_eq!(shown["data"]["reason"], "次\n初め");
    assert_eq!(accept(&place, &first, "1")["error"]["code"], "conflict");
    // 本人が改訂しても、前からの不可は決めていないので、今の版で尋ね続ける
    let next = propose(&hider, "revise", "次", json!({"target": k, "impact": "大"}));
    let done = accept(&place, &next, "1");
    let third = second.replace("@2", "@3");
    assert_eq!(asked(&done), Some(third.clone()));
    let k = k.replace("@1", "@2");
    assert_eq!(waiting(&place), [(third.clone(), k.clone())]);
    assert_eq!(accept(&place, &third, "3")["ok"], true);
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
    // 知識を作った変更案も、知識と一緒に伏せてある。値の変わった前の版と、直した版は、二度は数えない
    assert_eq!(done["more"]["withheld"], 3);
    assert!(!done.to_string().contains(bare(k)));
    let args = [&["--ai", "allow,gpt-5=deny"][..], &PERSON].concat();
    assert!(hide(&person, entry, &args).1.is_some());
}

/// KBP-7、8。影響が「大」の知識が、採用で前より厳しくなれば、採用の前と後に示し、知らせて、戻すかを人に尋ねる。変更案だけを厳しくしても、
/// 制限のある投入を挙げても、制限のある会話で書いても、置き換えても同じ。人が本人として採用したときは、知らせるだけにする
#[test]
fn kbp_7_an_adoption_that_hides_is_shown_and_asked() {
    let place = place();
    let (own, other, person) = (agent(&place, AGENT), agent(&place, OTHER), place.with(&[]));
    let args = ["--body", "話", "--ai", "allow,codex=deny"];
    let made = own.ok("capture", &args, None);
    let entry = made["data"]["items"][0]["ref"].as_str().unwrap();
    let file = place.path("ai.jsonl");
    fs::write(
        &file,
        "{\"ai\": {\"all\": \"allow\", \"except\": {\"codex\": \"deny\"}}}\n",
    )
    .unwrap();
    let talking = own.clone().set("KBP_AI", &format!("@{file}"));
    let [open, codex] = [except("allow", &[]), except("allow", &[("codex", "deny")])];
    let field = |plan: &str| {
        let shown = other.ok("proposal show", &[plan], None);
        let all = shown["data"]["changes"].as_array().unwrap().clone();
        all.into_iter().find(|own| own["field"] == "ai")
    };
    for (way, impact) in [
        ("変更案", "大"),
        ("投入", "大"),
        ("会話", "大"),
        ("置き換え", "大"),
        ("投入", "通常"),
        ("狭めない", "大"),
    ] {
        // 本人の採用は、改訂と置き換えで一度ずつ見る
        let both = matches!(way, "変更案" | "置き換え");
        for itself in [false, true].into_iter().filter(|own| both || !own) {
            let high = [Impact::Normal, Impact::High][usize::from(impact == "大")];
            let k = version(&place, None, "元", high);
            let mut more = json!({"target": k, "impact": impact, "body": "直した本文"});
            if way == "投入" {
                more["basis"] = json!([entry]);
            }
            let plan = match way {
                "置き換え" => {
                    let more = json!({"replaces": [k], "impact": impact, "basis": [entry]});
                    propose(&own, "new", "元", more)
                }
                "会話" => propose(&talking, "revise", "元", more),
                _ => propose(&own, "revise", "元", more),
            };
            let mut rev = "1";
            if way == "変更案" {
                assert_eq!(field(&plan), None);
                hide(&own, &plan, &["--ai", "allow,codex=deny"]);
                rev = "2";
            }
            let wanted = json!({"field": "ai", "before": open, "after": codex});
            let narrowed = way != "狭めない";
            assert_eq!(field(&plan), narrowed.then_some(wanted), "{way}");
            if way == "置き換え" {
                let items = person.ok("inbox", &PERSON, None)["data"]["items"].take();
                let item = items
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|own| own["ref"] == *plan);
                let before = item.unwrap()["before"].as_str().unwrap();
                assert_eq!(
                    before,
                    format!("ai: {{\"all\": \"allow\", \"except\": {{}}}}\n{k}")
                );
                let after = item.unwrap()["after"].as_str().unwrap();
                assert!(
                    after.contains("ai: {\"all\": \"allow\", \"except\": {\"codex\": \"deny\"}}")
                );
            }
            let args = [&*plan, "--expect", rev];
            let done = match (itself, way) {
                (true, _) => person.ok("proposal accept", &[&args[..], &PERSON].concat(), None),
                (_, "変更案" | "会話") => other.ok("proposal accept", &args, None),
                _ => own.ok("proposal accept", &[&args[..], &PROXY].concat(), None),
            };
            let made = done["data"]["items"][1]["ref"].as_str().unwrap();
            let why = "作った版を、元にした資料か会話の値に合わせ、codex に送れない値にした";
            let wanted = if narrowed { vec![(made, why)] } else { vec![] };
            assert_eq!(told(&done, "stricter_applied"), wanted, "{way}");
            let ask = asked(&done);
            assert_eq!(
                ask.is_some(),
                narrowed && impact == "大" && !itself,
                "{way}"
            );
            // 終わった変更案では、比べない
            assert_eq!(field(&plan), None);
            let Some(ask) = ask else {
                continue;
            };
            assert_eq!(told(&done, "restore_proposed")[0].0, made);
            let shown = own.ok("proposal show", &[&ask], None)["data"].take();
            let what = if way == "置き換え" { way } else { "改訂" };
            let reason =
                format!("{what}の採用で、元にした資料か会話の値に合わせて厳しくなった（{plan}）");
            assert_eq!(
                (&shown["reason"], &shown["target"]["ref"], &shown["ai"]),
                (&json!(reason), &json!(made), &codex)
            );
            let change = json!([{"field": "ai", "before": codex, "after": open}]);
            assert_eq!(shown["changes"], change);
            // 対象の知識から、変更案をたどれる
            assert_eq!(shown["basis"][0]["ref"], *made);
            let linked = person.ok("links", &[&[made][..], &PERSON].concat(), None);
            assert!(
                linked["data"]["results"][0]["items"]
                    .to_string()
                    .contains(&*ask)
            );
            let done = accept(&place, &ask, "1");
            assert_eq!(done["data"]["items"][1]["ai"], open);
        }
    }
}

/// KBP-7、32。代理の採用を取り消して、影響が「大」の知識が有効に戻るとき、採用の後に不可になった分があれば、戻すかを尋ねる。廃止、
/// 影響を下げる改訂、置き換えのどれでも同じ。採用の前からの不可と、影響が「通常」のものは、尋ねない
#[test]
fn kbp_7_a_cancelled_adoption_asks_about_what_was_hidden_since() {
    let place = place();
    let (own, person) = (agent(&place, AGENT), place.with(&[]));
    for (way, impact, hides) in [
        ("retire", Impact::High, true),
        ("revise", Impact::High, true),
        ("new", Impact::High, true),
        ("retire", Impact::High, false),
        ("retire", Impact::Normal, true),
    ] {
        let k = version(&place, None, "元", impact);
        // 採用の前からの不可は、人が知っている
        person.ok(
            "visibility",
            &[&[&*k, "--ai", "allow,agy=deny"][..], &PERSON].concat(),
            None,
        );
        let more = match way {
            "new" => json!({"replaces": [k]}),
            _ => json!({"target": k}),
        };
        let plan = propose(&own, way, "元の次", more);
        let args = [&[&*plan, "--expect", "1"][..], &PROXY].concat();
        assert_eq!(asked(&own.ok("proposal accept", &args, None)), None);
        if hides {
            // 有効でないか、影響が「通常」の間は、尋ねない
            let bare = k.split('@').next().unwrap();
            assert_eq!(hide(&own, bare, &["--ai", "allow,codex=deny"]).1, None);
        }
        let shown = own.ok("proposal show", &[&plan], None);
        let record = &shown["data"]["decisions"][0]["record"];
        let input = json!({"items": [{"record": record, "action": "cancel", "reason": "まだ"}]});
        let done = person.ok("review", &PERSON, Some(&input.to_string()));
        let ask = asked(&done);
        assert_eq!(ask.is_some(), hides && impact == Impact::High, "{way}");
        let Some(ask) = ask else {
            continue;
        };
        let back = match way {
            "revise" => k.replace("@1", "@3"),
            _ => k,
        };
        assert_eq!(told(&done, "restore_proposed")[0].0, back, "{way}");
        let [agy, both] = [
            &[("agy", "deny")][..],
            &[("agy", "deny"), ("codex", "deny")],
        ]
        .map(|own| except("allow", own));
        let shown = own.ok("proposal show", &[&ask], None)["data"].take();
        let change = json!([{"field": "ai", "before": both, "after": agy}]);
        assert_eq!(shown["changes"], change);
        assert!(shown["reason"].as_str().unwrap().contains(&*plan));
        let done = accept(&place, &ask, "1");
        assert_eq!(done["data"]["items"][1]["ai"], agy);
    }
}

/// KBP-11。「元に戻す」変更案の理由には、判断した変更案の参照を書くので、その変更案を送れない相手には、知識を送れても返さない。
/// 本文の元には、対象の知識だけを示す
#[test]
fn kbp_11_a_reason_naming_a_closed_proposal_is_closed_too() {
    let place = place();
    let own = agent(&place, AGENT);
    let k = version(&place, None, "元", Impact::High);
    let file = place.path("ai.jsonl");
    let line = "{\"ai\": {\"all\": \"allow\", \"except\": {\"codex\": \"deny\"}}}\n";
    fs::write(&file, line).unwrap();
    let talking = own.clone().set("KBP_AI", &format!("@{file}"));
    let plan = propose(&talking, "retire", "", json!({"target": k}));
    let args = [&[&*plan, "--expect", "1"][..], &PROXY].concat();
    own.ok("proposal accept", &args, None);
    hide(&own, &k, &["--ai", "allow,agy=deny"]);
    let shown = own.ok("proposal show", &[&plan], None);
    let record = &shown["data"]["decisions"][0]["record"];
    let input = json!({"items": [{"record": record, "action": "cancel", "reason": "まだ"}]});
    let input = input.to_string();
    let ask = asked(&place.with(&[]).ok("review", &PERSON, Some(&input))).unwrap();

    let codex = own.clone().set("KBP_FOR", "ai:codex");
    codex.ok("show", &[&k], None);
    codex.refused("proposal show", &[&ask], None, "withheld");
    assert!(
        !codex
            .ok("links", &[&k], None)
            .to_string()
            .contains(bare(&plan))
    );
    let shown = own.ok("proposal show", &[&ask], None)["data"].take();
    assert!(shown["reason"].as_str().unwrap().contains(&*plan));
    let both = except("allow", &[("agy", "deny"), ("codex", "deny")]);
    assert_eq!(shown["ai"], both);
    let basis = shown["basis"].as_array().unwrap();
    assert_eq!((basis.len(), &basis[0]["ref"]), (1, &json!(k)));
    // 直した版の理由にも、前の理由が続くので、同じに返さない
    let next = hide(&own, &k, &["--ai", "allow,gpt-5=deny"]).1.unwrap();
    let shown = own.ok("proposal show", &[&next], None);
    assert!(shown["data"]["reason"].as_str().unwrap().contains(&*plan));
    codex.refused("proposal show", &[&next], None, "withheld");
    codex.ok("show", &[&k], None);
}

/// 人が、変更案を見る。更新番号と、`ai` の前と後
fn seen(place: &Place, plan: &str) -> (String, Option<(Value, Value)>) {
    let args = [&[plan][..], &PERSON].concat();
    let shown = place.with(&[]).ok("proposal show", &args, None)["data"].take();
    let mut all = shown["changes"].as_array().unwrap().iter();
    let ai = all.find(|own| own["field"] == "ai");
    let ai = ai.map(|own| (own["before"].clone(), own["after"].clone()));
    (shown["rev"].to_string(), ai)
}

fn reject(place: &Place, plan: &str, rev: &str) -> Value {
    let args = [&[plan, "--expect", rev, "--reason", "不要"][..], &PERSON].concat();
    place.with(&[]).call("proposal reject", &args, None)
}

/// KBP-7。一部だけが戻った後に、また伏せられたら、見たときの更新番号では却下できない。却下で認めた範囲から外れるのは、見た分だけ
#[test]
fn kbp_7_a_rejection_covers_only_what_the_person_saw() {
    let place = place();
    let own = agent(&place, AGENT);
    let [open, gemini, both] = [
        &[][..],
        &[("gemini", "deny")],
        &[("codex", "deny"), ("gemini", "deny")],
    ]
    .map(|own| except("allow", own));
    let k = version(&place, None, "元", Impact::High);
    let hidden = ["--ai", "allow,codex=deny,gemini=deny"];
    let first = hide(&own, &k, &hidden).1.unwrap();
    let part = wide(&own, &k, gemini.clone());
    let second = asked(&accept(&place, &part, "1")).unwrap();
    assert_eq!(second, first.replace("@1", "@2"));
    let (rev, ai) = seen(&place, &second);
    assert_eq!(ai, Some((gemini, open.clone())));
    let shown = own.ok("proposal show", &[&second], None);
    let why = format!("別の変更案の採用で、一部だけが元に戻った（{part}）");
    assert!(shown["data"]["reason"].as_str().unwrap().starts_with(&why));

    let third = hide(&own, &k, &CODEX).1.unwrap();
    assert_eq!(reject(&place, &second, &rev)["error"]["code"], "conflict");
    assert_eq!(waiting(&place), [(third.clone(), k.clone())]);
    let (rev, ai) = seen(&place, &third);
    assert_eq!(ai, Some((both.clone(), open)));
    // 見直して却下すれば、両方とも、もう尋ねない
    assert_eq!(reject(&place, &third, &rev)["ok"], true);
    assert_eq!(hide(&own, &k, &["--external", "none"]).1, None);
    let agy = hide(&own, &k, &["--ai", "allow,agy=deny"]).1.unwrap();
    assert_eq!(seen(&place, &agy).1.unwrap().1, both);
}

/// KBP-7。見た後に知識が緩んだら、それを対象に挙げた変更案は、見たときの更新番号では採用できない。見直すと、狭まることが出る
#[test]
fn kbp_7_an_adoption_covers_only_what_the_person_saw() {
    adoption_after_a_look("revise", |k| json!({"target": k, "impact": "大"}));
}

/// 置き換える知識に挙げた変更案も同じ
#[test]
fn kbp_7_a_replacement_covers_only_what_the_person_saw() {
    adoption_after_a_look("new", |k| json!({"replaces": [k], "impact": "大"}));
}

fn adoption_after_a_look(way: &str, more: impl Fn(&str) -> Value) {
    let place = place();
    let own = agent(&place, AGENT);
    let [open, codex] = [except("allow", &[]), except("allow", &[("codex", "deny")])];
    let k = version(&place, None, "元", Impact::High);
    let ask = hide(&own, &k, &CODEX).1.unwrap();
    let [next, back, gone] = ["次", "戻", "却"].map(|mark| propose(&own, way, mark, more(&k)));
    let args = [&*back, "--expect", "1", "--reason", "直す"];
    let args = [&args[..], &PERSON].concat();
    place.with(&[]).ok("proposal return", &args, None);
    assert_eq!(reject(&place, &gone, "1")["ok"], true);
    assert_eq!(seen(&place, &next), ("1".into(), None));

    assert_eq!(accept(&place, &ask, "1")["ok"], true);
    assert_eq!(accept(&place, &next, "1")["error"]["code"], "conflict");
    // 差し戻しも上がり、終わったものは上がらない
    let revs = own.ok("resolve", &[&back, &gone], None)["data"]["items"].take();
    assert_eq!([&revs[0]["rev"], &revs[1]["rev"]], [3, 2]);
    assert_eq!(seen(&place, &next), ("2".into(), Some((open, codex))));
    // 見て採用したので、もう尋ねない
    assert_eq!(asked(&accept(&place, &next, "2")), None);
    assert_eq!(waiting(&place), []);
}

/// KBP-11。取り下げた訳は、それで分かる新しい版を送れない相手には示さない
#[test]
fn kbp_11_a_withdrawal_does_not_tell_of_a_closed_version() {
    let place = place();
    let own = agent(&place, AGENT);
    let args = ["--body", "話", "--ai", "allow,codex=deny"];
    let made = own.ok("capture", &args, None);
    let entry = made["data"]["items"][0]["ref"].as_str().unwrap();
    let k = version(&place, None, "元", Impact::High);
    let ask = hide(&own, &k, &["--ai", "allow,agy=deny"]).1.unwrap();
    let low = propose(&own, "revise", "元", json!({"target": k, "basis": [entry]}));
    let done = record(&own, &low);
    withdrawn(&place, &done, &ask, "「通常」に下がった");
    let codex = own.clone().set("KBP_FOR", "ai:codex");
    let shown = codex.ok("proposal show", &[&ask], None)["data"].take();
    let last = &shown["decisions"][0];
    assert_eq!(
        (&last["result"], &last["reason"]),
        (&json!("withdrawn"), &Value::Null)
    );
    let hidden = shown["hidden"].as_array().unwrap();
    assert!(hidden.contains(&json!("decisions.0.reason")), "{shown}");
}
