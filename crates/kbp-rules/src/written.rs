//! 新しく書くものの、公開範囲の値と元（`docs/detail.md` の8章「引き継ぎ」）。

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use crate::change::Stricter;
use crate::ids::Ulid;
use crate::objects::{Kind, Obj};
use crate::reason::{Reason, Reject};
use crate::visibility::{Conversation, Scope, written_value};

/// 元にした資料。会話の範囲は、中のTurnのそれぞれとつながる
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Basis {
    first: Obj,
    last: Option<u64>,
}

impl Basis {
    pub fn one(obj: Obj) -> Self {
        Self {
            first: obj,
            last: obj.part(),
        }
    }

    /// 会話の、`from` から `to` までのTurn。範囲になっていなければ `None`
    pub fn turns(thread: Ulid, from: u64, to: u64) -> Option<Self> {
        let first = Obj::new(Kind::Turn, thread, Some(from))?;
        let last = Obj::new(Kind::Turn, thread, Some(to))?.part();
        (from <= to).then_some(Self { first, last })
    }

    /// 初めのもの
    pub fn first(&self) -> Obj {
        self.first
    }

    /// 終わりのものの、版かTurn
    pub fn last(&self) -> Option<u64> {
        self.last
    }

    /// `known`（この範囲の中の、値の分かるもの）にない、初めのもの。範囲は渡された数だけで決まり、とても長い
    /// ことがあるので、中を一つずつは数えない
    pub fn unknown(&self, known: &BTreeMap<Obj, Scope>) -> Option<Obj> {
        let mut next = self.first;
        for own in known.keys() {
            if *own != next {
                break;
            }
            if next.part() == self.last {
                return None;
            }
            next = Obj::new(next.kind(), next.id(), next.part().map(|own| own + 1))?;
        }
        Some(next)
    }
}

/// 新しく書くもの
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct New {
    /// 書き手が決めた値。元と会話の値に合わせて、厳しくなる
    pub own: Scope,
    pub conversation: Conversation,
    /// 後からは足せない
    pub basis: Vec<Basis>,
}

/// 決まった値と、つながる元
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    pub value: Scope,
    pub sources: BTreeSet<Obj>,
}

/// 一度に書くものの値を決める。互いを元にしてもよい。`known` は、もうあるもののうち、範囲の中の、値の分かるものと、
/// 今の値。
///
/// 値を知らない元があれば断る（KBP-8）。
pub fn written<E: From<Reject>>(
    new: &BTreeMap<Obj, New>,
    mut known: impl FnMut(&Basis) -> Result<BTreeMap<Obj, Scope>, E>,
) -> Result<BTreeMap<Obj, Written>, E> {
    let mut all = BTreeMap::new();
    for (obj, own) in new {
        let (mut sources, mut values) = (BTreeSet::new(), Vec::new());
        for basis in &own.basis {
            if new.contains_key(&basis.first) {
                sources.insert(basis.first);
                continue;
            }
            let found = known(basis)?;
            if let Some(source) = basis.unknown(&found) {
                let refs = [source].into();
                let own = Reason::unknown_source(source.kind().name()).into();
                return Err(Reject { refs, ..own }.into());
            }
            let found = found.into_iter().filter(|own| sources.insert(own.0));
            values.extend(found.map(|own| own.1));
        }
        let value = written_value(&own.own, &values, &own.conversation);
        all.insert(*obj, Written { value, sources });
    }
    // 一緒に書く元の値を、変わらなくなるまで合わせる。厳しくなるだけなので、必ず止まり、
    // 並びによらず同じ値になる
    loop {
        let mut changed = false;
        for obj in new.keys() {
            let own = &all[obj];
            let sources = own.sources.iter().filter_map(|source| all.get(source));
            let value = Scope::combine_all(&own.value, sources.map(|source| &source.value));
            if let Some(own) = all.get_mut(obj).filter(|own| own.value != value) {
                (own.value, changed) = (value, true);
            }
        }
        if !changed {
            return Ok(all);
        }
    }
}

/// 書き手が決めた値より、厳しくしたこと。会話の値と、元のそれぞれについて返す
pub(crate) fn stricter<E>(
    new: &New,
    mut known: impl FnMut(&Basis) -> Result<BTreeMap<Obj, Scope>, E>,
) -> Result<Vec<Stricter>, E> {
    let mut all = Vec::new();
    let mut note = |basis, value: Scope| {
        let denied = value.denied_since(&new.own);
        if denied != Scope::OPEN {
            all.push(Stricter {
                basis,
                made: None,
                denied,
            });
        }
    };
    note(None, written_value(&new.own, [], &new.conversation));
    for (at, own) in new.basis.iter().enumerate() {
        // 箇所だけが違うものも、同じ元とみなす
        if new.basis[..at].contains(own) {
            continue;
        }
        let mut sum = new.own.clone();
        for own in known(own)?.values() {
            sum = sum.combine(own);
        }
        note(Some(at), sum);
    }
    Ok(all)
}
