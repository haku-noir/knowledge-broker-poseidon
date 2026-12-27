//! 取り込み元の文書を、段階ごとに開く（`open`）、確かめる（`resolve`、`show`）。架空のリポジトリを一時フォルダに作る。

mod common;

use std::fs;

use common::example::{ai_file, example, replaced, same_with_file, write_ai_file};
use common::opening::{all, at, follow, names, read, size, text};
use common::repos::{Change, commit, configure, file, git};
use common::world::{self, ADMIN, AGENT, OTHER, draft, knows, write};
use common::{Caller, Place};
use kbp_rules::visibility::{Ai, Permit, Provider};
use serde_json::{Value, json};

const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];
const DATES: &str = "# 撮影日の扱い\n\n撮影日を読む順と、日付のない写真の出し方を決める。\n\n# 読み取りの順\n\n写真の中の記録を読む。なければ日付なしとする。\n\n# 元の写真\n\n元の写真ファイルには書き込まない。直した結果は別に持つ。\n";

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    configure(&place, "");
    place
}

fn agent<'a>(place: &'a Place, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", reader)])
}

fn person(place: &Place, op: &str, args: &[&str], input: &Value) -> Value {
    let input = (!input.is_null()).then(|| input.to_string());
    let args = [args, &PERSON].concat();
    place.with(&[]).ok(op, &args, input.as_deref())
}

/// `docs/closed/` の下を、codex に送れない型。`more` は、先に見る型
fn rules(more: &[Value]) -> Value {
    let closed = json!({"all": "allow", "except": {"codex": "deny"}});
    let own = [
        json!({"pattern": "docs/closed/**", "class": "document", "ai": closed}),
        json!({"pattern": "docs/design/**", "class": "design"}),
        json!({"pattern": "docs/**", "class": "document"}),
    ];
    json!([more, &own].concat())
}

/// 文書を足した次のコミットを作り、その番号を返す。前のコミットがなければ、初めのものにする
fn next(place: &Place, files: &[Change]) -> String {
    let from = if place.dir.join("甲").exists() {
        "main"
    } else {
        ""
    };
    commit(place, "甲", "main", from, files);
    git(place, &["-C", "甲", "rev-parse", "main"])
}

fn register(place: &Place, name: &str, id: &str) {
    let own = json!({"name": name, "place": place.path("甲"), "repo_id": id,
                     "ai": {"all": "allow"}, "rules": rules(&[])});
    person(place, "collection add", &[], &own);
    sync(place);
}

fn sync(place: &Place) {
    person(place, "sync", &[], &Value::Null);
}

fn edit(place: &Place, more: Value) {
    person(place, "collection edit", &["甲"], &more);
}

/// リポジトリを、見つからなくする
fn lose(place: &Place) {
    fs::rename(place.path("甲"), place.path("乙")).unwrap();
}

fn known(place: &Place, title: &str, ai: Ai) -> String {
    knows(place, None, &write(&draft(title), ai, &[]))
}

fn codex() -> Ai {
    Ai::new(
        Permit::Allow,
        [(Provider::new("codex").unwrap(), Permit::Deny)],
    )
}

/// 根拠に足す
fn cite(place: &Place, of: &str, to: &str) {
    let args = [of, "--ref", to, "--role", "case", "--depth", "unchecked"];
    agent(place, "ai:claude").ok("evidence add", &args, None);
}

fn item(got: &Value) -> &Value {
    &got["data"]["items"][0]
}

/// `git` を待つ上限は、設定で決まる
#[test]
fn the_time_to_read_documents_is_a_setting() {
    let place = place();
    let head = next(&place, &[file("docs/a.md", DATES)]);
    register(&place, "甲", "a");
    let to = format!("git:a@{head}:docs/a.md");
    let own = agent(&place, "ai:claude");
    assert_eq!(item(&own.ok("resolve", &[&to], None))["status"], "ok");
    configure(&place, "git_wait_seconds = 0\n");
    let got = own.ok("resolve", &[&to], None);
    assert_eq!(item(&got)["status"], "unavailable");
    let note = item(&got)["note"].as_str().unwrap();
    assert!(note.contains("時間の上限"), "{note}");
}

#[test]
fn documents_match_the_examples() {
    const REPO: &str = "9f1c2d3e4b5a69788796a5b4c3d2e1f00f1e2d3c";
    let place = place();
    // 例では、前の版も、今の版と同じ題と要点を持つ
    let before = DATES.replace("書き込まない", "書かない");
    let old = next(&place, &[file("docs/design/DATES.md", &before)]);
    let head = next(&place, &[file("docs/design/DATES.md", DATES)]);
    register(&place, "写真整理アプリ", REPO);
    let ours = |name: &str| {
        let own = example(name);
        let pairs = [
            ("3333cccc4444dddd5555eeee6666ffff7777aaaa", &*head),
            (
                "1111aaaa2222bbbb3333cccc4444dddd5555eeee:docs",
                &format!("{old}:docs"),
            ),
            ("3333cccc4444\"", &format!("{}\"", &head[..12])),
        ];
        let has = own.to_string();
        let pairs: Vec<_> = pairs
            .into_iter()
            .filter(|own| has.contains(own.0))
            .collect();
        replaced(&own, &pairs)
    };
    let own = place.with(&[]);
    let wanted = ours("open.level5-git");
    let got = same_with_file(&own, &wanted);
    for at in ["parts", "next"] {
        let sizes = |own: &Value| -> Vec<Value> {
            let all = own["data"][at].as_array().unwrap().iter();
            all.map(|own| own["bytes"].clone()).collect()
        };
        assert_eq!(sizes(&got), sizes(&wanted["stdout"]), "{at}");
    }
    same_with_file(&own, &ours("resolve.commit"));
    same_with_file(&own, &ours("resolve.commit-codex"));

    // ほかの種類は、`read.rs` と `knowledge.rs` で比べる
    let mut wanted = ours("resolve.ok");
    let ours_only = |own: &Value| {
        own.as_str()
            .is_none_or(|own| !own.contains("kbp:") && !own.contains("wmh:task"))
    };
    for (at, name) in [
        ("/argv", None),
        ("/stdout/data/items", Some("ref")),
        ("/ai_file/after", Some("ref")),
    ] {
        let rows = wanted.pointer_mut(at).unwrap().as_array_mut().unwrap();
        rows.retain(|own| ours_only(name.map_or(own, |name| &own[name])));
    }
    wanted["stdout"]["more"]["withheld"] = json!(0);
    same_with_file(&own, &wanted);

    lose(&place);
    let mut wanted = ours("resolve.unavailable");
    let ask =
        agent(&place, "ai:claude").ok("resolve", &[text(&item(&wanted["stdout"])["ref"])], None);
    let note = text(&item(&ask)["note"]).to_owned();
    assert!(
        note.contains("写真整理アプリ") && note.contains("最後に読めた"),
        "{note}"
    );
    wanted["stdout"]["data"]["items"][0]["note"] = note.into();
    same_with_file(&own, &wanted);
}

/// でたらめな文書。設定の部分、BOM、改行の違い、囲みが混ざる
fn random(seed: u64, front: bool) -> (&'static str, String) {
    let mut dice = seed;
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
        "文　",
        "---",
    ];
    let mut body = String::from(if roll(2) == 0 { "\u{feff}" } else { "" });
    if front {
        body += "---\ntitle: 設定の題\n---\n";
    }
    for _ in 0..6 + roll(6) {
        body += &rows[roll(rows.len())].repeat(if roll(9) == 0 { 900 } else { 1 });
        body += ["\n", "\r\n"][roll(2)];
    }
    body.truncate(body.len() - roll(2));
    ("docs/文書 a#%.md", body)
}

/// 索引から読んでも、`git` から読んでも、返事は同じ。`next` はすべて、その大きさで開ける
fn both_ways_agree(seed: u64, front: bool) {
    let place = place();
    let (path, body) = random(seed, front);
    let head = next(&place, &[file(path, &body)]);
    register(&place, "甲", "a");
    let own = agent(&place, "ai:claude");
    let to = format!("git:a@{head}:{path}")
        .replace('%', "%25")
        .replace('#', "%23");
    let mut asked = vec![
        (to.clone(), 1),
        (format!("{to}#line=1-3"), 3),
        (to.clone(), 5),
    ];
    // 大きさは、`follow` が確かめる。二つの読み方では、その一部だけを比べる
    asked.extend(follow(&own, &[&to]).into_iter().take(4));
    let ask = || -> Vec<Value> {
        let one = |(to, level): &(String, u64)| {
            own.call("open", &[to, "--level", &level.to_string()], None)
        };
        asked.iter().map(one).collect()
    };
    let indexed = ask();
    assert!(indexed.iter().filter(|own| own["ok"] == true).count() > 3);
    // 型を変えると、`sync` するまで、索引を使わない
    edit(
        &place,
        json!({"rules": rules(&[json!({"pattern": "src/**", "class": "report"})])}),
    );
    for ((asked, a), b) in asked.iter().zip(&indexed).zip(&ask()) {
        assert_eq!(a, b, "{asked:?}");
    }
    lose(&place);
    own.refused("open", &[&to], None, "unavailable");
}

#[test]
fn the_index_and_git_give_the_same_reply_with_front_matter() {
    both_ways_agree(0x9e37_79b9_7f4a_7c15, true);
}

#[test]
fn the_index_and_git_give_the_same_reply_without_front_matter() {
    both_ways_agree(0x1234_5678_9abc_def1, false);
}

/// 索引にある今の文書は、リポジトリが読めなくても開ける。設定の部分が要るときだけ、断る
#[test]
fn an_indexed_document_opens_without_the_repository() {
    let place = place();
    let front = "---\ntitle: 題\n---\n# 甲\n一\n# 乙\n二\n";
    let head = next(
        &place,
        &[file("docs/a.md", front), file("docs/b.md", DATES)],
    );
    register(&place, "甲", "a");
    lose(&place);
    let own = agent(&place, "ai:claude");
    let [a, b] = ["a", "b"].map(|own| format!("git:a@{head}:docs/{own}.md"));
    for level in [1, 2, 4, 5] {
        at(&own, &b, level, &[]);
    }
    at(&own, &format!("{b}#line=1-3"), 5, &[]);
    for level in [1, 2, 4] {
        at(&own, &a, level, &[]);
    }
    for spot in ["#sec=甲", "#line=4-5"] {
        let got = at(&own, &format!("{a}{spot}"), 3, &[]);
        assert!(text(&got["data"]["parts"][0]["text"]).contains("一"));
    }
    for args in [
        [&*a, "--level", "5"],
        [&format!("{a}#line=2-4"), "--level", "3"],
    ] {
        let error = own.refused("open", &args, None, "unavailable");
        assert_eq!(error["next"], json!(["sync"]));
    }
}

/// 前のコミットと、`a` を変えて `c` を消した今のコミット
fn two_commits() -> (Place, String, String) {
    let place = place();
    let files = [
        file("docs/a.md", "# 前の題\n前の文\n"),
        file("docs/b.md", "# 同じ\n文\n"),
        file("docs/c.md", "# 消す\n文\n"),
    ];
    let old = next(&place, &files);
    let head = next(
        &place,
        &[
            file("docs/a.md", "# 今の題\n今の文\n"),
            ("", "docs/c.md", None),
        ],
    );
    register(&place, "甲", "a");
    (place, old, head)
}

/// 前のコミットの文書は、`git` から開く。今の中身と違えば、今の参照を示す
#[test]
fn an_old_commit_opens_with_its_own_text() {
    let (place, old, head) = two_commits();
    let own = agent(&place, "ai:claude");
    let to = |commit: &str, name: &str| format!("git:a@{commit}:docs/{name}.md");
    let newer = to(&head, "a");
    let got = at(&own, &to(&old, "a"), 3, &[]);
    let headed = &got["data"]["heading"];
    assert_eq!(
        (&headed["title"], &headed["changed"], &headed["current"]),
        (&json!("前の題"), &json!(true), &json!(newer))
    );
    assert_eq!(got["data"]["parts"][0]["text"], "前の文");
    let got = at(&own, &to(&old, "c"), 5, &[]);
    assert_eq!(
        (
            &got["data"]["heading"]["current"],
            &got["data"]["parts"][0]["text"]
        ),
        (&Value::Null, &json!("# 消す\n文\n"))
    );
    assert_eq!(got["data"]["heading"]["changed"], true);
    // 中身が同じなら、違うとは示さない。短い番号は、全体に直す
    for commit in [&old[..], &old[..10], &head[..12]] {
        let got = at(&own, &to(commit, "b"), 1, &[]);
        assert_eq!(got["data"]["heading"].get("changed"), None);
        let full = if commit.len() == 12 { &head } else { &old };
        assert_eq!(got["data"]["heading"]["ref"], to(full, "b"));
    }
}

/// `resolve` と `show` も、今の版と違うかを示す。枝が進んでも、`sync` するまでは、索引が最後に読んだコミットを今の版とする
#[test]
fn a_document_tells_whether_it_is_the_present_one() {
    let (place, old, head) = two_commits();
    let own = agent(&place, "ai:claude");
    let to = |commit: &str, name: &str| format!("git:a@{commit}:docs/{name}.md");
    let newer = to(&head, "a");
    let refs = [
        to(&old, "a"),
        to(&old, "b"),
        to(&old, "c"),
        to(&head, "c"),
        format!("git:a@{old}"),
    ];
    let refs: Vec<&str> = refs.iter().map(|own| &**own).collect();
    let got = own.ok("show", &refs, None);
    let rows: Vec<_> = all(&got["data"]["items"])
        .iter()
        .map(|own| (&own["status"], &own["changed"]))
        .collect();
    let (ok, yes, no) = (json!("ok"), json!(true), json!(false));
    assert_eq!(
        rows,
        [
            (&ok, &yes),
            (&ok, &no),
            (&ok, &yes),
            (&json!("not_found"), &Value::Null),
            (&ok, &yes)
        ]
    );
    assert_eq!(item(&got)["note"], format!("今の版は {newer}"));
    assert_eq!(
        item(&got)["detail"],
        json!({"collection": "甲", "class": "document"})
    );

    let last = next(&place, &[file("docs/a.md", "# 次の題\n")]);
    let current = |to: &str| {
        at(&own, to, 1, &[])["data"]["heading"]
            .get("current")
            .cloned()
    };
    assert_eq!(
        (current(&newer), current(&to(&last, "a"))),
        (None, Some(json!(newer)))
    );
    sync(&place);
    assert_eq!(
        (current(&newer), current(&to(&last, "a"))),
        (Some(json!(to(&last, "a"))), None)
    );
}

/// KBP-11。送れない文書は、あってもなくても、同じに断る。リポジトリも索引もなくても同じなので、どちらも読んでいない
#[test]
fn kbp_11_a_closed_document_is_refused_before_it_is_looked_for() {
    let place = place();
    let head = next(
        &place,
        &[
            file("docs/closed/a.md", "# 目印\n"),
            file("docs/b.md", "# 文\n"),
        ],
    );
    register(&place, "甲", "a");
    let own = agent(&place, "ai:codex");
    let ask = || {
        let mut seen = Vec::new();
        for path in ["closed/a", "closed/ない"] {
            for commit in [&head[..], &head[..9], "1111111"] {
                for (spot, level) in [("", "1"), ("#sec=目印", "3"), ("#line=9", "5")] {
                    let to = format!("git:a@{commit}:docs/{path}.md{spot}");
                    let error = own.refused("open", &[&to, "--level", level], None, "withheld");
                    let refs = json!([format!(
                        "git:a@{commit}{}",
                        if spot == "#line=9" { spot } else { "" }
                    )]);
                    assert_eq!(error["refs"], refs);
                    seen.push((error["message"].clone(), error["next"].clone()));
                }
            }
            let to = format!("git:a@{head}:docs/{path}.md");
            let got = own.ok("resolve", &[&to], None);
            assert_eq!(item(&got), &json!({"ref": to, "status": "withheld"}));
        }
        assert!(seen.iter().all(|own| *own == seen[0]));
        seen.remove(0)
    };
    let before = ask();
    lose(&place);
    fs::remove_file(common::repos::index(&place)).unwrap();
    assert_eq!(ask(), before);
}

/// 登録を変えれば、`sync` の前でも、今の登録のとおりに伏せる。型に当たらなければ、ないものと同じに断る
#[test]
fn kbp_11_a_changed_registration_works_at_once() {
    let place = place();
    let files = [
        file("docs/b.md", "# 目印\n文\n"),
        file("src/a.rs", "目印\n"),
        file("src/c.md", "目印\n"),
    ];
    let head = next(&place, &files);
    register(&place, "甲", "a");
    let own = agent(&place, "ai:codex");
    let to = |path: &str| format!("git:a@{head}:{path}");
    let b = to("docs/b.md");
    at(&own, &b, 3, &[]);
    let missing = own.refused("open", &[&to("docs/ない.md")], None, "not_found");
    for path in ["src/a.rs", "src/c.md", "docs"] {
        let error = own.refused("open", &[&to(path)], None, "not_found");
        assert_eq!(error, missing, "{path}");
    }
    let closed = json!({"all": "allow", "except": {"codex": "deny"}});
    edit(
        &place,
        json!({"rules": rules(&[json!({"pattern": "docs/b*", "class": "report", "ai": closed})])}),
    );
    own.refused("open", &[&b], None, "withheld");
    let claude = agent(&place, "ai:claude");
    // どのコミットにもないパスの値は、コミットの全体と同じ
    let outside = to("docs/../docs/b.md");
    own.refused("open", &[&outside], None, "withheld");
    assert_eq!(
        claude.refused("open", &[&outside], None, "not_found"),
        missing
    );
    let got = at(&claude, &b, 2, &[]);
    assert_eq!(
        (
            &got["data"]["heading"]["class"],
            &got["warnings"][0]["code"]
        ),
        (&json!("report"), &json!("cite_source"))
    );
    // 使っていない文書を開いても、値は、今の登録の値になる
    assert_eq!(got["data"]["heading"]["ai"], closed);
    edit(
        &place,
        json!({"rules": [json!({"pattern": "src/**", "class": "design"})]}),
    );
    assert_eq!(own.refused("open", &[&b], None, "not_found"), missing);
    at(&own, &to("src/c.md"), 5, &[]);
    edit(&place, json!({"ai": {"all": "deny"}}));
    own.refused("open", &[&to("src/c.md")], None, "withheld");
    edit(&place, json!({"ai": {"all": "allow"}}));
    person(&place, "collection remove", &["甲"], &Value::Null);
    let error = own.refused("open", &[&b], None, "not_found");
    assert_ne!(error, missing);
    assert_eq!(item(&own.ok("resolve", &[&b], None))["status"], "not_found");
}

/// 文書と、コミットの全体を根拠にした知識。もう一つの、codex に送れない知識も、初めのものを根拠にする。返すのは、知識と、
/// 根拠の指す先
fn cited() -> (Place, String, [String; 5]) {
    let place = place();
    let old = next(
        &place,
        &[
            file("docs/a.md", "# 前\n前の文\n"),
            file("docs/b.md", DATES),
            file("src/a.rs", "文\n"),
        ],
    );
    let head = next(&place, &[file("docs/a.md", "# 甲\n一\n# 乙\n二\n")]);
    register(&place, "甲", "a");
    let to = |commit: &str, rest: &str| format!("git:a@{commit}:{rest}");
    let k = known(&place, "軸", Ai::OPEN);
    let hidden = known(&place, "隠した", codex());
    let targets = [
        to(&head, "docs/a.md#sec=乙"),
        to(&old, "docs/a.md"),
        to(&head, "docs/b.md#line=3-5"),
        to(&head, "src/a.rs#line=1"),
        format!("git:a@{head}"),
    ];
    for own in &targets {
        cite(&place, &k, own);
    }
    cite(&place, &hidden, &targets[0]);
    (place, k, targets)
}

/// 段4。知識は、根拠の文書を開く先と大きさを示す
#[test]
fn evidence_leads_to_documents() {
    let (place, k, targets) = cited();
    let own = agent(&place, "ai:codex");
    let got = at(&own, &k, 4, &[]);
    let next: Vec<_> = all(&got["data"]["next"])
        .iter()
        .map(|own| (text(&own["ref"]), own["bytes"].is_null()))
        .collect();
    let expected: Vec<_> = targets[..4]
        .iter()
        .enumerate()
        .map(|(at, own)| (&**own, at == 3))
        .collect();
    assert_eq!(next, expected);
    for next in &all(&got["data"]["next"])[..3] {
        let (parts, _) = read(&own, text(&next["ref"]), 5);
        assert_eq!(next["bytes"], size(&parts, 5));
    }
}

/// 段4。文書は、それを根拠にしている知識を返し、送れないものは数だけを示す
#[test]
fn a_document_leads_to_the_knowledge_that_cites_it() {
    let (place, k, targets) = cited();
    let own = agent(&place, "ai:codex");
    let a = targets[0].replace("#sec=乙", "");
    let got = at(&own, &a, 4, &[]);
    assert_eq!(names(&got), ["cited_by"]);
    let rows: Vec<_> = all(&got["data"]["parts"][0]["items"])
        .iter()
        .map(|own| (text(&own["ref"]), text(&own["to"]), &own["other_version"]))
        .collect();
    assert_eq!(
        rows,
        [
            (&*k, &*targets[0], &json!(false)),
            (&k, &targets[1], &json!(true))
        ]
    );
    // コミットの全体を指す根拠も送れない。どのパスを指すかは比べずに、同じリポジトリのものを数える
    assert_eq!(got["more"]["withheld"], 2);
    for level in [2, 5] {
        let got = at(&own, &format!("{a}#sec=乙"), level, &[]);
        assert_eq!(got["more"]["withheld"], 0);
        assert!(!got.to_string().contains("隠した"));
    }
    let (parts, _) = read(&agent(&place, "ai:claude"), &a, 4);
    assert_eq!(all(&parts[0]["items"]).len(), 3);
}

/// `search` の `hit` も、段3で、示した大きさのとおりに開ける
#[test]
fn every_hit_opens_in_the_told_size() {
    let place = place();
    let files = [
        file("docs/a.md", "---\ntitle: 題\n---\n前の目印\n\n# 甲\n文\n"),
        file(
            "docs/b.md",
            "\u{feff}# 同じ\r\n\r\n目印\r\n\r\n# 同じ\r\n文",
        ),
        file("docs/c d.md", "# a#%\n\n目印\n\n## 下\n文\n"),
    ];
    next(&place, &files);
    register(&place, "甲", "a");
    let own = agent(&place, "ai:claude");
    let got = own.ok("search", &["目印"], None);
    let items = all(&got["data"]["documents"]["items"]);
    assert_eq!(items.len(), files.len());
    for one in items {
        let to = text(&one["hit"]["ref"]);
        let part = at(&own, to, 3, &[])["data"]["parts"][0].clone();
        assert_eq!(
            (&part["bytes"], &part["ref"]),
            (&one["hit"]["bytes"], &json!(to))
        );
        assert!(text(&part["text"]).contains("目印"));
    }
}

/// KBP-28。見出しや行の数が分かる断り方でも、断る前に、文書の値をファイルに書く
#[test]
fn kbp_28_a_refusal_that_shows_a_document_is_told_first() {
    let place = place();
    let body = "# 同じ\n\n一\n\n# 同じ\n\n二\n";
    let head = next(&place, &[file("docs/closed/a.md", body)]);
    register(&place, "甲", "a");
    let own = agent(&place, "ai:claude").set("KBP_AI", "@run/thread-K/ai.jsonl");
    let line = json!({"ref": "new:0", "ai": {"all": "allow", "except": {}}});
    let to = format!("git:a@{head}:docs/closed/a.md");
    for (spot, code) in [
        ("sec=%E5%90%8C%E3%81%98", "invalid_input"),
        ("line=99", "not_found"),
    ] {
        write_ai_file(&own, std::slice::from_ref(&line));
        let args = [&*format!("{to}#{spot}"), "--level", "3"];
        own.refused("open", &args, None, code);
        let told = json!({"ref": to, "ai": {"all": "allow", "except": {"codex": "deny"}}});
        assert_eq!(ai_file(&own), [line.clone(), told], "{spot}");
    }
}
