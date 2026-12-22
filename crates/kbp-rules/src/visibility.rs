//! 公開範囲の計算（`docs/detail.md` の8章）。
//!
//! 値を緩めるのは、次の二つだけ。
//! - [`Scope::loosened_by_person`]：人が本人として緩める。
//! - [`Mirror::reread`]：相手の製品で緩んだ分だけ、相手の記録の値を緩める。元にしたものは緩めない。
//!
//! 読めない値（知らない語、使えない名前）は、呼ぶ側が、どのプロバイダにも送れないものとして扱う。

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

/// 断る理由
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejected {
    /// プロバイダの名前に、英小文字、数字、ハイフンのほかの文字があるか、空
    ProviderName,
    /// 読む相手の書き方が違う
    Reader,
    /// 緩めるはずの値に、今より厳しい所がある
    NotLooser,
    /// 会話の値のファイルに、1行もない。1行目は必ずあるので、壊れている
    EmptyConversation,
    /// 同じ対象が、もう入っている
    AlreadyPresent,
}

/// プロバイダの名前。`Codex` を通すと、`codex` の不可が効かずに一括の値になるため、使える文字を限る
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Provider(String);

impl Provider {
    pub fn new(name: &str) -> Result<Self, Rejected> {
        let usable = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
        if name.is_empty() || !name.bytes().all(usable) {
            return Err(Rejected::ProviderName);
        }
        Ok(Self(name.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 送ってよいか。小さいほど厳しい
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Permit {
    Deny,
    Allow,
}

/// 外部へ公開してよいか。小さいほど厳しい
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum External {
    None,
    Limited,
    Public,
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ai {
    all: Permit,
    opposite: BTreeSet<Provider>,
}

impl Ai {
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
}

/// 公開範囲の値
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    pub ai: Ai,
    pub external: External,
}

impl Scope {
    /// 合わせる：プロバイダごとにも、`external` でも、最も厳しい値にする
    #[must_use]
    pub fn combine(&self, other: &Self) -> Self {
        Self {
            ai: self.ai.combine(&other.ai),
            external: self.external.min(other.external),
        }
    }

    /// 一つ以上の値を合わせる。0件では「すべて可」になってしまうので、先頭を必ず受け取る
    #[must_use]
    pub fn combine_all<'a>(first: &Self, rest: impl IntoIterator<Item = &'a Self>) -> Self {
        rest.into_iter()
            .fold(first.clone(), |sum, v| sum.combine(v))
    }

    /// 厳しくする：元で新しく不可になったものだけを、不可にする。ほかは変えない
    #[must_use]
    pub fn tighten(&self, change: &Tightening) -> Self {
        self.combine(&change.0)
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

/// 元の値の変化のうち、厳しくなった分。緩んだ分は含まない。元にしたものへは、これをそのまま伝える
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use = "元にしたものへ伝える"]
pub struct Tightening(Scope); // 新しく不可になったプロバイダだけが不可、ほかは可の値

impl Tightening {
    pub fn between(before: &Scope, after: &Scope) -> Self {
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
}

/// 相手の製品の記録の値。相手から最後に読んだ値と、KBPが使う値を一組で持つ。
/// 使う値は、相手の値より緩くならない。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mirror {
    theirs: Scope,
    ours: Scope,
}

impl Mirror {
    /// 初めて読んだとき
    pub fn first(now: Scope) -> Self {
        Self::stored(now.clone(), &now)
    }

    /// 保存してあった一組から作る
    pub fn stored(theirs: Scope, ours: &Scope) -> Self {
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

    /// ふつうの読み直し。相手で変わった所だけを、同じ向きに変える。返す変化を、元にしたものへ伝える
    pub fn reread(&mut self, now: Scope) -> Tightening {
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

    /// 相手が控えから戻ったとき（`resync`）。厳しくなる向きだけを取り込む。返す変化を、元にしたものへ伝える
    pub fn resync(&mut self, now: Scope) -> Tightening {
        self.ours = self.ours.combine(&now);
        self.replace_theirs(now)
    }

    fn replace_theirs(&mut self, now: Scope) -> Tightening {
        let change = Tightening::between(&self.theirs, &now);
        self.theirs = now;
        change
    }
}

/// KBPの中のものと、それを書く元にしたもの。値と元を一組で持つので、値のないものは入らない
#[derive(Clone, Debug)]
pub struct Derivations<K> {
    items: BTreeMap<K, (Scope, BTreeSet<K>)>,
}

impl<K> Default for Derivations<K> {
    fn default() -> Self {
        Self {
            items: BTreeMap::new(),
        }
    }
}

impl<K: Ord + Clone> Derivations<K> {
    /// 対象を入れる。元には、相手の記録のように、ここに入れていないものも書ける
    pub fn insert(
        &mut self,
        key: K,
        value: Scope,
        sources: impl IntoIterator<Item = K>,
    ) -> Result<(), Rejected> {
        if self.items.contains_key(&key) {
            return Err(Rejected::AlreadyPresent);
        }
        let sources = sources.into_iter().collect();
        self.items.insert(key, (value, sources));
        Ok(())
    }

    pub fn value(&self, key: &K) -> Option<&Scope> {
        self.items.get(key).map(|(value, _)| value)
    }

    /// 伝える：`root` の変化を、直接か間接に元にしたすべてへ、そのまま当てる。変わったものと新しい値を返す。
    ///
    /// 手元の値も書き換える。続けて伝えるときに、古い値で計算した結果が、先の不可を消さないようにするため。
    /// `root` がここにあれば、`root` にも当てる。
    #[must_use = "変わった値を保存する"]
    pub fn propagate(&mut self, root: &K, change: &Tightening) -> BTreeMap<K, Scope> {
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
        let mut changed = BTreeMap::new();
        for (key, (value, _)) in &mut self.items {
            let new = value.tighten(change);
            if reached.contains(key) && new != *value {
                *value = new.clone();
                changed.insert(key.clone(), new);
            }
        }
        changed
    }
}

/// 会話の値のファイル。読めなかったときは、これを作らずに書き込みを断る
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Conversation {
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
