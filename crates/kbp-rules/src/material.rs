//! 資料の台帳。登録と改訂は、変更案を通さない。版は、書いた後は書き換えない（KBP-2）。

use alloc::string::String;
use alloc::vec::Vec;

use crate::actors::Caller;
use crate::change::{Change, Field, Item, NewText, Outcome, Request, State, Stricter};
use crate::ids::Ulid;
use crate::names::names;
use crate::objects::{Kind, Obj};
use crate::reason::{Place, Reason, Reject};
use crate::refs::decoded;
use crate::secrets;
use crate::visibility::{Ai, Conversation, External, Permit, Scope, written_value};
use crate::written::{Basis, New};

names! {
    /// `source add` で足せる種類
    Class {
        Tool = "tool",
        Skill = "skill",
        Paper = "paper",
        Video = "video",
        Audio = "audio",
        Image = "image",
        File = "file",
        /// 廃止した製品の記録の写し。`archive add` だけが作る
        Archive = "archive",
    }
}

/// 目次とファイルの、それぞれの件数の上限
const MOST: usize = 500;
/// 注意の上限。UTF-8のバイト数
const CAUTION: usize = 4096;

/// 台帳の、一つの版の中身。`T` は、入出力では文字、DBでは `texts` のID
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Material<T = String> {
    pub class: Class,
    pub title: T,
    /// 用途か要点
    pub summary: T,
    pub place: T,
    pub caution: Option<T>,
    /// 利用条件。空なら「未確認」で、使ってよいとは扱わない
    pub terms: Option<T>,
    pub version_check: Option<T>,
    /// 自作か
    pub own: bool,
    /// 見出しと場所
    pub toc: Vec<[T; 2]>,
    pub files: Vec<File<T>>,
    /// 写しだけが持つもの
    pub archive: Option<Archived<T>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Archived<T = String> {
    /// 旧い参照
    pub old: T,
    /// 記録の数
    pub records: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File<T = String> {
    pub name: T,
    /// 小文字の16進で、64文字
    pub sha256: String,
    pub bytes: u64,
}

impl<T> Material<T> {
    /// 文章だけを、項目の順に置き換える。文章のある所は、ここにすべてある
    pub fn try_map<U, E>(
        self,
        mut to: impl FnMut(Place, T) -> Result<U, E>,
    ) -> Result<Material<U>, E> {
        let mut one = |field, own| to(Place::Item(field), own);
        let (title, summary) = (
            one(Field::Title, self.title)?,
            one(Field::Summary, self.summary)?,
        );
        let place = one(Field::Place, self.place)?;
        let mut some = |field, own: Option<T>| own.map(|own| one(field, own)).transpose();
        let caution = some(Field::Caution, self.caution)?;
        let terms = some(Field::Terms, self.terms)?;
        let version_check = some(Field::VersionCheck, self.version_check)?;
        let toc = self.toc.into_iter().zip(1..).map(|([heading, place], at)| {
            let heading = to(Place::Part(Field::TocHeading, at), heading)?;
            Ok([heading, to(Place::Part(Field::TocPlace, at), place)?])
        });
        let toc = toc.collect::<Result<_, E>>()?;
        let files = self.files.into_iter().zip(1..).map(|(own, at)| {
            Ok(File {
                name: to(Place::Part(Field::FileName, at), own.name)?,
                sha256: own.sha256,
                bytes: own.bytes,
            })
        });
        let files = files.collect::<Result<_, E>>()?;
        let archive = self.archive.map(|own| {
            let old = to(Place::Item(Field::Reference), own.old)?;
            Ok(Archived {
                old,
                records: own.records,
            })
        });
        let archive = archive.transpose()?;
        Ok(Material {
            class: self.class,
            title,
            summary,
            place,
            caution,
            terms,
            version_check,
            own: self.own,
            toc,
            files,
            archive,
        })
    }
}

/// 書き手が渡したもの
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Given {
    pub material: Material,
    /// 渡さなければ、登録では領域の初期値、改訂では前の版の今の値
    pub ai: Option<Ai>,
    pub external: Option<External>,
    /// このPCの利用者のフォルダ。場所には書かせない
    pub homes: Vec<String>,
}

impl Given {
    fn scope(&self, or: Scope) -> Scope {
        Scope {
            ai: self.ai.clone().unwrap_or(or.ai),
            external: self.external.unwrap_or(or.external),
        }
    }

    /// 中身を確かめ、空の項目を「ない」にそろえる
    fn checked(&self, request: &Request) -> Result<Material, Reject> {
        let mut own = self.material.clone();
        if own.class == Class::Archive || own.archive.is_some() {
            return Err(Reason::ArchiveFixed.into());
        }
        if own.toc.len().max(own.files.len()) > MOST {
            return Err(Reason::TooManyParts.into());
        }
        for text in [&mut own.caution, &mut own.terms, &mut own.version_check] {
            *text = text.take().filter(|own| !own.trim().is_empty());
        }
        own.try_map(|place, text| {
            let refuse = |reason: Reason| Reject {
                place: Some(place),
                ..reason.into()
            };
            let (Place::Item(field) | Place::Part(field, _)) = place else {
                return Err(refuse(Reason::BadMaterial));
            };
            if text.trim().is_empty() || !fits(field, &text) {
                return Err(refuse(Reason::BadMaterial));
            }
            if !request.secret_checked {
                secrets::text(&text, |_| place)?;
            }
            let located = matches!(field, Field::Place | Field::TocPlace | Field::FileName);
            match located && self.homes.iter().any(|home| is_under(&text, home)) {
                true => Err(refuse(Reason::HomePath)),
                false => Ok(text),
            }
        })
    }
}

fn fits(field: Field, text: &str) -> bool {
    let most = match field {
        Field::Title => 120,
        Field::Summary => 240,
        Field::Caution => return text.len() <= CAUTION,
        _ => 2000,
    };
    let one_line = |c: char| !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}');
    text.chars().all(one_line) && text.chars().count() <= most
}

/// `text` の中に、利用者のフォルダ `home` か、その下の絶対パスがあるか。パーセント符号を解いた形と、
/// `.` と `..` を整理した形でも見る。ドライブのある場所では、大文字と小文字を区別せず、`/c/…` の書き方も同じものとする
pub fn is_under(text: &str, home: &str) -> bool {
    let named = |own: char| own.is_ascii_alphanumeric() || matches!(own, '_' | '-' | '.');
    // `root` は、その終わりの文字なら、パスの始まりで、`..` では上がれない
    type Root = Option<fn(char) -> bool>;
    let plain = |own: &str, root: Root| {
        let mut kept: Vec<&str> = Vec::new();
        for (at, part) in own.split(['/', '\\']).enumerate() {
            match (part, root) {
                ("", _) | (".", Some(_)) if at > 0 => {}
                ("..", Some(root)) if at > 0 => {
                    if kept.len() > 1 && !kept[kept.len() - 1].ends_with(root) {
                        kept.pop();
                    }
                }
                _ => kept.push(part),
            }
        }
        kept.join("/")
    };
    // 前に文のあるパスでは、どこが始まりかを決め切れない。ドライブの後だけを始まりとみなす読み方と、
    // 名前に使わない文字の後を、すべて始まりとみなす読み方の、両方で見る
    let roots: [Root; 3] = [
        None,
        Some(|c| c == ':'),
        Some(|c| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '.')),
    ];
    let home = plain(home, roots[1]);
    let mut parts = home.splitn(2, '/');
    let (drive, below) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    if below.is_empty() {
        return false;
    }
    let letter = drive.strip_suffix(':').map(str::to_ascii_lowercase);
    let below = match &letter {
        Some(_) => ["/", &below.to_lowercase()].concat(),
        None => ["/", below].concat(),
    };
    let found = |text: &str, root| {
        let text = plain(text, root);
        let text = match &letter {
            Some(_) => text.to_lowercase(),
            None => text,
        };
        text.match_indices(&below).any(|(at, own)| {
            let (before, after) = (&text[..at], &text[at + own.len()..]);
            let begins = match &letter {
                Some(own) => [[own, ":"].concat(), ["/", own].concat()]
                    .iter()
                    .any(|own| before.ends_with(own.as_str())),
                None => !before.ends_with(named),
            };
            begins && !after.starts_with(named)
        })
    };
    let decoded = String::from_utf8_lossy(&decoded(text)).into_owned();
    let mut roots = roots.into_iter();
    roots.any(|root| found(text, root) || found(&decoded, root))
}

/// 改訂する資料の、今の版
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Current {
    pub version: u64,
    /// 今の値。後から厳しくなった分も入る
    pub value: Scope,
    /// 次に付ける番号
    pub next: u64,
    /// 写しか。写しは直せない
    pub archive: bool,
}

impl Given {
    /// 書くと、今の版より緩くなるか
    pub fn loosens(&self, now: &Current, conversation: &Conversation) -> bool {
        let written = written_value(&self.scope(now.value.clone()), [], conversation);
        now.value.combine(&written) != written
    }
}

/// 登録する。`conversation` は、会話の値のファイルを読めなければ `None`
pub fn add(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    given: &Given,
    conversation: Option<Conversation>,
) -> Result<Outcome, Reject> {
    let own = given.checked(request)?;
    let conversation = conversation.ok_or(Reason::ConversationUnreadable)?;
    let first = Scope {
        ai: Ai::new(Permit::Allow, []),
        external: External::None,
    };
    let (id, value) = (ids(), given.scope(first));
    Ok(write(ids, (id, 1), own, value, conversation, None))
}

/// 新しい版を作る。`version` は、書き手が見ていた版。`now` は、資料がなければ `None`
pub fn revise(
    ids: &mut dyn FnMut() -> Ulid,
    request: &Request,
    caller: &Caller,
    (id, version): (Ulid, u64),
    now: Option<Current>,
    given: &Given,
    conversation: Option<Conversation>,
) -> Result<Outcome, Reject> {
    let own = given.checked(request)?;
    let conversation = conversation.ok_or(Reason::ConversationUnreadable)?;
    let now = now.ok_or(Reason::NoMaterial)?;
    let refuse = |reason: Reason| Reject {
        refs: Obj::new(Kind::Source, id, Some(now.version))
            .into_iter()
            .collect(),
        ..reason.into()
    };
    if now.archive {
        return Err(refuse(Reason::ArchiveFixed));
    }
    if version != now.version {
        return Err(refuse(Reason::MaterialChanged));
    }
    let value = given.scope(now.value.clone());
    if given.loosens(&now, &conversation) {
        caller.person().map_err(|reason| match reason {
            Reason::NeedsPerson => refuse(Reason::LoosenNeedsPerson),
            other => other.into(),
        })?;
    }
    let before = Obj::new(Kind::Source, id, Some(now.version));
    Ok(write(ids, (id, now.next), own, value, conversation, before))
}

/// 版を書く。`before` は、改訂する前の版。値は合わせずにつなぐ。人が、改訂で緩められるようにするため
pub(crate) fn write(
    ids: &mut dyn FnMut() -> Ulid,
    (id, version): (Ulid, u64),
    own: Material,
    value: Scope,
    conversation: Conversation,
    before: Option<Obj>,
) -> Outcome {
    let mut outcome = Outcome::default();
    // 番号は1から始まる
    let Some(obj) = Obj::new(Kind::Source, id, Some(version)) else {
        return outcome;
    };
    let written = written_value(&value, [], &conversation);
    let denied = written.denied_since(&value);
    if denied != Scope::OPEN {
        let (basis, made) = (None, None);
        outcome.stricter.push(Stricter {
            basis,
            made,
            denied,
        });
    }
    let new = New {
        own: value,
        conversation,
        basis: before.map(Basis::Before).into_iter().collect(),
    };
    outcome.changes.push(Change::Create([(obj, new)].into()));
    let Ok(own) = own.try_map(|place, body| {
        let id = ids();
        if let Place::Item(field) | Place::Part(field, _) = place {
            let own = NewText {
                id,
                obj,
                field,
                body,
            };
            outcome.changes.push(Change::Text(own));
        }
        Ok::<_, core::convert::Infallible>(id)
    });
    outcome.changes.push(Change::Material { obj, own });
    outcome.items.push(Item {
        obj,
        state: Some(State::Available),
        rev: None,
        made: before.is_none(),
        ai: Some(written.ai),
        restored_from: None,
    });
    outcome
}
