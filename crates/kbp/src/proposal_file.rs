//! 変更案の書き方（`docs/detail.md` の4章「書き方」）。Markdownを、`--input` のJSONと同じ項目に読み、
//! 同じ形に書く。YAMLのうち、設計書にある書き方だけを読み、ほかは、行の番号を示して断る。

use kbp_rules::matching::KINDS;
use serde_json::{Map, Value, json};

use crate::input;
use crate::refusal::Refusal;

/// 見出しの部分に書ける項目。書き出すときも、この並び
const SINGLES: [&str; 13] = [
    "action",
    "target",
    "kind",
    "title",
    "summary",
    "about",
    "reason",
    "support",
    "impact",
    "env_note",
    "replaced_by",
    "ai",
    "external",
];
/// 同じく、並びで書くもの
const LISTS: [&str; 13] = [
    "works",
    "topics",
    "words",
    "cues",
    "basis",
    "replaces",
    "evidence",
    "cancel_evidence",
    "relations",
    "remove_relations",
    "show",
    "hide",
    "remove_examples",
];
/// 本文の部分の見出しと、項目
const SECTIONS: [(&str, &str); 5] = [
    ("当てはまる場面", "applies_when"),
    ("当てはまらない場面", "not_when"),
    ("例外", "exceptions"),
    ("確認範囲と欠落", "checked_scope"),
    ("本文", "body"),
];

/// 項目ごとの、日本語の名前と記号
const LABELS: [(&str, &str); 6] = [
    ("kind", "知見=finding 方法=method"),
    (
        "support",
        "仮説=hypothesis 確認済み=confirmed 反証あり=refuted",
    ),
    ("impact", "大=high 通常=normal"),
    (
        "role",
        "由来=origin 裏付け=support 反例=counter 事例=case 適用結果=applied",
    ),
    (
        "depth",
        "原文と照合=checked 二次資料=secondary 要約だけ=summary 未照合=unchecked",
    ),
    (
        "relation",
        "前提=premise 一般化=general 例外=exception 矛盾=conflict 置き換え=supersedes",
    ),
];

/// 日本語の名前と記号の組
fn labels(field: &str) -> impl Iterator<Item = (&'static str, &'static str)> + '_ {
    let all = LABELS.iter().find(|(name, _)| *name == field);
    let all = all.map_or("", |own| own.1).split(' ');
    let works = KINDS.iter().filter(move |_| field == "works");
    let works = works.map(|own| (own.label, own.work.name()));
    all.filter_map(|pair| pair.split_once('=')).chain(works)
}

/// 日本語の名前なら、記号にする
pub fn symbol<'a>(field: &str, own: &'a str) -> &'a str {
    let found = labels(field).find(|(name, _)| *name == own);
    found.map_or(own, |own| own.1)
}

/// CRLFとCRを、LFにそろえる
fn even(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// 改行をLFにそろえ、前後の空行を除く
pub fn tidy(text: &str) -> String {
    let text = even(text);
    let lines: Vec<&str> = text.split('\n').collect();
    let full = |own: &&str| !own.trim().is_empty();
    let (first, last) = (lines.iter().position(full), lines.iter().rposition(full));
    match first.zip(last) {
        Some((first, last)) => lines[first..=last].join("\n"),
        None => String::new(),
    }
}

/// 断った行と、理由
type Bad = (usize, &'static str);

pub fn read(text: &str) -> Result<Map<String, Value>, Refusal> {
    parse(text).map_err(|(line, why)| Refusal::invalid(format!("{line}行目：{why}")))
}

fn parse(text: &str) -> Result<Map<String, Value>, Bad> {
    let text = even(text);
    let mut lines = text.split('\n').zip(1..).peekable();
    let mut all = Map::new();
    let mut put = |line, name: &str, own| match all.insert(name.to_owned(), own) {
        None => Ok(()),
        Some(_) => Err((line, "同じ項目が二度ある")),
    };
    if lines.next().is_none_or(|own| own.0.trim_end() != "---") {
        return Err((1, "`---` で始まる見出しの部分がない"));
    }
    loop {
        let (own, line) = lines
            .next()
            .ok_or((1, "見出しの部分を閉じる `---` がない"))?;
        let own = own.trim_end();
        if own == "---" {
            break;
        }
        if own.is_empty() {
            continue;
        }
        let bad = (line, "`項目: 値` の形ではない");
        let (name, value) = own.split_once(':').ok_or(bad)?;
        if !value.is_empty() && !value.starts_with(' ') {
            return Err(bad);
        }
        let value = value.trim();
        if SINGLES.contains(&name) {
            put(line, name, single(value).map_err(|own| (line, own))?.into())?;
            continue;
        }
        if !LISTS.contains(&name) {
            return Err((line, "知らない項目"));
        }
        let (mut items, mut first) = (Vec::new(), None);
        let rows = name == "words";
        if rows && !["", "[]"].contains(&value) {
            return Err((
                line,
                "`- {\"topic\": \"語\", \"add\": [\"同義語\"]}` を、1語に1行で書く",
            ));
        }
        if !value.is_empty() {
            items = list(value).map_err(|own| (line, own))?;
            items = split(name, items).ok_or((line, "`|` で区切った項目が足りないか、多い"))?;
        } else {
            while let Some((own, line)) =
                lines.next_if(|(own, _)| own.trim_start().starts_with("- "))
            {
                let depth = own.len() - own.trim_start().len();
                if *first.get_or_insert(depth) != depth {
                    return Err((line, "並びの字下げが、途中で変わっている。入れ子は書けない"));
                }
                let own = own[depth + 2..].trim();
                if rows {
                    let bad = "`{\"topic\": \"語\", \"add\": [\"同義語\"]}` の形ではない";
                    let own = input::json(own).filter(Value::is_object);
                    items.push(own.ok_or((line, bad))?);
                    continue;
                }
                let own = single(own).map_err(|own| (line, own))?;
                let own = split(name, vec![own.into()]);
                items.extend(own.ok_or((line, "`|` で区切った項目が足りないか、多い"))?);
            }
        }
        put(line, name, items.into())?;
    }
    let (mut section, mut body): (Option<(&str, usize)>, Vec<&str>) = (None, Vec::new());
    loop {
        let next = lines.next();
        let head = next.and_then(|(own, line)| Some((own.strip_prefix("## ")?.trim(), line)));
        // 本文の中の見出しは、本文のうち
        let head = head.filter(|_| section.is_none_or(|own| own.0 != "body"));
        if next.is_some() && head.is_none() {
            let (own, line) = next.unwrap_or_default();
            match section {
                None if !own.trim().is_empty() => return Err((line, "見出しの前に文がある")),
                Some(("exceptions", _)) if !own.trim().is_empty() && !own.starts_with("- ") => {
                    return Err((line, "例外は、`- ` で始まる1行ずつで書く"));
                }
                _ => body.push(own),
            }
            continue;
        }
        if let Some((name, line)) = section {
            let own = match name {
                "exceptions" => {
                    let own = body.iter().filter_map(|own| own.strip_prefix("- "));
                    own.collect::<Vec<_>>().into()
                }
                _ => tidy(&body.join("\n")).into(),
            };
            put(line, name, own)?;
            body.clear();
        }
        let Some((name, line)) = head else {
            break;
        };
        let found = SECTIONS.iter().find(|own| own.0 == name);
        section = Some((found.ok_or((line, "知らない見出し"))?.1, line));
    }
    Ok(all)
}

/// 一つの値。そのままか、JSONと同じ書き方の `"…"`
fn single(own: &str) -> Result<String, &'static str> {
    if own.starts_with('"') {
        return serde_json::from_str(own)
            .map_err(|_| "`\"…\"` の書き方が違うか、途中で終わっている");
    }
    match own.starts_with(SPECIAL) {
        true => Err("読めない書き方。文字として書くなら、`\"…\"` で囲む"),
        false => Ok(own.into()),
    }
}

/// YAMLで、別の意味になる始まり。そのままの文字として読むと、書いた人の意図とずれる
const SPECIAL: [char; 8] = ['[', '{', '\'', '|', '>', '&', '*', '!'];

/// `[a, "b"]` の並び
fn list(own: &str) -> Result<Vec<Value>, &'static str> {
    let ended = "`[…]` の書き方が違うか、途中で終わっている";
    let mut rest = own.strip_prefix('[').ok_or("並びで書く項目")?.trim_start();
    let mut all = Vec::new();
    if let Some("") = rest.strip_prefix(']') {
        return Ok(all);
    }
    loop {
        let end = if rest.starts_with('"') {
            let mut own = serde_json::Deserializer::from_str(rest).into_iter::<String>();
            own.next().and_then(Result::ok).ok_or(ended)?;
            own.byte_offset()
        } else {
            rest.find([',', ']']).ok_or(ended)?
        };
        let own = rest[..end].trim();
        if own.is_empty() {
            return Err("並びの中に、空の値がある");
        }
        all.push(single(own)?.into());
        rest = rest[end..].trim_start();
        match rest.strip_prefix(',') {
            Some(more) => rest = more.trim_start(),
            None if rest == "]" => return Ok(all),
            None => return Err(ended),
        }
    }
}

/// `|` で区切った行を、JSONと同じ項目に分ける
fn split(name: &str, all: Vec<Value>) -> Option<Vec<Value>> {
    let (least, names): (usize, &[&str]) = match name {
        "evidence" => (3, &["ref", "role", "depth", "excerpt"]),
        "cancel_evidence" => (2, &["id", "reason"]),
        "relations" => (2, &["kind", "ref"]),
        _ => return Some(all),
    };
    let each = |own: Value| {
        let parts: Vec<&str> = own.as_str()?.splitn(names.len(), '|').collect();
        let own = names.iter().zip(&parts);
        let own: Map<_, _> = own
            .map(|(name, own)| ((*name).into(), own.trim().into()))
            .collect();
        (parts.len() >= least).then_some(own.into())
    };
    all.into_iter().map(each).collect()
}

/// 書ける項目のすべてと、並びで書くか
pub fn names() -> impl Iterator<Item = (&'static str, bool)> {
    let singles = SINGLES.into_iter().map(|own| (own, false));
    let lists = LISTS.into_iter().map(|own| (own, true));
    let sections = SECTIONS.map(|own| (own.1, own.1 == "exceptions"));
    singles.chain(lists).chain(sections)
}

/// `own` にある項目だけを、この形に書く。並びの中身は、文字だけ
pub fn write(own: &Map<String, Value>) -> String {
    let quoted = |field: &str, own: &str, more: &[char]| {
        let own = labels(field)
            .find(|(_, symbol)| *symbol == own)
            .map_or(own, |own| own.0);
        let odd = own.trim() != own
            || own.starts_with('"')
            || own.starts_with(SPECIAL)
            || own.contains(char::is_control)
            || own.contains(more);
        match odd {
            true => json!(own).to_string(),
            false => own.to_owned(),
        }
    };
    let mut out = String::from("---\n");
    let texts = |own: &Value| -> Vec<String> {
        let all = own.as_array().into_iter().flatten();
        all.filter_map(|own| own.as_str().map(Into::into)).collect()
    };
    for name in SINGLES {
        if let Some(text) = own.get(name).and_then(Value::as_str) {
            out += format!("{name}: {}", quoted(name, text, &[])).trim_end();
            out.push('\n');
        }
    }
    for name in LISTS {
        match own.get(name).map(texts) {
            None => {}
            // 参照は長いので、1行ずつにする
            Some(all) if name == "basis" && !all.is_empty() => {
                out += "basis:\n";
                let all = all.iter().map(|own| format!("  - {}\n", json!(own)));
                out.extend(all);
            }
            Some(all) => {
                let all = all
                    .iter()
                    .map(|own| quoted(name, own, &[',', '[', ']', '"']));
                let all: Vec<_> = all.collect();
                out += &format!("{name}: [{}]\n", all.join(", "));
            }
        }
    }
    out += "---\n";
    for (head, name) in SECTIONS {
        let Some(own) = own.get(name) else {
            continue;
        };
        out += &format!("## {head}\n");
        out.extend(texts(own).iter().map(|own| format!("- {own}\n")));
        if let Some(own) = own.as_str().filter(|own| !own.is_empty()) {
            out += &format!("{own}\n");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn file(head: &str, body: &str) -> String {
        format!("---\n{head}\n---\n{body}")
    }

    /// 設計書の例が、文書にあるとおりに読める
    #[test]
    fn the_example_in_the_design_is_read() {
        let design = include_str!("../../../docs/detail.md").replace("\r\n", "\n");
        let start = design.find("---\naction: new").unwrap();
        let own = &design[start..start + design[start..].find("```").unwrap()];
        let read = parse(own).unwrap();
        assert_eq!(read["kind"], "方法");
        assert_eq!(read["works"], json!(["実装", "改良"]));
        assert_eq!(
            read["evidence"],
            json!([{"ref": "wmh:report/01J…", "role": "由来", "depth": "原文と照合"}])
        );
        assert_eq!(
            (&read["body"], &read["exceptions"]),
            (&json!(""), &json!([]))
        );
        assert_eq!(symbol("works", "実装"), "build");
    }

    /// 書き方の違いは、行の番号を示して断る。黙って別のものとして読まない
    #[test]
    fn broken_files_are_refused_with_the_line() {
        let title = "title: 題";
        for (own, line, why) in [
            ("title: 題".into(), 1, "`---`"),
            ("---\ntitle: 題\n".into(), 1, "閉じる"),
            (file("title: 題\ntitle: 題", ""), 3, "二度"),
            (file("titel: 題", ""), 2, "知らない項目"),
            (file("applies_when: 題", ""), 2, "知らない項目"),
            (file("title:題", ""), 2, "`項目: 値`"),
            (file("  続き", ""), 2, "`項目: 値`"),
            (file("title: \"題", ""), 2, "途中で終わ"),
            (file("title: \"題\" と", ""), 2, "途中で終わ"),
            (file("title: '題'", ""), 2, "囲む"),
            (file("title: |\n  題", ""), 2, "囲む"),
            (file("title: [題]", ""), 2, "囲む"),
            (file("title:\n- 題", ""), 3, "`項目: 値`"),
            (file("works: 実装", ""), 2, "並びで"),
            (file("works: [実装", ""), 2, "途中で終わ"),
            (file("works: [実装,, 改良]", ""), 2, "空の値"),
            (file("works: [\"実装\" 改良]", ""), 2, "途中で終わ"),
            (file("works: [実装] 改良", ""), 2, "途中で終わ"),
            (file("cues:\n- 一\n  - 二", ""), 4, "字下げ"),
            (file("cues:\n  - 一\n- 二", ""), 4, "字下げ"),
            (file("evidence:\n  - \"wp:a | 由来\"", ""), 3, "`|`"),
            (file("relations: [前提]", ""), 2, "`|`"),
            (file("words: [\"撮った日\"]", ""), 2, "1行で"),
            (file("words:\n- 撮った日", ""), 3, "`{\"topic\""),
            (
                file("words:\n- {\"topic\": \"a\", \"topic\": \"b\"}", ""),
                3,
                "`{\"topic\"",
            ),
            (file(title, "文\n## 本文"), 4, "見出しの前"),
            (file(title, "## 例外\n続き"), 5, "`- `"),
            (file(title, "## 本分\n文"), 4, "知らない見出し"),
            (file(title, "## 例外\n## 例外"), 5, "二度"),
        ] {
            let (at, told) = parse(&own).unwrap_err();
            assert_eq!(at, line, "{own}");
            assert!(told.contains(why), "{own}: {told}");
        }
    }

    /// 書いたものを読むと、元に戻る。書き方に使う文字を混ぜた、無作為の文で確かめる
    #[test]
    fn whatever_is_written_is_read_back() {
        let mut seed = 5_u64;
        let mut roll = |most: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % most
        };
        let words = [
            "あ",
            "a",
            " ",
            "　",
            "[",
            "]",
            ",",
            "\"",
            "'",
            "|",
            "\\",
            ":",
            "#",
            "- ",
            "## ",
            "---",
            "{",
            "&",
            "実装",
            "知見",
            "\t",
            "## 本文",
        ];
        let mut text = |lines: bool| {
            let mut own = String::new();
            for _ in 0..1 + roll(6) {
                own += words[roll(words.len())];
                own += if lines && roll(3) == 0 { "\n" } else { "" };
            }
            // 空の文字は渡さなかったのと同じで、前後の空行は除かれる
            let own = tidy(&own);
            if own.is_empty() {
                "空".to_owned()
            } else {
                own
            }
        };
        let scene = |own: String| own.replace("## ", "＃");
        for _ in 0..3000 {
            let given = json!({
                "action": "revise", "target": "x", "kind": "知見", "title": text(false), "summary": text(false),
                "about": "", "reason": text(true), "support": "仮説", "impact": "大", "env_note": text(false),
                "works": ["実装"], "topics": [text(false), text(false)], "cues": [], "basis": [text(false)],
                "applies_when": scene(text(false)), "not_when": "", "exceptions": [text(false), text(false)],
                "checked_scope": scene(text(true)), "body": text(true),
            });
            let given = given.as_object().unwrap();
            assert_eq!(parse(&write(given)).as_ref(), Ok(given), "{}", write(given));
            // 抜粋の中の `|` は、区切りにならない
            let excerpt = text(true);
            let line = json!(format!("wp:a | 由来 | 未照合 | {excerpt}"));
            let read = parse(&file(&format!("evidence:\n  - {line}"), "")).unwrap();
            assert_eq!(read["evidence"][0]["excerpt"], excerpt.trim());
        }
    }

    /// CRLFでも、CRだけでも、同じに読める。`"…"` の中は、JSONと同じ
    #[test]
    fn the_same_content_is_read_whatever_the_line_ends() {
        let own = file(
            "title: \"a: \\\"b\\\" | c\"\nabout: a: b # c\n\ntopics: [ a b , \"c, ]\" ]\ncues: []\n\
             basis:\n- wp:a#sec=| b\nremove_relations:\nevidence: [\"wp:a|由来|未照合|x | \\ny\"]\n\
             words:\n  - {\"topic\": \"a b\", \"add\": [\"-, ]\", \"撮った日\"]}",
            "\n## 本文\n\n  字下げ\n\n## 例外\n- 本文のうち\n\n\n",
        );
        let read = parse(&own).unwrap();
        assert_eq!(read["title"], "a: \"b\" | c");
        assert_eq!(read["about"], "a: b # c");
        assert_eq!(read["topics"], json!(["a b", "c, ]"]));
        let added = json!([{"topic": "a b", "add": ["-, ]", "撮った日"]}]);
        assert_eq!(read["words"], added);
        assert_eq!(read["cues"], read["remove_relations"]);
        assert_eq!(read["basis"], json!(["wp:a#sec=| b"]));
        assert_eq!(read["evidence"][0]["excerpt"], "x | \ny");
        assert_eq!(read["body"], "  字下げ\n\n## 例外\n- 本文のうち");
        for end in ["\r\n", "\r"] {
            assert_eq!(parse(&own.replace('\n', end)).as_ref(), Ok(&read));
        }
        assert_eq!(tidy("\r一\r\r\n二\r三\r"), "一\n\n二\n三");
    }
}
