//! 語で探す（`docs/detail.md` の7章「探し方」）。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::collection::{Class, Collection, WMH};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::material::{self, Material};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::refs::{LONGEST, Ref, encoded};
use kbp_rules::search::{Found, LETTERS, Part, Query, WORDS as MOST, hit, pieces, split, tied};
use kbp_rules::visibility::{Ai, Reader, Scope};
use kbp_store::{
    Copied, Documents, Found as Read, Indexed, ListedDocument, Store, StoreError, Texts, View,
    WmhHeld, WmhRecord, even, evened, mark, nfc, settings,
};
use serde_json::{Value, json};

use crate::call::Call;
use crate::ops::matching::heading;
use crate::ops::{page, sync};
use crate::place::places;
use crate::records::{Refreshed, unfinished};
use crate::refusal::Refusal;
use crate::reply::{Reply, ai_json};
use crate::stamp::{now, rfc3339};
use crate::value_file::{ValueFile, limited};

/// 探す語の、引数の呼び名
pub const WORDS: &str = "words";
/// 欄の名前。並びは、返す順
const COLUMNS: [&str; 3] = ["knowledge", "documents", "past"];
/// 題の長さの上限（`contracts/KBP-IO.md`）
const TITLE: usize = 120;

/// `--class` の値
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wanted {
    Document(Class),
    Source(material::Class),
    /// 廃止した製品の記録の写し
    Archive,
}

impl Wanted {
    fn read(name: &str) -> Option<Self> {
        // 台帳の種類にも `archive` があるが、探すときは「過去の記録」の欄
        let past = (name == "archive").then_some(Self::Archive);
        let own = past.or_else(|| Class::from_name(name).map(Self::Document));
        own.or_else(|| material::Class::from_name(name).map(Self::Source))
    }
}

struct Asked {
    words: Vec<String>,
    /// 選んだ欄か。[`COLUMNS`] の順
    columns: [bool; 3],
    class: Option<Wanted>,
    collection: Option<String>,
    /// 置き換え済みと廃止の知識も返すか
    all: bool,
    limit: usize,
    after: Option<String>,
}

impl Asked {
    fn read(call: &Call) -> Result<Self, Refusal> {
        let words = split(&call.args.values(WORDS).join(" ")).ok_or_else(|| Refusal {
            missing: vec![("words", "探す語".into())],
            ..Refusal::invalid(format!(
                "探す語は、1語から{MOST}語まで、合わせて{LETTERS}字まで"
            ))
        })?;
        let columns = |own: &str| {
            let all: Vec<&str> = own.split(',').collect();
            let known = all.iter().all(|own| COLUMNS.contains(own));
            known.then(|| COLUMNS.map(|own| all.contains(&own)))
        };
        let columns = call.args.read("in", columns)?.unwrap_or([true; 3]);
        // 盲検の資料は、最小版の後で扱う
        if call.args.value("class") == Some("dataset") {
            let message = "dataset は、この版では扱えない";
            return Err(Refusal::new("unsupported", message));
        }
        let after = call.args.value("after").map(String::from);
        if after.is_some() && columns.iter().filter(|own| **own).count() != 1 {
            let message = "続きを読むときは、--in で、欄を一つに決める";
            return Err(Refusal::invalid(message));
        }
        Ok(Self {
            words,
            columns,
            class: call.args.read("class", Wanted::read)?,
            collection: call.args.value("collection").map(String::from),
            all: call.args.has("all"),
            limit: page::limit(call)?,
            after,
        })
    }

    fn knowledge(&self) -> bool {
        self.columns[0] && self.class.is_none() && self.collection.is_none()
    }

    /// 台帳の資料を探すなら、その種類
    fn sources(&self) -> Option<Option<material::Class>> {
        match self.class {
            _ if !self.columns[1] || self.collection.is_some() => None,
            None => Some(None),
            Some(Wanted::Source(own)) => Some(Some(own)),
            Some(_) => None,
        }
    }

    /// 取り込み元の文書を探すか。凍結したものは、過去の記録の欄
    fn documents(&self) -> bool {
        (self.columns[1] || self.columns[2])
            && matches!(self.class, None | Some(Wanted::Document(_)))
    }

    /// 取り込み元の文書が入る欄を、選んだか
    fn column_of(&self, own: &Collection) -> bool {
        self.columns[if own.frozen { 2 } else { 1 }]
    }

    /// WMHの報告と文書を探すか
    fn records(&self) -> bool {
        let class = matches!(
            self.class,
            None | Some(Wanted::Document(Class::Report | Class::Document))
        );
        self.columns[1] && class && self.collection.as_ref().is_none_or(|own| own == WMH)
    }

    /// 廃止した製品の記録の写しを探すか
    fn past(&self) -> bool {
        self.columns[2]
            && self.collection.is_none()
            && matches!(self.class, None | Some(Wanted::Archive))
    }

    /// 送れる文書のあり得ない取り込み元は、名指しされても、ないものとする（KBP-11）
    fn chosen(&self, own: &Collection, reader: &Reader) -> bool {
        let name = &own.settings.name;
        own.active
            && own.settings.is_known_to(reader)
            && self.collection.as_ref().is_none_or(|own| own == name)
    }
}

/// 取り込み元の文書と、今の登録で決まるもの
struct Document<'a> {
    own: &'a ListedDocument,
    of: &'a Collection,
    class: Class,
    commit: &'a (String, Time),
}

enum Target<'a> {
    Object(Obj),
    Document(&'a Document<'a>),
    Copy(&'a Copied),
    Record(&'a WmhRecord),
}

/// 当たったもの一つ
struct Row<'a> {
    name: String,
    value: Scope,
    at: Time,
    target: Target<'a>,
    found: Found,
}

/// 返すものの、参照、値、項目
type Item = (String, Ai, Value);

/// 並べるもの：原本の文章、写し、索引のWMHの記録
type Sources<'t, 'a> = (
    &'t [Texts],
    &'a [(Texts, Copied)],
    &'t [(&'a WmhRecord, Scope)],
);

#[derive(Default)]
struct Column {
    items: Vec<Item>,
    limited: usize,
    next: Option<String>,
}

struct Answer {
    words: Vec<String>,
    partial: bool,
    indexed_at: Time,
    columns: [Column; 3],
    /// 使った同義語と対象の語の、参照と値
    told: Vec<(String, Ai)>,
    warnings: Vec<Value>,
}

pub fn find(call: &Call) -> Result<Reply, Refusal> {
    let asked = Asked::read(call)?;
    let (store, actors, reader) = call.opened()?;
    let settings = settings(&places(call.args.value("data"))?.config_dir)?;
    let chosen = |own: &Collection| asked.chosen(own, &reader);
    let of_wmh = actors.automation.is_some() && asked.collection.as_deref() == Some(WMH);
    if asked.collection.is_some() && !of_wmh && !store.collections()?.iter().any(chosen) {
        return Err(Reason::NoCollection.into());
    }
    let late = match asked.documents() {
        true => {
            let fresh = |own: &Collection| chosen(own) && asked.column_of(own);
            sync::freshen(&store, &settings, fresh)?
        }
        false => BTreeSet::new(),
    };
    let wmh = match asked.records() {
        true => call.freshen_index(&store, &actors)?,
        false => None,
    };
    let file = ValueFile::read(&reader);
    let whole = call.args.has("show_restricted");
    let talk = file.conversation.as_ref().and_then(|own| own.now());
    let talk = talk.unwrap_or(Ai::OPEN);
    let look = |usable: &dyn Fn(&Ai) -> bool| {
        let looking = Looking {
            asked: &asked,
            store: &store,
            reader: &reader,
            late: &late,
            wmh: wmh.as_ref(),
            now: &talk,
            usable,
        };
        store.view(&reader, |view| match looking.answer(view, None) {
            // 開けないか、読む途中で壊れていると分かった
            Err(error @ StoreError::Index(_)) => looking.answer(view, Some(&error)),
            own => own,
        })
    };
    let mut warnings = Vec::new();
    let mut own = look(&|ai| !file.sets_apart(ai, whole))??;
    let told = own.told.iter().map(|(name, ai)| (&**name, ai));
    if !file.tell(told, &mut warnings) {
        // 制限のある語も結び付きも、初めからないものとして探し直す
        own = look(&|ai| !limited(ai))??;
    }
    let mut data = json!({"words": own.words, "partial": own.partial,
                          "indexed_at": rfc3339(own.indexed_at)});
    let (mut restricted, mut left) = (Vec::new(), 0);
    for (name, column) in COLUMNS.iter().zip(&mut own.columns) {
        let items = column.items.iter_mut();
        let items = items.map(|own| (&own.0, &own.1, own.2.take())).collect();
        let shown = page::split(&file, items, whole);
        data[name] = json!({"items": shown.items, "limited": column.limited,
                            "next": column.next});
        restricted.extend(shown.restricted);
        left += column.limited;
        for one in shown.warnings {
            // 欄ごとに書き足すので、書けないことの知らせが重なる
            if !warnings.contains(&one) {
                warnings.push(one);
            }
        }
    }
    data["restricted"] = restricted.into();
    own.warnings.extend(warnings);
    Ok(Reply {
        warnings: own.warnings,
        limited: left,
        uncounted: true,
        ..Reply::new(data)
    })
}

/// 一つの時点の原本と索引を探す
struct Looking<'a> {
    asked: &'a Asked,
    store: &'a Store,
    reader: &'a Reader,
    /// 先に読み直せなかった取り込み元
    late: &'a BTreeSet<Ulid>,
    /// WMHの記録を読み直した結果。探さないか、WMHにつないでいなければ `None`
    wmh: Option<&'a Refreshed>,
    /// 会話の今の値
    now: &'a Ai,
    /// 辞書の語と結び付きを、使ってよい値か
    usable: &'a dyn Fn(&Ai) -> bool,
}

impl Looking<'_> {
    /// `broken` は、索引を読めなかった訳。あれば、原本だけを探す
    fn answer(
        &self,
        view: &View,
        broken: Option<&StoreError>,
    ) -> Result<Result<Answer, Refusal>, StoreError> {
        let index = match broken {
            Some(_) => None,
            None => self.store.documents()?,
        };
        let states = index.as_ref().map(Documents::states).transpose()?;
        let states = states.unwrap_or_default();
        let listed = index.as_ref().filter(|_| self.asked.documents());
        let listed = listed.map(Documents::listed).transpose()?;
        let listed = listed.unwrap_or_default();

        let mut all = view.collections()?.to_vec();
        all.retain(|own| self.asked.chosen(own, self.reader));
        let mut warnings = match broken {
            Some(error) => {
                let message = format!("{error}。取り込み元の文書と過去の記録は探せていない");
                vec![json!({"code": "index_unavailable", "message": message, "next": ["sync"]})]
            }
            None => self.told(&all, &states),
        };
        let (copies, unread) = self.copies(view, index.as_ref())?;
        if unread && broken.is_none() {
            let message = "過去の記録に、まだ読んでいないものがある。sync で読める";
            warnings.push(json!({"code": "index_stale", "message": message, "next": ["sync"]}));
        }
        // 一度も読んでいない領域には、索引がまだないこともある
        let held = match self.wmh.filter(|_| broken.is_none()) {
            Some(done) => {
                let held = index.as_ref().map(Documents::wmh).transpose()?;
                let mut held = held.unwrap_or_default();
                view.withhold(&mut held)?;
                Some((held, done))
            }
            None => None,
        };
        let records = match &held {
            Some((held, done)) => {
                warnings.extend(unfinished(view, self.reader, held, done)?);
                self.records(view, held, done)?
            }
            None => Vec::new(),
        };
        let read = all.iter().filter_map(|own| states.get(&own.id)?.read_at);
        let wmh = held.as_ref().and_then(|own| own.0.state.as_ref());
        let indexed_at = read.chain(wmh.map(|own| own.read_at)).min();
        let indexed_at = indexed_at.unwrap_or_else(now);

        let documents = self.sendable(&listed, &all, &states);
        let mut texts = Vec::new();
        if self.asked.knowledge() {
            texts.extend(view.knowledge_texts(self.asked.all)?);
        }
        if let Some(class) = self.asked.sources() {
            texts.extend(view.source_texts(class)?);
        }
        let mut words = self.asked.words.clone();
        let evened: Vec<String> = words.iter().map(|own| even(own)).collect();
        let (mut query, mut told) = self.query(view, &evened, false)?;
        let held = (texts.as_slice(), copies.as_slice(), records.as_slice());
        let mut rows = self.rows(&query, held, index.as_ref(), &documents)?;
        let parts = pieces(&evened);
        if rows.iter().all(Vec::is_empty) && !parts.is_empty() && parts != evened {
            let (other, more) = self.query(view, &parts, true)?;
            let found = self.rows(&other, held, index.as_ref(), &documents)?;
            if found.iter().any(|own| !own.is_empty()) {
                (query, told, rows, words) = (other, more, found, parts);
            }
        }
        if rows.iter().all(Vec::is_empty) {
            told.clear();
        }
        let mut columns: [Column; 3] = Default::default();
        let after = self.asked.columns.map(|chosen| {
            let own = self.asked.after.as_deref();
            own.filter(|_| chosen)
        });
        for ((own, rows), after) in columns.iter_mut().zip(rows).zip(after) {
            match self.column(view, index.as_ref(), &query, &rows, after)? {
                Ok(made) => *own = made,
                Err(refusal) => return Ok(Err(refusal)),
            }
        }
        Ok(Ok(Answer {
            words,
            partial: query.partial,
            indexed_at,
            columns,
            told,
            warnings,
        }))
    }

    /// 読む相手に渡せる写しのうち、索引に入っているもの。入っていないものがあるかも返す
    fn copies(
        &self,
        view: &View,
        index: Option<&Documents>,
    ) -> Result<(Vec<(Texts, Copied)>, bool), StoreError> {
        if !self.asked.past() {
            return Ok((Vec::new(), false));
        }
        let held = view.copy_texts()?;
        let indexed = index.map(Documents::copies).transpose()?;
        let mut indexed = indexed.unwrap_or_default();
        let (mut found, mut unread) = (Vec::new(), false);
        for (own, sha256) in held {
            let read = indexed.remove(&own.obj.id());
            match read.filter(|read| read.sha256 == sha256) {
                Some(read) => found.push((own, read)),
                // 知らせには値がないので、そこに出せるものだけを数える
                None => {
                    let to = Ref::parse(&own.obj.to_string());
                    unread |= to.map_or(Ok(false), |to| view.shows_bare(&to))?;
                }
            }
        }
        Ok((found, unread))
    }

    /// 読めないもの、読み直せなかったもの、まだ読めていないものを知らせる
    fn told(&self, all: &[Collection], states: &BTreeMap<Ulid, Indexed>) -> Vec<Value> {
        let mut to = Vec::new();
        for own in all {
            if let Some(state) = states.get(&own.id).filter(|own| own.unread.is_some()) {
                to.push(sync::unreadable(own, state, self.reader));
            }
        }
        let read = |own: &Collection| states.get(&own.id).is_some_and(|own| own.read_at.is_some());
        let mut stale = |names: Vec<String>, what: &str| {
            if !names.is_empty() {
                let message = format!("{}{what}。sync で読み直せる", names.concat());
                to.push(json!({"code": "index_stale", "message": message, "next": ["sync"]}));
            }
        };
        let names = |own: &dyn Fn(&Collection) -> bool| {
            let all = all.iter().filter(|one| own(one));
            all.map(|own| format!("「{}」", own.settings.name))
                .collect()
        };
        stale(
            names(&|own| !read(own)),
            "をまだ読めていないので、その文書は探せていない",
        );
        stale(
            names(&|own| read(own) && self.late.contains(&own.id)),
            "を先に読み直せなかったので、前の索引で答えた",
        );
        to
    }

    /// 今の登録で型に当たり、読む相手に送れる文書。索引が、前の登録で作られていてもよい
    fn sendable<'a>(
        &self,
        listed: &'a [ListedDocument],
        all: &'a [Collection],
        states: &'a BTreeMap<Ulid, Indexed>,
    ) -> Vec<Document<'a>> {
        let found = listed.iter().filter_map(|own| {
            let of = all.iter().find(|one| one.id == own.collection)?;
            // 凍結を外した後、読み直すまでは、枝にだけある文書が索引に残る
            let left = !of.frozen && own.elsewhere.is_some();
            if left || !self.asked.column_of(of) {
                return None;
            }
            let class = of.settings.indexed(&own.path, nfc)?;
            let wanted = self.asked.class;
            let wanted = wanted.is_none_or(|own| own == Wanted::Document(class));
            let value = of.settings.scope_of(&own.path, nfc);
            let sent = value.ai.readable_by(self.reader);
            let mainline = states.get(&of.id)?.commit.as_ref()?;
            let commit = own.elsewhere.as_ref().map_or(mainline, |own| &own.commit);
            (wanted && sent).then_some(Document {
                own,
                of,
                class,
                commit,
            })
        });
        found.collect()
    }

    /// 返せる記録のうち、読む相手に送れて、選んだ分類のもの
    fn records<'a>(
        &self,
        view: &View,
        held: &'a WmhHeld,
        done: &'a Refreshed,
    ) -> Result<Vec<(&'a WmhRecord, Scope)>, StoreError> {
        let mut all = Vec::new();
        for own in answerable(held, done) {
            let wanted = self.asked.class;
            if wanted.is_some_and(|wanted| wanted != Wanted::Document(class_of(own))) {
                continue;
            }
            if let Read::Shown(value) = view.record(own.obj)? {
                all.push((own, value));
            }
        }
        Ok(all)
    }

    /// `words` は、文字をそろえたもの
    fn query(
        &self,
        view: &View,
        words: &[String],
        partial: bool,
    ) -> Result<(Query, Vec<(String, Ai)>), StoreError> {
        let all = view.dictionary_of(words)?;
        let mut told = BTreeSet::new();
        let words = words.iter().map(|word| {
            let Some(all) = &all else {
                return vec![word.clone()];
            };
            let own = tied(all, word, self.now, self.usable);
            told.extend(own.told);
            own.words
        });
        let query = Query::new(words.collect(), partial);
        let told = told.into_iter().map(|(obj, ai)| (obj.to_string(), ai));
        Ok((query, told.collect()))
    }

    /// 欄ごとに、当たったものを並べる
    fn rows<'a>(
        &self,
        query: &Query,
        (texts, copies, records): Sources<'_, 'a>,
        index: Option<&Documents>,
        documents: &'a [Document<'a>],
    ) -> Result<[Vec<Row<'a>>; 3], StoreError> {
        let mut all: [Vec<Row>; 3] = Default::default();
        for own in texts {
            let found = own.found(query);
            if query.fits(found.all) {
                all[usize::from(own.obj.kind() != Kind::Knowledge)].push(Row {
                    name: own.obj.to_string(),
                    value: own.value.clone(),
                    at: own.at,
                    target: Target::Object(own.obj),
                    found,
                });
            }
        }
        let listed: Vec<_> = documents.iter().map(|own| own.own).collect();
        let found = index.map(|own| own.search(&listed, query)).transpose()?;
        for (own, found) in documents.iter().zip(found.into_iter().flatten()) {
            if query.fits(found.all) {
                let (repo, path) = (own.of.repo.as_str(), encoded(&own.own.path));
                all[if own.of.frozen { 2 } else { 1 }].push(Row {
                    name: format!("git:{repo}@{}:{path}", own.commit.0),
                    value: own.of.settings.scope_of(&own.own.path, nfc),
                    at: own.commit.1,
                    target: Target::Document(own),
                    found,
                });
            }
        }
        for (own, value) in records {
            let Some(index) = index else {
                break;
            };
            let found = index.wmh_found(own, query)?;
            if query.fits(found.all) {
                all[1].push(Row {
                    name: record_name(own),
                    value: value.clone(),
                    at: own.updated_at,
                    target: Target::Record(own),
                    found,
                });
            }
        }
        for (own, copied) in copies {
            let mut found = own.found(query);
            if let Some(index) = index {
                found.all = index.within_copy(copied, query, found.all)?;
            }
            if query.fits(found.all) {
                all[2].push(Row {
                    name: own.obj.to_string(),
                    value: own.value.clone(),
                    at: copied.last_at,
                    target: Target::Copy(copied),
                    found,
                });
            }
        }
        for (column, own) in all.iter_mut().enumerate() {
            own.sort_by_cached_key(|own| {
                let class = match &own.target {
                    Target::Document(found) if column == 1 => found.class,
                    Target::Record(found) => class_of(found),
                    _ => Class::Document,
                };
                (own.found.rank(class, own.at), own.name.clone())
            });
        }
        Ok(all)
    }

    /// 続きの位置から、上限まで
    fn column(
        &self,
        view: &View,
        index: Option<&Documents>,
        query: &Query,
        rows: &[Row],
        after: Option<&str>,
    ) -> Result<Result<Column, Refusal>, StoreError> {
        let upto = |count| Some(mark(rows.get(..count)?.iter().map(|own| &*own.name)));
        let Some(from) = page::from(after, upto) else {
            let message = "続きの位置が、今の並びと合わない。知識か索引か登録が変わったか、ほかの探し方の位置を渡した。初めから探してください";
            return Ok(Err(Refusal {
                next: vec!["search".into()],
                ..Refusal::new("resync", message)
            }));
        };
        let to = rows.len().min(from + self.asked.limit);
        let items = rows[from..to].iter();
        let items = items.map(|own| self.item(view, index, query, own));
        let items = items.collect::<Result<_, _>>()?;
        Ok(Ok(Column {
            items,
            limited: rows.len() - to,
            next: (to < rows.len()).then(|| upto(to)).flatten(),
        }))
    }

    fn item(
        &self,
        view: &View,
        index: Option<&Documents>,
        query: &Query,
        own: &Row,
    ) -> Result<Item, StoreError> {
        let lost = || StoreError::Internal("当たったものが読めない".into());
        let (mut item, parts, summary) = match &own.target {
            Target::Object(obj) if obj.kind() == Kind::Knowledge => {
                let Read::Shown(known) = view.knowledge(obj.id(), None)? else {
                    return Err(lost());
                };
                let parts = Part::all(&known.own.body);
                (heading(&known), parts, known.own.summary)
            }
            Target::Object(obj) => {
                let Read::Shown(found) = view.source(obj.id(), None)? else {
                    return Err(lost());
                };
                {
                    let item = source(&own.name, &own.value, own.at, &found.own);
                    (item, Vec::new(), found.own.summary)
                }
            }
            Target::Copy(copied) => {
                let id = Obj::parse(&own.name).ok_or_else(lost)?.id();
                let Read::Shown(found) = view.source(id, None)? else {
                    return Err(lost());
                };
                let parts = index.ok_or_else(lost)?.copy_parts(copied)?;
                let (title, summary) = (&found.own.title, found.own.summary);
                let of = (&*own.name, &own.value, own.at);
                (
                    head(of, found.own.class.name(), title, &summary),
                    parts,
                    summary,
                )
            }
            Target::Record(found) => {
                let parts = index.ok_or_else(lost)?.wmh_parts(found)?;
                let item = recorded((&own.name, &own.value, own.at), found);
                (item, parts, found.summary.clone())
            }
            Target::Document(found) => {
                let parts = index.ok_or_else(lost)?.parts(found.own)?;
                (document(own, found), parts, found.own.summary.clone())
            }
        };
        let left = LONGEST.saturating_sub(own.name.len() + 1);
        item["hit"] = match hit(query, &parts, left, &evened) {
            Some(hit) => json!({"ref": format!("{}#{}", own.name, hit.spot),
                                "heading": hit.heading, "excerpt": hit.excerpt,
                                "bytes": hit.bytes}),
            None => json!({"ref": own.name, "heading": null, "excerpt": summary,
                           "bytes": summary.len()}),
        };
        Ok((own.name.clone(), own.value.ai.clone(), item))
    }
}

/// 索引のWMHの記録のうち、返してよいもの。読み直し終えていないものは除く
pub fn answerable<'a>(
    held: &'a WmhHeld,
    done: &'a Refreshed,
) -> impl Iterator<Item = &'a WmhRecord> {
    let open = held.state.as_ref().is_some_and(|own| !own.reload) && !done.all_hidden;
    let all = held.records.iter().filter(move |_| open);
    all.filter(|own| !held.due.contains_key(&own.obj) && !done.hidden.contains(&own.obj))
}

/// 版のある文書は、今の版を付けて指す
pub fn record_name(own: &WmhRecord) -> String {
    match own.version {
        Some(version) => format!("{}@{version}", own.obj),
        None => own.obj.to_string(),
    }
}

pub fn class_of(own: &WmhRecord) -> Class {
    match own.obj.kind() {
        Kind::WmhReport => Class::Report,
        _ => Class::Document,
    }
}

/// WMHの記録の見出し。`of` は、参照、値、WMHで直した日時
pub fn recorded(of: (&str, &Scope, Time), found: &WmhRecord) -> Value {
    in_collection(of, (WMH, class_of(found)), &found.title, &found.summary)
}

/// 上限より長い題は、切ったことが分かるようにする
pub fn short(title: &str) -> String {
    match title.char_indices().nth(TITLE - 1) {
        Some((at, _)) if title.chars().count() > TITLE => format!("{}…", &title[..at]),
        _ => title.into(),
    }
}

/// 文書と資料に共通の、見出し
pub fn head(
    (name, value, at): (&str, &Scope, Time),
    class: &str,
    title: &str,
    summary: &str,
) -> Value {
    json!({
        "ref": name, "class": class, "title": short(title),
        "summary": (!summary.is_empty()).then_some(summary), "state": "available",
        "collection": null, "updated_at": rfc3339(at), "frozen": false, "branch": null,
        "other_versions": 0, "ai": ai_json(&value.ai), "external": value.external.name(),
    })
}

fn document(own: &Row, found: &Document) -> Value {
    let of = (&*own.name, &own.value, own.at);
    let place = (&*found.of.settings.name, found.class);
    let mut item = in_collection(of, place, &found.own.title, &found.own.summary);
    let branch = found.own.elsewhere.as_ref().map(|own| &*own.branch);
    origin(&mut item, found.of.frozen, branch, found.own.others);
    item
}

/// 見出しに、凍結した取り込み元のものかと、読んだ枝と、ほかの版の数を入れる
pub fn origin(item: &mut Value, frozen: bool, branch: Option<&str>, others: u32) {
    item["frozen"] = frozen.into();
    item["branch"] = branch.into();
    item["other_versions"] = others.into();
}

/// 取り込み元の文書の見出し。`of` は、参照、値、読んだコミットの日時
pub fn in_collection(
    of: (&str, &Scope, Time),
    (collection, class): (&str, Class),
    title: &str,
    summary: &str,
) -> Value {
    let mut item = head(of, class.name(), title, summary);
    item["collection"] = collection.into();
    item
}

/// 台帳の資料の見出し。`at` は、今の版を書いた日時
pub fn source(name: &str, value: &Scope, at: Time, found: &Material) -> Value {
    let class = found.class.name();
    let mut item = head((name, value, at), class, &found.title, &found.summary);
    item["place"] = found.place.clone().into();
    item["caution"] = found.caution.clone().into();
    item["terms"] = found.terms.clone().into();
    item["own"] = found.own.into();
    item["version_check"] = found.version_check.clone().into();
    item
}
