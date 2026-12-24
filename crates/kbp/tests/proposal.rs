//! 変更案を、実際のコマンドで検査し、書き、直し、取り下げる。`resolve.ok` の例は `knowledge.rs`、漏れの試験は
//! `read.rs` にある。

mod common;

use std::collections::BTreeMap;
use std::fs;

use common::example::write_ai_file;
use common::world::{self, ADMIN, AGENT, adopt, deny_codex, draft, knows, prove, write};
use common::{Caller, Place};
use kbp_rules::change::State;
use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::{Proof, Relation, relate, set_state};
use kbp_rules::objects::Obj;
use kbp_rules::visibility::{Ai, Permit};
use regex::Regex;
use serde_json::{Value, json};

const REPORT: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCVF";
const OP: &str = "01QAP8QZ00YYPN7BZNJT28ZW04";

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    world::read_from_peer(&place, REPORT, None);
    place
}

fn agent<'a>(place: &'a Place, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", reader)])
}

fn item(reply: &Value) -> (String, Value) {
    let own = &reply["data"]["items"][0];
    (own["ref"].as_str().unwrap().into(), own["ai"].clone())
}

/// 外れた検査の記号
fn failed(reply: &Value) -> Vec<&str> {
    let all = reply["data"]["checks"].as_array().unwrap().iter();
    let all = all.filter(|own| own["ok"] == false);
    all.map(|own| own["code"].as_str().unwrap()).collect()
}

/// 足りない項目のない、新しい知見
fn finding() -> Value {
    json!({"action": "new", "kind": "finding", "title": "題", "summary": "要点", "reason": "理由",
           "checked_scope": "範囲", "body": "本文", "support": "hypothesis", "impact": "normal"})
}

/// 書き出したファイルの、変更案ごとの行。文章はIDでなく中身で、IDは除く
fn exported(place: &Place) -> BTreeMap<String, Vec<String>> {
    let to = place.path("all.jsonl");
    let args = ["--as", ADMIN, "--for", "human", "--to", &to];
    place.with(&[]).ok("export", &args, None);
    let all = fs::read_to_string(to).unwrap();
    let all = all.lines().map(|own| serde_json::from_str(own).unwrap());
    let all: Vec<Value> = all.collect();
    let texts = all.iter().filter(|own| own["table"] == "texts");
    let texts = texts.map(|own| (own["row"]["id"].to_string(), own["row"]["body"].clone()));
    let texts: BTreeMap<String, Value> = texts.collect();
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for own in &all {
        let table = own["table"].as_str().unwrap_or_default();
        if table.starts_with("proposal_") {
            let mut row = own["row"].clone();
            let id = row["id"].take();
            for own in row.as_object_mut().unwrap().values_mut() {
                *own = texts.get(&own.to_string()).cloned().unwrap_or(own.take());
            }
            (row["op_id"], row["evidence"]) = (Value::Null, Value::Null);
            let rows = found.entry(id.as_str().unwrap().into()).or_default();
            rows.push(format!("{table} {row}"));
        }
    }
    found
}

/// 設計書の例が、空の見出しに文を入れ、参照を今あるものにすれば、保存できる。改行とBOMが違っても、JSONで
/// 渡しても、同じ変更案になる
#[test]
fn the_example_in_the_design_is_saved_the_same_from_either_format() {
    let place = place();
    let own = agent(&place, "ai:claude");
    let entry = item(&own.ok("capture", &["--body", "気づき"], None)).0;
    let design = include_str!("../../../docs/detail.md").replace("\r\n", "\n");
    let start = design.find("---\naction: new").unwrap();
    let mut file = design[start..].split("```").next().unwrap().to_owned();
    for (from, to) in [
        ("wmh:report/01J…", REPORT),
        ("kbp:entry/01J…", &entry),
        ("る場面\n", "る場面\n作り直すとき\n\n"),
        ("い場面\n", "い場面\n小さい表\n"),
        ("## 例外\n", "## 例外\n- 一つ\n"),
        ("欠落\n", "欠落\n\n一行目\n\n二行目\n"),
    ] {
        assert!(file.contains(from), "{from}");
        file = file.replacen(from, to, 1);
    }
    file += "  字下げ\n\n## 見出し\n<home>/x\n\n";
    let input = json!({
        "action": "new", "kind": "method", "title": "FTS5の行はrowidで消す",
        "summary": "索引のない列を条件に消すと、毎回全件を読む。本体の表と行の番号をそろえ、番号で消す。",
        "reason": "字幕の索引の更新が、行が増えるほど遅くなったため", "works": ["build", "改良"],
        "topics": ["FTS5", "検索索引"], "cues": ["索引を作り直", "索引の更新"], "env_note": "SQLite 3.43 以降",
        "support": "confirmed", "impact": "通常", "basis": [entry], "replaces": [],
        "evidence": [{"ref": REPORT, "role": "origin", "depth": "checked", "note": null}],
        "show": ["字幕の検索索引を更新する処理を書く"], "hide": ["検索画面の文言を直す"],
        "applies_when": "作り直すとき", "not_when": "小さい表\n", "exceptions": ["一つ"],
        "checked_scope": "\r\n一行目\r\r\n二行目", "body": "  字下げ\n\n## 見出し\n<home>/x",
    });
    let other = format!("\u{feff}{}", file.replace('\n', "\r\n"));
    for (from, text) in [
        ("--file", &file),
        ("--file", &other),
        ("--input", &input.to_string()),
    ] {
        let name = "given";
        fs::write(place.dir.join(name), text).unwrap();
        let got = own.ok("proposal check", &[from, name], None);
        assert_eq!(failed(&got), [""; 0], "{got}");
        assert_eq!(got["data"]["not_checked"], json!(["quote", "examples"]));
        assert!(got["data"].get("similar").is_none());
        own.ok("proposal add", &[from, name], None);
    }
    let all: Vec<Vec<String>> = exported(&place).into_values().collect();
    assert!(all.len() == 3 && all[0].len() > 15, "{all:?}");
    assert!(all.iter().all(|own| *own == all[0]), "{all:#?}");

    // 見出しを抜くと、足りない項目が分かる。知らない項目と、種類に合わない項目は、検査でも断る
    let short = file.replace("## 当てはまらない場面\n小さい表\n", "");
    fs::write(place.dir.join("a.md"), short).unwrap();
    let got = own.ok("proposal check", &["--file", "a.md"], None);
    assert_eq!(got["data"]["checks"][0]["missing"][0]["field"], "not_when");
    let args = ["--file", "a.md"];
    let error = own.refused("proposal add", &args, None, "invalid_input");
    assert_eq!(error["missing"][0]["field"], "not_when");
    for (more, code) in [
        (json!({"action": "scope"}), "unsupported"),
        (json!({"action": "retire", "title": "題"}), "invalid_input"),
        (json!({"action": "retire", "other": ""}), "invalid_input"),
    ] {
        own.refused("proposal add", &[], Some(&more.to_string()), code);
    }
    let shown = format!("kbp:proposal/{OP}@1");
    own.refused("show", &[&shown], None, "unsupported");
}

/// KBP-5、11、29。送れない知識への変更は、何も示さずに断り、人には `--for human` を案内する。会話の値と、前の版の
/// 値を引き継ぐ。送り直しには同じ結果を返し、終わった後は直せない
#[test]
fn kbp_11_a_proposal_follows_what_its_writer_may_read() {
    let place = place();
    let open = Ai::new(Permit::Allow, []);
    let first = knows(&place, None, &write(&draft("目印"), open.clone(), &[]));
    let k = knows(&place, Some(&first), &write(&draft("目印"), open, &[]));
    deny_codex(&place, ADMIN, &k);
    let retire = |target: &str| {
        json!({"action": "retire", "target": target, "about": "廃止", "reason": "要らない"})
            .to_string()
    };
    // 送れる前の版を指しても、今の版が送れなければ、今の版の番号も言わない
    let codex = agent(&place, "ai:codex");
    for target in [&first, &k] {
        let error = codex.refused("proposal add", &[], Some(&retire(target)), "withheld");
        assert!(!error.to_string().contains(['目', '2']), "{error}");
        fs::write(place.dir.join("a.json"), retire(target)).unwrap();
        let got = codex.ok("proposal check", &["--input", "a.json"], None);
        assert_eq!(failed(&got), ["refs"]);
        let left = ["quote", "examples", "base", "cycle"];
        assert_eq!(got["data"]["not_checked"], json!(left));
        assert!(!got.to_string().contains("目印"));
    }
    let person = place.with(&[]);
    let as_person = ["--as", ADMIN];
    let error = person.refused("proposal add", &as_person, Some(&retire(&k)), "withheld");
    assert!(error["message"].as_str().unwrap().contains("--for human"));
    let error = agent(&place, "ai:claude");
    let error = error.refused("proposal add", &[], Some(&retire(&first)), "conflict");
    assert_eq!(error["rule"], "KBP-3");

    let own = agent(&place, "ai:claude").set("KBP_AI", "@run/thread-K/ai.jsonl");
    let agy = json!({"all": "allow", "except": {"agy": "deny"}});
    let both = json!({"all": "allow", "except": {"agy": "deny", "codex": "deny"}});
    write_ai_file(&own, &[json!({"ai": agy})]);
    let send = ["--op", OP];
    let made = own.ok("proposal add", &send, Some(&retire(&k)));
    let (one, ai) = item(&made);
    assert_eq!(
        (&ai, &made["warnings"][0]["code"]),
        (&both, &json!("stricter_applied"))
    );
    assert_eq!(own.ok("proposal add", &send, Some(&retire(&k))), made);
    own.refused("proposal add", &send, Some(&retire(&first)), "op_mismatch");
    let entry = own.ok("capture", &["--body", "続き", "--basis", &one], None);
    assert_eq!(item(&entry).1, both);
    // 直した版は、会話の値がなくても、前の版より緩まない
    let plain = agent(&place, "ai:claude");
    let (two, ai) = item(&plain.ok("proposal revise", &[&one], Some(&retire(&k))));
    assert_eq!((two.ends_with("@2"), &ai), (true, &both));
    codex.refused("proposal revise", &[&one], Some(&retire(&k)), "withheld");
    plain.refused("proposal withdraw", &[&one], None, "conflict");
    let got = plain.ok("proposal withdraw", &[&two, "--reason", "やめた"], None);
    assert_eq!(got["data"]["items"][0]["state"], "withdrawn");
    plain.refused("proposal revise", &[&two], Some(&retire(&k)), "blocked");
    plain.refused("proposal revise", &[&one], Some(&retire(&k)), "conflict");
    let got = plain.ok("resolve", &[&one], None);
    let own = &got["data"]["items"][0];
    assert_eq!(
        (&own["state"], &own["rev"]),
        (&json!("withdrawn"), &json!(3))
    );
    let whole = two.replace("@2", "");
    let got = codex.ok("resolve", &[&whole], None);
    assert_eq!(
        got["data"]["items"][0],
        json!({"ref": whole, "status": "withheld"})
    );
}

/// 利用者のフォルダは、参照の見出しとパスにあっても知らせる
#[test]
fn a_home_folder_in_a_reference_is_noticed() {
    let place = place();
    let own = agent(&place, "ai:claude");
    let entry = item(&own.ok("capture", &["--body", "気づき"], None)).0;
    let home = place.path("HOME").replace('\\', "/");
    let at = |own: &str| format!("{own}#sec={home}/a.md");
    let mut input = finding();
    input["basis"] = json!([at(&entry)]);
    input["evidence"] = json!([{"ref": at(REPORT), "role": "case", "depth": "unchecked"}]);
    let got = own.ok("proposal add", &[], Some(&input.to_string()));
    let told = &got["warnings"][0];
    assert_eq!(told["code"], "home_path");
    let told = told["message"].as_str().unwrap();
    assert!(
        told.contains("basis の1番目") && told.contains("evidence の1番目の ref"),
        "{told}"
    );
}

/// 一部のTurnを送れず、一部の値が分からない会話でも、`check` と `add` の答えは合う。送れない参照は、ほかの
/// 誤りより先に示す
#[test]
fn check_and_add_agree_on_a_conversation_known_in_part() {
    let place = place();
    let turn = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=1";
    world::read_from_peer(&place, turn, Some("codex"));
    let codex = agent(&place, "ai:codex");
    let both = format!("{turn}-2");
    let ask = |input: &Value| {
        let input = input.to_string();
        fs::write(place.dir.join("a.json"), &input).unwrap();
        let got = codex.ok("proposal check", &["--input", "a.json"], None);
        let done = codex.call("proposal add", &[], Some(&input));
        assert_eq!(failed(&got).is_empty(), done["ok"] == true, "{got} {done}");
        // `add` は、`check` の初めに外れたものを返す
        let mut all = got["data"]["checks"].as_array().unwrap().iter();
        if let Some(first) = all.find(|own| own["ok"] == false) {
            let told = done["error"]["message"].as_str().unwrap();
            assert!(
                told.starts_with(first["message"].as_str().unwrap()),
                "{got} {done}"
            );
        }
        (failed(&got).join(" "), done["error"]["code"].clone())
    };
    let mut own = finding();
    own["basis"] = json!([turn]);
    assert_eq!(ask(&own), (String::new(), Value::Null));
    own["basis"] = json!([both]);
    assert_eq!(ask(&own), ("refs".into(), json!("unavailable")));
    let mut own = finding();
    own["evidence"] = json!([{"ref": both, "role": "case", "depth": "unchecked"}]);
    own["reason"] = json!("");
    assert_eq!(ask(&own), ("refs fields".into(), json!("withheld")));
}

/// 領域と、codex に送れない知識、今の版だけを送れない知識、送れる知識。`other` なら、送れないものの中身を変える
fn twin(other: bool) -> (Place, [String; 3]) {
    let place = place();
    let mark = if other { "別の話" } else { "甲" };
    let made = |mark: &str, last: Option<&str>| {
        let own = write(&draft(mark), Ai::new(Permit::Allow, []), &[]);
        knows(&place, last, &own)
    };
    let shown = made("見える", None);
    let half = made("前の版", None);
    // 版の数、有効性、関係は、読める前の版からも分かるので、今の版だけを送れないものでは変えない
    deny_codex(&place, ADMIN, &made(mark, Some(&half)));
    let mut last = made(mark, None);
    let hidden = last.clone();
    deny_codex(&place, ADMIN, &hidden);
    if other {
        last = made("乙", Some(&last));
        let proofs = [
            (REPORT, Proof::Case, "抜粋", None),
            (&*shown, Proof::Origin, "", None),
        ];
        prove(&place, &last, &proofs);
        let [own, to] = [&last, &shown].map(|own| Obj::parse(own).unwrap());
        adopt(&place, |_, _| {
            let mut next = 1000;
            let mut ids = || {
                next += 1;
                Ulid::from_bits(next)
            };
            let ties = [Relation::Premise, Relation::General, Relation::Conflict];
            let mut all = relate(&mut ids, own, None, &ties.map(|kind| (kind, to)))?;
            all.extend(set_state(own.id(), State::Superseded, Some(to.id()))?);
            Ok(all)
        });
    }
    (place, [hidden, half, shown])
}

/// KBP-11。送れない知識の中身だけが違う二つの領域で、送れない相手への `check` と `add` の返事は、IDのほかは同じ。
/// 挙げる版は、どちらにもある版か、どちらにもない版
#[test]
fn kbp_11_replies_do_not_depend_on_what_is_withheld() {
    let asks = |k: &str, v: &str| -> Vec<Value> {
        let with = |own: &Value, more: Value| {
            let mut own = own.clone();
            let more = more.as_object().unwrap().clone();
            own.as_object_mut().unwrap().extend(more);
            own
        };
        // 片方の領域の、送れない中身を言い当てた改訂
        let guess = with(
            &finding(),
            json!({
                "action": "revise", "target": k, "about": "a", "title": "甲の題", "summary": "甲の要点",
                "applies_when": "甲の場面", "exceptions": ["甲の例外"], "checked_scope": "甲の範囲",
                "body": "甲の本文", "topics": ["甲の対象"], "cues": ["甲の語"], "impact": "high",
            }),
        );
        let link = json!({"action": "link", "target": v, "about": "a", "reason": "b"});
        let retire = with(&link, json!({"action": "retire"}));
        let proof = |to: &str| json!([{"ref": to, "role": "case", "depth": "unchecked"}]);
        let ended = json!({"target": k, "cancel_evidence": [{"id": OP, "reason": "c"}],
                           "remove_relations": [OP]});
        let mut all = vec![
            guess.clone(),
            with(
                &guess,
                json!({"evidence": proof(REPORT), "basis": [REPORT]}),
            ),
            with(&link, json!({"target": k, "evidence": proof(REPORT)})),
            with(&link, ended),
            with(&retire, json!({"target": k})),
            with(&finding(), json!({"replaces": [k]})),
            with(&retire, json!({"replaced_by": k})),
            with(&link, json!({"evidence": proof(k)})),
            with(&finding(), json!({"basis": [k]})),
        ];
        for kind in ["premise", "general", "conflict"] {
            for (target, to) in [(k, v), (v, k)] {
                let ties = json!([{"kind": kind, "ref": to}]);
                all.push(with(&link, json!({"target": target, "relations": ties})));
            }
        }
        all
    };
    let replies = |other: bool| {
        let (place, [hidden, half, v]) = twin(other);
        let codex = agent(&place, "ai:codex");
        let ulid = Regex::new("[0-9A-HJKMNP-TV-Z]{26}").unwrap();
        let mut all = Vec::new();
        for (name, k) in [
            ("送れない", &hidden),
            ("ない版", &hidden.replace("@1", "@9")),
            ("前の版", &half),
        ] {
            for input in asks(k, &v) {
                let input = input.to_string();
                fs::write(place.dir.join("a.json"), &input).unwrap();
                let got = codex.call("proposal check", &["--input", "a.json"], None);
                let more = codex.call("proposal add", &[], Some(&input));
                let got = format!("{name} {input}\n  {got}\n  {more}");
                all.push(ulid.replace_all(&got, "U").into_owned());
            }
        }
        all
    };
    let (one, two) = std::thread::scope(|scope| {
        let replies = &replies;
        let [one, two] = [false, true].map(|other| scope.spawn(move || replies(other)));
        (one.join().unwrap(), two.join().unwrap())
    });
    assert_eq!(one.len(), 45);
    for (one, two) in one.iter().zip(&two) {
        assert_eq!(one, two);
    }
}
