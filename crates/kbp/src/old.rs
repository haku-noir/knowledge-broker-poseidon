//! 旧い参照を、今の参照に直す（`docs/detail.md` の7章「旧い参照」）。対応表は、台帳の写しの `old` と、索引の印と、索引の報告の
//! 旧いID。

use std::collections::BTreeMap;

use kbp_rules::archive::Held;
use kbp_rules::collection::{Class, Collection};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::refs::{Ref, encoded};
use kbp_rules::visibility::{Ai, Reader};
use kbp_store::{Copied, Documents, Found, Indexed, OldRef, Sourced, Store, StoreError, nfc};

use crate::refusal::Refusal;
use crate::value_file::{ValueFile, limited};

pub enum Old {
    Found(Box<Mapped>),
    /// 写しに当たらず、報告が一つ当たる。今の参照と値
    Report(Ref, Ai),
    /// 写しにない。訳を添える
    Missing(&'static str),
    Withheld,
    /// 二つ以上に当たる。当たった今の参照と値のうち、`note` と `refs` に並べられるもの
    Ambiguous(Vec<(String, Ai)>),
    /// 写しをまだ読んでいないので、引けない
    Unread,
}

/// 当たった写し
pub struct Mapped {
    /// `kbp:source/<ID>@1`
    pub name: String,
    /// 今開ける参照
    pub to: Ref,
    pub found: Sourced,
    /// 最後の記録の日時
    pub at: Time,
    /// 実行のIDなら、その報告の候補。初めに読めたものを、写しより先に返す
    pub reports: Vec<Ref>,
    /// 番号が発言でなく、近くの発言を返すときの文
    pub passed: Option<String>,
}

pub const UNREAD: &str = "写しをまだ読んでいないので、引けない。sync の後で引き直す";
const NOT_COPIED: &str = "写しにない";

/// `old` の終わりの部分
fn tail(old: &str) -> &str {
    old.rsplit(['/', ':']).next().unwrap_or_default()
}

fn current(id: Ulid) -> String {
    format!("kbp:source/{id}@1")
}

/// `seq=<番号>..<番号>` か `seq=<番号>`
fn numbers(spot: &str) -> Option<(u64, u64)> {
    let own = spot.strip_prefix("seq=")?;
    let (from, to) = own.split_once("..").unwrap_or((own, own));
    let number = |own: &str| {
        let plain = own.bytes().all(|own| own.is_ascii_digit());
        plain.then(|| own.parse::<u64>().ok()).flatten()
    };
    number(from).zip(number(to)).filter(|(from, to)| from <= to)
}

/// 当たった写しと、当たった印。印がなければ、写しの全体
type Hit<'a> = (&'a Held, Option<OldRef>);

/// 対応表。いくつ引いても、一度だけ読む
pub struct Table<'a> {
    store: &'a Store,
    reader: &'a Reader,
    held: Vec<Held>,
    index: Option<Documents>,
    indexed: BTreeMap<Ulid, Copied>,
    collections: Vec<Collection>,
    states: BTreeMap<Ulid, Indexed>,
}

impl<'a> Table<'a> {
    pub fn load(store: &'a Store, reader: &'a Reader) -> Result<Self, StoreError> {
        let held = store.view(reader, |view| view.copies())?;
        // 索引を読めなければ、まだ読んでいないものとする
        let index = match store.documents() {
            Err(StoreError::Index(_)) => None,
            own => own?,
        };
        let indexed = index.as_ref().map(Documents::copies).transpose()?;
        let states = index.as_ref().map(Documents::states).transpose()?;
        Ok(Self {
            store,
            reader,
            held,
            indexed: indexed.unwrap_or_default(),
            states: states.unwrap_or_default(),
            index,
            collections: store.collections()?,
        })
    }

    /// 索引に入っている写し
    pub fn copied(&self, id: Ulid) -> Option<&Copied> {
        self.indexed.get(&id)
    }

    /// 旧いID `key` の報告のうち、読む相手に送れるものの、参照と値。同じ中身は、凍結していない方の一つにする。
    /// 二つ目は、送れないものも含めて、当たるものがあるか
    fn reports(&self, key: &str) -> Result<(Vec<(String, Ai)>, bool), StoreError> {
        let Some(index) = &self.index else {
            return Ok((Vec::new(), false));
        };
        let (mut found, mut any) = (Vec::new(), false);
        for own in index.reports(key)? {
            let mut all = self.collections.iter();
            let of = all.find(|one| one.active && one.id == own.collection);
            // 凍結を外した後は、本線にないものは、ないものとする
            let Some(of) = of.filter(|of| of.frozen || own.tip.is_none()) else {
                continue;
            };
            if of.settings.indexed(&own.path, nfc) != Some(Class::Report) {
                continue;
            }
            any = true;
            let mainline = self.states.get(&of.id).and_then(|own| own.commit.as_ref());
            let commit = own.tip.as_ref().or(mainline.map(|own| &own.0));
            let value = of.settings.scope_of(&own.path, nfc).ai;
            if let Some(commit) = commit.filter(|_| value.readable_by(self.reader)) {
                let (repo, path) = (of.repo.as_str(), encoded(&own.path));
                let name = format!("git:{repo}@{commit}:{path}");
                found.push((own.blob, of.frozen, name, value));
            }
        }
        found.sort_by(|one, other| (&one.0, one.1, &one.2).cmp(&(&other.0, other.1, &other.2)));
        found.dedup_by(|one, first| one.0 == first.0);
        let mut found: Vec<_> = found.into_iter().map(|own| (own.2, own.3)).collect();
        found.sort_by(|one, other| one.0.cmp(&other.0));
        Ok((found, any))
    }

    /// `given` は、旧い参照
    pub fn find(&self, given: &Ref) -> Result<Old, StoreError> {
        let Self {
            store,
            reader,
            held,
            index,
            indexed,
            ..
        } = self;
        let text = given.to_string();
        let (body, spot) = text.split_once('#').map_or((&*text, None), |own| {
            let (body, spot) = own;
            (body, Some(spot))
        });
        let read = |own: &Held| {
            let found = indexed.get(&own.id);
            found.filter(|found| found.sha256 == own.listed.sha256)
        };
        let sent = |own: &Held| own.value.ai.readable_by(reader);
        let bare = !body.contains(':');
        let talk = body.starts_with("ad:thread/");
        let mut hits: Vec<Hit> = Vec::new();
        let mut unread = false;
        if talk {
            let all = held.iter().filter(|own| own.listed.old == body);
            hits.extend(all.map(|own| (own, None)));
        } else if bare || body.starts_with("wp:") {
            let whole = held.iter().filter(|own| match bare {
                true => tail(&own.listed.old) == body,
                false => own.listed.old == body,
            });
            hits.extend(whole.map(|own| (own, None)));
            let work = held.iter().filter(|own| own.listed.archive == "wp-goal");
            let work: BTreeMap<Ulid, &Held> = work.map(|own| (own.id, own)).collect();
            unread = work.values().any(|own| sent(own) && read(own).is_none());
            let marks = index.as_ref().map(|own| own.old_refs(tail(body)));
            for mark in marks.transpose()?.unwrap_or_default() {
                let Some(own) = work.get(&mark.source).filter(|own| read(own).is_some()) else {
                    continue;
                };
                if !hits.iter().any(|hit| hit.0.id == own.id) {
                    hits.push((own, Some(mark)));
                }
            }
        }
        let key = tail(body);
        let run = key.starts_with("x-");
        let reported = (bare || body.starts_with("wp:")) && (run || key.starts_with("w-"));
        let (mut reports, more) = match reported {
            true => self.reports(key)?,
            false => (Vec::new(), false),
        };
        let any = !hits.is_empty() || more;
        hits.retain(|own| sent(own.0));
        if hits.len() > 1 {
            let mut all: Vec<_> = hits
                .iter()
                .map(|own| (current(own.0.id), own.0.value.ai.clone()))
                .collect();
            all.sort_by(|one, other| one.0.cmp(&other.0));
            return Ok(Old::Ambiguous(listable(store, reader, all)?));
        }
        let Some((own, mark)) = hits.pop() else {
            if reports.len() > 1 {
                return Ok(Old::Ambiguous(listable(store, reader, reports)?));
            }
            if let Some((to, ai)) = reports.pop() {
                return Ok(match (spot, Ref::parse(&to)) {
                    (Some(_), _) => Old::Missing("箇所の書き方が違う"),
                    (None, Some(to)) => Old::Report(to, ai),
                    (None, None) => Old::Missing(NOT_COPIED),
                });
            }
            return Ok(match () {
                () if unread => Old::Unread,
                // 短いIDを並べて試し、送れないものがあるかを言い当てられないようにする
                () if any && !bare => Old::Withheld,
                () if talk => Old::Missing("この会話は、写しに入れていない"),
                () => Old::Missing(NOT_COPIED),
            });
        };
        let (Some(index), Some(copied)) = (index.as_ref(), read(own)) else {
            return Ok(Old::Unread);
        };
        let found = store.view(reader, |view| view.source(own.id, None))?;
        let Found::Shown(found) = found else {
            return Ok(Old::Missing(NOT_COPIED));
        };
        let marked = mark.as_ref().is_some_and(|own| own.report.is_some());
        let found = mapped(index, copied, own, found, mark, spot)?;
        let Old::Found(mut found) = found else {
            return Ok(found);
        };
        if run && spot.is_none() {
            // 印の報告がなければ、二つ以上の報告からは選べない
            if !marked && reports.len() > 1 {
                return Ok(Old::Ambiguous(listable(store, reader, reports)?));
            }
            if reports.len() == 1 {
                let more = reports.iter().filter_map(|own| Ref::parse(&own.0));
                found.reports.extend(more);
            }
        }
        Ok(Old::Found(found))
    }
}

fn mapped(
    index: &Documents,
    copied: &Copied,
    own: &Held,
    found: Sourced,
    mark: Option<OldRef>,
    spot: Option<&str>,
) -> Result<Old, StoreError> {
    let name = current(own.id);
    let (mut chosen, mut passed, mut report) = (None, None, None);
    match spot {
        Some(spot) if own.listed.archive == "ad-thread" => {
            let Some((from, to)) = numbers(spot) else {
                return Ok(Old::Missing("箇所は #seq=<番号>..<番号> で書く"));
            };
            let marks = index.marks(copied)?;
            let number = |own: &OldRef| own.key.parse::<u64>().unwrap_or_default();
            let mut inside = marks
                .iter()
                .filter(|own| (from..=to).contains(&number(own)));
            chosen = inside.next().map(|first| {
                let last = inside.next_back().unwrap_or(first);
                (first.lines.0, last.lines.1)
            });
            if chosen.is_none() {
                let before = marks.iter().rfind(|own| number(own) < from);
                let side = if before.is_some() { "前" } else { "後" };
                chosen = before.or(marks.first()).map(|own| own.lines);
                let asked = match from == to {
                    true => from.to_string(),
                    false => format!("{from}..{to}"),
                };
                passed = Some(format!(
                    "{asked} は発言ではなく、写しにない。{side}の発言を返した"
                ));
            }
        }
        Some(_) => return Ok(Old::Missing("箇所の書き方が違う")),
        None => {
            if let Some(mark) = mark {
                chosen = Some(mark.lines);
                let run = mark.key.starts_with("x-");
                let given = mark.report.filter(|_| run).and_then(|own| Ref::parse(&own));
                report = given.filter(|own| matches!(own, Ref::Git { path: Some(_), .. }));
            }
        }
    }
    let to = match chosen {
        None => name.clone(),
        // 記録を含む節の全体にする
        Some((from, to)) => {
            let parts = index.copy_parts(copied)?;
            let near = parts.iter().map(|own| own.lines);
            let near = near.filter(|own| own.1 >= from && own.0 <= to);
            let (from, to) = near.fold((from, to), |all, own| (all.0.min(own.0), all.1.max(own.1)));
            format!("{name}#line={from}-{to}")
        }
    };
    let Some(to) = Ref::parse(&to) else {
        return Err(StoreError::Internal("参照の形".into()));
    };
    Ok(Old::Found(Box::new(Mapped {
        name,
        to,
        found,
        at: copied.last_at,
        reports: report.into_iter().collect(),
        passed,
    })))
}

/// 値のない所に並べられるものだけを残す
fn listable(
    store: &Store,
    reader: &Reader,
    all: Vec<(String, Ai)>,
) -> Result<Vec<(String, Ai)>, StoreError> {
    store.view(reader, |view| {
        let mut shown = Vec::new();
        for own in all {
            if Ref::parse(&own.0).map_or(Ok(false), |to| view.shows_bare(&to))? {
                shown.push(own);
            }
        }
        Ok(shown)
    })
}

/// 旧い参照は、根拠、`basis`、`[Quote]` に使えない。写しにあるものは、直して書くように、今の参照を示す。写しにないものは、
/// 値を確かめられない参照として、後で断る。写しに当たるものがなければ `None`
pub fn current_of<'a>(
    store: &Store,
    reader: &Reader,
    refs: impl Iterator<Item = &'a Ref>,
) -> Result<Option<Vec<String>>, Refusal> {
    let mut old = refs.filter(|own| own.is_old()).peekable();
    if old.peek().is_none() {
        return Ok(None);
    }
    let table = Table::load(store, reader)?;
    let (mut hit, mut found, mut all) = (false, Vec::new(), BTreeMap::new());
    for own in old {
        match table.find(own)? {
            Old::Found(own) => found.push((own.to.to_string(), own.found.value.ai.clone())),
            Old::Report(to, ai) => found.push((to.to_string(), ai)),
            Old::Ambiguous(own) => all.extend(own),
            _ => continue,
        }
        hit = true;
    }
    all.extend(listable(store, reader, found)?);
    // 対応も中身なので、返す前に値を知らせる
    let told = all.iter().map(|(name, ai)| (&**name, ai));
    if !ValueFile::read(reader).tell(told, &mut Vec::new()) {
        all.retain(|_, ai| !limited(ai));
    }
    Ok(hit.then(|| all.into_keys().collect()))
}

pub const UNUSABLE: &str = "旧い参照は、根拠、basis、[Quote] に使えない。今の参照に直して書く";

/// [`current_of`] に当たるものがあれば、断る
pub fn refuse<'a>(
    store: &Store,
    reader: &Reader,
    refs: impl Iterator<Item = &'a Ref>,
) -> Result<(), Refusal> {
    match current_of(store, reader, refs)? {
        None => Ok(()),
        Some(refs) => Err(Refusal {
            refs,
            next: vec!["resolve".into()],
            ..Refusal::invalid(UNUSABLE)
        }),
    }
}
