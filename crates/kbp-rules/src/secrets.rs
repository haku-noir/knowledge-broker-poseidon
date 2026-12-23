//! 秘密の検査（KBP-30）。鍵の形をした文字列を探し、場所だけを返す。

use crate::reason::{Place, Reason, Reject};
use crate::refs::{Ref, decoded};

/// 鍵の形：決まった始まりと、続く文字、その最も少ない数
type Shape = (&'static [&'static str], fn(u8) -> bool, usize);

/// 前の文字によらず見つける
const KEYS: [Shape; 9] = [
    (&["sk-ant-"], wide, 20),
    (&["sk-"], plain, 32),
    (
        &["sk-proj-", "sk-svcacct-", "sk-admin-", "sk-None-"],
        wide,
        20,
    ),
    (&["AIza"], wide, 35),
    (&["ghp_", "gho_", "ghu_", "ghs_", "ghr_"], plain, 36),
    (&["github_pat_"], wide, 40),
    (&["AKIA", "ASIA"], upper, 16),
    (&["xoxb-", "xoxa-", "xoxp-", "xoxr-", "xoxs-"], wide, 10),
    (&["tskey-"], wide, 16),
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

fn has_key(line: &str) -> bool {
    let after = |head: &'static str| {
        let found = line.match_indices(head);
        found.map(move |(at, _)| &line[at + head.len()..])
    };
    let run = |rest: &str, fits: fn(u8) -> bool| rest.bytes().take_while(|b| fits(*b)).count();
    KEYS.iter().any(|(heads, fits, least)| {
        let mut rest = heads.iter().flat_map(|head| after(head));
        rest.any(|rest| run(rest, *fits) >= *least)
    }) || after(BLOCK.0).any(|rest| {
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

/// 文章の中に、鍵の形の文字列がないか
pub(crate) fn text(text: &str, place: impl Fn(usize) -> Place) -> Result<(), Reject> {
    match text.lines().position(has_key) {
        Some(at) => Err(found(place(at + 1))),
        None => Ok(()),
    }
}

/// 参照の中に、ないか。パーセント符号で書いたものも、解いて探す
pub(crate) fn reference(own: &Ref, place: Place) -> Result<(), Reject> {
    let mut any = false;
    own.clone()
        .map(|text| any |= has_key(&text) || has_key(&decoded(&text)));
    if any { Err(found(place)) } else { Ok(()) }
}
