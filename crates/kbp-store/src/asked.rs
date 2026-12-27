//! 操作の終わりに、人が認めた公開範囲と、「元に戻す」変更案をそろえるために読むもの（`docs/detail.md` の4章「伏せられた知識を
//! 尋ねる」）。どうそろえるかは、`kbp-rules` が今の状態だけで決める。

use std::collections::BTreeSet;

use kbp_rules::actors::By;
use kbp_rules::change::{Change, State, Stricter};
use kbp_rules::decision::Decision;
use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::Impact;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::scope::{Asked, Settling, Why};
use kbp_rules::visibility::{Ledger, Scope};
use kbp_rules::written::Basis;
use rusqlite::{Connection, OptionalExtension};

use crate::change::{Work, broken, id, id_or_none, words};
use crate::revs::{Counter, next_number};
use crate::value::read_scope;
use crate::{StoreError, knowledge, proposal, scopes};

/// だれの操作か。相手の値の読み直しと `init` では、人もエージェントもいない
#[derive(Clone, Default)]
pub(crate) struct Who {
    /// 変更案の作成者。WMHを読む自動処理の担当か、操作した人。どちらもいなければ、知識の今の版の案を書いた人
    pub(crate) author: Option<By>,
    pub(crate) agent: bool,
    /// 人が本人として行ったか
    pub(crate) itself: bool,
    /// エージェントが書いたものに結ぶ、発端の会話のTurn
    pub(crate) origin: Option<Basis>,
}

/// 知識の行の、置き換え先、有効性、人が認めた範囲
fn row(conn: &Connection, own: Ulid) -> Result<(Option<Ulid>, State, Scope), StoreError> {
    let sql = "SELECT replaced_by, state, agreed FROM knowledge WHERE id = ?1";
    let mut found = conn.prepare_cached(sql)?;
    let mut rows = found.query([own.to_string()])?;
    let row = rows.next()?.ok_or_else(broken)?;
    let state = State::from_name(&row.get::<_, String>(1)?).ok_or_else(broken)?;
    let agreed = read_scope(&row.get::<_, String>(2)?).ok_or_else(broken)?;
    Ok((id_or_none(row, 0)?, state, agreed))
}

/// 確認待ちの「元に戻す」変更案。この操作で終わったものは除く
fn asked(work: &Work, own: Ulid) -> Result<Option<Asked>, StoreError> {
    let sql = "SELECT id FROM proposals WHERE target = ?1 AND restores = 1 AND state = 'open'";
    let mut found = work.tx.prepare_cached(sql)?;
    let found = found.query_row([own.to_string()], |row| Ok(id(row, 0)));
    let Some(found) = found.optional()?.transpose()? else {
        return Ok(None);
    };
    let end = work.revised.end(Kind::Proposal, found);
    if end.is_some_and(|own| own.0 != State::Open) {
        return Ok(None);
    }
    let version = proposal::newest(work.tx, found)?.ok_or_else(broken)?;
    let obj = Obj::new(Kind::Proposal, found, Some(version)).ok_or_else(broken)?;
    let old = proposal::version(work.tx, obj)?.own;
    Ok(Some(Asked {
        obj,
        target: old.target.ok_or_else(broken)?,
        scope: old.scope,
        reason: old.reason,
        next: next_number(work.tx, Counter::Version(Kind::Proposal, found))?,
    }))
}

/// この操作で変わった知識の、終わりの状態。値と版と有効性を、すべて当てた後に呼ぶ
pub(crate) fn settling(
    work: &Work,
    changes: &[Change],
    stricter: &[Stricter],
    who: &Who,
) -> Result<Vec<Settling>, StoreError> {
    let (tx, values) = (work.tx, &work.values);
    let moved: BTreeSet<Obj> = values.own().into_iter().collect();
    let roots: Vec<Obj> = values.roots().collect();
    let mut ledger: Option<Ledger<Obj>> = None;

    let decided = changes.iter().find_map(|own| match own {
        Change::Decide(own) => Some(own),
        _ => None,
    });
    let adopted = decided.and_then(|own| Some((own.of, own.adopted.as_ref()?)));
    // 却下した「元に戻す」変更案の、対象と、戻さないと決めた分
    let rejected = match decided {
        Some(Decision { of, to, .. }) if *to == State::Rejected => {
            let own = proposal::version(tx, *of)?.own;
            let scope = own.scope.written.filter(|_| own.scope.restores);
            let refused = scope.map(|was| was.denied_since(&own.scope.wanted.on(&was)));
            own.target.map(|own| own.id()).zip(refused)
        }
        _ => None,
    };
    let returned = changes.iter().find_map(|own| match own {
        Change::Review(own) if own.to == Some(State::Returned) => Some(own.of),
        _ => None,
    });

    let mut touched: BTreeSet<Ulid> = work.revised.all(Kind::Knowledge).collect();
    let known = moved.iter().filter(|own| own.kind() == Kind::Knowledge);
    touched.extend(known.map(|own| own.id()));
    touched.extend(&work.marked);
    touched.extend(rejected.iter().map(|own| own.0));
    // この操作で、ほかの知識の置き換え先になったもの
    let mut replaced = Vec::new();
    for (old, to) in work.revised.replaced() {
        let (before, _, agreed) = row(tx, old)?;
        if before != Some(to) {
            replaced.push((to, agreed));
            touched.insert(to);
        }
    }

    let mut all = Vec::new();
    for id in touched {
        // 値だけがあって、中身の行のないものには、認めた範囲もない
        let Some(version) = knowledge::newest(tx, id)? else {
            continue;
        };
        let obj = knowledge::object(id, version)?;
        let own = knowledge::load(tx, obj)?;
        let (_, state, agreed) = row(tx, id)?;
        let end = work.revised.end(Kind::Knowledge, id);
        let value = scopes::value(tx, obj)?.ok_or_else(broken)?;
        let replaced: Vec<Scope> = replaced
            .iter()
            .filter(|own| own.0 == id)
            .map(|own| own.1.clone())
            .collect();
        let before = values.before(obj).filter(|_| moved.contains(&obj));
        let denied = before.map(|was| value.denied_since(was));
        let denied = denied.filter(|own| *own != Scope::OPEN);
        let mut refused = None;
        let why = match (denied, adopted, returned) {
            (Some(denied), ..) if values.is_direct(obj) => {
                refused = who.itself.then_some(denied);
                Why::Direct
            }
            (Some(_), ..) => {
                if ledger.is_none() {
                    ledger = Some(scopes::ledger(tx, &roots)?);
                }
                let sources = ledger.as_ref().map(|own| own.sources_of(&obj));
                let sources = sources.unwrap_or_default();
                let roots = roots.iter().filter(|own| sources.contains(own));
                // 知識と一緒に厳しくした変更案は、それだけがきっかけのときだけ示す
                let (direct, along): (Vec<Obj>, _) =
                    roots.copied().partition(|own| values.is_direct(*own));
                Why::Derived(if direct.is_empty() { along } else { direct })
            }
            (_, Some((of, adopted)), _)
                if !replaced.is_empty()
                    || (adopted.knowledge, adopted.made) == (Some(id), Some(version)) =>
            {
                let narrowed = stricter.iter().find(|own| own.made == Some(obj));
                refused = narrowed
                    .filter(|_| who.itself)
                    .map(|own| own.denied.clone());
                let old = adopted.before.filter(|_| adopted.knowledge == Some(id));
                let old = old.map(|own| knowledge::load(tx, knowledge::object(id, own)?));
                Why::Adopted {
                    of,
                    narrowed: narrowed.is_some(),
                    raised: old
                        .transpose()?
                        .is_some_and(|old| old.impact != Impact::High),
                }
            }
            // 知識を直に緩めるのは、`scope` の変更案の採用だけ
            (None, Some((of, _)), _) if values.is_direct(obj) => Why::Loosened(of),
            (.., Some(of)) => Why::Returned(of),
            _ => Why::Other,
        };
        let ours = rejected.as_ref().filter(|own| own.0 == id);
        let refused = refused.or(ours.map(|own| own.1.clone()));
        let author = who.author.map_or_else(|| knowledge::author(tx, obj), Ok);
        all.push(Settling {
            obj,
            title: words(tx, own.title)?,
            impact: own.impact,
            live: end.map_or(state, |own| own.0) == State::Current,
            value,
            agreed,
            replaced,
            refused: refused.unwrap_or(Scope::OPEN),
            asked: asked(work, id)?,
            why,
            author: author?,
        });
    }
    Ok(all)
}
