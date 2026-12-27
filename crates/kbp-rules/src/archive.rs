//! 廃止した製品の記録の写し（`docs/archive-format.md`）。形を読み、調べ、台帳に入れるものを決める。
//! ファイルに触れない。中身の照合値と、JSONの文字列の読み方は、呼ぶ側が渡す。

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::change::{Item, Outcome, State};
use crate::ids::Ulid;
use crate::material::{self, Archived, Class, File, Material};
use crate::objects::{Kind, Obj};
use crate::secrets;
use crate::visibility::{Conversation, Scope};

mod erase;
mod sections;

pub use erase::{Erased, Erasing, Spot, erase};
pub use sections::{Mark, Section, Sections, bodies_by_line, opening, records_at, sections, time};

/// 一覧のファイルの名前
pub const MANIFEST: &str = "manifest.jsonl";
/// 一覧と、1ファイルの、大きさの上限
pub const MOST_BYTES: u64 = 16 * 1024 * 1024;
/// 示す訳の上限
pub const MOST_FAULTS: usize = 20;
/// 写しのフォルダ（先頭の囲みの `archive` と同じ）と、その印の元
pub const FOLDERS: [(&str, &str); 2] = [("ad-thread", "ad"), ("wp-goal", "wp")];
/// `ad` の話し手と、節を示す文に付ける呼び名
const AD_FROM: [(&str, &str); 7] = [
    ("user", "利用者"),
    ("assistant", "担当"),
    ("coordinator", "まとめ役"),
    ("peer", "ほかの会話"),
    ("child", "子の担当"),
    ("question", "問い"),
    ("answer", "回答"),
];
/// `wp` の種類と、呼び名
const WP_KIND: [(&str, &str); 5] = [
    ("goal", "目標"),
    ("decision", "決定"),
    ("work", "作業"),
    ("run", "実行"),
    ("question", "問い"),
];
/// JSONの文字列（`"…"`）を読む
pub type Unquote<'a> = &'a dyn Fn(&str) -> Option<String>;

/// 一覧の1行
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub file: String,
    pub archive: String,
    pub old: String,
    pub records: u64,
    pub bytes: u64,
    pub sha256: String,
}

/// 調べて通ったファイル。中身は持たない
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    pub listed: Listed,
    pub title: String,
    pub summary: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    /// 一覧か形に合わない
    Broken,
    Secret,
    /// 入っているものか、置いてあるファイルと食い違う
    Conflict,
}

/// 断る訳の一つ。文には、ファイルの中身を入れない
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    /// 示せる名前だけ（[`shown`]）
    pub file: Option<String>,
    pub line: Option<usize>,
    pub sort: Sort,
    pub why: &'static str,
}

impl Fault {
    pub fn new(file: Option<&str>, sort: Sort, why: &'static str) -> Self {
        Self {
            file: file.and_then(shown).map(Into::into),
            line: None,
            sort,
            why,
        }
    }

    pub fn broken(file: &str, why: &'static str) -> Self {
        Self::new(Some(file), Sort::Broken, why)
    }

    fn at(self, line: usize) -> Self {
        Self {
            line: Some(line),
            ..self
        }
    }
}

/// 返事に出せる名前。鍵の形や制御文字のあるもの、長いものは出さない
pub fn shown(name: &str) -> Option<&str> {
    let plain = name.len() <= 200 && !name.chars().any(char::is_control);
    (plain && !secrets::hides_key(name)).then_some(name)
}

/// `ad-thread/<ID>.md` か `wp-goal/<ID>.md` の形か。`..`、絶対パス、`\`、Windowsが装置とみなす名前は、どれも通らない
pub fn safe_path(path: &str) -> bool {
    let named = |own: &str| {
        let lower = own.to_ascii_lowercase();
        let device = matches!(&*lower, "con" | "prn" | "aux" | "nul")
            || ["com", "lpt"].iter().any(|head| {
                let digit = lower.strip_prefix(head);
                digit.is_some_and(|own| own.len() == 1 && own.as_bytes()[0].is_ascii_digit())
            });
        let fits = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
        !device && (1..=100).contains(&own.len()) && own.bytes().all(fits)
    };
    path.split_once('/').is_some_and(|(folder, name)| {
        FOLDERS.iter().any(|own| own.0 == folder)
            && name.strip_suffix(".md").is_some_and(named)
            && shown(path).is_some()
    })
}

/// 一覧の全部の行を、突き合わせて調べる。大文字と小文字だけが違う名前は、同じファイルになり得るので、同じとみなす
pub fn check_manifest(all: &[Listed]) -> Vec<Fault> {
    let (mut files, mut olds) = (BTreeSet::new(), BTreeSet::new());
    let mut faults = Vec::new();
    for own in all {
        if !safe_path(&own.file) {
            let why = "一覧に、決まった形でない名前がある（フォルダの外を指すものも入れない）";
            faults.push(Fault::broken(&own.file, why));
        } else if !files.insert(own.file.to_ascii_lowercase()) {
            faults.push(Fault::broken(&own.file, "一覧に二度ある"));
        }
        if !olds.insert(&own.old) {
            faults.push(Fault::broken(&own.file, "同じ旧い参照が、二つある"));
        }
    }
    faults
}

/// 読んだ1ファイル
pub struct Read<'a> {
    pub head: BTreeMap<&'a str, String>,
    /// 先頭の囲みを閉じる行。1から数える
    pub head_end: usize,
    pub records: Vec<Record<'a>>,
}

pub struct Record<'a> {
    /// `ad` か `wp`
    pub product: &'a str,
    pub fields: BTreeMap<&'a str, String>,
    /// 本文の行。印に似た行の前の `\` は、まだ付いている
    pub raw: &'a str,
    /// 本文の、始めと終わりの行
    pub start: usize,
    pub end: usize,
}

impl Record<'_> {
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.raw
            .split('\n')
            .map(|line| match line.strip_prefix('\\') {
                Some(rest) if looks_like_mark(rest) => rest,
                _ => line,
            })
    }

    pub fn body(&self) -> String {
        self.lines().collect::<Vec<_>>().join("\n")
    }
}

fn looks_like_mark(line: &str) -> bool {
    let line = line.trim_start_matches('\\');
    line.starts_with("<!-- ad ") || line.starts_with("<!-- wp ")
}

/// Pythonの `\s` と同じ
fn space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// 印の行なら、元と項目
fn mark(line: &str) -> Option<(&str, Vec<(&str, &str)>)> {
    let own = line.strip_prefix("<!-- ")?;
    let (product, rest) = own.split_at_checked(2)?;
    let fields = rest.strip_suffix(" -->")?.strip_prefix(' ')?;
    let field = |own| {
        let (name, value) = str::split_once(own, '=')?;
        let named = !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
        let filled = !value.is_empty() && !value.contains(|c| c == '=' || space(c));
        (named && filled).then_some((name, value))
    };
    let fields = fields.split(' ').map(field).collect::<Option<_>>()?;
    matches!(product, "ad" | "wp").then_some((product, fields))
}

/// `archive/archive_format.py` の `read_file` と同じ読み方。読めなければ、行と訳
pub fn read<'a>(text: &'a str, unquote: Unquote) -> Result<Read<'a>, (usize, &'static str)> {
    let mut head = BTreeMap::new();
    let mut head_end = None;
    let mut records: Vec<Record> = Vec::new();
    // 本文の終わりを、まだ決めていない記録と、本文の始まりの位置
    let mut open: Option<(Record, usize)> = None;
    // 直前の2行の、始まりの位置と中身
    let mut last = [(0, ""); 2];
    // 記録を、`stop` の行（0から数える）の前で閉じる。`blank` は、その直前の行
    let close = |(mut own, from): (Record<'a>, usize), stop: usize, blank: (usize, &str)| {
        if !blank.1.is_empty() {
            return Err((stop + 1, "印の前に、空行がない"));
        }
        own.raw = text
            .get(from..blank.0.saturating_sub(1))
            .unwrap_or_default();
        own.end = stop - 1;
        Ok(own)
    };
    let (mut at, mut total) = (0, 0);
    for (i, line) in text.split('\n').enumerate() {
        if i == 0 && line != "---" {
            return Err((1, "先頭の囲みがない"));
        }
        if i > 0 && head_end.is_none() {
            if line == "---" {
                head_end = Some(i + 1);
            } else {
                let (name, value) = line.split_once(": ").unwrap_or((line, ""));
                let value = match value.starts_with('"') {
                    true => unquote(value).ok_or((i + 1, "先頭の囲みの値が読めない"))?,
                    false => value.into(),
                };
                head.insert(name, value);
            }
        }
        if let Some((product, fields)) = mark(line) {
            if let Some(own) = open.take() {
                records.push(close(own, i, last[1])?);
            }
            let mut decoded = BTreeMap::new();
            for (name, value) in fields {
                if name == "product" {
                    return Err((i + 1, "印の項目の名前が違う"));
                }
                let value = String::from_utf8_lossy(&crate::refs::decoded(value)).into_owned();
                decoded.insert(name, value);
            }
            let own = Record {
                product,
                fields: decoded,
                raw: "",
                start: i + 2,
                end: 0,
            };
            open = Some((own, at + line.len() + 1));
        }
        last = [last[1], (at, line)];
        at += line.len() + 1;
        total = i + 1;
    }
    let head_end = head_end.ok_or((1, "先頭の囲みがない"))?;
    if let Some(own) = open {
        records.push(close(own, total - 1, last[0])?);
    }
    Ok(Read {
        head,
        head_end,
        records,
    })
}

fn is_time(own: &str) -> bool {
    let form = b"0000-00-00T00:00:00.000Z";
    let fits = |(b, form): (u8, &u8)| match form {
        b'0' => b.is_ascii_digit(),
        _ => b == *form,
    };
    own.len() == form.len() && own.bytes().zip(form).all(fits)
}

/// 1行にできない字
fn breaks(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

/// 一覧の1行と、そのファイルを調べる。`sha256` は、`raw` の照合値。`secret_checked` なら、秘密は調べない
pub fn check(
    listed: &Listed,
    raw: &[u8],
    sha256: &str,
    unquote: Unquote,
    secret_checked: bool,
) -> Result<Checked, Vec<Fault>> {
    let fault = |why| Fault::broken(&listed.file, why);
    let one = |why| Err(Vec::from([fault(why)]));
    if raw.len() as u64 != listed.bytes || sha256 != listed.sha256 {
        return one("照合値か大きさが、一覧と違う");
    }
    if raw.starts_with(b"\xef\xbb\xbf") || raw.contains(&b'\r') {
        return one("BOMか、CRの改行がある");
    }
    let Ok(text) = core::str::from_utf8(raw) else {
        return one("UTF-8でない");
    };
    let secret =
        |line| Fault::new(Some(&listed.file), Sort::Secret, "鍵の形をした文字列がある").at(line);
    if !secret_checked {
        let found = text.split('\n').zip(1..);
        let found = found.filter(|own| secrets::hides_key(own.0));
        let found: Vec<_> = found.map(|own| secret(own.1)).take(MOST_FAULTS).collect();
        if !found.is_empty() {
            return Err(found);
        }
    }
    let read = read(text, unquote).map_err(|(line, why)| Vec::from([fault(why).at(line)]))?;
    let head = |name: &str| read.head.get(name).map_or("", String::as_str);
    // 囲みの値は、JSONの書き方で書けるので、解いた後も調べる
    if !secret_checked && read.head.values().any(|own| secrets::hides_key(own)) {
        return Err(Vec::from([secret(1)]));
    }
    let folder = listed.file.split('/').next().unwrap_or_default();
    let Some((_, product)) = FOLDERS.iter().find(|own| own.0 == folder) else {
        return one("置き場所が違う");
    };
    if (head("archive"), &*listed.archive, head("old")) != (folder, folder, &*listed.old)
        || read.records.len() as u64 != listed.records
    {
        return one("件数か、先頭の項目が、一覧か置き場所と違う");
    }
    let old = &listed.old;
    if old.is_empty() || old.chars().count() > 2000 || old.chars().any(breaks) {
        return one("旧い参照が空か、書き方が合わない");
    }
    let title = head("title");
    if title.trim().is_empty() || title.chars().any(breaks) {
        return one("題がないか、改行や制御文字がある");
    }
    if !text.ends_with('\n') {
        return one("ファイルの終わりに、改行がない");
    }
    let first = read.records.first().map_or(usize::MAX, |own| own.start - 1);
    let mut between = text
        .split('\n')
        .take(first.saturating_sub(1))
        .skip(read.head_end);
    if between.any(|line| !line.trim().is_empty()) {
        return one("先頭の囲みと、初めの印の間に、文がある");
    }
    let mut faults = Vec::new();
    let (mut seen, mut number) = (BTreeSet::new(), None);
    for own in &read.records {
        let mut wrong = |why| faults.push(fault(why).at(own.start - 1));
        if own.start - 1 <= read.head_end {
            wrong("先頭の囲みの中に、印がある");
        }
        let field = |name: &str| own.fields.get(name).map_or("", String::as_str);
        let needed: &[&str] = match own.product {
            "ad" => &["seq", "from", "at"],
            _ => &["id", "kind", "state", "at"],
        };
        if own.product != *product || needed.iter().any(|name| field(name).is_empty()) {
            wrong("印に、足りない項目がある");
            continue;
        }
        let ad = own.product == "ad";
        let (names, given): (&[(&str, &str)], _) = match ad {
            true => (&AD_FROM, field("from")),
            false => (&WP_KIND, field("kind")),
        };
        let known = names.iter().any(|own| own.0 == given);
        if !known {
            wrong("知らない話し手か種類");
        }
        if !is_time(field("at")) {
            wrong("時刻の形が違う");
        }
        let key = field(if ad { "seq" } else { "id" });
        if !seen.insert(key) {
            wrong("番号が重なる");
        }
        if ad {
            let next = key.bytes().all(|b| b.is_ascii_digit());
            let next = next.then(|| key.parse::<u64>().ok()).flatten();
            if next.is_none() || next <= number {
                wrong("番号が、順に並んでいない");
            }
            number = next.or(number);
        }
    }
    if !faults.is_empty() {
        faults.truncate(MOST_FAULTS);
        return Err(faults);
    }
    let cut = |own: &str, most: usize| own.chars().take(most).collect::<String>();
    let title = match title.chars().count() {
        ..=120 => title.to_string(),
        _ => format!("{}…", cut(title, 119)),
    };
    // 要点は、初めの記録の、初めの空でない行。なければ題
    let mut lines = read.records.first().into_iter().flat_map(Record::lines);
    let summary = lines.find_map(|line| {
        let line = plain(line);
        let line = line.trim();
        (!line.is_empty()).then(|| cut(line, 240))
    });
    Ok(Checked {
        listed: listed.clone(),
        summary: summary.unwrap_or_else(|| title.clone()),
        title,
    })
}

/// 要点に使う形の、1行
fn plain(line: &str) -> String {
    let own = line.chars();
    own.map(|c| if breaks(c) { ' ' } else { c }).collect()
}

/// 台帳にある写し
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub id: Ulid,
    pub listed: Listed,
    pub value: Scope,
}

/// 置くファイル。`from` は渡されたフォルダの中の、`to` は `archive/` の中の名前
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placing {
    pub from: String,
    pub to: String,
    pub sha256: String,
}

#[derive(Debug)]
pub struct Added {
    /// もう入っているものは、`made` が偽の項目になる
    pub outcome: Outcome,
    pub placing: Vec<Placing>,
    /// 入れた後の、台帳の写しの全部
    pub all: Vec<Listed>,
}

/// 台帳に入れるものを決める。同じ旧い参照で、照合値まで同じものは、入れずに、ファイルだけを置き直せるようにする
pub fn add(
    ids: &mut dyn FnMut() -> Ulid,
    incoming: &[Checked],
    held: Vec<Held>,
    value: &Scope,
) -> Result<Added, Vec<Fault>> {
    let olds: BTreeMap<&str, &Held> = held.iter().map(|own| (&*own.listed.old, own)).collect();
    let files = held.iter().map(|own| own.listed.file.to_ascii_lowercase());
    let files: BTreeSet<String> = files.collect();
    let mut outcome = Outcome::default();
    let (mut placing, mut faults, mut new) = (Vec::new(), Vec::new(), Vec::new());
    for own in incoming {
        let listed = &own.listed;
        let conflict = |why| Fault::new(Some(&listed.file), Sort::Conflict, why);
        let mut place = |to: &str| {
            placing.push(Placing {
                from: listed.file.clone(),
                to: to.into(),
                sha256: listed.sha256.clone(),
            });
        };
        if let Some(found) = olds.get(&*listed.old) {
            if found.listed.sha256 != listed.sha256 {
                faults.push(conflict("同じ旧い参照の写しが、違う中身でもう入っている"));
            } else if let Some(obj) = Obj::new(Kind::Source, found.id, Some(1)) {
                place(&found.listed.file);
                outcome.items.push(Item {
                    obj,
                    state: Some(State::Available),
                    rev: None,
                    made: false,
                    ai: Some(found.value.ai.clone()),
                    restored_from: None,
                });
            }
        } else if files.contains(&listed.file.to_ascii_lowercase()) {
            faults.push(conflict("同じ名前の、別の写しがもう入っている"));
        } else {
            place(&listed.file);
            let name = format!("archive/{}", listed.file);
            let material = Material {
                class: Class::Archive,
                title: own.title.clone(),
                summary: own.summary.clone(),
                place: name.clone(),
                caution: None,
                terms: None,
                version_check: None,
                own: false,
                toc: Vec::new(),
                files: Vec::from([File {
                    name,
                    sha256: listed.sha256.clone(),
                    bytes: listed.bytes,
                }]),
                archive: Some(Archived {
                    old: listed.old.clone(),
                    records: listed.records,
                }),
            };
            let of = (ids(), 1);
            // 人が決めた値を、そのまま持つ
            let made =
                material::write(ids, of, material, value.clone(), Conversation::Copied, true);
            outcome.changes.extend(made.changes);
            outcome.items.extend(made.items);
            new.push(listed.clone());
        }
    }
    if !faults.is_empty() {
        faults.truncate(MOST_FAULTS);
        return Err(faults);
    }
    let mut all: Vec<Listed> = held.into_iter().map(|own| own.listed).collect();
    all.extend(new);
    Ok(Added {
        outcome,
        placing,
        all,
    })
}
