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
use crate::objects::{LARGEST, Obj};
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
    pub number: u64,
    /// 対象ごとの、最後に使った番号。鍵の意味は、保存の側が決める
    pub numbers: BTreeMap<String, u64>,
}

/// 消した文章の、消した回数と、持ち主。戻すと、持ち主がDBに残らないことがある
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Gone {
    pub erasures: u32,
    pub of: Vec<Obj>,
}

/// 消した写しのファイル。控えの台帳を、実際のファイルと合う照合値にするために残す
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Copied {
    /// `archive/` の中の名前
    pub file: String,
    /// 何回目の消去か。台帳に合うものと認めないファイルでは0
    pub erasures: u32,
    pub sha256: String,
    pub bytes: u64,
    /// このファイルを指す資料
    pub of: Vec<Obj>,
}

/// 控えが指す行より後の行の全部。どれも合わせるだけなので、順番は要らない
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Later {
    /// 元にしたすべてへ伝える
    pub tightened: BTreeMap<Obj, Scope>,
    /// その対象だけに効く
    pub alone: BTreeMap<Obj, Scope>,
    pub redacted: BTreeMap<Ulid, Gone>,
    pub copies: BTreeSet<Copied>,
}

impl Later {
    pub fn add(
        &mut self,
        tightened: &BTreeMap<Obj, Scope>,
        alone: &BTreeMap<Obj, Scope>,
        redacted: &BTreeMap<Ulid, Gone>,
    ) {
        for (all, more) in [(&mut self.tightened, tightened), (&mut self.alone, alone)] {
            for (obj, own) in more {
                let sum = all.entry(*obj).or_insert(Scope::OPEN);
                *sum = sum.combine(own);
            }
        }
        for (id, own) in redacted {
            let known = self.redacted.entry(*id).or_default();
            if known.erasures < own.erasures {
                *known = own.clone();
            }
        }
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
    /// 記録の読める行にある、消した文章。記録がそろっていなくても当てる。戻るより、消しすぎる方を選ぶ
    pub redacted: BTreeMap<Ulid, Gone>,
    /// 控えが、古いと分かった後のDBから作られ、`later` の前にも、当てていない行があるかもしれないか
    pub partial: bool,
    /// 今のDBが古い写しに替わっていれば、今のDBが指す行より後の行の全部。確定の前に落ちた行でも、
    /// 見分けられないので同じにする
    pub unseen: Option<Later>,
    /// 今のDBが古く、その後の行のすべては分からないか。今のDBにあるものも、確かめられない
    pub doubtful: bool,
    /// 今のDBにだけ残る、記録に書けなかった不可
    pub unwritten: BTreeMap<Obj, Scope>,
    /// 控えにあるGitの文書の、戻した後の登録から決まる値
    pub documents: BTreeMap<Obj, Scope>,
    /// 控えと、残っている記録から分かる、最も大きい、使ってよい番号の上限
    pub limit: u64,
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

/// 控えにある文章 `held` の直し方。直さなくてよければ `None`。`now` は今のDBのもの、`unseen` は今のDBが反映していない行、
/// `noted` は記録の読める行にある、消した回数
pub fn fix(held: &Text, now: Option<&Text>, unseen: u32, noted: u32) -> Option<Fix> {
    match now {
        Some(now) if unseen > now.erasures.max(held.erasures) => Some(Fix::Erase),
        Some(now) if now == held => None,
        Some(now) if now.erasures > held.erasures => Some(Fix::Current),
        // 控えのファイルは、消した後に直してある。まだ消していない今のDBより、多く消してある
        Some(now) if now.erasures == 0 && held.erasures > 0 => None,
        // 別々に消した。どちらで消した所も残さない
        Some(_) => Some(Fix::Erase),
        // 回数が足りていれば、もう一度は消さない。一部だけを消した文章の、残りまで消さないため
        None if noted > held.erasures => Some(Fix::Erase),
        None => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// 控えにある対象のすべて
    pub values: BTreeMap<Obj, Value>,
    /// 直す文章だけ
    pub texts: BTreeMap<Ulid, Fix>,
    /// `numbers` にない対象では、ここまでの番号を、もう使ったものとする
    pub floor: u64,
    /// 対象ごとの、最後に使った番号。控えにない対象のものも残す
    pub numbers: BTreeMap<String, u64>,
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

/// 記録で確かめられないときの、番号の始まり。引き継いだ上限と、時刻から決まる番号の、大きい方。控えを作った
/// 日時からの差で決めると、日時の違う控えを順に使ったときに、番号が前へ戻る（KBP-33）
fn started(limit: u64, made: Time, now: Time) -> Result<u64, Reason> {
    let passed = now.0.checked_sub(START).filter(|_| now >= made);
    let own = passed.ok_or(Reason::ClockBehind)? / (1000 / PER_SECOND);
    Some(own.max(limit))
        .filter(|own| *own <= LARGEST)
        .ok_or(Reason::NumbersRunOut)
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
    // 控えの後のことが、すべて分かるか
    let whole = given.later.is_some() && !given.partial;
    let (mut values, mut unknown) = (BTreeMap::new(), Vec::new());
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
        if (now.is_none() || given.doubtful) && !whole {
            unknown.push(*obj);
        }
        values.insert(*obj, Value { ours, theirs });
    }

    let (mut texts, mut unknown_texts) = (BTreeMap::new(), Vec::new());
    for (id, held) in &backup.texts {
        let now = current.and_then(|own| own.texts.get(id));
        if (now.is_none() || given.doubtful) && !whole {
            unknown_texts.push(*id);
        }
        let erasures = |all: &BTreeMap<Ulid, Gone>| all.get(id).map_or(0, |own| own.erasures);
        let unseen = given.unseen.as_ref();
        let unseen = unseen.map_or(0, |own| erasures(&own.redacted));
        let noted = erasures(&given.redacted);
        if let Some(fix) = fix(held, now, unseen, noted) {
            texts.insert(*id, fix);
        }
    }

    let sure = unknown.is_empty() && unknown_texts.is_empty();
    if !sure || behind {
        // 今のDBの値を引き継ぐと、次の読み直しが「変わっていない」と見え、控えから戻って
        // きたものへ、相手の今の不可が伝わらない
        let theirs = values.values_mut().filter_map(|own| own.theirs.as_mut());
        theirs.for_each(|own| *own = Scope::OPEN);
    }
    settle_documents(&backup.ledger, &given.documents, &mut values);
    let mut alone = BTreeMap::new();
    for (obj, own) in &values {
        // 今のDBに当てた行は、後の控えより前のものかもしれない
        let now = before(obj).filter(|_| !behind);
        let denied = own.ours.denied_since(now.unwrap_or(&Scope::OPEN));
        if denied != Scope::OPEN {
            alone.insert(*obj, denied);
        }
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

/// 文書の値を、戻した後の登録のとおりにし、新しく不可になる分だけを、元にしたすべてへ伝える
fn settle_documents(
    ledger: &Ledger<Obj>,
    documents: &BTreeMap<Obj, Scope>,
    values: &mut BTreeMap<Obj, Value>,
) {
    let mut spread = BTreeMap::new();
    for (obj, to) in documents {
        let theirs = values.get(obj).and_then(|own| own.theirs.as_ref());
        let denied = to.denied_since(theirs.unwrap_or(&Scope::OPEN));
        if denied != Scope::OPEN {
            spread.insert(*obj, denied);
        }
    }
    // 控えの値はもう合わせてあるので、控えの台帳に当てた値を合わせれば、伝わった分だけが加わる
    let mut ledger = ledger.clone();
    ledger.replay(&spread, &BTreeMap::new());
    for (obj, own) in values {
        if let Some(to) = documents.get(obj) {
            (own.ours, own.theirs) = (to.clone(), Some(to.clone()));
        } else if let Some(spread) = ledger.value(obj) {
            own.ours = own.ours.combine(spread);
        }
    }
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
