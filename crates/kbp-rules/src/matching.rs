//! 照合（`docs/detail.md` の5章）。題や目的の文から語を拾い、当てはまる知識を、理由を添えて並べる。
//!
//! 文字をそろえる（NFKCと小文字）のは、呼ぶ側が行い、そろえたものを [`Word::even`] と [`Asked::text`] に入れる。
//! 渡すのは、読む相手に送れるものだけ（KBP-11）。

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Reverse;

use crate::change::Field;
use crate::ids::Ulid;
use crate::knowledge::{Impact, Support, Work};
use crate::names::names;
use crate::objects::Obj;
use crate::visibility::Ai;

/// 作業の種類の、名前、説明、例と、文から拾う初めの語（「、」で区切る）
pub struct Kind {
    pub work: Work,
    pub label: &'static str,
    pub about: &'static str,
    pub example: &'static str,
    words: &'static str,
}

impl Kind {
    pub fn words(&self) -> impl Iterator<Item = &'static str> {
        self.words.split('、')
    }
}

macro_rules! kinds {
    ($($work:ident: $label:literal, $about:literal, $example:literal, $words:literal;)+) => {
        /// 約束で決めた14個
        pub const KINDS: [Kind; Work::ALL.len()] = [$(Kind {
            work: Work::$work, label: $label, about: $about, example: $example, words: $words,
        }),+];
    };
}

kinds! {
    Research: "調査", "分からないことを調べ、事実と出典をそろえる。候補の比較も含む", "字幕を読み取る道具を比べる",
        "調査、調べ、洗い出、把握、比較、比べ、選定、原因を探、research、investigate、investigation、survey、compare、comparison、explore";
    Design: "設計", "作る前に、形、分担、守る決まりを決める", "画面の構成と保存の形を決める",
        "設計、仕様、方式を決、契約を、決まりを、design、spec、specification、architecture";
    Build: "実装", "新しい機能や道具を作る、今あるものに足す", "検索の画面を足す",
        "実装、作る、作成、追加、足す、加える、組み込、つなぐ、対応、できるように、処理を書、コードを書、build、implement、implementation、add、create、integrate";
    Fix: "修正", "期待と違う動きの原因を突き止めて直す", "書き出すと字幕が遅れるのを直す",
        "修正、直す、直し、不具合、修復、是正、防ぐ、誤り、壊れ、fix、fixes、bug、repair、broken";
    Improve: "改良", "できることを変えずに、速く、軽く、分かりやすくする", "起動を速くする。使わない機能を除く",
        "改良、整理、簡素、高速、速く、軽く、短縮、削減、減らす、共通化、最適化、外す、除く、削除、improve、refactor、simplify、optimize、speed up、reduce、remove、clean up、cleanup";
    Test: "試験", "決めたとおりに動くかを確かめる", "配る前に一通り動かす",
        "試験、テスト、検証、確かめ、確認、リハーサル、test、tests、testing、verify、validate、validation、rehearsal";
    Measure: "計測", "速さ、量、精度、良し悪しを数で表す", "二つの方式の精度を測る",
        "計測、測定、測る、評価、採点、精度、実測、ベンチ、measure、measurement、benchmark、evaluate、evaluation、accuracy";
    Review: "レビュー", "ほかの人やAIが作ったものを、基準と照らして確かめる", "設計書を点検する",
        "レビュー、点検、監査、査読、review、audit、inspect";
    Migrate: "移行", "データや仕組みを、新しい場所や形に移す", "記録を新しい製品へ移す",
        "移行、移す、移設、引き継、切り替え、載せ替え、合わせる、migrate、migration、switch over";
    Configure: "設定", "道具を入れる、設定や権限を変える、環境を整える", "新しいPCで開発できるようにする",
        "設定、環境、インストール、導入、権限、許可、configure、configuration、setup、set up、install、settings、permission、permissions";
    Release: "公開", "版を決めて配る、使える場所に出す、外へ見せる", "新しい版を配る。動画を公開する",
        "公開、配備、配布、リリース、昇格、release、publish、deploy、deployment、distribute";
    Operate: "運用", "動いているものを見守り、止まったら戻す。控えと復元も含む", "止まったサーバーを戻す",
        "運用、監視、見張、復旧、再起動、障害、控え、バックアップ、復元、清掃、operate、operation、monitor、recover、recovery、restart、outage、backup、back up、restore";
    Write: "執筆", "説明書、報告、論文、記事などの文章を書く、直す", "使い方の説明を書く",
        "執筆、文書、手順書、説明、案内、ガイド、論文、記事、write、document、documentation、docs、manual、guide、paper、article";
    Produce: "制作", "動画、画像、音声、台本、ゲームの素材などを作る", "動画の台本を作る",
        "制作、台本、脚本、収録、撮影、演出、作画、作曲、素材を、場面を、produce、screenplay、storyboard、recording、compose、illustration";
}

/// 語と、比べるために文字をそろえたもの
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    pub word: String,
    pub even: String,
}

/// 照らす文と、指定された種類と語
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    /// 文字をそろえた文
    pub text: String,
    pub works: Vec<Work>,
    pub topics: Vec<Word>,
}

/// 有効な知識の今の版の、照らす所
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Condition {
    pub obj: Obj,
    pub ai: Ai,
    pub topics: Vec<Word>,
    pub cues: Vec<Word>,
    pub works: Vec<Work>,
    /// 環境の条件があるか
    pub env: bool,
    pub impact: Impact,
    pub support: Support,
}

/// 対象の語 `topic`（文字をそろえたもの）の同義語と、足した変更案の版
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Synonym {
    pub topic: String,
    pub word: Word,
    pub of: Obj,
    pub ai: Ai,
}

/// 語を結ぶ先。対象の語は、比べるときは文字をそろえたもの
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Axis {
    Topic(String),
    Work(Work),
}

/// 語の結び付きの先と、足した変更案の版と値。作業の種類の、初めの語なら `None`
pub type Bound = (Axis, Option<(Obj, Ai)>);

/// 照らす相手。どれも、読む相手に送れるものだけ
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dictionary {
    /// 作業の種類を拾う初めの語。種類ごとに、拾う順
    pub works: Vec<(Work, Word)>,
    /// 変更案で足した、作業の種類を拾う語。`topic` は種類の記号で、語の文字の順
    pub taught: Vec<Synonym>,
    /// 語の文字の順
    pub synonyms: Vec<Synonym>,
    pub known: Vec<Condition>,
}

/// 語を拾った訳
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// 文の中で当たったか、指定された語
    pub word: String,
    /// 変更案で足した語で当たったなら、文字をそろえたもの
    pub synonym: Option<String>,
}

/// 拾った語
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picked {
    /// 種類の記号ごと
    pub works: BTreeMap<&'static str, Hit>,
    pub topics: BTreeMap<String, Hit>,
}

/// 語を、名前か同義語に持つ対象の語
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tied {
    pub topic: Word,
    /// 結び付きを示すときに、会話の値のファイルに書く参照と値。すべて可のものは入れない
    pub told: Vec<(Obj, Ai)>,
    /// 文字をそろえると同じ語を、対象の語に持つ知識の今の版と値
    pub users: Vec<(Obj, Ai)>,
}

/// 当てはまる知識と、合った項目
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found<'a> {
    pub own: &'a Condition,
    /// 「一致」か。ほかは「要確認」
    pub full: bool,
    pub topics: Vec<&'a str>,
    pub cues: Vec<&'a str>,
    pub works: Vec<Work>,
    /// 作業の種類が合うか、種類を問わない
    pub fits: bool,
}

names! {
    /// 照合例の側
    Side {
        /// 出るべき作業
        Show = "show",
        /// 出るべきでない作業
        Hide = "hide",
    }
}

impl Side {
    pub fn field(self) -> Field {
        match self {
            Self::Show => Field::Show,
            Self::Hide => Field::Hide,
        }
    }
}

/// 知識に付いた、外していない照合例。IDは、足した変更案の版の、文のID
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Example {
    pub id: Ulid,
    pub side: Side,
    pub text: String,
}

/// `text` が語 `word` で始まるか。どちらも、文字をそろえたもの。英字で始まるか終わる語は、その外側に英字が続かないときだけ。
/// `before` は、`text` の前の字
fn starts(before: Option<char>, text: &str, word: &str) -> bool {
    let letter = |own: Option<char>| own.is_some_and(|own| own.is_ascii_lowercase());
    text.strip_prefix(word).is_some_and(|after| {
        let head = letter(word.chars().next()) && letter(before);
        let tail = letter(word.chars().next_back()) && letter(after.chars().next());
        !head && !tail
    })
}

/// 文に語があるか。どちらも、文字をそろえたもの
pub fn has(text: &str, word: &str) -> bool {
    let mut before = None;
    let mut all = text.char_indices();
    word.is_empty()
        || all.any(|(at, own)| {
            let before = before.replace(own);
            starts(before, &text[at..], word)
        })
}

/// 語を引く索引。一つの辞書で、いくつもの文を照らすときに使い回す
pub struct Index<'a> {
    /// 文にあるかを見る語と、初めの字ごとの、語の長さ
    words: BTreeSet<&'a str>,
    sizes: BTreeMap<char, BTreeSet<usize>>,
    /// 作業の種類を拾う語と、変更案で足したものか。拾う順
    works: Vec<(&'static str, &'a Word, bool)>,
    known: &'a [Condition],
    /// 文字をそろえた語ごとの、対象の語の名前と、それを同義語に持つ対象の語（文字をそろえたもの）
    names: BTreeMap<&'a str, BTreeSet<&'a str>>,
    topics: BTreeMap<&'a str, BTreeSet<&'a str>>,
    /// 対象の語（文字をそろえたもの）の同義語を、辞書の順に
    synonyms: BTreeMap<&'a str, Vec<&'a Word>>,
    /// 対象の語の名前と、場面の語（文字をそろえたもの）を持つ知識
    named: BTreeMap<&'a str, Vec<usize>>,
    cued: BTreeMap<&'a str, Vec<usize>>,
}

impl<'a> Index<'a> {
    pub fn new(all: &'a Dictionary) -> Self {
        let taught = all.taught.iter().filter_map(|own| {
            let work = Work::from_name(&own.topic)?;
            Some((work.name(), &own.word, true))
        });
        let works = all.works.iter().map(|own| (own.0.name(), &own.1, false));
        let mut own = Self {
            words: BTreeSet::new(),
            sizes: BTreeMap::new(),
            works: works.chain(taught).collect(),
            known: &all.known,
            names: BTreeMap::new(),
            topics: BTreeMap::new(),
            synonyms: BTreeMap::new(),
            named: BTreeMap::new(),
            cued: BTreeMap::new(),
        };
        for (known, at) in all.known.iter().zip(0..) {
            for topic in &known.topics {
                own.names
                    .entry(&topic.even)
                    .or_default()
                    .insert(&topic.word);
                own.named.entry(&topic.word).or_default().push(at);
            }
            for cue in &known.cues {
                own.cued.entry(&cue.even).or_default().push(at);
            }
        }
        for one in &all.synonyms {
            let (topic, word) = (&*one.topic, &*one.word.even);
            own.topics.entry(word).or_default().insert(topic);
            own.synonyms.entry(topic).or_default().push(&one.word);
        }
        let words = own
            .names
            .keys()
            .chain(own.topics.keys())
            .chain(own.cued.keys());
        let words = words
            .copied()
            .chain(own.works.iter().map(|own| &*own.1.even));
        own.words = words.collect();
        for word in &own.words {
            if let Some(head) = word.chars().next() {
                own.sizes.entry(head).or_default().insert(word.len());
            }
        }
        own
    }

    /// 文にある語
    fn within(&self, text: &str) -> BTreeSet<&'a str> {
        let mut found: BTreeSet<&str> = self.words.get("").copied().into_iter().collect();
        let mut before = None;
        for (at, own) in text.char_indices() {
            let sizes = self.sizes.get(&own).into_iter().flatten();
            let here = sizes.filter_map(|size| self.words.get(text.get(at..at + size)?));
            found.extend(here.filter(|word| starts(before, &text[at..], word)));
            before = Some(own);
        }
        found
    }

    /// 拾った語と、当てはまる知識を、並べて返す。点数は使わない。合わない知識をいくつ足しても、変わらない（KBP-13）
    pub fn matched(&self, asked: &Asked) -> (Picked, Vec<Found<'a>>) {
        let within = self.within(&asked.text);
        let picked = self.pick(asked, &within);
        let named = picked
            .topics
            .keys()
            .filter_map(|own| self.named.get(&**own));
        let cued = within.iter().filter_map(|own| self.cued.get(own));
        let near: BTreeSet<usize> = named.chain(cued).flatten().copied().collect();
        let found = near.into_iter().map(|at| {
            let own = &self.known[at];
            let topics = own.topics.iter().map(|own| &*own.word);
            let topics: Vec<_> = topics
                .filter(|own| picked.topics.contains_key(*own))
                .collect();
            let cues = own.cues.iter().filter(|own| within.contains(&*own.even));
            let cues: Vec<_> = cues.map(|own| &*own.word).collect();
            let works = own.works.iter().copied();
            let works: Vec<_> = works
                .filter(|own| picked.works.contains_key(own.name()))
                .collect();
            let fits = !works.is_empty() || own.works.is_empty();
            Found {
                own,
                full: !topics.is_empty() && fits && !own.env,
                topics,
                cues,
                works,
                fits,
            }
        });
        let mut found: Vec<_> = found.collect();
        found.sort_by_key(|own| {
            let count = own.topics.len() + own.cues.len() + usize::from(!own.works.is_empty());
            let support = match own.own.support {
                Support::Confirmed => 0,
                Support::Hypothesis => 1,
                Support::Refuted => 2,
            };
            let high = own.own.impact == Impact::High;
            (!own.full, !high, Reverse(count), support, own.own.obj)
        });
        (picked, found)
    }

    fn pick(&self, asked: &Asked, within: &BTreeSet<&str>) -> Picked {
        let mut picked = Picked::default();
        for (work, own, taught) in &self.works {
            if !picked.works.contains_key(work) && within.contains(&*own.even) {
                let (word, synonym) = (own.word.clone(), taught.then(|| own.even.clone()));
                picked.works.insert(work, Hit { word, synonym });
            }
        }
        for work in &asked.works {
            let (word, synonym) = (work.name().into(), None);
            picked.works.insert(work.name(), Hit { word, synonym });
        }
        let topics = |even: &str| self.topics.get(even).into_iter().flatten();
        let names = |even: &str| self.names.get(even).into_iter().flatten();
        // 名前があれば、同義語より先に示す
        for topic in within.iter().flat_map(|own| topics(own)) {
            let mut all = self.synonyms[topic].iter();
            let Some(own) = all.find(|own| within.contains(&*own.even)) else {
                continue;
            };
            for name in names(topic) {
                let (word, synonym) = (own.word.clone(), Some(own.even.clone()));
                picked.topics.insert((*name).into(), Hit { word, synonym });
            }
        }
        for name in within.iter().flat_map(|own| names(own)) {
            let (word, synonym) = ((*name).into(), None);
            picked.topics.insert((*name).into(), Hit { word, synonym });
        }
        for own in &asked.topics {
            let mut known = false;
            for topic in topics(&own.even).copied().chain([&*own.even]) {
                let synonym = (topic != own.even).then(|| own.even.clone());
                for name in names(topic) {
                    let (word, synonym) = (own.word.clone(), synonym.clone());
                    picked.topics.insert((*name).into(), Hit { word, synonym });
                    known = true;
                }
            }
            // 知らない語も、送れない語も、渡されたまま返す。違いを見せない（KBP-11）
            if !known {
                let (word, synonym) = (own.word.clone(), None);
                picked
                    .topics
                    .insert(own.word.clone(), Hit { word, synonym });
            }
        }
        picked
    }
}

impl Dictionary {
    /// [`Index::matched`]
    pub fn matched(&self, asked: &Asked) -> (Picked, Vec<Found<'_>>) {
        Index::new(self).matched(asked)
    }

    /// 対象の語の名前と、文字をそろえたもの
    fn names(&self) -> BTreeMap<&str, &str> {
        let all = self.known.iter().flat_map(|own| &own.topics);
        all.map(|own| (&*own.word, &*own.even)).collect()
    }

    /// `own` を、名前か同義語に持つ対象の語
    pub fn tied(&self, own: &Word) -> Vec<Tied> {
        let rows = self.synonyms.iter().filter(|one| one.word.even == own.even);
        let topics: BTreeSet<&str> = rows.map(|own| &*own.topic).collect();
        let all = self.names().into_iter();
        let all = all.filter(|(_, even)| *even == own.even || topics.contains(even));
        let all = all.map(|(name, even)| {
            let synonym = (even != own.even).then(|| own.even.clone());
            let word = own.word.clone();
            let topics = [(name.into(), Hit { word, synonym })].into();
            let works = BTreeMap::new();
            let told = self.beside(&Picked { works, topics }, &[], &Ai::OPEN);
            let users = self.known.iter();
            let users = users.filter(|own| own.topics.iter().any(|own| own.even == even));
            let users = users.map(|own| (own.obj, own.ai.clone())).collect();
            let (word, even) = (name.into(), even.into());
            Tied {
                users,
                topic: Word { word, even },
                told: told.into_iter().collect(),
            }
        });
        all.collect()
    }

    /// `own` の、今使われている対象の語か、作業の種類への結び付き。対象の語の名前そのものは入れない
    pub fn bound(&self, own: &Word) -> Vec<Bound> {
        let used: BTreeSet<&str> = self.names().into_values().collect();
        let told = |one: &Synonym| Some((one.of, one.ai.clone()));
        let same = |one: &&Synonym| one.word.even == own.even;
        let topics = self.synonyms.iter().filter(same);
        let topics = topics.filter(|one| used.contains(&*one.topic));
        let topics = topics.map(|one| (Axis::Topic(one.topic.clone()), told(one)));
        let first = self.works.iter().filter(|one| one.1.even == own.even);
        let first = first.map(|one| (Axis::Work(one.0), None));
        let taught = self.taught.iter().filter(same).filter_map(|one| {
            let work = Work::from_name(&one.topic)?;
            Some((Axis::Work(work), told(one)))
        });
        topics.chain(first).chain(taught).collect()
    }

    /// 見出し `shown` のほかに、返す語を見せるのに要るものと、その値。見出しだけで足りる語と、すべて可のものは、入れない。
    /// 同じ語を見せられるものがいくつもあれば、見出しを読んだ後の会話（`now` は、今の値）を、最も厳しくしないものを選ぶ
    pub fn beside(&self, picked: &Picked, shown: &[Found], now: &Ai) -> BTreeSet<(Obj, Ai)> {
        let now = shown
            .iter()
            .fold(now.clone(), |sum, own| sum.combine(&own.own.ai));
        let names = self.names();
        let mut all = BTreeSet::new();
        let mut put = |rows: Vec<(Obj, &Ai)>| {
            let least = rows
                .into_iter()
                .min_by_key(|own| (now.lost_by(own.1), own.0));
            all.extend(least.map(|(obj, ai)| (obj, ai.clone())));
        };
        for (name, hit) in &picked.topics {
            let with = shown.iter().filter(|own| own.topics.contains(&&**name));
            let with: Vec<&Ai> = with.map(|own| &own.own.ai).collect();
            if with.is_empty() {
                let mut known = self.known.iter();
                let known = known.by_ref().filter(|own| {
                    let mut topics = own.topics.iter();
                    topics.any(|own| own.word == *name)
                });
                put(known.map(|own| (own.obj, &own.ai)).collect());
            }
            put(taught(&self.synonyms, names.get(&**name), hit, &with));
        }
        for (name, hit) in &picked.works {
            let with = shown.iter();
            let with = with.filter(|own| own.works.iter().any(|own| own.name() == *name));
            let with: Vec<&Ai> = with.map(|own| &own.own.ai).collect();
            put(taught(&self.taught, Some(name), hit, &with));
        }
        all.retain(|own| own.1 != Ai::OPEN);
        all
    }
}

/// 変更案で足した語で当たったなら、`topic` に結んだ行。値を合わせても、その語を見せる見出し `with` のどれも厳しくならないものが
/// あれば、見出しだけで足りる
fn taught<'a>(
    all: &'a [Synonym],
    topic: Option<&&str>,
    hit: &Hit,
    with: &[&Ai],
) -> Vec<(Obj, &'a Ai)> {
    let rows = all
        .iter()
        .filter(|own| Some(&own.word.even) == hit.synonym.as_ref() && Some(&&*own.topic) == topic);
    let rows: Vec<_> = rows.map(|own| (own.of, &own.ai)).collect();
    let within = |ai: &Ai| with.iter().all(|own| own.combine(ai) == **own);
    match !with.is_empty() && rows.iter().any(|own| within(own.1)) {
        true => Vec::new(),
        false => rows,
    }
}
