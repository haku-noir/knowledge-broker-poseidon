//! ほかの製品の実行ファイルを、決めた環境で呼び、返事を読む（約束の1章、`docs/detail.md` の2章）。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::channel;
use std::thread::sleep;
use std::time::{Duration, Instant};

use kbp_rules::reason::Reason;
use kbp_store::{Places, Settings, data_root};
use serde_json::Value;

use crate::input;
use crate::refusal::Refusal;
use crate::reply::{CONTRACT, SPACE};

/// 渡す環境変数。OSの部品と、一時ファイルと、暦に要るもの。エージェントから渡された担当、読む相手、
/// 会話の値のファイル、発端、鍵が混ざらないように、ほかは渡さない
const PASSED: [&str; 5] = ["SystemRoot", "TEMP", "TMP", "TMPDIR", "TZ"];
/// 返事の大きさの上限。バイト数
const LARGEST: u64 = 64 << 20;
/// 終わったかを見る間隔
const INTERVAL: Duration = Duration::from_millis(5);

/// 相手の返事を使えない訳。相手の返事の中身は入れない
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unread {
    /// 見つからない、上限までに終わらない、返事の形が違う、今は答えられない
    Unreachable,
    /// 渡した担当が、相手の側にいない
    NotFound,
    /// 渡した担当に、その読み方が許されていない
    NotPermitted,
    /// 約束の版が合わない。理由は、どちらを更新するかで分かれる
    Mismatch(Reason),
}

impl Unread {
    /// 知らせの記号と、文
    pub fn told(self) -> (&'static str, String) {
        match self {
            Self::Unreachable => ("stale_source", "WMHに届かない".into()),
            Self::NotFound | Self::NotPermitted => {
                let why = "WMHを読む自動処理の担当が、WMHにいないか、活動を終えている";
                ("stale_source", why.into())
            }
            Self::Mismatch(reason) => ("product_mismatch", reason.message().into()),
        }
    }
}

/// 相手の製品
pub struct Peer {
    /// 相手の約束の版が古いときの理由
    outdated: Reason,
    /// 実行ファイルの絶対パス。見つからなければ `None`
    program: Option<PathBuf>,
    /// 相手に渡す場所。3製品で同じ
    places: [(&'static str, PathBuf); 2],
    wait: Duration,
}

impl Peer {
    pub fn wmh(places: &Places, settings: &Settings) -> Result<Self, Refusal> {
        let root = data_root(places)?.path().to_owned();
        let own = settings.wmh.clone();
        Ok(Self {
            outdated: Reason::WmhOutdated,
            program: own.or_else(|| find("wmh")),
            places: [
                ("WMH_DATA", root),
                ("WMH_CONFIG", places.config_dir.clone()),
            ],
            wait: settings.peer_wait,
        })
    }

    /// 読む操作を一つ行い、返事の `data` を返す。領域と `--json` は、ここで付ける
    pub fn ask(&self, args: &[&str]) -> Result<Value, Unread> {
        let text = self.run(args).ok_or(Unread::Unreachable)?;
        let mut own = input::json(&text.0).ok_or(Unread::Unreachable)?;
        let theirs = own["contract"].as_str().and_then(version);
        let theirs = theirs.ok_or(Unread::Unreachable)?;
        if Some(theirs) != version(CONTRACT) {
            let old = Some(theirs) < version(CONTRACT);
            let reason = if old {
                self.outdated
            } else {
                Reason::KbpOutdated
            };
            return Err(Unread::Mismatch(reason));
        }
        match (own["ok"].as_bool(), text.1, own["error"]["code"].as_str()) {
            (Some(true), true, _) => Ok(own["data"].take()),
            (Some(false), false, Some("not_found")) => Err(Unread::NotFound),
            (Some(false), false, Some("not_permitted")) => Err(Unread::NotPermitted),
            _ => Err(Unread::Unreachable),
        }
    }

    /// 標準出力と、成功で終わったか。上限までに終わらなければ、止めて `None`
    fn run(&self, args: &[&str]) -> Option<(String, bool)> {
        let program = self.program.as_ref()?;
        let deadline = Instant::now() + self.wait;
        let passed = PASSED
            .iter()
            .filter_map(|name| Some((*name, std::env::var_os(name)?)));
        let mut child = Command::new(program)
            .args(args)
            .args(["--space", SPACE, "--json"])
            .env_clear()
            .envs(passed)
            .envs(self.places.iter().map(|(name, path)| (*name, path)))
            // 今のフォルダにある部品を、読み込ませない
            .current_dir(program.parent()?)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let output = child.stdout.take()?;
        let (send, receive) = channel();
        // 読み続けないと、出力の多い相手が書けずに止まる。相手がさらに起こしたものが出力を持ち続けても
        // 待たないように、このスレッドの終わりは待たない
        std::thread::spawn(move || {
            let mut text = Vec::new();
            let read = output.take(LARGEST + 1).read_to_end(&mut text);
            let _ = send.send(read.is_ok().then_some(text));
        });
        let text = receive.recv_timeout(self.wait).ok().flatten();
        let text = text.filter(|own| own.len() as u64 <= LARGEST);
        let good = text.as_ref().and_then(|_| ended(&mut child, deadline));
        if good.is_none() {
            let _ = child.kill();
            let _ = child.wait();
        }
        Some((String::from_utf8(text?).ok()?, good?))
    }
}

/// `deadline` までに終われば、成功したか
fn ended(child: &mut Child, deadline: Instant) -> Option<bool> {
    loop {
        if let Some(status) = child.try_wait().ok()? {
            return Some(status.success());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        sleep(left.min(INTERVAL));
    }
}

/// 約束の版の、2つ目までの数字。1.0になるまでは、ここまで同じでなければ読まない
fn version(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.split('.').map(|own| own.parse().ok());
    parts.next()?.zip(parts.next()?)
}

/// `PATH` から探す。OSに任せると、今のフォルダも見ることがあるので、絶対パスのフォルダだけを見る
fn find(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let folders = std::env::var_os("PATH")?;
    let mut all = std::env::split_paths(&folders).filter(|own| Path::is_absolute(own));
    all.find_map(|folder| Some(folder.join(&file)).filter(|own| own.is_file()))
}
