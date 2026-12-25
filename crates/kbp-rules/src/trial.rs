//! 照合例を試す（`docs/detail.md` の5章「照合例」）。変わる前と後の辞書で照らし、通っていた例が外れないかを見る（KBP-14）。

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::ids::Ulid;
use crate::matching::{Asked, Condition, Dictionary, Index, Side, has};
use crate::objects::Obj;
use crate::reason::{Overlap, Reason, Reject};
use crate::visibility::{Ai, Reader};

/// 「出る」とする、候補の上位の件数
const TOP: usize = 10;
/// 外れる例を示す件数
const SHOWN: usize = 5;

/// 試す例
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Case {
    pub knowledge: Ulid,
    pub side: Side,
    /// 文字をそろえた文
    pub even: String,
    /// この変更で、足すか戻す例か
    pub fresh: bool,
}

/// 変わった後に外れている例の番号と、断る理由になるか：この変更で外れたか、作るか有効に戻す知識の例。前から外れているものと、
/// 前からある知識に足すものは、理由にしない
pub type Fault = (usize, bool);

impl Index<'_> {
    /// 例が期待どおりか。文は、作業の題として照らす
    pub fn holds(&self, own: &Case) -> bool {
        let asked = Asked {
            text: own.even.clone(),
            ..Asked::default()
        };
        let (_, found) = self.matched(&asked);
        let mut found = found.iter();
        let at = found.position(|one| one.own.obj.id() == own.knowledge);
        match own.side {
            Side::Show => at.is_some_and(|at| at < TOP),
            Side::Hide => at.is_none(),
        }
    }
}

/// 照合で見る所が同じか。版だけが進んだものは、同じ
fn same(a: &Condition, b: &Condition) -> bool {
    (&a.topics, &a.cues, &a.works) == (&b.topics, &b.cues, &b.works)
        && (a.env, a.impact, a.support) == (b.env, b.impact, b.support)
}

/// 前と後で変わった知識と、文にあれば、当たり方の変わり得る語
fn moved<'a>(before: &'a Dictionary, after: &'a Dictionary) -> (BTreeSet<&'a str>, BTreeSet<Ulid>) {
    let sides = [before, after];
    let known = sides.map(|own| -> BTreeMap<Ulid, &Condition> {
        own.known.iter().map(|own| (own.obj.id(), own)).collect()
    });
    let tied = sides.map(|own| -> BTreeSet<(&str, &str)> {
        let all = own.synonyms.iter();
        all.map(|own| (&*own.topic, &*own.word.even)).collect()
    });
    let (mut words, mut ids) = (BTreeSet::new(), BTreeSet::new());
    for (own, other) in [(0, 1), (1, 0)] {
        let changed = known[own].iter().filter(|(id, own)| {
            let other = known[other].get(*id);
            other.is_none_or(|other| !same(own, other))
        });
        let mut topics = BTreeSet::new();
        for (id, one) in changed {
            ids.insert(*id);
            topics.extend(one.topics.iter().map(|own| &*own.even));
            words.extend(one.cues.iter().map(|own| &*own.even));
        }
        let synonyms = tied[own].iter().filter(|own| topics.contains(own.0));
        words.extend(synonyms.map(|own| own.1));
        words.extend(topics);
    }
    let works = sides.map(|own| -> BTreeSet<(&str, &str)> {
        let first = own.works.iter().map(|own| (own.0.name(), &*own.1.even));
        let taught = own.taught.iter();
        first
            .chain(taught.map(|own| (&*own.topic, &*own.word.even)))
            .collect()
    });
    for [before, after] in [&tied, &works] {
        words.extend(before.symmetric_difference(after).map(|own| own.1));
    }
    (words, ids)
}

/// 変わった後に外れている例。後で有効な知識の例だけを試す。前と同じ結果になるはずのもの（知識が変わらず、変わった語も文にない）は、試さず、
/// 外れていても返さない。`own` の例だけは、いつも試す
pub fn trial(
    before: &Dictionary,
    after: &Dictionary,
    own: Option<Ulid>,
    all: &[Case],
) -> Vec<Fault> {
    let (words, ids) = moved(before, after);
    let near = all.iter().enumerate().filter(|(_, case)| {
        let ours = case.fresh || own == Some(case.knowledge) || ids.contains(&case.knowledge);
        ours || words.iter().any(|own| has(&case.even, own))
    });
    let near: Vec<(usize, &Case)> = near.collect();
    if near.is_empty() {
        return Vec::new();
    }
    let live = [before, after]
        .map(|own| -> BTreeSet<Ulid> { own.known.iter().map(|own| own.obj.id()).collect() });
    let [before, after] = [before, after].map(Index::new);
    let failed = near.into_iter();
    let failed = failed.filter(|own| live[1].contains(&own.1.knowledge) && !after.holds(own.1));
    let failed = failed.map(|(at, case)| {
        let new = !live[0].contains(&case.knowledge);
        (at, new || !case.fresh && before.holds(case))
    });
    failed.collect()
}

/// 外れた例を示すのに要るもの。読む相手に送れるものだけ
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fallen {
    pub side: Side,
    pub text: String,
    /// 知識の題と、今の版。変更案の対象か、作る知識なら `None`
    pub known: Option<(String, Obj)>,
    /// 示すときに、会話の値のファイルに書く参照と値。すべて可のものは入れない
    pub told: Vec<(Obj, Ai)>,
}

impl Fallen {
    pub fn message(&self) -> String {
        let known = self.known.as_ref().map(|own| format!("「{}」", own.0));
        let known = known.unwrap_or_else(|| "この知識".into());
        let how = match self.side {
            Side::Show => "が出ない",
            Side::Hide => "が出る",
        };
        format!("「{}」に、{known}{how}", self.text)
    }
}

/// 試した結果
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tried {
    /// 断る理由になるもの
    pub fallen: Vec<Fallen>,
    /// 変更案の対象の例のうち、前から外れているか、足した時点で外れているもの
    pub still: Vec<Fallen>,
}

/// 外れる例があれば、断る理由。`hidden` は、送れないものもあるときの、読む相手。どの知識の、どんな例が、いくつあるかは示さない
pub fn refusal(own: &[Fallen], hidden: Option<&Reader>) -> Option<Reject> {
    if own.is_empty() && hidden.is_none() {
        return None;
    }
    let (shown, more) = own.split_at(own.len().min(SHOWN));
    let mut examples: Vec<String> = shown.iter().map(Fallen::message).collect();
    if !more.is_empty() {
        examples.push(format!("ほかに{}件", more.len()));
    }
    if let Some(reader) = hidden {
        let whom = match reader {
            Reader::Provider(own) => own.as_str(),
            _ => "読む相手",
        };
        examples.push(format!(
            "{whom} に送れない知識か文の例。人か、見られる担当に直してもらってください"
        ));
    }
    let refs = shown.iter().filter_map(|own| Some(own.known.as_ref()?.1));
    let refs: BTreeSet<Obj> = refs.collect();
    let overlap = Overlap {
        word: None,
        examples,
        told: shown.iter().flat_map(|own| own.told.clone()).collect(),
    };
    let reason = match hidden {
        None => Reason::ExamplesFall,
        Some(_) => Reason::HiddenExamplesFall,
    };
    Some(Reject {
        refs: refs.into_iter().collect(),
        overlap: Some(Box::new(overlap)),
        ..reason.into()
    })
}
