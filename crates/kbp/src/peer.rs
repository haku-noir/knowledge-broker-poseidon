//! ほかの製品の実行ファイルを、決めた環境で呼び、返事を読む（約束の1章、`docs/detail.md` の2章）。

use std::cell::Cell;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use kbp_rules::archive::time;
use kbp_rules::objects::{self, Kind, Obj};
use kbp_rules::quote::Words;
use kbp_rules::reason::Reason;
use kbp_rules::record::{Condition, Product, Status, Told, Used};
use kbp_rules::refs::Ref;
use kbp_rules::visibility::{Ai, External, Permit, Reader, Scope};
use kbp_store::{Places, Position, Settings, WmhFile, data_root};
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
    /// 渡した位置が、相手が控えから戻る前のもの
    Resync,
    /// 約束の版が合わない。理由は、どちらを更新するかで分かれる
    Mismatch(Reason),
}

impl Unread {
    /// 知らせの記号と、文
    pub fn told(self) -> (&'static str, String) {
        match self {
            Self::Unreachable | Self::Resync => ("stale_source", "WMHに届かない".into()),
            Self::NotFound | Self::NotPermitted => {
                let why = "WMHを読む自動処理の担当が、WMHにいないか、活動を終えている";
                ("stale_source", why.into())
            }
            Self::Mismatch(reason) => ("product_mismatch", reason.message().into()),
        }
    }

    /// 記録を読めなかったときの、[`Self::told`]
    pub fn about_records(self) -> (&'static str, String) {
        match self {
            Self::Mismatch(_) => ("product_mismatch", self.reason().message().into()),
            _ => self.told(),
        }
    }

    /// 初めて使う記録を、確かめられずに断る理由
    pub fn reason(self) -> Reason {
        match self {
            Self::Mismatch(Reason::KbpOutdated) => Reason::RecordKbpOutdated,
            Self::Mismatch(_) => Reason::RecordOutdated,
            _ => Reason::RecordUnread,
        }
    }

    /// もう一度呼んでも、同じになるか
    fn is_lasting(self) -> bool {
        matches!(self, Self::Unreachable | Self::Mismatch(_))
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
    /// 待つ上限
    wait: Duration,
    /// 待つ残り。1回の `kbp` の全部で分け合う
    left: Cell<Duration>,
    /// 一度届かなければ、その訳を覚えて、もう呼ばない
    gone: Cell<Option<Unread>>,
}

impl Peer {
    /// 製品ごとの違いは、ここで決める。返事の読み方は、[`page`] と [`answers`]
    pub fn of(product: Product, places: &Places, settings: &Settings) -> Result<Self, Refusal> {
        match product {
            Product::Wmh => Self::wmh(places, settings),
        }
    }

    fn wmh(places: &Places, settings: &Settings) -> Result<Self, Refusal> {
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
            left: Cell::new(settings.peer_wait),
            gone: Cell::default(),
        })
    }

    /// 待つ残りと、届かなかったことを、初めに戻す。長く待つ操作が、また読むとき
    pub fn renew(&self) {
        self.left.set(self.wait);
        self.gone.set(None);
    }

    /// 待つ残り
    pub fn left(&self) -> Duration {
        self.left.get()
    }

    /// 待つ残りを、決め直す。`sync` は、答える前の読み直しより長く待つ
    pub fn allow(&self, wait: Duration) {
        self.left.set(wait);
        self.gone.set(None);
    }

    /// `work` の間に過ぎた時間を、待つ残りから引く
    pub fn spend<T>(&self, work: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let done = work();
        self.left.set(self.left().saturating_sub(start.elapsed()));
        done
    }

    /// 読む操作を一つ行い、返事の全体を返す。領域と `--json` は、ここで付ける
    pub fn ask(&self, args: &[&str]) -> Result<Value, Unread> {
        if let Some(why) = self.gone.get() {
            return Err(why);
        }
        if self.left().is_zero() {
            return Err(Unread::Unreachable);
        }
        let done = self.spend(|| self.ask_once(args));
        self.gone
            .set(done.as_ref().err().copied().filter(|own| own.is_lasting()));
        done
    }

    fn ask_once(&self, args: &[&str]) -> Result<Value, Unread> {
        let text = self.run(args).ok_or(Unread::Unreachable)?;
        let own = input::json(&text.0).ok_or(Unread::Unreachable)?;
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
            (Some(true), true, _) => Ok(own),
            (Some(false), false, Some("not_found")) => Err(Unread::NotFound),
            (Some(false), false, Some("not_permitted")) => Err(Unread::NotPermitted),
            (Some(false), false, Some("resync")) => Err(Unread::Resync),
            _ => Err(Unread::Unreachable),
        }
    }

    /// 標準出力と、成功で終わったか。上限までに終わらなければ、止めて `None`
    fn run(&self, args: &[&str]) -> Option<(String, bool)> {
        let program = self.program.as_ref()?;
        let mut command = child::command(program);
        command.args(args).args(["--space", SPACE, "--json"]);
        command.envs(self.places.iter().map(|(name, path)| (*name, path)));
        let deadline = Instant::now() + self.left();
        let (text, good) = child::run(&mut command, None, LARGEST, deadline).ok()?;
        Some((String::from_utf8(text).ok()?, good))
    }
}

/// 約束の版の、2つ目までの数字。1.0になるまでは、ここまで同じでなければ読まない
fn version(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.split('.').map(|own| own.parse().ok());
    parts.next()?.zip(parts.next()?)
}

/// 変化の一続き
pub struct Page {
    pub position: Position,
    /// 変わった記録。知らない種類の変化も、対象を尋ね直す合図とみなす
    pub changed: Vec<Obj>,
    /// 本文を消した記録と版
    pub erased: Vec<Used>,
    pub more: bool,
}

/// `changes` の返事を読む。形が違えば、使わない
pub fn page(own: &Value) -> Result<Page, Unread> {
    let read = || {
        let position = Position::parse(own["data"]["position"].as_str()?)?;
        let (mut changed, mut erased) = (Vec::new(), Vec::new());
        for item in own["data"]["items"].as_array()? {
            let kind = item["type"].as_str()?;
            // 値を持たないものと、知らない種類の対象は、覚えていることがない
            let Some((obj, version)) = record(item["ref"].as_str()?)? else {
                continue;
            };
            changed.push(obj);
            if kind == "redacted" {
                erased.push(Used { obj, version });
            }
        }
        Some(Page {
            position,
            changed,
            erased,
            more: own["more"]["limited"].as_u64()? > 0,
        })
    };
    read().ok_or(Unread::Unreachable)
}

/// 参照の指す記録と版。値を持たない種類は `None`。参照の形でなければ、外側が `None`
fn record(text: &str) -> Option<Option<(Obj, Option<u64>)>> {
    let to = Ref::parse(text)?;
    let own = to.object().and_then(|(target, id, version)| {
        let obj = Kind::from_name(target.name()).and_then(|kind| Obj::new(kind, id, None))?;
        Product::of(obj).map(|_| (obj, version))
    });
    Some(own)
}

/// `list` の返事の、記録と、続きの位置
pub fn listed(own: &Value) -> Result<(Vec<Obj>, Option<String>), Unread> {
    let read = || {
        let items = own["data"]["items"].as_array()?.iter();
        let all = items.map(|item| Some(record(item["ref"].as_str()?)??.0));
        let next = own["more"]["next"].as_str().map(String::from);
        Some((all.collect::<Option<_>>()?, next))
    };
    read().ok_or(Unread::Unreachable)
}

/// 索引のために `show` した1件。中身は、索引に入れないものなら `None`
pub type Shown = (Used, Option<(Told, Option<WmhFile>)>);

/// [`answers`] に、索引に入れる中身を足して読む
pub fn entries(own: &Value, asked: &[Used]) -> Result<Vec<Shown>, Unread> {
    let items = own["data"]["items"].as_array();
    let all = answers(own, asked)?
        .into_iter()
        .zip(items.into_iter().flatten());
    all.map(|((used, told), item)| {
        let entry = told.map(|told| Some((entry(item, used.obj, &told)?, told)));
        let entry = entry
            .map(|own| own.ok_or(Unread::Unreachable))
            .transpose()?;
        Ok((used, entry.map(|(file, told)| (told, file))))
    })
    .collect()
}

/// 索引に入れるのは、受け入れた報告、失敗か中断で終わった記録、今の版が有効な文書のうち、どれかのプロバイダに送れるもの。
/// 外側の `None` は、形が違うこと
fn entry(item: &Value, obj: Obj, told: &Told) -> Option<Option<WmhFile>> {
    let sent = told.value.as_ref();
    let sent = sent.is_some_and(|own| own.ai.readable_by(&Reader::Index));
    if told.condition.status != Status::Ok || !sent {
        return Some(None);
    }
    let detail = item.get("detail")?;
    let state = told.condition.state.as_deref();
    let report = obj.kind() == Kind::WmhReport;
    let kept = match report {
        true => match state {
            Some("accepted") => true,
            Some("recorded") => matches!(detail["result"].as_str(), Some("failed" | "interrupted")),
            _ => false,
        },
        false => state == Some("current"),
    };
    if !kept {
        return Some(None);
    }
    let plain = |own: &Value| {
        let own = own.as_str().unwrap_or_default();
        String::from(own.strip_prefix('\u{feff}').unwrap_or(own))
    };
    let text = match report {
        true => {
            let all = [
                ("本文", "body"),
                ("確かめたこと", "checked"),
                ("確かめていないこと", "unchecked"),
            ];
            let all = all.into_iter().filter_map(|(heading, name)| {
                let own = plain(&detail[name]);
                (!own.is_empty()).then(|| format!("# {heading}\n\n{}\n", own.trim_end()))
            });
            all.collect::<Vec<_>>().join("\n")
        }
        false => plain(&detail["body"]),
    };
    let task = match detail["task"].as_str() {
        None => None,
        Some(own) => Some(record(own)??.0),
    };
    Some(Some(WmhFile {
        obj,
        version: item["version"].as_u64(),
        title: item["title"].as_str()?.into(),
        summary: plain(&item["summary"]),
        updated_at: time(item["updated_at"].as_str()?)?,
        task,
        text,
    }))
}

/// 尋ねるのに、`show` が要るか。報告が訂正されたかは、`resolve` には出ない
pub fn needs_whole(own: &Used) -> bool {
    own.obj.kind() == Kind::WmhReport
}

/// `resolve` と `show` の返事を読む。今は答えられないものは `None`。形が違えば、一つでも使わない
pub fn answers(own: &Value, asked: &[Used]) -> Result<Vec<(Used, Option<Told>)>, Unread> {
    let read = || {
        let mut all = Vec::new();
        for item in own["data"]["items"].as_array()? {
            let name = item["ref"].as_str()?;
            let used = asked.iter().find(|own| own.to_string() == name)?;
            all.push((*used, told(item, used)?));
        }
        Some(all)
    };
    read().ok_or(Unread::Unreachable)
}

/// 外側の `None` は、形が違うこと
fn told(item: &Value, used: &Used) -> Option<Option<Told>> {
    let status = match item["status"].as_str()? {
        "unavailable" => return Some(None),
        own => Status::from_name(own).filter(|own| *own != Status::Unread)?,
    };
    let value = match (status, item.get("ai"), item.get("external")) {
        // どのプロバイダにも送れない
        (Status::Withheld, ..) => Some(Scope {
            ai: Ai::new(Permit::Deny, []),
            external: External::None,
        }),
        (Status::Missing, ..) | (Status::Lost, None, None) => None,
        (_, ai, external) => Some(Scope {
            ai: input::ai(ai?)?,
            external: External::from_name(external?.as_str()?)?,
        }),
    };
    let mut condition = Condition::only(status);
    if matches!(status, Status::Ok | Status::Lost) {
        let named =
            |own: &str| own.len() <= 32 && own.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
        condition.state = match &item["state"] {
            Value::Null => None,
            own => Some(own.as_str().filter(|own| named(own))?.into()),
        };
        condition.newest = match &item["current_version"] {
            Value::Null => None,
            own => Some(
                own.as_u64()
                    .filter(|own| (1..=objects::LARGEST).contains(own))?,
            ),
        };
    }
    // 訂正した報告を送れなければ、`hidden` に名前だけが入る
    let mut hidden = item["hidden"].as_array().into_iter().flatten();
    condition.corrected =
        !item["detail"]["corrected_by"].is_null() || hidden.any(|own| own == "corrected_by");
    Some(Some(Told {
        condition,
        value,
        words: words(item, used).filter(|_| status == Status::Ok),
    }))
}

/// 引用と抜粋を照らす、原本の文。報告は本文と確かめたこと、文書は本文、ほかは題と要点。`show` でなければ `None`
fn words(item: &Value, used: &Used) -> Option<Words> {
    let detail = item.get("detail")?;
    let texts = |own: &Value, names: [&str; 2]| {
        let all = names.iter().filter_map(|name| own[*name].as_str());
        all.map(String::from).collect::<Vec<_>>()
    };
    let (body, others) = match used.obj.kind() {
        Kind::WmhReport => (
            Some(&detail["body"]),
            texts(detail, ["checked", "unchecked"]),
        ),
        Kind::WmhDoc => (Some(&detail["body"]), Vec::new()),
        _ => (None, texts(item, ["title", "summary"])),
    };
    let body = body.and_then(Value::as_str).unwrap_or_default();
    // 初めのBOMは、行にも引用にも入れない
    let body = body.strip_prefix('\u{feff}').unwrap_or(body);
    // 文を伏せてあれば、ないとは言い切れない
    let mut hidden = item["hidden"].as_array().into_iter().flatten();
    let texts = ["title", "summary", "body", "checked", "unchecked"];
    let partial = hidden.any(|own| texts.iter().any(|name| own == name));
    Some(Words {
        body: String::from(body).into(),
        others,
        partial,
    })
}
