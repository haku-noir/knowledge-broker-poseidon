//! 本文を消す（`redact`）。例（`contracts/kbp-io/examples/redact.*`）と、実際のファイルに残らないこと。どこで止めても終わることは、
//! `kbp-store` の試験で確かめる。

mod common;

use std::fs;
use std::path::Path;

use common::copies;
use common::example::{example, replaced, same_given, same_with_both};
use common::repos::{commit, configure, file, git, new, state, with};
use common::world::{self, ADMIN, AGENT};
use common::{Caller, OWNER, Place};
use kbp_rules::knowledge::{Impact, Proof};
use kbp_rules::visibility::Ai;
use serde_json::{Value, json};

const HUMAN: [&str; 4] = ["--as", ADMIN, "--for", "human"];
const TALK: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=17";
const DOC: &str = "wmh:doc/01QAP3ZZQ02A706JGGTDZR1KT1";
/// 例で消す文字列
const WORD: &str = "架空の合言葉";
/// 例での、使用中の控え
#[cfg(windows)]
const IN_USE: &str = "backups/kbp-20300401-0930.sqlite3";
/// 改行、引用符、まとめ方の二つある字を含む、架空の秘密
const SECRET: &str = "ひみつが\"甲\"\n乙の話";

fn words(place: &Place, args: &[&str], secret: &str) -> Value {
    let args = [&["--match", "-"][..], args].concat();
    asked(&place.with(&[]), &args, secret)
}

/// 標準入力は、消す文字列だけに使う
fn asked(own: &Caller, args: &[&str], secret: &str) -> Value {
    let args = [&["redact"][..], args, &HUMAN, &["--json"]].concat();
    own.reply("redact", &args, Some(secret))
}

fn erased(place: &Place, secret: &str) -> Value {
    let done = words(place, &["--reason", "貼り間違えた"], secret);
    assert_eq!(done["data"]["erased"], true, "{done}");
    assert_eq!(
        (&done["data"]["pending"], done["data"].get("remaining")),
        (&false.into(), None)
    );
    done["data"].clone()
}

fn capture(place: &Place, body: &str) {
    let args = ["--source", TALK, "--for", "human", "--as", ADMIN];
    let input = json!({"body": body}).to_string();
    place.with(&[]).ok("capture", &args, Some(&input));
}

fn back_up(place: &Place) {
    place.with(&[]).ok("backup create", &["--as", ADMIN], None);
}

/// 思い付く限りの書き方
fn spellings(secret: &str) -> Vec<String> {
    let mut all = Vec::new();
    for own in [secret.to_owned(), secret.replace('が', "か\u{3099}")] {
        for own in [own.clone(), own.replace('\n', "\r\n")] {
            let quoted = Value::from(&*own).to_string();
            all.push(quoted[1..quoted.len() - 1].into());
            let units = own.encode_utf16().map(|own| format!("\\u{own:04x}"));
            all.push(units.collect());
            let bytes = own.bytes().map(|own| format!("%{own:02X}"));
            all.push(bytes.collect());
            all.push(own);
        }
    }
    all
}

/// 領域のファイルのうち、残っているもの
fn left(folder: &Path, secret: &str) -> Vec<String> {
    let (all, mut found, mut waiting) = (spellings(secret), Vec::new(), vec![folder.to_owned()]);
    while let Some(folder) = waiting.pop() {
        for own in fs::read_dir(folder).unwrap() {
            let path = own.unwrap().path();
            if path.is_dir() {
                waiting.push(path);
                continue;
            }
            let text = fs::read(&path).unwrap();
            let text = String::from_utf8_lossy(&text);
            if all.iter().any(|own| text.contains(own)) {
                found.push(path.to_str().unwrap().into());
            }
        }
    }
    found
}

fn refs(own: &Value) -> Vec<(&str, &str)> {
    let all = own["found"]
        .as_array()
        .unwrap_or_else(|| panic!("{own}"))
        .iter();
    all.map(|own| (own["ref"].as_str().unwrap(), own["field"].as_str().unwrap()))
        .collect()
}

fn outside<'a>(own: &'a Value, kind: &str) -> Vec<&'a str> {
    let all = own["outside"].as_array().unwrap().iter();
    let all = all.filter(|own| own["kind"] == *kind);
    all.map(|own| own["place"].as_str().unwrap()).collect()
}

// ---- 例 ----

/// 例の世界：同じ文字列が、投入と、写しの16行目にある。どちらも7つの控えにあり、別の一つを外へ写してある
fn as_in_the_examples(place: &Place) -> Vec<(&'static str, String)> {
    world::connected(place);
    let head = "---\narchive: ad-thread\nold: \"ad:thread/0a1b2c3d4e5f\"\ntitle: 相談\n---\n";
    let talk = format!(
        "{head}{}{}",
        copies::said(1, "user", 0, &["行"; 7].join("\n")),
        copies::said(2, "user", 1, &format!("鍵は {WORD}"))
    );
    assert!(talk.lines().nth(15).unwrap().contains(WORD), "{talk}");
    let copy = copies::put(place, &[(copies::EXAMPLE_TALK, &talk)], "allow").remove(0);
    capture(place, &format!("{WORD}を貼った"));
    (0..7).for_each(|_| back_up(place));
    let to = place.path("外").replace('\\', "/");
    fs::create_dir(&to).unwrap();
    let made = ["--as", ADMIN, "--for", "human", "--to", &to];
    let made = place.with(&[]).ok("backup create", &made, None);
    world::indexed(place, &[]);
    let sql = "SELECT id FROM entries";
    let entry = rusqlite::Connection::open(place.db()).unwrap();
    let entry: String = entry.query_row(sql, [], |row| row.get(0)).unwrap();
    // 例では、写した先はフォルダだけを示す
    let kept = made["data"]["backup"]["place"].as_str().unwrap();
    let pairs = [
        ("01QAP87FN0Q6P07CZBS9Y0ENJE", &*entry),
        (copies::EXAMPLE_COPY, &copy[11..37]),
        ("外付けの保存場所", kept),
    ];
    pairs.map(|(from, to)| (from, to.to_owned())).into()
}

fn matches(place: &Place, name: &str, pairs: &[(&str, String)]) {
    let pairs: Vec<_> = pairs.iter().map(|own| (own.0, &*own.1)).collect();
    let wanted = replaced(&example(name), &pairs);
    same_given(&place.with(&[]), &wanted, Some(WORD));
}

#[test]
fn looking_and_erasing_match_the_examples() {
    let place = Place::new();
    let pairs = as_in_the_examples(&place);
    matches(&place, "redact.look", &pairs);
    matches(&place, "redact.ok", &pairs);
    let differ = place.with(&[]).ok("archive verify", &HUMAN, None);
    assert_eq!(differ["data"]["items"], json!([]), "{differ}");
}

/// 読めるが、名前を変えられない控えがあるとき
#[cfg(windows)]
#[test]
fn a_backup_in_use_matches_the_example() {
    use std::os::windows::fs::OpenOptionsExt;
    let place = Place::new();
    let mut pairs = as_in_the_examples(&place);
    let folder = place.db().with_file_name("backups");
    let names = fs::read_dir(&folder).unwrap();
    let names = names.map(|own| own.unwrap().file_name().into_string().unwrap());
    // 一番前のものは、文字列を書く前の控え。同じ分の2つ目からは `-2` が付くので、`.sqlite3` を除いて並べる
    let names = names.filter_map(|own| own.strip_suffix(".sqlite3").map(String::from));
    let last = names.max().unwrap() + ".sqlite3";
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(folder.join(&last))
        .unwrap();
    pairs.push((IN_USE, format!("backups/{last}")));
    matches(&place, "redact.pending", &pairs);
    drop(held);
}

#[test]
fn refusals_match_the_examples() {
    let place = Place::new();
    world::connected(&place);
    let own = place.with(&[]);
    capture(&place, "番号は 4321。");
    capture(&place, "もう一度、4321。");
    let got = same_given(&own, &example("redact.count-needed"), Some("4321"));
    assert!(
        got["error"]["message"]
            .as_str()
            .unwrap()
            .contains("今は2件"),
        "{got}"
    );
    same_with_both(&own, &example("redact.agent"), Some("4321"));

    let wanted = example("redact.op-mismatch");
    let op = wanted["stdout"]["op"].as_str().unwrap();
    let secret = "架空の合言葉";
    capture(&place, secret);
    words(
        &place,
        &["--reason", "鍵を貼り付けていた", "--op", op],
        secret,
    );
    capture(&place, secret);
    same_given(&own, &wanted, Some(secret));
}

// ---- 残らないこと ----

/// 投入、抜粋、Gitの文書とWMHの記録の索引、写し、控え、控えの後の記録の、どこからも、どの書き方でも消える。返事にも出ない。
/// 写した元は示し、索引に戻るのは、元に残っているものだけ
#[test]
fn kbp_21_nothing_is_left_in_any_file() {
    let place = Place::new();
    world::connected(&place);
    configure(&place, "");
    let body = format!("# 題\n\n{SECRET}\n");
    commit(
        &place,
        "写真",
        "main",
        "",
        &[file("docs/a.md", &body), file("docs/b.md", "# 別\n")],
    );
    let input = with(new("写真", &place.path("写真")), json!({}));
    let own = place.with(&[]);
    own.ok("collection add", &HUMAN, Some(&input.to_string()));
    own.ok("sync", &["写真", "--as", ADMIN, "--for", "human"], None);
    world::read_from_peer(&place, DOC, None);
    world::indexed(
        &place,
        &[[
            &format!("{DOC}@2"),
            "2030-04-01T09:00:00.000Z",
            "題",
            "要点",
            SECRET,
        ]],
    );
    let known = world::knows(
        &place,
        None,
        &world::write(&world::draft("地の文"), Ai::OPEN, &[]),
    );
    let to = format!("{DOC}@2");
    world::prove(
        &place,
        &known,
        &[(&to, Proof::Support, SECRET, Some("補足"))],
    );
    let talk = format!(
        "---\narchive: ad-thread\nold: \"ad:thread/x\"\ntitle: 相談\n---\n{}",
        copies::said(1, "user", 0, SECRET)
    );
    let copy = copies::put(&place, &[("ad-thread/x.md", &talk)], "allow").remove(0);
    for own in spellings(SECRET) {
        capture(&place, &format!("前、{own}、後"));
    }
    back_up(&place);
    let root = place.root_of("LOCALAPPDATA");
    assert!(left(&root, SECRET).len() >= 5, "道具が見つけられるか");
    let looked = words(&place, &["--dry-run"], SECRET);
    let done = erased(&place, SECRET);
    assert_eq!(looked["data"]["found"], done["found"]);
    assert_eq!(left(&root, SECRET), Vec::<String>::new());
    let found = refs(&done);
    let count = |field: &str| found.iter().filter(|own| own.1 == field).count();
    assert_eq!(
        (count("body"), count("excerpt"), count("archive")),
        (16, 1, 1),
        "{found:?}"
    );
    assert!(
        found.contains(&(&known, "excerpt"))
            && found.contains(&(&format!("{copy}#line=7"), "archive"))
    );
    let originals = outside(&done, "original");
    assert_eq!(
        originals
            .iter()
            .filter(|own| own.starts_with("git:"))
            .count(),
        1,
        "{originals:?}"
    );
    assert!(
        originals.contains(&&*to) && originals.iter().any(|own| own.starts_with("廃止した製品"))
    );
    assert_eq!(outside(&done, "source"), [TALK]);
    let shown = own
        .ok("show", &[&[&*known][..], &HUMAN].concat(), None)
        .to_string();
    assert!(shown.contains("地の文の本文"), "{shown}");
}

/// KBP-21。取り込み元のGitのファイルに今もある文字列は、索引を作り直すと、また検索に出る
#[test]
fn kbp_21_words_still_in_git_come_back_with_a_new_index() {
    const WORDS: &str = "架空の合言葉";
    let place = Place::new();
    world::connected(&place);
    configure(&place, "");
    let body = format!("# 題\n\n{WORDS}\n");
    commit(&place, "写真", "main", "", &[file("docs/a.md", &body)]);
    let input = with(new("写真", &place.path("写真")), json!({}));
    let own = place.with(&[]);
    own.ok("collection add", &HUMAN, Some(&input.to_string()));
    let sync = [&["写真"][..], &HUMAN].concat();
    own.ok("sync", &sync, None);
    capture(&place, WORDS);
    erased(&place, WORDS);
    assert_eq!(
        left(&place.root_of("LOCALAPPDATA"), WORDS),
        Vec::<String>::new()
    );

    own.ok("sync", &sync, None);
    let args = [&[WORDS, "--in", "documents"][..], &HUMAN].concat();
    let got = own.ok("search", &args, None);
    let found = got["data"]["documents"]["items"].as_array().unwrap();
    assert_eq!(found.len(), 1, "{got}");
}

/// 利用者のリポジトリと、写しとして渡したフォルダは、中身も更新日時も変わらない
#[test]
fn kbp_38_the_users_material_is_never_rewritten() {
    let place = Place::new();
    world::connected(&place);
    configure(&place, "");
    let body = format!("# 題\n\n{SECRET}\n");
    commit(&place, "写真", "main", "", &[file("docs/a.md", &body)]);
    git(&place, &["-C", "写真", "reset", "-q", "--hard"]);
    let talk = format!(
        "---\narchive: ad-thread\nold: \"ad:thread/x\"\ntitle: 相談\n---\n{}",
        copies::said(1, "user", 0, SECRET)
    );
    let given = copies::folder(&place, "写し", &[("ad-thread/x.md", &talk)]);
    let (repository, given) = (place.path("写真"), Path::new(&given));
    let both = || [state(Path::new(&repository)), state(given)];
    let before = both();
    let own = place.with(&[]);
    let input = with(new("写真", &repository), json!({}));
    own.ok("collection add", &HUMAN, Some(&input.to_string()));
    let folder = given.to_str().unwrap();
    let args = ["--place", folder, "--ai", "allow", "--as", ADMIN];
    own.ok("archive add", &args, None);
    own.ok("sync", &["写真", "--as", ADMIN, "--for", "human"], None);
    assert!(both() == before, "登録と取り込み");
    let found = own.ok("search", &[&["乙の話"][..], &HUMAN].concat(), None);
    let documents = found["data"]["documents"]["items"].as_array().unwrap();
    assert!(!documents.is_empty(), "{found}");
    assert!(both() == before, "検索");
    erased(&place, SECRET);
    assert!(both() == before, "消去");
}

/// 名前、取り込み元の型も消える。型が消えても、送れない文書は送れないまま。直すまでは読まず、直せば、型のとおりに戻る
#[test]
fn kbp_21_an_erased_registration_is_not_read_until_it_is_mended() {
    let place = Place::new();
    world::connected(&place);
    configure(&place, "");
    commit(
        &place,
        "写真",
        "main",
        "",
        &[
            file("docs/a.md", "# 題\n\n探す話\n"),
            file("別の秘密/b.md", "# 別\n\n探す話\n"),
        ],
    );
    let own = place.with(&[]);
    let closed = json!({"pattern": "別の秘密/**", "class": "document", "ai": {"all": "allow", "except": {"codex": "deny"}}});
    let open = json!({"pattern": "**", "class": "document"});
    let rules = json!({"rules": [closed, open]});
    let input = with(new("写真", &place.path("写真")), rules.clone());
    own.ok("collection add", &HUMAN, Some(&input.to_string()));
    let sync = ["写真", "--as", ADMIN, "--for", "human"];
    own.ok("sync", &sync, None);
    let codex = place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", "ai:codex")]);
    let found = |own: &Caller| {
        let own = own.ok("search", &["探す話"], None);
        own["data"]["documents"]["items"].as_array().unwrap().len()
    };
    assert_eq!(found(&codex), 1);
    let at = own.ok("changes", &HUMAN, None);
    let at = at["data"]["position"].as_str().unwrap().to_owned();
    let done = erased(&place, "別の秘密");
    told_as_changes(&own, &at, &HUMAN);
    assert_eq!(refs(&done), [("collection:写真", "pattern")]);
    assert_eq!(found(&codex), 0);
    let synced = own.ok("sync", &sync, None);
    assert_eq!(
        synced["data"]["items"][0]["result"], "unreadable",
        "{synced}"
    );
    let rules = json!({"rules": [json!({"pattern": "docs/**", "class": "document"})]});
    own.ok(
        "collection edit",
        &[&["写真"][..], &HUMAN].concat(),
        Some(&rules.to_string()),
    );
    own.ok("sync", &sync, None);
    assert_eq!(found(&codex), 1);
}

/// 担当の名前も消える。自分の、結んでいない名前なら、試すだけでも断る
#[test]
fn kbp_21_a_name_is_erased_but_not_ones_own() {
    let place = Place::new();
    place.init();
    let me = format!("name:{OWNER}");
    let who = ["--as", &*me, "--for", "human"];
    let own = place.with(&[]);
    let add = ["--name", "架空の旧姓さん", "--kind", "agent"];
    own.ok("actor add", &[&add[..], &who].concat(), None);
    let at = own.ok("changes", &who, None);
    let at = at["data"]["position"].as_str().unwrap().to_owned();
    let ask = |more: &[&str], secret| {
        let args = [&["redact", "--match", "-"][..], more, &who, &["--json"]].concat();
        own.reply("redact", &args, Some(secret))
    };
    let done = ask(&["--reason", "架空"], "旧姓さん");
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(refs(&done["data"]), [("name:架空の［消去］", "name")]);
    told_as_changes(&own, &at, &who);
    for more in [&["--dry-run"][..], &["--reason", "架空"]] {
        let got = ask(more, "持ち主");
        assert_eq!(got["error"]["code"], "blocked", "{got}");
        assert_eq!(got["error"]["next"], json!(["actor link"]));
    }
}

/// 担当と取り込み元の変化は、参照を示さずに、位置だけが進む
fn told_as_changes(own: &Caller, after: &str, who: &[&str]) {
    let args = [&["--type", "redacted", "--after", after][..], who].concat();
    let all = own.ok("changes", &args, None);
    assert_ne!(all["data"]["position"], after);
    assert_eq!(
        (&all["data"]["items"], &all["more"]["withheld"]),
        (&json!([]), &Value::Null)
    );
}

/// 文字列は、引数では受け取らず、断る文にも出さない。写しのほかでは、行を指せない
#[test]
fn kbp_21_the_words_are_never_taken_from_arguments_or_shown() {
    let place = Place::new();
    world::connected(&place);
    capture(&place, "架空の合言葉");
    let own = place.with(&[]);
    let entry = "kbp:entry/01QAP87FN0Q6P07CZBS9Y0ENJE";
    let lines = format!("{entry}#line=1");
    let reason = ["--reason", "架空"];
    let bad: [(&[&str], &str); 7] = [
        (&["--match", "架空の合言葉"], "invalid_input"),
        (&[], "invalid_input"),
        (&["--match", "-", "--target", entry], "invalid_input"),
        (&["--target", entry, "--count", "1"], "invalid_input"),
        (&["--target", &lines], "invalid_input"),
        (
            &["--target", "kbp:knowledge/01QAP87FN0Q6P07CZBS9Y0ENJE"],
            "invalid_input",
        ),
        (&["--target", entry], "not_found"),
    ];
    for (args, code) in bad {
        let got = asked(&own, &[args, &reason].concat(), "架空の合言葉");
        assert_eq!(got["error"]["code"], code, "{args:?} {got}");
        assert!(!got.to_string().contains("合言葉"), "{got}");
    }
    let told = ["--match", "-", "--reason", "合言葉は、架空の合言葉"];
    for args in [&told[..], &["--match", "-"]] {
        let got = asked(&own, args, "架空の合言葉");
        assert_eq!(got["error"]["code"], "invalid_input", "{got}");
        assert!(!got.to_string().contains("架空の合言葉"));
    }
    // 消えていない
    assert_eq!(
        words(&place, &["--dry-run"], "架空の合言葉")["data"]["found"][0]["count"],
        1
    );
}

// ---- 一覧の参照 ----

/// 持ち主のほかの、理由などを指す列のすべて。文章の持ち主が、文章そのものになる
fn apart(conn: &rusqlite::Connection) -> Vec<(String, String)> {
    let sql = "SELECT t.name, f.\"from\" FROM sqlite_schema AS t JOIN pragma_foreign_key_list(t.name) AS f
               WHERE t.type = 'table' AND f.\"table\" = 'texts' AND f.seq = 0 ORDER BY 1, 2";
    let mut found = conn.prepare(sql).unwrap();
    let all = found.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
    all.unwrap().map(Result::unwrap).collect()
}

/// 文章がどの列にあっても、一覧の `ref` は公開の形で、控えにだけあっても、消した後の送り直しでも同じ。公開範囲の理由は、変えた対象で示す
#[test]
fn kbp_21_every_text_is_shown_by_a_public_reference() {
    const REPORT: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCVF";
    const WORD: &str = "目印の合言葉";
    let place = Place::new();
    world::connected(&place);
    world::read_from_peer(&place, REPORT, None);
    let own = place.with(&[]);
    let first = own.ok("backup create", &["--as", ADMIN], None);
    let first = first["data"]["backup"]["id"].as_str().unwrap();
    let why = ["--reason", WORD];
    let act = |op: &str, args: &[&str], input: Option<&str>| {
        own.ok(op, &[args, &HUMAN].concat(), input)["data"]["items"][0]["ref"].clone()
    };
    let entry = |body: &str, more: &[&str]| {
        let args = [&["--body", body], more].concat();
        act("capture", &args, None).as_str().unwrap().to_owned()
    };
    let known = world::version(&place, None, WORD, Impact::Normal);
    world::prove(
        &place,
        &known,
        &[(REPORT, Proof::Support, WORD, Some(WORD))],
    );
    let conn = rusqlite::Connection::open(place.db()).unwrap();
    let held = conn.query_row("SELECT id FROM evidence", [], |row| row.get::<_, String>(0));
    let held = held.unwrap();
    let at = "git:photo@0123456789012345678901234567890123456789";
    let of = entry(WORD, &["--source", &format!("{at}:docs/{WORD}.md")]);
    let proof =
        json!([{"ref": of, "role": "事例", "depth": "原文と照合", "excerpt": WORD, "note": WORD}]);
    let more = json!({"target": known, "evidence": proof, "cancel_evidence": [{"id": held, "reason": WORD}]});
    let link = world::plan("link", "", more).to_string();
    let link = act("proposal add", &[], Some(&link));
    act(
        "proposal return",
        &[&[link.as_str().unwrap(), "--expect", "1"], &why[..]].concat(),
        None,
    );
    let more = json!({"target": known, "cancel_evidence": [{"id": held, "reason": WORD}]});
    let cancel = world::plan("link", "", more).to_string();
    act("proposal add", &["--accept"], Some(&cancel));
    let agent = place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", "ai:claude")]);
    let made = world::propose(&agent, "new", "別", json!({}));
    let proxy = ["--expect", "1", "--decided-by", ADMIN, "--source", TALK];
    agent.ok("proposal accept", &[&[&*made][..], &proxy].concat(), None);
    let made = agent.ok("proposal show", &[&made], None);
    let record = &made["data"]["decisions"][0]["record"];
    let review = json!({"items": [{"record": record, "action": "cancel", "reason": WORD}]});
    act("review", &[], Some(&review.to_string()));
    let dropped = entry("別の話", &[]);
    act("entry drop", &[&[&*dropped], &why[..]].concat(), None);
    act("mark add", &[&[&*known], &why[..]].concat(), None);
    act("mark clear", &[&[&*known], &why[..]].concat(), None);
    let hidden = entry("伏せる話", &[]);
    act(
        "visibility",
        &[&[&*hidden, "--ai", "deny"], &why[..]].concat(),
        None,
    );
    let source = format!("x:{WORD}");
    // 何も消さなければ、返した対象もない
    let none = ["--reason", "架空", "--source", &source];
    assert_eq!(words(&place, &none, "ない話")["data"]["erased"], false);

    // どの列も、埋めてある
    let mut met = Vec::new();
    for (table, column) in apart(&conn) {
        let sql = format!(
            "SELECT count(*) FROM {table} JOIN texts AS t ON t.id = {table}.{column}
             WHERE t.obj GLOB 'kbp:text/*'"
        );
        let count: u64 = conn.query_row(&sql, [], |row| row.get(0)).unwrap();
        if count > 0 {
            met.push(format!("{table}.{column}"));
        }
    }
    let all = [
        "decision_reviews.reason",
        "decisions.reason",
        "entry_results.reason",
        "evidence.excerpt",
        "evidence.note",
        "evidence.reason",
        "proposal_evidence.excerpt",
        "proposal_evidence.note",
        "proposal_evidence.reason",
        "review_marks.cleared_reason",
        "review_marks.reason",
        "scope_changes.reason",
        "scopes.text",
    ];
    assert_eq!(met, all);
    drop(conn);
    let looked = words(&place, &["--dry-run"], WORD);
    let public = regex::Regex::new(
        "^(kbp:entry/[0-9A-Z]{26}|kbp:(knowledge|proposal)/[0-9A-Z]{26}@[1-9]|x:［消去］)$",
    );
    let public = public.unwrap();
    let found = refs(&looked["data"]);
    assert!(found.iter().all(|own| public.is_match(own.0)), "{found:?}");
    let count = |to: &str, field: &str| found.iter().filter(|own| **own == (to, field)).count();
    let shown = [
        (&*hidden, "reason"),
        (&of, "reference"),
        ("x:［消去］", "reference"),
    ];
    for (to, field) in shown {
        assert_eq!(count(to, field), 1, "{to} {field} {found:?}");
    }

    // 書く前の控えに戻すと、文章は、戻す前に残した控えにだけある。今のDBにない発端は、跡だけになる
    own.ok("backup restore", &["--as", ADMIN, "--backup", first], None);
    let last = found.iter().map(|own| match own.0 {
        "x:［消去］" => ("erased:［消去］", own.1),
        _ => *own,
    });
    let last: Vec<_> = last.collect();
    let op = "01QAP87FN0Q6P07CZBS9Y0ENJE";
    for _ in 0..2 {
        let done = words(&place, &["--reason", "架空", "--op", op], WORD);
        assert_eq!(done["ok"], true, "{done}");
        assert_eq!(refs(&done["data"]), last, "{done}");
    }
}

/// 知識に入る文章を消した変更案と、原本が消えて引用か抜粋が合わなくなった変更案は、`conflict` で断り、直すように示す。直せば採用でき、
/// 差し戻しもできる。知識に入らない文章を消したものと、書き手が「［消去］」と書いたものは、採用できる
#[test]
fn kbp_21_an_erased_proposal_is_revised_before_it_is_adopted() {
    let place = Place::new();
    world::connected(&place);
    let own = place.with(&[]);
    let add = |more: Value| world::add(&own, &HUMAN, &world::plan("new", "［消去］と書く", more));
    let accept = |plan: &str, expect: &str| {
        let args = ["proposal", "accept", plan, "--expect", expect, "--json"];
        own.reply("proposal accept", &[&args[..], &HUMAN].concat(), None)
    };
    let kept = add(json!({"about": "架空の合言葉のこと"}));
    let made = own.ok(
        "capture",
        &[&["--body", "原本の文"][..], &HUMAN].concat(),
        None,
    );
    let entry = made["data"]["items"][0]["ref"].as_str().unwrap();
    let proof = json!({"ref": entry, "role": "事例", "depth": "原文と照合"});
    let with = |key: &str| {
        let mut own = proof.clone();
        own[key] = "架空の合言葉".into();
        json!({"evidence": [own]})
    };
    let quote =
        |of: &str| json!({"basis": [entry], "body": format!("[Quote] 「{of}」（{entry}）")});
    let mut same = proof.clone();
    same["excerpt"] = "原本の文".into();
    // 消した文章か、合わない所
    let bad = [
        (add(json!({"topics": ["架空の合言葉"]})), "消去されている"),
        (add(with("note")), "消去されている"),
        (
            add(json!({"evidence": [same]})),
            "evidence の1番目の excerpt",
        ),
        (add(quote("原本の文")), "body の1行目"),
    ];
    let wrong = world::plan("new", "別", quote("違う文")).to_string();
    let args = [&["--accept"][..], &HUMAN].concat();
    own.refused("proposal add", &args, Some(&wrong), "invalid_input");
    erased(&place, "架空の合言葉");
    let target = ["--target", entry, "--reason", "架空"];
    own.ok("redact", &[&target[..], &HUMAN].concat(), None);
    for (plan, told) in &bad {
        let rev = own.ok("proposal show", &[&[&**plan][..], &HUMAN].concat(), None);
        let rev = rev["data"]["rev"].to_string();
        let error = accept(plan, &rev)["error"].take();
        assert_eq!(
            (&error["code"], &error["next"]),
            (&json!("conflict"), &json!(["proposal revise"])),
            "{error}"
        );
        assert!(error["message"].as_str().unwrap().contains(told), "{error}");
        let why = [&**plan, "--expect", &rev, "--reason", "直す"];
        own.ok("proposal return", &[&why[..], &HUMAN].concat(), None);
    }
    let again = world::plan("new", "［消去］と書く", json!({})).to_string();
    let args = [&[&*bad[0].0][..], &HUMAN].concat();
    let fixed = own.ok("proposal revise", &args, Some(&again));
    let fixed = &fixed["data"]["items"][0];
    let done = accept(fixed["ref"].as_str().unwrap(), &fixed["rev"].to_string());
    assert_eq!(done["ok"], true, "{done}");
    let done = accept(&kept, "2");
    assert_eq!(done["ok"], true, "{done}");
}

/// 抜粋は索引に入らない。元の記録で消された抜粋だけを消すときに、索引を消さずに済む
#[test]
fn kbp_21_an_excerpt_is_never_in_the_index() {
    let place = Place::new();
    world::connected(&place);
    configure(&place, "");
    let files = [file("docs/a.md", "# 題\n\n探す話\n")];
    commit(&place, "写真", "main", "", &files);
    let own = place.with(&[]);
    let input = with(new("写真", &place.path("写真")), json!({}));
    own.ok("collection add", &HUMAN, Some(&input.to_string()));
    world::read_from_peer(&place, DOC, None);
    let known = world::version(&place, None, "地の文", Impact::Normal);
    let to = format!("{DOC}@2");
    world::prove(
        &place,
        &known,
        &[(&to, Proof::Support, "抜粋だけの文", None)],
    );
    own.ok("sync", &["写真", "--as", ADMIN, "--for", "human"], None);
    let got = own.ok(
        "search",
        &[&["抜粋だけの文", "探す話"][..1], &HUMAN].concat(),
        None,
    );
    assert_eq!(got["data"]["documents"]["items"], json!([]), "{got}");
    let left = left(&place.root_of("LOCALAPPDATA"), "抜粋だけの文");
    assert!(
        !left.is_empty() && left.iter().all(|own| !own.contains("index.sqlite3")),
        "{left:?}"
    );
}

/// 企画の名前が入ることのある、リポジトリの名前。登録したものと、していないもの
const NAMED: &str = "projectx-secret9";

fn named(commit: &str, path: &str) -> String {
    format!("git:{NAMED}@{}:{path}", commit.repeat(20))
}

fn captured(place: &Place, body: &str, source: &str, refs: &[&str]) -> String {
    let args = ["--source", source, "--for", "human", "--as", ADMIN];
    let input = json!({"body": body, "refs": refs}).to_string();
    let done = place.with(&[]).ok("capture", &args, Some(&input));
    done["data"]["items"][0]["ref"].as_str().unwrap().into()
}

fn linked(place: &Place, to: &str) -> Vec<String> {
    let args = [&["links", to][..], &HUMAN, &["--json"]].concat();
    let done = place.with(&[]).reply("links", &args, None);
    let all = done["data"]["results"][0]["items"].as_array();
    let all = all.unwrap_or_else(|| panic!("{done}")).iter();
    all.map(|own| own["ref"].as_str().unwrap().into()).collect()
}

fn registered(place: &Place) {
    configure(place, "");
    let files = [file("docs/a.md", "# 題\n\n話\n")];
    commit(place, "元", "main", "", &files);
    let input = with(new("元", &place.path("元")), json!({"repo_id": NAMED}));
    let own = place.with(&[]);
    own.ok("collection add", &HUMAN, Some(&input.to_string()));
}

/// KBP-21。登録していないリポジトリの名前は、発端でも、挙げただけの参照でも消える。初めのコミットの番号は、文字にしない
#[test]
fn kbp_21_an_unregistered_repository_name_is_erased() {
    let place = Place::new();
    world::connected(&place);
    let source = named("ab", "docs/a.md");
    let whole = source.replace(":docs/a.md", "");
    let made = captured(&place, "ふつうの話", &source, &[&whole]);
    let root = format!("git:{}@{}:a.md", "0123456789".repeat(4), "ab".repeat(20));
    let kept = captured(&place, "番号の話", &root, &[]);
    back_up(&place);
    let other = named("cd", "docs/a.md");
    assert_eq!(linked(&place, &source), [&*made]);
    assert_eq!(linked(&place, &other), [&*made]);
    assert!(linked(&place, &named("cd", "docs/b.md")).is_empty());

    let data = erased(&place, NAMED);
    assert!(refs(&data).contains(&(&made, "reference")), "{data}");
    assert_eq!(left(&place.dir, NAMED), Vec::<String>::new());
    assert_eq!(linked(&place, &root), [kept]);
}

/// KBP-21。登録したIDは、消せないので知らせるが、消す操作が残す返事、変化、控えの後の記録には書かない。前に書いた発端は、登録した
/// 後も引ける
#[test]
fn kbp_21_a_registered_name_is_not_written_again() {
    let place = Place::new();
    world::connected(&place);
    let (source, body) = (named("ab", "docs/a.md"), format!("{NAMED}の話"));
    let before = captured(&place, "先の話", &source, &[]);
    registered(&place);
    assert_eq!(linked(&place, &named("cd", "docs/a.md")), [before]);
    captured(&place, &body, &source, &[]);
    let done = words(&place, &["--reason", "貼り間違えた"], NAMED);
    assert_eq!(
        (&done["data"]["erased"], &done["data"]["pending"]),
        (&json!(true), &json!(false)),
        "{done}"
    );
    assert!(
        done["warnings"].to_string().contains("文章でない所"),
        "{done}"
    );
    let shown = outside(&done["data"], "source").join(" ");
    assert!(
        shown.contains("［消去］@") && !shown.contains(NAMED),
        "{shown}"
    );
    let noted = fs::read_to_string(place.db().with_file_name("backups").join("after.jsonl"));
    assert!(!noted.unwrap().contains(NAMED));
    let conn = rusqlite::Connection::open(place.db()).unwrap();
    let sql = "SELECT count(*) FROM operations JOIN events USING (op_id)
               WHERE name = 'redact' AND (instr(reply, ?1) OR instr(events.source, ?1))";
    let left: i64 = conn.query_row(sql, [NAMED], |row| row.get(0)).unwrap();
    assert_eq!(left, 0);
    // 送り直しにも、同じものを返し、変化も読める
    let op = done["op"].as_str().unwrap();
    let again = words(&place, &["--reason", "貼り間違えた", "--op", op], NAMED);
    assert_eq!(again["data"]["found"], done["data"]["found"]);
    place.with(&[]).ok("changes", &HUMAN, None);
}

/// KBP-21。消す操作の発端に、消す文字列があれば、何も残さずに断る
#[test]
fn kbp_21_the_source_of_a_redaction_does_not_hold_the_words() {
    let place = Place::new();
    world::connected(&place);
    for body in ["ない話", SECRET] {
        capture(&place, body);
        let secret = "はじまり鍵77";
        let source = named("ab", &format!("docs/{secret}.md"));
        let args = ["--reason", "貼り間違えた", "--source", &source];
        let done = words(&place, &args, secret);
        assert_eq!(done["error"]["code"], "invalid_input", "{done}");
        assert!(!done.to_string().contains(secret), "{done}");
        assert_eq!(left(&place.dir, secret), Vec::<String>::new());
    }
}

// ---- 索引で当たった場所 ----

/// WMHの文書を、索引に入れる
fn in_wmh(place: &Place, at: &str, secret: &str) {
    let name = format!("{DOC}@2");
    world::indexed(place, &[[&name, at, "題", "要点", secret]]);
}

/// 引用していないGitの文書とWMHの文書にある文字列。`id` はリポジトリの名前
fn documented(place: &Place, id: &str, path: &str, secret: &str) {
    world::connected(place);
    configure(place, "lock_wait_seconds = 1\n");
    let body = format!("# 題\n\n{secret}\n");
    commit(place, "写真", "main", "", &[file(path, &body)]);
    let input = with(new("写真", &place.path("写真")), json!({"repo_id": id}));
    let own = place.with(&[]);
    own.ok("collection add", &HUMAN, Some(&input.to_string()));
    own.ok("sync", &["写真", "--as", ADMIN, "--for", "human"], None);
    world::read_from_peer(place, DOC, None);
    in_wmh(place, "2030-04-01T09:00:00.000Z", secret);
}

/// 同じ操作IDで消す。返事の `data`
fn sent(place: &Place, secret: &str) -> Value {
    sent_from(place, &[], secret)
}

fn sent_from(place: &Place, more: &[&str], secret: &str) -> Value {
    let op = "01QAP87FN0Q6P07CZBS9Y0ENJE";
    let args = [&["--reason", "貼り間違えた", "--op", op], more].concat();
    let done = words(place, &args, secret);
    assert_eq!(done["ok"], true, "{done}");
    done["data"].clone()
}

fn originals(own: &Value) -> Vec<Value> {
    let all = own["outside"].as_array().unwrap().iter();
    all.filter(|own| own["kind"] == "original")
        .cloned()
        .collect()
}

/// KBP-21。索引で当たった場所は、消すと索引からなくなるが、送り直しにも返す。本文に当たるものがなくても同じ。索引を作り直しても、
/// 同じ場所は、新しい日時の1件
#[test]
fn kbp_21_places_found_only_in_the_index_are_shown_on_resend() {
    let place = Place::new();
    documented(&place, "photo", "docs/a.md", SECRET);
    let first = sent(&place, SECRET);
    assert_eq!(
        (&first["found"], &first["erased"]),
        (&json!([]), &json!(false))
    );
    assert_eq!(originals(&first).len(), 2, "{first}");
    assert_eq!(originals(&sent(&place, SECRET)), originals(&first));
    let sync = [&["写真"][..], &HUMAN].concat();
    place.with(&[]).ok("sync", &sync, None);
    in_wmh(&place, "2030-04-05T09:00:00.000Z", SECRET);
    let again = sent(&place, SECRET);
    assert_eq!(outside(&again, "original"), outside(&first, "original"));
    assert!(
        again["outside"].to_string().contains("2030-04-05"),
        "{again}"
    );
}

/// 場所のうち、Gitのもの
fn in_git(own: &Value) -> Vec<&str> {
    let all = outside(own, "original").into_iter();
    all.filter(|own| own.starts_with("git:")).collect()
}

fn noted(place: &Place) -> String {
    let backups = place.db().with_file_name("backups");
    fs::read_to_string(backups.join("after.jsonl")).unwrap()
}

/// DBのファイル
fn files(place: &Place) -> [String; 3] {
    ["", "-wal", "-shm"].map(|end| format!("{}{end}", place.db().display()))
}

/// 控えを作り、そこから戻す引数を返す
fn made(place: &Place) -> Vec<String> {
    let made = place.with(&[]).ok("backup create", &["--as", ADMIN], None);
    let id = made["data"]["backup"]["id"].as_str().unwrap();
    ["--as", ADMIN, "--backup", id].map(String::from).into()
}

fn restored(place: &Place, from: &[String]) {
    let from: Vec<&str> = from.iter().map(|own| &**own).collect();
    place.with(&[]).ok("backup restore", &from, None);
}

/// KBP-21。`pending` の続きでも、控えから戻した後でも、同じ場所を返す。DBを失って戻した後は、Gitの場所はコミットまでになる。索引でまた
/// 当たれば、パスのある方だけを返す
#[test]
fn kbp_21_places_found_in_the_index_survive_pending_and_restore() {
    let place = Place::new();
    documented(&place, "photo", "docs/a.md", SECRET);
    capture(&place, SECRET);
    let restore = made(&place);
    let held = rusqlite::Connection::open(place.db()).unwrap();
    held.execute_batch("BEGIN; SELECT * FROM texts;").unwrap();
    let first = sent(&place, SECRET);
    assert_eq!(originals(&first).len(), 2, "{first}");
    let next = sent(&place, SECRET);
    assert_eq!(
        (&first["pending"], &next["pending"]),
        (&json!(true), &json!(true))
    );
    assert_eq!(originals(&next), originals(&first));
    drop(held);
    let done = sent(&place, SECRET);
    assert_eq!(done["pending"], false, "{done}");
    assert_eq!(originals(&done), originals(&first));

    restored(&place, &restore);
    assert_eq!(originals(&sent(&place, SECRET)), originals(&first));
    for own in files(&place) {
        let _ = fs::remove_file(own);
    }
    restored(&place, &restore);
    let rough = sent(&place, SECRET);
    let whole = in_git(&first)[0];
    assert!(whole.ends_with(":docs/a.md"), "{first}");
    assert_eq!(in_git(&rough), [whole.replace(":docs/a.md", "")]);
    let wmh = |own: &Value| outside(own, "original").concat().contains(DOC);
    assert!(wmh(&rough) && wmh(&first), "{rough}");
    let sync = [&["写真"][..], &HUMAN].concat();
    place.with(&[]).ok("sync", &sync, None);
    assert_eq!(in_git(&sent(&place, SECRET)), [whole]);
}

/// KBP-21。前の消去が残した場所に入っている、別の文字列も、後の消去で見つかり、どのファイルからも消える。控えの後の記録には、初めから
/// 書かない。前の消去の送り直しには、伏せた場所を返す
#[test]
fn kbp_21_words_in_a_place_left_by_an_erasure_are_erased_later() {
    const PLAN: &str = "架空の企画名";
    let place = Place::new();
    let root = place.root_of("LOCALAPPDATA");
    documented(&place, "photo", &format!("docs/{PLAN}/a.md"), SECRET);
    capture(&place, "ふつうの話");
    let early = made(&place);
    let first = sent_from(&place, &["--source", TALK], SECRET);
    let shown = in_git(&first)[0].to_owned();
    let hidden = shown.split_once(":docs/").unwrap().0.to_owned() + ":docs/［消去］/a.md";
    assert!(spellings(PLAN).iter().any(|own| shown.contains(own)));
    assert_eq!(originals(&sent(&place, SECRET)), originals(&first));
    assert!(!left(&root, PLAN).is_empty(), "道具が見つけられるか");
    let clean = |own: String| spellings(PLAN).iter().all(|word| !own.contains(word));
    assert!(clean(noted(&place)));
    let conn = rusqlite::Connection::open(place.db()).unwrap();
    let sql = "SELECT group_concat(reply) FROM operations";
    assert!(clean(conn.query_row(sql, [], |row| row.get(0)).unwrap()));
    drop(conn);
    let late = made(&place);
    let old = files(&place).map(|own| (fs::read(&own).ok(), own));

    // 一覧の形は、発端の中の文字と同じ
    let one = json!([{"ref": hidden, "field": "reference", "count": 1}]);
    let look = words(&place, &["--dry-run"], PLAN);
    assert_eq!(look["data"]["found"], one);
    assert_eq!(erased(&place, PLAN)["found"], one);
    assert_eq!(left(&root, PLAN), Vec::<String>::new());
    assert_eq!(in_git(&sent(&place, SECRET)), [&*hidden]);

    // どの控えから戻しても、DBが消す前の写しに替わっていても、戻らない
    for from in [&late, &early] {
        restored(&place, from);
        assert_eq!(in_git(&sent(&place, SECRET)), [&*hidden]);
        assert_eq!(left(&root, PLAN), Vec::<String>::new());
    }
    for (bytes, name) in &old {
        let _ = fs::remove_file(name);
        bytes.iter().for_each(|own| fs::write(name, own).unwrap());
    }
    restored(&place, &early);
    capture(&place, "次の変更");
    assert_eq!(left(&root, PLAN), Vec::<String>::new());
    let rough = hidden.replace(":docs/［消去］/a.md", "");
    assert_eq!(in_git(&sent(&place, SECRET)), [rough]);
}

/// KBP-21。場所の名前に当たる部分は、伏せて残す。返事にも、操作の記録にも、控えの後の記録にも、控えにも書かない
#[test]
fn kbp_21_a_place_holding_the_words_is_kept_masked() {
    const WORD: &str = "架空の企画名";
    let place = Place::new();
    documented(&place, "photo", &format!("docs/{WORD}.md"), WORD);
    let first = sent(&place, WORD);
    back_up(&place);
    let again = sent(&place, WORD);
    assert!(
        first["outside"].to_string().contains(":docs/［消去］.md"),
        "{first}"
    );
    assert_eq!(originals(&again), originals(&first));
    assert!(!format!("{first}{again}").contains(WORD));
    let root = place.root_of("LOCALAPPDATA");
    assert_eq!(left(&root, WORD), Vec::<String>::new());

    // 登録したリポジトリの名前に当たるとき。登録は消せないので、DBと控えには残る
    let place = Place::new();
    documented(&place, NAMED, "docs/a.md", NAMED);
    let first = sent(&place, NAMED);
    assert!(
        first["outside"].to_string().contains("git:［消去］@"),
        "{first}"
    );
    assert_eq!(originals(&sent(&place, NAMED)), originals(&first));
    let noted = fs::read_to_string(place.db().with_file_name("backups").join("after.jsonl"));
    assert!(!noted.unwrap().contains(NAMED));
    let conn = rusqlite::Connection::open(place.db()).unwrap();
    let sql = "SELECT count(*) FROM operations WHERE instr(reply, ?1)";
    let left: i64 = conn.query_row(sql, [NAMED], |row| row.get(0)).unwrap();
    assert_eq!(left, 0);
}
