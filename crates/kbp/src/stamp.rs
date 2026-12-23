//! 今の時刻、PCの暦、新しいID。

use std::time::{SystemTime, UNIX_EPOCH};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use kbp_rules::backup::Local;
use kbp_rules::ids::{Time, Ulid};

use crate::refusal::Refusal;

pub fn now() -> Time {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    Time(now.map_or(0, |now| now.as_millis() as u64))
}

/// PCの暦の日時。PCの時間帯が分からなければ、協定世界時で数える
pub fn local(at: Time) -> Local {
    local_in(&TimeZone::system(), at)
}

/// 夏時間のように、時刻によって変わるずれも、その時刻のもので数える
fn local_in(zone: &TimeZone, at: Time) -> Local {
    let seconds = i64::try_from(at.0 / 1000).unwrap_or(i64::MAX);
    let offset = Timestamp::from_second(seconds).map_or(0, |at| zone.to_offset(at).seconds());
    Local(seconds.saturating_add(offset.into()).div_euclid(60))
}

/// UTCのRFC 3339形式。ミリ秒まで書く
pub fn rfc3339(at: Time) -> String {
    let utc = Local(i64::try_from(at.0 / 60_000).unwrap_or(i64::MAX));
    let ((year, month, day), (hour, minute)) = (utc.date(), utc.clock());
    let (second, millis) = (at.0 / 1000 % 60, at.0 % 1000);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// ULIDを、時刻と乱数から作る。一つの操作の中では、作った順に大きくなる
pub struct NewIds(u128);

impl NewIds {
    pub fn new(at: Time) -> Result<Self, Refusal> {
        let mut random = [0; 16];
        getrandom::fill(&mut random)
            .map_err(|_| Refusal::new("internal", "OSから乱数を得られない"))?;
        // 乱数の一番上のビットは0にする。続けて1ずつ増やしても、時刻の側にあふれない
        let random = u128::from_be_bytes(random) >> 49;
        Ok(Self(u128::from(at.0 & 0xffff_ffff_ffff) << 80 | random))
    }

    pub fn next(&mut self) -> Ulid {
        self.0 += 1;
        Ulid::from_bits(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 夏時間の切り替わりの前後と、日付の変わり目
    #[test]
    fn the_calendar_follows_daylight_saving_time() {
        let zone = TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
        for (at, date, clock) in [
            (1_899_356_399, (2030, 3, 10), (1, 59)),
            (1_899_356_400, (2030, 3, 10), (3, 0)),
            (1_909_108_799, (2030, 6, 30), (23, 59)),
            (1_909_108_800, (2030, 7, 1), (0, 0)),
            (1_924_923_600, (2030, 12, 31), (0, 0)),
        ] {
            let own = local_in(&zone, Time(at * 1000 + 999));
            assert_eq!((own.date(), own.clock()), (date, clock), "{at}");
        }
        local(Time(u64::MAX));
    }

    #[test]
    fn times_are_written_in_utc() {
        for (at, text) in [
            (0, "1970-01-01T00:00:00.000Z"),
            (951_782_400_000, "2000-02-29T00:00:00.000Z"),
            (4_107_542_399_999, "2100-02-28T23:59:59.999Z"),
        ] {
            assert_eq!(rfc3339(Time(at)), text);
        }
    }

    #[test]
    fn ids_grow_and_carry_the_time() {
        let mut ids = NewIds::new(Time(1_901_264_400_000)).unwrap();
        let (one, two) = (ids.next(), ids.next());
        assert!(one < two);
        assert_eq!(ids.0 >> 80, 1_901_264_400_000);
        let first = |at| NewIds::new(Time(at)).unwrap().next();
        assert_ne!(first(0), first(0));
    }
}
