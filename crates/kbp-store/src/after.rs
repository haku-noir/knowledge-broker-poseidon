//! 控えの後の記録（docs/detail.md 9章）。使ってよい番号の上限、厳しくしたこと、消したことを、
//! DBに確定する前に、`backups/` の一つのファイルへ足す。鍵を持って使う。
//!
//! 1行目は見出し、後は1行ずつ。一度に足すのは1行だけなので、途中で止まって壊れるのは、最後の
//! 1行に限られる。その行は届いたと確かめていないので、DBはその中身を当てにしていない。

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::Obj;
use kbp_rules::reason::Reason;
use kbp_rules::visibility::{External, Scope};
use rusqlite::{Connection, Row, Transaction};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::change::{broken, id_or_none, write};
use crate::config::sync_folder;
use crate::store::{Store, derived_id};
use crate::value::{ai_text, read_ai};
use crate::{ChangeError, StoreError, Warning};

/// 記録のファイルの名前
pub(crate) const AFTER: &str = "after.jsonl";
/// 記録の形の版
const FORM: u64 = 1;
/// 上限を伸ばす先。残りがこの半分を切ったら伸ばす
const AHEAD: u32 = 1000;

/// 新しく不可になった分。ほかは可の値で書く
pub(crate) type Tightened = BTreeMap<Obj, Scope>;

/// 一つの操作が、確定の前に記録すること
pub(crate) struct Entry {
    pub(crate) op: Ulid,
    pub(crate) tightened: Tightened,
}

/// 見出し
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Head {
    pub(crate) id: Ulid,
    space: String,
    /// 置き場所の照合値。DBのフォルダを通さずに写したものを、見分ける
    place: String,
    /// この記録を始めたときに、DBが覚えていた記録。始めた操作が確定しなかったときに、続きから使う
    before: Option<Ulid>,
    /// KBPがほかの場所へ写したものなら、その日時
    pub(crate) copied_at: Option<u64>,
}

impl Head {
    fn text(&self) -> String {
        json!({"form": FORM, "id": self.id.to_string(), "space": self.space, "place": self.place,
               "before": self.before.map(|id| id.to_string()), "copied_at": self.copied_at})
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
                before: match &own["before"] {
                    Value::Null => None,
                    before => Some(Ulid::parse(before.as_str()?)?),
                },
                copied_at: match &own["copied_at"] {
                    Value::Null => None,
                    at => Some(at.as_u64()?),
                },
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
    /// 厳しくしたか、消した操作。いくつかをまとめて足した行と、始めの行では `None`
    pub(crate) op: Option<Ulid>,
    pub(crate) at: u64,
    /// ここまでの番号を使ってよい
    pub(crate) limit: u32,
    pub(crate) tightened: Tightened,
    /// 消した文章
    pub(crate) redacted: Vec<Ulid>,
}

impl Line {
    fn text(&self) -> String {
        let (n, at, limit) = (self.n, self.at, self.limit);
        let mut text = format!(r#"{{"n":{n},"at":{at},"limit":{limit}"#);
        if let Some(op) = self.op {
            text += &format!(r#","op":"{op}""#);
        }
        if !self.tightened.is_empty() {
            text += &format!(r#","tighten":{}"#, tightened_text(&self.tightened));
        }
        if !self.redacted.is_empty() {
            let all: Vec<_> = self.redacted.iter().map(Ulid::to_string).collect();
            text += &format!(r#","redact":{}"#, json!(all));
        }
        text + "}\n"
    }

    fn read(line: &[u8]) -> Option<Self> {
        let own: Value = serde_json::from_slice(line).ok()?;
        let redacted = match &own["redact"] {
            Value::Null => Some(Vec::new()),
            all => {
                let all = all.as_array()?.iter();
                all.map(|id| Ulid::parse(id.as_str()?)).collect()
            }
        };
        Some(Self {
            n: own["n"].as_u64()?,
            op: match &own["op"] {
                Value::Null => None,
                op => Some(Ulid::parse(op.as_str()?)?),
            },
            at: own["at"].as_u64()?,
            limit: own["limit"].as_u64()?.try_into().ok()?,
            tightened: match &own["tighten"] {
                Value::Null => Tightened::new(),
                all => read_tightened(all)?,
            },
            redacted: redacted?,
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
#[derive(Debug)]
pub(crate) struct Read {
    pub(crate) head: Head,
    /// 最後の行
    pub(crate) last: Line,
    /// 読めた所まで。後ろに残る切れた行は、次に足すときに切り落とす
    whole: Vec<u8>,
}

impl Read {
    /// 記録を読む。ないか、途中が壊れていれば `None`。
    ///
    /// 途中の行まで調べるのは [`Read::lines`]。ここでは、見出しと最後の行だけを見る
    pub(crate) fn open(path: &Path) -> io::Result<Option<Self>> {
        let mut whole = match fs::read(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            read => read?,
        };
        cut_line(&mut whole);
        let Some(first) = whole.split_inclusive(|b| *b == b'\n').next() else {
            return Ok(None);
        };
        let (Some(head), first) = (Head::read(first)?, first.len()) else {
            return Ok(None);
        };
        // 届く前に止まった最後の行は、長さだけが先に伸びて、読めない中身になっていることがある
        for _ in 0..2 {
            let start = whole[..whole.len() - 1].iter().rposition(|b| *b == b'\n');
            let start = start.map_or(0, |at| at + 1);
            if start < first {
                break;
            }
            if let Some(last) = Line::read(&whole[start..]) {
                return Ok(Some(Self { head, last, whole }));
            }
            whole.truncate(start);
        }
        Ok(None)
    }

    /// すべての行。読めない行か、番号の抜けがあれば `None`
    pub(crate) fn lines(&self) -> Option<Vec<Line>> {
        let lines = self.whole.split_inclusive(|b| *b == b'\n').skip(1);
        let numbered = lines.zip(1..).map(|(line, n)| {
            let own = Line::read(line)?;
            (own.n == n).then_some(own)
        });
        numbered.collect()
    }
}

/// 改行で終わらない、最後の行を除く
fn cut_line(text: &mut Vec<u8>) {
    let end = text
        .iter()
        .rposition(|b| *b == b'\n')
        .map_or(0, |at| at + 1);
    text.truncate(end);
}

/// DBが覚えていること。どれも、ディスクに届いたと確かめた後の値
struct Known {
    /// KBPのものに使った、最も大きい番号
    number: u32,
    limit: u32,
    id: Option<Ulid>,
    n: u64,
}

fn known(conn: &Connection) -> Result<Known, StoreError> {
    let sql = "SELECT number, note_limit, note_id, note_n FROM meta";
    conn.query_row(sql, [], |row: &Row| {
        Ok(id_or_none(row, 2).and_then(|id| {
            Ok(Known {
                number: row.get(0)?,
                limit: row.get(1)?,
                id,
                n: row.get::<_, i64>(3)?.try_into().map_err(|_| broken())?,
            })
        }))
    })?
}

/// 番号を使う。`meta` が覚える番号より大きい番号の行は、DBが断る
pub(crate) fn use_number(tx: &Transaction, number: u32) -> Result<(), StoreError> {
    tx.execute("UPDATE meta SET number = ?1 WHERE number < ?1", [number])?;
    Ok(())
}

/// 残りが半分を切ったら、先へ伸ばす
fn extended(number: u32, limit: u32) -> u32 {
    match limit.saturating_sub(number) < AHEAD / 2 {
        true => limit.max(number.saturating_add(AHEAD)),
        false => limit,
    }
}

/// 一つの変更の間の、控えの後の記録
pub(crate) struct After<'a> {
    tx: &'a Transaction<'a>,
    path: PathBuf,
    at: Time,
    /// 記録を読めないか、作れなければ `None`
    read: Option<Read>,
    pub(crate) warnings: Vec<Warning>,
}

impl<'a> After<'a> {
    /// 変更の初めに、記録を使えるようにし、前に書けなかった分を足す。書けなくても、知らせて続ける。
    /// `whole` なら、途中の行まで調べる
    pub(crate) fn ready(
        tx: &'a Transaction<'a>,
        store: &Store,
        op: Ulid,
        at: Time,
        whole: bool,
    ) -> Result<Self, StoreError> {
        let known = known(tx)?;
        let mut own = Self {
            tx,
            path: store.backups.join(AFTER),
            at,
            read: None,
            warnings: Vec::new(),
        };
        let late = own.unwritten()?;
        let whole = whole || late.is_some();
        match own.open(&known, store.space.name(), whole, op) {
            Ok((read, restarted)) => {
                own.read = Some(read);
                if restarted {
                    own.warnings.push(Warning::NoteRestarted);
                }
            }
            Err(_) => own.warnings.push(Warning::NoteFailed),
        }
        if own
            .read
            .as_ref()
            .is_some_and(|read| Some(read.head.id) != known.id)
        {
            own.remember()?;
        }
        if let Some(late) = late
            && own.append(None, late, 0)?
        {
            tx.execute("DELETE FROM unwritten", [])?;
        }
        Ok(own)
    }

    /// 記録を開く。使い続けているものでなければ、今あるものをよけて、新しく始める。
    /// 二つ目は、前の記録が失われたか
    fn open(&self, known: &Known, space: &str, whole: bool, op: Ulid) -> io::Result<(Read, bool)> {
        let folder = self.path.parent().ok_or(ErrorKind::NotFound)?;
        fs::create_dir_all(folder)?;
        let place = place(folder)?;
        let found = Read::open(&self.path)?;
        let found = found.filter(|own| own.head.space == space);
        let found = found.filter(|own| !whole || own.lines().is_some());
        if let Some(mut own) = found {
            let here = own.head.place == place && own.head.copied_at.is_none();
            if known.id == Some(own.head.id) && own.last.n >= known.n {
                if !here {
                    // DBと一緒に動かした
                    (own.head.place, own.head.copied_at) = (place, None);
                    let first = own.whole.iter().position(|b| *b == b'\n').unwrap_or(0);
                    own.whole.splice(..=first, own.head.text().into_bytes());
                    self.replace(&own.whole)?;
                }
                return Ok((own, false));
            }
            // 始めた操作が、確定しなかった。足した行が、届く前に止まったものかもしれない
            if here && own.head.before == known.id {
                File::options().write(true).open(&self.path)?.sync_all()?;
                return Ok((own, known.id.is_some()));
            }
        }
        let head = Head {
            id: derived_id(self.at, "after", op),
            space: space.to_owned(),
            place,
            before: known.id,
            copied_at: None,
        };
        let last = Line {
            n: 1,
            op: None,
            at: self.at.0,
            limit: known.limit.max(known.number.saturating_add(AHEAD)),
            tightened: Tightened::new(),
            redacted: Vec::new(),
        };
        let exists = fs::exists(&self.path)?;
        if exists {
            self.put_aside()?;
        }
        let whole = (head.text() + &last.text()).into_bytes();
        self.replace(&whole)?;
        Ok((Read { head, last, whole }, exists || known.id.is_some()))
    }

    /// 記録の番号と、最後の行。控えに書いておく
    pub(crate) fn note(&self) -> Option<(Ulid, u64)> {
        let read = self.read.as_ref()?;
        Some((read.head.id, read.last.n))
    }

    /// 控えと一緒に写すもの。見出しに、写した日時を入れる
    pub(crate) fn copied(&self) -> Option<Vec<u8>> {
        let read = self.read.as_ref()?;
        let head = Head {
            copied_at: Some(self.at.0),
            ..read.head.clone()
        };
        let rest = read.whole.split_inclusive(|b| *b == b'\n').skip(1);
        Some(
            [head.text().as_bytes()]
                .into_iter()
                .chain(rest)
                .collect::<Vec<_>>()
                .concat(),
        )
    }

    /// 今の記録を、まだない名前に変える
    fn put_aside(&self) -> io::Result<()> {
        let mut names = (1..).map(|at| self.path.with_file_name(format!("{AFTER}.old-{at}")));
        let free = names.find_map(|to| match fs::exists(&to) {
            Ok(true) => None,
            other => Some(other.map(|_| to)),
        });
        fs::rename(&self.path, free.ok_or(ErrorKind::AlreadyExists)??)?;
        #[cfg(test)]
        crate::stop::at("note:aside");
        Ok(())
    }

    /// 別の名前で書き終えてから、記録の名前に変える。書きかけは、次に同じ名前で書き直す
    fn replace(&self, whole: &[u8]) -> io::Result<()> {
        let new = self.path.with_file_name(format!("{AFTER}.new"));
        let mut file = File::create(&new)?;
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
    /// 厳しくしたことを書けなければ、DBに残して続ける。使った番号が上限を超えていれば断る（KBP-33）
    pub(crate) fn settle(&mut self, own: Option<Entry>) -> Result<(), ChangeError> {
        let now = known(self.tx)?;
        let own = own.filter(|own| !own.tightened.is_empty());
        if own.is_none() && extended(now.number, now.limit) == now.limit {
            return Ok(());
        }
        let (op, tightened) = own
            .as_ref()
            .map(|own| (own.op, own.tightened.clone()))
            .unzip();
        if self.append(op, tightened.unwrap_or_default(), now.number)? {
            return Ok(());
        }
        if let Some(own) = own {
            let sql = "INSERT INTO unwritten(op_id, tightened) VALUES (?1, ?2)";
            let row = (own.op.to_string(), tightened_text(&own.tightened));
            write(self.tx, sql, row)?;
        }
        match now.number > now.limit {
            true => Err(Reason::NumbersRunOut.into()),
            false => Ok(()),
        }
    }

    /// 1行を足し、ディスクに届いたら、DBにも覚えさせる。書けなければ、知らせて偽を返す
    fn append(
        &mut self,
        op: Option<Ulid>,
        tightened: Tightened,
        number: u32,
    ) -> Result<bool, StoreError> {
        let limit = known(self.tx)?.limit;
        let written = self.read.as_mut().is_some_and(|read| {
            let line = Line {
                n: read.last.n + 1,
                op,
                at: self.at.0,
                limit: extended(number, limit.max(read.last.limit)),
                tightened,
                redacted: Vec::new(),
            };
            let text = line.text();
            let written = add_line(&self.path, read.whole.len(), &text).is_ok();
            if written {
                read.whole.extend(text.as_bytes());
                read.last = line;
            }
            written
        });
        if written {
            self.remember()?;
        } else if !self.warnings.contains(&Warning::NoteFailed) {
            self.warnings.push(Warning::NoteFailed);
        }
        Ok(written)
    }

    /// 届いたと確かめた所までを、同じ取引でDBに覚えさせる
    fn remember(&self) -> Result<(), StoreError> {
        let Some(Read { head, last, .. }) = &self.read else {
            return Ok(());
        };
        let n = i64::try_from(last.n).map_err(|_| broken())?;
        let sql = "UPDATE meta SET note_id = ?1, note_n = ?2, note_limit = ?3";
        write(self.tx, sql, (head.id.to_string(), n, last.limit))
    }

    /// 前の操作で書けなかった分。一つにまとめる
    fn unwritten(&self) -> Result<Option<Tightened>, StoreError> {
        let mut found = self.tx.prepare("SELECT tightened FROM unwritten")?;
        let mut rows = found.query([])?;
        let mut all: Option<Tightened> = None;
        while let Some(row) = rows.next()? {
            let own = serde_json::from_str(&row.get::<_, String>(0)?).ok();
            for (obj, own) in own.as_ref().and_then(read_tightened).ok_or_else(broken)? {
                let sum = all.get_or_insert_default().entry(obj);
                let sum = sum.or_insert(Scope::OPEN);
                *sum = sum.combine(&own);
            }
        }
        Ok(all)
    }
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
    let whole = Sha256::digest(fs::canonicalize(folder)?.as_os_str().as_encoded_bytes());
    Ok(whole[..16].iter().map(|b| format!("{b:02x}")).collect())
}
