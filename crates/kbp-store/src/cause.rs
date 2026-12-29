//! 印と日時のきっかけを、読む相手に見せてよいか決める所（`docs/detail.md` の4章「見直しの印」）。書くときに残したきっかけと、
//! **読むときの、今の値**で決めるので、伏せたものが後で送れるようになれば、印と日時も見えるようになる。

use std::collections::HashMap;
use std::fmt::Write;

use kbp_rules::cause::Cause;
use kbp_rules::ids::Time;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::refs::Ref;
use kbp_rules::visibility::{Reader, Scope};
use kbp_rules::written::Basis;
use rusqlite::Connection;

use crate::change::{broken, id};
use crate::changes::unsigned;
use crate::revs::table;
use crate::{StoreError, Texts, View, documents, scopes};

/// 参照の指す先を送れるときに見せるもの。Gitの文書は、使うときに付けたIDで持つので、パスは残らない
pub(crate) fn of(conn: &Connection, to: &Ref) -> Result<Cause, StoreError> {
    Ok(match to.basis() {
        Ok(Some(Basis::Objects { first, last })) => Cause::turns(first, last),
        Ok(Some(Basis::Document(own))) => {
            Cause::one(documents::find(conn, &own)?.ok_or_else(broken)?)
        }
        // 値を知らないものは、根拠にできない
        _ => return Err(broken()),
    })
}

/// DBの列のきっかけ
pub(crate) fn read(column: &str) -> Result<Cause, StoreError> {
    Cause::parse(column).ok_or_else(broken)
}

impl View<'_> {
    /// 読む相手に見せてよいきっかけか。`of` は、きっかけの付いた対象と、その値。
    ///
    /// `index` では、件の外で決めるときも、対象の値で決める（[`View::within`]）
    pub(crate) fn sends(&self, own: &Cause, of: (Obj, &Scope)) -> Result<bool, StoreError> {
        if *self.reader == Reader::Human {
            return Ok(true);
        }
        let item = self.item();
        let item = item.as_ref().unwrap_or(of.1);
        for basis in own.all() {
            if basis == Basis::one(of.0) {
                continue;
            }
            let known = scopes::known(self.tx, &basis)?;
            let sent = |own: &Scope| match self.reader {
                Reader::Index => own.covers(item),
                _ => self.readable(own),
            };
            if basis.unknown(&known).is_some() || !known.values().all(sent) {
                return Ok(false);
            }
            for obj in known.keys() {
                if self.pending(*obj)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// 知識か変更案が、読む相手に見えるもので、最後に変わった日時
    pub(crate) fn moved_at(&self, of: (Obj, &Scope)) -> Result<Time, StoreError> {
        let (kind, id) = (of.0.kind(), of.0.id().to_string());
        let table = table(kind).ok_or_else(broken)?;
        let sql = format!(
            "SELECT last.at, shown.at, rev, shown_rev FROM {table} AS own
             JOIN operations AS last ON last.op_id = changed
             JOIN operations AS shown ON shown.op_id = own.shown WHERE id = ?1"
        );
        let mut found = self.tx.prepare_cached(&sql)?;
        let whole = found.query_row([&id], |row| {
            Ok((unsigned(row, 0), unsigned(row, 1), row.get(2)?, row.get(3)?))
        });
        let (last, shown, rev, shown_rev): (_, _, u64, u64) = whole?;
        if rev == shown_rev || *self.reader == Reader::Human {
            return Ok(Time(last?));
        }
        let sql = "SELECT cause, at FROM touches JOIN operations USING (op_id)
                   WHERE obj = ?1 AND rev > ?2 ORDER BY rev DESC";
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query((format!("{}/{id}", kind.name()), shown_rev))?;
        while let Some(row) = rows.next()? {
            let cause = read(row.get_ref(0)?.as_str().map_err(|_| broken())?)?;
            if self.sends(&cause, of)? {
                return Ok(Time(unsigned(row, 1)?));
            }
        }
        Ok(Time(shown?))
    }

    /// 知識の [`Self::moved_at`] を、まとめて読む。件数が多いので、一つずつは問い合わせない。`all` はIDの順で、日時には、最後に変えた
    /// 操作のものが入っている。それを見せてよければ、そのままにする
    pub(crate) fn move_all(&self, all: &mut [Texts]) -> Result<(), StoreError> {
        if *self.reader == Reader::Human {
            return Ok(());
        }
        let sql = "SELECT k.id, cause, t.rev = k.rev, t.op_id, shown FROM knowledge AS k
                   CROSS JOIN touches AS t ON obj = ?1 || '/' || k.id AND t.rev > shown_rev
                   WHERE k.rev > shown_rev ORDER BY k.id, t.rev DESC";
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([Kind::Knowledge.name()])?;
        let at = |op: &str| -> Result<Time, StoreError> {
            let sql = "SELECT at FROM operations WHERE op_id = ?1";
            let mut found = self.tx.prepare_cached(sql)?;
            Ok(Time(found.query_row([op], |row| Ok(unsigned(row, 0)))??))
        };
        // 決まった知識。同じきっかけは多いので、`index` のほかでは、一度だけ調べる
        let mut sent = HashMap::<String, bool>::new();
        let (mut done, mut hidden, mut name) = (None, None, String::new());
        while let Some(row) = rows.next()? {
            let id = id(row, 0)?;
            if done == Some(id) {
                continue;
            }
            let Ok(place) = all.binary_search_by_key(&id, |own| own.obj.id()) else {
                done = Some(id);
                continue;
            };
            let own = &mut all[place];
            let column = row.get_ref(1)?.as_str().map_err(|_| broken())?;
            // 値の変わった版が、今の版のままなら、読めている
            name.clear();
            let _ = write!(name, "{}", own.obj);
            let known = sent.get(column).copied();
            let shown = match known.filter(|_| *self.reader != Reader::Index) {
                _ if column == name => true,
                Some(own) => own,
                None => {
                    let shown = self.sends(&read(column)?, (own.obj, &own.value))?;
                    sent.insert(column.into(), shown);
                    shown
                }
            };
            if !shown {
                // 後に送れるきっかけがなければ、いつも見せる操作の日時になる
                own.at = at(&row.get::<_, String>(4)?)?;
                hidden = Some(id);
                continue;
            }
            if hidden == Some(id) || !row.get::<_, bool>(2)? {
                own.at = at(&row.get::<_, String>(3)?)?;
            }
            done = Some(id);
        }
        Ok(())
    }
}
