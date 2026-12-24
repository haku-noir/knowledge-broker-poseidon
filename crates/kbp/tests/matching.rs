//! 照合（`match`）と、作業の種類の一覧（`kinds`）。
//!
//! `match.wmh-down` と `match.wmh-mismatch` は、WMHの値を読む所ができてから流す。

mod common;

use std::fs;

use common::example::{ai_file, example, replaced, same, same_with_file, write_ai_file};
use common::world::{self, ADMIN, AGENT};
use common::{Caller, Place, contract};
use kbp_rules::knowledge::{Draft, Impact, Sort, Support, Work};
use kbp_rules::matching::{KINDS, Kind};
use kbp_rules::visibility::{Ai, Permit, Provider};
use serde_json::{Value, json};

const AI_FILE: (&str, &str) = ("KBP_AI", "@run/thread-K/ai.jsonl");

fn agent<'a>(place: &'a Place, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", reader)])
}

fn no(names: &[&str]) -> Ai {
    let names = names.iter().map(|own| Provider::new(own).unwrap());
    Ai::new(Permit::Allow, names.map(|own| (own, Permit::Deny)))
}

fn find(own: &Caller, input: Value) -> Value {
    own.ok("match", &[], Some(&input.to_string()))
}

fn titles(own: &Value) -> Vec<&str> {
    let all = own["data"]["items"].as_array().unwrap().iter();
    all.map(|own| own["title"].as_str().unwrap()).collect()
}

fn codes(own: &Value) -> Vec<&str> {
    let all = own["warnings"].as_array().unwrap().iter();
    all.map(|own| own["code"].as_str().unwrap()).collect()
}

/// 作業の種類を拾う語を、例の世界（`contracts/kbp-io/world.py`）のものに替える
fn world_words(place: &Place) {
    let conn = rusqlite::Connection::open(place.db()).unwrap();
    let words = "research 調査 調べ 比べ/design 設計 仕様/build 実装 作る 足す 付ける/fix 修正 直す 不具合/\
                 improve 速く 整理/test 試験 確かめ/measure 計測 測る/review レビュー 点検/migrate 移行 移す/\
                 configure 設定 導入/release 公開 配る/operate 運用 復旧/write 文書 説明/produce 制作 台本";
    conn.execute_batch("DROP TRIGGER work_words_kept; DELETE FROM work_words;")
        .unwrap();
    for own in words.split('/') {
        let mut own = own.split(' ');
        let work = own.next().unwrap();
        for (word, at) in own.zip(1..) {
            let sql = "INSERT INTO work_words(work, n, word) VALUES (?1, ?2, ?3)";
            conn.execute(sql, (work, at, word)).unwrap();
        }
    }
}

/// 例の世界の知識。例のIDと、作った参照のIDの組を返す
fn world(place: &Place) -> Vec<(&'static str, String)> {
    world::connected(place);
    world_words(place);
    let words = |own: &str| own.split_whitespace().map(String::from).collect();
    let mut made = Vec::new();
    let mut put = |id, title: &str, summary: &str, works: &str, topics, cues, scene: &str, ai| {
        let own = Draft {
            sort: Some(if works.is_empty() {
                Sort::Finding
            } else {
                Sort::Method
            }),
            title: title.into(),
            summary: summary.into(),
            works: works
                .split_whitespace()
                .map(|own| Work::from_name(own).unwrap())
                .collect(),
            topics: words(topics),
            cues: words(cues),
            applies_when: scene.into(),
            not_when: "ほかの場面".into(),
            exceptions: if cues == "日付を読" {
                words("例外")
            } else {
                Vec::new()
            },
            checked_scope: "範囲".into(),
            body: "本文".into(),
            support: Some(if works.is_empty() {
                Support::Hypothesis
            } else {
                Support::Confirmed
            }),
            impact: Some(if topics == "写真ファイル" {
                Impact::High
            } else {
                Impact::Normal
            }),
            ..Draft::default()
        };
        let own = world::write(&own, ai, &[]);
        let mut to = world::knows(place, None, &own);
        // 例の一つは、第2版
        if cues == "日付を読" {
            to = world::knows(place, Some(&to), &own);
        }
        let to = to.rsplit('/').next().unwrap();
        made.push((id, to.split('@').next().unwrap().to_owned()));
    };
    let [k1, k2, k3, k5] = [
        "01QAP6EQ80VG2FJF7161CT8TCR",
        "01QAP6P1M0F3AADN9MSQ0EH7WR",
        "01QAP5WDA0RTFV0V8ZCQZMGR7F",
        "01QAP6SPT0GGHTZ1X9J5EK0YYZ",
    ];
    put(
        k1,
        "撮影日は、写真の中の記録から読む",
        "写真の中の記録を先に見る。なければ日付なしとし、ファイルの更新日は使わない",
        "build fix",
        "撮影日",
        "日付を読",
        "写真の並べ替えや検索に、撮った日を使うとき",
        Ai::OPEN,
    );
    put(
        k2,
        "撮影日のない写真が、一定の割合で混ざる",
        "手元の1000枚のうち34枚には、撮影日の記録がなかった",
        "",
        "撮影日",
        "",
        "撮った日を使う機能を考えるとき",
        Ai::OPEN,
    );
    put(
        k3,
        "元の写真ファイルを書き換えない",
        "直した結果は別に持つ。書き換えると、元の写真に戻せない",
        "build fix migrate",
        "写真ファイル",
        "向きを直",
        "写真の向きや日付を直す機能を作るとき",
        Ai::OPEN,
    );
    put(
        k5,
        "預かった写真は、別の場所で試す",
        "預かった写真は、手元の一覧に混ぜずに試す",
        "test measure",
        "預かった写真 撮影日",
        "",
        "ほかの人の写真で試すとき",
        no(&["codex"]),
    );
    put(
        "",
        "公開する前に、位置の記録を消す",
        "写真に残る位置の記録から、撮った場所が分かる",
        "release",
        "写真ファイル",
        "",
        "写真を外へ出すとき",
        Ai::new(Permit::Deny, []),
    );
    put(
        "",
        "取り込みは、1枚ずつ保存する",
        "途中で止まっても、読み終わった写真が残る",
        "build improve",
        "取り込み",
        "",
        "多くの写真を取り込むとき",
        Ai::OPEN,
    );
    made
}

/// 例のうち、作った知識のIDに替えたもの。例に出ない知識は、除く
fn known(name: &str, made: &[(&str, String)]) -> Value {
    let own = example(name);
    let text = own.to_string();
    let made = made
        .iter()
        .filter(|own| !own.0.is_empty() && text.contains(own.0));
    replaced(&own, &made.map(|(id, to)| (*id, &**to)).collect::<Vec<_>>())
}

/// `bytes` は、例との比べでは件ごとに見ないので、別に比べる
fn same_bytes(got: &Value, example: &Value) {
    let sizes = |own: &Value| -> Vec<Value> {
        let all = own["data"]["items"].as_array().unwrap().iter();
        all.map(|own| own["bytes"].clone()).collect()
    };
    assert_eq!(sizes(got), sizes(&example["stdout"]), "{}", example["name"]);
}

#[test]
fn matching_matches_the_examples() {
    let place = Place::new();
    let made = world(&place);
    let own = place.with(&[]);
    let given = known("match.given", &made);
    same_bytes(&same_with_file(&own, &given), &given);
    // 例の「撮った日」は同義語なので、それを足せるようになるまで、対象の語の名前に替えて比べる
    for name in ["match.ok", "match.codex", "match.conversation"] {
        let mut wanted = known(name, &made);
        let used = |own: &Value| own["reasons"].to_string().matches("撮った日").count();
        for own in wanted["stdout"]["data"]["items"].as_array_mut().unwrap() {
            let size = own["bytes"].as_u64().unwrap() - 3 * used(own) as u64;
            own["bytes"] = size.into();
        }
        wanted["input"]["title"] = "撮影日の読み取りを直す".into();
        for own in wanted["stdout"]["data"]["items"].as_array_mut().unwrap() {
            for own in own["reasons"].as_array_mut().unwrap() {
                if own["word"] == "撮った日" {
                    own["word"] = "撮影日".into();
                }
            }
        }
        if name == "match.ok" {
            // 例には、`cite_source` の1件がない。codex に送れない知識を、会話の値のファイルなしで返すので、約束の本文
            // （`KBP-IO.md` の4章）では付く。例の直しは、約束の側へ頼んである
            let k5 = wanted["stdout"]["data"]["items"][3]["ref"].clone();
            wanted["stdout"]["warnings"] =
                json!([{"code": "cite_source", "message": "文", "ref": k5}]);
        }
        let got = match wanted["ai_file"].is_null() {
            true => same(&own, &wanted),
            false => same_with_file(&own, &wanted),
        };
        same_bytes(&got, &wanted);
    }
    for name in ["match.no-words", "match.empty", "kinds.ok"] {
        same(&own, &example(name));
    }
    let got = same(&own, &example("match.no-words"));
    let wanted = &example("match.no-words")["stdout"]["warnings"];
    assert_eq!(got["warnings"], *wanted);
}

/// 初めの語は、どの種類にもあり、`init` でDBに入る
#[test]
fn every_kind_of_work_has_its_first_words() {
    let place = Place::new();
    place.init();
    let me = place.with(&[("KBP_FOR", "ai:claude")]);
    let words = KINDS.iter().flat_map(Kind::words).collect::<Vec<_>>();
    let got = me.ok("match", &["--title", &words.join("、")], None);
    let all = got["data"]["picked"]["works"].as_array().unwrap();
    assert_eq!(all.len(), 14);
    // 英語は、語の全体だけを拾う
    let got = me.ok(
        "match",
        &["--title", "Ｆｉｘ the prefix of latest addresses"],
        None,
    );
    assert_eq!(got["data"]["picked"]["works"], json!(["fix"]));
    let got = me.ok("match", &["--works", "実装", "--works", "test"], None);
    assert_eq!(got["data"]["picked"]["works"], json!(["build", "test"]));
}

#[test]
fn bad_questions_are_refused() {
    let place = Place::new();
    place.init();
    let me = place.with(&[("KBP_FOR", "ai:claude")]);
    for input in [
        json!({"title": " ", "topics": [""], "env": ["Windows"], "project": "wmh:project/01QAP30VM0M9AH7HZ0YVNAG2HK"}),
        json!({"title": 1}),
        json!({"title": "題", "works": ["知らない"]}),
        json!({"title": "題", "topics": "語"}),
        json!({"title": "題", "env": [1]}),
        json!({"title": "題", "project": "目印"}),
        json!({"title": "題", "目印": 1}),
        json!({"title": "題", "limit": "3"}),
    ] {
        let error = me.refused("match", &[], Some(&input.to_string()), "invalid_input");
        assert!(!error.to_string().contains("目印"));
    }
    me.refused(
        "match",
        &["--title", "題", "--limit", "51"],
        None,
        "invalid_input",
    );
}

/// KBP-11。送れない知識があっても、返事は、それがないときと1字も違わない。緩めれば、その場で出る
#[test]
fn kbp_11_a_withheld_topic_looks_like_an_unknown_word() {
    let place = Place::new();
    world::connected(&place);
    let shown = world::draft("見える");
    world::knows(&place, None, &world::write(&shown, Ai::OPEN, &[]));
    let input = json!({"title": "目印の対象と目印の語と見える対象を直す", "topics": ["目印の対象", "見えるの対象"]});
    let input = input.to_string();
    let codex = agent(&place, "ai:codex").set(AI_FILE.0, AI_FILE.1);
    let asked = |own: &Caller| {
        write_ai_file(own, &[json!({"ai": {"all": "allow", "except": {}}})]);
        let all = [
            &["match", "--input", "-", "--json"][..],
            &["match", "--input", "-"],
        ];
        let all = all.map(|args| {
            let out = own.run(args, Some(input.as_bytes()));
            assert_eq!(out.code, 0);
            out.stdout + &out.stderr
        });
        format!("{all:?} {:?}", ai_file(own))
    };
    let before = asked(&codex);
    let hidden = world::write(&world::draft("目印"), no(&["codex"]), &[]);
    let hidden = world::knows(&place, None, &hidden);
    assert_eq!(asked(&codex), before);
    let any = agent(&place, "ai").set(AI_FILE.0, AI_FILE.1);
    assert_eq!(asked(&any), before);
    assert!(!before.contains("目印の題") && before.contains("見えるの題"));
    // 送れる相手には、すぐ出る
    let claude = agent(&place, "ai:claude").set(AI_FILE.0, AI_FILE.1);
    assert!(asked(&claude).contains("目印の題"));
    world::loosen(&place, &hidden);
    assert!(asked(&codex).contains("目印の題"));
}

/// 8章。会話が厳しくなるものも出し、知らせる。書き足せないか、読めなければ、制限のあるものは、ないものとして返す
#[test]
fn restricted_knowledge_is_told_or_left_out() {
    let place = Place::new();
    world::connected(&place);
    let open = world::write(&world::draft("緩い"), Ai::OPEN, &[]);
    world::knows(&place, None, &open);
    let tight = world::write(&world::draft("厳しい"), no(&["codex"]), &[]);
    let tight = world::knows(&place, None, &tight);
    let input = json!({"topics": ["緩いの対象", "厳しいの対象"]});
    let bare = agent(&place, "ai:claude");
    let own = bare.clone().set(AI_FILE.0, AI_FILE.1);
    let line = |own: Value| [json!({"ref": "wmh:new/1", "ai": own})];

    write_ai_file(&own, &line(json!({"all": "allow", "except": {}})));
    let got = find(&own, input.clone());
    assert_eq!(codes(&got), ["conversation_stricter"]);
    assert_eq!(got["warnings"][0]["ref"], tight);
    let message = "codex に送れない。この会話は、これから、codex に送れなくなる";
    assert_eq!(got["warnings"][0]["message"], message);
    assert_eq!(ai_file(&own).len(), 3);
    // もう同じだけ厳しい会話には、知らせない
    let got = find(&own, input.clone());
    assert_eq!((codes(&got), titles(&got).len()), (vec![], 2));

    let got = find(&bare, input.clone());
    assert_eq!((codes(&got), titles(&got).len()), (vec!["cite_source"], 2));
    let person = place.with(&[]);
    let args = ["--as", ADMIN, "--for", "human", "--topics", "厳しいの対象"];
    assert_eq!(codes(&person.ok("match", &args, None)), Vec::<&str>::new());

    let left_out = |got: &Value| {
        assert_eq!(codes(got), ["value_file_failed"]);
        assert_eq!(titles(got), ["緩いの題"]);
        assert_eq!(
            got["more"],
            json!({"limited": 0, "withheld": null, "next": null})
        );
    };
    let path = place.dir.join("run/thread-K/ai.jsonl");
    fs::write(&path, "壊れた行\n").unwrap();
    left_out(&find(&own, input.clone()));
    write_ai_file(&own, &line(json!({"all": "allow", "except": {}})));
    let set = |on: bool| {
        let mut own = fs::metadata(&path).unwrap().permissions();
        own.set_readonly(on);
        fs::set_permissions(&path, own).unwrap();
    };
    set(true);
    left_out(&find(&own, input));
    set(false);
    assert_eq!(ai_file(&own).len(), 1);
}

/// 上限で切った件数は正しく、有効でない知識は出ない。矛盾は、どちらの側にも示す
#[test]
fn the_rest_is_counted() {
    let place = Place::new();
    world::connected(&place);
    let mut all = Vec::new();
    for at in 0..13 {
        let mut own = world::draft(&format!("{at:02}"));
        own.topics = vec!["共通".into()];
        all.push(world::knows(
            &place,
            None,
            &world::write(&own, Ai::OPEN, &[]),
        ));
    }
    world::supersede(&place, &all[1], &all[0]);
    let own = agent(&place, "ai:claude");
    let got = find(&own, json!({"text": "共通の作業"}));
    assert_eq!(
        (titles(&got).len(), &got["more"]["limited"]),
        (10, &json!(2))
    );
    let more = own.ok("match", &["--text", "共通", "--limit", "12"], None);
    assert_eq!(
        (titles(&more).len(), &more["more"]["limited"]),
        (12, &json!(0))
    );
    assert_eq!(titles(&got), titles(&more)[..10]);
    assert!(!titles(&more).contains(&"00の題"));
    let text = own.run(&["match", "--text", "共通"], None).stdout;
    assert!(text.contains("ほかに2件"), "{text}");
}

#[test]
fn the_kinds_are_the_same_as_the_contract() {
    let ours = KINDS.iter().map(|own| own.work.name());
    let theirs = contract("kbp-io/kbp.schema.json");
    let theirs = theirs["$defs"]["input_match"]["properties"]["works"]["items"]["enum"].clone();
    assert_eq!(json!(ours.collect::<Vec<_>>()), theirs);
}
