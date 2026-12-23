//! IDと時刻。どれも外から渡される。

use core::fmt;

const DIGITS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// 文字から値を引く表。使わない文字は32。1万件を読むときに、端から探すと遅い
const VALUES: [u8; 256] = {
    let mut all = [32; 256];
    let mut at = 0;
    while at < 32 {
        all[DIGITS[at as usize] as usize] = at;
        at += 1;
    }
    all
};

/// ULID。文字では、大文字の26文字で書く
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ulid(u128);

impl Ulid {
    pub const fn from_bits(bits: u128) -> Self {
        Self(bits)
    }

    /// 決まった書き方でなければ `None`。小文字と、128ビットに収まらないものは受けない
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() != 26 || text.as_bytes()[0] > b'7' {
            return None;
        }
        let mut digits = text.bytes().map(|byte| VALUES[usize::from(byte)]);
        let bits = digits.try_fold(0, |bits, own| {
            (own < 32).then_some((bits << 5) | u128::from(own))
        })?;
        Some(Self(bits))
    }
}

impl fmt::Display for Ulid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let digits: [u8; 26] =
            core::array::from_fn(|at| DIGITS[(self.0 >> ((25 - at) * 5)) as usize & 31]);
        f.write_str(core::str::from_utf8(&digits).map_err(|_| fmt::Error)?)
    }
}

impl fmt::Debug for Ulid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// 協定世界時の、1970年からのミリ秒
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Time(pub u64);
