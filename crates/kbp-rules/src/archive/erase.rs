//! 写しの中の本文を消す（docs/detail.md 9章「写しの直し方」）。行の数、記録の数、印の行の位置は変えない。

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::{Record, Unquote, looks_like_mark, mark, plain, read};
use crate::redact::{ERASED, Words, whole};

/// 変えると、区切れなくなるか、写しの全体が読めなくなる値
const FIXED_HEAD: [&str; 2] = ["archive", "old"];
const FIXED_MARK: [&str; 9] = [
    "seq",
    "from",
    "at",
    "id",
    "kind",
    "state",
    "work",
    "supersedes",
    "superseded_by",
];

/// 何を消すか
#[derive(Clone, Copy)]
pub enum Erasing<'a> {
    Words(&'a Words),
    /// 本文の全体。行の範囲があれば、少しでもかかる記録だけ
    Bodies(Option<(u64, u64)>),
}

/// 消した所
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spot {
    /// 1から数える
    pub line: u64,
    pub count: u64,
    /// 本文の全体を消したなら、消す前のもの
    pub old: Option<String>,
}

/// 消した後のファイル
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Erased {
    pub text: String,
    pub found: Vec<Spot>,
    /// 消せない値（番号、日時など）に、まだある
    pub elsewhere: bool,
}

/// 形を保って消す。形が読めなければ `None`。`quote` は、JSONの文字列（`"…"`）にする
pub fn erase(
    text: &str,
    what: Erasing,
    unquote: Unquote,
    quote: &dyn Fn(&str) -> String,
) -> Option<Erased> {
    let file = read(text, unquote).ok()?;
    let mut lines: Vec<String> = text.split('\n').map(ToString::to_string).collect();
    let mut found: BTreeMap<u64, Spot> = BTreeMap::new();
    let mut add = |line: usize, count, old| {
        let line = line as u64;
        let own = found.entry(line).or_insert(Spot {
            line,
            count: 0,
            old,
        });
        own.count += count;
    };
    if let Erasing::Words(words) = what {
        for (at, line) in lines.iter_mut().enumerate().take(file.head_end - 1).skip(1) {
            if let Some((new, count)) = head(line, words, unquote, quote) {
                *line = new;
                add(at + 1, count, None);
            }
        }
        for own in &file.records {
            let line = &mut lines[own.start - 2];
            if let Some((new, count)) = marked(line, words) {
                *line = new;
                add(own.start - 1, count, None);
            }
        }
    }
    for (n, own) in file.records.iter().enumerate() {
        let body = own.body();
        let new = match what {
            Erasing::Words(words) => {
                let hits = words.by_line(&body);
                let none = hits.is_empty();
                for (at, count) in hits {
                    add(own.start + at, count, None);
                }
                let mut new = words.erase(&body).0;
                // 要点は、タブなどを空白に変えて作る。その形で当たれば、初めの空でない行も、その形で消す
                let first = new
                    .split('\n')
                    .position(|line| !plain(line).trim().is_empty());
                if let Some(at) = first.filter(|_| n == 0) {
                    let mut lines: Vec<_> = new.split('\n').map(ToString::to_string).collect();
                    let (line, count) = words.erase(&plain(&lines[at]));
                    if count > 0 {
                        add(own.start + at, count, None);
                        lines[at] = line;
                        new = lines.join("\n");
                    }
                }
                // 印に似た行の前の `\` まで含めて当たることがある
                match words.is_in(&written(&new)) {
                    true => {
                        if none {
                            add(own.start, 1, None);
                        }
                        whole(&body)
                    }
                    false => new,
                }
            }
            Erasing::Bodies(range) if range.is_none_or(|range| meets(own, range)) => {
                let new = whole(&body);
                if new != body {
                    add(own.start, 1, Some(body.clone()));
                }
                new
            }
            Erasing::Bodies(_) => continue,
        };
        if new != body {
            let new = written(&new);
            let to = lines.get_mut(own.start - 1..own.end)?;
            let new: Vec<&str> = new.split('\n').collect();
            if to.len() != new.len() {
                return None;
            }
            for (to, new) in to.iter_mut().zip(new) {
                *to = new.into();
            }
        }
    }
    let text = lines.join("\n");
    Some(Erased {
        elsewhere: matches!(what, Erasing::Words(words) if words.is_in(&text)),
        text,
        found: found.into_values().collect(),
    })
}

fn meets(own: &Record, (from, to): (u64, u64)) -> bool {
    own.start as u64 - 1 <= to && own.end as u64 >= from
}

/// 印に似た行の前に `\` を足した、ファイルに書く形
fn written(body: &str) -> String {
    let lines = body.split('\n').map(|line| match looks_like_mark(line) {
        true => format!("\\{line}"),
        false => line.into(),
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// 先頭の囲みの1行。値を解いてから消し、JSONの文字列で書き直す。当たらなければ `None`
fn head(
    line: &str,
    words: &Words,
    unquote: Unquote,
    quote: &dyn Fn(&str) -> String,
) -> Option<(String, u64)> {
    let Some((name, raw)) = line.split_once(": ") else {
        let (new, count) = words.erase(line);
        return (count > 0).then_some((new, count));
    };
    if FIXED_HEAD.contains(&name) {
        return None;
    }
    let value = match raw.starts_with('"') {
        true => unquote(raw)?,
        false => raw.into(),
    };
    let (new, count) = words.erase(&value);
    // 書き方まで含めて当たるなら、値の全体を消す
    let (new, count) = match (count, words.is_in(raw)) {
        (0, false) => return None,
        (0, true) => (ERASED.into(), 1),
        _ => (new, count),
    };
    let new = quote(&new);
    let new = match words.is_in(&new) {
        true => quote(ERASED),
        false => new,
    };
    Some((format!("{name}: {new}"), count))
}

/// 印の行。人の決めた文字が入る値だけを、値の全体で消す。当たらなければ `None`
fn marked(line: &str, words: &Words) -> Option<(String, u64)> {
    let (product, fields) = mark(line)?;
    let mut count = 0;
    let fields = fields.into_iter().map(|(name, value)| {
        let decoded = crate::refs::decoded(value);
        let decoded = String::from_utf8_lossy(&decoded);
        let hit = words.is_in(value) || words.is_in(&decoded);
        match hit && !FIXED_MARK.contains(&name) {
            true => {
                count += 1;
                let bytes = ERASED.bytes().map(|own| format!("%{own:02X}"));
                format!("{name}={}", bytes.collect::<String>())
            }
            false => format!("{name}={value}"),
        }
    });
    let fields = fields.collect::<Vec<_>>().join(" ");
    (count > 0).then(|| (format!("<!-- {product} {fields} -->"), count))
}
