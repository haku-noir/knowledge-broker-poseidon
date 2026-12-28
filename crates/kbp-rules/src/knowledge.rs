//! 知識の版、根拠、関係。採用（KBP-5）が呼ぶ部品で、どれも、当てる変更の並びを返す。
//!
//! 判断した人、対象の版が今の版か、関係と置き換えの循環は、呼ぶ側が確かめる。更新番号は、保存の側が、
//! 操作ごとに1つだけ上げる。版は、書いた後は書き換えない（KBP-2）。

use alloc::collections::BTreeSet;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::convert::Infallible;

use crate::actors::By;
use crate::change::{Change, Field, NewText, Request, State};
use crate::ids::Ulid;
use crate::names::names;
use crate::objects::{Kind, Obj};
use crate::reason::{Place, Reason, Reject};
use crate::refs::{Ref, Role, Worded};
use crate::review::Back;
use crate::secrets;
use crate::visibility::{Ai, Conversation, External, Permit, Scope};
use crate::written::{Basis, New};

names! {
    /// 知識の種類
    Sort {
        /// 知見：何が成り立つか、何が起きるか
        Finding = "finding",
        /// 方法：どんなときに、何をするか
        Method = "method",
    }
    /// 作業の種類
    Work {
        Research = "research",
        Design = "design",
        Build = "build",
        Fix = "fix",
        Improve = "improve",
        Test = "test",
        Measure = "measure",
        Review = "review",
        Migrate = "migrate",
        Configure = "configure",
        Release = "release",
        Operate = "operate",
        Write = "write",
        Produce = "produce",
    }
    /// 裏付け
    Support {
        Hypothesis = "hypothesis",
        Confirmed = "confirmed",
        Refuted = "refuted",
    }
    Impact {
        High = "high",
        Normal = "normal",
    }
    /// 根拠の役割
    Proof {
        /// 由来
        Origin = "origin",
        Support = "support",
        Counter = "counter",
        /// 事例
        Case = "case",
        /// 適用結果
        Applied = "applied",
    }
    /// 照合の深さ
    Depth {
        Checked = "checked",
        Secondary = "secondary",
        Summary = "summary",
        Unchecked = "unchecked",
    }
    /// 知識どうしの関係。「この知識は、相手を…とする」と読む
    Relation {
        Premise = "premise",
        General = "general",
        Exception = "exception",
        Conflict = "conflict",
        Supersedes = "supersedes",
    }
}

/// 抜粋の上限。文字の数
pub(crate) const EXCERPT: usize = 600;
/// 本文の上限。UTF-8のバイト数
const BODY: usize = 32 * 1024;
const WORKS: usize = 5;
/// 例外、対象の語、場面の語の、それぞれの件数の上限
pub(crate) const PARTS: usize = 20;
/// 一度に足す、根拠と関係と、本文の元の、それぞれの件数の上限
pub(crate) const MOST: usize = 50;

/// 一つの版の中身。`T` は、入出力では文字、DBでは `texts` のID
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Knowledge<T = String> {
    pub sort: Sort,
    pub title: T,
    pub summary: T,
    /// 場面と環境の条件は、なければ、返すときに空の文字にする
    pub applies_when: Option<T>,
    pub not_when: Option<T>,
    pub env_note: Option<T>,
    pub exceptions: Vec<T>,
    /// 確認範囲と欠落
    pub checked_scope: T,
    pub body: T,
    pub works: Vec<Work>,
    pub topics: Vec<T>,
    pub cues: Vec<T>,
    pub support: Support,
    pub impact: Impact,
}

impl<T> Knowledge<T> {
    /// 文章だけを、項目の順に置き換える。文章のある所は、ここにすべてある
    pub fn try_map<U, E>(
        self,
        mut to: impl FnMut(Place, T) -> Result<U, E>,
    ) -> Result<Knowledge<U>, E> {
        let mut one = |field, own| to(Place::Item(field), own);
        let title = one(Field::Title, self.title)?;
        let summary = one(Field::Summary, self.summary)?;
        let mut some = |field, own: Option<T>| own.map(|own| one(field, own)).transpose();
        let applies_when = some(Field::AppliesWhen, self.applies_when)?;
        let not_when = some(Field::NotWhen, self.not_when)?;
        let env_note = some(Field::EnvNote, self.env_note)?;
        let checked_scope = one(Field::CheckedScope, self.checked_scope)?;
        let body = one(Field::Body, self.body)?;
        let mut all = |field, own: Vec<T>| -> Result<Vec<U>, E> {
            let own = own.into_iter().zip(1..);
            own.map(|(own, at)| to(Place::Part(field, at), own))
                .collect()
        };
        Ok(Knowledge {
            sort: self.sort,
            title,
            summary,
            applies_when,
            not_when,
            env_note,
            exceptions: all(Field::Exception, self.exceptions)?,
            checked_scope,
            body,
            works: self.works,
            topics: all(Field::Topic, self.topics)?,
            cues: all(Field::Cue, self.cues)?,
            support: self.support,
            impact: self.impact,
        })
    }
}

/// 書き手が渡した中身。空の文字は、渡さなかったのと同じ
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub sort: Option<Sort>,
    pub title: String,
    pub summary: String,
    pub applies_when: String,
    pub not_when: String,
    pub env_note: String,
    pub exceptions: Vec<String>,
    pub checked_scope: String,
    pub body: String,
    pub works: Vec<Work>,
    pub topics: Vec<String>,
    pub cues: Vec<String>,
    pub support: Option<Support>,
    pub impact: Option<Impact>,
}

impl Draft {
    /// 足りない必須の項目のすべて。場面と作業の種類は、方法でだけ要る
    pub fn missing(&self) -> Vec<&'static str> {
        let method = self.sort == Some(Sort::Method);
        let blank = |own: &str| own.trim().is_empty();
        let all = [
            ("kind", self.sort.is_none()),
            ("title", blank(&self.title)),
            ("summary", blank(&self.summary)),
            ("works", method && self.works.is_empty()),
            ("applies_when", method && blank(&self.applies_when)),
            ("not_when", method && blank(&self.not_when)),
            ("checked_scope", blank(&self.checked_scope)),
            ("body", blank(&self.body)),
            ("support", self.support.is_none()),
            ("impact", self.impact.is_none()),
        ];
        let all = all.into_iter().filter(|(_, lacking)| *lacking);
        all.map(|(name, _)| name).collect()
    }

    /// 文章のすべて。並びは、[`Knowledge::try_map`] と同じ
    pub(crate) fn texts(&self) -> Vec<(Place, &str)> {
        let items = [
            (Field::Title, &self.title),
            (Field::Summary, &self.summary),
            (Field::AppliesWhen, &self.applies_when),
            (Field::NotWhen, &self.not_when),
            (Field::EnvNote, &self.env_note),
            (Field::CheckedScope, &self.checked_scope),
            (Field::Body, &self.body),
        ];
        let items = items.map(|(field, own)| (Place::Item(field), &**own));
        let parts = [
            (Field::Exception, &self.exceptions),
            (Field::Topic, &self.topics),
            (Field::Cue, &self.cues),
        ];
        let parts = parts.iter().flat_map(|(field, all)| {
            let all = all.iter().zip(1..);
            all.map(|(own, at)| (Place::Part(*field, at), &**own))
        });
        items.into_iter().chain(parts).collect()
    }

    /// 作業の種類の重なりと、件数の誤りのすべて
    pub(crate) fn faults(&self) -> Vec<Reject> {
        let works: BTreeSet<_> = self.works.iter().collect();
        let bad = works.len() != self.works.len() || works.len() > WORKS;
        let bad = bad.then(|| at(Place::Named("works"), Reason::BadWorks));
        let parts = [
            ("exceptions", self.exceptions.len()),
            ("topics", self.topics.len()),
            ("cues", self.cues.len()),
        ];
        let parts = parts.into_iter();
        let parts = parts.filter_map(|(name, size)| too_many(name, size, PARTS));
        bad.into_iter().chain(parts).collect()
    }

    /// 中身を確かめる。足りない項目は、全部をまとめて返す
    pub fn checked(&self, request: &Request) -> Result<Knowledge, Reject> {
        self.checked_as(request.secret_checked)
    }

    /// 保存してある中身。足りない項目のあるもの（根拠だけの変更など）では `None`
    pub fn content(&self) -> Option<Knowledge> {
        self.checked_as(true).ok()
    }

    pub(crate) fn checked_as(&self, secret_checked: bool) -> Result<Knowledge, Reject> {
        let (Some(sort), Some(support), Some(impact), []) =
            (self.sort, self.support, self.impact, &*self.missing())
        else {
            return Err(Reject {
                missing: self.missing(),
                ..Reason::Lacking.into()
            });
        };
        first_of(self.faults())?;
        let some = |own: &String| (!own.trim().is_empty()).then(|| own.clone());
        let own = Knowledge {
            sort,
            title: self.title.clone(),
            summary: self.summary.clone(),
            applies_when: some(&self.applies_when),
            not_when: some(&self.not_when),
            env_note: some(&self.env_note),
            exceptions: self.exceptions.clone(),
            checked_scope: self.checked_scope.clone(),
            body: self.body.clone(),
            works: self.works.clone(),
            topics: self.topics.clone(),
            cues: self.cues.clone(),
            support,
            impact,
        };
        own.try_map(|place, text| check(secret_checked, place, text))
    }
}

/// 場所の付いた、断った結果
pub(crate) fn at(place: Place, reason: Reason) -> Reject {
    let place = Some(place);
    let own = reason.into();
    Reject { place, ..own }
}

pub(crate) fn too_many(name: &'static str, size: usize, most: usize) -> Option<Reject> {
    (size > most).then(|| at(Place::Named(name), Reason::TooManyItems))
}

/// 初めの誤りで断る
fn first_of(all: Vec<Reject>) -> Result<(), Reject> {
    all.into_iter().next().map_or(Ok(()), Err)
}

/// 一つの文章の、長さ、改行、秘密らしい文字列
pub(crate) fn check(secret_checked: bool, place: Place, text: String) -> Result<String, Reject> {
    let (Place::Item(field) | Place::Part(field, _)) = place else {
        return Ok(text);
    };
    let (most, one_line) = match field {
        Field::Title => (120, true),
        Field::Exception => (500, true),
        Field::Topic | Field::Synonym | Field::Cut | Field::Cue => (80, true),
        Field::Body => (usize::MAX, false),
        Field::CheckedScope => (2000, false),
        Field::Note | Field::Reason => (1000, false),
        Field::Excerpt => (EXCERPT, false),
        _ => (240, true),
    };
    let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    if text.trim().is_empty()
        || text.len() > BODY
        || text.chars().count() > most
        || (one_line && text.chars().any(breaks))
    {
        return Err(Reject {
            place: Some(place),
            ..Reason::BadKnowledge.into()
        });
    }
    if !secret_checked {
        secret(place, &text)?;
    }
    Ok(text)
}

/// 鍵の形の文字列がないか。本文では、行まで示す
pub(crate) fn secret(place: Place, text: &str) -> Result<(), Reject> {
    secrets::text(text, |line| match place {
        Place::Item(Field::Body) => Place::Body(line),
        _ => place,
    })
}

/// 書く版の、中身と元
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Write {
    pub draft: Draft,
    /// 本文を書く元にした資料。`links` で返す
    pub basis: Vec<Ref>,
    /// 値だけを合わせる資料。置き換える知識や、一緒に挙げた根拠
    pub also: Vec<Ref>,
    /// 書き手が決めた値
    pub own: Scope,
    /// 案を書いた人。操作した人は、採用した人
    pub author: By,
}

/// 第1版を作る
pub fn create(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    own: &Write,
    conversation: Option<Conversation>,
) -> Result<(Obj, Vec<Change>), Reject> {
    let id = ids();
    write(ids, request, (id, 1), None, own, conversation)
}

/// 新しい版を作る。`version` は、次の版の番号。`from` は、中身を写した元の版で、ふつうは今の版、採用を
/// 取り消すときは戻す先の版。その値を合わせ、つなぐので、挙げ忘れても緩まない（KBP-8）
pub fn revise(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    (id, version, from): (Ulid, u64, u64),
    own: &Write,
    conversation: Option<Conversation>,
) -> Result<(Obj, Vec<Change>), Reject> {
    let from = object(id, from)?;
    write(ids, request, (id, version), Some(from), own, conversation)
}

pub(crate) fn object(id: Ulid, version: u64) -> Result<Obj, Reject> {
    Obj::new(Kind::Knowledge, id, Some(version)).ok_or(Reason::NoKnowledge.into())
}

/// 元か根拠にする参照の、件数の誤りと、使えないもののすべて。`place` は、`all` の何番目かから、断る文に出す場所を
/// 作る
fn source_faults<'a>(
    name: &'static str,
    all: impl ExactSizeIterator<Item = &'a Ref>,
    place: fn(usize) -> Place,
) -> Vec<Reject> {
    let many = too_many(name, all.len(), MOST);
    let bad = all.zip(1..).filter_map(|(own, n)| match own.basis() {
        Ok(Some(_)) => None,
        Ok(None) => Some(at(place(n), own.unknown_source())),
        Err(reason) => Some(at(place(n), reason)),
    });
    many.into_iter().chain(bad).collect()
}

pub(crate) fn sources(
    name: &'static str,
    all: &[Ref],
    place: fn(usize) -> Place,
) -> Result<Vec<Basis>, Reject> {
    first_of(source_faults(name, all.iter(), place))?;
    let read = all.iter().map(|own| own.basis().ok().flatten());
    Ok(read.flatten().collect())
}

fn write(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    (id, version): (Ulid, u64),
    from: Option<Obj>,
    own: &Write,
    conversation: Option<Conversation>,
) -> Result<(Obj, Vec<Change>), Reject> {
    let content = own.draft.checked(request)?;
    let mut basis = sources("basis", &own.basis, Place::Basis)?;
    if !request.secret_checked {
        for (own, at) in own.basis.iter().zip(1..) {
            secrets::reference(own, Place::Basis(at))?;
        }
    }
    // 書き手が挙げたとは限らないので、場所は示さない
    let place = None;
    let also = sources("basis", &own.also, Place::Basis);
    basis.extend(also.map_err(|own| Reject { place, ..own })?);
    basis.extend(from.map(Basis::one));
    let new = New {
        own: own.own.clone(),
        conversation: conversation.ok_or(Reason::ConversationUnreadable)?,
        basis,
    };
    let obj = object(id, version)?;
    Ok((obj, lay(ids, obj, content, &own.basis, new, own.author)))
}

/// 前の版の中身で、次の版を作る。値は前の版の今の値で、つなぐのも前の版だけ（KBP-8）。何も新しく書いていないので、中身の検査
/// も、会話の値を合わせることもしない
pub(crate) fn restore(
    ids: &mut dyn FnMut() -> Ulid,
    own: &Back,
) -> Result<(Obj, Vec<Change>), Reject> {
    let obj = object(own.from.id(), own.next)?;
    let new = New {
        own: Scope::OPEN,
        conversation: Conversation::Copied,
        basis: [Basis::one(own.from)].into(),
    };
    let changes = lay(ids, obj, own.own.clone(), &own.basis, new, own.author);
    Ok((obj, changes))
}

/// 一つの版を書く変更
fn lay(
    ids: &mut dyn FnMut() -> Ulid,
    obj: Obj,
    content: Knowledge,
    basis: &[Ref],
    new: New,
    author: By,
) -> Vec<Change> {
    let mut changes = Vec::new();
    let Ok(content) = content.try_map(|place, body| {
        let id = ids();
        if let Place::Item(field) | Place::Part(field, _) = place {
            changes.push(text(id, obj, field, body));
        }
        Ok::<_, Infallible>(id)
    });
    let all: Vec<_> = basis.iter().map(|own| worded(ids, own)).collect();
    let words = all.iter().flat_map(Ref::words);
    changes.extend(words.map(|own| text(own.id, obj, Field::Reference, own.body)));
    let role = Role::Basis;
    changes.extend([
        Change::Refs { obj, role, all },
        Change::Knowledge {
            obj,
            own: content,
            author,
        },
        // 値の行があれば、元と参照は、もう足せない
        Change::Create([(obj, new)].into()),
    ]);
    changes
}

pub(crate) fn text(id: Ulid, obj: Obj, field: Field, body: String) -> Change {
    Change::Text(NewText {
        id,
        obj,
        field,
        body,
    })
}

pub(crate) fn worded(ids: &mut dyn FnMut() -> Ulid, own: &Ref) -> Ref<Worded> {
    own.clone().map(|body| Worded { id: ids(), body })
}

/// 足す根拠
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewEvidence {
    pub to: Ref,
    pub role: Proof,
    pub depth: Depth,
    pub excerpt: Option<Excerpt>,
    pub note: Option<String>,
}

/// 指す先からの抜粋
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Excerpt {
    pub body: String,
    /// KBPが、原本から写したか。書き手が写したものは、会話で読んだものが混ざり得るので、会話の値にも
    /// 合わせる（KBP-29）
    pub copied: bool,
}

/// `evidence` の行
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evidence {
    pub id: Ulid,
    /// 知識。変更案に挙げたものでは、変更案
    pub knowledge: Ulid,
    pub to: Ref<Worded>,
    pub role: Proof,
    pub depth: Depth,
    pub excerpt: Option<Ulid>,
    pub note: Option<Ulid>,
    /// 抜粋が原本にあると、この操作で確かめたか
    pub matched: bool,
    /// 統合か取り消しで写したなら、写した元の根拠
    pub copied_from: Option<Ulid>,
}

/// 知識の今の状態
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Current {
    /// 今の版
    pub version: u64,
    pub rev: u64,
    pub state: State,
    /// 取り消していない根拠の、ID、参照、役割
    pub evidence: Vec<(Ulid, Ref, Proof)>,
    /// 外していない関係の、ID、種類、相手
    pub relations: Vec<(Ulid, Relation, Obj)>,
}

/// 領域の初期値
pub(crate) fn first() -> Scope {
    Scope {
        ai: Ai::new(Permit::Allow, []),
        external: External::None,
    }
}

/// 別の値を持つ文章。その文章だけを伏せられる
pub(crate) fn apart(id: Ulid, field: Field, body: String, new: New) -> [Change; 2] {
    let obj = Obj::text(id);
    [
        text(id, obj, field, body),
        Change::Create([(obj, new)].into()),
    ]
}

/// 別の値を持つ文章を、値とつながりごと、新しい文章に写す。元の文章の今の値になり、元が後から厳しくなれば伝わる。
/// 写すだけで何も書いていないので、会話の値は合わせない
pub fn copy_text(
    ids: &mut dyn FnMut() -> Ulid,
    field: Field,
    from: &Worded,
) -> (Ulid, [Change; 2]) {
    let new = New {
        own: Scope::OPEN,
        conversation: Conversation::Copied,
        basis: [Basis::one(Obj::text(from.id))].into(),
    };
    let id = ids();
    (id, apart(id, field, from.body.clone(), new))
}

/// もうある根拠の中身。抜粋と補足は、元の文章のIDと一緒に持つ
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub id: Ulid,
    pub to: Ref,
    pub role: Proof,
    pub depth: Depth,
    pub excerpt: Option<Worded>,
    pub note: Option<Worded>,
}

/// もうある根拠を、新しいIDで、知識 `of` の根拠として写す
pub fn copy_evidence(ids: &mut dyn FnMut() -> Ulid, of: Obj, own: &Kept) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut copy = |field, own: &Option<Worded>| {
        own.as_ref().map(|own| {
            let (id, more) = copy_text(ids, field, own);
            changes.extend(more);
            id
        })
    };
    let excerpt = copy(Field::Excerpt, &own.excerpt);
    let note = copy(Field::Note, &own.note);
    let to = worded(ids, &own.to);
    let words = to.words().into_iter();
    changes.extend(words.map(|own| text(own.id, of, Field::Reference, own.body)));
    changes.push(Change::Evidence(Evidence {
        id: ids(),
        knowledge: of.id(),
        to,
        role: own.role,
        depth: own.depth,
        excerpt,
        note,
        matched: false,
        copied_from: Some(own.id),
    }));
    changes
}

/// 根拠を足す。`of` は、知識の今の版。`now` は、新しく作る知識なら `None`。知識の値は変わらない
pub fn add_evidence(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    of: Obj,
    now: Option<&Current>,
    new: &[NewEvidence],
    conversation: Option<Conversation>,
) -> Result<Vec<Change>, Reject> {
    let held = now.map_or(&[][..], |own| &own.evidence);
    let conversation = conversation.ok_or(Reason::ConversationUnreadable)?;
    let secret_checked = request.secret_checked;
    let (mut changes, all) = evidence(ids, secret_checked, of, held, new, conversation)?;
    changes.extend(all.into_iter().map(Change::Evidence));
    Ok(changes)
}

/// 挙げられた根拠の誤りのすべて。`held` は、今ある根拠
pub(crate) fn evidence_faults(held: &[(Ulid, Ref, Proof)], new: &[NewEvidence]) -> Vec<Reject> {
    let place = |n| Place::Part(Field::Reference, n);
    let whole = |own: &NewEvidence| {
        matches!(own.to, Ref::Git { path: None, .. })
            && (own.depth == Depth::Checked || own.excerpt.is_some())
    };
    let held = held.iter();
    let mut held: BTreeSet<_> = held.map(|(_, to, role)| (to.to_string(), *role)).collect();
    let (mut wholes, mut again) = (Vec::new(), Vec::new());
    for (own, n) in new.iter().zip(1..) {
        if whole(own) {
            wholes.push(at(place(n), Reason::WholeCommit));
        }
        if !held.insert((own.to.to_string(), own.role)) {
            again.push(at(place(n), Reason::EvidenceRepeated));
        }
    }
    let to = new.iter().map(|own| &own.to);
    wholes.extend(source_faults("evidence", to, place));
    wholes.extend(again);
    wholes
}

/// 挙げられた根拠を確かめ、中の文章と、根拠の行を作る。`of` は、文章の持ち主
pub(crate) fn evidence(
    ids: &mut dyn FnMut() -> Ulid,
    secret_checked: bool,
    of: Obj,
    held: &[(Ulid, Ref, Proof)],
    new: &[NewEvidence],
    conversation: Conversation,
) -> Result<(Vec<Change>, Vec<Evidence>), Reject> {
    first_of(evidence_faults(held, new))?;
    let to: Vec<Ref> = new.iter().map(|own| own.to.clone()).collect();
    let to = sources("evidence", &to, |n| Place::Part(Field::Reference, n))?;
    let (mut changes, mut all) = (Vec::new(), Vec::new());
    for ((own, basis), at) in new.iter().zip(to).zip(1..) {
        let place = Place::Part(Field::Reference, at);
        if !secret_checked {
            secrets::reference(&own.to, place)?;
        }
        let mut put = |field, body: &String, new| -> Result<Ulid, Reject> {
            let body = check(secret_checked, Place::Part(field, at), body.clone())?;
            let id = ids();
            changes.extend(apart(id, field, body, new));
            Ok(id)
        };
        let new = |basis, conversation| New {
            own: first(),
            conversation,
            basis,
        };
        let excerpt = own.excerpt.as_ref().map(|own| {
            let talk = match own.copied {
                true => Conversation::Copied,
                false => conversation.clone(),
            };
            put(Field::Excerpt, &own.body, new([basis.clone()].into(), talk))
        });
        let excerpt = excerpt.transpose()?;
        let note = own.note.as_ref();
        let note = note.map(|own| put(Field::Note, own, new(Vec::new(), conversation.clone())));
        let note = note.transpose()?;
        let to = worded(ids, &own.to);
        let words = to.words().into_iter();
        changes.extend(words.map(|own| text(own.id, of, Field::Reference, own.body)));
        all.push(Evidence {
            id: ids(),
            knowledge: of.id(),
            to,
            role: own.role,
            depth: own.depth,
            excerpt,
            note,
            matched: own.excerpt.as_ref().is_some_and(|own| own.copied),
            copied_from: None,
        });
    }
    Ok((changes, all))
}

/// 根拠を取り消す。行は残る
pub fn cancel_evidence(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    now: &Current,
    id: Ulid,
    reason: &str,
    conversation: Option<Conversation>,
) -> Result<Vec<Change>, Reject> {
    if !now.evidence.iter().any(|own| own.0 == id) {
        return Err(Reason::NoEvidence.into());
    }
    let place = Place::Item(Field::Reason);
    let conversation = conversation.ok_or(Reason::ConversationUnreadable)?;
    let own = self::reason(ids, request.secret_checked, place, reason, conversation)?;
    let (reason, mut changes) = own;
    changes.push(Change::CancelEvidence { id, reason });
    Ok(changes)
}

/// 理由の文章。会話の値を持ち、理由だけを伏せられる
pub(crate) fn reason(
    ids: &mut dyn FnMut() -> Ulid,
    secret_checked: bool,
    place: Place,
    body: &str,
    conversation: Conversation,
) -> Result<(Ulid, Vec<Change>), Reject> {
    let body = check(secret_checked, place, body.into())?;
    let new = New {
        own: first(),
        conversation,
        basis: Vec::new(),
    };
    let id = ids();
    Ok((id, apart(id, Field::Reason, body, new).into()))
}

/// 足す関係の誤りのすべて。`of` は、関係を持つ知識。`held` は、今ある関係
pub(crate) fn relation_faults(
    of: Ulid,
    held: &[(Ulid, Relation, Obj)],
    new: &[(Relation, Obj)],
) -> Vec<Reject> {
    let mut held: BTreeSet<_> = held.iter().map(|(_, kind, to)| (*kind, to.id())).collect();
    let bad = new.iter().zip(1..).filter(|((kind, to), _)| {
        let own = to.kind() != Kind::Knowledge || to.id() == of;
        own || !held.insert((*kind, to.id()))
    });
    let bad = bad.map(|(_, n)| at(Place::Relation(n), Reason::BadRelation));
    let many = too_many("relations", new.len(), MOST);
    many.into_iter().chain(bad).collect()
}

/// 関係を足す。相手は、版まで決める。`of` と `now` は [`add_evidence`] と同じ
pub fn relate(
    ids: &mut dyn FnMut() -> Ulid,
    of: Obj,
    now: Option<&Current>,
    new: &[(Relation, Obj)],
) -> Result<Vec<Change>, Reject> {
    let held = now.map_or(&[][..], |own| &own.relations);
    first_of(relation_faults(of.id(), held, new))?;
    let mut changes = Vec::new();
    for (kind, to) in new {
        changes.push(Change::Relate {
            id: ids(),
            knowledge: of.id(),
            kind: *kind,
            to: *to,
            copied_from: None,
        });
    }
    Ok(changes)
}

/// 関係を外す。行は残る
pub fn unrelate(now: &Current, id: Ulid) -> Result<Vec<Change>, Reject> {
    match now.relations.iter().any(|own| own.0 == id) {
        true => Ok([Change::Unrelate(id)].into()),
        false => Err(Reason::NoRelation.into()),
    }
}

/// 有効性を変える。`to` は置き換え先で、置き換え済みなら必ず要り、廃止なら省け、現行なら付けられない
pub fn set_state(id: Ulid, state: State, to: Option<Ulid>) -> Result<Vec<Change>, Reject> {
    let fits = match state {
        State::Current => to.is_none(),
        State::Superseded => to.is_some(),
        State::Retired => true,
        _ => false,
    };
    match fits && to != Some(id) {
        true => Ok([Change::Validity { id, state, to }].into()),
        false => Err(Reason::BadState.into()),
    }
}
