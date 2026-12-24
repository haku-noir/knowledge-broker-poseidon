//! 人の番を並べる。1件ごとに、合わせて2KB以内で返す。件数は限らない。見えない番ができるのを防ぐため。

use kbp_rules::actors::Actors;
use kbp_rules::change::State;
use kbp_rules::decision::Why;
use kbp_rules::proposal::Action;
use kbp_store::{Awaited, Unreviewed};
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
    let unreviewed = unreviewed.iter().map(|own| proxy(own, &actors));
    let items: Vec<_> = awaited.chain(unreviewed).map(fitted).collect();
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
        _ => "影響が「大」の知識を弱めるため",
    };
    let impact = own.plan.base.as_ref().map(|own| own.0.impact.name());
    let data = plan::whole(own.plan, actors, false, Vec::new()).data;
    let changes = data["changes"].as_array().map_or(&[][..], Vec::as_slice);
    let before = match action {
        Action::New => {
            let both = [side(changes, "before"), words(&data["replaces"])];
            let both: Vec<String> = both.into_iter().flatten().collect();
            (!both.is_empty()).then(|| both.join("\n"))
        }
        _ => side(changes, "before"),
    };
    json!({
        "kind": "proposal", "ref": data["ref"], "rev": data["rev"], "title": data["title"],
        "summary": data["summary"], "action": data["action"], "why": data["why"], "why_text": why,
        "before": before, "after": side(changes, "after"), "reason": data["reason"],
        "from": writer(own.by, actors), "since": rfc3339(own.since),
        "target": data["target"]["ref"], "impact": impact,
    })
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
        "since": rfc3339(own.at), "source": own.source.as_ref().map(ToString::to_string),
        "target": own.target.map(|own| own.to_string()),
    })
}

/// 変わる項目の、前か後を一つの文にする。二つ以上なら、項目の名前を付けて、1行ずつ書く。何もなければ `None`
fn side(changes: &[Value], name: &str) -> Option<String> {
    if let [own] = changes {
        return words(&own[name]);
    }
    let all = changes.iter().filter_map(|own| {
        let text = words(&own[name])?;
        Some(format!("{}: {text}", own["field"].as_str()?))
    });
    Some(all.collect::<Vec<_>>().join("\n")).filter(|own| !own.is_empty())
}

/// 文章はそのまま、並びは「、」でつなぎ、根拠と関係は、役割か種類と参照で、公開範囲はJSONで書く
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
        Value::Object(own) => {
            let all = ["role", "kind", "ref"]
                .iter()
                .filter_map(|name| own.get(*name));
            all.filter_map(Value::as_str).collect::<Vec<_>>().join(" ")
        }
        _ => String::new(),
    };
    (!text.is_empty()).then_some(text)
}

/// 大きすぎれば、長い文章の終わりを縮め、大きさを付ける。理由、前、後だけでは、どれかが短くなりすぎるなら、要点も縮める
fn fitted(mut own: Value) -> Value {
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
    if size(&own) > MOST {
        let short = size(&cut(&names[..3], LEAST)) > MOST;
        let names = if short { &names[..] } else { &names[..3] };
        // 短い文章は残し、長いものだけを、収まる中で最も大きい、同じ大きさにそろえる
        let (mut least, mut most) = (0, MOST);
        while least < most {
            let middle = (least + most).div_ceil(2);
            match size(&cut(names, middle)) <= MOST {
                true => least = middle,
                false => most = middle - 1,
            }
        }
        own = cut(names, least);
    }
    own["bytes"] = size(&own).into();
    own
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
            assert_eq!(&fitted(bare), item);
        }
        for part in ["長い文。", "👩\u{200d}💻", "行\n\"引用\"\\\t", "\u{1}", "a"] {
            for length in [0, 30, 90, 170, 900] {
                let mut own = items[0].clone();
                own.as_object_mut().unwrap().remove("bytes");
                let long = part.repeat(length);
                (own["reason"], own["after"]) = (long.clone().into(), long.into());
                let (whole, own) = (size(&own), fitted(own));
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
        let own = fitted(own);
        assert!(own.to_string().len() <= 2048 && own["title"] == long);
    }
}
