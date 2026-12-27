//! A　人だけの案件。WMHもACZもない領域を、架空の写真整理の案件で、一人で使う。行の「場面」は、`docs/design.md` 12章の番号。
//!
//! 前半：投入 → 台帳と取り込み元 → 採用 → 照合と読み出し → 改訂 → 照合例の外れ。
//! 後半：廃止 → 控え → 消去 → 控えから戻す。時間のために、二つの流れに分ける。

use serde_json::{Value, json};

use crate::common::opening::follow;
use crate::common::repos::{commit, configure, file, index};
use crate::common::{OWNER, Place};
use crate::who::{Who, fill, made, refs, rows, text};

const DOC: &str = "# 取り込みの設計\n\n## 日付の読み方\n\n撮影日は、写真の中の記録から読む。ファイルの更新日は使わない。\n\
                   \n## 向きの直し方\n\n回転の印を見て直す。\n\n## 書き出し\n\n元のファイルは変えない。\n";
/// 作業の題。知識の場面の語を含む
const WORK: &str = "撮影日の順に並べ替える画面を作る";
/// 出るべきなのに、語が合わない作業の題
const MISSED: &str = "アルバムの順番がおかしいのを直す";
/// 誤って書く文字
const MISTAKE: &str = "みどりのやかん";

/// 投入、台帳の論文と動画、取り込み元の文書。返事の参照と抜粋
struct Gathered {
    entry: String,
    paper: String,
    video: String,
    doc: String,
    excerpt: String,
}

fn paper() -> Value {
    json!({"class": "paper", "title": "写真の中の記録の仕様", "summary": "撮影日の項目", "place": "架空の棚の3番",
           "ai": {"all": "allow"}, "toc": [{"heading": "3 記録の項目", "place": "#page=4"}]})
}

/// 領域を作り、返事の担当を名乗る人
fn owner(place: &Place) -> Who<'_> {
    let init = place.with(&[]).ok("init", &["--admin-name", OWNER], None);
    let own = place.with(&[("KBP_FOR", "human")]);
    Who::new(own, &text(&init["data"]["admin"]))
}

/// 投入から、照合例で外れに気づいて直すまで
pub fn from_capture_to_example() {
    let place = Place::new();
    let me = owner(&place);
    let found = gathered(&place, &me);
    let first = adopted(&me, &found);
    reached(&place, &me, &found, &first);
    improved(&me, &first);
}

/// 廃止から、控えから戻して照合するまで。前半を終えた所と同じになるように、知識を一つ置く
pub fn from_retire_to_restore() {
    let place = Place::new();
    let me = owner(&place);
    let entry = made(
        &me.ok("capture", &["--body", "撮った日の順が崩れた"]),
        "entry",
    );
    let new = json!({
        "action": "new", "kind": "知見", "support": "確認済み", "impact": "通常",
        "title": "撮影日は、写真の中の記録から読む", "summary": "ファイルの更新日は、並べ替えに使わない",
        "reason": "写しを作ると順が崩れたため", "topics": ["撮影日"], "cues": ["並べ替え"],
        "applies_when": "撮った日で並べ替えるとき", "checked_scope": "架空の写真だけで確かめた",
        "body": "写真の中の記録を先に見る。", "basis": [entry],
    });
    let added = me.send("proposal add", &["--accept", "--for", "human"], &new);
    let first = made(&added, "knowledge");
    // 場面1：資料もAIもWMHもないまま、投入、採用、検索まで
    assert_eq!(searched(&me, "撮影日"), [&*first]);
    unrelated(&me);
    let other = retired(&me, &entry, &first);
    restored(&me, &first, &other);
}

fn gathered(place: &Place, me: &Who) -> Gathered {
    let body = "撮った日の順に並べたら、写しを作ったファイルで順が崩れた";
    let entry = made(&me.ok("capture", &["--body", body]), "entry");
    assert_eq!(refs(&me.ok("entry list", &[])["data"]["items"]), [&*entry]);

    let paper = made(&me.send("source add", &[], &paper()), "source");
    let video = json!({"class": "video", "title": "取り込みの実演", "summary": "日付を直す", "place": "架空の棚の4番",
                       "ai": {"all": "allow"}, "toc": [{"heading": "日付を直す場面", "place": "#t=509.5-518.7"}]});
    let video = made(&me.send("source add", &[], &video), "source");

    configure(place, "");
    let files = [file("docs/design/import.md", DOC)];
    commit(place, "repo", "main", "", &files);
    let repo = json!({"name": "架空の写真", "place": place.path("repo"), "ai": {"all": "allow"}});
    me.send("collection add", &[], &repo);
    let read = me.ok("sync", &[]);
    assert_eq!(read["data"]["items"][0]["added"], 1, "{read}");

    let searched = me.ok("search", &["撮影日", "--in", "documents"]);
    let hit = &searched["data"]["documents"]["items"][0]["hit"];
    Gathered {
        entry,
        paper,
        video,
        doc: text(&hit["ref"]),
        excerpt: text(&hit["excerpt"]),
    }
}

/// 投入を元に、資料と文書を根拠にして出し、読み直してから採用する
fn adopted(me: &Who, found: &Gathered) -> String {
    let new = json!({
        "action": "new", "kind": "方法", "support": "確認済み", "impact": "通常",
        "title": "撮影日は、写真の中の記録から読む", "summary": "ファイルの更新日は、並べ替えに使わない",
        "reason": "写しを作ると順が崩れたため", "works": ["実装", "修正"], "topics": ["撮影日"], "cues": ["並べ替え"],
        "applies_when": "撮った日で並べ替えるとき", "not_when": "取り込んだ日で並べるとき",
        "checked_scope": "架空の写真だけで確かめた", "body": "## やり方\n\n写真の中の記録を先に見る。",
        "show": [WORK], "hide": ["動画の字幕の位置を直す"], "basis": [found.entry],
        "evidence": [
            {"ref": format!("{}#page=4", found.paper), "role": "由来", "depth": "要約だけ"},
            {"ref": format!("{}#t=509.5-518.7", found.video), "role": "事例", "depth": "要約だけ"},
            {"ref": found.doc, "role": "裏付け", "depth": "原文と照合", "excerpt": found.excerpt},
        ],
    });
    let added = me.send("proposal add", &[], &new);
    // 場面9：未採用の案は、照合にも検索にも出ない
    assert_eq!(matched(me, WORK), [""; 0]);
    assert_eq!(searched(me, "撮影日"), [""; 0]);
    let shown = me.ok("proposal show", &[&made(&added, "proposal")]);
    let checks = rows(&shown["data"]["checks"]);
    assert!(checks.iter().all(|own| own["ok"] == true), "{shown}");
    accept(me, &added)
}

/// 本人が、返事にあった参照と更新番号で採用して、知識の参照を返す
fn accept(me: &Who, added: &Value) -> String {
    let proposal = made(added, "proposal");
    let rev = added["data"]["items"][0]["rev"].to_string();
    let args = [&*proposal, "--expect", &rev, "--for", "human"];
    made(&me.ok("proposal accept", &args), "knowledge")
}

fn matched(me: &Who, title: &str) -> Vec<String> {
    let got = me.ok("match", &["--title", title]);
    for own in rows(&got["data"]["items"]) {
        assert!(!rows(&own["reasons"]).is_empty(), "{got}");
    }
    refs(&got["data"]["items"])
}

/// 照合で届き、検索から開き、根拠と原本までたどれる
fn reached(place: &Place, me: &Who, found: &Gathered, first: &str) {
    assert_eq!(matched(me, WORK), [first]);
    let searched = me.ok("search", &["撮影日"]);
    assert_eq!(refs(&searched["data"]["knowledge"]["items"]), [first]);
    // `next` だけをたどる（読む相手は、初めの値の `ai`）
    let opened = follow(&place.with(&[]), &[first]);
    let levels: Vec<u64> = opened.iter().map(|own| own.1).collect();
    assert!([3, 4].iter().all(|own| levels.contains(own)), "{opened:?}");
    // 場面2：根拠から、文書の原本、論文のページ、動画の時刻まで戻る
    let proofs = me.ok("open", &[first, "--level", "4"]);
    let cited = refs(&proofs["data"]["parts"][0]["items"]);
    assert_eq!(cited.len(), 3, "{proofs}");
    for own in &cited {
        let links = me.ok("links", &[own]);
        let using = refs(&links["data"]["results"][0]["items"]);
        assert!(using.iter().any(|own| own == first), "{links}");
        match own.split_once('#') {
            Some((source, place)) if !own.starts_with("git:") => {
                let toc = me.ok("open", &[source, "--level", "2"])["data"].to_string();
                assert!(toc.contains(&format!("#{place}")), "{toc}");
            }
            _ => {
                let original = me.ok("open", &[own, "--level", "5"])["data"].to_string();
                assert!(original.contains(&found.excerpt), "{original}");
            }
        }
    }
    let links = me.ok("links", &[&found.entry]);
    let using = refs(&links["data"]["results"][0]["items"]);
    assert!(using.iter().any(|own| own == first), "{links}");
    section(me, &found.doc);
    // 場面7（一覧は後の版）：資料の版を改めると、根拠に出る
    me.send("source version", &[&found.paper], &paper());
    let proofs = me.ok("open", &[first, "--level", "4"]);
    let now = rows(&proofs["data"]["parts"][0]["items"]).iter();
    let changed: Vec<_> = now.filter(|own| own["now"] == "changed").collect();
    assert_eq!(changed.len(), 1, "{proofs}");
    // 場面10：索引を消しても、`sync` で作り直すと、同じ文書に当たる
    std::fs::remove_file(index(place)).unwrap();
    me.ok("sync", &[]);
    let searched = me.ok("search", &["撮影日", "--in", "documents"]);
    let hit = &searched["data"]["documents"]["items"][0]["hit"];
    assert_eq!(hit["ref"], *found.doc, "{searched}");
}

/// 場面2：全文を開かずに、目次から、要る節だけを開く
fn section(me: &Who, hit: &str) {
    let whole = hit.split('#').next().unwrap();
    let outline = me.ok("open", &[whole, "--level", "2"]);
    assert!(
        !outline["data"]
            .to_string()
            .contains("元のファイルは変えない"),
        "{outline}"
    );
    let next = rows(&outline["data"]["next"]).iter();
    let mut next = next.filter(|own| own["level"] == 3 && own["label"] == "書き出し");
    let to = text(&next.next().unwrap_or_else(|| panic!("節がない: {outline}"))["ref"]);
    let read = me.ok("open", &[&to, "--level", "3"])["data"]["parts"].to_string();
    assert!(
        read.contains("元のファイルは変えない") && !read.contains("回転の印"),
        "{read}"
    );
}

/// ひな形を直して出し、採用する
fn rewrite(me: &Who, target: &str, edit: impl FnOnce(String) -> String) -> String {
    let template = me.ok("proposal template", &["--target", target]);
    let filled = fill(
        &text(&template["data"]["text"]),
        "reason",
        "使って分かったため",
    );
    let filled = fill(&filled, "about", "内容を直す");
    let added = me.done("proposal add", &["--file", "-"], Some(&edit(filled)));
    accept(me, &added)
}

/// 改訂し、照合例で外れに気づいて直す
fn improved(me: &Who, first: &str) -> String {
    let second = rewrite(me, first, |own| {
        own.replace(
            "写真の中の記録を先に見る。",
            "写真の中の記録を先に見る。なければ日付なしにする。",
        )
    });
    assert_ne!(second, first);
    let old = me.ok("open", &[first, "--level", "5"]);
    assert!(!old["data"].to_string().contains("日付なし"), "{old}");

    assert_eq!(matched(me, MISSED), [""; 0]);
    me.ok("example add", &[&second, "--show", MISSED]);
    let shown = me.ok("show", &[&second]);
    let marks = &shown["data"]["items"][0]["detail"]["marks"];
    assert_eq!(*marks, json!(["example"]), "{shown}");
    let failing = me.ok("example test", &[]);
    let failed = rows(&failing["data"]["items"]);
    assert_eq!(failed.len(), 1, "{failing}");
    assert_eq!(failed[0]["text"], MISSED, "{failing}");

    // 外れた知識の参照から、場面の語を足して直す
    let target = text(&failed[0]["ref"]);
    let third = rewrite(me, &target, |own| fill(&own, "cues", "[並べ替え, 順番]"));
    // 場面5：すべての照合例が、期待どおりに出る・出ないに分かれる
    let passing = me.ok("example test", &[]);
    assert_eq!(passing["data"]["items"], json!([]), "{passing}");
    assert_eq!(matched(me, MISSED), [&*third]);
    me.ok(
        "mark clear",
        &[&third, "--reason", "場面の語を足して直した"],
    );
    third
}

/// 場面4：無関係な知識を10倍に増やしても、同じ作業への結果は変わらない
fn unrelated(me: &Who) {
    let before = me.ok("match", &["--title", WORK]);
    for no in 0..10 {
        let new = json!({
            "action": "new", "kind": "知見", "support": "仮説", "impact": "通常", "reason": "別の話",
            "title": format!("字幕の覚え{no}"), "summary": "字幕の位置", "checked_scope": "確かめていない",
            "body": "字幕の話。", "applies_when": "字幕を直すとき", "topics": [format!("字幕{no}")],
        });
        me.send("proposal add", &["--accept", "--for", "human"], &new);
    }
    let after = me.ok("match", &["--title", WORK]);
    assert_eq!(after["data"], before["data"]);
}

fn searched(me: &Who, word: &str) -> Vec<String> {
    let got = me.ok("search", &[word, "--in", "knowledge"]);
    refs(&got["data"]["knowledge"]["items"])
}

/// 置き換え先の知識を作り、元の知識を廃止する
fn retired(me: &Who, entry: &str, old: &str) -> String {
    let new = json!({
        "action": "new", "kind": "知見", "support": "仮説", "impact": "通常",
        "title": "撮影日のない写真がある", "summary": "記録のない写真は、日付なしにする", "reason": "分けて持つため",
        "topics": ["撮影日"], "checked_scope": "確かめていない", "body": "記録のない写真が混ざる。",
        "applies_when": "撮影日の順に並べるとき", "cues": ["並べ替え"], "basis": [entry],
    });
    let added = me.send("proposal add", &["--accept", "--for", "human"], &new);
    let other = made(&added, "knowledge");

    let template = me.ok(
        "proposal template",
        &["--action", "retire", "--target", old],
    );
    let mut retire = text(&template["data"]["text"]);
    retire = fill(&retire, "about", "廃止して、分けた知識に任せる");
    retire = fill(&retire, "reason", "分けた知識に任せるため");
    retire = fill(&retire, "replaced_by", &other);
    let added = me.done("proposal add", &["--file", "-"], Some(&retire));
    assert_eq!(accept(me, &added), old);

    // 場面9：廃止した知識は、照合にも検索にも出ない
    assert_eq!(matched(me, WORK), [&*other]);
    assert_eq!(searched(me, "撮影日"), [&*other]);
    let shown = me.ok("show", &[old]);
    let item = &shown["data"]["items"][0];
    assert_eq!(item["state"], "retired", "{shown}");
    assert_eq!(item["replaced_by"], json!(other), "{shown}");
    me.ok("open", &[old, "--level", "5"]);
    other
}

/// 控えを作り、誤って書いた本文を消し、控えから戻しても、消した文字は戻らない
fn restored(me: &Who, retired: &str, kept: &str) {
    let kept = rewrite(me, kept, |own| {
        own.replace(
            "記録のない写真が混ざる。",
            &format!("記録のない写真が混ざる。合言葉は{MISTAKE}。"),
        )
    });
    let backup = me.ok("backup create", &[]);
    let backup = text(&backup["data"]["backup"]["id"]);

    let found = me.ok("search", &[MISTAKE]);
    assert_eq!(refs(&found["data"]["knowledge"]["items"]), [&*kept]);
    let looked = me.done(
        "redact",
        &[
            "--match",
            "-",
            "--reason",
            "合言葉を書いた",
            "--dry-run",
            "--for",
            "human",
        ],
        Some(MISTAKE),
    );
    let rows_found = rows(&looked["data"]["found"]);
    let count: u64 = rows_found
        .iter()
        .map(|own| own["count"].as_u64().unwrap())
        .sum();
    assert!(count > 0, "{looked}");
    let count = count.to_string();
    let args = [
        "--match",
        "-",
        "--reason",
        "合言葉を書いた",
        "--count",
        &count,
        "--for",
        "human",
    ];
    let erased = me.done("redact", &args, Some(MISTAKE));
    assert_eq!(erased["data"]["erased"], true, "{erased}");
    assert_eq!(erased["data"]["pending"], false, "{erased}");
    // 控えの後に書いたものは、戻すと消える
    let later = made(&me.ok("capture", &["--body", "控えの後の気づき"]), "entry");

    let listed = me.ok("backup list", &[]);
    let all = rows(&listed["data"]["backups"]);
    assert!(all.iter().any(|own| own["id"] == *backup), "{listed}");
    me.ok("backup restore", &["--backup", &backup, "--for", "human"]);

    let gone = me.ok("show", &[&later]);
    assert_eq!(gone["data"]["items"][0]["status"], "not_found", "{gone}");
    assert_eq!(matched(me, WORK), [&*kept], "戻した後の照合");
    let none: Value = me.ok("search", &[MISTAKE])["data"]["knowledge"]["items"].take();
    assert_eq!(none, json!([]));
    let body = me.ok("open", &[&kept, "--level", "5"])["data"].to_string();
    assert!(
        body.contains("［消去］") && !body.contains(MISTAKE),
        "{body}"
    );
    let item = &me.ok("show", &[retired])["data"]["items"][0];
    assert_eq!(item["state"], "retired", "{item}");
}
