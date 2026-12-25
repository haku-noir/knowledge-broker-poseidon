//! Markdownを、見出しで節に分ける（`docs/detail.md` の7章「節への分け方」）。書かれた文字は変えずに、範囲だけを
//! 決める。

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use crate::quote::enclosed;

/// 節の規則と、文字をそろえる決まりの版。分け方、題、要点、そろえ方、入れる文書のどれかが変わる直しで、1つ上げる。
/// 上げると、索引を読み直す
pub const RULES_VERSION: u32 = 2;
/// 要点の長さの上限。文字の数
const SUMMARY: usize = 240;
/// 字下げに使う文字
const BLANK: [char; 2] = [' ', '\t'];

/// 続いた行。空のものは作らない
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    /// 初めと終わりの行。1から数え、両端を含む
    pub lines: (u64, u64),
    /// 渡された文字列の中の範囲。終わりの行の改行も含む
    pub bytes: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heading<'a> {
    /// `#` の数。1から6
    pub depth: usize,
    pub text: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section<'a> {
    /// 初めの見出しより前の文では `None`
    pub heading: Option<Heading<'a>>,
    /// 次の見出しの前まで。ほかの節と重ならない
    pub own: Span,
    /// `#sec=` で開く範囲。下の見出しの節も含む
    pub whole: Span,
}

/// 分けた文書。初めのBOM、設定の部分、節の順につなぐと、元の文書に戻る
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document<'a> {
    /// `None` なら、ファイルの名前を題にする
    pub title: Option<String>,
    /// なければ空
    pub summary: String,
    /// 設定の部分（front matter）。両端の区切りの行も含む
    pub front: Option<Span>,
    pub sections: Vec<Section<'a>>,
}

impl<'a> Document<'a> {
    pub fn parse(text: &'a str) -> Self {
        let body = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut at = text.len() - body.len();
        let (mut lines, mut starts) = (Vec::new(), Vec::new());
        for own in body.split_inclusive('\n') {
            starts.push(at);
            at += own.len();
            let line = own.strip_suffix('\n');
            lines.push(line.map_or(own, |own| own.strip_suffix('\r').unwrap_or(own)));
        }
        starts.push(at);
        let span = |from: usize, to: usize| Span {
            lines: (from as u64 + 1, to as u64),
            bytes: starts[from]..starts[to],
        };

        let front = front(&lines);
        let mut reader = Reader::default();
        let mut heads: Vec<(usize, Option<Heading>)> = Vec::new();
        for (at, line) in lines.iter().enumerate().skip(front) {
            match reader.read(line) {
                Row::Heading(own) => heads.push((at, Some(own))),
                _ if heads.is_empty() => heads.push((at, None)),
                _ => {}
            }
        }

        let end = |at: usize| heads.get(at).map_or(lines.len(), |own| own.0);
        let first = heads.iter().position(|own| own.1.is_some());
        let title = first.and_then(|at| heads[at].1).map(|own| own.text);
        let title = title.filter(|own| !own.is_empty()).map(String::from);
        let about = match first {
            Some(at) => heads[at].0 + 1..end(at + 1),
            None => front..lines.len(),
        };
        let ends = ends(&heads, lines.len());
        let sections = heads.iter().zip(&ends).enumerate();
        let sections = sections.map(|(at, (own, whole))| Section {
            heading: own.1,
            own: span(own.0, end(at + 1)),
            whole: span(own.0, *whole),
        });
        Self {
            title: title.or_else(|| title_in(&lines[..front])),
            summary: summary(&lines[about]),
            front: (front > 0).then(|| span(0, front)),
            sections: sections.collect(),
        }
    }

    /// 見出しの文字が `text` と同じ節。一つでなければ、`#sec=` では選べない
    pub fn named(&self, text: &str) -> Vec<&Section<'a>> {
        let same = |own: &&Section| own.heading.is_some_and(|own| own.text == text);
        self.sections.iter().filter(same).collect()
    }
}

/// 節ごとの、`#sec=` で開く範囲の終わり。見出しのない節は、次の見出しで終わる
fn ends(heads: &[(usize, Option<Heading>)], last: usize) -> Vec<usize> {
    let depth = |at: usize| heads[at].1.map_or(usize::MAX, |own| own.depth);
    let (mut ends, mut open) = (vec![last; heads.len()], Vec::new());
    for (at, (line, _)) in heads.iter().enumerate() {
        while let Some(own) = open.pop_if(|own| depth(*own) >= depth(at)) {
            ends[own] = *line;
        }
        open.push(at);
    }
    ends
}

/// 設定の部分の行の数。なければ0
fn front(lines: &[&str]) -> usize {
    let mut all = lines.iter().map(|own| own.trim_end());
    if all.next() != Some("---") {
        return 0;
    }
    let end = all.position(|own| own == "---" || own == "...");
    end.map_or(0, |at| at + 2)
}

/// 設定の部分の `title`。1行に書いた値だけを読む
fn title_in(front: &[&str]) -> Option<String> {
    let mut values = front.iter().filter_map(|own| own.strip_prefix("title:"));
    let value = values.next()?.strip_prefix(BLANK)?.trim();
    let own = match value.chars().next()? {
        mark @ ('"' | '\'') => {
            let (mut out, mut rest) = (String::new(), value[1..].chars().peekable());
            while let Some(c) = rest.next() {
                let same = |own: &char| *own == mark || (mark == '"' && *own == '\\');
                match c {
                    '\\' if mark == '"' => out.push(rest.next_if(same).unwrap_or(c)),
                    '\'' if mark == c && rest.next_if_eq(&c).is_some() => out.push(c),
                    _ if c == mark => break,
                    _ => out.push(c),
                }
            }
            out.trim().into()
        }
        '|' | '>' | '#' => return None,
        _ => value.split(" #").next()?.trim_end().into(),
    };
    Some(own).filter(|own: &String| !own.is_empty())
}

/// 行をまたぐ囲みの中
enum Inside {
    Code {
        mark: char,
        size: usize,
        indent: usize,
    },
    Comment,
}

enum Row<'a> {
    Heading(Heading<'a>),
    /// コードの囲みとコメント。両端の行も含む
    Enclosed,
    Text,
}

/// 初めの行から順に、見出しか、囲みの中かを見分ける
#[derive(Default)]
struct Reader(Option<Inside>);

impl Reader {
    fn read<'a>(&mut self, line: &'a str) -> Row<'a> {
        let closed = match self.0 {
            Some(Inside::Comment) => line.contains("-->"),
            Some(Inside::Code { mark, size, indent }) => {
                let own = line.trim_start_matches(BLANK);
                let (run, rest) = run(own, mark);
                // 囲みの中に書いた、深く字下げした囲みの終わりでは、閉じない
                run >= size && rest.trim().is_empty() && width(line, own) <= indent + 3
            }
            None => {
                return heading(line).map_or_else(|| self.open(line), Row::Heading);
            }
        };
        if closed {
            self.0 = None;
        }
        Row::Enclosed
    }

    /// 囲みは、字下げした所と、箇条書きの印の後からも始まる。文の途中の `<!--` は、文字とみなす
    fn open<'a>(&mut self, line: &str) -> Row<'a> {
        let mut own = line.trim_start_matches(BLANK);
        while let Some(rest) = item(own) {
            own = rest.trim_start_matches(BLANK);
        }
        if own.starts_with("<!--") {
            self.0 = (!own.contains("-->")).then_some(Inside::Comment);
            return Row::Enclosed;
        }
        for mark in ['`', '~'] {
            let (size, rest) = run(own, mark);
            // 1行で閉じた「```」は、文の中のコード
            if size >= 3 && (mark == '~' || !rest.contains(mark)) {
                let indent = width(line, own);
                self.0 = Some(Inside::Code { mark, size, indent });
                return Row::Enclosed;
            }
        }
        Row::Text
    }
}

fn heading(line: &str) -> Option<Heading<'_>> {
    let own = line.trim_start_matches(' ');
    let (depth, rest) = run(own, '#');
    let fits = line.len() - own.len() <= 3 && (1..=6).contains(&depth);
    if !fits || !(rest.is_empty() || rest.starts_with(BLANK)) {
        return None;
    }
    // 終わりの `#` は、前に空白があるときだけ除く。`C#` を残すため
    let text = rest.trim();
    let cut = text.trim_end_matches('#');
    let marked = cut.is_empty() || cut.ends_with(char::is_whitespace);
    let text = if marked { cut.trim_end() } else { text };
    Some(Heading { depth, text })
}

/// 初めに続く `mark` の数と、その後
fn run(text: &str, mark: char) -> (usize, &str) {
    let rest = text.trim_start_matches(mark);
    (text.len() - rest.len(), rest)
}

/// `line` の中で、`own` が始まる桁
fn width(line: &str, own: &str) -> usize {
    let before = line[..line.len() - own.len()].chars();
    before.fold(0, |at, c| if c == '\t' { at / 4 * 4 + 4 } else { at + 1 })
}

/// 箇条書きの印の後
fn item(text: &str) -> Option<&str> {
    let rest = text.strip_prefix(['-', '*', '+']).or_else(|| {
        let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
        let digits = text.len() - rest.len();
        rest.strip_prefix(['.', ')'])
            .filter(|_| (1..=9).contains(&digits))
    })?;
    (rest.is_empty() || rest.starts_with(BLANK)).then_some(rest)
}

/// 初めの段落を、1行につなぐ。`lines` には見出しがない
fn summary(lines: &[&str]) -> String {
    let (mut out, mut reader) = (String::new(), Reader::default());
    // 空行まで続くもの（箇条書き、引用、表）の中か、箇条書きの後か、閉じていないタグの中か
    let (mut held, mut listed, mut tag) = (false, false, false);
    for (at, line) in lines.iter().enumerate() {
        let text = line.trim();
        let apart = match reader.read(line) {
            Row::Text if !text.is_empty() => {
                let indent = width(line, line.trim_start_matches(BLANK));
                let rule = is_rule(text);
                let item = !rule && item(text).is_some();
                listed = item || (listed && (held || indent > 0));
                held |= listed || text.starts_with('>') || is_table(text, lines.get(at + 1));
                let html = tag || is_html(text);
                tag = html && !text.contains('>');
                let code = out.is_empty() && indent >= 4;
                held || html || code || rule || is_images(text)
            }
            _ => {
                (held, tag) = (false, false);
                true
            }
        };
        if !apart {
            for word in text.split_whitespace() {
                out.extend((!out.is_empty()).then_some(' '));
                out.push_str(word);
            }
        } else if !out.is_empty() {
            break;
        }
    }
    let end = out.char_indices().nth(SUMMARY).map(|own| own.0);
    out.truncate(end.unwrap_or(out.len()));
    out.truncate(out.trim_end().len());
    out
}

fn is_table(text: &str, next: Option<&&str>) -> bool {
    let rule = |own: &&str| {
        let marks = |c: char| "|-: \t".contains(c);
        own.contains('|') && own.contains('-') && own.chars().all(marks)
    };
    text.starts_with('|') || (text.contains('|') && next.is_some_and(rule))
}

/// タグで始まるか。`<https://…>` は、文の中のリンク
fn is_html(text: &str) -> bool {
    let Some(own) = text.strip_prefix('<') else {
        return false;
    };
    let name = own.strip_prefix('/').unwrap_or(own);
    let rest = name.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '-');
    let ended = rest.is_empty() || rest.starts_with(['>', '/', ' ', '\t']);
    own.starts_with(['!', '?']) || (name.starts_with(|c: char| c.is_ascii_alphabetic()) && ended)
}

/// 区切り線か、見出しの下線
fn is_rule(text: &str) -> bool {
    let least = match text.chars().next() {
        Some('-' | '=') => 1,
        Some('*' | '_') => 3,
        _ => return false,
    };
    let mark = &text[..1];
    let size = text.matches(mark).count();
    size >= least && text.chars().all(|c| mark.contains(c) || BLANK.contains(&c))
}

/// 画像と、リンクを付けた画像だけか
fn is_images(mut text: &str) -> bool {
    while !text.is_empty() {
        let Some(rest) = image(text).or_else(|| linked_image(text)) else {
            return false;
        };
        text = rest.trim_start();
    }
    true
}

/// `![…](…)` か `![…][…]` の後
fn image(text: &str) -> Option<&str> {
    after_target(enclosed(text.strip_prefix('!')?, '[', ']')?.1)
}

/// `[![…](…)](…)` の後
fn linked_image(text: &str) -> Option<&str> {
    let (inner, rest) = enclosed(text, '[', ']')?;
    image(inner.trim())?
        .is_empty()
        .then(|| after_target(rest))?
}

fn after_target(rest: &str) -> Option<&str> {
    let own = enclosed(rest, '(', ')').or_else(|| enclosed(rest, '[', ']'))?;
    Some(own.1)
}
