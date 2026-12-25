//! 秘密の検査（KBP-30）。鍵の形をした文字列を探し、場所だけを返す。

use alloc::string::{String, ToString};

use crate::reason::{Place, Reason, Reject};
use crate::refs::{Ref, decoded};

/// 鍵の形：決まった始まり、続く文字、その最も少ない数、ほかの条件
type Shape = (
    &'static [&'static str],
    fn(u8) -> bool,
    usize,
    fn(&str, &str) -> bool,
);

/// 日本語や記号の直後でも見つける
const KEYS: [Shape; 15] = [
    (&["sk-ant-"], wide, 20, apart),
    (&["sk-"], plain, 32, apart),
    (
        &["sk-proj-", "sk-svcacct-", "sk-admin-", "sk-None-"],
        wide,
        20,
        apart,
    ),
    (&["sk-or-v1-"], plain, 32, apart),
    (&["sk_live_", "sk_test_", "rk_live_"], plain, 16, apart),
    (&["AIza"], wide, 35, always),
    (&["ghp_", "gho_", "ghu_", "ghs_", "ghr_"], plain, 36, always),
    (&["github_pat_"], wide, 40, always),
    (&["glpat-"], wide, 20, always),
    (&["npm_"], plain, 36, always),
    (&["hf_"], plain, 30, always),
    (&["AKIA", "ASIA"], upper, 16, mixed),
    (&["xoxb-", "xoxa-", "xoxp-"], wide, 10, always),
    (&["xoxr-", "xoxs-"], wide, 10, always),
    (&["tskey-"], wide, 16, always),
];
/// 秘密鍵のファイルの1行目の、始まりと、間にある語
const BLOCK: (&str, &str) = ("-----BEGIN ", "PRIVATE KEY");

fn plain(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

fn wide(b: u8) -> bool {
    plain(b) || b == b'_' || b == b'-'
}

fn upper(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_digit()
}

fn always(_: &str, _: &str) -> bool {
    true
}

/// 前に英字が続かないか。`task-` や `disk-` の終わりを、鍵の始まりとみなさない。`\n` のように書いた
/// 改行の直後は、続いていない
fn apart(before: &str, _: &str) -> bool {
    let escaped = ["\\n", "\\r", "\\t"]
        .iter()
        .any(|own| before.ends_with(own));
    escaped || !before.ends_with(|c: char| c.is_ascii_alphabetic())
}

/// 数字が混ざるか。`ASIA` で始まる、英大文字だけの語を、鍵とみなさない
fn mixed(_: &str, body: &str) -> bool {
    body.bytes().any(|b| b.is_ascii_digit())
}

/// 鍵の形の文字列があるか
pub(crate) fn has_key(line: &str) -> bool {
    let after = |head: &'static str| {
        let found = line.match_indices(head);
        found.map(move |(at, _)| (&line[..at], &line[at + head.len()..]))
    };
    let run = |rest: &str, fits: fn(u8) -> bool| rest.bytes().take_while(|b| fits(*b)).count();
    KEYS.iter().any(|(heads, fits, least, more)| {
        let mut found = heads.iter().flat_map(|head| after(head));
        // 数えるのは `least` まで。形の始まりが何度も並ぶ長い行で、時間が長さの2乗にならないようにする
        let long = |rest: &str| rest.bytes().take(*least).filter(|b| fits(*b)).count() == *least;
        found.any(|(before, rest)| long(rest) && more(before, &rest[..*least]))
    }) || after(BLOCK.0).any(|(_, rest)| {
        let named = &rest[..run(rest, |b| b.is_ascii_uppercase() || b == b' ')];
        named.contains(BLOCK.1) && rest[named.len()..].starts_with("-----")
    })
}

fn found(place: Place) -> Reject {
    Reject {
        place: Some(place),
        ..Reason::SecretFound.into()
    }
}

/// そのままか、パーセント符号を解いた形に、鍵の形の文字列があるか
pub(crate) fn hides_key(line: &str) -> bool {
    has_key(line) || line.contains('%') && has_key(&String::from_utf8_lossy(&decoded(line)))
}

/// 文章の中に、鍵の形の文字列がないか
pub(crate) fn text(text: &str, place: impl Fn(usize) -> Place) -> Result<(), Reject> {
    match text.lines().position(hides_key) {
        Some(at) => Err(found(place(at + 1))),
        None => Ok(()),
    }
}

/// 参照の中に、ないか。文字の所だけでなく、全体を見る
pub(crate) fn reference(own: &Ref, place: Place) -> Result<(), Reject> {
    match hides_key(&own.to_string()) {
        true => Err(found(place)),
        false => Ok(()),
    }
}
