//! 参照（約束の2章）。`<製品>:<種類>/<ID>[@<版>][#<箇所>]` と、Gitの参照。
//!
//! パス、見出し、形の分からない参照は、人が書いた文字なので、`T` に分けて持つ。入出力では `String`、
//! DBの列では、`texts` の行のIDになる。ほかの列に文字を入れると、消去と秘密の検査から漏れる。

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::convert::Infallible;
use core::fmt;

use crate::collection::Document;
use crate::ids::Ulid;
use crate::names::names;
use crate::objects::{Kind, Obj, number};
use crate::reason::Reason;
use crate::secrets::has_key;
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
        /// 秒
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

/// 元、根拠、発端にする会話の範囲の、Turnの数の上限。Turnごとに尋ね、値を覚えるため
pub const MOST_TURNS: u64 = 200;

/// 参照一つの長さの上限。文字の数
pub const LONGEST: usize = 2000;

/// 設定で割り当てた名前か、最初のコミットの番号。鍵の形のものと、登録にない名前は、後で消せるように、文字として扱う
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo(String);

impl Repo {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// 英小文字、数字、`-`、`_`、`.` の64文字まで
    pub fn parse(text: &str) -> Option<Self> {
        let fits = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'z' | b'-' | b'_' | b'.');
        let own = (1..=64).contains(&text.len()) && text.bytes().all(fits);
        (own && !has_key(text)).then(|| Self(text.into()))
    }
}

/// Gitの番号。小文字の16進で、7文字から64文字
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hex(String);

impl Hex {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn parse(text: &str) -> Option<Self> {
        let hex = text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        (hex && (7..=64).contains(&text.len())).then(|| Self(text.into()))
    }
}

/// 参照の中の箇所
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spot<T> {
    /// 数だけで書いた範囲。`turn=12-15` のような文字を、渡されたまま持つ
    Range(String),
    /// ほかの書き方。`#` の後のすべて
    Text(T),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ref<T = String> {
    Object {
        kind: Target,
        id: Ulid,
        version: Option<u64>,
        spot: Option<Spot<T>>,
    },
    Git {
        repo: Repo,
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

    /// 保存する形。登録にないリポジトリの名前は、企画の名前などのことがあるので、参照の全体を文字にする。最初のコミットの番号は、
    /// 人が決めた文字ではないので、そのまま
    #[must_use]
    pub fn kept(self, is_registered: impl Fn(&Repo) -> bool) -> Self {
        let is_root = |own: &Repo| matches!(own.0.len(), 40 | 64) && Hex::parse(&own.0).is_some();
        match &self {
            Self::Git { repo, .. } if !is_root(repo) && !is_registered(repo) => {
                Self::Unknown(self.to_string())
            }
            _ => self,
        }
    }

    pub fn is_git(&self) -> bool {
        match self {
            Self::Git { .. } => true,
            Self::Unknown(text) => text.starts_with("git:"),
            Self::Object { .. } => false,
        }
    }

    /// 値が分からないときに、元にも根拠にもできない理由
    pub fn unknown_source(&self) -> Reason {
        Reason::unknown_source(&self.to_string())
    }

    /// Gitの参照が指す文書。どの文書か読み取れなければ、コミットの全体とみなし、最も厳しい値になるようにする
    pub fn document(&self) -> Option<Document> {
        let whole = |repo| Document { repo, path: None };
        match self {
            Self::Object { .. } => None,
            Self::Git { repo, path, .. } => {
                let path = path.as_ref().and_then(|own| file_path(own));
                Some(Document {
                    path,
                    ..whole(repo.clone())
                })
            }
            Self::Unknown(text) => {
                let text = String::from_utf8_lossy(&decoded(text)).to_ascii_lowercase();
                let own = text
                    .strip_prefix("git:")?
                    .split(['@', ':', '#', '/'])
                    .next()?;
                Repo::parse(own).map(whole)
            }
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
            Self::Git { repo, path, .. } => {
                let path = path
                    .as_ref()
                    .map(|own| file_path(own).ok_or(Reason::NoDocument));
                let (repo, path) = (repo.clone(), path.transpose()?);
                return Ok(Some(Basis::Document(Document { repo, path })));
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
            (Target::KbpKnowledge | Target::KbpProposal | Target::KbpSource, Some(_)) => {
                Ok(one(version))
            }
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
                // 箇所を比べるときと同じに、符号を解いて読む
                let spot = spot.as_ref().map(|own| decoded(&own.to_string()));
                let turns = match spot.and_then(|own| span(&own)) {
                    Some((Unit::Turn, from, to)) => whole(from).zip(whole(to)),
                    _ => None,
                };
                if turns.is_some_and(|(from, to)| to.saturating_sub(from) >= MOST_TURNS) {
                    return Err(Reason::TooManyTurns);
                }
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
        let differs = version.zip(other);
        let differs = differs.is_some_and(|(a, b)| !self.is_same_version(&a, &b));
        let how = match (&at, &to) {
            (None, _) => Match::Object,
            (_, None) => Match::Whole,
            (Some(at), Some(to)) => at.meets(to)?,
        };
        Some((how, differs))
    }

    /// 短く書いたコミットは、始まりが同じなら、同じものとみなす
    fn is_same_version(&self, a: &str, b: &str) -> bool {
        match self.is_git() {
            true => a.starts_with(b) || b.starts_with(a),
            false => a == b,
        }
    }

    /// 箇所を除いて、版まで同じ資料を指すか。箇所だけを変えても、別の資料にはならない
    pub fn same_source(&self, other: &Self) -> bool {
        let ((own, version, _), (theirs, other, _)) = (self.parts(), other.parts());
        own == theirs
            && match (version, other) {
                (Some(a), Some(b)) => self.is_same_version(&a, &b),
                (a, b) => a == b,
            }
    }

    /// Gitの参照の、コミットの番号を替えたもの
    #[must_use]
    pub fn with_commit(&self, to: &Hex) -> Self {
        let mut own = self.clone();
        if let Self::Git { commit, .. } = &mut own {
            commit.clone_from(to);
        }
        own
    }

    /// Gitの参照の、箇所を除いたもの。パスは残す
    #[must_use]
    pub fn without_spot(&self) -> Self {
        let mut own = self.clone();
        if let Self::Git { spot, .. } = &mut own {
            *spot = None;
        }
        own
    }

    /// Gitの参照で、コミットの番号が、全体で書かれているか
    pub fn is_pinned(&self) -> bool {
        matches!(self, Self::Git { commit, .. } if matches!(commit.0.len(), 40 | 64))
    }

    /// 見出しの指定
    pub(crate) fn section(&self) -> Option<String> {
        let own = String::from_utf8(decoded(&self.parts().2?.to_string())).ok()?;
        own.strip_prefix("sec=").map(String::from)
    }

    /// 行の指定。両端を含む
    pub(crate) fn lines(&self) -> Option<(u64, u64)> {
        match span(&decoded(&self.parts().2?.to_string()))? {
            (Unit::Line, from, to) => Some((whole(from)?, whole(to)?)),
            _ => None,
        }
    }

    /// 引用した箇所の値が、`cited` に挙げたものの値に入っているか。会話の値はTurnごとなので、引用したTurnの
    /// すべてを挙げてあるかを見る
    pub(crate) fn is_covered(&self, cited: &[&Self]) -> bool {
        let mut same = cited.iter().filter(|own| own.same_source(self));
        let turns = |own: &Self| {
            let Basis::Objects { first, last } = own.basis().ok().flatten()? else {
                return None;
            };
            (first.kind() == Kind::Turn).then_some((first.part()?, last?))
        };
        if !matches!(self, Self::Object { kind, .. } if *kind == Target::AczThread) {
            return same.next().is_some();
        }
        let mut all: Vec<_> = same.filter_map(|own| turns(own)).collect();
        all.sort_unstable();
        turns(self).is_some_and(|(mut next, last)| {
            for (from, to) in all {
                if from <= next {
                    next = next.max(to + 1);
                }
            }
            next > last
        })
    }

    /// 指している対象の種類とIDと版。形の分からない参照でも、対象のIDで始まっていれば返す。KBPのものなら、
    /// パーセント符号と大文字、小文字の違いも読み、版も、読み取れれば返す
    pub fn object(&self) -> Option<(Target, Ulid, Option<u64>)> {
        match self {
            Self::Object {
                kind, id, version, ..
            } => Some((*kind, *id, *version)),
            Self::Git { .. } => None,
            Self::Unknown(text) => {
                if let Some(own) = own_object(&String::from_utf8_lossy(&decoded(text))) {
                    return Some(own);
                }
                let (kind, rest) = text.split_once('/')?;
                let id = rest.get(..26)?.to_ascii_uppercase();
                Some((Target::from_name(kind)?, Ulid::parse(&id)?, None))
            }
        }
    }

    /// 箇所とパスの文字を除いたもの。数だけの箇所は残す
    #[must_use]
    pub fn without_words(self) -> Self {
        let plain = |spot: Option<Spot<String>>| spot.filter(|own| matches!(own, Spot::Range(_)));
        let known = self.object();
        match self {
            Self::Object {
                kind,
                id,
                version,
                spot,
            } => Self::Object {
                kind,
                id,
                version,
                spot: plain(spot),
            },
            Self::Git {
                repo, commit, spot, ..
            } => Self::Git {
                repo,
                commit,
                path: None,
                spot: plain(spot),
            },
            Self::Unknown(all) => match known {
                Some((kind, id, version)) => Self::Object {
                    kind,
                    id,
                    version,
                    spot: None,
                },
                None => Self::Unknown(all),
            },
        }
    }

    /// 箇所とパスを、数だけの箇所も含めて除いたもの。形の分からないものは、対象を読めなければ、`#` と、Gitの
    /// パスより前を残す。送れないものの件数を、引いた箇所によらずに数えるために使う
    #[must_use]
    pub fn whole(&self) -> Self {
        let mut own = self.clone().without_words();
        match &mut own {
            Self::Object { spot, .. } | Self::Git { spot, .. } => *spot = None,
            Self::Unknown(text) => {
                let end = text.find('#').unwrap_or(text.len());
                text.truncate(end);
                let commit = text.find('@').filter(|_| text.starts_with("git:"));
                let path = commit.and_then(|at| Some(at + text[at..].find(':')?));
                text.truncate(path.unwrap_or(text.len()));
            }
        }
        own
    }

    /// 版、箇所、Gitのパスを除いた部分。DBの `refs` の `target` と同じ。形の分からないものでは空
    pub fn target(&self) -> String {
        match self {
            Self::Object { kind, id, .. } => format!("{}/{id}", kind.name()),
            Self::Git { repo, .. } => format!("git:{}", repo.0),
            Self::Unknown(_) => String::new(),
        }
    }

    /// 対象、版、箇所。対象は、パーセント符号を解いた後のバイト列で比べる
    fn parts(&self) -> (Vec<u8>, Option<String>, Option<Spot<String>>) {
        // 名前を文字として持つものも、形が読めれば、ほかと同じに比べる
        if let Self::Unknown(all) = self
            && let Some((name, rest)) = all.strip_prefix("git:").and_then(|own| own.split_once('@'))
            && let Some(own @ Self::Git { .. }) = known(&format!("git:x@{rest}"))
        {
            let (own, version, spot) = own.parts();
            return (
                [b"git:", name.as_bytes(), &own[5..]].concat(),
                version,
                spot,
            );
        }
        match self {
            Self::Object {
                kind,
                id,
                version,
                spot,
            } => {
                let version = version.map(|own| own.to_string());
                let own = format!("{}/{id}", kind.name());
                (own.into_bytes(), version, spot.clone())
            }
            Self::Git {
                repo,
                commit,
                path,
                spot,
            } => {
                let mut own = format!("git:{}", repo.0).into_bytes();
                if let Some(path) = path {
                    own.push(b':');
                    own.extend(decoded(path));
                }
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

/// 形の分からない参照の始まりが指す、KBPのもの
fn own_object(text: &str) -> Option<(Target, Ulid, Option<u64>)> {
    let (kind, rest) = text.split_once('/')?;
    let kind = Target::from_name(&kind.to_ascii_lowercase())?;
    if !Kind::from_name(kind.name())?.is_own() {
        return None;
    }
    let (id, rest) = rest.split_at_checked(26)?;
    let version = rest.strip_prefix('@').and_then(|own| {
        let end = own.find(|c: char| !c.is_ascii_digit());
        let (version, rest) = own.split_at(end.unwrap_or(own.len()));
        let ended = !rest.starts_with(char::is_alphanumeric);
        ended.then(|| number(version))?
    });
    Some((kind, Ulid::parse(&id.to_ascii_uppercase())?, version))
}

/// パーセント符号を解いた、リポジトリの根元からのパス。`..` や空の区切りのあるものは、どのコミットにもない
fn file_path(own: &str) -> Option<String> {
    let own = String::from_utf8(decoded(own)).ok()?;
    let mut parts = own.split('/');
    let fits = parts.all(|own| !matches!(own, "" | "." | "..") && !own.contains('\0'));
    fits.then_some(own)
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
        let (repo, commit) = (Repo::parse(repo)?, Hex::parse(commit)?);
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
    fn parse(text: &str) -> Self {
        // 長い数字の並びは、後で消せるように、文字として持つ
        let short = text
            .split(|c: char| !c.is_ascii_digit())
            .all(|own| own.len() <= 10);
        match short && span(text.as_bytes()).is_some() {
            true => Self::Range(text.into()),
            false => Self::Text(text.into()),
        }
    }

    /// 範囲が重なるか、同じ箇所か。離れていれば `None`。比べられなければ `Unclear`
    fn meets(&self, other: &Self) -> Option<Match> {
        let [own, theirs] = [self, other].map(|own| decoded(&own.to_string()));
        let name = |own: &[u8]| own.split(|b| *b == b'=').next().map(Vec::from);
        let numbered = Unit::ALL
            .iter()
            .any(|unit| name(&own).as_deref() == Some(unit.name().as_bytes()));
        let met = match (span(&own), span(&theirs)) {
            (Some((unit, from, to)), Some((other, first, last))) if unit == other => {
                from <= last && first <= to
            }
            _ if own == theirs => true,
            (None, None) if name(&own) == name(&theirs) && !numbered => false,
            _ => return Some(Match::Unclear),
        };
        met.then_some(Match::Overlap)
    }
}

/// 数の1を、これだけに分けて比べる。小数は18桁まで
const SCALE: u128 = 10_u128.pow(18);

/// [`span`] の数を、分ける前に戻す
fn whole(own: u128) -> Option<u64> {
    u64::try_from(own / SCALE).ok()
}

/// 両端を含む範囲。一点なら、二つの数は同じ。数の前に0を付けた書き方も読む
fn span(text: &[u8]) -> Option<(Unit, u128, u128)> {
    let (unit, range) = core::str::from_utf8(text).ok()?.split_once('=')?;
    let unit = Unit::from_name(unit)?;
    let digits = |own: &str| {
        let plain = !own.is_empty() && own.bytes().all(|b| b.is_ascii_digit());
        plain
            .then(|| own.parse::<u64>().ok())
            .flatten()
            .map(u128::from)
    };
    let read = |text: &str| match text.split_once('.') {
        None => Some(digits(text)? * SCALE),
        Some((whole, part)) if unit == Unit::Time => {
            let scale = 10_u128.pow(18_u32.checked_sub(part.len().try_into().ok()?)?);
            Some(digits(whole)? * SCALE + digits(part)? * scale)
        }
        Some(_) => None,
    };
    let (from, to) = range.split_once('-').unwrap_or((range, range));
    let (from, to) = (read(from)?, read(to)?);
    (from <= to).then_some((unit, from, to))
}

/// 参照の中のパスか見出しを、パーセント符号で書く。`/` と、英数字と `_.-~` は、そのまま残す
pub fn encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for own in text.bytes() {
        match own {
            b'/' | b'_' | b'.' | b'-' | b'~' => out.push(own.into()),
            own if own.is_ascii_alphanumeric() => out.push(own.into()),
            own => out += &format!("%{own:02X}"),
        }
    }
    out
}

/// 取り込み元の文書の参照。索引に入れるのは、これが書けるものだけにする。返した参照を、必ず受け付けるため。
///
/// 書けなければ `None`：行の範囲を付けると長すぎるもの、`\` があるもの。`\` は、Windowsの `git` が `/` と読む
pub fn file(repo: &Repo, commit: &str, path: &str) -> Option<String> {
    // 索引に入れる大きさなら、行の番号は7桁まで
    const LINES: usize = "#line=9999999-9999999".len();
    let own = format!("git:{}@{commit}:{}", repo.0, encoded(path));
    let read = Ref::parse(&own)?.document()?.path;
    let fits = own.len() + LINES <= LONGEST && !path.contains('\\');
    (fits && read.as_deref() == Some(path)).then_some(own)
}

/// パーセント符号を解く。符号になっていない所は、そのまま残す
pub(crate) fn decoded(text: &str) -> Vec<u8> {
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
    out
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
                    Spot::Range(own) => Spot::Range(own),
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
        match self {
            Self::Range(own) => f.write_str(own),
            Self::Text(own) => own.fmt(f),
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
