//! 変更案の、読み込みと保存。

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::actors::By;
use kbp_rules::archive;
use kbp_rules::change::{Field, State};
use kbp_rules::decision::{
    Adoption, Around, Decision, Needed, Why, needed, value_after, value_before,
};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::in_git::{InGit, Sought};
use kbp_rules::knowledge::{
    Depth, Draft, Evidence, Excerpt, Impact, Knowledge, NewEvidence, Proof, Relation, Sort,
    Support, Work,
};
use kbp_rules::matching::{Axis, Side};
use kbp_rules::material::{Class, Material};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::{
    Action, Added, Current, Edge, Edit, Examined, Looked, Proposal, Seen, Target, Version,
};
use kbp_rules::quote::{Original, Text, Words};
use kbp_rules::reason::{Place, Reason, Reject};
use kbp_rules::record::Used;
use kbp_rules::refs::{Ref, Role};
use kbp_rules::review::{Act, Review};
use kbp_rules::scope::{Loosening, Wanted};
use kbp_rules::visibility::{Ai, Permit, Reader, Scope};
use kbp_rules::written::Basis;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use crate::change::{
    broken, by_kind, cited, gather, id, id_or_none, internal, read_by, source, words, write,
};
use crate::changes::unsigned;
use crate::value::{read_scope, scope_text};
use crate::{
    Found, Proposed, Shown, Similar, StoreError, View, cause, documents, entry, examples,
    knowledge, material, records, scopes,
};

fn object(id: Ulid, version: u64) -> Result<Obj, StoreError> {
    Obj::new(Kind::Proposal, id, Some(version)).ok_or_else(broken)
}

/// 今の版。変更案がなければ `None`
pub(crate) fn newest(conn: &Connection, own: Ulid) -> Result<Option<u64>, StoreError> {
    let sql = "SELECT max(version) FROM proposal_versions WHERE id = ?1";
    let mut found = conn.prepare_cached(sql)?;
    Ok(found.query_row([own.to_string()], |row| row.get(0))?)
}

/// 知識の版を採用で作った変更案。`version` を省けば、どれかの版を作ったもの。知識でなければ、ない
pub(crate) fn makers(
    conn: &Connection,
    known: Ulid,
    version: Option<u64>,
) -> Result<Vec<Ulid>, StoreError> {
    let sql = "SELECT DISTINCT proposal FROM decisions
               WHERE knowledge = ?1 AND made = coalesce(?2, made)";
    gather(conn, sql, (known.to_string(), version), |row| id(row, 0))
}

/// 知識を、今の版で、対象か置き換える知識に挙げた、終わっていない変更案
pub(crate) fn watching(conn: &Connection, known: Ulid) -> Result<Vec<Ulid>, StoreError> {
    let sql = "SELECT id FROM proposals AS p WHERE state IN ('open', 'returned')
                 AND (target = ?1 OR EXISTS (
                   SELECT 1 FROM proposal_relations AS r
                   WHERE r.id = p.id AND act = 'replace' AND other = ?1 AND version =
                     (SELECT max(version) FROM proposal_versions AS v WHERE v.id = p.id)))";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query([known.to_string()])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        all.push(id(row, 0)?);
    }
    Ok(all)
}

/// 変更案の行
struct Whole {
    action: Action,
    target: Option<Ulid>,
    state: State,
    rev: u64,
}

/// ない変更案なら `None`
pub(crate) fn state(conn: &Connection, own: Ulid) -> Result<Option<State>, StoreError> {
    let mut found = conn.prepare_cached("SELECT state FROM proposals WHERE id = ?1")?;
    let found = found.query_row([own.to_string()], |row| row.get::<_, String>(0));
    let found = found.optional()?;
    found
        .map(|own| State::from_name(&own).ok_or_else(broken))
        .transpose()
}

/// ない変更案なら `None`
fn whole(conn: &Connection, own: Ulid) -> Result<Option<Whole>, StoreError> {
    let sql = "SELECT action, target, state, rev FROM proposals WHERE id = ?1";
    let read = |row: &Row| {
        Ok(Whole {
            action: Action::from_name(&row.get::<_, String>(0)?).ok_or_else(broken)?,
            target: id_or_none(row, 1)?,
            state: State::from_name(&row.get::<_, String>(2)?).ok_or_else(broken)?,
            rev: row.get(3)?,
        })
    };
    let mut found = conn.prepare_cached(sql)?;
    let found = found.query_row([own.to_string()], |row| Ok(read(row)));
    found.optional()?.transpose()
}

/// 直すか取り下げるときに読むもの
pub(crate) fn current(view: &View, own: Ulid) -> Result<Option<Current>, StoreError> {
    let Some(version) = newest(view.tx, own)? else {
        return Ok(None);
    };
    let whole = whole(view.tx, own)?.ok_or_else(broken)?;
    let sql = "SELECT author_kind, author_id, source, restores, v.target, base
               FROM proposal_versions AS v JOIN operations USING (op_id)
               JOIN proposals AS p ON p.id = v.id WHERE v.id = ?1 ORDER BY version";
    let mut found = view.tx.prepare_cached(sql)?;
    let mut rows = found.query([own.to_string()])?;
    let (mut authors, mut last, mut restores) = (Vec::new(), None, None);
    while let Some(row) = rows.next()? {
        authors.push(read_by(&row.get::<_, String>(0)?, id(row, 1)?).ok_or_else(broken)?);
        last = source(view.tx, row, 2)?;
        restores = match row.get(3)? {
            true => Some(knowledge::object(id(row, 4)?, row.get(5)?)?),
            false => None,
        };
    }
    Ok(Some(Current {
        version,
        rev: whole.rev,
        state: whole.state,
        action: whole.action,
        target: whole.target,
        authors,
        source: last,
        readable: matches!(
            view.pass(object(own, version)?, |_| Ok(()))?,
            Found::Shown(())
        ),
        restores,
    }))
}

/// 見出し
pub(crate) fn load(view: &View, obj: Obj, value: Scope) -> Result<Proposed, StoreError> {
    let conn = view.tx;
    let own = whole(conn, obj.id())?.ok_or_else(broken)?;
    let key = (obj.id().to_string(), obj.part());
    let text = |field: &str| -> Result<String, StoreError> {
        let sql = "SELECT body FROM proposal_texts WHERE id = ?1 AND version = ?2 AND field = ?3";
        let mut found = conn.prepare_cached(sql)?;
        let body = found.query_row((&key.0, key.1, field), |row| Ok(id(row, 0)))??;
        words(conn, body)
    };
    let sql = "SELECT 'kbp:knowledge/' || target || '@' || base FROM proposal_versions
               WHERE id = ?1 AND version = ?2";
    let mut found = conn.prepare_cached(sql)?;
    let target: Option<String> = found.query_row((&key.0, key.1), |row| row.get(0))?;
    let target = target.map(|own| view.reference(&own));
    Ok(Proposed {
        at: view.moved_at((obj, &value))?,
        obj,
        newest: newest(conn, obj.id())?.ok_or_else(broken)?,
        value,
        action: own.action,
        target: target.transpose()?,
        title: text("title")?,
        about: text("about")?,
        state: own.state,
        rev: own.rev,
    })
}

/// 版を書く。文章は、先に書いておく。版の行は最後に書く。先に書くと、DBが、子の行を断る
pub(crate) fn save(
    tx: &Transaction,
    new: &Version,
    state: State,
    op: &str,
    at: Time,
) -> Result<(), StoreError> {
    let own = &new.own;
    let version = new.obj.part().ok_or_else(|| internal("版のない変更案"))?;
    let id = new.obj.id().to_string();
    let text = |own: &Ulid| own.to_string();
    let [target, next] = [own.target, own.replaced_by].map(|own| own.map(|own| text(&own.id())));
    if version == 1 {
        let sql = "INSERT INTO proposals(id, action, target, state, restores, rev, changed, shown,
                                         shown_rev, op_id)
                   VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6, ?6, 1, ?6)";
        let (action, restores) = (own.action.name(), own.scope.restores);
        write(tx, sql, (&id, action, &target, state.name(), restores, op))?;
    }
    let topic = |name| own.draft.topics.iter().position(|own| own == name);
    let synonyms = own
        .synonyms()
        .map(|own| (topic(own.0).map(|at| at + 1), None));
    // 結ぶ先の、対象の語の番号か、作業の種類
    let ends = |all: fn(&Edit) -> &Vec<String>| {
        let own = own.edits.iter().zip(1..);
        own.flat_map(move |(own, at)| {
            let to = match &own.to {
                Axis::Topic(_) => (Some(at), None),
                Axis::Work(own) => (None, Some(own.name())),
            };
            all(own).iter().map(move |_| to)
        })
    };
    let (mut adds, mut cuts) = (synonyms.chain(ends(|own| &own.add)), ends(|own| &own.cut));
    for (field, at, body) in &new.texts {
        let sql = "INSERT INTO proposal_texts(id, version, field, n, body, topic, work)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
        let (topic, work) = match field {
            Field::Synonym => adds.next().unwrap_or_default(),
            Field::Cut => cuts.next().unwrap_or_default(),
            _ => (None, None),
        };
        let row = (&id, version, field.name(), at, text(body), topic, work);
        write(tx, sql, row)?;
    }
    for (own, n) in new.evidence.iter().zip(1_u32..) {
        let sql = "INSERT INTO proposal_evidence(id, version, act, n, evidence, ref, role, depth,
                                                 excerpt, note, cause)
                   VALUES (?1, ?2, 'add', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";
        let to = own.to.clone().map(|own| own.body);
        let row = params![
            id,
            version,
            n,
            text(&own.id),
            own.to.column(),
            own.role.name(),
            own.depth.name(),
            own.excerpt.as_ref().map(text),
            own.note.as_ref().map(text),
            cause::of(tx, &to)?.column()
        ];
        write(tx, sql, row)?;
        records::taken(tx, own, &to, at)?;
    }
    for ((own, reason), at) in new.cancel.iter().zip(1_u32..) {
        let sql = "INSERT INTO proposal_evidence(id, version, act, n, evidence, reason, cause)
                   VALUES (?1, ?2, 'cancel', ?3, ?4, ?5, ?6)";
        let cause = knowledge::pointing(tx, *own)?.column();
        write(tx, sql, (&id, version, at, text(own), text(reason), cause))?;
    }
    let added = own.relations.iter().zip(1_u32..);
    let added = added.map(|((kind, to), at)| ("add", at, Some(kind.name()), Some(*to), None, None));
    let replaced = own.replaces.iter().zip(1_u32..);
    let replaced = replaced.map(|(to, at)| ("replace", at, None, Some(*to), None, None));
    let removed = own.remove.iter().zip(1_u32..);
    let removed = removed.map(|(own, at)| ("remove", at, None, None, Some(text(own)), None));
    let forgotten = own.forget.iter().zip(1_u32..);
    let forgotten = forgotten.map(|(own, at)| ("forget", at, None, None, None, Some(text(own))));
    let all = added.chain(replaced).chain(removed).chain(forgotten);
    for (act, at, kind, to, relation, example) in all {
        let sql = "INSERT INTO proposal_relations(id, version, act, n, kind, other, other_version,
                                                  relation, example)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)";
        let (other, part) = (to.map(|own| text(&own.id())), to.and_then(|own| own.part()));
        write(
            tx,
            sql,
            (&id, version, act, at, kind, other, part, relation, example),
        )?;
    }
    let was = own.scope.written.as_ref();
    let wanted = was.map(|was| own.scope.wanted.on(was));
    let works: Vec<&str> = own.draft.works.iter().map(|own| own.name()).collect();
    write(
        tx,
        "INSERT INTO proposal_versions(id, version, target, base, next, next_version, kind,
                                       support, impact, works, cited, author_kind, author_id,
                                       op_id, was, wanted)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                 ?15, ?16)",
        params![
            id,
            version,
            target,
            own.target.and_then(|own| own.part()),
            next,
            own.replaced_by.and_then(|own| own.part()),
            own.draft.sort.map(|own| own.name()),
            own.draft.support.map(|own| own.name()),
            own.draft.impact.map(|own| own.name()),
            works.join(" "),
            own.basis.len() as u64,
            by_kind(new.author),
            text(&new.author.id()),
            op,
            was.map(scope_text),
            wanted.as_ref().map(scope_text)
        ],
    )
}

/// 判断を残す。状態は、更新番号と一緒に書く
pub(crate) fn decide(tx: &Transaction, own: &Decision, op: &str) -> Result<(), StoreError> {
    let text = |own: Ulid| own.to_string();
    let adopted = own.adopted.as_ref();
    let row = params![
        text(own.id),
        text(own.of.id()),
        own.of.part(),
        own.to.name(),
        own.by_author,
        own.decided.map(by_kind),
        own.decided.map(|own| text(own.id())),
        adopted.map(|own| own.needed.name()),
        adopted.and_then(|own| own.why).map(|own| own.name()),
        adopted.and_then(|own| own.knowledge).map(text),
        adopted.and_then(|own| own.made),
        adopted.and_then(|own| own.before),
        own.reason.map(text),
        op
    ];
    let sql = "INSERT INTO decisions(id, proposal, version, result, by_author, decided_kind,
                                     decided_id, needed, why, knowledge, made, before, reason,
                                     op_id)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)";
    write(tx, sql, row)?;
    let causes = adopted.map_or(&[][..], |own| &own.causes).iter();
    for ((why, cause), n) in causes.zip(1_u32..) {
        let sql = "INSERT INTO decision_causes(decision, n, why, cause) VALUES (?1, ?2, ?3, ?4)";
        write(tx, sql, (text(own.id), n, why.name(), cause.column()))?;
    }
    Ok(())
}

/// 代理の記録を確かめた結果を残す
pub(crate) fn review(tx: &Transaction, own: &Review, op: &str) -> Result<(), StoreError> {
    let sql = "INSERT INTO decision_reviews(decision, act, restored, made, reason, op_id)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
    let reason = own.reason.map(|own| own.to_string());
    let row = (
        own.record.to_string(),
        own.act.name(),
        own.to.is_some(),
        own.made,
        reason,
        op,
    );
    write(tx, sql, row)
}

/// 書いたときのままの、一つの版。文章も参照も、送れるかを見ずに入れる
pub(crate) fn version(conn: &Connection, obj: Obj) -> Result<Version, StoreError> {
    let key = (obj.id().to_string(), obj.part());
    let name = |row: &Row, at: usize| row.get::<_, Option<String>>(at);
    let mut texts = Vec::new();
    let sql = "SELECT field, n, body FROM proposal_texts WHERE id = ?1 AND version = ?2
               ORDER BY field, n";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query((&key.0, key.1))?;
    while let Some(row) = rows.next()? {
        let field = Field::from_name(&row.get::<_, String>(0)?).ok_or_else(broken)?;
        texts.push((field, row.get(1)?, id(row, 2)?));
    }
    let many = |field| -> Result<Vec<String>, StoreError> {
        let own = texts.iter().filter(|own| own.0 == field);
        own.map(|own| words(conn, own.2)).collect()
    };
    let one = |field| Ok::<_, StoreError>(many(field)?.pop().unwrap_or_default());
    // 同じ所に結ぶ語を、一つにまとめる
    let sql = "SELECT s.field, s.body, s.work, t.body FROM proposal_texts AS s
               LEFT JOIN proposal_texts AS t
                 ON (t.id, t.version, t.field, t.n) = (s.id, s.version, 'topic', s.topic)
               WHERE (s.id, s.version) = (?1, ?2) AND s.field IN ('synonym', 'cut')
               ORDER BY s.field DESC, s.n";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query((&key.0, key.1))?;
    let mut edits: Vec<Edit> = Vec::new();
    while let Some(row) = rows.next()? {
        let to = match (name(row, 2)?, id_or_none(row, 3)?) {
            (Some(own), _) => Axis::Work(Work::from_name(&own).ok_or_else(broken)?),
            (None, own) => Axis::Topic(words(conn, own.ok_or_else(broken)?)?),
        };
        let at = edits.iter().position(|own| own.to == to);
        let at = at.unwrap_or_else(|| {
            let [add, cut] = [vec![], vec![]];
            edits.push(Edit { to, add, cut });
            edits.len() - 1
        });
        let own = &mut edits[at];
        let to = match &*row.get::<_, String>(0)? {
            "cut" => &mut own.cut,
            _ => &mut own.add,
        };
        to.push(words(conn, id(row, 1)?)?);
    }

    let (mut evidence, mut proofs) = (Vec::new(), Vec::new());
    let (mut cancel, mut reasons) = (Vec::new(), Vec::new());
    let sql = "SELECT evidence, ref, role, depth, excerpt, note, reason FROM proposal_evidence
               WHERE id = ?1 AND version = ?2 ORDER BY n";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query((&key.0, key.1))?;
    while let Some(row) = rows.next()? {
        let own = id(row, 0)?;
        if let Some(reason) = id_or_none(row, 6)? {
            reasons.push((own, reason));
            cancel.push((own, words(conn, reason)?));
            continue;
        }
        let to = cited(conn, &name(row, 1)?.ok_or_else(broken)?)?;
        let [role, depth] = [name(row, 2)?, name(row, 3)?].map(Option::unwrap_or_default);
        let own = Evidence {
            id: own,
            knowledge: obj.id(),
            to,
            role: Proof::from_name(&role).ok_or_else(broken)?,
            depth: Depth::from_name(&depth).ok_or_else(broken)?,
            excerpt: id_or_none(row, 4)?,
            note: id_or_none(row, 5)?,
            matched: false,
            copied_from: None,
        };
        let text = |own: Option<Ulid>| own.map(|own| words(conn, own)).transpose();
        let copied = false;
        proofs.push(NewEvidence {
            to: own.to.clone().map(|own| own.body),
            role: own.role,
            depth: own.depth,
            excerpt: text(own.excerpt)?.map(|body| Excerpt { body, copied }),
            note: text(own.note)?,
        });
        evidence.push(own);
    }

    let (mut relations, mut remove, mut replaces) = (Vec::new(), Vec::new(), Vec::new());
    let mut forget = Vec::new();
    let sql = "SELECT kind, other, other_version, relation, example FROM proposal_relations
               WHERE id = ?1 AND version = ?2 ORDER BY n";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query((&key.0, key.1))?;
    while let Some(row) = rows.next()? {
        if let Some(own) = id_or_none(row, 3)? {
            remove.push(own);
            continue;
        }
        if let Some(own) = id_or_none(row, 4)? {
            forget.push(own);
            continue;
        }
        let to = knowledge::object(id(row, 1)?, row.get(2)?)?;
        match name(row, 0)? {
            Some(kind) => relations.push((Relation::from_name(&kind).ok_or_else(broken)?, to)),
            None => replaces.push(to),
        }
    }

    let sql = "SELECT action, v.target, base, next, next_version, kind, support, impact, works,
                      author_kind, author_id, cited, was, wanted, restores
               FROM proposal_versions AS v JOIN proposals USING (id) WHERE id = ?1 AND version = ?2";
    let read = |row: &Row| -> Result<Version, StoreError> {
        let known = |at: usize| -> Result<Option<Obj>, StoreError> {
            let own = id_or_none(row, at)?;
            own.map(|own| knowledge::object(own, row.get(at + 1)?))
                .transpose()
        };
        let scope = |at: usize| -> Result<Option<Scope>, StoreError> {
            name(row, at)?
                .map(|own| read_scope(&own).ok_or_else(broken))
                .transpose()
        };
        let wanted = scope(13)?.map(|own| Wanted {
            ai: Some(own.ai),
            external: Some(own.external),
        });
        let works: String = row.get(8)?;
        let works = works.split_whitespace();
        let sql = "SELECT ref FROM refs WHERE obj = ?1 AND role = 'basis' ORDER BY n LIMIT ?2";
        let mut found = conn.prepare_cached(sql)?;
        let mut rows = found.query((obj.to_string(), row.get::<_, u64>(11)?))?;
        let mut basis = Vec::new();
        while let Some(row) = rows.next()? {
            basis.push(cited(conn, &row.get::<_, String>(0)?)?.map(|own| own.body));
        }
        let action = Action::from_name(&row.get::<_, String>(0)?).ok_or_else(broken)?;
        let (mut added, mut edits, mut topics) = (vec![], edits.clone(), many(Field::Topic)?);
        if action == Action::Words {
            topics.clear();
        } else {
            added.extend(edits.drain(..).filter_map(|own| match own.to {
                Axis::Topic(topic) => Some(Added {
                    topic,
                    add: own.add,
                }),
                Axis::Work(_) => None,
            }));
        }
        Ok(Version {
            obj,
            author: read_by(&row.get::<_, String>(9)?, id(row, 10)?).ok_or_else(broken)?,
            own: Proposal {
                action,
                draft: Draft {
                    sort: name(row, 5)?.and_then(|own| Sort::from_name(&own)),
                    title: one(Field::Title)?,
                    summary: one(Field::Summary)?,
                    applies_when: one(Field::AppliesWhen)?,
                    not_when: one(Field::NotWhen)?,
                    env_note: one(Field::EnvNote)?,
                    exceptions: many(Field::Exception)?,
                    checked_scope: one(Field::CheckedScope)?,
                    body: one(Field::Body)?,
                    works: works
                        .map(|own| Work::from_name(own).ok_or_else(broken))
                        .collect::<Result<_, _>>()?,
                    topics,
                    cues: many(Field::Cue)?,
                    support: name(row, 6)?.and_then(|own| Support::from_name(&own)),
                    impact: name(row, 7)?.and_then(|own| Impact::from_name(&own)),
                },
                about: one(Field::About)?,
                reason: one(Field::Reason)?,
                target: known(1)?,
                replaced_by: known(3)?,
                replaces,
                basis,
                evidence: proofs,
                cancel,
                relations,
                remove,
                words: added,
                edits,
                show: many(Field::Show)?,
                hide: many(Field::Hide)?,
                forget,
                scope: Loosening {
                    wanted: wanted.unwrap_or_default(),
                    written: scope(12)?,
                    restores: row.get(14)?,
                },
            },
            texts: texts.clone(),
            evidence,
            cancel: reasons,
        })
    };
    let mut found = conn.prepare_cached(sql)?;
    found.query_row((&key.0, key.1), |row| Ok(read(row)))?
}

/// 採用を決めるときに読むもの
pub(crate) fn adoption(view: &View, own: Ulid) -> Result<Option<Adoption>, StoreError> {
    let Some(now) = current(view, own)? else {
        return Ok(None);
    };
    let saved = version(view.tx, object(own, now.version)?)?;
    adopting(view, now, saved).map(Some)
}

/// 採用を決めるときに読むもののうち、変更案のほか。変更案は、まだ保存していなくてもよい
pub(crate) fn adopting(view: &View, now: Current, saved: Version) -> Result<Adoption, StoreError> {
    let mut kept = Vec::new();
    for own in &saved.own.replaces {
        kept.extend(knowledge::kept(view.tx, own.id(), None)?);
    }
    let mut used = Vec::new();
    for own in saved.own.entries() {
        let obj = Obj::entry(own);
        let value = scopes::value(view.tx, obj)?.ok_or_else(broken)?;
        if view.handling((obj, &value))?.state == State::Used {
            used.push(own);
        }
    }
    let mut seen = view.look(&saved.own, true)?;
    if let Some(own) = &mut seen.target {
        let id = saved.own.target.ok_or_else(broken)?.id();
        let all = examples::all(view.tx, id)?;
        let sent = |id| own.examples.iter().any(|own| own.id == id);
        let unseen = all.iter().map(|own| own.id).filter(|own| !sent(*own));
        own.unseen = unseen.collect();
        own.examples = all;
        let whole = knowledge::current(view.tx, id)?.ok_or_else(broken)?;
        own.now.relations = whole.relations;
    }
    // 送れない関係も合わせた循環は、採用でだけ見る
    let ties = !saved.own.relations.is_empty() || saved.own.replaced_by.is_some();
    let loops = ties && saved.own.loops(&knowledge::edges(view.tx)?);
    Ok(Adoption {
        erased: is_erased(view.tx, &saved)?,
        loops_unseen: loops && !saved.own.loops(&seen.edges),
        now,
        seen,
        around: view.around(&saved.own, false)?.0,
        kept,
        used,
        saved,
    })
}

/// 知識に入る文章に、消去したものがあるか。「［消去］」と書いただけのものは数えない。題は、書かれていなければ対象のものを写しただけで、
/// 知識には入らない
fn is_erased(conn: &Connection, own: &Version) -> Result<bool, StoreError> {
    let sql = "SELECT 1 FROM texts WHERE id = ?1 AND erasures > 0";
    let mut found = conn.prepare_cached(sql)?;
    let titled = matches!(own.own.action, Action::New | Action::Revise);
    let texts = own.texts.iter().filter(|own| match own.0 {
        Field::About | Field::Reason => false,
        Field::Title => titled,
        _ => true,
    });
    let proofs = own.evidence.iter();
    let proofs = proofs.flat_map(|own| [own.excerpt, own.note]).flatten();
    let cancelled = own.cancel.iter().map(|own| own.1);
    for id in texts.map(|own| own.2).chain(proofs).chain(cancelled) {
        if found.exists([id.to_string()])? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 挙げられた、Gitの参照と、ほかの製品の記録。記録には、原本の文も要るかを付ける
pub type Outside = (Vec<Ref>, Vec<(Ref, bool)>);

/// 別の値を持つ文章と、その値。書かれていなければ `None`、送れなければ `Some(None)`
pub type Apart = Option<Option<(String, Ai)>>;

/// 変更案の、一つの版の全体
pub struct Plan {
    pub head: Proposed,
    /// ほかの対象を指す項目は、送れないものがあり得るので、空にし、下の項目で返す。`target` だけは、似た知識から除くために
    /// 残す。返すのは `head` のもの
    pub own: Proposal,
    pub replaces: Vec<Option<Shown>>,
    pub replaced_by: Option<Option<Shown>>,
    pub relations: Vec<(Relation, Option<Shown>)>,
    /// 初めの `cited` 件は書き手が挙げたもので、残りは、対象と置き換える知識。どれも、伏せたものは `None`
    pub basis: Vec<Option<(Shown, Ai)>>,
    pub cited: usize,
    pub evidence: Vec<Proved>,
    /// 指す先を送れずに省いた根拠の件数
    pub withheld: usize,
    pub cancelled: Vec<Cancelled>,
    pub removed: Vec<(Ulid, Relation, Option<Shown>)>,
    /// 外す照合例
    pub forgotten: Vec<(Ulid, Side, Apart)>,
    /// どれかの版を書いた担当を、書いた順に
    pub authors: Vec<By>,
    /// 見ていた版の対象の、中身と本文の元
    pub base: Option<(Knowledge, Vec<Option<Shown>>)>,
    /// 対象の今の版
    pub current: Option<u64>,
    /// 公開範囲を緩める変更案の、今の値と、採用した後の値。終わったものと、対象を今は送れないものでは、書いたときの値で示す。ほかの
    /// 変更案では、採用で前より狭まるときだけ、前の値と、作る版の値。終わったものと、前の知識を送れないものでは、示さない
    pub scope: Option<(Scope, Scope)>,
    pub needed: Needed,
    pub why: Option<Why>,
    /// 今の版を送れない知識があるので、要る判断を、見ていた版だけで決めたか
    pub masked: bool,
    /// 知識が改訂されていて、直せば採用できるか。終わった変更案では偽
    pub behind: bool,
    /// 検査の結果。終わった変更案では検査しない
    pub examined: Option<Examined>,
    /// 似た知識。採用でできた知識そのものが似たものになるので、終わった変更案では探さない
    pub near: Vec<Similar>,
    /// すべての版への判断を、した順に
    pub decisions: Vec<Decided>,
}

/// 変更案に挙げた根拠
pub struct Proved {
    pub id: Ulid,
    pub to: Shown,
    /// 指す先の値
    pub ai: Ai,
    pub role: Proof,
    pub depth: Depth,
    /// 指す先が、今も同じか
    pub now: &'static str,
    pub excerpt: Apart,
    pub note: Apart,
}

/// 取り消す根拠と、指す先、その値、役割、取り消す理由。指す先を送れなければ、IDだけ
pub type Cancelled = (Ulid, Option<(Shown, Ai, Proof, Apart)>);

/// 変更案の判断
pub struct Decided {
    pub id: Ulid,
    pub result: State,
    pub by_author: bool,
    pub reason: Apart,
    pub op: Ulid,
    /// 代わりに記録したなら、判断した人
    pub decided: Option<By>,
    /// 代理の記録を、本人が確かめた結果
    pub review: Option<Reviewed>,
    pub by: By,
    pub channel: String,
    pub source: Option<Option<Shown>>,
    pub at: Time,
    /// 採用で要った判断
    adopted: Option<(Needed, Option<Why>)>,
}

/// 代理の記録を確かめた操作
pub struct Reviewed {
    pub act: Act,
    pub reason: Apart,
    pub op: Ulid,
    pub by: By,
    pub channel: String,
    pub source: Option<Option<Shown>>,
    pub at: Time,
}

impl View<'_> {
    /// 対象と置き換える知識の、今の版。`shown` なら、今の版を送れない知識は、見ていた版にし、そうしたかも返す。相手を送れない矛盾と、
    /// 指す先を送れない根拠は、ないものとする
    pub(crate) fn around(&self, own: &Proposal, shown: bool) -> Result<(Around, bool), StoreError> {
        let mut masked = false;
        let mut held = |own: &Obj| {
            let newest = knowledge::newest(self.tx, own.id())?.ok_or_else(broken)?;
            let mut obj = knowledge::object(own.id(), newest)?;
            if shown && !matches!(self.pass(obj, |_| Ok(()))?, Found::Shown(())) {
                (obj, masked) = (*own, true);
            }
            let mut held = knowledge::held(self.tx, obj)?;
            if shown {
                let of = held.own.value.clone();
                held.hide(|own| self.sends(own, (obj, &of)))?;
            }
            Ok::<_, StoreError>(held)
        };
        let target = own.target.as_ref().map(&mut held).transpose()?;
        let replaces = own.replaces.iter().map(held).collect::<Result<_, _>>()?;
        let around = Around {
            target,
            replaces,
            narrowed: self.losing(own, shown)?,
        };
        Ok((around, masked))
    }

    /// 外す同義語の対象の語を使う、影響が「大」の知識と、送れるか。`shown` なら、送れるものだけを入れる
    fn losing(&self, own: &Proposal, shown: bool) -> Result<Vec<(Obj, bool)>, StoreError> {
        let topics = own.cuts().filter_map(|own| match own.0 {
            Axis::Topic(own) => Some(crate::even(own)),
            Axis::Work(_) => None,
        });
        let topics: BTreeSet<String> = topics.collect();
        if topics.is_empty() {
            return Ok(Vec::new());
        }
        let whole = View::new(self.tx, &Reader::Human);
        let all = if shown { self } else { &whole }.dictionary()?;
        let known = all.known.iter().filter(|own| {
            let mut all = own.topics.iter();
            own.impact == Impact::High && all.any(|own| topics.contains(&own.even))
        });
        let sent = known.map(|own| {
            let found = self.pass(own.obj, |_| Ok(()))?;
            Ok((own.obj, matches!(found, Found::Shown(()))))
        });
        sent.collect()
    }

    /// 変更案の全体。`version` を省けば、今の版。`tries` なら、照合例も試し、似た知識も探す
    pub fn plan(
        &self,
        id: Ulid,
        version: Option<u64>,
        tries: bool,
    ) -> Result<Found<Plan>, StoreError> {
        let newest = newest(self.tx, id)?;
        self.version(Kind::Proposal, id, version, newest, |obj, _, value| {
            self.whole(obj, value, tries)
        })
    }

    fn whole(&self, obj: Obj, value: Scope, tries: bool) -> Result<Plan, StoreError> {
        let saved = version(self.tx, obj)?;
        let (mut own, head) = (saved.own, load(self, obj, value)?);
        let decisions = self.decisions((obj, &head.value))?;
        let (around, masked) = self.around(&own, true)?;
        let now = needed(&own, &around);
        // 採用した後は、知識が案と同じ中身になっているので、採用したときの判断を返す
        let adopted = decisions.iter().rev().find_map(|own| own.adopted);
        let adopted = adopted.filter(|_| head.state == State::Accepted);
        let (needed, why) = adopted.unwrap_or((now.needed, now.why));
        let mut seen = match head.state {
            State::Open | State::Returned => Some(self.look(&own, true)?),
            _ => None,
        };
        if let Some(seen) = seen.as_mut().filter(|_| tries) {
            seen.tried = self.tried(&own, seen)?;
        }
        let behind = seen.as_ref().is_some_and(|seen| own.is_behind(seen));
        let examined = seen.map(|seen| own.examined(true, &seen));

        let near = match examined.is_some() && tries {
            true => self.similar(&own, &[])?,
            false => None,
        };
        let mut basis = Vec::new();
        for to in self.refs(obj, Role::Basis)? {
            let ai = |to: Shown| -> Result<_, StoreError> {
                let value = self.pointed(&to.0)?;
                Ok((to, value.map_or(Ai::new(Permit::Deny, []), |own| own.ai)))
            };
            basis.push(to.map(ai).transpose()?);
        }
        let (mut evidence, mut withheld) = (Vec::new(), 0);
        for own in saved.evidence {
            let to = own.to.clone().map(|own| own.body);
            let shown = self.reference(&own.to.column())?;
            let Some((value, shown)) = self.evidence(&to)?.zip(shown) else {
                withheld += 1;
                continue;
            };
            evidence.push(Proved {
                id: own.id,
                now: self.still(&to)?,
                to: shown,
                ai: value.ai,
                role: own.role,
                depth: own.depth,
                excerpt: self.excerpt(own.excerpt, &to)?,
                note: self.apart(own.note)?,
            });
        }
        let mut cancelled = Vec::new();
        for (id, reason) in saved.cancel {
            let (column, role) = knowledge::proof(self.tx, id)?;
            let to = cited(self.tx, &column)?.map(|own| own.body);
            let shown = match self.evidence(&to)?.zip(self.reference(&column)?) {
                Some((value, to)) => Some((to, value.ai, role, self.apart(Some(reason))?)),
                None => None,
            };
            cancelled.push((id, shown));
        }
        let removed = own.remove.iter();
        let removed = removed.map(|own| {
            let (id, kind, to) = knowledge::relation(self.tx, *own)?;
            Ok::<_, StoreError>((id, kind, self.object(to)?))
        });
        let forgotten = own.forget.iter().map(|id| {
            let (side, text) = self.example(*id)?.ok_or_else(broken)?;
            Ok::<_, StoreError>((*id, side, text))
        });
        let forgotten = forgotten.collect::<Result<_, _>>()?;
        let (mut base, mut current) = (None, None);
        if let Some(target) = own.target {
            current = knowledge::newest(self.tx, target.id())?;
            // 変更案の値には、見ていた版の値も合わせてあるが、変更案だけを人が緩めれば、送れないこともある
            if let Found::Shown(known) = self.knowledge(target.id(), target.part())? {
                base = Some((known.own, self.refs(target, Role::Basis)?));
            }
        }
        let mut scope = None;
        if let (Some(written), Some(target)) = (&own.scope.written, own.target) {
            let now = scopes::value(self.tx, target)?.filter(|now| self.readable(now));
            let now = now.filter(|_| examined.is_some());
            let now = now.unwrap_or_else(|| written.clone());
            scope = Some((now.clone(), own.scope.on(&now)));
        } else if examined.is_some() && !masked {
            scope = self.narrowed(&own, obj, &around)?;
        }
        let mut authors = Vec::new();
        for by in self::current(self, obj.id())?.ok_or_else(broken)?.authors {
            if !authors.contains(&by) {
                authors.push(by);
            }
        }
        let (cited, removed) = (own.basis.len(), removed.collect::<Result<_, _>>()?);
        let replaces = std::mem::take(&mut own.replaces).into_iter();
        let replaces = replaces.map(|own| self.object(own));
        let relations = std::mem::take(&mut own.relations).into_iter();
        let relations = relations.map(|(kind, to)| Ok((kind, self.object(to)?)));
        let replaced_by = own.replaced_by.take().map(|own| self.object(own));
        (own.basis, own.evidence, own.cancel) = Default::default();
        Ok(Plan {
            head,
            own,
            replaces: replaces.collect::<Result<_, _>>()?,
            replaced_by: replaced_by.transpose()?,
            relations: relations.collect::<Result<_, StoreError>>()?,
            basis,
            cited,
            evidence,
            withheld,
            cancelled,
            removed,
            forgotten,
            authors,
            base,
            current,
            scope,
            needed,
            why,
            masked: masked && adopted.is_none(),
            behind,
            examined,
            near: near.unwrap_or_default(),
            decisions,
        })
    }

    /// 採用で前より狭まるなら、前の値と、作る版の値。前の知識を送れなければ、示さない（KBP-11）
    fn narrowed(
        &self,
        own: &Proposal,
        of: Obj,
        around: &Around,
    ) -> Result<Option<(Scope, Scope)>, StoreError> {
        let mut held = around.target.iter().chain(&around.replaces);
        let shown = held.all(|own| self.readable(&own.own.value));
        let Some(before) = value_before(own, around).filter(|_| shown) else {
            return Ok(None);
        };
        let new = value_after(own, of, around);
        let mut after = Scope::combine_all(&new.own, []);
        for basis in &new.basis {
            let known = scopes::known(self.tx, basis)?;
            after = Scope::combine_all(&after, known.values());
        }
        let narrower = after.denied_since(&before) != Scope::OPEN;
        Ok(narrower.then_some((before, after)))
    }

    /// 別の値を持つ文章
    pub(crate) fn apart(&self, own: Option<Ulid>) -> Result<Apart, StoreError> {
        let Some(id) = own else {
            return Ok(None);
        };
        let read = |value: Scope| Ok((words(self.tx, id)?, value.ai));
        // `index` で、件の外なら、どの相手にも送れるときだけ返す
        let found = self.within(&Scope::OPEN, || self.pass(Obj::text(id), read))?;
        Ok(Some(match found {
            Found::Shown(own) => Some(own),
            _ => None,
        }))
    }

    /// 公開範囲で送れる抜粋でも、原本との照合を待つ間は伏せて知らせる
    pub(crate) fn excerpt(&self, own: Option<Ulid>, to: &Ref) -> Result<Apart, StoreError> {
        let shown = self.apart(own)?;
        if let Some(id) = own
            && matches!(shown, Some(Some(_)))
            && *self.reader != Reader::Human
            && records::waits(self.tx, id, to)?
        {
            if let Some(store) = self.store {
                store
                    .pending_excerpt
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
            return Ok(Some(None));
        }
        Ok(shown)
    }

    /// KBPのものは、今の版と、Gitのものは、索引と、ほかの製品の記録は、最後に確かめた様子と比べる
    pub(crate) fn still(&self, to: &Ref) -> Result<&'static str, StoreError> {
        if to.is_git() {
            return documents::still(self, to);
        }
        if let Some(own) = records::still(self, to)? {
            return Ok(own);
        }
        let Some((target, id, version)) = to.object() else {
            return Ok("unknown");
        };
        let newest = match Kind::from_name(target.name()) {
            Some(Kind::Knowledge) => knowledge::newest(self.tx, id)?,
            Some(Kind::Proposal) => newest(self.tx, id)?,
            Some(Kind::Source) => material::newest(self.tx, id)?,
            Some(Kind::Entry) => None,
            _ => return Ok("unknown"),
        };
        Ok(match self.pointed(to)? {
            None => "missing",
            Some(_) if newest == version => "same",
            Some(_) => "changed",
        })
    }

    /// 今ある前提、一般化、置き換えのうち、両方の知識を送れるもの
    fn edges(&self) -> Result<Vec<Edge>, StoreError> {
        let mut known = BTreeMap::new();
        let mut sent = |own: Ulid| -> Result<bool, StoreError> {
            if let Some(own) = known.get(&own) {
                return Ok(*own);
            }
            let newest = knowledge::newest(self.tx, own)?.ok_or_else(broken)?;
            let found = self.pass(knowledge::object(own, newest)?, |_| Ok(()))?;
            let found = matches!(found, Found::Shown(()));
            known.insert(own, found);
            Ok(found)
        };
        let mut all = Vec::new();
        for own in knowledge::edges(self.tx)? {
            if sent(own.1)? && sent(own.2)? {
                all.push(own);
            }
        }
        Ok(all)
    }

    /// 採用で要った判断のうち、送れる訳だけで決めたもの。人が決める訳を一つも送れなければ、ふつうの「別の人」とする
    fn judged(
        &self,
        decision: Ulid,
        (needed, why): (Needed, Option<Why>),
        of: (Obj, &Scope),
    ) -> Result<(Needed, Option<Why>), StoreError> {
        let sql = "SELECT why, cause FROM decision_causes WHERE decision = ?1 ORDER BY n";
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([decision.to_string()])?;
        let mut hidden = false;
        while let Some(row) = rows.next()? {
            if self.sends(&cause::read(&row.get::<_, String>(1)?)?, of)? {
                let why = Why::from_name(&row.get::<_, String>(0)?).ok_or_else(broken)?;
                return Ok((Needed::Person, Some(why)));
            }
            hidden = true;
        }
        Ok(match hidden {
            true => (Needed::Other, None),
            false => (needed, why),
        })
    }

    /// `head` は、開いている変更案の版と、その値
    fn decisions(&self, head: (Obj, &Scope)) -> Result<Vec<Decided>, StoreError> {
        let own = head.0.id();
        let sql = "SELECT id, result, by_author, reason, op_id, by_kind, by_id, channel, source,
                          at, needed, why, version, decided_kind, decided_id
                   FROM decisions JOIN operations USING (op_id) WHERE proposal = ?1
                   ORDER BY decisions.rowid";
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([own.to_string()])?;
        let mut all = Vec::new();
        while let Some(row) = rows.next()? {
            let text = |at: usize| row.get::<_, Option<String>>(at);
            let (source, why) = (text(8)?, text(11)?);
            let decided = text(13)?.map(|kind| read_by(&kind, id(row, 14)?).ok_or_else(broken));
            let needed = text(10)?.map(|own| Needed::from_name(&own).ok_or_else(broken));
            let needed = needed.transpose()?;
            // 判断からは、判断した版の中身が分かることがある。人が書いた理由には制限がないので、版の値を合わせる
            let of = match self.pass(object(own, row.get(12)?)?, |own| Ok(own.ai))? {
                Found::Shown(own) => Some(own),
                _ => None,
            };
            let reason = self.apart(id_or_none(row, 3)?)?;
            let both = |((body, ai), of): ((String, Ai), &Ai)| (body, ai.combine(of));
            // 理由には、判断した版の値を合わせる
            let within = |own: Apart| own.map(|own| own.zip(of.as_ref()).map(both));
            let adopted = needed.filter(|_| of.is_some());
            let adopted = adopted.map(|own| {
                let why = why.and_then(|own| Why::from_name(&own));
                self.judged(id(row, 0)?, (own, why), head)
            });
            let review = self.reviewed(id(row, 0)?)?.map(|own| Reviewed {
                reason: within(own.reason),
                ..own
            });
            all.push(Decided {
                review,
                id: id(row, 0)?,
                result: State::from_name(&row.get::<_, String>(1)?).ok_or_else(broken)?,
                by_author: row.get(2)?,
                reason: within(reason),
                op: id(row, 4)?,
                decided: decided.transpose()?,
                by: read_by(&row.get::<_, String>(5)?, id(row, 6)?).ok_or_else(broken)?,
                channel: row.get(7)?,
                source: source.map(|own| self.reference(&own)).transpose()?,
                at: Time(unsigned(row, 9)?),
                adopted: adopted.transpose()?,
            });
        }
        Ok(all)
    }

    fn reviewed(&self, record: Ulid) -> Result<Option<Reviewed>, StoreError> {
        let sql = "SELECT act, reason, op_id, by_kind, by_id, channel, source, at
                   FROM decision_reviews JOIN operations USING (op_id) WHERE decision = ?1";
        let read = |row: &Row| {
            let source: Option<String> = row.get(6)?;
            Ok(Reviewed {
                act: Act::from_name(&row.get::<_, String>(0)?).ok_or_else(broken)?,
                reason: self.apart(id_or_none(row, 1)?)?,
                op: id(row, 2)?,
                by: read_by(&row.get::<_, String>(3)?, id(row, 4)?).ok_or_else(broken)?,
                channel: row.get(5)?,
                source: source.map(|own| self.reference(&own)).transpose()?,
                at: Time(unsigned(row, 7)?),
            })
        };
        let mut found = self.tx.prepare_cached(sql)?;
        let found = found.query_row([record.to_string()], |row| Ok(read(row)));
        found.optional()?.transpose()
    }

    /// 変更案に挙げられたものの、今の状態。**送れるかを先に見て、送れないものは、何も入れない**（KBP-11）
    /// `tries` なら、照合例も試す。すぐに採用するものは、当てた後に、だれでも同じに試す
    pub fn seen(&self, own: &Proposal, tries: bool) -> Result<Seen, StoreError> {
        let mut seen = self.look(own, false)?;
        if tries {
            seen.tried = self.tried(own, &seen)?;
        }
        Ok(seen)
    }

    /// `saved` は、もう出してある変更案か。そこに書かれた、取り消す根拠の指す先を送れなければ、送れないものとする。
    /// これから書くものでは、ないのと同じに見せる
    fn look(&self, own: &Proposal, saved: bool) -> Result<Seen, StoreError> {
        let mut seen = Seen {
            saved,
            ..Seen::default()
        };
        let held = self.held(own)?;
        for (basis, at) in own.basis.iter().zip(1..) {
            if basis.is_git() {
                let place = Place::Basis(at);
                match self.verified(basis, &held)? {
                    Ok(true) => {}
                    Ok(false) => seen.unread.push(place),
                    Err(own) => seen.closed.push((place, own, None)),
                }
                continue;
            }
            if let Some(own) = self.gone(basis, &held, false)? {
                seen.closed.push((Place::Basis(at), own, None));
                continue;
            }
            // 送れないものを元に挙げても、断らずに、値を厳しくする
            let closed = match self.closed(basis)? {
                (_, None) => continue,
                (_, Some(Reason::RefMissing)) => Reason::SourceUnknown,
                (_, Some(own)) => own,
            };
            seen.closed.push((Place::Basis(at), closed, None));
        }
        for (own, at) in own.evidence.iter().zip(1..) {
            let place = Place::Part(Field::Reference, at);
            let closed = match own.to.is_git() {
                // 送れないことを、失われたことより先に示す
                false => match self.unusable(&own.to)? {
                    Some(Reason::RefWithheld) => Some(Reason::RefWithheld),
                    closed => self.gone(&own.to, &held, true)?.or(closed),
                },
                true if self.evidence(&own.to)?.is_none() && self.pointed(&own.to)?.is_some() => {
                    Some(Reason::RefWithheld)
                }
                true => {
                    let found = self.verified(&own.to, &held)?;
                    seen.unread.extend((found == Ok(false)).then_some(place));
                    found.err()
                }
            };
            seen.closed.extend(closed.map(|own| (place, own, None)));
        }
        for (place, obj) in own.current() {
            let newest = knowledge::newest(self.tx, obj.id())?;
            // 今の版だけが送れないこともある。その番号も示さない
            let closed = match (self.knows(obj)?, newest) {
                (None, Some(newest)) => {
                    let now = self.knows(knowledge::object(obj.id(), newest)?)?;
                    if now.is_none() {
                        let state = knowledge::whole(self.tx, obj.id())?;
                        let state = state.ok_or_else(broken)?.state;
                        seen.newest.insert(obj.id(), (newest, state));
                    }
                    now
                }
                (closed, _) => closed,
            };
            seen.closed
                .extend(closed.map(|own| (place, own, Some(obj))));
        }
        for ((_, obj), at) in own.relations.iter().zip(1..) {
            let closed = self.knows(*obj)?;
            let closed = closed.map(|own| (Place::Relation(at), own, Some(*obj)));
            seen.closed.extend(closed);
        }
        let target = own.target.map(|own| own.id());
        if let Some(target) = target.filter(|own| seen.newest.contains_key(own)) {
            let mut now = knowledge::current(self.tx, target)?.ok_or_else(broken)?;
            let mut kept = Vec::new();
            for evidence in now.evidence {
                let shown = self.evidence(&evidence.1)?.is_some();
                if !shown && saved {
                    let at = own.cancel.iter().position(|own| own.0 == evidence.0);
                    let place = at.map(|at| Place::Nth("cancel_evidence", at + 1));
                    let closed = place.map(|own| (own, Reason::RefWithheld, None));
                    seen.closed.extend(closed);
                }
                if shown || saved {
                    kept.push(evidence);
                }
            }
            now.evidence = kept;
            // 相手の別の版だけを送れることがある。重なりを断ると、送れない版との関係があると分かる（KBP-11）
            let mut relations = Vec::new();
            for relation in now.relations {
                let cut = saved && own.remove.contains(&relation.0);
                if cut || !matches!(self.pass(relation.2, |_| Ok(()))?, Found::Withheld) {
                    relations.push(relation);
                }
            }
            now.relations = relations;
            let mut examples = Vec::new();
            for (id, example) in self.examples(target)? {
                let at = own.forget.iter().position(|own| *own == id);
                if let (None, Some(at), true) = (&example, at, saved) {
                    let place = Place::Nth("remove_examples", at + 1);
                    seen.closed.push((place, Reason::RefWithheld, None));
                }
                examples.extend(example.map(|own| own.own));
            }
            let obj = knowledge::object(target, now.version)?;
            let own = knowledge::load(self.tx, obj)?;
            let value = scopes::value(self.tx, obj)?.ok_or_else(broken)?;
            let basis = self.refs(obj, Role::Basis)?;
            seen.target = Some(Target {
                now,
                own: own.try_map(|_, id| words(self.tx, id))?,
                value,
                basis: basis.iter().flatten().map(ToString::to_string).collect(),
                examples,
                unseen: Vec::new(),
            });
        }
        if !own.relations.is_empty() || own.replaced_by.is_some() {
            seen.edges = self.edges()?;
        }
        for to in own.quoted() {
            if let Entry::Vacant(own) = seen.originals.entry(to.to_string()) {
                own.insert(self.original(&to)?);
            }
        }
        // 対象の語を書かない種類では、辞書を読まない
        let before = seen.target.iter().flat_map(|own| &own.own.topics);
        let ours = own.synonyms().map(|own| own.1);
        let ours = own.draft.topics.iter().map(|own| &**own).chain(ours);
        let before = before.filter(|_| !own.draft.topics.is_empty());
        let ends = own.edits.iter().filter_map(|own| match &own.to {
            Axis::Topic(own) => Some(&**own),
            Axis::Work(_) => None,
        });
        let edits = own.adds().chain(own.cuts()).map(|own| own.1);
        let ours = ours.chain(ends).chain(edits).map(|own| (own, true));
        for (own, mine) in ours.chain(before.map(|own| (&**own, false))) {
            if seen.words.contains_key(own) {
                continue;
            }
            let word = crate::word(own.into());
            let (mut tied, mut bound) = (Vec::new(), Vec::new());
            if mine {
                let all = self.dictionary()?;
                (tied, bound) = (all.tied(&word), all.bound(&word));
            }
            let even = word.even;
            seen.words.insert(own.into(), Looked { even, tied, bound });
        }
        Ok(seen)
    }

    /// 対象の知識の今の版が、もう挙げている、Gitの参照と、ほかの製品の記録
    fn held(&self, own: &Proposal) -> Result<Vec<Ref>, StoreError> {
        let target = own.target.map(|own| own.id());
        let newest = target.map(|own| Ok::<_, StoreError>((own, knowledge::newest(self.tx, own)?)));
        let Some((id, Some(version))) = newest.transpose()? else {
            return Ok(Vec::new());
        };
        let mut all = Vec::new();
        for own in self.columns(knowledge::object(id, version)?, Role::Basis)? {
            all.push(cited(self.tx, &own)?.map(|own| own.body));
        }
        let evidence = knowledge::evidence(self.tx, id)?.into_iter();
        all.extend(evidence.map(|own| own.1));
        all.retain(|own| own.is_git() || !Used::all(own).is_empty());
        // 送れないものは、挙げてあることも分からないようにする
        let mut shown = Vec::new();
        for own in all {
            if !self.hides(&own)? {
                shown.push(own);
            }
        }
        Ok(shown)
    }

    /// 挙げたGitの参照を使えるか。確かめられなければ偽。送れない文書では、あるかを見ずに偽にする。答えの違いから、あるかが分かる
    /// ため（KBP-11）。`held` にあるものは、前に確かめて使っているので、後で読めなくなっていてもよい
    fn verified(&self, to: &Ref, held: &[Ref]) -> Result<Result<bool, Reason>, StoreError> {
        if to.is_pinned() && held.iter().any(|own| own.same_source(to)) {
            return Ok(Ok(true));
        }
        Ok(match self.closed(to)? {
            (_, Some(reason)) => Err(reason),
            (true, None) => InGit::default().verify(to),
            (false, None) => self.looked.git.verify(to),
        })
    }

    /// 挙げた記録が、元の製品にないか、失われたか、尋ねられなかったので、使えない理由。もう挙げているものは、後で失われてもよい
    fn gone(&self, to: &Ref, held: &[Ref], proof: bool) -> Result<Option<Reason>, StoreError> {
        if held.iter().any(|own| own.same_source(to)) {
            return Ok(None);
        }
        for (used, answer) in self.looked.records.of(to) {
            let known = scopes::is_confirmed(self.tx, used.obj)?;
            let refused = answer.refused(used.version, known, proof);
            if refused.is_some() {
                return Ok(refused);
            }
        }
        Ok(None)
    }

    /// 変更案の一つの版が挙げ、引用した、Gitの参照と、ほかの製品の記録。記録には、原本の文も要るかを付ける。終わったものと、送れない
    /// ものでは空
    pub fn outside(&self, id: Ulid, version: Option<u64>) -> Result<Outside, StoreError> {
        let state = state(self.tx, id)?;
        if !matches!(state, Some(State::Open | State::Returned)) {
            return Ok(Outside::default());
        }
        let newest = newest(self.tx, id)?;
        let found = self.version(Kind::Proposal, id, version, newest, |obj, _, _| {
            let own = self::version(self.tx, obj)?.own;
            Ok((own.git_refs(), own.records()))
        })?;
        Ok(match found {
            Found::Shown(own) => own,
            _ => Outside::default(),
        })
    }

    /// 引用と抜粋を照らす、原本の文字。別の値を持つ文章（抜粋、補足、理由）は入れない
    fn original(&self, to: &Ref) -> Result<Original, StoreError> {
        if to.is_git() {
            return Ok(match self.pointed(to)? {
                None => Original::Unread,
                Some(own) if !self.readable(&own) => Original::Withheld,
                Some(_) => match self.looked.git.of(to) {
                    Some(Sought::Found {
                        text: Some(body), ..
                    }) => Original::Open(Words {
                        body: body.clone(),
                        ..Words::default()
                    }),
                    _ => Original::Unread,
                },
            });
        }
        if !self.looked.records.of(to).is_empty() {
            if self.pointed(to)?.is_some_and(|own| !self.readable(&own)) {
                return Ok(Original::Withheld);
            }
            return Ok(self.looked.records.original(to));
        }
        let Ref::Object {
            kind, id, version, ..
        } = to
        else {
            return Ok(Original::Unread);
        };
        let obj = Kind::from_name(kind.name()).and_then(|kind| Obj::new(kind, *id, *version));
        let Some(obj) = obj else {
            return Ok(Original::Unread);
        };
        let split = |all: Vec<(Place, &str)>| {
            let (body, others) = all
                .into_iter()
                .partition::<Vec<_>, _>(|own| own.0 == Place::Item(Field::Body));
            Words {
                body: body.iter().map(|own| own.1).collect::<String>().into(),
                others: others.iter().map(|own| own.1.into()).collect(),
                partial: false,
            }
        };
        let found = self.pass(obj, |_| {
            Ok(Some(match obj.kind() {
                Kind::Entry => Words {
                    body: entry::body(self.tx, *id)?.into(),
                    ..Words::default()
                },
                Kind::Knowledge => {
                    let mut all = Vec::new();
                    knowledge::load(self.tx, obj)?.try_map(|place, id| {
                        all.push((place, words(self.tx, id)?));
                        Ok::<_, StoreError>(())
                    })?;
                    split(all.iter().map(|own| (own.0, &*own.1)).collect())
                }
                Kind::Proposal => split(self::version(self.tx, obj)?.own.texts()),
                Kind::Source => {
                    let mut others = Vec::new();
                    let own = material::load(self.tx, obj)?.ok_or_else(broken)?;
                    if own.class == Class::Archive {
                        return Ok(self.copy_body(*id, &own).map(|body| Words {
                            body,
                            ..Words::default()
                        }));
                    }
                    own.try_map(|_, own| {
                        others.push(own);
                        Ok::<_, StoreError>(())
                    })?;
                    Words {
                        others,
                        partial: true,
                        ..Words::default()
                    }
                }
                _ => return Ok(None),
            }))
        })?;
        Ok(match found {
            Found::Shown(Some(own)) => Original::Open(own),
            Found::Withheld => Original::Withheld,
            _ => Original::Unread,
        })
    }

    /// 投入の元に挙げたGitの文書の、確かめられなかった場所。使えないGitの文書か、ほかの製品の記録があれば、断る理由。送れないだけなら、
    /// 断らない
    pub fn unread_basis(&self, basis: &[Ref]) -> Result<Result<Vec<Place>, Reject>, StoreError> {
        let mut unread = Vec::new();
        for (own, at) in basis.iter().zip(1..) {
            let place = Place::Basis(at);
            let verified = match own.is_git() {
                true => self.verified(own, &[])?,
                false => self.gone(own, &[], false)?.map_or(Ok(true), Err),
            };
            match verified {
                Ok(true) => {}
                Ok(false) => unread.push(place),
                Err(reason) => {
                    let place = Some(place);
                    return Ok(Err(Reject {
                        place,
                        ..reason.into()
                    }));
                }
            }
        }
        Ok(Ok(unread))
    }

    /// 写しの記録の本文。行の番号はファイルのまま。ファイルがないか、照合値が違えば `None`
    fn copy_body(&self, id: Ulid, own: &Material<String>) -> Option<Text> {
        let mut read = self.copied.borrow_mut();
        let body = read.entry(id).or_insert_with(|| {
            let file = own.files.first()?;
            let text = crate::archive::copy_text(self.folder?, &file.name, &file.sha256)?;
            let unquote = |own: &str| serde_json::from_str::<String>(own).ok();
            archive::bodies_by_line(&text, &unquote).map(Text::from)
        });
        body.clone()
    }

    fn knows(&self, obj: Obj) -> Result<Option<Reason>, StoreError> {
        let to = Ref::parse(&obj.to_string()).ok_or_else(broken)?;
        self.unusable(&to)
    }

    /// 根拠にする参照を、使えない理由。送れないことを先に示す
    fn unusable(&self, to: &Ref) -> Result<Option<Reason>, StoreError> {
        Ok(match self.closed(to)? {
            (true, _) => Some(Reason::RefWithheld),
            (false, reason) => reason,
        })
    }

    /// 参照の範囲に送れないものがあるかと、値の分からないものがあるときなどの、使えない理由。範囲の全部を見る。
    /// 相手の記録とGitは、値が分かるかで決める
    fn closed(&self, to: &Ref) -> Result<(bool, Option<Reason>), StoreError> {
        let basis = match to.basis() {
            Err(reason) => return Ok((false, Some(reason))),
            Ok(None) => return Ok((false, Some(to.unknown_source()))),
            Ok(Some(own)) => own,
        };
        if let Basis::Document(own) = &basis {
            let all = self.collections()?;
            let known = documents::scope(all, own);
            let closed = known.is_some_and(|own| !self.readable(&own));
            let active = all.iter().any(|one| one.active && one.repo == own.repo);
            return Ok((closed, (!active).then_some(Reason::NotCollected)));
        }
        let known = self.known(&basis)?;
        let own = |own: Obj| own.kind().is_own();
        let reason = basis
            .unknown(&known)
            .map(|one| match one.obj.is_some_and(own) {
                true => Reason::RefMissing,
                false => one.reason,
            });
        Ok((!known.values().all(|own| self.readable(own)), reason))
    }
}
