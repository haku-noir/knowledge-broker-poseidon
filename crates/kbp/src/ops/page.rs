//! 一覧の返し方。会話の今の値を厳しくするものを、題を出さずに分け、返すものの値を、返す前に知らせる（KBP-36）。

use kbp_rules::ids::Ulid;
use kbp_rules::objects::Obj;
use kbp_rules::visibility::{Ai, Reader, Scope};
use kbp_store::{Page, Shown, StoreError, View};
use serde_json::{Value, json};

use crate::call::Call;
use crate::refusal::Refusal;
use crate::reply::{Reply, ai_json};
use crate::value_file::{ValueFile, limited};

/// 一覧で返す件数。省いたときと、上限
const PAGE: (usize, usize) = (10, 50);

/// 絞り込みの指定。付ければ、送れないものの件数を示さない。絞り込みを変えて件数を比べれば、種類や状態が分かるため（KBP-11）
const NARROWING: [&str; 3] = ["class", "state", "action"];

/// 送れないので伏せた項目の名前。読めるものの中に出る参照は、ここを通して返事に入れる
#[derive(Default)]
pub struct Hidden(Vec<String>);

impl Hidden {
    pub fn add(&mut self, name: impl Into<String>) {
        let name = name.into();
        if !self.0.contains(&name) {
            self.0.push(name);
        }
    }

    /// 一つだけの項目。伏せたら `null` にする
    pub fn one(&mut self, name: impl Into<String>, own: &Option<Option<Shown>>) -> Value {
        match own {
            None => Value::Null,
            Some(Some(own)) => own.to_string().into(),
            Some(None) => {
                self.add(name);
                Value::Null
            }
        }
    }

    /// 並び。伏せたものは省く
    pub fn many<T>(&mut self, name: &str, all: impl IntoIterator<Item = Option<T>>) -> Vec<T> {
        let all = all.into_iter();
        let shown = all.filter_map(|own| {
            if own.is_none() {
                self.add(name);
            }
            own
        });
        shown.collect()
    }

    /// 伏せたものがあれば、`to` に `hidden` を足す
    pub fn put(self, to: &mut Value) {
        if !self.0.is_empty() {
            to["hidden"] = self.0.into();
        }
    }
}

/// `index` に返す、題か文のある1件に、値を付ける。受け取った側は、`ai` と `external` の両方で絞るため
pub fn valued(mut item: Value, reader: &Reader, value: &Scope) -> Value {
    if *reader == Reader::Index {
        item["ai"] = ai_json(&value.ai);
        item["external"] = value.external.name().into();
    }
    item
}

/// 分けた後の、返す項目と、参照と値だけのもの
pub struct Split {
    pub items: Vec<Value>,
    pub restricted: Vec<Value>,
    pub warnings: Vec<Value>,
}

/// `all` は、対象、値、返す項目。`whole` なら、制限のあるものも分けない
pub fn split<T: ToString>(file: &ValueFile, all: Vec<(T, &Ai, Value)>, whole: bool) -> Split {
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

/// 続きの位置 `after` の、進んだ量。`upto` は、そこまで返したときの位置。今の並びと合わなければ `None`
pub fn from(after: Option<&str>, upto: impl Fn(usize) -> Option<String>) -> Option<usize> {
    let Some(after) = after else {
        return Some(0);
    };
    let count = after.split_once(':')?.0.parse().ok()?;
    (upto(count)? == after).then_some(count)
}

/// `--limit` の件数
pub fn limit(call: &Call) -> Result<usize, Refusal> {
    let count = |own: &str| own.parse().ok().filter(|own| (1..=PAGE.1).contains(own));
    Ok(call.args.read("limit", count)?.unwrap_or(PAGE.0))
}

/// `--after` と `--limit` のとおりに読み、一覧の返事にする。`item` は、対象、値、返す項目
pub fn list<T>(
    call: &Call,
    read: impl FnOnce(&View, Option<Ulid>, usize) -> Result<Option<Page<T>>, StoreError>,
    item: impl Fn(&T) -> (Obj, &Scope, Value),
) -> Result<Reply, Refusal> {
    let after = call.args.read("after", Ulid::parse)?;
    let limit = limit(call)?;
    let (store, _, reader) = call.opened()?;
    let page = store.view(&reader, |view| read(view, after, limit))?;
    let page = page.ok_or_else(|| {
        let message = "--after に渡した続きの位置がない。前の返事の next の値を渡す";
        Refusal::new("not_found", message)
    })?;
    let all = page.items.iter().map(item);
    let all = all.map(|(obj, value, item)| (obj, &value.ai, valued(item, &reader, value)));
    let all: Vec<_> = all.collect();
    let last = all.last().filter(|_| page.limited > 0);
    let next = last.map(|own| own.0.id().to_string());
    let whole = call.args.has("show_restricted");
    let own = split(&ValueFile::read(&reader), all, whole);
    Ok(Reply {
        warnings: own.warnings,
        limited: page.limited,
        withheld: page.withheld,
        uncounted: NARROWING.iter().any(|own| call.args.value(own).is_some()),
        next,
        ..Reply::new(json!({"items": own.items, "restricted": own.restricted}))
    })
}
