//! IDと時刻。どれも外から渡される。

use core::fmt;

const DIGITS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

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
        let digit = |byte| DIGITS.iter().position(|own| *own == byte);
        let mut digits = text.bytes().map(digit);
        let bits = digits.try_fold(0, |bits, own| Some((bits << 5) | own? as u128))?;
        Some(Self(bits))
    }
}

impl fmt::Display for Ulid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut digits = (0..26).rev().map(|at| (self.0 >> (at * 5)) as usize & 31);
        digits.try_for_each(|own| write!(f, "{}", DIGITS[own] as char))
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
