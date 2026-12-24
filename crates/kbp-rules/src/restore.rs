//! 控えから戻すときの判断（`docs/detail.md` の9章「控えから戻す」）。
//!
//! 今のDBにある対象は今のDBで、ほかは控えの後の記録で補う。今のDBが読めても、記録は要る。古い控えに
//! 戻した後で新しい控えに戻すと、今のDBにない対象が、控えから戻ってくるため。

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

use crate::actors::{Actor, ActorKind, Actors, By, Named, Origin};
use crate::change::Request;
use crate::ids::{Time, Ulid};
use crate::objects::Obj;
use crate::reason::{Reason, Reject};
use crate::visibility::{Ledger, Scope};

/// 2026年1月1日0時（UTC）。記録で確かめられないときの番号は、どの控えから戻しても、ここから数える
const START: u64 = 1_767_225_600_000;
/// 1秒に進める番号。同じ対象の番号は、平均でこれより速く進まないものとする
const PER_SECOND: u64 = 10;

/// 文章の、消した回数と、今の中身の照合値
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Text {
    pub erasures: u32,
    pub body: [u8; 32],
}

/// 控えか、今のDBが持つもの
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contents {
    pub ledger: Ledger<Obj>,
    pub texts: BTreeMap<Ulid, Text>,
    /// 使った最も大きい番号
    pub number: u32,
    /// 対象ごとの、最後に使った番号。鍵の意味は、保存の側が決める
    pub numbers: BTreeMap<String, u32>,
}

/// 控えが指す行より後の行の全部。どれも合わせるだけなので、順番は要らない
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Later {
    /// 元にしたすべてへ伝える
    pub tightened: BTreeMap<Obj, Scope>,
    /// その対象だけに効く
    pub alone: BTreeMap<Obj, Scope>,
    pub redacted: BTreeSet<Ulid>,
}

impl Later {
    pub fn add(
        &mut self,
        tightened: &BTreeMap<Obj, Scope>,
        alone: &BTreeMap<Obj, Scope>,
        redacted: impl IntoIterator<Item = Ulid>,
    ) {
        for (all, more) in [(&mut self.tightened, tightened), (&mut self.alone, alone)] {
            for (obj, own) in more {
                let sum = all.entry(*obj).or_insert(Scope::OPEN);
                *sum = sum.combine(own);
            }
        }
        self.redacted.extend(redacted);
    }
}

/// 判断に要ること
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Given {
    pub backup: Contents,
    /// 今のDBが読めなければ `None`
    pub current: Option<Contents>,
    /// 控えが指す行が、使い続けている記録になければ `None`
    pub later: Option<Later>,
    /// 今のDBが古い写しに替わっていれば、今のDBが指す行より後の行の全部。確定の前に落ちた行でも、
    /// 見分けられないので同じにする
    pub unseen: Option<Later>,
    /// 今のDBが古く、その後の行のすべては分からないか。今のDBにあるものも、確かめられない
    pub doubtful: bool,
    /// 今のDBにだけ残る、記録に書けなかった不可
    pub unwritten: BTreeMap<Obj, Scope>,
    /// 控えと、残っている記録から分かる、最も大きい、使ってよい番号の上限
    pub limit: u32,
    /// 控えを作った日時と、今
    pub made: Time,
    pub now: Time,
}

/// 対象の、戻した後の値。相手の記録では、相手から最後に読んだ値も決める
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Value {
    pub ours: Scope,
    pub theirs: Option<Scope>,
}

/// 文章の直し方
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    /// 今のDBの内容に替える
    Current,
    /// 全体を消す
    Erase,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// 控えにある対象のすべて
    pub values: BTreeMap<Obj, Value>,
    /// 直す文章だけ
    pub texts: BTreeMap<Ulid, Fix>,
    /// `numbers` にない対象では、ここまでの番号を、もう使ったものとする
    pub floor: u32,
    /// 対象ごとの、最後に使った番号。控えにない対象のものも残す
    pub numbers: BTreeMap<String, u32>,
    /// 番号を、今のDBから正確に引き継いだか
    pub carried: bool,
    /// 戻すこと自体で不可になる分。書き戻す前に、記録へ書く。その対象だけに効く
    pub alone: BTreeMap<Obj, Scope>,
    /// 今のDBにあり、控えにはない、KBPのもの
    pub lost: Vec<Obj>,
    /// 今のDBでも記録でも補えない対象と文章。一つでもあれば、承知していなければ止める（KBP-34）
    pub unknown: Vec<Obj>,
    pub unknown_texts: Vec<Ulid>,
}

/// 引き継いだ上限と、時刻から決まる番号の、大きい方。控えを作った日時からの差で決めると、日時の違う控えを
/// 順に使ったときに、番号が前へ戻る（KBP-33）
pub fn by_clock(limit: u32, now: Time) -> Option<u64> {
    let passed = now.0.checked_sub(START)?;
    Some(u64::from(limit).max(passed / (1000 / PER_SECOND)))
}

/// 記録で確かめられないときの、番号の始まり
fn started(limit: u32, made: Time, now: Time) -> Result<u32, Reason> {
    let own = by_clock(limit, now).filter(|_| now >= made);
    let own = own.ok_or(Reason::ClockBehind)?;
    // 今の約束（COMMON-CONTRACT.md 5章の「日数に1を足した数の10万倍」）も下回らない。短い間に続けて戻すと、
    // かえって番号が重なり得る。約束の式が `by_clock` の形に変わったら、次の1行を消す
    let own = own.max(u64::from(limit) + ((now.0 - made.0) / 86_400_000 + 1) * 100_000);
    own.try_into().map_err(|_| Reason::NumbersRunOut)
}

/// 何をどこから直すかを決める。断るのは、番号が足りなくなるときと、時計が戻っていて番号を決められないときだけ
pub fn plan(given: &Given) -> Result<Plan, Reason> {
    let mut current = given.current.clone();
    if let (Some(current), Some(unseen)) = (&mut current, &given.unseen) {
        current.ledger.replay(&unseen.tightened, &unseen.alone);
    }
    let (backup, current) = (&given.backup, current.as_ref());
    let behind = given.unseen.is_some();
    let mut ledger = backup.ledger.clone();
    if let Some(later) = &given.later {
        // 今のDBにある対象にも当てる。その先に、今のDBにない対象があるかもしれない
        ledger.replay(&later.tightened, &later.alone);
    }
    ledger.replay(&given.unwritten, &BTreeMap::new());
    let before = |obj: &Obj| current?.ledger.value(obj);
    if given.later.is_none() {
        // 記録がなくても、今のDBで元が厳しくなっていれば、控えから戻ってくるものへ伝える
        let since = |obj: &Obj| Some((*obj, before(obj)?.denied_since(backup.ledger.value(obj)?)));
        let since = backup.ledger.keys().filter_map(since);
        let since = since.filter(|(_, own)| *own != Scope::OPEN).collect();
        ledger.replay(&since, &BTreeMap::new());
    }
    let (mut values, mut alone, mut unknown) = (BTreeMap::new(), BTreeMap::new(), Vec::new());
    for obj in backup.ledger.keys() {
        let (Some(held), Some(noted)) = (backup.ledger.value(obj), ledger.value(obj)) else {
            continue;
        };
        let now = before(obj);
        let ours = now.map_or_else(|| noted.clone(), |now| held.combine(now));
        // 今のDBになければ、控えの後に読んだ値は分からない。すべて可から始めれば、次の読み直しで、
        // 相手の今の不可がすべて伝わる
        let theirs = backup.ledger.record_of(obj).map(|_| {
            let now = current.and_then(|own| own.ledger.record_of(obj));
            now.map_or(Scope::OPEN, |now| now.theirs().clone())
        });
        // 今のDBに当てた行は、後の控えより前のものかもしれない
        let denied = ours.denied_since(now.filter(|_| !behind).unwrap_or(&Scope::OPEN));
        if denied != Scope::OPEN {
            alone.insert(*obj, denied);
        }
        if (now.is_none() || given.doubtful) && given.later.is_none() {
            unknown.push(*obj);
        }
        values.insert(*obj, Value { ours, theirs });
    }

    let (mut texts, mut unknown_texts) = (BTreeMap::new(), Vec::new());
    for (id, held) in &backup.texts {
        if given.doubtful && given.later.is_none() {
            unknown_texts.push(*id);
        }
        let now = current.and_then(|own| own.texts.get(id));
        let unseen = given.unseen.as_ref();
        match (now, &given.later) {
            (Some(_), _) if unseen.is_some_and(|own| own.redacted.contains(id)) => {
                texts.insert(*id, Fix::Erase);
            }
            (Some(now), _) if now == held => {}
            (Some(now), _) if now.erasures > held.erasures => {
                texts.insert(*id, Fix::Current);
            }
            // 別々に消した。どちらで消した所も残さない
            (Some(_), _) => drop(texts.insert(*id, Fix::Erase)),
            (None, Some(later)) if later.redacted.contains(id) => {
                texts.insert(*id, Fix::Erase);
            }
            (None, Some(_)) => {}
            (None, None) if !given.doubtful => unknown_texts.push(*id),
            (None, None) => {}
        }
    }

    let sure = unknown.is_empty() && unknown_texts.is_empty();
    if !sure || behind {
        // 今のDBの値を引き継ぐと、次の読み直しが「変わっていない」と見え、控えから戻って
        // きたものへ、相手の今の不可が伝わらない
        let theirs = values.values_mut().filter_map(|own| own.theirs.as_mut());
        theirs.for_each(|own| *own = Scope::OPEN);
    }
    let floor = match current {
        Some(current) if sure && !behind => current.number.max(backup.number),
        _ if sure => given.limit,
        _ => started(given.limit, given.made, given.now)?,
    };
    let carried = current.is_some() && sure && !behind;
    let mut numbers = backup.numbers.clone();
    let now = current.map(|own| &own.numbers);
    for key in now.into_iter().flat_map(BTreeMap::keys) {
        numbers.entry(key.clone()).or_default();
    }
    for (key, last) in &mut numbers {
        // 今のDBで分からない対象は、控えの後に、どこまで使ったか分からない
        *last = match now.and_then(|own| own.get(key)).filter(|_| carried) {
            Some(now) => *now.max(last),
            None => floor,
        };
    }
    let own = current.into_iter().flat_map(|own| own.ledger.keys());
    let lost = own.filter(|obj| obj.kind().is_own() && !values.contains_key(obj));
    Ok(Plan {
        texts,
        floor,
        numbers,
        carried,
        alone,
        lost: lost.copied().collect(),
        unknown,
        unknown_texts,
        values,
    })
}

/// 戻してよい人かを、今のDBで、読めなければ控えで確かめ、控えの中でのその人を返す。
/// 戻した後は、控えの担当だけが残る
pub fn restorer(
    current: Option<&Actors>,
    backup: &Actors,
    named: Named,
    request: &Request,
) -> Result<By, Reject> {
    let mut actors = current.unwrap_or(backup).clone();
    let caller = actors.caller(named, request.checked)?;
    caller.person().map_err(|reason| match reason {
        Reason::NeedsPerson => Reason::RestoreNeedsPerson,
        other => other,
    })?;
    actors.begin(&caller, request)?;
    let By::Name(id) = caller.by else {
        return Ok(caller.by);
    };
    let name = match actors.all.get(&id).map(|own| &own.origin) {
        Some(Origin::Kbp { name, .. }) => name.as_ref(),
        _ => None,
    };
    let same = name.and_then(|name| backup.named(name));
    let same = same.filter(|own| own.kind == ActorKind::Person);
    same.map(Actor::by)
        .ok_or(Reason::RestorerNotInBackup.into())
}
