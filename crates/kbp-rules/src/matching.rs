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

/// 照らす相手。どれも、読む相手に送れるものだけ
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dictionary {
    /// 作業の種類ごとに、拾う順
    pub works: Vec<(Work, Word)>,
    /// 語の文字の順
    pub synonyms: Vec<Synonym>,
    pub known: Vec<Condition>,
}

/// 対象の語を拾った訳
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// 文の中で当たったか、指定された語
    pub word: String,
    /// 同義語で当たったなら、文字をそろえた同義語
    pub synonym: Option<String>,
}

/// 拾った語
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picked {
    /// 種類の記号と、当たった語
    pub works: BTreeMap<&'static str, String>,
    pub topics: BTreeMap<String, Hit>,
}

/// 語を、名前か同義語に持つ対象の語
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tied {
    pub topic: Word,
    /// 結び付きを示すときに、会話の値のファイルに書く参照と値。すべて可のものは入れない
    pub told: Vec<(Obj, Ai)>,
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

/// 文に語があるか。どちらも、文字をそろえたもの。英字で始まるか終わる語は、その外側に英字が続かないものだけ
pub fn has(text: &str, word: &str) -> bool {
    let letter = |own: Option<char>| own.is_some_and(|own| own.is_ascii_lowercase());
    let head = letter(word.chars().next());
    let tail = letter(word.chars().next_back());
    let mut from = 0;
    while let Some(at) = text[from..].find(word).map(|own| from + own) {
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        if !(head && letter(before) || tail && letter(after)) {
            return true;
        }
        // 重なって始まるものも見る
        from = at + text[at..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

impl Dictionary {
    /// 拾った語と、当てはまる知識を、並べて返す。点数は使わない。合わない知識をいくつ足しても、変わらない（KBP-13）
    pub fn matched(&self, asked: &Asked) -> (Picked, Vec<Found<'_>>) {
        let picked = self.pick(asked);
        let found = self.known.iter().filter_map(|own| {
            let topics = own.topics.iter().map(|own| &*own.word);
            let topics: Vec<_> = topics
                .filter(|own| picked.topics.contains_key(*own))
                .collect();
            let cues = own.cues.iter().filter(|own| has(&asked.text, &own.even));
            let cues: Vec<_> = cues.map(|own| &*own.word).collect();
            if topics.is_empty() && cues.is_empty() {
                return None;
            }
            let works = own.works.iter().copied();
            let works: Vec<_> = works
                .filter(|own| picked.works.contains_key(own.name()))
                .collect();
            let fits = !works.is_empty() || own.works.is_empty();
            Some(Found {
                own,
                full: !topics.is_empty() && fits && !own.env,
                topics,
                cues,
                works,
                fits,
            })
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

    /// 対象の語の名前と、文字をそろえたもの
    fn names(&self) -> BTreeMap<&str, &str> {
        let all = self.known.iter().flat_map(|own| &own.topics);
        all.map(|own| (&*own.word, &*own.even)).collect()
    }

    fn pick(&self, asked: &Asked) -> Picked {
        let mut picked = Picked::default();
        for (work, own) in &self.works {
            if !picked.works.contains_key(work.name()) && has(&asked.text, &own.even) {
                picked.works.insert(work.name(), own.word.clone());
            }
        }
        for work in &asked.works {
            picked.works.insert(work.name(), work.name().into());
        }
        let mut synonyms: BTreeMap<&str, Vec<&Word>> = BTreeMap::new();
        for own in &self.synonyms {
            synonyms.entry(&own.topic).or_default().push(&own.word);
        }
        let names = self.names();
        let of = |even: &str| synonyms.get(even).into_iter().flatten();
        for (name, even) in &names {
            let hit = match has(&asked.text, even) {
                true => Some((*name, None)),
                false => of(even)
                    .find(|own| has(&asked.text, &own.even))
                    .map(|own| (&*own.word, Some(own.even.clone()))),
            };
            if let Some((word, synonym)) = hit {
                let word = word.into();
                picked.topics.insert((*name).into(), Hit { word, synonym });
            }
        }
        for own in &asked.topics {
            let mut known = false;
            for (name, even) in &names {
                let same = **even == *own.even;
                if same || of(even).any(|one| one.even == own.even) {
                    let synonym = (!same).then(|| own.even.clone());
                    let word = own.word.clone();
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

    /// `own` を、名前か同義語に持つ対象の語
    pub fn tied(&self, own: &Word) -> Vec<Tied> {
        let asked = Asked {
            topics: [own.clone()].into(),
            ..Asked::default()
        };
        let names = self.names();
        let all = self.pick(&asked).topics.into_iter();
        // 知らない語は、渡されたまま入っている
        let all = all.filter_map(|(name, hit)| {
            let even = (*names.get(&*name)?).into();
            let topics = [(name.clone(), hit)].into();
            let works = BTreeMap::new();
            let told = self.beside(&Picked { works, topics }, &[], &Ai::OPEN);
            Some(Tied {
                topic: Word { word: name, even },
                told: told.into_iter().collect(),
            })
        });
        all.collect()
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
            let Some(synonym) = &hit.synonym else {
                continue;
            };
            let rows = self.synonyms.iter().filter(|own| {
                own.word.even == *synonym && names.get(&**name) == Some(&&*own.topic)
            });
            let rows: Vec<_> = rows.map(|own| (own.of, &own.ai)).collect();
            let within = |ai: &Ai| with.iter().all(|own| own.combine(ai) == **own);
            if with.is_empty() || !rows.iter().any(|own| within(own.1)) {
                put(rows);
            }
        }
        all.retain(|own| own.1 != Ai::OPEN);
        all
    }
}
