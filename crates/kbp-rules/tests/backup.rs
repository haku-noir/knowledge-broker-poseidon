//! 控えの残し方の試験。期待するものは、消したものも含めた、作ったすべてから求める。

use std::collections::BTreeSet;

use kbp_rules::backup::{Local, Made, Maker, expired};
use kbp_rules::ids::Time;

const DAY: i64 = 24 * 60;

fn made(day: i64, minute: i64, maker: Maker) -> Made {
    let local = Local(day * DAY + minute);
    let at = Time((local.0 * 60_000).try_into().unwrap());
    Made { at, local, maker }
}

/// 暦の日付は、一日ずつ素朴に数えたものと、400年分より長く同じになる
#[test]
fn dates_follow_the_calendar() {
    let (mut year, mut month, mut day) = (1970, 1, 1);
    for at in 0..170_000 {
        assert_eq!(Local(at * DAY + 1439).date(), (year, month, day));
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let last = match month {
            2 => 28 + i64::from(leap),
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        (year, month, day) = match (day == last, month) {
            (false, _) => (year, month, day + 1),
            (true, 12) => (year + 1, 1, 1),
            (true, _) => (year, month + 1, 1),
        };
    }
    assert_eq!(Local(-1).date(), (1969, 12, 31));
    assert_eq!(Local(DAY + 61).clock(), (1, 1));
}

fn month(own: &Made) -> i64 {
    let (year, month, _) = own.local.date();
    year * 12 + month
}

/// 作った控えと、その日、週、月。それぞれの中の、同じ作り手の最初か
struct Past {
    own: Made,
    days: [i64; 3],
    first: [bool; 3],
}

/// 使わない日、端末で先に使う日、手で作る日を混ぜて、400日分を150通り。残るのは、決めたものと
/// ちょうど同じで、ACZが残す組（日ごと7、週ごと4、月ごと12）の中身は、一つも欠けない
#[test]
fn four_hundred_days_keep_exactly_what_is_promised() {
    let removed: usize = std::thread::scope(|scope| {
        let parts = [0, 1, 2, 3, 4, 5].map(|part| scope.spawn(move || keep_for_days(part)));
        parts.into_iter().map(|own| own.join().unwrap()).sum()
    });
    assert!(removed > 10_000, "{removed}");
}

/// 6つに分けた一つ。消した数を返す
fn keep_for_days(part: u32) -> usize {
    let mut seed = 0x9e37_79b9_u32 ^ (part << 8);
    let mut roll = move |sides: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        i64::from(seed % sides)
    };
    let mut removed = 0;
    for round in 0..25 {
        let start = 20_000 + roll(400);
        // 使わない日の多さも変える。時々、長く休む
        let (idle, mut rest) = (1 + round % 5, 0);
        let (mut all, mut kept): (Vec<Past>, Vec<Made>) = (Vec::new(), Vec::new());
        let mut seen = BTreeSet::new();
        for day in start..start + 400 {
            if rest == 0 && roll(60) == 0 {
                rest = roll(70);
            }
            rest = (rest - 1).max(0);
            if rest > 0 || roll(6) < idle {
                continue;
            }
            let mut today = Vec::new();
            let acz = roll(3) > 0;
            if !acz || roll(2) == 0 {
                today.push(Maker::Auto);
            }
            today.extend(acz.then_some(Maker::Automation));
            today.extend((roll(5) == 0).then_some(Maker::Person));
            today.extend((roll(5) == 0).then_some(Maker::Agent));
            for (minute, maker) in today.into_iter().enumerate() {
                let new = made(day, 600 + minute as i64, maker);
                // 1970年1月1日は木曜日。週は月曜日から
                let days = [day, (day + 3).div_euclid(7), month(&new)];
                let first = [0, 1, 2].map(|unit| seen.insert((maker, unit, days[unit])));
                let last = all.last().map(|own| own.own.at);
                all.push(Past {
                    own: new,
                    days,
                    first,
                });
                kept.push(new);
                let gone = expired(&kept, kept.len() - 1, 30);
                removed += gone.len();
                let mut at = 0..;
                kept.retain(|_| !gone.contains(&at.next().unwrap()));

                // 日が進むと古くなるだけなので、一度要らなくなったものは、もう要らない
                all.retain(|past| {
                    let age = |unit: usize| days[unit] - past.days[unit];
                    let within = |unit: usize, most| age(unit) < most && past.first[unit];
                    let wanted = age(0) < 30 || within(2, 12) || Some(past.own.at) == last;
                    let acz = past.own.maker == Maker::Automation;
                    let in_set = within(0, 7) || within(1, 4) || within(2, 12);
                    assert!(wanted || !(acz && in_set), "{round} {day}");
                    wanted
                });
                assert!(
                    kept.iter().eq(all.iter().map(|past| &past.own)),
                    "{round} {day}"
                );
            }
        }
    }
    removed
}

/// 同じ時刻に作ったものが並べば、どれも「最初」として残す
#[test]
fn backups_made_at_the_same_time_are_all_first() {
    let at = |day| made(day, 0, Maker::Automation);
    // 2024年10月4日に二つ、次の日に一つ、40日後に二つ
    let all = [at(20_000), at(20_000), at(20_001), at(20_040), at(20_041)];
    assert_eq!(expired(&all, 4, 30), [2]);
}

/// 時計が進みすぎても、直前の1個は残る。時計が戻ったときは、先の日付のものを消さない
#[test]
fn a_wrong_clock_does_not_remove_everything() {
    let mut all: Vec<_> = (20_000..20_010)
        .map(|day| made(day, 0, Maker::Auto))
        .collect();
    all.push(made(30_000, 0, Maker::Auto));
    assert_eq!(expired(&all, 10, 30), (0..9).collect::<Vec<_>>());
    all.push(made(20_010, 0, Maker::Auto));
    assert_eq!(expired(&all, 11, 30), []);
    assert_eq!(expired(&all, 12, 30), []);
}
