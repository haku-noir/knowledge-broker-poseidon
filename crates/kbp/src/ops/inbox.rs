//! 人の番を並べる。1件ごとに、合わせて2KB以内で返す。件数は限らない。見えない番ができるのを防ぐため。

use std::collections::BTreeSet;

use kbp_rules::actors::Actors;
use kbp_rules::change::State;
use kbp_rules::decision::Why;
use kbp_rules::proposal::Action;
use kbp_store::{Awaited, Shown, Unreviewed};
use serde_json::{Value, json};

use crate::call::Call;
use crate::ops::plan;
use crate::ops::read::writer;
use crate::refusal::Refusal;
use crate::reply::Reply;
use crate::stamp::rfc3339;

/// 1件の大きさの上限。`bytes` の項目の分を除く
const MOST: usize = 2048 - r#","bytes":2048"#.len();
/// 理由、前、後を縮めるときに、要点より先に残す大きさ
const LEAST: usize = 200;

pub fn inbox(call: &Call) -> Result<Reply, Refusal> {
    let store = call.store()?;
    let actors = store.actors()?;
    let (by, reader) = call.person(&actors)?;
    let (awaited, unreviewed) = store.view(&reader, |view| {
        let mine = |own| actors.same_person(own, by);
        Ok((view.awaited()?, view.unreviewed(mine)?))
    })?;
    let awaited = awaited.into_iter().map(|own| proposal(own, &actors));
    let unreviewed = unreviewed.iter();
    let unreviewed = unreviewed.map(|own| fitted(proxy(own, &actors), &Heads::default()));
    let items: Vec<_> = awaited.chain(unreviewed).collect();
    Ok(Reply::new(json!({"items": items})))
}

fn proposal(own: Awaited, actors: &Actors) -> Value {
    let action = own.plan.head.action;
    let why = match (own.plan.why, action) {
        (Some(Why::HiddenHighImpact), _) => "影響が「大」の知識が、AIに送らない設定に変わったため",
        (Some(Why::Loosen), _) => "公開範囲を緩めるため",
        (Some(Why::Conflict), _) => "矛盾を、新しい根拠なしに決着させるため",
        (_, Action::Retire) => "影響が「大」の知識を廃止するため",
        (_, Action::New) => "影響が「大」の知識を置き換えるため",
        (_, Action::Words) => "影響が「大」の知識の対象の語から、同義語を外すため",
        _ => "影響が「大」の知識を弱めるため",
    };
    let more = match own.plan.behind {
        true => {
            "。知識が改訂されているので、このままでは採用できない。今の版に合わせて直せば、採用できる"
        }
        false => "",
    };
    let why = format!("{why}{more}");
    let impact = own.plan.base.as_ref().map(|own| own.0.impact.name());
    let data = plan::whole(own.plan, actors, false).data;
    let changes = data["changes"].as_array().map_or(&[][..], Vec::as_slice);
    let (heads, changes) = Heads::split(changes);
    let named = heads.named;
    let before = match action {
        Action::New => words(&data["replaces"]),
        _ => side(&changes, "before", named),
    };
    let own = json!({
        "kind": "proposal", "ref": data["ref"], "rev": data["rev"], "title": data["title"],
        "summary": data["summary"], "action": data["action"], "why": data["why"], "why_text": why,
        "before": before, "after": side(&changes, "after", named), "reason": data["reason"],
        "from": writer(own.by, actors), "since": rfc3339(own.since),
        "target": data["target"]["ref"], "impact": impact,
    });
    fitted(own, &heads)
}

/// 前と後の、公開範囲の部分。終わりを切ると、何が不可になったかが見えなくなるので、ほかの項目とは分けて、先に書く
#[derive(Default)]
struct Heads {
    changes: Vec<Value>,
    /// 前と後で変わるプロバイダ
    names: Vec<String>,
    /// 変わる項目が二つ以上で、項目の名前を付けるか
    named: bool,
}

impl Heads {
    /// 公開範囲と、ほかの項目に分ける
    fn split(all: &[Value]) -> (Self, Vec<Value>) {
        let ours = |own: &Value| own["field"] == "ai" || own["field"] == "external";
        let (changes, rest): (Vec<_>, Vec<_>) = all.iter().cloned().partition(ours);
        let mut names = BTreeSet::new();
        for own in changes.iter().filter(|own| own["field"] == "ai") {
            let sides = [&own["before"], &own["after"]];
            let all = sides.iter().filter_map(|own| own["except"].as_object());
            let of = |own: &Value, name| own["except"].get(name).unwrap_or(&own["all"]).clone();
            let all = all.flat_map(|own| own.keys());
            names.extend(
                all.filter(|name| of(sides[0], *name) != of(sides[1], *name))
                    .cloned(),
            );
        }
        let (names, named) = (names.into_iter().collect(), all.len() > 1);
        (
            Self {
                changes,
                names,
                named,
            },
            rest,
        )
    }

    /// `item` の前と後の、先に付ける。`most` があれば、変わるプロバイダの初めの `most` 個だけを書き、残りは件数にする
    fn put(&self, item: &Value, most: Option<usize>) -> Value {
        let mut item = item.clone();
        for name in ["before", "after"] {
            let mut lines = Vec::new();
            for mut own in self.changes.iter().cloned() {
                let mut left = 0;
                // `external` の値は文字なので、中を持つのは `ai` だけ
                let except = own.get_mut(name).and_then(|own| own.get_mut("except"));
                let except = except.and_then(Value::as_object_mut);
                if let (Some(most), Some(except)) = (most, except) {
                    left = except.len();
                    except.retain(|name, _| self.names[..most].binary_search(name).is_ok());
                    left -= except.len();
                }
                let more = (left > 0).then(|| format!("、ほか{left}件"));
                let line = side(&[own], name, self.named);
                lines.extend(line.map(|own| own + &more.unwrap_or_default()));
            }
            lines.extend(item[name].as_str().map(String::from));
            if !lines.is_empty() {
                item[name] = lines.join("\n").into();
            }
        }
        item
    }
}

/// 人だけに返すので、伏せたものはない
fn shown(own: &Option<Option<Shown>>) -> Option<String> {
    own.iter().flatten().next().map(ToString::to_string)
}

fn proxy(own: &Unreviewed, actors: &Actors) -> Value {
    let judgment = match own.result {
        State::Accepted => "proposal accept",
        State::Returned => "proposal return",
        _ => "proposal reject",
    };
    json!({
        "kind": "proxy_review", "ref": own.head.obj.to_string(), "rev": own.head.rev,
        "title": own.head.title, "summary": own.head.about, "record": own.record.to_string(),
        "judgment": judgment, "by_author": own.by_author, "from": writer(own.by, actors),
        "since": rfc3339(own.at), "source": shown(&own.source), "op": own.op.to_string(),
        "target": shown(&own.target),
    })
}

/// 変わる項目の、前か後を一つの文にする。`named` なら、項目の名前を付けて、1行ずつ書く。何もなければ `None`
fn side(changes: &[Value], name: &str, named: bool) -> Option<String> {
    let all = changes.iter().filter_map(|own| {
        let text = words(&own[name])?;
        let field = own["field"].as_str()?;
        Some(if named {
            format!("{field}: {text}")
        } else {
            text
        })
    });
    Some(all.collect::<Vec<_>>().join("\n")).filter(|own| !own.is_empty())
}

/// 文章はそのまま、並びは「、」でつなぎ、根拠と関係は、役割か種類と参照で、照合例は、側と文で、足す語と外す語は、結ぶ先の後の（）の
/// 中に、公開範囲はJSONで書く
fn words(own: &Value) -> Option<String> {
    let text = match own {
        Value::String(own) => own.clone(),
        Value::Array(all) => all.iter().filter_map(words).collect::<Vec<_>>().join("、"),
        // 公開範囲の値は、約束の例と同じ書き方にする
        Value::Object(own) if own.contains_key("all") => {
            let except = own["except"].as_object().into_iter().flatten();
            let except: Vec<_> = except
                .map(|(name, own)| format!("\"{name}\": {own}"))
                .collect();
            format!(
                "{{\"all\": {}, \"except\": {{{}}}}}",
                own["all"],
                except.join(", ")
            )
        }
        Value::Object(own) if own.contains_key("add") || own.contains_key("remove") => {
            let part = |name: [&str; 2]| name.iter().find_map(|name| own.get(*name));
            let to = part(["topic", "work"]).and_then(Value::as_str);
            let all = part(["add", "remove"]).and_then(words);
            let (to, all) = (to.unwrap_or_default(), all.unwrap_or_default());
            format!("{to}（{all}）")
        }
        Value::Object(own) => {
            let all = ["role", "kind", "ref", "text"]
                .iter()
                .filter_map(|name| own.get(*name));
            all.filter_map(Value::as_str).collect::<Vec<_>>().join(" ")
        }
        _ => String::new(),
    };
    (!text.is_empty()).then_some(text)
}

/// 大きすぎれば、長い文章の終わりを縮め、大きさを付ける。理由、前、後だけでは、どれかが短くなりすぎるなら、要点も縮める。
/// 公開範囲は、終わりを切らない。ほかを縮めても入らなければ、変わるプロバイダを、入るだけ書く
fn fitted(own: Value, heads: &Heads) -> Value {
    let names = ["reason", "before", "after", "summary"];
    let cut = |names: &[&str], most: usize| {
        let mut own = own.clone();
        for name in names {
            if let Some(text) = own[*name].as_str() {
                own[*name] = shortened(text, most).into();
            }
        }
        own
    };
    let mut done = heads.put(&own, None);
    if size(&done) > MOST {
        let fits = |most, least| size(&heads.put(&cut(&names, least), most)) <= MOST;
        // 一つに10バイトは要るので、入り得ない数は試さない
        let all = heads.names.len().min(MOST / 10);
        let some = |least| (1..=all).rev().find(|most| fits(Some(*most), least));
        let most = match fits(None, LEAST) {
            true => None,
            false => Some(some(LEAST).or_else(|| some(LEAST / 4)).unwrap_or(0)),
        };
        let size = |own: &Value| size(&heads.put(own, most));
        let short = size(&cut(&names[..3], LEAST)) > MOST;
        let names = if short { &names[..] } else { &names[..3] };
        // 短い文章は残し、長いものだけを、収まる中で最も大きい、同じ大きさにそろえる
        let (mut least, mut largest) = (0, MOST);
        while least < largest {
            let middle = (least + largest).div_ceil(2);
            match size(&cut(names, middle)) <= MOST {
                true => least = middle,
                false => largest = middle - 1,
            }
        }
        done = heads.put(&cut(names, least), most);
    }
    done["bytes"] = size(&done).into();
    done
}

/// 空白を入れないJSONの大きさ
fn size(own: &Value) -> usize {
    own.to_string().len()
}

/// JSONで `most` バイトまでの文字にする。長ければ、終わりを「…」にする
fn shortened(text: &str, most: usize) -> String {
    if size(&json!(text)) <= most {
        return text.into();
    }
    let mut left = most.saturating_sub(size(&json!("…")));
    let fits = |own: &char| {
        let next = size(&json!(own)) - 2;
        let fits = next <= left;
        left = left.saturating_sub(next);
        fits
    };
    let own: String = text.chars().take_while(fits).collect();
    // 次の字とつなぐ字だけを残さない
    format!("{}…", own.trim_end_matches('\u{200d}'))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 大きさの数え方は、約束の例と同じ。どの長さの文章でも、上限の近くまで残して縮める
    #[test]
    fn items_are_counted_as_in_the_example_and_cut_to_fit() {
        let own = include_str!("../../../../contracts/kbp-io/examples/inbox.person.json");
        let own: Value = serde_json::from_str(own).unwrap();
        let items = own["stdout"]["data"]["items"].as_array().unwrap();
        for item in items {
            let mut bare = item.clone();
            bare.as_object_mut().unwrap().remove("bytes");
            assert_eq!(&fitted(bare, &Heads::default()), item);
        }
        for part in ["長い文。", "👩\u{200d}💻", "行\n\"引用\"\\\t", "\u{1}", "a"] {
            for length in [0, 30, 90, 170, 900] {
                let mut own = items[0].clone();
                own.as_object_mut().unwrap().remove("bytes");
                let long = part.repeat(length);
                (own["reason"], own["after"]) = (long.clone().into(), long.into());
                let (whole, own) = (size(&own), fitted(own, &Heads::default()));
                let text = own.to_string();
                assert!(text.len() <= 2048 && own["title"] == items[0]["title"]);
                let read: Value = serde_json::from_str(&text).unwrap();
                assert_eq!(read, own);
                let cut = own["reason"].as_str().unwrap().ends_with('…');
                assert_eq!(cut, whole > MOST, "{part} {length}");
                assert!(!cut || text.len() > 2000, "{part} {length} {}", text.len());
                assert_eq!(own["summary"], items[0]["summary"]);
            }
        }
        // どの項目も、いちばん長いとき
        let long = "👪".repeat(120);
        let mut own = items[0].clone();
        own.as_object_mut().unwrap().remove("bytes");
        for name in ["reason", "before", "after", "summary"] {
            own[name] = long.repeat(2).into();
        }
        (own["title"], own["from"]) = (long.clone().into(), format!("name:{long}").into());
        let own = fitted(own, &Heads::default());
        assert!(own.to_string().len() <= 2048 && own["title"] == long);
    }

    /// 公開範囲が長くても、変わるプロバイダは切らずに書き、残りを件数にする。変わるものも多ければ、入るだけ書く
    #[test]
    fn what_was_hidden_is_never_cut() {
        let ai = |all: &[String]| {
            let all = all.iter().map(|own| (own.clone(), json!("deny")));
            json!({"all": "allow", "except": Value::Object(all.collect())})
        };
        let many = |head: &str, count| (0..count).map(|at| format!("{head}-{at:03}")).collect();
        for (same, moved, long) in [(0, 1, 900), (90, 1, 0), (90, 2, 900), (3, 300, 900)] {
            let (mut all, new): (Vec<String>, Vec<String>) = (many("a", same), many("z", moved));
            let before = ai(&all);
            all.extend(new.iter().cloned());
            let body = json!({"field": "body", "after": "長い文。".repeat(long)});
            let own = [
                body,
                json!({"field": "ai", "before": before, "after": ai(&all)}),
            ];
            let (heads, rest) = Heads::split(&own);
            let own = fitted(json!({"after": side(&rest, "after", true)}), &heads);
            assert!(own.to_string().len() <= 2048);
            let [before, after] = ["before", "after"].map(|name| own[name].as_str().unwrap());
            let shown = new.iter().filter(|own| after.contains(&***own)).count();
            assert!(shown == moved || (moved == 300 && shown > 9), "{after}");
            for (text, left) in [(before, same), (after, all.len() - shown)] {
                let left = format!("}}、ほか{left}件");
                assert_eq!(text.contains(&left), same > 0, "{text}");
            }
        }
    }
}
