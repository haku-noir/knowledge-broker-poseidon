//! 公開範囲を変える操作（`visibility`）を、約束の例と、`docs/detail.md` の8章、11章、12章の決まりで確かめる。

mod common;

use std::fs;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use common::example::{example, replaced, same, same_with_file, write_ai_file};
use common::world::{self, ADMIN, AGENT, OTHER, propose, prove, version};
use common::{Caller, End, Place, copy_folder};
use kbp_rules::knowledge::{Impact, Proof};
use kbp_rules::visibility::Ai;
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

/// 版が二つある資料と変更案の、前の版、今の版、前の版を元に書いた、影響が「大」の知識
fn twice(place: &Place) -> [[String; 3]; 2] {
    let own = agent(place, AGENT, "ai:claude");
    let run = |op: &str, args: &[&str], input: Value| {
        let done = own.ok(op, args, Some(&input.to_string()));
        refs(&done)[0].to_owned()
    };
    let tool = |mark| json!({"class": "tool", "title": mark, "summary": "用途", "place": "tool"});
    let plan = |mark| world::plan("new", mark, json!({}));
    let source = run("source add", &[], tool("一つ目"));
    let next = run("source version", &[&source], tool("二つ目"));
    let first = run("proposal add", &[], plan("一つ目"));
    let second = run("proposal revise", &[&first], plan("二つ目"));
    [[source, next], [first, second]].map(|[old, now]| {
        let k = world::write(&world::draft("元のある"), Ai::OPEN, &[&old]);
        let k = world::knows(place, None, &k);
        [old, now, k]
    })
}

/// それぞれ、codex に送れないか
fn denied(place: &Place, all: &[String]) -> Vec<bool> {
    let all: Vec<&str> = all.iter().map(|own| &**own).collect();
    let args = [&all[..], &PERSON].concat();
    let shown = place.with(&[]).ok("resolve", &args, None);
    let all = shown["data"]["items"].as_array().unwrap().iter();
    all.map(|own| denies(own, "codex")).collect()
}

/// 資料と変更案も、版を省いて厳しくすれば、すべての版に効き、前の版を元にした知識まで伝わる。返事では、今の版の1件にまとめ、変化は、
/// 変わった版ごとに残す
#[test]
fn an_omitted_version_reaches_what_was_written_from_an_earlier_one() {
    let place = place();
    let own = agent(&place, OTHER, "ai:claude");
    for all in twice(&place) {
        let [_, now, k] = &all;
        let op = world::fresh().to_string();
        let args = [bare(now), "--ai", CODEX, "--op", &op];
        let mut done = Value::Null;
        let mut moved = world::narrowed(&place, || done = own.ok("visibility", &args, None));
        // 終わりは、知識を「元に戻す」変更案
        let [one, two, asked] = items(&done)[..] else {
            panic!("{done}")
        };
        assert_eq!([one.0, two.0, asked.1], [now, k, "open"]);
        assert_eq!(done["warnings"][0]["code"], "restore_proposed");
        assert_eq!(done["more"]["withheld"], 0);
        moved.sort();
        let mut each = all.clone();
        each.sort();
        assert_eq!(moved, each);
        assert_eq!(denied(&place, &all), [true; 3]);
        assert_eq!(own.ok("visibility", &args, None), done);
    }
}

/// 版を付ければ、その版だけに効く。緩めるときは、版を省いても、今の版だけが緩む
#[test]
fn a_given_version_and_loosening_change_only_one_version() {
    let place = place();
    let (own, person) = (agent(&place, AGENT, "ai:claude"), place.with(&[]));
    for all in twice(&place) {
        let [old, now, k] = &all;
        let done = own.ok("visibility", &[now, "--ai", CODEX], None);
        assert_eq!(refs(&done), [now]);
        assert_eq!(denied(&place, &all), [false, true, false]);
        let done = own.ok("visibility", &[old, "--ai", CODEX], None);
        assert_eq!(refs(&done)[..2], [old, k]);
        assert_eq!(denied(&place, &all), [true; 3]);

        let loosen = [bare(now), "--ai", "allow"];
        let error = own.refused("visibility", &loosen, None, "needs_person");
        assert_eq!(error["refs"], json!([now]));
        let args = [&loosen[..], &PERSON].concat();
        // 二度目は、前の版だけが厳しく、変わる所がない
        for expected in [vec![now.clone()], vec![]] {
            let mut done = Value::Null;
            let moved = world::narrowed(&place, || done = person.ok("visibility", &args, None));
            assert_eq!((refs(&done), moved), (vec![&**now], expected));
            assert_eq!(denied(&place, &all), [true, false, true]);
        }
        let args = [&[&**old, "--ai", "allow"][..], &PERSON].concat();
        person.ok("visibility", &args, None);
        assert_eq!(denied(&place, &all), [false, false, true]);
    }
}

/// 直した版のある変更案の採用でできた第1版、同じく代理の採用でできた第2版、その取り消しで前の中身に戻した第3版と、第1版、第2版を
/// 作った変更案の、2つずつの版
fn thrice(place: &Place) -> [String; 7] {
    let own = agent(place, AGENT, "ai:claude");
    let made = |done: Value| {
        let mut all = refs(&done).into_iter();
        all.find(|own| own.contains("knowledge"))
            .unwrap()
            .to_owned()
    };
    let adopted = |action: &str, mark: &str, more: Value| {
        let first = propose(&own, action, &format!("{mark}の下書き"), more.clone());
        let next = world::plan(action, mark, more).to_string();
        own.ok("proposal revise", &[&first], Some(&next));
        let second = first.replace("@1", "@2");
        let turn = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=10";
        let args = [
            &second,
            "--expect",
            "2",
            "--decided-by",
            ADMIN,
            "--source",
            turn,
        ];
        let known = made(own.ok("proposal accept", &args, None));
        (known, first, second)
    };
    let (one, p, q) = adopted("new", "極秘", json!({}));
    let (two, r, s) = adopted("revise", "極秘の次", json!({"target": one}));
    let shown = own.ok("proposal show", &[&s], None);
    let record = &shown["data"]["decisions"][0]["record"];
    let input = json!({"items": [{"record": record, "action": "cancel", "reason": "まだ"}]});
    let input = input.to_string();
    let three = made(place.with(&[]).ok("review", &PERSON, Some(&input)));
    [one, two, three, p, q, r, s]
}

/// [`thrice`] のそれぞれが、codex に送れなければ1
fn digits(place: &Place, all: &[String]) -> String {
    let all = denied(place, all).into_iter();
    all.map(|own| if own { '1' } else { '0' }).collect()
}

/// KBP-10、11。知識を直に伏せると、その版を作った変更案の、直す前の版も含むすべての版が、同じ操作で同じだけ伏せられ、返事に並ぶ。
/// 送り直しでも、控えから戻した後も同じ。知識を緩めても、変更案は緩まない
#[test]
fn kbp_10_hiding_knowledge_hides_the_proposals_that_made_it() {
    let place = place();
    let all = thrice(&place);
    let (person, codex) = (place.with(&[]), agent(&place, OTHER, "ai:codex"));
    let apart = propose(&codex, "new", "別", json!({}));
    let kept = person.ok("backup create", &PERSON, None);
    let kept = kept["data"]["backup"]["id"].as_str().unwrap();
    let op = world::fresh().to_string();
    let args = [bare(&all[0]), "--ai", CODEX, "--reason", "訳", "--op", &op];
    let args = [&args[..], &PERSON].concat();
    let mut done = Value::Null;
    let mut moved = world::narrowed(&place, || done = person.ok("visibility", &args, None));
    let mut told = vec![&*all[2], &all[4], &all[6]];
    told[1..].sort();
    assert_eq!((refs(&done), &done["more"]["withheld"]), (told, &json!(0)));
    assert_eq!(person.ok("visibility", &args, None), done);
    let mut each = all.clone();
    each.sort();
    moved.sort();
    assert_eq!(moved, each);
    for own in &all[3..] {
        for op in ["show", "proposal show"] {
            let got = codex.call(op, &[own], None).to_string();
            assert!(got.contains("withheld") && !got.contains("極秘"), "{got}");
        }
    }
    for state in ["accepted", "returned"] {
        let got = codex.ok("proposal list", &["--state", state], None);
        assert!(!got.to_string().contains("極秘"), "{got}");
    }
    codex.ok("show", &[&apart], None);

    let args = [&["--backup", kept][..], &PERSON].concat();
    person.ok("backup restore", &args, None);
    assert_eq!(digits(&place, &all), "1111111");
    world::loosen(&place, &all[2]);
    assert_eq!(digits(&place, &all), "1101111");
}

/// 版を付けて伏せれば、その版を作った変更案だけに効く。取り消しで戻した版は、採用で作ったものではないので、変更案には効かない。
/// 前に知識だけを伏せたものも、もう一度伏せれば、変更案に効く。緩いだけの値は、変更案も変えない
#[test]
fn a_given_version_hides_only_the_proposal_that_made_it() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let all = thrice(&place);
    for (of, after) in [(2, "0010000"), (1, "0110011"), (0, "1111111")] {
        own.ok("visibility", &[&all[of], "--ai", CODEX], None);
        assert_eq!(digits(&place, &all), after);
    }
    let all = thrice(&place);
    for k in &all[..3] {
        world::deny_codex(&place, ADMIN, k);
    }
    let loose = [bare(&all[0]), "--ai", "allow"];
    own.refused("visibility", &loose, None, "needs_person");
    // ほかのものを緩める操作でも、変更案は変えない
    let made = own.ok("capture", &["--body", "話", "--ai", "deny"], None);
    let args = [&[refs(&made)[0], bare(&all[0]), "--ai", CODEX][..], &PERSON].concat();
    place.with(&[]).ok("visibility", &args, None);
    // 改訂の変更案は、対象の第1版から伝わっている
    assert_eq!(digits(&place, &all), "1110011");
    own.ok("visibility", &[bare(&all[0]), "--ai", CODEX], None);
    assert_eq!(digits(&place, &all), "1111111");
}

/// KBP-11。変更案を送れない担当が知識を伏せても、断らずに変更案まで伏せ、返事では件数だけにする
#[test]
fn kbp_11_a_proposal_that_cannot_be_sent_is_only_counted() {
    let place = place();
    let all = thrice(&place);
    let codex = agent(&place, OTHER, "ai:codex");
    codex.ok("visibility", &[bare(&all[3]), "--ai", CODEX], None);
    world::loosen(&place, &all[2]);
    let args = [bare(&all[0]), "--ai", "allow,agy=deny"];
    let mut done = Value::Null;
    let moved = world::narrowed(&place, || done = codex.ok("visibility", &args, None));
    assert!(all.iter().all(|own| moved.contains(own)), "{moved:?}");
    let told = (refs(&done), &done["more"]["withheld"]);
    assert_eq!(told, (vec![&*all[2]], &json!(2)));
}

/// 知識を直に伏せて、ほかの知識へ伝わったときのきっかけは、伏せた知識だけ。一緒に伏せた変更案からだけ伝わった知識では、その変更案
#[test]
fn what_is_derived_from_a_hidden_knowledge_names_that_knowledge() {
    let place = place();
    let (own, person) = (agent(&place, AGENT, "ai:claude"), place.with(&[]));
    let adopted = |mark: &str, basis: &[&str]| {
        let more = json!({"impact": "大", "basis": basis});
        let plan = propose(&own, "new", mark, more);
        let args = [&[&*plan, "--expect", "1"], &PERSON[..]].concat();
        let done = person.ok("proposal accept", &args, None);
        [plan, refs(&done)[1].to_owned()]
    };
    let [plan, k] = adopted("元", &[]);
    let [_, one] = adopted("知識から", &[&k]);
    let [_, two] = adopted("変更案から", &[&plan]);
    let args = [&*k, "--ai", CODEX, "--reason", "外の話"];
    let done = own.ok("visibility", &args, None);
    let made = items(&done).into_iter().filter(|own| own.1 == "open");
    let shown = made.map(|made| own.ok("proposal show", &[made.0], None)["data"].take());
    let told: Vec<_> = shown
        .map(|own| json!([own["target"]["ref"], own["reason"]]))
        .collect();
    let from = |of: &str| format!("元にした {of} が厳しくなった。理由：外の話");
    let wanted = [
        json!([k, "外の話"]),
        json!([one, from(&k)]),
        json!([two, from(&plan)]),
    ];
    assert_eq!(told.len(), 3, "{done}");
    assert!(wanted.iter().all(|own| told.contains(own)), "{told:?}");
}

/// KBP-11。送れない前の版は、返事にも件数にも出ない。厳しくする操作か、緩める操作かも、送れる版だけで決める
#[test]
fn kbp_11_an_earlier_version_that_cannot_be_sent_is_not_told() {
    let place = place();
    let [claude, codex] = ["ai:claude", "ai:codex"].map(|own| agent(&place, OTHER, own));
    for all in twice(&place) {
        let [old, now, _] = &all;
        let loosen = [bare(now), "--ai", "allow"];
        let before = codex.ok("visibility", &loosen, None);
        // 変更案では、今の版が前の版を元にしているので、伝わった分を緩める
        for (own, ai) in [(old, CODEX), (now, "allow")] {
            let args = [&[&**own, "--ai", ai][..], &PERSON].concat();
            place.with(&[]).ok("visibility", &args, None);
        }
        let after = codex.ok("visibility", &loosen, None);
        assert_eq!(
            (refs(&before), &before["more"]),
            (refs(&after), &after["more"])
        );
        claude.refused("visibility", &loosen, None, "needs_person");

        let op = world::fresh().to_string();
        let args = [bare(now), "--ai", "allow,agy=deny", "--op", &op];
        let mut done = Value::Null;
        let moved = world::narrowed(&place, || done = codex.ok("visibility", &args, None));
        assert!(all.iter().all(|own| moved.contains(own)), "{moved:?}");
        // 件数は、伝わった知識と、それを「元に戻す」変更案。前の版は数えない
        assert_eq!(
            (refs(&done), &done["more"]["withheld"]),
            (vec![&**now], &json!(2))
        );
        assert_eq!(codex.ok("visibility", &args, None), done);
    }
}

/// 約束の例 `visibility.source`
#[test]
fn a_source_is_hidden_in_every_version_and_listed_once() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let tool = json!({"class": "tool", "title": "道具", "summary": "用途", "place": "場所"});
    let tool = Some(tool.to_string());
    let made = own.ok("source add", &[], tool.as_deref());
    let done = own.ok("source version", &[refs(&made)[0]], tool.as_deref());
    let now = refs(&done)[0];
    let source = [("kbp:source/01QAP3BV60VACMXJJDJ8XR35HH", bare(now))];
    let example = replaced(&example("visibility.source"), &source);
    same_with_file(&place.with(&[]), &example);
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
    // 投入、二つの変更案、二つの知識。伏せてある知識の変更案も、一緒に伏せてある
    let all = |own: &Value| {
        let listed = refs(own);
        let count = |k: &str| listed.iter().filter(|own| **own == k).count();
        let withheld = own["more"]["withheld"].as_u64().unwrap();
        ([count(&hidden), count(&open)], listed.len(), withheld)
    };
    let codex = run(OTHER, "ai:codex");
    assert_eq!(all(&codex), ([0, 1], 3, 2));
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
        // 資料と変更案では、前の版と、それを元にした知識も
        let more = twice(&place);
        let made = own.ok("backup create", &[], None);
        let id = made["data"]["backup"]["id"].as_str().unwrap();
        for of in [&k, &more[0][1], &more[1][1]] {
            own.ok("visibility", &[bare(of), "--ai", "allow,claude=deny"], None);
        }
        if broken {
            world::ruin(&place);
        }
        person.ok(
            "backup restore",
            &[&["--backup", id][..], &PERSON].concat(),
            None,
        );
        let mut all = vec![&*k, &*next];
        all.extend(more.iter().flatten().map(|own| &**own));
        let shown = person.ok("resolve", &[&all[..], &PERSON].concat(), None);
        let all = shown["data"]["items"].as_array().unwrap();
        assert!(
            all.iter().all(|own| denies(own, "claude")),
            "{broken} {shown}"
        );
    }
}

/// KBP-10。公開範囲を狭める操作の返事の後に始めた読み出しには、中身を返さない。重なる読み出しは `busy` にならない
#[test]
fn kbp_10_reading_beside_a_tightening_gets_nothing_after_the_reply() {
    let place = place();
    let k = version(&place, None, "元", Impact::Normal);
    let reader = agent(&place, AGENT, "ai:codex");
    let (tightened, stop) = (AtomicBool::new(false), AtomicBool::new(false));
    let (before, after) = (AtomicU32::new(0), AtomicU32::new(0));
    thread::scope(|scope| {
        let end = End(&stop);
        for _ in 0..2 {
            scope.spawn(|| {
                while !stop.load(Ordering::SeqCst) {
                    let closed = tightened.load(Ordering::SeqCst);
                    let got = reader.call("show", &[&k], None).to_string();
                    assert!(!got.contains("\"busy\""), "{got}");
                    assert!(!closed || !got.contains("元の題"), "{got}");
                    let count = if closed { &after } else { &before };
                    count.fetch_add(1, Ordering::SeqCst);
                }
            });
        }
        let waited = |count: &AtomicU32| {
            let started = Instant::now();
            while count.load(Ordering::SeqCst) < 2 && started.elapsed() < Duration::from_secs(30) {
                thread::sleep(Duration::from_millis(5));
            }
        };
        waited(&before);
        let args = [&[bare(&k), "--ai", CODEX][..], &PERSON].concat();
        let done = place.with(&[]).call("visibility", &args, None);
        tightened.store(true, Ordering::SeqCst);
        waited(&after);
        drop(end);
        assert_eq!(done["ok"], true, "{done}");
    });
    assert!(before.load(Ordering::SeqCst) >= 2 && after.load(Ordering::SeqCst) >= 2);
}
