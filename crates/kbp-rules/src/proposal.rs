//! 変更案（`docs/detail.md` の4章）。書いたものを機械で検査し、版を作る。採用されるまで、知識は変わらない。

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::actors::{ActorKind, Actors, By, Caller};
use crate::change::{Change, Event, EventKind, Field, Item, Outcome, Request, Source, State};
use crate::decision::Decision;
use crate::ids::Ulid;
use crate::in_git::InGit;
use crate::knowledge::{
    self, Draft, Evidence, Excerpt, Knowledge, MOST, NewEvidence, PARTS, Relation, Sort, at, check,
    first, secret, sources, text, too_many, worded,
};
use crate::matching::{Axis, Bound, Example, Side, Tied, Word};
use crate::names::names;
use crate::objects::{Kind, Obj};
use crate::quote::{Match, Original, Quote, quotes};
use crate::reason::{Overlap, Place, Reason, Reject};
use crate::record::Used;
use crate::refs::{Ref, Role};
use crate::scope::{Loosening, Wanted};
use crate::secrets;
use crate::trial::{Fallen, Tried, refusal};
use crate::visibility::{Ai, Conversation, Scope};
use crate::written::{Basis, New, stricter, written};

names! {
    /// 種類。書いた後は変えられない
    Action {
        New = "new",
        Revise = "revise",
        /// 根拠、関係、照合例を、足すか取り消す
        Link = "link",
        Retire = "retire",
        /// 一つの版の公開範囲を緩める
        Scope = "scope",
        /// 辞書の語を、足し、外し、付け替える。知識は変えない
        Words = "words",
    }
    /// 機械検査。断るときは、この並びで、初めに外れたものを示す
    Check {
        Fields = "fields",
        Refs = "refs",
        Base = "base",
        Cycle = "cycle",
        /// 引用と抜粋の照合
        Quote = "quote",
        Secret = "secret",
        /// 照合例を試す
        Examples = "examples",
    }
}

/// 書き手が渡したもの。空の文字と並びは、渡さなかったのと同じ
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    pub action: Action,
    pub draft: Draft,
    /// 何を変えるか。`new` で省けば、知識の要点
    pub about: String,
    pub reason: String,
    /// 対象の知識と、見ていた版
    pub target: Option<Obj>,
    pub replaces: Vec<Obj>,
    pub replaced_by: Option<Obj>,
    /// 本文を書く元にした資料
    pub basis: Vec<Ref>,
    pub evidence: Vec<NewEvidence>,
    /// 取り消す根拠と、理由
    pub cancel: Vec<(Ulid, String)>,
    pub relations: Vec<(Relation, Obj)>,
    pub remove: Vec<Ulid>,
    pub words: Vec<Added>,
    /// `words` だけにある
    pub edits: Vec<Edit>,
    /// 照合例。出るべき作業と、出るべきでない作業
    pub show: Vec<String>,
    pub hide: Vec<String>,
    /// 外す照合例
    pub forget: Vec<Ulid>,
    /// `scope` だけにある
    pub scope: Loosening,
}

/// 変更案の `topics` にある語と、足す同義語
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Added {
    pub topic: String,
    pub add: Vec<String>,
}

/// 辞書から外す語と、足す語。外してから足す
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub to: Axis,
    pub add: Vec<String>,
    pub cut: Vec<String>,
}

/// 循環を見る関係：種類、持つ知識、相手
pub type Edge = (Relation, Ulid, Ulid);

/// 挙げられたものの、今の状態。読む相手に送れるものだけが入る
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// 使えない参照の場所と理由。渡された対象のほかは、何も示さない
    pub closed: Vec<(Place, Reason, Option<Obj>)>,
    pub target: Option<Target>,
    /// 対象、置き換える知識、置き換え先の、今の版と有効性
    pub newest: BTreeMap<Ulid, (u64, State)>,
    /// 今ある前提、一般化、置き換えのうち、両方の知識を送れるもの
    pub edges: Vec<Edge>,
    /// 引用と抜粋の指す先を読んだもの。鍵は、書かれたままの参照（[`Proposal::quoted`]）
    pub originals: BTreeMap<String, Original>,
    /// 変更案と、対象の今の版の、対象の語と、足す語、外す語。鍵は、書かれたままの語
    pub words: BTreeMap<String, Looked>,
    /// まだ確かめられない、Gitの文書を挙げた場所
    pub unread: Vec<Place>,
    /// もう出してある変更案か
    pub saved: bool,
    /// 照合例を試した結果。まだ試せないか、採用のように、当てた後で試すなら `None`
    pub tried: Option<Tried>,
}

/// 語を、辞書で引いた結果
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Looked {
    /// 文字をそろえたもの
    pub even: String,
    pub tied: Vec<Tied>,
    pub bound: Vec<Bound>,
}

impl Seen {
    fn even<'a>(&'a self, own: &'a str) -> &'a str {
        self.words.get(own).map_or(own, |own| &own.even)
    }

    fn tied(&self, own: &str) -> &[Tied] {
        self.words.get(own).map_or(&[], |own| &own.tied)
    }

    /// 結ぶ先と語を、比べるためにそろえたもの
    fn key(&self, (to, word): (&Axis, &str)) -> (Axis, String) {
        let to = match to {
            Axis::Topic(own) => Axis::Topic(self.even(own).into()),
            Axis::Work(own) => Axis::Work(*own),
        };
        (to, self.even(word).into())
    }

    /// 語の、その先への結び付き
    fn bound(&self, own: (&Axis, &str)) -> impl Iterator<Item = &Option<(Obj, Ai)>> {
        let (all, to) = (self.words.get(own.1), self.key(own).0);
        let all = all.into_iter().flat_map(|own| &own.bound);
        all.filter(move |one| one.0 == to).map(|own| &own.1)
    }

    /// 結び付きを足した変更案の版のうち、最も緩いもの。初めからある語なら `None`
    fn source(&self, own: (&Axis, &str), now: &Ai) -> Option<&(Obj, Ai)> {
        let all: Option<Vec<_>> = self.bound(own).map(Option::as_ref).collect();
        loosest(all?, now)
    }

    /// 対象の語を使っている知識があるか
    fn user(&self, topic: &str) -> Option<&Tied> {
        let mut all = self.tied(topic).iter();
        all.find(|own| own.topic.even == self.even(topic))
    }
}

/// 最も緩いもの。互いに比べられなければ、会話の値 `now` を厳しくしない方、それも同じなら、IDの順
fn loosest<'a>(all: impl IntoIterator<Item = &'a (Obj, Ai)>, now: &Ai) -> Option<&'a (Obj, Ai)> {
    // 緩い方は、どちらの数も小さい
    let key = |own: &&(Obj, Ai)| (now.lost_by(&own.1), Ai::OPEN.lost_by(&own.1), own.0);
    all.into_iter().min_by_key(key)
}

/// 検査の結果
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Examined {
    pub failed: Vec<(Check, Reject)>,
    /// 見られない所のある検査
    pub skipped: Vec<Check>,
    /// 照らせなかった、引用と抜粋の場所
    pub unread: Vec<Place>,
    /// 確かめられなかった参照の場所
    pub unread_refs: Vec<Place>,
    /// 断る理由にはならないが、外れている、対象の知識の照合例
    pub still: Vec<Fallen>,
    /// 通ったことからも、辞書にあると分かる結び付きの、参照と値。すべて可のものは入れない
    pub told: Vec<(Obj, Ai)>,
}

/// 対象の知識の、今の版
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// 送れない相手を指す根拠は、入れない
    pub now: knowledge::Current,
    pub own: Knowledge,
    /// 公開範囲の値
    pub value: Scope,
    /// 本文の元。返すときと同じに、送れない文字を除いたもの
    pub basis: BTreeSet<String>,
    /// 照合例。書くときと見せるときは、読む相手に送れるものだけ。採用を決めるときは、だれでも同じになるように、全部
    pub examples: Vec<Example>,
    /// `examples` のうち、操作する人に送れないもの。上限には数えない。数えると、断り方から件数が分かる（KBP-11）
    pub unseen: Vec<Ulid>,
}

/// 直すか取り下げる変更案の、今の状態
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Current {
    pub version: u64,
    pub rev: u64,
    pub state: State,
    pub action: Action,
    pub target: Option<Ulid>,
    /// それぞれの版を書いた担当
    pub authors: Vec<By>,
    /// 今の版の発端
    pub source: Option<Source>,
    /// 今の版を、読む相手に送れるか
    pub readable: bool,
    /// KBPが作った「元に戻す」ものなら、対象の知識の、見ていた版
    pub restores: Option<Obj>,
}

/// 保存する、一つの版。`own` の文章は、`texts`、`evidence`、`cancel` にIDで入る
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub obj: Obj,
    pub own: Proposal,
    /// 項目、並びの中の何番目か（並びでなければ1）、文章のID
    pub texts: Vec<(Field, u32, Ulid)>,
    pub evidence: Vec<Evidence>,
    /// 取り消す根拠と、理由の文章のID
    pub cancel: Vec<(Ulid, Ulid)>,
    pub author: By,
}

/// 語の重なりで断る。`word` は、重なる相手の対象の語
fn overlapping(place: Place, reason: Reason, word: Option<&str>, told: &[(Obj, Ai)]) -> Reject {
    let overlap = Overlap {
        word: word.map(String::from),
        told: told.into(),
        ..Overlap::default()
    };
    Reject {
        overlap: Some(Box::new(overlap)),
        ..at(place, reason)
    }
}

/// `own` は、渡された対象
fn refused(place: Place, reason: Reason, own: Option<Obj>) -> Reject {
    let refs = own.into_iter().collect();
    Reject {
        refs,
        ..at(place, reason)
    }
}

/// 一つの変更案だけが変わる結果
fn outcome(changes: Vec<Change>, obj: Obj, state: State, made: bool, ai: Option<Ai>) -> Outcome {
    let item = Item {
        obj,
        state: Some(state),
        rev: Some(1),
        made,
        ai,
        restored_from: None,
    };
    Outcome {
        changes,
        items: [item].into(),
        ..Outcome::default()
    }
}

/// 題と要点の、2文字ずつの並び
fn pairs(text: &str) -> BTreeSet<(char, char)> {
    let own = text.chars().flat_map(char::to_lowercase);
    let own = own.filter(|c| c.is_alphanumeric());
    let own: Vec<char> = own.collect();
    own.windows(2).map(|own| (own[0], own[1])).collect()
}

/// 似ている度合い：同じ対象の語の数、題と要点の2文字ずつの重なりの数。大きいほど似ている。どちらもなければ
/// `None`
pub fn likeness(own: (&[String], &str), other: (&[String], &str)) -> Option<(usize, usize)> {
    let words = |all: &[String]| -> BTreeSet<String> {
        all.iter().map(|own| own.trim().to_lowercase()).collect()
    };
    let same = words(own.0).intersection(&words(other.0)).count();
    let near = pairs(own.1).intersection(&pairs(other.1)).count();
    (same + near > 0).then_some((same, near))
}

impl Proposal {
    /// 挙げたGitの参照の、短いコミットの番号を、分かれば全体に直したもの。本文は変えない
    #[must_use]
    pub fn with_commits(mut self, looked: &InGit) -> Self {
        let evidence = self.evidence.iter_mut().map(|own| &mut own.to);
        for own in self.basis.iter_mut().chain(evidence) {
            *own = looked.full(own);
        }
        self
    }

    /// 変更案の文章。別の値を持つもの（抜粋、補足、取り消す理由）は入れない
    pub fn texts(&self) -> Vec<(Place, &str)> {
        let mut all = self.draft.texts();
        all.push((Place::Item(Field::About), &self.about));
        all.push((Place::Item(Field::Reason), &self.reason));
        let synonyms = self.synonyms().zip(1..);
        all.extend(synonyms.map(|(own, at)| (Place::Part(Field::Synonym, at), own.1)));
        for (own, at) in self.edits.iter().zip(1..) {
            if let Axis::Topic(own) = &own.to {
                all.push((Place::Part(Field::Topic, at), own));
            }
        }
        let adds = self.adds().zip(1..);
        all.extend(adds.map(|(own, at)| (Place::Part(Field::Synonym, at), own.1)));
        let cuts = self.cuts().zip(1..);
        all.extend(cuts.map(|(own, at)| (Place::Part(Field::Cut, at), own.1)));
        for (side, own) in self.examples() {
            let own = own.iter().zip(1..);
            all.extend(own.map(|(own, at)| (Place::Part(side.field(), at), &**own)));
        }
        // 並びの中の空の文字は、渡し間違い
        all.retain(|(place, own)| matches!(place, Place::Part(..)) || !own.trim().is_empty());
        all
    }

    /// 文章のすべて
    pub fn all_texts(&self) -> Vec<(Place, &str)> {
        let mut all = self.texts();
        for (own, at) in self.evidence.iter().zip(1..) {
            let excerpt = own.excerpt.as_ref().map(|own| (Field::Excerpt, &own.body));
            let note = own.note.as_ref().map(|own| (Field::Note, own));
            let both = excerpt.into_iter().chain(note);
            all.extend(both.map(|(field, own)| (Place::Part(field, at), &**own)));
        }
        let cancel = self.cancel.iter().zip(1..);
        all.extend(cancel.map(|((_, own), at)| (Place::Part(Field::Reason, at), &**own)));
        all
    }

    /// 足す照合例を、側ごとに
    pub fn examples(&self) -> [(Side, &[String]); 2] {
        [(Side::Show, &self.show), (Side::Hide, &self.hide)]
    }

    /// 対象の語と、足す同義語を、書かれた順に
    pub fn synonyms(&self) -> impl Iterator<Item = (&str, &str)> {
        let all = self.words.iter();
        all.flat_map(|own| own.add.iter().map(|word| (&*own.topic, &**word)))
    }

    /// `words` で足す語と、結ぶ先を、書かれた順に
    pub fn adds(&self) -> impl Iterator<Item = (&Axis, &str)> {
        let all = self.edits.iter();
        all.flat_map(|own| own.add.iter().map(|word| (&own.to, &**word)))
    }

    /// `words` で外す語
    pub fn cuts(&self) -> impl Iterator<Item = (&Axis, &str)> {
        let all = self.edits.iter();
        all.flat_map(|own| own.cut.iter().map(|word| (&own.to, &**word)))
    }

    /// `words` の、語を結ぶ対象の語
    fn ends(&self) -> impl Iterator<Item = &str> {
        self.edits.iter().filter_map(|own| match &own.to {
            Axis::Topic(own) => Some(&**own),
            Axis::Work(_) => None,
        })
    }

    /// 挙げた参照と、場所
    pub fn cited(&self) -> impl Iterator<Item = (Place, &Ref)> {
        let basis = self.basis.iter().zip(1..);
        let evidence = self.evidence.iter().zip(1..);
        basis
            .map(|(own, at)| (Place::Basis(at), own))
            .chain(evidence.map(|(own, at)| (Place::Part(Field::Reference, at), &own.to)))
    }

    /// 本文の元か根拠に挙げた投入
    pub fn entries(&self) -> BTreeSet<Ulid> {
        let all = self.cited().filter_map(|own| own.1.object());
        let all = all.filter(|own| own.0 == crate::refs::Target::KbpEntry);
        all.map(|own| own.1).collect()
    }

    /// 照らすか写すのに要る、引用と抜粋の指す先
    pub fn quoted(&self) -> Vec<Ref> {
        let quotes = quotes(&self.draft.body).into_iter().flatten();
        let excerpts = self.evidence.iter().map(|own| &own.to);
        quotes.map(|own| own.to).chain(excerpts.cloned()).collect()
    }

    /// 挙げたか引用した、Gitの参照
    pub fn git_refs(&self) -> Vec<Ref> {
        let cited = self.cited().map(|own| own.1.clone());
        let all = cited.chain(self.quoted());
        all.filter(Ref::is_git).collect()
    }

    /// 挙げたか引用した、ほかの製品の記録と、原本の文も要るか。要るのは、引用か、抜粋か、箇所の指定があるとき
    pub fn records(&self) -> Vec<(Ref, bool)> {
        let basis = self.basis.iter().map(|own| (own.clone(), false));
        let evidence = self.evidence.iter().map(|own| {
            // 会話のTurnには、写せる行も見出しもない
            let spot = own.to.lines().is_some() || own.to.section().is_some();
            let text = own.excerpt.is_some() || spot;
            (own.to.clone(), text)
        });
        let quotes = quotes(&self.draft.body).into_iter().flatten();
        let quotes = quotes.map(|own| (own.to, true));
        let all = basis.chain(evidence).chain(quotes);
        all.filter(|own| !Used::all(&own.0).is_empty()).collect()
    }

    /// 今の版でなければならない知識と、場所
    pub fn current(&self) -> impl Iterator<Item = (Place, Obj)> {
        let target = self.target.map(|own| (Place::Named("target"), own));
        let next = self.replaced_by;
        let next = next.map(|own| (Place::Named("replaced_by"), own));
        let replaces = self.replaces.iter().zip(1..);
        let replaces = replaces.map(|(own, at)| (Place::Nth("replaces", at), *own));
        target.into_iter().chain(next).chain(replaces)
    }

    /// 挙げた知識が改訂されていて、そのままでは採用できないが、今の版に合わせて直せば採用できるか
    pub fn is_behind(&self, seen: &Seen) -> bool {
        let known = |own: Obj| Some((own.part(), seen.newest.get(&own.id())?));
        let all: Vec<_> = self.current().filter_map(|own| known(own.1)).collect();
        let usable = |state| state == State::Current || self.action == Action::Link;
        all.iter().any(|(part, now)| *part != Some(now.0)) && all.iter().all(|own| usable(own.1.1))
    }

    /// 根拠、関係、照合例のどれかを、足すか取り消すか
    pub(crate) fn touches_parts(&self) -> bool {
        let evidence = self.evidence.len() + self.cancel.len();
        let examples = self.show.len() + self.hide.len() + self.forget.len();
        evidence + self.relations.len() + self.remove.len() + examples > 0
    }

    /// 要る対象の知識が、書かれていないか
    pub fn lacks_target(&self) -> bool {
        self.target.is_none() && !matches!(self.action, Action::New | Action::Words)
    }

    fn missing(&self) -> Vec<&'static str> {
        let mut all = self.draft.missing();
        if !matches!(self.action, Action::New | Action::Revise) {
            all.clear();
        }
        let new = self.action == Action::New;
        let method = new && self.draft.sort == Some(Sort::Method);
        let scope = self.action == Action::Scope;
        let blank = |own: &str| own.trim().is_empty();
        let more = [
            ("target", self.lacks_target()),
            ("about", !new && !scope && blank(&self.about)),
            ("ai", scope && self.scope.wanted == Wanted::default()),
            ("reason", blank(&self.reason)),
            ("show", method && self.show.is_empty()),
            ("hide", method && self.hide.is_empty()),
        ];
        all.extend(more.iter().filter(|own| own.1).map(|own| own.0));
        all
    }

    /// 検査の結果。見られない検査も分かる
    pub fn examined(&self, secret_checked: bool, seen: &Seen) -> Examined {
        // 対象と比べられなければ、外れたとも、通ったとも言えない
        let lacking = self.lacks_target();
        let unread = self.matched(seen).into_iter();
        let unread = unread.filter(|own| own.1 == Ok(Match::Unread));
        let unread: Vec<Place> = unread.map(|own| own.0).collect();
        let unseen = lacking || !seen.closed.is_empty();
        let failed = self.examine(secret_checked, seen);
        // 外れた例は文を示すので、秘密らしい文字列があるうちは、試した結果を返さない
        let tried = seen.tried.as_ref();
        let tried = tried.filter(|_| failed.iter().all(|own| own.0 != Check::Secret));
        let skipped = [
            (Check::Refs, !seen.unread.is_empty()),
            (Check::Base, unseen),
            (Check::Cycle, unseen),
            (Check::Quote, !unread.is_empty()),
            (Check::Examples, tried.is_none()),
        ];
        let skipped = skipped.into_iter().filter(|own| own.1);
        let topics = self.ends().filter_map(|own| seen.user(own));
        let cuts = self.cuts().filter_map(|own| seen.source(own, &Ai::OPEN));
        let told = topics.flat_map(|own| &own.told).chain(cuts);
        Examined {
            told: told.filter(|own| own.1 != Ai::OPEN).cloned().collect(),
            failed,
            skipped: skipped.map(|own| own.0).collect(),
            unread,
            unread_refs: seen.unread.clone(),
            still: tried.map(|own| own.still.clone()).unwrap_or_default(),
        }
    }

    /// 本文の引用と、書き手が渡した抜粋を、原本と照らした結果
    fn matched(&self, seen: &Seen) -> Vec<(Place, Result<Match, Reason>)> {
        let look = |to: &Ref, text: &str| match seen.originals.get(&to.to_string()) {
            Some(own) => own.matches(to, text),
            None => Match::Unread,
        };
        let cited: Vec<&Ref> = self.cited().map(|own| own.1).collect();
        let base = seen.target.as_ref().map(|own| quotes(&own.own.body));
        let base: Vec<Quote> = base.into_iter().flatten().flatten().collect();
        let quote = |own: &Quote| {
            // 対象の版の値は、必ず引き継がれる。原本が後で消えても、関係のない改訂を止めない
            let mut base = base.iter();
            if base.any(|old| (&old.text, &old.to) == (&own.text, &own.to)) {
                return Ok(match look(&own.to, &own.text) {
                    Match::Same => Match::Same,
                    _ => Match::Unread,
                });
            }
            match (&own.to, look(&own.to, &own.text)) {
                (Ref::Git { path: None, .. }, _) => Err(Reason::WholeCommit),
                (to, _) if !to.is_covered(&cited) => Err(Reason::QuoteNotCited),
                (_, Match::Unlike) => Err(Reason::QuoteUnlike),
                (_, Match::Withheld) => Err(Reason::RefWithheld),
                (_, Match::Lost) => Err(Reason::RecordLost),
                (_, own) => Ok(own),
            }
        };
        let quotes = quotes(&self.draft.body).into_iter().map(|own| match own {
            Ok(own) => (Place::Body(own.line), quote(&own)),
            Err(line) => (Place::Body(line), Err(Reason::QuoteForm)),
        });
        let excerpts = self.evidence.iter().zip(1..).filter_map(|(own, at)| {
            let found = match look(&own.to, &own.excerpt.as_ref()?.body) {
                Match::Unlike => Err(Reason::QuoteUnlike),
                // 送れないか、失われた根拠は、その参照で断る
                Match::Withheld | Match::Lost => Ok(Match::Unread),
                own => Ok(own),
            };
            Some((Place::Part(Field::Excerpt, at), found))
        });
        quotes.chain(excerpts).collect()
    }

    /// 原本にある抜粋を、KBPが写したものとし、抜粋がなければ、示された行を写す
    fn with_excerpts(&self, seen: &Seen) -> Self {
        let mut own = self.clone();
        for proof in &mut own.evidence {
            let Some(original) = seen.originals.get(&proof.to.to_string()) else {
                continue;
            };
            match &mut proof.excerpt {
                Some(own) => own.copied = original.matches(&proof.to, &own.body) == Match::Same,
                None => {
                    let copy = original.copy(&proof.to);
                    proof.excerpt = copy.map(|body| Excerpt { body, copied: true });
                }
            }
        }
        own
    }

    /// 外れた検査のすべて。送れない参照を初めに、後は検査の順に並べる。使えない参照があれば、版と循環は、まだ
    /// 見られない
    pub fn examine(&self, secret_checked: bool, seen: &Seen) -> Vec<(Check, Reject)> {
        let mut all: Vec<(Check, Reject)> = Vec::new();
        let mut fail = |check, own: Reject| {
            let place = match own.place {
                // 書いた人から見れば、`topics` ではない
                Some(Place::Part(Field::Topic, at)) if self.action == Action::Words => {
                    Some(Place::Nth("words", at))
                }
                own => own,
            };
            let own = Reject { place, ..own };
            let same =
                |old: &(Check, Reject)| (old.1.reason, old.1.place) == (own.reason, own.place);
            if !all.iter().any(same) {
                all.push((check, own));
            }
        };
        let missing = self.missing();
        if !missing.is_empty() {
            let own = Reason::Lacking.into();
            fail(Check::Fields, Reject { missing, ..own });
        }
        for (place, own) in self.all_texts() {
            if let Err(own) = check(true, place, own.into()) {
                fail(Check::Fields, own);
            }
            let place_of = [Field::AppliesWhen, Field::NotWhen, Field::CheckedScope];
            let scene = place_of.iter().any(|own| place == Place::Item(*own));
            if scene && own.lines().any(|line| line.starts_with("## ")) {
                fail(Check::Fields, at(place, Reason::HeadingInText));
            }
        }
        let knows = matches!(self.action, Action::New | Action::Revise);
        let faults = if knows {
            self.draft.faults()
        } else {
            Vec::new()
        };
        faults.into_iter().for_each(|own| fail(Check::Fields, own));
        for (name, size, most) in [
            ("basis", self.basis.len(), MOST),
            ("replaces", self.replaces.len(), MOST),
            ("cancel_evidence", self.cancel.len(), MOST),
            ("remove_relations", self.remove.len(), MOST),
            ("remove_examples", self.forget.len(), MOST),
            ("words", self.synonyms().count(), PARTS),
            ("words の add", self.adds().count(), PARTS),
            ("words の remove", self.cuts().count(), PARTS),
            ("show", self.show.len(), PARTS),
            ("hide", self.hide.len(), PARTS),
        ] {
            let many = too_many(name, size, most);
            many.into_iter().for_each(|own| fail(Check::Fields, own));
        }
        for (place, reason, own) in &seen.closed {
            fail(Check::Refs, refused(*place, *reason, *own));
        }
        self.parts(seen, &mut fail);
        self.kept_examples(seen, &mut fail);
        self.overlaps(seen, &mut fail);
        self.reworded(seen, &mut fail);
        if seen.closed.is_empty() {
            for (place, own) in self.current() {
                let Some((newest, state)) = seen.newest.get(&own.id()) else {
                    continue;
                };
                let loose = self.action == Action::Link && self.target == Some(own);
                let reason = match (Some(*newest) == own.part(), state) {
                    (false, _) => Reason::KnowledgeChanged,
                    (true, State::Current) => continue,
                    (true, _) if loose => continue,
                    (true, _) => Reason::NotCurrent,
                };
                fail(Check::Base, refused(place, reason, Some(own)));
            }
            if self.is_same(seen) {
                // 同義語が、もう結ばれていることも分かる
                let ours = self.synonyms().map(|own| own.1);
                let ours = ours.chain(self.adds().map(|own| own.1));
                let tied = ours.flat_map(|own| seen.tied(own));
                let told = tied.flat_map(|own| own.told.clone()).collect();
                let overlap = Overlap {
                    told,
                    ..Overlap::default()
                };
                let overlap = Some(Box::new(overlap));
                let own = Reason::NoChange.into();
                fail(Check::Fields, Reject { overlap, ..own });
            }
            let now = seen.target.as_ref().filter(|now| {
                let same = self.target.and_then(|own| own.part()) == Some(now.now.version);
                let given = self.scope.wanted != Wanted::default();
                same && given && self.action == Action::Scope
            });
            if let Some((check, reason)) = now.and_then(|own| self.scope.fault(&own.value)) {
                fail(check, reason.into());
            }
            self.cycles(&seen.edges, &mut fail);
        }
        for (place, own) in self.matched(seen) {
            if let Err(reason) = own {
                fail(Check::Quote, at(place, reason));
            }
        }
        if !secret_checked {
            for (place, own) in self.all_texts() {
                if let Err(own) = secret(place, own) {
                    fail(Check::Secret, own);
                }
            }
            for (place, own) in self.cited() {
                if let Err(own) = secrets::reference(own, place) {
                    fail(Check::Secret, own);
                }
            }
        }
        let secret = all.iter().any(|own| own.0 == Check::Secret);
        let tried = seen.tried.as_ref().filter(|_| !secret);
        let fallen = tried.and_then(|own| refusal(&own.fallen, None));
        all.extend(fallen.map(|own| (Check::Examples, own)));
        all.sort_by_key(|own| (own.1.reason != Reason::RefWithheld, own.0));
        all
    }

    /// 根拠と関係を、対象の今のものと合わせて見る。取り消してから、同じものを足せる
    fn parts(&self, seen: &Seen, fail: &mut dyn FnMut(Check, Reject)) {
        let mut now = seen.target.as_ref().map(|own| own.now.clone());
        let mut bad = |place, reason| fail(Check::Fields, at(place, reason));
        if let Some(now) = &mut now {
            for ((id, _), n) in self.cancel.iter().zip(1..) {
                match now.evidence.iter().position(|own| own.0 == *id) {
                    Some(found) => drop(now.evidence.remove(found)),
                    None => bad(Place::Nth("cancel_evidence", n), Reason::NoEvidence),
                }
            }
            for (id, n) in self.remove.iter().zip(1..) {
                let place = Place::Nth("remove_relations", n);
                match now.relations.iter().position(|own| own.0 == *id) {
                    Some(found) if now.relations.remove(found).1 != Relation::Supersedes => {}
                    Some(_) => bad(place, Reason::UseReplaces),
                    None => bad(place, Reason::NoRelation),
                }
            }
        }
        for ((kind, _), n) in self.relations.iter().zip(1..) {
            if *kind == Relation::Supersedes {
                bad(Place::Relation(n), Reason::UseReplaces);
            }
        }
        for (own, n) in self.replaces.iter().zip(0..) {
            if self.replaces[..n].iter().any(|old| old.id() == own.id()) {
                bad(Place::Nth("replaces", n + 1), Reason::BadRelation);
            }
        }
        let ids = [self.target, self.replaced_by].map(|own| own.map(|own| own.id()));
        if ids[0].is_some() && ids[0] == ids[1] {
            bad(Place::Named("replaced_by"), Reason::BadState);
        }
        let now = now.as_ref();
        let held = now.map_or(&[][..], |own| &own.evidence);
        for own in knowledge::evidence_faults(held, &self.evidence) {
            use Reason::{BadBasis, NoDocument, SourceUnknown, WholeCommit};
            let refs = [WholeCommit, BadBasis, SourceUnknown, NoDocument].contains(&own.reason);
            fail(if refs { Check::Refs } else { Check::Fields }, own);
        }
        // 新しい知識には、まだIDがない
        let of = self.target.map_or(Ulid::from_bits(0), |own| own.id());
        let held = now.map_or(&[][..], |own| &own.relations);
        let bad = knowledge::relation_faults(of, held, &self.relations);
        bad.into_iter().for_each(|own| fail(Check::Fields, own));
    }

    /// 照合例を、対象の今のものと合わせて見る。同じ文は二度足せず、20件ずつまでで、方法には一つずつは残す
    fn kept_examples(&self, seen: &Seen, fail: &mut dyn FnMut(Check, Reject)) {
        let mut bad = |place, reason| fail(Check::Fields, at(place, reason));
        let now = seen.target.as_ref();
        if now.is_none() && self.action != Action::New {
            return;
        }
        let mut held: Vec<&Example> = now.iter().flat_map(|own| &own.examples).collect();
        let mut cut = Vec::new();
        for (id, n) in self.forget.iter().zip(1..) {
            match held.iter().position(|own| own.id == *id) {
                Some(found) => cut.push(held.remove(found).side),
                None => bad(Place::Nth("remove_examples", n), Reason::NoExample),
            }
        }
        // 出した後に、同じ文がほかから足されても、害はないので断らない
        let texts = held.iter().filter(|_| !seen.saved);
        let mut texts: Vec<&str> = texts.map(|own| &*own.text).collect();
        let method = now.is_some_and(|own| own.own.sort == Sort::Method);
        let turned = self.action == Action::Revise && self.draft.sort == Some(Sort::Method);
        let mut missing = Vec::new();
        for (side, all) in self.examples() {
            for (own, n) in all.iter().zip(1..) {
                if texts.contains(&&**own) {
                    bad(Place::Part(side.field(), n), Reason::ExampleRepeated);
                }
                texts.push(own);
            }
            let held = held.iter().filter(|own| own.side == side);
            let unseen = now.map_or(&[][..], |own| &own.unseen);
            let sent = held.clone().filter(|own| !unseen.contains(&own.id));
            let sent = sent.count() + all.len();
            let count = held.count() + all.len();
            let name = Place::Named(side.name());
            if all.len() <= PARTS && sent > PARTS {
                bad(name, Reason::TooManyItems);
            }
            if method && count == 0 && cut.contains(&side) {
                bad(name, Reason::LastExample);
            }
            if turned && !method && count == 0 {
                missing.push(side.name());
            }
        }
        if !missing.is_empty() {
            let own = Reason::NoExamples.into();
            fail(Check::Fields, Reject { missing, ..own });
        }
    }

    /// 足す同義語と、新しく書いた対象の語が、読む相手に見える、ほかの対象の語と重ならないか。改訂の前からある対象の語は、
    /// 後でほかの語の同義語になっていても、断らない
    fn overlaps(&self, seen: &Seen, fail: &mut dyn FnMut(Check, Reject)) {
        let mut bad = |place, reason, word: Option<&str>, told: &[_]| {
            fail(Check::Fields, overlapping(place, reason, word, told));
        };
        let topics = &self.draft.topics;
        for (own, n) in self.words.iter().zip(1..) {
            if !topics.contains(&own.topic) {
                bad(Place::Nth("words", n), Reason::NotTopic, None, &[]);
            }
        }
        for ((topic, word), n) in self.synonyms().zip(1..) {
            let place = Place::Part(Field::Synonym, n);
            let other = |own: &str| seen.even(own) != seen.even(topic);
            let same = |own: &str| seen.even(own) == seen.even(word);
            // 同じ変更案の中
            let named = topics.iter().map(|own| &**own).filter(|own| same(own));
            let tied = self.synonyms().filter(|own| same(own.1));
            let ours = named.chain(tied.map(|own| own.0)).find(|own| other(own));
            let mut theirs = seen.tied(word).iter();
            if let Some(own) = ours {
                bad(place, Reason::SynonymTaken, Some(own), &[]);
            } else if let Some(own) = theirs.find(|own| own.topic.even != seen.even(topic)) {
                let word = Some(&*own.topic.word);
                bad(place, Reason::SynonymTaken, word, &own.told);
            }
        }
        let before = match (self.action, &seen.target) {
            (Action::New, _) => &[][..],
            (Action::Revise, Some(now)) => &now.own.topics,
            _ => return,
        };
        for (own, n) in topics.iter().zip(1..) {
            let even = seen.even(own);
            if before.iter().any(|own| seen.even(own) == even) {
                continue;
            }
            if let Some(own) = seen.tied(own).iter().find(|own| own.topic.even != even) {
                let word = Some(&*own.topic.word);
                let place = Place::Part(Field::Topic, n);
                bad(place, Reason::TopicTaken, word, &own.told);
            }
        }
    }

    /// `words` の、外す語と足す語。重なりは、外した後の辞書で見る。比べるのは、読む相手に見えるものだけ
    fn reworded(&self, seen: &Seen, fail: &mut dyn FnMut(Check, Reject)) {
        let mut bad = |place, reason, word: Option<&Word>, told: &[_]| {
            let word = word.map(|own| &*own.word);
            fail(Check::Fields, overlapping(place, reason, word, told));
        };
        let unused = |to: &Axis| matches!(to, Axis::Topic(own) if seen.user(own).is_none());
        for (own, n) in self.edits.iter().zip(1..) {
            if unused(&own.to) {
                bad(Place::Nth("words", n), Reason::TopicUnused, None, &[]);
            }
        }
        let cuts: Vec<_> = self.cuts().map(|own| seen.key(own)).collect();
        for ((own, key), n) in self.cuts().zip(&cuts).zip(1..) {
            let reason = match &key.0 {
                _ if cuts[..n - 1].contains(key) => Reason::WordRepeated,
                Axis::Topic(topic) if *topic == key.1 => Reason::TopicName,
                _ if unused(own.0) || seen.bound(own).next().is_some() => continue,
                _ => Reason::WordMissing,
            };
            bad(Place::Part(Field::Cut, n), reason, None, &[]);
        }
        let adds: Vec<_> = self.adds().map(|own| seen.key(own)).collect();
        for ((own, key), n) in self.adds().zip(&adds).zip(1..) {
            let place = Place::Part(Field::Synonym, n);
            let Axis::Topic(topic) = &key.0 else {
                // 出した後に、ほかから足されても、害はないので断らない
                let held = seen.bound(own).next().filter(|_| !seen.saved);
                if cuts.contains(key) || adds[..n - 1].contains(key) || held.is_some() {
                    let told = held.and_then(|_| seen.source(own, &Ai::OPEN));
                    let told: Vec<_> = told
                        .into_iter()
                        .filter(|own| own.1 != Ai::OPEN)
                        .cloned()
                        .collect();
                    bad(place, Reason::WordRepeated, None, &told);
                }
                continue;
            };
            let other = |own: &&Tied| {
                let to = &own.topic.even;
                let kept =
                    *to == key.1 || !cuts.contains(&(Axis::Topic(to.clone()), key.1.clone()));
                to != topic && kept
            };
            let ours = self.adds().zip(&adds).find_map(|(own, one)| match own.0 {
                Axis::Topic(own) if one.1 == key.1 && one.0 != key.0 => Some(own),
                _ => None,
            });
            if cuts.contains(key) {
                bad(place, Reason::WordRepeated, None, &[]);
            } else if let Some(own) = ours {
                let (word, even) = (own.clone(), String::new());
                bad(place, Reason::SynonymTaken, Some(&Word { word, even }), &[]);
            } else if let Some(own) = seen.tied(own.1).iter().find(other) {
                bad(place, Reason::SynonymTaken, Some(&own.topic), &own.told);
            }
        }
    }

    /// 辞書を変えるか。もう見えている結び付きを足すだけなら、変えない。出した後は、ほかの採用で結ばれていても、足すものとする
    fn changes_words(&self, seen: &Seen) -> bool {
        let new = |topic: &str, word: &str| {
            let topic = seen.even(topic);
            let mut tied = seen.tied(word).iter();
            seen.even(word) != topic && (seen.saved || !tied.any(|own| own.topic.even == topic))
        };
        self.synonyms().any(|own| new(own.0, own.1))
            || self.cuts().next().is_some()
            || self.adds().any(|(to, word)| match to {
                Axis::Topic(topic) => new(topic, word),
                Axis::Work(_) => true,
            })
    }

    /// 変わる所がないか。見ていた版が今の版でなければ、比べない
    fn is_same(&self, seen: &Seen) -> bool {
        if self.touches_parts() || self.changes_words(seen) {
            return false;
        }
        match (self.action, &seen.target) {
            (Action::Link | Action::Words, _) => true,
            (Action::Revise, Some(now))
                if self.target.and_then(|own| own.part()) == Some(now.now.version) =>
            {
                let basis: BTreeSet<_> = self.basis.iter().map(Ref::to_string).collect();
                self.draft.checked_as(true).as_ref() == Ok(&now.own) && basis == now.basis
            }
            _ => false,
        }
    }

    /// `edges` を今ある関係として、循環するか
    pub fn loops(&self, edges: &[Edge]) -> bool {
        let mut found = false;
        self.cycles(edges, &mut |_, _| found = true);
        found
    }

    /// 足す関係の先から、同じ種類の関係をたどって、対象に戻らないか。新しい知識を指すものは、まだない
    fn cycles(&self, edges: &[Edge], fail: &mut dyn FnMut(Check, Reject)) {
        let Some(target) = self.target.map(|own| own.id()) else {
            return;
        };
        let reaches = |kind, from, to| reaches(edges, kind, from, to);
        for ((kind, to), at_) in self.relations.iter().zip(1..) {
            let known = matches!(kind, Relation::Premise | Relation::General);
            if known && to.id() != target && reaches(*kind, to.id(), target) {
                fail(Check::Cycle, at(Place::Relation(at_), Reason::Cycle));
            }
        }
        // 置き換え先が、対象を置き換えることになる
        let next = self.replaced_by.map(|own| own.id());
        let next = next.filter(|own| *own != target);
        if next.is_some_and(|own| reaches(Relation::Supersedes, target, own)) {
            let place = Place::Named("replaced_by");
            fail(Check::Cycle, at(place, Reason::Cycle));
        }
    }
}

/// `from` から、同じ種類の関係をたどって、`to` に着くか
pub(crate) fn reaches(edges: &[Edge], kind: Relation, from: Ulid, to: Ulid) -> bool {
    let (mut met, mut left) = (BTreeSet::from([from]), Vec::from([from]));
    while let Some(own) = left.pop() {
        let next = edges.iter();
        let next = next.filter(|edge| (edge.0, edge.1) == (kind, own));
        left.extend(next.map(|edge| edge.2).filter(|own| met.insert(*own)));
    }
    met.contains(&to)
}

/// 直すか取り下げる変更案と、見ていた版、今の状態。変更案がなければ `now` は `None`
#[derive(Clone, Debug)]
pub struct Revised {
    pub id: Ulid,
    pub seen: u64,
    pub now: Option<Current>,
}

impl Revised {
    /// 渡された版が今の版で、まだ終わっていないか。送れるかを、先に見る。`may` なら、送れなくてもよい
    fn unfinished(&self, may: bool) -> Result<(Obj, &Current), Reject> {
        let now = self.now.as_ref().ok_or(Reason::NoProposal)?;
        let own = Obj::new(Kind::Proposal, self.id, Some(self.seen));
        let own = own.ok_or(Reason::NoProposal)?;
        let reason = match now.state {
            _ if !may && !now.readable => Reason::RefWithheld,
            _ if now.version != self.seen => Reason::ProposalChanged,
            State::Open | State::Returned => return Ok((own, now)),
            _ => Reason::ProposalFinished,
        };
        let refs = [own].into();
        let own = reason.into();
        Err(Reject { refs, ..own })
    }
}

/// 変更案か、直した版を作る。`revised` は、直すものと、次に付ける番号。`conversation` は、会話の値のファイルを読めなければ `None`。`known` は、元の
/// 今の値
#[allow(clippy::too_many_arguments, reason = "どれも、呼ぶ側が別々に読む")]
pub fn write<E: From<Reject>>(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    caller: &Caller,
    own: &Proposal,
    revised: Option<(&Revised, u64)>,
    seen: &Seen,
    conversation: Option<Conversation>,
    mut known: impl FnMut(&Basis) -> Result<BTreeMap<Obj, Scope>, E>,
) -> Result<Outcome, E> {
    // 送れるかは、直す変更案との食い違いや、ほかの誤りより先に示す（KBP-11）
    let failed = own.examine(request.secret_checked, seen).into_iter().next();
    let failed = failed.map(|own| own.1);
    if let Some(own) = failed
        .clone()
        .filter(|own| own.reason == Reason::RefWithheld)
    {
        return Err(own.into());
    }
    let (id, version, before) = match revised {
        None => (ids(), 1, None),
        Some((last, next)) => {
            let (before, now) = last.unfinished(false)?;
            if (now.action, now.target) != (own.action, own.target.map(|own| own.id())) {
                return Err(Reject::from(Reason::OtherTarget).into());
            }
            if let Some(of) = now.restores {
                let (reason, of) = match caller.is_person_itself() {
                    true => (Reason::RestoringStays, before),
                    false => (Reason::RestoringNeedsPerson, of),
                };
                let refs = [of].into();
                return Err(Reject {
                    refs,
                    ..reason.into()
                }
                .into());
            }
            (last.id, next, Some(before))
        }
    };
    let obj = Obj::new(Kind::Proposal, id, Some(version));
    let obj = obj.ok_or(Reject::from(Reason::NoProposal))?;
    if let Some(own) = failed {
        return Err(own.into());
    }
    let mut own = own.with_excerpts(seen);
    if own.action == Action::Scope {
        own.scope.written = seen.target.as_ref().map(|own| own.value.clone());
    }
    let own = &own;
    let conversation = conversation.ok_or(Reject::from(Reason::ConversationUnreadable))?;

    let mut changes = Vec::new();
    let mut texts = Vec::new();
    let title = seen.target.as_ref().map(|own| &*own.own.title);
    let title = title.or((own.action == Action::Words).then_some("語の変更"));
    let title = title.filter(|_| own.draft.title.is_empty());
    let title = title.map(|own| (Place::Item(Field::Title), own));
    let about = match own.action {
        Action::Scope => "公開範囲を緩める",
        _ => &*own.draft.summary,
    };
    let about = (Place::Item(Field::About), about);
    let about = own.about.trim().is_empty().then_some(about);
    for (place, body) in title.into_iter().chain(about).chain(own.texts()) {
        let (field, n) = match place {
            Place::Item(field) => (field, 1),
            Place::Part(field, at) => (field, u32::try_from(at).unwrap_or(u32::MAX)),
            _ => continue,
        };
        let id = ids();
        changes.push(text(id, obj, field, body.into()));
        texts.push((field, n, id));
    }
    let (more, evidence) =
        knowledge::evidence(ids, true, obj, &[], &own.evidence, conversation.clone())?;
    changes.extend(more);
    let mut cancel = Vec::new();
    for ((id, body), at) in own.cancel.iter().zip(1..) {
        let place = Place::Part(Field::Reason, at);
        let (reason, more) = knowledge::reason(ids, true, place, body, conversation.clone())?;
        changes.extend(more);
        cancel.push((*id, reason));
    }
    // 渡し直した補足、抜粋、理由も、この版と同じに、前の版の値を合わせてつなぐ。原本から写した抜粋は、原本だけに従う
    for change in &mut changes {
        if let (Change::Create(all), Some(before)) = (change, before) {
            let all = all.values_mut();
            let all = all.filter(|own| own.conversation != Conversation::Copied);
            all.for_each(|own| own.basis.push(Basis::one(before)));
        }
    }

    // 対象と置き換える知識も、中身を見せるので、元にした資料に入る。初めの並びは、`links` で返すもの
    let mut cited = own.basis.clone();
    for obj in own.target.iter().chain(&own.replaces) {
        let obj = Ref::parse(&obj.to_string());
        cited.extend(obj.filter(|own| !cited.contains(own)));
    }
    // 外す語の文は、足した変更案から、対象の語の文は、それを使う知識から来ている。書き手が挙げ忘れても、送れない相手に、その文が
    // 届かないようにする（KBP-10）
    let now = conversation.now().unwrap_or(Ai::OPEN);
    let cuts = own.cuts().filter_map(|own| seen.source(own, &now));
    let ends = own.ends().filter_map(|own| seen.user(own));
    for from in cuts.chain(ends.filter_map(|own| loosest(&own.users, &now))) {
        let obj = Ref::parse(&from.0.to_string());
        cited.extend(obj.filter(|own| !cited.contains(own)));
    }
    let mut basis = Vec::new();
    for own in &cited {
        let known = own.basis().map_err(Reject::from)?;
        basis.push(known.ok_or_else(|| Reject::from(own.unknown_source()))?);
    }
    let proofs: Vec<Ref> = own.evidence.iter().map(|own| own.to.clone()).collect();
    let place = |at| Place::Part(Field::Reference, at);
    basis.extend(sources("evidence", &proofs, place)?);
    basis.extend(before.map(Basis::one));
    let new = New {
        own: first(),
        conversation,
        basis,
    };
    let stricter = stricter(&new, &mut known)?;
    let new = [(obj, new)].into();
    let value = written(&new, &mut known)?.remove(&obj);

    let all: Vec<_> = cited.iter().map(|own| worded(ids, own)).collect();
    let words = all.iter().flat_map(Ref::words);
    changes.extend(words.map(|own| text(own.id, obj, Field::Reference, own.body)));
    changes.push(Change::Refs {
        obj,
        role: Role::Basis,
        all,
    });
    // 文字は、操作の発端として、もう置いてある
    changes.push(Change::Refs {
        obj,
        role: Role::Source,
        all: request.source.iter().cloned().collect(),
    });
    changes.push(Change::Proposal {
        own: Box::new(Version {
            obj,
            own: own.clone(),
            texts,
            evidence,
            cancel,
            author: caller.by,
        }),
        state: State::Open,
    });
    // 値の行があれば、元と参照は、もう足せない
    changes.push(Change::Create(new));
    if before.is_some() {
        changes.push(changed(obj, request.source.clone()));
    }
    let ai = value.map(|own| own.value.ai);
    Ok(Outcome {
        stricter,
        ..outcome(changes, obj, State::Open, before.is_none(), ai)
    })
}

pub(crate) fn changed(obj: Obj, source: Option<Source>) -> Change {
    Change::Event(Event {
        kind: EventKind::State,
        obj,
        source,
    })
}

/// 取り下げる。版を一つでも書いた担当は、もう読めなくなっていても取り下げられる
pub fn withdraw(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    actors: &Actors,
    caller: &Caller,
    last: &Revised,
    why: &str,
    conversation: Option<Conversation>,
) -> Result<Outcome, Reject> {
    let mut authors = last.now.iter().flat_map(|own| &own.authors);
    let author = authors.any(|own| actors.same_person(*own, caller.by));
    let (of, now) = last.unfinished(author)?;
    if let Some(target) = now.restores {
        // 採用と却下を断るときと同じに、エージェントには、対象の知識を示す
        let (reason, own) = match caller.kind {
            ActorKind::Person => (Reason::RestoringStays, of),
            _ => (Reason::RestoringNeedsPerson, target),
        };
        let refs = [own].into();
        return Err(Reject {
            refs,
            ..reason.into()
        });
    }
    if !author {
        caller.person().map_err(|own| match own {
            Reason::NeedsPerson => Reason::NotAuthor,
            own => own,
        })?;
    }
    let (mut changes, mut reason) = (Vec::new(), None);
    if !why.trim().is_empty() {
        let conversation = conversation.ok_or(Reason::ConversationUnreadable)?;
        let place = Place::Item(Field::Reason);
        let checked = request.secret_checked;
        let (id, more) = knowledge::reason(ids, checked, place, why, conversation)?;
        (reason, changes) = (Some(id), more);
    }
    let to = State::Withdrawn;
    changes.push(Change::Decide(Decision {
        id: ids(),
        of,
        to,
        reason,
        by_author: author,
        decided: None,
        adopted: None,
    }));
    changes.push(changed(of, now.source.clone()));
    Ok(outcome(changes, of, to, false, None))
}
