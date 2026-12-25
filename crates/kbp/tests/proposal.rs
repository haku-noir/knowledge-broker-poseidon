//! 変更案を、実際のコマンドで検査し、書き、直し、取り下げる。`resolve.ok` の例は `knowledge.rs`、漏れの試験は
//! `read.rs` にある。

mod common;

use std::collections::BTreeMap;
use std::fs;

use common::example::{ai_file, write_ai_file};
use common::world::{self, ADMIN, AGENT, adopt, deny_codex, draft, knows, prove, version, write};
use common::{Caller, Place};
use kbp_rules::change::State;
use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::{Draft, Impact, Proof, Relation, Sort, Work, relate, set_state};
use kbp_rules::objects::Obj;
use kbp_rules::visibility::{Ai, Permit, Provider};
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
        assert_eq!(got["data"]["not_checked"], json!([]));
        assert_eq!(got["data"]["similar"], json!([]));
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
        (
            json!({"action": "words", "topics": ["題"]}),
            "invalid_input",
        ),
        (json!({"action": "retire", "title": "題"}), "invalid_input"),
        (json!({"action": "retire", "other": ""}), "invalid_input"),
    ] {
        own.refused("proposal add", &[], Some(&more.to_string()), code);
    }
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
        assert_eq!(error["refs"], json!([target]));
        let told = error.to_string();
        assert!(!told.contains('目') && (*target == k || !told.contains("@2")));
        assert!(!told.contains("--for"), "{told}");
        fs::write(place.dir.join("a.json"), retire(target)).unwrap();
        let got = codex.ok("proposal check", &["--input", "a.json"], None);
        assert_eq!(failed(&got), ["refs"]);
        let left = ["base", "cycle", "examples"];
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
/// 誤りより先に示す。範囲がとても長くても、数えずに答える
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
    let endless = format!("{turn}-9007199254740991");
    for basis in [&both, &endless] {
        own["basis"] = json!([basis]);
        assert_eq!(ask(&own), ("refs".into(), json!("unsupported")));
        codex.refused(
            "capture",
            &["--body", "a", "--basis", basis],
            None,
            "unsupported",
        );
        codex.refused("links", &[basis], None, "withheld");
    }
    let mut own = finding();
    own["evidence"] = json!([{"ref": endless, "role": "case", "depth": "unchecked"}]);
    assert_eq!(ask(&own), ("refs".into(), json!("withheld")));
    own["evidence"] = json!([{"ref": both, "role": "case", "depth": "unchecked"}]);
    own["reason"] = json!("");
    // 根拠でも、値を読めない相手のものは、同じに断る
    let mut far = finding();
    for (to, code) in [
        ("wmh:report/01QAP30VM0NM418HTA2QJPQM4A", "unsupported"),
        ("git:1111aaaa@2222bbbb:a.md", "not_found"),
    ] {
        far["evidence"] = json!([{"ref": to, "role": "case", "depth": "unchecked"}]);
        assert_eq!(ask(&far), ("refs".into(), json!(code)), "{to}");
    }
    // 送れないものだけを先に出し、残りは検査の順に並べる
    own["basis"] = json!([both]);
    assert_eq!(ask(&own), ("refs fields refs".into(), json!("withheld")));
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
    }
    let [own, to] = [&last, &shown].map(|own| Obj::parse(own).unwrap());
    adopt(&place, |_, _| {
        let mut next = 1000;
        let mut ids = || {
            next += 1;
            Ulid::from_bits(next)
        };
        // 矛盾は、相手にも印が付くので、どちらの領域にも置く
        let mut ties = vec![(Relation::Conflict, to)];
        if other {
            ties.extend([Relation::Premise, Relation::General].map(|kind| (kind, to)));
        }
        let mut all = relate(&mut ids, own, None, &ties)?;
        if other {
            all.extend(set_state(own.id(), State::Superseded, Some(to.id()))?);
        }
        Ok(all)
    });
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
            // 送れない中身からの、合う引用と抜粋
            with(
                &finding(),
                json!({"basis": [k], "body": format!("[Quote] 「甲の本文」（{k}#line=1）")}),
            ),
            with(
                &link,
                json!({"evidence": [{"ref": k, "role": "case", "depth": "checked", "excerpt": "甲の本文"}]}),
            ),
            // 似た知識を探す文。送れない知識と、題、要点、語が同じ
            with(
                &finding(),
                json!({"title": "甲の題", "summary": "甲の要点", "topics": ["甲の対象"]}),
            ),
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
                let mut got = format!("{name} {input}\n  {got}\n  {more}");
                // 作るのと一緒に採用しても、断る訳から分かることは増えない
                if input.contains("\"action\":\"link\"") {
                    let once = codex.call("proposal add", &["--accept"], Some(&input));
                    got += &format!("\n  {once}");
                }
                all.push(ulid.replace_all(&got, "U").into_owned());
            }
            let args = [k, "--ref", REPORT, "--role", "case", "--depth", "checked"];
            for got in [
                codex.call("proposal template", &["--target", k], None),
                codex.call("evidence add", &args, None),
            ] {
                all.push(ulid.replace_all(&got.to_string(), "U").into_owned());
            }
        }
        all
    };
    let (one, two) = std::thread::scope(|scope| {
        let replies = &replies;
        let [one, two] = [false, true].map(|other| scope.spawn(move || replies(other)));
        (one.join().unwrap(), two.join().unwrap())
    });
    assert_eq!(one.len(), 60);
    for (one, two) in one.iter().zip(&two) {
        assert_eq!(one, two);
    }
}

/// 引用と抜粋は、投入、知識、変更案、台帳の文章と照らす。別の値を持つ文章とは照らさず、台帳にないものは、場所を示して
/// 照らせなかったものとする。断る文に、原本の文字を出さない
#[test]
fn quotes_and_excerpts_are_matched_with_every_kind_of_original() {
    let place = place();
    let own = agent(&place, "ai:claude");
    let made = |op: &str, input: Value| item(&own.ok(op, &[], Some(&input.to_string()))).0;
    let entry = made("capture", json!({"body": "一行目\n二行目の目印"}));
    let k = knows(
        &place,
        None,
        &write(&draft("目印"), Ai::new(Permit::Allow, []), &[]),
    );
    let paper = json!({"class": "paper", "title": "論文の題", "summary": "要点", "place": "棚", "caution": "目印の注意"});
    let source = made("source add", paper);
    let mut plan = finding();
    plan["reason"] = "目印の訳".into();
    plan["evidence"] =
        json!([{"ref": entry, "role": "case", "depth": "checked", "note": "目印の補足"}]);
    let plan = made("proposal add", plan);
    let (found, unlike, unread) = (Some(true), Some(false), None);
    for (to, text, expected) in [
        (format!("{entry}#line=2"), "二行目の目印", found),
        (format!("{entry}#line=1"), "二行目の目印", unlike),
        (format!("{k}#line=1"), "目印の本文", found),
        (k.clone(), "目印の例外", found),
        (format!("{k}#line=1"), "目印の例外", unlike),
        (plan.clone(), "目印の訳", found),
        (plan, "目印の補足", unlike),
        (format!("{source}#page=3"), "目印の注意", found),
        (format!("{source}#page=3"), "論文の中身", unread),
        (REPORT.into(), "報告", unread),
    ] {
        let mut input = finding();
        input["body"] = format!("一\n[Quote] 「{text}」（{to}）").into();
        input["evidence"] =
            json!([{"ref": to, "role": "case", "depth": "checked", "excerpt": text}]);
        let input = input.to_string();
        fs::write(place.dir.join("a.json"), &input).unwrap();
        let got = own.ok("proposal check", &["--input", "a.json"], None);
        let failed = if expected == unlike { 2 } else { 0 };
        assert_eq!(self::failed(&got), vec!["quote"; failed], "{to} {text}");
        let at = match expected {
            None => json!({"quote": ["body の2行目", "evidence の1番目の excerpt"]}),
            _ => json!({}),
        };
        assert_eq!(got["data"]["not_checked_at"], at, "{to} {text}");
        if expected == unlike {
            let error = own.refused("proposal add", &[], Some(&input), "invalid_input");
            assert!(!error.to_string().contains("目印"), "{error}");
        } else {
            own.ok("proposal add", &[], Some(&input));
        }
    }
}

/// 似た知識は、対象の語、題と要点の重なりの順に、5件まで。対象の知識と、有効でないものは入らない。送れないものは、
/// あってもなくても、返事が同じ
#[test]
fn kbp_11_similar_knowledge_is_the_same_with_or_without_what_is_withheld() {
    let place = place();
    let open = || Ai::new(Permit::Allow, []);
    let made = |title: &str, topic: &str, ai: Ai| {
        let own = Draft {
            title: title.into(),
            summary: "架空".into(),
            topics: vec![topic.into()],
            ..draft("外")
        };
        knows(&place, None, &write(&own, ai, &[]))
    };
    let near = made("索引を作り直す", "別", open());
    let topic = made("無関係", "FTS5", open());
    let nearer = made("検索の索引を作り直す", "別", open());
    let old = made("検索の索引を作り直すとき", "fts5", open());
    adopt(&place, |_, _| {
        let id = Obj::parse(&old).unwrap().id();
        Ok(set_state(id, State::Retired, None)?)
    });
    made("ほか", "ほか", open());
    let codex = agent(&place, "ai:codex");
    let mut input = finding();
    input["title"] = json!("検索の索引を作り直す");
    input["topics"] = json!(["fts5 "]);
    let ask = |own: &Caller, input: &Value, args: &[&str]| {
        fs::write(place.dir.join("a.json"), input.to_string()).unwrap();
        let args = [&["--input", "a.json"], args].concat();
        own.ok("proposal check", &args, None)
    };
    let refs = |got: &Value, part: &str| -> Vec<String> {
        let all = got["data"][part].as_array().unwrap().iter();
        all.map(|own| own["ref"].as_str().unwrap().into()).collect()
    };
    let before = ask(&codex, &input, &[]);
    assert_eq!(refs(&before, "similar"), [&*topic, &nearer, &near]);
    let deny = || {
        let codex = Provider::new("codex").unwrap();
        Ai::new(Permit::Allow, [(codex, Permit::Deny)])
    };
    let hidden = made("検索の索引を作り直す", "FTS5", deny());
    for _ in 0..5 {
        made("検索の索引を作り直す", "別", deny());
    }
    assert_eq!(ask(&codex, &input, &[]), before);
    let done = codex.ok("proposal add", &[], Some(&input.to_string()));
    assert_eq!(done["data"]["similar"], before["data"]["similar"]);

    // 会話の値を厳しくするものは、題を出さずに分け、ファイルには、題を出したものだけを書く
    let own = agent(&place, "ai:claude").set("KBP_AI", "@run/thread-K/ai.jsonl");
    write_ai_file(&own, &[json!({"ai": {"all": "allow"}})]);
    let got = ask(&own, &input, &[]);
    assert_eq!(refs(&got, "similar"), [&*topic, &nearer]);
    let apart = &got["data"]["restricted"];
    assert_eq!(
        (&apart[0]["ref"], apart[0].as_object().unwrap().len()),
        (&json!(hidden), 2)
    );
    assert_eq!(ai_file(&own).len(), 3);
    let got = ask(&own, &input, &["--show-restricted"]);
    assert_eq!(
        (refs(&got, "similar").len(), refs(&got, "restricted").len()),
        (5, 0)
    );

    // 改訂では、対象を除く。根拠だけの変更では、探さない
    input["action"] = json!("revise");
    input["target"] = json!(topic);
    assert_eq!(
        refs(&ask(&codex, &input, &[]), "similar"),
        [&*nearer, &near]
    );
    let link = json!({"action": "link", "target": topic, "about": "a", "reason": "b"});
    assert!(ask(&codex, &link, &[])["data"].get("similar").is_none());
}

/// 取り出したものは、何を変えるかと理由だけを埋めれば、「変わる所がない」のほかは通る
#[test]
fn a_template_of_knowledge_is_accepted_as_it_is() {
    let place = place();
    let own = agent(&place, "ai:claude");
    let odd = Draft {
        sort: Some(Sort::Method),
        title: "[Quote] の \"題\"".into(),
        summary: "\"a\": b | c # d".into(),
        applies_when: "- 場面".into(),
        not_when: "'ほか'".into(),
        env_note: "| 1.0 以降".into(),
        exceptions: vec!["- 一つ".into(), " \"二つ\" ".into()],
        checked_scope: "一\n\n---\n# 二".into(),
        body: "## 本文\n\n  ```\n---\n## 例外\n- x\n```".into(),
        works: vec![Work::Fix, Work::Build],
        topics: vec!["a, b".into(), "[c]".into(), "d | e".into()],
        cues: vec!["\"f".into()],
        ..draft("例")
    };
    let basis = format!("{REPORT}#sec=見出し, \"一\" | 二");
    let made = |last: Option<&str>| {
        knows(
            &place,
            last,
            &write(&odd, Ai::new(Permit::Allow, []), &[&basis]),
        )
    };
    let one = made(None);
    let two = made(Some(&one));
    let template = |own: &Caller, args: &[&str]| {
        let got = own.ok("proposal template", args, None);
        got["data"]["text"].as_str().unwrap().to_owned()
    };
    let check = |text: &str| {
        fs::write(place.dir.join("a.md"), text).unwrap();
        own.ok("proposal check", &["--file", "a.md"], None)
    };
    let told = |got: &Value| {
        let all = got["data"]["checks"].as_array().unwrap().iter();
        let all = all.filter(|own| own["ok"] == false);
        all.map(|own| own["message"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let filled = |text: &str| {
        text.replace("about:\n", "about: 何を\n")
            .replace("reason:\n", "reason: なぜ\n")
    };
    for action in ["revise", "link", "retire"] {
        let text = template(&own, &["--target", &two, "--action", action]);
        let got = check(&text);
        let missing = got["data"]["checks"][0]["missing"].as_array().unwrap();
        let missing: Vec<_> = missing
            .iter()
            .map(|own| own["field"].as_str().unwrap())
            .collect();
        assert_eq!(missing, ["about", "reason"], "{text}");
        let same = if action == "retire" {
            vec![]
        } else {
            vec!["変わる所がない"]
        };
        assert_eq!(told(&check(&filled(&text))), same, "{text}");
    }
    let text = template(&own, &["--target", &two]);
    let changed = filled(&text).replace("- - 一つ", "- - 三つ");
    assert_eq!(told(&check(&changed)), [""; 0]);
    // 人向けの表示は、そのままファイルにできる
    let out = own.run(&["proposal", "template", "--target", &two], None);
    assert_eq!((out.code, &*out.stdout), (0, &*text));
    // 前の版も取り出せる。渡すと、版の食い違いになる
    let old = filled(&template(&own, &["--target", &one]));
    assert!(told(&check(&old))[0].contains("改訂されている"));

    for action in ["new", "revise", "link", "retire", "words"] {
        let text = template(&own, &["--action", action]);
        assert!(!told(&check(&text)).is_empty(), "{text}");
    }
    assert_eq!(template(&own, &[]), template(&own, &["--action", "new"]));
    for (args, code) in [
        (vec!["--target", &*two, "--action", "new"], "invalid_input"),
        (vec!["--target", REPORT], "invalid_input"),
        (
            vec!["--target", &*two, "--action", "words"],
            "invalid_input",
        ),
        (vec!["--target", &two.replace("@2", "@3")], "not_found"),
    ] {
        own.refused("proposal template", &args, None, code);
    }
    // 送れない版は返さない。返すときは、会話の値のファイルに書く
    deny_codex(&place, ADMIN, &two);
    let codex = agent(&place, "ai:codex");
    codex.refused("proposal template", &["--target", &two], None, "withheld");
    let told = own.clone().set("KBP_AI", "@run/thread-K/ai.jsonl");
    write_ai_file(&told, &[json!({"ai": {"all": "allow"}})]);
    template(&told, &["--target", &two]);
    assert_eq!(ai_file(&told)[1]["ref"], json!(two));
    fs::write(place.dir.join("run/thread-K/ai.jsonl"), "{").unwrap();
    told.refused(
        "proposal template",
        &["--target", &two],
        None,
        "unavailable",
    );
}

/// 一覧は、確認待ちと差し戻しを、新しい順に。送れない件数は、続きを読んでも変わらず、絞れば示さない
#[test]
fn proposals_are_listed_from_the_newest() {
    let place = place();
    let own = agent(&place, "ai:claude");
    let k = knows(
        &place,
        None,
        &write(&draft("対象"), Ai::new(Permit::Allow, []), &[]),
    );
    let hidden = version(&place, None, "狭い", Impact::Normal);
    deny_codex(&place, ADMIN, &hidden);
    let retire = json!({"action": "retire", "target": k, "about": "廃止する", "reason": "b"});
    let mut all = Vec::new();
    for at in 0..12 {
        let mut input = finding();
        match at {
            3 => input = retire.clone(),
            5 | 7 => input["basis"] = json!([hidden]),
            _ => {}
        }
        all.insert(
            0,
            item(&own.ok("proposal add", &[], Some(&input.to_string()))).0,
        );
    }
    own.ok("proposal withdraw", &[&all[0]], None);
    own.ok("proposal withdraw", &[&all[4]], None);
    let codex = agent(&place, "ai:codex");
    let list = |own: &Caller, args: &[&str]| {
        let got = own.ok("proposal list", args, None);
        let refs = got["data"]["items"].as_array().unwrap().iter();
        let refs: Vec<_> = refs
            .map(|own| own["ref"].as_str().unwrap().to_owned())
            .collect();
        (refs, got)
    };
    let id = |own: &str| own.split(['/', '@']).nth(1).unwrap().to_owned();
    let (first, got) = list(&codex, &["--limit", "5"]);
    assert_eq!(first, [&all[1..4], &all[5..6], &all[7..8]].concat());
    assert_eq!(
        (&got["more"]["limited"], &got["more"]["next"]),
        (&json!(4), &json!(id(&all[7])))
    );
    let (rest, got) = list(&codex, &["--after", &id(&all[7])]);
    assert_eq!(
        (rest, &got["more"]["next"]),
        (all[8..].to_vec(), &Value::Null)
    );
    assert_eq!(list(&codex, &["--action", "retire"]).0, [&*all[8]]);
    assert_eq!(list(&codex, &["--state", "withdrawn"]).0, [&*all[0]]);
    for args in [
        &[][..],
        &["--limit", "1"],
        &["--after", &id(&all[0])],
        &["--after", &id(&all[11])],
    ] {
        assert_eq!(list(&codex, args).1["more"]["withheld"], 2, "{args:?}");
    }
    for args in [
        ["--action", "retire"],
        ["--state", "withdrawn"],
        ["--state", "accepted"],
    ] {
        let got = list(&codex, &args).1;
        assert_eq!(got["more"]["withheld"], Value::Null, "{args:?}");
    }
    // 送れないものは、続きの位置にできない。ないものと見分けられない
    let refused = [&id(&all[4]), OP]
        .map(|own| codex.refused("proposal list", &["--after", own], None, "not_found"));
    assert_eq!(refused[0], refused[1]);
    let (_, got) = list(&own, &["--action", "retire"]);
    let mut found = got["data"]["items"][0].clone();
    assert!(found["updated_at"].take().is_string());
    let open = json!({"all": "allow", "except": {}});
    assert_eq!(
        found,
        json!({"ref": all[8], "action": "retire", "title": "対象の題", "summary": "廃止する", "state": "open",
               "rev": 1, "target": k, "updated_at": null, "ai": open})
    );
    // 会話の値を厳しくするものは、題を出さずに分ける
    let told = own.clone().set("KBP_AI", "@run/thread-K/ai.jsonl");
    write_ai_file(&told, &[json!({"ai": {"all": "allow"}})]);
    let (_, got) = list(&told, &[]);
    assert_eq!(got["data"]["restricted"][0]["ref"], json!(all[6]));
    for wrong in [
        ["--state", "used"],
        ["--action", "知らない"],
        ["--limit", "0"],
        ["--after", "x"],
    ] {
        own.refused("proposal list", &wrong, None, "invalid_input");
    }
}
