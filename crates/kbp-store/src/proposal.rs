//! 変更案の、読み込みと保存。

use kbp_rules::change::State;
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::{Action, Current, Proposal, Seen, Target, Version};
use kbp_rules::reason::{Place, Reason};
use kbp_rules::refs::{Ref, Role};
use kbp_rules::visibility::Scope;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use crate::change::{broken, by_kind, id, id_or_none, internal, read_by, source, words, write};
use crate::changes::unsigned;
use crate::{Found, Proposed, StoreError, View, knowledge, scopes};

fn object(id: Ulid, version: u32) -> Result<Obj, StoreError> {
    Obj::new(Kind::Proposal, id, Some(version)).ok_or_else(broken)
}

/// 今の版。変更案がなければ `None`
pub(crate) fn newest(conn: &Connection, own: Ulid) -> Result<Option<u32>, StoreError> {
    let sql = "SELECT max(version) FROM proposal_versions WHERE id = ?1";
    let mut found = conn.prepare_cached(sql)?;
    Ok(found.query_row([own.to_string()], |row| row.get(0))?)
}

/// 変更案の行
pub(crate) struct Whole {
    action: Action,
    target: Option<Ulid>,
    pub(crate) state: State,
    rev: u32,
    /// 最後に変えた操作の日時
    at: u64,
}

/// ない変更案なら `None`
pub(crate) fn whole(conn: &Connection, own: Ulid) -> Result<Option<Whole>, StoreError> {
    let sql = "SELECT action, target, state, rev, at FROM proposals
               JOIN operations ON operations.op_id = changed WHERE id = ?1";
    let read = |row: &Row| {
        Ok(Whole {
            action: Action::from_name(&row.get::<_, String>(0)?).ok_or_else(broken)?,
            target: id_or_none(row, 1)?,
            state: State::from_name(&row.get::<_, String>(2)?).ok_or_else(broken)?,
            rev: row.get(3)?,
            at: unsigned(row, 4)?,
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
    let sql = "SELECT author_kind, author_id, source FROM proposal_versions
               JOIN operations USING (op_id) WHERE id = ?1 ORDER BY version";
    let mut found = view.tx.prepare_cached(sql)?;
    let mut rows = found.query([own.to_string()])?;
    let (mut authors, mut last) = (Vec::new(), None);
    while let Some(row) = rows.next()? {
        authors.push(read_by(&row.get::<_, String>(0)?, id(row, 1)?).ok_or_else(broken)?);
        last = source(view.tx, row, 2)?;
    }
    Ok(Some(Current {
        version,
        state: whole.state,
        action: whole.action,
        target: whole.target,
        authors,
        source: last,
        readable: matches!(
            view.pass(object(own, version)?, |_| Ok(()))?,
            Found::Shown(())
        ),
    }))
}

/// 見出し
pub(crate) fn load(conn: &Connection, obj: Obj, value: Scope) -> Result<Proposed, StoreError> {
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
    let target = target.map(|own| Obj::parse(&own).ok_or_else(broken));
    Ok(Proposed {
        obj,
        newest: newest(conn, obj.id())?.ok_or_else(broken)?,
        value,
        action: own.action,
        target: target.transpose()?,
        title: text("title")?,
        about: text("about")?,
        state: own.state,
        rev: own.rev,
        at: Time(own.at),
    })
}

/// 版を書く。文章は、先に書いておく。版の行は最後に書く。先に書くと、DBが、子の行を断る
pub(crate) fn save(tx: &Transaction, new: &Version, op: &str) -> Result<(), StoreError> {
    let own = &new.own;
    let version = new.obj.part().ok_or_else(|| internal("版のない変更案"))?;
    let id = new.obj.id().to_string();
    let text = |own: &Ulid| own.to_string();
    let [target, next] = [own.target, own.replaced_by].map(|own| own.map(|own| text(&own.id())));
    if version == 1 {
        let sql = "INSERT INTO proposals(id, action, target, state, rev, changed, op_id)
                   VALUES (?1, ?2, ?3, 'open', 1, ?4, ?4)";
        write(tx, sql, (&id, own.action.name(), &target, op))?;
    }
    for (field, at, body) in &new.texts {
        let sql = "INSERT INTO proposal_texts(id, version, field, n, body)
                   VALUES (?1, ?2, ?3, ?4, ?5)";
        write(tx, sql, (&id, version, field.name(), at, text(body)))?;
    }
    for (own, at) in new.evidence.iter().zip(1_u32..) {
        let sql = "INSERT INTO proposal_evidence(id, version, act, n, evidence, ref, role, depth,
                                                 excerpt, note)
                   VALUES (?1, ?2, 'add', ?3, ?4, ?5, ?6, ?7, ?8, ?9)";
        let row = params![
            id,
            version,
            at,
            text(&own.id),
            own.to.column(),
            own.role.name(),
            own.depth.name(),
            own.excerpt.as_ref().map(text),
            own.note.as_ref().map(text)
        ];
        write(tx, sql, row)?;
    }
    for ((own, reason), at) in new.cancel.iter().zip(1_u32..) {
        let sql = "INSERT INTO proposal_evidence(id, version, act, n, evidence, reason)
                   VALUES (?1, ?2, 'cancel', ?3, ?4, ?5)";
        write(tx, sql, (&id, version, at, text(own), text(reason)))?;
    }
    let added = own.relations.iter().zip(1_u32..);
    let added = added.map(|((kind, to), at)| ("add", at, Some(kind.name()), Some(*to), None));
    let replaced = own.replaces.iter().zip(1_u32..);
    let replaced = replaced.map(|(to, at)| ("replace", at, None, Some(*to), None));
    let removed = own.remove.iter().zip(1_u32..);
    let removed = removed.map(|(own, at)| ("remove", at, None, None, Some(text(own))));
    for (act, at, kind, to, relation) in added.chain(replaced).chain(removed) {
        let sql = "INSERT INTO proposal_relations(id, version, act, n, kind, other, other_version,
                                                  relation)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";
        let (other, part) = (to.map(|own| text(&own.id())), to.and_then(|own| own.part()));
        write(
            tx,
            sql,
            (&id, version, act, at, kind, other, part, relation),
        )?;
    }
    let works: Vec<&str> = own.draft.works.iter().map(|own| own.name()).collect();
    write(
        tx,
        "INSERT INTO proposal_versions(id, version, target, base, next, next_version, kind,
                                       support, impact, works, author_kind, author_id, op_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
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
            by_kind(new.author),
            text(&new.author.id()),
            op
        ],
    )
}

/// 判断を残す。状態は、更新番号と一緒に書く
pub(crate) fn decide(
    tx: &Transaction,
    (id, of, to, reason): (Ulid, Obj, State, Option<Ulid>),
    op: &str,
) -> Result<(), StoreError> {
    let sql = "INSERT INTO decisions(id, proposal, version, result, reason, op_id)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
    let [id, proposal] = [id, of.id()].map(|own| own.to_string());
    let reason = reason.map(|own| own.to_string());
    write(tx, sql, (id, proposal, of.part(), to.name(), reason, op))
}

impl View<'_> {
    /// 変更案に挙げられたものの、今の状態。**送れるかを先に見て、送れないものは、何も入れない**（KBP-11）
    pub fn seen(&self, own: &Proposal) -> Result<Seen, StoreError> {
        let mut seen = Seen::default();
        for (basis, at) in own.basis.iter().zip(1..) {
            // 送れないものを元に挙げても、断らずに、値を厳しくする
            let closed = match self.closed(basis)? {
                (_, None) => continue,
                (_, Some(Reason::BadBasis)) => Reason::BadBasis,
                (_, Some(_)) => Reason::SourceUnknown,
            };
            seen.closed.push((Place::Basis(at), closed, None));
        }
        for (own, at) in own.evidence.iter().zip(1..) {
            let place = Place::Part(kbp_rules::change::Field::Reference, at);
            let closed = self.unusable(&own.to)?;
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
            for own in now.evidence {
                if self.evidence(&own.1)?.is_some() {
                    kept.push(own);
                }
            }
            now.evidence = kept;
            let obj = knowledge::object(target, now.version)?;
            let own = knowledge::load(self.tx, obj)?;
            let basis = self.refs(obj, Role::Basis)?;
            seen.target = Some(Target {
                now,
                own: own.try_map(|_, id| words(self.tx, id))?,
                basis: basis.iter().map(ToString::to_string).collect(),
            });
        }
        if !own.relations.is_empty() || own.replaced_by.is_some() {
            seen.edges = knowledge::edges(self.tx)?;
        }
        Ok(seen)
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
            Ok(None) => return Ok((false, Some(Reason::SourceUnknown))),
            Ok(Some(own)) => own,
        };
        let (mut withheld, mut reason) = (false, None);
        for obj in basis.objects() {
            match scopes::value(self.tx, obj)? {
                Some(own) => withheld |= !self.readable(&own),
                None if obj.kind().is_own() => reason = Some(Reason::RefMissing),
                None => reason = Some(Reason::SourceUnknown),
            }
        }
        Ok((withheld, reason))
    }
}
