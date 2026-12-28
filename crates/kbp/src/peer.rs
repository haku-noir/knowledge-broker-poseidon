//! ほかの製品の実行ファイルを、決めた環境で呼び、返事を読む（約束の1章、`docs/detail.md` の2章）。

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use kbp_rules::archive::time;
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::{self, Kind, Obj};
use kbp_rules::quote::Words;
use kbp_rules::reason::Reason;
use kbp_rules::record::{Condition, Product, Status, Told, UNDONE, Used};
use kbp_rules::refs::Ref;
use kbp_rules::visibility::{Ai, External, Permit, Reader, Scope};
use kbp_store::{Places, Position, Settings, WmhFile, data_root};
use serde_json::Value;

use crate::child::{self, find};
use crate::input;
use crate::refusal::Refusal;
use crate::reply::{CONTRACT, SPACE, wmh_actor};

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
    pub fn told(self, product: Product) -> (&'static str, String) {
        match self {
            Self::Unreachable | Self::Resync => {
                ("stale_source", format!("{}に届かない", product.label()))
            }
            Self::NotFound | Self::NotPermitted => {
                let why = "WMHを読む自動処理の担当が、WMHにいないか、活動を終えている";
                ("stale_source", why.into())
            }
            Self::Mismatch(reason) => ("product_mismatch", reason.message().into()),
        }
    }

    /// 記録を読めなかったときの、[`Self::told`]
    pub fn about_records(self, product: Product) -> (&'static str, String) {
        match self {
            Self::Mismatch(_) => ("product_mismatch", self.reason().message().into()),
            _ => self.told(product),
        }
    }

    /// 初めて使う記録を、確かめられずに断る理由
    pub fn reason(self) -> Reason {
        match self {
            Self::Mismatch(Reason::KbpOutdated) => Reason::RecordKbpOutdated,
            Self::Mismatch(own @ Reason::TurnOutdated) => own,
            Self::Mismatch(_) => Reason::RecordOutdated,
            _ => Reason::RecordUnread,
        }
    }

    /// もう一度呼んでも、同じになるか
    fn is_lasting(self) -> bool {
        matches!(self, Self::Unreachable | Self::Mismatch(_))
    }
}

/// 後に読む製品に取り置く時間。待つ上限が短ければ、その4割
const OWN: Duration = Duration::from_millis(800);

/// 相手の製品
pub struct Peer {
    product: Product,
    /// 相手の約束の版が古いときの理由
    outdated: Reason,
    /// 実行ファイルの絶対パス。見つからなければ `None`
    program: Option<PathBuf>,
    /// 相手に渡す場所。3製品で同じ
    places: [(&'static str, PathBuf); 2],
    /// 待つ上限
    wait: Duration,
    /// 待つ残り。1回の `kbp` の全部で、どの製品とも分け合う
    left: Rc<Cell<Duration>>,
    /// 一度届かなければ、その訳を覚えて、もう呼ばない
    gone: Cell<Option<Unread>>,
}

impl Peer {
    /// 製品ごとの違いは、ここで決める。返事の読み方は、[`page`] と [`answers`]
    pub fn of(
        product: Product,
        places: &Places,
        settings: &Settings,
        left: &Rc<Cell<Duration>>,
    ) -> Result<Self, Refusal> {
        let (outdated, own, [data, config]) = match product {
            Product::Wmh => (
                Reason::WmhOutdated,
                &settings.wmh,
                ["WMH_DATA", "WMH_CONFIG"],
            ),
            Product::Acz => (
                Reason::TurnOutdated,
                &settings.acz,
                ["ACZ_DATA", "ACZ_CONFIG"],
            ),
        };
        let root = data_root(places)?.path().to_owned();
        Ok(Self {
            product,
            outdated,
            program: own.clone().or_else(|| find(product.name())),
            places: [(data, root), (config, places.config_dir.clone())],
            wait: settings.peer_wait,
            left: left.clone(),
            gone: Cell::default(),
        })
    }

    /// この領域では使わない製品か。WMHは、つないだ領域なら必ずあるものとし、見つからなければ、届かないとみなす
    pub fn is_unused(&self) -> bool {
        self.product == Product::Acz && self.program.is_none()
    }

    /// 自動処理の担当 `by` の名乗りと、読む相手の指定。ACZの読む操作は、担当を受けない
    pub fn reading(&self, by: Ulid) -> Vec<String> {
        let mut all = vec!["--for".into(), "index".into()];
        if self.product == Product::Wmh {
            all.splice(0..0, ["--as".into(), wmh_actor(by)]);
        }
        all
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

    /// 待つ残りから、この製品の分を取り置いて、先に読む製品への `work` を行う
    pub fn saving<T>(&self, work: impl FnOnce() -> T) -> T {
        let own = OWN.min(self.wait * 2 / 5).min(self.left());
        self.left.set(self.left() - own);
        let done = work();
        self.left.set(self.left() + own);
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
    /// 変わった記録。知らない種類の変化も、対象を尋ね直す合図とみなす。会話なら、変わった最初のTurnで、そこから後の全部を指す
    pub changed: Vec<Obj>,
    /// 本文を消した記録と版と、消した日時。会話なら、同じく最初のTurn。日時を読めなければ、いつまでも後とみなす
    pub erased: Vec<(Used, Time)>,
    /// 公開範囲を変えた記録
    pub shut: Vec<Obj>,
    pub more: bool,
    /// 続きを読むときに渡す位置
    pub next: String,
}

/// `changes` の返事を読む。形が違えば、使わない
pub fn page(own: &Value) -> Result<Page, Unread> {
    let read = || {
        let position = Position::parse(own["data"]["position"].as_str()?)?;
        let (mut changed, mut erased, mut shut) = (Vec::new(), Vec::new(), Vec::new());
        for item in own["data"]["items"].as_array()? {
            let kind = item["type"].as_str()?;
            // 値を持たないものと、知らない種類の対象は、覚えていることがない
            // 会話の件で、最初のTurnの番号がなければ、会話の全部
            let first = match item.get("first_turn") {
                None | Some(Value::Null) => 1,
                Some(own) => own.as_u64().filter(|own| *own > 0)?,
            };
            let Some((obj, version)) = record(item["ref"].as_str()?, first)? else {
                continue;
            };
            changed.push(obj);
            match kind {
                "redacted" => {
                    let at = item["at"].as_str().and_then(time);
                    erased.push((Used { obj, version }, at.unwrap_or(Time(i64::MAX as u64))));
                }
                "visibility" => shut.push(obj),
                _ => {}
            }
        }
        let next = own["more"]["next"].as_str().map(String::from);
        Some(Page {
            position,
            changed,
            erased,
            shut,
            more: own["more"]["limited"].as_u64()? > 0,
            next: next.unwrap_or_else(|| position.to_string()),
        })
    };
    read().ok_or(Unread::Unreachable)
}

/// 参照の指す記録と版。会話なら、Turn `turn` とする。値を持たない種類は `None`。参照の形でなければ、外側が `None`
fn record(text: &str, turn: u64) -> Option<Option<(Obj, Option<u64>)>> {
    let to = Ref::parse(text)?;
    let own = to.object().and_then(|(target, id, version)| {
        let kind = Kind::from_name(target.name())?;
        let turn = (kind == Kind::Turn).then_some(turn);
        let obj = Obj::new(kind, id, turn)?;
        Product::of(obj).map(|_| (obj, version))
    });
    Some(own)
}

/// `list` の返事の、記録と、続きの位置
pub fn listed(own: &Value) -> Result<(Vec<Obj>, Option<String>), Unread> {
    let read = || {
        let items = own["data"]["items"].as_array()?.iter();
        let all = items.map(|item| Some(record(item["ref"].as_str()?, 1)??.0));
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
        Some(own) => Some(record(own, 1)??.0),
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
    let turn = used.obj.kind() == Kind::Turn;
    let status = match item["status"].as_str()? {
        "unavailable" => return Some(None),
        // 送る前のTurnの値は、まだ決まっていない。送って決まっても、変化には出ない
        "ok" | "undone" if turn && item["state"] == "waiting" => return Some(None),
        "undone" if turn => Status::Ok,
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
            // 会話の待ち、応答中、終わりの移り変わりは、変わったとみなさないので、覚えない
            _ if turn => (item["status"] == UNDONE).then(|| UNDONE.into()),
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

/// Turnごとの発言と、続きを読むときに渡すもの
pub type Said = (Vec<(u64, Words)>, Option<String>);

/// `thread read` の返事を読む。送れないTurnと失われたTurnは入れない
pub fn said(own: &Value) -> Result<Said, Unread> {
    let read = || {
        let mut all = Vec::new();
        for turn in own["data"]["turns"].as_array()? {
            let no = turn["no"].as_u64()?;
            let Some(said) = turn["utterances"].as_array() else {
                continue;
            };
            let mut words = Words::default();
            for own in said {
                words.others.push(own["text"].as_str()?.into());
                // 鍵の形の文字列は、伏せて返る
                words.partial |= own["masked"].as_u64() != Some(0);
            }
            all.push((no, words));
        }
        Some((all, own["more"]["next"].as_str().map(String::from)))
    };
    read().ok_or(Unread::Unreachable)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 約束の例（`contracts/acz-io/examples/`）の返事
    fn example(name: &str) -> Value {
        let folder = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../contracts/acz-io/examples"
        );
        let text = std::fs::read_to_string(format!("{folder}/{name}.json")).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()["stdout"].take()
    }

    #[test]
    fn the_changes_of_acz_are_read_as_the_contract_shows() {
        let own = page(&example("changes.redacted")).unwrap();
        let from = "acz:thread/01QAP30VM0P3WHJWZ8S2GTZJ0Y#turn=7";
        let changed: Vec<_> = own.changed.iter().map(ToString::to_string).collect();
        let erased: Vec<_> = own.erased.iter().map(|own| own.0.to_string()).collect();
        assert_eq!((changed, erased), (vec![from.into()], vec![from.into()]));
        assert!(!own.more && own.next == own.position.to_string());
        let own = page(&example("changes.limited")).unwrap();
        assert!(own.more && own.next.ends_with(":55") && own.erased.is_empty());
        for name in ["changes.ok", "changes.automation", "changes.start"] {
            assert!(page(&example(name)).is_ok(), "{name}");
        }
    }

    #[test]
    fn the_turns_of_acz_are_read_as_the_contract_shows() {
        let mut met = std::collections::BTreeSet::new();
        for name in [
            "resolve.ok",
            "resolve.mixed",
            "resolve.lost-turn",
            "resolve.title-hidden",
        ] {
            for item in example(name)["data"]["items"].as_array().unwrap() {
                let to = Ref::parse(item["ref"].as_str().unwrap()).unwrap();
                // KBPが尋ねるのは、一つのTurnだけ
                let [used] = Used::all(&to)[..] else { continue };
                if Product::of(used.obj) != Some(Product::Acz) {
                    continue;
                }
                let one = serde_json::json!({"data": {"items": [item]}});
                let (_, told) = answers(&one, &[used]).unwrap().remove(0);
                let own = told.unwrap();
                let valued = own.value.is_some();
                met.insert((own.condition.status.name(), valued));
            }
        }
        let all = [
            ("lost", false),
            ("not_found", false),
            ("ok", true),
            ("withheld", true),
        ];
        assert_eq!(met.into_iter().collect::<Vec<_>>(), all);
    }

    #[test]
    fn what_was_said_is_read_as_the_contract_shows() {
        let (all, next) = said(&example("thread-read.masked")).unwrap();
        assert_eq!((all.len(), all[0].0, next), (1, 7, None));
        assert_eq!((all[0].1.others.len(), all[0].1.partial), (2, true));
        let (all, next) = said(&example("thread-read.paged")).unwrap();
        assert!(!all.is_empty() && next.is_some());
        for name in [
            "ok",
            "index",
            "undone",
            "lost-turn",
            "withheld-turn",
            "lost",
        ] {
            assert!(
                said(&example(&format!("thread-read.{name}"))).is_ok(),
                "{name}"
            );
        }
    }
}
