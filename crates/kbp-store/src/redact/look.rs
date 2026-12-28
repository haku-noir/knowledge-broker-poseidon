//! 消す所を、今のDBと控えから探す。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::change::Field;
use kbp_rules::collection::told_apart;
use kbp_rules::ids::Ulid;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::redact::{ERASED, Words, is_marked, whole};
use kbp_rules::refs::Ref;
use rusqlite::Connection;
use serde_json::Value;

use super::clean::{ERASING, tasks};
use super::copies::{Found, Ledger};
use super::original::quoted;
use super::{Loose, Redacted, Task, What, owners, source};
use crate::after::Line;
use crate::backup::{backup_files, problems};
use crate::change::{broken, gather, id};
use crate::erasures::Place;
use crate::error::is_damage;
use crate::visible::current;
use crate::{ChangeError, Store, StoreError, scopes};

/// `texts` の1行
#[derive(Clone)]
struct Row {
    id: Ulid,
    obj: Obj,
    field: Field,
    body: String,
    erasures: i64,
    /// 書いた操作の発端と日時
    source: Option<String>,
    at: i64,
}

/// 消す文章の1件
pub(super) struct Hit {
    pub(super) id: Ulid,
    pub(super) obj: Obj,
    /// 別の値を持つ文章なら、それを持つ対象
    pub(super) of: Vec<Obj>,
    /// 一覧で示すためだけの対象（[`near`]）
    near: Vec<Obj>,
    pub(super) field: Field,
    pub(super) old: String,
    /// 消した後の本文と、何回目の消去になるか
    pub(super) body: String,
    pub(super) erasures: i64,
    pub(super) count: u64,
    /// 今のDBにあるか。なければ、控えの中だけにある
    pub(super) live: bool,
    /// 直せる控えに残っているか
    pub(super) fixable: bool,
    source: Option<(String, i64)>,
    /// 抜粋なら、参照先
    quoted: Vec<String>,
}

/// 今の内容と控えを調べた結果
#[derive(Default)]
pub(super) struct Looked {
    pub(super) hits: Vec<Hit>,
    /// 今の回数より前のままの控えがある文章。後から置かれた控えなど
    pub(super) stale: Vec<Task>,
    pub(super) copies: Found,
    /// 書き換える控えの数
    backups: u64,
    elsewhere: bool,
}

/// 調べる間の、文章の一番新しい形。今のDBにあればその内容、なければ、最も多く消した控えのもの
struct Latest {
    row: Row,
    live: bool,
    /// 今のDBより多く消した控えがあれば、最も多いもの。今のDBは、古い写しに替わっている
    newer: Option<Row>,
    /// 控えと記録も含めた、消した回数の最も大きいもの
    most: i64,
    /// 記録にある、ほかの操作の回数の、最も大きいもの
    noted: i64,
    /// 消すものが残っている控えの、最も大きい回数と、当たった数
    other: Option<(i64, u64)>,
    of: Vec<Obj>,
    near: Vec<Obj>,
    quoted: Vec<String>,
    fixable: bool,
}

impl Latest {
    fn base(&self) -> &Row {
        self.newer.as_ref().unwrap_or(&self.row)
    }

    /// 消した後の本文。`new` は、最も多く消した本文から消したものと、当たった数。前に消した所を戻さないため、今のDBの
    /// 方が少なければ、控えの本文から作る。その回数の本文がどこにもなければ、どこを消したか分からないので、全体を消す
    fn erased(&self, new: (String, u64)) -> String {
        match new.1 {
            _ if self.noted > self.base().erasures => whole(&self.base().body),
            0 => self.base().body.clone(),
            _ => new.0,
        }
    }
}

impl Looked {
    pub(super) fn is_empty(&self) -> bool {
        self.hits.is_empty() && self.copies.is_empty()
    }

    pub(super) fn result(&self) -> Redacted {
        let mut found: BTreeMap<_, u64> = BTreeMap::new();
        let (mut sources, mut quoted) = (BTreeSet::new(), BTreeSet::new());
        // 写しの題と要点は、ファイルから作るものなので、ファイルの方だけを数える
        for own in self.hits.iter().filter(|own| own.count > 0) {
            let key = (own.obj, own.of.clone(), own.near.clone(), own.field);
            *found.entry(key).or_default() += own.count;
            sources.extend(own.source.clone());
            quoted.extend(own.quoted.iter().cloned());
        }
        let found = found
            .into_iter()
            .map(|((obj, of, near, field), count)| Place {
                obj,
                of,
                near,
                field,
                count,
                line: None,
                name: None,
            });
        let mut found: Vec<Place> = found.collect();
        let mut loose = Vec::new();
        for own in &self.copies.hits {
            let (line, count) = (own.spot.line, own.spot.count);
            match own.of {
                Some(obj) => found.push(Place {
                    obj,
                    of: Vec::new(),
                    near: Vec::new(),
                    field: Field::Body,
                    count,
                    line: Some(line),
                    name: None,
                }),
                None => loose.push(Loose {
                    old: own.old.clone(),
                    line,
                    count,
                }),
            }
        }
        Redacted {
            found,
            loose,
            backups: self.backups,
            elsewhere: self.elsewhere,
            sources: sources.into_iter().collect(),
            quoted: quoted.into_iter().collect(),
            ..Redacted::default()
        }
    }
}

fn rows(conn: &Connection) -> Result<Vec<Row>, StoreError> {
    let sql = "SELECT id, obj, field, body, erasures, source, at
               FROM texts JOIN operations USING (op_id) ORDER BY id";
    gather(conn, sql, [], |row| {
        let (obj, field): (String, String) = (row.get(1)?, row.get(2)?);
        Ok(Row {
            id: id(row, 0)?,
            obj: Obj::parse(&obj).ok_or_else(broken)?,
            field: Field::from_name(&field).ok_or_else(broken)?,
            body: row.get(3)?,
            erasures: row.get(4)?,
            source: row.get(5)?,
            at: row.get(6)?,
        })
    })
}

impl Store {
    /// 今のDBと、控えの中を探す。中を見られない控えがあれば断る。そこにだけある文章は、文字列を残さないので、
    /// 後からは分からない
    pub(super) fn look(
        &self,
        conn: &Connection,
        what: &What,
        lines: &[Line],
        op: Ulid,
    ) -> Result<Looked, ChangeError> {
        let all = rows(conn)?;
        let chosen = match what {
            What::Words { .. } => BTreeSet::new(),
            What::Target(own, _) => chosen(conn, *own, &all)?,
        };
        let erase = |row: &Row| match what {
            What::Words { words, .. } if words.is_in(&row.body) => words.erase(&row.body),
            What::Target(..) if chosen.contains(&row.id) => {
                let body = whole(&row.body);
                let changed = u64::from(body != row.body);
                (body, changed)
            }
            _ => (String::new(), 0),
        };
        let mut latest = BTreeMap::new();
        let new = |row: Row, live| Latest {
            most: row.erasures,
            row,
            live,
            newer: None,
            noted: 0,
            other: None,
            of: Vec::new(),
            near: Vec::new(),
            quoted: Vec::new(),
            fixable: false,
        };
        for row in all {
            latest.insert(row.id, new(row, true));
        }
        let mut ledger = Ledger::default();
        ledger.add(conn, true)?;
        // 控えごとの、文章と、消した回数
        let mut seen: Vec<BTreeMap<Ulid, i64>> = Vec::new();
        for path in backup_files(&self.backups, "")? {
            let read = self.open_backup(&path).and_then(|(conn, own)| {
                let rows = rows(&conn)?;
                Ok((conn, own, rows))
            });
            let (conn, own, all) = match read {
                Ok(own) => own,
                Err(error) if is_damage(&error) => continue,
                Err(_) => return Err(StoreError::Busy.into()),
            };
            let mut whole = None;
            ledger.add(&conn, false)?;
            seen.push(all.iter().map(|own| (own.id, own.erasures)).collect());
            for row in all {
                let (id, erasures, left) = (row.id, row.erasures, erase(&row).1);
                let known = latest.entry(id).or_insert_with(|| new(row.clone(), false));
                known.most = known.most.max(erasures);
                if known.base().erasures < erasures {
                    match known.live {
                        true => known.newer = Some(row),
                        false => known.row = row,
                    }
                }
                if left == 0 {
                    continue;
                }
                known.other = known.other.max(Some((erasures, left)));
                if !known.live {
                    known.of = owners(&conn, id)?;
                    known.near = near(&conn, known.row.obj)?;
                    known.quoted = quoted(&conn, &id.to_string())?;
                    let good = || Ok::<_, StoreError>(problems(&conn, &own)?.is_empty());
                    let whole = match whole {
                        Some(own) => own,
                        None => *whole.insert(good()?),
                    };
                    known.fixable |= whole;
                }
            }
        }
        // まだ直していない控えだけにある文章は、直した後の形で見る
        for task in tasks(conn, ERASING)? {
            if let Some(own) = latest.get_mut(&task.text)
                && !own.live
                && own.row.erasures < task.erasures
            {
                own.row.body = task.body.unwrap_or_else(|| whole(&own.row.body));
                own.row.erasures = task.erasures;
                own.most = own.most.max(task.erasures);
            }
        }
        for line in lines {
            for (id, noted) in &line.redacted {
                if let Some(own) = latest.get_mut(id) {
                    own.most = own.most.max(noted.erasures.into());
                    // この操作の行は、確定の前に止まったもの。数えると、送り直しで全体が消える
                    if line.op != Some(op) {
                        own.noted = own.noted.max(noted.erasures.into());
                    }
                }
            }
        }

        let copies = self.look_at_copies(what, &ledger, lines, op)?;
        let mut looked = Looked {
            elsewhere: match what.words() {
                Some(words) => copies.elsewhere || elsewhere(conn, words)?,
                None => false,
            },
            copies,
            ..Looked::default()
        };
        for (id, own) in latest {
            if ledger.fixed.contains(&id) {
                looked.elsewhere |= what.words().is_some_and(|words| words.is_in(&own.row.body));
                continue;
            }
            let mut count = erase(&own.row).1;
            // 回数の少ない控えは、今の形に直すだけでよい。同じか多ければ、回数を増やさないと直せない
            let other = own.other.filter(|(at, _)| *at >= own.row.erasures);
            if let (0, Some((_, left))) = (count, other) {
                count = left;
            }
            let mut changed = count > 0;
            let mut body = own.erased(erase(own.base()));
            if let Some(new) = looked.copies.derived.get(&id) {
                (body, count) = (derived(new, &own.row.body), 0);
                changed = body != own.row.body;
            }
            if changed {
                let (of, near, quoted) = match own.live {
                    true => (
                        owners(conn, id)?,
                        near(conn, own.row.obj)?,
                        quoted(conn, &id.to_string())?,
                    ),
                    false => (own.of, own.near, own.quoted),
                };
                looked.hits.push(Hit {
                    id,
                    obj: own.row.obj,
                    of,
                    near,
                    field: own.row.field,
                    old: own.row.body,
                    body,
                    erasures: own.most + 1,
                    count,
                    live: own.live,
                    fixable: own.fixable,
                    quoted,
                    source: own.row.source.map(|source| (source, own.row.at)),
                });
                continue;
            }
            let behind =
                |all: &BTreeMap<_, i64>| all.get(&id).is_some_and(|at| *at < own.row.erasures);
            if seen.iter().any(behind) {
                looked.stale.push(Task {
                    text: id,
                    erasures: own.row.erasures,
                    body: Some(own.row.body),
                });
            }
        }
        let behind = |all: &BTreeMap<Ulid, i64>| {
            let less = |id: &Ulid, to: i64| all.get(id).is_some_and(|at| *at < to);
            looked.hits.iter().any(|own| less(&own.id, own.erasures))
                || looked.stale.iter().any(|own| less(&own.text, own.erasures))
        };
        let mut late = ledger.behind(&looked.copies);
        late.extend((0..seen.len()).filter(|at| behind(&seen[*at])));
        looked.backups = late.len() as u64;
        if let Some(words) = what.words() {
            tell_apart(conn, words, &mut looked.hits)?;
        }
        Ok(looked)
    }
}

/// 持ち主を変化に書かない文章 `own` を、一覧で示すための対象の、今の版。公開範囲を変えた理由なら、変えたもの。発端の中の文字なら、
/// その操作が返したもの。どちらでもないか、返したものがなければ空。ここにない対象は飛ばす。示せないだけで、消すことを断らない
fn near(conn: &Connection, own: Obj) -> Result<Vec<Obj>, StoreError> {
    let sql = match own.kind() {
        Kind::Text => "SELECT ifnull(root, key) FROM scope_changes WHERE reason = ?1",
        Kind::Operation => {
            "SELECT value ->> 'obj' FROM operations, json_each(reply, '$.items') WHERE op_id = ?1"
        }
        _ => return Ok(Vec::new()),
    };
    let all: Vec<Obj> = gather(conn, sql, [own.id().to_string()], |row| {
        Obj::parse(&row.get::<_, String>(0)?).ok_or_else(broken)
    })?;
    let public = [Kind::Knowledge, Kind::Proposal, Kind::Source, Kind::Entry];
    let all = all.iter().filter(|own| public.contains(&own.kind()));
    let mut here = BTreeSet::new();
    for own in all {
        if scopes::value(conn, *own)?.is_some() {
            // 値だけがあって、中身の行のないものには、今の版がない
            here.insert(current(conn, own.kind(), own.id())?.unwrap_or(*own));
        }
    }
    Ok(here.into_iter().collect())
}

/// 直したファイルから作り直した、題か要点。長くて跡が切れていれば、変わらない所の後に置く
fn derived(new: &str, old: &str) -> String {
    if new == old || is_marked(new) {
        return new.into();
    }
    let same = new
        .chars()
        .zip(old.chars())
        .take_while(|own| own.0 == own.1);
    let same: String = same.map(|own| own.0).collect();
    format!("{same}{ERASED}")
}

/// 今ある取り込み元の名前を消した跡が、ほかの名前と重なれば、番号を付ける
fn tell_apart(conn: &Connection, words: &Words, hits: &mut [Hit]) -> Result<(), StoreError> {
    let sql = "SELECT name, body, max(version), active FROM collection_versions
               JOIN texts ON texts.id = name GROUP BY collection_versions.id";
    let mut names: BTreeMap<Ulid, String> = BTreeMap::new();
    let all: Vec<_> = gather(conn, sql, [], |row| {
        Ok((id(row, 0)?, row.get(1)?, row.get::<_, bool>(3)?))
    })?;
    names.extend(
        all.into_iter()
            .filter(|own| own.2)
            .map(|own| (own.0, own.1)),
    );
    for own in hits {
        if names.remove(&own.id).is_some() {
            let taken = |name: &str| words.is_in(name) || names.values().any(|own| own == name);
            own.body = told_apart(own.body.clone(), taken);
            names.insert(own.id, own.body.clone());
        }
    }
    Ok(())
}

/// 担当と取り込み元の今の名前と、示す対象のない発端か、消去が残した場所。当たる部分を伏せる。今のDBになければ、跡だけ
pub(super) fn name(
    conn: &Connection,
    words: Option<&Words>,
    found: &mut [Place],
) -> Result<(), StoreError> {
    for own in found {
        let sql = match own.obj.kind() {
            Kind::Actor => {
                "SELECT body FROM actors JOIN texts ON texts.id = name_text WHERE actors.id = ?1"
            }
            // 文書は、取り込み元の名前で示す
            Kind::Collection | Kind::Document => {
                "SELECT body FROM collection_versions AS own JOIN texts ON texts.id = name
                 WHERE own.id = ifnull((SELECT collection FROM documents WHERE id = ?1), ?1)
                 ORDER BY version DESC LIMIT 1"
            }
            Kind::Operation if own.near.is_empty() => {
                "SELECT source FROM operations WHERE op_id = ?1 UNION ALL
                 SELECT value ->> 0 FROM operations, json_each(reply, '$.redacted.indexed')
                 WHERE op_id = ?1"
            }
            _ => continue,
        };
        let key = [own.obj.id().to_string()];
        // 控えから戻した操作には、発端がない
        let all: Vec<Option<String>> = gather(conn, sql, key, |row| Ok(row.get(0)?))?;
        let mut all: Vec<String> = all.into_iter().flatten().collect();
        let is_source = own.obj.kind() == Kind::Operation;
        if is_source {
            all = all.iter().filter_map(|own| source(conn, own)).collect();
            // 当たったものか、もう消した跡のあるもの
            let hit = |own: &String| words.is_some_and(|words| words.is_in(own));
            all.sort_by_key(|own| (!hit(own), !is_marked(own)));
        }
        let mut body = all.into_iter().next().unwrap_or_else(|| ERASED.into());
        if let Some(words) = words {
            body = words.erase(&body).0;
        }
        if is_source && Ref::parse(&body).is_none() {
            body.insert_str(0, "erased:");
        }
        own.name = Some(body);
    }
    Ok(())
}

/// 対象で消すときの文章。採用した変更案と、できた知識の版は、同じ文を別々に持つので、同じ項目の同じ文を一緒に選ぶ
fn chosen(conn: &Connection, own: Obj, all: &[Row]) -> Result<BTreeSet<Ulid>, ChangeError> {
    use Field::{
        AppliesWhen, Body, Caution, CheckedScope, EnvNote, Exception, NotWhen, Place, Summary,
        TocHeading, TocPlace,
    };
    // 写しは、ファイルから消す
    let copy = "SELECT 1 FROM source_versions WHERE own = ?1 AND class = 'archive'";
    if conn.prepare_cached(copy)?.exists([own.to_string()])? {
        return Ok(BTreeSet::new());
    }
    let fields: &[Field] = match own.kind() {
        Kind::Entry => &[Body],
        Kind::Source => &[Summary, Caution, Place, TocHeading, TocPlace],
        Kind::Knowledge | Kind::Proposal => &[
            Summary,
            AppliesWhen,
            NotWhen,
            EnvNote,
            Exception,
            CheckedScope,
            Body,
        ],
        _ => return Err(Reason::NothingToRedact.into()),
    };
    let has = |row: &&Row| fields.contains(&row.field);
    let mut near = BTreeSet::from([own.id()]);
    // 変更案から知識へ、知識から、そのすべての変更案へ
    for sql in [
        "SELECT knowledge FROM decisions WHERE proposal = ?1 AND knowledge IS NOT NULL
         UNION SELECT target FROM proposals WHERE id = ?1 AND target IS NOT NULL",
        "SELECT proposal FROM decisions WHERE knowledge = ?1
         UNION SELECT id FROM proposals WHERE target = ?1",
    ] {
        for own in near.clone() {
            near.extend(gather::<_, Vec<_>>(conn, sql, [own.to_string()], |row| {
                id(row, 0)
            })?);
        }
    }
    let own = all.iter().filter(has).filter(|row| row.obj == own);
    let own: BTreeSet<_> = own.map(|row| (row.field, &*row.body)).collect();
    if own.is_empty() {
        return Err(Reason::NothingToRedact.into());
    }
    let same = all.iter().filter(has).filter(|row| {
        near.contains(&row.obj.id())
            && !row.body.is_empty()
            && own.contains(&(row.field, &*row.body))
    });
    Ok(same.map(|row| row.id).collect())
}

/// 文章でない所にある、人の決めた文字に、あるか
fn elsewhere(conn: &Connection, words: &Words) -> Result<bool, StoreError> {
    let sql =
        "SELECT place FROM copies UNION SELECT name FROM copies UNION SELECT repo FROM collections
               UNION SELECT DISTINCT ai FROM scopes WHERE ai GLOB '{*'
               UNION SELECT DISTINCT their_ai FROM scopes WHERE their_ai GLOB '{*'";
    let any = |own: String| {
        let value: Value = serde_json::from_str(&own).unwrap_or_default();
        match value["except"].as_object() {
            Some(all) => all.keys().any(|own| words.is_in(own)),
            None => !own.starts_with('{') && words.is_in(&own),
        }
    };
    let all: Vec<bool> = gather(conn, sql, [], |row| Ok(any(row.get(0)?)))?;
    Ok(all.contains(&true))
}
