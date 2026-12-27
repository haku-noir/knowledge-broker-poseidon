//! 語で探すときに、原本から読む所。文書は [`crate::Documents`] から読む。

use std::collections::BTreeMap;
use std::rc::Rc;

use kbp_rules::change::{Field, State};
use kbp_rules::ids::Time;
use kbp_rules::matching::Dictionary;
use kbp_rules::material::Class;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::search::{Found, Kinds, Query};
use kbp_rules::visibility::Scope;
use sha2::{Digest, Sha256};

use crate::change::broken;
use crate::changes::unsigned;
use crate::{Found as Read, StoreError, View, even};

/// 探すところ。どれも、文字をそろえた文
pub struct Texts {
    pub obj: Obj,
    pub value: Scope,
    /// 知識は、読む相手に見えるもので最後に変わった日時、資料は、今の版を書いた日時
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

/// [`even`] と同じ答えを、長い文でも速く返す。そろえるのは、変わり得る文字の続きと、それと合わさり得る前の1文字だけにし、ほかは
/// そのまま写す
pub fn evened(text: &str) -> String {
    const MARKS: [char; 5] = ['\n', '、', '。', '「', '」'];
    // 前の文字と合わさらず、そろえても、英字の大文字のほかは変わらない
    let stays = |own: char| {
        let plain = matches!(own, ' '..='~' | 'ぁ'..='ゖ' | 'ァ'..='ー' | '一'..='\u{9fff}');
        plain || MARKS.contains(&own)
    };
    let mut out = String::with_capacity(text.len());
    // 小文字にした「Σ」の形は、前後の字で変わる
    let whole = text.contains('Σ');
    for own in text.split_inclusive(|own| whole && MARKS.contains(&own)) {
        if own.contains('Σ') {
            out += &even(own);
            continue;
        }
        let mut rest = own;
        while !rest.is_empty() {
            let end = rest.find(|own| !stays(own)).unwrap_or(rest.len());
            let near = match end == rest.len() {
                true => end,
                false => rest[..end]
                    .char_indices()
                    .next_back()
                    .map_or(0, |own| own.0),
            };
            let from = out.len();
            out += &rest[..near];
            out[from..].make_ascii_lowercase();
            let more = rest[end..].find(stays).map_or(rest.len(), |own| end + own);
            out += &even(&rest[near..more]);
            rest = &rest[more..];
        }
    }
    out
}

impl View<'_> {
    /// `words`（文字をそろえたもの）のどれかが、同義語で結ばれていれば、辞書。大きいので、要るときだけ読む
    pub fn dictionary_of(&self, words: &[String]) -> Result<Option<Rc<Dictionary>>, StoreError> {
        let near = self.synonyms()?.into_iter();
        let mut near = near.filter(|own| {
            [&own.topic, &own.word.even]
                .iter()
                .any(|own| words.contains(own))
        });
        near.next().map(|_| self.dictionary()).transpose()
    }

    /// 知識の今の版。`all` なら、置き換え済みと廃止のものも
    pub fn knowledge_texts(&self, all: bool) -> Result<Vec<Texts>, StoreError> {
        let sql = "SELECT 'kbp:knowledge/' || k.id || '@' || max(version), at, state
                   FROM knowledge AS k JOIN knowledge_versions AS v ON v.id = k.id
                   JOIN operations AS o ON o.op_id = changed GROUP BY k.id";
        let mut all = self.texts(Kind::Knowledge, sql, |own| {
            all || own == State::Current.name()
        })?;
        self.move_all(&mut all)?;
        Ok(all)
    }

    /// 台帳の資料の今の版。写しは「今の文書」ではないので、入れない（KBP-25）
    pub fn source_texts(&self, class: Option<Class>) -> Result<Vec<Texts>, StoreError> {
        let sql = "SELECT 'kbp:source/' || id || '@' || max(version), at, class
                   FROM source_versions JOIN operations USING (op_id) GROUP BY id";
        self.texts(Kind::Source, sql, |own| {
            own != Class::Archive.name() && class.is_none_or(|class| own == class.name())
        })
    }

    /// 台帳の写しのうち、読む相手に渡せるものの題と要点と、ファイルの照合値
    pub fn copy_texts(&self) -> Result<Vec<(Texts, String)>, StoreError> {
        let sql = "SELECT 'kbp:source/' || id || '@' || version, at, class
                   FROM source_versions JOIN operations USING (op_id) WHERE class = 'archive'";
        let all = self.texts(Kind::Source, sql, |_| true)?;
        let sql = "SELECT f.sha256 FROM source_versions AS v
                   JOIN source_files AS f ON f.id = v.id AND f.version = v.version
                   WHERE v.id = ?1 AND v.class = 'archive'";
        let mut found = self.tx.prepare_cached(sql)?;
        let all = all.into_iter().map(|own| {
            let sha256 = found.query_row([own.obj.id().to_string()], |row| row.get(0))?;
            Ok((own, sha256))
        });
        all.collect()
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
