//! Markdownを節に分ける規則。見出し、囲み、範囲、題と要点、でたらめな文書。

use std::fmt::Write;
use std::time::{Duration, Instant};

use kbp_rules::markdown::*;
use proptest::prelude::*;

/// 節ごとの「深さ:見出し@行の範囲」。`#sec=` で開く範囲の終わりが違えば「/終わり」を足す
fn told(text: &str) -> String {
    let mut out = String::new();
    if let Some(own) = Document::parse(text).front {
        write!(out, "設定@{}-{} ", own.lines.0, own.lines.1).unwrap();
    }
    for own in Document::parse(text).sections {
        let (from, to) = own.own.lines;
        match own.heading {
            Some(own) => write!(out, "{}:{}@{from}-{to}", own.depth, own.text).unwrap(),
            None => write!(out, "文@{from}-{to}").unwrap(),
        }
        if own.whole != own.own {
            write!(out, "/{}", own.whole.lines.1).unwrap();
        }
        out.push(' ');
    }
    out.trim_end().into()
}

#[test]
fn headings_divide_a_document() {
    #[rustfmt::skip]
    let cases = [
        ("", ""),
        ("\n", "文@1-1"),
        ("文\n続き", "文@1-2"),
        ("# 甲", "1:甲@1-1"),
        ("# 甲\n## 乙\n", "1:甲@1-1/2 2:乙@2-2"),
        ("前\n# 甲\n文\n## 乙\n### 丙\n## 丁\n# 戊\n",
         "文@1-1 1:甲@2-3/6 2:乙@4-4/5 3:丙@5-5 2:丁@6-6 1:戊@7-7"),
        // 深さが飛ぶ、浅くなる
        ("### 甲\n# 乙\n#### 丙\n## 丁\n", "3:甲@1-1 1:乙@2-2/4 4:丙@3-3 2:丁@4-4"),
        // 見出しの書き方
        ("   # 甲\n    # 乙\n\t# 丙\n#丁\n####### 戊\n\\# 己", "1:甲@1-6"),
        ("#\n##\t甲 \t\n###   \n", "1:@1-1/3 2:甲@2-2/3 3:@3-3"),
        ("# 甲 ##\n# C#\n# 乙 # #\n## ##\n", "1:甲@1-1 1:C#@2-2 1:乙 #@3-3/4 2:@4-4"),
        ("# **甲** `乙` [丙](丁)\n# 🎉 絵 👩‍👩‍👧\n", "1:**甲** `乙` [丙](丁)@1-1 1:🎉 絵 👩‍👩‍👧@2-2"),
        ("甲\n===\n乙\n---\n", "文@1-4"),
        ("> # 甲\n- # 乙\n", "文@1-2"),
        // 行の終わり
        ("# 甲\r\n文\r\n# 乙\n文\r# 丙\r\n", "1:甲@1-2 1:乙@3-4"),
        // コードの囲み
        ("```\n# 甲\n```\n# 乙", "文@1-3 1:乙@4-4"),
        ("```sh\n# 甲\n``` 終\n``\n# 乙\n````  \n# 丙", "文@1-6 1:丙@7-7"),
        ("~~~ `\n```\n# 甲\n~~~\n# 乙", "文@1-4 1:乙@5-5"),
        ("```\n~~~\n# 甲\n", "文@1-3"),
        ("# 甲\n````\n```\n# 乙\n```\n", "1:甲@1-5"),
        ("```一``` 二\n# 甲", "文@1-1 1:甲@2-2"),
        // 箇条書きの中の囲み
        ("- ```\n  # 甲\n  ```\n# 乙", "文@1-3 1:乙@4-4"),
        ("1. 一\n     ~~~\n# 甲\n     ~~~\n# 乙", "文@1-4 1:乙@5-5"),
        ("```md\n- 一\n    ```sh\n    ```\n# 甲\n```\n# 乙", "文@1-6 1:乙@7-7"),
        // コメント
        ("<!-- 一\n# 甲\n--> # 乙\n# 丙", "文@1-3 1:丙@4-4"),
        ("<!-- 一 -->\n# 甲\n  <!--\n# 乙", "文@1-1 1:甲@2-4"),
        ("`<!--` から\n# 甲\n文 <!-- 一\n# 乙", "文@1-1 1:甲@2-3 1:乙@4-4"),
        ("<!--\n```\n-->\n# 甲", "文@1-3 1:甲@4-4"),
        // 設定の部分
        ("---\n# 甲\n---\n# 乙", "設定@1-3 1:乙@4-4"),
        ("--- \r\n一: 二\r\n...\r\n文\n---\n# 乙", "設定@1-3 文@4-5 1:乙@6-6"),
        ("---\n---", "設定@1-2"),
        ("---\n# 甲\n----", "文@1-1 1:甲@2-3"),
        ("\n---\n# 甲\n---\n", "文@1-2 1:甲@3-4"),
        ("\u{feff}---\n一: 二\n---\n# 甲", "設定@1-3 1:甲@4-4"),
        ("\u{feff}# 甲", "1:甲@1-1"),
        ("\u{feff}\u{feff}# 甲", "文@1-1"),
        ("\u{feff}", ""),
    ];
    for (text, expected) in cases {
        assert_eq!(told(text), expected, "{text:?}");
        check(text);
    }
}

#[test]
fn a_heading_opens_with_what_is_under_it() {
    let text = "\u{feff}前\n# 甲\r\n文\n## 同じ\n### 乙\n## 同じ\n# **丙**\n";
    let own = Document::parse(text);
    let open = |name: &str| -> Vec<_> {
        let all = own.named(name).into_iter();
        all.map(|own| (own.whole.lines, &text[own.whole.bytes.clone()]))
            .collect()
    };
    let one = "# 甲\r\n文\n## 同じ\n### 乙\n## 同じ\n";
    assert_eq!(open("甲"), [((2, 6), one)]);
    let two = [((4, 5), "## 同じ\n### 乙\n"), ((6, 6), "## 同じ\n")];
    assert_eq!(open("同じ"), two);
    assert_eq!(open("**丙**"), [((7, 7), "# **丙**\n")]);
    for none in ["丙", "", "前", "# 甲", "甲 "] {
        assert_eq!(open(none), [], "{none}");
    }
}

#[test]
fn the_title_and_the_summary_come_from_the_beginning() {
    let long = "字".repeat(300);
    let (cut, long) = (&long[..240 * 3], format!("# 題\n{long}"));
    #[rustfmt::skip]
    let cases = [
        ("", None, ""),
        ("# 題", Some("題"), ""),
        ("前\n# 題\n\n一行目 \n  二行目\r\n\n次の段落", Some("題"), "一行目 二行目"),
        ("# 題\n## 次\n文", Some("題"), ""),
        ("一\n二\n\n三", None, "一 二"),
        (&long, Some("題"), cut),
        // 設定の部分の題は、見出しがないときだけ
        ("---\ntitle: 設定 # 注\n---\n文", Some("設定"), "文"),
        ("---\ntitle: 設定\n---\n# 題\n文", Some("題"), "文"),
        ("---\ntitle: 設定\n---\n#\n文", Some("設定"), "文"),
        ("---\n x: 1\ntitle: \"a \\\"b\\\" \\\\ \\n # c\" # 注\n...\n", Some("a \"b\" \\ \\n # c"), ""),
        ("---\ntitle: 'it''s'\n---\n", Some("it's"), ""),
        ("---\ntitle: C#\n---\n", Some("C#"), ""),
        ("---\ntitle: |\n  複数\n---\n", None, ""),
        ("---\ntitle:\ntitle: 二つ目\n---\n", None, ""),
        ("---\ntitle: ''\nsubtitle: 副\n---\n", None, ""),
        // 段落とみなさないもの
        ("# 題\n- 一\n続き\n\n  続き\n\n文", Some("題"), "文"),
        ("# 題\n1. 一\n2) 二\n\n文", Some("題"), "文"),
        ("# 題\n> 引用\n続き\n\n文", Some("題"), "文"),
        ("# 題\n| 一 | 二 |\n|---|---|\n| 三 | 四 |\n\n文", Some("題"), "文"),
        ("# 題\n一 | 二\n:--|--:\n三 | 四\n\n文 | 文", Some("題"), "文 | 文"),
        ("# 題\n```\nコード\n```\n文", Some("題"), "文"),
        ("# 題\n\n    コード\n\n文", Some("題"), "文"),
        ("# 題\n![図](a_(b).png) [![印](c)](d)\n![図][番号]\n文", Some("題"), "文"),
        ("# 題\n<p align=\"center\">\n<img\n  src=\"a\">\n</p>\n<!-- 注\n注 -->\n文", Some("題"), "文"),
        ("# 題\n---\n***\n* * *\n文\n===\n文", Some("題"), "文"),
        // 段落とみなすもの
        ("# 題\n![図](a) の説明\n- 一", Some("題"), "![図](a) の説明"),
        ("# 題\n<https://example.invalid> を見る\n```\n```\n文", Some("題"), "<https://example.invalid> を見る"),
        ("# 題\n**太字** と `<b>`\n    続き\n> 引用", Some("題"), "**太字** と `<b>` 続き"),
        ("# 題\n-5度\n<!-- 注 -->\n文", Some("題"), "-5度"),
    ];
    for (text, title, summary) in cases {
        let own = Document::parse(text);
        assert_eq!(own.title.as_deref(), title, "{text:?}");
        assert_eq!(own.summary, summary, "{text:?}");
    }
}

/// 節をつなぐと元に戻る。範囲は重ならず、欠けない。目次の文字で、その節を選べる
fn check(text: &str) {
    let own = Document::parse(text);
    let (mut line, mut at) = (1, if text.starts_with('\u{feff}') { 3 } else { 0 });
    let all = own
        .front
        .iter()
        .chain(own.sections.iter().map(|own| &own.own));
    let mut joined = text[..at].to_owned();
    for own in all {
        let part = &text[own.bytes.clone()];
        assert_eq!((own.lines.0, own.bytes.start), (line, at), "{text:?}");
        let ends = part.matches('\n').count() + usize::from(!part.ends_with('\n'));
        assert_eq!(own.lines.1 + 1 - own.lines.0, ends as u64, "{text:?}");
        assert!(!part.is_empty());
        (line, at) = (own.lines.1 + 1, own.bytes.end);
        joined.push_str(part);
    }
    assert_eq!(joined, text);
    for (at, one) in own.sections.iter().enumerate() {
        let Some(head) = one.heading else {
            assert_eq!((at, &one.whole), (0, &one.own));
            continue;
        };
        let first = text[one.own.bytes.clone()].lines().next().unwrap();
        assert!(first.trim_start().starts_with('#') && first.contains(head.text));
        let same = own.named(head.text);
        assert!(same.contains(&one));
        assert!(
            same.iter()
                .all(|own| own.heading.unwrap().text == head.text)
        );
        // 同じ深さか浅い、次の見出しの前まで
        let mut next = own.sections[at + 1..].iter();
        let next = next.find(|own| own.heading.unwrap().depth <= head.depth);
        let end = next.map_or((line - 1, text.len()), |own| {
            (own.own.lines.0 - 1, own.own.bytes.start)
        });
        assert_eq!((one.whole.lines.1, one.whole.bytes.end), end, "{text:?}");
        assert_eq!(one.whole.bytes.start, one.own.bytes.start);
    }
    assert!(own.summary.chars().count() <= 240 && !own.summary.contains('\n'));
    assert!(own.title.is_none_or(|own| !own.is_empty()));
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::with_cases(500) })]

    #[test]
    fn any_document_is_divided_without_a_gap(parts in prop::collection::vec(prop_oneof![
        prop::sample::select(vec![
            "\n", "\r\n", "\r", "\u{feff}", "#", "# ", "## 甲", " ", "    ", "\t", "```", "````", "~~~", "`", "~",
            "<!--", "-->", "---\n", "...\n", "title: ", "\"", "'", "\\", "- ", "12. ", "> ", "| 一 |", "|-|",
            "![", "[", "]", "(", ")", "<p", ">", "=", "* ", "甲", "🎉", "\u{3000}", "\0", "\u{2028}",
        ]).prop_map(String::from),
        any::<String>(),
    ], 0..40)) {
        check(&parts.concat());
    }
}

/// 大きさの2乗の時間がかかる形があれば、終わらない
#[test]
fn a_large_document_ends_soon() {
    let size = 1 << 16;
    for part in [
        "#",
        "# ",
        "[",
        "![",
        "![](",
        "[![",
        "`",
        "```\n",
        "~~~a\n",
        "- ",
        "1. ",
        "<!--\n",
        "<p\n",
        "|",
        "> ",
        "\t",
        "\n",
        "字",
        "#### 甲\n### 甲\n## 甲\n",
        "# 甲\n",
        "![](a) ",
        "# 甲 #",
    ] {
        for head in ["", "---\ntitle: \""] {
            let text = format!("{head}{}", part.repeat(size / part.len()));
            let start = Instant::now();
            let own = Document::parse(&text);
            let took = start.elapsed();
            let end = own.sections.last().map(|own| own.own.bytes.end);
            assert!(end.is_none_or(|end| end == text.len()));
            assert!(took < Duration::from_secs(5), "{part:?} {took:?}");
        }
    }
}
