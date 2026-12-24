//! 約束にあるが、まだ扱えない操作の一覧。扱えるようにしたら、ここから外す。

use crate::args::{Args, long};
use crate::refusal::Refusal;

pub const OPERATIONS: &[&str] = &[
    "search",
    "match",
    "open",
    "kinds",
    "inbox",
    "source check",
    "visibility",
    "review",
    "redact",
    "changes",
];

/// 約束にあるが、まだ扱えない指定。使い方には出さない
pub const OPTIONS: &[&str] = &["decided_by"];

/// まだ扱えない指定が、使われているか
pub fn option(args: &Args) -> Result<(), Refusal> {
    let mut used = OPTIONS.iter();
    match used.find(|own| args.has(own) || args.value(own).is_some()) {
        Some(name) => {
            let message = format!("--{} は、この版では扱えない", long(name));
            Err(Refusal::new("unsupported", message))
        }
        None => Ok(()),
    }
}

/// まだ扱えない操作か、知らない操作
pub fn operation(words: &[String]) -> Refusal {
    let known = OPERATIONS.iter().find(|name| {
        let mut words = words.iter();
        name.split(' ')
            .all(|own| words.next().is_some_and(|word| word == own))
    });
    // 知らない語は、渡された値なので、文に出さない
    let message = match known {
        Some(name) => format!("{name} は、この版では扱えない"),
        None => "知らない操作".into(),
    };
    Refusal::new("unsupported", message)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::ops;

    /// 約束の操作は、扱えるか、まだ扱えないかの、ちょうど一方にある。担当、台帳、投入の片付け、根拠、変更案を書く操作は、KBPだけが持つ
    #[test]
    fn every_operation_is_listed_once() {
        let all = include_str!("../../../contracts/kbp-io/ops.json");
        let all: serde_json::Value = serde_json::from_str(all).unwrap();
        let all = all["ops"].as_array().unwrap().iter();
        let all: BTreeSet<&str> = all.map(|own| own["op"].as_str().unwrap()).collect();
        let ours = ops::OPERATIONS.iter().map(|own| own.name);
        let ours = ours.filter(|name| {
            let write = "template list check add revise withdraw".split(' ');
            let write = write.map(|own| format!("proposal {own}"));
            let mut ours = ["actor ", "entry ", "source ", "evidence "]
                .map(String::from)
                .into_iter()
                .chain(write);
            !ours.any(|own| name.starts_with(&own))
        });
        let listed: Vec<&str> = ours.chain(OPERATIONS.iter().copied()).collect();
        assert_eq!(listed.len(), all.len());
        assert_eq!(BTreeSet::from_iter(listed), all);
    }
}
