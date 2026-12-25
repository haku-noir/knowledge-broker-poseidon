//! 照合に使う語と知識を読む所。

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::change::State;
use kbp_rules::knowledge::{Impact, Support, Work};
use kbp_rules::matching::{Condition, Dictionary, KINDS, Synonym, Word};
use kbp_rules::objects::{Kind, Obj};
use rusqlite::Transaction;
use unicode_normalization::UnicodeNormalization;

use crate::change::{broken, write};
use crate::revs::Revised;
use crate::{Found, StoreError, View};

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

/// 変更案の版 `of` にある同義語を、辞書に入れるか、外す
pub(crate) fn teach(tx: &Transaction, of: Obj, on: bool, op: &str) -> Result<(), StoreError> {
    let key = (of.id().to_string(), of.part());
    let sql = "SELECT n FROM proposal_texts WHERE id = ?1 AND version = ?2 AND field = 'synonym'";
    let mut found = tx.prepare_cached(sql)?;
    let all = found.query_map((&key.0, key.1), |row| row.get(0))?;
    let sql = match on {
        true => "INSERT INTO topic_words(proposal, version, n, op_id) VALUES (?1, ?2, ?3, ?4)",
        false => "UPDATE topic_words SET removed = ?4 WHERE (proposal, version, n) = (?1, ?2, ?3)",
    };
    for n in all.collect::<Result<Vec<u32>, _>>()? {
        write(tx, sql, (&key.0, key.1, n, op))?;
    }
    Ok(())
}

impl View<'_> {
    /// 照らす相手のすべて。読む相手に送れないものは、入れない。一度だけ読む
    pub fn dictionary(&self) -> Result<&Dictionary, StoreError> {
        if let Some(own) = self.words.get() {
            return Ok(own);
        }
        let own = self.whole_dictionary(None)?;
        Ok(self.words.get_or_init(|| own))
    }

    /// 辞書の同義語を、語の文字の順に
    fn synonyms(&self) -> Result<Vec<Synonym>, StoreError> {
        let sql = "SELECT 'kbp:proposal/' || proposal || '@' || w.version, topic.body, word.body
                   FROM topic_words AS w
                   JOIN proposal_texts AS s ON (s.id, s.version, s.field, s.n)
                     = (proposal, w.version, 'synonym', w.n)
                   JOIN proposal_texts AS t ON (t.id, t.version, t.field, t.n)
                     = (proposal, w.version, 'topic', s.topic)
                   JOIN texts AS word ON word.id = s.body
                   JOIN texts AS topic ON topic.id = t.body
                   WHERE removed IS NULL ORDER BY word.body, proposal, w.version, w.n";
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([])?;
        let (mut all, mut values) = (Vec::new(), BTreeMap::new());
        while let Some(row) = rows.next()? {
            let of = Obj::parse(&row.get::<_, String>(0)?).ok_or_else(broken)?;
            if let Entry::Vacant(own) = values.entry(of) {
                own.insert(match self.pass(of, |value| Ok(value.ai))? {
                    Found::Shown(ai) => Some(ai),
                    _ => None,
                });
            }
            let Some(ai) = &values[&of] else {
                continue;
            };
            all.push(Synonym {
                topic: even(&row.get::<_, String>(1)?),
                word: word(row.get(2)?),
                of,
                ai: ai.clone(),
            });
        }
        Ok(all)
    }

    /// `changed` があれば、知識は、それだけを入れる
    pub(crate) fn whole_dictionary(
        &self,
        changed: Option<&Revised>,
    ) -> Result<Dictionary, StoreError> {
        let only = changed.map(|own| own.all(Kind::Knowledge).collect::<BTreeSet<_>>());
        let mut all = Dictionary {
            synonyms: self.synonyms()?,
            ..Dictionary::default()
        };
        let mut found = self
            .tx
            .prepare_cached("SELECT work, word FROM work_words ORDER BY work, n")?;
        let mut rows = found.query([])?;
        while let Some(row) = rows.next()? {
            let work = Work::from_name(&row.get::<_, String>(0)?).ok_or_else(broken)?;
            all.works.push((work, word(row.get(1)?)));
        }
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
        // 知識ごとに問い合わせると、件数が多いときに遅い。どちらも、主キーの順
        for sql in [
            "SELECT v.id, version, v.kind, body FROM version_words AS v
             JOIN texts ON texts.id = word ORDER BY v.id, version, v.kind, n",
            "SELECT id, version, 'work', work FROM version_works ORDER BY id, version, n",
        ] {
            let mut found = self.tx.prepare_cached(sql)?;
            let mut rows = found.query([])?;
            while let Some(row) = rows.next()? {
                let Some(own) = known.get_mut(&(row.get(0)?, row.get(1)?)) else {
                    continue;
                };
                let text = row.get(3)?;
                match &*row.get::<_, String>(2)? {
                    "topic" => own.topics.push(word(text)),
                    "cue" => own.cues.push(word(text)),
                    _ => own.works.push(Work::from_name(&text).ok_or_else(broken)?),
                }
            }
        }
        all.known = known.into_values().collect();
        Ok(all)
    }
}
