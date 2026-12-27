//! 照合例を試し、通っていた例が外れる採用を止める（KBP-14）。採用の種類ごとの条件、送れない例の扱い、印を、実際のコマンドで確かめる。
//! 試すものを減らした結果は `kbp-rules`、無作為の列は `kbp-store` の試験で確かめる。

mod common;

use std::fs;

use common::example::{ai_file, example, replaced, same_with_file, write_ai_file};
use common::world::{self, ADMIN, AGENT, OTHER, add, deny_codex, plan, propose};
use common::{Caller, Place, at_once};
use kbp_rules::knowledge::{Draft, Impact, Support};
use kbp_rules::visibility::Ai;
use regex::Regex;
use serde_json::{Value, json};

const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];
const TURN: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=1";
const AI_FILE: &str = "@run/thread-K/ai.jsonl";

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    place
}

fn agent<'a>(place: &'a Place, who: &str, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", who), ("KBP_FOR", reader)])
}

/// 対象の語が「撮影日」だけの知識。中身は、同じ `mark` の [`changed`] と同じ
fn known(place: &Place, mark: &str, impact: Impact, support: Support) -> String {
    let own = Draft {
        topics: vec!["撮影日".into()],
        impact: Some(impact),
        support: Some(support),
        ..world::draft(mark)
    };
    world::knows(place, None, &world::write(&own, Ai::OPEN, &[]))
}

/// [`known`] の知識への変更案
fn changed(action: &str, mark: &str, more: Value) -> Value {
    let mut own = json!({"topics": ["撮影日"], "impact": "大", "support": "仮説"});
    own.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    plan(action, mark, own)
}

fn taught(place: &Place, known: &str, args: &[&str]) -> Value {
    let args = [&[known][..], args, &PERSON].concat();
    place.with(&[]).ok("example add", &args, None)
}

/// 本人が、出して採用する
fn adopt(place: &Place, input: &Value) -> Value {
    let args = [&["--accept"][..], &PERSON].concat();
    let input = input.to_string();
    place.with(&[]).call("proposal add", &args, Some(&input))
}

/// 検査の、照合例の結果
fn checked(own: &Caller, input: &Value) -> Value {
    fs::write(own.place.dir.join("a.json"), input.to_string()).unwrap();
    let got = own.ok("proposal check", &["--input", "a.json"], None);
    let mut all = got["data"]["checks"].as_array().unwrap().iter();
    all.find(|own| own["code"] == "examples").unwrap().clone()
}

fn marks(own: &Caller, known: &str) -> Value {
    own.ok("show", &[known], None)["data"]["items"][0]["detail"]["marks"].clone()
}

/// 約束の例。出した後に、ほかの知識へ例が足され、その例を外す採用になる
#[test]
fn refusals_match_the_examples() {
    let place = place();
    let k1 = known(&place, "一", Impact::Normal, Support::Hypothesis);
    let k2 = known(&place, "二", Impact::Normal, Support::Hypothesis);
    let more = json!({"target": k1, "impact": "通常", "words": [{"topic": "撮影日", "add": ["撮った日"]}]});
    let own = agent(&place, AGENT, "ai:claude");
    let p1 = add(&own, &[], &changed("revise", "一", more));
    taught(&place, &k2, &["--hide", "撮った日のない写真を数える"]);
    let id = |own: &str| own.split(['/', '@']).nth(1).unwrap().to_owned();
    let pairs = [
        ("01QAP8B4V0PA7TBGHJ8K8T0XH7", &*id(&p1)),
        ("01QAP6P1M0F3AADN9MSQ0EH7WR", &id(&k2)),
    ];
    let person = place.with(&[]);
    let got = same_with_file(
        &person,
        &replaced(&example("proposal-accept.examples"), &pairs),
    );
    let told = got["error"]["missing"][0]["message"].as_str().unwrap();
    assert_eq!(told, "「撮った日のない写真を数える」に、「二の題」が出る");
    deny_codex(&place, ADMIN, &k2);
    let hidden = replaced(&example("proposal-accept.examples-hidden"), &pairs[..1]);
    let got = same_with_file(&person, &hidden).to_string();
    assert!(!got.contains("撮った日") && !got.contains("二の") && !got.contains(&id(&k2)));
}

/// 通っていた例を外す変更は、どの種類でも断る。出すとき、検査だけ、出して採用するときの、どれでも同じ。順が上がるだけの廃止と、入れ替えの
/// 置き換えは断らない
#[test]
fn kbp_14_every_kind_of_change_keeps_the_examples() {
    let place = place();
    let high: Vec<_> = (0..9)
        .map(|at| {
            known(
                &place,
                &format!("上{at}"),
                Impact::High,
                Support::Hypothesis,
            )
        })
        .collect();
    // 10番目
    let k = known(&place, "十", Impact::Normal, Support::Hypothesis);
    let low = known(&place, "下", Impact::Normal, Support::Refuted);
    taught(
        &place,
        &k,
        &["--show", "撮影日を直す", "--hide", "撮った日の画面"],
    );
    let person = place.with(&[]);
    let shown = "「撮影日を直す」に、「十の題」が出ない";
    let up = |more: Value| {
        let mut own = json!({"target": low, "impact": "通常", "support": "反証あり"});
        own.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        changed("revise", "下", own)
    };
    let words = json!([{"topic": "撮影日", "add": ["撮った日"]}]);
    for (input, message) in [
        // ほかの知識が割り込む：新規、影響、裏付け、合う項目の数、置き換え
        (changed("new", "新", json!({})), shown),
        (up(json!({"impact": "大"})), shown),
        (up(json!({"support": "確認済み"})), shown),
        (up(json!({"works": ["修正"]})), shown),
        (changed("new", "新", json!({"replaces": [low]})), shown),
        // 同義語が足され、出るべきでない作業に出る
        (
            up(json!({"words": words})),
            "「撮った日の画面」に、「十の題」が出る",
        ),
        // 自分の語を減らす
        (
            changed(
                "revise",
                "十",
                json!({"target": k, "impact": "通常", "topics": ["並び順"]}),
            ),
            "「撮影日を直す」に、この知識が出ない",
        ),
        // 作る知識の例は、すべて通る
        (
            changed("new", "新", json!({"impact": "通常", "show": ["画面"]})),
            "「画面」に、この知識が出ない",
        ),
    ] {
        let got = checked(&person, &input);
        assert_eq!(
            (&got["ok"], &got["missing"][0]["message"]),
            (&json!(false), &json!(message))
        );
        let error = adopt(&place, &input)["error"].clone();
        let rule = (&error["code"], &error["rule"], &error["next"]);
        let wanted = (&json!("blocked"), &json!("KBP-14"), &json!([]));
        assert_eq!((rule, &error["missing"]), (wanted, &got["missing"]));
        let refs = if message.contains("十の題") {
            json!([k])
        } else {
            json!([])
        };
        assert_eq!(error["refs"], refs);
    }
    // 採用しなくても、出すときに断る
    let input = changed("new", "新", json!({})).to_string();
    person.refused("proposal add", &PERSON, Some(&input), "blocked");
    // 件数の変わらない入れ替え、廃止、例を持つ知識自身の廃止
    for input in [
        changed("new", "新", json!({"replaces": [high[0]]})),
        plan("retire", "", json!({"target": high[1]})),
        plan("retire", "", json!({"target": k})),
    ] {
        assert_eq!(checked(&person, &input)["ok"], true);
        let got = adopt(&place, &input);
        assert_eq!(got["ok"], true, "{got}");
    }
}

/// 足した時点で外れている例は、断らずに印を付け、検査の文で知らせる。前から外れている例は、改訂も、ほかの採用も止めない。印は、通るようになっても
/// 残る
#[test]
fn an_example_that_already_fails_blocks_nothing() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let k = known(&place, "一", Impact::High, Support::Hypothesis);
    let failing = json!({"target": k, "show": ["並び順を直す"]});
    let got = checked(&own, &plan("link", "", failing));
    let told = "この知識には、外れている例がある：「並び順を直す」に、この知識が出ない";
    let told_by = |own: &Value| own["message"].as_str().unwrap().contains(told);
    assert!(got["ok"] == true && told_by(&got), "{got}");
    let done = own.ok("example add", &[&k, "--show", "並び順を直す"], None);
    assert_eq!(done["data"]["items"][1]["rev"], 2);
    assert_eq!(marks(&own, &k), json!(["example"]));
    let tested = own.ok("example test", &[], None);
    let row = &tested["data"]["items"][0];
    assert_eq!(
        (&row["ref"], &row["kind"], &row["ok"]),
        (&json!(k), &json!("show"), &json!(false))
    );

    let more = json!({"target": k, "body": "直した本文"});
    let input = changed("revise", "一", more);
    let got = checked(&own, &input);
    assert!(got["ok"] == true && told_by(&got), "{got}");
    assert_eq!(adopt(&place, &input)["ok"], true);
    let input = changed("new", "二", json!({}));
    let got = checked(&own, &input);
    assert!(got["ok"] == true && !told_by(&got), "{got}");
    assert_eq!(adopt(&place, &input)["ok"], true);
    // 直すと通り、それからは守られる
    let two = k.replace("@1", "@2");
    let more = json!({"target": two, "topics": ["撮影日", "並び順"]});
    assert_eq!(adopt(&place, &changed("revise", "一", more))["ok"], true);
    assert_eq!(
        own.ok("example test", &[], None)["data"]["items"],
        json!([])
    );
    let three = k.replace("@1", "");
    let all = own.ok("example test", &[&three], None)["data"]["items"].clone();
    assert_eq!(
        (all.as_array().unwrap().len(), &all[0]["ok"]),
        (1, &json!(true))
    );
    assert_eq!(marks(&own, &three), json!(["example"]));
    let input = changed("revise", "一", json!({"target": k.replace("@1", "@3")}));
    assert_eq!(adopt(&place, &input)["error"]["code"], "blocked");
}

/// 代理の記録の取り消しは、断らない。戻った知識に押し出されて外れた例には、印を付け、知識も返す
#[test]
fn a_cancellation_marks_what_it_breaks() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let first = known(&place, "上", Impact::High, Support::Hypothesis);
    for at in 0..9 {
        known(
            &place,
            &format!("上{at}"),
            Impact::High,
            Support::Hypothesis,
        );
    }
    let k = known(&place, "十一", Impact::Normal, Support::Hypothesis);
    let made = propose(&own, "retire", "", json!({"target": first}));
    let args = [
        &*made,
        "--expect",
        "1",
        "--decided-by",
        ADMIN,
        "--source",
        TURN,
    ];
    own.ok("proposal accept", &args, None);
    taught(&place, &k, &["--show", "撮影日を直す"]);
    assert_eq!(marks(&own, &k), json!([]));
    let got = own.ok("proposal show", &[&made], None);
    let record = &got["data"]["decisions"][0]["record"];
    let all =
        json!({"items": [{"record": record, "action": "cancel", "reason": "まだ決めていない"}]});
    let done = place
        .with(&[])
        .ok("review", &PERSON, Some(&all.to_string()));
    let refs: Vec<_> = done["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|own| &own["ref"])
        .collect();
    assert_eq!(refs, [&json!(made), &json!(first), &json!(k)]);
    assert_eq!(marks(&own, &k), json!(["example"]));
    assert_eq!(
        own.ok("example test", &[], None)["data"]["items"][0]["ref"],
        json!(k)
    );
}

/// codex に送れない例 `hidden` と、送れない知識、送れない同義語のある領域と、同義語を足す変更案。
/// 返すのは、例を持つ知識、変更案の対象、変更案
fn scene(hidden: &str) -> (Place, [String; 3]) {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let k = known(&place, "一", Impact::Normal, Support::Hypothesis);
    let far = known(&place, "二", Impact::Normal, Support::Hypothesis);
    let seen = json!({"target": far, "impact": "通常", "words": [{"topic": "撮影日", "add": ["撮った日"]}]});
    let made = add(&own, &[], &changed("revise", "二", seen));
    let told = taught(&place, &k, &["--hide", hidden]);
    deny_codex(
        &place,
        ADMIN,
        told["data"]["items"][0]["ref"].as_str().unwrap(),
    );
    let more = json!({"impact": "通常", "hide": [hidden], "words": [{"topic": "撮影日", "add": ["目印"]}]});
    let own = adopt(&place, &changed("new", "三", more));
    for at in 0..2 {
        deny_codex(
            &place,
            ADMIN,
            own["data"]["items"][at]["ref"].as_str().unwrap(),
        );
    }
    (place, [k, far, made])
}

/// codex が、何度でも試せる操作の、返事の全部。参照、操作ID、日時は、流すたびに違うので除く
fn everything(place: &Place, [k, far, made]: &[String; 3]) -> Vec<String> {
    let codex = agent(place, OTHER, "ai:codex").set("KBP_AI", AI_FILE);
    let open = json!({"ref": "wmh:new/1", "ai": {"all": "allow", "except": {}}});
    write_ai_file(&codex, &[open]);
    let ids = Regex::new("[0-9A-HJKMNP-TV-Z]{26}|[0-9-]{10}T[0-9:.]+Z").unwrap();
    let mut all = Vec::new();
    let mut run = |args: &[&str], input: Option<Value>| {
        let input = input.map(|own| own.to_string().into_bytes());
        for more in [&["--json"][..], &[]] {
            let out = codex.run(&[args, more].concat(), input.as_deref());
            let text = format!("{args:?} {} {} {}", out.code, out.stdout, out.stderr);
            all.push(ids.replace_all(&text, "…").into_owned());
        }
    };
    let words = |add: &str| json!([{"topic": "撮影日", "add": [add]}]);
    for input in [
        changed(
            "new",
            "試し",
            json!({"impact": "通常", "words": words("撮った日")}),
        ),
        // 送れない同義語でだけ当たる文
        changed(
            "new",
            "試し",
            json!({"impact": "通常", "hide": ["目印の画面"]}),
        ),
        changed(
            "new",
            "試し",
            json!({"impact": "通常", "show": ["目印の画面"]}),
        ),
        plan("link", "", json!({"target": k, "hide": ["目印の画面"]})),
    ] {
        run(&["proposal", "check", "--input", "-"], Some(input.clone()));
        run(
            &["proposal", "add", "--dry-run", "--input", "-"],
            Some(input),
        );
    }
    let input = changed(
        "revise",
        "二",
        json!({"target": far, "impact": "通常", "words": words("撮った日")}),
    );
    run(
        &["proposal", "revise", made, "--dry-run", "--input", "-"],
        Some(input),
    );
    for args in [
        &["proposal", "show", made][..],
        &["example", "test"],
        &["example", "test", k],
    ] {
        run(args, None);
    }
    let lines = ai_file(&codex).into_iter();
    all.extend(lines.map(|own| ids.replace_all(&own.to_string(), "…").into_owned()));
    all
}

/// KBP-11。何度でも試せる所では、送れない例が外れるかで、返事が変わらない。採用は、だれが行っても、同じに断る
#[test]
fn kbp_11_a_withheld_example_shows_only_at_adoption() {
    let look = |hidden: &str| {
        let own = scene(hidden);
        (everything(&own.0, &own.1), own)
    };
    let ((before, _), (after, with)) = std::thread::scope(|scope| {
        let without = scope.spawn(|| look("関係のない文"));
        let with = look("撮った日の画面");
        (without.join().unwrap(), with)
    });
    assert_eq!(before.len(), after.len());
    for (before, after) in before.iter().zip(&after) {
        assert_eq!(before, after);
    }
    assert!(!after.concat().contains("関係のない") && !after.concat().contains("撮った日の画面"));
    let (place, [k, _, made]) = with;
    // 送れない同義語でだけ当たる例は、当たらないものとして試す。人には、当たる
    let codex = agent(&place, OTHER, "ai:codex");
    let more = json!({"impact": "通常", "hide": ["目印の画面"]});
    let one = changed("new", "試し", more);
    assert_eq!(checked(&codex, &one)["ok"], true);
    assert_eq!(adopt(&place, &one)["error"]["code"], "blocked");
    let accept = [&*made, "--expect", "1"];
    let codex = codex.refused("proposal accept", &accept, None, "blocked");
    let whole = codex.to_string();
    let quiet = !["撮った日", "一の", "三の", &k]
        .iter()
        .any(|own| whole.contains(own));
    assert!(
        quiet && codex["missing"].as_array().unwrap().len() == 1,
        "{codex}"
    );
    assert_eq!(
        (&codex["refs"], &codex["next"]),
        (&json!([]), &json!(["proposal return"]))
    );

    // 送れる担当には、返す前に、会話の値のファイルに書く
    let claude = agent(&place, OTHER, "ai:claude").set("KBP_AI", AI_FILE);
    write_ai_file(
        &claude,
        &[json!({"ref": "wmh:new/1", "ai": {"all": "allow", "except": {}}})],
    );
    let error = claude.refused("proposal accept", &accept, None, "blocked");
    assert_eq!(error["missing"].as_array().unwrap().len(), 2);
    assert_eq!(error["next"], json!(["proposal revise"]));
    let denied = json!({"all": "allow", "except": {"codex": "deny"}});
    let lines = ai_file(&claude);
    assert_eq!((lines.len(), &lines[1]["ai"]), (4, &denied));
}

/// 秘密らしい文字列で断るときは、外れた例の文として、その文字列を返さない
#[test]
fn kbp_11_a_secret_in_an_example_is_not_repeated() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let known = known(&place, "甲", Impact::Normal, Support::Confirmed);
    let key = format!("sk-ant-{}", "a1B2".repeat(6));
    for (action, more) in [
        ("new", json!({"show": [key]})),
        ("link", json!({"target": known, "show": [key]})),
    ] {
        let input = match action {
            "new" => changed(action, "乙", more),
            _ => plan(action, "乙", more),
        };
        fs::write(place.dir.join("a.json"), input.to_string()).unwrap();
        let got = own.ok("proposal check", &["--input", "a.json"], None);
        let bad = got["data"]["checks"].as_array().unwrap().iter();
        let bad: Vec<_> = bad.filter(|own| own["ok"] == false).collect();
        assert!(bad.len() == 1 && bad[0]["code"] == "secret", "{got}");
        assert_eq!(got["data"]["not_checked"], json!(["examples"]));
        assert!(!got.to_string().contains(&key), "{got}");
        let args = [&["--accept"][..], &PERSON].concat();
        for args in [&[][..], &args] {
            let caller = if args.is_empty() {
                &own
            } else {
                &place.with(&[])
            };
            let error = caller.refused("proposal add", args, Some(&input.to_string()), "blocked");
            assert_eq!(error["rule"], "KBP-30");
            assert!(!error.to_string().contains(&key), "{error}");
        }
    }
}

/// KBP-14。一つずつなら照合例が通り、二つとも入ると外れる採用を同時に行うと、一方は断られる
#[test]
fn kbp_14_two_adoptions_at_once_do_not_break_an_example_together() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    for at in 0..8 {
        known(
            &place,
            &format!("上{at}"),
            Impact::High,
            Support::Hypothesis,
        );
    }
    let k = known(&place, "十", Impact::Normal, Support::Hypothesis);
    taught(&place, &k, &["--show", "撮影日を直す"]);
    let [one, two] = ["甲", "乙"].map(|mark| add(&own, &[], &changed("new", mark, json!({}))));
    let person = place.with(&[]);
    let run = |plan: &str| {
        let args = [&[plan, "--expect", "1"], &PERSON[..]].concat();
        person.call("proposal accept", &args, None)
    };
    let done = at_once(|| run(&one), || run(&two));
    let won = done.iter().filter(|own| own["ok"] == true).count();
    assert_eq!(won, 1, "{done:?}");
    let lost = &done[usize::from(done[0]["ok"] == true)]["error"];
    assert_eq!(lost["rule"], "KBP-14", "{lost}");
}

/// KBP-28、36。`example test` は、会話の今の値より厳しい知識と例を、参照と値だけに分けて、書き足さない。選んで返すときは、
/// 返す前に書き足す。例が知識より厳しければ、例を足した変更案の参照で知らせる
#[test]
fn kbp_28_example_test_writes_what_it_shows() {
    let place = place();
    let [closed, k] =
        ["一", "二"].map(|mark| known(&place, mark, Impact::Normal, Support::Hypothesis));
    taught(&place, &closed, &["--show", "並び順を直す"]);
    deny_codex(&place, ADMIN, &closed);
    let open = json!({"ai": {"all": "allow", "except": {}}});
    let narrow = json!({"ai": {"all": "allow", "except": {"codex": "deny"}}});
    let own = agent(&place, AGENT, "ai:claude").set("KBP_AI", AI_FILE);
    write_ai_file(&own, std::slice::from_ref(&narrow));
    own.ok("example add", &[&k, "--show", "一覧を直す"], None);
    write_ai_file(&own, std::slice::from_ref(&open));
    let got = own.ok("example test", &[], None)["data"].take();
    assert_eq!(got["items"], json!([]), "{got}");
    let apart = got["restricted"].clone();
    let [one, two] = [0, 1].map(|at| apart[at]["ref"].as_str().unwrap().to_owned());
    let of = |start: &str| {
        [&one, &two]
            .iter()
            .filter(|own| own.starts_with(start))
            .count()
    };
    assert_eq!((of(&closed), of("kbp:proposal/")), (1, 1), "{got}");
    assert_eq!(ai_file(&own), std::slice::from_ref(&open));
    let got = own.ok("example test", &["--show-restricted"], None)["data"].take();
    assert_eq!(got["items"].as_array().unwrap().len(), 2, "{got}");
    let written: Vec<_> = ai_file(&own)[1..].to_vec();
    let line = |own: &String| json!({"ref": own, "ai": narrow["ai"]});
    assert!(
        [&one, &two].iter().all(|own| written.contains(&line(own))),
        "{written:?}"
    );
    std::fs::write(place.dir.join("run/thread-K/ai.jsonl"), "{").unwrap();
    let got = own.ok("example test", &["--show-restricted"], None)["data"].take();
    assert_eq!(got["items"], json!([]), "{got}");
}
