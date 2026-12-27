//! 写しの形の読み方と調べ方。読み方は、参照用の `archive/archive_format.py` と同じにする（KBP-26）。

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use kbp_rules::archive::{
    Listed, Section, Sections, bodies_by_line, check, check_manifest, opening, read, records_at,
    safe_path, sections,
};
use serde_json::{Value, json};

/// 決まった順の乱数
struct Dice(u64);

impl Dice {
    fn roll(&mut self, most: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % most as u64).unwrap()
    }

    fn pick<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.roll(all.len())]
    }

    fn joined(&mut self, all: &[&str], most: usize, by: &str) -> String {
        let count = self.roll(most);
        let picked: Vec<_> = (0..count).map(|_| self.pick(all)).collect();
        picked.join(by)
    }
}

/// 紛らわしい行。印、印に似た行、囲み、見出し、空の行、改行の違い
const LINES: [&str; 22] = [
    "",
    "",
    "本文の行",
    "---",
    "```",
    "# 見出し",
    "<!-- ad seq=1 from=user at=x -->",
    "<!-- wp id=g-0 kind=goal state=closed at=x -->",
    "\\<!-- ad seq=2 from=user at=x -->",
    "\\\\<!-- wp id=g-1 -->",
    "<!-- ad -->",
    "<!-- ad seq=1 --> 後ろ",
    "<!-- ad seq=1  from=user -->",
    "<!-- ad Seq=1 -->",
    "<!-- ad seq=a=b -->",
    "<!-- ad seq=%E3%81%82%zz%E3 -->",
    "<!-- ad seq=1\u{1c}2 -->",
    "<!-- ad seq=　 -->",
    "CR\r",
    "\r\nCRLF\r\n",
    "title: 続き",
    "\t",
];
const HEADS: [&str; 10] = [
    "archive: ad-thread",
    "old: \"ad:thread/a\"",
    "title: \"題\\n二行 \\u3042\"",
    "title: \"閉じていない",
    "title: \"後ろ\" x",
    "値のない行",
    "a: b: c",
    "<!-- ad seq=9 -->",
    "",
    "title: 同じ鍵",
];

fn written(dice: &mut Dice) -> Value {
    let title = dice.pick(&["題", "題: 続き", "\"引用\"", "#1", " 前の空白", "[x]"]);
    let head = json!({"archive": "ad-thread", "old": "ad:thread/0a1b", "title": title});
    let records: Vec<_> = (0..dice.roll(5))
        .map(|at| {
            let peer = dice.pick(&["ad:thread/x", "空白 と=と%", "日本", "a\nb"]);
            let fields = json!({"seq": at, "from": "user", "at": "t", "peer": peer});
            json!([fields, dice.joined(&LINES, 6, "\n")])
        })
        .collect();
    json!({"head": head, "records": records})
}

/// 書く部品を通さない、行の寄せ集め
fn raw(dice: &mut Dice) -> Value {
    let head = dice.joined(&HEADS, 4, "\n");
    let body = dice.joined(&LINES, 12, "\n");
    let open = dice.pick(&["---\n", "---\n", "---\n", "--\n", ""]);
    let close = dice.pick(&["\n---\n", "\n---\n", "\n---\n", "\n"]);
    let end = dice.pick(&["", "\n", "\n\n", "\n\nx"]);
    json!({"text": format!("{open}{head}{close}{body}{end}")})
}

fn unquote(own: &str) -> Option<String> {
    serde_json::from_str(own).ok()
}

fn ours(text: &str) -> (Value, Value) {
    let Ok(own) = read(text, &unquote) else {
        return (Value::Null, Value::Null);
    };
    let records = own.records.iter().map(|own| {
        let mut fields = serde_json::to_value(&own.fields).unwrap();
        fields["product"] = own.product.into();
        json!([fields, own.body(), own.start, own.end])
    });
    (json!(own.head), records.collect::<Vec<_>>().into())
}

/// `tools/check.py` からは、それを動かしているPythonを使う
#[test]
fn kbp_26_copies_are_read_as_the_reference_reads_them() {
    let mut dice = Dice(7);
    let given: Vec<Value> = (0..3000)
        .map(|at| match at % 2 {
            0 => written(&mut dice),
            _ => raw(&mut dice),
        })
        .collect();
    let asked: String = given.iter().map(|own| format!("{own}\n")).collect();
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let python = std::env::var_os("PYTHON");
    let python = python.unwrap_or(if cfg!(windows) { "python" } else { "python3" }.into());
    let mut child = Command::new(python)
        .args(["-I", "-B"])
        .arg(here.join("tests/archive.py"))
        .arg(here.join("../../archive"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("Python が要る");
    let mut to = child.stdin.take().unwrap();
    let sent = std::thread::spawn(move || to.write_all(asked.as_bytes()));
    let out = child.wait_with_output().unwrap();
    sent.join().unwrap().unwrap();
    let (mut readable, mut records) = (0, 0);
    let out = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.lines().count(), 3000);
    for (line, given) in out.lines().zip(&given) {
        let theirs: Value = serde_json::from_str(line).unwrap();
        let text = theirs["text"].as_str().unwrap();
        let (head, found) = ours(text);
        assert_eq!(head, theirs["head"], "{text:?}");
        assert_eq!(found, theirs["records"], "{text:?}");
        if given["head"].is_object() {
            same_as_written(given, &head, &found);
        }
        readable += usize::from(!head.is_null());
        records += found.as_array().map_or(0, Vec::len);
    }
    // 読めないものばかりでは、確かめたことにならない
    assert!(readable > 1800 && records > 3000, "{readable} {records}");
}

/// 書いた発言が、読み戻しても同じ。改行は、LFにそろう
fn same_as_written(given: &Value, head: &Value, found: &Value) {
    assert_eq!(head["title"], given["head"]["title"], "{given}");
    let lf = |own: &Value| {
        own.as_str()
            .unwrap()
            .replace("\r\n", "\n")
            .replace('\r', "\n")
    };
    let wrote = given["records"].as_array().unwrap().iter();
    let wrote: Vec<_> = wrote
        .map(|own| (own[0]["peer"].clone(), lf(&own[1])))
        .collect();
    let back = found.as_array().unwrap().iter();
    let back: Vec<_> = back
        .map(|own| (own[0]["peer"].clone(), lf(&own[1])))
        .collect();
    assert_eq!(back, wrote, "{given}");
}

fn listed(file: &str, old: &str, records: u64, text: &str) -> Listed {
    Listed {
        file: file.into(),
        archive: file.split('/').next().unwrap().into(),
        old: old.into(),
        records,
        bytes: text.len() as u64,
        sha256: "s".into(),
    }
}

#[test]
fn only_names_inside_the_copy_folder_are_taken() {
    let good = ["ad-thread/0a1b.md", "wp-goal/g-01_2.md"];
    assert!(good.iter().all(|own| safe_path(own)));
    let bad = [
        "../ad-thread/a.md",
        "ad-thread/../a.md",
        "ad-thread/..md",
        "/ad-thread/a.md",
        "C:/ad-thread/a.md",
        "ad-thread\\a.md",
        "ad-thread/a/b.md",
        "other/a.md",
        "ad-thread/a.txt",
        "ad-thread/.md",
        "ad-thread/a .md",
        "ad-thread/NUL.md",
        "ad-thread/com1.md",
    ];
    assert_eq!(bad.iter().find(|own| safe_path(own)), None);
    // 大文字と小文字だけが違う名前は、同じファイルになる
    let all = [
        listed(good[0], "一", 0, ""),
        listed("ad-thread/0A1B.md", "二", 0, ""),
    ];
    assert_eq!(check_manifest(&all).len(), 1);
}

/// 囲みと印の間の文、終わりの改行の後の文は、どの記録にも入らないので、断る。要点は、なければ題
#[test]
fn nothing_outside_the_records_is_taken() {
    let head = "---\narchive: ad-thread\nold: \"ad:thread/a\"\ntitle: 題\n---\n";
    let record = "<!-- ad seq=1 from=user at=2030-04-01T09:00:00.000Z -->\n\n\n";
    let checked = |text: &str, records| {
        let own = listed("ad-thread/a.md", "ad:thread/a", records, text);
        check(&own, text.as_bytes(), "s", &unquote, false).map(|own| own.summary)
    };
    assert_eq!(checked(&format!("{head}{record}"), 1), Ok("題".into()));
    assert_eq!(checked(head, 0), Ok("題".into()));
    for text in [
        format!("{head}外の文\n{record}"),
        format!("{head}{record}外の文"),
        format!("{head}外の文\n"),
    ] {
        let records = u64::from(text.contains("<!--"));
        assert!(checked(&text, records).is_err(), "{text}");
    }
}

/// 記録が1万件で、16MBに近く、鍵の始まりに似た字の並ぶ長い行があるファイル。照合値の計算は、呼ぶ側のもの
#[test]
fn ten_thousand_records_near_the_limit_are_checked_in_time() {
    let mut text = String::from("---\narchive: ad-thread\nold: \"ad:thread/a\"\ntitle: 題\n---\n");
    let line = "架空の本文の行。".repeat(20);
    let mark = |at| format!("<!-- ad seq={at} from=user at=2030-04-01T09:00:00.000Z -->\n");
    for at in 0..10_000 {
        text += &format!("{}{line}\n{line}\n\n", mark(at));
    }
    text += &mark(10_000);
    // 前に英字があるので鍵ではないが、始まりは何度も現れる
    text += &"ask-ant-".repeat((16_000_000 - text.len()) / 8);
    text += "\n\n";
    let own = listed("ad-thread/a.md", "ad:thread/a", 10_001, &text);
    let found = check(&own, text.as_bytes(), "s", &unquote, false);
    assert_eq!(found.map(|own| own.listed.records), Ok(10_001));
}

fn unquoted(own: &str) -> Option<String> {
    serde_json::from_str(own).ok()
}

fn sampled(name: &str) -> Sections {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../archive/sample");
    let text = std::fs::read_to_string(path.join(name)).unwrap();
    sections(&text, &unquoted).unwrap()
}

fn keys(own: &Section) -> String {
    let all: Vec<&str> = own.marks.iter().map(|own| &*own.key).collect();
    all.join(" ")
}

/// 会話は、利用者の発言か回答から次の前まで、作業の記録は、記録ごと。行は、ファイルの行
#[test]
fn sections_follow_the_users_words_and_the_records() {
    let talk = sampled("ad-thread/0a1b2c3d4e5f.md");
    let shape = |own: &Sections| {
        let all = own.all.iter();
        all.map(|own| (own.lines, keys(own))).collect::<Vec<_>>()
    };
    let want = [
        ((8, 31), "11762 11765 11771 11780".into()),
        ((32, 41), "11781 11790 11791".into()),
    ];
    assert_eq!(shape(&talk), want);
    assert_eq!(talk.last_at.0, 1_901_264_940_000);
    let first = &talk.all[0];
    assert!(
        first
            .text
            .starts_with("［利用者］日付は、ファイルの更新日でよいですか。\n［担当］## 結論\n")
    );
    // 印に似た行の前の `\` は外し、呼び名は本文に含めない
    assert!(
        first
            .text
            .contains("［担当］<!-- ad seq=1 from=user at=x -->\n\\<!-- wp id=g-0 -->\n")
    );
    assert!(
        first
            .bodies
            .starts_with("日付は、ファイルの更新日でよいですか。\n## 結論\n")
    );
    assert_eq!(
        talk.all[1].text,
        "［回答］2\n［ほかの会話］\n［担当］CRLFの\n改行も、そろえる\n"
    );

    let goal = sampled("wp-goal/g-0123456789abcdef01234567.md");
    let labels = goal.all.iter().map(|own| own.text.split('］').next());
    let want = ["［目標", "［決定", "［決定", "［作業", "［実行"].map(Some);
    assert_eq!(labels.collect::<Vec<_>>(), want);
    assert_eq!(goal.all[0].lines, (8, 12));
}

/// 16KBを超えたら記録の切れ目で、1つの記録だけで超えれば行の切れ目で分ける。1行で超えるものは、分けない
#[test]
fn large_sections_are_split_between_records_and_then_between_lines() {
    let record = |seq: usize, from: &str, body: &str| {
        format!("<!-- ad seq={seq} from={from} at=2030-04-01T09:00:00.000Z -->\n{body}\n\n")
    };
    let head = "---\narchive: ad-thread\nold: a\ntitle: 題\n---\n";
    let six = "a".repeat(6000);
    let lines = vec!["b".repeat(999); 40].join("\n");
    let long = "c".repeat(20_000);
    let text = [
        head.into(),
        record(1, "assistant", &six),
        record(2, "assistant", &six),
        record(3, "assistant", &six),
        record(4, "user", &lines),
        record(5, "user", &long),
        record(6, "assistant", "終わり"),
    ]
    .concat();
    let all = sections(&text, &unquoted).unwrap().all;
    let got: Vec<_> = all.iter().map(|own| (keys(own), own.text.len())).collect();
    // 呼び名は12バイト（`［担当］`）か15バイト（`［利用者］`）
    let want = [
        ("1 2", 2 * 6013),
        ("3", 6013),
        ("4", 16 * 1000 + 15),
        ("", 16 * 1000),
        ("", 8 * 1000),
        ("5", 20_016),
        ("6", 22),
    ];
    let want = want.map(|own| (own.0.to_string(), own.1));
    assert_eq!(got, want);
    // 行は、すき間も重なりもなく続く
    assert_eq!(all[0].lines.0, 6);
    assert!(
        all.windows(2)
            .all(|own| own[0].lines.1 + 1 == own[1].lines.0)
    );
    assert_eq!(all.last().unwrap().lines.1 as usize, text.lines().count());
    let joined: String = all[2..5].iter().map(|own| &*own.text).collect();
    assert_eq!(joined, format!("［利用者］{lines}\n"));
}

/// 開くときは、行にかかる記録を丸ごと。引用は、行の番号を保った本文と照らす
#[test]
fn records_are_taken_whole_and_bodies_keep_their_line_numbers() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../archive/sample");
    let text = std::fs::read_to_string(path.join("ad-thread/0a1b2c3d4e5f.md")).unwrap();
    // 印の行だけを指しても、その記録を返す
    let (lines, shown) = records_at(&text, &unquoted, (8, 8)).unwrap();
    assert_eq!(lines, (8, 10));
    assert_eq!(shown, "［利用者］日付は、ファイルの更新日でよいですか。\n");
    let (lines, shown) = records_at(&text, &unquoted, (9, 11)).unwrap();
    assert!(lines.0 == 8 && lines.1 > 11 && shown.contains("［担当］## 結論\n"));
    assert_eq!(records_at(&text, &unquoted, (1, 7)), None);

    let bodies = bodies_by_line(&text, &unquoted).unwrap();
    let all: Vec<_> = bodies.lines().collect();
    assert_eq!(all.len(), text.lines().count());
    assert_eq!(all[..8], [""; 8]);
    assert_eq!(all[8], "日付は、ファイルの更新日でよいですか。");
    assert_eq!(all[19], "<!-- ad seq=1 from=user at=x -->");

    assert_eq!(opening("\n  日付は。更新日は？\n"), "日付は。");
    assert_eq!(opening(""), "（本文なし）");
    assert_eq!(opening(&"長".repeat(121)).chars().count(), 120);
}
