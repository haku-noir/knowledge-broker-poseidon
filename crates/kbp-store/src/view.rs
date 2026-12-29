//! 読む操作が、DBの中身を読む所。
//!
//! 一つの時点の内容を読み、**読む相手で絞ってから返す**（KBP-11）。返すものは、必ず [`View::pass`] を通る。
//!
//! 読む相手が `index` のときは、受け取った側が、件の値だけで後から絞る。そこで、件の中に出すものは、件の値で決める
//! （[`View::within`]）。

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;
use std::rc::Rc;

use kbp_rules::actors::By;
use kbp_rules::archive::Held;
use kbp_rules::cause::Cause;
use kbp_rules::change::{State, Stricter};
use kbp_rules::collection::Collection;
use kbp_rules::entry::title;
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::knowledge::{Impact, Knowledge, Proof, Relation};
use kbp_rules::matching::Dictionary;
use kbp_rules::material::{Class, Material};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::{Action, Proposal, likeness};
use kbp_rules::quote::Text;
use kbp_rules::refs::{Match, Ref, Role, Target};
use kbp_rules::visibility::{Reader, Scope};
use kbp_rules::written::Basis;
use rusqlite::{OptionalExtension, Row, Transaction};
use serde_json::Value;

use crate::change::{broken, cited, id, id_or_none, read_by, words};
use crate::changes::unsigned;
use crate::revs::{Counter, last_number};
use crate::{
    Apart, ChangeError, Exampled, Looked, Noted, Reply, Store, StoreError, documents, entry,
    knowledge, material, proposal, scopes, visible,
};

/// 一つの対象を読んだ結果
pub enum Found<T> {
    Shown(T),
    /// 読む相手に送れない
    Withheld,
    Pending,
    Missing,
    /// 控えから戻したときに失われた版。値も分からない。今の版の番号だけを返す
    Lost(u64),
}

impl<T> Found<T> {
    pub fn map<U>(self, to: impl FnOnce(T) -> U) -> Found<U> {
        match self {
            Self::Shown(own) => Found::Shown(to(own)),
            Self::Withheld => Found::Withheld,
            Self::Pending => Found::Pending,
            Self::Missing => Found::Missing,
            Self::Lost(now) => Found::Lost(now),
        }
    }
}

/// 読む相手に返してよい形にした参照。読めるものの中に出る参照は、どれも [`View::send`] を通ったこの形で持ち、伏せたものは
/// `None` にする。`Ref` や `Obj` のままで返すと、送れないものの参照が漏れる
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown(pub(crate) Ref);

impl fmt::Display for Shown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// 投入の全体
pub struct Entry {
    pub value: Scope,
    pub body: String,
    pub refs: Vec<Option<Shown>>,
    /// 発端
    pub source: Option<Option<Shown>>,
    /// 書いた人。担当のない会話で、その会話を送れなければ `None`
    pub by: Option<By>,
    pub at: Time,
    /// 読む相手に見えるもので、最後に変わった日時
    pub changed: Time,
    pub rev: u64,
    pub state: State,
    /// 初めに採用した、使った変更案の版
    pub used_in: Option<Option<Shown>>,
    /// 今、不要であるなら、その理由
    pub dropped: Apart,
}

/// 資料の、一つの版
pub struct Sourced {
    pub obj: Obj,
    /// 今の版の番号と、それを書いた日時
    pub newest: u64,
    pub at: Time,
    pub value: Scope,
    pub own: Material,
}

/// 台帳の一覧の1件。今の版だけを並べる
pub struct Listed {
    pub obj: Obj,
    pub value: Scope,
    pub own: Material,
}

/// 一覧の、返す分
pub struct Page<T> {
    pub items: Vec<T>,
    /// 上限で省いた件数と、上限と続きの位置によらない、送れないものの全部の件数
    pub limited: usize,
    pub withheld: usize,
}

/// 知識の、一つの版と、版によらない今の状態
pub struct Known {
    pub obj: Obj,
    pub newest: u64,
    pub value: Scope,
    pub own: Knowledge,
    pub state: State,
    pub rev: u64,
    /// 置き換え先の、今の版
    pub replaced_by: Option<Option<Shown>>,
    /// 読む相手に見えるもので、最後に変わった日時
    pub at: Time,
    /// 初めて作った人と日時
    pub by: By,
    pub created: Time,
    pub relations: Vec<(Relation, Option<Shown>)>,
    /// どちらかの側から、送れる知識と、矛盾の関係で結ばれているか
    pub conflict: bool,
    /// 取り消していない根拠の、役割ごとの件数。指す先を送れないものは入れない
    pub proofs: BTreeMap<Proof, usize>,
    /// 消していない、見直しの印のうち、きっかけを送れるもの
    pub marks: Vec<Noted>,
    /// 外していない照合例。送れない文の例は `None`
    pub examples: Vec<Option<Exampled>>,
}

/// 変更案の、一つの版の見出しと、版によらない今の状態
pub struct Proposed {
    pub obj: Obj,
    pub newest: u64,
    pub value: Scope,
    pub action: Action,
    /// 対象の知識と、見ていた版
    pub target: Option<Option<Shown>>,
    pub title: String,
    /// 何を変えるか
    pub about: String,
    pub state: State,
    pub rev: u64,
    /// 読む相手に見えるもので、最後に変わった日時
    pub at: Time,
}

/// 似た知識。有効なものの、今の版
pub struct Similar {
    pub obj: Obj,
    pub value: Scope,
    pub title: String,
}

/// 引いた参照を使っている投入、知識、変更案と、使い方の一つ
pub struct Linked {
    pub obj: Obj,
    /// 結んでいる側の値。根拠なら、指す先の値も合わせる
    pub value: Scope,
    /// 根拠の指す先の値。結んでいる側の値より厳しいときだけ入る
    pub stricter: Option<Scope>,
    pub title: String,
    pub state: State,
    /// 知識だけにある
    pub impact: Option<Impact>,
    /// 根拠の役割か、[`Role`] の名前
    pub role: &'static str,
    /// 抜粋の大きさ。ないか、抜粋だけを送れなければ0
    pub excerpt: usize,
    pub to: Shown,
    pub how: Match,
    pub other_version: bool,
}

pub struct View<'a> {
    pub(crate) tx: &'a Transaction<'a>,
    pub(crate) reader: &'a Reader,
    /// 返している1件の値。`index` のときだけ入る
    item: RefCell<Option<Scope>>,
    pending: OnceCell<BTreeSet<Obj>>,
    /// 読んだ辞書。返している1件の値ごと
    pub(crate) words: RefCell<BTreeMap<Option<Scope>, Rc<Dictionary>>>,
    /// 変更の鍵を取る前か、読む前に、Gitとほかの製品で調べた結果
    pub(crate) looked: Looked,
    /// 索引を読む所。変更の途中では読まない
    pub(crate) store: Option<&'a Store>,
    /// 読んだ、取り込み元の登録
    pub(crate) collections: OnceCell<Vec<Collection>>,
    /// 写しのファイルがある所（`ocean/`）
    pub(crate) folder: Option<&'a Path>,
    /// 引用と抜粋を照らすのに読んだ、写しの本文。資料ごとに一度だけ読む
    pub(crate) copied: RefCell<BTreeMap<Ulid, Option<Text>>>,
}

impl<'a> View<'a> {
    pub(crate) fn new(tx: &'a Transaction<'a>, reader: &'a Reader) -> Self {
        Self {
            tx,
            reader,
            item: RefCell::default(),
            pending: OnceCell::new(),
            words: RefCell::default(),
            looked: Looked::default(),
            store: None,
            collections: OnceCell::new(),
            folder: None,
            copied: RefCell::default(),
        }
    }

    /// Gitとほかの製品で調べた結果を付ける
    #[must_use]
    pub fn with(self, looked: &Looked) -> Self {
        let looked = looked.clone();
        Self { looked, ..self }
    }
}

impl Store {
    /// `reader` に送れるものだけを読む。鍵は取らず、DBを変えない。`reader` を名乗れるかは、呼ぶ側が確かめる
    pub fn view<T>(
        &self,
        reader: &Reader,
        read: impl FnOnce(&View) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.view_with(reader, &Looked::default(), read)
    }

    /// [`Self::view`] と同じ。変更案に挙げたGitの文書と、ほかの製品の記録は、`looked` で確かめる
    pub fn view_with<T>(
        &self,
        reader: &Reader,
        looked: &Looked,
        read: impl FnOnce(&View) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.read_until(self.deadline(), |tx| {
            let store = Some(self);
            read(&View {
                store,
                folder: Some(&self.folder),
                ..View::new(tx, reader).with(looked)
            })
        })
    }
}

/// 渡された項目の中の、参照が指す対象
fn named(input: &Value, all: &mut BTreeSet<Obj>) {
    match input {
        Value::String(own) => {
            let own = Ref::parse(own).and_then(|own| own.basis().ok()??.first());
            all.extend(own);
        }
        Value::Array(own) => own.iter().for_each(|own| named(own, all)),
        Value::Object(own) => own.values().for_each(|own| named(own, all)),
        _ => {}
    }
}

impl View<'_> {
    /// changes の件は参照だけで、受け取る製品が変化を追うために必要
    pub(crate) fn for_changes(self) -> Self {
        let _ = self.pending.set(BTreeSet::new());
        self
    }

    /// 値を変えず、確認待ちの記録から、版と独立した文章を含む派生先を一度だけたどる。
    /// 印がなければ部分索引だけで終わる。changes はこの判定を使わない。
    fn pending_set(&self) -> Result<&BTreeSet<Obj>, StoreError> {
        if self.pending.get().is_none() {
            let mut all = BTreeSet::new();
            if *self.reader != Reader::Human && self.tx.prepare_cached("SELECT 1 FROM scopes INDEXED BY pending_scope WHERE pending OR shut LIMIT 1")?.exists([])? {
                let sql = "WITH RECURSIVE waiting(key) AS (
                    SELECT key FROM scopes WHERE pending OR shut
                    UNION SELECT item FROM basis JOIN waiting ON source=key)
                    SELECT key FROM waiting";
                let mut found = self.tx.prepare_cached(sql)?;
                let mut rows = found.query([])?;
                while let Some(row) = rows.next()? {
                    all.insert(
                        Obj::parse(row.get_ref(0)?.as_str().map_err(|_| broken())?)
                            .ok_or_else(broken)?,
                    );
                }
            }
            let _ = self.pending.set(all);
        }
        self.pending.get().ok_or_else(broken)
    }

    pub fn has_pending(&self) -> Result<bool, StoreError> {
        Ok(!self.pending_set()?.is_empty())
    }

    pub(crate) fn pending(&self, obj: Obj) -> Result<bool, StoreError> {
        let pending = self.pending_set()?.contains(&obj);
        if pending && let Some(store) = self.store {
            store
                .pending_scope
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(pending)
    }

    /// 指した版（省けば今の版）か、範囲の一部が確認待ちか。送れないものを先に除いてから呼ぶ
    pub(crate) fn pending_ref(&self, to: &Ref) -> Result<bool, StoreError> {
        if self.pending_set()?.is_empty() {
            return Ok(false);
        }
        let Some((target, id, version)) = to.object() else {
            return Ok(false);
        };
        if let Some(kind) = Kind::from_name(target.name()).filter(|k| k.is_own()) {
            let obj = Obj::new(kind, id, None).or_else(|| Obj::new(kind, id, version));
            let obj = match obj {
                Some(obj) => Some(obj),
                None => visible::current(self.tx, kind, id)?,
            };
            return obj
                .map(|obj| self.pending(obj))
                .transpose()
                .map(Option::unwrap_or_default);
        }
        let all = match to.basis() {
            Ok(Some(basis)) => scopes::known(self.tx, &basis)?,
            _ => scopes::values_of(self.tx, &format!("{}/{id}", target.name()))?
                .into_iter()
                .collect(),
        };
        for obj in all.keys() {
            if self.pending(*obj)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// 送れなければ、`load` を呼ばない。`load` の中で読むものは、この対象を1件とみて決める
    pub(crate) fn pass<T>(
        &self,
        obj: Obj,
        load: impl FnOnce(Scope) -> Result<T, StoreError>,
    ) -> Result<Found<T>, StoreError> {
        match scopes::value(self.tx, obj)? {
            None => Ok(Found::Missing),
            Some(own) if !self.readable(&own) => Ok(Found::Withheld),
            Some(_) if self.pending(obj)? => Ok(Found::Pending),
            Some(own) => self.within(&own.clone(), || load(own)).map(Found::Shown),
        }
    }

    /// 読む相手が `index` なら、`read` の中では、値が `item` の1件を送れるどの相手にも送れるものだけを、送れるとする。
    /// ほかの1件の中で呼べば、外の1件の値のままにする。ほかの相手では、何も変えない。
    ///
    /// 値のない所に出すものは、`item` を [`Scope::OPEN`] にして読む
    pub fn within<T>(&self, item: &Scope, read: impl FnOnce() -> T) -> T {
        if *self.reader != Reader::Index || self.item.borrow().is_some() {
            return read();
        }
        self.item.replace(Some(item.clone()));
        let own = read();
        self.item.replace(None);
        own
    }

    /// 返している1件の値。`index` のほかと、件の外では `None`
    pub(crate) fn item(&self) -> Option<Scope> {
        self.item.borrow().clone()
    }

    /// 断る理由に、返事に示してよい対象を入れる：操作する人が `input` で渡したものと、読む相手に送れるもの（KBP-11）。
    /// 断る返事には値がないので、`index` では、どの相手にも送れるものにする。ここを通さなければ、件数だけになる
    pub(crate) fn told(&self, error: ChangeError, input: &Value) -> ChangeError {
        let ChangeError::Refused(mut own) = error else {
            return error;
        };
        let mut given = BTreeSet::new();
        named(input, &mut given);
        let sent = |obj: &Obj| {
            let found = self.within(&Scope::OPEN, || self.pass(*obj, |_| Ok(())));
            matches!(found, Ok(Found::Shown(())))
        };
        let person = *self.reader == Reader::Human;
        let shown = own.refs.iter().copied();
        let shown = shown.filter(|own| person || given.contains(own) || sent(own));
        own.shown = shown.collect();
        ChangeError::Refused(own)
    }

    /// 索引に入れた記録の値。覚えていないか、読む相手に送れないかも分ける
    pub fn record(&self, own: Obj) -> Result<Found<Scope>, StoreError> {
        self.pass(own, Ok)
    }

    /// 読む相手に送れるか。`index` で、件の中なら、`external` も見る
    pub(crate) fn readable(&self, own: &Scope) -> bool {
        match &*self.item.borrow() {
            Some(item) => own.covers(item),
            None => own.ai.readable_by(self.reader),
        }
    }

    /// 台帳にある写しの全部。読む相手に送れないものも入るので、返す前に値で分ける
    pub fn copies(&self) -> Result<Vec<Held>, StoreError> {
        crate::archive::held(self.tx)
    }

    /// 取り込み元の登録のすべて。外したものも入れる
    pub fn collections(&self) -> Result<&[Collection], StoreError> {
        if self.collections.get().is_none() {
            let _ = self.collections.set(crate::collection::all(self.tx)?);
        }
        Ok(self.collections.get().map_or(&[], |own| own))
    }

    /// 参照の指す先の値。範囲の中に、値を知らないものが一つでもあれば `None`。まだ使っていないGitの文書でも、登録してあれば分かる
    pub fn pointed(&self, to: &Ref) -> Result<Option<Scope>, StoreError> {
        if let Some(own) = to.document() {
            return Ok(documents::scope(self.collections()?, &own));
        }
        let Some(basis) = to.basis().ok().flatten() else {
            return Ok(None);
        };
        let known = self.known(&basis)?;
        let whole = basis.unknown(&known).is_none();
        Ok(whole.then(|| Scope::combine_all(&Scope::OPEN, known.values())))
    }

    /// 元の中の、値の分かるものと、値。尋ねたばかりの記録は、覚えている値に、その値も合わせる
    pub(crate) fn known(&self, own: &Basis) -> Result<BTreeMap<Obj, Scope>, StoreError> {
        let mut known = scopes::known(self.tx, own)?;
        for (obj, told) in self.looked.records.values(own) {
            let now = known.entry(obj).or_insert_with(|| told.clone());
            *now = now.combine(told);
        }
        Ok(known)
    }

    /// 根拠の指す先の値。送れないか、値が分からなければ `None`。人には、分からなくても返す
    pub(crate) fn evidence(&self, to: &Ref) -> Result<Option<Scope>, StoreError> {
        let own = self.pointed(to)?;
        Ok(match own {
            None if *self.reader == Reader::Human => Some(Scope::OPEN),
            Some(own) if self.readable(&own) && !self.pending_ref(to)? => Some(own),
            _ => None,
        })
    }

    /// 版のある対象。`version` を省けば、今の版
    pub(crate) fn version<T>(
        &self,
        kind: Kind,
        id: Ulid,
        version: Option<u64>,
        newest: Option<u64>,
        load: impl FnOnce(Obj, u64, Scope) -> Result<T, StoreError>,
    ) -> Result<Found<T>, StoreError> {
        let Some(newest) = newest else {
            return Ok(Found::Missing);
        };
        let obj = Obj::new(kind, id, version.or(Some(newest))).ok_or_else(broken)?;
        let found = self.pass(obj, |value| load(obj, newest, value))?;
        let last = last_number(self.tx, Counter::Version(kind, id))?;
        Ok(match found {
            Found::Missing if version.is_some_and(|own| own <= last) => Found::Lost(newest),
            found => found,
        })
    }

    pub fn knowledge(&self, id: Ulid, version: Option<u64>) -> Result<Found<Known>, StoreError> {
        let newest = knowledge::newest(self.tx, id)?;
        self.version(
            Kind::Knowledge,
            id,
            version,
            newest,
            |obj, newest, value| {
                let own = knowledge::load(self.tx, obj)?;
                let own = own.try_map(|_, id| words(self.tx, id))?;
                let whole = knowledge::whole(self.tx, id)?.ok_or_else(broken)?;
                let to = whole.replaced_by.map(|to| {
                    let newest = knowledge::newest(self.tx, to)?.ok_or_else(broken)?;
                    self.object(knowledge::object(to, newest)?)
                });
                let (by, created) = knowledge::written(self.tx, knowledge::object(id, 1)?)?;
                let mut proofs = BTreeMap::new();
                for (_, to, role) in knowledge::evidence(self.tx, id)? {
                    if self.evidence(&to)?.is_some() {
                        *proofs.entry(role).or_default() += 1;
                    }
                }
                let of = (obj, &value);
                let mut conflict = false;
                for own in knowledge::opposed(self.tx, id)? {
                    conflict = conflict || self.sends(&Cause::one(own), of)?;
                }
                let mut relations = Vec::new();
                for (_, kind, to) in knowledge::relations(self.tx, id)? {
                    let tied = kind == Relation::Conflict && !conflict;
                    conflict = conflict || tied && self.sends(&Cause::one(to), of)?;
                    relations.push((kind, self.object(to)?));
                }
                Ok(Known {
                    at: self.moved_at(of)?,
                    marks: self.notes(of)?,
                    obj,
                    newest,
                    value,
                    own,
                    state: whole.state,
                    rev: whole.rev,
                    replaced_by: to.transpose()?,
                    by,
                    created: Time(created),
                    conflict,
                    relations,
                    proofs,
                    examples: self.examples(id)?.into_iter().map(|own| own.1).collect(),
                })
            },
        )
    }

    pub fn entry(&self, own: Ulid) -> Result<Found<Entry>, StoreError> {
        let obj = Obj::entry(own);
        self.pass(obj, |value| self.whole_entry(obj, value))
    }

    /// 投入を、新しい順に。`after` と送れない件数は、[`Self::sources`] と同じ
    pub fn entries(
        &self,
        state: State,
        after: Option<Ulid>,
        limit: usize,
    ) -> Result<Option<Page<(Obj, Entry)>>, StoreError> {
        let sql = format!(
            "SELECT 'kbp:entry/' || id, {} FROM entries ORDER BY id DESC",
            entry::STATE
        );
        let asked = |row: &Row| {
            let now: String = row.get(1)?;
            if now != State::Used.name() {
                return Ok(now == state.name());
            }
            // 使った変更案を送れるかで、状態の見え方が違う
            let obj = Obj::parse(&row.get::<_, String>(0)?).ok_or_else(broken)?;
            let value = scopes::value(self.tx, obj)?.ok_or_else(broken)?;
            Ok(self.handling((obj, &value))?.state == state)
        };
        self.page(&sql, asked, (Kind::Entry, after), limit, |obj, value| {
            Ok((obj, self.whole_entry(obj, value)?))
        })
    }

    fn whole_entry(&self, obj: Obj, value: Scope) -> Result<Entry, StoreError> {
        let own = self.handling((obj, &value))?;
        let changed = self.handled_at((obj, &value))?;
        let sql = "SELECT body, rev, made.by_kind, made.by_id, made.at FROM entries
             JOIN operations AS made USING (op_id) WHERE id = ?1";
        let read = |row: &Row| {
            let by = read_by(&row.get::<_, String>(2)?, id(row, 3)?).ok_or_else(broken)?;
            let source = self.columns(obj, Role::Source)?.pop();
            let source = source.map(|own| cited(self.tx, &own)).transpose()?;
            let source = source.map(|own| own.map(|own| own.body));
            Ok(Entry {
                value,
                body: words(self.tx, id(row, 0)?)?,
                refs: self.refs(obj, Role::Cited)?,
                by: self.writer(by, source.as_ref())?,
                source: source.map(|own| self.send(own)).transpose()?,
                at: Time(unsigned(row, 4)?),
                changed,
                rev: row.get(1)?,
                state: own.state,
                used_in: own.used_in.map(|own| self.object(own)).transpose()?,
                dropped: self.apart(own.reason)?,
            })
        };
        let mut found = self.tx.prepare_cached(sql)?;
        let found = found.query_row([obj.id().to_string()], |row| Ok(read(row)));
        found.optional()?.ok_or_else(broken)?
    }

    /// 書いた人が会話なら、送れるかを確かめる。発端が同じ会話なら、発端と一緒に伏せるか返す。片方だけを伏せると、もう片方から会話が
    /// 分かるため。ほかは、会話の全体で決める
    fn writer(&self, by: By, source: Option<&Ref>) -> Result<Option<By>, StoreError> {
        let By::Thread(id) = by else {
            return Ok(Some(by));
        };
        let whole = format!("{}/{id}", Target::AczThread.name());
        let whole = Ref::parse(&whole).ok_or_else(broken)?;
        let same = |own: &&Ref| {
            let own = own.object();
            own.is_some_and(|own| (own.0, own.1) == (Target::AczThread, id))
        };
        let from = source.filter(same).unwrap_or(&whole);
        Ok((!self.hides(from)?).then_some(by))
    }

    /// 資料。`version` を省けば、今の版
    pub fn source(&self, id: Ulid, version: Option<u64>) -> Result<Found<Sourced>, StoreError> {
        let newest = material::newest(self.tx, id)?;
        self.version(Kind::Source, id, version, newest, |obj, newest, value| {
            Ok(Sourced {
                obj,
                newest,
                at: material::written_at(self.tx, material::object(id, newest)?)?,
                value,
                own: material::load(self.tx, obj)?.ok_or_else(broken)?,
            })
        })
    }

    /// 台帳の資料の今の版を、新しく登録した順に。`after` は、前に返した最後のもの。読む相手に送れないものか、ないものなら
    /// `None` を返す。位置を変えて、送れないもののIDや順を言い当てられないようにするため。
    ///
    /// 送れない件数は、いつも全部を数える。`class` や `after` で変われば、送れない資料の種類や、登録した
    /// 順が分かる
    pub fn sources(
        &self,
        class: Option<Class>,
        after: Option<Ulid>,
        limit: usize,
    ) -> Result<Option<Page<Listed>>, StoreError> {
        // 写しは数が多いので、種類を選んだときだけ並べ、送れない件数にも数えない
        let sql = match class {
            Some(Class::Archive) => {
                "SELECT 'kbp:source/' || id || '@' || max(version), class
                 FROM source_versions GROUP BY id ORDER BY id DESC"
            }
            _ => {
                "SELECT 'kbp:source/' || id || '@' || max(version), class
                 FROM source_versions WHERE class <> 'archive' GROUP BY id ORDER BY id DESC"
            }
        };
        let asked = |row: &Row| {
            let own: String = row.get(1)?;
            Ok(class.is_none_or(|class| class.name() == own))
        };
        self.page(sql, asked, (Kind::Source, after), limit, |obj, value| {
            let own = material::load(self.tx, obj)?.ok_or_else(broken)?;
            Ok(Listed { obj, value, own })
        })
    }

    /// `sql` の1列目の対象を、新しい順に。`asked` は、頼まれた行か
    fn page<T>(
        &self,
        sql: &str,
        asked: impl Fn(&Row) -> Result<bool, StoreError>,
        (kind, after): (Kind, Option<Ulid>),
        limit: usize,
        load: impl Fn(Obj, Scope) -> Result<T, StoreError>,
    ) -> Result<Option<Page<T>>, StoreError> {
        if let Some(after) = after {
            let last = visible::current(self.tx, kind, after)?;
            let last = last.map(|own| self.pass(own, |_| Ok(()))).transpose()?;
            if !matches!(last, Some(Found::Shown(()))) {
                return Ok(None);
            }
        }
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([])?;
        let mut page = Page {
            items: Vec::new(),
            limited: 0,
            withheld: 0,
        };
        while let Some(row) = rows.next()? {
            let obj = Obj::parse(&row.get::<_, String>(0)?).ok_or_else(broken)?;
            let asked = asked(row)? && after.is_none_or(|after| obj.id() < after);
            let own = self.pass(obj, |value| {
                if !asked || page.items.len() == limit {
                    return Ok(None);
                }
                load(obj, value).map(Some)
            })?;
            match own {
                Found::Shown(Some(own)) => page.items.push(own),
                Found::Shown(None) => page.limited += usize::from(asked),
                Found::Withheld => page.withheld += 1,
                Found::Pending => {}
                Found::Missing | Found::Lost(_) => return Err(broken()),
            }
        }
        Ok(Some(page))
    }

    /// 変更案。`version` を省けば、今の版
    pub fn proposal(&self, id: Ulid, version: Option<u64>) -> Result<Found<Proposed>, StoreError> {
        let newest = proposal::newest(self.tx, id)?;
        self.version(Kind::Proposal, id, version, newest, |obj, _, value| {
            proposal::load(self, obj, value)
        })
    }

    /// 変更案の今の版を、新しく作った順に。`after` と送れない件数は、[`Self::sources`] と同じ
    pub fn proposals(
        &self,
        states: &[State],
        action: Option<Action>,
        after: Option<Ulid>,
        limit: usize,
    ) -> Result<Option<Page<Proposed>>, StoreError> {
        let sql = "SELECT 'kbp:proposal/' || id || '@' || max(version), state, action
                   FROM proposals JOIN proposal_versions USING (id)
                   GROUP BY id ORDER BY id DESC";
        let asked = |row: &Row| {
            let [state, own] = [1, 2].map(|at| row.get::<_, String>(at));
            let (state, own) = (state?, own?);
            Ok(states.iter().any(|own| own.name() == state)
                && action.is_none_or(|action| action.name() == own))
        };
        self.page(sql, asked, (Kind::Proposal, after), limit, |obj, value| {
            proposal::load(self, obj, value)
        })
    }

    /// 似た知識。知識の中身を書かない種類では `None`。`made` は、対象のほかに除く知識
    pub fn similar(
        &self,
        own: &Proposal,
        made: &[Ulid],
    ) -> Result<Option<Vec<Similar>>, StoreError> {
        if !matches!(own.action, Action::New | Action::Revise) {
            return Ok(None);
        }
        let text = format!("{}\n{}", own.draft.title, own.draft.summary);
        let but = own.target.iter().map(|own| own.id());
        let but: Vec<Ulid> = but.chain(made.iter().copied()).collect();
        self.near(&own.draft.topics, &text, &but).map(Some)
    }

    /// 有効な知識のうち、対象の語が同じものと、題と要点が近いものを、似ている順に5件まで。送れないものは、
    /// あることも示さない。`but` は、除く知識
    fn near(
        &self,
        topics: &[String],
        text: &str,
        but: &[Ulid],
    ) -> Result<Vec<Similar>, StoreError> {
        let sql = "SELECT 'kbp:knowledge/' || id || '@' || max(version)
                   FROM knowledge JOIN knowledge_versions USING (id)
                   WHERE state = 'current' GROUP BY id";
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([])?;
        let mut all = Vec::new();
        while let Some(row) = rows.next()? {
            let obj = Obj::parse(&row.get::<_, String>(0)?).ok_or_else(broken)?;
            if but.contains(&obj.id()) {
                continue;
            }
            let own = self.pass(obj, |value| {
                let own = knowledge::load(self.tx, obj)?;
                let word = |id: &Ulid| words(self.tx, *id);
                let theirs = own.topics.iter().map(word);
                let theirs = theirs.collect::<Result<Vec<_>, _>>()?;
                let title = word(&own.title)?;
                let near = format!("{title}\n{}", word(&own.summary)?);
                let near = likeness((topics, text), (&theirs, &near));
                Ok(near.map(|near| (near, Similar { obj, value, title })))
            })?;
            if let Found::Shown(own) = own {
                all.extend(own);
            }
        }
        all.sort_by_key(|(near, own)| (std::cmp::Reverse(*near), own.obj));
        Ok(all.into_iter().take(5).map(|(_, own)| own).collect())
    }

    /// 知識の、本文の元
    pub fn basis(&self, obj: Obj) -> Result<Vec<Option<Shown>>, StoreError> {
        match self.pass(obj, |_| self.refs(obj, Role::Basis))? {
            Found::Shown(own) => Ok(own),
            _ => Ok(Vec::new()),
        }
    }

    /// 対象が使った参照を、書かれた順に
    pub(crate) fn refs(&self, obj: Obj, role: Role) -> Result<Vec<Option<Shown>>, StoreError> {
        let all = self.columns(obj, role)?;
        all.iter().map(|own| self.reference(own)).collect()
    }

    pub(crate) fn columns(&self, obj: Obj, role: Role) -> Result<Vec<String>, StoreError> {
        let sql = "SELECT ref FROM refs WHERE obj = ?1 AND role = ?2 ORDER BY n";
        let mut found = self.tx.prepare_cached(sql)?;
        let rows = found.query_map([&*obj.to_string(), role.name()], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// DBの列の形の参照を、[`Self::send`] に通す
    pub(crate) fn reference(&self, column: &str) -> Result<Option<Shown>, StoreError> {
        self.send(cited(self.tx, column)?.map(|own| own.body))
    }

    /// 対象を指す参照を、[`Self::send`] に通す
    pub(crate) fn object(&self, own: Obj) -> Result<Option<Shown>, StoreError> {
        self.send(Ref::parse(&own.to_string()).ok_or_else(broken)?)
    }

    /// 読めるものの中に出る参照を、返せる形にする。指す先を送れないと分かっていれば `None`（KBP-11）。`index` で、件の外なら、
    /// どの相手にも送れるときだけ返す
    pub(crate) fn send(&self, own: Ref) -> Result<Option<Shown>, StoreError> {
        self.within(&Scope::OPEN, || {
            Ok(match self.hides(&own)? || self.pending_ref(&own)? {
                true => None,
                false => Some(self.given(own)?),
            })
        })
    }

    /// 値のない所（断る文とその `refs`、`note`、知らせ）に `own` を出せるか。`index` では、どの相手にも送れるときだけ
    pub fn shows_bare(&self, own: &Ref) -> Result<bool, StoreError> {
        self.within(&Scope::OPEN, || {
            Ok(!self.hides(own)? && !self.pending_ref(own)?)
        })
    }

    /// 指す先に、読む相手に送れないと分かっているものがあるか。人では、いつも偽
    pub fn hides(&self, own: &Ref) -> Result<bool, StoreError> {
        if *self.reader == Reader::Human {
            return Ok(false);
        }
        Ok(!self.values(own)?.iter().all(|own| self.readable(own)))
    }

    /// 指す先の、分かっている値。KBPのものは、指した版の値で決め、版がないか失われていれば、今の版で見る。Gitのものは今の登録で、
    /// ほかの製品のものは、覚えている値で決める
    fn values(&self, own: &Ref) -> Result<Vec<Scope>, StoreError> {
        if let Some(own) = own.document() {
            let known = documents::scope(self.collections()?, &own);
            return Ok(known.into_iter().collect());
        }
        let Some((target, id, version)) = own.object() else {
            return Ok(Vec::new());
        };
        let kind = Kind::from_name(target.name()).filter(|own| own.is_own());
        Ok(match (kind, own.basis()) {
            (Some(kind), _) => {
                let obj = Obj::new(kind, id, None).or_else(|| Obj::new(kind, id, version));
                let value = |own: Option<Obj>| -> Result<_, StoreError> {
                    let value = own.map(|own| scopes::value(self.tx, own)).transpose()?;
                    Ok(value.flatten())
                };
                let own = match value(obj)? {
                    None => value(visible::current(self.tx, kind, id)?)?,
                    own => own,
                };
                own.into_iter().collect()
            }
            (None, Ok(Some(own))) => scopes::known(self.tx, &own)?.into_values().collect(),
            (None, _) => {
                let all = scopes::values_of(self.tx, &format!("{}/{id}", target.name()))?;
                all.into_iter().map(|own| own.1).collect()
            }
        })
    }

    /// 呼ぶ側が渡した参照を、返せる形にする。伏せないが、箇所とパスの文字は、送れないと分かっていれば除く。見出しから、
    /// 中身が分かることがあるため。KBPのものでは、指した版の値が分かって送れるときのほかは、人だけに返す。
    /// 失われた版にも、送れなかったものがある
    fn given(&self, own: Ref) -> Result<Shown, StoreError> {
        if let Some(of) = own.document().filter(|_| *self.reader != Reader::Human) {
            let known = documents::scope(self.collections()?, &of);
            return Ok(Shown(match known.is_none_or(|own| self.readable(&own)) {
                true => own,
                false if matches!(own, Ref::Git { .. }) => own.without_words(),
                false => Ref::Unknown(format!("git:{}", of.repo.as_str())),
            }));
        }
        let Some((target, id, version)) = own.object() else {
            return Ok(Shown(own));
        };
        let sent = match Kind::from_name(target.name()).filter(|own| own.is_own()) {
            _ if *self.reader == Reader::Human => true,
            Some(kind) => {
                // 版のない種類では、書かれた版を見ない。版のある種類で、版が分からなければ、対象が決まらない
                let obj = Obj::new(kind, id, None).or_else(|| Obj::new(kind, id, version));
                let value = obj.map(|obj| scopes::value(self.tx, obj)).transpose()?;
                value.flatten().is_some_and(|own| self.readable(&own))
            }
            None => {
                let whole = format!("{}/{id}", target.name());
                let known = scopes::values_of(self.tx, &whole)?;
                known.iter().all(|(_, own)| self.readable(own))
            }
        };
        Ok(Shown(if sent { own } else { own.without_words() }))
    }

    /// 返事を、読む相手に合わせる。厳しくしたことの知らせに付ける、元の参照を入れ、採用で使用済みになった投入と、一緒に変わった
    /// 知識のうち、送れないものを件数にする。「元に戻す」変更案を送れるかは、その知識で見る
    pub(crate) fn cite(&self, reply: &mut Reply) -> Result<(), StoreError> {
        let all = std::mem::take(&mut reply.asked);
        for (at, own) in std::mem::take(&mut reply.items).into_iter().enumerate() {
            let asked = all.iter().find(|asked| asked.0 == own.obj);
            // 初めの二つは、操作した対象
            let beside = at > 1 && own.obj.kind() == Kind::Knowledge;
            let beside = beside || own.state == Some(State::Used) || asked.is_some();
            let of = asked.map_or(own.obj, |own| own.1);
            if beside && !matches!(self.pass(of, |_| Ok(()))?, Found::Shown(())) {
                reply.withheld += 1;
                continue;
            }
            reply.items.push(own);
            reply.asked.extend(asked);
        }
        if let (Some(item), false) = (reply.items.first(), reply.stricter.is_empty()) {
            // 投入と変更案の元は、呼ぶ側が渡したもの。作った版は、`items` にもある
            let all = self.columns(item.obj, Role::Basis)?;
            let of = |own: &Stricter| -> Result<Option<Shown>, StoreError> {
                let to = match own.made {
                    Some(made) => return Ok(Ref::parse(&made.to_string()).map(Shown)),
                    None => own.basis.and_then(|at| all.get(at)),
                };
                let to = to.map(|own| cited(self.tx, own)).transpose()?;
                to.map(|own| self.given(own.map(|own| own.body)))
                    .transpose()
            };
            let all: Result<_, _> = reply.stricter.iter().map(of).collect();
            reply.cited = all?;
        }
        Ok(())
    }

    /// `asked` を、本文の元、発端、根拠にしている投入、知識と変更案の今の版と、送れずに省いた件数。変更案と
    /// 代理の記録の発端だけは、前の版からも返す。会話を消す前に、漏れなく確かめるため。結び方ごとに1件とし、同じ版のものを先に
    /// 並べる。取り消した根拠は返さない
    pub fn linked(
        &self,
        asked: &Ref,
        same_version: bool,
    ) -> Result<(Vec<Linked>, usize), StoreError> {
        if self.pending_ref(asked)? {
            return Ok((Vec::new(), 0));
        }
        let sql = "SELECT obj, role, ref, NULL AS excerpt, 0 AS proof, n FROM refs
                   WHERE target IN (?1, ?2) AND role <> 'cited'
                   UNION ALL
                   SELECT 'kbp:knowledge/' || knowledge || '@' ||
                          (SELECT max(version) FROM knowledge_versions AS own
                           WHERE own.id = knowledge),
                          role, ref, excerpt, 1, id
                   FROM evidence WHERE target IN (?1, ?2) AND cancelled IS NULL
                   UNION ALL
                   SELECT 'kbp:proposal/' || id || '@' || version, role, ref, excerpt, 1, n
                   FROM proposal_evidence WHERE target IN (?1, ?2) AND act = 'add'
                   UNION ALL
                   SELECT 'kbp:proposal/' || proposal || '@' || version, 'source', source, NULL, 0,
                          decisions.rowid + 1
                   FROM decisions JOIN operations USING (op_id)
                   WHERE decided_id IS NOT NULL
                     AND CASE WHEN source GLOB 'git:*' THEN substr(source, 1, instr(source, '@') - 1)
                              WHEN instr(source, '/') = 0 THEN ''
                              ELSE substr(source, 1, instr(source, '/') + 26) END IN (?1, ?2)
                   ORDER BY 1, 2, 6";
        let mut found = self.tx.prepare_cached(sql)?;
        // 登録していなかった名前は、文字として持つので、`target` が空
        let to = asked.target();
        let mut rows = found.query([if asked.is_git() { "" } else { &to }, &to])?;
        let (mut all, mut withheld) = (Vec::new(), 0);
        let mut sources = BTreeSet::new();
        while let Some(row) = rows.next()? {
            let [obj, role, column] = [0, 1, 2].map(|at| row.get::<_, String>(at));
            let (obj, role, column) = (Obj::parse(&obj?).ok_or_else(broken)?, role?, column?);
            let newest = match obj.kind() {
                Kind::Knowledge => knowledge::newest(self.tx, obj.id())?,
                Kind::Proposal if role != Role::Source.name() => {
                    proposal::newest(self.tx, obj.id())?
                }
                _ => obj.part(),
            };
            if obj.part() != newest {
                continue;
            }
            let raw = cited(self.tx, &column)?.map(|own| own.body);
            // 変更案と、代理の記録の発端が同じなら、重ねない。中の文字は、書くたびに別のIDになるので、文字に戻して比べる
            if role == Role::Source.name() && !sources.insert((obj, raw.to_string())) {
                continue;
            }
            let sent = match self.pass(obj, Ok)? {
                Found::Pending => continue,
                Found::Shown(value) => {
                    // 送れない知識の根拠を調べると、確認待ちの知らせから結び付きが分かる
                    if self.has_pending()? && !self.hides(&raw)? && self.pending_ref(&raw)? {
                        continue;
                    }
                    let pointed = match row.get(4)? {
                        true => self.evidence(&raw)?,
                        false => Some(Scope::OPEN),
                    };
                    pointed.map(|own| (own, value))
                }
                _ => None,
            };
            let sent = sent.map(|(pointed, value)| {
                let mut both = value.combine(&pointed);
                if *self.reader == Reader::Index {
                    // 行には、指す先の参照も出る。指す先の値も合わせ、受け取った側が、行の値だけで絞れるようにする
                    both = Scope::combine_all(&both, &self.values(&raw)?);
                }
                let to = self.within(&both, || self.reference(&column))?;
                let to = to.filter(|_| both.ai.readable_by(self.reader));
                Ok::<_, StoreError>(to.map(|to| (to, both, pointed)))
            });
            let Some((to, both, pointed)) = sent.transpose()?.flatten() else {
                // 箇所で比べると、件数の変わり方から、送れないものが使った見出しを言い当てられる
                // 版で比べても、どの版のものかを言い当てられる
                let found = asked.whole().finds(&raw.whole());
                withheld += usize::from(found.is_some());
                continue;
            };
            // 文字を除いた後のもので比べる。元のもので比べると、合い方から見出しを言い当てられる
            let Some((how, other_version)) = asked.finds(&to.0) else {
                continue;
            };
            if same_version && other_version {
                continue;
            }
            let proof = Proof::from_name(&role).map(Proof::name);
            let role = proof.or(Role::from_name(&role).map(Role::name));
            let role = role.ok_or_else(broken)?;
            let excerpt = id_or_none(row, 3)?;
            let read = |value: Scope| {
                let (title, state, impact) = match obj.kind() {
                    Kind::Proposal => {
                        let own = proposal::load(self, obj, value.clone())?;
                        (own.title, own.state, None)
                    }
                    Kind::Knowledge => {
                        let own = knowledge::load(self.tx, obj)?;
                        let whole = knowledge::whole(self.tx, obj.id())?.ok_or_else(broken)?;
                        let title = words(self.tx, own.title)?;
                        (title, whole.state, Some(own.impact))
                    }
                    _ => {
                        let body = entry::body(self.tx, obj.id())?;
                        let state = self.handling((obj, &value))?.state;
                        (title(&body), state, None)
                    }
                };
                let excerpt = self.excerpt(excerpt, &raw)?.flatten();
                let excerpt = excerpt.map_or(0, |own| own.0.len());
                Ok(Linked {
                    obj,
                    stricter: (both.ai != value.ai).then_some(pointed),
                    value: both.clone(),
                    title,
                    state,
                    impact,
                    role,
                    excerpt,
                    to,
                    how,
                    other_version,
                })
            };
            match self.within(&both, || self.pass(obj, read))? {
                Found::Shown(own) => all.push(own),
                _ => return Err(broken()),
            }
        }
        all.sort_by_key(|own| own.other_version);
        Ok((all, withheld))
    }
}
