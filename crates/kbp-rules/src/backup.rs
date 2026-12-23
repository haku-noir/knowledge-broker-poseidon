//! 控えの作り手と、残し方（`docs/detail.md` の9章）。

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use crate::actors::{ActorKind, Caller};
use crate::ids::Time;
use crate::names::names;
use crate::reason::Reason;

names! {
    /// 作り手。各月の最初の1個は、これごとに残す
    Maker {
        /// その日の最初の変更の前に、自動で作った
        Auto = "auto",
        /// 自動処理の担当。ACZが作るもの
        Automation = "automation",
        Person = "person",
        Agent = "agent",
    }
}

/// 控えを作ってよいかと、作り手。ほかの場所へ写せるのは、人が本人として行うときだけ（KBP-37）
pub fn maker(caller: &Caller, elsewhere: bool) -> Result<Maker, Reason> {
    match caller.person() {
        Err(Reason::NeedsPerson) if elsewhere => return Err(Reason::CopyNeedsPerson),
        Err(reason) if elsewhere => return Err(reason),
        _ => {}
    }
    Ok(match caller.kind {
        ActorKind::Person => Maker::Person,
        ActorKind::Agent => Maker::Agent,
        ActorKind::Automation => Maker::Automation,
    })
}

/// 全部を書き出してよいか。人が本人として行うときだけ（KBP-37）
pub fn exporter(caller: &Caller) -> Result<(), Reason> {
    caller.person().map_err(|reason| match reason {
        Reason::NeedsPerson => Reason::ExportNeedsPerson,
        other => other,
    })
}

/// PCの時刻の暦の日時。その暦の1970年1月1日0時からの分で持つ
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Local(pub i64);

impl Local {
    /// 1970年1月1日からの日数
    pub fn day(self) -> i64 {
        self.0.div_euclid(24 * 60)
    }

    /// 年、月、日
    pub fn date(self) -> (i64, i64, i64) {
        // 3月1日から始まる年で数えると、うるう日が年の終わりに来る
        let days = self.day() + 719_468;
        let (era, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
        let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
        let rest = day - (365 * year + year / 4 - year / 100);
        let month = (5 * rest + 2) / 153;
        let date = rest - (153 * month + 2) / 5 + 1;
        let (month, next) = if month < 10 {
            (month + 3, 0)
        } else {
            (month - 9, 1)
        };
        (era * 400 + year + next, month, date)
    }

    /// 時と分
    pub fn clock(self) -> (i64, i64) {
        let rest = self.0.rem_euclid(24 * 60);
        (rest / 60, rest % 60)
    }

    /// 続けて数えた月
    fn month(self) -> i64 {
        let (year, month, _) = self.date();
        year * 12 + month
    }
}

/// 残すかを決めるのに要ること
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Made {
    pub at: Time,
    pub local: Local,
    pub maker: Maker,
}

/// 消してよい控えの番号。`new` は、今作ったものの番号。
///
/// 残すのは、`keep_days` 日の間のもの、作り手ごとの、各月の最初の1個を今の月を含めて12か月分
/// （同じ時刻のものが並べば、どれも）、`new` の直前の1個。`new` より先の日付のものは、時計が戻っただけかもしれないので、消さない
pub fn expired(all: &[Made], new: usize, keep_days: u32) -> Vec<usize> {
    let Some(now) = all.get(new) else {
        return Vec::new();
    };
    let months: Vec<_> = all
        .iter()
        .map(|own| (own.maker, own.local.month()))
        .collect();
    let mut firsts = BTreeMap::new();
    for (own, month) in all.iter().zip(&months) {
        let first = firsts.entry(month).or_insert(own.at);
        *first = own.at.min(*first);
    }
    let order = |at: &usize| (all[*at].at, *at);
    let last = (0..all.len())
        .filter(|at| order(at) < order(&new))
        .max_by_key(order);
    let kept = |at: usize| {
        now.local.day() - all[at].local.day() < i64::from(keep_days)
            || (months[new].1 - months[at].1 < 12 && firsts.get(&months[at]) == Some(&all[at].at))
            || Some(at) == last
    };
    (0..all.len()).filter(|at| !kept(*at)).collect()
}
