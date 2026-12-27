//! 開くか確かめる取り込み元の文書を、索引か `git` から読む（`docs/detail.md` の6章「取り込み元の文書」）。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::collection::{Class, Collection, Settings};
use kbp_rules::ids::Time;
use kbp_rules::in_git::{InGit, Sought};
use kbp_rules::markdown::Document;
use kbp_rules::quote::Text;
use kbp_rules::reading::Body;
use kbp_rules::refs::{Hex, Ref, encoded};
use kbp_rules::visibility::{Reader, Scope};
use kbp_store::{Documents, Indexed, Store, indexing, nfc};

use crate::call::Call;
use crate::documents::look;
use crate::refusal::Refusal;
use crate::stamp::rfc3339;

/// 登録していないか、外した取り込み元のものを断る文
pub const UNREGISTERED: &str = "このリポジトリは、取り込み元に登録されていない";

/// 読んだ文書か、コミットの全体
pub struct Paper {
    /// 箇所のない参照。コミットは全体の番号にする
    pub name: String,
    pub collection: String,
    /// 今の登録で索引に入れる文書なら、その分類
    pub class: Option<Class>,
    pub value: Scope,
    /// 索引が最後に読んだコミットの日時
    pub at: Time,
    /// 凍結した取り込み元のものか
    pub frozen: bool,
    /// 本線にないパスの、今の文書なら、読んだ枝
    pub branch: Option<String>,
    /// 今の文書なら、ほかの枝の先頭にある、中身の違う版の種類の数
    pub others: u32,
    pub title: String,
    pub summary: String,
    /// 索引が最後に読んだコミットの中身と違えば、その参照。そこになければ `Some(None)`
    pub newer: Option<Option<String>>,
    /// コミットの全体か、文章として読めなければ `None`
    pub body: Option<Body<'static>>,
}

/// 開けない訳
pub enum Closed {
    Withheld,
    Unregistered,
    Missing,
    Ambiguous,
    Unread(String),
}

/// 箇所を除いた参照ごとの、読んだ結果
#[derive(Default)]
pub struct Papers(BTreeMap<String, Result<Paper, Closed>>);

impl Papers {
    pub fn of(&self, to: &Ref) -> Option<&Result<Paper, Closed>> {
        self.0.get(&to.without_spot().to_string())
    }
}

/// 読む所
struct Place<'a> {
    of: &'a Collection,
    path: Option<String>,
    value: Scope,
    /// 索引が最後に読んだコミットと日時。本線にないパスなら、読んだ枝のもの
    commit: Hex,
    at: Time,
    branch: Option<String>,
    others: u32,
}

/// `asked` は、参照と、全体の文が要るか。索引が今の登録で読んだ、全体の番号のコミットの文書は、索引から読む。`fresh` なら、いつも
/// `git` で確かめる。`reader` に送れないものは、どこからも読まない（KBP-11）
pub fn read(
    call: &Call,
    store: &Store,
    reader: &Reader,
    asked: &[(Ref, bool)],
    fresh: bool,
) -> Result<Papers, Refusal> {
    let mut papers = Papers::default();
    if asked.is_empty() {
        return Ok(papers);
    }
    let registered = store.collections()?;
    // 索引が使えなくても、送れるかと、登録があるかは答える
    let index = store.documents().ok().flatten();
    let states = index.as_ref().and_then(|own| own.states().ok());
    let states = states.unwrap_or_default();
    let mut left = Vec::new();
    for (to, whole) in asked {
        let key = to.without_spot().to_string();
        let place = match place(&registered, reader, to, index.as_ref(), |of| {
            states.get(&of.id)
        }) {
            Ok(own) => own,
            Err(own) => {
                papers.0.insert(key, Err(own));
                continue;
            }
        };
        let state = states.get(&place.of.id).filter(|_| !fresh);
        let found = index.as_ref().zip(state);
        let found = found.and_then(|(index, state)| indexed(index, state, &place, to, *whole));
        match found {
            Some(own) => drop(papers.0.insert(key, Ok(own))),
            None => left.push((key, to, place)),
        }
    }
    let mut once = BTreeSet::new();
    let refs = left.iter().flat_map(|(_, to, own)| {
        let to = to.without_spot();
        [to.with_commit(&own.commit), to]
    });
    let refs = refs.filter(|own| once.insert(own.to_string()));
    let refs: Vec<Ref> = refs.collect();
    let looked = look(call, store, reader, &refs, true)?;
    for (key, to, place) in left {
        papers.0.insert(key, sought(&looked, to, place));
    }
    Ok(papers)
}

fn place<'a>(
    registered: &'a [Collection],
    reader: &Reader,
    to: &Ref,
    index: Option<&Documents>,
    state: impl Fn(&Collection) -> Option<&'a Indexed>,
) -> Result<Place<'a>, Closed> {
    let own = to.document().ok_or(Closed::Unregistered)?;
    let of = registered.iter().find(|one| one.repo == own.repo);
    let of = of.ok_or(Closed::Unregistered)?;
    let value = of.settings.scope_at(own.path.as_deref(), nfc);
    if !value.ai.readable_by(reader) {
        return Err(Closed::Withheld);
    }
    if !of.active {
        return Err(Closed::Unregistered);
    }
    match to {
        Ref::Git { path, .. } if path.is_some() == own.path.is_some() => {}
        // どのコミットにもないパスか、読み取れない参照
        _ => return Err(Closed::Missing),
    }
    let commit = state(of).and_then(|own| own.commit.as_ref());
    let commit = commit.and_then(|own| Some((Hex::parse(&own.0)?, own.1)));
    // 凍結したものは、文書ごとに、読んだ枝が違う
    let found = own.path.as_deref().filter(|_| of.frozen).zip(index);
    let found = found.and_then(|(path, index)| index.file(of.id, path).ok()?);
    let others = found.as_ref().map_or(0, |own| own.others);
    let elsewhere = found.and_then(|own| own.elsewhere);
    let branch = elsewhere.as_ref().map(|own| own.branch.clone());
    let commit = match elsewhere {
        Some(own) => Hex::parse(&own.commit.0).map(|commit| (commit, own.commit.1)),
        None => commit,
    };
    let (commit, at) = commit.ok_or_else(|| {
        let name = &of.settings.name;
        Closed::Unread(format!(
            "「{name}」の索引がないか、使えない。sync で読み直せる"
        ))
    })?;
    Ok(Place {
        of,
        path: own.path,
        value,
        commit,
        at,
        branch,
        others,
    })
}

/// 索引にある今の文書。索引だけでは足りなければ `None`
fn indexed(
    index: &Documents,
    state: &Indexed,
    place: &Place,
    to: &Ref,
    whole: bool,
) -> Option<Paper> {
    let path = place.path.as_deref()?;
    let same = matches!(to, Ref::Git { commit, .. } if *commit == place.commit);
    if !same || state.indexing.as_ref() != Some(&indexing(place.of)) {
        return None;
    }
    let found = index.file(place.of.id, path).ok()??;
    let name = name(to, &place.commit, Some(path));
    let body = Body::from_parts(&name, index.parts(&found).ok()?);
    (!body.lacks(to, whole)).then(|| Paper {
        title: found.title,
        summary: found.summary,
        body: Some(body),
        ..place.paper(name, None)
    })
}

fn sought(looked: &InGit, to: &Ref, place: Place) -> Result<Paper, Closed> {
    let unread = |why: &str| {
        let (name, at) = (&place.of.settings.name, rfc3339(place.at));
        Closed::Unread(format!(
            "「{name}」を読めない：{why}。最後に読めたコミットは {at} のもの"
        ))
    };
    let (commit, blob, text) = match looked.of(to) {
        Some(Sought::Found { commit, blob, text }) => (commit, blob, text),
        Some(Sought::Missing) => return Err(Closed::Missing),
        Some(Sought::Ambiguous) => return Err(Closed::Ambiguous),
        Some(Sought::Unread(why)) => return Err(unread(why.message())),
        // 読む前に、登録が変わった
        None => return Err(unread("登録が変わった")),
    };
    let path = place.path.as_deref();
    let current = name(to, &place.commit, path);
    let newer = match looked.of(&to.with_commit(&place.commit)) {
        _ if *commit == place.commit => None,
        Some(Sought::Found { blob: own, .. }) if path.is_some() && own == blob => None,
        Some(Sought::Found { .. }) => Some(Some(current)),
        _ => Some(None),
    };
    let mut own = place.paper(name(to, commit, path), newer);
    // 前のコミットは、どの枝のものか分からない
    if *commit != place.commit {
        (own.branch, own.others) = (None, 0);
    }
    let Some(path) = path else {
        let short: String = commit.as_str().chars().take(12).collect();
        return Ok(Paper {
            title: format!("{} のコミット {short}", own.collection),
            ..own
        });
    };
    let text = text.as_ref().map(Text::as_str);
    let found = text.filter(|_| own.class.is_some());
    let found = found.map(Document::parse);
    let (title, summary) = found.map_or((None, String::new()), |own| (own.title, own.summary));
    let file = path.rsplit('/').next().unwrap_or(path);
    Ok(Paper {
        title: title.unwrap_or_else(|| file.into()),
        summary,
        body: text.map(|text| Body::new(&own.name, String::from(text))),
        ..own
    })
}

fn name(to: &Ref, commit: &Hex, path: Option<&str>) -> String {
    let path = path.map(|own| format!(":{}", encoded(own)));
    format!(
        "{}@{}{}",
        to.target(),
        commit.as_str(),
        path.unwrap_or_default()
    )
}

impl Place<'_> {
    fn paper(&self, name: String, newer: Option<Option<String>>) -> Paper {
        let settings: &Settings = &self.of.settings;
        Paper {
            name,
            collection: settings.name.clone(),
            class: self
                .path
                .as_deref()
                .and_then(|own| settings.indexed(own, nfc)),
            value: self.value.clone(),
            at: self.at,
            frozen: self.of.frozen,
            branch: self.branch.clone(),
            others: self.others,
            title: String::new(),
            summary: String::new(),
            newer,
            body: None,
        }
    }
}
