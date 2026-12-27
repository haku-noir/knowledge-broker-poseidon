//! ほかの製品の記録の、変化と値を読む所（`docs/detail.md` の8章「変化の読み方」「元と根拠に使う」）。どれも、変更の鍵を取る前に行う。
//! 製品ごとの違いは [`crate::peer`] にあり、ここは、どの製品でも同じ。索引に入れる記録の読み直しは、[`indexed`]。

mod indexed;

pub use indexed::{Refreshed, Reread, unfinished};

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use kbp_rules::actors::Actors;
use kbp_rules::ids::Ulid;
use kbp_rules::objects::Obj;
use kbp_rules::record::{Answer, Product, Told, Used};
use kbp_rules::refs::Ref;
use kbp_rules::visibility::Reader;
use kbp_store::{Asked, ChangeError, Done, Followed, Position, Records, Store, StoreError};
use serde_json::{Value, json};

use crate::call::Call;
use crate::peer::{Page, Peer, Unread, answers, needs_whole, page};
use crate::refusal::Refusal;
use crate::reply::{warnings, wmh_actor};
use crate::stamp::{NewIds, now, rfc3339};

/// 一度に尋ねる参照の数の上限
const MOST: usize = 50;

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
        ChangeError::Store(StoreError::Busy | StoreError::Unavailable(_)) if !urgent => Ok(()),
        error => Err(Halt::Refused(error.into())),
    }
}

impl Call {
    /// AIに返す前に、覚えている記録の変化を読み、値と印に反映する。届かなければ、最後に確かめた値で答えることを知らせる
    pub fn follow(&self, store: &Store, actors: &Actors, reader: &Reader) -> Result<(), Refusal> {
        if matches!(reader, Reader::AnyAi | Reader::Provider(_)) {
            let told = self.catch_up(store, actors, reader)?;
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
    ) -> Result<Vec<Value>, Refusal> {
        let mut stale = Vec::new();
        let Some(by) = actors.automation else {
            return Ok(stale);
        };
        for product in Product::ALL {
            let caught = self.asker(store, by, product)?.catch_up(false)?;
            if !matches!(caught, Caught::Nothing) {
                self.caught.borrow_mut().insert(product, caught);
            }
            let why = match caught {
                Caught::Nothing | Caught::At(_, false) => continue,
                Caught::At(_, true) => None,
                Caught::Failed(why) => Some(why),
            };
            // 送れない記録しかないなら、あることが分からないように、知らせない（KBP-11）
            let (due, last) = store.confirmed(product, reader)?;
            let (code, told) = match why {
                Some(why) => why.about_records(),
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
        }
        Ok(stale)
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
            if let Some(used) = Used::of(to)
                && let Some(product) = Product::of(used.obj)
            {
                *wanted.entry(product).or_default().entry(used).or_default() |= *text;
            }
        }
        let mut all = Records::default();
        if wanted.is_empty() {
            return Ok(all);
        }
        let Some(by) = store.actors()?.automation else {
            return Ok(all);
        };
        for (product, wanted) in wanted {
            let asker = self.asker(store, by, product)?;
            let why = loop {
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
                let (told, why) = asker.ask_all(wanted.clone());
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
                let (code, told) = unread.about_records();
                let message = format!(
                    "{told}。挙げられた記録は、{} に確かめた公開範囲で使った",
                    rfc3339(at)
                );
                self.warn(json!({"code": code, "message": message}));
            }
        }
        Ok(all)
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
        let Some(held) = self.store.held(self.product)? else {
            return Ok(match fresh {
                true => Caught::At(self.changes(None, 1)?.position, false),
                false => Caught::Nothing,
            });
        };
        let Some(from) = held.position else {
            return Err(self.restart(None)?);
        };
        let (to, named, erased) = match self.pages(from) {
            Err(Unread::Resync) => return Err(self.restart(Some(from))?),
            pages => pages?,
        };
        let asking = match named.is_empty() && !held.due {
            true => Vec::new(),
            false => self.store.asking(self.product, &named)?,
        };
        if asking.is_empty() && to == from {
            return Ok(Caught::At(to, false));
        }

        let wanted = asking.iter().flat_map(|own| own.all());
        let (told, mut failed) = self.ask_all(wanted.map(|own| (own, false)));
        let mut sure = true;
        if !told.is_empty() {
            match self.changes(Some(to), 1) {
                Ok(_) => {}
                Err(Unread::Resync) => return Err(self.restart(Some(from))?),
                Err(why) => (sure, failed) = (false, Some(why)),
            }
        }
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
            asked: asked.collect(),
            erased: erased.into_iter().collect(),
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
        let left = own.asked.iter().any(|own| own.told.is_empty() || !own.sure);
        Ok(failed.map_or(Caught::At(at, left), Caught::Failed))
    }

    /// 今の位置から始め直し、もう一巡する
    fn restart(&self, from: Option<Position>) -> Result<Halt, Halt> {
        let to = self.changes(None, 1)?.position;
        match self.within(|store| store.restart(self.product, from, to)) {
            Ok(_) => Ok(Halt::Again),
            Err(error) => {
                unsaved(error, false)?;
                Ok(Halt::Unread(Unread::Unreachable))
            }
        }
    }

    /// `work` の間に過ぎた時間も、待つ残りから引く
    fn within<T>(&self, work: impl FnOnce(&Store) -> T) -> T {
        let store = self.store.within(self.peer.left());
        self.peer.spend(|| work(&store))
    }

    /// `from` の後の変化を、続きがなくなるまで読む。読んだ所、変わった記録、本文を消した記録と版
    fn pages(&self, from: Position) -> Result<(Position, BTreeSet<Obj>, BTreeSet<Used>), Unread> {
        let (mut to, mut named, mut erased) = (from, BTreeSet::new(), BTreeSet::new());
        loop {
            let page = self.changes(Some(to), 200)?;
            if page.more && page.position == to {
                // 進まない続きを、いつまでも読まない
                return Err(Unread::Unreachable);
            }
            named.extend(page.changed);
            erased.extend(page.erased);
            to = page.position;
            if !page.more {
                return Ok((to, named, erased));
            }
        }
    }

    fn changes(&self, after: Option<Position>, limit: usize) -> Result<Page, Unread> {
        let (after, limit) = (after.map(|own| own.to_string()), limit.to_string());
        let mut args = vec!["changes"];
        if let Some(own) = &after {
            args.extend(["--after", own, "--limit", &limit]);
        }
        let named = wmh_actor(self.by);
        args.extend(["--as", &named, "--for", "index"]);
        page(&self.peer.ask(&args)?)
    }

    /// 残りの時間で、尋ねられるだけ尋ねる。後の確かめに要る時間は残す。使えなかった答えは入れず、止めた訳を返す。`wanted` の真は、原本の
    /// 文も要るもの
    fn ask_all(
        &self,
        wanted: impl IntoIterator<Item = (Used, bool)>,
    ) -> (BTreeMap<Used, Told>, Option<Unread>) {
        let wanted = wanted.into_iter();
        let (whole, plain): (Vec<_>, Vec<_>) =
            wanted.partition(|(used, text)| *text || needs_whole(used));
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
        (all, None)
    }

    /// 50件までを尋ねる。`show` は、大きさの上限で切れるので、続きも尋ねる
    fn ask_some(&self, operation: &str, wanted: &[Used]) -> Result<BTreeMap<Used, Told>, Unread> {
        let (named, mut all) = (wmh_actor(self.by), BTreeMap::new());
        let mut left: Vec<Used> = wanted.to_vec();
        while !left.is_empty() {
            let refs: Vec<String> = left.iter().map(ToString::to_string).collect();
            let mut args = vec![operation, "--as", &named, "--for", "index"];
            args.extend(refs.iter().map(String::as_str));
            let own = answers(&self.peer.ask(&args)?, &left)?;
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
