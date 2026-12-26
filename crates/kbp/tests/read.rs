//! 投入を開く操作と、逆引き、会話の値のファイル、`--dry-run`。資料は `source.rs`、知識は `knowledge.rs` で確かめる。
//!
//! 取り込み元の要る例（`resolve.commit`、`resolve.commit-codex`、`resolve.unavailable`、`links.commit`）は流さない。
//! 旧い参照の例は `archive.rs` で確かめる。
//!
//! 知識と変更案の要る例は `knowledge.rs` で流す。`resolve.ok` は、投入と、ほかの製品の分だけを残して流す。

mod common;

use std::collections::BTreeMap;
use std::fs;

use common::example::{ai_file, example, replaced, same_with_file, write_ai_file};
use common::world::{self, ADMIN, AGENT, AUTOMATION};
use common::{Caller, Place};
use kbp_rules::knowledge::Proof;
use kbp_rules::visibility::{Ai, Permit, Provider};
use serde_json::{Value, json};

const THREAD: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A";
const TURN: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=17";
const OP: &str = "01QAP8QZ00YYPN7BZNJT28ZW04";
/// 例の投入
const E1: &str = "kbp:entry/01QAP87FN0Q6P07CZBS9Y0ENJE";
const AI_FILE: (&str, &str) = ("KBP_AI", "@run/thread-K/ai.jsonl");

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    world::read_from_peer(&place, TURN, None);
    place
}

fn agent<'a>(place: &'a Place, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", reader)])
}

fn capture(own: &Caller, input: Value) -> String {
    let made = own.ok("capture", &[], Some(&input.to_string()));
    made["data"]["items"][0]["ref"].as_str().unwrap().into()
}

/// 例から、投入の要らないものを除く。`keep` は、残す参照の始まり
fn only(name: &str, keep: &[&str]) -> Value {
    let mut own = example(name);
    let kept = |own: &Value| {
        keep.iter()
            .any(|head| own.as_str().unwrap().starts_with(head))
    };
    own["argv"]
        .as_array_mut()
        .unwrap()
        .retain(|own| !own.as_str().unwrap().contains(":") || kept(own) || own == ADMIN);
    let data = &mut own["stdout"]["data"];
    if let Some(items) = data.get_mut("items").and_then(Value::as_array_mut) {
        items.retain(|own| kept(&own["ref"]));
    }
    own["stdout"]["more"]["withheld"] = json!(0);
    if let Some(lines) = own["ai_file"]["after"].as_array_mut() {
        lines.retain(|own| own["ref"].is_null() || kept(&own["ref"]));
    }
    own
}

#[test]
fn reading_matches_the_examples() {
    let place = place();
    let shown = example("show.entry");
    let body = shown["stdout"]["data"]["items"][0]["detail"]["body"].clone();
    let writer = agent(&place, "ai:claude").set("KBP_SOURCE", TURN);
    let entry = capture(
        &writer,
        json!({"body": body, "refs": [TURN], "basis": [TURN]}),
    );
    let entry = [(E1, &*entry)];
    let own = place.with(&[]);
    same_with_file(&own, &replaced(&shown, &entry));
    let missing = "kbp:knowledge/01QAP32P703NMFZYR0R9TQ9C5T";
    same_with_file(
        &own,
        &replaced(&only("resolve.ok", &["kbp:entry", "wmh:", missing]), &entry),
    );
}

/// 開けないものは、件ごとに分かる。1件の失敗で、全体は断らない
#[test]
fn each_reference_gets_its_own_answer() {
    let place = place();
    let own = agent(&place, "ai:claude");
    let entry = capture(&own, json!({"body": "気づき"}));
    let place_in = format!("{entry}#line=1");
    let expected = [
        (&*entry, "ok"),
        (&place_in, "ok"),
        (&entry, "ok"),
        ("kbp:entry/01QAP30VM0NM418HTA2QJPQM4A", "not_found"),
        (THREAD, "foreign"),
        ("wmh:new/1", "foreign"),
        ("git:1111aaaa@2222bbbb:a.md", "not_found"),
        ("git:名前@2222bbbb", "not_found"),
        ("wp:goal/g-1", "not_found"),
        ("x-0123456789abcdef", "not_found"),
        ("kbp:source/01QAP30VM0NM418HTA2QJPQM4A@1", "not_found"),
        ("new:kind/1", "not_found"),
        ("kbp:entry/x", "not_found"),
    ];
    let refs = expected.map(|(own, _)| own);
    for op in ["resolve", "show"] {
        let got = own.ok(op, &refs, None);
        let items = got["data"]["items"].as_array().unwrap().iter();
        let items: Vec<_> = items
            .map(|own| {
                (
                    own["ref"].as_str().unwrap(),
                    own["status"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(items, expected);
        for item in got["data"]["items"].as_array().unwrap() {
            // Gitの参照と、写しにない旧い参照には、訳がある
            let given = item["ref"].as_str().unwrap();
            let noted = ["git:", "wp:", "x-"]
                .iter()
                .any(|own| given.starts_with(own));
            assert_eq!(noted, item["note"].is_string());
            assert_eq!(
                item["status"] == "ok" && op == "show",
                item["detail"].is_object()
            );
        }
        own.ok(op, &["wp:a"; 50], None);
        own.refused(op, &["wp:a"; 51], None, "invalid_input");
        own.refused(op, &[], None, "invalid_input");
        let error = own.refused(op, &["wp:a", "目印"], None, "invalid_input");
        assert!(!error.to_string().contains("目印"));
    }
}

/// KBP-11。読める投入の中の、送れない投入を指す参照は伏せる。逆引きでは断る。呼ぶ側が渡した参照は、見出しなどの文字を
/// 除いて返す
#[test]
fn kbp_11_references_into_a_withheld_entry_are_left_out() {
    let place = place();
    let claude = agent(&place, "ai:claude");
    let codex = agent(&place, "ai:codex");
    let a = capture(
        &claude,
        json!({"body": "狭い", "ai": {"all": "allow", "except": {"codex": "deny"}}}),
    );
    let (head, unread) = (
        format!("{a}#sec=見出し"),
        "kbp:entry/01QAP30VM0NM418HTA2QJPQM4A#sec=知らない",
    );
    let refs = [
        &*head,
        &format!("{a}#line=3"),
        &format!("{a}/見出し"),
        &format!("{a}@2#sec=見出し"),
        unread,
    ];
    let writer = claude.clone().set("KBP_SOURCE", &head);
    let b = capture(&writer, json!({"body": "広い", "refs": refs}));
    let item = |own: &Caller| own.ok("show", &[&b], None)["data"]["items"][0].clone();
    // ない投入を指すものは、失われたものと見分けられないので、書いた相手にも、文字を除いて返す
    let shown = &item(&claude)["detail"];
    let unread = unread.replace("#sec=知らない", "");
    let known = json!([head, refs[1], refs[2], refs[3], unread]);
    assert_eq!((&shown["refs"], &shown["source"]), (&known, &json!(head)));
    let item = item(&codex);
    let shown = &item["detail"];
    assert_eq!(
        (&shown["refs"], &shown["source"], &item["hidden"]),
        (&json!([unread]), &Value::Null, &json!(["refs", "source"]))
    );

    // 逆引きは断る。見出しも、使われているかも、言い当てられない
    let linked = |own: &Caller, asked: &str| {
        let got = own.ok("links", &[asked], None);
        let rows = got["data"]["results"][0]["items"]
            .as_array()
            .unwrap()
            .clone();
        rows.iter()
            .map(|own| (own["to"].clone(), own["match"].clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(linked(&claude, &head), [(json!(head), json!("overlap"))]);
    assert_eq!(linked(&claude, &format!("{a}#sec=外れ")), []);
    for guess in ["見出し", "外れ"] {
        let asked = format!("{a}#sec={guess}");
        let error = codex.refused("links", &[&b, &asked], None, "withheld");
        assert_eq!(
            (&error["rule"], &error["refs"]),
            (&json!("KBP-11"), &json!([asked]))
        );
    }

    // 知らせの参照と、その送り直し
    let args = ["--body", "続き", "--basis", &head, "--op", OP];
    let first = codex.ok("capture", &args, None);
    assert_eq!(first["warnings"][0]["ref"], json!(a));
    assert_eq!(codex.ok("capture", &args, None), first);
    let got = claude.ok("capture", &args[..4], None);
    assert_eq!(got["warnings"][0]["ref"], json!(head));
}

fn lines(own: &Caller) -> Vec<(Value, Value)> {
    let all = ai_file(own).into_iter();
    all.skip(1)
        .map(|own| (own["ref"].clone(), own["ai"].clone()))
        .collect()
}

/// KBP-28、KBP-36。返したものの値だけを、返す前に書き足す。一覧で会話を厳しくするものは、分けて書かない
#[test]
fn kbp_36_lists_never_tighten_the_conversation() {
    let place = place();
    let plain = agent(&place, "ai:claude").set("KBP_SOURCE", TURN);
    let open = json!({"all": "allow", "except": {}});
    let codex = json!({"all": "allow", "except": {"codex": "deny"}});
    let one = capture(&plain, json!({"body": "広い"}));
    let two = capture(&plain, json!({"body": "狭い", "ai": codex}));
    let own = plain.clone().set(AI_FILE.0, AI_FILE.1);
    let start = |ai: &Value| write_ai_file(&own, &[json!({"ai": ai})]);
    let listed = |got: &Value| {
        let own = &got["data"]["results"][0];
        [&own["items"], &own["restricted"]].map(|own| {
            own.as_array()
                .unwrap()
                .iter()
                .map(|own| own["ref"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        })
    };
    let (both, none) = (vec![one.clone(), two.clone()], Vec::<String>::new());

    start(&open);
    assert_eq!(
        listed(&own.ok("links", &[TURN], None)),
        [vec![one.clone()], vec![two.clone()]]
    );
    assert_eq!(lines(&own), [(json!(one), open.clone())]);
    let codexs = agent(&place, "ai:codex").set(AI_FILE.0, AI_FILE.1);
    let got = codexs.ok("links", &[TURN], None);
    assert_eq!(
        (listed(&got), &got["more"]["withheld"]),
        ([vec![one.clone()], none.clone()], &json!(1))
    );
    start(&open);
    assert_eq!(
        listed(&own.ok("links", &[TURN, "--show-restricted"], None)),
        [both.clone(), none.clone()]
    );
    assert_eq!(
        lines(&own),
        [(json!(one), open.clone()), (json!(two), codex.clone())]
    );
    // もう同じ制限のある会話では、分けない
    start(&codex);
    assert_eq!(
        listed(&own.ok("links", &[TURN], None)),
        [both.clone(), none.clone()]
    );
    // 指定がなければ分けず、挙げるように知らせる
    let got = plain.ok("links", &[TURN], None);
    assert_eq!(
        (listed(&got), &got["warnings"][0]["ref"]),
        ([both.clone(), none.clone()], &json!(two))
    );
    assert_eq!(got["warnings"][0]["code"], "cite_source");

    // 書き足せなければ、制限のあるものは返さない
    let file = place.dir.join("run/thread-K/ai.jsonl");
    let failed = |ruin: &dyn Fn()| {
        start(&open);
        ruin();
        let before = fs::read(&file).ok();
        let got = own.ok("show", &[&one, &two], None);
        let state = [0, 1].map(|at| got["data"]["items"][at]["status"].clone());
        assert_eq!(state, [json!("ok"), json!("unavailable")]);
        assert_eq!(got["warnings"][0]["code"], "value_file_failed");
        assert!(!got.to_string().contains("狭い"));
        for args in [vec![TURN], vec![TURN, "--show-restricted"]] {
            let got = own.ok("links", &args, None);
            assert_eq!(listed(&got), [vec![one.clone()], vec![two.clone()]]);
            assert_eq!(got["warnings"][0]["code"], "value_file_failed");
        }
        assert_eq!(fs::read(&file).ok(), before);
    };
    let read_only = |on| {
        let mut own = fs::metadata(&file).unwrap().permissions();
        own.set_readonly(on);
        fs::set_permissions(&file, own).unwrap();
    };
    failed(&|| fs::write(&file, "{\"ai\":").unwrap());
    failed(&|| fs::remove_file(&file).unwrap());
    failed(&|| read_only(true));
    read_only(false);
    // 最後の行に改行がなくても、次の行とつながらない
    fs::write(&file, json!({"ai": open}).to_string()).unwrap();
    own.ok("show", &[&two], None);
    assert_eq!(lines(&own), [(json!(two), codex)]);
    // 人が読むときは、書かない
    let person = place.with(&[AI_FILE]);
    let before = fs::read(&file).unwrap();
    person.ok("show", &["--as", ADMIN, "--for", "human", &two], None);
    assert_eq!(fs::read(&file).unwrap(), before);
}

/// KBP-28。複数のプロセスが同じファイルに同時に足しても、行が欠けない
#[test]
fn kbp_28_lines_added_at_the_same_time_are_all_kept() {
    let place = place();
    let own = agent(&place, "ai:claude").set(AI_FILE.0, AI_FILE.1);
    write_ai_file(&own, &[json!({"ai": {"all": "allow"}})]);
    let entries: Vec<String> = (0..12)
        .map(|at| capture(&own, json!({"body": format!("気づき{at}")})))
        .collect();
    let refs: Vec<&str> = entries.iter().map(|own| &**own).collect();
    std::thread::scope(|scope| {
        for _ in 0..12 {
            scope.spawn(|| {
                for _ in 0..3 {
                    assert_eq!(own.ok("show", &refs, None)["warnings"], json!([]));
                }
            });
        }
    });
    let mut counts = BTreeMap::new();
    for (own, _) in lines(&own) {
        *counts.entry(own.as_str().unwrap().to_owned()).or_insert(0) += 1;
    }
    assert_eq!(counts, entries.into_iter().map(|own| (own, 36)).collect());
}

/// KBP-11。値の違う投入、資料、知識、変更案を多く作り、一部を採用し、読む相手と会話の値を変えて読む。送れないものの目印は、どこにも
/// 出ない。抜粋、補足、理由は、変更案の全体だけに出る
#[test]
fn kbp_11_nothing_of_a_withheld_entry_is_ever_shown() {
    let place = place();
    let mut seed = 20_301_u64;
    let mut roll = move |most: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize % most
    };
    let providers = ["claude", "codex", "agy"];
    let writer = agent(&place, "ai:claude");
    let (mut entries, mut sources, mut twice) = (Vec::new(), Vec::new(), 0);
    let mut adopted: Vec<(String, String, [bool; 4])> = Vec::new();
    // 知識の今の版と、その根拠の指す先に送れるか
    let mut known: Vec<(String, Vec<[bool; 4]>)> = Vec::new();
    // 変更案の版と、その目印と、送れるか。値は、本文の元、根拠、前の版から決まる
    let mut plans: Vec<(String, String, [bool; 4])> = Vec::new();
    let person = place.with(&[]);
    for at in 0..30 {
        // 三つと、後から増えたものに、それぞれ送れるか
        let allowed = [0; 4].map(|_| roll(3) > 0);
        let name = |own: bool| if own { "allow" } else { "deny" };
        let except: BTreeMap<_, _> = providers.into_iter().zip(allowed.map(name)).collect();
        let mark = format!("目印{at:02}");
        let mut input = json!({
            "body": format!("{mark}の題。{mark}の本文"), "ai": {"all": name(allowed[3]), "except": except},
            "refs": [format!("new:{mark}"), format!("git:1111aaaa@2222bbbb:{mark}.md")],
        });
        // ほかの投入を指す参照の、見出しとパスに、その投入の目印を入れる
        let other: Option<&(String, String, [bool; 4])> = entries.get(roll(at + 1));
        // 三つに一つは資料。その半分は、値の違う、次の版。前より緩くてもよいように、人が書く
        if at % 3 == 1 {
            input = json!({
                "class": "tool", "title": format!("{mark}の題"), "summary": format!("{mark}の要点"),
                "place": mark, "caution": mark, "toc": [{"heading": mark, "place": mark}],
                "files": [{"name": mark, "sha256": "a".repeat(64), "bytes": 1}], "ai": input["ai"],
            });
            let own = |own: &&String| own.starts_with("kbp:source");
            let last = sources.iter().rfind(own).filter(|_| at % 2 == 0);
            let mut args = vec!["--as", ADMIN, "--for", "human"];
            let op = last.map_or("source add", |_| "source version");
            args.extend(last.map(|own: &String| &**own));
            let made = place.with(&[]).ok(op, &args, Some(&input.to_string()));
            let made = made["data"]["items"][0]["ref"].as_str().unwrap().to_owned();
            sources.push(made.clone());
            entries.push((made, mark, allowed));
            continue;
        }
        // 三つに一つは知識。その半分は次の版で、元の版より緩くはならない。根拠は、ほかの対象を指す
        if at % 3 == 2 {
            let ai = providers.into_iter().zip(allowed.map(permit));
            let ai = ai.map(|(name, own)| (Provider::new(name).unwrap(), own));
            let own = world::write(&world::draft(&mark), Ai::new(permit(allowed[3]), ai), &[]);
            let last = known.last().filter(|_| at % 2 == 1);
            let before = last.map(|(own, _)| own.clone());
            let made = world::knows(&place, before.as_deref(), &own);
            let mut allowed = allowed;
            if let Some(before) = &before {
                let (.., was) = entries.iter().find(|own| own.0 == *before).unwrap();
                allowed = std::array::from_fn(|at| allowed[at] && was[at]);
            }
            let mut proofs = known
                .pop_if(|_| before.is_some())
                .map_or(vec![], |own| own.1);
            let near = entries.iter().rev().take(3);
            let to: Vec<String> = near
                .clone()
                .map(|(own, mark, _)| format!("{own}#sec={mark}"))
                .collect();
            let new = to
                .iter()
                .map(|to| (&**to, Proof::Case, "裏の抜粋", Some("裏の補足")));
            world::prove(&place, &made, &new.collect::<Vec<_>>());
            proofs.extend(near.map(|own| own.2));
            known.push((made.clone(), proofs));
            sources.push(made.clone());
            entries.push((made, mark, allowed));
            let (basis, _, own) = entries[roll(entries.len())].clone();
            let (proof, excerpt, other) = entries[roll(entries.len())].clone();
            let mut allowed = std::array::from_fn(|at| own[at] && other[at]);
            let mark = format!("案{at:02}");
            let input = json!({
                "action": "new", "kind": "知見", "title": format!("{mark}の題"), "about": mark,
                "summary": "裏の要点", "checked_scope": "裏の範囲", "body": "裏の本文", "reason": "裏の理由",
                "support": "仮説", "impact": "大", "basis": [format!("{basis}#sec={mark}")],
                "evidence": [{"ref": proof, "role": "由来", "depth": "未照合", "excerpt": excerpt}],
            });
            let last = plans.last().filter(|_| at % 4 != 0).cloned();
            let mut args = vec!["--as", ADMIN, "--for", "human"];
            let op = last.as_ref().map_or("proposal add", |_| "proposal revise");
            if let Some((own, _, was)) = &last {
                args.push(own);
                allowed = std::array::from_fn(|at| allowed[at] && was[at]);
            }
            let made = person.ok(op, &args, Some(&input.to_string()));
            let made = made["data"]["items"][0]["ref"].as_str().unwrap();
            plans.push((made.into(), mark, allowed));
            // 採用した知識。値は、案の元と根拠から決まり、中身は、送れる相手にだけ出る。案の一言は、どこにも出ない
            let mark = format!("採{at:02}");
            let [(basis, _, own), (proof, _, other)] =
                [(); 2].map(|()| entries[roll(entries.len())].clone());
            let input = json!({
                "action": "new", "kind": "知見", "title": format!("{mark}の題"), "summary": mark,
                "checked_scope": mark, "body": mark, "reason": "裏の理由", "support": "仮説", "impact": "通常",
                "basis": [basis], "evidence": [{"ref": proof, "role": "由来", "depth": "未照合", "note": "裏の補足"}],
            });
            let args = ["--as", ADMIN, "--for", "human"];
            let made = person.ok("proposal add", &args, Some(&input.to_string()));
            let made = made["data"]["items"][0]["ref"].as_str().unwrap();
            let args = [&[made, "--expect", "1", "--note", "裏の一言"], &args[..]].concat();
            let done = person.ok("proposal accept", &args, None);
            let made = done["data"]["items"][1]["ref"].as_str().unwrap();
            let allowed = std::array::from_fn(|at| own[at] && other[at]);
            adopted.push((made.into(), mark, allowed));
            continue;
        }
        let mut source = format!("{THREAD}#{mark}");
        if let Some((other, mark, _)) = other {
            let more = [format!("{other}#sec={mark}"), format!("{other}/{mark}.md")];
            input["refs"]
                .as_array_mut()
                .unwrap()
                .extend(more.map(Value::from));
            source = format!("{other}#sec={mark}の題");
        }
        if roll(2) == 0 {
            input["basis"] = json!([TURN]);
        }
        let entry = capture(&writer.clone().set("KBP_SOURCE", &source), input);
        entries.push((entry, mark, allowed));
    }
    // 版を省いた参照は、今の版を開く
    for (at, own) in sources.iter().enumerate() {
        let (whole, version) = own.split_once('@').unwrap();
        if !sources[at + 1..].iter().any(|next| next.starts_with(whole)) {
            let same = entries.iter().find(|(one, ..)| one == own).unwrap();
            let (_, mark, allowed) = same.clone();
            entries.push((whole.into(), mark, allowed));
            twice += usize::from(version != "1");
        }
    }
    assert!(twice > 2, "{twice}");
    let refs: Vec<&str> = entries.iter().map(|(own, ..)| &**own).collect();
    let conversations = [
        json!({"all": "allow"}),
        json!({"all": "allow", "except": {"codex": "deny"}}),
        json!({"all": "deny", "except": {"claude": "allow"}}),
    ];
    let (mut hidden, mut seen, mut near) = (0, 0, 0);
    for _ in 0..60 {
        let reader = ["ai:claude", "ai:codex", "ai:agy", "ai:new", "ai", "index"][roll(6)];
        let may = |allowed: &[bool; 4]| may(reader, allowed);
        let mut own = agent(&place, reader);
        if reader == "index" {
            own = own.set("KBP_ACTOR", AUTOMATION);
        }
        write_ai_file(&own, &[json!({"ai": conversations[roll(3)]})]);
        if roll(4) > 0 {
            own = own.set(AI_FILE.0, AI_FILE.1);
        }
        let op = [
            "show", "resolve", "links", "list", "check", "template", "plans", "entries",
        ][roll(8)];
        let mut args = vec![op];
        // 知識の今の版への改訂。送れなければ、対象と比べた答えを、何も返さない
        let target = &known[roll(known.len())].0;
        // 似た知識は、送れるものの題だけが出る。どの題とも、文字が重なる
        let input = json!({"action": "revise", "target": target, "basis": refs, "title": "目印の題",
                           "summary": "0123456789", "topics": ["目印02の対象"]});
        let input = input.to_string();
        match op {
            "check" => args = vec!["proposal", "check", "--input", "-"],
            "template" => args = vec!["proposal", "template", "--target", target],
            "plans" => args = vec!["proposal", "list", "--limit", "50"],
            "entries" => args = vec!["entry", "list", "--limit", "50"],
            "resolve" | "show" => {
                args.extend(&refs);
                args.extend(plans.iter().map(|own| &*own.0));
            }
            "list" => args = vec!["source", "list", "--limit", "50"],
            // 送れないものが一つでもあれば、全体を断る
            "links" => {
                args.extend([THREAD, TURN, "new:目印"]);
                let whole = roll(4) == 0;
                let asked = entries.iter().filter(|own| whole || may(&own.2));
                args.extend(asked.map(|own| &*own.0));
            }
            _ => args.extend(&refs),
        }
        let listed = !["show", "resolve"].contains(&op);
        if listed && op != "template" && roll(2) == 0 {
            args.push("--show-restricted");
        }
        if roll(2) == 0 {
            args.push("--json");
        }
        let out = own.run(&args, Some(input.as_bytes()));
        let (.., own) = entries.iter().find(|own| own.0 == *target).unwrap();
        let closed = entries
            .iter()
            .any(|own| args.contains(&&*own.0) && !may(&own.2));
        let refused = op == "template" && !may(own) || op == "links" && closed && reader != "index";
        assert_eq!(out.code, i32::from(refused), "{}", out.stderr);
        let told = out.stdout + &out.stderr;
        let open = op == "show" && plans.iter().any(|own| may(&own.2));
        assert_eq!(told.contains('裏'), open, "{told}");
        if op == "check" || op == "template" {
            assert_eq!(told.contains("送れないもの"), !may(own), "{reader} {told}");
            near += usize::from(op == "check" && told.contains("の題"));
        }
        for (_, mark, allowed) in &plans {
            let shown = ["resolve", "show"].contains(&op) && may(allowed);
            // 一覧と逆引きには、会話の値と合うときなどに、一部だけが出る
            if !["plans", "links"].contains(&op) || !may(allowed) {
                assert_eq!(told.contains(mark), shown, "{reader} {args:?} {told}");
            }
        }
        for (_, mark, allowed) in &adopted {
            assert!(may(allowed) || !told.contains(mark), "{reader} {told}");
        }
        for (entry, mark, allowed) in &entries {
            match may(allowed) {
                true if !listed => {
                    assert!(told.contains(mark), "{reader} {args:?} {entry}");
                    seen += 1;
                }
                true => {}
                false => {
                    assert!(!told.contains(mark), "{reader} {args:?} {told}");
                    hidden += 1;
                }
            }
        }
    }
    assert!(
        hidden > 300 && seen > 300 && near > 3,
        "{hidden} {seen} {near}"
    );
    // 根拠の件数にも、送れないものは入らない
    let known_refs: Vec<&str> = known.iter().map(|own| &*own.0).collect();
    let (mut all, mut told, mut both) = (0, 0, [0; 2]);
    for reader in ["ai:claude", "ai:codex", "ai:new", "ai"] {
        let refs: Vec<&str> = adopted.iter().map(|own| &*own.0).collect();
        let got = agent(&place, reader).ok("show", &refs, None).to_string();
        assert!(!got.contains('裏'), "{got}");
        for (_, mark, allowed) in &adopted {
            assert_eq!(got.contains(mark), may(reader, allowed), "{reader} {mark}");
            both[usize::from(may(reader, allowed))] += 1;
        }
        let got = agent(&place, reader).ok("show", &known_refs, None);
        for (item, (_, proofs)) in got["data"]["items"].as_array().unwrap().iter().zip(&known) {
            if item["status"] == "ok" {
                let count = proofs.iter().filter(|own| may(reader, own)).count();
                let shown = &item["detail"]["evidence_counts"]["case"];
                assert_eq!(shown.as_u64().unwrap_or(0), count as u64, "{reader} {item}");
                (all, told) = (all + proofs.len(), told + count);
            }
        }
    }
    assert!(told > 5 && all > told + 5, "{all} {told}");
    assert!(both.iter().all(|own| *own > 5), "{both:?}");
}

/// `allowed` は、claude、codex、agy、後から増えたものに、それぞれ送れるか
fn may(reader: &str, allowed: &[bool; 4]) -> bool {
    let at = |own: &str| {
        ["claude", "codex", "agy"]
            .iter()
            .position(|name| own.ends_with(name))
    };
    match reader {
        "ai" => allowed.iter().all(|own| *own),
        "index" => allowed.iter().any(|own| *own),
        own => allowed[at(own).unwrap_or(3)],
    }
}

fn permit(own: bool) -> Permit {
    if own { Permit::Allow } else { Permit::Deny }
}

/// DBと控えのフォルダの、すべてのファイルの中身。共有メモリと、空のWALは除く
fn files(place: &Place) -> BTreeMap<String, Vec<u8>> {
    let mut all = BTreeMap::new();
    let folder = place.db().parent().unwrap().to_owned();
    for folder in [folder.clone(), folder.join("backups")] {
        for own in fs::read_dir(folder).unwrap() {
            let path = own.unwrap().path();
            let name = path.to_string_lossy().into_owned();
            if path.is_dir() || name.ends_with("-shm") {
                continue;
            }
            let bytes = fs::read(&path).unwrap_or_default();
            if !(bytes.is_empty() && name.ends_with("-wal")) {
                all.insert(name, bytes);
            }
        }
    }
    all
}

/// 読む操作と `--dry-run` は、DB、控え、控えの後の記録、会話の値のファイルを、1バイトも変えない
#[test]
fn reading_and_trying_change_nothing() {
    let place = place();
    let own = agent(&place, "ai:claude").set(AI_FILE.0, AI_FILE.1);
    let entry = capture(&agent(&place, "ai:claude"), json!({"body": "気づき"}));
    let source = json!({"class": "tool", "title": "元", "summary": "用途", "place": "a"});
    let source = agent(&place, "ai:claude").ok("source add", &[], Some(&source.to_string()));
    let source = source["data"]["items"][0]["ref"]
        .as_str()
        .unwrap()
        .to_owned();
    write_ai_file(&own, &[json!({"ai": {"all": "allow"}})]);
    let before = (files(&place), ai_file(&own));

    let person = place.with(&[]);
    let to = place.path("elsewhere");
    fs::create_dir(&to).unwrap();
    let dry = |own: &Caller, op: &str, args: &[&str]| {
        own.ok(op, &[args, &["--op", OP, "--dry-run"]].concat(), None)
    };
    let key = format!("{}{}", "sk-ant-", "a1B2".repeat(6));
    let tried = dry(&own, "capture", &["--body", "試し", "--basis", &entry]);
    let error = own.refused("capture", &["--body", &key, "--dry-run"], None, "blocked");
    assert_eq!(error["rule"], "KBP-30");
    let tool = [
        "--class",
        "tool",
        "--title",
        "道具",
        "--summary",
        "用途",
        "--place",
        "a",
    ];
    let added = dry(&own, "source add", &tool);
    assert_eq!(added["data"]["items"][0]["version"], 1);
    let plan = json!({"action": "new", "kind": "知見", "title": "題", "summary": "要点", "reason": "理由",
                      "checked_scope": "範囲", "body": "本文", "support": "仮説", "impact": "通常"});
    fs::write(place.path("plan.json"), plan.to_string()).unwrap();
    let plan = ["--input", &place.path("plan.json")];
    let planned = dry(&own, "proposal add", &plan);
    assert_eq!(planned["data"]["items"][0]["state"], "open");
    own.ok("proposal check", &plan, None);
    let next = [&[&*source], &tool[..]].concat();
    let revised = dry(&own, "source version", &next);
    let made = dry(&person, "backup create", &["--as", ADMIN]);
    let copied = dry(&person, "backup create", &["--as", ADMIN, "--to", &to]);
    own.refused(
        "backup create",
        &["--to", &to, "--dry-run"],
        None,
        "needs_person",
    );
    person.refused(
        "backup create",
        &["--as", ADMIN, "--to", &place.path("none"), "--dry-run"],
        None,
        "invalid_input",
    );
    assert_eq!((files(&place), ai_file(&own)), before);
    assert_eq!(fs::read_dir(&to).unwrap().count(), 0);

    person.ok("resolve", &["--as", ADMIN, "--for", "human", &entry], None);
    own.ok("links", &[&entry], None);
    assert_eq!(files(&place), before.0);

    // 試した操作IDは、使ったことにならない。試したのと同じ形の返事になる
    let real = own.ok(
        "capture",
        &["--body", "試し", "--basis", &entry, "--op", OP],
        None,
    );
    let part = |own: &Value| {
        (
            own["data"]["items"][0]["ai"].clone(),
            own["data"]["items"][0]["state"].clone(),
        )
    };
    assert_eq!(part(&real), part(&tried));
    // 改訂は、試した版の番号も使わない
    let real_next = own.ok("source version", &next, None);
    assert_eq!(real_next["data"], revised["data"]);
    let again = dry(&own, "capture", &["--body", "試し", "--basis", &entry]);
    assert_eq!(again["data"], real["data"]);
    let backup = person.ok("backup create", &["--as", ADMIN], None);
    let keys = |own: &Value| {
        own["data"]["backup"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!((keys(&backup), keys(&backup)), (keys(&made), keys(&copied)));
    assert_eq!(made["data"]["backup"]["objects"], 2);
}
