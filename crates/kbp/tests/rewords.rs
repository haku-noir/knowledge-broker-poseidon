//! 辞書の語を足し、外し、付け替える変更案（`words`）を、実際のコマンドで確かめる。検査の条件の一つずつは `kbp-rules`、無作為の列、
//! 途中の停止、控えから戻した後は `kbp-store` の試験で確かめる。

mod common;

use std::fs;

use common::example::{ai_file, write_ai_file};
use common::world::{self, ADMIN, AGENT, OTHER, deny_codex, plan, propose};
use common::{Caller, Place};
use kbp_rules::knowledge::{Draft, Impact, Work};
use kbp_rules::visibility::Ai;
use serde_json::{Value, json};

const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];
const TURN: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=1";

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    place
}

fn agent<'a>(place: &'a Place, who: &str, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", who), ("KBP_FOR", reader)])
}

/// 対象の語が `topic` で、修正のときに当てはまる知識
fn known(place: &Place, topic: &str, impact: Impact) -> String {
    let own = Draft {
        topics: vec![topic.into()],
        works: vec![Work::Fix],
        impact: Some(impact),
        ..world::draft(&format!("{topic}の知識"))
    };
    world::knows(place, None, &world::write(&own, Ai::OPEN, &[]))
}

fn words(edits: Value) -> Value {
    json!({"words": edits})
}

fn cut(topic: &str, word: &str) -> Value {
    words(json!([{"topic": topic, "remove": [word]}]))
}

fn put(topic: &str, word: &str) -> Value {
    words(json!([{"topic": topic, "add": [word]}]))
}

/// 本人が、出して採用する
fn adopt(place: &Place, edits: Value) -> String {
    let args = [&["--accept"][..], &PERSON].concat();
    world::add(&place.with(&[]), &args, &plan("words", "", edits))
}

fn accept(own: &Caller, plan: &str) -> Value {
    own.call("proposal accept", &[plan, "--expect", "1"], None)
}

/// 文から拾った、作業の種類と対象の語
fn picked(own: &Caller, text: &str) -> Value {
    let got = own.ok("match", &["--text", text], None);
    let own = &got["data"]["picked"];
    json!([own["works"], own["topics"]])
}

/// 利用者の判断として採用し、記録の番号を返す
fn by_proxy(own: &Caller, action: &str, more: Value) -> String {
    let made = propose(own, action, "代", more);
    let proxy = ["--decided-by", ADMIN, "--source", TURN];
    let args = [&[&*made, "--expect", "1"][..], &proxy].concat();
    own.ok("proposal accept", &args, None);
    let got = own.ok("proposal show", &[&made], None);
    got["data"]["decisions"][0]["record"]
        .as_str()
        .unwrap()
        .into()
}

fn cancel(place: &Place, record: &str) -> Value {
    let own = json!({"record": record, "action": "cancel", "reason": "まだ決めていない"});
    let input = json!({"items": [own]}).to_string();
    place.with(&[]).ok("review", &PERSON, Some(&input))
}

/// ひな形に書いて出し、別の担当が採用する。足す、外す、付け替える、初めからある種類の語を外すのを、一度に行える。変わるのは
/// 変更案だけ
#[test]
fn words_are_added_removed_and_moved_at_once() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    known(&place, "撮影日", Impact::Normal);
    known(&place, "並び順", Impact::Normal);
    adopt(&place, put("撮影日", "日の順"));
    assert_eq!(picked(&own, "日の順を直す"), json!([["fix"], ["撮影日"]]));

    let args = ["--action", "words"];
    let text = own.ok("proposal template", &args, None)["data"]["text"].clone();
    let rows = r#"words:
  - {"topic": "撮影日", "add": ["撮った日"], "remove": ["日の順"]}
  - {"topic": "並び順", "add": ["日の順"]}
  - {"work": "修正", "add": ["治す"], "remove": ["直す"]}"#;
    let text = text.as_str().unwrap().replace("words: []", rows);
    let text = text.replace("about:", "about: 語を整える");
    let text = text.replace("reason:", "reason: 拾い過ぎるため");
    fs::write(place.dir.join("a.md"), &text).unwrap();
    let got = own.ok("proposal check", &["--file", "a.md"], None);
    let mut checks = got["data"]["checks"].as_array().unwrap().iter();
    assert!(checks.all(|own| own["ok"] == true), "{got}");
    let made = own.ok("proposal add", &["--file", "a.md"], None);
    let made = made["data"]["items"][0]["ref"].as_str().unwrap().to_owned();

    let got = own.ok("proposal show", &[&made], None)["data"].clone();
    let before =
        json!([{"topic": "撮影日", "remove": ["日の順"]}, {"work": "fix", "remove": ["直す"]}]);
    let after = json!([{"topic": "撮影日", "add": ["撮った日"]}, {"topic": "並び順", "add": ["日の順"]},
                       {"work": "fix", "add": ["治す"]}]);
    let change = json!([{"field": "words", "before": before, "after": after}]);
    assert_eq!((&got["changes"], &got["target"]), (&change, &Value::Null));
    let head = json!([got["title"], got["summary"], got["needed"]]);
    assert_eq!(head, json!(["語の変更", "語を整える", "other"]));

    let done = accept(&agent(&place, OTHER, "ai:claude"), &made);
    let items = done["data"]["items"].as_array().unwrap();
    assert_eq!((items.len(), &items[0]["rev"]), (1, &json!(2)), "{done}");
    assert_eq!(picked(&own, "日の順を直す"), json!([[], ["並び順"]]));
    assert_eq!(picked(&own, "撮った日を治す"), json!([["fix"], ["撮影日"]]));
    let got = own.ok("match", &["--text", "撮った日を治す"], None);
    let reason = json!({"axis": "work", "name": "fix", "word": "治す"});
    let reasons = got["data"]["items"][0]["reasons"].as_array().unwrap();
    assert!(reasons.contains(&reason), "{got}");
}

/// 書けないものは、訳と、結ばれている語を示して断る
#[test]
fn what_cannot_be_reworded_is_refused_with_the_reason() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    known(&place, "撮影日", Impact::Normal);
    known(&place, "並び順", Impact::Normal);
    adopt(&place, put("撮影日", "撮った日"));
    let two = json!([{"work": "test", "add": ["治す", "治す"]}]);
    for (edits, code, told) in [
        (cut("ない語", "語"), "not_found", "使っている"),
        (cut("撮影日", "ない語"), "not_found", "結ばれていない"),
        (cut("撮影日", "撮影日"), "invalid_input", "改訂する"),
        (put("並び順", "撮った日"), "invalid_input", "「撮影日」"),
        (put("並び順", "撮影日"), "invalid_input", "「撮影日」"),
        (put("撮影日", "撮った日"), "invalid_input", "変わる所がない"),
        (words(two), "invalid_input", "二度"),
        (words(json!([])), "invalid_input", "変わる所がない"),
        (
            words(json!([{"topic": "撮影日"}])),
            "invalid_input",
            "words",
        ),
        (
            words(json!([{"work": "ない", "add": ["語"]}])),
            "invalid_input",
            "words",
        ),
        (
            words(json!([{"topic": "撮影日", "work": "fix", "add": ["語"]}])),
            "invalid_input",
            "words",
        ),
    ] {
        let input = plan("words", "", edits).to_string();
        let error = own.refused("proposal add", &[], Some(&input), code);
        assert!(error.to_string().contains(told), "{told} {error}");
    }
    // 出した後に、ほかの採用で外されれば、直してもらう
    let [one, two] = [(); 2].map(|()| propose(&own, "words", "", cut("撮影日", "撮った日")));
    let other = agent(&place, OTHER, "ai:claude");
    assert_eq!(accept(&other, &one)["ok"], true);
    let error = accept(&other, &two)["error"].clone();
    let both = json!([error["code"], error["next"]]);
    assert_eq!(both, json!(["conflict", ["proposal revise"]]));
}

/// KBP-7。影響が「大」の知識が使う語の同義語を外すのは、人だけが決める。送れない知識だけが「大」のときは、見せる所では言わず、採用で断る。
/// 参照も、伏せたことも示さない。足すだけと、種類の語なら、別の人でよい
#[test]
fn kbp_7_only_a_person_takes_a_synonym_from_a_heavy_topic() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    known(&place, "撮影日", Impact::Normal);
    let k = known(&place, "撮影日", Impact::High);
    let both =
        json!([{"topic": "撮影日", "add": ["撮った日"]}, {"work": "fix", "remove": ["直す"]}]);
    let light = propose(&own, "words", "", words(both));
    assert_eq!(
        accept(&agent(&place, OTHER, "ai:claude"), &light)["ok"],
        true
    );

    let made = propose(&own, "words", "", cut("撮影日", "撮った日"));
    let needed = |reader: &str| {
        let got = agent(&place, OTHER, reader).ok("proposal show", &[&made], None);
        json!([
            got["data"]["needed"],
            got["data"]["why"],
            got["data"]["hidden"]
        ])
    };
    let error = accept(&agent(&place, OTHER, "ai:claude"), &made)["error"].clone();
    assert_eq!(
        json!([error["code"], error["refs"]]),
        json!(["needs_person", [k]])
    );
    let heavy = json!(["person", "high_impact", null]);
    assert_eq!(needed("ai:claude"), heavy);
    deny_codex(&place, ADMIN, &k);
    assert_eq!(needed("ai:codex"), json!(["other", null, null]));
    let error = accept(&agent(&place, OTHER, "ai:codex"), &made)["error"].clone();
    assert_eq!(
        json!([error["code"], error["refs"]]),
        json!(["needs_person", []])
    );
    assert!(!error.to_string().contains("示していない"), "{error}");

    let person = place.with(&[]);
    let inbox = person.ok("inbox", &PERSON, None);
    let all = inbox["data"]["items"].as_array().unwrap().iter();
    let mut all = all.filter(|own| own["ref"] == *made);
    let one = all.next().unwrap();
    assert_eq!(
        json!([one["why"], one["before"], one["after"]]),
        json!(["high_impact", "撮影日（撮った日）", null])
    );
    let args = [&[&*made, "--expect", "1"][..], &PERSON].concat();
    person.ok("proposal accept", &args, None);
    // 決めたときの記録も、送れる訳だけを返す
    assert_eq!(needed("ai:claude"), heavy);
    assert_eq!(needed("ai:codex"), json!(["other", null, null]));
}

/// codex の担当が、語を外し、別の担当が採用するまでの、返事の全部。参照、操作ID、日時は除く
fn everything(place: &Place) -> Vec<String> {
    let [one, two] = [AGENT, OTHER].map(|own| agent(place, own, "ai:codex"));
    let one = one.set("KBP_AI", "@run/thread-K/ai.jsonl");
    write_ai_file(&one, &[json!({"ai": {"all": "allow", "except": {}}})]);
    let ids = regex::Regex::new("[0-9A-HJKMNP-TV-Z]{26}|[0-9-]{10}T[0-9:.]+Z").unwrap();
    let mut all = Vec::new();
    let mut run = |own: &Caller, args: &[&str], edits: Option<Value>| {
        let input = edits.map(|own| plan("words", "", own).to_string().into_bytes());
        // 人向けの表示は、語を渡すか拾う操作と、採用でだけ見る
        let both = ["match", "add", "accept"]
            .iter()
            .any(|own| args.contains(own));
        for more in &[&["--json"][..], &[]][..1 + usize::from(both)] {
            let out = own.run(&[args, more].concat(), input.as_deref());
            let text = format!("{args:?} {} {} {}", out.code, out.stdout, out.stderr);
            all.push(ids.replace_all(&text, "…").into_owned());
        }
    };
    let hidden = words(json!([{"work": "fix", "remove": ["目印"]}]));
    let both =
        json!([{"topic": "撮影日", "remove": ["撮った日"]}, {"topic": "並び順", "add": ["目印"]}]);
    for text in ["撮った日を目印", "目印"] {
        run(&one, &["match", "--text", text], None);
    }
    for edits in [
        hidden,
        cut("撮影日", "目印"),
        cut("伏せた語", "語"),
        words(both.clone()),
    ] {
        run(
            &one,
            &["proposal", "check", "--input", "-"],
            Some(edits.clone()),
        );
        run(&one, &["proposal", "add", "--input", "-"], Some(edits));
    }
    let made = propose(&one, "words", "", words(both));
    run(&two, &["proposal", "show", &made], None);
    run(&two, &["proposal", "accept", &made, "--expect", "1"], None);
    run(&two, &["proposal", "show", &made], None);
    for text in ["撮った日を目印", "目印"] {
        run(&one, &["match", "--text", text], None);
    }
    let lines = ai_file(&one).into_iter();
    all.extend(lines.map(|own| ids.replace_all(&own.to_string(), "…").into_owned()));
    all
}

/// KBP-11。送れない変更案が足した同じ結び付きも、一緒に外れる。返事、検査、照合、知らせのどこも、送れない分がないときと変わらない
#[test]
fn kbp_11_what_cannot_be_sent_goes_without_a_word() {
    let look = |hidden: bool| {
        let place = place();
        known(&place, "撮影日", Impact::Normal);
        known(&place, "並び順", Impact::Normal);
        adopt(&place, put("撮影日", "撮った日"));
        if hidden {
            let more = json!([{"topic": "撮影日", "add": ["撮った日", "目印"]}, {"work": "fix", "add": ["目印"]}]);
            deny_codex(&place, ADMIN, &known(&place, "伏せた語", Impact::Normal));
            deny_codex(&place, ADMIN, &adopt(&place, words(more)));
            let claude = agent(&place, OTHER, "ai:claude");
            assert_eq!(picked(&claude, "目印"), json!([["fix"], ["撮影日"]]));
        }
        (everything(&place), place)
    };
    let (before, (after, place)) = std::thread::scope(|scope| {
        let without = scope.spawn(|| look(false).0);
        let with = look(true);
        (without.join().unwrap(), with)
    });
    assert_eq!(before.len(), after.len());
    for (before, after) in before.iter().zip(&after) {
        assert_eq!(before, after);
    }
    // 送れる相手の辞書からも、消えている。外していない語は残る
    let claude = agent(&place, OTHER, "ai:claude");
    assert_eq!(picked(&claude, "撮った日"), json!([[], []]));
    assert_eq!(
        picked(&claude, "目印"),
        json!([["fix"], ["並び順", "撮影日"]])
    );
}

/// KBP-10、28。外す語が、送れない変更案からだけ来ていれば、書き手が挙げなくても、元につながり、値を引き継ぐ。通ったことからも結び付きが
/// 分かるので、会話の値にも書く
#[test]
fn kbp_10_a_cut_word_keeps_the_denial_of_its_proposal() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude").set("KBP_AI", "@run/thread-K/ai.jsonl");
    let k = known(&place, "撮影日", Impact::Normal);
    let source = adopt(&place, put("撮影日", "撮った日"));
    deny_codex(&place, ADMIN, &source);
    let codex = json!({"all": "allow", "except": {"codex": "deny"}});
    let line = json!({"ref": source, "ai": codex});
    let input = plan("words", "", cut("撮影日", "撮った日")).to_string();
    for op in ["proposal check", "proposal add"] {
        write_ai_file(&own, &[json!({"ai": {"all": "allow", "except": {}}})]);
        fs::write(place.dir.join("a.json"), &input).unwrap();
        let got = own.ok(op, &["--input", "a.json"], None);
        assert!(ai_file(&own).contains(&line), "{op}");
        if op == "proposal add" {
            let made = got["data"]["items"][0]["ref"].as_str().unwrap();
            assert_eq!(got["data"]["items"][0]["ai"], codex);
            let shown = own.ok("proposal show", &[made], None);
            let user = json!({"ref": k, "ai": {"all": "allow", "except": {}}});
            assert_eq!(shown["data"]["basis"], json!([line, user]));
            let codex = agent(&place, OTHER, "ai:codex");
            codex.refused("proposal show", &[made], None, "withheld");
        }
    }
}

/// KBP-10。対象の語の文は、それを使う知識から来ているので、書き手が挙げなくても、元につながる。いくつもの知識が使っていれば、最も緩い
/// 一つにつながり、その知識を伏せると、語の変更案も伏せられる
#[test]
fn kbp_10_a_topic_keeps_the_denial_of_the_knowledge_that_uses_it() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let codex = agent(&place, OTHER, "ai:codex");
    let closed = known(&place, "Exif", Impact::Normal);
    deny_codex(&place, ADMIN, &closed);
    let open = known(&place, "exif", Impact::Normal);
    known(&place, "並び順", Impact::Normal);
    adopt(&place, put("EXIF", "撮影情報"));
    let both =
        json!([{"topic": "EXIF", "add": ["撮った日"]}, {"topic": "EXIF", "remove": ["撮影情報"]}]);
    let all = [put("EXIF", "日付"), cut("EXIF", "撮影情報"), words(both)];
    let all = all.map(|edits| propose(&own, "words", "", edits));
    let other = propose(&own, "words", "", put("並び順", "順番"));
    for made in &all {
        let shown = codex.ok("proposal show", &[made], None);
        let basis = shown["data"]["basis"].to_string();
        assert!(basis.contains(&open) && !basis.contains(&closed), "{shown}");
        assert_eq!(basis.matches("kbp:knowledge/").count(), 1, "{shown}");
    }
    let args = [&[&*open, "--ai", "allow,codex=deny"][..], &PERSON].concat();
    place.with(&[]).ok("visibility", &args, None);
    for made in &all {
        codex.refused("proposal show", &[made], None, "withheld");
    }
    codex.ok("proposal show", &[&other], None);
    // 使う知識がどれも送れなければ、出したときから送れない
    let late = propose(&own, "words", "", put("exif", "日時"));
    codex.refused("proposal show", &[&late], None, "withheld");
}

/// KBP-14。通っていた例が外れる語の変更は、出すときも採用のときも断る。取り消しで外れた例には、印が付く
#[test]
fn kbp_14_rewording_keeps_the_examples() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let k = known(&place, "撮影日", Impact::Normal);
    let record = by_proxy(&own, "words", put("撮影日", "撮った日"));
    let made = propose(&own, "words", "", cut("撮影日", "撮った日"));
    own.ok("example add", &[&k, "--show", "撮った日の一覧"], None);
    let input = plan("words", "", cut("撮影日", "撮った日")).to_string();
    let error = own.refused("proposal add", &[], Some(&input), "blocked");
    assert_eq!(error["rule"], "KBP-14");
    let error = accept(&agent(&place, OTHER, "ai:claude"), &made)["error"].clone();
    assert_eq!(
        json!([error["code"], error["next"]]),
        json!(["blocked", ["proposal revise"]])
    );
    let marks = || own.ok("show", &[&k], None)["data"]["items"][0]["detail"]["marks"].clone();
    assert_eq!(marks(), json!([]));
    assert_eq!(cancel(&place, &record)["warnings"], json!([]));
    assert_eq!(marks(), json!(["example"]));
}

/// KBP-32。取り消すと、足した語が外れ、外した語が戻る。外した語がほかの語に結ばれたか、足した語が外されていれば、戻さずに、変更案を指して知らせる
#[test]
fn kbp_32_cancelling_puts_the_words_back() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    known(&place, "撮影日", Impact::Normal);
    known(&place, "並び順", Impact::Normal);
    let more = json!({"topics": ["撮影日"], "words": [{"topic": "撮影日", "add": ["撮った日"]}]});
    by_proxy(&own, "new", more);
    let swap = json!([{"topic": "撮影日", "add": ["日付"], "remove": ["撮った日"]}, {"work": "fix", "remove": ["直す"]}]);
    let second = by_proxy(&own, "words", words(swap.clone()));
    assert_eq!(picked(&own, "撮った日を直す"), json!([[], []]));
    let done = cancel(&place, &second);
    assert_eq!(done["warnings"], json!([]));
    assert_eq!(done["data"]["items"][0]["state"], "returned");
    assert_eq!(picked(&own, "撮った日を直す"), json!([["fix"], ["撮影日"]]));
    assert_eq!(picked(&own, "日付"), json!([[], []]));

    let left = |done: &Value| {
        let own = &done["warnings"][0];
        assert_eq!(own["code"], "not_restored", "{done}");
        assert_eq!(own["ref"], done["data"]["items"][0]["ref"]);
        let message = own["message"].as_str().unwrap().to_owned();
        assert!(!message.contains("印を付けた"), "{message}");
        message
    };
    // 外した語が、ほかの語に結ばれた
    let third = by_proxy(&own, "words", words(swap));
    adopt(&place, put("並び順", "撮った日"));
    assert!(left(&cancel(&place, &third)).contains("ほかの対象の語に結ばれている"));
    // 足した語が、もう外されている
    let fourth = by_proxy(&own, "words", put("撮影日", "撮影の日"));
    adopt(
        &place,
        words(
            json!([{"topic": "撮影日", "remove": ["撮影の日"]}, {"topic": "並び順", "remove": ["撮った日"]}]),
        ),
    );
    assert!(left(&cancel(&place, &fourth)).contains("もう辞書から外されている"));
}

/// 足した採用、外した採用の順に取り消す。外された語は、足した採用が取り消されていれば、どちらの後も戻らない
#[test]
fn kbp_32_a_cancelled_word_does_not_come_back() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    known(&place, "撮影日", Impact::Normal);
    let one = by_proxy(&own, "words", put("撮影日", "五番"));
    let more = json!({"topics": ["撮影日"], "words": [{"topic": "撮影日", "add": ["六番"]}]});
    let two = by_proxy(&own, "new", more);
    let both = json!([{"topic": "撮影日", "remove": ["五番", "六番"]}]);
    let last = by_proxy(&own, "words", words(both));
    assert_eq!(cancel(&place, &two)["warnings"], json!([]));
    assert_eq!(cancel(&place, &last)["warnings"], json!([]));
    assert_eq!(picked(&own, "六番"), json!([[], []]));
    assert_eq!(picked(&own, "五番"), json!([[], ["撮影日"]]));
    assert_eq!(cancel(&place, &one)["warnings"], json!([]));
    assert_eq!(picked(&own, "五番"), json!([[], []]));
}
