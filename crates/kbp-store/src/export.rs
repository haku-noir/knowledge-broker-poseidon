//! 全部の表を、JSON Lines のファイルに書き出す（docs/detail.md 9章）。
//!
//! 1行目は見出し：`product`、`contract`、`schema`、`space`、`position`（`<世代>:<通し番号>`）、`generation`、
//! `at`（ミリ秒）、`op`、`objects`、`tables`（表ごとの行の数）。後は、1行に1件で `{"table":…,"row":{…}}`。
//! 表と列の名前と値は、DBのまま。空は `null`、バイト列は `{"hex":"…"}` で書くので、型も戻せる。
//! ほかの列から決まる計算列は、読み戻すときに書けないので、入れない。

use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};

use kbp_rules::backup::exporter;
use kbp_rules::change::Request;
use kbp_rules::ids::Time;
use kbp_rules::reason::Reason;
use rusqlite::Connection;
use rusqlite::types::ValueRef;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::after::Tightened;
use crate::asked::Who;
use crate::backup::{Copied, count};
use crate::change::{Key, apply, broken, internal, millis, read_actors, seen, write};
use crate::changes::position;
use crate::config::sync_folder;
use crate::store::{Store, beside};
use crate::{ChangeError, SCHEMA_VERSION, StoreError, Warning};

/// 書き出したもの
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exported {
    pub path: PathBuf,
    pub at: Time,
    /// KBPのものの数。控えと同じ数え方
    pub objects: u64,
    /// ファイルの大きさと照合値。`--dry-run` では、書いていないので `None`
    pub file: Option<Sum>,
    pub warnings: Vec<Warning>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sum {
    pub bytes: u64,
    pub sha256: String,
}

/// 書きながら、大きさと照合値を数える
struct Summed<W>(W, u64, Sha256);

impl<W: Write> Write for Summed<W> {
    fn write(&mut self, own: &[u8]) -> std::io::Result<usize> {
        let size = self.0.write(own)?;
        self.1 += size as u64;
        self.2.update(&own[..size]);
        Ok(size)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl<W> Summed<W> {
    fn new(own: W) -> Self {
        Self(own, 0, Sha256::new())
    }

    fn sum(self) -> (W, Sum) {
        let sha256 = self.2.finalize().into_iter().map(|b| format!("{b:02x}"));
        let sha256 = sha256.collect();
        let bytes = self.1;
        (self.0, Sum { bytes, sha256 })
    }
}

impl Store {
    /// `to` に書き出す。人が本人として行う（KBP-37）。`contract` は、見出しに入れる約束の版。
    ///
    /// 使う名前を残して確定し、鍵を放してから、一つの時点の内容を書く。途中で止まれば、送り直しでは
    /// 続けも片付けもせずに断る。残ったものと、後から人が置いたものを、見分けられないため
    pub fn export(
        &self,
        request: &Request,
        to: &Path,
        contract: &str,
    ) -> Result<Exported, ChangeError> {
        let named = request.given.named()?;
        let new = beside(to, ".new");
        let begin = |conn: &rusqlite::Transaction| {
            let mut actors = read_actors(conn)?;
            let caller = actors.caller(named, request.checked)?;
            exporter(&caller)?;
            let (place, name) = self.target(to)?;
            let key = Key::new(
                request,
                &caller.named,
                Some(caller.by),
                &json!({"to": [place, name]}),
            );
            seen(conn, request.op, &key)?;
            // 控えから戻すと、操作の行はなくなることがある
            if let Some((own, who, before)) = Copied::find(conn, request.op)? {
                return match who == key.who && before == place && own.name == name {
                    true => {
                        // 後の操作が同じ名前を使っていれば、残っているのは、その操作のもの
                        let sql =
                            "SELECT 1 FROM copies WHERE place = ?1 AND name = ?2 AND op_id <> ?3";
                        let row = (&place, &name, request.op.to_string());
                        let ours = !conn.prepare(sql)?.exists(row)?;
                        Ok((Err((own, ours)), Tightened::new()))
                    }
                    false => Err(Reason::OpMismatch.into()),
                };
            }
            let begun = actors.begin(&caller, request)?;
            if fs::exists(to)? || fs::exists(&new)? {
                return Err(Reason::FileTaken.into());
            }
            apply(conn, request, &key, caller.by, Who::default(), begun, None)?;
            let sql = "INSERT INTO copies(op_id, kind, place, name, at, generation, who)
                       SELECT ?1, 'export', ?2, ?3, ?4, generation, ?5 FROM meta";
            let row = (
                request.op.to_string(),
                &place,
                &name,
                millis(request.at)?,
                key.who,
            );
            write(conn, sql, row)?;
            Ok((Ok(count(conn)?), Tightened::new()))
        };
        let (begun, warnings) = match request.dry_run {
            true => (self.tried(begin)?, Vec::new()),
            false => self.locked(request.op, request.at, true, begin)?,
        };
        let mut done = Exported {
            path: to.to_owned(),
            at: request.at,
            objects: 0,
            file: None,
            warnings,
        };
        match begun {
            Err((own, ours)) => {
                // 使用中や権限で読めないだけのファイルを、そろっていないとはしない
                let whole = match own.sha256.as_ref().map(|sum| whole(to, sum)) {
                    Some(Err(error)) if error.kind() != ErrorKind::NotFound => {
                        return Err(StoreError::from(error).into());
                    }
                    read => read.and_then(|own| own.ok().flatten()),
                };
                let Some((objects, file)) = whole else {
                    let left = [to.to_owned(), new].into_iter();
                    let left = left.filter(|own| ours && fs::exists(own).unwrap_or(true));
                    return Err(ChangeError::CopyIncomplete(left.collect()));
                };
                (done.at, done.objects, done.file) = (Time(own.at), objects, Some(file));
            }
            Ok(objects) if request.dry_run => done.objects = objects,
            Ok(_) => {
                #[cfg(test)]
                crate::stop::at("export:noted");
                let mut mine = Vec::new();
                let written = self.write_out(request, contract, to, &new, &mut mine);
                let (objects, file) = written.inspect_err(|_| {
                    // 元の失敗を伝える
                    mine.iter().for_each(|own| _ = fs::remove_file(own));
                })?;
                (done.objects, done.file) = (objects, Some(file));
            }
        }
        Ok(done)
    }

    /// 書き出す先のフォルダと、ファイルの名前
    fn target(&self, to: &Path) -> Result<(String, String), ChangeError> {
        let name = to.file_name().and_then(|own| own.to_str());
        // Windowsでは、`:` の後ろは、別のファイルの中の隠れた場所になる
        let name = name.filter(|own| !own.contains(':'));
        let (Some(folder), Some(name)) = (to.parent(), name) else {
            return Err(Reason::BadFile.into());
        };
        match self.outside(folder) {
            Err(ChangeError::Refused(_)) => Err(Reason::BadFile.into()),
            place => Ok((place?, name.to_owned())),
        }
    }

    /// 別の名前で最後まで書いてから、頼まれた名前に変え、書き終えた印を付ける。`mine` は、ここで作ったもの
    fn write_out(
        &self,
        request: &Request,
        contract: &str,
        to: &Path,
        new: &Path,
        mine: &mut Vec<PathBuf>,
    ) -> Result<(u64, Sum), StoreError> {
        let file = File::create_new(new)?;
        mine.push(new.to_owned());
        let mut out = Summed::new(BufWriter::new(file));
        let objects = self.read_until(self.deadline(), |tx| {
            let head = json!({"product": "kbp", "contract": contract, "space": self.space.name(),
                              "op": request.op.to_string(), "at": request.at.0});
            dump(tx, head, &mut out)
        })?;
        let (out, sum) = out.sum();
        let file = out.into_inner().map_err(|error| error.into_error())?;
        file.sync_all()?;
        drop(file);
        #[cfg(test)]
        crate::stop::at("export:written");
        // 間に置かれたファイルを、名前を変えるときに上書きしない
        File::create_new(to)?;
        mine.push(to.to_owned());
        fs::rename(new, to)?;
        sync_folder(to.parent().ok_or_else(broken)?)?;
        #[cfg(test)]
        crate::stop::at("export:placed");
        let (_lock, conn) = self.hold(false)?;
        let sql = "UPDATE copies SET done = 1, sha256 = ?2 WHERE op_id = ?1 AND done = 0";
        match conn.execute(sql, [&request.op.to_string(), &sum.sha256])? {
            1 => Ok((objects, sum)),
            _ => Err(internal("書き出した印を付ける行がない")),
        }
    }
}

/// 一つの時点の、全部の表。表は、DBにあるものから決める
fn dump(conn: &Connection, mut head: Value, out: &mut impl Write) -> Result<u64, StoreError> {
    let sql = "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT GLOB 'sqlite_*'
               ORDER BY rowid";
    let names = conn
        .prepare(sql)?
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    let mut counts = Map::new();
    for name in &names {
        let count: i64 =
            conn.query_row(&format!("SELECT count(*) FROM \"{name}\""), [], |row| {
                row.get(0)
            })?;
        counts.insert(name.clone(), count.into());
    }
    let (position, objects) = (position(conn)?, count(conn)?);
    head["schema"] = SCHEMA_VERSION.into();
    head["generation"] = position.generation.to_string().into();
    head["position"] = position.to_string().into();
    head["objects"] = objects.into();
    head["tables"] = counts.into();
    writeln!(out, "{head}")?;
    #[cfg(test)]
    crate::stop::at("export:reading");
    for name in &names {
        // 計算列は、ここには出ない
        let sql = "SELECT name, pk FROM pragma_table_info(?1) ORDER BY cid";
        let columns = conn
            .prepare(sql)?
            .query_map([name], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<(String, i64)>, _>>()?;
        let mut keys: Vec<_> = columns.iter().filter(|(_, at)| *at > 0).collect();
        keys.sort_by_key(|(_, at)| *at);
        let quoted = |own: &str| format!("\"{own}\"");
        let order: Vec<_> = keys.iter().map(|(own, _)| quoted(own)).collect();
        let order = if order.is_empty() {
            "rowid".into()
        } else {
            order.join(", ")
        };
        let all: Vec<_> = columns.iter().map(|(own, _)| quoted(own)).collect();
        let sql = format!(
            "SELECT {} FROM {} ORDER BY {order}",
            all.join(", "),
            quoted(name)
        );
        let mut found = conn.prepare(&sql)?;
        let mut rows = found.query([])?;
        while let Some(row) = rows.next()? {
            let mut own = Map::new();
            for (at, (column, _)) in columns.iter().enumerate() {
                own.insert(column.clone(), cell(row.get_ref(at)?)?);
            }
            writeln!(out, "{}", json!({"table": name, "row": own}))?;
        }
    }
    out.flush()?;
    Ok(objects)
}

fn cell(own: ValueRef) -> Result<Value, StoreError> {
    Ok(match own {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(own) => own.into(),
        ValueRef::Real(own) => own.into(),
        ValueRef::Text(own) => std::str::from_utf8(own).map_err(|_| broken())?.into(),
        ValueRef::Blob(own) => {
            let hex: String = own.iter().map(|b| format!("{b:02x}")).collect();
            json!({"hex": hex})
        }
    })
}

/// 書き出したときのままのファイルなら、KBPのものの数と、大きさと照合値
fn whole(path: &Path, sha256: &str) -> std::io::Result<Option<(u64, Sum)>> {
    let mut file = BufReader::new(File::open(path)?);
    let mut first = Vec::new();
    file.read_until(b'\n', &mut first)?;
    let mut sum = Summed::new(std::io::sink());
    sum.write_all(&first)?;
    std::io::copy(&mut file, &mut sum)?;
    let (_, sum) = sum.sum();
    let head: Option<Value> = serde_json::from_slice(&first).ok();
    let objects = head.and_then(|own| own["objects"].as_u64());
    Ok(objects
        .filter(|_| sum.sha256 == sha256)
        .map(|own| (own, sum)))
}
