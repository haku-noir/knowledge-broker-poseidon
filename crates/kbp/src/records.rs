//! ほかの製品の記録の、変化と値を読む所（`docs/detail.md` の8章「変化の読み方」「元と根拠に使う」）。どれも、変更の鍵を取る前に行う。
//! 製品ごとの違いは [`crate::peer`] にあり、ここは、どの製品でも同じ。索引に入れる記録の読み直しは、[`indexed`]。

mod indexed;

pub use indexed::{Refreshed, Reread, unfinished};

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use kbp_rules::actors::Actors;
use kbp_rules::ids::Ulid;
use kbp_rules::objects::Obj;
use kbp_rules::record::{Answer, Product, Status, Told, Used};
use kbp_rules::refs::Ref;
use kbp_rules::visibility::Reader;
use kbp_store::{Asked, ChangeError, Done, Followed, Position, Records, Store, StoreError};
use serde_json::{Value, json};

use crate::call::Call;
use crate::peer::{Page, Peer, Unread, answers, needs_whole, page, said};
use crate::refusal::Refusal;
use crate::reply::warnings;
use crate::stamp::{NewIds, now, rfc3339};

/// 一度に尋ねる参照の数の上限
const MOST: usize = 50;

/// 控えから戻った後に、一度に抜粋を照らす参照の数の上限。会話の範囲の上限と同じ。照らすのを待つだけのものの、値を尋ねる数の上限でもある
const MOST_TEXTS: usize = 200;

/// 変化を読み終えたか
#[derive(Clone, Copy)]
pub enum Caught {
    /// 覚えている記録がないので、呼んでいない
    Nothing,
    /// 読み終えた所と、まだ尋ね直していない記録が残っているか。所は、DBにある位置と同じか、まだ何も覚えていなければ、今の位置
    At(Position, bool),
    Failed(Unread),
}

/// 一巡で終わらなかった訳
enum Halt {
    /// 間に別の `kbp` が読んだか、始め直した
    Again,
    Unread(Unread),
    Refused(Refusal),
}

impl From<Unread> for Halt {
    fn from(own: Unread) -> Self {
        Self::Unread(own)
    }
}

impl From<Refusal> for Halt {
    fn from(own: Refusal) -> Self {
        Self::Refused(own)
    }
}

impl From<StoreError> for Halt {
    fn from(own: StoreError) -> Self {
        Self::Refused(own.into())
    }
}

/// 読んだものを保存できなかったとき、保存せずに続けてよいか。`urgent` なら、続けると、緩い値で答えることになる
fn unsaved(error: ChangeError, urgent: bool) -> Result<(), Halt> {
    match error {
        ChangeError::Store(StoreError::Busy | StoreError::Unavailable(_)) => {
            if urgent {
                Err(StoreError::Busy.into())
            } else {
                Ok(())
            }
        }
        error => Err(Halt::Refused(error.into())),
    }
}

impl Call {
    /// AIに返す前に、覚えている記録の変化を読み、値と印に反映する。届かなければ、最後に確かめた値で答えることを知らせる
    ///
    /// `but` は、書く操作の、発端のTurn。一度も確かめていなければ、尋ねず、知らせもしない
    pub fn follow(
        &self,
        store: &Store,
        actors: &Actors,
        reader: &Reader,
        but: &[Obj],
    ) -> Result<(), Refusal> {
        if matches!(reader, Reader::AnyAi | Reader::Provider(_)) {
            let told = self.catch_up(store, actors, reader, but)?;
            told.into_iter().for_each(|own| self.warn(own));
        }
        Ok(())
    }

    /// 覚えている記録の変化を読み、反映する。最後に確かめた値で答えるなら、その知らせを返す
    pub fn catch_up(
        &self,
        store: &Store,
        actors: &Actors,
        reader: &Reader,
        but: &[Obj],
    ) -> Result<Vec<Value>, Refusal> {
        let mut stale = Vec::new();
        let Some(by) = actors.automation else {
            return Ok(stale);
        };
        for product in Product::ALL {
            let asker = Asker {
                but,
                ..self.asker(store, by, product)?
            };
            let unused = asker.peer.is_unused();
            let caught = match unused {
                true => Caught::Failed(Unread::Unreachable),
                false if product == Product::Wmh => {
                    self.saving(store, but, || asker.catch_up(false))??
                }
                false => asker.catch_up(false)?,
            };
            // 除いたTurnが、元か根拠にも挙げられていれば、そのときに読む
            let whole = but.is_empty() || product == Product::Wmh;
            if whole && !unused && !matches!(caught, Caught::Nothing) {
                self.caught.borrow_mut().insert(product, caught);
            }
            let why = match caught {
                Caught::Nothing | Caught::At(_, false) => continue,
                Caught::At(_, true) => None,
                Caught::Failed(why) => Some(why),
            };
            // 送れない記録しかないなら、あることが分からないように、知らせない（KBP-11）
            let (due, last) = store.confirmed(product, reader, unused)?;
            let (code, told) = match why {
                Some(why) => why.about_records(product),
                None => ("stale_source", "変化を、まだ読み終えていない".into()),
            };
            if let Some(at) = due.or(last.filter(|_| why.is_some())) {
                let message = format!(
                    "{told}。{}の記録の公開範囲と変化は、{} に確かめたもので答えた",
                    product.label(),
                    rfc3339(at)
                );
                stale.push(json!({"code": code, "message": message}));
            }
            if !unused && store.awaits(product, reader, but)? {
                let message = format!(
                    "{told}。書いたときの会話に、公開範囲をまだ一度も確かめていないものがある"
                );
                stale.push(json!({"code": code, "message": message}));
            }
        }
        Ok(stale)
    }

    /// WMHに尋ねる `work` を行う。この後にACZも読むなら、その分の時間を残す。WMHだけが固まっても、ACZの消去と不可が効くように
    pub fn saving<T>(
        &self,
        store: &Store,
        but: &[Obj],
        work: impl FnOnce() -> T,
    ) -> Result<T, Refusal> {
        let acz = self.peer(Product::Acz)?;
        let reads = !acz.is_unused() && store.held(Product::Acz, but)?.is_some();
        Ok(if reads { acz.saving(work) } else { work() })
    }

    /// 挙げられた記録を尋ねてから、変更を行う。保存するまでに、別の `kbp` が変化を読んでいれば、尋ね直す
    pub fn asking(
        &self,
        store: &Store,
        refs: &[(Ref, bool)],
        mut change: impl FnMut(Records) -> Result<Done, ChangeError>,
    ) -> Result<Result<Done, ChangeError>, Refusal> {
        let mut again = false;
        loop {
            let records = self.records(store, refs)?;
            if again && records.positions.is_empty() {
                // 時間のうちに決まらなかった
                return Ok(Err(ChangeError::Again));
            }
            match change(records) {
                Err(ChangeError::Again) => again = true,
                done => return Ok(done),
            }
            self.caught.borrow_mut().clear();
        }
    }

    /// 挙げられた記録を尋ねる。`refs` の真は、原本の文も要るもの。つないでいない領域では、何も返さない
    pub fn records(&self, store: &Store, refs: &[(Ref, bool)]) -> Result<Records, Refusal> {
        let mut wanted: BTreeMap<Product, BTreeMap<Used, bool>> = BTreeMap::new();
        for (to, text) in refs {
            for used in Used::all(to) {
                if let Some(product) = Product::of(used.obj) {
                    *wanted.entry(product).or_default().entry(used).or_default() |= *text;
                }
            }
        }
        let mut all = Records::default();
        if wanted.is_empty() {
            return Ok(all);
        }
        let Some(by) = store.actors()?.automation else {
            return Ok(all);
        };
        for (product, mut wanted) in wanted {
            let asker = self.asker(store, by, product)?;
            let unused = asker.peer.is_unused();
            if unused {
                // 覚えていないものは、送り直しても通らないので、尋ねられなかったものとは分けて断る
                let mut known = BTreeMap::new();
                for (used, text) in wanted {
                    known.extend(store.remembers(used.obj)?.then_some((used, text)));
                }
                wanted = known;
            }
            let why = loop {
                if unused {
                    break None;
                }
                let caught = self.caught.borrow_mut().remove(&product);
                let caught = match caught {
                    Some(own @ (Caught::At(..) | Caught::Failed(_))) => own,
                    _ => asker.catch_up(true)?,
                };
                let at = match caught {
                    Caught::At(at, _) => at,
                    Caught::Failed(why) => break Some(why),
                    Caught::Nothing => break None,
                };
                let (told, why) = asker.ask_all(wanted.clone(), false);
                match asker.changes(Some(at), 1) {
                    Ok(_) => {}
                    Err(Unread::Resync) => continue,
                    Err(why) => break Some(why),
                }
                all.positions.insert(product, at);
                let told = told
                    .into_iter()
                    .map(|(used, own)| (used, Answer::Told(own)));
                all.answers.extend(told);
                break why;
            };
            let unread = why.unwrap_or(Unread::Unreachable);
            let mut left = BTreeSet::<Obj>::new();
            for used in wanted.keys() {
                if !all.answers.contains_key(used) {
                    all.answers.insert(*used, Answer::Unread(unread.reason()));
                    left.insert(used.obj);
                }
            }
            if let Some(at) = store.checked_at(&left)? {
                let (code, told) = unread.about_records(product);
                let message = format!(
                    "{told}。挙げられた記録は、{} に確かめた公開範囲で使った",
                    rfc3339(at)
                );
                self.warn(json!({"code": code, "message": message}));
            }
        }
        Ok(all)
    }

    /// 担当 `by` として読んだ、WMHの今の位置。読めなければ `None`
    pub fn wmh_position(&self, store: &Store, by: Ulid) -> Result<Option<Position>, Refusal> {
        let own = self.asker(store, by, Product::Wmh)?.changes(None, 1);
        Ok(own.ok().map(|own| own.position))
    }

    /// WMHを読む担当を `by` に付け替えた後に、WMHの記録を読み直す。もう確定しているので、断らない
    pub fn read_again(&self, store: &Store, by: Ulid) {
        let own = self.asker(store, by, Product::Wmh);
        let own = own.and_then(|own| own.catch_up(false));
        if self.for_human() && !matches!(own, Ok(Caught::Nothing | Caught::At(_, false))) {
            let message = "WMHの記録を、まだ読み直し終えていない。AIに返す次の操作が、続きを読む";
            self.warn(json!({"code": "stale_source", "message": message}));
        }
    }

    fn asker<'a>(
        &'a self,
        store: &'a Store,
        by: Ulid,
        product: Product,
    ) -> Result<Asker<'a>, Refusal> {
        Ok(Asker {
            call: self,
            store,
            peer: self.peer(product)?,
            product,
            by,
            but: &[],
        })
    }
}

/// 一つの製品に、自動処理の担当 `by` として尋ねる所
struct Asker<'a> {
    call: &'a Call,
    store: &'a Store,
    peer: &'a Peer,
    product: Product,
    by: Ulid,
    /// 一度も確かめていなければ、尋ねないTurn
    but: &'a [Obj],
}

impl Asker<'_> {
    /// `fresh` なら、まだ何も覚えていなくても、今の位置を読む
    fn catch_up(&self, fresh: bool) -> Result<Caught, Refusal> {
        // 前の巡で厳しくなったと分かったのに、まだ保存できていないか
        let mut urgent = false;
        loop {
            match self.round(fresh, &mut urgent) {
                Ok(own) => return Ok(own),
                Err(Halt::Again) => {}
                Err(Halt::Unread(_)) if urgent => return Err(StoreError::Busy.into()),
                Err(Halt::Unread(why)) => return Ok(Caught::Failed(why)),
                Err(Halt::Refused(own)) => return Err(own),
            }
        }
    }

    /// 変化を続きまで読み、出てきた記録と、まだ尋ね直していない記録を尋ね、まとめて保存する
    fn round(&self, fresh: bool, urgent: &mut bool) -> Result<Caught, Halt> {
        let Some(held) = self.store.held(self.product, self.but)? else {
            return Ok(match fresh {
                true => Caught::At(self.changes(None, 1)?.position, false),
                false => Caught::Nothing,
            });
        };
        let Some(from) = held.position else {
            return Err(self.restart(None)?);
        };
        if let Some(seq) = held.back
            && self.look_back(from, seq)?
        {
            return Err(Halt::Again);
        }
        let (to, named, erased) = match self.pages(from, true) {
            Err(Halt::Unread(Unread::Resync)) => return Err(self.restart(Some(from))?),
            pages => pages?,
        };
        let asking = match named.is_empty() && !held.due {
            true => Vec::new(),
            false => self.store.asking(self.product, &named, self.but)?,
        };
        if asking.is_empty() && to == from {
            return Ok(Caught::At(to, held.back.is_some()));
        }

        let began = now();
        // 消したと知らされた版を先に読む。照らせなければ、ほかの照合待ちと同じに残す
        let erased: Vec<Used> = erased.into_iter().collect();
        let mut quoted = self.store.quoted(&erased)?;
        // 消した後に写した分も、照合中に増えたものと区別するため、IDは残す
        let mut results = BTreeMap::new();
        for own in &quoted {
            results.insert(own.text, None);
        }
        quoted.retain(|own| own.erased);
        let first: BTreeSet<Used> = quoted.iter().flat_map(|own| Used::all(&own.to)).collect();
        let (mut told, mut failed) = self.ask_all(first.iter().map(|own| (*own, true)), false);
        let mut sure = first.is_empty() || self.is_sure(from, to, &mut failed)?;
        let read = |told: &BTreeMap<Used, Told>| Records {
            answers: (told.iter().map(|own| (*own.0, Answer::Told(own.1.clone())))).collect(),
            ..Records::default()
        };
        let mut back = self.store.unsettled(&asking)?;
        let notified: BTreeSet<_> = quoted.iter().map(|own| own.text).collect();
        back.retain(|own| !notified.contains(&own.text));
        if failed.is_none() {
            // 前にも照らせなかったものは、ほかを待たせないように、後にする
            let late = asking.iter().filter(|own| own.late).map(|own| own.obj);
            let late: BTreeSet<Obj> = late.collect();
            let texts = back.iter().flat_map(|own| Used::all(&own.to));
            let texts = texts.map(|own| (late.contains(&own.obj), own));
            let texts: BTreeSet<(bool, Used)> = texts.collect();
            let mut once: BTreeSet<Used> = told.keys().copied().collect();
            let texts = texts.into_iter().filter(|own| once.insert(own.1));
            let mut wanted: Vec<(Used, bool)> =
                (texts.take(MOST_TEXTS).map(|own| (own.1, true))).collect();
            // 照らすのを次の操作に回すものも、値は尋ねる。確かめ終えた値は、一度に少しずつにする。値を尋ねるだけで時間を使い切ると、
            // いつまでも照らせない
            for (waits, most) in [(false, usize::MAX), (true, MOST_TEXTS)] {
                let rest = asking.iter().filter(|own| own.only_waits() == waits);
                let rest = rest.flat_map(|own| own.all());
                let rest = rest.filter(|own| once.insert(*own)).take(most);
                wanted.extend(rest.map(|own| (own, false)));
            }
            let (more, why) = self.ask_all(wanted, true);
            failed = why;
            if !more.is_empty() {
                sure = self.is_sure(from, to, &mut failed)?;
            }
            told.extend(more);
        }
        let known = read(&told);
        let mut unread = false;
        let compare = |own: &kbp_store::Quoted| {
            let value = own.compared(&known);
            let seen = held.back.is_none() || own.stays(&known);
            (own.text, value.filter(|keep| !keep || seen))
        };
        for own in quoted.iter().chain(&back) {
            if !sure || own.is_unread(&known) {
                unread = true;
            } else {
                let (id, value) = compare(own);
                results.insert(id, value);
            }
        }
        let quoted = results;
        let asked = asking.into_iter().map(|own| {
            let all = own.all();
            let told = all
                .iter()
                .map(|used| Some((*used, told.get(used)?.clone())));
            Asked {
                told: told.collect::<Option<_>>().unwrap_or_default(),
                own,
                sure,
            }
        });
        let own = Followed {
            product: self.product,
            from,
            to,
            began,
            named,
            asked: asked.collect(),
            erased,
            quoted,
            begun: Vec::new(),
        };
        *urgent |= own.is_urgent();
        let at = now();
        let op = NewIds::new(at)?.next();
        let saved = self.within(|store| store.follow(op, at, &own));
        let at = match saved {
            Ok(None) => return Err(Halt::Again),
            Ok(Some(told)) => {
                let told = warnings(&told).into_iter();
                told.for_each(|own| self.call.warn(own));
                to
            }
            Err(error) => {
                unsaved(error, *urgent)?;
                from
            }
        };
        *urgent = false;
        let left = held.back.is_some()
            || unread
            || own.asked.iter().any(|own| own.told.is_empty() || !own.sure);
        Ok(failed.map_or(Caught::At(at, left), Caught::Failed))
    }

    /// 尋ねている間に、相手が控えから戻っていないか。戻っていれば、始め直す。確かめられなければ偽にし、訳を `failed` に入れる
    fn is_sure(
        &self,
        from: Position,
        to: Position,
        failed: &mut Option<Unread>,
    ) -> Result<bool, Halt> {
        match self.changes(Some(to), 1) {
            Ok(_) => Ok(true),
            Err(Unread::Resync) => Err(self.restart(Some(from))?),
            Err(why) => {
                *failed = Some(why);
                Ok(false)
            }
        }
    }

    /// 今の位置から始め直し、もう一巡する
    fn restart(&self, from: Option<Position>) -> Result<Halt, Halt> {
        let to = self.changes(None, 1).map(|own| own.position);
        // 今の位置を読めなくても、戻ったことは残す。続けると、消したかもしれない抜粋で答えることになるので、保存できなければ断る
        if to.is_ok() || from.is_some() {
            let saved = self.within(|store| store.restart(self.product, from, to.ok()));
            saved.map_err(Refusal::from)?;
        }
        to?;
        Ok(Halt::Again)
    }

    /// 相手が控えから戻る前に消したことと、公開範囲を変えたことを、今の世代の初めから読む。今の位置より手前に記録されるため。読んだ所まで
    /// 保存し、読み終えたら真。値を尋ねる時間を残すため、残りの半分を使ったら、続きは次の操作にする
    fn look_back(&self, from: Position, seq: u64) -> Result<bool, Halt> {
        let half = self.peer.left() / 2;
        let mut back = Position { seq, ..from };
        let mut after = back.to_string();
        loop {
            let kinds = "redacted,visibility";
            let more = ["--after", &after, "--type", kinds, "--limit", "200"];
            let own = match self.ask(&["changes"], &more).and_then(|own| page(&own)) {
                Err(Unread::Resync) => return Err(self.restart(Some(from))?),
                own => own?,
            };
            let next = own.more.then_some(own.position.seq);
            if next.is_some_and(|next| next <= back.seq) {
                return Err(Unread::Unreachable.into());
            }
            let read = (&*own.shut, &*own.erased);
            match self.within(|store| store.look_back(self.product, back, next, read)) {
                Ok(true) => {}
                Ok(false) => return Err(Halt::Again),
                Err(error) => {
                    unsaved(error, !own.shut.is_empty() || !own.erased.is_empty())?;
                    return Ok(false);
                }
            }
            let Some(next) = next else {
                return Ok(true);
            };
            if self.peer.left() < half {
                return Ok(false);
            }
            (back.seq, after) = (next, own.next);
        }
    }

    /// `work` の間に過ぎた時間も、待つ残りから引く
    fn within<T>(&self, work: impl FnOnce(&Store) -> T) -> T {
        let store = self.store.within(self.peer.left());
        self.peer.spend(|| work(&store))
    }

    /// `from` の後の変化を、続きがなくなるまで読む。読んだ所、変わった記録、本文を消した記録と版
    fn pages(
        &self,
        from: Position,
        note: bool,
    ) -> Result<(Position, BTreeSet<Obj>, BTreeSet<Used>), Halt> {
        let (mut to, mut named, mut erased) = (from, BTreeSet::new(), BTreeSet::new());
        let mut after = from.to_string();
        loop {
            let page = self.changes_after(Some(&after), 200)?;
            if page.more && page.position == to {
                // 進まない続きを、いつまでも読まない
                return Err(Unread::Unreachable.into());
            }
            if note && !(page.shut.is_empty() && page.erased.is_empty()) {
                match self
                    .within(|store| store.note_page(self.product, from, (&page.shut, &page.erased)))
                {
                    Ok(true) => {}
                    Ok(false) => return Err(Halt::Again),
                    Err(error) => unsaved(error, true)?,
                }
            }
            named.extend(page.changed);
            erased.extend(page.erased.into_iter().map(|own| own.0));
            (to, after) = (page.position, page.next);
            if !page.more {
                return Ok((to, named, erased));
            }
        }
    }

    fn changes(&self, after: Option<Position>, limit: usize) -> Result<Page, Unread> {
        self.changes_after(after.map(|own| own.to_string()).as_deref(), limit)
    }

    fn changes_after(&self, after: Option<&str>, limit: usize) -> Result<Page, Unread> {
        let limit = limit.to_string();
        let more = after.map(|own| ["--after", own, "--limit", &limit]);
        let more = more.as_ref().map_or(&[][..], |own| own);
        page(&self.ask(&["changes"], more)?)
    }

    /// 自動処理として、`index` に返すものを読む
    fn ask(&self, operation: &[&str], more: &[&str]) -> Result<Value, Unread> {
        let named = self.peer.reading(self.by);
        let named: Vec<&str> = named.iter().map(String::as_str).collect();
        self.peer.ask(&[operation, &named, more].concat())
    }

    /// 残りの時間で、尋ねられるだけ尋ねる。後の確かめに要る時間は残す。使えなかった答えは入れず、止めた訳を返す。`wanted` の真は、原本の
    /// 文も要るもの。`spares` なら、発言を読むときも、確かめに要る時間を残す
    fn ask_all(
        &self,
        wanted: impl IntoIterator<Item = (Used, bool)>,
        spares: bool,
    ) -> (BTreeMap<Used, Told>, Option<Unread>) {
        let wanted: Vec<_> = wanted.into_iter().collect();
        let turns = self.product == Product::Acz;
        let said = wanted.iter().filter(|own| turns && own.1);
        let said: Vec<Used> = said.map(|own| own.0).collect();
        let (whole, plain): (Vec<_>, Vec<_>) =
            (wanted.into_iter()).partition(|(used, text)| !turns && (*text || needs_whole(used)));
        let (mut all, mut slowest) = (BTreeMap::new(), None);
        for (operation, some) in [("resolve", plain), ("show", whole)] {
            let some: Vec<Used> = some.into_iter().map(|own| own.0).collect();
            for some in some.chunks(MOST) {
                if slowest.is_some_and(|own| self.peer.left() < own * 3) {
                    return (all, None);
                }
                let start = Instant::now();
                match self.ask_some(operation, some) {
                    Ok(told) => all.extend(told),
                    Err(why) => return (all, Some(why)),
                }
                slowest = slowest.max(Some(start.elapsed()));
            }
        }
        let why = self
            .listen(&said, &mut all, slowest.filter(|_| spares))
            .err();
        (all, why)
    }

    /// 会話の発言を、続いたTurnごとにまとめて読み、答えに入れる。値を尋ねて、送れると分かったものだけを読む。`slowest` があれば、時間の
    /// 残りが、その3倍を切る前にやめる
    fn listen(
        &self,
        wanted: &[Used],
        all: &mut BTreeMap<Used, Told>,
        mut slowest: Option<Duration>,
    ) -> Result<(), Unread> {
        let sent = |own: &&Used| {
            let told = all
                .get(own)
                .filter(|own| own.condition.status == Status::Ok);
            let value = told.and_then(|own| own.value.as_ref());
            value.is_some_and(|own| own.ai.readable_by(&Reader::Index))
        };
        let mut runs: Vec<(Obj, Obj)> = Vec::new();
        for own in wanted.iter().filter(sent).map(|own| own.obj) {
            match runs.last_mut() {
                Some((_, last))
                    if last.id() == own.id() && last.part().map(|own| own + 1) == own.part() =>
                {
                    *last = own;
                }
                _ => runs.push((own, own)),
            }
        }
        for (first, last) in runs {
            let to = match first == last {
                true => first.to_string(),
                false => format!("{first}-{}", last.part().unwrap_or_default()),
            };
            let mut after = None::<String>;
            loop {
                if slowest.is_some_and(|own| self.peer.left() < own * 3) {
                    return Ok(());
                }
                let start = Instant::now();
                let mut more = vec![&*to];
                if let Some(own) = &after {
                    more.extend(["--after", own]);
                }
                let (said, next) = said(&self.ask(&["thread", "read"], &more)?)?;
                slowest = slowest.map(|own| own.max(start.elapsed()));
                if next.is_some() && (said.is_empty() || next == after) {
                    return Err(Unread::Unreachable);
                }
                for (no, words) in said {
                    let obj = Obj::new(first.kind(), first.id(), Some(no));
                    let used = obj.map(|obj| Used { obj, version: None });
                    if let Some(told) = used.and_then(|own| all.get_mut(&own)) {
                        told.words = Some(words);
                    }
                }
                after = next;
                if after.is_none() {
                    break;
                }
            }
        }
        Ok(())
    }

    /// 50件までを尋ねる。`show` は、大きさの上限で切れるので、続きも尋ねる
    fn ask_some(&self, operation: &str, wanted: &[Used]) -> Result<BTreeMap<Used, Told>, Unread> {
        let mut all = BTreeMap::new();
        let mut left: Vec<Used> = wanted.to_vec();
        while !left.is_empty() {
            let refs: Vec<String> = left.iter().map(ToString::to_string).collect();
            let refs: Vec<&str> = refs.iter().map(String::as_str).collect();
            let own = answers(&self.ask(&[operation], &refs)?, &left)?;
            let before = left.len();
            left.retain(|used| !own.iter().any(|own| own.0 == *used));
            if left.len() == before {
                return Err(Unread::Unreachable);
            }
            all.extend(
                own.into_iter()
                    .filter_map(|(used, told)| Some((used, told?))),
            );
        }
        Ok(all)
    }
}
