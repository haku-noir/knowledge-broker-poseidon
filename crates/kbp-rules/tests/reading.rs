//! 節の選び方と、続きの切り方（`docs/detail.md` の6章）。

use kbp_rules::reading::{Body, Cut, Miss, end};
use kbp_rules::refs::Ref;
use kbp_rules::search::Part;
use proptest::prelude::*;

const NAME: &str = "kbp:knowledge/01QAP30VM0NM418HTA2QJPQM4A@1";

fn at(spot: &str) -> Ref {
    let own = if spot.is_empty() { "" } else { "#" };
    Ref::parse(&format!("{NAME}{own}{spot}")).unwrap()
}

fn pick(text: &str, spot: &str) -> Result<(String, String), Miss> {
    let own = Body::new(NAME, text).pick(&at(spot));
    own.map(|own| (own.spot, own.text))
}

fn some(spot: &str, text: &str) -> Result<(String, String), Miss> {
    Ok((spot.into(), text.into()))
}

#[test]
fn a_section_is_chosen_by_its_heading_or_its_lines() {
    let text = "前\n# 甲 b#c%\n\n    字下げ  \r\n\r\n## 下\n文\n\n# 乙\n## 乙\n終わり";
    let whole = "    字下げ  \r\n\r\n## 下\n文";
    assert_eq!(
        pick(text, "sec=甲 b#c%"),
        some("sec=%E7%94%B2%20b%23c%25", whole)
    );
    assert_eq!(
        pick(text, "sec=%E7%94%B2%20b%23c%25"),
        some("sec=%E7%94%B2%20b%23c%25", whole)
    );
    assert_eq!(pick(text, "line=2-3"), some("line=2-3", "# 甲 b#c%\n\n"));
    assert_eq!(pick(text, "line=11"), some("line=11-11", "終わり"));
    assert_eq!(pick(text, "sec=ない"), Err(Miss::NoHeading));
    let same = ["line=9-11", "line=10-11"].map(String::from);
    assert_eq!(pick(text, "sec=乙"), Err(Miss::Same(same.into())));
    assert_eq!(pick(text, "line=11-12"), Err(Miss::NoLine(11)));
    assert_eq!(pick(text, ""), Err(Miss::Unchosen));
    for bad in [
        "sec=",
        "sec",
        "line=",
        "line=0-3",
        "line=3-2",
        "line=1-",
        "line=1-2-3",
        "line=+1",
        "line=99999999999999999999",
        "page=1",
        "%FF",
    ] {
        assert_eq!(pick(text, bad), Err(Miss::Form), "{bad}");
    }
}

/// 節が一つだけか、見出しのない本文なら、選ばなくてよい
#[test]
fn a_single_section_needs_no_choice() {
    assert_eq!(pick("一\n\n二\n", ""), some("line=1-3", "一\n\n二\n"));
    assert_eq!(pick("\n# 甲\n文\n", ""), some("sec=%E7%94%B2", "文"));
    assert_eq!(pick("", ""), some("", ""));
    // 設定の部分は、節の文ではない
    assert_eq!(pick("---\ntitle: 甲\n---\n ", ""), some("", ""));
    // 長くて参照に書けない見出しは、行で指す
    let long = format!("# {}\n文\n", "長".repeat(300));
    assert_eq!(pick(&long, ""), some("line=1-2", &long));
}

/// 下に節のある見出しを前後として示すときは、選んだ節まで含まないように、行で指す
#[test]
fn neighbors_do_not_overlap_the_choice() {
    let text = "# 親\n前文\n## 甲\n一\n## 乙\n二\n### 孫\n三\n";
    let body = Body::new(NAME, text);
    let near = |spot: &str, most| {
        let (near, left) = body.near(&body.pick(&at(spot)).unwrap(), most);
        let near = near.into_iter().map(|(name, own)| (name, own.spot));
        (
            near.collect::<Vec<_>>(),
            left.into_iter().map(|own| own.spot).collect::<Vec<_>>(),
        )
    };
    let (before, after) = ("line=1-2".to_owned(), "line=5-6".to_owned());
    let both = vec![("before", before.clone()), ("after", after.clone())];
    assert_eq!(near("sec=甲", 1000), (both, vec![]));
    let size = |spot: &str| body.pick(&at(spot)).unwrap().text.len();
    let one = size("sec=甲") + size(&before);
    assert_eq!(
        near("sec=甲", one),
        (vec![("before", before.clone())], vec![after.clone()])
    );
    // 前が入らなくても、後が入れば返す
    let one = size("sec=孫") + size(&after);
    assert_eq!(
        near("sec=孫", one),
        (vec![("before", after.clone())], vec![])
    );
    assert_eq!(near("sec=甲", 2), (vec![], vec![before, after]));
    assert_eq!(near("sec=親", 1000), (vec![], vec![]));
}

/// BOMを除くのは、文書の初めだけ。設定の部分のすぐ後の行にあれば、索引から開いても、書かれたまま返す
#[test]
fn only_the_first_mark_of_the_text_is_dropped() {
    let front = "---\ntitle: 甲\n---\n";
    for (text, spot, want) in [
        (format!("{front}\u{feff}\n文\n"), "line=4", "\u{feff}\n"),
        (
            format!("\u{feff}{front}\u{feff}文\n"),
            "line=4",
            "\u{feff}文\n",
        ),
        ("\u{feff}\u{feff}\n文\n".into(), "line=1", "\u{feff}\n"),
        ("\u{feff}文\n".into(), "line=1", "文\n"),
    ] {
        let (body, indexed) = (
            Body::new(NAME, &*text),
            Body::from_parts(NAME, Part::all(&text)),
        );
        for own in [body, indexed] {
            assert_eq!(own.pick(&at(spot)).unwrap().text, want, "{text:?}");
        }
    }
}

fn texts() -> impl Strategy<Value = String> {
    let row = prop_oneof![
        4 => "#{1,3} [甲乙a %#]{0,3}",
        4 => "[あa 　]{0,8}",
        1 => "```|---|<!--|-->|\u{feff}",
    ];
    let line = (row, prop_oneof!["\n", "\r\n"]).prop_map(|(own, end)| own + &end);
    (proptest::collection::vec(line, 0..14), "[甲# ]{0,3}")
        .prop_map(|(own, end)| own.concat() + &end)
}

proptest! {
    /// 索引にある節から作っても、足りるなら、元の文から作ったものと同じになる。足りないのは、設定の部分が要るときだけ
    #[test]
    fn the_indexed_sections_open_like_the_text(text in texts(), front: bool, spots in "(sec=[甲乙a %#]{1,2}|line=[1-9](-[1-9])?|)") {
        let text = if front { format!("---\ntitle: 甲\n---\n{text}") } else { text };
        let (body, indexed) = (Body::new(NAME, &*text), Body::from_parts(NAME, Part::all(&text)));
        prop_assert_eq!(body.toc(), indexed.toc());
        let spots = spots.replace('%', "%25");
        let to = at(&spots);
        if indexed.lacks(&to, false) {
            prop_assert!(front || text.starts_with("---") || Part::all(&text).is_empty());
        } else {
            prop_assert_eq!(body.pick(&to), indexed.pick(&to));
        }
        if !indexed.lacks(&to, true) {
            prop_assert_eq!(body.whole().text, indexed.whole().text);
        }
    }

    /// 目次と前後で示した所は、その参照で、同じ文が開く
    #[test]
    fn every_place_shown_opens_the_same(text in texts()) {
        let body = Body::new(NAME, &text);
        let same = |own: &Cut| {
            let found = body.pick(&at(&own.spot)).unwrap();
            assert_eq!((&found.spot, &found.text), (&own.spot, &own.text), "{text:?}");
        };
        for own in body.toc() {
            same(&own);
            let (near, left) = body.near(&own, usize::MAX);
            assert!(left.is_empty());
            near.iter().for_each(|own| same(&own.1));
        }
    }

    /// 続きをつなぐと、元の文に戻る。上限を超えず、文字の途中で切れず、切れるなら行の終わりで切る
    #[test]
    fn pages_join_into_the_whole(text in "[あ𠮷a\r\n]{0,80}", most in 4_usize..30) {
        let (mut from, mut joined) = (0, String::new());
        while from < text.len() {
            let to = end(&text, from, most);
            let own = &text[from..to];
            prop_assert!(!own.is_empty() && own.len() <= most);
            prop_assert!(to == text.len() || own.ends_with('\n') || !own.contains('\n'));
            joined += own;
            from = to;
        }
        prop_assert_eq!(joined, text);
    }
}
