//! 索引に入れるWMHの記録の読み直し（`docs/detail.md` の7章「WMHの報告と文書」）。索引の鍵を持っていれば索引に当て、持っていなければ、
//! 返してはいけないものだけを決める。
//!
//! 変化で挙がったものは、先に索引の待ちの表に足してから読む。読めなかったものは、待ちの表に残り、返さない。

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use kbp_rules::actors::Actors;
use kbp_rules::ids::Ulid;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::record::{Product, Used};
use kbp_rules::visibility::Reader;
use kbp_store::{Asked, Followed, Found, Index, Store, StoreError, View, WmhApplied, WmhHeld};
use serde_json::{Value, json};

use super::{Asker, Caught, Halt, MOST, unsaved};
use crate::call::Call;
use crate::peer::{Shown, Unread, entries, listed};
use crate::refusal::Refusal;
use crate::reply::warnings;
use crate::stamp::{NewIds, now, rfc3339};

/// どこまで読むか
#[derive(Clone, Copy)]
pub enum Reread {
    /// `sync`。真なら、全部を並べ直す
    All(bool),
    /// 答える前。変化で挙がった分だけ
    Changed,
}

/// 読み直した結果
#[derive(Default)]
pub struct Refreshed {
    pub done: WmhApplied,
    /// 索引の待ちの表のほかに、返してはいけないもの
    pub hidden: BTreeSet<Obj>,
    /// どれも返してはいけない
    pub all_hidden: bool,
    pub unread: Option<Unread>,
}

impl Call {
    /// 答える前の読み直し。WMHにつないでいなければ `None`。まだ一度も読んでいなければ、呼ばない
    pub fn freshen_index(
        &self,
        store: &Store,
        actors: &Actors,
    ) -> Result<Option<Refreshed>, Refusal> {
        let Some(by) = actors.automation else {
            return Ok(None);
        };
        let hidden = || Refreshed {
            all_hidden: true,
            ..Refreshed::default()
        };
        let held = match store
            .documents()
            .and_then(|own| own.map(|own| own.wmh()).transpose())
        {
            Err(StoreError::Index(_)) => return Ok(Some(hidden())),
            own => own?.unwrap_or_default(),
        };
        if held.state.is_none_or(|own| own.reload) {
            return Ok(Some(Refreshed::default()));
        }
        let index = match store.index() {
            Err(StoreError::Busy | StoreError::Index(_)) => None,
            own => own?,
        };
        let mut index = index;
        match self.reread_index(store, index.as_mut(), by, Reread::Changed) {
            // 索引に書けなければ、どれも返さない
            Err(own) if own.code == "unavailable" => Ok(Some(hidden())),
            own => own.map(Some),
        }
    }

    /// 索引のWMHの記録を読み直す。索引の鍵を取れなかったときは、`index` は `None`。人と `index` に返すときも、値の変化を読む。
    /// 新しい文を、古い値と組で返さないため
    pub fn reread_index(
        &self,
        store: &Store,
        mut index: Option<&mut Index>,
        by: Ulid,
        how: Reread,
    ) -> Result<Refreshed, Refusal> {
        let asker = self.asker(store, by, Product::Wmh)?;
        if !self.caught.borrow().contains_key(&Product::Wmh) {
            let caught = asker.catch_up(false)?;
            if !matches!(caught, Caught::Nothing) {
                self.caught.borrow_mut().insert(Product::Wmh, caught);
            }
        }
        let mut done = Refreshed::default();
        let halted = match &mut index {
            Some(index) => asker.apply(index, how, &mut done),
            None => asker.unapplied(&mut done),
        };
        match halted {
            Ok(()) | Err(Halt::Again) => {}
            Err(Halt::Unread(why)) => {
                done.unread = Some(why);
                if let Some(index) = &mut index {
                    index.wmh_unread(now(), &why.about_records(Product::Wmh).1)?;
                }
            }
            Err(Halt::Refused(own)) => return Err(own),
        }
        Ok(done)
    }
}

/// `named` のうち、索引の記録か、題を借りている作業が挙がったもの
fn records(held: &WmhHeld, named: &BTreeSet<Obj>) -> BTreeSet<Obj> {
    let records = named.iter().copied();
    let mut all: BTreeSet<Obj> = records
        .filter(|own| matches!(own.kind(), Kind::WmhReport | Kind::WmhDoc))
        .collect();
    all.extend(held.records_of(named));
    all
}

impl Asker<'_> {
    fn apply(&self, index: &mut Index, how: Reread, done: &mut Refreshed) -> Result<(), Halt> {
        let held = index.wmh()?;
        let read = held.state.as_ref().filter(|own| !own.reload);
        match (how, read) {
            (Reread::All(rebuild), _) if rebuild || read.is_none() => self.relist(index, done)?,
            (_, None) => return Ok(()),
            (_, Some(state)) => match self.pages(state.position, false) {
                Err(Halt::Unread(Unread::Resync)) => {
                    index.wmh_reset()?;
                    match how {
                        Reread::All(_) => self.relist(index, done)?,
                        Reread::Changed => return Ok(()),
                    }
                }
                pages => {
                    let (to, named, _) = pages?;
                    let mut named = records(&held, &named);
                    // KBPを控えから戻して、値のなくなったものも、読み直す
                    let all = held.records.iter().map(|own| own.obj).collect();
                    named.extend(self.store.unvalued(&all)?);
                    index.wmh_note(to, now(), &named)?;
                }
            },
        }
        let due = index.wmh()?.due.into_iter();
        let due = due.filter(|own| matches!(how, Reread::All(_)) || !own.1);
        let due: Vec<Obj> = due.map(|own| own.0).collect();
        let mut slowest = Duration::ZERO;
        for some in due.chunks(MOST) {
            let start = Instant::now();
            if self.peer.left() < slowest * 2 || !self.read(index, some, done)? {
                break;
            }
            slowest = slowest.max(start.elapsed());
        }
        Ok(())
    }

    /// 今の位置を控えてから、入れるものを全部並べる
    fn relist(&self, index: &mut Index, done: &mut Refreshed) -> Result<(), Halt> {
        let to = self.changes(None, 1)?.position;
        let mut all = BTreeSet::new();
        for (kind, state) in [("report", "accepted,recorded"), ("doc", "current")] {
            let mut after: Option<String> = None;
            loop {
                let mut more = vec!["--state", state, "--limit", "200"];
                if let Some(own) = &after {
                    more.extend(["--after", own]);
                }
                let (found, next) = listed(&self.ask(&["list", kind], &more)?)?;
                all.extend(found);
                if next.is_none() || next == after {
                    break;
                }
                after = next;
            }
        }
        done.done.removed.extend(index.wmh_reload(to, now(), &all)?);
        Ok(())
    }

    /// 索引の鍵がないときは、挙がったものを返さないことだけを決める
    fn unapplied(&self, done: &mut Refreshed) -> Result<(), Halt> {
        let held = self.store.documents()?.map(|own| own.wmh()).transpose()?;
        let held = held.unwrap_or_default();
        let Some(state) = held.state.as_ref().filter(|own| !own.reload) else {
            return Ok(());
        };
        match self.pages(state.position, false) {
            Err(Halt::Unread(Unread::Resync)) => done.all_hidden = true,
            pages => done.hidden = records(&held, &pages?.1),
        }
        Ok(())
    }

    /// 一まとまりを読み、値を原本に書いてから、索引に入れる。値を書けなければ偽
    fn read(&self, index: &mut Index, some: &[Obj], done: &mut Refreshed) -> Result<bool, Halt> {
        let named: BTreeSet<Obj> = some.iter().copied().collect();
        loop {
            let from = match self.catch_up(true)? {
                Caught::At(at, _) => at,
                Caught::Failed(why) => return Err(why.into()),
                Caught::Nothing => return Ok(false),
            };
            // 読んだ回数は、尋ねる前に控える
            let mut asking = self.store.asking(self.product, &named, self.but)?;
            let shown = self.shown(some)?;
            match self.changes(Some(from), 1) {
                Ok(_) => {}
                Err(Unread::Resync) => continue,
                Err(why) => return Err(why.into()),
            }
            let mut own = Followed {
                product: self.product,
                from,
                to: from,
                began: now(),
                named: BTreeSet::new(),
                asked: Vec::new(),
                erased: Vec::new(),
                quoted: BTreeMap::new(),
                begun: Vec::new(),
            };
            let (mut files, mut gone) = (Vec::new(), Vec::new());
            for (used, told) in shown {
                let Some((told, file)) = told else {
                    continue;
                };
                match asking.iter().position(|own| own.obj == used.obj) {
                    Some(at) => {
                        let held = asking.swap_remove(at);
                        // 使った版の様子は、ここでは確かめないので、厳しくなる向きだけを取り込み、尋ね直すものに残す
                        own.asked.push(Asked {
                            sure: !held.is_used(),
                            told: vec![(used, told)],
                            own: held,
                        });
                    }
                    None => {
                        let value = told.value.filter(|_| file.is_some());
                        own.begun.extend(value.map(|value| (used.obj, value)));
                    }
                }
                match file {
                    Some(file) => files.push(file),
                    None => gone.push(used.obj),
                }
            }
            if !(own.asked.is_empty() && own.begun.is_empty()) {
                let at = now();
                let op = NewIds::new(at)?.next();
                match self.within(|store| store.follow(op, at, &own)) {
                    Ok(None) => continue,
                    Ok(Some(told)) => {
                        let told = warnings(&told).into_iter();
                        told.for_each(|own| self.call.warn(own));
                    }
                    Err(error) => {
                        unsaved(error, false)?;
                        return Ok(false);
                    }
                }
            }
            let applied = index.wmh_apply(&files, &gone)?;
            done.done.added += applied.added;
            done.done.changed += applied.changed;
            done.done.removed.extend(applied.removed);
            return Ok(true);
        }
    }

    /// 版を付けずに `show` する。大きさの上限で切れるので、続きも尋ねる
    fn shown(&self, some: &[Obj]) -> Result<Vec<Shown>, Unread> {
        let mut all = Vec::new();
        let used = |obj: &Obj| Used {
            obj: *obj,
            version: None,
        };
        let mut left: Vec<Used> = some.iter().map(used).collect();
        while !left.is_empty() {
            let refs: Vec<String> = left.iter().map(ToString::to_string).collect();
            let refs: Vec<&str> = refs.iter().map(String::as_str).collect();
            let own = entries(&self.ask(&["show"], &refs)?, &left)?;
            let before = left.len();
            left.retain(|used| !own.iter().any(|own| own.0 == *used));
            if left.len() == before {
                return Err(Unread::Unreachable);
            }
            all.extend(own);
        }
        Ok(all)
    }
}

/// 索引のWMHの記録について、答えに添える知らせ。送れる記録が一つもないAIと `index` には、知らせない（KBP-11）。まだ一度も読んで
/// いないことは、記録によらないので、いつも知らせる
pub fn unfinished(
    view: &View,
    reader: &Reader,
    held: &WmhHeld,
    done: &Refreshed,
) -> Result<Vec<Value>, StoreError> {
    let stale =
        |message: &str| json!({"code": "index_stale", "message": message, "next": ["sync"]});
    let Some(state) = &held.state else {
        return Ok(vec![stale(
            "WMHの報告と文書は、まだ読んでいないので、探せていない。sync で読める",
        )]);
    };
    let mut own = Vec::new();
    if let Some(why) = done.unread {
        let (code, told) = why.about_records(Product::Wmh);
        let at = rfc3339(state.read_at);
        let message = format!("{told}。WMHの報告と文書は、{at} に確かめた文と値で答えた");
        own.push(json!({"code": code, "message": message}));
    }
    let mut waiting = state.reload || done.all_hidden;
    for obj in held.due.keys().chain(&done.hidden) {
        // 送れないと分かっているものは、待っていることも知らせない
        waiting |= !matches!(view.record(*obj)?, Found::Withheld);
    }
    if view.has_pending()? {
        for record in &held.records {
            waiting |= matches!(view.record(record.obj)?, Found::Pending);
        }
    }
    if waiting {
        own.push(stale(
            "WMHの報告と文書に、読み直し終えていないものがあり、それは返していない。sync で読める",
        ));
    }
    if own.is_empty() || *reader == Reader::Human {
        return Ok(own);
    }
    let records = held.records.iter().map(|own| own.obj);
    for obj in records.chain(held.due.keys().copied()) {
        if matches!(view.record(obj)?, Found::Shown(_) | Found::Pending) {
            return Ok(own);
        }
    }
    Ok(Vec::new())
}
