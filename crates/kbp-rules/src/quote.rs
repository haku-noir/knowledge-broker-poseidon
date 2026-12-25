//! 引用と抜粋の照合（`docs/detail.md` の4章「機械検査」の4）。原本の文字は、呼ぶ側が読んで渡す。

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::knowledge::EXCERPT;
use crate::reading::Body;
use crate::reason::Place;
use crate::refs::Ref;
use crate::secrets;

/// 引用か抜粋の指す先を、読んだ結果
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Original {
    Open(Words),
    /// 読む相手に送れない
    Withheld,
    /// 読む所がまだないか、読めない
    Unread,
}

/// 原本の文字
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Words {
    /// 行で指せる本文
    pub body: String,
    /// 題や要点など。一つずつ別に探す
    pub others: Vec<String>,
    /// 原本の一部しかないか。論文の中身は、台帳にはない
    pub partial: bool,
}

/// 照らした結果
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
    Same,
    Unlike,
    Withheld,
    Unread,
}

/// 続く空白と改行を、1つの空白にそろえる
fn even(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Original {
    /// `text` が、`to` の示す箇所にそのままあるか
    pub fn matches(&self, to: &Ref, text: &str) -> Match {
        let own = match self {
            Self::Open(own) => own,
            Self::Withheld => return Match::Withheld,
            Self::Unread => return Match::Unread,
        };
        let text = even(text);
        let found = match own.place(to) {
            Some((heading, part)) => [heading, part].iter().any(|own| even(own).contains(&text)),
            None => {
                let mut all = own.others.iter().chain([&own.body]);
                all.any(|own| even(own).contains(&text))
            }
        };
        match found {
            true => Match::Same,
            false if own.partial => Match::Unread,
            false => Match::Unlike,
        }
    }

    /// 行か見出しの指定があれば、その箇所を、抜粋の長さまで写す。見出しは除く。鍵の形の文字列があれば写さない。切った後には
    /// 鍵に見えないことがあるので、切る前に見る
    pub(crate) fn copy(&self, to: &Ref) -> Option<String> {
        let Self::Open(own) = self else {
            return None;
        };
        let (_, text) = own.place(to)?;
        let text = text.trim();
        if text.is_empty() || secrets::text(text, Place::Body).is_err() {
            return None;
        }
        let text: String = text.chars().take(EXCERPT).collect();
        Some(text.trim_end().into())
    }
}

impl Words {
    /// 行か見出しの指定が示す箇所の、見出しと文。`open` で開くものと同じ。見出しがないか、二つ以上あって選べなければ、空。
    /// 指定がなければ `None`
    fn place(&self, to: &Ref) -> Option<(String, String)> {
        if let Some(lines) = to.lines() {
            return Some((String::new(), self.lines(lines)));
        }
        // 台帳の資料の見出しは、KBPにない中身のもの
        to.section().filter(|_| !self.partial)?;
        let own = to.to_string();
        let name = own.split('#').next().unwrap_or_default();
        let found = Body::new(name, &self.body).pick(to);
        Some(found.map_or_else(
            |_| Default::default(),
            |own| (own.heading.unwrap_or_default(), own.text),
        ))
    }

    fn lines(&self, (from, to): (u64, u64)) -> String {
        let all = self.body.lines().zip(1..);
        let all = all.filter(|(_, at)| (from..=to).contains(at));
        all.map(|own| own.0).collect::<Vec<_>>().join("\n")
    }
}

/// 本文に書かれた引用
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quote {
    /// 本文の何行目か
    pub line: usize,
    pub text: String,
    pub to: Ref,
}

const MARK: &str = "[Quote]";

/// 本文の中の、すべての引用。書き方が違うものは、その行だけを返す。コードの囲みの中は見ない
pub fn quotes(body: &str) -> Vec<Result<Quote, usize>> {
    let (mut all, mut at) = (Vec::new(), 0);
    while let Some(first) = body[at..].chars().next() {
        let rest = &body[at..];
        at += if rest.starts_with('`') {
            let line = body[..at].rsplit('\n').next();
            code(rest, line.is_none_or(|own| own.trim().is_empty()))
        } else if rest.starts_with("\\`") {
            2
        } else if let Some(own) = rest.strip_prefix(MARK) {
            let line = body[..at].matches('\n').count() + 1;
            let read = quote(own);
            let size = read.as_ref().map_or(0, |own| own.2);
            all.push(read.map_or(Err(line), |(text, to, _)| Ok(Quote { line, text, to })));
            MARK.len() + size
        } else {
            first.len_utf8()
        };
    }
    all
}

/// 「引用文」（参照）と、その長さ
fn quote(rest: &str) -> Option<(String, Ref, usize)> {
    let own = rest.trim_start_matches([' ', '\u{3000}']);
    let (text, after) = enclosed(own, '「', '」')?;
    let (to, after) = enclosed(after, '（', '）')?;
    let to = Ref::parse(to).filter(|_| !text.trim().is_empty())?;
    Some((text.into(), to, rest.len() - after.len()))
}

/// 入れ子を数えて、囲みの中と、その後
pub(crate) fn enclosed(text: &str, open: char, close: char) -> Option<(&str, &str)> {
    let own = text.strip_prefix(open)?;
    let mut depth = 1;
    let end = own.char_indices().find(|(_, c)| {
        depth += i32::from(*c == open) - i32::from(*c == close);
        depth == 0
    })?;
    Some((&own[..end.0], &own[end.0 + close.len_utf8()..]))
}

/// 「`」で始まるコードの長さ。行の初めの3つ以上は、同じ数以上だけの行まで、なければ終わりまで。ほかは、同じ行の
/// 同じ数まで。閉じていなければ、ただの文字とする
fn code(rest: &str, starts_line: bool) -> usize {
    let run = |own: &str| own.bytes().take_while(|b| *b == b'`').count();
    let size = run(rest);
    let mut lines = rest.split_inclusive('\n');
    let first = lines.next().unwrap_or_default();
    if starts_line && size >= 3 && !first[size..].contains('`') {
        let mut end = first.len();
        for line in lines {
            end += line.len();
            let line = line.trim();
            if run(line) >= size && run(line) == line.len() {
                break;
            }
        }
        return end;
    }
    let mut at = size;
    while let Some(next) = first[at..].find('`') {
        at += next;
        let found = run(&first[at..]);
        at += found;
        if found == size {
            return at;
        }
    }
    size
}
