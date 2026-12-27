//! 文書の索引（`docs/detail.md` の3章「索引」、7章「読み直し」）。原本とは別のDBで、消しても作り直せる。
//!
//! 書くのは、索引の鍵を取った一つのプロセスだけ。読むときは、鍵を取らない。

mod copies;
mod wmh;

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

use kbp_rules::collection::{Class, Collection, Files, Skipped, report_ids};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::markdown::Document;
use kbp_rules::search::{Found, Kinds, Part, Query};
use rusqlite::config::DbConfig;
use rusqlite::{
    Connection, ErrorCode, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use sha2::{Digest, Sha256};

use crate::change::millis;
use crate::lock::Lock;
use crate::redact::hides_index;
use crate::store::{
    Store, configure, connect, read_header, reading, remove_database, set_journal_mode, settled,
};
use crate::{StoreError, even, evened};

pub use copies::{Copied, OldRef};
pub use wmh::{WmhApplied, WmhFile, WmhHeld, WmhRecord, WmhState};

const DB: &str = "index.sqlite3";
/// 索引のファイルの先頭に書く印（`KBPi`）
const APPLICATION_ID: i32 = 0x4b42_5069;
/// 索引の表の形の版。変わったら、消して作り直す
pub(crate) const INDEX_VERSION: i32 = 5;

/// `evened` は、探すために、文字をそろえた本文。`sections` の行に入れると、端から読む量が増えて遅くなる
const TABLES: &str = "
CREATE TABLE index_state(
    collection TEXT PRIMARY KEY,
    commit_id TEXT, commit_at INTEGER, read_at INTEGER, indexing TEXT,
    checked_at INTEGER NOT NULL, unread TEXT, unread_named TEXT
) STRICT, WITHOUT ROWID;
CREATE TABLE documents(
    id INTEGER PRIMARY KEY,
    collection TEXT NOT NULL, path TEXT NOT NULL, blob TEXT NOT NULL, class TEXT NOT NULL,
    title TEXT NOT NULL, summary TEXT NOT NULL, size INTEGER NOT NULL,
    branch TEXT, tip TEXT, tip_at INTEGER, others INTEGER NOT NULL,
    UNIQUE (collection, path)
) STRICT;
CREATE TABLE sections(
    id INTEGER PRIMARY KEY,
    document INTEGER NOT NULL REFERENCES documents ON DELETE CASCADE, n INTEGER NOT NULL,
    depth INTEGER, heading TEXT, first INTEGER NOT NULL, last INTEGER NOT NULL, body TEXT NOT NULL,
    UNIQUE (document, n)
) STRICT;
CREATE TABLE evened(
    section INTEGER PRIMARY KEY REFERENCES sections ON DELETE CASCADE, body TEXT NOT NULL
) STRICT;
CREATE TABLE report_ids(
    document INTEGER NOT NULL REFERENCES documents ON DELETE CASCADE, key TEXT NOT NULL,
    PRIMARY KEY (document, key)
) STRICT, WITHOUT ROWID;
CREATE TABLE skipped(
    collection TEXT NOT NULL, path TEXT NOT NULL, why TEXT NOT NULL, tip TEXT
) STRICT;
CREATE TABLE copies(
    id INTEGER PRIMARY KEY, source TEXT NOT NULL UNIQUE, sha256 TEXT NOT NULL,
    last_at INTEGER NOT NULL
) STRICT;
CREATE TABLE copy_sections(
    id INTEGER PRIMARY KEY,
    copy INTEGER NOT NULL REFERENCES copies ON DELETE CASCADE, n INTEGER NOT NULL,
    first INTEGER NOT NULL, last INTEGER NOT NULL, body TEXT NOT NULL,
    UNIQUE (copy, n)
) STRICT;
CREATE TABLE copy_evened(
    section INTEGER PRIMARY KEY REFERENCES copy_sections ON DELETE CASCADE, body TEXT NOT NULL
) STRICT;
CREATE TABLE old_refs(
    copy INTEGER NOT NULL REFERENCES copies ON DELETE CASCADE, key TEXT NOT NULL,
    first INTEGER NOT NULL, last INTEGER NOT NULL, report TEXT,
    PRIMARY KEY (copy, key)
) STRICT, WITHOUT ROWID;
CREATE TABLE wmh_state(
    one INTEGER PRIMARY KEY CHECK (one = 1),
    generation TEXT NOT NULL, seq INTEGER NOT NULL, reload INTEGER NOT NULL,
    read_at INTEGER NOT NULL, checked_at INTEGER NOT NULL, unread TEXT
) STRICT;
CREATE TABLE wmh_records(
    id INTEGER PRIMARY KEY, obj TEXT NOT NULL UNIQUE, version INTEGER,
    title TEXT NOT NULL, summary TEXT NOT NULL, updated_at INTEGER NOT NULL, task TEXT,
    digest TEXT NOT NULL
) STRICT;
CREATE TABLE wmh_sections(
    id INTEGER PRIMARY KEY,
    record INTEGER NOT NULL REFERENCES wmh_records ON DELETE CASCADE, n INTEGER NOT NULL,
    depth INTEGER, heading TEXT, first INTEGER NOT NULL, last INTEGER NOT NULL, body TEXT NOT NULL,
    UNIQUE (record, n)
) STRICT;
CREATE TABLE wmh_evened(
    section INTEGER PRIMARY KEY REFERENCES wmh_sections ON DELETE CASCADE, body TEXT NOT NULL
) STRICT;
CREATE TABLE wmh_due(obj TEXT PRIMARY KEY, listed INTEGER NOT NULL) STRICT, WITHOUT ROWID;
";

/// 取り込み元一つの、索引の状態
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Indexed {
    /// 最後に読めたコミットと、その日時。まだ読めていなければ `None`
    pub commit: Option<(String, Time)>,
    pub read_at: Option<Time>,
    /// 読めなかったときも含めて、最後に確かめた日時
    pub checked_at: Time,
    /// 読んだときの [`indexing`]
    pub indexing: Option<String>,
    /// 今読めない訳
    pub unread: Option<String>,
    /// 同じく、読めないものの名前を添えた訳
    pub unread_named: Option<String>,
    /// 入れなかったファイルの、人に示す名前と訳と、本線のほかで見つけたなら、そのコミット
    pub skipped: Vec<(String, Skipped, Option<String>)>,
}

impl Indexed {
    /// 今読めない訳。`named` は、名前を示してよい相手か
    pub fn why(&self, named: bool) -> Option<&str> {
        let own = self.unread_named.as_ref().filter(|_| named);
        own.or(self.unread.as_ref()).map(String::as_str)
    }
}

/// 凍結した取り込み元で、本線にないパスの文書を読んだ枝
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Elsewhere {
    pub branch: String,
    /// その枝の先頭のコミットと、その日時
    pub commit: (String, Time),
}

/// 索引に入れる文書
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub path: String,
    /// 中身の照合値
    pub blob: String,
    pub class: Class,
    pub text: String,
    /// 本線にないパスなら、読んだ枝
    pub elsewhere: Option<Elsewhere>,
    /// ほかの枝の先頭にある、中身の違う版の種類の数
    pub others: u32,
}

/// 取り込み元一つを読み直した結果
pub struct Renewed<'a> {
    pub commit: (&'a str, Time),
    pub at: Time,
    pub indexing: &'a str,
    /// 外す文書のパス
    pub removed: &'a [String],
    /// 入れるか、入れ替える文書
    pub files: &'a [File],
    pub skipped: &'a [(String, Skipped, Option<String>)],
    /// 当て終える期限
    pub until: Instant,
}

/// 探すときに、初めに読むもの
pub struct Listed {
    id: i64,
    pub collection: Ulid,
    pub path: String,
    pub title: String,
    pub summary: String,
    pub elsewhere: Option<Elsewhere>,
    pub others: u32,
}

/// [`Listed`] の、`id`、`title`、`summary` の後に読む列
const FOUND: &str = "id, title, summary, branch, tip, tip_at, others";

fn listed(row: &rusqlite::Row, collection: Ulid, path: String) -> rusqlite::Result<Listed> {
    let branch: Option<String> = row.get(3)?;
    let tip: Option<String> = row.get(4)?;
    let at: Option<i64> = row.get(5)?;
    let at = at.map(|own| Time(own.unsigned_abs()));
    let elsewhere = branch.zip(tip.zip(at));
    Ok(Listed {
        id: row.get(0)?,
        collection,
        path,
        title: row.get(1)?,
        summary: row.get(2)?,
        elsewhere: elsewhere.map(|(branch, commit)| Elsewhere { branch, commit }),
        others: row.get(6)?,
    })
}

/// 旧いIDの報告
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reported {
    pub collection: Ulid,
    pub path: String,
    /// 中身の照合値
    pub blob: String,
    /// 本線にないパスなら、読んだ枝のコミット
    pub tip: Option<String>,
}

/// 読むために開いた索引。開いた時点の中身だけを読む
pub struct Documents(Connection);

/// 登録と規則から決まる照合値。同じなら、同じコミットから同じ索引ができる
pub fn indexing(of: &Collection) -> String {
    let mut own = of.settings.indexing();
    // 読む枝が変わる
    if of.frozen {
        own += "frozen\n";
    }
    let hash = Sha256::digest(own);
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// 書くために開いた索引。捨てると、鍵を放す
pub struct Index {
    conn: Connection,
    path: PathBuf,
    until: Instant,
    /// 壊れているか、前の形だったので、消して作り直したか
    pub remade: bool,
    _lock: Lock,
}

impl Store {
    /// 鍵を取って、索引を開く。なければ作り、壊れているか、前の形なら、消して作り直す。ほかの `kbp` が
    /// 読み直していれば、待たずに `None`
    pub fn index(&self) -> Result<Option<Index>, StoreError> {
        let lock = match Lock::acquire(&self.folder.join("index.lock"), Instant::now()) {
            Err(StoreError::Busy) => return Ok(None),
            own => own?,
        };
        #[cfg(test)]
        crate::stop::at("index:locked");
        let path = self.folder.join(DB);
        let until = self.deadline();
        let hidden = self.index_is_hidden()?;
        if hidden {
            // 印を先に外すと、消す前に止まったときに、消した文字列のある索引が使われる
            settled(|| remove_database(&path)).map_err(unusable)?;
            self.shown_index()?;
        }
        let (conn, remade) = match open(&path, OpenFlags::SQLITE_OPEN_READ_WRITE, until) {
            Ok(Some(own)) => (own, false),
            Ok(None) => (create(&path, until)?, hidden),
            Err(StoreError::Damaged(_)) => (create(&path, until)?, true),
            Err(other) => return Err(other),
        };
        Ok(Some(Index {
            conn,
            path,
            until,
            remade,
            _lock: lock,
        }))
    }

    /// 消した文字列が残っているかもしれないので、使えないか。原本を読めなければ、ほかの所が知らせる
    fn index_is_hidden(&self) -> Result<bool, StoreError> {
        let own = self.read_until(self.deadline(), |tx| hides_index(tx));
        match own {
            Err(StoreError::Busy) => Err(StoreError::Busy),
            own => Ok(own.unwrap_or(false)),
        }
    }

    /// 索引を消したので、片付けの印を外す
    fn shown_index(&self) -> Result<(), StoreError> {
        let (_lock, conn) = self.hold(false)?;
        conn.execute("DELETE FROM unpacked WHERE what = 'index'", [])?;
        Ok(())
    }

    /// 索引のファイルを消す。ほかの `kbp` が読み直しているか、開いていれば、消さずに `Busy`
    pub(crate) fn remove_index(&self) -> Result<(), StoreError> {
        let _lock = Lock::acquire(&self.folder.join("index.lock"), Instant::now())?;
        remove_database(&self.folder.join(DB)).map_err(|_| StoreError::Busy)
    }

    /// 取り込み元ごとの、索引の状態。鍵を取らず、何も変えない。索引がなければ空
    pub fn indexed(&self) -> Result<BTreeMap<Ulid, Indexed>, StoreError> {
        let own = self.documents()?.map(|own| own.states()).transpose()?;
        Ok(own.unwrap_or_default())
    }

    /// 索引を、読むために開く。鍵を取らず、何も変えない。索引がなければ `None`
    pub fn documents(&self) -> Result<Option<Documents>, StoreError> {
        if self.index_is_hidden()? {
            return Err(StoreError::Index("消去の片付けが残っている".into()));
        }
        let path = self.folder.join(DB);
        let conn = open(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY,
            reading(self.deadline()),
        );
        let begun = |own: Connection| {
            told(own.execute_batch("BEGIN"))?;
            Ok(Documents(own))
        };
        left(conn.and_then(|own| own.map(begun).transpose()))
    }
}

/// 今ある索引を開く。なければ `None`。壊れているか、前の形なら `Damaged`
fn open(path: &Path, access: OpenFlags, until: Instant) -> Result<Option<Connection>, StoreError> {
    let header = read_header(path).map_err(|_| StoreError::Index("先頭を読めない".into()))?;
    if header.is_empty() {
        return Ok(None);
    }
    let number = |at: usize| {
        let own = header.get(at..at + 4)?.try_into().ok()?;
        Some(i32::from_be_bytes(own))
    };
    let ours = header.starts_with(b"SQLite format 3\0") && number(68) == Some(APPLICATION_ID);
    match number(60).filter(|_| ours) {
        Some(INDEX_VERSION) => {}
        Some(newer) if newer > INDEX_VERSION => {
            let why = "形が、この kbp より新しい。新しい kbp を使う";
            return Err(StoreError::Index(why.into()));
        }
        _ => return Err(StoreError::Damaged("索引の形が違う".into())),
    }
    let conn = connect(path, access, until).map_err(indexes)?;
    if access.contains(OpenFlags::SQLITE_OPEN_READ_ONLY) {
        told(conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true))?;
    } else {
        prepare(&conn)?;
        set_journal_mode(&conn, "wal").map_err(indexes)?;
    }
    // 作る途中で止まったものは、開くと空に戻る
    match told(conn.pragma_query_value(None, "user_version", |row| row.get(0)))? {
        INDEX_VERSION => Ok(Some(conn)),
        _ => Err(StoreError::Damaged("索引の形が違う".into())),
    }
}

/// 今あるものを消して、空の索引を作る。途中で止まれば、次に作り直す
fn create(path: &Path, until: Instant) -> Result<Connection, StoreError> {
    // 読んでいるほかのプロセスが、閉じるのを待つ
    settled(|| remove_database(path)).map_err(unusable)?;
    let access = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
    let mut conn = connect(path, access, until).map_err(indexes)?;
    prepare(&conn)?;
    let tx = told(conn.transaction())?;
    told((|| {
        tx.pragma_update(None, "application_id", APPLICATION_ID)?;
        tx.pragma_update(None, "user_version", INDEX_VERSION)?;
        tx.execute_batch(TABLES)
    })())?;
    #[cfg(test)]
    crate::stop::at("index:made");
    told(tx.commit())?;
    set_journal_mode(&conn, "wal").map_err(indexes)?;
    Ok(conn)
}

fn prepare(conn: &Connection) -> Result<(), StoreError> {
    configure(conn).map_err(indexes)?;
    // 作り直せる写しなので、停電で最後の確定を失ってもよい。WALなら、壊れはしない
    told(conn.pragma_update(None, "synchronous", 1))
}

fn unusable(error: io::Error) -> StoreError {
    StoreError::Index(format!("OS: {}", error.kind()))
}

/// 原本の失敗と取り違えないようにする。消してよいのは、壊れていると分かるときだけ
fn indexes(error: StoreError) -> StoreError {
    match error {
        StoreError::Unavailable(why) => StoreError::Index(why),
        other => other,
    }
}

fn told<T>(done: rusqlite::Result<T>) -> Result<T, StoreError> {
    done.map_err(|error| match error.sqlite_error_code() {
        // 読み書きの失敗は、中身の誤りとは限らない
        Some(ErrorCode::SystemIoFailure) => StoreError::Index("読み書きできない".into()),
        _ => indexes(error.into()),
    })
}

/// 読むだけの操作では、索引が壊れていても直さない。原本が壊れたとは示さない
fn left<T>(own: Result<T, StoreError>) -> Result<T, StoreError> {
    own.map_err(|error| match error {
        StoreError::Damaged(why) => StoreError::Index(why),
        other => other,
    })
}

impl Documents {
    pub fn states(&self) -> Result<BTreeMap<Ulid, Indexed>, StoreError> {
        left(told(states(&self.0)))
    }

    /// 文書の中身の照合値。索引になければ `None`
    pub fn blob(&self, of: Ulid, path: &str) -> Result<Option<String>, StoreError> {
        let sql = "SELECT blob FROM documents WHERE collection = ?1 AND path = ?2";
        let row = self
            .0
            .query_row(sql, [&*of.to_string(), path], |row| row.get(0));
        left(told(row.optional()))
    }

    /// 一つの文書。索引になければ `None`
    pub fn file(&self, of: Ulid, path: &str) -> Result<Option<Listed>, StoreError> {
        let sql = format!("SELECT {FOUND} FROM documents WHERE collection = ?1 AND path = ?2");
        let row = self.0.query_row(&sql, [&*of.to_string(), path], |row| {
            listed(row, of, path.into())
        });
        left(told(row.optional()))
    }

    pub fn listed(&self) -> Result<Vec<Listed>, StoreError> {
        left(told((|| {
            let sql = format!("SELECT {FOUND}, collection, path FROM documents ORDER BY id");
            let mut found = self.0.prepare(&sql)?;
            let all = found.query_map([], |row| {
                let collection = named(row.get::<_, String>(7)?, Ulid::parse)?;
                listed(row, collection, row.get(8)?)
            })?;
            all.collect()
        })()))
    }

    /// `all` のそれぞれに当たった語。`all` の並びは [`Self::listed`] のもので、間を省いてもよい
    pub fn search(&self, all: &[&Listed], query: &Query) -> Result<Vec<Found>, StoreError> {
        left(told(self.found(all, query)))
    }

    fn found(&self, all: &[&Listed], query: &Query) -> rusqlite::Result<Vec<Found>> {
        let mut found = Vec::new();
        for own in all {
            let title = query.within(&even(&own.title), Kinds::default());
            found.push(Found {
                title,
                heads: Kinds::default(),
                all: title,
            });
        }
        // 本文のある表は大きいので、節の番号だけを、先に読む
        let mut sections = self.0.prepare("SELECT id, document FROM sections")?;
        let mut rows = sections.query([])?;
        let mut of = Vec::new();
        while let Some(row) = rows.next()? {
            let document: i64 = row.get(1)?;
            if let Ok(at) = all.binary_search_by_key(&document, |own| own.id) {
                of.push((row.get::<_, i64>(0)?, at));
            }
        }
        of.sort_unstable();
        let mut of = of.into_iter().peekable();
        let mut evened = self
            .0
            .prepare("SELECT section, body FROM evened ORDER BY section")?;
        let mut rows = evened.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            while of.next_if(|own| own.0 < id).is_some() {}
            if let Some((_, at)) = of.next_if(|own| own.0 == id) {
                let own = &mut found[at];
                if !query.is_whole(own.all) {
                    own.all = query.within(row.get_ref(1)?.as_str()?, own.all);
                }
            }
        }
        let sql = "SELECT heading FROM sections WHERE document = ?1 AND heading IS NOT NULL";
        let mut headings = self.0.prepare(sql)?;
        for (own, found) in all.iter().zip(&mut found) {
            // 題で決まるか、当たらなければ、見出しは要らない
            if query.is_whole(found.title) || !query.fits(found.all) {
                continue;
            }
            let mut rows = headings.query([own.id])?;
            while let Some(row) = rows.next()? {
                let heading: String = row.get(0)?;
                found.heads = query.within(&even(&heading), found.heads);
            }
        }
        Ok(found)
    }

    /// 旧いID `key` の報告のすべて。今の登録で送れるかは、呼ぶ側が決める
    pub fn reports(&self, key: &str) -> Result<Vec<Reported>, StoreError> {
        left(told((|| {
            let sql = "SELECT collection, path, blob, tip FROM report_ids
                       JOIN documents ON id = document WHERE key = ?1";
            let mut found = self.0.prepare(sql)?;
            let all = found.query_map([key], |row| {
                Ok(Reported {
                    collection: named(row.get::<_, String>(0)?, Ulid::parse)?,
                    path: row.get(1)?,
                    blob: row.get(2)?,
                    tip: row.get(3)?,
                })
            })?;
            all.collect()
        })()))
    }

    /// 文書の節のすべて
    pub fn parts(&self, own: &Listed) -> Result<Vec<Part>, StoreError> {
        left(told((|| {
            let sql = "SELECT depth, heading, first, last, body FROM sections
                       WHERE document = ?1 ORDER BY n";
            let mut found = self.0.prepare_cached(sql)?;
            let all = found.query_map([own.id], |row| {
                let depth: Option<usize> = row.get(0)?;
                Ok(Part {
                    heading: depth.zip(row.get(1)?),
                    lines: (row.get(2)?, row.get(3)?),
                    text: row.get(4)?,
                })
            })?;
            all.collect()
        })()))
    }
}

impl Index {
    /// 読む間に壊れていると分かった索引を、消して作り直す。鍵は持ったままにする
    pub fn remake(self) -> Result<Self, StoreError> {
        let Self {
            conn,
            path,
            until,
            _lock,
            ..
        } = self;
        // 壊れたものは、閉じられなくても消す
        drop(conn);
        Ok(Self {
            conn: create(&path, until)?,
            path,
            until,
            remade: true,
            _lock,
        })
    }

    /// `all` にない取り込み元の行を消す
    pub fn keep(&mut self, all: &BTreeSet<Ulid>) -> Result<(), StoreError> {
        let known = told(states(&self.conn))?;
        let gone = known.keys().filter(|own| !all.contains(own));
        let gone: Vec<String> = gone.map(Ulid::to_string).collect();
        if gone.is_empty() {
            return Ok(());
        }
        self.write(|tx| {
            for own in &gone {
                for table in ["documents", "skipped", "index_state"] {
                    tx.execute(&format!("DELETE FROM {table} WHERE collection = ?1"), [own])?;
                }
            }
            Ok(())
        })
    }

    pub fn states(&self) -> Result<BTreeMap<Ulid, Indexed>, StoreError> {
        told(states(&self.conn))
    }

    /// 今ある文書
    pub fn files(&self, collection: Ulid) -> Result<Files, StoreError> {
        told((|| {
            let sql = "SELECT path, blob, class FROM documents WHERE collection = ?1";
            let mut found = self.conn.prepare(sql)?;
            let all = found.query_map([collection.to_string()], |row| {
                let class = named(row.get::<_, String>(2)?, Class::from_name)?;
                Ok((row.get(0)?, (row.get(1)?, class)))
            })?;
            all.collect()
        })())
    }

    /// 本線のほかの枝から読んだ文書の、パスとコミット
    pub fn tips(&self, collection: Ulid) -> Result<BTreeMap<String, String>, StoreError> {
        told((|| {
            let sql = "SELECT path, tip FROM documents WHERE collection = ?1 AND tip IS NOT NULL";
            let mut found = self.conn.prepare(sql)?;
            let all = found.query_map([collection.to_string()], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?;
            all.collect()
        })())
    }

    /// 一つの取り込み元の読み直しを、全部当てるか、何も当てない。期限までに終わらなければ、当てずに偽を返す
    pub fn renew(&mut self, collection: Ulid, own: &Renewed) -> Result<bool, StoreError> {
        let id = collection.to_string();
        let (at, commit_at) = (millis(own.at)?, millis(own.commit.1)?);
        let mut late = false;
        let done = self.write(|tx| {
            let paths = own.files.iter().map(|own| &own.path);
            for path in own.removed.iter().chain(paths) {
                let sql = "DELETE FROM documents WHERE collection = ?1 AND path = ?2";
                tx.prepare_cached(sql)?.execute((&id, path))?;
            }
            for file in own.files {
                late = !put(tx, &id, file, own.until)?;
                if late {
                    return Err(rusqlite::Error::QueryReturnedNoRows);
                }
            }
            tx.execute("DELETE FROM skipped WHERE collection = ?1", [&id])?;
            for (path, why, tip) in own.skipped {
                let sql = "INSERT INTO skipped(collection, path, why, tip) VALUES (?1, ?2, ?3, ?4)";
                tx.prepare_cached(sql)?
                    .execute((&id, path, why.name(), tip))?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO index_state(collection, commit_id, commit_at, read_at,
                                                    indexing, checked_at, unread)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?4, NULL)",
                (&id, own.commit.0, commit_at, at, own.indexing),
            )?;
            Ok(())
        });
        if late { Ok(false) } else { done.map(|()| true) }
    }

    /// 変わっていないか、読めないと確かめたことだけを書く。文書には触れない（KBP-17）。`unread_named` は、名前を
    /// 添えた訳
    pub fn checked(
        &mut self,
        collection: Ulid,
        at: Time,
        unread: Option<&str>,
        unread_named: Option<&str>,
    ) -> Result<(), StoreError> {
        let at = millis(at)?;
        self.write(|tx| {
            tx.execute(
                "INSERT INTO index_state(collection, checked_at, unread, unread_named)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT DO UPDATE SET checked_at = ?2, unread = ?3, unread_named = ?4,
                                           read_at = iif(?3 IS NULL, ?2, read_at)",
                (collection.to_string(), at, unread, unread_named),
            )?;
            Ok(())
        })
    }

    fn write(
        &mut self,
        work: impl FnOnce(&Transaction) -> rusqlite::Result<()>,
    ) -> Result<(), StoreError> {
        let begun = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate);
        let tx = told(begun)?;
        #[cfg(test)]
        crate::stop::at("index:begun");
        told(work(&tx))?;
        #[cfg(test)]
        crate::stop::at("index:applied");
        told(tx.commit())?;
        #[cfg(test)]
        crate::stop::at("index:committed");
        Ok(())
    }
}

/// 文書を、節に分けて入れる。節の多い文書もあるので、期限は、節ごとに見る。過ぎれば、途中でやめて偽を返す
fn put(tx: &Transaction, collection: &str, file: &File, until: Instant) -> rusqlite::Result<bool> {
    if Instant::now() >= until {
        return Ok(false);
    }
    let own = Document::parse(&file.text);
    let name = file.path.rsplit('/').next();
    tx.prepare_cached(
        "INSERT INTO documents(collection, path, blob, class, title, summary, size,
                               branch, tip, tip_at, others)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
    )?
    .execute(params![
        collection,
        file.path,
        file.blob,
        file.class.name(),
        own.title.as_deref().or(name),
        own.summary,
        file.text.len(),
        file.elsewhere.as_ref().map(|own| &own.branch),
        file.elsewhere.as_ref().map(|own| &own.commit.0),
        // 日時は、呼ぶ側が扱える範囲のものだけを渡す
        file.elsewhere
            .as_ref()
            .map(|own| own.commit.1.0.cast_signed()),
        file.others,
    ])?;
    let document = tx.last_insert_rowid();
    if file.class == Class::Report {
        for key in report_ids(&file.path, &file.text) {
            tx.prepare_cached("INSERT INTO report_ids(document, key) VALUES (?1, ?2)")?
                .execute((document, key))?;
        }
    }
    for (n, section) in own.sections.iter().enumerate() {
        if Instant::now() >= until {
            return Ok(false);
        }
        let body = &file.text[section.own.bytes.clone()];
        tx.prepare_cached(
            "INSERT INTO sections(document, n, depth, heading, first, last, body)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?
        .execute(params![
            document,
            n + 1,
            section.heading.map(|own| own.depth),
            section.heading.map(|own| own.text),
            section.own.lines.0,
            section.own.lines.1,
            body,
        ])?;
        tx.prepare_cached("INSERT INTO evened(section, body) VALUES (?1, ?2)")?
            .execute((tx.last_insert_rowid(), evened(body)))?;
    }
    Ok(true)
}

fn states(conn: &Connection) -> rusqlite::Result<BTreeMap<Ulid, Indexed>> {
    let mut all = BTreeMap::new();
    let mut found = conn.prepare(
        "SELECT collection, commit_id, commit_at, read_at, checked_at, indexing, unread,
                unread_named
         FROM index_state",
    )?;
    let mut rows = found.query([])?;
    let time = |own: Option<i64>| own.map(|own| Time(own.unsigned_abs()));
    while let Some(row) = rows.next()? {
        let commit: Option<String> = row.get(1)?;
        let own = Indexed {
            commit: commit.zip(time(row.get(2)?)),
            read_at: time(row.get(3)?),
            checked_at: Time(row.get::<_, i64>(4)?.unsigned_abs()),
            indexing: row.get(5)?,
            unread: row.get(6)?,
            unread_named: row.get(7)?,
            skipped: Vec::new(),
        };
        all.insert(named(row.get::<_, String>(0)?, Ulid::parse)?, own);
    }
    let sql = "SELECT collection, path, why, tip FROM skipped ORDER BY path, why";
    let mut found = conn.prepare(sql)?;
    let mut rows = found.query([])?;
    while let Some(row) = rows.next()? {
        let own: Option<&mut Indexed> = all.get_mut(&named(row.get(0)?, Ulid::parse)?);
        if let Some(own) = own {
            let why = named(row.get::<_, String>(2)?, Skipped::from_name)?;
            own.skipped.push((row.get(1)?, why, row.get(3)?));
        }
    }
    Ok(all)
}

/// 決まった形で書いた値。読めなければ、索引が壊れている
fn named<T>(own: String, read: impl FnOnce(&str) -> Option<T>) -> rusqlite::Result<T> {
    let corrupt = rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT);
    read(&own).ok_or(rusqlite::Error::SqliteFailure(corrupt, None))
}
