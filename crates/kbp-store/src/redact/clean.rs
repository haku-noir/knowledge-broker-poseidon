//! 控え、索引、空き領域、WALの片付けと、残りの確かめ。

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::Path;
use std::time::{Duration, Instant, UNIX_EPOCH};

use kbp_rules::archive::{MANIFEST, safe_path};
use kbp_rules::ids::Ulid;
use kbp_rules::redact::{Words, whole};
use kbp_rules::restore::Copied;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};

use super::copies;
use super::{Outside, OutsideKind, Task, add_tasks, erase};
use crate::after::{AFTER, Line, is_line};
use crate::backup::{UNFINISHED, backup_files, problems};
use crate::change::{gather, id};
use crate::config::sync_folder;
use crate::error::is_damage;
use crate::restore::copy;
use crate::store::{
    Store, configure, connect, hashed_id, remove_database, remove_unfinished, set_journal_mode,
};
use crate::{ChangeError, StoreError};

const DB: &str = "kbp.sqlite3";
const WAL: &str = "kbp.sqlite3-wal";
const INDEX: &str = "index.sqlite3";
pub(super) const ERASING: &str = "SELECT text, erasures, body FROM erasing";

pub(super) fn begin(tx: &Transaction) -> Result<(), StoreError> {
    pack(tx)?;
    let sql = "INSERT OR IGNORE INTO unpacked(what) VALUES ('index')";
    tx.execute(sql, [])?;
    Ok(())
}

/// 索引に入らない文章だけを消したとき。索引は、そのまま使える
pub(super) fn pack(tx: &Transaction) -> Result<(), StoreError> {
    let sql = "INSERT OR IGNORE INTO unpacked(what) VALUES ('db')";
    tx.execute(sql, [])?;
    Ok(())
}

pub(crate) fn is_left(conn: &Connection) -> Result<bool, StoreError> {
    let sql = "SELECT text FROM erasing UNION ALL SELECT file FROM copying
               UNION ALL SELECT what FROM unpacked";
    Ok(conn.prepare_cached(sql)?.exists([])?)
}

/// 消去の後、まだ索引のファイルを消していないか。残っている間は、だれも索引を読まない
pub(crate) fn hides_index(conn: &Connection) -> Result<bool, StoreError> {
    let sql = "SELECT 1 FROM unpacked WHERE what = 'index'";
    Ok(conn.prepare_cached(sql)?.exists([])?)
}

/// 控えの中で直す文章。`sql` の列は、ID、何回目の消去か、消した後の本文
pub(super) fn tasks(conn: &Connection, sql: &str) -> Result<Vec<Task>, StoreError> {
    gather(conn, sql, [], |row| {
        Ok(Task {
            text: id(row, 0)?,
            erasures: row.get(1)?,
            body: row.get(2)?,
        })
    })
}

/// WALの中身をDBに移し、空にする。ほかの接続が読んでいて、できなければ偽
fn truncate(conn: &Connection) -> bool {
    let busy = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
        row.get::<_, i64>(0)
    });
    busy == Ok(0)
}

impl Store {
    /// 前の消去の片付けが残っていれば、続きを行う。済まなくても、今の操作は止めない。`wait` は、ほかの接続を
    /// 待つ上限
    pub(crate) fn keep_going(
        &self,
        conn: &mut Connection,
        wait: Duration,
    ) -> Result<(), StoreError> {
        if is_left(conn)? {
            let index = hides_index(conn)?;
            let _ = self.clean_up(conn, wait, index);
        }
        Ok(())
    }

    /// 控え、索引、DBの空き領域、WALに残ったものを消し、まだ残っている場所を返す。見るのは表だけ。索引は、`index` のときだけ
    pub(super) fn clean_up(
        &self,
        conn: &mut Connection,
        wait: Duration,
        index: bool,
    ) -> Result<Vec<String>, StoreError> {
        let mut left = Vec::new();
        let (tasks, copied) = (tasks(conn, ERASING)?, copies::tasks(conn)?);
        // 控えの台帳より先に、ファイルを直す
        if copies::waits(conn)? {
            match self.finish_copies(conn) {
                Ok(()) => {
                    let sql = "DELETE FROM unpacked WHERE what = 'archive'";
                    conn.execute(sql, [])?;
                }
                Err(_) => left.push("archive".into()),
            }
            #[cfg(test)]
            crate::stop::at("redact:copies");
        }
        let known = left.len();
        if self.backups.is_dir() {
            remove_unfinished(&self.backups, UNFINISHED)?;
        }
        if !(tasks.is_empty() && copied.is_empty()) {
            for path in backup_files(&self.backups, "")? {
                if self.fix_backup(&path, &tasks, &copied).is_err() {
                    left.push(self.named(&path));
                }
                #[cfg(test)]
                crate::stop::at("redact:backup");
            }
            if left.len() == known {
                conn.execute_batch("DELETE FROM erasing; DELETE FROM copying")?;
            }
        }
        if index {
            match self.remove_index() {
                Ok(()) => {
                    let sql = "DELETE FROM unpacked WHERE what = 'index'";
                    conn.execute(sql, [])?;
                }
                Err(_) => left.push(INDEX.into()),
            }
        }
        #[cfg(test)]
        crate::stop::at("redact:index");
        // 書き換えた後のページの隙間に、前の写しが残ることがあるので、詰め直す
        conn.busy_timeout(wait)?;
        let mut packed = conn.execute_batch("VACUUM").is_ok();
        #[cfg(test)]
        crate::stop::at("redact:packed");
        packed = truncate(conn) && packed;
        #[cfg(test)]
        crate::stop::at("redact:truncated");
        conn.busy_timeout(self.wait)?;
        match packed {
            true => _ = conn.execute("DELETE FROM unpacked WHERE what = 'db'", [])?,
            false => left.push(WAL.into()),
        }
        Ok(left)
    }

    /// 控えの写しの中で書き換え、詰め直し、開けることを確かめて入れ替える。直す所がないか、中が壊れていれば、
    /// 触れない。壊れた控えは、[`Store::left_outside`] が示す
    fn fix_backup(&self, path: &Path, tasks: &[Task], copied: &[Copied]) -> Result<(), StoreError> {
        let (from, own) = match self.open_backup(path) {
            Ok(own) => own,
            Err(error) if is_damage(&error) => return Ok(()),
            Err(error) => return Err(error),
        };
        let mut due = Vec::new();
        {
            let sql = "SELECT body FROM texts WHERE id = ?1 AND erasures < ?2";
            let mut found = from.prepare(sql)?;
            for own in tasks {
                let mut rows = found.query((own.text.to_string(), own.erasures))?;
                if let Some(row) = rows.next()? {
                    let body = match &own.body {
                        Some(body) => body.clone(),
                        None => whole(&row.get::<_, String>(0)?),
                    };
                    due.push((own, body));
                }
            }
        }
        let rows = copies::rows(&from)?;
        let copied = copied.iter().filter(|to| {
            let mut rows = rows.iter().filter(|own| own.file == to.file);
            rows.any(|own| own.erasures < to.erasures.into())
        });
        let copied: Vec<Copied> = copied.cloned().collect();
        if due.is_empty() && copied.is_empty() {
            return Ok(());
        }
        if !problems(&from, &own)?.is_empty() {
            return Ok(());
        }
        let new = hashed_id(own.at, &format!("erasing {}", own.id));
        let new = self.backups.join(format!("{UNFINISHED}{new}"));
        let made = (|| {
            remove_database(&new)?;
            File::create_new(&new)?;
            let mut conn = connect(
                &new,
                OpenFlags::SQLITE_OPEN_READ_WRITE,
                Instant::now() + self.wait,
            )?;
            // 落ちたら捨てるファイルなので、復旧用のジャーナルは要らない
            set_journal_mode(&conn, "memory")?;
            copy(&from, &mut conn, "redact:copying")?;
            configure(&conn)?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for (own, body) in &due {
                erase(&tx, own.text, body, own.erasures)?;
                // 控えを作った後に消したと、記録がなくても分かるようにする
                let (text, erasures) = (own.text, own.erasures);
                add_tasks(
                    &tx,
                    &[Task {
                        text,
                        erasures,
                        body: None,
                    }],
                )?;
            }
            for own in &copied {
                copies::fix(&tx, own)?;
            }
            copies::add_tasks(&tx, &copied)?;
            tx.commit()?;
            conn.execute_batch("VACUUM")?;
            set_journal_mode(&conn, "delete")?;
            conn.close().map_err(|(_, error)| error)?;
            File::options().write(true).open(&new)?.sync_all()?;
            #[cfg(test)]
            crate::stop::at("redact:rewritten");
            let (conn, own) = self.open_backup(&new)?;
            match problems(&conn, &own)?.is_empty() {
                true => Ok(()),
                false => Err(StoreError::Internal("直した控えが壊れている".into())),
            }
        })();
        // 開いたままだと、入れ替えられない
        drop(from);
        let done = made.and_then(|()| Ok(fs::rename(&new, path)?));
        if done.is_err() {
            let _ = remove_database(&new);
        }
        done?;
        sync_folder(&self.backups)?;
        Ok(())
    }

    /// データの領域のフォルダから見た名前
    fn named(&self, path: &Path) -> String {
        let own = path.strip_prefix(&self.folder).unwrap_or(path);
        own.to_string_lossy().replace('\\', "/")
    }

    /// ほかの場所に書いた控えと書き出し、壊れていて直せないもの
    pub(super) fn left_outside(
        &self,
        conn: &Connection,
        lines: &[Line],
    ) -> Result<Vec<Outside>, StoreError> {
        let sql = "SELECT kind, place, name, at FROM copies ORDER BY at, op_id";
        let mut all: Vec<Outside> = gather(conn, sql, [], |row| {
            let (kind, name): (String, String) = (row.get(0)?, row.get(2)?);
            let (kind, name) = match &*kind {
                "backup" => (OutsideKind::BackupCopy, name + ".sqlite3"),
                _ => (OutsideKind::Export, name),
            };
            let place = Path::new(&row.get::<_, String>(1)?).join(name);
            Ok(Outside {
                kind,
                place: place.to_string_lossy().into_owned(),
                at: row.get::<_, i64>(3)?.try_into().ok(),
            })
        })?;
        // 今のDBか記録では消したのに、直っていない控えは、壊れている
        let sql = "SELECT id, erasures FROM texts WHERE erasures > 0";
        let mut erased: BTreeMap<Ulid, i64> =
            gather(conn, sql, [], |row| Ok((id(row, 0)?, row.get(1)?)))?;
        for (id, own) in lines.iter().flat_map(|own| &own.redacted) {
            let known = erased.entry(*id).or_default();
            *known = own.erasures.max(u32::try_from(*known).unwrap_or(0)).into();
        }
        for path in backup_files(&self.backups, "")? {
            if self.is_broken(&path, &erased)? {
                all.push(self.outside_file(OutsideKind::Broken, &path));
            }
        }
        for own in entries(&self.backups)? {
            let name = own.file_name().map(|own| own.to_string_lossy());
            if own.is_dir() && name.is_some_and(|own| own.starts_with("broken-")) {
                all.push(self.outside_file(OutsideKind::Broken, &own));
            }
        }
        Ok(all)
    }

    fn outside_file(&self, kind: OutsideKind, path: &Path) -> Outside {
        let at = fs::metadata(path).and_then(|own| own.modified()).ok();
        let at = at.and_then(|own| own.duration_since(UNIX_EPOCH).ok());
        Outside {
            kind,
            place: self.named(path),
            at: at.and_then(|own| own.as_millis().try_into().ok()),
        }
    }

    fn is_broken(&self, path: &Path, erased: &BTreeMap<Ulid, i64>) -> Result<bool, StoreError> {
        let (conn, own) = match self.open_backup(path) {
            Ok(own) => own,
            Err(error) => return Ok(is_damage(&error)),
        };
        let mut found = conn.prepare("SELECT erasures FROM texts WHERE id = ?1")?;
        let mut behind = false;
        for (id, to) in erased {
            let mut rows = found.query([id.to_string()])?;
            behind |= match rows.next()? {
                Some(row) => row.get::<_, i64>(0)? < *to,
                None => false,
            };
        }
        Ok(behind && !problems(&conn, &own)?.is_empty())
    }

    /// 領域のすべてのファイルを調べ、まだ残っている場所と、人が置いたファイルで当たったものを返す
    pub(super) fn remains(
        &self,
        conn: &Connection,
        words: &Words,
    ) -> Result<(Vec<String>, Vec<Outside>), ChangeError> {
        let (mut left, mut foreign) = (Vec::new(), Vec::new());
        let ours = backup_files(&self.backups, "")?;
        let mut folders = vec![self.folder.clone()];
        while let Some(folder) = folders.pop() {
            for path in entries(&folder)? {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if path.is_dir() {
                    // 移したDBは、いつも `outside` に出す
                    if !name.starts_with("broken-") {
                        folders.push(path);
                    }
                    continue;
                }
                // 索引は消してある。作り直したものには、今のGitにあるものだけが入る
                if name.starts_with(INDEX) || name == "kbp.sqlite3-shm" || name.ends_with("lock") {
                    continue;
                }
                // もう消し終えているので、読めなくても断らず、残りとして示す
                let bytes = match fs::read(&path) {
                    Err(error) if error.kind() == ErrorKind::NotFound => continue,
                    Err(_) => {
                        left.push(self.named(&path));
                        continue;
                    }
                    Ok(own) => own,
                };
                if let Some(there) = self.remains_in_copy(&path, &bytes, words) {
                    if there {
                        left.push(self.named(&path));
                    }
                    continue;
                }
                if !words.is_in_bytes(&bytes) {
                    continue;
                }
                let there = match ours.contains(&path) {
                    true => match self.open_backup(&path) {
                        Ok((conn, own)) if problems(&conn, &own)?.is_empty() => {
                            !is_fixed(&conn, words)?
                        }
                        Ok(_) => {
                            foreign.push(self.outside_file(OutsideKind::Broken, &path));
                            false
                        }
                        // 開けない控えは、もう `outside` に出してある
                        Err(error) if is_damage(&error) => false,
                        Err(_) => true,
                    },
                    false if name == DB || name == WAL => !is_fixed(conn, words)?,
                    false if name.starts_with(AFTER) => {
                        let mut lines = bytes.split_inclusive(|own| *own == b'\n');
                        lines.any(|own| !is_line(own) && words.is_in_bytes(own))
                    }
                    false => {
                        foreign.push(self.outside_file(OutsideKind::BackupCopy, &path));
                        false
                    }
                };
                if there {
                    left.push(self.named(&path));
                }
            }
        }
        for own in &mut foreign {
            own.place = words.erase(&own.place).0;
        }
        Ok((left, foreign))
    }
}

impl Store {
    /// 写しか、書いてある途中のものなら、消せる所に残っているか。番号や日時だけに当たるものは、残りとは数えない
    fn remains_in_copy(&self, path: &Path, bytes: &[u8], words: &Words) -> Option<bool> {
        for root in self.copy_roots() {
            if path.starts_with(&root.fresh) || path.starts_with(&root.staging) {
                return Some(words.is_in_bytes(bytes));
            }
            let Ok(name) = path.strip_prefix(&root.path) else {
                continue;
            };
            let name = name.to_string_lossy().replace('\\', "/");
            if name == MANIFEST {
                return Some(copies::in_manifest(bytes, words).0);
            }
            return safe_path(&name).then(|| copies::is_left(bytes, words));
        }
        None
    }
}

/// フォルダの中のもの。フォルダがなければ空
pub(super) fn entries(folder: &Path) -> Result<Vec<std::path::PathBuf>, StoreError> {
    match fs::read_dir(folder) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        own => Ok(own?
            .map(|own| own.map(|own| own.path()))
            .collect::<Result<_, _>>()?),
    }
}

/// ファイルにあるのが、文章でない列か、表の形の中の文字だけか
fn is_fixed(conn: &Connection, words: &Words) -> Result<bool, StoreError> {
    let sql = "SELECT own.name, part.name FROM sqlite_schema AS own
               JOIN pragma_table_info(own.name) AS part WHERE own.type = 'table'";
    let mut all: Vec<(String, String)> =
        gather(conn, sql, [], |row| Ok((row.get(0)?, row.get(1)?)))?;
    all.push(("sqlite_schema".into(), "sql".into()));
    // 写しの場所、旧い参照、ファイルの名前は、文章として持つが、消せない
    let fixed = "SELECT place FROM source_versions WHERE class = 'archive'
                 UNION SELECT old FROM source_versions WHERE class = 'archive'
                 UNION SELECT f.name FROM source_files AS f JOIN source_versions AS v
                   ON (v.id, v.version) = (f.id, f.version) WHERE class = 'archive'";
    // 文章の列を先に見る
    let texts = |own: &(String, String)| ["texts", "erasing"].contains(&&*own.0) && own.1 == "body";
    all.sort_by_key(|own| !texts(own));
    for (table, column) in all {
        let mut sql = format!("SELECT \"{column}\" FROM \"{table}\"");
        if (&*table, &*column) == ("texts", "body") {
            sql += &format!(" WHERE id NOT IN ({fixed})");
        }
        let mut found = conn.prepare(&sql)?;
        let mut rows = found.query([])?;
        while let Some(row) = rows.next()? {
            let has = match row.get_ref(0)? {
                ValueRef::Text(own) => words.is_in_bytes(own),
                ValueRef::Integer(own) => words.is_in(&own.to_string()),
                _ => false,
            };
            if has {
                return Ok(!texts(&(table, column)));
            }
        }
    }
    let sql = format!("SELECT body FROM texts WHERE id IN ({fixed})");
    let all: Vec<String> = gather(conn, &sql, [], |row| Ok(row.get(0)?))?;
    Ok(all.iter().any(|own| words.is_in(own)))
}
