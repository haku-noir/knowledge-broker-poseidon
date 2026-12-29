//! ほかの製品の記録の、変化を読んだ所と、使った版の様子（`docs/detail.md` の8章「変化の読み方」「元と根拠に使う」）。
//! 公開範囲の値は、[`crate::scopes`] が持つ。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use kbp_rules::cause::Cause;
use kbp_rules::change::{Change, State};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::in_git::InGit;
use kbp_rules::knowledge::Evidence;
use kbp_rules::mark::Mark;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::quote::{Match, Original, Words};
use kbp_rules::record::{Answer, Condition, Product, Status, Still, Told, Used};
use kbp_rules::redact::{ERASED, is_marked, whole};
use kbp_rules::refs::{Ref, Role};
use kbp_rules::visibility::{Reader, Scope};
use kbp_rules::written::Basis;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde_json::json;

use crate::after;
use crate::change::{Work, broken, cited, id, millis, words, write};
use crate::changes::{self, unsigned};
use crate::redact;
use crate::scopes::{self, Values};
use crate::store::{Noted, Now};
use crate::{
    ChangeError, Position, Reading, Reads, Seen, Store, StoreError, View, Warning, WmhHeld,
    knowledge,
};

/// 変更の鍵を取る前か、読む前に、外で調べた結果
#[derive(Clone, Debug, Default)]
pub struct Looked {
    pub git: InGit,
    pub records: Records,
}

/// ほかの製品に尋ねた結果。尋ねていないものは入らない
#[derive(Clone, Debug, Default)]
pub struct Records {
    /// 尋ねる前に読み終えていた所
    pub positions: BTreeMap<Product, Position>,
    pub answers: BTreeMap<Used, Answer>,
}

impl Records {
    /// 参照が指す記録と、その答え。会話の範囲なら、Turnごと
    pub(crate) fn of(&self, to: &Ref) -> Vec<(Used, &Answer)> {
        let all = Used::all(to).into_iter();
        all.filter_map(|used| Some((used, self.answers.get(&used)?)))
            .collect()
    }

    /// 元の中の、尋ねた値。どの版で尋ねても、値は対象の今のもの
    pub(crate) fn values(&self, own: &Basis) -> impl Iterator<Item = (Obj, &Scope)> {
        let all = self.answers.iter();
        let all = all.filter(|(used, _)| own.contains(used.obj));
        all.filter_map(|(used, answer)| Some((used.obj, answer.value()?)))
    }

    /// 引用と抜粋を照らす、原本の文。会話の範囲では、すべてのTurnの発言を並べる。文は一つずつ照らすので、二つにまたがるものは合わない
    pub(crate) fn original(&self, to: &Ref) -> Original {
        let all = self.of(to);
        let missing = |(used, answer): &(Used, &Answer)| {
            let told = answer.told();
            told.is_some_and(|own| own.condition.still(used.version) == Still::Missing)
        };
        if all.iter().any(missing) {
            return Original::Lost;
        }
        let words = all.iter().map(|own| own.1.told()?.words.clone());
        let words = words.collect::<Option<Vec<Words>>>();
        let sum = words.and_then(|own| own.into_iter().reduce(Words::and));
        sum.map_or(Original::Unread, Original::Open)
    }
}

/// 元の記録で本文が消されたか、控えから戻って、消されたかが分からないので、今の原本と照らす抜粋
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quoted {
    pub text: Ulid,
    pub to: Ref,
    body: String,
    /// 消したと分かっていて、その前に写したものか。前か後かが分からないものも含む
    pub erased: bool,
    /// 照らせないまま受けてから、まだ一度も照らせていないか
    new: bool,
}

impl Quoted {
    /// 今の原本に、そのまま残っているか。確かめられなければ偽
    pub fn stays(&self, records: &Records) -> bool {
        let asked = |own: &Used| records.answers.contains_key(own);
        let whole = Used::all(&self.to).iter().all(asked);
        whole && self.meets(&records.original(&self.to)) == Match::Same
    }

    /// KBPで一部を伏せた抜粋は、原本とそのままでは合わないので、伏せた所で区切った残りの文が、どれもあるかを見る。指した節が
    /// なくなっていれば、原本の全体と照らす
    fn meets(&self, original: &Original) -> Match {
        let to = match original.misses(&self.to) {
            true => &self.to.whole(),
            false => &self.to,
        };
        let same = |text: &str| original.matches(to, text);
        match same(&self.body) {
            Match::Same => Match::Same,
            _ if is_marked(&self.body) => {
                let mut left = self.body.split(ERASED).filter(|own| !own.trim().is_empty());
                left.find_map(|own| Some(same(own)).filter(|own| *own != Match::Same))
                    .unwrap_or(Match::Same)
            }
            other => other,
        }
    }

    /// 続きを読めば照らせるか。失われたか送れないものは、相手が変わるまで照らせないので、偽
    pub fn is_unread(&self, records: &Records) -> bool {
        if self.erased && records.original(&self.to) == Original::Lost {
            return false;
        }
        Used::all(&self.to).iter().any(|own| {
            let told = records.answers.get(own).and_then(Answer::told);
            told.is_none_or(|own| own.words.is_none() && own.condition.status == Status::Ok)
        })
    }

    /// 消去の通知と、控えから戻った後の照合に共通の判断。照らせなければ `None`。
    ///
    /// 題と要点は、版を増やさずに直せる。消した跡がなければ、直しただけのものとみなし、照らし終えたものとして残す。一度も原本に
    /// あると確かめていないものには、当てない。
    ///
    /// 消去の通知がある版は、記録が失われたときも消す。伏せられた所に残っているかもしれなければ待つ
    pub fn compared(&self, records: &Records) -> Option<bool> {
        let original = records.original(&self.to);
        let versioned = |own: &Used| {
            let kind = own.obj.kind();
            matches!(kind, Kind::WmhDoc | Kind::WmhReport | Kind::Turn)
        };
        let marked = |own: &Original| matches!(own, Original::Open(own) if own.others.iter().any(|own| is_marked(own)));
        match self.meets(&original) {
            Match::Same => Some(true),
            Match::Lost | Match::Unlike if self.erased => Some(false),
            Match::Unlike => {
                Some(!(self.new || marked(&original) || Used::all(&self.to).iter().any(versioned)))
            }
            Match::Withheld | Match::Lost | Match::Unread => None,
        }
    }
}

/// 覚えている記録があるときの、読んだ所
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    pub position: Option<Position>,
    /// 相手が控えから戻った後、消したことと公開範囲の変化を、初めからどこまで読んだか。読み終えていれば `None`
    pub back: Option<u64>,
    /// 変化を読んだか、相手かKBPが控えから戻ったのに、まだ尋ね直していない記録があるか
    pub due: bool,
}

/// 尋ね直す記録の、尋ねる前の様子
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asking {
    pub obj: Obj,
    reads: Reads,
    /// 相手から最後に読んだ値と、KBPが使う値
    theirs: Scope,
    ours: Scope,
    /// 控えから戻した後、まだ読み直していないか
    restored: bool,
    /// 写した抜粋を、原本と照らせていないか
    waits: bool,
    /// 通常の消去通知で、その版だけを照らすか
    only_erased: bool,
    /// 変わったと知らされたか
    named: bool,
    /// 相手が控えから戻る前に、公開範囲を変えたと分かったか
    shut: bool,
    pending: bool,
    /// 残るのは抜粋だけで、変わったとも知らされていないか。急いで尋ねても、また照らせないことが多い
    pub late: bool,
    /// 値を一度でも確かめたか。発端に使っただけのTurnでは偽から始まる
    confirmed: bool,
    conditions: Vec<(Option<u64>, Condition)>,
}

impl Asking {
    /// 元か根拠に使った記録か
    pub fn is_used(&self) -> bool {
        !self.conditions.is_empty()
    }

    /// 控えから戻った後の値はもう確かめ、変わったとも知らされていず、抜粋を照らすのを待つだけか
    pub fn only_waits(&self) -> bool {
        self.waits && !self.restored && !self.named && !self.shut && !self.pending
    }

    /// 使っている版ごとの、尋ねる記録。失われたかは、版ごとに決まる
    pub fn all(&self) -> Vec<Used> {
        let used = |version| Used {
            obj: self.obj,
            version,
        };
        match &*self.conditions {
            [] => vec![used(None)],
            all => all.iter().map(|own| used(own.0)).collect(),
        }
    }
}

/// 尋ね直した記録
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub own: Asking,
    /// 使っている版ごとの答え。まだ尋ねていなければ空
    pub told: Vec<(Used, Told)>,
    /// 尋ねている間に、相手が控えから戻っていないことを確かめたか。確かめられなければ、厳しくなる向きだけを取り込み、まだ尋ね直して
    /// いないものとして残す
    pub sure: bool,
}

impl Asked {
    /// 取り込む値。答えに値がなければ、前に読んだまま
    fn value(&self) -> Scope {
        let all = self.told.iter().filter_map(|own| own.1.value.as_ref());
        let now = all.fold(None, |sum: Option<Scope>, own| {
            Some(sum.map_or_else(|| own.clone(), |sum| sum.combine(own)))
        });
        // `lost` に付く値は、消した時か、古い控えのもの。生きている記録の答えがなければ、緩めない
        let alive =
            |own: &(Used, Told)| own.1.value.is_some() && own.1.condition.status != Status::Lost;
        match now {
            Some(now) if self.sure && self.told.iter().any(alive) => now,
            Some(now) => self.own.theirs.combine(&now),
            None => self.own.theirs.clone(),
        }
    }

    /// 一度も値が分からないまま、失われたか、ないと答えたか
    fn is_blank(&self) -> bool {
        !self.own.confirmed && !self.own.shut && self.is_gone()
    }

    /// 値の付かない「ない」か「失われた」だけが返ったか
    fn is_gone(&self) -> bool {
        !self.told.is_empty() && self.told.iter().all(|own| own.1.value.is_none())
    }

    /// 相手が控えから戻る前に公開範囲を変えたのに、もう開けないか。だれに送れないかは分からないので、どのAIにも送らない
    fn is_shut(&self) -> bool {
        self.own.shut && self.sure && self.is_gone()
    }

    /// 厳しくなったか。使う値が変わらなくても、元にしたものへ伝わる
    fn tightens(&self) -> bool {
        let now = self.value();
        let same = |own: &Scope| own.combine(&now) == *own;
        let shuts = self.is_shut() && self.own.ours.ai.readable_by(&Reader::Index);
        shuts || !(same(&self.own.theirs) && same(&self.own.ours))
    }

    /// 確かめられた様子の、前と後
    fn conditions(&self) -> impl Iterator<Item = (Used, &Condition, Condition)> {
        let told = self.told.iter().filter(|_| self.sure);
        told.filter_map(|(used, told)| {
            let mut all = self.own.conditions.iter();
            let before = &all.find(|own| own.0 == used.version)?.1;
            Some((*used, before, before.then(told.condition.clone())))
        })
    }
}

/// 変化を、`from` の後から `to` まで読んだ結果。一つの取引で保存する
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Followed {
    pub product: Product,
    pub from: Position,
    pub to: Position,
    /// 原本を尋ね始めた日時。照らして残した抜粋に付け、それより前の消去は、済んだものとする
    pub began: Time,
    /// 変化に挙がった記録のすべて。覚えていないものも入る
    pub named: BTreeSet<Obj>,
    /// 変わったと分かった記録と、まだ尋ね直していなかった記録
    pub asked: Vec<Asked>,
    /// 本文を消したと知らされた記録と版。版がなければ、どの版でも当たる。会話なら、そのTurnから後の全部
    pub erased: Vec<Used>,
    /// `erased` の版か、控えから戻った記録を指す抜粋を照らした結果。真なら残し、偽なら全体を消す。`None` なら、消さずに、後でまた照らす。
    /// 控えから戻った記録のものがなければ、まだ読めていないので、次に照らす
    pub quoted: BTreeMap<Ulid, Option<bool>>,
    /// 索引に入れるので、初めて値を覚える記録。位置が `from` のままのときだけ覚える
    pub begun: Vec<(Obj, Scope)>,
}

impl Followed {
    /// 保存できなければ、返事を返せないか。厳しくなったか、本文が消されたとき
    pub fn is_urgent(&self) -> bool {
        self.erases() || self.asked.iter().any(Asked::tightens)
    }

    fn erases(&self) -> bool {
        let mut used = self.asked.iter().map(|own| &own.own);
        self.quoted.values().any(|own| *own == Some(false))
            || used.any(|own| {
                let mut erased = self.erased.iter();
                !own.conditions.is_empty() && erased.any(|erased| after(erased.obj, own.obj))
            })
    }

    /// 値か印が変わり、操作として残すか。ほかは、控えも、控えの後の記録も作らずに書く
    fn is_change(&self) -> bool {
        self.erases()
            || !self.begun.is_empty()
            || self.asked.iter().any(|own| {
                let marked = |(used, before, now): (Used, &Condition, Condition)| {
                    now.mark(before, used.version).is_some()
                };
                own.value() != own.own.theirs || own.tightens() || own.conditions().any(marked)
            })
    }

    /// `backups` は、控えの後の記録の場所
    fn save(
        &self,
        tx: &Transaction,
        op: Ulid,
        at: Time,
        backups: &Path,
    ) -> Result<((), Noted), ChangeError> {
        match position(tx, self.product)? {
            Some(now) if now == self.from => {}
            None if !self.begun.is_empty() && !holds(tx, self.product)? => {}
            _ => return Err(ChangeError::Again),
        }
        let mut work = Work::new(tx, op, at)?;
        for (obj, value) in &self.begun {
            if scopes::value(tx, *obj)?.is_some() {
                return Err(ChangeError::Again);
            }
            let generation = Some(self.from.generation);
            work.values.begin(*obj, value.clone(), generation)?;
        }
        for own in self.asked.iter().filter(|own| own.is_blank() && own.sure) {
            // もう尋ねない。値は分からないままなので、確かめた日時は入れない
            let sql = "UPDATE scopes SET restored = 0, reads = reads + 1
                       WHERE key = ?1 AND reads = ?2";
            let key = (own.own.obj.to_string(), own.own.reads.count);
            if tx.prepare_cached(sql)?.execute(key)? == 0 {
                return Err(ChangeError::Again);
            }
        }
        let told = self.asked.iter();
        let told = told.filter(|own| !own.told.is_empty() && !own.is_blank());
        let read = told.map(|own| Reading {
            obj: own.own.obj,
            reads: own.own.reads,
            seen: Some(Seen {
                before: self.to.generation,
                after: self.to.generation,
            }),
            value: own.value(),
            shut: own.is_shut(),
        });
        if !work.values.reread(&read.collect::<Vec<_>>())?.is_empty() {
            return Err(ChangeError::Again);
        }
        let mut marks: Vec<(Used, Mark)> = Vec::new();
        let (mut gone, mut waits) = (Vec::new(), BTreeMap::<Obj, i64>::new());
        let erased = quoted(tx, &self.erased)?;
        let read = (self.asked.iter()).filter(|own| own.sure && !own.told.is_empty());
        for own in unsettled(tx, read.map(|own| &own.own))? {
            let used = Used::all(&own.to).into_iter();
            match self.quoted.get(&own.text) {
                Some(Some(false)) if !erased.contains(&own) => {
                    gone.push(own.text);
                    marks.extend(used.map(|own| (own, Mark::SourceChanged)));
                }
                Some(Some(_)) => {}
                result => {
                    // 通知を読んだものは、新しい変化がなくても次の操作で照らす
                    let left = if result.is_some() && !own.erased {
                        2
                    } else {
                        3
                    };
                    used.for_each(|own| *waits.entry(own.obj).or_default() |= left);
                }
            }
        }
        for own in &self.asked {
            for (used, before, now) in own.conditions() {
                marks.extend(now.mark(before, used.version).map(|own| (used, own)));
                if now != *before {
                    put(tx, &used, &now, true)?;
                }
            }
            let key = own.own.obj.to_string();
            let left = match own.told.is_empty() || !own.sure {
                true => 1,
                false => waits.get(&own.own.obj).copied().unwrap_or(0),
            };
            let due = match left {
                3 if own.own.only_erased => 5,
                _ if own.own.late => left & 2,
                _ => left,
            };
            // 尋ねられなかったものは、間に別の `kbp` が足した分も残す
            let sql = "UPDATE scopes SET due = iif(?3, due | ?2, ?2), shut = shut AND ?3, pending = pending AND ?3
                       WHERE key = ?1 AND (due <> ?2 OR shut OR pending)";
            tx.prepare_cached(sql)?
                .execute((&key, due, own.told.is_empty() || !own.sure))?;
            if !own.told.is_empty() && !own.sure && own.own.restored {
                flag(tx, "key = ?1", [&key])?;
            }
        }
        if self.product == Product::Wmh {
            let sql = "INSERT INTO named_records(obj, seq) VALUES (?1, ?2)
                       ON CONFLICT DO UPDATE SET seq = excluded.seq";
            let seq = i64::try_from(self.to.seq).map_err(|_| broken())?;
            for own in &self.named {
                tx.prepare_cached(sql)?.execute((own.to_string(), seq))?;
            }
        }
        for own in &self.erased {
            let all = erased_versions(tx, own)?.into_iter();
            marks.extend(all.map(|own| (own, Mark::SourceChanged)));
        }
        for own in erased {
            match self.quoted.get(&own.text) {
                Some(Some(false)) => gone.push(own.text),
                Some(_) => {}
                // 照らした後に増えた
                None => return Err(ChangeError::Again),
            }
        }
        // 会話の範囲を挙げた知識には、Turnの数だけ重ねず、一つの印にする
        let mut all: Vec<((Ulid, Mark, Ulid), Vec<Cause>)> = Vec::new();
        for (used, kind) in marks {
            for knowledge in citing(tx, &used)? {
                let (key, cause) = ((knowledge, kind, used.obj.id()), Cause::one(used.obj));
                match all.iter_mut().find(|own| own.0 == key) {
                    Some(own) => own.1.push(cause),
                    None => all.push((key, [cause].into())),
                }
            }
        }
        for ((knowledge, kind, _), causes) in all {
            let reason = None;
            work.put(&Change::Mark {
                knowledge,
                kind,
                causes,
                reason,
            })?;
        }
        for (text, _) in self.quoted.iter().filter(|own| *own.1 == Some(true)) {
            let sql = "UPDATE texts SET matched = max(ifnull(matched, 0), ?2) WHERE id = ?1";
            write(tx, sql, (text.to_string(), millis(self.began)?))?;
        }
        move_to(tx, self.product, self.to)?;
        let lines = match gone.is_empty() {
            true => Vec::new(),
            false => after::lines(backups)?,
        };
        let (redacted, told) = redact::erase_excerpts(&mut work, op, &gone, &lines)?;
        let (_, tightened) = work.reread(&told)?;
        if !told.is_empty() {
            redact::finished(tx, op)?;
        }
        let noted = Noted {
            tightened,
            redacted,
        };
        Ok(((), noted))
    }
}

/// `own` が、`from` と同じ記録か、同じ会話の、そのTurnから後のものか
fn after(from: Obj, own: Obj) -> bool {
    (own.kind(), own.id()) == (from.kind(), from.id()) && own.part() >= from.part()
}

/// 参照の列の `target` と同じ、版もTurnも付けない鍵
fn target(own: Obj) -> String {
    format!("{}/{}", own.kind().name(), own.id())
}

/// 列 `key` が、`?1` の記録か、`?1` の会話の、`?2` のTurnから後のもの
fn from_part(key: &str) -> String {
    format!(
        "({key} = ?1 OR {key} >= ?1 || '#' AND {key} < ?1 || 'A')
         AND CAST(substr({key}, instr({key}, '=') + 1) AS INTEGER) >= ?2"
    )
}

/// 消された記録と版。会話なら、元か根拠に使ったTurnのうち、そこから後のもの
fn erased_versions(conn: &Connection, own: &Used) -> Result<Vec<Used>, StoreError> {
    if own.obj.kind() != Kind::Turn {
        return Ok(vec![*own]);
    }
    let sql = "SELECT record FROM record_versions WHERE record >= ?1 || '#' AND record < ?1 || 'A'";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query([target(own.obj)])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let obj = Obj::parse(&row.get::<_, String>(0)?).ok_or_else(broken)?;
        all.extend(after(own.obj, obj).then_some(Used { obj, ..*own }));
    }
    Ok(all)
}

/// 製品の記録の鍵の範囲
fn range(own: Product) -> [String; 2] {
    // `;` は、`:` の次の文字
    [":", ";"].map(|end| format!("{}{end}", own.name()))
}

fn position(conn: &Connection, own: Product) -> Result<Option<Position>, StoreError> {
    let sql = "SELECT generation, seq FROM positions WHERE product = ?1";
    let read = |row: &Row| {
        let (generation, seq) = (id(row, 0)?, unsigned(row, 1)?);
        Ok(Position { generation, seq })
    };
    let mut found = conn.prepare_cached(sql)?;
    let found = found.query_row([own.name()], |row| Ok(read(row)));
    found.optional()?.transpose()
}

/// 相手が控えから戻った後、変化を初めからどこまで読んだか
fn back(conn: &Connection, own: Product) -> Result<Option<u64>, StoreError> {
    let sql = "SELECT back FROM positions WHERE product = ?1";
    let mut found = conn.prepare_cached(sql)?;
    let back = found.query_row([own.name()], |row| row.get(0));
    Ok(back.optional()?.flatten())
}

/// 読んだ所を進める。まだなければ、そこから読み始めたものとする
fn move_to(tx: &Transaction, own: Product, to: Position) -> Result<(), StoreError> {
    let sql = "INSERT INTO positions(product, generation, seq, since) VALUES (?1, ?2, ?3, ?3)
               ON CONFLICT DO UPDATE SET generation = excluded.generation, seq = excluded.seq";
    let seq = i64::try_from(to.seq).map_err(|_| broken())?;
    write(tx, sql, (own.name(), to.generation.to_string(), seq))
}

/// 一度も確かめていないもののうち、`?3` に並べたものを除く
const BUT: &str = "NOT (checked_at = 0 AND key IN (SELECT value FROM json_each(?3)))";

fn keys(all: &[Obj]) -> String {
    let all: Vec<String> = all.iter().map(ToString::to_string).collect();
    json!(all).to_string()
}

/// 値を覚えている記録があるか
fn holds(conn: &Connection, own: Product) -> Result<bool, StoreError> {
    let sql = "SELECT 1 FROM scopes WHERE key >= ?1 AND key < ?2 LIMIT 1";
    Ok(conn.prepare_cached(sql)?.exists(range(own))?)
}

/// 次に読むときは、相手が控えから戻ったときと同じに扱うものとする
fn flag<const N: usize>(tx: &Transaction, which: &str, given: [&str; N]) -> Result<(), StoreError> {
    let sql = format!("UPDATE scopes SET restored = 1, reads = reads + 1 WHERE {which}");
    tx.prepare_cached(&sql)?
        .execute(rusqlite::params_from_iter(given))?;
    Ok(())
}

/// [`Store::restart`] の、位置を確かめた後
fn begin_again(tx: &Transaction, own: Product, to: Option<Position>) -> Result<(), StoreError> {
    let [first, last] = range(own);
    flag(tx, "key >= ?1 AND key < ?2", [&first, &last])?;
    let sql = "DELETE FROM named_records WHERE obj >= ?1 AND obj < ?2";
    tx.execute(sql, [first, last])?;
    let sql = match to {
        Some(to) => {
            move_to(tx, own, to)?;
            "UPDATE positions SET back = 0, since = seq WHERE product = ?1"
        }
        None => "DELETE FROM positions WHERE product = ?1",
    };
    write(tx, sql, [own.name()])
}

/// 通常と、控えから戻った後に初めから読んだ変化に共通の印。本文の消去は版と日時を区別する
fn mark_page(
    tx: &Transaction,
    changed: &[Obj],
    erased: &[(Used, Time)],
    back: bool,
) -> Result<(), StoreError> {
    let mark = |own: Obj, what: &str| {
        let sql = format!(
            "UPDATE scopes SET reads = reads + 1, {what} WHERE {}",
            from_part("key")
        );
        let mut found = tx.prepare_cached(&sql)?;
        found.execute((target(own), own.part().unwrap_or(0)))
    };
    for own in changed {
        let what = if back {
            "due = due | 1, shut = 1"
        } else {
            "due = due | 1, pending = 1"
        };
        mark(*own, what)?;
    }
    for (own, at) in erased {
        let what = if back {
            "due = 3, erased = 1"
        } else {
            "due = iif(restored OR due IN (2, 3), 3, 5), erased = 1"
        };
        mark(own.obj, what)?;
        let sql = format!(
            "UPDATE record_versions SET erased = max(ifnull(erased, 0), ?4)
                     WHERE {} AND (?3 IS NULL OR version = ?3)",
            from_part("record")
        );
        let from = own.obj.part().unwrap_or(0);
        let row = (target(own.obj), from, own.version, millis(*at)?);
        tx.prepare_cached(&sql)?.execute(row)?;
    }
    Ok(())
}

/// 版のない種類は0とする
fn number(version: Option<u64>) -> u64 {
    version.unwrap_or(0)
}

/// 使った版ごとの、最後に確かめた様子
fn conditions(conn: &Connection, own: Obj) -> Result<Vec<(Option<u64>, Condition)>, StoreError> {
    let sql =
        "SELECT version, status, state, newest, corrected FROM record_versions WHERE record = ?1
               ORDER BY version";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query([own.to_string()])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let status = Status::from_name(&row.get::<_, String>(1)?).ok_or_else(broken)?;
        let version: u64 = row.get(0)?;
        let own = Condition {
            status,
            state: row.get(2)?,
            newest: row.get(3)?,
            corrected: row.get(4)?,
        };
        all.push(((version > 0).then_some(version), own));
    }
    Ok(all)
}

fn put(tx: &Transaction, used: &Used, own: &Condition, known: bool) -> Result<(), StoreError> {
    let sql = match known {
        true => {
            "UPDATE record_versions SET status = ?3, state = ?4, newest = ?5,
                                        corrected = ?6
             WHERE (record, version) = (?1, ?2)"
        }
        false => {
            "INSERT INTO record_versions(record, version, status, state, newest, corrected)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)"
        }
    };
    let row = params![
        used.obj.to_string(),
        number(used.version),
        own.status.name(),
        own.state,
        own.newest,
        own.corrected
    ];
    write(tx, sql, row)
}

/// 指した記録が、確かめたときから変わったか。会話の範囲では、最も悪いもの
pub(crate) fn still(view: &View, to: &Ref) -> Result<Option<&'static str>, StoreError> {
    let all = Used::all(to).into_iter().map(|own| still_one(view, own));
    let all: Vec<Still> = all.collect::<Result<_, _>>()?;
    let bad = [Still::Missing, Still::Changed, Still::Unknown, Still::Same];
    let own = bad.into_iter().find(|own| all.contains(own));
    Ok(own.map(Still::name))
}

/// 尋ねたばかりなら、その答えで決める
fn still_one(view: &View, used: Used) -> Result<Still, StoreError> {
    let told = view.looked.records.answers.get(&used);
    let mut own = told.and_then(Answer::told).map(|own| own.condition.clone());
    let told = |own: &Condition| !matches!(own.status, Status::Withheld | Status::Unread);
    if !own.as_ref().is_some_and(told) {
        let all = conditions(view.tx, used.obj)?;
        own = all
            .into_iter()
            .find(|own| own.0 == used.version)
            .map(|own| own.1);
    }
    Ok(own.map_or(Still::Unknown, |own| own.still(used.version)))
}

/// 消された記録と版を指す、今ある抜粋。終わった変更案と、取り消した根拠のものも含む。もう全体を消したものは除く
fn quoted(conn: &Connection, erased: &[Used]) -> Result<Vec<Quoted>, StoreError> {
    let sql = "SELECT excerpt, ref FROM evidence WHERE target = ?1 AND excerpt IS NOT NULL
               UNION SELECT excerpt, ref FROM proposal_evidence
                 WHERE target = ?1 AND excerpt IS NOT NULL";
    let mut all = BTreeMap::new();
    for used in erased {
        let versions = erased_versions(conn, used)?;
        let mut found = conn.prepare_cached(sql)?;
        let mut rows = found.query([target(used.obj)])?;
        while let Some(row) = rows.next()? {
            let (text, column) = (id(row, 0)?, row.get::<_, String>(1)?);
            let body = words(conn, text)?;
            let mut met = versions.iter().map(|own| meets(conn, own, &column));
            if body == whole(&body)
                || !met.try_fold(false, |sum, own| Ok::<_, StoreError>(sum || own?))?
            {
                continue;
            }
            let to = cited(conn, &column)?.map(|own| own.body);
            let erased = is_erased(conn, text, &to)?;
            let new = is_new(conn, text)?;
            let own = Quoted {
                text,
                to,
                body,
                erased,
                new,
            };
            all.insert(text, own);
        }
    }
    Ok(all.into_values().collect())
}

/// 指すもののどれかを、`text` を写したか、最後に照らして残した後に消したか。同じ時刻か、原本と照らせないまま受けたなら、前か後かが分からないので、真
fn is_erased(conn: &Connection, text: Ulid, to: &Ref) -> Result<bool, StoreError> {
    let sql = "SELECT 1 FROM texts WHERE id = ?1 AND CASE WHEN matched IS NULL
                 THEN EXISTS (SELECT 1 FROM scopes WHERE key = ?2 AND erased)
                 ELSE EXISTS (SELECT 1 FROM record_versions
                              WHERE (record, version) = (?2, ?3) AND erased >= matched) END";
    let mut found = conn.prepare_cached(sql)?;
    for own in Used::all(to) {
        if found.exists((text.to_string(), own.obj.to_string(), number(own.version)))? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// ほかの製品の記録の抜粋 `text` を、まだ一度も照らせていないか。もう全体を消したものは除く
fn is_new(conn: &Connection, text: Ulid) -> Result<bool, StoreError> {
    let mut found =
        conn.prepare_cached("SELECT body FROM texts WHERE id = ?1 AND matched IS NULL")?;
    let body = found.query_row([text.to_string()], |row| row.get::<_, String>(0));
    Ok(body.optional()?.is_some_and(|own| own != whole(&own)))
}

/// 根拠を足した後に、抜粋を原本と照らせたかを残す。写した根拠なら、元のものを引き継ぐ。変更案から知識へ、同じ文章のまま移ったものは変えない。
/// 照らせていなければ、消された後の文かもしれないので、次に読むときに照らすものにする。間に尋ねている読み取りが取り消さないように、
/// 読んだ回数も進める
pub(crate) fn taken(
    tx: &Transaction,
    own: &Evidence,
    to: &Ref,
    at: Time,
) -> Result<(), StoreError> {
    let Some(text) = own.excerpt.map(|own| own.to_string()) else {
        return Ok(());
    };
    let sql = "UPDATE texts SET matched = iif(?2, ?4,
                 (SELECT old.matched FROM evidence JOIN texts AS old ON old.id = excerpt
                  WHERE evidence.id = ?3)) WHERE id = ?1 AND matched IS NULL";
    let from = own.copied_from.map(|own| own.to_string());
    tx.prepare_cached(sql)?
        .execute((&text, own.matched, from, millis(at)?))?;
    let sql = "UPDATE scopes SET due = 3, reads = reads + 1 WHERE key = ?2
                 AND EXISTS (SELECT 1 FROM texts WHERE id = ?1 AND matched IS NULL)";
    for own in Used::all(to) {
        tx.prepare_cached(sql)?
            .execute((&text, own.obj.to_string()))?;
    }
    Ok(())
}

/// `to` から写した抜粋 `text` は、照らせないまま受けたか、相手が控えから戻る前に消したかもしれず、まだ照らしていないか。初めから読み終えるまでは、どれが挙がるか
/// 分からないので、照らしていないもののすべて。位置がなければ、まだ読み始めてもいない
pub(crate) fn waits(conn: &Connection, text: Ulid, to: &Ref) -> Result<bool, StoreError> {
    if !Used::all(to).is_empty() && is_new(conn, text)? {
        return Ok(true);
    }
    let sql = "SELECT (SELECT back IS NULL FROM positions WHERE product = ?2) IS NOT 1
               FROM scopes WHERE key = ?1 AND (restored = 1 OR due > 1)";
    let mut found = conn.prepare_cached(sql)?;
    for own in Used::all(to) {
        let Some(product) = Product::of(own.obj) else {
            break;
        };
        let reading = found.query_row([&own.obj.to_string(), product.name()], |row| row.get(0));
        if let Some(reading) = reading.optional()? {
            return Ok(reading || is_erased(conn, text, to)?);
        }
    }
    Ok(false)
}

/// 消去を知らされた後か、控えから戻った後に、まだ照らしていない抜粋
fn unsettled<'a>(
    conn: &Connection,
    asking: impl Iterator<Item = &'a Asking>,
) -> Result<Vec<Quoted>, StoreError> {
    let back = asking.filter(|own| own.restored || own.waits);
    let back: BTreeMap<_, _> = back.map(|own| (own.obj, own.only_erased)).collect();
    let used = back.keys().map(|own| Used {
        obj: *own,
        version: None,
    });
    // 会話では、初めのTurnだけで、そこから後の全部に当たる
    let mut used: Vec<Used> = used.collect();
    used.dedup_by_key(|own| (own.obj.kind(), own.obj.id()));
    let mut all = quoted(conn, &used)?;
    all.retain(|own| {
        Used::all(&own.to)
            .iter()
            .any(|used| back.get(&used.obj).is_some_and(|only| !only || own.erased))
    });
    Ok(all)
}

/// 参照の版かTurnが、`used` に当たるか。`used` にどちらもなければ、どの版でも当たる
fn meets(conn: &Connection, used: &Used, column: &str) -> Result<bool, StoreError> {
    if (used.version, used.obj.part()) == (None, None) {
        return Ok(true);
    }
    let to = cited(conn, column)?.map(|own| own.body);
    Ok(match used.version {
        Some(version) => to.object().is_some_and(|own| own.2 == Some(version)),
        None => Used::all(&to).contains(used),
    })
}

/// 記録を直に、本文の元か根拠に挙げた、有効な知識。元は、今の版のものだけを見る
fn citing(conn: &Connection, used: &Used) -> Result<BTreeSet<Ulid>, StoreError> {
    let sql = "SELECT 'kbp:knowledge/' || knowledge || '@1', ref, 1 FROM evidence
                 WHERE target = ?1 AND cancelled IS NULL
               UNION ALL SELECT obj, ref, 0 FROM refs
                 WHERE target = ?1 AND role = ?2 AND obj GLOB 'kbp:knowledge/*'";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query([&*target(used.obj), Role::Basis.name()])?;
    let mut all = BTreeSet::new();
    while let Some(row) = rows.next()? {
        let obj = Obj::parse(&row.get::<_, String>(0)?).ok_or_else(broken)?;
        let proof: bool = row.get(2)?;
        if !proof && knowledge::newest(conn, obj.id())? != obj.part() {
            continue;
        }
        let whole = knowledge::whole(conn, obj.id())?.ok_or_else(broken)?;
        if whole.state == State::Current && meets(conn, used, &row.get::<_, String>(1)?)? {
            all.insert(obj.id());
        }
    }
    Ok(all)
}

impl View<'_> {
    /// 索引 `held` が読んだ所より後の変化に挙がったと、DBが知っている記録を、索引が読み直すまで返さないものにする。題を借りている作業が
    /// 挙がった報告も入る。読み始めた所より手前か、ほかの世代か、読み終えた所が分からなければ、どれも返さない
    pub fn withhold(&self, held: &mut WmhHeld) -> Result<(), StoreError> {
        let Some(state) = held.state.as_mut().filter(|_| !held.records.is_empty()) else {
            return Ok(());
        };
        let (generation, seq) = (state.position.generation, state.position.seq);
        let seq = i64::try_from(seq).map_err(|_| broken())?;
        let sql =
            "SELECT 1 FROM positions WHERE product = 'wmh' AND generation = ?1 AND since <= ?2";
        let mut found = self.tx.prepare_cached(sql)?;
        if !found.exists((generation.to_string(), seq))? {
            state.reload = true;
            return Ok(());
        }
        let mut found = (self.tx).prepare_cached("SELECT obj FROM named_records WHERE seq > ?1")?;
        let mut rows = found.query([seq])?;
        let mut named = BTreeSet::new();
        while let Some(row) = rows.next()? {
            named.insert(Obj::parse(&row.get::<_, String>(0)?).ok_or_else(broken)?);
        }
        let all: Vec<Obj> = held.records_of(&named).collect();
        held.due.extend(all.into_iter().map(|own| (own, false)));
        Ok(())
    }
}

impl Store {
    /// `all` のうち、値を覚えていないもの
    pub fn unvalued(&self, all: &BTreeSet<Obj>) -> Result<BTreeSet<Obj>, StoreError> {
        self.read_until(self.deadline(), |tx| {
            let mut left = BTreeSet::new();
            for own in all {
                if scopes::value(tx, *own)?.is_none() {
                    left.insert(*own);
                }
            }
            Ok(left)
        })
    }

    /// 挙げられた記録のうち、値を覚えているものを、最後に確かめた日時の、最も古いもの
    pub fn checked_at(&self, all: &BTreeSet<Obj>) -> Result<Option<Time>, StoreError> {
        self.read_until(self.deadline(), |tx| {
            let sql = "SELECT checked_at FROM scopes WHERE key = ?1 AND checked_at > 0";
            let mut first = None::<Time>;
            for own in all {
                let mut found = tx.prepare_cached(sql)?;
                let at = found.query_row([own.to_string()], |row| Ok(unsigned(row, 0)));
                if let Some(at) = at.optional()? {
                    let at = Time(at?);
                    first = Some(first.map_or(at, |own| own.min(at)));
                }
            }
            Ok(first)
        })
    }

    /// 本文を消したと知らされた記録と版 `erased` を指す抜粋。相手に尋ねる前に読む
    pub fn quoted(&self, erased: &[Used]) -> Result<Vec<Quoted>, StoreError> {
        self.read_until(self.deadline(), |tx| quoted(tx, erased))
    }

    /// 尋ね直す記録を指す抜粋のうち、控えから戻った後に、まだ照らしていないもの。相手に尋ねる前に読む
    pub fn unsettled(&self, asking: &[Asking]) -> Result<Vec<Quoted>, StoreError> {
        self.read_until(self.deadline(), |tx| unsettled(tx, asking.iter()))
    }

    /// 値を覚えているか。発端に使っただけのTurnは、確かめるまで覚えていない
    pub fn remembers(&self, own: Obj) -> Result<bool, StoreError> {
        self.read_until(self.deadline(), |tx| scopes::is_confirmed(tx, own))
    }

    /// 覚えている記録がなければ `None`。そのときは、相手を呼ばない。`but` は、一度も確かめていなければ、ないものとする
    pub fn held(&self, own: Product, but: &[Obj]) -> Result<Option<Held>, StoreError> {
        self.read_until(self.deadline(), |tx| {
            let sql = format!(
                "SELECT max(restored = 1 OR due & 1) FROM scopes
                 WHERE key >= ?1 AND key < ?2 AND {BUT} HAVING count(*) > 0"
            );
            let [first, last] = range(own);
            let mut found = tx.prepare_cached(&sql)?;
            let due = found.query_row([first, last, keys(but)], |row| row.get(0));
            let Some(due) = due.optional()? else {
                return Ok(None);
            };
            let (position, back) = (position(tx, own)?, back(tx, own)?);
            let due = due || back.is_some();
            Ok(Some(Held {
                position,
                back,
                due,
            }))
        })
    }

    /// `named` のうち覚えているものを先に、まだ尋ね直していないものを、確かめたのが古い順に。相手に尋ねる前に控える。`named` の会話の
    /// Turnは、そこから後の全部とみなす。`but` は [`Self::held`] と同じ
    pub fn asking(
        &self,
        own: Product,
        named: &BTreeSet<Obj>,
        but: &[Obj],
    ) -> Result<Vec<Asking>, StoreError> {
        self.read_until(self.deadline(), |tx| {
            let sql = "SELECT key, due, shut, pending FROM scopes WHERE key >= ?1 AND key < ?2
                         AND (restored = 1 OR due > 0) ORDER BY checked_at, key";
            let mut dues = BTreeMap::new();
            let mut all: Vec<Obj> = Vec::new();
            // 一つの会話に、違うTurnから始まる変化がいくつもあれば、一番前のもので、ほかにも当たる
            let mut named: Vec<Obj> = named.iter().copied().collect();
            named.dedup_by_key(|own| (own.kind(), own.id()));
            for own in named {
                if own.kind() != Kind::Turn {
                    all.push(own);
                    continue;
                }
                let turns = scopes::values_of(tx, &target(own))?.into_iter();
                all.extend(turns.map(|turn| turn.0).filter(|turn| after(own, *turn)));
            }
            let mut once: BTreeSet<Obj> = all.iter().copied().collect();
            let first = all.len();
            let mut found = tx.prepare_cached(sql)?;
            let mut rows = found.query(range(own))?;
            while let Some(row) = rows.next()? {
                let obj = Obj::parse(&row.get::<_, String>(0)?).ok_or_else(broken)?;
                all.extend(once.insert(obj).then_some(obj));
                dues.insert(
                    obj,
                    (
                        row.get::<_, i64>(1)?,
                        row.get::<_, bool>(2)?,
                        row.get::<_, bool>(3)?,
                    ),
                );
            }
            let generation = changes::position(tx)?.generation;
            let mut asking = Vec::new();
            for (at, obj) in all.into_iter().enumerate() {
                let Some(own) = scopes::mirrored(tx, obj)? else {
                    continue;
                };
                if !own.confirmed && but.contains(&obj) {
                    continue;
                }
                let (due, shut, pending) = dues.get(&obj).copied().unwrap_or_default();
                asking.push(Asking {
                    obj,
                    reads: Reads {
                        generation,
                        count: Some(own.reads),
                    },
                    theirs: own.theirs,
                    ours: own.ours,
                    restored: own.restored,
                    waits: due > 1,
                    only_erased: due == 5 && !own.restored,
                    named: at < first,
                    shut,
                    pending,
                    late: due == 2 && !own.restored && at >= first,
                    confirmed: own.confirmed,
                    conditions: conditions(tx, obj)?,
                });
            }
            Ok(asking)
        })
    }

    /// 一度も確かめていないTurnが、尋ね直す列に残っていて、そこから伝わるものに、読む相手へ送れるものがあるか。送れないものしか
    /// なければ、あることが分からないように、偽を返す（KBP-11）。`but` は数えない
    pub fn awaits(&self, own: Product, reader: &Reader, but: &[Obj]) -> Result<bool, StoreError> {
        self.read_until(self.deadline(), |tx| {
            let sql = format!(
                "SELECT key FROM scopes WHERE key >= ?1 AND key < ?2 AND {BUT}
                 AND checked_at = 0 AND (restored = 1 OR due & 1 OR ?4)"
            );
            let [first, last] = range(own);
            let mut found = tx.prepare_cached(&sql)?;
            let back = back(tx, own)?.is_some();
            let mut rows = found.query((first, last, keys(but), back))?;
            let mut all = Vec::new();
            while let Some(row) = rows.next()? {
                all.push(Obj::parse(&row.get::<_, String>(0)?).ok_or_else(broken)?);
            }
            let view = View::new(tx, reader);
            let told = scopes::told_by(tx, all)?;
            Ok(told.iter().any(|own| view.readable(own)))
        })
    }

    /// 読む相手に送れる記録を、最後に確かめた日時。初めは、まだ尋ね直していないもののうち、最も古いもの。送れないもののことは、返さない。
    /// `cited` なら、発端に使っただけのTurnを除く
    pub fn confirmed(
        &self,
        own: Product,
        reader: &Reader,
        cited: bool,
    ) -> Result<(Option<Time>, Option<Time>), StoreError> {
        self.read_until(self.deadline(), |tx| {
            let sql = "SELECT key, checked_at, restored = 1 OR due & 1 OR ?4 FROM scopes
                       WHERE key >= ?1 AND key < ?2 AND checked_at > 0
                         AND (NOT ?3 OR EXISTS (SELECT 1 FROM record_versions WHERE record = key))";
            let view = View::new(tx, reader);
            let mut found = tx.prepare_cached(sql)?;
            let [first, end] = range(own);
            let back = back(tx, own)?.is_some();
            let mut rows = found.query(params![first, end, cited, back])?;
            let (mut due, mut last) = (None::<Time>, None::<Time>);
            while let Some(row) = rows.next()? {
                let obj = Obj::parse(&row.get::<_, String>(0)?).ok_or_else(broken)?;
                let value = scopes::value(tx, obj)?.ok_or_else(broken)?;
                if !view.readable(&value) {
                    continue;
                }
                let at = Time(unsigned(row, 1)?);
                last = last.max(Some(at));
                if row.get(2)? {
                    due = Some(due.map_or(at, |own| own.min(at)));
                }
            }
            Ok((due, last))
        })
    }

    /// 相手が控えから戻ったか、読んだ所が分からないときに、今の位置 `to` から始め直す。今の位置を読めていなければ、読んだ所をなくす。覚えて
    /// いる記録のすべてを、まだ尋ね直していないものにし、手前にある、消したことと公開範囲の変化は、初めから読むものにする
    /// （[`Self::look_back`]）。`from` から動いていれば、何も変えずに偽を返す
    pub fn restart(
        &self,
        own: Product,
        from: Option<Position>,
        to: Option<Position>,
    ) -> Result<bool, ChangeError> {
        self.light(|tx| {
            if position(tx, own)? != from {
                return Ok(false);
            }
            begin_again(tx, own, to)?;
            Ok(true)
        })
    }

    /// 通常の変化も、続きや値を尋ねる前に印を残す。位置は、値と一緒に進める
    pub fn note_page(
        &self,
        own: Product,
        from: Position,
        (pending, erased): (&[Obj], &[(Used, Time)]),
    ) -> Result<bool, ChangeError> {
        self.light(|tx| {
            if position(tx, own)? != Some(from) {
                return Ok(false);
            }
            mark_page(tx, pending, erased, false)?;
            Ok(true)
        })
    }

    /// 相手が控えから戻った後、初めから読んだ変化の、`from` の後の一続きを取り込む。`shut` は公開範囲を変えた記録、`erased` は本文を消した
    /// 記録と版と日時。どちらも尋ね直すものにするだけで、値と抜粋は、[`Self::follow`] が変える。`next` は、次に読む所。読み終えたら `None`。
    /// 間に別の読み取りが進んだか、相手がまた戻っていれば、何も変えずに偽を返す
    pub fn look_back(
        &self,
        own: Product,
        from: Position,
        next: Option<u64>,
        (shut, erased): (&[Obj], &[(Used, Time)]),
    ) -> Result<bool, ChangeError> {
        self.light(|tx| {
            let now = position(tx, own)?.map(|own| own.generation);
            if (now, back(tx, own)?) != (Some(from.generation), Some(from.seq)) {
                return Ok(false);
            }
            mark_page(tx, shut, erased, true)?;
            let sql = "UPDATE positions SET back = ?2 WHERE product = ?1";
            let next = next.map(i64::try_from).transpose().map_err(|_| broken())?;
            write(tx, sql, (own.name(), next))?;
            Ok(true)
        })
    }

    /// 読んだ変化を、値、様子、印、位置とも、一つの取引で保存する。間に別の読み取りが位置を進めたか、値を読んでいれば、何も変えずに
    /// `None` を返す。人やエージェントの操作ではないので、操作した人は [`Self::reread`] と同じになる
    pub fn follow(
        &self,
        op: Ulid,
        at: Time,
        own: &Followed,
    ) -> Result<Option<Vec<Warning>>, ChangeError> {
        let done = match own.is_change() {
            true => self
                .locked(op, at, false, |tx| own.save(tx, op, at, &self.backups))
                .map(|own| own.1),
            false => self
                .light(|tx| own.save(tx, op, at, &self.backups))
                .map(|_| Vec::new()),
        };
        match done {
            Err(ChangeError::Again) => Ok(None),
            done => done.map(Some),
        }
    }
}

impl Now<'_> {
    /// 相手の世代が同じでも、[`Store::restart`] と同じに、位置 `to` から始め直す。この操作と一緒に確定する。覚えている記録がなければ、何もしない。
    /// `to` を尋ねる前に読んでいた `from` から動いていれば、間に読んだことを忘れるので、[`ChangeError::Again`] で返す
    pub fn restart(
        &self,
        own: Product,
        from: Option<Position>,
        to: Position,
    ) -> Result<(), ChangeError> {
        if !holds(self.tx, own)? {
            return Ok(());
        }
        if position(self.tx, own)? != from {
            return Err(ChangeError::Again);
        }
        Ok(begin_again(self.tx, own, Some(to))?)
    }

    /// 挙げられた記録を、この操作で使うものとして覚える。初めて使うものは、尋ねた値で入れる。使えるかは、見ない。断る操作では、一緒に
    /// 取り消される。
    ///
    /// 尋ねる前に控えた位置から動いていれば、間の変化を、まだ使っていない記録のものとして読み飛ばされたかもしれないので、
    /// [`ChangeError::Again`] で返す
    pub fn use_records<'a>(
        &self,
        refs: impl IntoIterator<Item = &'a Ref>,
        looked: &Records,
    ) -> Result<(), ChangeError> {
        let used: BTreeSet<Used> = refs.into_iter().flat_map(Used::all).collect();
        let products: BTreeSet<Product> =
            used.iter().filter_map(|own| Product::of(own.obj)).collect();
        for own in products {
            let Some(at) = looked.positions.get(&own) else {
                continue;
            };
            match position(self.tx, own)? {
                Some(now) if now == *at => {}
                None if !holds(self.tx, own)? => move_to(self.tx, own, *at)?,
                _ => return Err(ChangeError::Again),
            }
        }
        for used in used {
            let answer = looked.answers.get(&used);
            if !scopes::is_confirmed(self.tx, used.obj)? {
                let at = Product::of(used.obj).and_then(|own| looked.positions.get(&own));
                let (Some(value), Some(at)) = (answer.and_then(Answer::value), at) else {
                    continue;
                };
                if scopes::value(self.tx, used.obj)?.is_some() {
                    // 尋ねている間に、別の `kbp` が発端に使った。それが書いたものへ伝えるために、尋ね直す
                    return Err(ChangeError::Again);
                }
                let mut values = Values::new(self.tx, self.op.to_string(), millis(self.at)?);
                values.begin(used.obj, value.clone(), Some(at.generation))?;
            }
            let known = conditions(self.tx, used.obj)?;
            if known.iter().any(|own| own.0 == used.version) {
                continue;
            }
            let told = answer.and_then(Answer::told);
            let own = told.map(|own| own.condition.clone());
            let own = own.unwrap_or_else(|| Condition::only(Status::Unread));
            put(self.tx, &used, &own, false)?;
            if own.status == Status::Unread {
                // 様子を、次に読むときに尋ねる
                let sql = "UPDATE scopes SET due = due | 1 WHERE key = ?1";
                write(self.tx, sql, [used.obj.to_string()])?;
            }
        }
        Ok(())
    }
}
