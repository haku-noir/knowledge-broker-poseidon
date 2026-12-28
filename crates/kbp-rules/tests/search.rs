//! 語で探す規則。分け方、当たった所の示し方、並べ方。

use kbp_rules::collection::Class;
use kbp_rules::ids::Time;
use kbp_rules::search::*;
use proptest::prelude::*;

/// 試験に要る分だけ、文字をそろえる
fn even(text: &str) -> String {
    let one = |own: char| match own {
        'Ａ'..='ｚ' => char::from_u32(u32::from(own) - 0xfee0).unwrap().to_string(),
        '㌔' => "キロ".into(),
        own => own.to_string(),
    };
    text.chars().map(one).collect::<String>().to_lowercase()
}

fn query(words: &[&str]) -> Query {
    let words = words.iter().map(|own| vec![(*own).into()]);
    Query::new(words.collect(), false)
}

fn at(words: &[&str], text: &str) -> Option<Hit> {
    hit(&query(words), &Part::all(text), 2000, &even)
}

#[test]
fn words_are_split_and_counted() {
    assert_eq!(
        split(" 甲　乙\t%_ "),
        Some(vec!["甲".into(), "乙".into(), "%_".into()])
    );
    assert_eq!((split(""), split(" 　\n")), (None, None));
    assert!(split(&"あ".repeat(LETTERS)).is_some());
    assert!(split(&"あ".repeat(LETTERS + 1)).is_none());
    assert!(split(&"あ ".repeat(WORDS)).is_some());
    assert!(split(&"あ ".repeat(WORDS + 1)).is_none());
}

#[test]
fn a_sentence_is_divided_into_pieces() {
    for (text, expected) in [
        ("横向きの写真で撮影日がずれる原因", "横向 写真 撮影日 原因"),
        ("utf-8のファイル名を2回、直す", "utf ファイル"),
        ("サーバーが落ちる。らーめん", "サーバー"),
        ("日々の人々 exif2 é", "日々 人々 exif2"),
        ("ひらがな だけ 甲 a %", ""),
    ] {
        let own = pieces(&[text.into()]);
        let expected: Vec<&str> = expected.split_whitespace().collect();
        assert_eq!(own, expected, "{text}");
    }
    let many: Vec<String> = (10..40).map(|own| format!("w{own}")).collect();
    assert_eq!(pieces(&many), many[..WORDS]);
}

#[test]
fn the_hit_is_the_section_with_the_most_words() {
    let text = "前の文\n# 題\n甲だけ\n## 子\n\n甲と乙\n\n### 孫\n文\n## 後\n甲と乙と丙\n";
    let own = at(&["甲", "乙"], text).unwrap();
    let expected = Hit {
        heading: Some("子".into()),
        spot: "sec=%E5%AD%90".into(),
        excerpt: "甲と乙".into(),
        bytes: "甲と乙\n\n### 孫\n文".len(),
    };
    assert_eq!(own, expected);
    // どの節にも当たらなければ、初めの節の始め。空行だけの節は飛ばす
    let own = at(&["ない"], text).unwrap();
    assert_eq!(
        (own.heading, &*own.spot, &*own.excerpt),
        (None, "line=1-1", "前の文")
    );
    let own = at(&["ない"], "\n\n# 題\n\n文\n").unwrap();
    assert_eq!((own.heading, &*own.excerpt), (Some("題".into()), "文"));
    assert_eq!((at(&["甲"], ""), at(&["甲"], "\n \n")), (None, None));
    // 見出しにだけ当たれば、節の始め
    assert_eq!(at(&["後"], text).unwrap().excerpt, "甲と乙と丙");
}

#[test]
fn a_heading_that_cannot_be_named_is_shown_by_lines() {
    let text = "# 同じ\n甲\n## 下\n# 同じ\n乙\n#\n丙\n";
    let spot = |word: &str| at(&[word], text).unwrap().spot;
    assert_eq!(
        [spot("甲"), spot("乙"), spot("丙")],
        ["line=1-3", "line=4-5", "line=6-7"]
    );
    let long = format!("# {}\n甲\n", "長".repeat(300));
    assert_eq!(at(&["甲"], &long).unwrap().spot, "line=1-2");
    assert_eq!(
        at(&["甲"], "# a/b #c%\n甲").unwrap().spot,
        "sec=a/b%20%23c%25"
    );
}

#[test]
fn an_excerpt_is_taken_from_the_written_letters() {
    let before = "あ".repeat(20);
    for (word, text, expected) in [
        (
            "exif",
            format!("一行目\n{before}ＥＸＩＦの\r\n次"),
            format!("…{}ＥＸＩＦの 次", &before[..36]),
        ),
        (
            "キロ",
            format!("{before}㌔"),
            format!("…{}㌔", &before[..36]),
        ),
        ("甲", "短い甲".into(), "短い甲".into()),
        (
            "甲",
            format!("甲{}", "い".repeat(80)),
            format!("甲{}", "い".repeat(59)),
        ),
    ] {
        assert_eq!(at(&[word], &text).unwrap().excerpt, expected, "{word}");
    }
}

#[test]
fn titles_come_first_then_headings_then_new_ones() {
    let query = query(&["甲", "乙"]);
    let found = |title: &str, head: &str| {
        let [title, heads] = [title, head].map(|own| query.within(own, Kinds::default()));
        let all = query.within("甲乙", Kinds::default());
        Found { title, heads, all }
    };
    let order = [
        found("甲乙", "").rank(Class::Document, Time(1)),
        found("甲", "乙").rank(Class::Document, Time(1)),
        found("甲", "甲").rank(Class::Document, Time(9)),
        found("甲", "").rank(Class::Document, Time(2)),
        found("", "甲乙").rank(Class::Document, Time(9)),
        found("", "乙").rank(Class::Document, Time(9)),
        found("", "").rank(Class::Design, Time(1)),
        found("", "").rank(Class::Document, Time(9)),
        found("", "").rank(Class::Document, Time(1)),
        found("", "").rank(Class::Report, Time(9)),
    ];
    assert!(order.is_sorted());
}

proptest! {
    /// どんな文でも止まらず、当たった語は、抜粋に、そろえれば入っている
    #[test]
    fn any_text_gives_an_excerpt(text in "[甲乙あＡａａa㌔ #\n]{0,60}", word in "[甲乙あa]{1,3}") {
        let Some(own) = at(&[&word], &text) else { return Ok(()) };
        prop_assert!(own.excerpt.chars().count() <= 61);
        prop_assert!(own.bytes <= text.len());
        let within = Part::all(&text).iter().any(|own| {
            let body = if own.heading.is_some() { own.text.split_once('\n').map_or("", |own| own.1) } else { &own.text };
            even(body).contains(&word)
        });
        prop_assert!(!within || even(&own.excerpt).contains(&word) || Part::all(&text).len() > 1);
    }
}

/// 1文字ずつそろえて、語が初めに当たる文字の番号
fn naive(word: &str, line: &str) -> Option<usize> {
    let (mut whole, mut starts) = (String::new(), Vec::new());
    for own in line.chars() {
        starts.push(whole.len());
        whole += &even(&own.to_string());
    }
    let at = whole.find(word)?;
    Some(starts.partition_point(|own| *own <= at) - 1)
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 60,
        failure_persistence: None,
        rng_seed: proptest::test_runner::RngSeed::Fixed(11),
        ..ProptestConfig::default()
    })]

    /// 長い行を分けて探しても、答えは同じ。語が、分けた所をまたいでもよい
    #[test]
    fn a_long_line_is_searched_like_a_short_one(
        filler in "[あé㌔ア]{1,4}", count in 200..700_usize, tail in "[Ａ甲乙㌔い]{0,20}",
        word in "[甲乙キロa]{1,3}",
    ) {
        let line = format!("{}{tail}", filler.repeat(count));
        let from = naive(&word, &line).unwrap_or(0).saturating_sub(12);
        let expected: String = line.chars().skip(from).take(60).collect();
        let expected = if from > 0 { format!("…{expected}") } else { expected };
        prop_assert_eq!(at(&[&word], &line).unwrap().excerpt, expected);
    }
}

/// 長い1行でも、そろえる文字の数は、行の長さの何倍にもならない
#[test]
fn a_long_line_is_read_only_a_few_times() {
    let words = ["ア一イ", "ア二イ", "ア三イ", "ア四イ", "ア五イ"];
    let line = format!("{}{}", "あいうえおé".repeat(20_000), words.concat());
    let read = std::cell::Cell::new(0);
    let counted = |own: &str| {
        read.set(read.get() + own.len());
        even(own)
    };
    let found = hit(&query(&words), &Part::all(&line), 2000, &counted).unwrap();
    assert!(found.excerpt.ends_with("ア一イア二イア三イア四イア五イ"));
    assert!(read.get() < 4 * line.len(), "{}", read.get());
}
