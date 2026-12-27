//! 廃止した製品の記録の写しのファイル。渡されたフォルダを読んで調べる所、`ocean/archive/` と `backups/archive/` に
//! 同じものを置く所、台帳と比べる所（`docs/detail.md` の7章）。

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use kbp_rules::archive::{self, Added, Checked, FOLDERS, Fault, Held, Listed, MANIFEST, Sort};
use kbp_rules::archive::{MOST_BYTES, MOST_FAULTS};
use kbp_rules::change::Request;
use kbp_rules::ids::Ulid;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::visibility::{Ai, Reader, Scope};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::change::{broken, id};
use crate::changes::unsigned;
use crate::config::sync_folder;
use crate::{ChangeError, Done, Index, Store, StoreError, scopes};

/// 置く2か所。データの領域のフォルダから見た名前
pub const ORIGINAL: &str = "ocean/archive";
pub const SECOND: &str = "ocean/backups/archive";

#[derive(Debug)]
pub enum CopyError {
    /// 写しか、置いてあるファイルが合わない。何も入れていない
    Faults(Vec<Fault>),
    Change(ChangeError),
}

impl From<io::Error> for CopyError {
    fn from(error: io::Error) -> Self {
        Self::Change(error.into())
    }
}

/// ファイルがないか、照合値が違うので、索引に入れられなかった写し
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Damaged {
    pub obj: Obj,
    pub ai: Ai,
    pub file: String,
}

/// 台帳と合わないファイル
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Differ {
    pub obj: Obj,
    pub value: Scope,
    pub file: String,
    /// [`ORIGINAL`] か [`SECOND`]
    pub place: &'static str,
    /// ないのではなく、中身が違う
    pub changed: bool,
    /// もう一方は、台帳のとおりにある
    pub intact: bool,
}

#[derive(Debug, Default)]
pub struct Verified {
    /// 読む相手に送れる写しの数
    pub checked: usize,
    pub differ: Vec<Differ>,
    /// 置き場所と、台帳にない名前。人にだけ返す
    pub unlisted: Vec<(&'static str, String)>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum State {
    Missing,
    Same,
    Differs,
}

pub(crate) struct Root {
    name: &'static str,
    pub(crate) path: PathBuf,
    /// 書き終える前のファイルを置く所。途中で止まって残っても、次に入れるときに消す
    pub(crate) staging: PathBuf,
    /// 本文を消した後のファイル。DBを書いてから、`path` へ動かす
    pub(crate) fresh: PathBuf,
    differs: &'static str,
}

pub(crate) fn hex(digest: impl AsRef<[u8]>) -> String {
    let all = digest.as_ref().iter();
    all.map(|own| format!("{own:02x}")).collect()
}

pub(crate) fn state(path: &Path, sha256: &str) -> State {
    let found = || -> io::Result<State> {
        if !fs::symlink_metadata(path)?.is_file() {
            return Ok(State::Differs);
        }
        let mut file = File::open(path)?;
        let (mut sum, mut part) = (Sha256::new(), vec![0; 1 << 16]);
        loop {
            match file.read(&mut part)? {
                0 => break,
                size => sum.update(&part[..size]),
            }
        }
        Ok(match hex(sum.finalize()) == sha256 {
            true => State::Same,
            false => State::Differs,
        })
    };
    found().unwrap_or_else(|error| match error.kind() {
        ErrorKind::NotFound => State::Missing,
        _ => State::Differs,
    })
}

/// リンクでない普通のファイルを、上限まで読む。読めない訳を返す
fn read_plain(path: &Path) -> Result<Vec<u8>, &'static str> {
    let unread = "読めない";
    let found = fs::symlink_metadata(path).map_err(|_| "ファイルがないか、読めない")?;
    if !found.is_file() {
        return Err("普通のファイルではない（リンクは入れられない）");
    }
    let mut raw = Vec::new();
    let file = File::open(path).map_err(|_| unread)?;
    let read = file.take(MOST_BYTES + 1).read_to_end(&mut raw);
    read.map_err(|_| unread)?;
    match raw.len() as u64 > MOST_BYTES {
        true => Err("16MBを超える"),
        false => Ok(raw),
    }
}

pub(crate) fn listed(line: &str) -> Option<Listed> {
    let own: Value = serde_json::from_str(line).ok()?;
    let text = |name: &str| own[name].as_str().map(String::from);
    Some(Listed {
        file: text("file")?,
        archive: text("archive")?,
        old: text("old")?,
        records: own["records"].as_u64()?,
        bytes: own["bytes"].as_u64()?,
        sha256: text("sha256")?,
    })
}

pub(crate) fn listed_line(own: &Listed) -> String {
    let line = json!({"file": own.file, "archive": own.archive, "old": own.old,
                      "records": own.records, "bytes": own.bytes, "sha256": own.sha256});
    format!("{line}\n")
}

/// `folder` の中のファイルの名前。リンクと、決まった所にないものは、訳と一緒に `odd` に入れる
fn walk(folder: &Path, odd: &mut Vec<(String, &'static str)>) -> io::Result<BTreeSet<String>> {
    let entries = |folder: &Path| match fs::read_dir(folder) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        found => found?.collect::<io::Result<Vec<_>>>(),
    };
    let link = "リンクは入れられない";
    let (mut files, extra) = (BTreeSet::new(), "一覧にない");
    for own in entries(folder)? {
        let (name, kind) = (
            own.file_name().to_string_lossy().into_owned(),
            own.file_type()?,
        );
        if kind.is_symlink() {
            odd.push((name, link));
        } else if kind.is_dir() && FOLDERS.iter().any(|own| own.0 == name) {
            for own in entries(&folder.join(&name))? {
                let kind = own.file_type()?;
                let name = format!("{name}/{}", own.file_name().to_string_lossy());
                match (kind.is_symlink(), kind.is_file()) {
                    (true, _) => odd.push((name, link)),
                    (_, true) => _ = files.insert(name),
                    _ => odd.push((name, extra)),
                }
            }
        } else if kind.is_dir() {
            if !entries(&folder.join(&name))?.is_empty() {
                odd.push((name, extra));
            }
        } else if !(kind.is_file() && name == MANIFEST) {
            odd.push((name, extra));
        }
    }
    Ok(files)
}

/// 渡されたフォルダの、一覧と全部のファイルを調べる。中身は、1ファイルずつ読んで、持ち続けない
pub fn read_copies(place: &Path, secret_checked: bool) -> Result<Vec<Checked>, Vec<Fault>> {
    let whole = |why| Vec::from([Fault::new(None, Sort::Broken, why)]);
    if !fs::metadata(place).is_ok_and(|own| own.is_dir()) {
        return Err(whole("写しのフォルダがないか、読めない"));
    }
    let raw = read_plain(&place.join(MANIFEST));
    let raw = raw.map_err(|_| whole("一覧（manifest.jsonl）がないか、読めない"))?;
    let text = String::from_utf8(raw).map_err(|_| whole("一覧がUTF-8でない"))?;
    let mut all = Vec::new();
    for (line, at) in text.lines().zip(1..) {
        if !line.trim().is_empty() {
            let unread = || {
                let mut own = Fault::new(Some(MANIFEST), Sort::Broken, "行の形が違う");
                own.line = Some(at);
                Vec::from([own])
            };
            all.push(listed(line).ok_or_else(unread)?);
        }
    }
    let mut faults = archive::check_manifest(&all);
    let mut odd = Vec::new();
    let found = walk(place, &mut odd).map_err(|_| whole("写しのフォルダを読めない"))?;
    faults.extend(odd.iter().map(|own| Fault::broken(&own.0, own.1)));
    let named: BTreeSet<&str> = all.iter().map(|own| &*own.file).collect();
    let extra = found.iter().filter(|own| !named.contains(&***own));
    faults.extend(extra.map(|own| Fault::broken(own, "一覧にない")));
    let mut checked = Vec::new();
    let unquote = |own: &str| serde_json::from_str::<String>(own).ok();
    for own in all.iter().filter(|own| archive::safe_path(&own.file)) {
        if faults.len() >= MOST_FAULTS {
            break;
        }
        if !found.contains(&own.file) {
            faults.push(Fault::broken(&own.file, "ファイルがない"));
            continue;
        }
        match read_plain(&place.join(&own.file)) {
            Err(why) => faults.push(Fault::broken(&own.file, why)),
            Ok(raw) => {
                let sha256 = hex(Sha256::digest(&raw));
                match archive::check(own, &raw, &sha256, &unquote, secret_checked) {
                    Ok(own) => checked.push(own),
                    Err(found) => faults.extend(found),
                }
            }
        }
    }
    if faults.is_empty() && checked.is_empty() {
        return Err(whole("一覧に、何もない"));
    }
    faults.truncate(MOST_FAULTS);
    match faults.is_empty() {
        true => Ok(checked),
        false => Err(faults),
    }
}

/// 台帳の写しのファイルを読む。`folder` は `ocean/`、`name` は台帳のファイルの名前（`archive/<一覧のパス>`）。
/// ないか、照合値が違えば `None`
pub(crate) fn copy_text(folder: &Path, name: &str, sha256: &str) -> Option<String> {
    let file = name.strip_prefix("archive/")?;
    if !archive::safe_path(file) {
        return None;
    }
    let raw = read_plain(&folder.join(name)).ok()?;
    let same = hex(Sha256::digest(&raw)) == sha256;
    same.then(|| String::from_utf8(raw).ok()).flatten()
}

/// 台帳にある写しの全部
pub(crate) fn held(conn: &Connection) -> Result<Vec<Held>, StoreError> {
    let sql = "SELECT v.id, old.body, name.body, f.sha256, f.bytes, v.records
               FROM source_versions AS v
               JOIN source_files AS f ON f.id = v.id AND f.version = v.version
               JOIN texts AS old ON old.id = v.old JOIN texts AS name ON name.id = f.name
               WHERE v.class = 'archive' ORDER BY v.id";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query([])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let own: Ulid = id(row, 0)?;
        let obj = Obj::new(Kind::Source, own, Some(1)).ok_or_else(broken)?;
        let name: String = row.get(2)?;
        let file = name.strip_prefix("archive/").ok_or_else(broken)?;
        let folder = file.split('/').next().unwrap_or_default();
        all.push(Held {
            id: own,
            listed: Listed {
                file: file.into(),
                archive: folder.into(),
                old: row.get(1)?,
                records: unsigned(row, 5)?,
                bytes: unsigned(row, 4)?,
                sha256: row.get(3)?,
            },
            value: scopes::value(conn, obj)?.ok_or_else(broken)?,
        });
    }
    Ok(all)
}

/// フォルダか、まだない
fn folder_or_none(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(own) => own.is_dir(),
        Err(error) => error.kind() == ErrorKind::NotFound,
    }
}

/// 書き終えて記憶装置に届けてから、決まった名前に変える。名前の変化は、後で [`sync_names`] が届ける
fn put(root: &Root, to: &str, raw: &[u8]) -> io::Result<()> {
    let staged = root.staging.join("writing");
    let mut file = File::create(&staged)?;
    file.write_all(raw)?;
    file.sync_all()?;
    drop(file);
    #[cfg(test)]
    crate::stop::at("archive:staged");
    let to = root.path.join(to);
    let parent = to.parent().unwrap_or(&root.path);
    fs::create_dir_all(parent)?;
    fs::rename(&staged, &to)
}

/// 置いた名前と、作ったフォルダの名前を、記憶装置に届ける。1件ごとには行わず、全部を置いた後に一度だけ行う。
/// 前に止まって、置いただけになっている名前も届くように、何も置かなかったときも行う
fn sync_names(root: &Root) -> io::Result<()> {
    let folders = FOLDERS.iter().map(|own| root.path.join(own.0));
    for own in folders.filter(|own| own.is_dir()) {
        sync_folder(&own)?;
    }
    sync_folder(&root.path)?;
    root.path.parent().map_or(Ok(()), sync_folder)
}

/// その場所にある写しの全部の一覧を、置き換える。台帳にないファイルの行も、前の一覧にあれば残す。
/// 控えから戻して台帳から消えた写しを、もう一度入れられるようにするため
///
/// `erased` は、本文を消したファイルの、今の照合値と大きさ。台帳にないものの行を直す
fn list_files(
    root: &Root,
    ledger: &[Listed],
    erased: &BTreeMap<String, (String, u64)>,
) -> io::Result<()> {
    let before = read_plain(&root.path.join(MANIFEST)).unwrap_or_default();
    let before = String::from_utf8_lossy(&before);
    let before = before.lines().filter_map(listed);
    let before = before.filter(|own| archive::safe_path(&own.file));
    let before = before.map(|own| match erased.get(&own.file).cloned() {
        Some((sha256, bytes)) => Listed {
            sha256,
            bytes,
            ..own
        },
        None => own,
    });
    let mut all: BTreeMap<String, Listed> = before.map(|own| (own.file.clone(), own)).collect();
    all.extend(ledger.iter().map(|own| (own.file.clone(), own.clone())));
    let there = all
        .values()
        .filter(|own| root.path.join(&own.file).is_file());
    let text: String = there.map(listed_line).collect();
    put(root, MANIFEST, text.as_bytes())
}

impl Store {
    pub(crate) fn copy_roots(&self) -> [Root; 2] {
        let root = |name, under: &Path, differs| Root {
            name,
            path: under.join("archive"),
            staging: under.join("archive.part"),
            fresh: under.join("archive.new"),
            differs,
        };
        let first = "ocean/archive に置いてあるファイルの中身が違う。書き換えずに断る";
        let second = "ocean/backups/archive に置いてあるファイルの中身が違う。書き換えずに断る";
        [
            root(ORIGINAL, &self.folder, first),
            root(SECOND, &self.backups, second),
        ]
    }

    /// 2か所にファイルを置き、一覧を置き換える。`write` が偽なら、食い違いを調べるだけ
    fn place(&self, from: &Path, added: &Added, write: bool) -> Result<(), CopyError> {
        let roots = self.copy_roots();
        for root in &roots {
            let folders = FOLDERS.iter().map(|own| root.path.join(own.0));
            if !folders
                .chain([root.path.clone()])
                .all(|own| folder_or_none(&own))
            {
                let why = "写しの置き場所が、フォルダではない";
                return Err(CopyError::Faults(vec![Fault::new(
                    None,
                    Sort::Conflict,
                    why,
                )]));
            }
        }
        let (mut faults, mut wanted) = (Vec::new(), Vec::new());
        for own in &added.placing {
            let mut missing = Vec::new();
            for root in &roots {
                match state(&root.path.join(&own.to), &own.sha256) {
                    State::Missing => missing.push(root),
                    State::Same => {}
                    State::Differs => {
                        faults.push(Fault::new(Some(&own.to), Sort::Conflict, root.differs));
                    }
                }
            }
            if !missing.is_empty() {
                wanted.push((own, missing));
            }
        }
        if !faults.is_empty() {
            faults.truncate(MOST_FAULTS);
            return Err(CopyError::Faults(faults));
        }
        if !write {
            return Ok(());
        }
        for root in &roots {
            match fs::remove_dir_all(&root.staging) {
                Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
                _ => fs::create_dir_all(&root.staging)?,
            }
        }
        for (own, missing) in wanted {
            let changed = |why| CopyError::Faults(vec![Fault::broken(&own.from, why)]);
            let raw = read_plain(&from.join(&own.from)).map_err(changed)?;
            if hex(Sha256::digest(&raw)) != own.sha256 {
                return Err(changed("調べた後で、中身が変わった"));
            }
            for root in missing {
                put(root, &own.to, &raw)?;
                #[cfg(test)]
                crate::stop::at("archive:placed");
            }
        }
        for root in &roots {
            list_files(root, &added.all, &BTreeMap::new())?;
            #[cfg(test)]
            crate::stop::at("archive:listed");
            sync_names(root)?;
            // 残っても、次に入れるときに消す
            let _ = fs::remove_dir(&root.staging);
        }
        Ok(())
    }

    /// 前に消し始めて、確定しなかった写しと、入れる途中のものを消す
    pub(crate) fn clear_new_copies(&self) -> io::Result<()> {
        for root in &self.copy_roots() {
            for own in [&root.fresh, &root.staging] {
                match fs::remove_dir_all(own) {
                    Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// 本文を消したファイルを、確定する前に、別のフォルダに書いて届ける。`files` は、置く所の番号と、名前と、中身
    pub(crate) fn stage_copies(&self, files: &[(usize, String, Vec<u8>)]) -> io::Result<()> {
        self.clear_new_copies()?;
        let roots = self.copy_roots();
        for (at, name, raw) in files {
            let to = roots[*at].fresh.join(name);
            let parent = to.parent().unwrap_or(&roots[*at].fresh);
            fs::create_dir_all(parent)?;
            let mut file = File::create(&to)?;
            file.write_all(raw)?;
            file.sync_all()?;
            sync_folder(parent)?;
        }
        for root in roots.iter().filter(|own| own.fresh.is_dir()) {
            sync_folder(&root.fresh)?;
            root.fresh.parent().map_or(Ok(()), sync_folder)?;
        }
        Ok(())
    }

    /// 書いてある、消した後の写し。置く所の番号と名前
    pub(crate) fn new_copies(&self) -> io::Result<Vec<(usize, String)>> {
        let mut all = Vec::new();
        for (at, root) in self.copy_roots().iter().enumerate() {
            let found = walk(&root.fresh, &mut Vec::new())?;
            all.extend(found.into_iter().map(|own| (at, own)));
        }
        Ok(all)
    }

    /// [`Self::stage_copies`] で書いたものを決まった名前に変え、一覧を置き換える。何度行っても同じ
    pub(crate) fn place_copies(
        &self,
        ledger: &[Listed],
        erased: &BTreeMap<String, (String, u64)>,
    ) -> io::Result<()> {
        let roots = self.copy_roots();
        for (at, name) in self.new_copies()? {
            let to = roots[at].path.join(&name);
            fs::create_dir_all(to.parent().unwrap_or(&roots[at].path))?;
            fs::rename(roots[at].fresh.join(&name), to)?;
            #[cfg(test)]
            crate::stop::at("redact:placed");
        }
        for root in roots.iter().filter(|own| own.path.is_dir()) {
            fs::create_dir_all(&root.staging)?;
            list_files(root, ledger, erased)?;
            #[cfg(test)]
            crate::stop::at("redact:listed");
            sync_names(root)?;
        }
        self.clear_new_copies()
    }

    /// `file` が、置いてあるものか、消した後のものの、どれかと同じか
    pub(crate) fn has_copy(&self, file: &str, sha256: &str) -> bool {
        let mut all = self
            .copy_roots()
            .into_iter()
            .flat_map(|own| [own.path, own.fresh]);
        archive::safe_path(file) && all.any(|own| state(&own.join(file), sha256) == State::Same)
    }

    /// 写しを入れる。ファイルを先に置き、DBを後で書く。途中で止まれば、同じフォルダをもう一度入れると続きになる。
    /// `read` は、`from` を [`read_copies`] で調べた結果。合わなければ、再送でないことを確かめてから断る
    #[allow(clippy::too_many_arguments, reason = "呼ぶ所は一つ")]
    pub fn add_copies(
        &self,
        request: &Request,
        input: &Value,
        from: &Path,
        read: Result<Vec<Checked>, Vec<Fault>>,
        ids: &mut dyn FnMut() -> Ulid,
        value: &Scope,
    ) -> Result<Done, CopyError> {
        let mut failed = None;
        let done = self.change(request, input, |now| {
            let added = read
                .map_err(CopyError::Faults)
                .and_then(|incoming| {
                    let held = held(now.tx).map_err(|own| CopyError::Change(own.into()))?;
                    let added = archive::add(ids, &incoming, held, value);
                    added.map_err(CopyError::Faults)
                })
                .and_then(|added| {
                    self.place(from, &added, !request.dry_run)?;
                    Ok(added)
                });
            added.map(|own| own.outcome).map_err(|own| {
                failed = Some(own);
                ChangeError::from(Reason::CopiesRefused)
            })
        });
        done.map_err(|own| failed.unwrap_or(CopyError::Change(own)))
    }

    /// 台帳の写しのファイルの中身。ないか、照合値が違えば `None`
    pub fn copy_text(&self, name: &str, sha256: &str) -> Option<String> {
        copy_text(&self.folder, name, sha256)
    }

    /// 台帳にある写しの全部
    pub fn held_copies(&self) -> Result<Vec<Held>, StoreError> {
        self.read_until(self.deadline(), |tx| held(tx))
    }

    /// 索引を台帳の写しに合わせる。読むのは、足りないものだけで、`again` なら全部。読めなかったものを返し、前に
    /// 入れた分は残す
    pub fn index_copies(
        &self,
        index: &mut Index,
        all: &[Held],
        again: bool,
    ) -> Result<Vec<Damaged>, StoreError> {
        let have = index.copies()?;
        let known: BTreeSet<Ulid> = all.iter().map(|own| own.id).collect();
        let gone: Vec<Ulid> = have
            .keys()
            .filter(|own| !known.contains(own))
            .copied()
            .collect();
        index.drop_copies(&gone)?;
        let [original, _] = self.copy_roots();
        let unquote = |own: &str| serde_json::from_str::<String>(own).ok();
        let mut damaged = Vec::new();
        for own in all {
            let sha256 = &own.listed.sha256;
            if !again && have.get(&own.id).is_some_and(|have| have.sha256 == *sha256) {
                continue;
            }
            let raw = read_plain(&original.path.join(&own.listed.file)).ok();
            let raw = raw.filter(|raw| hex(Sha256::digest(raw)) == *sha256);
            let text = raw.and_then(|raw| String::from_utf8(raw).ok());
            match text.and_then(|text| archive::sections(&text, &unquote)) {
                Some(sections) => index.put_copy(own.id, sha256, &sections)?,
                None => damaged.push(Damaged {
                    obj: Obj::new(Kind::Source, own.id, Some(1)).ok_or_else(broken)?,
                    ai: own.value.ai.clone(),
                    file: own.listed.file.clone(),
                }),
            }
        }
        Ok(damaged)
    }

    /// 台帳にある写しを、2か所のファイルと比べる。送れない写しは、読まない（かかる時間から分からないように）
    pub fn verify_copies(&self, reader: &Reader) -> Result<Verified, StoreError> {
        let mut all = self.read_until(self.deadline(), |tx| held(tx))?;
        all.retain(|own| own.value.ai.readable_by(reader));
        let roots = self.copy_roots();
        let mut found = Verified {
            checked: all.len(),
            ..Verified::default()
        };
        for own in &all {
            let file = &own.listed.file;
            let states = roots
                .each_ref()
                .map(|root| state(&root.path.join(file), &own.listed.sha256));
            for (at, root) in roots.iter().enumerate() {
                if states[at] != State::Same {
                    found.differ.push(Differ {
                        obj: Obj::new(Kind::Source, own.id, Some(1)).ok_or_else(broken)?,
                        value: own.value.clone(),
                        file: file.clone(),
                        place: root.name,
                        changed: states[at] == State::Differs,
                        intact: states[1 - at] == State::Same,
                    });
                }
            }
        }
        if *reader == Reader::Human {
            let known: BTreeSet<&str> = all.iter().map(|own| &*own.listed.file).collect();
            for root in &roots {
                let mut odd = Vec::new();
                let files = walk(&root.path, &mut odd)?;
                let files = files.into_iter().chain(odd.into_iter().map(|own| own.0));
                for own in files.filter(|own| !known.contains(&**own)) {
                    let name = archive::shown(&own).unwrap_or("（名前を示せない）");
                    found.unlisted.push((root.name, name.into()));
                }
            }
        }
        Ok(found)
    }
}
