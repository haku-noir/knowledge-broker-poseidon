//! 控えを作る、並べる、確かめる、古いものを消す、ほかの場所へ写す（docs/detail.md 9章）。
//!
//! 控えの情報は、控えのファイルの中に持つ。原本が壊れていても、並べられる。

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use kbp_rules::actors::By;
use kbp_rules::backup::{Local, Made, Maker, expired, maker};
use kbp_rules::change::Request;
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::reason::Reason;
use rusqlite::backup::{Backup as Copying, StepResult};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::json;

use crate::after::After;
use crate::change::{
    Key, apply, broken, by_kind, id, id_or_none, millis, read_actors, read_by, seen, write,
};
use crate::changes::{position, unsigned};
use crate::config::sync_folder;
use crate::store::{
    Store, check_form, check_mark, configure, connect, exists, hashed_id, read_header,
    remove_unfinished, set_journal_mode, unavailable,
};
use crate::{ChangeError, Note, Position, SCHEMA_VERSION, StoreError, Warning};

/// 作っている途中の控えの名前の、IDの前の部分。控えには見えない名前にする
const UNFINISHED: &str = "kbp-backup.new-";

/// 控え一つ
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    pub id: Ulid,
    /// 作った操作。自動なら、すぐ後に行った変更
    pub op: Ulid,
    pub at: Time,
    pub local: Local,
    /// 自動で作ったものなら `None`
    pub by: Option<By>,
    pub maker: Maker,
    pub path: PathBuf,
    pub schema: u32,
    pub position: Position,
    /// KBPのものの数。版は分けて数えない
    pub objects: u64,
    /// 控えの後の記録の、そのときの最後の行。この行がある記録の、後の行を、戻すときに当てる。
    /// 記録を使えないときに作ったものなら `None`
    pub note: Option<Note>,
}

/// 控えの壊れ方
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// SQLiteの検査で、壊れていると分かった
    Damaged,
    /// ないものを指している行がある
    Links,
    /// KBPのものの数が、作ったときと違う
    Count,
}

/// 作った控えと、知らせること
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackedUp {
    pub backup: Backup,
    pub warnings: Vec<Warning>,
}

/// これから作る控え
struct Making<'a> {
    op: Ulid,
    at: Time,
    by: Option<By>,
    maker: Maker,
    note: Option<Note>,
    folder: &'a Path,
    /// 一緒に写す、控えの後の記録
    record: Option<Vec<u8>>,
}

impl Store {
    /// 控えの一覧。古い順。鍵は取らない。開けないファイルと、KBPの控えではないファイルは出さない
    pub fn backups(&self) -> Result<Vec<Backup>, StoreError> {
        match exists(&self.folder)? {
            true => Ok(self.backups_in(&self.backups)?),
            false => Err(StoreError::Missing),
        }
    }

    pub(crate) fn backups_in(&self, folder: &Path) -> io::Result<Vec<Backup>> {
        let mut all = Vec::new();
        for path in backup_files(folder, "")? {
            all.extend(self.read_backup(&path, |_, _| Ok(())).map(|(own, ())| own));
        }
        all.sort_by_key(|own| (own.at, own.id));
        Ok(all)
    }

    /// 控えが壊れていないかを確かめる。鍵は取らない
    pub fn verify(&self, id: Ulid) -> Result<(Backup, Vec<Problem>), ChangeError> {
        let found = self.backups()?.into_iter().find(|own| own.id == id);
        let found = found.ok_or(Reason::BackupNotFound)?;
        Ok(self.read_backup(&found.path, problems)?)
    }

    #[cfg(test)]
    pub(crate) fn problems_of(&self, path: &Path) -> Result<Vec<Problem>, StoreError> {
        Ok(self.read_backup(path, problems)?.1)
    }

    /// 控えを作る。`to` は、写す先の、今あるフォルダの絶対パス。人だけが渡せる（KBP-37）。
    ///
    /// 控えの場所に作るときは、原本に操作を残さず、再送は、控えの中の操作IDで見分ける。写すときは、
    /// 操作と場所を、写す前に残す。写せなくても場所は残る
    pub fn back_up(&self, request: &Request, to: Option<&Path>) -> Result<BackedUp, ChangeError> {
        let named = request.given.named()?;
        let (_lock, mut conn) = self.hold()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut actors = read_actors(&tx)?;
        let caller = actors.caller(named, request.checked)?;
        let maker = maker(&caller, to.is_some())?;
        let place = to.map(|to| self.outside(to)).transpose()?;
        let input = json!({"to": place});
        let key = Key::new(request, &caller.named, Some(caller.by), &input);
        let again = seen(&tx, request.op, &key)?.is_some();
        let folder = to.unwrap_or(&self.backups);
        let made = self.backups_in(folder)?;
        let made = made.into_iter().find(|own| own.op == request.op);
        if made.as_ref().is_some_and(|own| own.by != Some(caller.by)) {
            return Err(Reason::OpMismatch.into());
        }
        let mut warnings = Vec::new();
        if let Some(backup) = made {
            return Ok(BackedUp { backup, warnings });
        }
        // 始めてよいかは、写さないときも確かめる
        let begun = match again {
            true => None,
            false => Some(actors.begin(&caller, request)?),
        };
        drop(tx);
        let mut after = After::ready(&mut conn, self, request.op, request.at, true)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let (Some(place), Some(outcome)) = (&place, begun) {
            apply(&tx, request, &key, caller.by, outcome, None)?;
            let sql = "INSERT INTO copies(op_id, kind, place) VALUES (?1, 'backup', ?2)";
            write(&tx, sql, (request.op.to_string(), place))?;
        }
        after.settle(&tx, None)?;
        warnings.append(&mut after.warnings);
        let making = Making {
            op: request.op,
            at: request.at,
            by: Some(caller.by),
            maker,
            note: after.note(),
            folder,
            record: to.and_then(|_| after.copied()),
        };
        tx.commit()?;
        #[cfg(test)]
        crate::stop::at("backup:noted");
        let backup = self.make(&making)?;
        if to.is_none() {
            self.remove_expired(&backup);
        }
        Ok(BackedUp { backup, warnings })
    }

    /// 写す先を確かめ、`copies` に残す文字にする
    fn outside(&self, to: &Path) -> Result<String, ChangeError> {
        let ours = fs::canonicalize(&self.folder)?;
        let fits = to.is_absolute() && to.is_dir() && !fs::canonicalize(to)?.starts_with(ours);
        let place = to.to_str().filter(|_| fits);
        Ok(place.ok_or(Reason::BadPlace)?.to_owned())
    }

    /// その日の控えが、まだないか。調べられなければ、ないものとする
    pub(crate) fn backup_due(&self, at: Time) -> bool {
        let today = (self.local)(at);
        let all = backup_files(&self.backups, &format!("kbp-{}-", date(today)));
        let read = |path: &PathBuf| self.read_backup(path, |_, _| Ok(()));
        !all.is_ok_and(|all| all.iter().any(|path| read(path).is_ok()))
    }

    /// その日の最初の変更の前の控え
    pub(crate) fn back_up_today(
        &self,
        op: Ulid,
        at: Time,
        note: Option<Note>,
    ) -> Result<(), StoreError> {
        let backup = self.make(&Making {
            op,
            at,
            by: None,
            maker: Maker::Auto,
            note,
            folder: &self.backups,
            record: None,
        })?;
        self.remove_expired(&backup);
        Ok(())
    }

    /// 別の名前で最後まで作り、確かめてから、控えの名前に変える。鍵を持って呼ぶ
    fn make(&self, own: &Making) -> Result<Backup, StoreError> {
        if own.folder == self.backups {
            fs::create_dir_all(own.folder)?;
            self.clean()?;
        }
        let id = hashed_id(own.at, &format!("backup {}", own.op));
        let new = own.folder.join(format!("{UNFINISHED}{id}"));
        let remove = || {
            for end in ["", "-journal", "-wal", "-shm"] {
                let _ = fs::remove_file(own.folder.join(format!("{UNFINISHED}{id}{end}")));
            }
        };
        // 写す途中で落ちた操作を、送り直したとき
        remove();
        let made = self.fill(&new, id, own).and_then(|()| self.put(&new, own));
        // 残っても控えには見えないので、元の失敗を伝える
        made.inspect_err(|_| remove())
    }

    fn fill(&self, new: &Path, id: Ulid, own: &Making) -> Result<(), StoreError> {
        let deadline = self.deadline();
        File::create_new(new)?;
        let mut conn = connect(new, OpenFlags::SQLITE_OPEN_READ_WRITE, deadline)?;
        // 落ちたら捨てるファイルなので、復旧用のジャーナルは要らない
        set_journal_mode(&conn, "memory")?;
        let objects = self.read_until(deadline, |tx| {
            match Copying::new(tx, &mut conn)?.step(-1)? {
                StepResult::Done => count(tx),
                _ => Err(StoreError::Busy),
            }
        })?;
        #[cfg(test)]
        crate::stop::at("backup:copied");
        configure(&conn)?;
        let note = own.note.as_ref();
        let row = params![
            id.to_string(),
            own.op.to_string(),
            millis(own.at)?,
            (self.local)(own.at).0,
            own.maker.name(),
            own.by.map(by_kind),
            own.by.map(|by| by.id().to_string()),
            i64::try_from(objects).map_err(|_| broken())?,
            note.map(|own| own.id.to_string()),
            note.map(|own| i64::try_from(own.n))
                .transpose()
                .map_err(|_| broken())?,
            note.map(|own| &own.chain),
        ];
        conn.execute(
            "INSERT INTO backup(one, id, op_id, at, local, maker, by_kind, by_id, objects, note_id,
                                note_n, note_chain)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            row,
        )?;
        // 一つのファイルにし、読むだけで隣にファイルができないようにする
        set_journal_mode(&conn, "delete")?;
        conn.close().map_err(|(_, error)| error)?;
        File::options().write(true).open(new)?.sync_all()?;
        #[cfg(test)]
        crate::stop::at("backup:filled");
        match self.read_backup(new, problems)?.1.as_slice() {
            [] => Ok(()),
            _ => Err(unavailable("作った控えが壊れている")),
        }
    }

    /// 空いている名前を先に取り、一緒に写す記録を書いてから、控えをその名前にする
    fn put(&self, new: &Path, own: &Making) -> Result<Backup, StoreError> {
        let local = (self.local)(own.at);
        let (hour, minute) = local.clock();
        for at in 1.. {
            let again = if at == 1 {
                String::new()
            } else {
                format!("-{at}")
            };
            let name = format!("kbp-{}-{hour:02}{minute:02}{again}", date(local));
            let path = own.folder.join(format!("{name}.sqlite3"));
            if !take(&path)? {
                continue;
            }
            let beside = own.folder.join(format!("{name}.after.jsonl"));
            let placed = (|| {
                if let Some(record) = &own.record {
                    let mut file = File::create_new(&beside)?;
                    file.write_all(record)
                        .and_then(|()| file.sync_all())
                        .inspect_err(|_| {
                            let _ = fs::remove_file(&beside);
                        })?;
                }
                #[cfg(test)]
                crate::stop::at("backup:named");
                fs::rename(new, &path)
            })();
            match placed {
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    fs::remove_file(&path)?;
                    continue;
                }
                Err(error) => {
                    let _ = fs::remove_file(&path);
                    return Err(error.into());
                }
                Ok(()) => sync_folder(own.folder)?,
            }
            #[cfg(test)]
            crate::stop::at("backup:placed");
            return Ok(self.read_backup(&path, |_, _| Ok(()))?.0);
        }
        Err(unavailable("控えの名前が空いていない"))
    }

    /// 新しい控えを確かめた後に、残さないものを消す。消せなければ、次に消す
    fn remove_expired(&self, new: &Backup) {
        let all = self.backups_in(&self.backups).unwrap_or_default();
        let Some(at) = all.iter().position(|own| own.id == new.id) else {
            return;
        };
        let made = all.iter().map(|own| Made {
            at: own.at,
            local: own.local,
            maker: own.maker,
        });
        for old in expired(&made.collect::<Vec<_>>(), at, self.keep_days) {
            let _ = fs::remove_file(&all[old].path);
            #[cfg(test)]
            crate::stop::at("backup:removed");
        }
    }

    /// 途中で落ちたときに残した、作りかけと、取っただけの空の名前を消す
    fn clean(&self) -> Result<(), StoreError> {
        remove_unfinished(&self.backups, UNFINISHED)?;
        for path in backup_files(&self.backups, "")? {
            if fs::metadata(&path)?.len() == 0 {
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }

    /// 控えを開いて、情報と、`more` が調べたことを返す
    fn read_backup<T>(
        &self,
        path: &Path,
        more: impl FnOnce(&Connection, &Backup) -> Result<T, StoreError>,
    ) -> Result<(Backup, T), StoreError> {
        check_mark(&read_header(path)?)?;
        let conn = connect(path, OpenFlags::SQLITE_OPEN_READ_ONLY, self.deadline())?;
        check_form(&conn, &self.space)?;
        let position = position(&conn)?;
        let sql = "SELECT id, op_id, at, local, maker, by_kind, by_id, objects, note_id, note_n,
                          note_chain FROM backup";
        let own = conn.query_row(sql, [], |row| {
            let read = || -> Result<Backup, StoreError> {
                let by = match row.get::<_, Option<String>>(5)? {
                    None => None,
                    Some(kind) => Some(read_by(&kind, id(row, 6)?).ok_or_else(broken)?),
                };
                let note = match id_or_none(row, 8)? {
                    None => None,
                    Some(id) => Some(Note {
                        id,
                        n: unsigned(row, 9)?,
                        chain: row.get(10)?,
                    }),
                };
                Ok(Backup {
                    id: id(row, 0)?,
                    op: id(row, 1)?,
                    at: Time(unsigned(row, 2)?),
                    local: Local(row.get(3)?),
                    by,
                    maker: Maker::from_name(&row.get::<_, String>(4)?).ok_or_else(broken)?,
                    path: path.to_owned(),
                    schema: SCHEMA_VERSION,
                    position,
                    objects: unsigned(row, 7)?,
                    note,
                })
            };
            Ok(read())
        })??;
        let found = more(&conn, &own)?;
        Ok((own, found))
    }
}

fn date(local: Local) -> String {
    let (year, month, day) = local.date();
    format!("{year:04}{month:02}{day:02}")
}

/// 名前が控えの形のファイル。`start` で始まるものだけ。フォルダがなければ空
fn backup_files(folder: &Path, start: &str) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(folder) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut all = Vec::new();
    for entry in entries {
        let name = entry?.file_name();
        let name = name.to_str().filter(|own| own.starts_with(start));
        let parts = name.and_then(|own| own.strip_prefix("kbp-")?.strip_suffix(".sqlite3"));
        let parts: Vec<_> = parts.into_iter().flat_map(|own| own.split('-')).collect();
        let digits = |own: &&str| own.bytes().all(|b| b.is_ascii_digit()) && !own.is_empty();
        let fits = matches!(parts[..], [day, clock] | [day, clock, _]
            if day.len() >= 8 && clock.len() == 4);
        if let Some(name) = name.filter(|_| fits && parts.iter().all(digits)) {
            all.push(folder.join(name));
        }
    }
    Ok(all)
}

/// 名前を取る。もうあれば、何も変えずに偽を返す
fn take(path: &Path) -> io::Result<bool> {
    match File::create_new(path) {
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
        made => made.map(|_| true),
    }
}

/// KBPのものの数。版と、補足の文章は、分けて数えない
fn count(conn: &Connection) -> Result<u64, StoreError> {
    let sql = "SELECT count(DISTINCT substr(key, 1, instr(key, '/') + 26)) FROM scopes
               WHERE side = 'own' AND key NOT GLOB 'kbp:text/*'";
    conn.query_row(sql, [], |row| Ok(unsigned(row, 0)))?
}

fn problems(conn: &Connection, own: &Backup) -> Result<Vec<Problem>, StoreError> {
    let whole = conn.query_row("PRAGMA integrity_check(1)", [], |row| {
        row.get::<_, String>(0)
    });
    if whole.as_deref() != Ok("ok") {
        return Ok(vec![Problem::Damaged]);
    }
    let mut found = Vec::new();
    if conn.prepare("PRAGMA foreign_key_check")?.exists([])? {
        found.push(Problem::Links);
    }
    if count(conn)? != own.objects {
        found.push(Problem::Count);
    }
    Ok(found)
}
