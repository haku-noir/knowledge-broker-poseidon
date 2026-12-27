//! 本文を消す操作。消したい文字列は、標準入力から受け取り、返事にも、記録にも、知らせの文にも出さない。

use std::io::Read;

use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reading::line_range;
use kbp_rules::reason::Reason;
use kbp_rules::redact::{ERASED, Words};
use kbp_rules::refs::{Ref, Spot, Target};
use kbp_store::{OutsideKind, Place, Redacting, words};
use serde_json::{Value, json};

use crate::call::Call;
use crate::refusal::Refusal;
use crate::reply::{Reply, warnings};
use crate::stamp::rfc3339;

/// 引数だけで渡す指定。送り直しの照合に使う入力には、入れない
pub const MATCH: &str = "match";
pub const COUNT: &str = "count";

pub fn redact(call: &Call) -> Result<Reply, Refusal> {
    let mut fields = call.fields()?;
    fields.alone(Reason::RedactNeedsPerson)?;
    let (reason, target) = (fields.text("reason")?, fields.text("target")?);
    fields.finish()?;
    let count = call.args.read(COUNT, |own| own.parse().ok())?;
    let looks = call.args.dry_run();
    let reason = reason.filter(|own| !own.trim().is_empty());
    if reason.is_none() && !looks {
        let message = "なぜ消すかの理由がない。消す文字列は書かない";
        return Err(Refusal::lacking("reason", message));
    }
    let given = match (call.args.value(MATCH), &target) {
        (Some("-"), None) if call.args.value("input") == Some("-") => {
            let message = "標準入力は一つだけ。--input は、ファイルで渡す";
            return Err(Refusal::invalid(message));
        }
        (Some("-"), None) => Some(read_words()?),
        (None, Some(_)) => None,
        // 引数に書かれた文字列は、受け取らない。命令の履歴に残るため
        (Some(_), None) => {
            let message = "消す文字列は、引数に書かず、標準入力から渡す（--match -）";
            return Err(Refusal::invalid(message));
        }
        _ => {
            let message = "消すものを、--match - か --target の、どちらか一つで示す";
            return Err(Refusal::invalid(message));
        }
    };
    let what = match (&given, &target) {
        (Some(words), _) => Redacting::Words { words, count },
        (None, _) if count.is_some() => {
            return Err(Refusal::invalid("--count は、--match と一緒に使う"));
        }
        (None, target) => {
            let (own, lines) = target.as_deref().map_or(Err(bad_target()), pointed)?;
            Redacting::Target(own, lines)
        }
    };
    let store = call.store()?;
    let request = call.request(Some(&store.actors()?))?;
    let own = match looks {
        true => store.look_to_redact(&request, &what)?,
        false => store.redact(&request, &what, reason.as_deref())?,
    };

    let mut told = warnings(&own.warnings);
    let mut warn = |code: &str, message: String| {
        told.push(json!({"code": code, "message": message}));
    };
    let sent = "AIに送った分は消えない。鍵そのものを無効にしてください";
    let fixed = "名前や番号など、文章でない所にも、同じ文字列がある。そこは消せない";
    let told_of = [
        own.elsewhere.then_some(fixed),
        (own.erased || own.lost).then_some(sent),
    ];
    let told_of: Vec<&str> = told_of.into_iter().flatten().collect();
    if !told_of.is_empty() {
        warn("revoke_secret", told_of.join("。"));
    }
    if own.lost {
        let message = "この操作の最初の結果が失われている。空の項目は、なかったという意味ではない（0 と false も同じ）";
        warn("result_lost", message.into());
    }
    if own.unsearched {
        let message = "索引を開けないか、まだ読んでいないものがあるので、取り込み元の文書と、WMHの報告と文書に、同じ文字列があるかを調べきれていない。sync の後に search で確かめる";
        warn("index_unavailable", message.into());
    }
    let found = own.found.iter().map(shown);
    let loose = own.loose.iter().map(|own| {
        let to = format!("{}#line={}", own.old, own.line);
        json!({"ref": to, "field": "archive", "count": own.count})
    });
    let outside = own.outside.iter().map(|own| {
        let at = own.at.map(|at| rfc3339(kbp_rules::ids::Time(at)));
        let place = match own.kind {
            OutsideKind::BackupCopy | OutsideKind::Export if cfg!(windows) => {
                own.place.replace('\\', "/")
            }
            _ => own.place.clone(),
        };
        json!({"kind": own.kind.name(), "place": place, "at": at})
    });
    let mut data = json!({
        "found": found.chain(loose).collect::<Vec<_>>(), "erased": own.erased,
        "pending": !own.remaining.is_empty(), "backups_erased": own.backups,
        "outside": outside.collect::<Vec<_>>(),
    });
    if !own.remaining.is_empty() {
        data["remaining"] = own.remaining.into();
    }
    Ok(Reply {
        warnings: told,
        ..Reply::new(data)
    })
}

/// 消した所の1件。抜粋、補足、理由は、持ち主で示す。発端の中の文字は、その操作で変わったもので、なければ、伏せた発端で示す。同じ文章を二度数えないように、持ち主がいくつあっても1件にし、知識があれば知識にする
fn shown(own: &Place) -> Value {
    let name = own.name.as_deref().unwrap_or(ERASED);
    let (to, field) = match (own.obj.kind(), own.line) {
        (_, Some(line)) => (format!("{}#line={line}", own.obj), "archive"),
        (Kind::Actor, _) => (format!("name:{name}"), own.field.name()),
        (Kind::Document, _) => (format!("collection:{name}"), "path"),
        (Kind::Collection, _) => (format!("collection:{name}"), own.field.name()),
        (Kind::Operation, _) if own.near.is_empty() => (name.into(), own.field.name()),
        _ => {
            let mut all = own.of.iter().chain(&own.near);
            let known = all.clone().find(|own| own.kind() == Kind::Knowledge);
            let holder = known.or(all.next()).unwrap_or(&own.obj);
            (holder.to_string(), own.field.name())
        }
    };
    json!({"ref": to, "field": field, "count": own.count})
}

fn bad_target() -> Refusal {
    Refusal::invalid(
        "消す対象は、kbp:entry/<ID> か、版まで書いた資料、知識、変更案。箇所（#line=）は、写しだけに付ける",
    )
}

/// 対象の版と、行の範囲
fn pointed(text: &str) -> Result<(Obj, Option<(u64, u64)>), Refusal> {
    let Some(Ref::Object {
        kind,
        id,
        version,
        spot,
    }) = Ref::parse(text)
    else {
        return Err(bad_target());
    };
    let own = match kind {
        Target::KbpEntry => Kind::Entry,
        Target::KbpSource => Kind::Source,
        Target::KbpKnowledge => Kind::Knowledge,
        Target::KbpProposal => Kind::Proposal,
        _ => return Err(bad_target()),
    };
    let lines = match spot {
        None => None,
        Some(Spot::Range(given)) if own == Kind::Source => {
            Some(line_range(&given).ok_or_else(bad_target)?)
        }
        Some(_) => return Err(bad_target()),
    };
    let own = Obj::new(own, id, version).ok_or_else(bad_target)?;
    Ok((own, lines))
}

fn read_words() -> Result<Words, Refusal> {
    let mut bytes = Vec::new();
    let read = std::io::stdin().read_to_end(&mut bytes);
    let text = read.ok().and_then(|_| String::from_utf8(bytes).ok());
    let text = text.ok_or_else(|| Refusal::invalid("標準入力を、UTF-8の文章として読めない"))?;
    words(&text).ok_or_else(|| {
        Refusal::invalid(format!("消す文字列がないか、消した跡の「{ERASED}」の一部"))
    })
}
