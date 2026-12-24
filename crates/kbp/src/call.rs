//! 一回の呼び出し。引数と環境変数から、どの操作にも共通のものを読む（約束の3章）。

use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Read;

use kbp_rules::actors::{ActorKind, Actors, Claim, Given};
use kbp_rules::change::{self, Channel, Request, Source};
use kbp_rules::ids::Ulid;
use kbp_rules::reason::Reason;
use kbp_rules::refs::{Ref, Worded};
use kbp_rules::setup::Checked;
use kbp_rules::visibility::Reader;
use kbp_store::{Space, Store, data_root, settings};

use crate::args::{Args, SECRET_CHECKED};
use crate::input::{Fields, ai_argument};
use crate::ops::{self, Operation, Run};
use crate::peer::{Peer, Unread};
use crate::place::{bad_variable, places, variable};
use crate::refusal::Refusal;
use crate::reply::{Reply, SPACE, wmh_actor};
use crate::stamp::{NewIds, local, now};

/// WMHに尋ねたものの種別か、確かめられない理由
type Kinds = BTreeMap<Ulid, Result<ActorKind, Reason>>;

pub struct Call {
    pub args: Args,
    /// 変更の操作だけにある
    pub op: Option<Ulid>,
    space: Space,
    /// WMHと約束の版が合わなかったときの、更新する製品
    update: Cell<Option<&'static str>>,
}

impl Call {
    /// 引数を解釈し、領域と操作IDを決める
    pub fn new(args: &[OsString]) -> Result<Self, Refusal> {
        let args = Args::parse(args)?;
        let space = match args.value("space") {
            Some(own) => Some(own.to_owned()),
            None => variable("KBP_SPACE")?,
        };
        let space = Space::new(space.as_deref().unwrap_or(SPACE))?;
        if space.name() != SPACE {
            return Err(Refusal::new(
                "unsupported",
                "この版で扱える領域は main だけ",
            ));
        }
        let op = match args.operation.run {
            Run::Version | Run::Read(_) => None,
            Run::Change(_) | Run::Restore(_) => Some(match args.read("op", Ulid::parse)? {
                Some(own) => own,
                None => NewIds::new(now())?.next(),
            }),
        };
        Ok(Self {
            args,
            op,
            space,
            update: Cell::new(None),
        })
    }

    pub fn run(&self) -> Result<Reply, Refusal> {
        let done = match self.args.operation.run {
            Run::Version => return Ok(ops::version()),
            Run::Change(_) if self.args.dry_run() && self.args.operation.name == "init" => {
                let message = "init の --dry-run は、この版では扱えない";
                return Err(Refusal::new("unsupported", message));
            }
            Run::Read(run) | Run::Change(run) | Run::Restore(run) => run(self),
        };
        done.map_err(|mut own| {
            match (own.reason, self.update.get()) {
                (Some(Reason::SecretFound), _) => {
                    own.next = vec![format!("{} --secret-checked", self.args.operation.name)];
                }
                (Some(Reason::KindUnknown), Some(update)) => {
                    own.message += &format!("。WMHと約束の版が合わないので、{update} を更新する");
                }
                _ => {}
            }
            match own.refs.is_empty() || self.for_human() {
                true => own,
                false => own.without_refs(),
            }
        })
    }

    /// 読む相手が人か。送れない対象の参照を出してよいのは、このときだけ（KBP-11）
    pub fn for_human(&self) -> bool {
        let named = self.given().and_then(|own| Ok(own.named()?));
        named.is_ok_and(|own| own.reader == Reader::Human)
    }

    /// 環境変数と引数を分けて渡す。替えたかは、規則が確かめる（KBP-35）
    pub fn given(&self) -> Result<Given, Refusal> {
        let actor = |own: Option<&str>| own.map(Claim::parse).transpose();
        let reader = |own: &str| Reader::parse(own).ok();
        let reader_env = variable("KBP_FOR")?;
        let reader_env = reader_env.map(|own| reader(&own).ok_or_else(|| bad_variable("KBP_FOR")));
        Ok(Given {
            actor_env: actor(variable("KBP_ACTOR")?.as_deref())?,
            actor_arg: actor(self.args.value("as"))?,
            reader_env: reader_env.transpose()?,
            reader_arg: self.args.read("for", reader)?,
        })
    }

    /// 発端。`@<ファイル>` なら、操作のたびにファイルを読む
    /// 読めなければ、その理由を返す。送り直しでは発端を使わないので、断るのは、その照合の後にする
    fn source(&self, ids: &mut NewIds) -> Result<Result<Option<Source>, Reason>, Refusal> {
        let given = match self.args.value("source") {
            Some(own) => Some(own.to_owned()),
            None => variable("KBP_SOURCE")?,
        };
        let Some(mut own) = given else {
            return Ok(Ok(None));
        };
        if let Some(path) = own.strip_prefix('@') {
            let Ok(text) = std::fs::read_to_string(path) else {
                return Ok(Err(Reason::SourceUnreadable));
            };
            own = text.trim_end_matches(['\r', '\n']).into();
        }
        let Some(own) = Ref::parse(&own) else {
            return Ok(Err(Reason::BadSource));
        };
        let worded = |body| Worded {
            id: ids.next(),
            body,
        };
        Ok(Ok(Some(own.map(worded))))
    }

    /// 変更の頼み。`actors` は、名乗ったWMHのActorの種別を、尋ねる要があるかを見るため。今のDBが
    /// 読めなければ `None`
    pub fn request(&self, actors: Option<&Actors>) -> Result<Request, Refusal> {
        let internal = || Refusal::new("internal", "変更の操作ではない");
        let (given, at) = (self.given()?, now());
        let source = self.source(&mut NewIds::new(at)?)?;
        Ok(Request {
            op: self.op.ok_or_else(internal)?,
            operation: change::Operation::from_name(self.args.operation.name)
                .ok_or_else(internal)?,
            checked: self.claimed_kind(&given, actors)?,
            given,
            channel: self
                .args
                .read("channel", Channel::from_name)?
                .unwrap_or(Channel::Cli),
            source_failed: source.as_ref().err().copied(),
            source: source.ok().flatten(),
            at,
            secret_checked: self.args.has(SECRET_CHECKED),
            dry_run: self.args.dry_run(),
        })
    }

    /// 名乗ったのが、まだ覚えていないWMHのActorなら、種別を尋ねる。今のDBが読めなければ、尋ねるときに
    /// 名乗る担当も分からないので、尋ねない
    fn claimed_kind(
        &self,
        given: &Given,
        actors: Option<&Actors>,
    ) -> Result<Option<ActorKind>, Refusal> {
        let claim = given.actor_env.as_ref().or(given.actor_arg.as_ref());
        match (claim, actors) {
            (Some(Claim::Wmh(id)), Some(own)) if own.connected() => {
                Ok(self.checked(*id, own)?.kind.ok())
            }
            _ => Ok(None),
        }
    }

    /// WMHのActorと種別。もう覚えているものは、尋ねない
    pub fn checked(&self, id: Ulid, actors: &Actors) -> Result<Checked, Refusal> {
        let [own] = self.checked_by(actors.automation, [id], actors)?;
        Ok(own)
    }

    /// 自動処理の担当 `by` として、まとめて尋ねる。確かめられなくても、断るかは規則が決める（KBP-20）
    pub fn checked_by<const N: usize>(
        &self,
        by: Option<Ulid>,
        ids: [Ulid; N],
        actors: &Actors,
    ) -> Result<[Checked; N], Refusal> {
        let known = |id: &Ulid| actors.all.get(id).map(|own| own.kind);
        let asked: Vec<Ulid> = ids.into_iter().filter(|id| known(id).is_none()).collect();
        let found = match by {
            Some(by) if !asked.is_empty() => self.ask_kinds(by, &asked)?,
            _ => BTreeMap::new(),
        };
        let asked = |id: &Ulid| found.get(id).copied().unwrap_or(Err(Reason::KindUnknown));
        Ok(ids.map(|id| Checked {
            id,
            kind: known(&id).map_or_else(|| asked(&id), Ok),
        }))
    }

    /// 尋ねたものの種別か、確かめられない理由。答えがなければ入れない
    fn ask_kinds(&self, by: Ulid, ids: &[Ulid]) -> Result<Kinds, Refusal> {
        let places = places(self.args.value("data"))?;
        let wmh = Peer::wmh(&places, &settings(&places.config_dir)?)?;
        let refs: Vec<String> = ids.iter().map(|id| wmh_actor(*id)).collect();
        let named = wmh_actor(by);
        let mut args = vec!["resolve", "--as", &named, "--for", "index"];
        args.extend(refs.iter().map(String::as_str));
        let data = match wmh.ask(&args) {
            Ok(own) => own,
            // 担当ごと断られると、ほかも確かめられない。今渡された担当なら、渡し直せば通る
            Err(own @ (Unread::NotFound | Unread::NotPermitted)) if ids.contains(&by) => {
                let reason = match own {
                    Unread::NotFound => Reason::NotFound,
                    _ => Reason::CannotReadWmh,
                };
                return Ok(ids.iter().map(|id| (*id, Err(reason))).collect());
            }
            Err(Unread::Unreachable | Unread::NotFound | Unread::NotPermitted) => {
                return Ok(BTreeMap::new());
            }
            Err(Unread::Mismatch { update }) => {
                self.update.set(Some(update));
                return Ok(BTreeMap::new());
            }
        };
        let items = data["items"].as_array().into_iter().flatten();
        let kinds = items.filter_map(|own| {
            let at = refs.iter().position(|id| own["ref"] == **id)?;
            let kind = match own["status"].as_str()? {
                "ok" => Ok(ActorKind::from_name(own["actor_kind"].as_str()?)?),
                "not_found" => Err(Reason::NotFound),
                _ => return None,
            };
            Some((ids[at], kind))
        });
        Ok(kinds.collect())
    }

    /// 読むだけの操作の、読む相手を確かめる
    pub fn reader(&self, actors: &Actors) -> Result<Reader, Refusal> {
        let given = self.given()?;
        let kind = self.claimed_kind(&given, Some(actors))?;
        Ok(actors.reader(given.named()?, kind)?)
    }

    /// 読むだけの操作の、領域、担当の一覧、読む相手
    pub fn opened(&self) -> Result<(Store, Actors, Reader), Refusal> {
        let store = self.store()?;
        let actors = store.actors()?;
        let reader = self.reader(&actors)?;
        Ok((store, actors, reader))
    }

    /// 引数と `--input` の項目を合わせる
    pub fn fields(&self) -> Result<Fields, Refusal> {
        let mut fields = match self.args.value("input") {
            None => Fields::default(),
            Some(from) => Fields::parse(&read_input(from)?)?,
        };
        let Operation {
            texts,
            lists,
            flags,
            ..
        } = self.args.operation;
        for name in *texts {
            let own = match *name {
                "ai" => self.args.read(name, ai_argument)?,
                _ => self.args.value(name).map(Into::into),
            };
            if let Some(own) = own {
                fields.put(name, own)?;
            }
        }
        for name in *lists {
            let own = self.args.values(name);
            if !own.is_empty() {
                fields.put(name, own.into())?;
            }
        }
        for name in flags.iter().filter(|name| self.args.has(name)) {
            fields.put(name, true.into())?;
        }
        Ok(fields)
    }

    /// 今ある領域
    pub fn store(&self) -> Result<Store, Refusal> {
        let places = places(self.args.value("data"))?;
        let (root, settings) = (data_root(&places)?, settings(&places.config_dir)?);
        Ok(Store::new(&root, &self.space, &settings, local))
    }
}

/// 渡されたファイルか、標準入力（`-`）。始めのBOMは除く
pub fn read_input(from: &str) -> Result<String, Refusal> {
    let mut text = String::new();
    let read = match from {
        "-" => std::io::stdin().read_to_string(&mut text).map(|_| text),
        path => std::fs::read_to_string(path),
    };
    let read = read.map(|own| own.trim_start_matches('\u{feff}').into());
    read.map_err(|_| Refusal::invalid("渡されたファイルを、UTF-8の文章として読めない"))
}
