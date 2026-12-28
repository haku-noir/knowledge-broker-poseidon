//! 語で探す（`docs/detail.md` の7章「探し方」）。語の分け方、当たり方、並べ方、当たった所の示し方。
//!
//! 文字をそろえる（NFKCと小文字）のは、呼ぶ側が行う。渡すのは、読む相手に送れるものだけ（KBP-11）。

use alloc::borrow::ToOwned;
use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Reverse;

use crate::collection::Class;
use crate::ids::Time;
use crate::markdown::Document;
use crate::matching::Dictionary;
use crate::objects::Obj;
use crate::reading::cut;
use crate::visibility::Ai;

/// 一度に探せる語の数と、合わせた文字の数の上限
pub const WORDS: usize = 20;
pub const LETTERS: usize = 400;
/// 抜粋の長さと、当たった所の前に付ける長さ。文字の数
const EXCERPT: usize = 60;
const BEFORE: usize = 12;

/// 当たった所を探すときに、長い行を分ける長さ。文字の数。分けられる文字がなければ、4倍で切る
const CHUNK: usize = 1024;

/// 空白で区切った語。ないか、上限を超えれば `None`
pub fn split(text: &str) -> Option<Vec<String>> {
    let all: Vec<String> = text.split_whitespace().map(ToOwned::to_owned).collect();
    let letters: usize = all.iter().map(|own| own.chars().count()).sum();
    ((1..=WORDS).contains(&all.len()) && letters <= LETTERS).then_some(all)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Letter {
    Kanji,
    Katakana,
    Plain,
    /// ひらがなと記号。語に入れない
    Other,
}

fn letter(own: char) -> Letter {
    match own {
        '々' | '\u{3400}'..='\u{4dbf}' | '一'..='\u{9fff}' | '\u{20000}'..='\u{3ffff}' => {
            Letter::Kanji
        }
        'ァ'..='ヺ' | 'ー' => Letter::Katakana,
        'ぁ'..='ゟ' => Letter::Other,
        own if own.is_alphanumeric() => Letter::Plain,
        _ => Letter::Other,
    }
}

/// 漢字、カタカナ、英数字の続きに分け、2文字以上のものを、初めから [`WORDS`] 個まで返す。`words` は、文字をそろえたもの
pub fn pieces(words: &[String]) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for word in words {
        let mut rest = &**word;
        while let Some(head) = rest.chars().next() {
            let kind = letter(head);
            let end = rest.find(|own| letter(own) != kind).unwrap_or(rest.len());
            let (own, after) = rest.split_at(end);
            let fits = kind != Letter::Other && own.chars().count() > 1;
            if fits && !all.iter().any(|one| one == own) {
                all.push(own.into());
            }
            rest = after;
        }
    }
    all.truncate(WORDS);
    all
}

/// 語と同じに探す語と、その結び付きを見せるのに要るもの。すべて可のものは入れない
pub struct Tied {
    pub words: Vec<String>,
    pub told: BTreeSet<(Obj, Ai)>,
}

/// 語 `word`（文字をそろえたもの）に、辞書で結ばれた語。値が `usable` でないものは、辞書にないものとする。同じ結び付きを
/// 見せられるものがいくつもあれば、会話（`now` は、今の値）を、最も厳しくしないものを選ぶ
pub fn tied(all: &Dictionary, word: &str, now: &Ai, usable: &dyn Fn(&Ai) -> bool) -> Tied {
    let known = |topic: &str| {
        let with = all.known.iter().filter(|own| usable(&own.ai));
        let with = with.filter(|own| own.topics.iter().any(|own| own.even == topic));
        with.map(|own| (own.obj, &own.ai)).collect::<Vec<_>>()
    };
    let rows = || all.synonyms.iter().filter(|own| usable(&own.ai));
    let least = |all: Vec<(Obj, &Ai)>| {
        let own = all
            .into_iter()
            .min_by_key(|own| (now.lost_by(own.1), own.0));
        own.filter(|own| *own.1 != Ai::OPEN)
            .map(|own| (own.0, own.1.clone()))
    };
    let mut own = Tied {
        words: vec![word.into()],
        told: BTreeSet::new(),
    };
    let topics = rows().filter(|own| own.word.even == word);
    let topics: BTreeSet<&str> = topics.map(|own| &*own.topic).chain([word]).collect();
    for topic in topics {
        let synonyms = rows().filter(|own| own.topic == topic);
        let synonyms: BTreeSet<&str> = synonyms.map(|own| &*own.word.even).collect();
        let named = known(topic);
        // 使う知識がなくなった語は、辞書にない
        if synonyms.is_empty() || named.is_empty() {
            continue;
        }
        own.told.extend(least(named));
        for one in &synonyms {
            let same = rows().filter(|own| own.topic == topic && own.word.even == *one);
            own.told
                .extend(least(same.map(|own| (own.of, &own.ai)).collect()));
        }
        for one in synonyms.into_iter().chain([topic]) {
            if !own.words.iter().any(|own| own == one) {
                own.words.push(one.into());
            }
        }
    }
    own
}

/// 文にある語の種類
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kinds(u32);

impl Kinds {
    #[must_use]
    pub fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    fn count(self) -> u32 {
        self.0.count_ones()
    }
}

/// 探す語。語ごとに、並びのどれかがあればよい。どれも、文字をそろえたもの
pub struct Query {
    words: Vec<Vec<String>>,
    /// 一部の語だけを含むものも返すか
    pub partial: bool,
}

impl Query {
    /// `words` は、[`WORDS`] 個まで
    pub fn new(words: Vec<Vec<String>>, partial: bool) -> Self {
        Self { words, partial }
    }

    /// `known` に、文 `text` にある語を足す。もう見つけた語は、探さない
    pub fn within(&self, text: &str, known: Kinds) -> Kinds {
        let mut own = known;
        for (any, at) in self.words.iter().zip(0..) {
            let bit = 1 << at;
            if own.0 & bit == 0 && any.iter().any(|word| text.contains(&**word)) {
                own.0 |= bit;
            }
        }
        own
    }

    pub fn is_whole(&self, own: Kinds) -> bool {
        own.count() as usize == self.words.len()
    }

    pub fn fits(&self, own: Kinds) -> bool {
        self.is_whole(own) || (self.partial && own != Kinds::default())
    }

    /// 1行の中で、初めに当たった所の、文字の番号。長い行は、初めから少しずつ文字をそろえ、当たった所の近くだけを狭める
    fn place(&self, line: &str, even: &dyn Fn(&str) -> String) -> Option<usize> {
        let words: Vec<&str> = self.words.iter().flatten().map(|own| &**own).collect();
        let longest = words.iter().map(|own| own.len()).max()?;
        // `starts` は、分けた所の、そろえた文、元の文、文字での位置
        let (mut whole, mut starts) = (String::new(), Vec::new());
        let (mut end, mut letters) = (0, 0);
        while end < line.len() {
            let own = chunk(&line[end..]);
            starts.push((whole.len(), end, letters));
            // 語は、分けた所をまたぐことがある
            let from = whole.floor_char_boundary(whole.len().saturating_sub(longest));
            whole += &even(own);
            (end, letters) = (end + own.len(), letters + own.chars().count());
            let near = &whole[from..];
            let found = words.iter().filter_map(|own| Some((near.find(own)?, *own)));
            if let Some((at, word)) = found.min() {
                let last = starts.partition_point(|own| own.0 <= from + at);
                let (_, start, before) = starts[last.saturating_sub(1)];
                return Some(before + narrowed(&line[start..end], word, even));
            }
        }
        None
    }

    /// 初めに当たった所の前後の、短い文。当たらなければ、文の始め
    fn excerpt(&self, text: &str, even: &dyn Fn(&str) -> String) -> String {
        let mut before = 0;
        let place = text.split_inclusive('\n').find_map(|line| {
            let own = self.place(line, even).map(|own| before + own);
            before += line.chars().count();
            own
        });
        let from = place.unwrap_or(0).saturating_sub(BEFORE);
        let own: String = text.chars().skip(from).take(EXCERPT).collect();
        let own = own.trim().replace("\r\n", " ").replace('\n', " ");
        if from > 0 { format!("…{own}") } else { own }
    }
}

/// 前の文字と合わさらない文字か。この前で分ければ、文字をそろえた結果をつなぐと、分けずにそろえたものと同じになる
fn is_apart(own: char) -> bool {
    matches!(own, ' '..='~' | 'À'..='ɏ' | 'Ѐ'..='҂' | 'Ҋ'..='ԯ' | 'ぁ'..='ゖ' | 'ァ'..='ー'
        | '\u{3400}'..='\u{4dbf}' | '一'..='\u{9fff}' | '가'..='힣')
}

/// `line` の初めから、一度に文字をそろえる分。後ろは、次の分になる
fn chunk(line: &str) -> &str {
    let mut all = line.char_indices().enumerate().skip(CHUNK);
    let end = all.find(|(n, (_, own))| *n >= 4 * CHUNK || is_apart(*own));
    &line[..end.map_or(line.len(), |own| own.1.0)]
}

/// `text` の中で、語 `word` が初めに当たる所の、文字の番号。そろえると文字の数が変わるので、当たる範囲を、終わりと始めから狭める
fn narrowed(text: &str, word: &str, even: &dyn Fn(&str) -> String) -> usize {
    let ends: Vec<usize> = text.char_indices().map(|own| own.0).collect();
    let ends = [&ends[..], &[text.len()]].concat();
    let has = |own: &str| even(own).contains(word);
    let end = ends.partition_point(|end| !has(&text[..*end]));
    let end = ends.get(end).copied().unwrap_or(text.len());
    let starts = ends.partition_point(|at| *at <= end && has(&text[*at..end]));
    starts.saturating_sub(1)
}

/// 一つの対象に当たった語
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub title: Kinds,
    /// 見出し。知識では、対象の語
    pub heads: Kinds,
    /// 題と見出しも含む、すべて
    pub all: Kinds,
}

impl Found {
    /// 並べる順。そのものだけで決まるので、ほかに何があっても変わらない。同じなら、参照の順にする。`class` で分けるのは今の文書の欄
    /// だけで、台帳の資料と、ほかの欄のものは、`Document` を渡す
    pub fn rank(&self, class: Class, at: Time) -> impl Ord + use<> {
        let near = self.title.with(self.heads);
        let counts = [self.all, self.title, near].map(|own| Reverse(own.count()));
        let stage = match class {
            Class::Design => 0,
            Class::Document => 1,
            Class::Report => 2,
        };
        (counts, stage, Reverse(at))
    }
}

/// 重ならない節
pub struct Part {
    /// 深さと文字。初めの見出しより前の文では `None`
    pub heading: Option<(usize, String)>,
    pub lines: (u64, u64),
    /// 見出しの行も含む
    pub text: String,
}

impl Part {
    pub fn all(text: &str) -> Vec<Self> {
        let own = Document::parse(text).sections.into_iter();
        let own = own.map(|own| Self {
            heading: own.heading.map(|own| (own.depth, own.text.into())),
            lines: own.own.lines,
            text: text[own.own.bytes].into(),
        });
        own.collect()
    }

    /// 見出しの行を除いた文
    fn body(&self) -> &str {
        match self.heading {
            Some(_) => self.text.split_once('\n').map_or("", |own| own.1),
            None => &self.text,
        }
    }
}

/// 当たった所
#[derive(Debug, PartialEq, Eq)]
pub struct Hit {
    pub heading: Option<String>,
    /// 参照の `#` の後
    pub spot: String,
    pub excerpt: String,
    /// 段3で開いたときの大きさ
    pub bytes: usize,
}

/// 語の種類を最も多く含む節のうち、初めのもの。どれにも当たらなければ、初めの節。中身のある節がなければ `None`。
/// `longest` を超える見出しは、行の範囲で指す
pub fn hit(
    query: &Query,
    parts: &[Part],
    longest: usize,
    even: &dyn Fn(&str) -> String,
) -> Option<Hit> {
    let count = |own: &Part| query.within(&even(&own.text), Kinds::default()).count();
    let all = parts.iter().enumerate().filter(|own| own.1.is_filled());
    let all: Vec<_> = all.collect();
    let (at, own) = match all[..] {
        [own] => own,
        _ => all.into_iter().min_by_key(|own| Reverse(count(own.1)))?,
    };
    let heading = own.heading.as_ref().map(|own| &own.1);
    let same = |own: &&Part| own.heading.as_ref().map(|own| &own.1) == heading;
    let alone = parts.iter().filter(same).count() == 1;
    let found = cut(parts, at, alone, longest);
    Some(Hit {
        heading: found.heading,
        spot: found.spot,
        excerpt: query.excerpt(own.body().trim(), even),
        bytes: found.text.len(),
    })
}
