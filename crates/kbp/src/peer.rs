//! ほかの製品の実行ファイルを、決めた環境で呼び、返事を読む（約束の1章、`docs/detail.md` の2章）。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use kbp_rules::reason::Reason;
use kbp_store::{Places, Settings, data_root};
use serde_json::Value;

use crate::child::{self, find};
use crate::input;
use crate::refusal::Refusal;
use crate::reply::{CONTRACT, SPACE};

/// 返事の大きさの上限。バイト数
const LARGEST: u64 = 64 << 20;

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
        let mut command = child::command(program);
        command.args(args).args(["--space", SPACE, "--json"]);
        command.envs(self.places.iter().map(|(name, path)| (*name, path)));
        let deadline = Instant::now() + self.wait;
        let (text, good) = child::run(&mut command, None, LARGEST, deadline).ok()?;
        Some((String::from_utf8(text).ok()?, good))
    }
}

/// 約束の版の、2つ目までの数字。1.0になるまでは、ここまで同じでなければ読まない
fn version(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.split('.').map(|own| own.parse().ok());
    parts.next()?.zip(parts.next()?)
}
