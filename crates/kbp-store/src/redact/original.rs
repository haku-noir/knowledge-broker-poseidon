//! 写した元。KBPからは消せないので、利用者に示す（docs/detail.md 9章「どこまで消えるか」）。

use kbp_rules::redact::Words;
use kbp_rules::refs::file;
use kbp_rules::search::Part;
use rusqlite::Connection;

use super::{Outside, OutsideKind};
use crate::change::read_actors;
use crate::{Store, StoreError, collection};

/// 写しに当たったときの、元のある所
pub(super) const RETIRED: &str = "廃止した製品のDBとその控え、写しを作ったフォルダ";

fn outside(place: String, at: Option<u64>) -> Outside {
    let kind = OutsideKind::Original;
    Outside { kind, place, at }
}

/// 抜粋 `text` の参照先。`operations` の列と同じに、文字の代わりにIDを持つ形
pub(super) fn quoted(conn: &Connection, text: &str) -> Result<Vec<String>, StoreError> {
    let sql = "SELECT ref FROM evidence WHERE excerpt = ?1
               UNION SELECT ref FROM proposal_evidence WHERE excerpt = ?1 AND ref IS NOT NULL";
    crate::change::gather(conn, sql, [text], |row| Ok(row.get(0)?))
}

impl Store {
    /// 今の索引で当たった、Gitの文書とWMHの記録と、すべてを調べられたか。索引は、この後で消す。索引を開けないか、まだ読んでいない
    /// 取り込み元があれば、すべてではない
    pub(super) fn indexed_originals(
        &self,
        conn: &Connection,
        words: &Words,
    ) -> Result<(Vec<Outside>, bool), StoreError> {
        let mut all = collection::all(conn)?;
        all.retain(|own| own.active);
        let connected = read_actors(conn)?.connected();
        let search = || {
            let Some(index) = self.documents()? else {
                return Ok((Vec::new(), all.is_empty() && !connected));
            };
            let (states, wmh, mut found) = (index.states()?, index.wmh()?, Vec::new());
            let commit = |of| states.get(&of).and_then(|own| own.commit.clone());
            for own in index.listed()? {
                let of = all.iter().find(|one| one.id == own.collection);
                let (Some(of), Some(mainline)) = (of, commit(own.collection)) else {
                    continue;
                };
                // 凍結したものには、ほかの枝だけにある文書もある
                let (commit, at) = own.elsewhere.as_ref().map_or(&mainline, |own| &own.commit);
                if is_in(
                    words,
                    [&own.title, &own.summary, &own.path],
                    &index.parts(&own)?,
                ) {
                    let place = file(&of.repo, commit, &own.path);
                    let whole = || format!("git:{}@{commit}", of.repo.as_str());
                    let place = place.unwrap_or_else(whole);
                    found.push(outside(place, Some(at.0)));
                }
            }
            for own in &wmh.records {
                if is_in(
                    words,
                    [&own.title, &own.summary, ""],
                    &index.wmh_parts(own)?,
                ) {
                    let version = own.version.map(|own| format!("@{own}"));
                    let place = format!("{}{}", own.obj, version.unwrap_or_default());
                    found.push(outside(place, Some(own.updated_at.0)));
                }
            }
            let read = all.iter().all(|own| commit(own.id).is_some());
            Ok((found, read && (wmh.state.is_some() || !connected)))
        };
        match search() {
            // 壊れていても、消して作り直すので、消去は続ける
            Err(StoreError::Index(_) | StoreError::Damaged(_)) => Ok((Vec::new(), false)),
            own => own,
        }
    }
}

/// 節の境をまたぐ文字列もあるので、本文は、つないでから見る
fn is_in(words: &Words, heads: [&str; 3], parts: &[Part]) -> bool {
    let texts = parts.iter().map(|own| own.text.trim_end_matches('\n'));
    let texts: Vec<_> = texts.collect();
    heads.iter().any(|own| words.is_in(own)) || words.is_in(&texts.join("\n"))
}
