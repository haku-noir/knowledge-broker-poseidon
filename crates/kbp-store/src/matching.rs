//! 照合に使う語と知識を読む所。

use std::borrow::Cow;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use kbp_rules::change::State;
use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::{Impact, Support, Work};
use kbp_rules::matching::{Axis, Condition, Dictionary, KINDS, Synonym, Word};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::redact::is_marked;
use kbp_rules::review::Left;
use kbp_rules::visibility::{Ai, Reader, Scope};
use rusqlite::{Connection, Transaction};
use unicode_normalization::{UnicodeNormalization, is_nfc};

use crate::change::{broken, id, write};
use crate::revs::Revised;
use crate::scopes::{self, Values};
use crate::{Found, StoreError, View, proposal};

/// 比べるために、文字をそろえる：NFKCの後に、小文字にする
pub fn even(text: &str) -> String {
    // 多くの語は、そろえなくても変わらない文字だけでできている
    let same =
        |own| matches!(own, '\u{20}'..='\u{7e}' | 'ぁ'..='ゖ' | 'ァ'..='ー' | '一'..='\u{9fff}');
    match text.chars().all(same) {
        true => text.to_lowercase(),
        false => text.nfkc().collect::<String>().to_lowercase(),
    }
}

/// パスと型を比べるために、NFCにそろえる
pub fn nfc(text: &str) -> Cow<'_, str> {
    match is_nfc(text) {
        true => text.into(),
        false => text.nfc().collect(),
    }
}

pub fn word(word: String) -> Word {
    let even = even(&word);
    Word { word, even }
}

/// 作業の種類を拾う、初めの語を入れる
pub(crate) fn fill(tx: &Transaction) -> Result<(), StoreError> {
    for kind in &KINDS {
        for (own, at) in kind.words().zip(1_u32..) {
            let sql = "INSERT INTO work_words(work, n, word) VALUES (?1, ?2, ?3)";
            write(tx, sql, (kind.work.name(), at, own))?;
        }
    }
    Ok(())
}

/// 変更案で足した語の行と、結ぶ先
struct Taught {
    of: Obj,
    n: u32,
    /// 対象の語も、書かれたまま
    to: Axis,
    word: String,
}

impl Taught {
    /// 照合に使うか。消した跡は、消す前と同じ語とも、ほかの跡と同じ語とも見ない
    fn is_used(&self) -> bool {
        let topic = matches!(&self.to, Axis::Topic(own) if is_marked(own));
        !topic && !is_marked(&self.word)
    }
}

/// `topic_words` のうち、`filter` に当たる行を、語の文字の順に。`key` は、その中の `?1`
fn taught(conn: &Connection, filter: &str, key: &[&str]) -> Result<Vec<Taught>, StoreError> {
    let sql = format!(
        "SELECT proposal, w.version, w.n, s.work, topic.body, word.body
         FROM topic_words AS w
         JOIN proposal_texts AS s ON (s.id, s.version, s.field, s.n)
           = (proposal, w.version, 'synonym', w.n)
         JOIN texts AS word ON word.id = s.body
         LEFT JOIN proposal_texts AS t ON (t.id, t.version, t.field, t.n)
           = (proposal, w.version, 'topic', s.topic)
         LEFT JOIN texts AS topic ON topic.id = t.body
         WHERE {filter} ORDER BY word.body, proposal, w.version, w.n"
    );
    let mut found = conn.prepare_cached(&sql)?;
    let mut rows = found.query(rusqlite::params_from_iter(key))?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let to = match row.get::<_, Option<String>>(3)? {
            Some(own) => Axis::Work(Work::from_name(&own).ok_or_else(broken)?),
            None => Axis::Topic(row.get(4)?),
        };
        all.push(Taught {
            of: Obj::new(Kind::Proposal, id(row, 0)?, row.get(1)?).ok_or_else(broken)?,
            n: row.get(2)?,
            to,
            word: row.get(5)?,
        });
    }
    Ok(all)
}

/// 行を外すか、`op` がなければ戻す
fn turn(tx: &Transaction, all: &[Taught], op: Option<&str>) -> Result<(), StoreError> {
    for own in all {
        let sql = "UPDATE topic_words SET removed = ?4 WHERE (proposal, version, n) = (?1, ?2, ?3)";
        let key = (own.of.id().to_string(), own.of.part(), own.n, op);
        write(tx, sql, key)?;
    }
    Ok(())
}

/// 作業の種類の、初めの語。`filter` は [`taught`] と同じ
fn first(conn: &Connection, filter: &str, key: &[&str]) -> Result<Vec<First>, StoreError> {
    let sql = format!("SELECT work, n, word FROM work_words WHERE {filter} ORDER BY work, n");
    let mut found = conn.prepare_cached(&sql)?;
    let mut rows = found.query(rusqlite::params_from_iter(key))?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let work = Work::from_name(&row.get::<_, String>(0)?).ok_or_else(broken)?;
        all.push((work, row.get(1)?, row.get(2)?));
    }
    Ok(all)
}

/// 種類と、何番目か、語
type First = (Work, u32, String);

fn turn_first(tx: &Transaction, all: &[First], op: Option<&str>) -> Result<(), StoreError> {
    for (work, n, _) in all {
        let sql = "UPDATE work_words SET removed = ?3 WHERE (work, n) = (?1, ?2)";
        write(tx, sql, (work.name(), n, op))?;
    }
    Ok(())
}

/// 変更案の版 `of` にある足す語を、辞書に入れる
pub(crate) fn teach(tx: &Transaction, of: Obj, op: &str) -> Result<(), StoreError> {
    let key = (of.id().to_string(), of.part());
    let sql = "SELECT n FROM proposal_texts WHERE id = ?1 AND version = ?2 AND field = 'synonym'";
    let mut found = tx.prepare_cached(sql)?;
    let all = found.query_map((&key.0, key.1), |row| row.get(0))?;
    for n in all.collect::<Result<Vec<u32>, _>>()? {
        let sql = "INSERT INTO topic_words(proposal, version, n, op_id) VALUES (?1, ?2, ?3, ?4)";
        write(tx, sql, (&key.0, key.1, n, op))?;
    }
    Ok(())
}

/// [`teach`] で入れた語のうち、まだあるものを外す
pub(crate) fn unteach(tx: &Transaction, of: Obj, op: &str) -> Result<(), StoreError> {
    let mut all = taught(
        tx,
        "removed IS NULL AND proposal = ?1",
        &[&of.id().to_string()],
    )?;
    all.retain(|own| own.of == of);
    turn(tx, &all, Some(op))
}

/// 変更案の版 `of` の外す語の結び付きを、送れない変更案が足したものも含めて、すべて外す
pub(crate) fn unlearn(tx: &Transaction, of: Obj, op: &str) -> Result<(), StoreError> {
    let own = proposal::version(tx, of)?.own;
    let key = |(to, word): (&Axis, &str)| match to {
        Axis::Topic(topic) => (Axis::Topic(even(topic)), even(word)),
        Axis::Work(_) => (to.clone(), even(word)),
    };
    let cuts: BTreeSet<_> = own.cuts().map(key).collect();
    let mut all = taught(tx, "removed IS NULL", &[])?;
    all.retain(|own| own.is_used() && cuts.contains(&key((&own.to, &own.word))));
    turn(tx, &all, Some(op))?;
    let mut all = first(tx, "removed IS NULL", &[])?;
    all.retain(|own| cuts.contains(&(Axis::Work(own.0), even(&own.2))));
    turn_first(tx, &all, Some(op))
}

/// 変更案の版 `of` の採用が外した行のうち、取り消すと戻るもの。足した採用が取り消されていれば、戻さない
fn gone(conn: &Connection, op: &str) -> Result<Vec<Taught>, StoreError> {
    let filter = "removed = ?1 AND NOT EXISTS (
        SELECT 1 FROM decisions AS d JOIN decision_reviews ON decision = d.id
        WHERE d.op_id = w.op_id AND restored = 1)";
    taught(conn, filter, &[op])
}

/// [`unlearn`] で外したものを戻す
pub(crate) fn relearn(tx: &Transaction, of: Obj) -> Result<(), StoreError> {
    let sql =
        "SELECT op_id FROM decisions WHERE (proposal, version, result) = (?1, ?2, 'accepted')";
    let key = (of.id().to_string(), of.part());
    let op: String = tx.query_row(sql, key, |row| row.get(0))?;
    turn(tx, &gone(tx, &op)?, None)?;
    turn_first(tx, &first(tx, "removed = ?1", &[&op])?, None)
}

/// この操作で変更案の版が新しく不可になり、その同義語で出なくなる知識と、その版。同じ相手にまだ送れる、影響が「大」のものだけ
pub(crate) fn muted(tx: &Transaction, values: &Values) -> Result<Vec<(Ulid, Obj)>, StoreError> {
    let (mut all, mut known) = (Vec::new(), None);
    let changed = values.own().into_iter();
    for of in changed.filter(|own| own.kind() == Kind::Proposal) {
        let now = scopes::value(tx, of)?.ok_or_else(broken)?;
        let denied = values.before(of).map(|was| now.denied_since(was).ai);
        let Some(denied) = denied.filter(|own| *own != Ai::OPEN) else {
            continue;
        };
        let words = taught(
            tx,
            "removed IS NULL AND proposal = ?1",
            &[&of.id().to_string()],
        )?;
        let topics = words.iter().filter(|own| own.of == of && own.is_used());
        let topics = topics.filter_map(|own| match &own.to {
            Axis::Topic(own) => Some(even(own)),
            Axis::Work(_) => None,
        });
        let topics: BTreeSet<String> = topics.collect();
        if topics.is_empty() {
            continue;
        }
        let known = match &known {
            Some(own) => own,
            None => known.insert(View::new(tx, &Reader::Human).whole_dictionary(None)?.known),
        };
        let lost = known.iter().filter(|own| {
            let mut words = own.topics.iter();
            let uses = own.impact == Impact::High && words.any(|own| topics.contains(&own.even));
            uses && own.ai.combine(&denied) != own.ai
        });
        all.extend(lost.map(|own| (own.obj.id(), of)));
    }
    Ok(all)
}

/// `words` の変更案の版 `of` を、操作 `op` で採用した後の、戻せない訳
pub(crate) fn left(view: &View, of: Obj, op: &str) -> Result<Vec<Left>, StoreError> {
    let sql = "SELECT 1 FROM topic_words WHERE op_id = ?1 AND removed IS NOT NULL";
    let cut = view.tx.prepare_cached(sql)?.exists([op])?;
    let mut all = View::new(view.tx, &Reader::Human).whole_dictionary(None)?;
    // 自分が足した語は、一緒に外す
    all.synonyms.retain(|own| own.of != of);
    let back = gone(view.tx, op)?.into_iter().filter(Taught::is_used);
    let taken = { back }.any(|own| match own.to {
        Axis::Topic(topic) => {
            let (topic, tied) = (even(&topic), all.tied(&word(own.word)));
            tied.iter().any(|own| own.topic.even != topic)
        }
        Axis::Work(_) => false,
    });
    let all = [(cut, Left::WordGone), (taken, Left::WordTaken)];
    let all = all.into_iter().filter(|own| own.0);
    Ok(all.map(|own| own.1).collect())
}

impl View<'_> {
    /// 照らす相手のすべて。読む相手に送れないものは、入れない。返している1件の値ごとに、一度だけ読む
    pub fn dictionary(&self) -> Result<Rc<Dictionary>, StoreError> {
        let item = self.item();
        if let Some(own) = self.words.borrow().get(&item) {
            return Ok(own.clone());
        }
        let own = Rc::new(self.whole_dictionary(None)?);
        self.words.borrow_mut().insert(item, own.clone());
        Ok(own)
    }

    /// 変更案で足した、同義語と、作業の種類を拾う語を、語の文字の順に。`index` で、件の外なら、どの相手にも送れるものだけにする。
    /// 当たったことから、語の結び付きが分かるため
    fn taught(&self) -> Result<[Vec<Synonym>; 2], StoreError> {
        let mut values = BTreeMap::new();
        let [mut topics, mut works] = [Vec::new(), Vec::new()];
        let all = taught(self.tx, "removed IS NULL", &[])?.into_iter();
        for own in all.filter(Taught::is_used) {
            if let Entry::Vacant(to) = values.entry(own.of) {
                let found = self.within(&Scope::OPEN, || self.pass(own.of, |value| Ok(value.ai)));
                to.insert(match found? {
                    Found::Shown(ai) => Some(ai),
                    _ => None,
                });
            }
            let Some(ai) = &values[&own.of] else {
                continue;
            };
            let (all, topic) = match own.to {
                Axis::Topic(own) => (&mut topics, even(&own)),
                Axis::Work(own) => (&mut works, own.name().into()),
            };
            all.push(Synonym {
                topic,
                word: word(own.word),
                of: own.of,
                ai: ai.clone(),
            });
        }
        Ok([topics, works])
    }

    /// 変更案で足した同義語
    pub(crate) fn synonyms(&self) -> Result<Vec<Synonym>, StoreError> {
        let [own, _] = self.taught()?;
        Ok(own)
    }

    /// 消した跡を含む語は、入れない。対象の語がすべて消えた知識は、改訂するまで照合に出さない。`changed` があれば、知識は、
    /// それだけを入れる
    pub(crate) fn whole_dictionary(
        &self,
        changed: Option<&Revised>,
    ) -> Result<Dictionary, StoreError> {
        let only = changed.map(|own| own.all(Kind::Knowledge).collect::<BTreeSet<_>>());
        let [synonyms, taught] = self.taught()?;
        let works = first(self.tx, "removed IS NULL", &[])?.into_iter();
        let mut all = Dictionary {
            works: works.map(|own| (own.0, word(own.2))).collect(),
            taught,
            synonyms,
            ..Dictionary::default()
        };
        let sql = "SELECT 'kbp:knowledge/' || id || '@' || max(version), support, impact,
                          env_note IS NOT NULL, state
                   FROM knowledge JOIN knowledge_versions USING (id) GROUP BY id";
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([])?;
        // 送れるものだけが入る。語は、ここにある版の分だけを足す
        let mut known = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let obj = Obj::parse(&row.get::<_, String>(0)?).ok_or_else(broken)?;
            if only.as_ref().is_some_and(|own| !own.contains(&obj.id())) {
                continue;
            }
            // この操作で決まった有効性は、まだ書いていない
            let end = changed.and_then(|own| own.end(Kind::Knowledge, obj.id()));
            let state = match end {
                Some((state, _)) => Some(state),
                None => State::from_name(&row.get::<_, String>(4)?),
            };
            if state != Some(State::Current) {
                continue;
            }
            let own = self.pass(obj, |value| {
                Ok(Condition {
                    obj,
                    ai: value.ai,
                    topics: Vec::new(),
                    cues: Vec::new(),
                    works: Vec::new(),
                    env: row.get(3)?,
                    impact: Impact::from_name(&row.get::<_, String>(2)?).ok_or_else(broken)?,
                    support: Support::from_name(&row.get::<_, String>(1)?).ok_or_else(broken)?,
                })
            })?;
            if let Found::Shown(own) = own {
                known.insert((obj.id().to_string(), obj.part()), own);
            }
        }
        let mut lost = BTreeSet::new();
        // 知識ごとに問い合わせると、件数が多いときに遅い。どちらも、主キーの順
        for sql in [
            "SELECT v.id, version, v.kind, body FROM version_words AS v
             JOIN texts ON texts.id = word ORDER BY v.id, version, v.kind, n",
            "SELECT id, version, 'work', work FROM version_works ORDER BY id, version, n",
        ] {
            let mut found = self.tx.prepare_cached(sql)?;
            let mut rows = found.query([])?;
            while let Some(row) = rows.next()? {
                let key = (row.get(0)?, row.get(1)?);
                let Some(own) = known.get_mut(&key) else {
                    continue;
                };
                let text: String = row.get(3)?;
                match &*row.get::<_, String>(2)? {
                    "topic" if is_marked(&text) => _ = lost.insert(key),
                    "cue" if is_marked(&text) => {}
                    "topic" => own.topics.push(word(text)),
                    "cue" => own.cues.push(word(text)),
                    _ => own.works.push(Work::from_name(&text).ok_or_else(broken)?),
                }
            }
        }
        known.retain(|key, own| !own.topics.is_empty() || !lost.contains(key));
        all.known = known.into_values().collect();
        Ok(all)
    }
}
