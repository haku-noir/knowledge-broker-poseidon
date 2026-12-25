//! 段階ごとに開く（`open`）。節の選び方と続きの切り方の一つずつは、`kbp-rules` の試験で確かめる。
//!
//! 流さない例：`level5-git`、`frozen` は取り込み元の文書、`level5-wmh`、`wmh-copy` はWMHの写し、`old-ref`、`old-ref-no-talk` は
//! 旧い参照の対応表が、まだないため。

mod common;

use std::fs;

use common::example::{ai_file, draft_of, example, replaced, same, same_with_file, write_ai_file};
use common::world::{self, ADMIN, AGENT, OTHER, draft, knows, prove, supersede, write};
use common::{Caller, Place};
use kbp_rules::knowledge::{Draft, Proof};
use kbp_rules::visibility::{Ai, Permit, Provider};
use serde_json::{Value, json};

const K1: &str = "kbp:knowledge/01QAP6EQ80VG2FJF7161CT8TCR";
const K5: &str = "kbp:knowledge/01QAP6SPT0GGHTZ1X9J5EK0YYZ";
const K7: &str = "kbp:knowledge/01QAP63QP0RW8FGP0885WWP7PX";
const R1: &str = "wmh:report/01QAP65J90MY8KCVVFC80JAKPW";
const R2: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCVF";
const N1: &str = "wmh:doc/01QAP5DRJ0PYFMEZVD8D8HC5AV@2";
const N3: &str = "wmh:doc/01QAP54KK05PG9W7XCE7RJAZGE@1";
const NOTHING: &str = "kbp:knowledge/01QAP30VM0NM418HTA2QJPQM4A";
const AI_FILE: (&str, &str) = ("KBP_AI", "@run/thread-K/ai.jsonl");

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    let bare = |own: &'static str| own.split('@').next().unwrap();
    for own in [R1, R2, bare(N1)] {
        world::read_from_peer(&place, own, None);
    }
    world::read_from_peer(&place, bare(N3), Some("codex"));
    place
}

fn agent<'a>(place: &'a Place, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", reader)])
}

fn codex() -> Ai {
    Ai::new(
        Permit::Allow,
        [(Provider::new("codex").unwrap(), Permit::Deny)],
    )
}

fn known(place: &Place, title: &str, body: &str, ai: Ai) -> String {
    let own = Draft {
        body: body.into(),
        ..draft(title)
    };
    knows(place, None, &write(&own, ai, &[]))
}

fn source(place: &Place, more: Value) -> String {
    let mut own = json!({"class": "paper", "title": "論文", "summary": "要点", "place": "棚"});
    let more = more.as_object().unwrap().clone();
    own.as_object_mut().unwrap().extend(more);
    let made = agent(place, "ai:claude").ok("source add", &[], Some(&own.to_string()));
    made["data"]["items"][0]["ref"].as_str().unwrap().into()
}

fn text(own: &Value) -> &str {
    own.as_str().unwrap()
}

fn all(own: &Value) -> &Vec<Value> {
    own.as_array().unwrap()
}

/// 段と参照を指して開く
fn at(own: &Caller, to: &str, level: u64, more: &[&str]) -> Value {
    let level = level.to_string();
    own.ok("open", &[&[to, "--level", &level], more].concat(), None)
}

fn names(own: &Value) -> Vec<&str> {
    all(&own["data"]["parts"])
        .iter()
        .map(|own| text(&own["name"]))
        .collect()
}

/// 続きを最後まで読み、名前ごとにつないだものと、初めの返事
fn read(own: &Caller, to: &str, level: u64) -> (Vec<Value>, Value) {
    let first = at(own, to, level, &["--show-restricted"]);
    let mut parts = all(&first["data"]["parts"]).clone();
    let mut after = first["more"]["next"].clone();
    let paged = after.is_string();
    for part in &parts {
        let limit =
            level == 2 || size(std::slice::from_ref(part), level) <= 16 * 1024 || level == 4;
        assert!(limit, "{to}");
    }
    while let Some(place) = after.as_str() {
        let got = at(own, to, level, &["--show-restricted", "--after", place]);
        let [part] = &all(&got["data"]["parts"])[..] else {
            panic!("続きに、節のほかがある: {got}");
        };
        let old = parts.iter_mut().find(|own| own["name"] == part["name"]);
        let old = old.unwrap();
        match part.get("text") {
            Some(own) => old["text"] = (text(&old["text"]).to_owned() + text(own)).into(),
            None => {
                let more = all(&part["items"]).clone();
                old["items"].as_array_mut().unwrap().extend(more);
            }
        }
        after = got["more"]["next"].clone();
    }
    for own in &mut parts {
        let bytes = match own.get("text") {
            Some(own) => text(own).len(),
            None => own["items"].to_string().len(),
        };
        assert!(paged || own["bytes"] == bytes, "{own}");
        own["bytes"] = bytes.into();
    }
    if paged {
        let whole = at(own, to, level, &["--all", "--show-restricted"]);
        assert_eq!(
            (&whole["more"]["next"], &whole["data"]["parts"][0]["bytes"]),
            (&Value::Null, &parts[0]["bytes"])
        );
        let same = |own: &Value| {
            parts
                .iter()
                .all(|part| all(&own["data"]["parts"]).contains(part))
        };
        assert!(same(&whole), "{to} {level}");
    }
    (parts, first)
}

/// `next` の `bytes` と比べる大きさ
fn size(parts: &[Value], level: u64) -> usize {
    match level {
        2 => json!(parts).to_string().len(),
        4 => parts[0]["items"].to_string().len(),
        _ => parts.iter().map(|own| text(&own["text"]).len()).sum(),
    }
}

/// `next` のすべてを、たどれるだけ開き、大きさを比べて、開いた参照と段を返す
fn follow(own: &Caller, all_of: &[&str]) -> Vec<(String, u64)> {
    let mut seen = Vec::new();
    let mut left: Vec<_> = all_of.iter().map(|to| at(own, to, 1, &[])).collect();
    while let Some(got) = left.pop() {
        for next in all(&got["data"]["next"]) {
            let key = (
                text(&next["ref"]).to_owned(),
                next["level"].as_u64().unwrap(),
            );
            if let Some(bytes) = next["bytes"].as_u64()
                && !seen.contains(&key)
            {
                let (parts, first) = read(own, &key.0, key.1);
                assert_eq!(size(&parts, key.1), bytes as usize, "{key:?}");
                left.push(first);
                seen.push(key);
            }
        }
    }
    seen
}

/// `now` は、WMHの記録を読む所ができるまで `unknown` になり、その分だけ、大きさが増える
fn unread(mut own: Value) -> Value {
    let data = &mut own["stdout"]["data"];
    for part in data["parts"].as_array_mut().unwrap() {
        if part["name"] == "evidence" {
            let items = part["items"].as_array_mut().unwrap();
            items
                .iter_mut()
                .for_each(|own| own["now"] = json!("unknown"));
            part["bytes"] = part["items"].to_string().len().into();
        }
    }
    let added = 4 * ("unknown".len() - "same".len()) as u64;
    for next in data["next"].as_array_mut().unwrap() {
        if next["level"] == 4 {
            next["bytes"] = (next["bytes"].as_u64().unwrap() + added).into();
        }
    }
    own
}

/// どこかにある `bytes` のすべて
fn sizes(own: &Value, to: &mut Vec<Value>) {
    for own in own.as_array().into_iter().flatten() {
        sizes(own, to);
    }
    for (name, own) in own.as_object().into_iter().flatten() {
        match name == "bytes" {
            true => to.push(own.clone()),
            false => sizes(own, to),
        }
    }
}

#[test]
fn opening_matches_the_examples() {
    let place = place();
    world::joined(&place, OTHER);
    let own = draft_of(&example("show.knowledge")["stdout"]["data"]["items"][0]);
    let own = write(&own, Ai::OPEN, &[]);
    let k1 = knows(&place, None, &own);
    let k1 = knows(&place, Some(&k1), &own);
    let quotes = [
        (
            R2,
            Proof::Origin,
            "撮影日のある写真20枚と、ない写真5枚で確かめた。",
        ),
        (
            N1,
            Proof::Origin,
            "写真の中の記録を先に見る。なければ、日付なしとする。",
        ),
        (
            R1,
            Proof::Case,
            "撮影日のある写真で、日付を読み取れることを確かめた。",
        ),
    ];
    for (to, role, quote) in quotes {
        prove(&place, &k1, &[(to, role, quote, None)]);
    }
    let quote = "預かった写真でも、同じ場所に記録があった。";
    let args = [
        "--ref",
        N3,
        "--role",
        "case",
        "--depth",
        "summary",
        "--excerpt",
        quote,
    ];
    let args = [&[&*k1][..], &args].concat();
    agent(&place, "ai:claude").ok("evidence add", &args, None);
    let k5 = knows(
        &place,
        None,
        &write(&draft("預かった写真"), Ai::OPEN, &[N3]),
    );

    let own = place.with(&[]);
    let bare = |own: &str| own.split('@').next().unwrap().to_owned();
    let ids = [(K1, &*bare(&k1))];
    for name in [
        "level1",
        "level2",
        "level3",
        "level4",
        "level4-show-restricted",
        "level4-codex",
    ] {
        let wanted = unread(replaced(&example(&format!("open.{name}")), &ids));
        let got = same_with_file(&own, &wanted);
        let [mut ours, mut theirs] = [Vec::new(), Vec::new()];
        sizes(&got["data"], &mut ours);
        sizes(&wanted["stdout"]["data"], &mut theirs);
        assert_eq!(ours, theirs, "{name}");
    }
    let ids = [(K5, &*bare(&k5))];
    same_with_file(&own, &example("open.not-found"));
    same_with_file(&own, &example("open.reader-changed"));
    same_with_file(&own, &replaced(&example("open.withheld"), &ids));

    let failed = replaced(&example("open.value-file-failed"), &ids);
    write_ai_file(&own, all(&failed["ai_file"]["before"]));
    let file = place.dir.join("run/thread-K/ai.jsonl");
    let read_only = |on| {
        let mut own = fs::metadata(&file).unwrap().permissions();
        own.set_readonly(on);
        fs::set_permissions(&file, own).unwrap();
    };
    read_only(true);
    same(&own, &failed);
    // 制限のないものは返し、制限のある根拠は分ける
    let writer = agent(&place, "ai:claude").set(AI_FILE.0, AI_FILE.1);
    let got = at(&writer, &k1, 4, &["--show-restricted"]);
    read_only(false);
    assert_eq!(got["warnings"].as_array().unwrap().len(), 1);
    assert_eq!(got["warnings"][0]["code"], "value_file_failed");
    assert_eq!(all(&got["data"]["parts"][0]["items"]).len(), 3);
    assert_eq!(got["data"]["restricted"][0]["ref"], N3);
    assert_eq!(&ai_file(&own), all(&failed["ai_file"]["after"]));
}

/// KBP-33。約束の例。元の版は、そのまま開ける
#[test]
fn kbp_33_a_lost_version_matches_the_example() {
    let place = place();
    let own = write(&draft("取り込み"), Ai::OPEN, &[]);
    let mut last = knows(&place, None, &own);
    for _ in 2..=3 {
        last = knows(&place, Some(&last), &own);
    }
    let person = place.with(&[]);
    let made = person.ok("backup create", &["--as", ADMIN], None);
    knows(&place, Some(&last), &own);
    let args = ["--as", ADMIN, "--for", "human", "--backup"];
    let backup = text(&made["data"]["backup"]["id"]);
    person.ok("backup restore", &[&args[..], &[backup]].concat(), None);
    let whole = last.replace("@3", "");
    let got = same_with_file(
        &person,
        &replaced(&example("open.lost-version"), &[(K7, &whole)]),
    );
    assert!(text(&got["error"]["message"]).contains("第3版"));
    let codex = agent(&place, "ai:codex");
    let asked = format!("{whole}@4#sec=目印");
    let error = codex.refused("open", &[&asked], None, "not_found");
    assert_eq!(error["refs"], json!([format!("{whole}@4")]));
    assert_eq!(at(&codex, &last, 2, &[])["data"]["heading"]["version"], 3);
}

/// KBP-15。改訂、置き換え、廃止の後も、当時の本文を開ける。今の版を送れなければ、番号だけを示す
#[test]
fn kbp_15_an_old_version_is_opened_as_it_was() {
    let place = place();
    let old = known(&place, "前", "# 甲\n前の本文", Ai::OPEN);
    let next = Draft {
        body: "# 甲\n秘めた本文".into(),
        ..draft("秘めた")
    };
    let newest = knows(&place, Some(&old), &write(&next, codex(), &[]));
    let other = known(&place, "秘めた先", "先", codex());
    let own = agent(&place, "ai:codex");
    let check = |state: &str, levels: &[u64]| {
        for &level in levels {
            let got = at(&own, &old, level, &[]);
            let head = &got["data"]["heading"];
            assert_eq!(
                (&head["title"], &head["state"]),
                (&json!("前の題"), &json!(state))
            );
            assert_eq!(
                (&head["version"], &head["current_version"]),
                (&json!(1), &json!(2))
            );
            assert!(!got.to_string().contains("秘めた"), "{got}");
        }
        let got = at(&own, &old, 3, &[]);
        assert_eq!(got["data"]["parts"][0]["text"], "前の本文");
        assert_eq!(
            at(&own, &old, 5, &[])["data"]["parts"][0]["text"],
            "# 甲\n前の本文"
        );
        for to in [&newest, &newest.replace("@2", "")] {
            own.refused("open", &[to], None, "withheld");
        }
    };
    check("current", &[1, 2, 4, 5]);
    supersede(&place, &other, &old);
    check("superseded", &[2]);
    let gone = known(&place, "廃止", "残る本文", Ai::OPEN);
    let args = ["--accept", "--as", ADMIN, "--for", "human"];
    let input = world::plan("retire", "", json!({"target": gone}));
    world::add(&place.with(&[]), &args, &input);
    let got = at(&own, &gone, 5, &[]);
    assert_eq!(got["data"]["heading"]["state"], "retired");
    assert_eq!(got["data"]["parts"][0]["text"], "残る本文");
}

/// `next` の参照と段は、そのまま渡せば開け、返る大きさは `bytes` と同じ。続きをつなぐと、`--all` と同じ
#[test]
fn every_next_opens_in_the_told_size() {
    let place = place();
    let long = "長い行".repeat(2000);
    let bodies = [
        format!(
            "前文\r\n\r\n# 親\r\n\r\n  字下げ\r\n## 同じ\r\n一\r\n## 同じ\r\n{long}\r\n## a b/#%「」\r\n終わり"
        ),
        format!(
            "---\ntitle: 甲\n---\n# {}\n文\n#\n名なし\n",
            "長".repeat(250)
        ),
        format!(
            "# 大きい\n{}\n## 後\n短い\n",
            "一行の文です。\n".repeat(900)
        ),
        "見出しのない本文\n".into(),
    ];
    let made = bodies
        .iter()
        .map(|own| known(&place, "開く", own, Ai::OPEN));
    let made: Vec<String> = made.collect();
    let paper = source(&place, json!({"caution": "注意\n二行", "terms": "条件"}));
    let spot = |own: &str, at: &str| format!("{own}#{at}");
    let mut targets = made[1..].to_vec();
    targets.extend([
        spot(&made[0], "line=6-7"),
        spot(&made[2], "sec=%E5%BE%8C"),
        spot(&made[0], "sec=a b/%23%25「」"),
        // 開けないものは、大きさが分からない
        spot(&made[0], "sec=ない"),
        spot(&paper, "page=3"),
        R2.into(),
    ]);
    for one in 0..3 {
        // 11件を超えるので、続きに分かれる
        for to in &targets[..if one == 0 { targets.len() } else { 1 }] {
            let role = [Proof::Origin, Proof::Case, Proof::Support][one];
            prove(&place, &made[0], &[(to, role, "抜粋", None)]);
        }
    }
    prove(&place, &made[1], &[(&paper, Proof::Case, "", None)]);
    let own = agent(&place, "ai:claude");
    let seen = follow(&own, &[&made[0], &paper]);
    for level in 2..=5 {
        assert!(seen.iter().any(|own| own.1 == level), "{level}");
    }
}

/// 長い目次は、続きに分かれる
#[test]
fn a_long_list_of_sections_is_paged() {
    let place = place();
    let body: String = (0..230).map(|at| format!("## 節{at}\n文{at}\n")).collect();
    let k = known(&place, "開く", &body, Ai::OPEN);
    let toc = (0..210).map(|at| json!({"heading": format!("章{at}"), "place": "棚"}));
    let paper = source(&place, json!({"toc": toc.collect::<Vec<_>>()}));
    let own = agent(&place, "ai:claude");
    for (to, count) in [(&k, 230), (&paper, 210)] {
        let (parts, first) = read(&own, to, 2);
        let toc = parts.iter().find(|own| own["name"] == "toc").unwrap();
        assert_eq!(
            (all(&toc["items"]).len(), &first["more"]["limited"]),
            (count, &json!(count - 200))
        );
        let told = at(&own, to, 1, &[])["data"]["next"][0]["bytes"].clone();
        assert_eq!(told, size(&parts, 2));
    }
    let (_, first) = read(&own, &k, 2);
    let after = text(&first["more"]["next"]);
    let got = at(&own, &k, 2, &["--after", after]);
    let last = all(&got["data"]["next"]).last().unwrap();
    assert_eq!(
        (&last["label"], all(&got["data"]["next"]).len()),
        (&json!("節229"), 30)
    );
}

/// でたらめな本文でも、同じに開ける
fn any_knowledge_opens(seed: u64) {
    let (place, mut dice) = (place(), seed);
    let mut roll = |most: usize| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        usize::try_from(dice % most as u64).unwrap()
    };
    let rows = [
        "# 甲",
        "## 甲",
        "## a%20 b",
        "### 乙 #",
        "#",
        "",
        "  字下げ",
        "```",
        "- 箇条",
        "文　",
    ];
    let mut last: Option<String> = None;
    for _ in 0..3 {
        let mut body = String::from("始め\n");
        for _ in 0..6 + roll(6) {
            body += &rows[roll(rows.len())].repeat(if roll(8) == 0 { 700 } else { 1 });
            body += ["\n", "\r\n"][roll(2)];
        }
        let own = known(&place, "開く", &body, Ai::OPEN);
        if let Some(last) = &last {
            let to = format!("{last}#line={}", 1 + roll(5));
            prove(
                &place,
                &own,
                &[
                    (&to, Proof::Case, "", None),
                    (last, Proof::Origin, "", None),
                ],
            );
        }
        last = Some(own);
    }
    let told = follow(&agent(&place, "ai:claude"), &[&last.unwrap()]).len();
    assert!(told > 5, "{told}");
}

#[test]
fn any_knowledge_opens_as_told() {
    any_knowledge_opens(0x9e37_79b9_7f4a_7c15);
}

#[test]
fn any_other_knowledge_opens_as_told() {
    any_knowledge_opens(0x1234_5678_9abc_def1);
}

/// `search` の `hit` も、段3でそのまま開け、大きさが同じ
#[test]
fn every_hit_opens_in_the_told_size() {
    let place = place();
    let bodies = [
        "前の目印一\n\n# 甲\n文\n",
        "# 同じ\n\n目印二\n\n## 下\n文\n\n# 同じ\n文",
        "# a b/#%\r\n\r\n目印三\r\n\r\n## 下\r\n文\r\n",
        "\n  目印四\n",
    ];
    for own in bodies {
        known(&place, "開く", own, Ai::OPEN);
    }
    let own = agent(&place, "ai:claude");
    let got = own.ok("search", &["目印"], None);
    let items = all(&got["data"]["knowledge"]["items"]);
    assert_eq!(items.len(), bodies.len());
    for one in items {
        let to = text(&one["hit"]["ref"]);
        let got = at(&own, to, 3, &[]);
        let part = &got["data"]["parts"][0];
        assert_eq!(
            (&part["bytes"], &part["ref"]),
            (&one["hit"]["bytes"], &json!(to))
        );
        assert!(text(&part["text"]).contains("目印"));
    }
}

/// 日時、ID、照合値と、送れない件数をそろえる
fn plain(own: &str) -> String {
    let mut own = own.to_owned();
    for (from, to) in [
        ("[0-9A-HJKMNP-TV-Z]{26}", "U"),
        ("[0-9]{4}-[0-9-]+T[0-9:.]+Z", "T"),
        (":[0-9a-f]{20}", ":M"),
        ("\"withheld\":[0-9]+", "W"),
        ("参照を示していない対象の件数: [0-9]+\n?", ""),
    ] {
        let from = regex::Regex::new(from).unwrap();
        own = from.replace_all(&own, to).into_owned();
    }
    own.trim_end().into()
}

/// KBP-11。`all` なら、codex に送れない根拠、知識、置き換え先を足す
fn hidden_world(all: bool) -> (Place, [String; 3]) {
    let place = place();
    let paper = source(&place, json!({"toc": [{"heading": "章", "place": "3頁"}]}));
    let body = "# 甲\n一\n# 乙\n二\n";
    let [k, other, old] = ["軸", "ほか", "前"].map(|own| known(&place, own, body, Ai::OPEN));
    let to = known(&place, "先", "先", if all { codex() } else { Ai::OPEN });
    supersede(&place, &to, &old);
    let hide = |of: &str, to: &str| {
        if all {
            let more = Some("隠した補足");
            prove(&place, of, &[(to, Proof::Applied, "隠した抜粋", more)]);
        }
    };
    let secret = if all {
        known(&place, "隠した", "# 隠した節\n隠した本文", codex())
    } else {
        String::new()
    };
    hide(&k, N3);
    hide(&k, &format!("{secret}#sec=隠した節"));
    for own in [&k, &other, &old] {
        prove(&place, own, &[(&paper, Proof::Case, "三頁", None)]);
    }
    hide(&other, N3);
    hide(&old, N3);
    prove(
        &place,
        &k,
        &[(&format!("{other}#sec=甲"), Proof::Origin, "一", None)],
    );
    hide(&secret, &paper);
    (place, [k, old, paper])
}

/// 開くもの（知識、置き換えられた知識、資料の番号）、箇所、段と、送れない件数
type Shown<'a> = (usize, &'a str, &'a [(&'a str, u64)]);

fn nothing_hidden_shows(asked: &[Shown]) {
    let worlds = [false, true].map(hidden_world);
    for (at, spot, levels) in asked {
        for (level, count) in *levels {
            let open = |(place, refs): &(Place, [String; 3])| {
                let own = agent(place, "ai:codex").set(AI_FILE.0, AI_FILE.1);
                write_ai_file(&own, &[json!({"ai": {"all": "allow", "except": {}}})]);
                let to = format!("{}{spot}", refs[*at]);
                let args = ["open", &to, "--level", level];
                let mut out = Vec::new();
                // 人向けの表示は、同じ返事から作るので、一部の段だけで見る
                let forms = [&["--json"][..], &[]];
                for form in &forms[..1 + usize::from(["2", "4"].contains(level))] {
                    let got = own.run(&[&args[..], form].concat(), None);
                    assert_eq!(got.code, 0, "{}", got.stdout);
                    out.push(got.stdout);
                }
                out.push(json!(ai_file(&own)).to_string());
                assert!(!out.concat().contains("隠した"));
                out
            };
            let [bare, full] = std::thread::scope(|scope| {
                let all = worlds.each_ref().map(|own| scope.spawn(|| open(own)));
                all.map(|own| own.join().unwrap())
            });
            let even = |all: &[String]| all.iter().map(|own| plain(own)).collect::<Vec<_>>();
            assert_eq!(even(&bare), even(&full), "{at} {level}");
            let own: Value = serde_json::from_str(&full[0]).unwrap();
            assert_eq!(own["more"]["withheld"], *count, "{at} {level}");
        }
    }
    let (place, [k, ..]) = &worlds[1];
    let got = at(&agent(place, "ai:claude"), k, 4, &[]);
    assert!(got.to_string().contains("隠した抜粋"));
    assert_eq!(got["more"]["withheld"], 0);
}

#[test]
fn kbp_11_hidden_evidence_shows_only_in_the_count() {
    let levels = [("1", 0), ("2", 0), ("3", 0), ("4", 2), ("5", 0)];
    nothing_hidden_shows(&[(0, "#sec=甲", &levels)]);
}

#[test]
fn kbp_11_hidden_knowledge_shows_only_in_the_count() {
    let old: [(&str, u64); 2] = [("2", 0), ("4", 1)];
    let paper = [("1", 0), ("2", 0), ("4", 1)];
    nothing_hidden_shows(&[(1, "", &old), (2, "", &paper)]);
}

/// 抜粋だけを送れなければ、行は返して、名前を `hidden` に入れる。ファイルがなければ、指す先より厳しい補足も伏せる
#[test]
fn an_excerpt_that_cannot_be_sent_is_left_out() {
    let place = place();
    let k = known(&place, "軸", "本文", Ai::OPEN);
    prove(&place, &k, &[(N3, Proof::Case, "隠した抜粋", None)]);
    world::read_from_peer(&place, N3.split('@').next().unwrap(), None);
    let codex = at(&agent(&place, "ai:codex"), &k, 4, &[]);
    let claude = at(&agent(&place, "ai:claude"), &k, 4, &[]);
    for got in [&codex, &claude] {
        let row = &got["data"]["parts"][0]["items"][0];
        assert_eq!(
            (&row["excerpt"], &row["hidden"]),
            (&Value::Null, &json!(["excerpt"]))
        );
        assert_eq!(got["more"]["withheld"], 0);
    }
    // ファイルがあれば、抜粋の値も合わせて、分けるか返す
    let own = agent(&place, "ai:claude").set(AI_FILE.0, AI_FILE.1);
    write_ai_file(&own, &[json!({"ai": {"all": "allow"}})]);
    let got = at(&own, &k, 4, &[]);
    assert_eq!(got["data"]["restricted"][0]["ref"], N3);
    assert_eq!(
        (all(&got["data"]["next"]).len(), ai_file(&own).len()),
        (0, 2)
    );
    let got = at(&own, &k, 4, &["--show-restricted"]);
    let row = &got["data"]["parts"][0]["items"][0];
    assert_eq!(row["excerpt"], "隠した抜粋");
    let last = ai_file(&own).pop().unwrap();
    assert_eq!((&last["ref"], &last["ai"]), (&json!(N3), &row["ai"]));
    assert_eq!(last["ai"]["except"], json!({"codex": "deny"}));
}

/// 資料を根拠にしている、有効な知識。取り消したもの、終わったもの、変更案は入らない
#[test]
fn a_source_shows_the_knowledge_that_cites_it() {
    let place = place();
    let one = source(&place, json!({"caution": "注意"}));
    let input = json!({"class": "tool", "title": "道具", "summary": "用途", "place": "新しい場所"});
    let own = agent(&place, "ai:claude");
    own.ok("source version", &[&one], Some(&input.to_string()));
    let two = one.replace("@1", "@2");
    let [a, b, old] = ["甲", "乙", "丙"].map(|own| known(&place, own, "本文", Ai::OPEN));
    prove(&place, &a, &[(&one, Proof::Case, "", None)]);
    prove(
        &place,
        &b,
        &[(&format!("{two}#page=2"), Proof::Origin, "", None)],
    );
    prove(&place, &old, &[(&two, Proof::Origin, "", None)]);
    supersede(&place, &b, &old);
    let got = at(&own, &two, 4, &[]);
    assert_eq!(names(&got), ["cited_by"]);
    let rows = all(&got["data"]["parts"][0]["items"]).iter();
    let rows: Vec<_> = rows
        .map(|own| (text(&own["ref"]), text(&own["role"]), &own["other_version"]))
        .collect();
    assert_eq!(
        rows,
        [(&*b, "origin", &json!(false)), (&*a, "case", &json!(true))]
    );
    let head = |to: &str| at(&own, to, 5, &[])["data"].clone();
    assert_eq!(
        (
            &head(&one)["heading"]["current_version"],
            &head(&one)["parts"]
        ),
        (&json!(2), &json!([]))
    );
    assert_eq!(
        (
            &head(&two)["heading"]["current_version"],
            &head(&two)["heading"]["place"]
        ),
        (&Value::Null, &json!("新しい場所"))
    );
    assert_eq!(names(&at(&own, &one, 2, &[])), ["caution"]);
}

/// 断り方と、続きの位置の誤り。断る文に、渡した文字を出さない
#[test]
fn what_cannot_be_opened_is_refused() {
    let place = place();
    let own = agent(&place, "ai:claude");
    let entry = own.ok("capture", &["--body", "気づき"], None);
    let entry = text(&entry["data"]["items"][0]["ref"]);
    let k = known(&place, "軸", "# 同じ\n一\n# 同じ\n二\n", Ai::OPEN);
    let hidden = known(&place, "隠した", "# 節\n本文", codex());
    for (to, code, next) in [
        (entry, "invalid_input", json!(["show"])),
        (
            "kbp:proposal/01QAP30VM0NM418HTA2QJPQM4A@1#sec=目印",
            "invalid_input",
            json!(["show"]),
        ),
        (R2, "unsupported", json!([])),
        ("wmh:new/目印", "unsupported", json!([])),
        (
            "acz:thread/01QAP30VM0NM418HTA2QJPQM4A",
            "unsupported",
            json!([]),
        ),
        ("git:1111aaaa@2222bbbb:目印.md", "unsupported", json!([])),
        ("w-0123456789abcdef", "unsupported", json!([])),
        ("new:kind/目印", "invalid_input", json!([])),
        (&format!("{k}#"), "invalid_input", json!([])),
        (NOTHING, "not_found", json!([])),
        (&k, "invalid_input", json!(["open"])),
        (&format!("{k}#sec=目印"), "not_found", json!(["open"])),
        (&format!("{k}#line=5"), "not_found", json!([])),
        (&format!("{k}#line=0-目印"), "invalid_input", json!([])),
    ] {
        let error = own.refused("open", &[to, "--level", "3"], None, code);
        assert_eq!(
            (&error["next"], &error["refs"]),
            (&next, &json!([])),
            "{to}"
        );
        assert!(!error.to_string().contains("目印"), "{error}");
    }
    let error = own.refused(
        "open",
        &[&format!("{k}#sec=同じ"), "--level", "5"],
        None,
        "invalid_input",
    );
    let refs = ["line=1-2", "line=3-4"].map(|own| format!("{k}#{own}"));
    assert_eq!(error["refs"], json!(refs));
    at(&own, &refs[1], 3, &[]);
    let reader = agent(&place, "ai:codex");
    for spot in ["#sec=節", "#sec=ない", "#sec=", ""] {
        let error = reader.refused(
            "open",
            &[&format!("{hidden}{spot}"), "--level", "3"],
            None,
            "withheld",
        );
        assert_eq!(error["refs"], json!([hidden]));
    }
    own.refused("open", &[&k, "--level", "6"], None, "invalid_input");
    own.refused(
        "open",
        &[&k, "--level", "1", "--after", "0:"],
        None,
        "invalid_input",
    );

    let long = known(&place, "長い", &"続く文\n".repeat(3000), Ai::OPEN);
    let got = at(&own, &long, 5, &[]);
    let next = text(&got["more"]["next"]);
    let (count, _) = next.split_once(':').unwrap();
    let moved = [
        next.replacen(count, "1", 1),
        next.replacen(count, "99999999", 1),
        "x".into(),
        format!("{next}0"),
    ];
    for after in moved
        .iter()
        .map(|own| (&long, own))
        .chain([(&k, &next.to_owned())])
    {
        let args = [after.0, "--level", "5", "--after", after.1];
        assert_eq!(
            own.refused("open", &args, None, "resync")["next"],
            json!(["open"])
        );
    }
}

/// 前後は、残りに全文が入るときだけ返し、入らなければ `next` に並べる。`--all` なら、どれも返す
#[test]
fn neighbors_are_returned_only_when_they_fit() {
    let place = place();
    let text_of = |name: &str, count| format!("# {name}\n{}", "長い\n".repeat(count));
    let first = text_of("一", 1300) + &text_of("二", 1300) + &text_of("三", 10);
    let second = text_of("三", 10) + &text_of("四", 3000) + &text_of("五", 10);
    let [first, second] = [first, second].map(|own| known(&place, "並び", &own, Ai::OPEN));
    let own = agent(&place, "ai:claude");
    let open = |k: &str, spot: &str, more: &[&str]| {
        let got = at(&own, &format!("{k}#sec={spot}"), 5, more);
        let next = all(&got["data"]["next"]).iter();
        let next: Vec<String> = next.map(|own| text(&own["label"]).into()).collect();
        let after = got["more"]["next"].clone();
        (names(&got).join(" "), next.join(" "), after)
    };
    let none = Value::Null;
    assert_eq!(
        open(&first, "二", &[]),
        (
            "section after".into(),
            "一 全体（--all）".into(),
            none.clone()
        )
    );
    assert_eq!(
        open(&second, "三", &[]),
        ("section".into(), "四 全体（--all）".into(), none.clone())
    );
    let (parts, next, after) = open(&second, "四", &[]);
    assert_eq!((&*parts, &*next), ("section", "三 五 全体（--all）"));
    let last = open(&second, "四", &["--after", text(&after)]);
    assert_eq!(last, (parts, next, none.clone()));
    assert_eq!(
        open(&second, "四", &["--all"]),
        ("section before after".into(), "全体（--all）".into(), none)
    );
}

/// 人向けの表示は、本文を書かれたまま示す。続き、次に開くもの、参照も分かる
#[test]
fn people_read_the_text_as_it_is_written() {
    let place = place();
    let body = format!(
        "# 甲\r\n\r\n- 一\r\n  - \"二\"\r\n\r\n# 乙\n{}",
        "続く文\n".repeat(3000)
    );
    let k = known(&place, "軸", &body, Ai::OPEN);
    prove(&place, &k, &[(R2, Proof::Case, "抜粋", None)]);
    let own = agent(&place, "ai:claude");
    let run = |args: &[&str]| {
        let got = own.run(&[&["open"], args].concat(), None);
        assert_eq!(got.code, 0);
        got.stdout.replace("\r\n", "\n")
    };
    let got = run(&[&format!("{k}#sec=甲"), "--level", "3"]);
    assert!(
        got.contains(&format!("バイト {k}#sec=%E7%94%B2\n- 一\n  - \"二\"\n")),
        "{got}"
    );
    assert!(
        got.contains(&format!("次: --level 4 {k}  根拠 1件（")),
        "{got}"
    );
    let got = run(&[&format!("{k}#sec=乙"), "--level", "3"]);
    assert!(
        got.contains("\n続き: --after ") && !got.contains('{'),
        "{got}"
    );
    let got = run(&[&k]);
    for part in [
        "〔applies_when〕",
        "〔toc〕",
        &format!("次: --level 3 {k}#sec=%E4%B9%99  乙（"),
    ] {
        assert!(got.contains(part), "{got}");
    }
}
