//! 公開範囲を変える操作（`visibility`）を、約束の例と、`docs/detail.md` の8章、11章、12章の決まりで確かめる。

mod common;

use std::fs;

use common::example::{example, replaced, same, same_with_file, write_ai_file};
use common::world::{self, ADMIN, AGENT, OTHER, propose, prove, version};
use common::{Caller, Place, copy_folder};
use kbp_rules::knowledge::{Impact, Proof};
use serde_json::{Value, json};

const REPORT: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCVF";
/// codex には送れない資料
const CLOSED: &str = "wmh:report/01QAP5HDR08GWY8J32Q1ECDN67";
const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];
const CODEX: &str = "allow,codex=deny";
const ROLES: [Proof; 4] = [Proof::Origin, Proof::Case, Proof::Support, Proof::Applied];

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    world::read_from_peer(&place, REPORT, None);
    world::read_from_peer(&place, CLOSED, Some("codex"));
    place
}

fn agent<'a>(place: &'a Place, who: &str, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", who), ("KBP_FOR", reader)])
}

fn bare(own: &str) -> &str {
    own.split('@').next().unwrap()
}

/// 変わったものの、参照、状態、更新番号
fn items(own: &Value) -> Vec<(&str, &str, u64)> {
    let all = own["data"]["items"].as_array().unwrap().iter();
    all.map(|own| {
        let [obj, state] = ["ref", "state"].map(|name| own[name].as_str().unwrap());
        (obj, state, own["rev"].as_u64().unwrap_or(0))
    })
    .collect()
}

fn refs(own: &Value) -> Vec<&str> {
    items(own).iter().map(|own| own.0).collect()
}

fn denies(own: &Value, name: &str) -> bool {
    own["ai"]["except"][name] == "deny" || own["ai"]["all"] == "deny"
}

/// 例の参照を、実際のものに替える。指した対象の後の並びは、決まっていないので、参照の順にそろえる
fn staged(name: &str, ids: &[(&str, &str)]) -> Value {
    let id = |own: &str| own.split(['/', '@']).nth(1).unwrap().to_owned();
    let mut own = example(name);
    for (from, to) in ids
        .iter()
        .filter(|own| example(name).to_string().contains(own.0))
    {
        own = replaced(&own, &[(from, &id(to))]);
    }
    if let Some(all) = own
        .pointer_mut("/stdout/data/items")
        .and_then(Value::as_array_mut)
    {
        all[1..].sort_by_key(|own| own["ref"].to_string());
    }
    own
}

/// 約束の例のすべて
#[test]
fn visibility_matches_the_examples() {
    let place = place();
    let [author, other] = [AGENT, OTHER].map(|who| agent(&place, who, "ai:claude"));
    let more = |of: &str, n: usize| {
        ROLES[..n]
            .iter()
            .for_each(|role| prove(&place, of, &[(REPORT, *role, "", None)]))
    };
    let known = |mark: &str| version(&place, None, mark, Impact::Normal);
    let [first, k2, k5] = ["撮影日", "割合", "預かり"].map(known);
    more(&k2, 1);
    let k3 = version(&place, None, "元の写真", Impact::High);
    more(&k3, 2);
    let retire = world::plan("retire", "", json!({"target": k3}));
    let p2 = world::add(&author, &[], &retire);
    author.ok("proposal revise", &[&p2], Some(&retire.to_string()));
    world::deny_codex(&place, ADMIN, &k5);
    let revise =
        |target: &str, mark: &str| propose(&author, "revise", mark, json!({"target": target}));
    let [p6, p7] = ["六", "七"].map(|mark| revise(&first, mark));
    other.ok("proposal accept", &[&p7, "--expect", "1"], None);
    let k1 = first.replace("@1", "@2");
    more(&k1, 4);
    let p1 = revise(&k1, "一");
    // codex には送れないので、件数だけになる
    propose(&author, "new", "九", json!({"basis": [k1, CLOSED]}));

    let ids = [
        ("01QAP6EQ80VG2FJF7161CT8TCR", &*k1),
        ("01QAP8B4V0PA7TBGHJ8K8T0XH7", &p1),
        ("01QAP711608Q4501D3AJ2JVEKR", &p6),
        ("01QAP85N20EQQAQWJ11MN8KJYA", &p7),
        ("01QAP6P1M0F3AADN9MSQ0EH7WR", &k2),
        ("01QAP6SPT0GGHTZ1X9J5EK0YYZ", &k5),
        ("01QAP5WDA0RTFV0V8ZCQZMGR7F", &k3),
        ("01QAP8CZE0CQCG8T4KDM7D87J7", &p2),
    ];
    let run = |name: &str| {
        let copy = Place::new();
        copy_folder(&place.dir, &copy.dir);
        let own = staged(name, &ids);
        let done = match own["ai_file"].is_null() {
            true => same(&copy.with(&[]), &own),
            false => same_with_file(&copy.with(&[]), &own),
        };
        (copy, own, done)
    };
    let (copy, own, done) = run("visibility.codex");
    assert_eq!(same_with_file(&copy.with(&[]), &own), done);
    run("visibility.ok");
    // 作った変更案のIDは、呼ぶたびに新しい
    let copy = Place::new();
    copy_folder(&place.dir, &copy.dir);
    let own = staged("visibility.high-impact", &ids);
    let sent = own["argv"].as_array().unwrap()[1..].iter();
    let sent: Vec<&str> = sent.map(|own| own.as_str().unwrap()).collect();
    write_ai_file(
        &copy.with(&[]),
        own["ai_file"]["before"].as_array().unwrap(),
    );
    let mut caller = copy.with(&[]);
    for (name, value) in own["env"].as_object().unwrap() {
        caller = caller.set(name, value.as_str().unwrap());
    }
    let done = caller.reply("visibility", &sent, Some(&own["input"].to_string()));
    let made = done["data"]["items"][2]["ref"].as_str().unwrap();
    let own = replaced(
        &own,
        &[(
            "01QAP8QZ006MC3EGMF115F859Q",
            made.split(['/', '@']).nth(1).unwrap(),
        )],
    );
    assert_eq!(same_with_file(&copy.with(&[]), &own), done);
    run("visibility.loosen-agent");
    run("visibility.loosen-knowledge");
    let note = place.db().with_file_name("backups").join("after.jsonl");
    let mut locked = fs::metadata(&note).unwrap().permissions();
    let open = locked.clone();
    locked.set_readonly(true);
    fs::set_permissions(&note, locked).unwrap();
    same_with_file(&place.with(&[]), &staged("visibility.note-failed", &ids));
    fs::set_permissions(&note, open).unwrap();
}

/// 版を省けば、すべての版に効き、今の版の1件にまとめる。今の版が変わらなくても返す。自分のプロバイダを不可にしても、返事が返り、
/// 後で変わっても、送り直しには同じ返事を返す
#[test]
fn an_agent_can_hide_from_itself_and_still_gets_the_reply() {
    let place = place();
    let own = agent(&place, AGENT, "ai:codex");
    let first = version(&place, None, "元", Impact::Normal);
    let entry = own.ok("capture", &["--body", "次に使う話"], None);
    let entry = refs(&entry)[0].to_owned();
    let k = version(&place, Some(&first), "次", Impact::Normal);
    let taken = propose(&own, "new", "写し", json!({"basis": [entry]}));
    own.ok("visibility", &[&k, "--ai", CODEX], None);
    // 今の版は、もう不可。前の版だけが変わる
    let human = place.with(&[]);
    let args = [&[bare(&k), "--ai", CODEX][..], &PERSON].concat();
    let done = human.ok("visibility", &args, None);
    assert_eq!(items(&done), [(&*k, "current", 4)]);
    // 何も変わらなければ、番号も上がらない
    assert_eq!(
        items(&human.ok("visibility", &args, None)),
        [(&*k, "current", 4)]
    );

    let sent = [
        &*entry,
        "--ai",
        "deny",
        "--op",
        "01QAP8QZ00YYPN7BZNJT28ZW04",
    ];
    let done = own.ok("visibility", &sent, None);
    assert_eq!(refs(&done), [&*entry, &taken]);
    assert!(
        done["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|own| denies(own, "codex"))
    );
    let args = [&[&*entry, "--ai", "allow"][..], &PERSON].concat();
    human.ok("visibility", &args, None);
    assert_eq!(own.ok("visibility", &sent, None), done);
}

/// KBP-11。送れない対象は断り、渡された参照のほかは示さない。送れない前の版だけが緩くなる値なら、何も変わらないときと同じに答える
#[test]
fn kbp_11_a_hidden_version_does_not_change_the_answer() {
    let place = place();
    let codex = agent(&place, AGENT, "ai:codex");
    let first = version(&place, None, "元", Impact::Normal);
    let k = version(&place, Some(&first), "次", Impact::Normal);
    let hide = |own: &str| {
        let args = [&[own, "--ai", CODEX][..], &PERSON].concat();
        place.with(&[]).ok("visibility", &args, None);
    };
    hide(&k);
    for (given, shown) in [(&*k, json!([k])), (bare(&k), json!([]))] {
        let error = codex.refused("visibility", &[given, "--ai", "deny"], None, "withheld");
        assert_eq!(error["refs"], shown);
        let told = error["message"].as_str().unwrap();
        assert_eq!(told.contains("示していない対象がある"), shown == json!([]));
    }
    codex.refused(
        "visibility",
        &[&k.replace("@2", "@7"), "--ai", "deny"],
        None,
        "not_found",
    );

    let first = version(&place, None, "元", Impact::Normal);
    let k = version(&place, Some(&first), "次", Impact::Normal);
    let loosen = [bare(&k), "--ai", "allow"];
    let before = codex.ok("visibility", &loosen, None);
    // 前の版を伏せ、伝わった今の版だけを、変更案で戻した形
    hide(&first);
    world::loosen(&place, &k);
    let after = codex.ok("visibility", &loosen, None);
    assert_eq!(
        (refs(&before), &before["more"]),
        (refs(&after), &after["more"])
    );
    agent(&place, AGENT, "ai:claude").refused("visibility", &loosen, None, "needs_person");
    let tight = codex.ok("visibility", &[bare(&k), "--ai", "allow,agy=deny"], None);
    assert_eq!(
        (refs(&tight), &tight["more"]["withheld"]),
        (vec![&*k], &json!(0))
    );
}

/// KBP-11。抜粋だけが変わった知識は、その抜粋を送れるときだけ並べ、ほかは件数にする。送れない資料とのつながりを示さない
#[test]
fn kbp_11_a_holder_is_listed_only_with_a_text_that_was_shown() {
    let place = place();
    let writer = agent(&place, AGENT, "ai:claude");
    let made = |args: &[&str]| {
        let own = writer.ok("capture", &[&["--body", "話"], args].concat(), None);
        refs(&own)[0].to_owned()
    };
    let entry = made(&[]);
    let closed = made(&["--basis", &entry, "--ai", CODEX]);
    let [open, hidden, both] = ["見", "隠", "両"].map(|mark| {
        let k = version(&place, None, mark, Impact::Normal);
        let all = [("見", &entry), ("隠", &closed)];
        for (_, to) in all.iter().filter(|own| own.0 == mark || mark == "両") {
            prove(&place, &k, &[(to, Proof::Case, "話", None)]);
        }
        k
    });
    let copy = Place::new();
    copy_folder(&place.dir, &copy.dir);
    let args = [&*entry, "--ai", "allow,agy=deny"];
    let done = agent(&place, OTHER, "ai:codex").ok("visibility", &args, None);
    // 送れない投入と、その抜粋だけを持つ知識
    assert_eq!(done["more"]["withheld"], 2);
    assert_eq!(refs(&done).len(), 3);
    assert!(
        [&entry, &open, &both]
            .iter()
            .all(|own| refs(&done).contains(&&***own))
    );
    let done = agent(&copy, OTHER, "ai:claude").ok("visibility", &args, None);
    assert!(refs(&done).contains(&&*hidden) && done["more"]["withheld"] == 0);
    // 伝わった先は、参照の文字の順
    assert!(refs(&done)[1..].is_sorted(), "{done}");
}

/// 直に指した変更案の前の版だけが変わったら、今の版は並べない。伝わって変われば並べる
#[test]
fn an_unchanged_version_of_a_named_proposal_is_not_listed() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let plan = |body| world::plan("new", "元", json!({"body": body}));
    let first = world::add(&own, &[], &plan("一つ目"));
    own.ok(
        "proposal revise",
        &[&first],
        Some(&plan("二つ目").to_string()),
    );
    let second = first.replace("@1", "@2");
    let hide = |own: &Caller, ai: &str| {
        let done = own.ok("visibility", &[&first, "--ai", ai], None);
        refs(&done)
            .iter()
            .map(|own| own.to_string())
            .collect::<Vec<_>>()
    };
    own.ok("visibility", &[&second, "--ai", CODEX], None);
    assert_eq!(hide(&own, CODEX), [&*first]);
    assert_eq!(hide(&own, "allow,agy=deny"), [&*first, &*second]);
}

/// KBP-11。会話の値のファイルを読めないか、理由に鍵の形があれば、理由を付けた操作は、送れない前の版だけが変わるときも、何も変わらないときも、同じに断る
#[test]
fn kbp_11_a_refused_reason_does_not_tell_what_would_change() {
    let place = place();
    let blind = agent(&place, AGENT, "ai:codex").set("KBP_AI", "@ない/ai.jsonl");
    let secret = format!("sk-{}", "a1B2".repeat(12));
    let args = ["--ai", "allow,agy=deny"];
    for changes in [false, true] {
        let first = version(&place, None, "元", Impact::Normal);
        let k = version(&place, Some(&first), "次", Impact::Normal);
        let person = |own: &str, ai: &str| {
            let args = [&[own, "--ai", ai][..], &PERSON].concat();
            place.with(&[]).ok("visibility", &args, None);
        };
        person(&k, "allow,agy=deny");
        person(
            &first,
            if changes {
                CODEX
            } else {
                "allow,codex=deny,agy=deny"
            },
        );
        world::loosen(&place, &k);
        person(&k, "allow,agy=deny");
        for (why, code) in [("訳", "unavailable"), (&*secret, "blocked")] {
            let who = if code == "blocked" {
                blind.clone().unset("KBP_AI")
            } else {
                blind.clone()
            };
            let args = [&[bare(&k)], &args[..], &["--reason", why]].concat();
            who.refused("visibility", &args, None, code);
        }
    }
}

/// KBP-11。印が付いて変わった知識は、送れれば1件だけ並び、送れなければ件数に1だけ入る。どちらにも入らないことも、両方に入ることもない。
/// 送り直しでも同じ
#[test]
fn kbp_11_a_marked_knowledge_is_listed_or_counted_once() {
    let place = place();
    let writer = agent(&place, AGENT, "ai:claude");
    let person = place.with(&[]);
    let made = writer.ok("capture", &["--body", "話"], None);
    let entry = refs(&made)[0].to_owned();
    let known = |mark: &str| {
        let plan = propose(&writer, "new", mark, json!({"basis": [entry]}));
        let args = [&[&*plan, "--expect", "1"], &PERSON[..]].concat();
        let done = person.ok("proposal accept", &args, None);
        refs(&done)[1].to_owned()
    };
    let (hidden, open) = (known("隠"), known("見"));
    writer.ok("visibility", &[&hidden, "--ai", CODEX], None);
    let marks = |own: &str| {
        let got = person.ok("show", &[&[own][..], &PERSON].concat(), None);
        got["data"]["items"][0]["detail"]["marks"].clone()
    };
    assert_eq!([marks(&hidden), marks(&open)], [json!([]), json!([])]);
    let run = |who: &str, reader: &str| {
        let copy = Place::new();
        copy_folder(&place.dir, &copy.dir);
        let own = match reader {
            "human" => copy.with(&[]),
            _ => agent(&copy, who, reader),
        };
        let mut args = vec![&*entry, "--ai", "allow,agy=deny"];
        args.extend(["--op", "01QAP8QZ00YYPN7BZNJT28ZW04"]);
        if reader == "human" {
            args.extend(PERSON);
        }
        let done = own.ok("visibility", &args, None);
        assert_eq!(own.ok("visibility", &args, None), done);
        let shown = copy.with(&[]);
        for k in [&hidden, &open] {
            let got = shown.ok("show", &[&[&**k][..], &PERSON].concat(), None);
            assert_eq!(got["data"]["items"][0]["detail"]["marks"], json!(["scope"]));
        }
        done
    };
    // 投入、二つの変更案、二つの知識
    let all = |own: &Value| {
        let listed = refs(own);
        let count = |k: &str| listed.iter().filter(|own| **own == k).count();
        let withheld = own["more"]["withheld"].as_u64().unwrap();
        ([count(&hidden), count(&open)], listed.len(), withheld)
    };
    let codex = run(OTHER, "ai:codex");
    assert_eq!(all(&codex), ([0, 1], 4, 1));
    assert!(!codex.to_string().contains(bare(&hidden)));
    for (who, reader) in [(OTHER, "ai:claude"), (ADMIN, "human")] {
        assert_eq!(all(&run(who, reader)), ([1, 1], 5, 0), "{reader}");
    }
}

/// KBP-7、9。知識のほかは、人が本人としてだけ緩められる。そのものだけが緩み、先へは伝わらない。厳しい所のある値は、緩い所を
/// 変えずに、厳しくする
#[test]
fn kbp_9_only_a_person_loosens_and_only_that_one() {
    let place = place();
    let (own, person) = (agent(&place, AGENT, "ai:claude"), place.with(&[]));
    let made = own.ok("capture", &["--body", "話", "--ai", CODEX], None);
    let entry = refs(&made)[0];
    let taken = propose(&own, "new", "写し", json!({"basis": [entry]}));
    let loosen = [entry, "--ai", "allow"];
    let error = own.refused("visibility", &loosen, None, "needs_person");
    assert_eq!(
        (&error["rule"], &error["next"]),
        (&json!("KBP-7"), &json!([]))
    );
    person.refused(
        "visibility",
        &[&loosen[..], &["--as", ADMIN, "--for", "ai:claude"]].concat(),
        None,
        "needs_person",
    );
    let k = version(&place, None, "元", Impact::Normal);
    world::deny_codex(&place, ADMIN, &k);
    let both = [&[&*k][..], &loosen, &PERSON].concat();
    let error = person.refused("visibility", &both, None, "blocked");
    assert_eq!(error["refs"], json!([k]));

    let done = person.ok("visibility", &[&loosen[..], &PERSON].concat(), None);
    assert_eq!(items(&done), [(entry, "unhandled", 2)]);
    let shown = person.ok("resolve", &[&[entry, &*taken][..], &PERSON].concat(), None);
    let denied: Vec<_> = shown["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|own| denies(own, "codex"))
        .collect();
    assert_eq!(denied, [false, true]);
    let done = own.ok("visibility", &[&k, "--ai", "allow,agy=deny"], None);
    let now = &done["data"]["items"][0];
    assert!(denies(now, "codex") && denies(now, "agy"));
}

/// 抜粋だけに伝わったときは、それを持つ知識を返す。会話の値のファイルを読めなければ、理由だけが書けない。変えられないものは断る
#[test]
fn what_cannot_be_changed_is_refused_and_excerpts_name_their_holder() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let made = own.ok("capture", &["--body", "一行目の話"], None);
    let entry = refs(&made)[0];
    let k = version(&place, None, "元", Impact::Normal);
    prove(&place, &k, &[(entry, Proof::Case, "一行目の話", None)]);
    let blind = own.clone().set("KBP_AI", "@ない/ai.jsonl");
    let tight = [entry, "--ai", CODEX];
    let reason = [&tight[..], &["--reason", "外の話が入っている"]].concat();
    let error = blind.refused("visibility", &reason, None, "unavailable");
    assert!(error["message"].as_str().unwrap().contains("理由を省けば"));
    let done = blind.ok("visibility", &tight, None);
    assert_eq!(items(&done), [(entry, "unhandled", 2), (&*k, "current", 3)]);
    assert_eq!(
        done["data"]["items"][1]["ai"],
        json!({"all": "allow", "except": {}})
    );

    let line = format!("{entry}#line=1");
    for args in [
        &[REPORT, "--ai", "deny"][..],
        &[&line, "--ai", "deny"],
        &[entry],
        &["だれか", "--ai", "deny"],
    ] {
        own.refused("visibility", args, None, "invalid_input");
    }
    let secret = format!("sk-{}", "a1B2".repeat(12));
    let args = [entry, "--ai", "deny", "--reason", &secret];
    own.refused("visibility", &args, None, "blocked");
    // 資料には、更新番号がない
    let made = json!({"class": "tool", "title": "道具", "summary": "用途", "place": "tool"});
    let made = own.ok("source add", &[], Some(&made.to_string()));
    let done = own.ok(
        "visibility",
        &[bare(refs(&made)[0]), "--external", "none", "--ai", "deny"],
        None,
    );
    assert_eq!(items(&done), [(refs(&made)[0], "available", 0)]);
}

/// KBP-34。控えの後に、実際の操作で厳しくしたものは、今のDBが読めても読めなくても、戻した後も不可のまま
#[test]
fn kbp_34_a_denial_after_the_backup_survives_a_restore() {
    for broken in [false, true] {
        let place = place();
        let (own, person) = (agent(&place, AGENT, "ai:claude"), place.with(&[]));
        let k = version(&place, None, "元", Impact::Normal);
        let next = propose(&own, "revise", "次", json!({"target": k}));
        let made = own.ok("backup create", &[], None);
        let id = made["data"]["backup"]["id"].as_str().unwrap();
        own.ok("visibility", &[bare(&k), "--ai", "allow,claude=deny"], None);
        if broken {
            world::ruin(&place);
        }
        person.ok(
            "backup restore",
            &[&["--backup", id][..], &PERSON].concat(),
            None,
        );
        let shown = person.ok("resolve", &[&[&*k, &*next][..], &PERSON].concat(), None);
        let all = shown["data"]["items"].as_array().unwrap();
        assert!(
            all.iter().all(|own| denies(own, "claude")),
            "{broken} {shown}"
        );
    }
}
