//! 節の選び方と、続きの切り方（`docs/detail.md` の6章「開くものと範囲」「続き」）。

use alloc::borrow::Cow;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::refs::{LONGEST, Ref, decoded, encoded};
use crate::search::Part;

/// 一度に返す文の大きさの上限
pub const MOST: usize = 16 * 1024;

/// 開く所
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cut {
    pub heading: Option<String>,
    /// 参照の `#` の後。全体なら空
    pub spot: String,
    /// 初めと終わりの行。両端を含む
    lines: (u64, u64),
    /// 見出しで指すなら、見出しの行と前後の空行を除いたもの。行で指すなら、書かれたまま
    pub text: String,
}

/// 開く所が決まらない訳
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Miss {
    /// 書き方が違う
    Form,
    /// 選んでいない
    Unchosen,
    NoHeading,
    /// 行がない。あるのは、この行まで
    NoLine(u64),
    /// 同じ見出しが、いくつもある。それぞれの `#` の後
    Same(Vec<String>),
}

/// 前後の空行と、終わりの改行を除く。初めの行の字下げは残す
pub(crate) fn bare(text: &str) -> &str {
    let mut from = 0;
    for own in text.split_inclusive('\n') {
        if !own.trim().is_empty() {
            break;
        }
        from += own.len();
    }
    let own = text[from..].trim_end();
    // 終わりの行の空白は、書かれたまま残す
    let rest = &text[from + own.len()..];
    let end = rest.find(['\r', '\n']).unwrap_or(rest.len());
    &text[from..from + own.len() + end]
}

impl Part {
    /// 目次に並べるか。見出しのない空行だけの節は、数えない
    pub(crate) fn is_filled(&self) -> bool {
        self.heading.is_some() || !self.text.trim().is_empty()
    }
}

/// `at` 番目の節を、下の見出しの節も含めて。`alone` は、同じ文字の見出しがほかにないか。`longest` を超える見出しと、選べない
/// 見出しは、行の範囲で指す
pub(crate) fn cut(parts: &[Part], at: usize, alone: bool, longest: usize) -> Cut {
    let own = &parts[at];
    let depth = own.heading.as_ref().map(|own| own.0);
    let below = parts[at + 1..].iter().take_while(|own| {
        let theirs = own.heading.as_ref().map(|own| own.0);
        depth.zip(theirs).is_some_and(|(own, theirs)| theirs > own)
    });
    let end = at + 1 + below.count();
    let text: String = parts[at..end].iter().map(|own| &*own.text).collect();
    let lines = (own.lines.0, parts[end - 1].lines.1);
    let heading = own.heading.as_ref().map(|own| own.1.clone());
    let named = heading
        .as_ref()
        .filter(|own| alone && !own.is_empty())
        .map(|own| format!("sec={}", encoded(own)))
        .filter(|own| own.len() <= longest);
    match named {
        Some(spot) => Cut {
            heading,
            spot,
            lines,
            text: text
                .split_once('\n')
                .map_or("", |own| bare(own.1))
                .to_string(),
        },
        None => Cut {
            heading,
            spot: spot(lines),
            lines,
            text,
        },
    }
}

/// 参照の `#` の後が行の指定なら、初めと終わりの行
pub fn line_range(spot: &str) -> Option<(u64, u64)> {
    lines(spot).ok()
}

/// 参照の `#` の後の、行の指定
fn lines(given: &str) -> Result<(u64, u64), Miss> {
    let own = String::from_utf8(decoded(given)).map_err(|_| Miss::Form)?;
    let own = own.strip_prefix("line=").ok_or(Miss::Form)?;
    let number = |own: &str| {
        let plain = !own.is_empty() && own.bytes().all(|own| own.is_ascii_digit());
        plain.then(|| own.parse::<u64>().ok())?
    };
    let (from, to) = own.split_once('-').unwrap_or((own, own));
    let own = number(from).zip(number(to));
    own.filter(|(from, to)| *from > 0 && from <= to)
        .ok_or(Miss::Form)
}

fn spot((from, to): (u64, u64)) -> String {
    format!("line={from}-{to}")
}

/// 開く文書か、知識の本文
pub struct Body<'a> {
    /// 初めのBOMを除いたもの
    text: Cow<'a, str>,
    /// `text` の初めの行の番号
    first: u64,
    parts: Vec<Part>,
    /// 同じ文字の見出しの数
    names: BTreeMap<String, usize>,
    /// `#` の後に書ける長さ
    longest: usize,
}

impl<'a> Body<'a> {
    /// `name` は、箇所を除いた参照
    pub fn new(name: &str, text: impl Into<Cow<'a, str>>) -> Self {
        let text = text.into();
        let parts = Part::all(&text);
        // 除くのは、文書の初めの一つだけ。途中の行のものは、書かれた文字なので残す
        let text = match text.strip_prefix('\u{feff}') {
            Some(rest) => String::from(rest).into(),
            None => text,
        };
        Self::made(name, 1, parts, text)
    }

    /// 索引にある節から。設定の部分は持たない
    pub fn from_parts(name: &str, parts: Vec<Part>) -> Self {
        let text: String = parts.iter().map(|own| &*own.text).collect();
        // 節がなければ、何行あるかも分からない
        let first = parts.first().map_or(u64::MAX, |own| own.lines.0);
        Self::made(name, first, parts, text.into())
    }

    /// `to` の箇所か、`whole` なら全体を返すのに、設定の部分が足りないか
    pub fn lacks(&self, to: &Ref, whole: bool) -> bool {
        let to = to.to_string();
        let lines = to.split_once('#').and_then(|own| lines(own.1).ok());
        self.first > 1 && (whole || lines.is_some_and(|own| own.0 < self.first))
            || self.parts.is_empty() && self.first > 1
    }

    fn made(name: &str, first: u64, parts: Vec<Part>, text: Cow<'a, str>) -> Self {
        let mut names = BTreeMap::new();
        for (_, own) in parts.iter().filter_map(|own| own.heading.as_ref()) {
            *names.entry(own.clone()).or_default() += 1;
        }
        Self {
            text,
            first,
            parts,
            names,
            longest: LONGEST.saturating_sub(name.len() + 1),
        }
    }

    fn at(&self, at: usize) -> Cut {
        let own = self.parts[at].heading.as_ref();
        let alone = own.is_some_and(|own| self.names[&own.1] == 1);
        cut(&self.parts, at, alone, self.longest)
    }

    fn filled(&self) -> impl DoubleEndedIterator<Item = usize> {
        (0..self.parts.len()).filter(|at| self.parts[*at].is_filled())
    }

    /// 目次に並べる節
    pub fn toc(&self) -> Vec<Cut> {
        self.filled().map(|at| self.at(at)).collect()
    }

    pub fn whole(&self) -> Cut {
        Cut {
            heading: None,
            spot: String::new(),
            lines: (0, u64::MAX),
            text: self.text.to_string(),
        }
    }

    /// `to` の箇所。なければ、一つだけの節か、見出しのない本文の全体
    pub fn pick(&self, to: &Ref) -> Result<Cut, Miss> {
        let to = to.to_string();
        let Some((_, given)) = to.split_once('#') else {
            let mut all = self.filled();
            return match (all.next(), all.next()) {
                (Some(at), None) => Ok(self.at(at)),
                // 設定の部分は、節の文ではない
                (None, _) => Ok(Cut {
                    text: String::new(),
                    ..self.whole()
                }),
                _ => Err(Miss::Unchosen),
            };
        };
        let own = String::from_utf8(decoded(given)).map_err(|_| Miss::Form)?;
        match own.split_once('=') {
            Some(("sec", name)) if !name.is_empty() => {
                let same = |at: &usize| {
                    let own = self.parts[*at].heading.as_ref();
                    own.is_some_and(|own| own.1 == name)
                };
                let mut all: Vec<Cut> = self.filled().filter(same).map(|at| self.at(at)).collect();
                match all.len() {
                    0 => Err(Miss::NoHeading),
                    1 => Ok(all.remove(0)),
                    _ => Err(Miss::Same(all.into_iter().map(|own| own.spot).collect())),
                }
            }
            _ => self.lines(lines(given)?),
        }
    }

    fn lines(&self, (from, to): (u64, u64)) -> Result<Cut, Miss> {
        let last = self.first - 1 + self.text.split_inclusive('\n').count() as u64;
        if to > last {
            return Err(Miss::NoLine(last));
        }
        let all = self.text.split_inclusive('\n').zip(self.first..);
        let all = all.filter(|(_, at)| (from..=to).contains(at));
        Ok(Cut {
            heading: None,
            spot: spot((from, to)),
            lines: (from, to),
            text: all.map(|own| own.0).collect(),
        })
    }

    /// `own` の前と後の節のうち、`own` と合わせて `most` に全文が入るものと、入らないもの。前を先に入れる
    pub fn near(&self, own: &Cut, most: usize) -> (Vec<(&'static str, Cut)>, Vec<Cut>) {
        let mut room = most.checked_sub(own.text.len());
        let (mut near, mut left) = (Vec::new(), Vec::new());
        for (name, cut) in ["before", "after"].into_iter().zip(self.beside(own)) {
            let Some(cut) = cut else { continue };
            match room.and_then(|room| room.checked_sub(cut.text.len())) {
                None => left.push(cut),
                rest => {
                    room = rest;
                    near.push((name, cut));
                }
            }
        }
        (near, left)
    }

    /// 重ならない節の並びで、`own` の前と後。下に節のある見出しは、行の範囲で指す
    fn beside(&self, own: &Cut) -> [Option<Cut>; 2] {
        let lines = |at: &usize| self.parts[*at].lines;
        let before = self.filled().rfind(|at| lines(at).1 < own.lines.0);
        let after = self.filled().find(|at| lines(at).0 > own.lines.1);
        [before, after].map(|at| {
            let (at, part) = (at?, &self.parts[at?]);
            let whole = self.at(at);
            Some(match whole.lines == part.lines {
                true => whole,
                false => Cut {
                    spot: spot(part.lines),
                    lines: part.lines,
                    text: part.text.clone(),
                    ..whole
                },
            })
        })
    }
}

/// `from` から、`most` までで切る所。行の終わりで切り、1行が長ければ、文字の境で切る
pub fn end(text: &str, from: usize, most: usize) -> usize {
    let rest = &text[from..];
    if rest.len() <= most {
        return text.len();
    }
    let near = rest.floor_char_boundary(most);
    from + rest[..near].rfind('\n').map_or(near, |at| at + 1)
}
