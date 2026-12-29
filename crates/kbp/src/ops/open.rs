//! 段階ごとに開く（`docs/detail.md` の6章）。知識、台帳の資料（写しを含む）、取り込み元の文書、WMHの報告と文書、旧い参照。

use std::fmt::Write;
use std::ops::Range;

use kbp_rules::archive::{Section, Sections, opening, records_at, sections};
use kbp_rules::collection::WMH;
use kbp_rules::material::Class;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reading::{Body, Cut, MOST, Miss, end, line_range};
use kbp_rules::reason::Reason;
use kbp_rules::refs::{Ref, Target};
use kbp_rules::visibility::{Ai, Reader, Scope};
use kbp_store::{Citing, Documents, Found, Known, Proved, Sourced, Store, View, mark, mark_text};
use serde_json::{Value, json};

use crate::call::Call;
use crate::input;
use crate::old::{self, Old, Table};
use crate::ops::matching::heading;
use crate::ops::page;
use crate::ops::plan::Hiding;
use crate::ops::search;
use crate::reading::{self, Closed, Paper, Papers};
use crate::records::{Refreshed, unfinished};
use crate::refusal::Refusal;
use crate::reply::{Reply, ai_json, lines};
use crate::value_file::{ValueFile, limited};

/// 開く参照の、引数の呼び名
pub const OPENED: &str = "opened";
/// 一度に返す、目次と、段4の件数
const TOC: usize = 200;
const ROWS: usize = 10;

struct Asked {
    to: Ref,
    level: u8,
    /// 上限を付けないか
    all: bool,
    after: Option<String>,
    /// 会話の値のファイルがないか
    bare: bool,
    /// 旧い参照の番号が発言でなく、近くの発言を開くか
    passed: bool,
}

/// 段4の1件
struct Row {
    /// 会話の値のファイルに書く、参照と値
    name: String,
    ai: Ai,
    /// `name` より厳しい、根拠の指す先
    stricter: Option<(String, Ai)>,
    item: Value,
    next: Option<Value>,
}

struct Opened {
    /// 箇所を除いた参照
    name: String,
    ai: Ai,
    heading: Value,
    parts: Vec<Value>,
    next: Vec<Value>,
    /// 段4で返すもの
    rows: Vec<Row>,
    /// 目次のうち、返す所
    shown: Range<usize>,
    limited: usize,
    withheld: usize,
    after: Option<String>,
    /// 箇所を選べずに、断る訳
    missed: Option<Refusal>,
    /// 原本のある製品。呼んだ側が開く
    owner: Option<Value>,
}

/// 文章ならUTF-8で、項目なら空白を入れないJSONでの大きさ
fn size(own: &Value) -> usize {
    own.as_str().map_or_else(|| own.to_string().len(), str::len)
}

fn step(level: u8, to: &str, label: &str, bytes: Option<usize>) -> Value {
    json!({"level": level, "ref": to, "label": label, "bytes": bytes})
}

fn worded(name: &str, text: &str) -> Value {
    json!({"name": name, "bytes": text.len(), "text": text})
}

fn listed(name: &str, items: Vec<Value>) -> Value {
    let items = Value::from(items);
    json!({"name": name, "bytes": size(&items), "items": items})
}

fn place(name: &str, own: &Cut) -> String {
    match &*own.spot {
        "" => name.into(),
        spot => format!("{name}#{spot}"),
    }
}

/// 目次の1件と、それを開く先
fn section(name: &str, own: &Cut) -> (Value, Value) {
    let (to, bytes) = (place(name, own), own.text.len());
    let label = own.heading.as_deref().filter(|own| !own.is_empty());
    let next = step(3, &to, label.unwrap_or("（見出しなし）"), Some(bytes));
    (
        json!({"heading": own.heading, "ref": to, "bytes": bytes}),
        next,
    )
}

/// 段2に返すもの。`toc` は、目次の、返す分
fn overview(own: &Known, toc: Vec<Value>) -> Vec<Value> {
    let texts = [
        ("applies_when", &own.own.applies_when),
        ("not_when", &own.own.not_when),
        ("env_note", &own.own.env_note),
    ];
    let texts = texts
        .iter()
        .filter_map(|(name, own)| Some(worded(name, own.as_ref()?)));
    let some = |name, items: Vec<Value>| (!items.is_empty()).then(|| listed(name, items));
    let exceptions = own.own.exceptions.iter();
    let exceptions = exceptions.map(|own| json!({"text": own})).collect();
    let proofs = own.proofs.iter();
    let proofs = proofs.map(|(role, count)| json!({"role": role.name(), "count": count}));
    let mut all: Vec<Value> = texts.collect();
    all.extend(some("exceptions", exceptions));
    all.push(worded("checked_scope", &own.own.checked_scope));
    all.extend(some("toc", toc));
    all.extend(some("evidence_counts", proofs.collect()));
    all
}

/// 段2の全部の大きさ
fn overview_size(own: &Known) -> usize {
    let name = own.obj.to_string();
    let toc = Body::new(&name, &*own.own.body).toc();
    let toc = toc.iter().map(|own| section(&name, own).0).collect();
    size(&overview(own, toc).into())
}

/// 台帳の資料の、段2に返すもの
fn about(own: &Sourced, toc: Vec<Value>) -> Vec<Value> {
    let toc = (!toc.is_empty()).then(|| listed("toc", toc));
    let texts = [("caution", &own.own.caution), ("terms", &own.own.terms)];
    let texts = texts
        .iter()
        .filter_map(|(name, own)| Some(worded(name, own.as_ref()?)));
    toc.into_iter().chain(texts).collect()
}

impl Asked {
    fn read(call: &Call) -> Result<Self, Refusal> {
        let given = call.args.values(OPENED);
        let to = input::refs("引数", &given)?.remove(0);
        let level = |own: &str| own.parse().ok().filter(|own| (1..=5).contains(own));
        let level = call.args.read("level", level)?.unwrap_or(2);
        let after = call.args.value("after").map(String::from);
        if after.is_some() && level == 1 {
            return Err(Refusal::invalid("段1に、続きはない"));
        }
        let own = Self {
            to,
            level,
            all: call.args.has("all"),
            after,
            bare: false,
            passed: false,
        };
        own.fits()?;
        Ok(own)
    }

    /// 開ける種類か。対象があるか、送れるかは、見ない
    fn fits(&self) -> Result<(), Refusal> {
        let unsupported = |message| Err(Refusal::new("unsupported", message));
        match &self.to {
            Ref::Object {
                kind: Target::KbpKnowledge | Target::KbpSource,
                ..
            } => Ok(()),
            Ref::Object {
                kind: Target::KbpEntry | Target::KbpProposal,
                ..
            } => Err(Refusal {
                next: vec!["show".into()],
                ..Refusal::invalid("投入と変更案は、段に分けない。show で全体を見る")
            }),
            Ref::Object {
                kind: Target::AczThread | Target::AczMessage,
                ..
            } => unsupported("ACZの記録は、この版では開けない。acz thread read <参照> で見る"),
            Ref::Object {
                kind: Target::WmhReport | Target::WmhDoc,
                ..
            } => Ok(()),
            own if own.is_foreign() && own.to_string().starts_with("acz:") => {
                unsupported("ACZの記録は、この版では開けない。acz resolve <参照> で見る")
            }
            own if own.is_foreign() => {
                unsupported("WMHの記録は、この版では開けない。wmh show <参照> で見る")
            }
            Ref::Git { path: Some(_), .. } => Ok(()),
            Ref::Git { path: None, .. } => Err(Refusal::invalid(
                "コミットの全体は開けない。開くファイルを、パスまで書く",
            )),
            own if own.is_old() => Ok(()),
            _ => Err(Refusal::invalid("参照の書き方が違うか、知らない種類")),
        }
    }

    fn most(&self, most: usize) -> usize {
        if self.all { usize::MAX } else { most }
    }

    fn look(&self, store: &Store, view: &View, papers: &Papers) -> Result<Opened, Refusal> {
        let Ref::Object {
            kind, id, version, ..
        } = &self.to
        else {
            // 読んだ後に、登録が変わっていることもある
            let own = match view.hides(&self.to)? {
                true => Err(&Closed::Withheld),
                false => papers
                    .of(&self.to)
                    .map_or(Err(&Closed::Missing), Result::as_ref),
            };
            let own = own.map_err(|own| self.closed(own))?;
            let value = view.pointed(&self.to)?;
            let value = value.as_ref().unwrap_or(&own.value);
            return view.within(value, || self.document(view, own, value));
        };
        match kind {
            Target::KbpKnowledge => {
                let own = self.shown(view.knowledge(*id, *version)?)?;
                view.within(&own.value, || self.knowledge(view, &own, papers))
            }
            _ => {
                let own = self.shown(view.source(*id, *version)?)?;
                view.within(&own.value, || match own.own.class {
                    Class::Archive => self.copy(store, view, &own),
                    _ => self.source(view, &own),
                })
            }
        }
    }

    fn closed(&self, own: &Closed) -> Refusal {
        match own {
            Closed::Withheld => Refusal {
                refs: vec![self.to.clone().without_words().to_string()],
                ..Reason::RefWithheld.into()
            },
            Closed::Unregistered => Refusal::new("not_found", reading::UNREGISTERED),
            // 型に当たらないのか、ないのかは示さない。型は、人にだけ見せるため
            Closed::Missing => {
                Refusal::new("not_found", "見つからないか、索引に入れる文書ではない")
            }
            Closed::Ambiguous => Reason::AmbiguousCommit.into(),
            Closed::Unread(why) => Refusal {
                next: vec!["sync".into()],
                ..Refusal::new("unavailable", why)
            },
        }
    }

    fn shown<T>(&self, own: Found<T>) -> Result<T, Refusal> {
        // 見出しから中身が分かることがあるので、箇所の文字は返さない
        let refs = vec![self.to.clone().without_words().to_string()];
        Err(match own {
            Found::Shown(own) => return Ok(own),
            Found::Withheld => Refusal {
                refs,
                ..Reason::RefWithheld.into()
            },
            Found::Pending => Refusal::new("unavailable", crate::call::PENDING),
            Found::Missing => Refusal::new("not_found", "見つからない"),
            Found::Lost(now) => {
                let message = format!("控えから戻したときに失われた版。今の版は第{now}版");
                Refusal {
                    rule: Some(33),
                    refs,
                    next: vec!["open".into()],
                    ..Refusal::new("not_found", message)
                }
            }
        })
    }

    /// 続きの位置。`upto` は、そこまで返したときの位置
    fn from(&self, upto: impl Fn(usize) -> Option<String>) -> Result<usize, Refusal> {
        page::from(self.after.as_deref(), upto).ok_or_else(|| {
            let message = "続きの位置が、今の中身と合わない。中身が変わったか、ほかの箇所か段の位置を渡した。初めから開いてください";
            Refusal {
                next: vec!["open".into()],
                ..Refusal::new("resync", message)
            }
        })
    }

    /// 並びのうち、返す所。`names` は、1件ずつの、位置を決める文字
    fn slice(
        &self,
        own: &mut Opened,
        names: &[String],
        most: usize,
    ) -> Result<Range<usize>, Refusal> {
        let upto = |count| Some(mark(names.get(..count)?.iter().map(|own| &**own)));
        let from = self.from(upto)?;
        let to = names.len().min(from.saturating_add(self.most(most)));
        own.limited = names.len() - to;
        own.after = (to < names.len()).then(|| upto(to)).flatten();
        Ok(from..to)
    }

    fn knowledge(&self, view: &View, known: &Known, papers: &Papers) -> Result<Opened, Refusal> {
        let name = known.obj.to_string();
        let body = Body::new(&name, &*known.own.body);
        let mut own = Opened::new(name, &known.value.ai, heading(known));
        if self.level == 1 {
            let bytes = Some(overview_size(known));
            own.next.push(step(2, &own.name, "要点", bytes));
            return Ok(own);
        }
        let (found, withheld) = view.evidence_of(known.obj.id())?;
        let rows = found.iter().map(|own| self.proof(view, own, papers));
        let rows: Result<Vec<_>, _> = rows.collect();
        let rows = rows?;
        match self.level {
            2 => self.contents(&mut own, &body, |toc| overview(known, toc))?,
            4 => return self.rows(own, rows, withheld),
            _ => self.text(&mut own, &body)?,
        }
        if self.level < 4 {
            own.leads(&rows, "根拠");
        }
        Ok(own)
    }

    /// 指すのがWMHの報告か文書なら、その記録
    fn wmh(&self) -> Option<Obj> {
        let (target, id, _) = self.to.object()?;
        let kind = matches!(target, Target::WmhReport | Target::WmhDoc);
        let kind = Kind::from_name(target.name()).filter(|_| kind)?;
        Obj::new(kind, id, None)
    }

    /// WMHの報告と文書。索引の写しから返し、段5は、原本を開く先だけを返す
    fn record(
        &self,
        call: &Call,
        (store, view, reader): (&Store, &View, &Reader),
        obj: Obj,
        done: Option<&Refreshed>,
    ) -> Result<Opened, Refusal> {
        // 索引にあるかによらず、値で先に決める
        let value = match view.record(obj)? {
            Found::Withheld => return Err(self.closed(&Closed::Withheld)),
            Found::Pending => return Err(Refusal::new("unavailable", crate::call::PENDING)),
            Found::Shown(own) => Some(own),
            _ => None,
        };
        let documents = store.documents()?;
        let held = documents.as_ref().map(Documents::wmh).transpose()?;
        let mut held = held.unwrap_or_default();
        view.withhold(&mut held)?;
        if let Some(done) = done.filter(|own| own.unread.is_some()) {
            let told = unfinished(view, reader, &held, done)?;
            told.into_iter().for_each(|own| call.warn(own));
        }
        let found = done.and_then(|done| {
            let mut all = search::answerable(&held, done);
            all.find(|own| own.obj == obj)
        });
        // 送れると分かっていて、読み直しを待つだけのものは、後で開ける。送れないものは、値で先に断ってある
        let waits = value.is_some() && held.records.iter().any(|own| own.obj == obj);
        let (Some(value), Some(found), Some(documents)) = (value, found, &documents) else {
            let to = self.to.clone().without_words();
            if waits {
                let message = format!(
                    "読み直し終えていない。WMHに届くようになってから開き直すか、wmh show {to} で開ける。相手が控えから戻った後なら、sync も要る"
                );
                return Err(Refusal {
                    next: vec!["open".into(), "sync".into()],
                    ..Refusal::new("unavailable", message)
                });
            }
            let message = format!("索引に、開けるものがない。wmh show {to} で開ける");
            return Err(Refusal::new("not_found", message));
        };
        let name = search::record_name(found);
        let version = self.to.object().and_then(|own| own.2);
        if let Some(now) = found.version.filter(|_| version.is_some())
            && version != found.version
        {
            let shown = Ref::parse(&name).map(|own| view.shows_bare(&own));
            return Err(Refusal {
                refs: shown
                    .transpose()?
                    .filter(|own| *own)
                    .map(|_| name)
                    .into_iter()
                    .collect(),
                next: vec!["open".into()],
                ..Refusal::new(
                    "not_found",
                    format!("索引にあるのは、今の版だけ。今の版は第{now}版"),
                )
            });
        }
        let parts = documents.wmh_parts(found)?;
        let paper = Paper {
            collection: WMH.into(),
            class: Some(search::class_of(found)),
            value: value.clone(),
            at: found.updated_at,
            frozen: false,
            branch: None,
            others: 0,
            title: found.title.clone(),
            summary: found.summary.clone(),
            newer: None,
            body: Some(Body::from_parts(&name, parts)),
            name,
        };
        view.within(&value, || {
            if self.level == 5 {
                let head = search::recorded((&paper.name, &value, paper.at), found);
                let mut own = Opened::new(paper.name.clone(), &value.ai, head);
                own.owner = Some(json!({"product": "wmh", "ref": own.name, "command": "show"}));
                return Ok(own);
            }
            let mut own = self.document(view, &paper, &value)?;
            if self.level == 3 && own.missed.is_none() {
                own.next.push(step(5, &own.name, "原本（WMH）", None));
            }
            Ok(own)
        })
    }

    /// `value` は、今の登録で決まる値
    fn document(&self, view: &View, found: &Paper, value: &Scope) -> Result<Opened, Refusal> {
        let class = found.class.ok_or_else(|| self.closed(&Closed::Missing))?;
        let body = found.body.as_ref().ok_or_else(|| {
            let message = "大きすぎるか、UTF-8の文章でないか、中身が手元にないので、開けない";
            Refusal::new("unavailable", message)
        })?;
        let of = (&*found.name, value, found.at);
        let place = (&*found.collection, class);
        let mut head = search::in_collection(of, place, &found.title, &found.summary);
        search::origin(
            &mut head,
            found.frozen,
            found.branch.as_deref(),
            found.others,
        );
        if let Some(newer) = &found.newer {
            head["changed"] = true.into();
            head["current"] = newer.clone().into();
        }
        let mut own = Opened::new(found.name.clone(), &value.ai, head);
        let whole = |toc: Vec<Value>| match toc.is_empty() {
            true => Vec::new(),
            false => vec![listed("toc", toc)],
        };
        if self.level == 1 {
            let toc = body.toc();
            let toc = toc.iter().map(|one| section(&own.name, one).0).collect();
            let bytes = Some(size(&whole(toc).into()));
            own.next.push(step(2, &own.name, "要点", bytes));
            return Ok(own);
        }
        let to = Ref::parse(&own.name).ok_or_else(|| Refusal::new("internal", "参照の形"))?;
        let (all, withheld) = view.citing(&to)?;
        let rows: Result<Vec<_>, _> = all.iter().map(|own| self.citing(view, own)).collect();
        let rows = rows?;
        match self.level {
            2 => self.contents(&mut own, body, whole)?,
            4 => return self.rows(own, rows, withheld),
            _ => self.text(&mut own, body)?,
        }
        if self.level < 4 {
            own.leads(&rows, "根拠にしている知識");
        }
        Ok(own)
    }

    fn source(&self, view: &View, found: &Sourced) -> Result<Opened, Refusal> {
        let name = found.obj.to_string();
        let mut head = search::source(&name, &found.value, found.at, &found.own);
        if found.obj.part() != Some(found.newest) {
            head["current_version"] = found.newest.into();
        }
        let mut own = Opened::new(name, &found.value.ai, head);
        let toc = found.own.toc.iter();
        let toc = toc.map(|[heading, place]| json!({"heading": heading, "place": place}));
        let toc: Vec<_> = toc.collect();
        if self.level == 1 {
            let bytes = size(&about(found, toc).into());
            own.next.push(step(2, &own.name, "要点", Some(bytes)));
            return Ok(own);
        }
        let to = Ref::parse(&own.name).ok_or_else(|| Refusal::new("internal", "参照の形"))?;
        let (all, withheld) = view.citing(&to)?;
        let rows: Result<Vec<_>, _> = all.iter().map(|own| self.citing(view, own)).collect();
        let rows = rows?;
        match self.level {
            2 => self.summary(&mut own, toc, |toc| about(found, toc))?,
            4 => return self.rows(own, rows, withheld),
            // 中身はKBPにない。場所は、見出しにある
            _ => _ = self.slice(&mut own, &[], 0)?,
        }
        if self.level < 4 {
            own.leads(&rows, "根拠にしている知識");
        }
        Ok(own)
    }

    /// 廃止した製品の記録の写し。節は、利用者の発言の区切りか、作業の記録の一つで、行の範囲で選ぶ
    fn copy(&self, store: &Store, view: &View, found: &Sourced) -> Result<Opened, Refusal> {
        let unreadable = || Refusal {
            next: vec!["archive verify".into()],
            ..Refusal::new(
                "unavailable",
                "写しのファイルがないか、照合値が違う。archive verify で確かめる",
            )
        };
        let file = found.own.files.first().ok_or_else(unreadable)?;
        let text = store.copy_text(&file.name, &file.sha256);
        let text = text.ok_or_else(unreadable)?;
        let all = sections(&text, &unquote).ok_or_else(unreadable)?;
        let name = found.obj.to_string();
        let of = (&*name, &found.value, all.last_at);
        let (title, summary) = (&found.own.title, &found.own.summary);
        let head = search::head(of, found.own.class.name(), title, summary);
        let toc = all.all.iter().map(|own| listed_section(&name, own));
        let (items, next): (Vec<_>, Vec<_>) = toc.unzip();
        let mut own = Opened::new(name, &found.value.ai, head);
        if self.level == 1 {
            let bytes = size(&vec![listed("toc", items)].into());
            own.next.push(step(2, &own.name, "要点", Some(bytes)));
            return Ok(own);
        }
        let to = Ref::parse(&own.name).ok_or_else(|| Refusal::new("internal", "参照の形"))?;
        let (cited, withheld) = view.citing(&to)?;
        let rows: Result<Vec<_>, _> = cited.iter().map(|own| self.citing(view, own)).collect();
        let rows = rows?;
        match self.level {
            2 => {
                self.summary(&mut own, items, |toc| vec![listed("toc", toc)])?;
                own.next.extend(next[own.shown.clone()].iter().cloned());
            }
            4 => return self.rows(own, rows, withheld),
            _ => self.passage(&mut own, &text, &all)?,
        }
        if self.level < 4 {
            own.leads(&rows, "根拠にしている知識");
        }
        if self.level == 3 && !self.passed {
            let talk = found.own.place.starts_with("archive/ad-thread/");
            let label = if talk { "会話の目次" } else { "目次" };
            let toc = json!({"level": 2, "ref": own.name, "label": label, "bytes": null});
            own.next.insert(0, toc);
        }
        Ok(own)
    }

    /// 写しの段3と5の文。行を指せば、かかる記録を丸ごと返す
    fn passage(&self, own: &mut Opened, text: &str, all: &Sections) -> Result<(), Refusal> {
        let given = self.to.to_string();
        let spot = given.split_once('#').map(|own| own.1);
        let whole = self.level == 5 && spot.is_none();
        let section = |own: &Section| (own.lines, own.text.clone());
        let chosen = match spot {
            _ if whole => Ok(((0, 0), text.to_string())),
            None => match &all.all[..] {
                [only] => Ok(section(only)),
                _ => Err(missed(&own.name, Miss::Unchosen)),
            },
            Some(spot) => match line_range(spot) {
                None => Err(Refusal::invalid(
                    "写しは、#line=<初めの行>-<終わりの行> で選ぶ",
                )),
                Some((from, to)) => {
                    let last = text.split_terminator('\n').count() as u64;
                    // 1つの記録を分けた節は、その節だけを返す
                    let same = all.all.iter().find(|own| own.lines == (from, to));
                    match same.map(section) {
                        _ if to > last => Err(missed(&own.name, Miss::NoLine(last))),
                        Some(own) => Ok(own),
                        None => records_at(text, &unquote, (from, to))
                            .ok_or_else(|| Refusal::new("not_found", "その行に、記録はない")),
                    }
                }
            },
        };
        let (lines, shown) = match chosen {
            Ok(own) => own,
            // 行の数などが分かるので、値を知らせてから断る
            Err(refusal) => {
                own.missed = Some(refusal);
                return Ok(());
            }
        };
        let from = self.from(|at| shown.get(..at).map(mark_text))?;
        let to = end(&shown, from, self.most(MOST));
        own.after = (to < shown.len()).then(|| mark_text(&shown[..to]));
        let at = |name: &str, lines: (u64, u64)| format!("{name}#line={}-{}", lines.0, lines.1);
        let place = match whole {
            true => own.name.clone(),
            false => at(&own.name, lines),
        };
        let mut part = worded(if whole { "whole" } else { "section" }, &shown[from..to]);
        part["ref"] = place.into();
        own.parts.push(part);
        if self.level == 5 && !whole {
            let mut room = self.most(MOST).checked_sub(shown.len());
            let before = all.all.iter().rfind(|own| own.lines.1 < lines.0);
            let after = all.all.iter().find(|own| own.lines.0 > lines.1);
            for (name, section) in [("before", before), ("after", after)] {
                let Some(section) = section else { continue };
                match room.and_then(|room| room.checked_sub(section.text.len())) {
                    None => own.next.push(listed_section(&own.name, section).1),
                    rest => {
                        room = rest;
                        let mut part = worded(name, &section.text);
                        part["ref"] = at(&own.name, section.lines).into();
                        own.parts.push(part);
                    }
                }
            }
            own.next
                .push(step(5, &own.name, "全体（--all）", Some(text.len())));
        }
        Ok(())
    }

    /// 段2の、節のある本文。目次の節を、次に開く先にも並べる
    fn contents(
        &self,
        own: &mut Opened,
        body: &Body,
        whole: impl FnOnce(Vec<Value>) -> Vec<Value>,
    ) -> Result<(), Refusal> {
        let toc = body.toc();
        let all = toc.iter().map(|one| section(&own.name, one));
        let (items, next): (Vec<_>, Vec<_>) = all.unzip();
        self.summary(own, items, whole)?;
        own.next.extend(next[own.shown.clone()].iter().cloned());
        Ok(())
    }

    /// 段2。続きでは、目次だけを返す
    fn summary(
        &self,
        own: &mut Opened,
        toc: Vec<Value>,
        whole: impl FnOnce(Vec<Value>) -> Vec<Value>,
    ) -> Result<(), Refusal> {
        let names: Vec<_> = toc.iter().map(Value::to_string).collect();
        own.shown = self.slice(own, &names, TOC)?;
        let toc = toc[own.shown.clone()].to_vec();
        own.parts = match self.after {
            None => whole(toc),
            Some(_) => vec![listed("toc", toc)],
        };
        Ok(())
    }

    fn rows(
        &self,
        mut own: Opened,
        mut rows: Vec<Row>,
        withheld: usize,
    ) -> Result<Opened, Refusal> {
        let names = rows.iter();
        let names = names.map(|own| format!("{} {} {}", own.name, own.item["id"], own.item["to"]));
        let names: Vec<_> = names.collect();
        let shown = self.slice(&mut own, &names, ROWS)?;
        rows.truncate(shown.end);
        own.rows = rows.split_off(shown.start);
        own.withheld = withheld;
        Ok(own)
    }

    /// 段3と5の文
    fn text(&self, own: &mut Opened, body: &Body) -> Result<(), Refusal> {
        let whole = self.level == 5 && !self.to.to_string().contains('#');
        let cut = match whole {
            true => body.whole(),
            false => match body.pick(&self.to) {
                Ok(cut) => cut,
                // 見出しや行の数が分かるので、値を知らせてから断る
                Err(miss) => {
                    own.missed = Some(missed(&own.name, miss));
                    return Ok(());
                }
            },
        };
        let from = self.from(|at| cut.text.get(..at).map(mark_text))?;
        let to = end(&cut.text, from, self.most(MOST));
        own.after = (to < cut.text.len()).then(|| mark_text(&cut.text[..to]));
        let mut put = |name: &str, cut: &Cut, text: &str| {
            let mut part = worded(name, text);
            part["ref"] = place(&own.name, cut).into();
            own.parts.push(part);
        };
        put(
            if whole { "whole" } else { "section" },
            &cut,
            &cut.text[from..to],
        );
        if self.level == 5 && !whole {
            let (near, left) = body.near(&cut, self.most(MOST));
            near.iter()
                .for_each(|(name, cut)| put(name, cut, &cut.text));
            let left = left.iter().map(|cut| section(&own.name, cut).1);
            own.next.extend(left);
            let bytes = Some(body.whole().text.len());
            own.next.push(step(5, &own.name, "全体（--all）", bytes));
        }
        Ok(())
    }

    /// 根拠の1件。ファイルがなければ、指す先より厳しい抜粋と補足を伏せる
    fn proof(&self, view: &View, own: &Proved, papers: &Papers) -> Result<Row, Refusal> {
        let mut hiding = Hiding::new(&own.ai, self.bare);
        let (to, mut text) = (own.to.to_string(), |name: &str, own| {
            hiding.text(name.into(), own)
        });
        let (excerpt, note) = (text("excerpt", &own.excerpt), text("note", &own.note));
        let mut item = json!({
            "id": own.id.to_string(), "ref": to, "role": own.role.name(),
            "depth": own.depth.name(), "excerpt": excerpt, "note": note, "now": own.now,
            "ai": ai_json(&hiding.ai),
        });
        hiding.hidden.put(&mut item);
        Ok(Row {
            next: match self.level {
                4 => original(view, papers, &to)?,
                _ => None,
            },
            name: to,
            ai: hiding.ai,
            stricter: None,
            item,
        })
    }

    /// 資料を根拠にしている知識の1件
    fn citing(&self, view: &View, own: &Citing) -> Result<Row, Refusal> {
        let (name, to) = (own.obj.to_string(), own.to.to_string());
        let next = match self.level {
            4 => {
                let known = self.shown(view.knowledge(own.obj.id(), None)?)?;
                let bytes = Some(overview_size(&known));
                Some(step(2, &name, &own.title, bytes))
            }
            _ => None,
        };
        let item = json!({
            "ref": name, "title": own.title, "role": own.role.name(), "to": to,
            "other_version": own.other_version, "ai": ai_json(&own.ai),
        });
        Ok(Row {
            next,
            name,
            ai: own.ai.clone(),
            stricter: own.stricter.clone().map(|ai| (to, ai)),
            item,
        })
    }
}

/// 段5で、`to` を開いたときに返る量。箇所を選べなければ `None`
fn extent(body: &Body, to: &Ref) -> Option<usize> {
    if !to.to_string().contains('#') {
        return Some(body.whole().text.len());
    }
    let cut = body.pick(to).ok()?;
    let near = body.near(&cut, MOST).0;
    let near = near.iter().map(|own| own.1.text.len());
    Some(cut.text.len() + near.sum::<usize>())
}

/// 根拠の指す先を、段5で開く先。投入、変更案、コミットの全体は、段に分けて開けない
fn original(view: &View, papers: &Papers, to: &str) -> Result<Option<Value>, Refusal> {
    let bytes = match Ref::parse(to) {
        Some(Ref::Object {
            kind: Target::KbpEntry | Target::KbpProposal,
            ..
        })
        | Some(Ref::Git { path: None, .. }) => return Ok(None),
        Some(own @ Ref::Git { .. }) => match papers.of(&own) {
            Some(Ok(found)) if found.class.is_some() => {
                found.body.as_ref().and_then(|body| extent(body, &own))
            }
            _ => None,
        },
        Some(
            ref own @ Ref::Object {
                kind: Target::KbpKnowledge,
                id,
                version,
                ..
            },
        ) => match view.knowledge(id, version)? {
            Found::Shown(known) => {
                let body = Body::new(&known.obj.to_string(), &*known.own.body);
                extent(&body, own)
            }
            _ => None,
        },
        _ => None,
    };
    Ok(Some(step(5, to, "原本", bytes)))
}

fn unquote(own: &str) -> Option<String> {
    serde_json::from_str(own).ok()
}

/// 写しの目次の1件と、それを開く先
fn listed_section(name: &str, own: &Section) -> (Value, Value) {
    let to = format!("{name}#line={}-{}", own.lines.0, own.lines.1);
    let (label, bytes) = (opening(&own.bodies), own.text.len());
    let next = step(3, &to, &label, Some(bytes));
    (json!({"heading": label, "ref": to, "bytes": bytes}), next)
}

/// 旧い参照を開くときに、今の参照に替えて、添えるもの
struct Moved {
    given: String,
    /// 近くの発言を開くときの文
    passed: Option<String>,
    /// 報告を開くときは、写しの参照と値も知らせる
    copy: Option<(String, Ai)>,
}

/// `asked` の旧い参照を、今の参照に替える。実行のIDは、読める報告があれば、報告にする
fn redirect(
    call: &Call,
    store: &Store,
    reader: &Reader,
    asked: &mut Asked,
    file: &ValueFile,
) -> Result<Moved, Refusal> {
    let given = asked.to.to_string();
    let refs = vec![asked.to.clone().without_words().to_string()];
    let found = match Table::load(store, reader)?.find(&asked.to)? {
        Old::Found(own) => own,
        // 読めない訳は、今の参照を開くのと同じ
        Old::Report(to, _) => {
            asked.to = to;
            return Ok(Moved {
                given,
                passed: None,
                copy: None,
            });
        }
        Old::Missing(note) => return Err(Refusal::new("not_found", note)),
        Old::Withheld => {
            return Err(Refusal {
                refs,
                ..Reason::RefWithheld.into()
            });
        }
        Old::Unread => {
            return Err(Refusal {
                next: vec!["sync".into()],
                ..Refusal::new("unavailable", old::UNREAD)
            });
        }
        Old::Ambiguous(mut all) => {
            let told = all.iter().map(|(name, ai)| (&**name, ai));
            if !file.tell(told, &mut Vec::new()) {
                all.retain(|own| !limited(&own.1));
            }
            return Err(Refusal {
                refs: all.into_iter().map(|own| own.0).collect(),
                next: vec!["open".into()],
                ..Refusal::invalid("二つ以上に当たるので、選べない。今の参照を渡す")
            });
        }
    };
    let (mut copy, mut report) = (None, None);
    for to in &found.reports {
        let papers = reading::read(
            call,
            store,
            reader,
            &[(to.clone(), asked.level == 5)],
            false,
        )?;
        let hidden = store.view(reader, |view| view.hides(to))?;
        let readable =
            matches!(papers.of(to), Some(Ok(own)) if own.class.is_some() && own.body.is_some());
        if readable && !hidden {
            copy = Some((found.name.clone(), found.found.value.ai.clone()));
            report = Some(to.clone());
            break;
        }
    }
    asked.to = report.unwrap_or(found.to);
    asked.passed = found.passed.is_some();
    Ok(Moved {
        given,
        passed: found.passed,
        copy,
    })
}

fn missed(name: &str, miss: Miss) -> Refusal {
    match miss {
        Miss::Form => {
            Refusal::invalid("箇所は、#sec=<見出し> か #line=<初めの行>-<終わりの行> で書く")
        }
        Miss::Unchosen => Refusal {
            next: vec!["open".into()],
            ..Refusal::invalid("節が二つ以上ある。段2の目次にある参照を渡す")
        },
        Miss::NoHeading => Refusal {
            next: vec!["open".into()],
            ..Refusal::new("not_found", "その見出しはない。段2の目次で見られる")
        },
        Miss::NoLine(last) => {
            Refusal::new("not_found", format!("その行はない。あるのは、{last}行まで"))
        }
        Miss::Same(all) => {
            let refs = all.iter().take(ROWS).map(|own| format!("{name}#{own}"));
            let refs: Vec<_> = refs.collect();
            let message = format!("同じ見出しが{}つある。行の範囲で選ぶ", all.len());
            Refusal {
                refs,
                ..Refusal::invalid(message)
            }
        }
    }
}

impl Opened {
    fn new(name: String, ai: &Ai, heading: Value) -> Self {
        Self {
            name,
            ai: ai.clone(),
            heading,
            parts: Vec::new(),
            next: Vec::new(),
            rows: Vec::new(),
            shown: 0..0,
            limited: 0,
            withheld: 0,
            after: None,
            missed: None,
            owner: None,
        }
    }

    /// 段4に返せるものがあれば、その先を足す。会話の値のために分けるものも数える
    fn leads(&mut self, rows: &[Row], label: &str) {
        if !rows.is_empty() {
            let label = format!("{label} {}件", rows.len());
            let items: Vec<_> = rows.iter().map(|own| own.item.clone()).collect();
            self.next
                .push(step(4, &self.name, &label, Some(size(&items.into()))));
        }
    }
}

pub fn open(call: &Call) -> Result<Reply, Refusal> {
    let mut asked = Asked::read(call)?;
    let (store, actors, reader) = call.opened()?;
    let mut file = ValueFile::read(&reader);
    asked.bare = file.is_missing();
    let moved = match asked.to.is_old() {
        true => Some(redirect(call, &store, &reader, &mut asked, &file)?),
        false => None,
    };
    let fetch = |refs: &[(Ref, bool)]| reading::read(call, &store, &reader, refs, false);
    let look = |papers: &Papers| {
        let read = |view: &View| Ok(asked.look(&store, view, papers));
        store.view(&reader, read)?
    };
    let mut own = match (asked.wmh(), &asked.to) {
        (Some(obj), _) => {
            let done = call.freshen_index(&store, &actors)?;
            let record = |view: &View| {
                let of = (&store, view, &reader);
                Ok(asked.record(call, of, obj, done.as_ref()))
            };
            store.view(&reader, record)??
        }
        (None, Ref::Git { .. }) => look(&fetch(&[(asked.to.clone(), asked.level == 5)])?)?,
        (None, _) => look(&Papers::default())?,
    };
    // 返す根拠のうち、Gitの文書を読んで、大きさを付ける
    let refs = own.rows.iter().filter_map(|own| Ref::parse(&own.name));
    let refs = refs.filter(|own| matches!(own, Ref::Git { path: Some(_), .. }));
    let refs: Vec<_> = refs
        .map(|own| (own.clone(), !own.to_string().contains('#')))
        .collect();
    if !refs.is_empty() {
        own = look(&fetch(&refs)?)?;
    }
    let mut warnings = Vec::new();
    let copy = moved.as_ref().and_then(|own| own.copy.as_ref());
    let told = [(&*own.name, &own.ai)].into_iter();
    let told = told.chain(copy.map(|(name, ai)| (&**name, ai)));
    let closed = limited(&own.ai) || copy.is_some_and(|own| limited(&own.1));
    if !file.tell(told, &mut warnings) && closed {
        let message = "会話の値のファイルに書き足せないため、制限のある内容は返せない";
        return Err(Refusal {
            rule: Some(28),
            refs: vec![own.name],
            ..Refusal::new("unavailable", message)
        });
    }
    if let Some(own) = own.missed {
        return Err(own);
    }
    let mut data = json!({"level": asked.level, "heading": own.heading});
    let (mut parts, mut next) = (own.parts, own.next);
    if asked.level == 4 {
        // 開いたものの値は、もう会話に入っている
        file = ValueFile::read(&reader);
        let rows = own.rows.iter();
        let items = rows.map(|own| (&own.name, &own.ai, json!([own.item, own.next])));
        let shown = page::split(&file, items.collect(), call.args.has("show_restricted"));
        let stricter = own.rows.iter().filter_map(|own| own.stricter.as_ref());
        file.cite(stricter.map(|(to, ai)| (&**to, ai)), &mut warnings);
        for one in shown.warnings {
            if !warnings.contains(&one) {
                warnings.push(one);
            }
        }
        let mut items = Vec::new();
        for mut one in shown.items {
            items.push(one[0].take());
            let to = one[1].take();
            if !to.is_null() && !next.contains(&to) {
                next.push(to);
            }
        }
        let name = match asked.to {
            Ref::Object {
                kind: Target::KbpKnowledge,
                ..
            } => "evidence",
            _ => "cited_by",
        };
        parts.push(listed(name, items));
        data["restricted"] = shown.restricted.into();
    }
    (data["parts"], data["next"]) = (parts.into(), next.into());
    if let Some(owner) = own.owner {
        data["owner"] = owner;
    }
    if let Some(moved) = moved {
        if let Some(message) = moved.passed {
            let warning = json!({"code": "not_in_archive", "message": message, "ref": moved.given});
            warnings.push(warning);
        }
        data["old_ref"] = moved.given.into();
    }
    Ok(Reply {
        warnings,
        limited: own.limited,
        withheld: own.withheld,
        next: own.after,
        lead: Some(written(&data)),
        ..Reply::new(data)
    })
}

/// 人向けの文。本文は、字下げせずに、書かれたまま示す
fn written(data: &Value) -> String {
    let mut out = String::new();
    lines(&data["heading"], 0, &mut out);
    let all = |name: &str| data[name].as_array().into_iter().flatten();
    for part in all("parts") {
        let [name, to] = ["name", "ref"].map(|own| part[own].as_str().unwrap_or_default());
        let _ = writeln!(out, "\n〔{name}〕{}バイト {to}", part["bytes"]);
        match part["text"].as_str() {
            Some(text) => {
                out += &text.replace("\r\n", "\n");
                out += if text.ends_with('\n') { "" } else { "\n" };
            }
            None => lines(&part["items"], 0, &mut out),
        }
    }
    let mut apart = all("restricted").peekable();
    if apart.peek().is_some() {
        out += "\n〔restricted〕会話の今の値を厳しくするので、中身を示していない\n";
        lines(&data["restricted"], 0, &mut out);
    }
    if let Some(to) = data["owner"]["ref"].as_str() {
        let _ = writeln!(out, "\n原本は、wmh show {to} で開く");
    }
    out += "\n";
    for own in all("next") {
        let [to, label] = ["ref", "label"].map(|name| own[name].as_str().unwrap_or_default());
        let bytes = own["bytes"].as_u64();
        let bytes = bytes.map_or("大きさは分からない".into(), |own| {
            format!("{own}バイト")
        });
        let _ = writeln!(out, "次: --level {} {to}  {label}（{bytes}）", own["level"]);
    }
    out
}
