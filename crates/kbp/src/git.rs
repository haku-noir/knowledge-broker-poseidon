//! Gitのリポジトリの、決めた枝の最新のコミットを読む（`docs/detail.md` の2章、7章「Gitの読み方」）。
//!
//! 作業中のファイル、索引、フックには触れず、リポジトリには何も書かない。利用者とPCの設定は読ませず、
//! リポジトリの設定に書かれたプログラムも動かさせない。

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub use kbp_rules::collection::Skipped;
use kbp_rules::ids::Time;
use kbp_store::Settings;

use crate::child::{self, Stopped};

/// 読むファイルの大きさの上限。バイト数
pub const LARGEST_FILE: u64 = 2 << 20;
/// 扱えるコミットの日時の終わり。9999年の終わりの秒。後は、RFC 3339で書けない
const LAST: i64 = 253_402_300_799;
/// 一つの命令に並べるパスの長さの上限。Windowsでは、引数の全体が32,767字まで
const PATHS: usize = 24_000;
/// ファイルの中身のほかの、返事の大きさの上限。バイト数
const LARGEST: u64 = 64 << 20;

/// 読めない枝の名前を示すときの、字数の上限
const SHOWN: usize = 100;

/// `git` に渡す環境変数。リポジトリの設定より強いものは、ここで決める
const FIXED: [(&str, &str); 10] = [
    // 警告を読むので、訳されないようにする
    ("LC_ALL", "C"),
    // PCと利用者の設定
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_ATTR_NOSYSTEM", "1"),
    // 欠けているオブジェクトを取りに行かない。1つ目を知らない古い `git` も、通信の手段がなくて止まる
    ("GIT_NO_LAZY_FETCH", "1"),
    ("GIT_ALLOW_PROTOCOL", "none"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_OPTIONAL_LOCKS", "0"),
    // 手元だけの置き換えで、コミットの中身と、初めのコミットを変えさせない
    ("GIT_NO_REPLACE_OBJECTS", "1"),
    ("GIT_GRAFT_FILE", "/dev/null"),
];
/// 今の命令では使われないが、プログラムを動かす設定なので、消しておく
const FIRST: [&str; 5] = [
    "--no-pager",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.hooksPath=/dev/null",
];

/// リポジトリか枝を読めない訳
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unread {
    /// `git` がないか、起こせない
    NoGit,
    /// フォルダが、リポジトリの根元ではない。ほかの利用者のもので、`git` が断るときも同じ
    NotRepository,
    /// リポジトリに、コミットが一つもない
    NoCommit,
    NoBranch,
    /// 初めのコミットが二つ以上あるので、IDを決められない
    ManyRoots,
    /// 浅い複製で、初めのコミットが分からないので、IDを決められない
    Shallow,
    TimedOut,
    /// 壊れているか、読める形でない
    Broken,
}

impl From<Stopped> for Unread {
    fn from(own: Stopped) -> Self {
        match own {
            Stopped::NotStarted => Self::NoGit,
            Stopped::TimedOut => Self::TimedOut,
            Stopped::Broken => Self::Broken,
        }
    }
}

/// Gitの番号の全体。小文字の16進で、SHA-1なら40文字、SHA-256なら64文字
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Oid(String);

impl Oid {
    pub fn parse(text: &str) -> Option<Self> {
        let hex = text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        (hex && matches!(text.len(), 40 | 64)).then(|| Self(text.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// コミットの番号の指す先
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Named {
    Commit(Oid),
    Missing,
    /// 短い番号が、二つ以上のコミットに当たる
    Ambiguous,
}

/// 枝の最新のコミット
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tip {
    pub commit: Oid,
    /// コミットした日時。扱えなければ `None`
    pub at: Option<Time>,
}

/// 手元の枝の一つ
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    pub commit: Oid,
    /// 先頭のコミットの木の番号
    pub tree: Oid,
    /// コミットした日時
    pub at: Time,
}

/// 読めない枝の、示す名前と訳
pub type Unreadable = (String, &'static str);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Link,
    Submodule,
    Folder,
}

/// コミットの中の、一つのファイル
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    path: Vec<u8>,
    pub kind: Kind,
    /// 中身の照合値
    pub id: Oid,
    /// バイト数。サブモジュールと、手元にないものは `None`
    pub size: Option<u64>,
}

impl Entry {
    /// リポジトリの根元からのパス。UTF-8でなければ `None`
    pub fn path(&self) -> Option<&str> {
        str::from_utf8(&self.path).ok()
    }

    /// パスのバイトのまま
    pub fn bytes(&self) -> &[u8] {
        &self.path
    }

    /// 人に示す名前。UTF-8でない所は、別の文字になる
    pub fn name(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.path)
    }

    /// 中身を読まなくても分かる、入れない訳
    pub fn skipped(&self) -> Option<Skipped> {
        match (self.kind, self.path(), self.size) {
            (Kind::Link, ..) => Some(Skipped::Link),
            (Kind::Submodule, ..) => Some(Skipped::Submodule),
            (_, None, _) => Some(Skipped::BadName),
            (_, _, None) => Some(Skipped::Missing),
            (_, _, Some(size)) => (size > LARGEST_FILE).then_some(Skipped::TooLarge),
        }
    }
}

/// 読むリポジトリ
pub struct Git {
    program: PathBuf,
    folder: PathBuf,
    /// これまでに終わらなければ、読むのを止める
    pub deadline: Instant,
}

impl Git {
    /// `folder` は、リポジトリの根元（worktreeと、作業フォルダのないものを含む）の絶対パス。親のフォルダの
    /// リポジトリは使わない。`wait` は、これから読むすべてを合わせた時間の上限
    pub fn open(settings: &Settings, folder: &Path, wait: Duration) -> Result<Self, Unread> {
        Self::open_unless(settings, folder, wait, None)?.ok_or(Unread::Broken)
    }

    /// [`Self::open`] と同じ。ただし、根元で、枝 `unmoved.0` そのものがコミット `unmoved.1` を指し、それが手元にあると、
    /// 一度の起動で分かれば `None`。どれかが分からなければ、根元かどうかを確かめて返す
    pub fn open_unless(
        settings: &Settings,
        folder: &Path,
        wait: Duration,
        unmoved: Option<(&str, &str)>,
    ) -> Result<Option<Self>, Unread> {
        let own = Self {
            program: match &settings.git {
                Some(own) => own.clone(),
                None => child::find("git").ok_or(Unread::NoGit)?,
            },
            folder: folder.into(),
            deadline: Instant::now() + wait,
        };
        if !folder.is_absolute() {
            return Err(Unread::NotRepository);
        }
        if unmoved.is_some_and(|(branch, commit)| own.stays(branch, commit)) {
            return Ok(None);
        }
        match own.ask(&["rev-parse", "--show-prefix"], None, LARGEST) {
            Ok(inside) if inside.trim_ascii().is_empty() => Ok(Some(own)),
            Ok(_) | Err(Unread::Broken) => Err(Unread::NotRepository),
            Err(own) => Err(own),
        }
    }

    /// 枝は `--glob` で、ある枝の名前そのものと比べる。名前で尋ねるだけでは、大文字と小文字を区別しない所で違う枝に当たり、
    /// タグや式としても読まれるため。`head[s]` は、前方一致にさせないため
    fn stays(&self, branch: &str, commit: &str) -> bool {
        let name = format!("refs/heads/{branch}");
        let only = format!("--glob=refs/head[s]/{branch}");
        let object = format!("{name}^{{commit}}");
        let full = "--symbolic-full-name";
        let args = ["rev-parse", "--show-prefix", &only, &object, full, &only];
        // 根元からのパス（空）、枝の指す番号、そこから読めるコミット、枝の名前。全体が同じでなければ、分からないとする
        let wanted = format!("\n{commit}\n{commit}\n{name}\n");
        let told = self.ask(&args, None, LARGEST);
        told.is_ok_and(|own| own == wanted.as_bytes())
    }

    pub fn tip(&self, branch: &str) -> Result<Tip, Unread> {
        if branch.contains('\0') {
            // 命令の引数に入れられない
            return Err(Unread::NoBranch);
        }
        let name = format!("refs/heads/{branch}");
        let format = "%(refname) %(objecttype) %(objectname) %(committerdate:unix)";
        // 名前は型としても読まれるので、同じ名前のものだけを受ける
        let all = self.refs(&[&format!("--format={format}"), &name])?;
        let mut lines = all.lines().filter_map(|own| own.strip_prefix(&name));
        let Some(own) = lines.find_map(|own| own.strip_prefix(' ')) else {
            let any = self.refs(&["--count=1", "--format=%(refname)"])?;
            return Err(match any.is_empty() {
                true => Unread::NoCommit,
                false => Unread::NoBranch,
            });
        };
        let read = || {
            let (commit, at) = own.strip_prefix("commit ")?.split_once(' ')?;
            let seconds = at.parse::<i64>().ok().filter(|own| *own <= LAST);
            Some(Tip {
                commit: Oid::parse(commit)?,
                at: seconds.map(|own| Time(u64::try_from(own).unwrap_or(0) * 1000)),
            })
        };
        read().ok_or(Unread::Broken)
    }

    /// 手元の枝（`refs/heads/`）のすべて。ほかを指すだけの枝（symref）は読まない。一つでも読めないものがあれば、
    /// その名前と訳を返す
    pub fn branches(&self) -> Result<Result<Vec<Branch>, Vec<Unreadable>>, Unread> {
        const HEADS: &str = "refs/heads/";
        let format = "--format=%(objectname)%00%(symref)%00%(refname)";
        // 名前か中身の壊れた枝は、`git` が警告を出して飛ばす
        let mut told = Vec::new();
        let all = self.heard(
            &["for-each-ref", format, HEADS],
            None,
            LARGEST,
            Some(&mut told),
        )?;
        let shown = |name: &str| -> String {
            let plain = |own: char| if own.is_control() { '?' } else { own };
            name.chars().take(SHOWN).map(plain).collect()
        };
        let told = String::from_utf8_lossy(&told);
        let told = told.lines().filter_map(|own| own.split_once(HEADS));
        let mut broken: Vec<Unreadable> = told
            .map(|own| (shown(own.1), "名前か中身が壊れている"))
            .collect();
        let mut listed = Vec::new();
        for own in all.split(|b| *b == b'\n').filter(|own| !own.is_empty()) {
            let mut parts = own.split(|b| *b == 0);
            let (Some(id), Some(symref), Some(name)) = (parts.next(), parts.next(), parts.next())
            else {
                return Err(Unread::Broken);
            };
            if !symref.is_empty() {
                continue;
            }
            let id = str::from_utf8(id).ok().and_then(Oid::parse);
            let name = name.strip_prefix(HEADS.as_bytes()).ok_or(Unread::Broken)?;
            match str::from_utf8(name) {
                Ok(name) => listed.push((name.to_owned(), id.ok_or(Unread::Broken)?)),
                Err(_) => {
                    let name = shown(&String::from_utf8_lossy(name));
                    broken.push((name, "名前がUTF-8でない"));
                }
            }
        }
        let ids: Vec<Oid> = listed.iter().map(|own| own.1.clone()).collect();
        let mut found = Vec::new();
        for ((name, commit), text) in listed.into_iter().zip(self.objects(&ids, LARGEST)?) {
            match text.as_deref().and_then(committed) {
                Some((tree, at)) => found.push(Branch {
                    name,
                    commit,
                    tree,
                    at,
                }),
                None => broken.push((shown(&name), "先頭のコミットか、その日時を読めない")),
            }
        }
        Ok(if broken.is_empty() {
            Ok(found)
        } else {
            broken.sort();
            Err(broken)
        })
    }

    /// `commit` からさかのぼって着く、親のないコミット。浅い複製では、その切れ目
    pub fn roots(&self, commit: &Oid) -> Result<Vec<Oid>, Unread> {
        let args = ["rev-list", "--max-parents=0", &commit.0];
        let all = self.ask(&args, None, LARGEST)?;
        let all = String::from_utf8(all).map_err(|_| Unread::Broken)?;
        let roots: Option<_> = all.lines().map(Oid::parse).collect();
        roots.ok_or(Unread::Broken)
    }

    /// リポジトリID。`commit` からさかのぼって着く、ただ一つの初めのコミット
    pub fn repository(&self, commit: &Oid) -> Result<Oid, Unread> {
        let roots = self.roots(commit)?;
        // 浅い複製の切れ目は、親がないように見える。コミットに書かれた親で見分ける
        for own in self.objects(&roots, LARGEST)? {
            let text = own.ok_or(Unread::Broken)?;
            let mut head = text
                .split(|b| *b == b'\n')
                .take_while(|own| !own.is_empty());
            if head.any(|own| own.starts_with(b"parent ")) {
                return Err(Unread::Shallow);
            }
        }
        match <[Oid; 1]>::try_from(roots) {
            Ok([own]) => Ok(own),
            Err(_) => Err(Unread::ManyRoots),
        }
    }

    /// コミットの中の、すべてのファイル
    pub fn files(&self, commit: &Oid) -> Result<Vec<Entry>, Unread> {
        self.tree(&["ls-tree", "-r", "-l", "-z", "--full-tree", &commit.0])
    }

    /// `paths` のうち、コミットにある、普通のファイル。フォルダ、リンク、サブモジュールは返さない
    pub fn find(&self, commit: &Oid, paths: &[&str]) -> Result<Vec<Entry>, Unread> {
        // パスの中の `*` や `:` に、特別な意味を持たせない
        let first = ["--literal-pathspecs", "ls-tree", "-l", "-z", "--full-tree"];
        let (mut all, mut rest) = (Vec::new(), paths);
        while !rest.is_empty() {
            // 引数にするときに、引用符と `\` は、2字になることがある
            let sizes = rest.iter().scan(0, |sum, own| {
                *sum += own.len() * 2 + 3;
                Some(*sum)
            });
            let count = sizes.take_while(|own| *own <= PATHS).count().max(1);
            let (paths, after) = rest.split_at(count);
            all.extend(self.tree(&[&first[..], &["--", &commit.0], paths].concat())?);
            rest = after;
        }
        all.retain(|own| own.kind == Kind::File);
        Ok(all)
    }

    /// 番号ごとの、指すコミット。返す並びは `names` と同じ
    pub fn commits(&self, names: &[&str]) -> Result<Vec<Named>, Unread> {
        // コミットに限って尋ねると、二つ以上に当たることが、ないのと見分けられないので、限らずにも尋ねる
        let input = names.iter().map(|own| format!("{own}^{{commit}}\n{own}\n"));
        let input: String = input.collect();
        let args = ["cat-file", "--batch-check"];
        let all = self.ask(&args, Some(input.into()), LARGEST)?;
        let all = String::from_utf8(all).map_err(|_| Unread::Broken)?;
        let mut lines = all.lines();
        let read = |name: &&str| {
            let (own, any) = lines.next().zip(lines.next()).ok_or(Unread::Broken)?;
            let id = own.split(' ').next().and_then(Oid::parse);
            // 番号に似た名前の枝と、タグの番号は、コミットの番号ではない
            let id = id.filter(|own| own.0.starts_with(name));
            Ok(match id {
                Some(own) => Named::Commit(own),
                None if any.ends_with(" ambiguous") => Named::Ambiguous,
                None => Named::Missing,
            })
        };
        names.iter().map(read).collect()
    }

    fn tree(&self, args: &[&str]) -> Result<Vec<Entry>, Unread> {
        let all = self.ask(args, None, LARGEST)?;
        let read = |own: &[u8]| {
            let tab = own.iter().position(|b| *b == b'\t')?;
            let mut head = str::from_utf8(&own[..tab]).ok()?.split_ascii_whitespace();
            let kind = match (head.next()?, head.next()?) {
                ("120000", _) => Kind::Link,
                (_, "commit") => Kind::Submodule,
                (_, "blob") => Kind::File,
                (_, "tree") => Kind::Folder,
                _ => return None,
            };
            Some(Entry {
                path: own[tab + 1..].into(),
                kind,
                id: Oid::parse(head.next()?)?,
                size: head.next()?.parse().ok(),
            })
        };
        let all = all.split(|b| *b == 0).filter(|own| !own.is_empty());
        all.map(|own| read(own).ok_or(Unread::Broken)).collect()
    }

    /// ファイルの中身を、一度に読む。返す並びは `entries` と同じ。入れないものは、読まずに訳を返す。
    /// 中身は、コミットにあるとおりで、改行も直さない
    pub fn read(&self, entries: &[Entry]) -> Result<Vec<Result<String, Skipped>>, Unread> {
        let all = entries.iter().filter(|own| own.skipped().is_none());
        // 同じ中身は、一度だけ読む
        let all: BTreeMap<&str, _> = all.map(|own| (own.id.as_str(), own)).collect();
        let ids: Vec<Oid> = all.values().map(|own| own.id.clone()).collect();
        // 中身のほかに、照合値、種類、大きさの行が付く
        let largest = all.values().map(|own| own.size.unwrap_or(0) + 128).sum();
        let texts = all.keys().copied().zip(self.objects(&ids, largest)?);
        let texts: BTreeMap<&str, Option<Vec<u8>>> = texts.collect();
        let all = entries.iter().map(|own| match own.skipped() {
            Some(own) => Err(own),
            None => {
                let text = texts.get(own.id.as_str()).cloned().flatten();
                let text = text.ok_or(Skipped::Missing)?;
                String::from_utf8(text).map_err(|_| Skipped::NotText)
            }
        });
        Ok(all.collect())
    }

    /// オブジェクトの中身。手元になければ `None`
    fn objects(&self, ids: &[Oid], largest: u64) -> Result<Vec<Option<Vec<u8>>>, Unread> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let input: String = ids.iter().map(|own| format!("{}\n", own.0)).collect();
        let args = ["cat-file", "--batch", "--buffer"];
        let all = self.ask(&args, Some(input.into()), largest)?;
        let mut rest = &all[..];
        let mut next = |id: &Oid| {
            let end = rest.iter().position(|b| *b == b'\n')?;
            let head = str::from_utf8(&rest[..end]).ok()?;
            let own = head.strip_prefix(&id.0)?;
            rest = &rest[end + 1..];
            if own == " missing" {
                return Some(None);
            }
            let size = own.rsplit_once(' ')?.1.parse().ok()?;
            let (text, after) = rest.split_at_checked(size)?;
            rest = after.strip_prefix(b"\n")?;
            Some(Some(text.to_vec()))
        };
        let all = ids.iter().map(|id| next(id).ok_or(Unread::Broken));
        all.collect()
    }

    fn refs(&self, args: &[&str]) -> Result<String, Unread> {
        let all = self.ask(&[&["for-each-ref"], args].concat(), None, LARGEST)?;
        String::from_utf8(all).map_err(|_| Unread::Broken)
    }

    /// 読むだけの命令を一つ行い、標準出力を返す
    fn ask(&self, args: &[&str], input: Option<Vec<u8>>, largest: u64) -> Result<Vec<u8>, Unread> {
        self.heard(args, input, largest, None)
    }

    fn heard(
        &self,
        args: &[&str],
        input: Option<Vec<u8>>,
        largest: u64,
        told: Option<&mut Vec<u8>>,
    ) -> Result<Vec<u8>, Unread> {
        let mut command = child::command(&self.program);
        command.envs(FIXED).arg("-C").arg(&self.folder);
        command.args(FIRST).args(args);
        match child::run_heard(&mut command, input, largest, self.deadline, told)? {
            (all, true) => Ok(all),
            (_, false) => Err(Unread::Broken),
        }
    }
}

/// コミットの中身から、木の番号と、コミットした日時。読めないか、扱える範囲になければ `None`
fn committed(text: &[u8]) -> Option<(Oid, Time)> {
    let mut head = text
        .split(|b| *b == b'\n')
        .take_while(|own| !own.is_empty());
    let tree = head.next()?.strip_prefix(b"tree ")?;
    let tree = Oid::parse(str::from_utf8(tree).ok()?)?;
    let own = head.find_map(|own| own.strip_prefix(b"committer "))?;
    // 終わりの2語が、秒と時差
    let seconds = own.rsplit(|b| *b == b' ').nth(1)?;
    let seconds = str::from_utf8(seconds).ok()?.parse::<i64>().ok()?;
    (seconds <= LAST).then(|| (tree, Time(u64::try_from(seconds).unwrap_or(0) * 1000)))
}
