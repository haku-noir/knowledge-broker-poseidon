//! 変更案の書き方（`docs/detail.md` の4章「書き方」）。Markdownを、`--input` のJSONと同じ項目に読む。
//! YAMLのうち、設計書にある書き方だけを読み、ほかは、行の番号を示して断る。

use serde_json::{Map, Value};

use crate::refusal::Refusal;

/// 見出しの部分に書ける項目
const SINGLES: [&str; 11] = [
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
];
/// 同じく、並びで書くもの
const LISTS: [&str; 11] = [
    "works",
    "topics",
    "cues",
    "basis",
    "replaces",
    "evidence",
    "cancel_evidence",
    "relations",
    "remove_relations",
    "show",
    "hide",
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
const LABELS: [(&str, &str); 7] = [
    ("kind", "知見=finding 方法=method"),
    (
        "works",
        "調査=research 設計=design 実装=build 修正=fix 改良=improve 試験=test 計測=measure \
         レビュー=review 移行=migrate 設定=configure 公開=release 運用=operate 執筆=write 制作=produce",
    ),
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

/// 日本語の名前なら、記号にする
pub fn symbol<'a>(field: &str, own: &'a str) -> &'a str {
    let all = LABELS.iter().find(|(name, _)| *name == field);
    let all = all.map_or("", |own| own.1).split(' ');
    let mut all = all.filter_map(|pair| pair.split_once('='));
    all.find(|(name, _)| *name == own).map_or(own, |own| own.1)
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

    /// CRLFでも、CRだけでも、同じに読める。`"…"` の中は、JSONと同じ
    #[test]
    fn the_same_content_is_read_whatever_the_line_ends() {
        let own = file(
            "title: \"a: \\\"b\\\" | c\"\nabout: a: b # c\n\ntopics: [ a b , \"c, ]\" ]\ncues: []\n\
             basis:\n- wp:a#sec=| b\nremove_relations:\nevidence: [\"wp:a|由来|未照合|x | \\ny\"]",
            "\n## 本文\n\n  字下げ\n\n## 例外\n- 本文のうち\n\n\n",
        );
        let read = parse(&own).unwrap();
        assert_eq!(read["title"], "a: \"b\" | c");
        assert_eq!(read["about"], "a: b # c");
        assert_eq!(read["topics"], json!(["a b", "c, ]"]));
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
