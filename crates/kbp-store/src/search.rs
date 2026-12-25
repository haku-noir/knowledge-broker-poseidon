//! 語で探すときに、原本から読む所。文書は [`crate::Documents`] から読む。

use std::collections::BTreeMap;

use kbp_rules::change::{Field, State};
use kbp_rules::collection::Collection;
use kbp_rules::ids::Time;
use kbp_rules::matching::Dictionary;
use kbp_rules::material::Class;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::search::{Found, Kinds, Query};
use kbp_rules::visibility::Scope;
use sha2::{Digest, Sha256};

use crate::change::broken;
use crate::changes::unsigned;
use crate::{Found as Read, StoreError, View, collection, even};

/// 探すところ。どれも、文字をそろえた文
pub struct Texts {
    pub obj: Obj,
    pub value: Scope,
    /// 知識は、最後に変わった日時、資料は、今の版を書いた日時
    pub at: Time,
    title: String,
    /// 対象の語か、目次の見出し
    heads: Vec<String>,
    rest: Vec<String>,
}

impl Texts {
    pub fn found(&self, query: &Query) -> Found {
        let within = |known, all: &[String]| {
            let mut all = all.iter();
            all.try_fold(known, |sum, own| match query.is_whole(sum) {
                true => Err(sum),
                false => Ok(query.within(own, sum)),
            })
            .unwrap_or_else(|own| own)
        };
        let title = query.within(&self.title, Kinds::default());
        let heads = within(Kinds::default(), &self.heads);
        Found {
            title,
            heads,
            all: within(title.with(heads), &self.rest),
        }
    }
}

/// 続きの位置：件数と、そこまでに返した参照の並びの照合値
pub fn mark<'a>(all: impl ExactSizeIterator<Item = &'a str>) -> String {
    let (count, mut hash) = (all.len(), Sha256::new());
    for own in all {
        hash.update(own);
        hash.update("\n");
    }
    numbered(count, hash)
}

/// 文の、続きの位置：大きさと、そこまでの文の照合値
pub fn mark_text(text: &str) -> String {
    numbered(text.len(), Sha256::new_with_prefix(text))
}

fn numbered(count: usize, hash: Sha256) -> String {
    let hash = hash.finalize();
    let hash = hash[..10].iter().map(|b| format!("{b:02x}"));
    format!("{count}:{}", hash.collect::<String>())
}

/// [`even`] と同じ答えを、長い文でも速く返す。前後の文字とつながらない所で分け、そろえても変わらない続きは、そのまま写す
pub(crate) fn evened(text: &str) -> String {
    const MARKS: [char; 5] = ['\n', '、', '。', '「', '」'];
    let stays = |own| {
        let plain = matches!(own, ' '..='~' | 'ぁ'..='ゖ' | 'ァ'..='ー' | '一'..='\u{9fff}');
        plain && !own.is_ascii_uppercase()
    };
    let mut out = String::with_capacity(text.len());
    for own in text.split_inclusive(MARKS) {
        let body = own.trim_end_matches(MARKS);
        match body.chars().all(stays) {
            true => out += body,
            false => out += &even(body),
        }
        out += &own[body.len()..];
    }
    out
}

impl View<'_> {
    /// `words`（文字をそろえたもの）のどれかが、同義語で結ばれていれば、辞書。大きいので、要るときだけ読む
    pub fn dictionary_of(&self, words: &[String]) -> Result<Option<&Dictionary>, StoreError> {
        let near = self.synonyms()?.into_iter();
        let mut near = near.filter(|own| {
            [&own.topic, &own.word.even]
                .iter()
                .any(|own| words.contains(own))
        });
        near.next().map(|_| self.dictionary()).transpose()
    }

    /// 取り込み元の、今の登録
    pub fn collections(&self) -> Result<Vec<Collection>, StoreError> {
        collection::all(self.tx)
    }

    /// 知識の今の版。`all` なら、置き換え済みと廃止のものも
    pub fn knowledge_texts(&self, all: bool) -> Result<Vec<Texts>, StoreError> {
        let sql = "SELECT 'kbp:knowledge/' || k.id || '@' || max(version), at, state
                   FROM knowledge AS k JOIN knowledge_versions AS v ON v.id = k.id
                   JOIN operations AS o ON o.op_id = changed GROUP BY k.id";
        self.texts(Kind::Knowledge, sql, |own| {
            all || own == State::Current.name()
        })
    }

    /// 台帳の資料の今の版
    pub fn source_texts(&self, class: Option<Class>) -> Result<Vec<Texts>, StoreError> {
        let sql = "SELECT 'kbp:source/' || id || '@' || max(version), at, class
                   FROM source_versions JOIN operations USING (op_id) GROUP BY id";
        self.texts(Kind::Source, sql, |own| {
            class.is_none_or(|class| own == class.name())
        })
    }

    /// `sql` の対象のうち、3列目が `asked` のもの。件数が多いので、文は、まとめて読む
    fn texts(
        &self,
        kind: Kind,
        sql: &str,
        asked: impl Fn(&str) -> bool,
    ) -> Result<Vec<Texts>, StoreError> {
        let mut all = BTreeMap::new();
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([])?;
        while let Some(row) = rows.next()? {
            if !asked(row.get_ref(2)?.as_str().map_err(|_| broken())?) {
                continue;
            }
            let name: String = row.get(0)?;
            let obj = Obj::parse(&name).ok_or_else(broken)?;
            let own = self.pass(obj, |value| {
                Ok(Texts {
                    obj,
                    value,
                    at: Time(unsigned(row, 1)?),
                    title: String::new(),
                    heads: Vec::new(),
                    rest: Vec::new(),
                })
            })?;
            if let Read::Shown(own) = own {
                all.insert(name, own);
            }
        }
        if all.is_empty() {
            return Ok(Vec::new());
        }
        let sql = "SELECT obj, field, body FROM texts WHERE obj > ?1 || '/' AND obj < ?1 || '0'";
        let mut found = self.tx.prepare_cached(sql)?;
        let mut rows = found.query([kind.name()])?;
        while let Some(row) = rows.next()? {
            let own = row.get_ref(0)?.as_str().map_err(|_| broken())?;
            let Some(own) = all.get_mut(own) else {
                continue;
            };
            let field = row.get_ref(1)?.as_str().map_err(|_| broken())?;
            let to = match Field::from_name(field) {
                Some(Field::Title) => {
                    own.title = evened(row.get_ref(2)?.as_str().map_err(|_| broken())?);
                    continue;
                }
                Some(Field::Topic | Field::TocHeading) => &mut own.heads,
                Some(
                    Field::Summary
                    | Field::Cue
                    | Field::AppliesWhen
                    | Field::Exception
                    | Field::Body
                    | Field::Caution,
                ) => &mut own.rest,
                _ => continue,
            };
            to.push(evened(row.get_ref(2)?.as_str().map_err(|_| broken())?));
        }
        Ok(all.into_values().collect())
    }
}
