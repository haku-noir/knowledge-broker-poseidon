//! Git から読んで、決まりに当てる。作業フォルダのファイルは読まない。

use crate::git::{self, Objects};
use repo_guard::{Config, Rules, parse_words};
use std::collections::HashSet;

pub struct Entry {
    mode: String,
    oid: String,
    path: String,
}

/// `ls-files --stage` と `ls-tree` の「モード … 番号 …\tパス」を読む。
fn entries(args: &[&str], tree: bool) -> Result<Vec<Entry>, String> {
    let bad = || "一覧を読めない（UTF-8でない名前か、解決していない衝突がある）".to_string();
    let out = String::from_utf8(git::read(args)?).map_err(|_| bad())?;
    out.split_terminator('\0')
        .map(|record| {
            let (meta, path) = record.split_once('\t').ok_or_else(bad)?;
            let fields: Vec<&str> = meta.split(' ').collect();
            let [mode, second, third] = fields[..] else {
                return Err(bad());
            };
            // ls-files は「番号 段」、ls-tree は「種類 番号」。
            let oid = if tree { third } else { second };
            if !tree && third != "0" {
                return Err(bad());
            }
            Ok(Entry {
                mode: mode.into(),
                oid: oid.into(),
                path: path.into(),
            })
        })
        .collect()
}

pub fn index() -> Result<Vec<Entry>, String> {
    entries(
        &["ls-files", "-z", "--stage", "--full-name", "--", ":/"],
        false,
    )
}

fn tree(rev: &str) -> Result<Vec<Entry>, String> {
    entries(&["ls-tree", "-r", "-z", "--full-tree", rev], true)
}

fn commit_id(rev: &str) -> Result<String, String> {
    git::line(&[
        "rev-parse",
        "--verify",
        "--end-of-options",
        &format!("{rev}^{{commit}}"),
    ])
}

/// 索引にある道具のソースを、`(パス, 中身)` の一覧と突き合わせる（G10）。
pub fn same_sources(home: &str, sources: &[(&str, &str)]) -> Result<bool, String> {
    let mut objects = Objects::open()?;
    let mut matched = 0;
    for entry in index()? {
        let Some(rest) = entry.path.strip_prefix(home) else {
            continue;
        };
        if rest != "Cargo.toml" && rest != "build.rs" && !rest.starts_with("src/") {
            continue;
        }
        let staged = String::from_utf8_lossy(&objects.get(&entry.oid)?).replace('\r', "");
        if !sources
            .iter()
            .any(|(path, text)| *path == rest && text.replace('\r', "") == staged)
        {
            return Ok(false);
        }
        matched += 1;
    }
    Ok(matched == sources.len())
}

/// Git がコミット文から消す行を空にする。消すか分からない行は残して調べる。
fn cleaned(message: &str) -> Result<String, String> {
    // 編集しないとき、Git はフックに GIT_EDITOR=: を渡し、既定ではコメント行を残す。
    let edited = std::env::var("GIT_EDITOR").map_or(true, |editor| editor != ":");
    let mode = git::config("commit.cleanup")?;
    let mode = mode.as_deref().unwrap_or("default");
    let mark = match git::config("core.commentString")? {
        Some(mark) => mark,
        None => git::config("core.commentChar")?.unwrap_or_else(|| "#".into()),
    };
    if mark == "auto" {
        return Ok(message.to_string());
    }
    let comments = mode == "strip" || (edited && mode == "default");
    let scissors = format!("{mark} ------------------------ >8 ------------------------");
    let cut = edited && ["default", "strip", "scissors"].contains(&mode);
    let lines = message
        .lines()
        .take_while(|line| !(cut && *line == scissors));
    let kept = lines.map(|line| {
        if comments && line.starts_with(&mark) {
            ""
        } else {
            line
        }
    });
    Ok(kept.collect::<Vec<_>>().join("\n"))
}

pub struct Scan {
    rules: Rules,
    objects: Objects,
    /// 作者のアドレスと比べる値。照合を省くときは `None`。
    email: Option<String>,
    seen: HashSet<(String, String, String)>,
    pub findings: Vec<String>,
}

impl Scan {
    /// 設定は、調べる対象の `entries` にある repo-guard.toml を使う。
    fn new(entries: &[Entry], without_words: bool, without_identity: bool) -> Result<Scan, String> {
        let words = if without_words {
            Vec::new()
        } else {
            words_from_config()?
        };
        let email = match without_identity {
            true => None,
            false => Some(git::config("user.email")?.ok_or("Git の user.email がない")?),
        };
        let mut objects = Objects::open()?;
        let entry = (entries.iter())
            .find(|e| e.path == "repo-guard.toml")
            .ok_or("repo-guard.toml がない")?;
        let text = String::from_utf8(objects.get(&entry.oid)?).ok();
        // 解析の失敗の説明には中身が出るので、伝えない（G8）。
        let config: Config = (text.and_then(|t| toml::from_str(&t).ok()))
            .ok_or("repo-guard.toml を読めない（書き方を確かめる）")?;
        let rules = Rules::new(config, &words);
        Ok(Scan {
            rules,
            objects,
            email,
            seen: HashSet::new(),
            findings: Vec::new(),
        })
    }

    fn add(&mut self, kind: &str, place: &str, line: usize, commit: &str) {
        let mut finding = format!("{kind}: {place}");
        if line > 0 {
            finding += &format!(":{line}");
        }
        if !commit.is_empty() {
            finding += &format!(" (コミット {})", &commit[..7]);
        }
        self.findings.push(finding);
    }

    fn shown(&self, name: &str) -> String {
        match self.rules.text(name).is_empty() {
            true => name.replace(char::is_control, "?"),
            false => "(名前を伏せた)".to_string(),
        }
    }

    /// 同じ名前と中身は、最初に出たところで1回だけ調べる。
    fn entry(&mut self, entry: &Entry, commit: &str) -> Result<(), String> {
        let Entry { mode, oid, path } = entry;
        if !self.seen.insert((mode.clone(), oid.clone(), path.clone())) {
            return Ok(());
        }
        let shown = self.shown(path);
        for kind in self.rules.name(path) {
            self.add(kind, &format!("ファイル名 {shown}"), 0, commit);
        }
        if mode == "160000" {
            self.add("サブモジュール", &shown, 0, commit);
            return Ok(());
        }
        if mode == "120000" {
            self.add("リンク", &shown, 0, commit);
        }
        let data = self.objects.get(oid)?;
        for (kind, line) in self.rules.file(path, &data) {
            self.add(kind, &shown, line, commit);
        }
        Ok(())
    }

    /// 「名前 <アドレス> …」の作者や記録者を確かめる（G5）。
    fn person(&mut self, ident: &str, place: &str, commit: &str) {
        let (name, rest) = ident.split_once(" <").unwrap_or((ident, ""));
        let email = rest.split_once('>').map_or("", |(email, _)| email);
        if !self.rules.config.authors.iter().any(|a| a == name) {
            self.add("作者の名前", place, 0, commit);
        }
        let automation = &self.rules.config.automation_emails;
        if (self.email.as_ref())
            .is_some_and(|mine| mine != email && !automation.iter().any(|a| a == email))
        {
            self.add("作者のアドレス", place, 0, commit);
        }
    }

    fn text(&mut self, text: &str, place: &str, commit: &str) {
        for (kind, line) in self.rules.text(text) {
            self.add(kind, place, line, commit);
        }
    }

    /// コミットかタグの生の内容。作者の欄、ほかの見出し、本文を調べる。
    fn object(&mut self, raw: &[u8], place: &str, commit: &str) {
        if std::str::from_utf8(raw).is_err() {
            self.add("UTF-8でない", place, 0, commit);
        }
        if raw.contains(&0) {
            self.add("NULを含む", place, 0, commit);
        }
        let raw = String::from_utf8_lossy(raw);
        let (headers, message) = raw.split_once("\n\n").unwrap_or((&raw, ""));
        let (mut key, mut others) = ("", String::new());
        for line in headers.lines() {
            if !line.starts_with(' ') {
                key = line.split(' ').next().unwrap_or("");
            }
            match key {
                "author" | "committer" | "tagger" => {
                    let ident = line.split_once(' ').map_or("", |(_, ident)| ident);
                    self.person(ident, place, commit);
                }
                "encoding" => self.add("UTF-8でない", place, 0, commit),
                "tree" | "parent" | "object" | "type" | "gpgsig" | "gpgsig-sha256" => {}
                _ => {
                    others += line;
                    others += "\n";
                }
            }
        }
        self.text(&others, &format!("{place}の見出し"), commit);
        self.text(message, place, commit);
    }

    /// 注釈付きタグと、その指す先。コミットは `history` が別に調べる。
    fn target(&mut self, kind: &str, oid: &str) -> Result<(), String> {
        match kind {
            "commit" => {}
            "tree" => {
                for entry in tree(oid)? {
                    self.entry(&entry, "")?;
                }
            }
            "tag" => {
                let raw = self.objects.get(oid)?;
                self.object(&raw, "タグの文", "");
                let text = String::from_utf8_lossy(&raw);
                let field = |key| text.lines().find_map(|l| l.strip_prefix(key)).unwrap_or("");
                self.target(field("type "), field("object "))?;
            }
            // 名前のない中身は、種類を確かめられない。
            _ => self.add("名前のない中身", "参照の指す先", 0, ""),
        }
        Ok(())
    }
}

fn words_from_config() -> Result<Vec<String>, String> {
    let path = git::config("repoguard.words")?
        .ok_or("語の一覧の場所が設定されていない（repo-guard install --words <ファイル>）")?;
    read_words(&path)
}

pub fn read_words(path: &str) -> Result<Vec<String>, String> {
    let text = std::fs::read_to_string(path).map_err(|_| "語の一覧を読めない")?;
    let words = parse_words(&text);
    match words.is_empty() {
        true => Err("語の一覧が空".into()),
        false => Ok(words),
    }
}

pub enum Target {
    Staged,
    Message(String),
    Tree(String),
    History,
}

pub fn run(target: Target, without_words: bool, without_identity: bool) -> Result<Scan, String> {
    let new = |entries: &[Entry]| Scan::new(entries, without_words, without_identity);
    match target {
        Target::Staged => {
            let entries = index()?;
            let mut scan = new(&entries)?;
            for entry in &entries {
                scan.entry(entry, "")?;
            }
            // --author などの指定も、フックの中ではこの値に入る。
            for var in ["GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"] {
                let ident = git::line(&["var", var])?;
                scan.person(&ident, "これからのコミット", "");
            }
            Ok(scan)
        }
        Target::Message(file) => {
            let mut scan = new(&index()?)?;
            let data = std::fs::read(file).map_err(|_| "コミット文のファイルを読めない")?;
            if std::str::from_utf8(&data).is_err() || data.contains(&0) {
                scan.add("UTF-8でない", "コミット文", 0, "");
            }
            let message = cleaned(&String::from_utf8_lossy(&data))?;
            scan.text(&message, "コミット文", "");
            Ok(scan)
        }
        Target::Tree(rev) => {
            let commit = commit_id(&rev)?;
            let entries = tree(&commit)?;
            let mut scan = new(&entries)?;
            for entry in &entries {
                scan.entry(entry, &commit)?;
            }
            Ok(scan)
        }
        Target::History => {
            if git::line(&["rev-parse", "--is-shallow-repository"])? != "false" {
                return Err("浅い複製では、全部の履歴を調べられない".into());
            }
            // どのコミットも、HEAD の設定で調べる。
            let mut scan = new(&tree(&commit_id("HEAD")?)?)?;
            for commit in git::line(&["rev-list", "--all", "--reverse"])?.lines() {
                let raw = scan.objects.get(commit)?;
                scan.object(&raw, "コミット文", commit);
                for entry in tree(commit)? {
                    scan.entry(&entry, commit)?;
                }
            }
            let format = "--format=%(objecttype) %(objectname) %(refname)";
            for reference in git::line(&["for-each-ref", format])?.lines() {
                let mut fields = reference.splitn(3, ' ');
                let mut next = || fields.next().unwrap_or("");
                let (kind, oid, name) = (next(), next(), next());
                for found in scan.rules.name(name) {
                    scan.add(found, "参照名 (名前を伏せた)", 0, "");
                }
                scan.target(kind, oid)?;
            }
            Ok(scan)
        }
    }
}
