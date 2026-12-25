//! 対象の語の同義語を、変更案で辞書に入れ、照合で使い、取り消して外す。検査の条件の一つずつは `kbp-rules`、無作為の列、途中の停止、
//! 控えから戻した後の全部の比べは `kbp-store` の試験で確かめる。

mod common;

use std::fs;

use common::example::{ai_file, write_ai_file};
use common::world::{self, ADMIN, AGENT, OTHER, add, deny_codex, loosen, plan, propose};
use common::{Caller, Place};
use kbp_rules::visibility::Ai;
use serde_json::{Value, json};

const REPORT: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCVF";
const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];
const AI_FILE: &str = "@run/thread-K/ai.jsonl";
const TURN: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=1";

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

/// 対象の語 `topic` だけを持つ知識
fn known(place: &Place, topic: &str) -> String {
    let own = kbp_rules::knowledge::Draft {
        topics: vec![topic.into()],
        ..world::draft(&format!("{topic}の知識"))
    };
    world::knows(place, None, &world::write(&own, Ai::OPEN, &[]))
}

/// 対象の語 `topic` の知識を作り、同義語 `words` を足す変更案
fn words(topic: &str, words: &[&str]) -> Value {
    json!({"topics": [topic], "words": [{"topic": topic, "add": words}]})
}

/// 文から拾った語と、当たった知識の理由の語
fn picked(own: &Caller, text: &str) -> (Vec<String>, Vec<String>) {
    let got = own.ok("match", &["--text", text], None);
    let texts = |own: &Value| -> Vec<String> {
        let all = own.as_array().unwrap().iter();
        all.map(|own| own.as_str().unwrap().into()).collect()
    };
    let items = got["data"]["items"].as_array().unwrap().iter();
    let reasons = items.flat_map(|own| own["reasons"].as_array().unwrap());
    let reasons = reasons.map(|own| own["word"].as_str().unwrap().into());
    (texts(&got["data"]["picked"]["topics"]), reasons.collect())
}

fn is_picked(own: &Caller, text: &str) -> bool {
    !picked(own, text).0.is_empty()
}

/// 別の担当として採用する
fn accept(own: &Caller, plan: &str) -> Value {
    own.call("proposal accept", &[plan, "--expect", "1"], None)
}

fn accepted(own: &Caller, plan: &str) {
    let got = accept(own, plan);
    assert_eq!(got["ok"], true, "{got}");
}

/// 利用者の判断として採用し、記録の番号を返す
fn by_proxy(own: &Caller, plan: &str) -> String {
    let proxy = ["--decided-by", ADMIN, "--source", TURN];
    let args = [&[plan, "--expect", "1"][..], &proxy].concat();
    own.ok("proposal accept", &args, None);
    let got = own.ok("proposal show", &[plan], None);
    let all = got["data"]["decisions"].as_array().unwrap();
    all.last().unwrap()["record"].as_str().unwrap().into()
}

fn cancel(place: &Place, record: &str) -> Value {
    let own = json!({"record": record, "action": "cancel", "reason": "まだ決めていない"});
    let input = json!({"items": [own]}).to_string();
    place.with(&[]).ok("review", &PERSON, Some(&input))
}

/// 変更案に書いた同義語は、採用するまで効かず、人向けの表示、`show`、`inbox` に出る。改訂のひな形には入れない
#[test]
fn synonyms_work_once_they_are_adopted() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    // 影響が「大」の知識を置き換えるので、人の番に出る
    let mut more = words("撮影日", &["撮った日", "EXIF"]);
    more["replaces"] = json!([known(&place, "撮影日")]);
    let made = propose(&own, "new", "一", more);
    assert_eq!(picked(&own, "撮った日を読む"), (vec![], vec![]));

    let got = own.ok("proposal show", &[&made], None);
    let changes = got["data"]["changes"].as_array().unwrap();
    let change = changes.iter().find(|own| own["field"] == "words").unwrap();
    let added = json!([{"topic": "撮影日", "add": ["撮った日", "EXIF"]}]);
    assert_eq!((&change["before"], &change["after"]), (&json!([]), &added));
    let whole = own.ok("show", &[&made], None);
    let whole = &whole["data"]["items"][0]["detail"]["changes"];
    assert_eq!(*whole, got["data"]["changes"]);
    let text = own.run(&["proposal", "show", &made], None).stdout;
    assert!(text.contains("撮った日"), "{text}");
    let person = place.with(&[]);
    let inbox = person.ok("inbox", &PERSON, None);
    let after = inbox["data"]["items"][0]["after"].as_str().unwrap();
    assert!(after.contains("words: 撮影日（撮った日、EXIF）"), "{after}");

    let args = [&[&*made, "--expect", "1"][..], &PERSON].concat();
    let done = person.ok("proposal accept", &args, None);
    let new = done["data"]["items"][1]["ref"].as_str().unwrap().to_owned();
    let hit = |word: &str| (vec!["撮影日".to_owned()], vec![word.to_owned()]);
    assert_eq!(picked(&own, "撮った日を読む"), hit("撮った日"));
    assert_eq!(picked(&own, "Ｅｘｉｆを読む"), hit("EXIF"));
    // 名前があれば、同義語より先に示す
    assert_eq!(picked(&own, "撮った日と撮影日"), hit("撮影日"));
    let got = own.ok("match", &["--topics", "exif"], None);
    assert_eq!(got["data"]["picked"]["topics"], json!(["撮影日"]));

    let got = own.ok("proposal template", &["--target", &new], None);
    let text = got["data"]["text"].as_str().unwrap();
    assert!(text.contains("words: []"), "{text}");
}

/// 同義語は、足した知識が改訂、廃止されても、使う知識があるうちは効く
#[test]
fn synonyms_outlive_the_knowledge_that_brought_them() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let other = agent(&place, OTHER, "ai:claude");
    let made = propose(&own, "new", "一", words("撮影日", &["撮った日"]));
    let done = accept(&other, &made);
    let new = done["data"]["items"][1]["ref"].as_str().unwrap().to_owned();
    known(&place, "撮影日");
    let more = json!({"target": new, "topics": ["撮影日"], "impact": "大"});
    accepted(&other, &propose(&own, "revise", "直した", more));
    assert_eq!(picked(&own, "撮った日").1, ["撮った日"; 2]);
    let retire = plan("retire", "", json!({"target": new.replace("@1", "@2")}));
    let args = [&["--accept"][..], &PERSON].concat();
    add(&place.with(&[]), &args, &retire);
    assert_eq!(picked(&own, "撮った日").1, ["撮った日"]);
}

/// 書く人に見える重なりは、書くときに断る。書き方の違いは無視し、結ばれている語を示す
#[test]
fn an_overlap_is_refused_when_it_is_seen() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let other = agent(&place, OTHER, "ai:claude");
    let date = known(&place, "撮影日");
    known(&place, "並び順");
    accepted(
        &other,
        &propose(&own, "new", "一", words("撮影日", &["撮った日", "EXIF"])),
    );

    let new = |more: Value| ("new", more);
    let revised = |more: Value| {
        let mut own = json!({"target": date, "title": "撮影日の知識の題", "summary": "撮影日の知識の要点",
            "applies_when": "撮影日の知識の場面", "exceptions": ["撮影日の知識の例外"],
            "checked_scope": "撮影日の知識の範囲", "body": "撮影日の知識の本文", "topics": ["撮影日"],
            "cues": ["撮影日の知識の語"], "impact": "大"});
        own.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        ("revise", own)
    };
    for ((action, more), told) in [
        (new(words("別", &["ＥＸＩＦ"])), "「撮影日」"),
        (new(words("別", &["並び順"])), "「並び順」"),
        (new(json!({"topics": ["exif"]})), "「撮影日」"),
        (
            new(json!({"topics": ["別", "他"], "words": [{"topic": "別", "add": ["他"]}]})),
            "「他」",
        ),
        (
            new(json!({"topics": ["別"], "words": [{"topic": "他", "add": ["語"]}]})),
            "topics に書いた語だけ",
        ),
        (
            revised(json!({"topics": ["撮影日", "撮った日"]})),
            "「撮影日」",
        ),
        (
            revised(words("撮影日", &["撮った日", "exif", "撮影日"])),
            "変わる所がない",
        ),
    ] {
        let input = plan(action, "二", more).to_string();
        let error = own.refused("proposal add", &[], Some(&input), "invalid_input");
        assert!(error["message"].as_str().unwrap().contains(told), "{error}");
        fs::write(place.dir.join("a.json"), input).unwrap();
        let got = own.ok("proposal check", &["--input", "a.json"], None);
        let mut checks = got["data"]["checks"].as_array().unwrap().iter();
        assert!(
            checks.any(|own| own["message"] == error["message"]),
            "{got}"
        );
    }
    // 書き方だけが違う対象の語と同義語、もう結ばれている同義語は、断らない
    let more = json!({"topics": ["exif2", "撮影日"], "words": [{"topic": "exif2", "add": ["EXIF2"]},
                                                              {"topic": "撮影日", "add": ["exif"]}]});
    accepted(&other, &propose(&own, "new", "三", more));
}

/// 出したときに見えなかった重なりが、採用のときに見えれば、直してもらう。使う知識のなくなった語とは、重ねてよい
#[test]
fn an_overlap_seen_later_is_a_conflict() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let other = agent(&place, OTHER, "ai:claude");
    let one = propose(&own, "new", "四", words("色", &["色合い"]));
    let two = propose(&own, "new", "五", words("調子", &["色合い"]));
    accepted(&other, &one);
    let error = accept(&other, &two)["error"].clone();
    assert_eq!(
        (&error["code"], &error["next"]),
        (&json!("conflict"), &json!(["proposal revise"]))
    );
    assert!(
        error["message"].as_str().unwrap().contains("「色」"),
        "{error}"
    );
    let mended = plan("new", "五", words("調子", &["階調"])).to_string();
    let got = own.ok("proposal revise", &[&two], Some(&mended));
    let two = got["data"]["items"][0]["ref"].as_str().unwrap();
    other.ok("proposal accept", &[two, "--expect", "2"], None);
    assert_eq!(picked(&own, "階調").0, ["調子"]);

    world::teach(&place, "古い", &["昔"]);
    assert!(!is_picked(&own, "昔"));
    accepted(&other, &propose(&own, "new", "七", words("前", &["昔"])));
    assert_eq!(picked(&own, "昔").0, ["前"]);
}

/// KBP-32。取り消すと、その採用で足した同義語だけを外す。ほかの採用も足していれば残る。改訂の採用でも同じ
#[test]
fn kbp_32_a_synonym_stays_while_any_adoption_has_it() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let k = known(&place, "撮影日");
    known(&place, "撮影日");
    let mut more = words("撮影日", &["撮った日"]);
    let one = propose(&own, "new", "一", more.clone());
    (more["target"], more["impact"]) = (k.into(), "大".into());
    let two = propose(&own, "revise", "二", more);
    let [one, two] = [one, two].map(|plan| by_proxy(&own, &plan));
    assert_eq!(cancel(&place, &one)["warnings"], json!([]));
    assert!(is_picked(&own, "撮った日"));
    assert_eq!(cancel(&place, &two)["warnings"], json!([]));
    assert!(!is_picked(&own, "撮った日") && is_picked(&own, "撮影日"));
}

/// KBP-10、11。同義語の値は、足した変更案の版の値。元の資料が後から厳しくなれば、送れない相手の辞書から消える。知識だけを緩めても
/// 出ず、変更案も緩めれば出る
#[test]
fn kbp_10_a_synonym_follows_the_proposal_that_added_it() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let mut more = words("撮影日", &["撮った日"]);
    more["basis"] = json!([REPORT]);
    let made = propose(&own, "new", "一", more);
    let got = accept(&agent(&place, OTHER, "ai:claude"), &made);
    let k = got["data"]["items"][1]["ref"].as_str().unwrap();
    let codex = agent(&place, OTHER, "ai:codex");
    assert!(is_picked(&codex, "撮った日"));
    world::read_from_peer(&place, REPORT, Some("codex"));
    assert!(!is_picked(&codex, "撮った日") && !is_picked(&codex, "撮影日"));
    loosen(&place, k);
    assert!(!is_picked(&codex, "撮った日") && is_picked(&codex, "撮影日"));

    // 見出しは緩くても、当たった同義語の分を、会話の値に書き足す
    let talk = own.clone().set("KBP_AI", AI_FILE);
    let open = json!({"all": "allow", "except": {}});
    write_ai_file(&talk, &[json!({"ref": "wmh:new/1", "ai": open})]);
    let got = talk.ok("match", &["--text", "撮った日"], None);
    assert_eq!(got["warnings"][0]["code"], "conversation_stricter");
    assert_eq!(got["warnings"][0]["ref"], made);
    let refs = ai_file(&talk);
    let refs: Vec<_> = refs[1..]
        .iter()
        .map(|own| own["ref"].as_str().unwrap())
        .collect();
    assert_eq!(refs, [k, &made]);

    let args = [&[&*made, "--ai", "allow"][..], &PERSON].concat();
    place.with(&[]).ok("visibility", &args, None);
    assert_eq!(picked(&codex, "撮った日").1, ["撮った日"]);
}

/// KBP-28。断る文からも、制限のある語の結び付きが分かるので、返す前に、会話の値のファイルに書く。書き足せなければ、結果を返さない
#[test]
fn kbp_28_a_refusal_that_shows_a_word_is_told() {
    let place = place();
    let bare = agent(&place, AGENT, "ai:claude");
    let own = bare.clone().set("KBP_AI", AI_FILE);
    known(&place, "撮影日");
    let made = propose(&bare, "new", "一", words("撮影日", &["撮った日"]));
    accepted(&agent(&place, OTHER, "ai:claude"), &made);
    deny_codex(&place, ADMIN, &made);
    let input = plan("new", "二", words("別", &["撮った日"])).to_string();
    fs::write(place.dir.join("a.json"), &input).unwrap();
    let start = [json!({"ref": "wmh:new/1", "ai": {"all": "allow", "except": {}}})];
    let calls = |own: &Caller| {
        let add = own.call("proposal add", &["--input", "a.json"], None);
        let lines = ai_file(own).len();
        let check = own.call("proposal check", &["--input", "a.json"], None);
        (add, check, lines)
    };
    write_ai_file(&own, &start);
    let (add, check, lines) = calls(&own);
    assert_eq!(
        (&add["error"]["code"], &check["ok"]),
        (&json!("invalid_input"), &json!(true))
    );
    let codex = json!({"all": "allow", "except": {"codex": "deny"}});
    let expected = json!({"ref": made, "ai": codex});
    let all = ai_file(&own);
    // 似た知識の行もある
    let told = all.iter().filter(|own| **own == expected).count();
    assert_eq!((lines, told), (2, 2), "{all:?}");

    // ファイルがなければ、元に挙げるように伝える
    let (add, check, _) = calls(&bare);
    assert_eq!(add["error"]["refs"], json!([made]));
    assert!(add["error"].to_string().contains("basis に挙げて"), "{add}");
    let told = &check["warnings"][0];
    assert_eq!(
        (&told["code"], &told["ref"]),
        (&json!("cite_source"), &json!(made))
    );

    write_ai_file(&own, &start);
    let path = place.dir.join("run/thread-K/ai.jsonl");
    let set = |on: bool| {
        let mut own = fs::metadata(&path).unwrap().permissions();
        own.set_readonly(on);
        fs::set_permissions(&path, own).unwrap();
    };
    set(true);
    let (add, check, _) = calls(&own);
    set(false);
    for got in [add, check] {
        assert_eq!(got["error"]["code"], "unavailable", "{got}");
        assert!(!got.to_string().contains("撮影日"), "{got}");
    }
}

/// 照合、変更案の作成と検査、`show` の返事の全部。参照と操作ID、日時は、流すたびに違うので除く
fn everything(place: &Place, plans: &[String]) -> Vec<String> {
    let codex = agent(place, OTHER, "ai:codex").set("KBP_AI", AI_FILE);
    let open = json!({"ref": "wmh:new/1", "ai": {"all": "allow", "except": {}}});
    write_ai_file(&codex, &[open]);
    let ids = regex::Regex::new("[0-9A-HJKMNP-TV-Z]{26}|[0-9-]{10}T[0-9:.]+Z").unwrap();
    let mut all = Vec::new();
    let mut run = |args: &[&str], input: Option<&Value>| {
        let input = input.map(|own| own.to_string().into_bytes());
        // 人向けの表示は、語を渡す操作でだけ見る
        let both = ["match", "add"].iter().any(|own| args.contains(own));
        for more in &[&["--json"][..], &[]][..1 + usize::from(both)] {
            let out = codex.run(&[args, more].concat(), input.as_deref());
            let text = format!("{args:?} {} {} {}", out.code, out.stdout, out.stderr);
            all.push(ids.replace_all(&text, "…").into_owned());
        }
    };
    for text in ["目印の語と撮影日", "目印の語", "目印の別の語"] {
        run(&["match", "--text", text], None);
        run(&["match", "--topics", text], None);
    }
    let inputs = [
        // 送れない同義語と、同じ語、ほかの語に重ねる
        plan("new", "試し", words("撮影日", &["目印の語"])),
        plan("new", "試し", words("別", &["目印の語", "目印の別の語"])),
        plan("new", "試し", json!({"topics": ["目印の語"]})),
        // 送れる重なりは、同じに断る
        plan("new", "試し", words("別", &["見える語", "目印の語"])),
    ];
    for input in &inputs {
        run(&["proposal", "check", "--input", "-"], Some(input));
        run(
            &["proposal", "add", "--dry-run", "--input", "-"],
            Some(input),
        );
    }
    for own in plans {
        run(&["show", own], None);
        run(&["proposal", "show", own], None);
    }
    run(&["proposal", "list", "--state", "open"], None);
    all.extend(
        ai_file(&codex)
            .iter()
            .map(|own| ids.replace_all(&own.to_string(), "…").into_owned()),
    );
    all
}

/// codex に送れない同義語 `hidden` を足した領域と、codex に送れる知識、重なる語を持つ変更案、送れない変更案
fn scene(hidden: &[&str]) -> (Place, [String; 3]) {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let other = agent(&place, OTHER, "ai:claude");
    let k = known(&place, "撮影日");
    let made = propose(&own, "new", "一", words("撮影日", &["見える語"]));
    accepted(&other, &made);
    // 確かめるときには、送れない同義語が、もうある
    let shown = propose(&own, "new", "二", words("別", &["目印の語"]));
    let made = propose(&own, "new", "三", words("撮影日", hidden));
    accepted(&other, &made);
    deny_codex(&place, ADMIN, &made);
    (place, [k, shown, made])
}

/// KBP-11。送れない同義語があっても、返事は、ないときと変わらない。言い当てても分からず、送れる変更案の検査の結果も変わらない
#[test]
fn kbp_11_a_withheld_synonym_cannot_be_noticed() {
    let look = |hidden: &[&str]| {
        let own = scene(hidden);
        (everything(&own.0, &own.1), own.0)
    };
    let ((before, _), (after, with)) = std::thread::scope(|scope| {
        let without = scope.spawn(|| look(&["ただの語"]));
        let with = look(&["目印の語", "目印の別の語"]);
        (without.join().unwrap(), with)
    });
    assert_eq!(before.len(), after.len());
    for (before, after) in before.iter().zip(&after) {
        assert_eq!(before, after);
    }
    // 送れる相手には出て、重なりも断る
    let claude = agent(&with, OTHER, "ai:claude");
    assert_eq!(picked(&claude, "目印の別の語").0, ["撮影日"]);
    let input = plan("new", "試し", words("別", &["目印の語"])).to_string();
    claude.refused("proposal add", &[], Some(&input), "invalid_input");
}

/// 送れない語とは、見えない担当どうしなら、重なったまま採用でき、どちらの語としても拾う。前からある語なので、関係のない改訂は断らない
#[test]
fn an_unseen_overlap_is_allowed() {
    let with = scene(&["目印の語"]);
    let claude = agent(&with.0, OTHER, "ai:claude");
    let codex = [AGENT, OTHER].map(|own| agent(&with.0, own, "ai:codex"));
    let made = propose(&codex[0], "new", "四", json!({"topics": ["目印の語"]}));
    let done = accept(&codex[1], &made);
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(picked(&claude, "目印の語").0, ["撮影日", "目印の語"]);
    assert_eq!(picked(&codex[0], "目印の語").0, ["目印の語"]);
    let k = done["data"]["items"][1]["ref"].clone();
    let more = json!({"target": k, "topics": ["目印の語"], "body": "直した本文"});
    let own = agent(&with.0, AGENT, "ai:claude");
    accepted(&claude, &propose(&own, "revise", "四", more));
    // 送れる変更案でも、見える人が採用しようとすれば、重なりを示して止める
    let error = accept(&claude, &with.1[1])["error"].clone();
    assert_eq!(error["code"], "conflict", "{error}");
}

/// 印の種類
fn marks(place: &Place, known: &str) -> Value {
    let args = [&[known][..], &PERSON].concat();
    let own = place.with(&[]).ok("show", &args, None);
    own["data"]["items"][0]["detail"]["marks"].clone()
}

fn refs(done: &Value) -> Vec<String> {
    let all = done["data"]["items"].as_array().unwrap().iter();
    all.map(|own| own["ref"].as_str().unwrap().into()).collect()
}

/// 同義語を足した変更案だけが不可になると、その語では出なくなる。影響が「大」で、同じ相手にまだ送れる知識に、見直しの印を付け、返事に並べる
#[test]
fn hiding_a_synonym_marks_what_it_brought() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let codex = agent(&place, OTHER, "ai:codex");
    let [high, closed] = [known(&place, "撮影日"), known(&place, "撮影日")];
    deny_codex(&place, ADMIN, &closed);
    let args = [&["--accept"][..], &PERSON].concat();
    let normal = plan("new", "通常", json!({"topics": ["撮影日"]}));
    place
        .with(&[])
        .ok("proposal add", &args, Some(&normal.to_string()));
    let entry = own.ok("capture", &[], Some(r#"{"body": "元の文"}"#));
    let entry = refs(&entry).remove(0);
    let more = json!([{"topic": "撮影日", "add": ["撮った日"]}]);
    let words = propose(&own, "words", "", json!({"words": more, "basis": [entry]}));
    accepted(&codex, &words);
    assert!(is_picked(&codex, "撮った日を直す"));

    let done = own.ok("visibility", &[&words, "--ai", "allow,codex=deny"], None);
    // 影響が「大」でない知識と、もう送れない知識は、並べない
    assert_eq!(refs(&done), [&*words, &*high]);
    assert!(!is_picked(&codex, "撮った日を直す"));
    assert_eq!(marks(&place, &high), json!(["scope"]));
    // 元から伝わったときも同じ。送れない変更案のためなら、つながりを示さずに、件数にする
    let clear = [&high, "--kind", "scope", "--reason", "確かめた"];
    // 変更案を送れない相手には、印もないもの
    codex.refused("mark clear", &clear, None, "not_found");
    own.ok("mark clear", &clear, None);
    let done = codex.ok("visibility", &[&entry, "--ai", "allow,agy=deny"], None);
    assert_eq!(
        (refs(&done), &done["more"]["withheld"]),
        (vec![entry], &json!(3))
    );
    assert_eq!(marks(&place, &high), json!(["scope"]));
}
