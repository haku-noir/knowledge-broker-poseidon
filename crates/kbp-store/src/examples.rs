//! 知識に付いた照合例（`docs/detail.md` の5章「照合例」）の、読み込みと保存と、採用の前と後で試す所。
//!
//! 採用と取り消しは、DBに当てた後、確定する前に、読む相手によらず全部で試す。`proposal check` のように何も残さない所では、
//! もしもの辞書を組み立て、読む相手に送れる知識、語、例だけで試す。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::cause::Cause;
use kbp_rules::change::{Change, State};
use kbp_rules::decision::Needed;
use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::{Impact, Support};
use kbp_rules::mark::Mark;
use kbp_rules::matching::{Axis, Condition, Dictionary, Example, Index, Side, Synonym};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::{Action, Proposal, Seen};
use kbp_rules::redact::is_marked;
use kbp_rules::trial::{Case, Fallen, Tried, refusal, trial};
use kbp_rules::visibility::{Ai, Reader, Scope};
use rusqlite::{Connection, OptionalExtension, Row, Transaction};

use crate::change::{Work, broken, id, words, write};
use crate::{Apart, ChangeError, Found, StoreError, View, even, knowledge, scopes, word};

/// 例と、足した変更案の版
fn read(row: &Row) -> Result<(Example, Obj), StoreError> {
    let own = Example {
        id: id(row, 0)?,
        side: Side::from_name(&row.get::<_, String>(1)?).ok_or_else(broken)?,
        text: row.get(2)?,
    };
    let of = Obj::parse(&row.get::<_, String>(3)?).ok_or_else(broken)?;
    Ok((own, of))
}

/// 知識の、外していない例を、足した順に。読む相手によらず、全部を入れる
fn rows(conn: &Connection, own: Ulid) -> Result<Vec<(Example, Obj)>, StoreError> {
    let sql = "SELECT e.id, field, body, obj FROM examples AS e JOIN texts USING (id)
               WHERE knowledge = ?1 AND removed IS NULL ORDER BY e.id";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query([own.to_string()])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        all.push(read(row)?);
    }
    Ok(all)
}

/// [`rows`] の、例だけ
pub(crate) fn all(conn: &Connection, own: Ulid) -> Result<Vec<Example>, StoreError> {
    Ok(rows(conn, own)?.into_iter().map(|own| own.0).collect())
}

/// 文 `own` を、知識の例にする
pub(crate) fn put(tx: &Transaction, of: Ulid, own: Ulid, op: &str) -> Result<(), StoreError> {
    let sql = "INSERT INTO examples(id, knowledge, op_id) VALUES (?1, ?2, ?3)";
    write(tx, sql, (own.to_string(), of.to_string(), op))
}

/// 例を外すか、`op` がなければ戻し、持っている知識を返す
pub(crate) fn turn(tx: &Transaction, own: Ulid, op: Option<&str>) -> Result<Ulid, StoreError> {
    let key = own.to_string();
    write(
        tx,
        "UPDATE examples SET removed = ?2 WHERE id = ?1",
        (&key, op),
    )?;
    let sql = "SELECT knowledge FROM examples WHERE id = ?1";
    tx.query_row(sql, [key], |row| Ok(id(row, 0)))?
}

/// 試す例と、それを示すのに要るもの
struct Kept {
    id: Ulid,
    case: Case,
    text: String,
    /// 足した変更案の版。まだ保存していない変更案の例なら `None`
    of: Option<Obj>,
}

/// 外していない例のうち、試すものの全部。消した跡を含むものは、試さない。`fresh` は、この操作で足すか戻した例
fn every(conn: &Connection, fresh: &BTreeSet<Ulid>) -> Result<Vec<Kept>, StoreError> {
    let sql = "SELECT e.id, field, body, obj, knowledge FROM examples AS e JOIN texts USING (id)
               WHERE removed IS NULL ORDER BY knowledge, e.id";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query([])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let (own, of) = read(row)?;
        if is_marked(&own.text) {
            continue;
        }
        let case = Case {
            knowledge: id(row, 4)?,
            side: own.side,
            even: even(&own.text),
            fresh: fresh.contains(&own.id),
        };
        all.push(Kept {
            id: own.id,
            case,
            text: own.text,
            of: Some(of),
        });
    }
    Ok(all)
}

fn cases(all: &[Kept]) -> Vec<Case> {
    all.iter().map(|own| own.case.clone()).collect()
}

/// 採用か、採用の取り消しなら、変更案の版と、採用か
fn adopted(changes: &[Change]) -> Option<(Obj, bool)> {
    changes.iter().find_map(|own| match own {
        Change::Decide(own) => own.adopted.as_ref().map(|_| (own.of, true)),
        Change::Review(own) => own.to.map(|_| (own.of, false)),
        _ => None,
    })
}

/// 作成者が一人で採用できる変更で足した例のうち、外れているもの。書き手に送れる知識と語だけで見る。例は何度でも足せるので、送れない
/// ものを使うと、印の付き方から言い当てられる（KBP-11）。書き手が採用したのでなければ、書き手に何を送れるかは分からないので、
/// 変更案の版 `of` を送れるどの相手にも送れるものだけで見る
fn missed<'a>(
    conn: &Connection,
    mut all: Dictionary,
    of: Obj,
    writer: Option<&Reader>,
    kept: &'a [Kept],
) -> Result<Vec<&'a Kept>, StoreError> {
    let written = scopes::value(conn, of)?.ok_or_else(broken)?.ai;
    let sent = |ai: &Ai| match writer {
        Some(own) => ai.readable_by(own),
        None => written.combine(ai) == written,
    };
    all.known.retain(|own| sent(&own.ai));
    all.synonyms.retain(|own| sent(&own.ai));
    all.taught.retain(|own| sent(&own.ai));
    let live: BTreeSet<Ulid> = all.known.iter().map(|own| own.obj.id()).collect();
    let index = Index::new(&all);
    let fresh = kept.iter().filter(|own| own.case.fresh);
    let missed = fresh.filter(|own| live.contains(&own.case.knowledge) && !index.holds(&own.case));
    Ok(missed.collect())
}

/// 例を試すことになる操作なら、当てる前の辞書
pub(crate) fn before(
    tx: &Transaction,
    changes: &[Change],
) -> Result<Option<Dictionary>, StoreError> {
    let matters = changes.iter().any(|own| {
        use Change::{Exemplify, Knowledge, Recall, Relearn, Teach, Unlearn, Unteach, Validity};
        matches!(
            own,
            Knowledge { .. }
                | Validity { .. }
                | Exemplify { .. }
                | Teach(_)
                | Unteach(_)
                | Unlearn(_)
                | Relearn(_)
                | Recall(_)
        )
    });
    let own = View::new(tx, &Reader::Human);
    let read = adopted(changes).filter(|_| matters);
    read.map(|_| own.whole_dictionary(None)).transpose()
}

/// すべてを当てた後に、全部の例を試す（KBP-14）。採用で、通っていた例か、作った知識の例が外れれば断る。どの例を試すかも、断るかも、
/// `reader` によらない。足した時点で外れている例（[`missed`]）と、取り消しで外れた例には、断らずに、見直しの印を付ける
pub(crate) fn examine(
    work: &mut Work,
    before: &Dictionary,
    changes: &[Change],
    reader: &Reader,
) -> Result<(), ChangeError> {
    let Some((of, adopts)) = adopted(changes) else {
        return Ok(());
    };
    let fresh = changes.iter().filter_map(|own| match own {
        Change::Exemplify { id, .. } | Change::Recall(id) => Some(*id),
        _ => None,
    });
    let all = every(work.tx, &fresh.collect())?;
    if all.is_empty() {
        return Ok(());
    }
    // 変わった知識だけを読み直す
    let mut after = View::new(work.tx, &Reader::Human).whole_dictionary(Some(&work.revised))?;
    let changed: BTreeSet<Ulid> = work.revised.all(Kind::Knowledge).collect();
    let same = before.known.iter();
    let same = same.filter(|own| !changed.contains(&own.obj.id()));
    after.known.extend(same.cloned());
    let faults = trial(before, &after, None, &cases(&all));
    let (mut fallen, mut hidden) = (Vec::new(), false);
    let ours = changes.iter().find_map(|own| match own {
        Change::Decide(own) => own.adopted.as_ref().and_then(|own| own.knowledge),
        _ => None,
    });
    let view = View::new(work.tx, reader);
    for (at, _) in faults.iter().filter(|own| adopts && own.1) {
        match view.fallen(&all[*at], ours)? {
            Some(own) => fallen.push(own),
            None => hidden = true,
        }
    }
    if let Some(own) = refusal(&fallen, hidden.then_some(reader)) {
        return Err(own.into());
    }
    let decided = changes.iter().find_map(|own| match own {
        Change::Decide(own) => Some((own.by_author, own.adopted.as_ref()?.needed)),
        _ => None,
    });
    let marked: Vec<&Kept> = match decided {
        Some((by_author, Needed::Author)) => {
            missed(work.tx, after, of, by_author.then_some(reader), &all)?
        }
        _ => {
            let marked = faults.iter().map(|(at, fell)| (&all[*at], fell));
            let marked = marked.filter(|(own, fell)| own.case.fresh || **fell);
            marked.map(|own| own.0).collect()
        }
    };
    let mut causes: BTreeMap<Ulid, BTreeSet<Cause>> = BTreeMap::new();
    for own in marked {
        let text = own.of.map_or(Cause::always(), Cause::one);
        let both = Cause::one(of).and(&text);
        causes.entry(own.case.knowledge).or_default().insert(both);
    }
    for (knowledge, causes) in causes {
        work.put(&Change::Mark {
            knowledge,
            kind: Mark::Example,
            causes: causes.into_iter().collect(),
            reason: None,
        })?;
    }
    Ok(())
}

/// `words` の変更案を採用したとしたときの辞書。`of` は、足した変更案の代わり
fn reworded(now: &Dictionary, own: &Proposal, of: Obj) -> Dictionary {
    let mut all = now.clone();
    let key = |(to, own): (&Axis, &str)| match to {
        Axis::Topic(to) => (false, even(to), even(own)),
        Axis::Work(to) => (true, to.name().into(), even(own)),
    };
    let cuts: BTreeSet<_> = own.cuts().map(key).collect();
    let kept = |work, own: &Synonym| {
        let (to, word) = (own.topic.clone(), own.word.even.clone());
        !cuts.contains(&(work, to, word))
    };
    all.synonyms.retain(|own| kept(false, own));
    all.taught.retain(|own| kept(true, own));
    all.works.retain(|(work, own)| {
        let own = (true, work.name().into(), own.even.clone());
        !cuts.contains(&own)
    });
    for own in own.adds() {
        let (work, topic, _) = key(own);
        let to = if work {
            &mut all.taught
        } else {
            &mut all.synonyms
        };
        let (word, ai) = (word(own.1.into()), Ai::OPEN);
        to.push(Synonym {
            topic,
            word,
            of,
            ai,
        });
    }
    all
}

/// 知識の変更案を採用したとしたときの辞書。知識 `id` の版の中身を、変更案のものにする
fn supposed(now: &Dictionary, own: &Proposal, id: Ulid) -> Result<Dictionary, StoreError> {
    let mut all = now.clone();
    let draft = &own.draft;
    let gone: BTreeSet<Ulid> = own
        .replaces
        .iter()
        .map(|own| own.id())
        .chain([id])
        .collect();
    all.known.retain(|own| !gone.contains(&own.obj.id()));
    let words = |own: &[String]| {
        let all = own.iter().filter(|own| !is_marked(own));
        all.map(|own| word(own.clone())).collect()
    };
    let obj = knowledge::object(id, 1)?;
    all.known.push(Condition {
        obj,
        ai: Ai::OPEN,
        topics: words(&draft.topics),
        cues: words(&draft.cues),
        works: draft.works.clone(),
        env: !draft.env_note.trim().is_empty(),
        impact: draft.impact.unwrap_or(Impact::Normal),
        support: draft.support.unwrap_or(Support::Hypothesis),
    });
    let synonyms = own.synonyms().map(|(topic, own)| Synonym {
        topic: even(topic),
        word: word(own.into()),
        of: obj,
        ai: Ai::OPEN,
    });
    all.synonyms.extend(synonyms);
    if draft.topics.iter().all(|own| is_marked(own)) && !draft.topics.is_empty() {
        all.known.pop();
    }
    Ok(all)
}

/// 試した例
pub struct Tested {
    /// 知識の今の版と、題、値
    pub obj: Obj,
    pub title: String,
    pub value: Scope,
    pub own: Exampled,
    pub ok: bool,
}

impl View<'_> {
    /// 外れた例を示すのに要るもの。知識か文を送れなければ `None`。`ours` は、変更案の対象か、作る知識。断る文と検査の結果には値がない
    /// ので、`index` では、どの相手にも送れるものか、返している変更案の値で決める
    fn fallen(&self, own: &Kept, ours: Option<Ulid>) -> Result<Option<Fallen>, StoreError> {
        self.within(&Scope::OPEN, || self.shown_fallen(own, ours))
    }

    fn shown_fallen(&self, own: &Kept, ours: Option<Ulid>) -> Result<Option<Fallen>, StoreError> {
        let mut told = Vec::new();
        if let Some(of) = own.of {
            let Found::Shown(ai) = self.pass(of, |value| Ok(value.ai))? else {
                return Ok(None);
            };
            told.push((of, ai));
        }
        let id = own.case.knowledge;
        let mut known = None;
        if ours != Some(id) {
            let Found::Shown(found) = self.knowledge(id, None)? else {
                return Ok(None);
            };
            told.insert(0, (found.obj, found.value.ai));
            known = Some((found.own.title, found.obj));
        }
        told.retain(|own| own.1 != Ai::OPEN);
        Ok(Some(Fallen {
            side: own.case.side,
            text: own.text.clone(),
            known,
            told,
        }))
    }

    /// 読む相手に送れる文の例の全部
    fn readable_examples(&self) -> Result<Vec<Kept>, StoreError> {
        let mut all = every(self.tx, &BTreeSet::new())?;
        // 一つの変更案の版が、いくつもの例を持つ
        let mut sent = BTreeMap::new();
        for of in all.iter().filter_map(|own| own.of) {
            if let std::collections::btree_map::Entry::Vacant(own) = sent.entry(of) {
                own.insert(matches!(self.pass(of, |_| Ok(()))?, Found::Shown(())));
            }
        }
        all.retain(|own| own.of.is_some_and(|of| sent[&of]));
        Ok(all)
    }

    /// 変更案を採用したとして、例を試す。読む相手に送れる知識、語、例だけを使う。何度でも試せるので、送れないものを使うと、結果の
    /// 違いから言い当てられるため（KBP-11）。挙げたものが使えないか、今の版でなければ、まだ試せないので `None`
    pub(crate) fn tried(&self, own: &Proposal, seen: &Seen) -> Result<Option<Tried>, StoreError> {
        let usable = own.current().all(|(_, obj)| {
            let now = seen.newest.get(&obj.id());
            now.is_some_and(|now| {
                let live = now.1 == State::Current || own.action == Action::Link;
                Some(now.0) == obj.part() && live
            })
        });
        if !usable || own.lacks_target() || !seen.closed.is_empty() {
            return Ok(None);
        }
        let writes = matches!(own.action, Action::New | Action::Revise | Action::Words);
        if !writes && own.show.len() + own.hide.len() == 0 {
            // 廃止では、ほかの知識の順は上がるだけで、当たり方も変わらない
            return Ok(Some(Tried::default()));
        }
        // 新しい知識のIDは、今あるどれよりも後になる
        let id = own
            .target
            .map_or(Ulid::from_bits(u128::MAX), |own| own.id());
        let mut all = match writes {
            true => self.readable_examples()?,
            false => Vec::new(),
        };
        for (side, texts) in own.examples() {
            let texts = texts.iter().filter(|own| !is_marked(own));
            all.extend(texts.map(|text| Kept {
                id,
                case: Case {
                    knowledge: id,
                    side,
                    even: even(text),
                    fresh: true,
                },
                text: text.clone(),
                of: None,
            }));
        }
        let before = self.dictionary()?;
        let before = &*before;
        let after = match own.action {
            Action::Words => &reworded(before, own, knowledge::object(id, 1)?),
            _ if writes => &supposed(before, own, id)?,
            _ => before,
        };
        let mut tried = Tried::default();
        for (at, fell) in trial(before, after, Some(id), &cases(&all)) {
            let one = &all[at];
            if let Some(found) = self.fallen(one, Some(id))? {
                match fell {
                    true => tried.fallen.push(found),
                    false if one.case.knowledge == id => tried.still.push(found),
                    false => {}
                }
            }
        }
        Ok(Some(tried))
    }

    /// 今の状態で、例を試した結果。`only` があれば、その知識の全部、なければ、外れているものだけ。[`Self::tried`] と同じに、読む相手に
    /// 送れるものだけを使う
    pub fn tested(&self, only: Option<Ulid>) -> Result<Vec<Tested>, StoreError> {
        let all = self.dictionary()?;
        let index = Index::new(&all);
        let live: BTreeSet<Ulid> = all.known.iter().map(|own| own.obj.id()).collect();
        let mut all = Vec::new();
        for one in self.readable_examples()? {
            let known = one.case.knowledge;
            if !live.contains(&known) || only.is_some_and(|own| own != known) {
                continue;
            }
            let ok = index.holds(&one.case);
            if ok && only.is_none() {
                continue;
            }
            let of = one.of.ok_or_else(broken)?;
            let (Found::Shown(found), Found::Shown(value)) =
                (self.knowledge(known, None)?, self.pass(of, Ok)?)
            else {
                return Err(broken());
            };
            let (id, side, text) = (one.id, one.case.side, one.text);
            all.push(Tested {
                obj: found.obj,
                title: found.own.title,
                value: found.value,
                own: Exampled {
                    own: Example { id, side, text },
                    of,
                    value,
                },
                ok,
            });
        }
        Ok(all)
    }

    /// 知識の、外していない例を、足した順に。送れない文の例は `None`
    pub(crate) fn examples(&self, own: Ulid) -> Result<Vec<(Ulid, Option<Exampled>)>, StoreError> {
        let all = rows(self.tx, own)?.into_iter().map(|(own, of)| {
            let id = own.id;
            let found = self.pass(of, Ok)?;
            Ok((
                id,
                match found {
                    Found::Shown(value) => Some(Exampled { own, of, value }),
                    _ => None,
                },
            ))
        });
        all.collect()
    }

    /// 外したものも含めた、一つの例の側と文。ない例なら `None`
    pub(crate) fn example(&self, own: Ulid) -> Result<Option<(Side, Apart)>, StoreError> {
        let sql = "SELECT id, field, '', obj FROM examples JOIN texts USING (id) WHERE id = ?1";
        let mut found = self.tx.prepare_cached(sql)?;
        let found = found.query_row([own.to_string()], |row| Ok(read(row)));
        let Some((own, of)) = found.optional()?.transpose()? else {
            return Ok(None);
        };
        let text = self.pass(of, |value| Ok((words(self.tx, own.id)?, value.ai)))?;
        let text = match text {
            Found::Shown(text) => Some(text),
            _ => None,
        };
        Ok(Some((own.side, Some(text))))
    }
}

/// 読む相手に送れる照合例
pub struct Exampled {
    pub own: Example,
    /// 足した変更案の版と、その値。文の値になる
    pub of: Obj,
    pub value: Scope,
}
