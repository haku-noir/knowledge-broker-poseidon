//! 段4で返す、根拠と、根拠にしている知識を読む所（`docs/detail.md` の6章）。

use kbp_rules::change::State;
use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::Proof;
use kbp_rules::objects::Obj;
use kbp_rules::refs::Ref;
use kbp_rules::visibility::{Ai, Scope};

use crate::change::{broken, cited, id, words};
use crate::{Found, Proved, Shown, StoreError, View, knowledge};

/// 開いた資料を根拠にしている、有効な知識の今の版と、使い方の一つ
pub struct Citing {
    pub obj: Obj,
    /// 知識の値に、根拠の指す先の値を合わせたもの
    pub ai: Ai,
    /// 根拠の指す先の値。知識の値より厳しいときだけ入る
    pub stricter: Option<Ai>,
    pub title: String,
    pub role: Proof,
    pub to: Shown,
    pub other_version: bool,
}

impl View<'_> {
    /// 知識の、取り消していない根拠を足した順に。送れないものは、件数だけを返す
    pub fn evidence_of(&self, own: Ulid) -> Result<(Vec<Proved>, usize), StoreError> {
        let (mut all, mut withheld) = (Vec::new(), 0);
        for own in knowledge::kept(self.tx, own, None)? {
            let shown = self.send(own.to.clone())?;
            let Some((value, to)) = self.evidence(&own.to)?.zip(shown) else {
                withheld += 1;
                continue;
            };
            all.push(Proved {
                id: own.id,
                to,
                ai: value.ai,
                role: own.role,
                depth: own.depth,
                now: self.still(&own.to)?,
                excerpt: self.excerpt(own.excerpt.map(|own| own.id), &own.to)?,
                note: self.apart(own.note.map(|own| own.id))?,
            });
        }
        Ok((all, withheld))
    }

    /// `own` を根拠にしている知識。同じ版に結んだものを先に、足した順に。送れないものは、件数だけを返す。`index` では、開いたものの
    /// 中で読む（[`View::within`]）
    pub fn citing(&self, own: &Ref) -> Result<(Vec<Citing>, usize), StoreError> {
        let sql =
            "SELECT knowledge, role, ref FROM evidence JOIN knowledge AS k ON k.id = knowledge
                   WHERE target = ?1 AND cancelled IS NULL AND state = ?2 ORDER BY evidence.id";
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([own.target(), State::Current.name().into()])?;
        let (mut all, mut withheld) = (Vec::new(), 0);
        while let Some(row) = rows.next()? {
            let of = id(row, 0)?;
            let newest = knowledge::newest(self.tx, of)?.ok_or_else(broken)?;
            let obj = knowledge::object(of, newest)?;
            let to = cited(self.tx, &row.get::<_, String>(2)?)?.map(|own| own.body);
            let pointed = self.evidence(&to)?.zip(self.send(to)?);
            let load = |value: Scope| {
                let title = knowledge::load(self.tx, obj)?.title;
                Ok((value.ai, words(self.tx, title)?))
            };
            let shown = self.within(&Scope::OPEN, || self.pass(obj, load))?;
            let (Some((value, to)), Found::Shown((ai, title))) = (pointed, shown) else {
                withheld += 1;
                continue;
            };
            let Some((_, other_version)) = own.finds(&to.0) else {
                continue;
            };
            let both = ai.combine(&value.ai);
            all.push(Citing {
                obj,
                stricter: (both != ai).then_some(value.ai),
                ai: both,
                title,
                role: Proof::from_name(&row.get::<_, String>(1)?).ok_or_else(broken)?,
                to,
                other_version,
            });
        }
        all.sort_by_key(|own| own.other_version);
        Ok((all, withheld))
    }
}
