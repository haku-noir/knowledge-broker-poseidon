//! 写しのファイルと、その台帳（docs/detail.md 9章「写しの直し方」）。
//!
//! 台帳の行は、控えごとに資料のIDが違っても、同じファイルを指すことがあるので、ファイルの名前で合わせる。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use kbp_rules::archive::{self, Checked, Erasing, FOLDERS, Listed, MANIFEST, Spot};
use kbp_rules::ids::Ulid;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::redact::{Words, whole};
use kbp_rules::restore::Copied;
use rusqlite::Connection;
use sha2::{Digest, Sha256};

use super::{What, forget_input};
use crate::after::Line;
use crate::archive::{State, hex, listed, listed_line, state};
use crate::change::{broken, gather, id};
use crate::changes::unsigned;
use crate::{ChangeError, Store, StoreError};

/// 台帳の、写し一つの行
#[derive(Clone)]
pub(super) struct Row {
    pub(super) of: Obj,
    pub(super) file: String,
    old: String,
    pub(super) sha256: String,
    bytes: u64,
    records: u64,
    pub(super) erasures: i64,
    /// 題と要点の文章。ファイルから作るもの
    derived: [Ulid; 2],
    /// 場所、旧い参照、ファイルの名前の文章。消せない
    fixed: [Ulid; 3],
}

pub(super) fn rows(conn: &Connection) -> Result<Vec<Row>, StoreError> {
    let sql = "SELECT v.id, name.body, old.body, f.sha256, f.bytes, v.records, f.erasures,
                      v.title, v.summary, v.place, v.old, f.name
               FROM source_versions AS v
               JOIN source_files AS f ON (f.id, f.version) = (v.id, v.version)
               JOIN texts AS old ON old.id = v.old JOIN texts AS name ON name.id = f.name
               WHERE v.class = 'archive' ORDER BY v.id";
    gather(conn, sql, [], |row| {
        let name: String = row.get(1)?;
        Ok(Row {
            of: Obj::new(Kind::Source, id(row, 0)?, Some(1)).ok_or_else(broken)?,
            file: name.strip_prefix("archive/").ok_or_else(broken)?.into(),
            old: row.get(2)?,
            sha256: row.get(3)?,
            bytes: unsigned(row, 4)?,
            records: unsigned(row, 5)?,
            erasures: row.get(6)?,
            derived: [id(row, 7)?, id(row, 8)?],
            fixed: [id(row, 9)?, id(row, 10)?, id(row, 11)?],
        })
    })
}

impl Row {
    fn copied(&self) -> Result<Copied, StoreError> {
        Ok(Copied {
            file: self.file.clone(),
            erasures: self.erasures.try_into().map_err(|_| broken())?,
            sha256: self.sha256.clone(),
            bytes: self.bytes,
            of: vec![self.of],
        })
    }
}

/// 今のDBと控えの、台帳を合わせたもの
#[derive(Default)]
pub(super) struct Ledger {
    /// ファイルごとの行。今のDBにあればそれ、なければ、最も多く消した控えのもの
    newest: BTreeMap<String, Row>,
    of: BTreeMap<String, BTreeSet<Obj>>,
    derived: BTreeMap<String, BTreeSet<[Ulid; 2]>>,
    pub(super) fixed: BTreeSet<Ulid>,
    /// 控えごとの、ファイルと消した回数
    seen: Vec<BTreeMap<String, i64>>,
    most: BTreeMap<String, i64>,
}

impl Ledger {
    /// 今のDBを、控えより先に足す
    pub(super) fn add(&mut self, conn: &Connection, live: bool) -> Result<(), StoreError> {
        let all = rows(conn)?;
        if !live {
            let seen = all.iter().map(|own| (own.file.clone(), own.erasures));
            self.seen.push(seen.collect());
        }
        for own in all {
            let file = &own.file;
            self.of.entry(file.clone()).or_default().insert(own.of);
            let derived = self.derived.entry(file.clone()).or_default();
            derived.insert(own.derived);
            self.fixed.extend(own.fixed);
            let most = self.most.entry(file.clone()).or_default();
            // 控えの方が多ければ、今のDBが古い。実際のファイルは、多く消した方と合う
            let newer = self.newest.contains_key(file) && own.erasures <= *most;
            *most = own.erasures.max(*most);
            if !newer {
                self.newest.insert(file.clone(), own);
            }
        }
        Ok(())
    }

    /// 書き換える控えの番号
    pub(super) fn behind(&self, found: &Found) -> BTreeSet<usize> {
        let all = found.tasks.iter().chain(&found.stale);
        let all: Vec<_> = all
            .map(|own| (&own.file, i64::from(own.erasures)))
            .collect();
        let less = |seen: &BTreeMap<String, i64>| {
            let mut all = all.iter();
            all.any(|(file, to)| seen.get(*file).is_some_and(|at| at < to))
        };
        let seen = self.seen.iter().enumerate();
        seen.filter(|own| less(own.1)).map(|own| own.0).collect()
    }
}

/// 写しの当たった所
pub(super) struct Hit {
    /// 台帳にあれば、その資料
    pub(super) of: Option<Obj>,
    pub(super) file: String,
    pub(super) old: String,
    pub(super) spot: Spot,
}

/// 写しを調べた結果
#[derive(Default)]
pub(super) struct Found {
    /// 書き直すファイル：置く所の番号、名前、中身
    pub(super) files: Vec<(usize, String, Vec<u8>)>,
    /// 台帳とすべての控えで直す、照合値と大きさ
    pub(super) tasks: Vec<Copied>,
    /// 今の回数より前のままの控えがあるもの
    pub(super) stale: Vec<Copied>,
    pub(super) hits: Vec<Hit>,
    /// 題と要点の文章と、直したファイルから作り直した中身
    pub(super) derived: BTreeMap<Ulid, String>,
    /// 一覧に、読めない行が残っているので、書き直す
    pub(super) relists: bool,
    pub(super) elsewhere: bool,
}

impl Found {
    pub(super) fn is_empty(&self) -> bool {
        self.files.is_empty() && !self.relists
    }

    /// 控えの後の記録に書くこと。台帳に合うと認めないファイルも、書いてある途中のものと見分けるために入れる
    pub(super) fn noted(&self) -> BTreeSet<Copied> {
        let known: BTreeSet<&str> = self.tasks.iter().map(|own| &*own.file).collect();
        let rest = self.files.iter().filter(|own| !known.contains(&*own.1));
        let rest = rest.map(|(_, file, raw)| Copied {
            file: file.clone(),
            erasures: 0,
            sha256: hex(Sha256::digest(raw)),
            bytes: raw.len() as u64,
            of: Vec::new(),
        });
        self.tasks.iter().cloned().chain(rest).collect()
    }
}

type Known<'a> = (
    &'a [BTreeMap<String, Listed>; 2],
    i64,
    &'a [Option<Vec<u8>>; 2],
    Option<&'a Copied>,
);

fn unquote(own: &str) -> Option<String> {
    serde_json::from_str(own).ok()
}

/// ファイルの中身から消す。形が読めなければ、行ごとに消す
fn erased(raw: &[u8], what: Erasing) -> (Vec<u8>, Vec<Spot>, bool) {
    let quote = |own: &str| serde_json::Value::from(own).to_string();
    let text = std::str::from_utf8(raw).ok();
    if let Some(own) = text.and_then(|text| archive::erase(text, what, &unquote, &quote)) {
        return (own.text.into_bytes(), own.found, own.elsewhere);
    }
    let (mut out, mut found, mut line) = (Vec::new(), BTreeMap::<u64, u64>::new(), 1);
    for own in raw.utf8_chunks() {
        let text = own.valid();
        let new = match what {
            Erasing::Words(words) => {
                for (at, count) in words.by_line(text) {
                    *found.entry(line + at as u64).or_default() += count;
                }
                words.erase(text).0
            }
            Erasing::Bodies(_) => {
                let new = whole(text);
                if new != text {
                    *found.entry(line).or_default() += 1;
                }
                new
            }
        };
        line += text.matches('\n').count() as u64;
        out.extend(new.as_bytes());
        out.extend(own.invalid());
    }
    let found = found.into_iter().map(|(line, count)| Spot {
        line,
        count,
        old: None,
    });
    (out, found.collect(), false)
}

/// 置いてあるファイルに、消せる所の残りがあるか
pub(super) fn is_left(raw: &[u8], words: &Words) -> bool {
    erased(raw, Erasing::Words(words)).0 != raw
}

/// 一覧に、読めない行か知らない項目として残っているか。もう一つは、消せない値にあるか
pub(super) fn in_manifest(raw: &[u8], words: &Words) -> (bool, bool) {
    let (mut left, mut fixed) = (false, false);
    for line in raw.split(|own| *own == b'\n') {
        if words.is_in_bytes(line) {
            let known = std::str::from_utf8(line).ok().and_then(listed);
            match known.is_some_and(|own| words.is_in(&listed_line(&own))) {
                true => fixed = true,
                false => left = true,
            }
        }
    }
    (left, fixed)
}

/// 使用中で読めなければ断る。リンクと、普通のファイルでないものは、読まない
fn read(path: &Path) -> Result<Option<Vec<u8>>, StoreError> {
    let found = fs::symlink_metadata(path).and_then(|own| match own.is_file() {
        true => fs::read(path).map(Some),
        false => Ok(None),
    });
    match found {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(StoreError::Busy),
        Ok(own) => Ok(own),
    }
}

fn names(folder: &Path) -> Result<BTreeSet<String>, StoreError> {
    let mut all = BTreeSet::new();
    for (under, _) in FOLDERS {
        for own in super::clean::entries(&folder.join(under))? {
            let name = own.file_name().unwrap_or_default().to_string_lossy();
            let name = format!("{under}/{name}");
            all.extend(Some(name).filter(|own| archive::safe_path(own)));
        }
    }
    Ok(all)
}

impl Store {
    /// 2か所の写しを、台帳にないものも含めて調べ、直した後の中身を作る。まだ何も書かない
    pub(super) fn look_at_copies(
        &self,
        what: &What,
        ledger: &Ledger,
        lines: &[Line],
        op: Ulid,
    ) -> Result<Found, ChangeError> {
        let mut found = Found::default();
        let (staged, roots) = (self.new_copies()?, self.copy_roots());
        let paths = self.copy_roots().map(|own| own.path);
        let mut lists: [BTreeMap<String, Listed>; 2] = Default::default();
        let (how, only) = match what {
            What::Words { words, .. } => (Erasing::Words(words), None),
            What::Target(own, lines) => {
                let mut all = ledger.newest.values();
                let own = all.find(|row| row.of == *own);
                if own.is_none() && staged.is_empty() {
                    return Ok(found);
                }
                (
                    Erasing::Bodies(*lines),
                    Some(own.map_or("", |own| &own.file)),
                )
            }
        };
        let mut all = BTreeSet::new();
        for (path, list) in paths.iter().zip(&mut lists) {
            all.extend(names(path)?);
            let raw = read(&path.join(MANIFEST))?.unwrap_or_default();
            if let Some(words) = what.words() {
                let (left, fixed) = in_manifest(&raw, words);
                (found.relists, found.elsewhere) = (found.relists | left, found.elsewhere | fixed);
            }
            let text = String::from_utf8_lossy(&raw);
            let known = text.lines().filter_map(listed);
            list.extend(known.map(|own| (own.file.clone(), own)));
        }
        // ほかの操作が直したのに、今のDBが覚えていないもの。確定の前に止まったものとは見分けられないので、消す方を選ぶ
        let others = lines.iter().filter(|own| own.op != Some(op));
        let others = others.flat_map(|own| &own.copies);
        let newer = |file: &str| {
            let known = ledger.newest.get(file).map_or(0, |own| own.erasures);
            let mut all = others.clone().filter(|own| own.file == file);
            all.find(|own| i64::from(own.erasures) > known && self.has_copy(file, &own.sha256))
        };
        let is_only = |own: &str| only.is_none_or(|only| only == own);
        all.retain(|own| is_only(own) || newer(own).is_some());
        if only.is_some() && all.is_empty() {
            return Err(Reason::NothingToRedact.into());
        }
        let noted = lines.iter().flat_map(|own| &own.copies);
        let most = |file: &str| {
            let noted = noted.clone().filter(|own| own.file == file);
            let noted = noted.map(|own| i64::from(own.erasures)).max();
            noted.max(ledger.most.get(file).copied()).unwrap_or(0)
        };
        for file in all {
            let placed = [read(&paths[0].join(&file))?, read(&paths[1].join(&file))?];
            let (mut raw, newer) = (placed.clone(), newer(&file));
            for (at, name) in staged.iter().filter(|own| newer.is_some() && own.1 == file) {
                raw[*at] = read(&roots[*at].fresh.join(name))?;
            }
            // 指した写しでなければ、直してあるものを置くだけ
            let none = Erasing::Bodies(Some((0, 0)));
            let how = if is_only(&file) { how } else { none };
            let known = (&lists, most(&file), &placed, newer);
            self.look_at_copy(&file, raw, how, ledger, known, &mut found)?;
        }
        if matches!(what, What::Target(_, Some(_))) && found.hits.is_empty() {
            return Err(Reason::NothingToRedact.into());
        }
        let late = |own: &&Row| {
            let less = |seen: &BTreeMap<String, i64>| {
                seen.get(&own.file).is_some_and(|at| *at < own.erasures)
            };
            ledger.seen.iter().any(less) && !found.tasks.iter().any(|task| task.file == own.file)
        };
        let stale = ledger.newest.values().filter(late).map(Row::copied);
        found.stale = stale.collect::<Result<_, _>>()?;
        Ok(found)
    }

    /// 一つのファイルの、2か所の中身 `raw`。`lists` は一覧、`most` は消した回数の最も大きいもの。`placed` は、今置いてあるもので、
    /// `newer` は、台帳より新しい記録の行
    fn look_at_copy(
        &self,
        file: &str,
        raw: [Option<Vec<u8>>; 2],
        how: Erasing,
        ledger: &Ledger,
        (lists, most, placed, newer): Known,
        found: &mut Found,
    ) -> Result<(), ChangeError> {
        let new = raw
            .each_ref()
            .map(|own| own.as_ref().map(|own| erased(own, how)));
        found.elsewhere |= new.iter().flatten().any(|own| own.2);
        let changed = [0, 1].map(|at| match (&placed[at], &new[at]) {
            (Some(was), Some(new)) => new.0 != *was,
            _ => false,
        });
        if changed == [false; 2] {
            return Ok(());
        }
        let row = ledger.newest.get(file);
        let sums = raw
            .each_ref()
            .map(|own| own.as_ref().map(|own| hex(Sha256::digest(own))));
        let same = |at: usize| {
            let known = match row {
                _ if newer.is_some() => newer.map(|own| &own.sha256),
                Some(own) => Some(&own.sha256),
                None => lists[at].get(file).map(|own| &own.sha256),
            };
            known.is_some() && sums[at].as_ref() == known
        };
        let base = [0, 1].into_iter().find(|at| same(*at));
        let whole = base.and_then(|at| Some((new[at].as_ref()?, raw[at].as_ref()?, changed[at])));
        if let Some((own, was, erases)) = whole {
            for (at, changed) in changed.into_iter().enumerate() {
                // 台帳と違うものは、直しても合うとは認めない。台帳のとおりのものを直して、替える
                if changed || (erases && same(at)) {
                    let raw = if erases { &own.0 } else { was };
                    found.files.push((at, file.into(), raw.clone()));
                }
            }
            if erases {
                let sha256 = hex(Sha256::digest(&own.0));
                let task = Copied {
                    file: file.into(),
                    erasures: (most + 1).try_into().map_err(|_| broken())?,
                    sha256: sha256.clone(),
                    bytes: own.0.len() as u64,
                    of: ledger.of.get(file).into_iter().flatten().copied().collect(),
                };
                if let Some(row) = row {
                    let own = checked(row, &own.0, &task)?;
                    for [title, summary] in ledger.derived.get(file).into_iter().flatten() {
                        found.derived.insert(*title, own.title.clone());
                        found.derived.insert(*summary, own.summary.clone());
                    }
                }
                found.tasks.push(task);
            }
        } else {
            for at in (0..2).filter(|at| changed[*at]) {
                let raw = new[at].as_ref().map(|own| own.0.clone());
                found.files.push((at, file.into(), raw.unwrap_or_default()));
            }
        }

        // 2か所の同じ行は、一度だけ数える
        let mut spots: BTreeMap<u64, Spot> = BTreeMap::new();
        for own in new.iter().flatten().flat_map(|own| &own.1) {
            let known = spots.entry(own.line).or_insert_with(|| own.clone());
            known.count = known.count.max(own.count);
        }
        let old = match row {
            Some(own) => own.old.clone(),
            None => old_of(file, raw.iter().flatten(), lists),
        };
        found.hits.extend(spots.into_values().map(|spot| Hit {
            of: row.map(|own| own.of),
            file: file.into(),
            old: old.clone(),
            spot,
        }));
        Ok(())
    }

    /// 直した写しを置く
    pub(super) fn finish_copies(&self, conn: &Connection) -> Result<(), StoreError> {
        let held = crate::archive::held(conn)?.into_iter();
        let ledger: Vec<Listed> = held.map(|own| own.listed).collect();
        let erased = tasks(conn)?.into_iter();
        let erased = erased.map(|own| (own.file, (own.sha256, own.bytes)));
        Ok(self.place_copies(&ledger, &erased.collect())?)
    }

    /// 控えから戻した写し `tx` の台帳を、今の台帳か記録にある値のうち、実際のファイルと合うものにする。変えた資料を返す
    pub(crate) fn settle_copies(
        &self,
        tx: &Connection,
        live: Option<&Connection>,
        lines: &[Line],
    ) -> Result<Vec<Obj>, StoreError> {
        let now = live.map(rows).transpose()?.unwrap_or_default();
        let now = now.iter().map(Row::copied).collect::<Result<Vec<_>, _>>()?;
        let mut changed = Vec::new();
        for own in rows(tx)? {
            let same =
                |one: &&Copied| one.file == own.file && i64::from(one.erasures) > own.erasures;
            let mut all: Vec<&Copied> = now.iter().filter(same).collect();
            all.extend(lines.iter().flat_map(|own| &own.copies).filter(same));
            all.sort_by_key(|own| std::cmp::Reverse(own.erasures));
            if all.is_empty() {
                continue;
            }
            let fits = |own: &&&Copied| self.has_copy(&own.file, &own.sha256);
            let left = || {
                now.iter()
                    .find(same)
                    .filter(|_| !self.has_copy(&own.file, &own.sha256))
            };
            if let Some(to) = all.iter().find(fits).copied().or_else(left) {
                fix(tx, to)?;
                changed.push(own.of);
            }
        }
        Ok(changed)
    }

    /// 戻した後に続ける、写しの片付けを入れる。書いてある途中の写しは、記録にあるものだけを使う。片付けが要るかを返す
    pub(super) fn continue_copies(
        &self,
        tx: &Connection,
        live: Option<&Connection>,
        lines: &[Line],
    ) -> Result<bool, StoreError> {
        let mut all: Vec<Copied> = Vec::new();
        for own in rows(tx)?.iter().filter(|own| own.erasures > 0) {
            all.push(own.copied()?);
        }
        if let Some(live) = live {
            all.extend(tasks(live)?);
        }
        let noted = || lines.iter().flat_map(|own| &own.copies);
        // 戻した内容にないファイルも、ほかの控えにはある。今のDBが古い写しに替わっていれば、戻す前に残した控えにも
        let known: BTreeSet<_> = all.iter().map(|own| own.file.clone()).collect();
        let live_rows = live.map(rows).transpose()?.unwrap_or_default();
        let done = |own: &Copied| {
            let mut all = live_rows.iter().filter(|one| one.file == own.file);
            all.any(|one| one.erasures >= own.erasures.into())
        };
        let rest = noted().filter(|own| own.erasures > 0 && !known.contains(&own.file));
        let rest = rest.filter(|own| !done(own) && self.has_copy(&own.file, &own.sha256));
        all.extend(rest.cloned());
        add_tasks(tx, &all)?;
        let roots = self.copy_roots();
        let new = self.new_copies()?;
        let is_noted = |(at, file): &(usize, String)| {
            let path = roots[*at].fresh.join(file);
            let mut noted = noted().filter(|own| own.file == *file);
            noted.any(|own| state(&path, &own.sha256) == State::Same)
        };
        let mut waits = live.map(waits).transpose()? == Some(true);
        if !waits && !new.iter().all(is_noted) {
            // 記録に書く前に止まったもの
            self.clear_new_copies()?;
        } else {
            waits |= !new.is_empty();
        }
        // 置き終えて、一覧を書く前に止まったかもしれない。一覧は、何度書いても同じ
        waits |= !all.is_empty();
        if waits {
            wait(tx)?;
        }
        Ok(waits)
    }
}

/// 直したファイルを、`archive add` と同じ決まりで読み戻す
fn checked(row: &Row, raw: &[u8], to: &Copied) -> Result<Checked, ChangeError> {
    let folder = row.file.split('/').next().unwrap_or_default();
    let listed = Listed {
        file: row.file.clone(),
        archive: folder.into(),
        old: row.old.clone(),
        records: row.records,
        bytes: to.bytes,
        sha256: to.sha256.clone(),
    };
    let own = archive::check(&listed, raw, &to.sha256, &unquote, true);
    own.map_err(|_| Reason::CannotRedact.into())
}

/// 台帳にない写しの、旧い参照
fn old_of<'a>(
    file: &str,
    raw: impl Iterator<Item = &'a Vec<u8>>,
    lists: &[BTreeMap<String, Listed>; 2],
) -> String {
    let head = |raw: &Vec<u8>| {
        let own = archive::read(std::str::from_utf8(raw).ok()?, &unquote).ok()?;
        own.head.get("old").filter(|own| !own.is_empty()).cloned()
    };
    let listed = || {
        lists
            .iter()
            .find_map(|own| Some(own.get(file)?.old.clone()))
    };
    let named = || {
        let (folder, name) = file.split_once('/').unwrap_or_default();
        format!(
            "{}/{}",
            folder.replace('-', ":"),
            name.trim_end_matches(".md")
        )
    };
    { raw }.find_map(head).or_else(listed).unwrap_or_else(named)
}

/// 台帳の行を直し、その資料の、操作の入力の照合値を消す
pub(super) fn fix(conn: &Connection, to: &Copied) -> Result<(), StoreError> {
    let sql = "UPDATE source_files SET sha256 = ?2, bytes = ?3, erasures = ?4
               WHERE erasures < ?4 AND name IN (SELECT id FROM texts WHERE body = 'archive/' || ?1
                                                AND field = 'file_name')";
    conn.execute(sql, (&to.file, &to.sha256, to.bytes, to.erasures))?;
    for own in rows(conn)?.iter().filter(|own| own.file == to.file) {
        forget_input(conn, own.of)?;
    }
    Ok(())
}

/// 控えの台帳で直すもの
pub(super) fn tasks(conn: &Connection) -> Result<Vec<Copied>, StoreError> {
    let sql = "SELECT file, erasures, sha256, bytes FROM copying";
    gather(conn, sql, [], |row| {
        Ok(Copied {
            file: row.get(0)?,
            erasures: row.get(1)?,
            sha256: row.get(2)?,
            bytes: unsigned(row, 3)?,
            of: Vec::new(),
        })
    })
}

pub(super) fn add_tasks(conn: &Connection, all: &[Copied]) -> Result<(), StoreError> {
    for own in all {
        let sql = "INSERT INTO copying(file, erasures, sha256, bytes) VALUES (?1, ?2, ?3, ?4)
                   ON CONFLICT(file) DO UPDATE SET erasures = ?2, sha256 = ?3, bytes = ?4
                   WHERE erasures < ?2";
        conn.execute(sql, (&own.file, own.erasures, &own.sha256, own.bytes))?;
    }
    Ok(())
}

/// 直した写しを、まだ置いていないとする
pub(super) fn wait(conn: &Connection) -> Result<(), StoreError> {
    let sql = "INSERT OR IGNORE INTO unpacked(what) VALUES ('archive')";
    conn.execute(sql, [])?;
    Ok(())
}

pub(super) fn waits(conn: &Connection) -> Result<bool, StoreError> {
    let sql = "SELECT 1 FROM unpacked WHERE what = 'archive'";
    Ok(conn.prepare_cached(sql)?.exists([])?)
}

/// 控え `conn` を作った後に、控えのファイルの中で直した写しの資料
pub(crate) fn copied_since(conn: &Connection) -> Result<Vec<Obj>, StoreError> {
    let known: BTreeSet<_> = tasks(conn)?.into_iter().map(|own| own.file).collect();
    let all = rows(conn)?.into_iter();
    Ok(all
        .filter(|own| known.contains(&own.file))
        .map(|own| own.of)
        .collect())
}
