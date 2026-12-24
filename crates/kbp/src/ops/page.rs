//! 一覧の返し方。会話の今の値を厳しくするものを、題を出さずに分け、返すものの値を、返す前に知らせる（KBP-36）。

use kbp_rules::ids::Ulid;
use kbp_rules::objects::Obj;
use kbp_rules::visibility::Ai;
use kbp_store::{Page, StoreError, View};
use serde_json::{Value, json};

use crate::call::Call;
use crate::refusal::Refusal;
use crate::reply::{Reply, ai_json};
use crate::value_file::{ValueFile, limited};

/// 一覧で返す件数。省いたときと、上限
const PAGE: (usize, usize) = (10, 50);

/// 分けた後の、返す項目と、参照と値だけのもの
pub struct Split {
    pub items: Vec<Value>,
    pub restricted: Vec<Value>,
    pub warnings: Vec<Value>,
}

/// `all` は、対象、値、返す項目。`whole` なら、制限のあるものも分けない
pub fn split(file: &ValueFile, all: Vec<(Obj, &Ai, Value)>, whole: bool) -> Split {
    let apart = |ai: &Ai| file.sets_apart(ai, whole);
    let shown = all.iter().filter(|own| !apart(own.1));
    let shown: Vec<_> = shown.map(|own| (own.0.to_string(), own.1)).collect();
    let mut warnings = Vec::new();
    let told = shown.iter().map(|(name, ai)| (&**name, *ai));
    let told = file.tell(told, &mut warnings);
    let (mut items, mut restricted) = (Vec::new(), Vec::new());
    for (obj, ai, item) in all {
        match apart(ai) || !told && limited(ai) {
            true => restricted.push(json!({"ref": obj.to_string(), "ai": ai_json(ai)})),
            false => items.push(item),
        }
    }
    Split {
        items,
        restricted,
        warnings,
    }
}

/// `--limit` の件数
pub fn limit(call: &Call) -> Result<usize, Refusal> {
    let count = |own: &str| own.parse().ok().filter(|own| (1..=PAGE.1).contains(own));
    Ok(call.args.read("limit", count)?.unwrap_or(PAGE.0))
}

/// `--after` と `--limit` のとおりに読み、一覧の返事にする。`item` は、対象、値、返す項目
pub fn list<T>(
    call: &Call,
    read: impl FnOnce(&View, Option<Ulid>, usize) -> Result<Page<T>, StoreError>,
    item: impl Fn(&T) -> (Obj, &Ai, Value),
) -> Result<Reply, Refusal> {
    let after = call.args.read("after", Ulid::parse)?;
    let limit = limit(call)?;
    let (store, _, reader) = call.opened()?;
    let page = store.view(&reader, |view| read(view, after, limit))?;
    let all: Vec<_> = page.items.iter().map(item).collect();
    let last = all.last().filter(|_| page.limited > 0);
    let next = last.map(|own| own.0.id().to_string());
    let whole = call.args.has("show_restricted");
    let own = split(&ValueFile::read(&reader), all, whole);
    Ok(Reply {
        warnings: own.warnings,
        limited: page.limited,
        withheld: page.withheld,
        next,
        ..Reply::new(json!({"items": own.items, "restricted": own.restricted}))
    })
}
