//! 語で探す（`search`）。語の分け方と並べ方の一つずつは、`kbp-rules` の試験で確かめる。

mod common;

use std::fs::{self, File};
use std::thread::sleep;
use std::time::Duration;

use common::copies::{EXAMPLE_TALK, as_copied, example_talk, put as put_copies};
use common::example::{ai_file, example, replaced, same, same_with_file, write_ai_file};
use common::repos::{Change, commit, commit_at, configure, file, index, new, with};
use common::world::{self, ADMIN, AGENT, OTHER};
use common::{Caller, Place};
use kbp_rules::knowledge::{Draft, Impact, Sort, Support, Work};
use kbp_rules::visibility::{Ai, Permit, Provider};
use rusqlite::Connection;
use serde_json::{Value, json};

const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];
const AI_FILE: (&str, &str) = ("KBP_AI", "@run/thread-K/ai.jsonl");
const OPEN: &str = r#"{"ai":{"all":"allow","except":{}}}"#;

/// WMHにつないだ領域と、`git` の設定。`more` は、設定に足す行
fn place(more: &str) -> Place {
    let place = Place::new();
    world::connected(&place);
    configure(&place, more);
    place
}

fn agent<'a>(place: &'a Place, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", reader)])
}

fn no(names: &[&str]) -> Ai {
    let names = names.iter().map(|own| Provider::new(own).unwrap());
    Ai::new(Permit::Allow, names.map(|own| (own, Permit::Deny)))
}

/// 人が本人として行う
fn person(place: &Place, op: &str, args: &[&str], input: Value) -> Value {
    let input = (!input.is_null()).then(|| input.to_string());
    let args = [args, &PERSON].concat();
    place.with(&[]).ok(op, &args, input.as_deref())
}

fn register(place: &Place, name: &str, more: Value) {
    let input = with(new(name, &place.path(name)), more);
    person(place, "collection add", &[], input);
}

fn find(own: &Caller, args: &[&str]) -> Value {
    own.ok("search", args, None)
}

/// 欄の題
fn titles(own: &Value, column: &str) -> Vec<String> {
    let all = own["data"][column]["items"].as_array().unwrap().iter();
    all.map(|own| own["title"].as_str().unwrap().into())
        .collect()
}

fn codes(own: &Value) -> Vec<&str> {
    let all = own["warnings"].as_array().unwrap().iter();
    all.map(|own| own["code"].as_str().unwrap()).collect()
}

/// 題と本文だけの知識
fn known(place: &Place, title: &str, body: &str, topics: &[&str], ai: Ai) -> String {
    let own = Draft {
        title: title.into(),
        body: body.into(),
        topics: topics.iter().map(|own| (*own).into()).collect(),
        ..world::draft("地の文")
    };
    // 並びは日時で決まるので、同じ時刻にしない
    sleep(Duration::from_millis(2));
    world::knows(place, None, &world::write(&own, ai, &[]))
}

/// 例の道具
fn tool() -> Value {
    json!({"class": "tool", "title": "datepeek", "summary": "写真の中の日付の記録を一覧にする", "place": "datepeek <写真>",
           "terms": "MIT", "caution": "日本語のフォルダ名では、引用符で囲む", "version_check": "datepeek --version"})
}

/// 例の世界（`contracts/kbp-io/world.py`）のうち、KBPだけで作れるもの。例のIDと、作ったIDの組を返す
fn example_world(place: &Place) -> Vec<(&'static str, String)> {
    world::joined(place, OTHER);
    let mut made = Vec::new();
    let mut put = |id,
                   [title, summary, scene, body]: [&str; 4],
                   works: &str,
                   topics: &str,
                   impact,
                   ai,
                   last: Option<&str>| {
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
            topics: topics.split_whitespace().map(String::from).collect(),
            applies_when: scene.into(),
            not_when: "ほかの場面".into(),
            exceptions: (works == "build fix")
                .then(|| "例外".into())
                .into_iter()
                .collect(),
            checked_scope: "範囲".into(),
            body: body.into(),
            support: Some(if works.is_empty() {
                Support::Hypothesis
            } else {
                Support::Confirmed
            }),
            impact: Some(impact),
            ..Draft::default()
        };
        sleep(Duration::from_millis(2));
        let own = world::write(&own, ai, &[]);
        let to = world::knows(place, last, &own);
        made.push((id, to[14..40].to_owned()));
        to
    };
    let k4 = [
        "撮影日は、ファイルの更新日から読む",
        "更新日を撮った日とみなす",
        "撮った日を使うとき",
        "## やり方\n\nファイルの更新日を読む。\n",
    ];
    let k4 = put(
        "01QAP5K8B07FB7RC9R9TR25VVN",
        k4,
        "build",
        "撮影日",
        Impact::Normal,
        Ai::OPEN,
        None,
    );
    let k3 = [
        "元の写真ファイルを書き換えない",
        "直した結果は別に持つ。書き換えると、元の写真に戻せない",
        "写真の向きや日付を直す機能を作るとき",
        "## やり方\n\n直した結果は、別のファイルか、アプリの記録に持つ。\n",
    ];
    put(
        "01QAP5WDA0RTFV0V8ZCQZMGR7F",
        k3,
        "build fix migrate",
        "写真ファイル",
        Impact::High,
        Ai::OPEN,
        None,
    );
    let k1 = [
        "撮影日は、写真の中の記録から読む",
        "写真の中の記録を先に見る。なければ日付なしとし、ファイルの更新日は使わない",
        "写真の並べ替えや検索に、撮った日を使うとき",
        "## やり方\n\n写真の中の記録から、撮影日を読む。記録がなければ、日付なしとして残す。\n\n## 理由\n\n更新日が変わるため。\n",
    ];
    let first = put(
        "",
        k1,
        "build fix",
        "撮影日",
        Impact::Normal,
        Ai::OPEN,
        None,
    );
    world::supersede(place, &first, &k4);
    let k2 = [
        "撮影日のない写真が、一定の割合で混ざる",
        "手元の1000枚のうち34枚には、撮影日の記録がなかった",
        "撮った日を使う機能を考えるとき",
        "## 分かったこと\n\n手元の1000枚のうち34枚に、撮影日の記録がなかった。\n",
    ];
    put(
        "01QAP6P1M0F3AADN9MSQ0EH7WR",
        k2,
        "",
        "撮影日",
        Impact::Normal,
        Ai::OPEN,
        None,
    );
    let k5 = [
        "預かった写真は、別の場所で試す",
        "預かった写真は、手元の一覧に混ぜずに試す",
        "ほかの人の写真で試すとき",
        "## やり方\n\n試す場所を分け、終わったら写しを消す。\n",
    ];
    put(
        "01QAP6SPT0GGHTZ1X9J5EK0YYZ",
        k5,
        "test measure",
        "預かった写真 撮影日",
        Impact::Normal,
        no(&["codex"]),
        None,
    );
    let k6 = [
        "公開する前に、位置の記録を消す",
        "写真に残る位置の記録から、撮った場所が分かる",
        "写真を外へ出すとき",
        "撮影日も消す",
    ];
    put(
        "",
        k6,
        "release",
        "写真ファイル",
        Impact::High,
        Ai::new(Permit::Deny, []),
        None,
    );
    let k7 = [
        "取り込みは、1枚ずつ保存する",
        "途中で止まっても、読み終わった写真が残る",
        "多くの写真を取り込むとき",
        "## やり方\n\n1枚ごとに保存し、止まった所から続ける。\n",
    ];
    // 例は、第3版
    let mut last = None;
    for id in ["", "", "01QAP63QP0RW8FGP0885WWP7PX"] {
        let own = put(
            id,
            k7,
            "build improve",
            "取り込み",
            Impact::Normal,
            Ai::OPEN,
            last.as_deref(),
        );
        last = Some(own);
    }
    // 例は、第2版
    put(
        "01QAP6EQ80VG2FJF7161CT8TCR",
        k1,
        "build fix",
        "撮影日",
        Impact::Normal,
        Ai::OPEN,
        Some(&first),
    );
    let paper = json!({
        "class": "paper", "title": "写真に残る日付の記録のしかた", "place": "<資料の場所>/dates.pdf",
        "summary": "形式ごとに、日付が残る場所をまとめた架空の論文", "terms": "引用だけ可",
        "toc": [{"heading": "1 はじめに", "place": "#page=1"}, {"heading": "3 形式ごとの違い", "place": "#page=4"}],
    });
    let skill = json!({
        "class": "skill", "title": "photo-check", "place": "<home>/skills/photo-check", "own": true,
        "summary": "写真の扱いを変える前に、確かめる手順",
    });
    for (id, own) in [
        ("01QAP3A0K06JSCTAZEK032FHAW", paper),
        ("01QAP3BV60VACMXJJDJ8XR35HH", tool()),
        ("01QAP3DNS0XC2DVQC66XSASYRM", skill),
    ] {
        let to = person(place, "source add", &[], own.clone())["data"]["items"][0]["ref"].take();
        let to = to.as_str().unwrap();
        if own["class"] == "tool" {
            // 例は、第2版
            person(place, "source version", &[to], own);
        }
        made.push((id, to[11..37].to_owned()));
    }
    let body = "# 撮影日の扱い\n\n撮影日を読む順と、日付のない写真の出し方を決める。\n\n# 読み取りの順\n\n写真の中の記録を読む。なければ日付なしとする。\n\n# 元の写真\n\n元の写真ファイルには書き込まない。直した結果は別に持つ。\n";
    commit(
        place,
        "写真整理アプリ",
        "main",
        "",
        &[file("docs/design/DATES.md", body)],
    );
    register(place, "写真整理アプリ", json!({"repo_id": REPO}));
    frozen_app(place);
    // 廃止した製品の記録の写し。参照は、[`ours`] が取り出して合わせる
    let talk = put_copies(place, &[(EXAMPLE_TALK, &example_talk())], "allow").remove(0);
    made.push((COPY, talk));
    person(place, "sync", &[], Value::Null);
    wmh_documents(place);
    made
}

/// 例の、凍結した取り込み元。本線にない文書が、三つの枝で違い、最も新しいのは `try/date`
fn frozen_app(place: &Place) {
    let name = "前のアプリ";
    commit_at(place, name, "main", "", &[], 1_700_000_000);
    let branches = [
        ("try/name", 1_700_000_100, "ファイル名の日付を使う。"),
        ("try/scan", 1_700_000_200, "取り込んだ日を使う。"),
        (
            "try/date",
            1_700_000_300,
            "撮影日の記録がなければ、更新日を使う。",
        ),
    ];
    for (branch, at, text) in branches {
        let body = format!("# 日付の決め方\n\n{text}\n");
        let files = [file("docs/design/OLD_DATES.md", &body)];
        commit_at(place, name, branch, "main", &files, at);
    }
    register(place, name, json!({"repo_id": OLD}));
    person(place, "collection freeze", &[name], Value::Null);
}

/// 例の、WMHの文書を2件、索引に入れる
fn wmh_documents(place: &Place) {
    world::read_from_peer(place, "wmh:doc/01QAP5DRJ0PYFMEZVD8D8HC5AV", None);
    world::read_from_peer(place, "wmh:doc/01QAP54KK05PG9W7XCE7RJAZGE", Some("codex"));
    world::indexed(
        place,
        &[
            [
                "wmh:doc/01QAP5DRJ0PYFMEZVD8D8HC5AV@2",
                "2020-04-01T10:01:00.000Z",
                "撮影日の読み取り方の検討",
                "写真の中の記録を先に見て、なければ日付なしとする",
                "# 撮影日の読み取り方の検討\n\n写真の中の記録を先に見る。なければ、日付なしとする。ファイルの更新日は使わない。\n",
            ],
            [
                "wmh:doc/01QAP54KK05PG9W7XCE7RJAZGE@1",
                "2020-04-01T09:37:00.000Z",
                "預かった写真の一覧",
                "試すために預かった写真の一覧",
                "# 預かった写真\n\n撮影日の分かる写真だけを預かった。架空の一覧。\n",
            ],
        ],
    );
}

/// `made` の中の、写しの参照の印。例の文にない文字にする
const COPY: &str = "<copy>";

const REPO: &str = "9f1c2d3e4b5a69788796a5b4c3d2e1f00f1e2d3c";
const COMMIT: &str = "3333cccc4444dddd5555eeee6666ffff7777aaaa";
const OLD: &str = "7c6b5a49382716055f4e3d2c1b0a99887766554a";
const OLD_COMMIT: &str = "8888aaaa9999bbbb0000cccc1111dddd2222eeee";

/// 例の、作ったIDとコミットを替えたもの。写しは [`as_copied`] で合わせる
fn ours(name: &str, made: &[(&'static str, String)], commit: &str) -> Value {
    let copy = made.iter().find(|own| own.0 == COPY).unwrap();
    let own = as_copied(&example(name), &copy.1);
    let text = own.to_string();
    let mut pairs: Vec<(&str, &str)> = made.iter().map(|(id, to)| (*id, &**to)).collect();
    pairs.push((COMMIT, commit));
    pairs.retain(|own| !own.0.is_empty() && text.contains(own.0));
    replaced(&own, &pairs)
}

/// 例の世界と、作ったIDと、文書のコミット
fn examples() -> (Place, Vec<(&'static str, String)>, String) {
    let place = place("");
    let made = example_world(&place);
    let mut made = made;
    let tip = common::repos::git(&place, &["-C", "前のアプリ", "rev-parse", "try/date"]);
    made.push((OLD_COMMIT, tip));
    let commit = common::repos::git(&place, &["-C", "写真整理アプリ", "rev-parse", "main"]);
    (place, made, commit)
}

const COLUMNS: [&str; 3] = ["knowledge", "documents", "past"];

fn compared(names: &[&str]) {
    let (place, made, commit) = examples();
    let sizes = |own: &Value, column: &str| -> Vec<Value> {
        let all = own[column]["items"].as_array().unwrap().iter();
        all.map(|own| own["hit"]["bytes"].clone()).collect()
    };
    for name in names {
        let wanted = ours(&format!("search.{name}"), &made, &commit);
        let got = same_with_file(&place.with(&[]), &wanted);
        let (got, wanted) = (&got["data"], &wanted["stdout"]["data"]);
        for column in COLUMNS {
            assert_eq!(sizes(got, column), sizes(wanted, column), "{name}");
        }
    }
}

#[test]
fn searching_matches_the_examples() {
    compared(&["ok", "show-restricted", "already-limited", "all"]);
}

#[test]
fn finding_little_matches_the_examples() {
    compared(&["codex", "partial", "none"]);
}

#[test]
fn a_frozen_document_matches_the_example() {
    let (place, made, commit) = examples();
    same_with_file(&place.with(&[]), &ours("open.frozen", &made, &commit));
}

#[test]
fn failures_match_the_examples() {
    let (place, made, commit) = examples();
    let own = place.with(&[]);
    let ours = |name: &str| ours(name, &made, &commit);
    same(&own, &ours("search.no-value-file"));
    for name in ["search.resync", "search.unsupported"] {
        same_with_file(&own, &example(name));
    }
    let wanted = ours("search.value-file-unreadable");
    let path = place.dir.join("run/thread-K/ai.jsonl");
    write_ai_file(&own, wanted["ai_file"]["before"].as_array().unwrap());
    let set = |on: bool| {
        let mut own = fs::metadata(&path).unwrap().permissions();
        own.set_readonly(on);
        fs::set_permissions(&path, own).unwrap();
    };
    set(true);
    same(&own, &wanted);
    set(false);
    assert_eq!(
        ai_file(&own),
        *wanted["ai_file"]["after"].as_array().unwrap()
    );

    let folder = place.dir.join("写真整理アプリ");
    fs::rename(&folder, place.dir.join("移した")).unwrap();
    age(&place, 3600);
    same_with_file(&own, &ours("search.stale"));
    fs::write(index(&place), "壊れた索引").unwrap();
    same_with_file(&own, &ours("search.index-unavailable"));
}

/// どのパスも送れない取り込み元は、あることも示さない
#[test]
fn a_hidden_collection_matches_the_example() {
    let place = place("");
    world::joined(&place, OTHER);
    let example = example("search.collection-hidden");
    let absent = same_with_file(&place.with(&[]), &example);
    common::repos::repository(&place, "預かりもの");
    let ai = json!({"ai": {"all": "allow", "except": {"codex": "deny"}}});
    register(&place, "預かりもの", ai);
    let hidden = same_with_file(&place.with(&[]), &example);
    for own in [absent, hidden] {
        assert_eq!(own["error"], example["stdout"]["error"]);
    }
}

#[test]
fn a_tool_is_found_by_its_use() {
    let place = place("");
    let source = person(&place, "source add", &[], tool())["data"]["items"][0]["ref"].take();
    let source = source.as_str().unwrap();
    person(&place, "source version", &[source], tool());
    let example = example("search.tool");
    let wanted = replaced(&example, &[("01QAP3BV60VACMXJJDJ8XR35HH", &source[11..37])]);
    let got = same_with_file(&place.with(&[]), &wanted);
    let hit = |own: &Value| own["data"]["documents"]["items"][0]["hit"].clone();
    assert_eq!(hit(&got), hit(&wanted["stdout"]));
}

/// 索引を、`seconds` 秒前に確かめたことにする
fn age(place: &Place, seconds: i64) {
    let conn = Connection::open(index(place)).unwrap();
    let sql = "UPDATE index_state SET checked_at = checked_at - 1000 * ?1";
    conn.execute(sql, [seconds]).unwrap();
}

/// 決まらない値（日時、ID、コミット、続きの位置の照合値）をそろえた返事
fn plain(text: &str) -> String {
    let mut own = text.to_owned();
    for (from, to) in [
        ("[0-9A-HJKMNP-TV-Z]{26}", "U"),
        ("[0-9]{4}-[0-9-]+T[0-9:.]+Z", "T"),
        ("([0-9]+):[0-9a-f]{20}", "$1:M"),
        ("[0-9a-f]{40}", "C"),
    ] {
        own = regex::Regex::new(from)
            .unwrap()
            .replace_all(&own, to)
            .into_owned();
    }
    own
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, most: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % most as u64).unwrap()
    }

    fn some(&mut self, pool: &[&str]) -> String {
        let all = (0..=self.roll(3)).map(|_| pool[self.roll(pool.len())]);
        all.collect::<Vec<_>>().join("と")
    }
}

const POOL: [&str; 6] = ["写真", "設定", "Exif", "カメラ", "目盛り", "２０%"];

/// 同じ `seed` なら、送れるものは同じになる。`all` なら、codex に送れないものも、間に作る
fn random_world(seed: u64, all: bool) -> Place {
    let (place, mut dice) = (place(""), Dice(seed));
    let codex = json!({"all": "allow", "except": {"codex": "deny"}});
    if all {
        // 知識は送れて、同義語だけを送れないものと、対象の語も送れないもの
        for (topic, word, whole) in [("写真", "カメラ", false), ("目盛り", "設定", true)]
        {
            let input = world::plan(
                "new",
                "隠した",
                json!({"topics": [topic], "words": [{"topic": topic, "add": [word]}]}),
            );
            let made = person(&place, "proposal add", &["--accept"], input);
            let item = |at: usize| {
                made["data"]["items"][at]["ref"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            };
            world::deny_codex(&place, ADMIN, &item(0));
            if whole {
                world::deny_codex(&place, ADMIN, &item(1));
            } else {
                person(
                    &place,
                    "proposal add",
                    &["--accept"],
                    world::plan("retire", "", json!({"target": item(1)})),
                );
            }
        }
    }
    let mut documents = Vec::new();
    for at in 0..10 {
        let (kind, hidden) = (dice.roll(3), dice.roll(2) == 0);
        let [title, body, topic] = [dice.some(&POOL), dice.some(&POOL), dice.some(&POOL)];
        if hidden && !all {
            continue;
        }
        let title = if hidden {
            format!("隠した{title}")
        } else {
            title
        };
        match kind {
            0 => {
                let ai = if hidden { no(&["codex"]) } else { Ai::OPEN };
                known(
                    &place,
                    &title,
                    &format!("# {title}\n{body}\n"),
                    &[&topic],
                    ai,
                );
            }
            1 => {
                let mut input =
                    json!({"class": "tool", "title": title, "summary": body, "place": "場所"});
                if hidden {
                    input["ai"] = codex.clone();
                }
                person(&place, "source add", &[], input);
            }
            _ => {
                let folder = if hidden { "secret" } else { "docs" };
                let path = format!("{folder}/{at}.md");
                documents.push((path, format!("# {title}\n\n{body}\n\n## {topic}\n{body}\n")));
            }
        }
    }
    documents.push(("docs/z.md".into(), "終わりの写真".into()));
    let files: Vec<Change> = documents.iter().map(|own| file(&own.0, &own.1)).collect();
    commit(&place, "甲", "main", "", &files);
    let rules = json!([{"pattern": "secret/**", "class": "report", "ai": codex}, {"pattern": "**", "class": "document"}]);
    // 二つの世界で、リポジトリIDが違わないようにする
    register(&place, "甲", json!({"rules": rules, "repo_id": "kou"}));
    place
}

fn nothing_hidden_shows(seed: u64) {
    let worlds = [false, true].map(|all| random_world(seed, all));
    let own = worlds
        .each_ref()
        .map(|own| agent(own, "ai:codex").set(AI_FILE.0, AI_FILE.1));
    let mut dice = Dice(seed ^ 0x5555);
    let mut asked = vec![
        vec!["カメラ".to_owned()],
        vec!["設定".into(), "--limit".into(), "1".into()],
        vec!["写真とカメラを隠した設定".into()],
    ];
    let words: Vec<String> = (0..=dice.roll(2))
        .map(|_| POOL[dice.roll(POOL.len())].into())
        .collect();
    let more = ["--all", "--show-restricted", "--limit=2"][dice.roll(3)];
    asked.push([words, vec![more.into()]].concat());
    let mut found = 0;
    for args in &asked {
        let args: Vec<&str> = args.iter().map(|own| &**own).collect();
        let replies = own.each_ref().map(|own| {
            write_ai_file(own, &[serde_json::from_str(OPEN).unwrap()]);
            let mut out = Vec::new();
            let forms = [&["--json"][..], &[]];
            // 人向けの表示は、同じ返事から作るので、一部の問いだけで見る
            for json in &forms[..1 + usize::from(args.len() == 3)] {
                let own = own.run(&[&["search"], &args[..], json].concat(), None);
                assert_eq!(own.code, 0, "{}", own.stderr);
                out.push(plain(&(own.stdout + &own.stderr)));
            }
            out.push(plain(&json!(ai_file(own)).to_string()));
            out
        });
        assert_eq!(replies[0], replies[1], "{seed} {args:?}");
        assert!(!replies[1].concat().contains("隠した") || args[0].contains("隠した"));
        found += usize::from(replies[1][0].contains("excerpt"));
    }
    assert!(found > 1, "{found}");
    // 送れる相手には、隠したものも出る
    let claude = agent(&worlds[1], "ai:claude").run(&["search", "隠した", "--json"], None);
    assert!(claude.stdout.contains("隠した") && claude.stdout.contains("excerpt"));
}

/// KBP-11。送れないものを足しても、返事、人向けの表示、会話の値のファイルに書く行は、日時とIDのほかは変わらない
#[test]
fn kbp_11_hidden_things_change_nothing() {
    nothing_hidden_shows(0x9e37_79b9_7f4a_7c15);
}

#[test]
fn kbp_11_hidden_things_change_nothing_in_another_world() {
    nothing_hidden_shows(0x2545_f491_4f6c_dd1d);
}

#[test]
fn kbp_11_hidden_things_change_nothing_in_a_third_world() {
    nothing_hidden_shows(0x1234_5678_9abc_def1);
}

#[test]
fn kbp_11_hidden_things_change_nothing_in_a_fourth_world() {
    nothing_hidden_shows(0x0fed_cba9_8765_4321);
}

/// 登録を変えれば、`sync` の前でも、型、分類、値のとおりになる
#[test]
fn kbp_11_a_changed_registration_works_at_once() {
    let place = place("");
    let files = [
        file("docs/a.md", "# 一\n目印"),
        file("docs/b.md", "# 二\n目印"),
        file("c.md", "# 三\n目印"),
    ];
    commit(&place, "甲", "main", "", &files);
    let rule = |pattern: &str, class: &str| json!({"pattern": pattern, "class": class});
    register(&place, "甲", json!({"rules": [rule("**", "document")]}));
    let own = agent(&place, "ai:codex");
    let all = |args: &[&str]| titles(&find(&own, &[&["目印"], args].concat()), "documents");
    assert_eq!(all(&[]), ["三", "一", "二"]);
    let edit = |more: Value| person(&place, "collection edit", &["甲"], more);

    let mut hidden = rule("docs/b*", "report");
    hidden["ai"] = json!({"all": "allow", "except": {"codex": "deny"}});
    edit(json!({"rules": [hidden, rule("docs/**", "design")]}));
    assert_eq!(all(&[]), ["一"]);
    assert_eq!(
        (
            all(&["--class", "design"]).len(),
            all(&["--class", "document"]).len()
        ),
        (1, 0)
    );
    assert_eq!(all(&["--class", "report"]), [""; 0]);
    let claude = find(&agent(&place, "ai:claude"), &["目印"]);
    assert_eq!(
        (titles(&claude, "documents").len(), codes(&claude)),
        (2, vec!["cite_source"])
    );

    edit(json!({"rules": [rule("**", "document")], "ai": {"all": "deny"}}));
    assert_eq!(all(&[]), [""; 0]);
    edit(json!({"ai": {"all": "allow"}}));
    assert_eq!(all(&["--collection", "甲"]).len(), 3);
    own.refused("search", &["目印", "--collection", "乙"], None, "not_found");
    person(&place, "collection remove", &["甲"], Value::Null);
    let got = find(&own, &["目印"]);
    assert_eq!((titles(&got, "documents").len(), codes(&got).len()), (0, 0));
}

/// 文書12件と、一つは codex に送れない知識5件
fn many() -> Place {
    let place = place("");
    let body = |at: usize| format!("# {at}\n目印\n");
    let files: Vec<(String, String)> = (0..12)
        .map(|at| (format!("docs/{at:02}.md"), body(at)))
        .collect();
    let files: Vec<Change> = files.iter().map(|own| file(&own.0, &own.1)).collect();
    commit(&place, "甲", "main", "", &files);
    register(&place, "甲", json!({}));
    for at in 0..5 {
        known(
            &place,
            &format!("知識{at}"),
            "目印",
            &["対象"],
            if at == 2 { no(&["codex"]) } else { Ai::OPEN },
        );
    }
    place
}

/// 続けて読めば、重なりも抜けもない
#[test]
fn pages_neither_overlap_nor_skip() {
    let place = many();
    let own = agent(&place, "ai:claude").set(AI_FILE.0, AI_FILE.1);
    write_ai_file(&own, &[serde_json::from_str(OPEN).unwrap()]);
    let pages = |column: &str, limit: &str| {
        let (mut all, mut after) = (Vec::new(), None::<String>);
        loop {
            let mut args = vec!["目印", "--in", column, "--limit", limit];
            args.extend(after.iter().flat_map(|own| ["--after", own]));
            let got = find(&own, &args);
            let data = &got["data"];
            let shown = [&data[column]["items"], &data["restricted"]]
                .map(|own| own.as_array().unwrap().clone());
            all.extend(shown.concat().iter().map(|own| own["ref"].to_string()));
            assert_eq!(got["more"]["limited"], data[column]["limited"]);
            match data[column]["next"].as_str() {
                Some(own) => after = Some(own.into()),
                None => return (all, data[column]["limited"].clone()),
            }
        }
    };
    for (column, limit, count) in [("documents", "5", 12), ("knowledge", "2", 5)] {
        let (mut all, left) = pages(column, limit);
        assert_eq!((all.len(), left), (count, json!(0)));
        all.sort();
        all.dedup();
        assert_eq!(all.len(), count);
    }
}

/// 並びが変わるか、ほかの探し方の位置なら、初めから探してもらう
#[test]
fn a_position_of_another_list_is_refused() {
    let place = many();
    let own = agent(&place, "ai:claude");
    let first = find(&own, &["目印", "--limit", "2"]);
    let next = |column: &str| first["data"][column]["next"].as_str().unwrap().to_owned();
    assert_eq!(
        first["more"],
        json!({"limited": 13, "withheld": null, "next": null})
    );
    assert!(
        own.run(&["search", "目印", "--limit", "2"], None)
            .stdout
            .contains(&next("knowledge"))
    );

    let resync = |own: &Caller, args: &[&str]| {
        let error = own.refused("search", args, None, "resync");
        assert_eq!(error["next"], json!(["search"]));
    };
    let after = next("knowledge");
    resync(&own, &["対象", "--in", "documents", "--after", &after]);
    resync(&own, &["ほか", "--in", "knowledge", "--after", &after]);
    for bad in ["", "2", "99:0123"] {
        resync(
            &own,
            &["目印", "--in", "knowledge", &format!("--after={bad}")],
        );
    }
    for args in [
        &["目印", "--after", &after][..],
        &["目印", "--in", "knowledge,past", "--after", &after],
    ] {
        own.refused("search", args, None, "invalid_input");
    }
    // 送れないものが間にある相手の位置
    let third =
        find(&own, &["目印", "--in", "knowledge", "--limit", "3"])["data"]["knowledge"]["next"]
            .take();
    let codex = agent(&place, "ai:codex");
    resync(
        &codex,
        &[
            "目印",
            "--in",
            "knowledge",
            "--after",
            third.as_str().unwrap(),
        ],
    );
    // 知識が増えるか、索引が変わる
    known(&place, "新しい知識", "目印", &["対象"], Ai::OPEN);
    resync(&own, &["目印", "--in", "knowledge", "--after", &after]);
    let after = next("documents");
    let args = [
        "目印",
        "--in",
        "documents",
        "--limit",
        "2",
        "--after",
        &after,
    ];
    assert_eq!(titles(&find(&own, &args), "documents"), ["2", "3"]);
    commit(&place, "甲", "main", "main", &[("", "docs/00.md", None)]);
    find(&own, &args);
    own.ok("sync", &[], None);
    resync(&own, &args);
}

#[test]
fn any_letters_can_be_searched() {
    let place = place("");
    let long = "長い語".repeat(100);
    known(
        &place,
        "Ｅｘｉｆの日付",
        "# 節\n10%と_印とC++と\\とあ\"い\n",
        &["ﾃﾞｰﾀ"],
        Ai::OPEN,
    );
    known(
        &place,
        "地図",
        &format!("{long}を探す"),
        &["ほか"],
        Ai::OPEN,
    );
    let own = agent(&place, "ai:claude");
    let count = |args: &[&str]| titles(&find(&own, args), "knowledge").len();
    for word in [
        "exif",
        "EXIF",
        "ｅｘｉｆ",
        "日付",
        "データ",
        "デ",
        "10%",
        "１０％",
        "_印",
        "c++",
        "\\",
        "あ\"い",
        "地　図",
        &long,
    ] {
        assert_eq!(count(&[word]), 1, "{word}");
    }
    // 名前を付けた指定に見えないかぎり、いくつ渡してもよい。すべてを含むものだけが出る
    assert_eq!((count(&["日付", "データ"]), count(&["地", "図"])), (1, 1));
    for word in ["1%と", "x_印", "c+_", "地%", "ない"] {
        assert_eq!(count(&[word]), 0, "{word}");
    }
}

#[test]
fn a_sentence_is_searched_in_parts() {
    let place = place("");
    known(&place, "日付", "本文", &["対象"], Ai::OPEN);
    known(&place, "地図", "本文", &["ほか"], Ai::OPEN);
    let own = agent(&place, "ai:claude");
    let got = find(&own, &["日付のない地図、日付の記録"]);
    assert_eq!(got["data"]["words"], json!(["日付", "地図", "記録"]));
    assert_eq!(
        (&got["data"]["partial"], titles(&got, "knowledge").len()),
        (&json!(true), 2)
    );
    let got = find(&own, &["知らない言葉"]);
    assert_eq!(
        (&got["data"]["words"], &got["data"]["partial"]),
        (&json!(["知らない言葉"]), &json!(false))
    );
    // 語を分けるかは、選んだ欄だけで決める
    assert_eq!(
        find(&own, &["日付", "--in", "documents"])["data"]["partial"],
        false
    );

    let many = "語 ".repeat(21);
    for args in [
        &[""][..],
        &["　 "],
        &[],
        &[&many],
        &[&"字".repeat(401)],
        &["語", "--in", "目印"],
        &["語", "--in", ""],
        &["語", "--class", "目印"],
        &["語", "--limit", "51"],
    ] {
        let error = own.refused("search", args, None, "invalid_input");
        assert!(!error.to_string().contains("目印"));
    }
    for args in [
        ["--class", "tool"],
        ["--in", "past"],
        ["--class", "archive"],
    ] {
        let got = find(&own, &[&["日付"][..], &args].concat());
        assert_eq!(titles(&got, "knowledge"), [""; 0]);
    }
}

/// 同義語も探す。会話を厳しくする結び付きは、`--show-restricted` か、値のファイルがないときだけ使い、知らせる（KBP-36）
#[test]
fn synonyms_follow_the_same_rule_as_headings() {
    let place = place("");
    let input = world::plan(
        "new",
        "辞書",
        json!({"topics": ["撮影日"], "words": [{"topic": "撮影日", "add": ["撮った日", "EXIF"]}]}),
    );
    let made = person(&place, "proposal add", &["--accept"], input);
    let proposal = made["data"]["items"][0]["ref"].as_str().unwrap().to_owned();
    known(&place, "Ｅｘｉｆを読む", "本文", &["ほか"], Ai::OPEN);
    let bare = agent(&place, "ai:claude");
    let own = bare.clone().set(AI_FILE.0, AI_FILE.1);
    let open = [serde_json::from_str(OPEN).unwrap()];
    write_ai_file(&own, &open);
    let count = |own: &Caller, args: &[&str]| {
        let got = find(own, args);
        (titles(&got, "knowledge").len(), codes(&got).join(" "))
    };
    // すべてに送れるなら、知らせずに使う。題に当たるものが先
    assert_eq!(count(&own, &["撮った日"]), (2, String::new()));
    assert_eq!(
        titles(&find(&own, &["撮った日"]), "knowledge")[0],
        "Ｅｘｉｆを読む"
    );
    assert_eq!(
        find(&own, &["撮った日"])["data"]["words"],
        json!(["撮った日"])
    );

    // 同義語だけを、codex に送れなくする
    world::deny_codex(&place, ADMIN, &proposal);
    world::loosen(&place, made["data"]["items"][1]["ref"].as_str().unwrap());
    write_ai_file(&own, &open);
    assert_eq!(count(&own, &["撮った日"]), (0, String::new()));
    assert_eq!(ai_file(&own).len(), 1);
    assert_eq!(count(&bare, &["撮った日"]), (2, "cite_source".into()));
    assert_eq!(find(&bare, &["撮った日"])["warnings"][0]["ref"], proposal);
    // 一つも見つからなければ、結び付きも示さない
    assert_eq!(count(&bare, &["撮った日", "ない"]), (0, String::new()));
    let codex = agent(&place, "ai:codex");
    assert_eq!(count(&codex, &["撮った日"]), (0, String::new()));
    fs::write(place.dir.join("run/thread-K/ai.jsonl"), "壊れた行\n").unwrap();
    for args in [&["撮った日"][..], &["撮った日", "--show-restricted"]] {
        assert_eq!(count(&own, args), (0, String::new()));
    }
    write_ai_file(&own, &open);
    assert_eq!(
        count(&own, &["撮った日", "--show-restricted"]),
        (2, String::new())
    );
    assert_eq!(ai_file(&own)[1]["ref"], proposal);
    // もう同じだけ厳しい会話なので、使える
    assert_eq!(count(&own, &["撮った日"]), (2, String::new()));
}

/// 読み直しの間隔を過ぎたときだけ、先に読み直す
#[test]
fn an_old_index_is_read_again_first() {
    let place = place("");
    commit(&place, "甲", "main", "", &[file("docs/a.md", "# 一\n目印")]);
    let own = agent(&place, "ai:claude");
    assert!(!index(&place).exists());
    // 登録がなければ、知らせはなく、索引も作らない
    let got = find(&own, &["目印"]);
    assert_eq!((codes(&got).len(), index(&place).exists()), (0, false));
    register(&place, "甲", json!({}));
    let got = find(&own, &["目印", "--in", "knowledge"]);
    assert_eq!(
        (codes(&got), index(&place).exists()),
        (vec!["index_stale"], false)
    );
    let count = |args: &[&str]| {
        let got = find(&own, &[&["目印"], args].concat());
        (titles(&got, "documents").len(), codes(&got).join(" "))
    };
    assert_eq!(count(&[]), (1, String::new()));
    let add = |path: &str| commit(&place, "甲", "main", "main", &[file(path, "目印")]);
    add("docs/b.md");
    age(&place, 590);
    assert_eq!(count(&[]).0, 1);
    age(&place, 10);
    assert_eq!(
        (
            count(&["--class", "tool"]).0,
            count(&["--in", "past"]).0,
            documents(&place)
        ),
        (0, 0, 1)
    );
    assert_eq!(count(&[]), (2, String::new()));
    // 時計が戻された
    add("docs/c.md");
    age(&place, -3600);
    assert_eq!(count(&[]).0, 3);
    // いつも読み直す
    configure(&place, "reread_interval_seconds = 0\n");
    add("docs/d.md");
    assert_eq!(count(&[]).0, 4);
}

/// ほかが読んでいるか、待てる間に終わらなければ、状態を変えずに、今の索引で答える
#[test]
fn an_unfinished_reading_changes_nothing() {
    let place = place("reread_interval_seconds = 0\n");
    let own = agent(&place, "ai:claude");
    commit(&place, "甲", "main", "", &[file("docs/a.md", "目印")]);
    register(&place, "甲", json!({}));
    let count = |args: &[&str]| {
        let got = find(&own, &[&["目印"], args].concat());
        (titles(&got, "documents").len(), codes(&got).join(" "))
    };
    assert_eq!(count(&[]).0, 1);
    let add = |path: &str| commit(&place, "甲", "main", "main", &[file(path, "目印")]);
    add("docs/e.md");
    let held = File::create(index(&place).with_file_name("index.lock")).unwrap();
    held.lock().unwrap();
    assert_eq!(count(&[]), (1, "index_stale".into()));
    drop(held);
    // 終わらない。状態を変えない
    configure(
        &place,
        "reread_interval_seconds = 0\nreread_wait_seconds = 0\n",
    );
    let state = || {
        let conn = Connection::open(index(&place)).unwrap();
        let sql = "SELECT concat_ws('|', commit_id, read_at, checked_at, unread) FROM index_state";
        conn.query_row(sql, [], |row| row.get::<_, String>(0))
            .unwrap()
    };
    let before = state();
    assert_eq!(count(&[]), (1, "index_stale".into()));
    assert_eq!(state(), before);
}

fn documents(place: &Place) -> usize {
    let conn = Connection::open(index(place)).unwrap();
    conn.query_row("SELECT count(*) FROM documents", [], |row| row.get(0))
        .unwrap()
}

/// KBP-17。読めなければ、前の索引で答える。一度も読めていないものが一部でもあれば、知らせる
#[test]
fn kbp_17_an_unreadable_collection_is_answered_from_before() {
    let place = place("reread_interval_seconds = 0\n");
    commit(&place, "甲", "main", "", &[file("docs/a.md", "# 一\n目印")]);
    register(&place, "甲", json!({}));
    let own = agent(&place, "ai:claude");
    let first = find(&own, &["目印"]);
    fs::rename(place.dir.join("甲"), place.dir.join("移した")).unwrap();
    let got = find(&own, &["目印"]);
    assert_eq!(codes(&got), ["collection_unreadable"]);
    assert_eq!(got["data"], first["data"]);
    assert!(!got.to_string().contains("移した"));
    commit(&place, "乙", "main", "", &[]);
    register(&place, "乙", json!({}));
    fs::rename(place.dir.join("乙"), place.dir.join("移した乙")).unwrap();
    let got = find(&own, &["目印"]);
    assert_eq!(
        codes(&got),
        [
            "collection_unreadable",
            "collection_unreadable",
            "index_stale"
        ]
    );
    assert_eq!(got["data"]["indexed_at"], first["data"]["indexed_at"]);
    assert_eq!(codes(&find(&own, &["目印", "--collection", "甲"])).len(), 1);
}

/// KBP-17。読めない取り込み元があるまま索引を作り直すと、その文書は返らず、そのことが示される
#[test]
fn kbp_17_a_remade_index_tells_what_it_cannot_read() {
    let place = place("reread_interval_seconds = 0\n");
    for (name, body) in [("甲", "# 一\n目印"), ("乙", "# 二\n目印")] {
        commit(&place, name, "main", "", &[file("docs/a.md", body)]);
        register(&place, name, json!({}));
    }
    let own = agent(&place, "ai:claude");
    let mut both = titles(&find(&own, &["目印"]), "documents");
    both.sort_unstable();
    assert_eq!(both, ["一", "二"]);
    fs::rename(place.dir.join("乙"), place.dir.join("移した")).unwrap();
    fs::remove_file(index(&place)).unwrap();
    own.ok("sync", &[], None);
    let got = find(&own, &["目印"]);
    assert_eq!(titles(&got, "documents"), ["一"], "{got}");
    assert!(codes(&got).contains(&"collection_unreadable"), "{got}");
}

/// 索引が壊れているか、新しい形なら、原本だけで答え、何も直さない
#[test]
fn a_broken_index_is_left_to_sync() {
    let place = place("");
    commit(
        &place,
        "甲",
        "main",
        "",
        &[file("docs/a.md", &"# 一\n目印\n".repeat(400))],
    );
    register(&place, "甲", json!({}));
    known(&place, "知識", "目印", &["対象"], Ai::OPEN);
    let own = agent(&place, "ai:claude");
    let good = find(&own, &["目印"]);
    assert_eq!(titles(&good, "documents"), ["一"]);
    let whole = fs::read(index(&place)).unwrap();
    let mut torn = whole.clone();
    torn[8192..].fill(7);
    let mut newer = whole.clone();
    newer[60..64].copy_from_slice(&99_u32.to_be_bytes());
    for body in [&b"broken"[..], &torn, &newer] {
        fs::write(index(&place), body).unwrap();
        for args in [&["目印"][..], &["目印", "--in", "documents"]] {
            let got = find(&own, args);
            assert_eq!(
                (titles(&got, "documents").len(), codes(&got)),
                (0, vec!["index_unavailable"])
            );
        }
        assert_eq!(titles(&find(&own, &["目印"]), "knowledge"), ["知識"]);
        assert!(fs::read(index(&place)).unwrap() == body);
    }
    // KBP-18。消して作り直しても、同じ文書が返る
    fs::remove_file(index(&place)).unwrap();
    own.ok("sync", &[], None);
    let mut again = find(&own, &["目印"]);
    again["data"]["indexed_at"] = good["data"]["indexed_at"].clone();
    assert_eq!(again, good);
}

/// KBP-11。どのパスも送れない取り込み元は、一覧、読み直し、検索の知らせのどれにも出ず、名指ししても、ないときと同じに断る。登録を
/// 後から厳しくしても同じ。`sync` は、示さなくても読む
#[test]
fn kbp_11_a_closed_collection_looks_absent() {
    let place = place("reread_interval_seconds = 0\n");
    let own = agent(&place, "ai:codex");
    let calls = |name: &'static str| {
        [
            ("collection list", vec![]),
            ("sync", vec![]),
            ("sync", vec![name]),
            ("search", vec!["目印"]),
            ("search", vec!["目印", "--collection", name]),
        ]
    };
    let answers =
        |name| calls(name).map(|(op, args)| plain(&own.call(op, &args, None).to_string()));
    let absent = answers("甲");
    commit(&place, "甲", "main", "", &[file("docs/a.md", "# 目印\n")]);
    let deny = json!({"all": "allow", "except": {"codex": "deny"}});
    register(&place, "甲", json!({"ai": deny}));
    assert_eq!(answers("甲"), absent);
    assert_eq!(documents(&place), 1);
    let claude = agent(&place, "ai:claude");
    assert_eq!(titles(&find(&claude, &["目印"]), "documents"), ["目印"]);
    // 読めなくなっても、知らせない
    fs::rename(place.dir.join("甲"), place.dir.join("移した")).unwrap();
    assert_eq!(answers("甲"), absent);
    fs::rename(place.dir.join("移した"), place.dir.join("甲")).unwrap();
    // 型の一つでも送れれば、名前を見せる
    let rules = json!([{"pattern": "none/**", "class": "document", "ai": {"all": "allow"}},
                       {"pattern": "**", "class": "document"}]);
    person(&place, "collection edit", &["甲"], json!({"rules": rules}));
    let list = own.ok("collection list", &[], None);
    assert_eq!(list["data"]["items"][0]["name"], "甲");
    person(
        &place,
        "collection edit",
        &["甲"],
        json!({"rules": [{"pattern": "**", "class": "document"}]}),
    );
    assert_eq!(answers("甲"), absent);
}

/// KBP-11。濁点の書き方が違っても、同じに見えるパスには、同じ型が当たる。参照と索引のパスは、書かれたまま
#[test]
fn kbp_11_a_path_written_in_another_form_meets_the_same_rule() {
    let place = place("");
    let split = "docs/カ\u{3099}イト\u{3099}/甲.md";
    commit(
        &place,
        "甲",
        "main",
        "",
        &[file(split, "# 目印\n"), file("docs/a.md", "# 目印の二\n")],
    );
    let deny = json!({"all": "allow", "except": {"codex": "deny"}});
    let rules = json!([{"pattern": "docs/ガイド/**", "class": "design", "ai": deny},
                       {"pattern": "**", "class": "document"}]);
    register(&place, "甲", json!({"rules": rules, "repo_id": "a"}));
    let found = find(&agent(&place, "ai:codex"), &["目印"]);
    assert_eq!(titles(&found, "documents"), ["目印の二"]);
    let own = agent(&place, "ai:claude");
    let found = find(&own, &["目印", "--class", "design"]);
    let to = found["data"]["documents"]["items"][0]["ref"]
        .as_str()
        .unwrap();
    assert!(to.contains("%E3%82%AB%E3%82%99"), "{to}");
    let input = json!({"body": "投入", "basis": [to]}).to_string();
    let made = own.ok("capture", &[], Some(&input));
    assert_eq!(made["data"]["items"][0]["ai"], deny);
}

// ---- 今の文書の欄の並べ方 ----

/// 本文に「目印語」のある文書を一つ持つ取り込み元。コミットした日時の秒は `at`
fn holding(place: &Place, name: &str, at: u64, path: &str, title: &str, more: Value) {
    let body = format!("# {title}\n\n目印語を含む。\n");
    commit_at(place, name, "main", "", &[file(path, &body)], at);
    register(place, name, more);
}

/// 当たり方が同じなら、設計文書、文書と資料、報告の順で、その中は新しい順。続きでも同じで、送れない設計文書があっても、ほかは変わらない。
/// 過去の記録の欄は、新しい順のまま
#[test]
fn documents_of_the_same_hit_are_ordered_by_class_then_time() {
    let place = place("");
    let report = "docs/ai-context/a/RESULT.md";
    let (title, design) = ("目印語の報告", "docs/design/a.md");
    holding(&place, "題の報告", 1_600_000_000, report, title, json!({}));
    holding(&place, "設計", 1_700_000_000, design, "設計", json!({}));
    let closed = json!({"all": "allow", "except": {"codex": "deny"}});
    let closed = json!({"rules": [{"pattern": "**", "class": "design", "ai": closed}]});
    holding(
        &place,
        "伏せる",
        1_750_000_000,
        design,
        "伏せた設計",
        closed,
    );
    holding(
        &place,
        "文書",
        1_900_000_000,
        "docs/a.md",
        "文書",
        json!({}),
    );
    holding(&place, "報告", 1_950_000_000, report, "報告", json!({}));
    holding(&place, "旧設計", 1_700_000_000, design, "旧設計", json!({}));
    holding(&place, "旧報告", 1_800_000_000, report, "旧報告", json!({}));
    for name in ["旧設計", "旧報告"] {
        person(&place, "collection freeze", &[name], Value::Null);
    }
    person(&place, "sync", &[], Value::Null);
    let tool = json!({"class": "tool", "title": "道具", "summary": "目印語を数える", "place": "x"});
    person(&place, "source add", &[], tool);
    let records = [
        "wmh:doc/01QAP5DRJ0PYFMEZVD8D8HC5AV",
        "wmh:report/01QAP85N20TS9V05PV3PMFBCVF",
    ];
    for own in records {
        world::read_from_peer(&place, own, None);
    }
    let [doc, filed] = records.map(|own| format!("{own}@1"));
    let text = "目印語を含む。";
    let rows = [
        [&*doc, "2020-04-01T00:00:00.000Z", "WMHの文書", "要点", text],
        [
            &*filed,
            "2040-04-01T00:00:00.000Z",
            "WMHの報告",
            "要点",
            text,
        ],
    ];
    world::indexed(&place, &rows);

    let [claude, codex] = ["ai:claude", "ai:codex"].map(|own| agent(&place, own));
    let mut all = vec![title, "伏せた設計", "設計", "文書", "道具"];
    all.extend(["WMHの文書", "WMHの報告", "報告"]);
    let got = find(&claude, &["目印語"]);
    assert_eq!(titles(&got, "documents"), all, "{got}");
    assert_eq!(titles(&got, "past"), ["旧報告", "旧設計"], "{got}");
    all.remove(1);
    for word in ["目印語", "目印語zzz"] {
        let got = find(&codex, &[word]);
        assert_eq!(got["data"]["partial"], word != "目印語", "{got}");
        assert_eq!(titles(&got, "documents"), all, "{got}");
        assert_eq!(got["data"]["documents"]["limited"], 0, "{got}");
    }
    let (mut seen, mut after) = (Vec::new(), None::<String>);
    loop {
        let mut args = vec!["目印語", "--in", "documents", "--limit", "1"];
        args.extend(after.iter().flat_map(|own| ["--after", own]));
        let got = find(&codex, &args);
        seen.extend(titles(&got, "documents"));
        assert_eq!(got["data"]["documents"]["limited"], all.len() - seen.len());
        after = got["data"]["documents"]["next"].as_str().map(String::from);
        if after.is_none() {
            break;
        }
    }
    assert_eq!(seen, all);
}
