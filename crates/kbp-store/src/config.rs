//! データの根元と、設定ファイル（docs/detail.md 2章「場所と設定」）。

use std::fmt;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use toml::{Table, Value};

/// 3製品に共通の設定ファイル
const COSMOS: &str = "cosmos.toml";
const DATA_ROOT: &str = "data_root";
/// KBPの設定ファイル
const KBP: &str = "kbp.toml";

/// 待つ上限に設定できる、最も長い時間
pub(crate) const MAX_WAIT: Duration = Duration::from_secs(3600);
const MAX_INTERVAL: Duration = Duration::from_secs(86400);
const KEEP_DAYS: RangeInclusive<u32> = 30..=3650;

/// 場所を決めるもの。環境変数とOSの違いは、呼ぶ側が解いて渡す
#[derive(Debug, Clone)]
pub struct Places {
    /// 引数か環境変数で渡された、データの根元
    pub data: Option<PathBuf>,
    /// 設定ファイルを置くフォルダ
    pub config_dir: PathBuf,
    /// OSごとの決まった、データの根元
    pub default_root: PathBuf,
}

/// データの根元。絶対パスであることを確かめたもの
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataRoot(PathBuf);

impl DataRoot {
    pub fn new(path: PathBuf) -> Result<Self, ConfigError> {
        if path.is_absolute() {
            Ok(Self(path))
        } else {
            Err(ConfigError::NotAbsolute)
        }
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// 領域の名前。データの根元のすぐ下の、フォルダ一つの名前になる
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Space(String);

impl Space {
    /// 小文字の英数字と `-` の、32文字までだけを受ける。区切り、`..`、ドライブ、末尾の点のように、
    /// 別の場所を指すか、OSが読み替える名前を作れなくするため
    pub fn new(name: &str) -> Result<Self, ConfigError> {
        let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
        // Windowsが、フォルダではなく装置とみなす名前
        let device = matches!(name, "con" | "prn" | "aux" | "nul")
            || matches!(name.as_bytes(), [b'c', b'o', b'm', n] | [b'l', b'p', b't', n] if n.is_ascii_digit());
        let fits = name.len() <= 32
            && name.bytes().next().is_some_and(plain)
            && name.bytes().all(|b| plain(b) || b == b'-')
            && !device;
        match fits {
            true => Ok(Self(name.to_owned())),
            false => Err(ConfigError::BadSpace),
        }
    }

    pub fn name(&self) -> &str {
        &self.0
    }
}

/// `kbp.toml` の設定
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// 呼び出すプログラムの場所。`None` なら `PATH` から探す
    pub wmh: Option<PathBuf>,
    pub acz: Option<PathBuf>,
    pub git: Option<PathBuf>,
    /// 変更の鍵を待つ上限
    pub lock_wait: Duration,
    /// WMHとACZの変化を待つ上限
    pub peer_wait: Duration,
    /// 一つの操作で、挙げられたGitの文書を読む時間の上限
    pub git_wait: Duration,
    /// `search` が先に読み直す間隔
    pub reread_interval: Duration,
    /// その読み直しを待つ上限
    pub reread_wait: Duration,
    /// 控えを残す日数
    pub backup_keep_days: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            wmh: None,
            acz: None,
            git: None,
            lock_wait: Duration::from_secs(5),
            peer_wait: Duration::from_secs(2),
            git_wait: Duration::from_secs(10),
            reread_interval: Duration::from_secs(600),
            reread_wait: Duration::from_secs(3),
            backup_keep_days: 30,
        }
    }
}

/// `claim_data_root` が `cosmos.toml` にしたこと
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CosmosFile {
    /// ファイルがなかったので、データの根元を書いて作った
    Created,
    /// 同じ場所が書いてあった
    Same,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    Unreadable(&'static str),
    Unwritable(&'static str),
    Syntax(&'static str),
    BadValue {
        file: &'static str,
        key: &'static str,
    },
    UnknownKey(&'static str),
    /// `cosmos.toml` はあるのに、データの根元が書かれていない
    MissingRoot,
    /// データの根元が、絶対パスでない
    NotAbsolute,
    /// `cosmos.toml` に、別の場所が書いてある
    OtherPlace(PathBuf),
    /// 領域の名前に使えない
    BadSpace,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(file) => write!(f, "{file} を読めない"),
            Self::Unwritable(file) => write!(f, "{file} を書けない"),
            Self::Syntax(file) => write!(f, "{file} がTOMLの形になっていない"),
            Self::BadValue { file, key } => write!(f, "{file} の {key} の値が正しくない"),
            Self::UnknownKey(file) => write!(
                f,
                "{file} に知らない設定がある。書けるのは、wmh、acz、git、lock_wait_seconds、\
                 peer_wait_seconds、git_wait_seconds、reread_interval_seconds、reread_wait_seconds、\
                 backup_keep_days"
            ),
            Self::MissingRoot => write!(
                f,
                "{COSMOS} に {DATA_ROOT} がない。3製品で共に使うデータの根元を、絶対パスで書いてください"
            ),
            Self::NotAbsolute => f.write_str("データの根元は、絶対パスで書く"),
            Self::OtherPlace(root) => write!(
                f,
                "データの根元は、{COSMOS} で {} に決まっている",
                root.display()
            ),
            Self::BadSpace => {
                f.write_str("領域の名前に使えるのは、小文字の英数字と「-」の、32文字まで")
            }
        }
    }
}

impl std::error::Error for ConfigError {}

/// データの根元。渡された値、`cosmos.toml`、OSごとの場所の順に見る
pub fn data_root(places: &Places) -> Result<DataRoot, ConfigError> {
    let root = match &places.data {
        Some(given) => DataRoot(given.clone()),
        None => {
            configured_root(&places.config_dir)?.unwrap_or(DataRoot(places.default_root.clone()))
        }
    };
    DataRoot::new(root.0)
}

/// `init` のために、データの根元を決め、`cosmos.toml` がなければ書いて作る。
/// 今あるファイルは変えない。別の場所が書いてあれば断る
pub fn claim_data_root(places: &Places) -> Result<(DataRoot, CosmosFile), ConfigError> {
    if configured_root(&places.config_dir)?.is_none() {
        let root = data_root(places)?;
        if create_cosmos(&places.config_dir, &root)? {
            return Ok((root, CosmosFile::Created));
        }
        // 同時に、ほかの製品が先に作った。その場所と照らす
    }
    let configured = configured_root(&places.config_dir)?.ok_or(ConfigError::Unreadable(COSMOS))?;
    let root = data_root(places)?;
    if same_place(&configured.0, &root.0) {
        Ok((root, CosmosFile::Same))
    } else {
        Err(ConfigError::OtherPlace(configured.0))
    }
}

/// `kbp.toml` を読む。なければ初めの値
pub fn settings(config_dir: &Path) -> Result<Settings, ConfigError> {
    let mut table = table(KBP, &read(config_dir, KBP)?.unwrap_or_default())?;
    let t = &mut table;
    let initial = Settings::default();
    let settings = Settings {
        wmh: take(t, "wmh", program)?,
        acz: take(t, "acz", program)?,
        git: take(t, "git", program)?,
        lock_wait: take(t, "lock_wait_seconds", wait)?.unwrap_or(initial.lock_wait),
        peer_wait: take(t, "peer_wait_seconds", wait)?.unwrap_or(initial.peer_wait),
        git_wait: take(t, "git_wait_seconds", wait)?.unwrap_or(initial.git_wait),
        reread_interval: take(t, "reread_interval_seconds", |v| seconds(v, MAX_INTERVAL))?
            .unwrap_or(initial.reread_interval),
        reread_wait: take(t, "reread_wait_seconds", wait)?.unwrap_or(initial.reread_wait),
        backup_keep_days: take(t, "backup_keep_days", days)?.unwrap_or(initial.backup_keep_days),
    };
    match table.is_empty() {
        true => Ok(settings),
        false => Err(ConfigError::UnknownKey(KBP)),
    }
}

/// `key` を取り出して読む。書かれていなければ `None`
fn take<T>(
    table: &mut Table,
    key: &'static str,
    read: impl Fn(&Value) -> Option<T>,
) -> Result<Option<T>, ConfigError> {
    let bad = ConfigError::BadValue { file: KBP, key };
    table
        .remove(key)
        .map(|value| read(&value).ok_or(bad))
        .transpose()
}

fn program(value: &Value) -> Option<PathBuf> {
    let path = PathBuf::from(value.as_str()?);
    path.is_absolute().then_some(path)
}

fn wait(value: &Value) -> Option<Duration> {
    seconds(value, MAX_WAIT)
}

/// 0から `most` までの秒数。小数も書ける
fn seconds(value: &Value, most: Duration) -> Option<Duration> {
    let found = match value {
        Value::Integer(n) => Duration::from_secs(u64::try_from(*n).ok()?),
        Value::Float(n) => Duration::try_from_secs_f64(*n).ok()?,
        _ => return None,
    };
    (found <= most).then_some(found)
}

fn days(value: &Value) -> Option<u32> {
    let days = value.as_integer()?.try_into().ok()?;
    KEEP_DAYS.contains(&days).then_some(days)
}

/// `cosmos.toml` に書かれた場所。ファイルがなければ `None`
fn configured_root(config_dir: &Path) -> Result<Option<DataRoot>, ConfigError> {
    let Some(text) = read(config_dir, COSMOS)? else {
        return Ok(None);
    };
    match table(COSMOS, &text)?.remove(DATA_ROOT) {
        None => Err(ConfigError::MissingRoot),
        Some(Value::String(root)) => DataRoot::new(root.into()).map(Some),
        Some(_) => Err(bad_root()),
    }
}

fn bad_root() -> ConfigError {
    ConfigError::BadValue {
        file: COSMOS,
        key: DATA_ROOT,
    }
}

/// 書き方が違っても、同じフォルダなら真
fn same_place(a: &Path, b: &Path) -> bool {
    a == b || matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// 設定ファイルの中身。ファイルがなければ `None`。先頭のBOMは除く
fn read(config_dir: &Path, name: &'static str) -> Result<Option<String>, ConfigError> {
    match fs::read_to_string(config_dir.join(name)) {
        Ok(text) => Ok(Some(text.trim_start_matches('\u{feff}').to_owned())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(ConfigError::Unreadable(name)),
    }
}

fn table(name: &'static str, text: &str) -> Result<Table, ConfigError> {
    text.parse().map_err(|_| ConfigError::Syntax(name))
}

/// データの根元だけを書いた `cosmos.toml` を作る。既にあれば、何も変えずに偽を返す。
///
/// 3製品が同じファイルを作るので、別の名前で書き終えてから、「なければ置く」を
/// 一回の操作（ハードリンク）で行う。書きかけの `cosmos.toml` は、誰からも見えない
fn create_cosmos(config_dir: &Path, root: &DataRoot) -> Result<bool, ConfigError> {
    let value = Value::from(root.0.to_str().ok_or_else(bad_root)?);
    let text = format!("{DATA_ROOT} = {value}\n");
    let unwritable = |_| ConfigError::Unwritable(COSMOS);
    fs::create_dir_all(config_dir).map_err(unwritable)?;
    let (mut file, written) = create_beside(config_dir).map_err(unwritable)?;
    let placed = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| {
            #[cfg(test)]
            crate::stop::at("claim:written");
            let placed = fs::hard_link(&written, config_dir.join(COSMOS));
            #[cfg(test)]
            crate::stop::at("claim:placed");
            placed
        });
    drop(file);
    // 自分が作ったもの。残っても害はないので、消せなくても結果は変えない
    let _ = fs::remove_file(&written);
    match placed {
        Ok(()) => sync_folder(config_dir).map(|()| true).map_err(unwritable),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(unwritable(error)),
    }
}

/// まだない名前で、`cosmos.toml` の隣にファイルを作る。今あるファイルは変えない。
///
/// 番号は、プロセスの中で使い回さない。Windowsでは、消している途中の名前で作ると、「既にある」ではなく「アクセスの拒否」になる
fn create_beside(config_dir: &Path) -> std::io::Result<(File, PathBuf)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = std::process::id();
    loop {
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = config_dir.join(format!("{COSMOS}.{id}-{number}.new"));
        match File::create_new(&path) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            made => return Ok((made?, path)),
        }
    }
}

/// フォルダの中の名前の変化を、記憶装置に届ける。Windowsでは、フォルダにこの操作がない
pub(crate) fn sync_folder(folder: &Path) -> std::io::Result<()> {
    if cfg!(unix) {
        File::open(folder)?.sync_all()?;
    }
    Ok(())
}
