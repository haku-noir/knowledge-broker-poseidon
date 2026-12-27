//! 控えの後の記録（docs/detail.md 9章）。使ってよい番号の上限、厳しくしたこと、消したことを、
//! DBに確定する前に、`backups/` の一つのファイルへ足す。鍵を持って使う。
//!
//! 1行目は見出し、後は1行ずつ。一度に足すのは1行だけなので、途中で止まって壊れるのは、最後の
//! 1行に限られる。その行は届いたと確かめていないので、DBはその中身を当てにしていない。
//!
//! どの行にも、前の行の照合値を入れてつなぐ。DBは、届いたと確かめた行の照合値を覚えているので、
//! 番号が同じでも、別に進んだ写しに替わったことが分かる。

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::{LARGEST, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::restore::{Copied, Gone, Later};
use kbp_rules::visibility::{External, Scope};
use rusqlite::types::Type;
use rusqlite::{Connection, Row, Transaction, TransactionBehavior};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::backup::Backup;
use crate::change::{broken, id, id_or_none, write};
use crate::changes::unsigned;
use crate::config::sync_folder;
use crate::store::{Store, hashed_id};
use crate::value::{ai_text, read_ai};
use crate::{ChangeError, StoreError, Warning};

/// 記録のファイルの名前。よけたものも、この名前で始まる
pub(crate) const AFTER: &str = "after.jsonl";
/// 記録の形の版
const FORM: u64 = 1;
/// 上限を伸ばす先。残りがこの半分を切ったら伸ばす
const AHEAD: u64 = 1000;

/// DBに残っている操作
pub(crate) type Done = BTreeSet<Ulid>;

/// 新しく不可になった分。ほかは可の値で書く
pub(crate) type Tightened = BTreeMap<Obj, Scope>;

/// 消した文章
pub(crate) type Redacted = BTreeMap<Ulid, Gone>;

/// 記録の中の、ある行。その行までの中身が同じ記録だけが、同じ照合値を持つ
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// 記録の番号
    pub id: Ulid,
    pub n: u64,
    pub chain: String,
}

/// 一つの操作が、確定の前に記録すること
pub(crate) struct Entry {
    pub(crate) op: Ulid,
    pub(crate) tightened: Tightened,
    pub(crate) redacted: Redacted,
    pub(crate) copies: BTreeSet<Copied>,
}

/// 見出し
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Head {
    pub(crate) id: Ulid,
    space: String,
    /// 置き場所の照合値。DBのフォルダを通さずに写したものを、見分ける
    place: String,
    /// KBPがほかの場所へ写したものなら、その日時
    pub(crate) copied_at: Option<u64>,
    /// DBの方が古いと分かって始めたか。始めた所で止まると、DBには残らないので、ここにも書く
    old: bool,
}

impl Head {
    fn text(&self) -> String {
        json!({"form": FORM, "id": self.id.to_string(), "space": self.space, "place": self.place,
               "copied_at": self.copied_at, "old": self.old})
        .to_string()
            + "\n"
    }

    /// 1行目。形が新しければ、読めないのではなく、誤りとして返す
    fn read(line: &[u8]) -> io::Result<Option<Self>> {
        let Ok(own) = serde_json::from_slice::<Value>(line) else {
            return Ok(None);
        };
        if own["form"].as_u64().is_some_and(|form| form > FORM) {
            return Err(ErrorKind::Unsupported.into());
        }
        let read = || {
            Some(Self {
                id: Ulid::parse(own["id"].as_str()?)?,
                space: own["space"].as_str()?.to_owned(),
                place: own["place"].as_str()?.to_owned(),
                copied_at: match &own["copied_at"] {
                    Value::Null => None,
                    at => Some(at.as_u64()?),
                },
                old: own["old"] == true,
            })
        };
        Ok(read().filter(|_| own["form"] == FORM))
    }
}

/// 2行目から後の、1行
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Line {
    /// 1からの通し番号
    pub(crate) n: u64,
    /// 前の行の照合値。1行目では、記録の番号の照合値
    pub(crate) chain: String,
    /// この行を書いた操作。前に書けなかった分をまとめて足した行と、始めの行では `None`
    pub(crate) op: Option<Ulid>,
    pub(crate) at: u64,
    /// ここまでの番号を使ってよい
    pub(crate) limit: u64,
    pub(crate) tightened: Tightened,
    /// 控えから戻したことで不可になった分。その対象だけに効き、先へは伝えない
    pub(crate) alone: Tightened,
    /// 消し始めた文章
    pub(crate) redacted: Redacted,
    /// 消し始めた写し
    pub(crate) copies: BTreeSet<Copied>,
    /// 済んだ消去（[`crate::erasures`]）。ほかの項目は空
    pub(crate) erased: Option<Value>,
}

impl Line {
    fn add_to(&self, all: &mut Later) {
        all.add(&self.tightened, &self.alone, &self.redacted);
        all.copies.extend(self.copies.iter().cloned());
    }

    fn text(&self) -> String {
        let (n, at, limit) = (self.n, self.at, self.limit);
        let chain = &self.chain;
        let mut text = format!(r#"{{"n":{n},"chain":"{chain}","at":{at},"limit":{limit}"#);
        if let Some(op) = self.op {
            text += &format!(r#","op":"{op}""#);
        }
        for (name, own) in [("tighten", &self.tightened), ("alone", &self.alone)] {
            if !own.is_empty() {
                text += &format!(r#","{name}":{}"#, tightened_text(own));
            }
        }
        if !self.redacted.is_empty() {
            text += &format!(r#","redact":{}"#, redacted_text(&self.redacted));
        }
        if !self.copies.is_empty() {
            text += &format!(r#","copies":{}"#, copies_text(&self.copies));
        }
        if let Some(own) = &self.erased {
            text += &format!(r#","erased":{own}"#);
        }
        text + "}\n"
    }

    fn read(line: &[u8]) -> Option<Self> {
        let own: Value = serde_json::from_slice(line).ok()?;
        let redacted = match &own["redact"] {
            Value::Null => Some(Redacted::new()),
            all => read_redacted(all),
        };
        let read = |name| match &own[name] {
            Value::Null => Some(Tightened::new()),
            all => read_tightened(all),
        };
        Some(Self {
            n: own["n"].as_u64()?,
            chain: own["chain"].as_str()?.to_owned(),
            op: match &own["op"] {
                Value::Null => None,
                op => Some(Ulid::parse(op.as_str()?)?),
            },
            at: own["at"].as_u64()?,
            limit: own["limit"].as_u64().filter(|own| *own <= LARGEST)?,
            tightened: read("tighten")?,
            alone: read("alone")?,
            redacted: redacted?,
            copies: match &own["copies"] {
                Value::Null => BTreeSet::new(),
                all => read_copies(all)?,
            },
            erased: Some(own["erased"].clone()).filter(|own| !own.is_null()),
        })
    }
}

fn tightened_text(all: &Tightened) -> String {
    // どの値にも、引用符や、加工の要る文字は入らない
    let all = all.iter().map(|(obj, own)| {
        let (ai, external) = (ai_text(&own.ai), own.external.name());
        format!(r#"{{"obj":"{obj}","ai":{ai},"external":"{external}"}}"#)
    });
    format!("[{}]", all.collect::<Vec<_>>().join(","))
}

fn redacted_text(all: &Redacted) -> Value {
    let all = all.iter().map(|(id, own)| {
        let of: Vec<_> = own.of.iter().map(Obj::to_string).collect();
        json!({"text": id.to_string(), "n": own.erasures, "of": of})
    });
    all.collect()
}

fn copies_text(all: &BTreeSet<Copied>) -> Value {
    let all = all.iter().map(|own| {
        let of: Vec<_> = own.of.iter().map(Obj::to_string).collect();
        json!({"file": own.file, "n": own.erasures, "sha256": own.sha256, "bytes": own.bytes,
               "of": of})
    });
    all.collect()
}

fn read_copies(all: &Value) -> Option<BTreeSet<Copied>> {
    let read = |own: &Value| {
        let of = own["of"].as_array()?.iter();
        Some(Copied {
            file: own["file"].as_str()?.into(),
            erasures: own["n"].as_u64()?.try_into().ok()?,
            sha256: own["sha256"].as_str()?.into(),
            bytes: own["bytes"].as_u64()?,
            of: of
                .map(|own| Obj::parse(own.as_str()?))
                .collect::<Option<_>>()?,
        })
    };
    all.as_array()?.iter().map(read).collect()
}

fn read_redacted(all: &Value) -> Option<Redacted> {
    let read = |own: &Value| {
        let of = own["of"].as_array()?.iter();
        let gone = Gone {
            erasures: own["n"].as_u64()?.try_into().ok()?,
            of: of
                .map(|own| Obj::parse(own.as_str()?))
                .collect::<Option<_>>()?,
        };
        Some((Ulid::parse(own["text"].as_str()?)?, gone))
    };
    all.as_array()?.iter().map(read).collect()
}

fn read_tightened(all: &Value) -> Option<Tightened> {
    let read = |own: &Value| {
        let value = Scope {
            ai: read_ai(&own["ai"].to_string())?,
            external: External::from_name(own["external"].as_str()?)?,
        };
        Some((Obj::parse(own["obj"].as_str()?)?, value))
    };
    all.as_array()?.iter().map(read).collect()
}

/// 読めた記録
#[derive(Debug, Clone)]
pub(crate) struct Read {
    pub(crate) head: Head,
    /// 最後の行と、その照合値
    pub(crate) last: Line,
    pub(crate) chain: String,
    /// 読めた所まで。後ろに残る切れた行は、次に足すときに切り落とす
    whole: Vec<u8>,
}

impl Read {
    /// 記録を読む。ないか、途中が壊れているか、つながっていなければ `None`。
    ///
    /// `known` があれば、その行が同じ照合値で中にあることも確かめる。その後ろの行は、確定しなかった
    /// 操作のもの。`whole` でなければ、`known` より前の行は調べない
    pub(crate) fn open(path: &Path, known: Option<&Note>, whole: bool) -> io::Result<Option<Self>> {
        match fs::read(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            read => Self::parse(read?, known, whole),
        }
    }

    pub(crate) fn parse(
        mut text: Vec<u8>,
        known: Option<&Note>,
        whole: bool,
    ) -> io::Result<Option<Self>> {
        let mut lines = text.split_inclusive(|b| *b == b'\n');
        let Some(first) = lines.next().filter(|own| own.ends_with(b"\n")) else {
            return Ok(None);
        };
        let Some(head) = Head::read(first)? else {
            return Ok(None);
        };
        if known.is_some_and(|own| own.id != head.id) {
            return Ok(None);
        }
        let mut chain = digest(head.id.to_string().as_bytes());
        let (mut end, mut last, mut torn) = (first.len(), None, false);
        for (line, n) in lines.zip(1..) {
            if torn {
                // 読めない行の後ろに、まだ行がある
                return Ok(None);
            }
            let wanted = known.filter(|own| n <= own.n);
            if !whole && wanted.is_some_and(|own| n < own.n) {
                end += line.len();
                continue;
            }
            let start = !whole && wanted.is_some();
            let own = Line::read(line).filter(|_| line.ends_with(b"\n"));
            let complete = own.is_some();
            let own = own.filter(|own| own.n == n && (start || own.chain == chain));
            let Some(own) = own else {
                if complete {
                    // 書き終えた行なのに、つながらない。間の行が欠けている
                    return Ok(None);
                }
                torn = true;
                continue;
            };
            chain = digest(line);
            if wanted.is_some_and(|own| n == own.n && chain != own.chain) {
                return Ok(None);
            }
            (end, last) = (end + line.len(), Some(own));
        }
        text.truncate(end);
        Ok(last
            .filter(|last| known.is_none_or(|own| last.n >= own.n))
            .map(|last| Self {
                head,
                last,
                chain,
                whole: text,
            }))
    }

    pub(crate) fn note(&self) -> Note {
        Note {
            id: self.head.id,
            n: self.last.n,
            chain: self.chain.clone(),
        }
    }

    /// すべての行と、それぞれの照合値
    pub(crate) fn lines(&self) -> Vec<(Line, String)> {
        let lines = self.whole.split_inclusive(|b| *b == b'\n').skip(1);
        let lines = lines.filter_map(|line| Some((Line::read(line)?, digest(line))));
        lines.collect()
    }
}

/// 控えの場所の記録の、すべての行。ないか、途中が壊れていれば空
pub(crate) fn lines(backups: &Path) -> Result<Vec<Line>, StoreError> {
    let own = Read::open(&backups.join(AFTER), None, true)?;
    let own = own.map(|own| own.lines()).unwrap_or_default();
    Ok(own.into_iter().map(|own| own.0).collect())
}

/// 記録の1行か。書き終えた行には、文章が入らない
pub(crate) fn is_line(line: &[u8]) -> bool {
    Line::read(line).is_some() || Head::read(line).is_ok_and(|own| own.is_some())
}

/// 控えから戻すときに見る、控えの場所の記録
pub(crate) struct Kept {
    /// 使い続けている記録。続きを足せて、控えの後の行を当てられる
    pub(crate) read: Option<Read>,
    id: Option<Ulid>,
    lines: Vec<(Line, String)>,
    all: Vec<Line>,
    /// ファイルがなければ `None`
    left: Option<Left>,
    /// 残っている記録の上限。使い続けているものでなくても、番号を飛ばすときに使う
    pub(crate) limit: u64,
}

impl Kept {
    /// `current` は、今のDBが覚えている行。今のDBが読めなければ、外側が `None`
    pub(crate) fn find(
        store: &Store,
        current: Option<Option<&Note>>,
        backups: &[Backup],
    ) -> io::Result<Self> {
        let mut own = Self {
            read: None,
            id: None,
            lines: Vec::new(),
            all: Vec::new(),
            left: Left::read(&store.backups.join(AFTER))?,
            limit: 0,
        };
        let Some(left) = &own.left else {
            return Ok(own);
        };
        own.limit = left.limit();
        own.all = left.lines.iter().map(|own| own.0.clone()).collect();
        let Some(read) = left.whole.clone() else {
            return Ok(own);
        };
        own.lines = read.lines();
        let head = &read.head;
        own.id = Some(head.id);
        let same = match current {
            Some(note) => note.is_some_and(|note| own.holds(note)),
            // 場所が違えば、写した後のことが入っていない
            None => head.copied_at.is_none() && head.place == place(&store.backups)?,
        };
        // どれかの控えが指す行がなければ、途中で切れたか、古いものに替わっている
        let noted = backups.iter().filter(|own| own.note.is_some());
        let ours = |own: &&Backup| own.note.as_ref().is_some_and(|note| note.id == head.id);
        let (ours, others): (Vec<_>, Vec<_>) = noted.partition(ours);
        let mut notes = ours.iter().filter_map(|own| own.note.as_ref());
        let whole = notes.all(|note| own.holds(note));
        // 後の記録を指す控えがあれば、記録ごと古いものに替わっている
        let newest = others.iter().all(|old| Backup::any_after(&ours, old));
        if same && whole && newest && head.space == store.space.name() {
            own.read = Some(read);
        }
        Ok(own)
    }

    /// 読めた行のすべて。使い続けている記録かは問わない
    pub(crate) fn lines(&self) -> &[Line] {
        &self.all
    }

    fn sum(&self) -> Later {
        let mut sum = Later::default();
        for own in &self.all {
            own.add_to(&mut sum);
        }
        sum
    }

    /// 読めた行にある、消した文章
    pub(crate) fn redacted(&self) -> Redacted {
        self.sum().redacted
    }

    /// 使い続けている記録でなくても、読めた行のうち、控えに反映していないかもしれないもの。ほかにも行があったかもしれない
    pub(crate) fn rest(&self, note: Option<&Note>, gap: Option<u64>) -> Later {
        let left = self.left.as_ref();
        let after = |note| left.and_then(|own| own.after(note, gap));
        note.map_or_else(|| self.sum(), |note| after(note).unwrap_or_default())
    }

    fn holds(&self, note: &Note) -> bool {
        let at = note
            .n
            .checked_sub(1)
            .and_then(|at| usize::try_from(at).ok());
        let line = at.and_then(|at| self.lines.get(at));
        self.id == Some(note.id) && line.is_some_and(|(_, chain)| *chain == note.chain)
    }

    /// 控えに反映していない行のすべて。`note` の行が、使い続けている記録になければ `None`
    pub(crate) fn later(&self, note: &Note, gap: Option<u64>, done: &Done) -> Option<Later> {
        let usable = self.read.is_some() && self.holds(note);
        usable.then(|| self.missing(note, gap, done).unwrap_or_default())
    }

    /// 今のDBに反映していない行のすべて。なければ `None`。当てても厳しくなるだけなので、使い続けて
    /// いる記録かは問わない。二つ目は、ほかにも行があったはずで、すべては分からないか。`outrun` は、ほかから、
    /// 今のDBが古いと分かっているか
    pub(crate) fn unseen(
        &self,
        note: &Note,
        gap: Option<u64>,
        done: &Done,
        outrun: bool,
    ) -> (Option<Later>, bool) {
        if self.holds(note) {
            // 新しく始めた記録では、始めの行からとしてある。前の記録にあった行は、もう分からない
            let missing = self.missing(note, gap, done);
            return (missing.or(outrun.then(Later::default)), gap == Some(1));
        }
        let left = self.left.as_ref().and_then(|own| own.after(note, gap));
        let old = left.is_some() || gap.is_some() || outrun;
        (old.then(|| left.unwrap_or_default()), old)
    }

    /// `note` の後の行と、`gap` から後で、操作がDBに残っていない行。確定の前に落ちた操作でも、
    /// 送り直して済んでいれば、その行は入らない
    fn missing(&self, note: &Note, gap: Option<u64>, done: &Done) -> Option<Later> {
        let lost = |line: &&Line| {
            let done = line.op.is_some_and(|op| done.contains(&op));
            line.n > note.n || (gap.is_some_and(|gap| line.n >= gap) && !done)
        };
        let mut all = None;
        for line in self.lines.iter().map(|(line, _)| line).filter(lost) {
            line.add_to(all.get_or_insert_with(Later::default));
        }
        all
    }

    /// `op` の行があり、その後にほかの行もあるか
    pub(crate) fn passed(&self, op: Ulid) -> bool {
        let of = |(line, _): &(Line, String)| line.op == Some(op);
        self.lines.iter().any(of) && !self.lines.last().is_some_and(of)
    }
}

/// 残っている記録。途中が壊れていてもよい。つながりによらず、書き終えた行のうち読めるもの
struct Left {
    id: Option<Ulid>,
    lines: Vec<(Line, String)>,
    /// 途中が壊れていなければ、記録として読んだもの
    whole: Option<Read>,
}

impl Left {
    /// ファイルがなければ `None`
    fn read(path: &Path) -> io::Result<Option<Self>> {
        let text = match fs::read(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            read => read?,
        };
        let mut all = text.split_inclusive(|b| *b == b'\n');
        let head = all.next().map(Head::read).transpose()?.flatten();
        let all = all.filter(|line| line.ends_with(b"\n"));
        let lines = all.filter_map(|line| Some((Line::read(line)?, digest(line))));
        Ok(Some(Self {
            id: head.map(|own| own.id),
            lines: lines.collect(),
            whole: Read::parse(text, None, true)?,
        }))
    }

    /// 途中が欠けていても、読める行の上限より前の番号は、使ったかもしれない
    fn limit(&self) -> u64 {
        let all = self.lines.iter().map(|(line, _)| line.limit);
        all.max().unwrap_or(0)
    }

    /// `note` を覚えているDBが、この記録より古いおそれがあれば、読める行のうち、その後のものと、`gap` から後のもの。
    /// 別の記録か、`note` の行から別に進んだものなら、どの行も入れる。`note` の行が見つかり、後ろに何もなく、`gap` もなければ
    /// `None`。
    ///
    /// `note` の行が見つからなければ、古いおそれがあるとみなす。ただし、壊れていない同じ記録が、`note` の前で終わって
    /// いれば、古いか切れたのは記録の方。別に進んで、まだ短いものは、DBが途中の照合値を覚えていないので、見分けられない
    fn after(&self, note: &Note, gap: Option<u64>) -> Option<Later> {
        let id = self.id.is_none_or(|own| own == note.id);
        let lines = || self.lines.iter().map(|(line, _)| line);
        let same = |(line, chain): &(Line, String)| line.n == note.n && *chain == note.chain;
        let same = id && self.lines.iter().any(same);
        let forked = !same && lines().any(|line| line.n == note.n);
        let short = id && self.whole.as_ref().is_some_and(|own| own.last.n < note.n);
        let from = if id && !forked { note.n + 1 } else { 1 };
        let old = !(same || short) || gap.is_some() || lines().any(|line| line.n >= from);
        let from = gap.map_or(from, |gap| gap.min(from));
        let mut all = Later::default();
        for line in lines().filter(|line| line.n >= from) {
            line.add_to(&mut all);
        }
        old.then_some(all)
    }
}

/// 照合値
fn digest(text: &[u8]) -> String {
    let whole = Sha256::digest(text);
    whole[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// DBが覚えていること。どれも、ディスクに届いたと確かめた後の値
pub(crate) struct Known {
    /// KBPのものに使った、最も大きい番号
    pub(crate) number: u64,
    pub(crate) limit: u64,
    pub(crate) note: Option<Note>,
    generation: Ulid,
    /// DBに反映していない行の始めの位置
    pub(crate) gap: Option<u64>,
    /// 記録を始めた回数
    starts: i64,
    /// 前の記録が失われたことを、まだ知らせていない
    lost: bool,
}

pub(crate) fn known(conn: &Connection) -> Result<Known, StoreError> {
    let sql = "SELECT number, note_limit, note_id, note_n, note_chain, generation, note_starts,
                      note_lost, note_gap FROM meta";
    conn.query_row(sql, [], |row: &Row| {
        let read = || -> Result<Known, StoreError> {
            let note = match id_or_none(row, 2)? {
                None => None,
                Some(id) => Some(Note {
                    id,
                    n: unsigned(row, 3)?,
                    chain: row.get(4)?,
                }),
            };
            Ok(Known {
                number: row.get(0)?,
                limit: row.get(1)?,
                note,
                generation: id(row, 5)?,
                starts: row.get(6)?,
                lost: row.get(7)?,
                gap: match row.get_ref(8)?.data_type() {
                    Type::Null => None,
                    _ => Some(unsigned(row, 8)?),
                },
            })
        };
        Ok(read())
    })?
}

/// 番号を使う。`meta` が覚える番号より大きい番号の行は、DBが断る
pub(crate) fn use_number(tx: &Transaction, number: u64) -> Result<(), StoreError> {
    tx.execute("UPDATE meta SET number = ?1 WHERE number < ?1", [number])?;
    Ok(())
}

/// 残りが半分を切ったら、先へ伸ばす
fn extended(number: u64, limit: u64) -> u64 {
    match limit.saturating_sub(number) < AHEAD / 2 {
        true => limit.max((number + AHEAD).min(LARGEST)),
        false => limit,
    }
}

/// 一つの変更の間の、控えの後の記録
pub(crate) struct After {
    path: PathBuf,
    at: Time,
    /// 記録を読めないか、作れなければ `None`
    read: Option<Read>,
    /// 失われたことを、この変更で知らせる
    lost: bool,
    /// 別のものに替わっていて、よけることも、新しく始めることもできない
    replaced: bool,
    /// この変更の前に使っていた、最も大きい番号
    number: u64,
    pub(crate) warnings: Vec<Warning>,
}

impl After {
    /// 変更の前に、記録を使えるようにし、前に書けなかった分を足す。これだけの小さい取引で、先に
    /// 確定する。控えがこの記録を指せるようにし、後の変更が断られても残すため。
    ///
    /// 書けなくても、知らせて続ける。`whole` なら、途中の行まで調べる
    pub(crate) fn ready(
        conn: &mut Connection,
        store: &Store,
        op: Ulid,
        at: Time,
        whole: bool,
    ) -> Result<Self, StoreError> {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let known = known(&tx)?;
        let mut own = Self {
            path: store.backups.join(AFTER),
            at,
            read: None,
            lost: known.lost,
            replaced: false,
            number: known.number,
            warnings: Vec::new(),
        };
        let late = unwritten(&tx)?;
        let erased = tx.prepare("SELECT 1 FROM unwritten WHERE erased IS NOT NULL");
        let erased = erased?.exists([])?;
        let mut changed = false;
        match own.open(&known, store.space.name(), whole || late.is_some(), op) {
            Ok((read, started, old)) => {
                let old = old || (started && store.outrun(&tx)?);
                let seen = known.note.as_ref().map(|own| own.n);
                let ahead = seen != Some(read.last.n);
                own.read = Some(read);
                // 最後の行まで覚えると、反映していない行があることを忘れるので、始めの位置を残す。
                // 前の行が分からないときは、始めの行から後とする
                let gap = match started {
                    _ if old || (started && known.gap.is_some()) => Some(1),
                    true => None,
                    false => known.gap.or(seen.filter(|_| ahead).map(|n| n + 1)),
                };
                if gap != known.gap {
                    let gap = gap.map(i64::try_from).transpose().map_err(|_| broken())?;
                    write(&tx, "UPDATE meta SET note_gap = ?1", [gap])?;
                    changed = true;
                }
                if started {
                    own.lost |= known.note.is_some();
                    let sql = "UPDATE meta SET note_starts = note_starts + 1, note_lost = ?1";
                    write(&tx, sql, [own.lost])?;
                }
                if started || ahead {
                    own.remember(&tx)?;
                    changed = true;
                }
            }
            Err(_) => own.warnings.push(Warning::NoteFailed),
        }
        if own.lost {
            own.warnings.push(Warning::NoteRestarted);
        }
        if let Some(late) = late
            && own.append(&tx, None, late, 0)?
        {
            let sql = "UPDATE unwritten SET tightened = '[]', redacted = '[]', copies = '[]'";
            tx.execute(sql, [])?;
            changed = true;
        }
        if changed || erased {
            changed |= own.say_erased(&tx)?;
        }
        if changed {
            tx.commit()?;
            #[cfg(test)]
            crate::stop::at("note:started");
        }
        Ok(own)
    }

    /// 今のDBが読めないまま控えから戻すとき。使い続けている記録がなければ、新しく始める。
    /// `tx` は、直している写しのもの
    pub(crate) fn resume(
        tx: &Transaction,
        store: &Store,
        op: Ulid,
        at: Time,
        kept: Option<Read>,
    ) -> Result<Self, StoreError> {
        let known = Known {
            note: None,
            ..known(tx)?
        };
        let mut own = Self {
            path: store.backups.join(AFTER),
            at,
            read: kept,
            lost: false,
            replaced: false,
            number: known.number,
            warnings: Vec::new(),
        };
        if own.read.is_none() {
            own.read = Some(own.open(&known, store.space.name(), true, op)?.0);
            own.warnings.push(Warning::NoteRestarted);
        }
        Ok(own)
    }

    /// 記録を開く。DBが覚えている行がなければ、今あるものをよけて、新しく始める。
    /// 二つ目は、新しく始めたか。三つ目は、よけた記録から、DBの方が古いと分かったか
    fn open(
        &mut self,
        known: &Known,
        space: &str,
        whole: bool,
        op: Ulid,
    ) -> io::Result<(Read, bool, bool)> {
        let folder = self.path.parent().ok_or(ErrorKind::NotFound)?;
        fs::create_dir_all(folder)?;
        let place = place(folder)?;
        if let Some(note) = &known.note
            && let Some(mut own) = Read::open(&self.path, Some(note), whole)?
            && own.head.space == space
        {
            if own.head.place != place || own.head.copied_at.is_some() {
                // DBと一緒に動かした
                (own.head.place, own.head.copied_at) = (place, None);
                let first = own.whole.iter().position(|b| *b == b'\n').unwrap_or(0);
                own.whole.splice(..=first, own.head.text().into_bytes());
                self.replace(&own.whole)?;
            } else if own.last.n > note.n {
                // 確定しなかった操作の行。届く前に止まったものかもしれない
                File::options().write(true).open(&self.path)?.sync_all()?;
            }
            return Ok((own, false, false));
        }
        let left = Left::read(&self.path)?;
        // DBに反映していないかもしれない不可と消去は、よける前に、新しい記録の始めの行へ移す
        let told = left.as_ref().zip(known.note.as_ref());
        let told = told.and_then(|(own, note)| own.after(note, known.gap));
        let whole = left.as_ref().and_then(|own| own.whole.as_ref());
        let begun = whole.is_some_and(|own| own.head.old && known.note.is_some());
        let old = told.is_some() || begun;
        let left = left.filter(|_| old).map_or(0, |own| own.limit());
        let told = told.unwrap_or_default();
        // 前のどれとも、二組に写して別々に始めたものとも、重ならないようにする
        let from = known.note.as_ref().map_or("", |own| &own.chain);
        let (generation, starts) = (known.generation, known.starts);
        let unique = format!("after {generation} {starts} {from} {place} {op}");
        let head = Head {
            id: hashed_id(self.at, &unique),
            space: space.to_owned(),
            place,
            copied_at: None,
            old,
        };
        let last = Line {
            n: 1,
            chain: digest(head.id.to_string().as_bytes()),
            op: None,
            at: self.at.0,
            limit: known
                .limit
                .max((known.number + AHEAD).min(LARGEST))
                .max(left),
            tightened: told.tightened,
            alone: told.alone,
            redacted: told.redacted,
            copies: told.copies,
            erased: None,
        };
        self.replaced = fs::exists(&self.path)?;
        if self.replaced {
            // この記録を始めた操作が、確定しなかったときもここに来る。それを指す控えは、まだない。写しておき、
            // 新しいものを一度に被せる。先に動かすと、間で止まったときに、読めた不可を忘れる
            fs::copy(&self.path, self.free_name()?)?;
            #[cfg(test)]
            crate::stop::at("note:aside");
        }
        let line = last.text();
        let whole = (head.text() + &line).into_bytes();
        self.replace(&whole)?;
        self.replaced = false;
        let read = Read {
            head,
            last,
            chain: digest(line.as_bytes()),
            whole,
        };
        Ok((read, true, old))
    }

    /// 記録の、今の最後の行。控えに書いておく
    pub(crate) fn note(&self) -> Option<Note> {
        self.read.as_ref().map(Read::note)
    }

    /// 控えと一緒に写すもの。見出しに、写した日時を入れる
    pub(crate) fn copied(&self) -> Option<Vec<u8>> {
        let read = self.read.as_ref()?;
        let head = Head {
            copied_at: Some(self.at.0),
            ..read.head.clone()
        };
        let first = read.whole.iter().position(|b| *b == b'\n')?;
        Some([head.text().as_bytes(), &read.whole[first + 1..]].concat())
    }

    /// よけるときの、まだない名前
    fn free_name(&self) -> io::Result<PathBuf> {
        let mut names = (1..).map(|at| self.path.with_file_name(format!("{AFTER}.old-{at}")));
        let free = names.find_map(|to| match fs::exists(&to) {
            Ok(true) => None,
            other => Some(other.map(|_| to)),
        });
        free.ok_or(ErrorKind::AlreadyExists)?
    }

    /// 別の名前で書き終えてから、記録の名前に変える。その名前のものが残っていれば、よける
    fn replace(&self, whole: &[u8]) -> io::Result<()> {
        let new = self.path.with_file_name(format!("{AFTER}.new"));
        if fs::exists(&new)? {
            fs::rename(&new, self.free_name()?)?;
        }
        let mut file = File::create_new(&new)?;
        file.write_all(whole)?;
        file.sync_all()?;
        drop(file);
        #[cfg(test)]
        crate::stop::at("note:ready");
        fs::rename(&new, &self.path)?;
        sync_folder(self.path.parent().ok_or(ErrorKind::NotFound)?)?;
        #[cfg(test)]
        crate::stop::at("note:placed");
        Ok(())
    }

    /// 確定の直前に、厳しくした分を書き、上限を確かめる。書くものがなければ、記録に触れない。
    ///
    /// 厳しくしたことを書けなければ、DBに残して続ける。使った番号が上限を超えていれば断る（KBP-33）。
    /// 残っている記録が別のものなら、その上限は小さいかもしれないので、番号を進めるだけでも断る
    pub(crate) fn settle(
        &mut self,
        tx: &Transaction,
        own: Option<Entry>,
    ) -> Result<(), ChangeError> {
        let now = known(tx)?;
        if self.replaced && now.number > self.number {
            return Err(Reason::NumbersRunOut.into());
        }
        // 上限を伸ばすだけの行にも、操作を書く。後で、反映した行かを見分けられる
        let op = own.as_ref().map(|own| own.op);
        let own = own.filter(|own| {
            !(own.tightened.is_empty() && own.redacted.is_empty() && own.copies.is_empty())
        });
        if own.is_none() && extended(now.number, now.limit) == now.limit {
            return Ok(());
        }
        let more = own.as_ref().map(|own| Later {
            tightened: own.tightened.clone(),
            redacted: own.redacted.clone(),
            copies: own.copies.clone(),
            ..Later::default()
        });
        if self.append(tx, op, more.unwrap_or_default(), now.number)? {
            return Ok(());
        }
        if let Some(own) = own {
            let sql = "INSERT INTO unwritten(op_id, tightened, redacted, copies)
                       VALUES (?1, ?2, ?3, ?4) ON CONFLICT(op_id) DO UPDATE
                       SET tightened = ?2, redacted = ?3, copies = ?4";
            let redacted = redacted_text(&own.redacted).to_string();
            let copies = copies_text(&own.copies).to_string();
            let row = (
                own.op.to_string(),
                tightened_text(&own.tightened),
                redacted,
                copies,
            );
            write(tx, sql, row)?;
        }
        match now.number > now.limit {
            true => Err(Reason::NumbersRunOut.into()),
            false => Ok(()),
        }
    }

    /// 記録が失われたことは、これで知らせた。知らせが届く操作の、最後に呼ぶ
    pub(crate) fn told(&self, conn: &Connection) -> Result<(), StoreError> {
        if self.lost {
            conn.execute("UPDATE meta SET note_lost = 0", [])?;
        }
        Ok(())
    }

    /// 1行を足し、ディスクに届いたら、DBにも覚えさせる。書けなければ、知らせて偽を返す
    pub(crate) fn append(
        &mut self,
        tx: &Transaction,
        op: Option<Ulid>,
        own: Later,
        number: u64,
    ) -> Result<bool, StoreError> {
        self.add(tx, op, own, None, number)
    }

    /// 済んだ消去のうち、まだ書けていないものを、一つずつ足す。何かを変えたかを返す
    pub(crate) fn say_erased(&mut self, tx: &Transaction) -> Result<bool, StoreError> {
        let mut found = tx.prepare("SELECT op_id, erased FROM unwritten WHERE erased NOT NULL")?;
        let all = found.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        for (op, erased) in all.collect::<Result<Vec<(String, String)>, _>>()? {
            let own = serde_json::from_str(&erased).map_err(|_| broken())?;
            let op = Ulid::parse(&op).ok_or_else(broken)?;
            if self.add(tx, Some(op), Later::default(), Some(own), 0)? {
                let sql = "UPDATE unwritten SET erased = NULL WHERE op_id = ?1";
                write(tx, sql, [op.to_string()])?;
            }
        }
        let sql = "DELETE FROM unwritten
                   WHERE (tightened, redacted, copies) = ('[]', '[]', '[]') AND erased IS NULL";
        Ok(tx.execute(sql, [])? > 0)
    }

    /// 使い続けている記録の、すべての行
    pub(crate) fn lines(&self) -> Vec<Line> {
        let all = self.read.as_ref().map(Read::lines);
        all.unwrap_or_default()
            .into_iter()
            .map(|own| own.0)
            .collect()
    }

    fn add(
        &mut self,
        tx: &Transaction,
        op: Option<Ulid>,
        own: Later,
        erased: Option<Value>,
        number: u64,
    ) -> Result<bool, StoreError> {
        let limit = known(tx)?.limit;
        let written = self.read.as_mut().is_some_and(|read| {
            let line = Line {
                n: read.last.n + 1,
                chain: read.chain.clone(),
                op,
                at: self.at.0,
                limit: extended(number, limit.max(read.last.limit)),
                tightened: own.tightened,
                alone: own.alone,
                redacted: own.redacted,
                copies: own.copies,
                erased,
            };
            let text = line.text();
            let written = add_line(&self.path, read.whole.len(), &text).is_ok();
            if written {
                read.whole.extend(text.as_bytes());
                (read.last, read.chain) = (line, digest(text.as_bytes()));
            }
            written
        });
        if written {
            self.remember(tx)?;
        } else if !self.warnings.contains(&Warning::NoteFailed) {
            self.warnings.push(Warning::NoteFailed);
        }
        Ok(written)
    }

    /// 届いたと確かめた所までを、同じ取引でDBに覚えさせる
    fn remember(&self, tx: &Transaction) -> Result<(), StoreError> {
        let Some(read) = &self.read else {
            return Ok(());
        };
        let Note { id, n, chain } = read.note();
        let n = i64::try_from(n).map_err(|_| broken())?;
        let sql = "UPDATE meta SET note_id = ?1, note_n = ?2, note_chain = ?3, note_limit = ?4";
        write(tx, sql, (id.to_string(), n, chain, read.last.limit))
    }
}

/// 前の操作で書けなかった分。一つにまとめる
pub(crate) fn unwritten(tx: &Connection) -> Result<Option<Later>, StoreError> {
    let sql = "SELECT tightened, redacted, copies FROM unwritten WHERE (tightened, redacted, copies) <> ('[]', '[]', '[]')";
    let mut found = tx.prepare(sql)?;
    let mut rows = found.query([])?;
    let mut all: Option<Later> = None;
    while let Some(row) = rows.next()? {
        let read = |at| serde_json::from_str(&row.get::<_, String>(at)?).map_err(|_| broken());
        let (tightened, redacted) = (read_tightened(&read(0)?), read_redacted(&read(1)?));
        let sum = all.get_or_insert_default();
        let (tightened, redacted) = tightened.zip(redacted).ok_or_else(broken)?;
        sum.add(&tightened, &Tightened::new(), &redacted);
        sum.copies
            .extend(read_copies(&read(2)?).ok_or_else(broken)?);
    }
    Ok(all)
}

/// `end` から後ろを切り落として1行を足し、ディスクに届いたことを確かめる
pub(crate) fn add_line(path: &Path, end: usize, text: &str) -> io::Result<()> {
    let mut file = File::options().write(true).open(path)?;
    let end = end as u64;
    match file.metadata()?.len().cmp(&end) {
        Ordering::Less => return Err(ErrorKind::UnexpectedEof.into()),
        Ordering::Equal => {}
        Ordering::Greater => file.set_len(end)?,
    }
    file.seek(SeekFrom::Start(end))?;
    file.write_all(text.as_bytes())?;
    #[cfg(test)]
    crate::stop::at("note:written");
    file.sync_all()?;
    #[cfg(test)]
    crate::stop::at("note:synced");
    Ok(())
}

/// 置き場所の照合値。パスそのものは書かない
fn place(folder: &Path) -> io::Result<String> {
    let folder = fs::canonicalize(folder)?;
    Ok(digest(folder.as_os_str().as_encoded_bytes()))
}
