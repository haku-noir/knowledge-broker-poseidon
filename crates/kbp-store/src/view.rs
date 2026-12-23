//! 読む操作が、DBの中身を読む所。
//!
//! 一つの時点の内容を読み、**読む相手で絞ってから返す**（KBP-11）。返すものは、必ず [`View::pass`] を通る。

use std::fmt;

use kbp_rules::actors::By;
use kbp_rules::change::Stricter;
use kbp_rules::entry::title;
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::Obj;
use kbp_rules::refs::{Match, Ref, Role};
use kbp_rules::visibility::{Reader, Scope};
use rusqlite::{OptionalExtension, Row, Transaction};

use crate::change::{broken, cited, id, read_by, words};
use crate::changes::unsigned;
use crate::{Reply, Store, StoreError, scopes};

/// 一つの対象を読んだ結果
pub enum Found<T> {
    Shown(T),
    /// 読む相手に送れない
    Withheld,
    Missing,
}

/// 読む相手に返してよい形にした参照。[`View::reference`] だけが作る
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown(Ref);

impl fmt::Display for Shown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// 投入の全体
pub struct Entry {
    pub value: Scope,
    pub body: String,
    pub refs: Vec<Shown>,
    /// 発端。送れない会話でも伏せない
    pub source: Option<Shown>,
    pub by: By,
    pub at: Time,
    pub rev: u32,
}

/// 引いた参照を使っている投入と、使い方の一つ
pub struct Linked {
    pub obj: Obj,
    pub value: Scope,
    pub title: String,
    pub role: Role,
    pub to: Shown,
    pub how: Match,
    pub other_version: bool,
}

pub struct View<'a> {
    pub(crate) tx: &'a Transaction<'a>,
    pub(crate) reader: &'a Reader,
}

impl Store {
    /// `reader` に送れるものだけを読む。鍵は取らず、DBを変えない。`reader` を名乗れるかは、呼ぶ側が確かめる
    pub fn view<T>(
        &self,
        reader: &Reader,
        read: impl FnOnce(&View) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.read_until(self.deadline(), |tx| read(&View { tx, reader }))
    }
}

impl View<'_> {
    /// 送れなければ、`load` を呼ばない
    fn pass<T>(
        &self,
        obj: Obj,
        load: impl FnOnce(Scope) -> Result<T, StoreError>,
    ) -> Result<Found<T>, StoreError> {
        match scopes::value(self.tx, obj)? {
            None => Ok(Found::Missing),
            Some(own) if !own.ai.readable_by(self.reader) => Ok(Found::Withheld),
            Some(own) => load(own).map(Found::Shown),
        }
    }

    pub fn entry(&self, own: Ulid) -> Result<Found<Entry>, StoreError> {
        let obj = Obj::entry(own);
        self.pass(obj, |value| {
            let sql =
                "SELECT body, rev, by_kind, by_id, at FROM entries JOIN operations USING (op_id)
                       WHERE id = ?1";
            let read = |row: &Row| {
                let by = read_by(&row.get::<_, String>(2)?, id(row, 3)?).ok_or_else(broken)?;
                Ok(Entry {
                    value,
                    body: words(self.tx, id(row, 0)?)?,
                    refs: self.refs(obj, Role::Cited)?,
                    source: self.refs(obj, Role::Source)?.pop(),
                    by,
                    at: Time(unsigned(row, 4)?),
                    rev: row.get(1)?,
                })
            };
            let mut found = self.tx.prepare_cached(sql)?;
            let found = found.query_row([own.to_string()], |row| Ok(read(row)));
            found.optional()?.ok_or_else(broken)?
        })
    }

    /// 対象が使った参照を、書かれた順に
    fn refs(&self, obj: Obj, role: Role) -> Result<Vec<Shown>, StoreError> {
        let sql = "SELECT ref FROM refs WHERE obj = ?1 AND role = ?2 ORDER BY n";
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([&*obj.to_string(), role.name()])?;
        let mut all = Vec::new();
        while let Some(row) = rows.next()? {
            all.push(self.reference(&row.get::<_, String>(0)?)?);
        }
        Ok(all)
    }

    /// 参照を返せる形にする。参照は伏せないが、指す対象を送れないと分かっていれば、箇所とパスの文字を
    /// 除く。見出しから、中身が分かることがあるため
    fn reference(&self, column: &str) -> Result<Shown, StoreError> {
        let own = cited(self.tx, column)?.map(|own| own.body);
        let Some((kind, id, version)) = own.object() else {
            return Ok(Shown(own));
        };
        let mut known = scopes::values_of(self.tx, &format!("{}/{id}", kind.name()))?;
        // 版ごとに値があり、その版の値が分かれば、それだけで決める
        if known
            .iter()
            .any(|(obj, _)| obj.kind().is_own() && obj.part() == version)
        {
            known.retain(|(obj, _)| obj.part() == version);
        }
        let sent = known.iter().all(|(_, own)| own.ai.readable_by(self.reader));
        Ok(Shown(if sent { own } else { own.without_words() }))
    }

    /// 厳しくしたことの知らせに付ける、元の参照を入れる
    pub(crate) fn cite(&self, reply: &mut Reply) -> Result<(), StoreError> {
        if let (Some(item), false) = (reply.items.first(), reply.stricter.is_empty()) {
            let all = self.refs(item.obj, Role::Basis)?;
            let of = |own: &Stricter| own.basis.and_then(|at| all.get(at).cloned());
            reply.cited = reply.stricter.iter().map(of).collect();
        }
        Ok(())
    }

    /// `asked` を、本文の元か発端にしている投入と、送れずに省いた件数。同じ版のものを先に並べる
    pub fn linked(
        &self,
        asked: &Ref,
        same_version: bool,
    ) -> Result<(Vec<Linked>, usize), StoreError> {
        let sql = "SELECT obj, role, ref FROM refs WHERE target = ?1 AND role <> 'cited'
                   ORDER BY obj, role, n";
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([asked.target()])?;
        let (mut all, mut withheld) = (Vec::new(), 0);
        while let Some(row) = rows.next()? {
            let [obj, role, to] = [0, 1, 2].map(|at| row.get::<_, String>(at));
            let (obj, to) = (Obj::parse(&obj?).ok_or_else(broken)?, self.reference(&to?)?);
            // 文字を除いた後のもので比べる。元のもので比べると、合い方から見出しを言い当てられる
            let Some((how, other_version)) = asked.finds(&to.0) else {
                continue;
            };
            if same_version && other_version {
                continue;
            }
            let role = Role::from_name(&role?).ok_or_else(broken)?;
            let own = self.pass(obj, |value| {
                let sql = "SELECT body FROM entries WHERE id = ?1";
                let mut found = self.tx.prepare_cached(sql)?;
                let body = found.query_row([obj.id().to_string()], |row| Ok(id(row, 0)))??;
                Ok(Linked {
                    obj,
                    value,
                    title: title(&words(self.tx, body)?),
                    role,
                    to,
                    how,
                    other_version,
                })
            })?;
            match own {
                Found::Shown(own) => all.push(own),
                Found::Withheld => withheld += 1,
                Found::Missing => return Err(broken()),
            }
        }
        all.sort_by_key(|own| own.other_version);
        Ok((all, withheld))
    }
}
