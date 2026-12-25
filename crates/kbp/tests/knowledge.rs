//! 知識を開く操作と逆引きを、約束の例と、`docs/detail.md` の8章で確かめる。
//!
//! 公開の操作で知識を作る試験は `accept.rs` にあり、ここでは、多くは採用が呼ぶ部品を直に呼ぶ。例のうち、Gitの文書の
//! 行は、まだ作れないので除く。

mod common;

use std::collections::BTreeMap;
use std::fs;

use common::example::{ai_file, example, replaced, same_with_file, write_ai_file};
use common::world::{self, ADMIN, AGENT, OTHER, adopt, draft, knows, prove, supersede, write};
use common::{Caller, Place};
use kbp_rules::change::State;
use kbp_rules::knowledge::{Draft, Impact, Proof, Sort, Support, Work, cancel_evidence, set_state};
use kbp_rules::objects::Obj;
use kbp_rules::visibility::{Ai, Conversation, Permit, Provider};
use serde_json::{Value, json};

/// 例の知識、報告、文書
const K1: &str = "kbp:knowledge/01QAP6EQ80VG2FJF7161CT8TCR";
const K4: &str = "kbp:knowledge/01QAP5K8B07FB7RC9R9TR25VVN";
const K5: &str = "kbp:knowledge/01QAP6SPT0GGHTZ1X9J5EK0YYZ";
const K7: &str = "kbp:knowledge/01QAP63QP0RW8FGP0885WWP7PX";
const R2: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCVF";
const R4: &str = "wmh:report/01QAP71160XHZ012TZ9M2W8EJK";
const N1: &str = "wmh:doc/01QAP5DRJ0PYFMEZVD8D8HC5AV";
const N3: &str = "wmh:doc/01QAP54KK05PG9W7XCE7RJAZGE";
/// 例の投入と、その発端
const E1: &str = "kbp:entry/01QAP87FN0Q6P07CZBS9Y0ENJE";
const TURN: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=17";
const AI_FILE: (&str, &str) = ("KBP_AI", "@run/thread-K/ai.jsonl");

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    for own in [R2, R4, N1, TURN] {
        world::read_from_peer(&place, own, None);
    }
    world::read_from_peer(&place, N3, Some("codex"));
    place
}

fn agent<'a>(place: &'a Place, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", reader)])
}

fn open() -> Ai {
    deny(&[])
}

fn deny(names: &[&str]) -> Ai {
    let deny = |own: &&str| (Provider::new(own).unwrap(), Permit::Deny);
    Ai::new(Permit::Allow, names.iter().map(deny))
}

/// 例の `show` の返事から、同じ中身を作る
fn draft_of(item: &Value) -> Draft {
    let own = &item["detail"];
    let text = |own: &Value| own.as_str().unwrap().to_owned();
    let texts = |own: &Value| own.as_array().unwrap().iter().map(text).collect::<Vec<_>>();
    let works = texts(&own["works"]).into_iter();
    Draft {
        sort: Sort::from_name(own["kind"].as_str().unwrap()),
        title: text(&item["title"]),
        summary: text(&item["summary"]),
        applies_when: text(&own["applies_when"]),
        not_when: text(&own["not_when"]),
        env_note: text(&own["env_note"]),
        exceptions: texts(&own["exceptions"]),
        checked_scope: text(&own["checked_scope"]),
        body: text(&own["body"]),
        works: works.map(|own| Work::from_name(&own).unwrap()).collect(),
        topics: texts(&own["topics"]),
        cues: texts(&own["cues"]),
        support: Support::from_name(own["support"].as_str().unwrap()),
        impact: Impact::from_name(own["impact"].as_str().unwrap()),
    }
}

/// 例から、`drop` の入る参照の項目を除く
fn without(name: &str, drop: &[&str], withheld: u64) -> Value {
    let mut own = example(name);
    let dropped = |own: &Value| {
        let own = own.as_str().unwrap_or_default();
        drop.iter().any(|head| own.starts_with(head))
    };
    let keep = |own: &mut Value| {
        let all = own.as_array_mut().into_iter();
        all.for_each(|all| all.retain(|own| !dropped(own) && !dropped(&own["ref"])));
    };
    keep(&mut own["argv"]);
    keep(&mut own["ai_file"]["after"]);
    let data = &mut own["stdout"]["data"];
    if let Some(items) = data.get_mut("items") {
        keep(items);
    }
    for result in data
        .get_mut("results")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        keep(&mut result["items"]);
        keep(&mut result["restricted"]);
    }
    own["stdout"]["more"]["withheld"] = json!(withheld);
    own
}

/// 約束の例。知識は、例と同じ順に、作り、改訂し、根拠を結び、置き換える
#[test]
fn reading_matches_the_examples() {
    let place = place();
    let (shown, old) = (example("show.knowledge"), example("show.superseded"));
    let item = |own: &Value| draft_of(&own["stdout"]["data"]["items"][0]);
    let n1 = format!("{N1}@2");
    let n3 = format!("{N3}@1");
    let k4 = knows(&place, None, &write(&item(&old), open(), &[]));
    let k1 = knows(&place, None, &write(&item(&shown), open(), &[]));
    let k1 = knows(&place, Some(&k1), &write(&item(&shown), open(), &[R2, &n1]));
    let quotes = [
        "撮影日のある写真20枚と、ない写真5枚で確かめた。",
        "写真の中の記録を先に見る。なければ、日付なしとする。",
        "預かった写真でも、同じ場所に記録があった。",
    ];
    prove(&place, &k1, &[(R2, Proof::Origin, quotes[0], None)]);
    prove(&place, &k1, &[(&n1, Proof::Origin, quotes[1], None)]);
    let cases = [
        (R4, Proof::Case, "", None),
        (&*n3, Proof::Case, quotes[2], None),
    ];
    prove(&place, &k1, &cases);
    supersede(&place, &k1, &k4);
    let k5 = knows(&place, None, &write(&draft("預かった写真"), open(), &[&n3]));
    prove(&place, &k5, &[(&n3, Proof::Origin, "", None)]);

    let own = place.with(&[]);
    let ids =
        [(K1, &k1), (K4, &k4), (K5, &k5)].map(|(from, to)| (from, to.split('@').next().unwrap()));
    let same = |example: &Value, ids: &[(&str, &str)]| {
        same_with_file(&own, &replaced(example, ids));
    };
    same(&shown, &ids[..2]);
    same(&old, &ids[..2]);
    let others = ["kbp:proposal", "kbp:entry", "kbp:source", "git:"];
    let mut resolved = without("resolve.ok", &others[1..], 1);
    let plan = &resolved["stdout"]["data"]["items"][1];
    let input = json!({
        "action": "link", "target": k1, "about": plan["summary"], "reason": "足りないため",
        "evidence": [{"ref": R4, "role": "反例", "depth": "未照合"}],
    });
    let plan = plan["ref"].as_str().unwrap().replace("@1", "");
    let made = agent(&place, "ai:claude").ok("proposal add", &[], Some(&input.to_string()));
    let made = made["data"]["items"][0]["ref"].as_str().unwrap();
    let made = made.replace("@1", "");
    let missing = "kbp:knowledge/01QAP32P703NMFZYR0R9TQ9C5T";
    assert!(resolved.to_string().contains(missing));
    // 例では、どの版も、今の版と同じ題と要点を持つ
    same(&mut resolved, &[ids[0], ids[2], (&plan, &made)]);
    // R4 を根拠にした知識は、次の試験で比べる
    let mut linked = example("links.ok");
    let results = linked["stdout"]["data"]["results"].as_array_mut().unwrap();
    results.pop();
    linked["argv"]
        .as_array_mut()
        .unwrap()
        .retain(|own| own != R4);
    linked["ai_file"]["after"].as_array_mut().unwrap().pop();
    same(&linked, &ids[..1]);
    same(&example("links.other-version"), &ids[..1]);

    // 会話の値のファイルに書き足せない。読めるので、断らずに、制限のあるものだけを返さない
    let failed = example("show.value-file-failed");
    let detail = &failed["stdout"]["data"]["items"][0]["detail"];
    let input = json!({"body": detail["body"], "refs": [TURN], "basis": [TURN]});
    let writer = agent(&place, "ai:claude").set("KBP_SOURCE", TURN);
    let made = writer.ok("capture", &[], Some(&input.to_string()));
    let made = made["data"]["items"][0]["ref"].as_str().unwrap();
    let lines = |when: &str| failed["ai_file"][when].as_array().unwrap();
    write_ai_file(&own, lines("before"));
    let file = place.dir.join("run/thread-K/ai.jsonl");
    let read_only = |on| {
        let mut own = fs::metadata(&file).unwrap().permissions();
        own.set_readonly(on);
        fs::set_permissions(&file, own).unwrap();
    };
    read_only(true);
    common::example::same(&own, &replaced(&failed, &[(E1, made), ids[2]]));
    read_only(false);
    assert_eq!(&ai_file(&own), lines("after"));
}

/// `links` の約束の例のうち、会話で引くものと、`codex` の担当が引いたもの。投入、知識、変更案を、例のIDと同じ順に作る
#[test]
fn links_match_the_examples() {
    let place = place();
    let turn = |at: u32| format!("acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn={at}");
    for at in [9, 13, 17, 18] {
        world::read_from_peer(&place, &turn(at), None);
    }
    world::joined(&place, OTHER);
    let other = place.with(&[("KBP_ACTOR", OTHER), ("KBP_FOR", "ai:claude")]);
    let agent = |at: u32| agent(&place, "ai:claude").set("KBP_SOURCE", &turn(at));
    let n3 = format!("{N3}@1");
    let whole = example("links.thread");
    let mut ids: BTreeMap<String, String> = BTreeMap::new();
    let mut named = |title: &str, state: &str, made: &str| {
        let rows = whole["stdout"]["data"]["results"][0]["items"]
            .as_array()
            .unwrap();
        // 同じ題のものが、二つまである。状態で見分ける
        let same = |own: &&Value| own["title"] == title && own["state"] == state;
        let found = rows.iter().find(same).unwrap()["ref"].as_str().unwrap();
        let bare = |own: &str| own.split('@').next().unwrap().to_owned();
        ids.insert(bare(found), bare(made));
    };
    let title = "回転した写真で、日付が読めないことがある";
    let (body, t17) = (format!("{title}。"), turn(17));
    let args = ["--body", &body, "--refs", &t17, "--basis", &t17];
    let made = agent(17).ok("capture", &args, None);
    let made = made["data"]["items"][0]["ref"].as_str().unwrap();
    named(title, "unhandled", made);
    let own = |title: &str, basis: &[&str]| {
        let own = Draft {
            title: title.into(),
            impact: Some(Impact::Normal),
            ..draft("例")
        };
        knows(&place, None, &write(&own, open(), basis))
    };
    let k1 = own("前の題", &[]);
    prove(&place, &k1, &[(&n3, Proof::Case, "", None)]);
    let title = "撮影日のない写真が、一定の割合で混ざる";
    let k2 = own(title, &[&turn(13)]);
    let quote = (&*turn(13), Proof::Origin, "1000枚のうち34枚だった。", None);
    prove(&place, &k2, &[quote]);
    named(title, "current", &k2);
    let k5 = own("預かった写真", &[&n3]);
    prove(&place, &k5, &[(&n3, Proof::Origin, "", None)]);
    let title = "一覧の色分けは、三つまでにする";
    let k8 = own(title, &[&turn(9)]);
    let quote = (
        &*turn(9),
        Proof::Origin,
        "四色では、二つを取り違えた。",
        None,
    );
    prove(&place, &k8, &[quote]);
    adopt(&place, |_, _| {
        let id = Obj::parse(&k8).unwrap().id();
        Ok(set_state(id, State::Retired, None)?)
    });
    named(title, "retired", &k8);
    // `state` が確認待ちでなければ、別の担当が、差し戻すか採用する。例にあるものは、代わりに記録する
    let mut propose = |at: u32, title: &str, state: &str, more: Value| {
        let mut input = json!({
            "action": "new", "kind": "知見", "title": title, "summary": "要点", "reason": "理由", "about": "変更",
            "checked_scope": "範囲", "body": "本文", "support": "仮説", "impact": "通常",
        });
        input
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        let made = agent(at).ok(
            "proposal add",
            &["--show-restricted"],
            Some(&input.to_string()),
        );
        let made = made["data"]["items"][0]["ref"].as_str().unwrap();
        let mut args = vec![made, "--expect", "1"];
        let spoken = match title {
            "一覧の色分けは、三つまでにする" => Some(turn(10)),
            "撮影日は、写真の中の記録から読む" => Some(turn(15)),
            _ => None,
        };
        if let Some(turn) = &spoken {
            args.extend(["--decided-by", ADMIN, "--source", turn]);
        }
        match state {
            "returned" => {
                args.extend(["--reason", "足りない"]);
                other.ok("proposal return", &args, None);
            }
            "accepted" => drop(other.ok("proposal accept", &args, None)),
            _ => {}
        }
        named(title, state, made);
    };
    let proof = |to: &str, excerpt: &str| json!([{"ref": to, "role": "由来", "depth": "原文と照合", "excerpt": excerpt}]);
    let quote = proof(&turn(9), "四色では、二つを取り違えた。");
    let more = json!({"basis": [turn(9)], "evidence": quote});
    propose(9, "一覧の色分けは、三つまでにする", "returned", more);
    let title = "取り込みは、1枚ずつ保存する";
    let more = json!({"action": "revise", "target": own("取り込み", &[])});
    propose(11, title, "accepted", more);
    propose(
        14,
        "並べ替えの順は、画面ごとに覚える",
        "returned",
        json!({}),
    );
    let title = "撮影日は、写真の中の記録から読む";
    let more = json!({"title": title, "target": k1});
    world::propose(&other, "revise", "別の", more);
    propose(
        14,
        title,
        "accepted",
        json!({"action": "revise", "target": k1}),
    );
    let k1 = k1.replace("@1", "@2");
    let quote = proof(&turn(17), "回転した3枚で、日付の場所が違った。");
    let more = json!({"action": "revise", "target": k1, "basis": [turn(17)], "evidence": quote});
    propose(17, title, "open", more);
    let more = json!({"basis": [k1, n3], "evidence": proof(&n3, "")});
    propose(17, "預かった写真は、撮影日のあるものから試す", "open", more);
    let title = "撮影日の読み方を変えたら、並べ替えも確かめる";
    propose(18, title, "open", json!({"basis": [k5]}));
    ids.extend(
        [(K1, &k1), (K5, &k5)]
            .map(|(from, to)| (from.into(), to.split('@').next().unwrap().into())),
    );

    let caller = place.with(&[]);
    for own in [whole, example("links.range"), example("links.restricted")] {
        let text = own.to_string();
        let ids = ids.iter().filter(|(from, _)| text.contains(&**from));
        let ids: Vec<_> = ids.map(|(from, to)| (&**from, &**to)).collect();
        match own["ai_file"].is_null() {
            true => drop(common::example::same(&caller, &replaced(&own, &ids))),
            false => drop(same_with_file(&caller, &replaced(&own, &ids))),
        }
    }

    // `links.codex` は、送れない文書を渡しても件数を返すので、流さない。今は断る。次の束の `links.withheld` と、書き直した
    // `links.codex` の場面を確かめる
    let codex = place.with(&[("KBP_ACTOR", OTHER), ("KBP_FOR", "ai:codex"), AI_FILE]);
    let line = json!({"ai": {"all": "allow", "except": {}}});
    write_ai_file(&codex, std::slice::from_ref(&line));
    let mut error = codex.refused("links", &[&n3], None, "withheld");
    error["message"].take();
    let wanted = json!({"code": "withheld", "message": null, "rule": "KBP-11", "refs": [n3],
                        "missing": [], "next": []});
    assert_eq!((error, ai_file(&codex)), (wanted, vec![line]));
    let got = codex.ok("links", &[&k1], None);
    let rows = got["data"]["results"][0]["items"].as_array().unwrap();
    let row = |own: &Value| json!([own["state"], own["to"], own["other_version"]]);
    let old = k1.replace("@2", "@1");
    assert_eq!(row(&rows[0]), json!(["open", k1, false]));
    assert_eq!(row(&rows[1]), json!(["open", old, true]));
    assert_eq!(row(&rows[2]), json!(["accepted", old, true]));
    let told = ai_file(&codex);
    let told = told[1..].iter().zip(rows);
    assert!(told.clone().all(|(told, own)| told["ref"] == own["ref"]) && told.len() == 3);
    assert_eq!((rows.len(), &got["more"]["withheld"]), (3, &json!(1)));
}

/// 根拠と本文の元は、変更案の今の版だけ、発端は全部の版から返す。状態は、どの行でも今のもの。対象も本文の元になる
#[test]
fn links_return_every_origin_of_a_proposal() {
    let place = place();
    let k = knows(&place, None, &write(&draft("対象"), open(), &[]));
    let thread = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A";
    let own =
        |at: u32| agent(&place, "ai:claude").set("KBP_SOURCE", &format!("{thread}#turn={at}"));
    let input = |to: &str| {
        json!({"action": "link", "target": k, "about": "a", "reason": "b",
               "evidence": [{"ref": to, "role": "case", "depth": "summary", "excerpt": "抜粋"}]})
        .to_string()
    };
    let made = own(1).ok("proposal add", &[], Some(&input(R2)));
    let one = made["data"]["items"][0]["ref"].as_str().unwrap();
    own(2).ok("proposal revise", &[one], Some(&input(R4)));
    let two = one.replace("@1", "@2");
    own(3).ok("proposal withdraw", &[&two], None);
    let row = |own: &str, role: &str, size| (own.to_owned(), role.to_owned(), size);
    let plain = agent(&place, "ai:claude");
    assert_eq!(linked(&plain, &[R2]).0, []);
    assert_eq!(linked(&plain, &[R4]).0, [row(&two, "case", 6)]);
    assert_eq!(linked(&plain, &[&k]).0, [row(&two, "basis", 0)]);
    let both = [row(one, "source", 0), row(&two, "source", 0)];
    assert_eq!(linked(&plain, &[thread]).0, both);
    let got = plain.ok("links", &[thread], None);
    for own in got["data"]["results"][0]["items"].as_array().unwrap() {
        assert_eq!(
            (&own["state"], &own["impact"]),
            (&json!("withdrawn"), &Value::Null)
        );
    }
}

/// 控えから戻して失われた版は、番号だけが残る（KBP-33）。戻した後の改訂は、その続きになる
#[test]
fn kbp_33_a_lost_version_of_knowledge_matches_the_example() {
    let place = place();
    let person = place.with(&[]);
    let example = example("resolve.lost-version");
    let item = &example["stdout"]["data"]["items"][1];
    let text = |own: &Value| own.as_str().unwrap().to_owned();
    let own = Draft {
        title: text(&item["title"]),
        summary: text(&item["summary"]),
        impact: Some(Impact::Normal),
        ..draft("取り込み")
    };
    let own = write(&own, open(), &[R4]);
    let mut last = knows(&place, None, &own);
    for _ in 2..=3 {
        last = knows(&place, Some(&last), &own);
    }
    let quote = "1000枚の取り込み中に一覧を3回開き、どれも2秒以内だった。";
    prove(&place, &last, &[(R4, Proof::Origin, quote, None)]);
    prove(&place, &last, &[(R2, Proof::Case, "", None)]);
    let whole = last.replace("@3", "");
    let ids = [(K7, &*whole)];
    let mut linked = without("links.ok", &["kbp:proposal"], 0);
    let results = linked["stdout"]["data"]["results"].as_array_mut().unwrap();
    results.remove(0);
    linked["argv"]
        .as_array_mut()
        .unwrap()
        .retain(|own| own != R2);
    linked["ai_file"]["after"].as_array_mut().unwrap().remove(1);
    same_with_file(&person, &replaced(&linked, &ids));

    let made = person.ok("backup create", &["--as", ADMIN], None);
    let backup = made["data"]["backup"]["id"].as_str().unwrap().to_owned();
    knows(&place, Some(&last), &own);
    let args = ["--as", ADMIN, "--for", "human", "--backup", &backup];
    let done = person.ok("backup restore", &args, None);
    assert_eq!(done["data"]["numbers"], "carried");
    same_with_file(&person, &replaced(&example, &ids));
    let next = knows(&place, Some(&last), &own);
    assert_eq!(next, format!("{whole}@5"));
    let got = agent(&place, "ai").ok("resolve", &[&whole], None);
    assert_eq!(got["data"]["items"][0]["rev"], 7);
}

fn linked(own: &Caller, args: &[&str]) -> (Vec<(String, String, u64)>, Value) {
    let got = own.ok("links", args, None);
    let text = |own: &Value| own.as_str().unwrap().to_owned();
    let rows = got["data"]["results"][0]["items"]
        .as_array()
        .unwrap()
        .iter();
    let row = |own: &Value| {
        (
            text(&own["ref"]),
            text(&own["role"]),
            own["excerpt_bytes"].as_u64().unwrap(),
        )
    };
    (rows.map(row).collect(), got["more"]["withheld"].clone())
}

/// 逆引きは、今の版と、取り消していない根拠だけを返す。知識を元にした投入も通り、値が伝わる
#[test]
fn links_follow_the_current_version() {
    let place = place();
    let own = agent(&place, "ai:claude");
    // 影響が「大」なら、伏せたことを尋ねる変更案も返る
    let normal = |mark: &str| Draft {
        impact: Some(Impact::Normal),
        ..draft(mark)
    };
    let one = knows(&place, None, &write(&normal("一"), open(), &[R2]));
    let two = knows(
        &place,
        Some(&one),
        &write(&normal("二"), deny(&["codex"]), &[R4]),
    );
    assert_eq!(linked(&own, &[R2]).0, []);
    assert_eq!(linked(&own, &[R4]).0, [(two.clone(), "basis".into(), 0)]);
    prove(&place, &one, &[(R2, Proof::Applied, "抜粋", Some("補足"))]);
    assert_eq!(linked(&own, &[R2]).0, [(two.clone(), "applied".into(), 6)]);
    adopt(&place, |now, asked| {
        let now = now.knowledge(Obj::parse(&two).unwrap().id())?.unwrap();
        let talk = Some(Conversation::NoFile);
        let mut next = 1_u128 << 100;
        let mut ids = || {
            next += 1;
            kbp_rules::ids::Ulid::from_bits(next)
        };
        Ok(cancel_evidence(
            &mut ids,
            asked,
            &now,
            now.evidence[0].0,
            "誤り",
            talk,
        )?)
    });
    assert_eq!(linked(&own, &[R2]).0, []);

    let entry = own.ok("capture", &["--body", "気づき", "--basis", &two], None);
    let entry = &entry["data"]["items"][0];
    assert_eq!(entry["ai"]["except"], json!({"codex": "deny"}));
    let whole = two.replace("@2", "");
    let row = (
        entry["ref"].as_str().unwrap().to_owned(),
        "basis".to_owned(),
        0,
    );
    assert_eq!(linked(&own, &[&whole]).0, [row]);
    // 元が厳しくなれば、投入の更新番号と、最後に変わった日時も進む
    world::read_from_peer(&place, R4, Some("agy"));
    let got = own.ok("show", &[&linked(&own, &[&whole]).0[0].0], None);
    let item = &got["data"]["items"][0];
    assert_eq!(
        (&item["rev"], &item["ai"]["except"]["agy"]),
        (&json!(2), &json!("deny"))
    );
    assert!(item["updated_at"].as_str() > item["detail"]["created_at"].as_str());
    // 版を省けば、今の版の値で決まる
    let codex = agent(&place, "ai:codex");
    let got = codex.ok("show", &[&one, &two, &whole], None);
    let state = [0, 1, 2].map(|at| got["data"]["items"][at]["status"].clone());
    assert_eq!(state, ["ok", "withheld", "withheld"]);
    assert!(!got.to_string().contains('二'));
}

/// KBP-11。指す先を送れない根拠は、`show` の件数に入れず、`links` で、その指す先を引けば断る。抜粋だけを送れない
/// ときは、大きさを返さない。`--show-restricted` では、根拠の値も、会話の値のファイルに書く
#[test]
fn kbp_11_evidence_that_cannot_be_sent_is_not_counted() {
    let place = place();
    let k = knows(&place, None, &write(&draft("公開"), open(), &[]));
    let n3 = format!("{N3}@1");
    let hidden = [
        (&*n3, Proof::Case, "目印の抜粋", Some("目印の補足")),
        (R2, Proof::Case, "広い", None),
    ];
    prove(&place, &k, &hidden);
    prove(&place, &k, &[(&n3, Proof::Counter, "", None)]);
    let counts = |reader: &str| {
        let own = agent(&place, reader);
        let got = own.ok("show", &[&k], None);
        got["data"]["items"][0]["detail"]["evidence_counts"].clone()
    };
    assert_eq!(counts("ai:claude"), json!({"case": 2, "counter": 1}));
    for reader in ["ai:codex", "ai"] {
        assert_eq!(counts(reader), json!({"case": 1}), "{reader}");
        agent(&place, reader).refused("links", &[&k, &n3], None, "withheld");
    }
    let own = agent(&place, "ai:claude").set(AI_FILE.0, AI_FILE.1);
    let start = || write_ai_file(&own, &[json!({"ai": {"all": "allow"}})]);
    start();
    assert_eq!(linked(&own, &[&n3]).0, []);
    assert_eq!(ai_file(&own).len(), 1);
    prove(&place, &k, &[(&format!("{N3}@2"), Proof::Origin, "", None)]);
    let all = linked(&own, &[N3, &k, "--show-restricted"]).0;
    assert_eq!(all.len(), 3);
    let told: BTreeMap<String, Value> = ai_file(&own)[1..]
        .iter()
        .map(|own| (own["ai"].to_string(), own["ref"].clone()))
        .collect();
    assert_eq!(told.len(), 1);
    assert!(told.keys().all(|own| own.contains("codex")));

    // 指す先が可に戻っても、抜粋は不可のまま。行は返し、大きさは返さない
    world::read_from_peer(&place, N3, None);
    let rows = linked(&agent(&place, "ai:codex"), &[&n3, "--same-version"]).0;
    let row = |role: &str| (k.clone(), role.to_owned(), 0);
    assert_eq!(rows, [row("case"), row("counter")]);
    let rows = linked(&agent(&place, "ai:claude"), &[&n3]).0;
    assert_eq!(rows[0].2, "目印の抜粋".len() as u64);
}

/// KBP-11。結んでいる側か、根拠の指す先を送れない行は、箇所やパスを変えて引いても、件数が変わらない
#[test]
fn kbp_11_the_count_does_not_reveal_a_heading() {
    let place = place();
    let head = |own: &str| format!("{own}#sec=目印");
    let (r2, n3) = (head(R2), head(&format!("{N3}@1")));
    knows(
        &place,
        None,
        &write(&draft("狭い"), deny(&["codex"]), &[&r2]),
    );
    let k = knows(&place, None, &write(&draft("広い"), open(), &[]));
    prove(&place, &k, &[(&n3, Proof::Case, "", None)]);
    let claude = agent(&place, "ai:claude");
    let git = "git:1111aaaa@2222bbbb";
    let old = "wp:goal/g-1";
    for source in [
        &format!("{git}:目印.md#sec=目印"),
        &head(old),
        &format!("{git}:目印.md"),
    ] {
        let own = claude.clone().set("KBP_SOURCE", source);
        let args = ["--body", "狭い", "--ai", "allow,codex=deny", "--basis", &r2];
        own.ok("capture", &args, None);
    }
    // 変更案は、前の版の発端も数える
    let own = claude.clone().set("KBP_SOURCE", &head(old));
    let input = json!({
        "action": "link", "target": k, "about": "目印", "reason": "目印",
        "evidence": [{"ref": n3, "role": "origin", "depth": "summary"},
                     {"ref": r2, "role": "case", "depth": "summary"}],
    });
    let input = input.to_string();
    let made = own.ok("proposal add", &[], Some(&input));
    let made = made["data"]["items"][0]["ref"].as_str().unwrap();
    own.ok("proposal revise", &[made], Some(&input));
    let codex = agent(&place, "ai:codex");
    let same = |all: &[String], expected: u64| {
        for asked in all {
            let args = [&**asked];
            assert_eq!(linked(&codex, &args), (vec![], json!(expected)), "{asked}");
        }
    };
    let places =
        |own: &str| ["", "#sec=目印", "#sec=外れ", "#line=3"].map(|at| format!("{own}{at}"));
    same(&places(R2), 5);
    // 送れない対象を渡せば、件数も返さずに断る
    for asked in places(&format!("{N3}@1")) {
        let mut error = codex.refused("links", &[&asked], None, "withheld");
        assert_eq!(error["refs"].take(), json!([asked]));
    }
    same(&places(&format!("{git}:目印.md")), 2);
    same(&places(&format!("{git}:外れ.md")), 2);
    same(&places(git), 2);
    same(&places(old), 3);
    same(&places("wp:goal/g-2"), 0);
    // 送れる相手には、箇所で絞ったものだけを返す
    assert_eq!(linked(&claude, &[&head(R2)]).0.len(), 5);
    assert_eq!(linked(&claude, &[&format!("{R2}#sec=外れ")]).0, []);
}

/// KBP-8。会話の値のファイルがなくても、知らせに従って挙げれば、根拠の不可を引き継げる
#[test]
fn kbp_8_following_the_notice_inherits_the_denial() {
    let place = place();
    let n3 = format!("{N3}@1#sec=見出し");
    let own = agent(&place, "ai:claude");
    let k = knows(&place, None, &write(&draft("広い"), open(), &[]));
    prove(
        &place,
        &k,
        &[(&n3, Proof::Case, "", None), (&n3, Proof::Origin, "", None)],
    );
    let cited = |asked: &str| -> Vec<String> {
        let got = own.ok("links", &[asked], None);
        let all = got["warnings"].as_array().unwrap().iter();
        let all = all.inspect(|own| assert_eq!(own["code"], "cite_source"));
        all.map(|own| own["ref"].as_str().unwrap().to_owned())
            .collect()
    };
    let told = cited(N3);
    assert_eq!(told, [k.clone(), n3.clone()]);
    let mut args = vec!["--body", "続き"];
    told.iter().for_each(|own| args.extend(["--basis", own]));
    let made = own.ok("capture", &args, None);
    assert_eq!(
        made["data"]["items"][0]["ai"]["except"],
        json!({"codex": "deny"})
    );
    // 知識の版と同じだけ厳しければ、知識だけでよい
    let k = knows(&place, None, &write(&draft("狭い"), deny(&["codex"]), &[]));
    prove(&place, &k, &[(&format!("{N3}@2"), Proof::Case, "", None)]);
    assert_eq!(cited(&format!("{N3}@2#sec=ほか")), [k]);
}
