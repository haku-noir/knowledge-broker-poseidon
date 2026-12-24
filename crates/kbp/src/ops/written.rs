//! 投入と資料を書いた後の返事。

use kbp_rules::change::State;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::review::Left;
use kbp_rules::visibility::{Ai, External, Permit, Provider, Scope};
use kbp_store::Done;
use serde_json::json;

use crate::reply::{Reply, ai_json, cannot, warnings};

/// `before` は、新しく不可になった分と、決まった値から、その前にも送れなかったかを答える
pub fn written(done: Done, before: impl Fn(&Ai, &Ai, &Provider) -> bool) -> Reply {
    let (Done::Applied(done) | Done::Replayed(done)) = done;
    let mut told = warnings(&done.warnings);
    let now = done.items.first().and_then(|own| own.ai.as_ref());
    for (stricter, basis) in done.stricter.iter().zip(&done.cited) {
        let from = match (stricter.made, stricter.basis) {
            (Some(_), _) => "作った版を、元にした資料か会話の値",
            (_, Some(_)) => "元にした資料",
            _ => "会話で読んだもの",
        };
        let what = match stricter.made {
            None => denied(&stricter.denied, now, &before),
            // 比べる前が一つなので、新しく不可になっていない不可は、どれも前からのもの
            Some(made) => {
                let mut items = done.items.iter();
                let now = items.find(|own| own.obj == made);
                let was = |denied: &Ai, now: &Ai, name: &Provider| {
                    (denied.of(name), now.of(name)) == (Permit::Allow, Permit::Deny)
                };
                denied(&stricter.denied, now.and_then(|own| own.ai.as_ref()), &was)
            }
        };
        let mut warning =
            json!({"code": "stricter_applied", "message": format!("{from}に合わせ、{what}")});
        if let Some(basis) = basis {
            warning["ref"] = basis.to_string().into();
        }
        told.push(warning);
    }
    for (own, left) in &done.left {
        let marked = own.kind() == Kind::Knowledge;
        let marked = if marked {
            "。見直しの印を付けた"
        } else {
            ""
        };
        let message = format!("{}{marked}", Left::told(left));
        told.push(json!({"code": "not_restored", "message": message, "ref": own.to_string()}));
    }
    let open = |own: Obj| {
        let mut items = done.items.iter();
        items.any(|item| item.obj == own && item.state == Some(State::Open))
    };
    // 取り下げたものは、`items` に並べるだけにする
    for (_, own) in done.asked.iter().filter(|own| open(own.0)) {
        let message = "影響が「大」のため、元に戻すかを利用者に尋ねる";
        told.push(json!({"code": "restore_proposed", "message": message, "ref": own.to_string()}));
    }
    let items = done.items.iter().map(|own| {
        let mut item = json!({
            "ref": own.obj.to_string(), "state": own.state.map(|own| own.name()),
            "version": own.obj.part(), "rev": own.rev, "made": own.made,
        });
        // 公開範囲が決まったものにだけ付ける
        if let Some(ai) = &own.ai {
            item["ai"] = ai_json(ai);
        }
        if let Some(from) = own.restored_from {
            item["restored_from"] = from.to_string().into();
        }
        item
    });
    Reply {
        warnings: told,
        withheld: done.withheld,
        ..Reply::new(json!({"items": items.collect::<Vec<_>>()}))
    }
}

/// 新しく送れなくなった相手と、狭めた公開範囲。`now` は決まった値
fn denied(
    denied: &Scope,
    now: Option<&Ai>,
    before: &impl Fn(&Ai, &Ai, &Provider) -> bool,
) -> String {
    let mut all = Vec::new();
    match (denied.ai.all(), now) {
        // 後から増えるものも送れなくなったので、名前では書き切れない。送れる相手の側から書く
        (Permit::Deny, Some(now)) => {
            let except = denied.ai.except().map(|(name, _)| name);
            let before = except.filter(|name| before(&denied.ai, now, name));
            let before: Vec<_> = before.map(|name| name.as_str()).collect();
            let note = match before.is_empty() {
                true => String::new(),
                false => format!("（{} には、前から送れない）", before.join("、")),
            };
            all.push(format!("{}値にした{note}", cannot(now)));
        }
        _ if denied.ai != Scope::OPEN.ai => all.push(format!("{}値にした", cannot(&denied.ai))),
        _ => {}
    }
    if denied.external != External::Public {
        all.push("外部へ公開できる範囲を狭めた".into());
    }
    all.join("。")
}
