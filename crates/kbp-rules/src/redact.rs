//! 本文の消去で、消す文字列を探し、置き換える所（docs/detail.md 9章「消去」）。書き方の違い（改行、Unicodeの
//! まとめ方、JSONの文字列、パーセント符号）を解いて探し、元の位置を置き換える。

use alloc::borrow::ToOwned;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

use crate::change::Request;
use crate::reason::{Place, Reject};
use crate::secrets;

/// 消した所に置く文字
pub const ERASED: &str = "［消去］";

/// 消した跡を含むか。書き手が同じ文字を書いただけのものも含む
pub fn is_marked(text: &str) -> bool {
    text.contains(ERASED)
}

/// 消す理由に、鍵の形の文字列がないか
pub fn check_reason(request: &Request, reason: &str) -> Result<(), Reject> {
    match request.secret_checked {
        true => Ok(()),
        false => secrets::text(reason, |_| Place::Named("reason")),
    }
}

/// 置き換えを繰り返す上限。過ぎたら、全部の行を消す
const ROUNDS: usize = 8;

/// 消したい文字列。どこにも残さない
pub struct Words {
    own: String,
    /// まとめた形（NFC）と、分けた形（NFD）も含めた、探す文字列。改行は `\n`
    all: Vec<String>,
}

/// 文の、書き方の解き方
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Plain,
    Json,
    Percent,
}

impl Words {
    /// 渡された文字列から、始めのBOMと、終わりの改行を取る。`forms` は、同じ文字の、まとめた形と分けた形を返す。
    /// 何も残らないか、消した跡の中にあるものは、消せないので `None`
    pub fn new(given: &str, forms: impl Fn(&str) -> [String; 2]) -> Option<Self> {
        let own = given.trim_start_matches('\u{feff}');
        let own = own.trim_end_matches(['\n', '\r']);
        let own = String::from_utf8(units(own, Form::Plain).0).ok()?;
        if own.is_empty() {
            return None;
        }
        let mut all = Vec::from([own.clone()]);
        for other in forms(&own) {
            if !all.contains(&other) {
                all.push(other);
            }
        }
        let own = Self { own, all };
        let left = "［消去］［消去］\n［消去］\n\n［消去］";
        (!own.is_in(left)).then_some(own)
    }

    /// ほかの所にも当たりやすい、短いもの。3文字までか、数字だけの8桁未満
    pub fn is_short(&self) -> bool {
        let long = self.all.iter().map(|own| own.chars().count()).min();
        let long = long.unwrap_or(0);
        long <= 3 || (long < 8 && self.own.chars().all(char::is_numeric))
    }

    pub fn is_in(&self, text: &str) -> bool {
        !self.places(text).is_empty()
    }

    /// ファイルの中の、文字として読める所にあるか
    pub fn is_in_bytes(&self, bytes: &[u8]) -> bool {
        bytes.utf8_chunks().any(|own| self.is_in(own.valid()))
    }

    /// 当たった所。重なるものは、一つにする
    fn places(&self, text: &str) -> Vec<Range<usize>> {
        let mut found: Vec<Range<usize>> = Vec::new();
        let lines = self.own.contains('\n') && text.contains(['\n', '\r']);
        if !lines {
            let own = self.all.iter().flat_map(|own| text.match_indices(own));
            found.extend(own.map(|(at, own)| at..at + own.len()));
        }
        for (form, needed) in [
            (Form::Plain, lines),
            (Form::Json, text.contains('\\')),
            (Form::Percent, text.contains('%')),
        ] {
            if !needed {
                continue;
            }
            let (own, at) = units(text, form);
            // 解いた形は、文字として正しいとは限らない。文字列は文字の切れ目から始まるので、探すには足りる
            for chunk in split(&own) {
                let Ok(part) = core::str::from_utf8(&own[chunk.clone()]) else {
                    continue;
                };
                for words in &self.all {
                    let all = part.match_indices(&**words).map(|own| own.0 + chunk.start);
                    found.extend(all.map(|from| at[from]..at[from + words.len()]));
                }
            }
        }
        found.sort_unstable_by_key(|own| (own.start, own.end));
        let mut all: Vec<Range<usize>> = Vec::new();
        for own in found {
            match all.last_mut() {
                Some(last) if own.start < last.end => last.end = last.end.max(own.end),
                _ => all.push(own),
            }
        }
        all
    }

    /// 当たりの始まる行ごとの、当たった数。行は0から数える
    pub fn by_line(&self, text: &str) -> BTreeMap<usize, u64> {
        let mut all = BTreeMap::new();
        for own in self.places(text) {
            *all.entry(text[..own.start].matches('\n').count())
                .or_default() += 1;
        }
        all
    }

    /// 消した後の文と、当たった数。改行は残し、行ごとに置き換える
    pub fn erase(&self, text: &str) -> (String, u64) {
        let mut own = text.to_owned();
        let count = self.places(text).len() as u64;
        // 消した跡がつながって、また同じ文字列になることがある
        for _ in 0..ROUNDS {
            let places = self.places(&own);
            if places.is_empty() {
                return (own, count);
            }
            for place in places.into_iter().rev() {
                let left = whole(&own[place.clone()]);
                own.replace_range(place, &left);
            }
        }
        (whole(text), count)
    }
}

/// 空でないすべての行を消した文。改行と空の行は残す
pub fn whole(text: &str) -> String {
    let mut out = String::new();
    for line in text.split_inclusive(['\n', '\r']) {
        let body = line.trim_end_matches(['\n', '\r']);
        if !body.is_empty() {
            out.push_str(ERASED);
        }
        out.push_str(&line[body.len()..]);
    }
    out
}

/// 文字として読める所の並び
fn split(bytes: &[u8]) -> Vec<Range<usize>> {
    let mut at = 0;
    let mut all = Vec::new();
    for own in bytes.utf8_chunks() {
        all.push(at..at + own.valid().len());
        at += own.valid().len() + own.invalid().len();
    }
    all
}

/// 書き方を解き、改行を `\n` にそろえた文と、その1バイトごとの、元の位置。終わりの位置も入れる
fn units(text: &str, form: Form) -> (Vec<u8>, Vec<usize>) {
    let (mut own, mut at) = (Vec::with_capacity(text.len()), Vec::new());
    let mut from = 0;
    let mut returned = false;
    while let Some(first) = text[from..].chars().next() {
        let rest = &text.as_bytes()[from..];
        let mut buffer = [0; 4];
        let (long, bytes): (usize, &[u8]) = match (form, first) {
            (Form::Json, '\\') => match escaped(rest) {
                Some((long, c)) => (long, c.encode_utf8(&mut buffer).as_bytes()),
                None => (1, b"\\"),
            },
            (Form::Percent, '%') => match hex(rest.get(1..3)) {
                Some(own) => {
                    buffer[0] = own.to_le_bytes()[0];
                    (3, &buffer[..1])
                }
                None => (1, b"%"),
            },
            _ => (first.len_utf8(), &rest[..first.len_utf8()]),
        };
        match bytes {
            // CRLFの後ろは、前の改行に含める
            b"\n" if returned => {}
            _ => {
                let bytes = if bytes == b"\r" { b"\n" } else { bytes };
                own.extend_from_slice(bytes);
                at.extend(bytes.iter().map(|_| from));
            }
        }
        returned = bytes == b"\r";
        from += long;
    }
    at.push(text.len());
    (own, at)
}

/// `\` で始まるJSONの書き方の、長さと文字
fn escaped(rest: &[u8]) -> Option<(usize, char)> {
    let c = match rest.get(1)? {
        b'n' => '\n',
        b'r' => '\r',
        b't' => '\t',
        b'b' => '\u{8}',
        b'f' => '\u{c}',
        own @ (b'"' | b'\\' | b'/') => char::from(*own),
        b'u' => {
            let high = hex(rest.get(2..6))?;
            if let Some(own) = char::from_u32(high) {
                return Some((6, own));
            }
            let low = rest.get(6..8).filter(|own| *own == b"\\u");
            let low = low.and_then(|_| hex(rest.get(8..12)))?;
            let own = char::decode_utf16([high, low].map(|own| own as u16)).next()?;
            return Some((12, own.ok()?));
        }
        _ => return None,
    };
    Some((2, c))
}

fn hex(own: Option<&[u8]>) -> Option<u32> {
    let own = own?;
    own.iter()
        .try_fold(0, |sum, b| Some(sum * 16 + char::from(*b).to_digit(16)?))
}
