//! 公開範囲の計算（`docs/detail.md` の8章）。
//!
//! 値を緩めるのは、次の二つだけ。
//! - [`Scope::loosened_by_person`]：人が本人として緩める。
//! - [`Event::Reread`]：相手の製品で緩んだ分だけ、相手の記録の値を緩める。元にしたものは緩めない。
//!
//! 相手の値を読めないとき（届かない、知らない語、使えない名前）は、覚えている値を更新せず、
//! その対象を返さない（`unavailable`）。すべて不可に置き換えて [`Event::Reread`] に渡してはいけない。
//! 次に正しく読めたときに、相手で可に変わったと見え、守っていた不可が消える。
//! 相手が `withheld` を返したときは、読めなかったのではなく、すべて不可と読めたものとする。

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

use crate::names::names;
use crate::secrets::has_key;

/// 断る理由
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejected {
    /// プロバイダの名前に、英小文字、数字、`-`、`_` のほかの文字があるか、空か、32文字を超えるか、
    /// 鍵の形をしている
    ProviderName,
    /// 読む相手の書き方が違う
    Reader,
    /// 緩めるはずの値に、今より厳しい所がある
    NotLooser,
    /// 会話の値のファイルに、1行もない。1行目は必ずあるので、壊れている
    EmptyConversation,
    /// 同じ対象が、もう入っている
    AlreadyPresent,
    /// KBPの中のものを読み直そうとしたか、KBPの中にないものを直に厳しくしようとした
    WrongTarget,
}

/// プロバイダの名前。`Codex` を通すと、`codex` の不可が効かずに一括の値になるため、使える文字を
/// 限る（約束4章）
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Provider(String);

impl Provider {
    /// 名前は `texts` に置かず、後で消せないので、鍵の形のものは受けない（KBP-30）
    pub fn new(name: &str) -> Result<Self, Rejected> {
        let usable = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b);
        if !(1..=32).contains(&name.len()) || !name.bytes().all(usable) || has_key(name) {
            return Err(Rejected::ProviderName);
        }
        Ok(Self(name.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

names! {
    /// 送ってよいか。小さいほど厳しい
    Permit {
        Deny = "deny",
        Allow = "allow",
    }
    /// 外部へ公開してよいか。小さいほど厳しい
    External {
        None = "none",
        Limited = "limited",
        Public = "public",
    }
}

/// 読む相手
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reader {
    Provider(Provider),
    /// プロバイダの分からないAI。すべてに送れるものだけを読める
    AnyAi,
    /// 索引を作る自動処理。返すときは、値を必ず付ける
    Index,
    Human,
}

impl Reader {
    /// `ai:<プロバイダ>`、`ai`、`index`、`human` を読む
    pub fn parse(text: &str) -> Result<Self, Rejected> {
        match text {
            "ai" => Ok(Self::AnyAi),
            "index" => Ok(Self::Index),
            "human" => Ok(Self::Human),
            _ => match text.strip_prefix("ai:") {
                Some(name) => Provider::new(name).map(Self::Provider),
                None => Err(Rejected::Reader),
            },
        }
    }
}

/// AIに送ってよいか。一括の値と、それと逆の値を持つプロバイダで表すので、同じ意味の値は必ず等しい
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ai {
    all: Permit,
    opposite: BTreeSet<Provider>,
}

impl Ai {
    /// すべて可
    pub const OPEN: Self = Self {
        all: Permit::Allow,
        opposite: BTreeSet::new(),
    };

    /// 同じプロバイダに可と不可の両方があれば、不可にする
    pub fn new(all: Permit, except: impl IntoIterator<Item = (Provider, Permit)>) -> Self {
        let mut table = BTreeMap::new();
        for (provider, permit) in except {
            let kept = table.entry(provider).or_insert(permit);
            *kept = permit.min(*kept);
        }
        table.retain(|_, permit| *permit != all);
        let opposite = table.into_keys().collect();
        Self { all, opposite }
    }

    /// 一括の値。書いていないプロバイダと、後から増えたプロバイダに効く
    pub fn all(&self) -> Permit {
        self.all
    }

    /// 一括の値と違うプロバイダと、その値
    pub fn except(&self) -> impl Iterator<Item = (&Provider, Permit)> {
        self.opposite.iter().map(|p| (p, self.of(p)))
    }

    pub fn of(&self, provider: &Provider) -> Permit {
        match (self.opposite.contains(provider), self.all) {
            (false, all) => all,
            (true, Permit::Deny) => Permit::Allow,
            (true, Permit::Allow) => Permit::Deny,
        }
    }

    /// 見せてよいか。`Human` と `Index` を名乗れる相手かは、呼ぶ側が確かめる
    #[must_use]
    pub fn readable_by(&self, reader: &Reader) -> bool {
        match reader {
            Reader::Provider(provider) => self.of(provider) == Permit::Allow,
            Reader::AnyAi => self.all == Permit::Allow && self.opposite.is_empty(),
            Reader::Index => self.all == Permit::Allow || !self.opposite.is_empty(),
            Reader::Human => true,
        }
    }

    /// 一括の値と、どれかに書かれたすべてのプロバイダに、同じ規則を当てる。
    /// 値の計算はすべてここを通すので、一括の値とプロバイダごとの値で規則が食い違わない
    fn each<const N: usize>(values: [&Self; N], rule: impl Fn([Permit; N]) -> Permit) -> Self {
        let all = rule(values.map(|v| v.all));
        let named = values.iter().flat_map(|v| &v.opposite);
        let opposite = named.filter(|p| rule(values.map(|v| v.of(p))) != all);
        Self {
            all,
            opposite: opposite.cloned().collect(),
        }
    }

    /// 合わせる：プロバイダごとに、一つでも不可なら不可
    #[must_use]
    pub fn combine(&self, other: &Self) -> Self {
        Self::each([self, other], |[a, b]| a.min(b))
    }

    /// `other` を合わせると、新しく不可になる所の多さ。一括の値が不可になるものは、後から増えるプロバイダも含むので、
    /// ほかのどれよりも多い
    pub fn lost_by(&self, other: &Self) -> (bool, isize) {
        let both = self.combine(other);
        let all = self.all > both.all;
        let named = self.opposite.union(&other.opposite);
        let count = named.map(|own| match (all, self.of(own) > both.of(own)) {
            // 一括の値で不可になる中で、可のまま残るもの
            (true, false) if both.of(own) == Permit::Allow => -1,
            (false, true) => 1,
            _ => 0,
        });
        (all, count.sum())
    }
}

/// 公開範囲の値
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Scope {
    pub ai: Ai,
    pub external: External,
}

impl Scope {
    /// すべて可。ほかの値に合わせても、何も変えない
    pub const OPEN: Self = Self {
        ai: Ai::OPEN,
        external: External::Public,
    };

    /// 合わせる：プロバイダごとにも、`external` でも、最も厳しい値にする
    #[must_use]
    pub fn combine(&self, other: &Self) -> Self {
        Self {
            ai: self.ai.combine(&other.ai),
            external: self.external.min(other.external),
        }
    }

    /// 値が `item` のものを送れるどの相手にも、この値のものを送れるか。`external` も、`item` より厳しくないこと
    #[must_use]
    pub fn covers(&self, item: &Self) -> bool {
        item.combine(self) == *item
    }

    /// 一つ以上の値を合わせる。0件では「すべて可」になってしまうので、先頭を必ず受け取る
    #[must_use]
    pub fn combine_all<'a>(first: &Self, rest: impl IntoIterator<Item = &'a Self>) -> Self {
        rest.into_iter()
            .fold(first.clone(), |sum, v| sum.combine(v))
    }

    /// どちらかで可の所を、可にする
    #[must_use]
    pub fn loosest(&self, other: &Self) -> Self {
        Self {
            ai: Ai::each([&self.ai, &other.ai], |[a, b]| a.max(b)),
            external: self.external.max(other.external),
        }
    }

    /// 厳しくする：元で新しく不可になったものだけを、不可にする。ほかは変えない
    fn tighten(&self, change: &Tightening) -> Self {
        self.combine(&change.0)
    }

    /// `before` から新しく不可になった分だけが不可で、ほかは可の値
    #[must_use]
    pub fn denied_since(&self, before: &Self) -> Self {
        Tightening::between(before, self).0
    }

    /// `from` から `to` へ緩む分だけを、今の値に当てた値。`from` で不可で、`to` で可のプロバイダだけを可にする。ほかは今のままで、
    /// `external` も、今より厳しくはならない。`from` より厳しくなっていれば、`external` は変えない
    #[must_use]
    pub fn with_loosened(&self, from: &Self, to: &Self) -> Self {
        let external = match self.external < from.external {
            true => self.external,
            false => self.external.max(to.external),
        };
        let ai = Ai::each([&self.ai, &from.ai, &to.ai], |own| match own {
            [_, Permit::Deny, Permit::Allow] => Permit::Allow,
            [now, ..] => now,
        });
        Self { ai, external }
    }

    /// 人が本人として緩める。自動の処理から呼ばない。今より厳しい所のある値は断る
    pub fn loosened_by_person(&self, to: Self) -> Result<Self, Rejected> {
        if self.combine(&to) == *self {
            Ok(to)
        } else {
            Err(Rejected::NotLooser)
        }
    }
}

/// 元の値の変化のうち、厳しくなった分。緩んだ分は含まない。元にしたものへは、これをそのまま伝える。
/// 中身は、新しく不可になったプロバイダだけが不可で、ほかは可の値。
/// 値の更新と伝えることを別々に行えないように、外には出さない
#[must_use]
struct Tightening(Scope);

impl Tightening {
    fn between(before: &Scope, after: &Scope) -> Self {
        let external = if after.external < before.external {
            after.external
        } else {
            External::Public
        };
        let ai = Ai::each([&before.ai, &after.ai], |pair| match pair {
            [Permit::Allow, Permit::Deny] => Permit::Deny,
            _ => Permit::Allow,
        });
        Self(Scope { ai, external })
    }

    fn is_empty(&self) -> bool {
        self.0 == Scope::OPEN
    }
}

/// 相手の製品の記録の値。相手から最後に読んだ値と、KBPが使う値を一組で持つ。
/// 使う値は、相手の値より緩くならない。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mirror {
    theirs: Scope,
    ours: Scope,
}

impl Mirror {
    fn new(theirs: Scope, ours: &Scope) -> Self {
        Self {
            ours: ours.combine(&theirs),
            theirs,
        }
    }

    /// 相手から最後に読んだ値
    pub fn theirs(&self) -> &Scope {
        &self.theirs
    }

    /// KBPが使う値
    pub fn ours(&self) -> &Scope {
        &self.ours
    }

    /// ふつうの読み直し。相手で変わった所だけを、同じ向きに変える
    fn reread(&mut self, now: Scope) -> Tightening {
        let ai = Ai::each(
            [&self.ours.ai, &self.theirs.ai, &now.ai],
            |[ours, theirs, now]| if theirs == now { ours } else { now },
        );
        // 三段階なので、相手より厳しくしてあれば、相手が緩んでもそのままにする
        let external = if self.ours.external == self.theirs.external {
            now.external
        } else {
            self.ours.external.min(now.external)
        };
        self.ours = Scope { ai, external };
        self.replace_theirs(now)
    }

    /// 相手が控えから戻ったとき。厳しくなる向きだけを取り込む
    fn resync(&mut self, now: Scope) -> Tightening {
        self.ours = self.ours.combine(&now);
        self.replace_theirs(now)
    }

    /// 相手で送れなくしたのに、もう開けず、だれに送れないかが分からないとき。どのAIにも送らない。相手から読んだ値ではないので、使う値だけを
    /// 変える。相手の値も変えると、相手に戻って可と読めたときに、可に変わったとみなして緩む
    fn shut(&mut self) -> Tightening {
        let mut now = self.ours.clone();
        now.ai = Ai::new(Permit::Deny, []);
        let change = Tightening::between(&self.ours, &now);
        self.ours = now;
        change
    }

    /// 伝える変化は、相手の値の前と後の差。使う値が変わらなくても、差があれば伝える
    fn replace_theirs(&mut self, now: Scope) -> Tightening {
        let change = Tightening::between(&self.theirs, &now);
        self.theirs = now;
        change
    }
}

/// 値が変わるきっかけ。相手の値を読めなかったときは、きっかけにしない
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event<K> {
    /// 相手の記録を読んだ
    Reread(K, Scope),
    /// 相手が控えから戻った（`resync`）ので、読み直した
    Resync(K, Scope),
    /// 相手で送れなくした記録が、もう開けない
    Shut(K),
    /// KBPの中のものを、直に厳しくする。渡した値を、今の値に合わせる
    Tighten(K, Scope),
}

/// [`Ledger::apply`] の結果。`records` と `items` を、一度に保存する。
/// 片方だけを保存すると、伝わっていない不可が、次の読み直しでは見つからない
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use = "`records` と `items` を、一度に保存する"]
pub struct Update<K> {
    /// 変わった相手の記録。使う値が同じでも、相手の値が変われば入る
    pub records: BTreeMap<K, Mirror>,
    /// 変わったKBPの中のものと、新しい値
    pub items: BTreeMap<K, Scope>,
    /// きっかけになった対象と、そこから先へ伝えた、新しく不可になった分。ほかは可の値で、
    /// 何も伝えなかった対象は入らない。控えの後の記録に書き、戻すときに、同じ分を伝え直す
    pub spread: BTreeMap<K, Scope>,
    /// 変わった後の台帳。続けて当てるときは、こちらを使う
    pub after: Ledger<K>,
}

/// 相手の記録と、KBPの中のものの値と元。値のないものは入らない。
///
/// [`LedgerBuilder`] で組み立てる。組み立て終えた台帳と、[`Update`] の新しい台帳には、何も足せない。
/// 変化を当てた後に保存済みの知識を足すと、その変化が伝わらず、同じ値を読み直しても見つからないため。
///
/// ```
/// # use kbp_rules::visibility::*;
/// # let open = Scope { ai: Ai::new(Permit::Allow, []), external: External::Public };
/// # let closed = Scope { ai: Ai::new(Permit::Deny, []), external: External::Public };
/// let mut builder = LedgerBuilder::default();
/// builder.insert_record("R", open.clone(), &open)?;
/// builder.insert_item("K", open, ["R"])?;
/// let after = builder.build().apply([Event::Reread("R", closed.clone())])?.after;
/// assert_eq!(after.value(&"K"), Some(&closed));
/// # Ok::<(), Rejected>(())
/// ```
///
/// 変化を当てた後に足すことは、書けない。
///
/// ```compile_fail,E0599
/// # use kbp_rules::visibility::*;
/// # let open = Scope { ai: Ai::new(Permit::Allow, []), external: External::Public };
/// # let closed = Scope { ai: Ai::new(Permit::Deny, []), external: External::Public };
/// let mut builder = LedgerBuilder::default();
/// builder.insert_record("R", open.clone(), &open)?;
/// let mut after = builder.build().apply([Event::Reread("R", closed.clone())])?.after;
/// after.insert_item("K", open, ["R"])?;
/// # Ok::<(), Rejected>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ledger<K> {
    records: BTreeMap<K, Mirror>,
    items: BTreeMap<K, (Scope, BTreeSet<K>)>,
}

/// 保存してあったものから、[`Ledger`] を組み立てる。
///
/// **変わった対象に、直接か間接につながるものを、すべて入れる。** 間のものも、その先のものも要る。
/// 一部だけだと、入れなかったものへ伝わらない。これは型では防げない。
#[derive(Clone, Debug)]
pub struct LedgerBuilder<K>(Ledger<K>);

impl<K> Default for LedgerBuilder<K> {
    fn default() -> Self {
        Self(Ledger {
            records: BTreeMap::new(),
            items: BTreeMap::new(),
        })
    }
}

impl<K: Ord + Clone> LedgerBuilder<K> {
    /// 保存してあった相手の記録を入れる。初めて読むものは、入れずに [`Event::Reread`] で足す
    pub fn insert_record(&mut self, key: K, theirs: Scope, ours: &Scope) -> Result<(), Rejected> {
        self.vacant(&key)?;
        self.0.records.insert(key, Mirror::new(theirs, ours));
        Ok(())
    }

    /// KBPの中のものを入れる。元には、まだ入れていないものも書ける
    pub fn insert_item(
        &mut self,
        key: K,
        value: Scope,
        sources: impl IntoIterator<Item = K>,
    ) -> Result<(), Rejected> {
        self.vacant(&key)?;
        let sources = sources.into_iter().collect();
        self.0.items.insert(key, (value, sources));
        Ok(())
    }

    fn vacant(&self, key: &K) -> Result<(), Rejected> {
        match self.0.value(key) {
            Some(_) => Err(Rejected::AlreadyPresent),
            None => Ok(()),
        }
    }

    /// 組み立てを終える
    #[must_use]
    pub fn build(self) -> Ledger<K> {
        self.0
    }
}

impl<K: Ord + Clone> Ledger<K> {
    /// 持っている対象のすべて
    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.records.keys().chain(self.items.keys())
    }

    /// 相手の記録の値
    pub fn record_of(&self, key: &K) -> Option<&Mirror> {
        self.records.get(key)
    }

    /// KBPが使う値
    pub fn value(&self, key: &K) -> Option<&Scope> {
        let item = self.items.get(key).map(|(value, _)| value);
        item.or_else(|| self.records.get(key).map(Mirror::ours))
    }

    /// 直接か間接に元にしたもの。そのものは入らない。台帳に入れた範囲の中だけをたどる
    pub fn sources_of<'a>(&'a self, key: &'a K) -> BTreeSet<&'a K> {
        let (mut all, mut waiting) = (BTreeSet::new(), Vec::from([key]));
        while let Some(own) = waiting.pop() {
            let next = self.items.get(own).into_iter().flat_map(|own| &own.1);
            waiting.extend(next.filter(|own| *own != key && all.insert(*own)));
        }
        all
    }

    /// きっかけを順に当て、直接か間接に元にしたすべてへ伝える。変わったものと、新しい台帳を返す。
    ///
    /// この台帳は書き換えない。保存に失敗したら、同じきっかけを、もう一度当てればよい。
    /// 断るときは、どのきっかけも当てない。一度に読んだものは、まとめて渡す。
    pub fn apply(&self, events: impl IntoIterator<Item = Event<K>>) -> Result<Update<K>, Rejected> {
        let mut after = self.clone();
        let mut spread: BTreeMap<K, Scope> = BTreeMap::new();
        for event in events {
            let (root, change) = after.step(event)?;
            if !change.is_empty() {
                let own = spread.entry(root).or_insert(Scope::OPEN);
                *own = own.tighten(&change);
            }
        }
        let records = after.records.iter();
        let records = records.filter(|(key, record)| self.records.get(key) != Some(record));
        let records = records.map(|(k, v)| (k.clone(), v.clone())).collect();
        let items = after.items.iter().map(|(key, (value, _))| (key, value));
        let items = items.filter(|(key, value)| self.value(key) != Some(value));
        let items = items.map(|(k, v)| (k.clone(), v.clone())).collect();
        Ok(Update {
            records,
            items,
            spread,
            after,
        })
    }

    /// 前に伝えた「新しく不可になった分」を、そのまま伝え直す。`alone` は、その対象だけに当てる。
    ///
    /// 今の値と比べないので、値が変わらなくても先へ伝わる。合わせるだけなので、順番によらない。
    /// 相手の記録では、使う値だけを変え、相手から最後に読んだ値は変えない
    pub fn replay(&mut self, spread: &BTreeMap<K, Scope>, alone: &BTreeMap<K, Scope>) {
        let mut derived: BTreeMap<K, Vec<K>> = BTreeMap::new();
        for (key, (_, sources)) in &self.items {
            for source in sources {
                derived.entry(source.clone()).or_default().push(key.clone());
            }
        }
        let mut total = spread.clone();
        let mut waiting: Vec<K> = spread.keys().cloned().collect();
        while let Some(key) = waiting.pop() {
            let own = total.get(&key).cloned().unwrap_or(Scope::OPEN);
            for next in derived.get(&key).into_iter().flatten() {
                let sum = total.entry(next.clone()).or_insert(Scope::OPEN);
                let more = sum.combine(&own);
                if *sum != more {
                    *sum = more;
                    waiting.push(next.clone());
                }
            }
        }
        for (key, denied) in total.iter().chain(alone) {
            if let Some((value, _)) = self.items.get_mut(key) {
                *value = value.combine(denied);
            } else if let Some(record) = self.records.get_mut(key) {
                record.ours = record.ours.combine(denied);
            }
        }
    }

    /// 一つを当てて伝え、きっかけになった対象と、伝えた分を返す
    fn step(&mut self, event: Event<K>) -> Result<(K, Tightening), Rejected> {
        let (root, change) = match event {
            Event::Tighten(key, to) => {
                let (value, _) = self.items.get(&key).ok_or(Rejected::WrongTarget)?;
                let change = Tightening::between(value, &value.combine(&to));
                (key, change)
            }
            Event::Reread(key, now) => {
                let change = self.record(&key)?.reread(now);
                (key, change)
            }
            Event::Resync(key, now) => {
                let change = self.record(&key)?.resync(now);
                (key, change)
            }
            Event::Shut(key) => {
                let change = self.record(&key)?.shut();
                (key, change)
            }
        };
        self.spread(&root, &change);
        Ok((root, change))
    }

    /// 相手の記録。覚えていなければ、すべて可から始める。すぐに読んだ値になり、その不可がすべて伝わる
    fn record(&mut self, key: &K) -> Result<&mut Mirror, Rejected> {
        if self.items.contains_key(key) {
            return Err(Rejected::WrongTarget);
        }
        let record = self.records.entry(key.clone());
        Ok(record.or_insert_with(|| Mirror::new(Scope::OPEN, &Scope::OPEN)))
    }

    /// 伝える：`root` の変化を、`root` と、直接か間接に元にしたすべてへ、そのまま当てる
    fn spread(&mut self, root: &K, change: &Tightening) {
        let mut derived: BTreeMap<&K, Vec<&K>> = BTreeMap::new();
        for (key, (_, sources)) in &self.items {
            for source in sources {
                derived.entry(source).or_default().push(key);
            }
        }
        // 値が変わったかに関わらず先へ進み、一度通ったものには戻らない
        let mut reached = BTreeSet::from([root]);
        let mut waiting = Vec::from([root]);
        while let Some(key) = waiting.pop() {
            for next in derived.get(key).into_iter().flatten() {
                if reached.insert(next) {
                    waiting.push(next);
                }
            }
        }
        let reached: BTreeSet<K> = reached.into_iter().cloned().collect();
        for (key, (value, _)) in &mut self.items {
            if reached.contains(key) {
                *value = value.tighten(change);
            }
        }
    }
}

/// 会話の値のファイル。読めなかったときは、これを作らずに書き込みを断る
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Conversation {
    /// 何も書かず、もうある文章や原本から写しただけか、KBPが決めた文。会話の値も、発端も引き継がない
    Copied,
    /// ファイルを渡されていない
    NoFile,
    /// 先頭の行と、残りの行
    Lines(Ai, Vec<Ai>),
}

impl Conversation {
    /// 渡されたファイルの、すべての行の値から作る
    pub fn from_lines(lines: impl IntoIterator<Item = Ai>) -> Result<Self, Rejected> {
        let mut lines = lines.into_iter();
        let first = lines.next().ok_or(Rejected::EmptyConversation)?;
        Ok(Self::Lines(first, lines.collect()))
    }

    /// 発端の今の値 `ai` も合わせる。制限がなければ、変わらない
    #[must_use]
    pub fn with(self, ai: &Ai) -> Self {
        match self {
            own if *ai == Ai::OPEN => own,
            Self::Copied => Self::Copied,
            Self::NoFile => Self::Lines(ai.clone(), Vec::new()),
            Self::Lines(first, mut rest) => {
                rest.push(ai.clone());
                Self::Lines(first, rest)
            }
        }
    }

    /// その値のものを読むと、会話の今の値より厳しくなるか。渡されていなければ、分からないので偽
    pub fn would_tighten(&self, ai: &Ai) -> bool {
        self.now().is_some_and(|now| now.combine(ai) != now)
    }

    /// 会話の今の値。渡されていなければ `None`
    pub fn now(&self) -> Option<Ai> {
        match self {
            Self::Copied | Self::NoFile => None,
            Self::Lines(first, rest) => {
                Some(rest.iter().fold(first.clone(), |sum, own| sum.combine(own)))
            }
        }
    }
}

/// 書いたものの値：自分の値、元にした資料、会話の値のすべての行を合わせる。
/// 会話の値に `external` はないので、`external` は自分の値と元にした資料だけで決まる
#[must_use]
pub fn written_value<'a>(
    own: &Scope,
    sources: impl IntoIterator<Item = &'a Scope>,
    conversation: &Conversation,
) -> Scope {
    let mut value = Scope::combine_all(own, sources);
    if let Conversation::Lines(first, rest) = conversation {
        value.ai = rest
            .iter()
            .fold(value.ai.combine(first), |sum, line| sum.combine(line));
    }
    value
}
