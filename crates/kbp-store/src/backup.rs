//! 控えを作る、並べる、確かめる、古いものを消す、ほかの場所へ写す（docs/detail.md 9章）。
//!
//! 控えの情報は、控えのファイルの中に持つ。原本が壊れていても、並べられる。

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use kbp_rules::actors::{Actors, By, Caller, Name, Origin};
use kbp_rules::backup::{Local, Made, Maker, expired, maker};
use kbp_rules::change::Request;
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::reason::Reason;
use rusqlite::backup::{Backup as Copying, StepResult};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, TransactionBehavior, params};
use serde_json::json;

use crate::after::{After, Read, known};
use crate::asked::Who;
use crate::change::{
    Key, apply, broken, by_kind, id, id_or_none, millis, read_actors, read_by, seen, write,
};
use crate::changes::{position, unsigned};
use crate::config::sync_folder;
use crate::store::{
    BESIDE, Store, beside, check_form, check_mark, configure, connect, exists, hashed_id,
    read_header, remove_database, remove_unfinished, set_journal_mode, unavailable,
};
use crate::{ChangeError, Note, Position, SCHEMA_VERSION, StoreError, Warning};

/// 作っている途中の控えの名前の、IDの前の部分。控えには見えない名前にする
pub(crate) const UNFINISHED: &str = "kbp-backup.new-";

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
    /// 名前だけの担当が作ったものなら、控えの中の名前。消去してあれば `None`
    pub by_name: Option<Name>,
    pub maker: Maker,
    pub path: PathBuf,
    pub schema: u32,
    pub position: Position,
    /// KBPのものの数。版は分けて数えない
    pub objects: u64,
    /// 控えの後の記録の、そのときの最後の行。この行がある記録の、後の行を、戻すときに当てる。
    /// 記録を使えないときに作ったものなら `None`
    pub note: Option<Note>,
    /// そのときの、使ってよい番号の上限
    pub limit: u64,
    /// そのときまでの進み具合
    pub(crate) progress: Progress,
}

/// DBの世代、変化の通し番号、最後の操作の行、控えの後の記録を始めた回数。同じ世代の中では、どの番号も減らない。
/// 変化の残らない操作もあるので、通し番号と行の両方を見る
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Progress(Position, i64, i64);

impl Progress {
    pub(crate) fn read(conn: &Connection) -> Result<Self, StoreError> {
        let sql = "SELECT coalesce(max(rowid), 0), (SELECT note_starts FROM meta) FROM operations";
        let (last, starts) = conn.query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(Self(position(conn)?, last, starts))
    }

    /// `now` のDBより先に進んでいるか。そうなら、`now` は古い写しに替わっている
    pub(crate) fn outruns(&self, now: &Self) -> bool {
        self.0.generation == now.0.generation && (self.0.seq > now.0.seq || self.1 > now.1)
    }
}

impl Backup {
    /// `all` が指す記録は、`old` が指す別の記録より後のものか。`all` は、同じ一つの記録を指す控えのすべて。時計は、
    /// 戻ることも、進みすぎることもあるので、日時は、ほかに決め手がないときだけ見る。言い切れなければ偽
    pub(crate) fn any_after(all: &[&Self], old: &Self) -> bool {
        let same = |own: &Self| own.position.generation == old.position.generation;
        let after = |own: &&Self| match same(own) {
            // 進み具合が逆なら、本体が古い写しに替わった後のもの
            true => own.progress.2 > old.progress.2 && !old.progress.outruns(&own.progress),
            // 上限は、戻しても減らない
            false => own.limit > old.limit,
        };
        let later = |own: &&Self| !same(own) && own.limit == old.limit && own.at > old.at;
        all.iter().any(after) || (!all.is_empty() && all.iter().all(later))
    }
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

/// ほかの場所へ写した控えか、書き出したものの、`copies` の行
pub(crate) struct Copied {
    pub(crate) name: String,
    done: bool,
    pub(crate) at: u64,
    generation: Ulid,
    /// 書き終えた書き出しだけにある
    pub(crate) sha256: Option<String>,
}

impl Copied {
    /// 行と、操作の照合値と、写した先
    pub(crate) fn find(
        conn: &Connection,
        op: Ulid,
    ) -> Result<Option<(Self, [u8; 32], String)>, StoreError> {
        let sql = "SELECT name, done, at, generation, who, place, sha256 FROM copies
                   WHERE op_id = ?1";
        let read = |row: &Row| {
            let (name, done) = (row.get(0)?, row.get(1)?);
            let (at, generation) = (unsigned(row, 2)?, id(row, 3)?);
            let own = Self {
                name,
                done,
                at,
                generation,
                sha256: row.get(6)?,
            };
            Ok((own, row.get(4)?, row.get(5)?))
        };
        let found = conn.query_row(sql, [op.to_string()], |row| Ok(read(row)));
        found.optional()?.transpose()
    }
}

/// これから作る控え
struct Making {
    id: Ulid,
    op: Ulid,
    at: Time,
    by: Option<By>,
    maker: Maker,
    note: Option<Note>,
    names: Names,
    /// 一緒に写す、控えの後の記録
    record: Option<Vec<u8>>,
}

/// 使うファイルの名前
struct Names {
    /// 作っている途中の控え
    new: PathBuf,
    path: PathBuf,
    /// 控えと対になる、控えの後の記録
    record: PathBuf,
}

impl Names {
    /// ほかの場所に写すとき。どれも、`copies` に残す `name` から決まる
    fn outside(folder: &Path, name: &str) -> Self {
        Self {
            new: folder.join(format!("{name}.sqlite3.new")),
            path: folder.join(format!("{name}.sqlite3")),
            record: folder.join(format!("{name}.after.jsonl")),
        }
    }

    fn all(&self) -> impl Iterator<Item = PathBuf> {
        // 隣に残り物があると、SQLiteが、控えの続きとして読む
        let near = [&self.new, &self.path].map(|own| BESIDE.map(|end| beside(own, end)));
        let own = [&self.new, &self.path, &self.record].map(PathBuf::clone);
        own.into_iter().chain(near.into_iter().flatten())
    }
}

/// まだどれも使っていない名前。`taken` は、ファイルがまだなくても、使えない名前
fn free_name(
    folder: &Path,
    local: Local,
    taken: impl Fn(&str) -> Result<bool, StoreError>,
) -> Result<String, StoreError> {
    let (hour, minute) = local.clock();
    let first = format!("kbp-{}-{hour:02}{minute:02}", date(local));
    let mut name = first.clone();
    for again in 2.. {
        let mut used = taken(&name)?;
        for path in Names::outside(folder, &name).all() {
            used |= fs::exists(path)?;
        }
        if !used {
            break;
        }
        name = format!("{first}-{again}");
    }
    Ok(name)
}

impl Store {
    /// 控えの場所
    pub fn backups_folder(&self) -> &Path {
        &self.backups
    }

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

    /// 控えの場所に、`conn` のDBより先に進んだ控えがあるか。一覧か、どれかの控えを読めなければ、あるとみなす。
    /// 記録を始め直すときにだけ見るので、承知を余計に求める側に倒す
    pub(crate) fn outrun(&self, conn: &Connection) -> Result<bool, StoreError> {
        let now = Progress::read(conn)?;
        let Ok(all) = self.backup_reads() else {
            return Ok(true);
        };
        Ok(all
            .iter()
            .any(|own| own.as_ref().map_or(true, |own| own.progress.outruns(&now))))
    }

    /// 控えの場所の控えを、1件ずつ開いた結果。名前の形が控えなら、KBPの印がなくても、壊れた控えとみなす
    pub(crate) fn backup_reads(&self) -> io::Result<Vec<Result<Backup, StoreError>>> {
        let all = backup_files(&self.backups, "")?.into_iter();
        let read = all.map(|path| Ok(self.read_backup(&path, |_, _| Ok(()))?.0));
        Ok(read.collect())
    }

    /// 控えが壊れていないかを確かめる。鍵は取らない。見つからず、使用中などで開けない控えがあれば、ないとは答えない
    pub fn verify(&self, id: Ulid) -> Result<(Backup, Vec<Problem>), ChangeError> {
        if !exists(&self.folder)? {
            return Err(StoreError::Missing.into());
        }
        let mut unread = None;
        for own in self.backup_reads().map_err(StoreError::from)? {
            match own {
                Ok(own) if own.id == id => return Ok(self.read_backup(&own.path, problems)?),
                Err(error @ (StoreError::Busy | StoreError::Unavailable(_))) => {
                    unread = Some(error)
                }
                _ => {}
            }
        }
        Err(unread.map_or_else(|| Reason::BackupNotFound.into(), ChangeError::from))
    }

    #[cfg(test)]
    pub(crate) fn problems_of(&self, path: &Path) -> Result<Vec<Problem>, StoreError> {
        Ok(self.read_backup(path, problems)?.1)
    }

    /// 控えを作る。`to` は、写す先の、今あるフォルダの絶対パス。人だけが渡せる（KBP-37）。
    ///
    /// 控えの場所に作るときは、原本に操作を残さず、再送は、控えの中の操作IDで見分ける
    pub fn back_up(&self, request: &Request, to: Option<&Path>) -> Result<BackedUp, ChangeError> {
        let named = request.given.named()?;
        let (_lock, mut conn) = self.hold(request.dry_run)?;
        if !request.dry_run {
            self.keep_going(&mut conn, Duration::ZERO)?;
        }
        let mut actors = read_actors(&conn)?;
        let caller = actors.caller(named, request.checked)?;
        let maker = maker(&caller, to.is_some())?;
        let place = to.map(|to| self.outside(to)).transpose()?;
        let input = json!({"to": place});
        let key = Key::new(request, &caller.named, Some(caller.by), &input);
        seen(&conn, request.op, &key)?;
        // 自動の控えにあるのは、すぐ後の変更の操作IDで、控えを作る操作のものではない
        let (mut made, mut unread) = (None, None);
        for own in self.backup_reads().map_err(StoreError::from)? {
            match own {
                Ok(own) if own.op == request.op && own.by.is_some() => made = Some(own),
                Err(error @ (StoreError::Busy | StoreError::Unavailable(_))) => {
                    unread = Some(error)
                }
                _ => {}
            }
        }
        match made {
            Some(backup) if to.is_none() && backup.by == Some(caller.by) => {
                let warnings = Vec::new();
                return Ok(BackedUp { backup, warnings });
            }
            Some(_) => return Err(Reason::OpMismatch.into()),
            None => {}
        }
        // 控えから戻すと、操作の行はなくなることがある
        if let Some((own, who, before)) = Copied::find(&conn, request.op)? {
            return match to {
                Some(to) if who == key.who && Some(before) == place => {
                    self.copied(&own, request.op, to)
                }
                _ => Err(Reason::OpMismatch.into()),
            };
        }
        // 開けない控えが、この操作のものかもしれない。二つ目を作らずに断る（KBP-5）
        if request.op_given
            && let Some(error) = unread
        {
            return Err(error.into());
        }
        // 始めてよいかは、写さないときも確かめる
        let begun = actors.begin(&caller, request)?;
        if request.dry_run {
            let backup = self.planned(request, &actors, &caller, maker, &conn, to)?;
            let warnings = Vec::new();
            return Ok(BackedUp { backup, warnings });
        }
        let mut after = After::ready(&mut conn, self, request.op, request.at, true)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let op = request.op.to_string();
        let names = match (to, place) {
            (Some(to), Some(place)) => {
                let name = self.copy_name(&tx, to, request.at)?;
                apply(&tx, request, &key, caller.by, Who::default(), begun, None)?;
                let sql = "INSERT INTO copies(op_id, kind, place, name, at, generation, who)
                           SELECT ?1, 'backup', ?2, ?3, ?4, generation, ?5 FROM meta";
                write(&tx, sql, (&op, &place, &name, millis(request.at)?, key.who))?;
                Names::outside(to, &name)
            }
            _ => self.names(request.at, request.op)?,
        };
        after.settle(&tx, None)?;
        // 控えが指す行まで入るように、上限を伸ばした後のものを写す
        let record = match to {
            None => None,
            Some(_) => Some(after.copied().ok_or(Reason::RecordNotCopied)?),
        };
        tx.commit()?;
        #[cfg(test)]
        crate::stop::at("backup:noted");
        let backup = self.make(&Making {
            id: backup_id(request.at, request.op),
            op: request.op,
            at: request.at,
            by: Some(caller.by),
            maker,
            note: after.note(),
            names,
            record,
        })?;
        match to {
            Some(_) => drop(conn.execute("UPDATE copies SET done = 1 WHERE op_id = ?1", [op])?),
            None => self.remove_expired(&backup),
        }
        after.told(&conn)?;
        let warnings = after.warnings;
        Ok(BackedUp { backup, warnings })
    }

    /// 写す先での名前。途中で止まった写しが残した名前も、使わない
    fn copy_name(&self, conn: &Connection, to: &Path, at: Time) -> Result<String, StoreError> {
        let sql = "SELECT 1 FROM copies WHERE place = ?1 AND name = ?2";
        let taken = |name: &str| Ok(conn.prepare(sql)?.exists((to.to_str(), name))?);
        free_name(to, (self.local)(at), taken)
    }

    /// `--dry-run` で返す、できるはずの控え。どこにも書かない
    fn planned(
        &self,
        request: &Request,
        actors: &Actors,
        caller: &Caller,
        maker: Maker,
        conn: &Connection,
        to: Option<&Path>,
    ) -> Result<Backup, StoreError> {
        let (op, at, known) = (request.op, request.at, known(conn)?);
        let local = (self.local)(at);
        let (folder, name) = match to {
            Some(to) => (to, self.copy_name(conn, to, at)?),
            None => (
                &*self.backups,
                free_name(&self.backups, local, |_| Ok(false))?,
            ),
        };
        let own = actors.all.get(&caller.by.id()).map(|own| &own.origin);
        let by_name = match own {
            Some(Origin::Kbp { name, .. }) => name.clone(),
            _ => None,
        };
        Ok(Backup {
            id: backup_id(at, op),
            op,
            at,
            local,
            by: Some(caller.by),
            by_name,
            maker,
            path: Names::outside(folder, &name).path,
            schema: SCHEMA_VERSION,
            position: position(conn)?,
            objects: count(conn)?,
            note: known.note,
            limit: known.limit,
            progress: Progress::read(conn)?,
        })
    }

    /// 写す操作の送り直し。書き終えていて、控えも記録も、このDBのその操作のものとしてそろっていれば、
    /// 成功を返す。世代は、写したときのものと比べる。ほかは、何にも触れずに断る。途中で止まったものを、後から人が置いたものと見分け
    /// られないので、続けも片付けもしない
    fn copied(&self, own: &Copied, op: Ulid, folder: &Path) -> Result<BackedUp, ChangeError> {
        let Copied {
            done,
            at,
            generation,
            ..
        } = *own;
        let names = Names::outside(folder, &own.name);
        // ないか壊れているものだけを、そろっていないとする。使用中や権限で読めないだけなら、そのまま返す。
        // 人が、良い写しを消さないように
        let made = match self.read_backup(&names.path, problems) {
            Err(StoreError::Damaged(_)) => None,
            made => Some(made?),
        };
        let made = made.filter(|(own, found)| {
            done && found.is_empty()
                && (own.op, own.at, own.position.generation) == (op, Time(at), generation)
        });
        let made = match made {
            Some((backup, _)) => {
                let record = Read::open(&names.record, backup.note.as_ref(), true)
                    .map_err(StoreError::from)?;
                let whole = record.is_some_and(|record| record.head.copied_at == Some(at));
                whole.then_some(backup)
            }
            None => None,
        };
        match made {
            Some(backup) => {
                let warnings = Vec::new();
                Ok(BackedUp { backup, warnings })
            }
            None => {
                let exists = |path: &PathBuf| fs::exists(path).unwrap_or(true);
                let left = names.all().filter(exists);
                Err(ChangeError::CopyIncomplete(left.collect()))
            }
        }
    }

    /// 控えの場所に作るときの名前
    fn names(&self, at: Time, op: Ulid) -> Result<Names, StoreError> {
        fs::create_dir_all(&self.backups)?;
        remove_unfinished(&self.backups, UNFINISHED)?;
        let name = free_name(&self.backups, (self.local)(at), |_| Ok(false))?;
        Ok(Names {
            new: self
                .backups
                .join(format!("{UNFINISHED}{}", backup_id(at, op))),
            ..Names::outside(&self.backups, &name)
        })
    }

    /// 写す先を確かめ、`copies` に残す文字にする
    pub(crate) fn outside(&self, to: &Path) -> Result<String, ChangeError> {
        let ours = fs::canonicalize(&self.folder)?;
        let fits = to.is_absolute() && to.is_dir() && !fs::canonicalize(to)?.starts_with(ours);
        let place = to.to_str().filter(|_| fits);
        Ok(place.ok_or(Reason::BadPlace)?.to_owned())
    }

    /// その日の控えが、まだないか。調べられなければ、ないものとする
    pub(crate) fn backup_due(&self, at: Time) -> bool {
        let today = (self.local)(at);
        let made = |start: &str| {
            let all = backup_files(&self.backups, start);
            all.is_ok_and(|all| {
                all.iter().any(|path| {
                    let own = self.read_backup(path, |_, _| Ok(()));
                    own.is_ok_and(|(own, ())| own.local.day() == today.day())
                })
            })
        };
        // 名前は、人が変えられる。変えていなければ、ほかは開かない
        !made(&format!("kbp-{}-", date(today))) && !made("")
    }

    /// その日の最初の変更の前の控え
    pub(crate) fn back_up_today(
        &self,
        op: Ulid,
        at: Time,
        note: Option<Note>,
    ) -> Result<(), StoreError> {
        let backup = self.make(&Making {
            id: backup_id(at, op),
            op,
            at,
            by: None,
            maker: Maker::Auto,
            note,
            names: self.names(at, op)?,
            record: None,
        })?;
        self.remove_expired(&backup);
        Ok(())
    }

    /// 控えから戻す前の、今の内容の控え。送り直すと、間に変わったかもしれないので、もう一つ作る。
    /// 戻す控えを消さないように、古いものを消すのは、次の控えに任せる
    pub(crate) fn back_up_before(
        &self,
        request: &Request,
        generation: Ulid,
        by: By,
        note: Option<Note>,
    ) -> Result<Backup, StoreError> {
        self.make(&Making {
            id: hashed_id(request.at, &format!("before {generation}")),
            op: request.op,
            at: request.at,
            by: Some(by),
            maker: Maker::Person,
            note,
            names: self.names(request.at, request.op)?,
            record: None,
        })
    }

    /// 別の名前で最後まで作り、確かめてから、控えの名前に変える。鍵を持って呼ぶ。
    ///
    /// どのファイルも新しく作るだけで、今あるものには触れない。失敗したら、ここで作ったものだけを消す
    fn make(&self, own: &Making) -> Result<Backup, StoreError> {
        let mut mine = Vec::new();
        let made = self
            .fill(own, &mut mine)
            .and_then(|()| self.put(own, &mut mine));
        made.inspect_err(|_| {
            // 残っても控えには見えないので、元の失敗を伝える
            for path in &mine {
                let _ = match *path == own.names.new {
                    true => remove_database(path),
                    false => fs::remove_file(path),
                };
            }
        })
    }

    fn fill(&self, own: &Making, mine: &mut Vec<PathBuf>) -> Result<(), StoreError> {
        let (new, deadline) = (&own.names.new, self.deadline());
        File::create_new(new)?;
        mine.push(new.clone());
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
            own.id.to_string(),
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
        // 控えの中では、控えを作った後に消した文章だけを指す
        conn.execute_batch("DELETE FROM erasing; DELETE FROM copying; DELETE FROM unpacked")?;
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

    /// 一緒に写す記録を先に書き、控えを、空のファイルで取った名前に変える
    fn put(&self, own: &Making, mine: &mut Vec<PathBuf>) -> Result<Backup, StoreError> {
        let Names { new, path, record } = &own.names;
        if let Some(text) = &own.record {
            let mut file = File::create_new(record)?;
            mine.push(record.clone());
            file.write_all(text)?;
            file.sync_all()?;
        }
        File::create_new(path)?;
        mine.push(path.clone());
        #[cfg(test)]
        crate::stop::at("backup:named");
        fs::rename(new, path)?;
        sync_folder(path.parent().ok_or_else(broken)?)?;
        #[cfg(test)]
        crate::stop::at("backup:placed");
        Ok(self.read_backup(path, |_, _| Ok(()))?.0)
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

    /// 控えを開いて、情報と、`more` が調べたことを返す
    fn read_backup<T>(
        &self,
        path: &Path,
        more: impl FnOnce(&Connection, &Backup) -> Result<T, StoreError>,
    ) -> Result<(Backup, T), StoreError> {
        let (conn, own) = self.open_backup(path)?;
        let found = more(&conn, &own)?;
        Ok((own, found))
    }

    /// 控えを開いて、情報を読む。返した接続では、一つの時点の内容が見え続ける
    pub(crate) fn open_backup(&self, path: &Path) -> Result<(Connection, Backup), StoreError> {
        check_mark(&read_header(path)?)?;
        let conn = connect(path, OpenFlags::SQLITE_OPEN_READ_ONLY, self.deadline())?;
        conn.execute_batch("BEGIN")?;
        check_form(&conn, &self.space)?;
        let (position, progress) = (position(&conn)?, Progress::read(&conn)?);
        let sql = "SELECT id, op_id, at, local, maker, by_kind, by_id, objects, note_id, note_n,
                          note_chain, (SELECT note_limit FROM meta),
                          (SELECT body FROM texts JOIN actors ON texts.id = name_text
                           WHERE actors.id = by_id AND by_kind = 'name' AND erasures = 0)
                   FROM backup";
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
                let name: Option<String> = row.get(12)?;
                Ok(Backup {
                    id: id(row, 0)?,
                    op: id(row, 1)?,
                    at: Time(unsigned(row, 2)?),
                    local: Local(row.get(3)?),
                    by,
                    by_name: name
                        .map(|own| Name::new(&own).map_err(|_| broken()))
                        .transpose()?,
                    maker: Maker::from_name(&row.get::<_, String>(4)?).ok_or_else(broken)?,
                    path: path.to_owned(),
                    schema: SCHEMA_VERSION,
                    position,
                    objects: unsigned(row, 7)?,
                    note,
                    limit: row.get(11)?,
                    progress,
                })
            };
            Ok(read())
        })??;
        Ok((conn, own))
    }
}

fn backup_id(at: Time, op: Ulid) -> Ulid {
    hashed_id(at, &format!("backup {op}"))
}

pub(crate) fn date(local: Local) -> String {
    let (year, month, day) = local.date();
    format!("{year:04}{month:02}{day:02}")
}

/// 名前が控えの形のファイル。`start` で始まるものだけ。フォルダがなければ空
pub(crate) fn backup_files(folder: &Path, start: &str) -> io::Result<Vec<PathBuf>> {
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

/// KBPのものの数。版と、補足の文章は、分けて数えない
pub(crate) fn count(conn: &Connection) -> Result<u64, StoreError> {
    let sql = "SELECT count(DISTINCT substr(key, 1, instr(key, '/') + 26)) FROM scopes
               WHERE side = 'own' AND key NOT GLOB 'kbp:text/*'";
    conn.query_row(sql, [], |row| Ok(unsigned(row, 0)))?
}

/// 控えに限らない、DBの壊れ方
pub(crate) fn damage(conn: &Connection) -> Result<Vec<Problem>, StoreError> {
    let whole = conn.query_row("PRAGMA integrity_check(1)", [], |row| {
        row.get::<_, String>(0)
    });
    match whole.map_err(StoreError::from) {
        Ok(found) if found == "ok" => {}
        Ok(_) | Err(StoreError::Damaged(_)) => return Ok(vec![Problem::Damaged]),
        Err(error) => return Err(error),
    }
    let links = conn.prepare("PRAGMA foreign_key_check")?.exists([])?;
    Ok(links.then_some(Problem::Links).into_iter().collect())
}

pub(crate) fn problems(conn: &Connection, own: &Backup) -> Result<Vec<Problem>, StoreError> {
    let mut found = damage(conn)?;
    if found == [Problem::Damaged] {
        return Ok(found);
    }
    if count(conn)? != own.objects {
        found.push(Problem::Count);
    }
    Ok(found)
}
