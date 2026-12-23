//! 参照（約束の2章）。`<製品>:<種類>/<ID>[@<版>][#<箇所>]` と、Gitの参照。
//!
//! パス、見出し、形の分からない参照は、人が書いた文字なので、`T` に分けて持つ。入出力では `String`、
//! DBの列では、`texts` の行のIDになる。ほかの列に文字を入れると、消去と秘密の検査から漏れる。

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::convert::Infallible;
use core::fmt;

use crate::ids::Ulid;
use crate::names::names;
use crate::objects::{Kind, Obj, number};
use crate::reason::Reason;
use crate::written::Basis;

names! {
    /// 参照の種類
    Target {
        WmhProject = "wmh:project",
        WmhActor = "wmh:actor",
        WmhGoal = "wmh:goal",
        WmhQuestion = "wmh:question",
        WmhTask = "wmh:task",
        WmhRun = "wmh:run",
        WmhReport = "wmh:report",
        WmhArtifact = "wmh:artifact",
        WmhDoc = "wmh:doc",
        KbpEntry = "kbp:entry",
        KbpSource = "kbp:source",
        KbpKnowledge = "kbp:knowledge",
        KbpProposal = "kbp:proposal",
        AczThread = "acz:thread",
        AczMessage = "acz:message",
        AczProfile = "acz:profile",
        AczWorkspace = "acz:workspace",
    }
    /// 数だけで書ける箇所
    Unit {
        Turn = "turn",
        Line = "line",
        Page = "page",
        /// 秒。数はミリ秒で持つ
        Time = "t",
    }
    /// 対象が、その参照をどう使ったか
    Role {
        Basis = "basis",
        Source = "source",
        /// 挙げただけ。`links` では返さない
        Cited = "cited",
    }
    /// `links` での合い方（`contracts/KBP-IO.md`）
    Match {
        Overlap = "overlap",
        Whole = "whole",
        Object = "object",
        Unclear = "unclear",
    }
}

/// 参照一つの長さの上限。文字の数
const LONGEST: usize = 2000;

/// Gitの番号。小文字の16進で、7文字から64文字
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hex(String);

impl Hex {
    fn parse(text: &str) -> Option<Self> {
        let hex = text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        (hex && (7..=64).contains(&text.len())).then(|| Self(text.into()))
    }
}

/// 参照の中の箇所
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spot<T> {
    /// 両端を含む範囲。一点なら、二つの数は同じ
    Range(Unit, u64, u64),
    /// 数だけでは書けないもの。`#` の後のすべて
    Text(T),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ref<T = String> {
    Object {
        kind: Target,
        id: Ulid,
        version: Option<u32>,
        spot: Option<Spot<T>>,
    },
    Git {
        repo: Hex,
        commit: Hex,
        path: Option<T>,
        spot: Option<Spot<T>>,
    },
    /// 形の分からない参照の全体
    Unknown(T),
}

/// `texts` に置く、参照の中の文字
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worded {
    pub id: Ulid,
    pub body: String,
}

impl fmt::Display for Worded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.body)
    }
}

impl Ref {
    /// `<英小文字>:<1文字以上>` か、旧い製品の裸のID（`w-…`）でなければ `None`。形の分からない
    /// ものは `Unknown` にする。どれも、書き出すと元の文字に戻る
    pub fn parse(text: &str) -> Option<Self> {
        let one_line = |c: char| !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}');
        let named = text.split_once(':').is_some_and(|(head, rest)| {
            !head.is_empty() && head.bytes().all(|b| b.is_ascii_lowercase()) && !rest.is_empty()
        });
        let fits = text.chars().all(one_line) && text.chars().count() <= LONGEST;
        (fits && (named || is_bare(text)))
            .then(|| known(text).unwrap_or_else(|| Self::Unknown(text.into())))
    }

    /// 今の製品のものではない参照か。`wp:`、`ad:`、`kh:` と、裸のID
    pub fn is_old(&self) -> bool {
        let old = |text: &String| {
            let mut heads = ["wp:", "ad:", "kh:"].iter();
            is_bare(text) || heads.any(|head| text.starts_with(head))
        };
        matches!(self, Self::Unknown(text) if old(text))
    }

    /// WMHかACZのものか。知らない種類も含む
    pub fn is_foreign(&self) -> bool {
        let whose = match self {
            Self::Object { kind, .. } => kind.name(),
            Self::Unknown(text) => text,
            Self::Git { .. } => "",
        };
        whose.starts_with("wmh:") || whose.starts_with("acz:")
    }

    pub fn is_git(&self) -> bool {
        match self {
            Self::Git { .. } => true,
            Self::Unknown(text) => text.starts_with("git:"),
            Self::Object { .. } => false,
        }
    }

    /// 本文の元にするときの、値を引く対象。どれのことか、まだ分からないものは `None`。
    ///
    /// 指す中身が後から変わる形は断る。版のある種類には版が、会話にはTurnが、Gitにはコミットが要る
    pub fn basis(&self) -> Result<Option<Basis>, Reason> {
        let bad = Err(Reason::BadBasis);
        let (kind, id, version, spot) = match self {
            Self::Object {
                kind,
                id,
                version,
                spot,
            } => (*kind, *id, *version, spot),
            Self::Git { .. } => return Ok(None),
            // リポジトリIDは、設定で割り当てた名前のことがある
            Self::Unknown(text) if self.is_git() => {
                let commit = text.split_once('@').and_then(|(_, own)| {
                    let own = own.split([':', '#']).next()?;
                    Hex::parse(own)
                });
                return commit.map_or(bad, |_| Ok(None));
            }
            Self::Unknown(_) if self.is_old() => return Ok(None),
            Self::Unknown(_) => return bad,
        };
        let own = Kind::from_name(kind.name());
        let one = |part| {
            own.and_then(|kind| Obj::new(kind, id, part))
                .map(Basis::one)
        };
        match (kind, version) {
            (Target::KbpKnowledge | Target::KbpProposal, Some(_)) => Ok(one(version)),
            (Target::KbpSource, Some(_)) => Ok(None),
            (
                Target::WmhGoal
                | Target::WmhQuestion
                | Target::WmhTask
                | Target::WmhArtifact
                | Target::WmhDoc,
                Some(_),
            )
            | (Target::WmhReport | Target::KbpEntry | Target::AczMessage, None) => Ok(one(None)),
            (Target::AczThread, None) => {
                let turns = match spot.as_ref().and_then(Spot::range) {
                    Some((Unit::Turn, from, to)) => {
                        u32::try_from(from).ok().zip(to.try_into().ok())
                    }
                    _ => None,
                };
                let turns = turns.and_then(|(from, to)| Basis::turns(id, from, to));
                turns.map_or(bad, |own| Ok(Some(own)))
            }
            _ => bad,
        }
    }

    /// `linked` を、この参照で引いたときの合い方と、違う版か。引けなければ `None`。
    ///
    /// パスのないGitの参照は、コミットの全体に結んだものだけに合う
    pub fn finds(&self, linked: &Self) -> Option<(Match, bool)> {
        let ((own, version, at), (theirs, other, to)) = (self.parts(), linked.parts());
        if own != theirs {
            return None;
        }
        // 短く書いたコミットは、始まりが同じなら、同じものとみなす
        let same = |a: &str, b: &str| match self.is_git() {
            true => a.starts_with(b) || b.starts_with(a),
            false => a == b,
        };
        let differs = version.zip(other).is_some_and(|(a, b)| !same(&a, &b));
        let how = match (&at, &to) {
            (None, _) => Match::Object,
            (_, None) => Match::Whole,
            (Some(at), Some(to)) => at.meets(to)?,
        };
        Some((how, differs))
    }

    /// 版、箇所、Gitのパスを除いた部分。DBの `refs` の `target` と同じ。形の分からないものでは空
    pub fn target(&self) -> String {
        match self {
            Self::Object { kind, id, .. } => format!("{}/{id}", kind.name()),
            Self::Git { repo, .. } => format!("git:{}", repo.0),
            Self::Unknown(_) => String::new(),
        }
    }

    /// 対象、版、箇所
    fn parts(&self) -> (String, Option<String>, Option<Spot<String>>) {
        match self {
            Self::Object {
                kind,
                id,
                version,
                spot,
            } => {
                let version = version.map(|own| own.to_string());
                (format!("{}/{id}", kind.name()), version, spot.clone())
            }
            Self::Git {
                repo,
                commit,
                path,
                spot,
            } => {
                let path = path.as_ref().map(|own| format!(":{}", decoded(own)));
                let own = format!("git:{}{}", repo.0, path.unwrap_or_default());
                (own, Some(commit.0.clone()), spot.clone())
            }
            Self::Unknown(all) => {
                let (own, spot) = all.split_once('#').unzip();
                let spot = spot.map(|own| Spot::Text(own.into()));
                (decoded(own.unwrap_or(all)), None, spot)
            }
        }
    }
}

fn is_bare(text: &str) -> bool {
    let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    text.split_once('-').is_some_and(|(head, own)| {
        ["w", "x", "d", "g", "q"].contains(&head) && own.len() >= 8 && own.bytes().all(hex)
    })
}

fn known(text: &str) -> Option<Ref> {
    let (body, spot) = match text.split_once('#') {
        Some((_, "")) => return None,
        Some((body, own)) => (body, Some(Spot::parse(own))),
        None => (text, None),
    };
    if let Some(git) = body.strip_prefix("git:") {
        let (repo, place) = git.split_once('@')?;
        let (commit, path) = match place.split_once(':') {
            Some((_, "")) => return None,
            Some((commit, path)) => (commit, Some(path.into())),
            None => (place, None),
        };
        let (repo, commit) = (Hex::parse(repo)?, Hex::parse(commit)?);
        return Some(Ref::Git {
            repo,
            commit,
            path,
            spot,
        });
    }
    let (kind, id) = body.split_once('/')?;
    let (id, version) = match id.split_once('@') {
        Some((id, version)) => (id, Some(number(version).filter(|own| *own > 0)?)),
        None => (id, None),
    };
    Some(Ref::Object {
        kind: Target::from_name(kind)?,
        id: Ulid::parse(id)?,
        version,
        spot,
    })
}

impl Spot<String> {
    /// 書き出すと元に戻るものだけを、範囲にする
    fn parse(text: &str) -> Self {
        let own = range(text).map(|(unit, from, to)| Self::Range(unit, from, to));
        let own = own.filter(|own| own.to_string() == text);
        own.unwrap_or_else(|| Self::Text(text.into()))
    }

    /// 範囲。`12-12` のように、別の書き方をしたものも読む
    fn range(&self) -> Option<(Unit, u64, u64)> {
        match self {
            Self::Range(unit, from, to) => Some((*unit, *from, *to)),
            Self::Text(text) => range(text),
        }
    }

    fn meets(&self, other: &Self) -> Option<Match> {
        let name = |own: &Self| own.to_string().split('=').next().map(String::from);
        let met = match (self.range(), other.range()) {
            (Some((unit, from, to)), Some((theirs, first, last))) if unit == theirs => {
                from <= last && first <= to
            }
            (None, None) if name(self) == name(other) => {
                decoded(&self.to_string()) == decoded(&other.to_string())
            }
            _ => return Some(Match::Unclear),
        };
        met.then_some(Match::Overlap)
    }
}

fn range(text: &str) -> Option<(Unit, u64, u64)> {
    let (unit, range) = text.split_once('=')?;
    let unit = Unit::from_name(unit)?;
    let read = |text| match unit {
        Unit::Time => seconds(text),
        _ => number(text).filter(|own| *own > 0).map(u64::from),
    };
    let (from, to) = range.split_once('-').unwrap_or((range, range));
    let (from, to) = (read(from)?, read(to)?);
    (from <= to).then_some((unit, from, to))
}

/// `509.5` のような秒を、ミリ秒にする
fn seconds(text: &str) -> Option<u64> {
    let digits = |own: &str| {
        own.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| own.parse::<u32>().ok())?
    };
    let (whole, part) = text.split_once('.').unwrap_or((text, "0"));
    let scale = 10_u64.pow(3_u32.checked_sub(part.len().try_into().ok()?)?);
    Some(u64::from(digits(whole)?) * 1000 + u64::from(digits(part)?) * scale)
}

/// パーセント符号を解く。符号になっていない所は、そのまま残す
pub(crate) fn decoded(text: &str) -> String {
    let (mut out, mut rest) = (Vec::with_capacity(text.len()), text.as_bytes());
    let digit = |b: u8| char::from(b).to_digit(16);
    while let [first, after @ ..] = rest {
        rest = after;
        let mut own = *first;
        if let (b'%', [a, b, more @ ..]) = (own, after)
            && let Some((a, b)) = digit(*a).zip(digit(*b))
        {
            (own, rest) = ((a * 16 + b) as u8, more);
        }
        out.push(own);
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Ref<Ulid> {
    /// DBの列の形を読む。文字のある所には、`texts` のIDが入っている
    pub fn from_column(text: &str) -> Option<Self> {
        match Ulid::parse(text) {
            Some(id) => Some(Self::Unknown(id)),
            None => Ref::parse(text)?
                .try_map(|own| Ulid::parse(&own).ok_or(()))
                .ok(),
        }
    }
}

impl Ref<Worded> {
    /// DBの列の形
    pub fn column(&self) -> String {
        self.clone().map(|own| own.id).to_string()
    }

    /// `texts` に置く文字
    pub fn words(&self) -> Vec<Worded> {
        let mut all = Vec::new();
        self.clone().map(|own| all.push(own));
        all
    }
}

impl<T> Ref<T> {
    /// 文字だけを置き換える
    pub fn map<U>(self, mut text: impl FnMut(T) -> U) -> Ref<U> {
        let Ok(own) = self.try_map(|own| Ok::<_, Infallible>(text(own)));
        own
    }

    pub fn try_map<U, E>(self, mut text: impl FnMut(T) -> Result<U, E>) -> Result<Ref<U>, E> {
        let spot = |own: Option<Spot<T>>, text: &mut dyn FnMut(T) -> Result<U, E>| {
            own.map(|own| {
                Ok(match own {
                    Spot::Range(unit, from, to) => Spot::Range(unit, from, to),
                    Spot::Text(own) => Spot::Text(text(own)?),
                })
            })
            .transpose()
        };
        Ok(match self {
            Self::Object {
                kind,
                id,
                version,
                spot: at,
            } => Ref::Object {
                kind,
                id,
                version,
                spot: spot(at, &mut text)?,
            },
            Self::Git {
                repo,
                commit,
                path,
                spot: at,
            } => Ref::Git {
                repo,
                commit,
                path: path.map(&mut text).transpose()?,
                spot: spot(at, &mut text)?,
            },
            Self::Unknown(all) => Ref::Unknown(text(all)?),
        })
    }
}

impl<T: fmt::Display> fmt::Display for Spot<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (unit, from, to) = match self {
            Self::Range(unit, from, to) => (*unit, *from, *to),
            Self::Text(own) => return own.fmt(f),
        };
        let shown = |own: u64| match unit {
            Unit::Time => {
                let text = format!("{}.{:03}", own / 1000, own % 1000);
                text.trim_end_matches('0').trim_end_matches('.').into()
            }
            _ => own.to_string(),
        };
        write!(f, "{}={}", unit.name(), shown(from))?;
        match from == to {
            true => Ok(()),
            false => write!(f, "-{}", shown(to)),
        }
    }
}

impl<T: fmt::Display> fmt::Display for Ref<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let spot = match self {
            Self::Object {
                kind,
                id,
                version,
                spot,
            } => {
                write!(f, "{}/{id}", kind.name())?;
                if let Some(version) = version {
                    write!(f, "@{version}")?;
                }
                spot
            }
            Self::Git {
                repo,
                commit,
                path,
                spot,
            } => {
                write!(f, "git:{}@{}", repo.0, commit.0)?;
                if let Some(path) = path {
                    write!(f, ":{path}")?;
                }
                spot
            }
            Self::Unknown(all) => return all.fmt(f),
        };
        match spot {
            Some(spot) => write!(f, "#{spot}"),
            None => Ok(()),
        }
    }
}
