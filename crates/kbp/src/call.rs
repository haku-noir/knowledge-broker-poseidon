//! 一回の呼び出し。引数と環境変数から、どの操作にも共通のものを読む（約束の3章）。

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Read;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use kbp_rules::actors::{ActorKind, Actors, Answer, By, Claim, Found, Given, Named, standing};
use kbp_rules::change::{self, Channel, Request};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::reason::Reason;
use kbp_rules::record::{Product, Used};
use kbp_rules::refs::{Ref, Worded};
use kbp_rules::setup::Checked;
use kbp_rules::visibility::Reader;
use kbp_store::{Space, Store, StoreError, data_root, settings};
use serde_json::{Value, json};

use crate::args::{Args, DECIDED_BY, SECRET_CHECKED};
use crate::input::{Fields, ai_argument};
use crate::ops::{self, Operation, Run};
use crate::peer::{Peer, Unread};
use crate::place::{bad_variable, places, variable};
use crate::records::Caught;
use crate::refusal::Refusal;
use crate::reply::{Reply, SPACE, wmh_actor};
use crate::stamp::{NewIds, local, now, rfc3339};

pub const PENDING: &str = "元の記録の公開範囲を確かめ直しているため、確認待ちのものは返していない";

/// WMHに尋ねたものの答え
type Answers = BTreeMap<Ulid, Answer>;

pub struct Call {
    pub args: Args,
    /// 変更の操作だけにある
    pub op: Option<Ulid>,
    space: Space,
    /// WMHの答えを使えなかった訳
    unread: Cell<Option<Unread>>,
    /// 相手に届かなかったことなど、読んだ所で分かった知らせ
    stale: RefCell<Vec<Value>>,
    pending_scope: Arc<AtomicBool>,
    pending_excerpt: Arc<AtomicBool>,
    /// 相手の製品
    peers: OnceCell<Vec<(Product, Peer)>>,
    /// 変化を読み終えた所
    pub caught: RefCell<BTreeMap<Product, Caught>>,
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
            unread: Cell::new(None),
            stale: RefCell::default(),
            pending_scope: Arc::default(),
            pending_excerpt: Arc::default(),
            peers: OnceCell::new(),
            caught: RefCell::default(),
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
        let done = done.map(|mut own| {
            own.warnings.append(&mut self.stale.borrow_mut());
            let notices = [
                (&self.pending_scope, PENDING),
                (
                    &self.pending_excerpt,
                    "抜粋は原本を確かめ直している途中なので、一時的に伏せている",
                ),
            ];
            for (flag, message) in notices {
                if !flag.load(Ordering::Relaxed) {
                    continue;
                }
                if let Some(w) = own
                    .warnings
                    .iter_mut()
                    .find(|w| w["code"] == "stale_source")
                {
                    w["message"] =
                        format!("{}。{message}", w["message"].as_str().unwrap_or_default()).into();
                } else {
                    own.warnings
                        .push(json!({"code":"stale_source","message":message}));
                }
            }
            own
        });
        done.map_err(|mut own| {
            let name = self.args.operation.name;
            match own.reason {
                Some(Reason::SecretFound) => own.next = vec![format!("{name} --secret-checked")],
                Some(Reason::KindUnknown) => {
                    if let Some(why) = self.unread.get() {
                        own.message += &format!("。{}", why.told(Product::Wmh).1);
                    }
                    if let Some(op) = self.op {
                        own.message += "。同じ操作IDで、後から送り直せる";
                        own.next = vec![format!("{name} --op {op}")];
                    }
                }
                Some(Reason::RefWithheld | Reason::ReviewNeedsPerson) if self.may_be_human() => {
                    own.message += "。人が本人として行うなら、--for human を付ける";
                }
                _ => {}
            }
            own
        })
    }

    /// 人が、読む相手を示さずに行ったか。エージェントは読む相手を替えられないので、`--for human` を勧めない
    fn may_be_human(&self) -> bool {
        let Ok(given) = self.given() else {
            return false;
        };
        let person = |own: &Claim| {
            let actors = self.store().and_then(|own| Ok(own.actors()?));
            actors.is_ok_and(|all| all.is_person(own))
        };
        let fixed = given.actor_env.is_some() || given.reader_env.is_some();
        !fixed
            && given.reader_arg != Some(Reader::Human)
            && given.actor_arg.is_some_and(|own| person(&own))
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

    /// 渡された発端。`@<ファイル>` なら、操作のたびにファイルを読む
    /// 読めなければ、その理由を返す。送り直しでは発端を使わないので、断るのは、その照合の後にする
    fn source(&self) -> Result<Option<Result<Ref, Reason>>, Refusal> {
        let given = match self.args.value("source") {
            Some(own) => Some(own.to_owned()),
            None => variable("KBP_SOURCE")?,
        };
        Ok(given.map(|own| spoken(own).map(|own| self.kept(own))))
    }

    /// `--source` を渡したときの、`KBP_SOURCE` の発端
    fn during(&self) -> Option<Result<Ref, Reason>> {
        self.args.value("source")?;
        let given = variable("KBP_SOURCE").map_err(|_| Reason::BadSource);
        given.transpose().map(|own| spoken(own?))
    }

    /// 参照を保存する形にする。登録を読めなければ、どの名前も文字にする
    pub fn kept(&self, own: Ref) -> Ref {
        let known = own.is_git().then(|| self.store().ok()?.collections().ok());
        let known = known.flatten().unwrap_or_default();
        own.kept(|repo| known.iter().any(|own| own.repo == *repo))
    }

    /// 変更の頼み。`actors` は、WMHに尋ねるときに名乗る担当と、覚えている状態を見るため。今のDBが読めなければ
    /// `None` で、尋ねない
    pub fn request(&self, actors: Option<&Actors>) -> Result<Request, Refusal> {
        let internal = || Refusal::new("internal", "変更の操作ではない");
        let (given, at) = (self.given()?, now());
        let (source, during) = (self.source()?, self.during());
        // 食い違う名乗りでは、尋ねない（KBP-35）
        given.named()?;
        let mut checked = Err(Reason::KindUnknown);
        if let Some(own) = actors {
            // 書く操作でも、似た知識や、断る文を返す
            // 今書いている発端のTurnは、尋ねない。応答の途中のTurnを、ACZと待ち合わないため
            let turns = source.iter().chain(&during).flatten();
            let turns: Vec<_> = turns.flat_map(Used::all).map(|own| own.obj).collect();
            let (store, reader) = (self.store()?, given.named()?.reader);
            let ask = || self.now_of(claim(&given), "操作する人", at, own);
            checked = match reader {
                Reader::AnyAi | Reader::Provider(_) if own.connected() => {
                    self.saving(&store, &turns, ask)??
                }
                _ => ask()?,
            };
            self.follow(&store, own, &reader, &turns)?;
        }
        let mut ids = NewIds::new(at)?;
        let worded = |body| Worded {
            id: ids.next(),
            body,
        };
        Ok(Request {
            op: self.op.ok_or_else(internal)?,
            op_given: self.args.value("op").is_some(),
            operation: change::Operation::from_name(self.args.operation.name)
                .ok_or_else(internal)?,
            checked,
            given,
            channel: self
                .args
                .read("channel", Channel::from_name)?
                .unwrap_or(Channel::Cli),
            source_failed: source.as_ref().and_then(|own| own.as_ref().err().copied()),
            source: source.and_then(Result::ok).map(|own| own.map(worded)),
            during,
            at,
            secret_checked: self.args.has(SECRET_CHECKED),
            dry_run: self.args.dry_run(),
        })
    }

    /// 変更で名乗ったか、判断した人として挙げられたWMHのActorの、今の状態を尋ね、覚えていたものを新しくする
    /// （約束の3章）。答えがなければ、覚えている状態で決めることになるので、そのことを知らせる（KBP-20）。
    /// `whose` は、知らせに出す呼び方
    pub fn now_of(
        &self,
        own: Option<&Claim>,
        whose: &str,
        at: Time,
        actors: &Actors,
    ) -> Result<Answer, Refusal> {
        let Some(id) = claimed(own, actors) else {
            return Ok(Err(Reason::KindUnknown));
        };
        let seen = actors.all.get(&id).and_then(|own| own.seen);
        let own = self.one(id, actors)?;
        let own = match own {
            // 覚えている自動処理の担当が、自分で断られたなら、活動を終えている
            Err(Reason::CannotReadWmh) => Ok(Found {
                kind: ActorKind::Automation,
                active: false,
                admin: None,
                before: seen,
            }),
            own => own.map(|own| Found {
                before: seen,
                ..own
            }),
        };
        match (seen, standing(own)) {
            (Some(before), Some(now)) if !self.args.dry_run() => {
                // 覚えられないほどDBが使えなくても、控えから戻す操作は続けられる。ほかの変更は、この後で断られる
                let saved = self.store()?.saw(id, before, now, at);
                if let Err(error @ StoreError::Busy) = saved {
                    return Err(error.into());
                }
            }
            (Some((_, before)), None) => {
                let why = self.unread.get().unwrap_or(Unread::Unreachable);
                let (code, why) = why.told(Product::Wmh);
                let message = format!(
                    "{why}。{whose}は、{} に確かめた状態で決めた",
                    rfc3339(before)
                );
                let told = json!({"code": code, "message": message});
                self.warn(told);
            }
            _ => {}
        }
        Ok(own)
    }

    fn one(&self, id: Ulid, actors: &Actors) -> Result<Answer, Refusal> {
        let answers = match actors.automation {
            Some(by) => self.ask("resolve", by, &[id])?,
            None => Answers::new(),
        };
        Ok(answer(&answers, id))
    }

    /// 渡されたWMHのActorと、WMHの答え。もう覚えているものは、尋ねない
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
        let asked = ids.into_iter().filter(|id| !actors.all.contains_key(id));
        let asked: Vec<Ulid> = asked.collect();
        let answers = match by {
            Some(by) if !asked.is_empty() => self.ask("resolve", by, &asked)?,
            _ => Answers::new(),
        };
        Ok(ids.map(|id| Checked {
            id,
            answer: answer(&answers, id),
        }))
    }

    /// WMHを読む担当を `to` に付け替える頼みと、`to` の答え。今の担当はWMHにいないことがあるので、`to` を名乗って、操作する人も一緒に尋ねる
    pub fn handover(&self, store: &Store, to: Ulid) -> Result<(Request, Checked), Refusal> {
        let (mut request, actors) = (self.request(None)?, store.actors()?);
        if !actors.connected() {
            return Err(Reason::NoAutomation.into());
        }
        let me = claimed(claim(&request.given), &actors);
        let ids: Vec<Ulid> = [to].into_iter().chain(me).collect();
        let answers = self.ask("show", to, &ids)?;
        let own = Checked {
            id: to,
            answer: answer(&answers, to),
        };
        if let Some(me) = me {
            let before = actors.all.get(&me).and_then(|own| own.seen);
            request.checked = answer(&answers, me).map(|own| Found { before, ..own });
            // `to` が断られたときの答えは、操作する人のものではないので、覚えない
            if let (Some(before), Some(now), Ok(_), false) = (
                before,
                standing(request.checked),
                own.answer,
                request.dry_run,
            ) {
                store.saw(me, before, now, request.at)?;
            }
        }
        Ok((request, own))
    }

    /// `resolve` か `show` で、WMHに尋ねる。答えのないものは入れない
    fn ask(&self, operation: &str, by: Ulid, ids: &[Ulid]) -> Result<Answers, Refusal> {
        let refs: Vec<String> = ids.iter().map(|id| wmh_actor(*id)).collect();
        let named = wmh_actor(by);
        let mut args = vec![operation, "--as", &named, "--for", "index"];
        args.extend(refs.iter().map(String::as_str));
        let own = match self.peer(Product::Wmh)?.ask(&args) {
            Ok(own) => own,
            // 担当ごと断られると、ほかも確かめられない。その担当を尋ねていたなら、それが答えになる
            Err(own @ (Unread::NotFound | Unread::NotPermitted)) if ids.contains(&by) => {
                let reason = match own {
                    Unread::NotFound => Reason::NotFound,
                    _ => Reason::CannotReadWmh,
                };
                return Ok(ids.iter().map(|id| (*id, Err(reason))).collect());
            }
            Err(own) => {
                self.unread.set(Some(own));
                return Ok(match own {
                    // 待っても分からないので、答えがないのとは分ける
                    Unread::Mismatch(reason) => ids.iter().map(|id| (*id, Err(reason))).collect(),
                    _ => Answers::new(),
                });
            }
        };
        let items = own["data"]["items"].as_array().into_iter().flatten();
        let answers = items.filter_map(|own| {
            let at = refs.iter().position(|id| own["ref"] == **id)?;
            let answer = match own["status"].as_str()? {
                "ok" => Ok(Found {
                    kind: ActorKind::from_name(own["actor_kind"].as_str()?)?,
                    active: match own["state"].as_str()? {
                        "active" => true,
                        "retired" => false,
                        _ => return None,
                    },
                    admin: own["detail"]["admin"].as_bool(),
                    before: None,
                }),
                "not_found" => Err(Reason::NotFound),
                _ => return None,
            };
            Some((ids[at], answer))
        });
        Ok(answers.collect())
    }

    /// 読むだけの操作の、読む相手を確かめる。名乗ったのが、まだ覚えていないWMHのActorなら、種別を尋ねる
    pub fn reader(&self, actors: &Actors) -> Result<Reader, Refusal> {
        let (named, answer) = self.named(actors)?;
        Ok(actors.reader(named, answer)?)
    }

    /// 人が、本人として読む操作の、読む人と、読む相手
    pub fn person(&self, actors: &Actors) -> Result<(By, Reader), Refusal> {
        let (named, answer) = self.named(actors)?;
        if named.reader != Reader::Human {
            return Err(Reason::NeedsPerson.into());
        }
        let own = actors.caller(named, answer)?;
        Ok((own.by, own.named.reader))
    }

    /// 名乗りと、まだ覚えていないWMHのActorなら、その種別
    fn named(&self, actors: &Actors) -> Result<(Named, Answer), Refusal> {
        let given = self.given()?;
        let new = claimed(claim(&given), actors).filter(|id| !actors.all.contains_key(id));
        let answer = match new {
            Some(id) => self.one(id, actors)?,
            None => Err(Reason::KindUnknown),
        };
        Ok((given.named()?, answer))
    }

    /// 読むだけの操作の、領域、担当の一覧、読む相手。AIに返すなら、先に、ほかの製品の変化を読む
    pub fn opened(&self) -> Result<(Store, Actors, Reader), Refusal> {
        let store = self.store()?;
        let actors = store.actors()?;
        let reader = self.reader(&actors)?;
        self.follow(&store, &actors, &reader, &[])?;
        Ok((store, actors, reader))
    }

    /// 返事に付ける知らせを足す。待つ間に同じことが続いても、一度だけにする
    pub fn warn(&self, own: Value) {
        let mut all = self.stale.borrow_mut();
        if !all.contains(&own) {
            all.push(own);
        }
    }

    /// 相手の製品。待つ残りと、届かなかったことを、1回の `kbp` で分け合うので、一度だけ作る
    pub fn peer(&self, own: Product) -> Result<&Peer, Refusal> {
        let all = match self.peers.get() {
            Some(all) => all,
            None => {
                let places = places(self.args.value("data"))?;
                let settings = settings(&places.config_dir)?;
                let left = Rc::new(Cell::new(settings.peer_wait));
                let all = Product::ALL.into_iter();
                let all = all.map(|own| Ok((own, Peer::of(own, &places, &settings, &left)?)));
                let all = all.collect::<Result<_, Refusal>>()?;
                self.peers.get_or_init(|| all)
            }
        };
        let own = all.iter().find(|one| one.0 == own);
        own.map(|own| &own.1)
            .ok_or_else(|| Refusal::new("internal", "知らない製品"))
    }

    /// 相手の製品を待つ残りと、届かなかったことを、初めに戻す
    pub fn renew(&self) {
        let all = self.peers.get().into_iter().flatten();
        all.for_each(|own| own.1.renew());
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
            alone,
            ..
        } = self.args.operation;
        let alone = alone.then_some(&DECIDED_BY);
        // 読み方の指定で、項目ではない
        let texts = texts
            .iter()
            .filter(|own| !["input", "limit", "match", "count"].contains(*own));
        for name in texts.chain(alone) {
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
        let mut store = Store::new(&root, &self.space, &settings, local);
        store.pending_scope = Arc::clone(&self.pending_scope);
        store.pending_excerpt = Arc::clone(&self.pending_excerpt);
        Ok(store)
    }
}

pub fn claim(given: &Given) -> Option<&Claim> {
    given.actor_env.as_ref().or(given.actor_arg.as_ref())
}

/// 発端を読む。`@<ファイル>` なら、その中身
fn spoken(mut own: String) -> Result<Ref, Reason> {
    if let Some(path) = own.strip_prefix('@') {
        let text = std::fs::read_to_string(path).map_err(|_| Reason::SourceUnreadable)?;
        own = text.trim_end_matches(['\r', '\n']).into();
    }
    Ref::parse(&own).ok_or(Reason::BadSource)
}

/// 挙げられたWMHのActor。つないでいない領域では、尋ねる先がないので `None`
fn claimed(own: Option<&Claim>, actors: &Actors) -> Option<Ulid> {
    match own {
        Some(Claim::Wmh(id)) if actors.connected() => Some(*id),
        _ => None,
    }
}

fn answer(all: &Answers, id: Ulid) -> Answer {
    all.get(&id).copied().unwrap_or(Err(Reason::KindUnknown))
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
