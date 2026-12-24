//! 照合に使う語と知識を読む所。

use std::collections::BTreeMap;

use kbp_rules::knowledge::{Impact, Support, Work};
use kbp_rules::matching::{Condition, Dictionary, KINDS, Word};
use kbp_rules::objects::Obj;
use rusqlite::Transaction;
use unicode_normalization::UnicodeNormalization;

use crate::change::{broken, write};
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

impl View<'_> {
    /// 照らす相手のすべて。読む相手に送れないものは、入れない
    pub fn dictionary(&self) -> Result<Dictionary, StoreError> {
        let mut all = Dictionary::default();
        let mut found = self
            .tx
            .prepare_cached("SELECT work, word FROM work_words ORDER BY work, n")?;
        let mut rows = found.query([])?;
        while let Some(row) = rows.next()? {
            let work = Work::from_name(&row.get::<_, String>(0)?).ok_or_else(broken)?;
            all.works.push((work, word(row.get(1)?)));
        }
        let sql = "SELECT 'kbp:knowledge/' || id || '@' || max(version), support, impact,
                          env_note IS NOT NULL
                   FROM knowledge JOIN knowledge_versions USING (id)
                   WHERE state = 'current' GROUP BY id";
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([])?;
        // 送れるものだけが入る。語は、ここにある版の分だけを足す
        let mut known = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let obj = Obj::parse(&row.get::<_, String>(0)?).ok_or_else(broken)?;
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
