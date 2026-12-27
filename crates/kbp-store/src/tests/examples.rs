//! 照合例を、規則の部品を使わない素朴な照合で試し、採用と取り消しの結果と比べる。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::visibility::Reader;

use super::scopes::{rows, rows_of};
use super::*;

/// 有効な知識の、外していない例ごとの、持っている知識と、期待どおりか。試験の語は、文字をそろえなくてよいものだけでできている
pub fn holding(store: &Store) -> Held {
    // 種類は、語ではなく、文に種類の語があれば合う
    let newest = "w.version = (SELECT max(version) FROM knowledge_versions AS n WHERE n.id = w.id)";
    let sql = [
        "SELECT concat_ws('|', id, impact, support, env_note IS NULL)
         FROM knowledge_versions AS w JOIN knowledge USING (id) WHERE state = 'current' AND ",
        "SELECT concat_ws('|', w.id, kind, body) FROM version_words AS w
         JOIN texts ON texts.id = word WHERE ",
        "SELECT concat_ws('|', w.id, 'work', k.word) FROM version_works AS w
         JOIN (SELECT work, word FROM work_words WHERE removed IS NULL UNION ALL
               SELECT p.work, texts.body FROM topic_words AS w JOIN proposal_texts AS p
                 ON (p.id, p.version, p.field, p.n) = (w.proposal, w.version, 'synonym', w.n)
               JOIN texts ON texts.id = p.body WHERE removed IS NULL AND p.work IS NOT NULL
         ) AS k USING (work) WHERE ",
    ];
    let synonyms = "SELECT concat_ws('|', t.body, s.body) FROM topic_words AS w
         JOIN proposal_texts AS a
           ON (a.id, a.version, a.field, a.n) = (w.proposal, w.version, 'synonym', w.n)
         JOIN proposal_texts AS b ON (b.id, b.version, b.field, b.n) = (a.id, a.version, 'topic', a.topic)
         JOIN texts AS s ON s.id = a.body JOIN texts AS t ON t.id = b.body WHERE removed IS NULL";
    let examples = "SELECT concat_ws('|', e.id, knowledge, field, body) FROM examples AS e
         JOIN texts USING (id) JOIN knowledge AS k ON k.id = knowledge
         WHERE removed IS NULL AND state = 'current'";
    // 何度も呼ぶので、一度だけ開く
    let read = store.view(&Reader::Human, |view| {
        let split = |sql: &str| -> Vec<Vec<String>> {
            let all = rows_of(view.tx, sql).into_iter();
            all.map(|own| own.split('|').map(Into::into).collect())
                .collect()
        };
        let sql = sql.map(|own| split(&format!("{own}{newest}")));
        Ok((sql, split(synonyms), split(examples)))
    });
    let ([known, words, works], synonyms, examples) = read.unwrap();
    let known = known.iter().map(|row| {
        let mine = |all: &[Vec<String>], kind: &str| -> BTreeSet<String> {
            let all = all.iter().filter(|one| one[0] == row[0] && one[1] == kind);
            let all = all.map(|one| one[2].clone());
            // 消した跡のある語は、使わない
            all.filter(|own| !own.contains("［消去］")).collect()
        };
        let words = [mine(&words, "topic"), mine(&words, "cue")];
        (row, words, mine(&works, "work"))
    });
    // 対象の語がすべて消えた知識は、照合に出ない
    let gone = |own: &Vec<String>, kind| {
        let mut all = words
            .iter()
            .filter(|one| one[0] == own[0] && one[1] == kind)
            .peekable();
        all.peek().is_some() && all.all(|one| one[2].contains("［消去］"))
    };
    let known: Vec<_> = known.filter(|own| !gone(own.0, "topic")).collect();
    let examples = examples
        .iter()
        .filter(|own| !own[3].contains("［消去］") && known.iter().any(|one| one.0[0] == own[1]));
    let tried = examples.map(|own| {
        let text = &own[3];
        let mut found: Vec<_> = Vec::new();
        for (row, [topics, cues], works) in &known {
            let hit = |topic: &&String| {
                let more = synonyms.iter().filter(|one| one[0] == **topic);
                let mut more = more.filter(|one| !one[1].contains("［消去］"));
                text.contains(*topic) || more.any(|one| text.contains(&one[1]))
            };
            let topics = topics.iter().filter(hit).count();
            let cues = cues.iter().filter(|own| text.contains(*own)).count();
            if topics + cues == 0 {
                continue;
            }
            let work = works.iter().any(|own| text.contains(own));
            let full = topics > 0 && (work || works.is_empty()) && row[3] == "1";
            let support = ["confirmed", "hypothesis", "refuted"];
            let support = support.iter().position(|own| *own == row[2]);
            let size = usize::MAX - topics - cues - usize::from(work);
            found.push((!full, row[1] != "high", size, support, &row[0]));
        }
        found.sort();
        let at = found.iter().position(|one| *one.4 == own[1]);
        let ok = match &*own[2] {
            "show" => at.is_some_and(|at| at < 10),
            _ => at.is_none(),
        };
        (own[0].clone(), (own[1].clone(), ok))
    });
    tried.collect()
}

type Held = BTreeMap<String, (String, bool)>;

/// 前に通っていて、後で外れた例を持つ、有効な知識
pub fn fallen(before: &Held, after: &Held) -> BTreeSet<String> {
    let bad = after.iter().filter(|own| !own.1.1);
    let bad = bad.filter(|(id, _)| before.get(*id).is_none_or(|own| own.1));
    bad.map(|own| own.1.0.clone()).collect()
}

/// KBP-14。採用の後に、通っていた例は、どれも通る。足した時点で外れているものを持つ知識には、印が付く
pub fn check_adopted(store: &Store, before: &Held, why: &str) {
    let after = holding(store);
    let kept = after.iter().filter(|own| before.contains_key(own.0));
    for (id, own) in kept {
        assert!(own.1 || !before[id].1, "{why}: {id}");
    }
    check_marked(store, before, &after, why);
}

/// 新しく外れた例を持つ知識に、消していない印がある
pub fn check_marked(store: &Store, before: &Held, after: &Held, why: &str) {
    let marked = "SELECT knowledge FROM review_marks WHERE kind = 'example' AND cleared IS NULL";
    let marked: BTreeSet<_> = rows(store, marked).into_iter().collect();
    let fallen = fallen(before, after);
    assert!(fallen.is_subset(&marked), "{why}: {fallen:?} {marked:?}");
}
