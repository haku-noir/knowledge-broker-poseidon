//! 変更案の全体を、実際のコマンドで開く。採否の返事との漏れの比べは `accept.rs`、値の違うものを多く作る試験は `read.rs`、
//! 行ごとの差の細かい所は `src/diff.rs` にある。
//!
//! `proposal-show.withdrawn` は `review.rs`、`proposal-show.commit-evidence` は `documents.rs` で流す。

mod common;

use common::example::{ai_file, example, replaced, same_with_file, write_ai_file};
use common::world::{
    self, ADMIN, AGENT, OTHER, deny_codex, draft, knows, plan, propose, prove, version, write,
};
use common::{Caller, Place};
use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::{Draft, Impact, Proof, Relation, relate};
use kbp_rules::objects::Obj;
use kbp_rules::visibility::{Ai, Permit};
use regex::Regex;
use serde_json::{Value, json};

const REPORT: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCVF";
const TURN: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=17";
const REASON: &str = "acz:thread/01QAP30VM0P3WHJWZ8S2GTZJ0Y#turn=18";
const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];
const AI_FILE: (&str, &str) = ("KBP_AI", "@run/thread-K/ai.jsonl");

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    for own in [REPORT, TURN] {
        world::read_from_peer(&place, own, None);
    }
    place
}

fn agent<'a>(place: &'a Place, who: &str, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", who), ("KBP_FOR", reader)])
}

fn known(place: &Place, mark: &str) -> String {
    version(place, None, mark, Impact::Normal)
}

fn id(own: &str) -> String {
    own.split(['/', '@']).nth(1).unwrap().into()
}

/// 変更案の全体
fn opened(own: &Caller, plan: &str) -> Value {
    own.ok("proposal show", &[plan], None)["data"].take()
}

/// [`opened`] と同じ。`show` でも同じものが返ることを確かめる
fn whole(own: &Caller, plan: &str) -> Value {
    let data = opened(own, plan);
    let item = own.ok("show", &[plan], None)["data"]["items"][0].clone();
    assert_eq!(
        (&item["ref"], &item["status"]),
        (&json!(plan), &json!("ok"))
    );
    assert_eq!(item["detail"], data, "{plan}");
    data
}

/// 変わる項目の名前と、前と後
fn changes(own: &Value) -> Vec<(&str, &Value, &Value)> {
    let all = own["changes"].as_array().unwrap().iter();
    all.map(|own| {
        (
            own["field"].as_str().unwrap(),
            &own["before"],
            &own["after"],
        )
    })
    .collect()
}

/// 約束の例。似た知識が例と同じになるように、例に出てくる順に作る
#[test]
fn proposals_match_the_examples() {
    let place = place();
    let [author, other] = [AGENT, OTHER].map(|who| agent(&place, who, "ai:claude"));
    let person = place.with(&[]);
    let run = |name: &str, ids: &[(&str, &str)]| {
        let mut own = example(name);
        // 人が読む例には、会話の値のファイルがない
        if own["ai_file"].is_null() {
            own["ai_file"] = json!({"before": [], "after": []});
        }
        // 例には、似た知識の行がない。題を返すので、書く（KBP-28）
        let near = own["stdout"]["data"]["similar"].as_array().unwrap().iter();
        let line = |own: &Value| json!({"ref": own["ref"], "ai": {"all": "allow", "except": {}}});
        let lines: Vec<Value> = near.map(line).collect();
        own["ai_file"]["after"]
            .as_array_mut()
            .unwrap()
            .extend(lines);
        same_with_file(&person, &replaced(&own, ids))
    };
    let knowledge = |last: Option<&str>, title: &str, summary: &str, exceptions: &[&str]| {
        let own = Draft {
            title: title.into(),
            summary: summary.into(),
            exceptions: exceptions.iter().map(ToString::to_string).collect(),
            ..draft("例")
        };
        knows(&place, last, &write(&own, Ai::new(Permit::Allow, []), &[]))
    };

    // 差し戻しの理由だけを、codex に送れない
    let title = "並べ替えの順は、画面ごとに覚える";
    let more = json!({"title": title, "about": "選んだ順を、画面ごとに残す", "reason": "利用者が選び直す手間を減らすため"});
    let p3 = propose(&author, "new", "例", more);
    let judge = other
        .clone()
        .set("KBP_SOURCE", REASON)
        .set(AI_FILE.0, AI_FILE.1);
    write_ai_file(
        &judge,
        &[json!({"ai": {"all": "allow", "except": {"codex": "deny"}}})],
    );
    let args = [
        &*p3,
        "--expect",
        "1",
        "--reason",
        "一つの画面でしか確かめていない",
    ];
    judge.ok("proposal return", &args, None);
    let mut hidden = example("proposal-show.hidden-reason");
    // 例では、差し戻しのほかにも一度変わっている
    hidden["stdout"]["data"]["rev"] = json!(2);
    let ids = [("01QAP81ZW0ZBM15RXY8XKAWRXX", &*id(&p3))];
    same_with_file(&person, &replaced(&hidden, &ids));

    const K1: &str = "01QAP6EQ80VG2FJF7161CT8TCR";
    let title = "撮影日は、写真の中の記録から読む";
    let exception = "撮影日の記録がないとき：日付なしとして残す";
    let summary = "写真の中の記録を先に見る";
    let k1 = knowledge(None, title, summary, &[exception]);
    let base = json!({"target": k1, "title": title, "exceptions": [exception], "impact": "大"});
    let with = |more: Value| {
        let mut own = base.clone();
        own.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        own
    };
    let more = json!({"summary": "写真の中の記録を読む", "about": "要点を短くする", "reason": "一覧で読みやすくするため"});
    let stale = propose(&other, "revise", "例", with(more));
    let k1 = knowledge(Some(&k1), title, summary, &[exception]);
    let ids = [
        ("01QAP711608Q4501D3AJ2JVEKR", &*id(&stale)),
        (K1, &*id(&k1)),
    ];
    run("proposal-show.stale", &ids);

    let k2 = knowledge(
        None,
        "撮影日のない写真が、一定の割合で混ざる",
        "1000枚のうち34枚",
        &[],
    );
    let more = json!({
        "target": k1, "summary": summary, "about": "回転した写真の扱いを、例外に足す", "basis": [TURN],
        "exceptions": [exception, "回転した写真：回転する前の記録を読む"],
        "reason": "回転した写真で、日付の記録の場所が違うことがあったため",
        "evidence": [{"ref": TURN, "role": "由来", "depth": "原文と照合", "excerpt": "回転した3枚で、日付の場所が違った。"}],
    });
    let p1 = propose(&author, "revise", "例", with(more));
    let ids = [
        ("01QAP8B4V0PA7TBGHJ8K8T0XH7", &*id(&p1)),
        (K1, &*id(&k1)),
        ("01QAP6P1M0F3AADN9MSQ0EH7WR", &*id(&k2)),
    ];
    run("proposal-show.agent", &ids);

    let k3 = knowledge(
        None,
        "元の写真ファイルを書き換えない",
        "写すだけにする",
        &[],
    );
    let more = json!({
        "target": k3, "about": "写真ファイルの扱いを変えたので、廃止する",
        "reason": "書き込みを止める仕組みを入れたので、知識として持つ必要がなくなったため",
    });
    let retire = plan("retire", "", more).to_string();
    let p2 = world::add(&other, &[], &serde_json::from_str(&retire).unwrap());
    other.ok("proposal revise", &[&p2], Some(&retire));
    let ids = [
        ("01QAP8CZE0CQCG8T4KDM7D87J7", &*id(&p2)),
        ("01QAP5WDA0RTFV0V8ZCQZMGR7F", &*id(&k3)),
    ];
    run("proposal-show.person", &ids);
}

/// 種類ごとの前と後。採用、差し戻し、却下、取り下げの後にも、前の版にも、同じ中身が出て、だれが、いつ、なぜ決めたかが分かる
#[test]
fn a_proposal_stays_readable_after_it_is_decided() {
    let place = place();
    let author = agent(&place, AGENT, "ai:claude").set("KBP_SOURCE", TURN);
    let other = agent(&place, OTHER, "ai:claude").set("KBP_SOURCE", REASON);
    let [k, near, old] = ["元", "隣", "前"].map(|mark| known(&place, mark));
    let entry = author.ok("capture", &["--body", "隣の気づき"], None);
    let entry = entry["data"]["items"][0]["ref"].as_str().unwrap();
    prove(&place, &k, &[(REPORT, Proof::Case, "", None)]);
    let near_next = version(&place, Some(&near), "隣の次", Impact::Normal);
    let mut held = (String::new(), String::new());
    world::adopt(&place, |now, _| {
        let own = Obj::parse(&k).unwrap();
        held.0 = now.knowledge(own.id())?.unwrap().evidence[0].0.to_string();
        let mut ids = || Ulid::from_bits(9);
        held.1 = Ulid::from_bits(9).to_string();
        Ok(relate(
            &mut ids,
            own,
            None,
            &[(Relation::Conflict, Obj::parse(&near).unwrap())],
        )?)
    });
    let proof = |to: &str| json!({"ref": to, "role": "裏付け", "depth": "要約だけ", "excerpt": "隣", "note": "補足"});

    // 新規：項目の全部。根拠は、今も同じかが分かる
    let more = json!({
        "replaces": [old], "basis": [REPORT], "body": "一\n二", "show": ["新しいの対象"], "hide": ["出ない"],
        "evidence": [proof(REPORT), proof(entry), proof(&near), proof(&near_next)],
    });
    let new = propose(&author, "new", "新しい", more);
    let first = whole(&other, &new);
    let all = changes(&first);
    let names: Vec<&str> = all.iter().map(|own| own.0).collect();
    let expected = "kind title summary support impact env_note works topics cues basis applies_when \
                    not_when exceptions checked_scope body";
    assert_eq!(names.join(" "), expected);
    assert!(all.iter().all(|own| own.1.is_null()));
    assert_eq!((all[9].2, all[14].2), (&json!([REPORT]), &json!("一\n二")));
    assert_eq!(
        first["examples"],
        json!({"show": ["新しいの対象"], "hide": ["出ない"]})
    );
    assert_eq!(
        (&first["replaces"], &first["target"]),
        (&json!([old]), &Value::Null)
    );
    let refs = first["basis"]
        .as_array()
        .unwrap()
        .iter()
        .map(|own| own["ref"].clone());
    assert_eq!(refs.collect::<Vec<_>>(), [json!(REPORT), json!(old)]);
    let now = first["evidence"].as_array().unwrap().iter();
    let now: Vec<_> = now
        .map(|own| (own["now"].as_str().unwrap(), &own["excerpt"], &own["note"]))
        .collect();
    let (excerpt, note) = (json!("隣"), json!("補足"));
    let row = |now| (now, &excerpt, &note);
    assert_eq!(now, ["unknown", "same", "changed", "same"].map(row));
    let codes = first["checks"].as_array().unwrap().iter();
    let codes: Vec<_> = codes
        .map(|own| (own["code"].as_str().unwrap(), &own["ok"]))
        .collect();
    let passed =
        ["fields", "refs", "base", "cycle", "secret", "examples"].map(|own| (own, &json!(true)));
    assert_eq!(codes, passed);
    // WMHの報告は、まだ読めないので、抜粋と照らせない
    let at = json!({"quote": ["evidence の1番目の excerpt"]});
    assert_eq!(
        (&first["not_checked"], &first["not_checked_at"]),
        (&json!(["quote"]), &at)
    );
    assert_eq!(
        (&first["needed"], &first["authors"]),
        (&json!("other"), &json!([AGENT]))
    );

    // 改訂：変わる項目だけ。複数行の文章には、行ごとの差
    let more = json!({
        "target": k, "body": "元の本文\n続き", "summary": "短い", "remove_relations": [held.1],
        "cancel_evidence": [{"id": held.0, "reason": "誤り"}], "relations": [{"kind": "前提", "ref": near}],
    });
    let revise = propose(&author, "revise", "元", more);
    let got = whole(&other, &revise);
    let gone = json!([{"id": held.0, "ref": REPORT, "role": "case", "reason": "誤り"}]);
    let cut = json!([{"id": held.1, "kind": "conflict", "ref": near}]);
    let tie = json!([{"kind": "premise", "ref": near}]);
    let expected = [
        ("summary", &json!("元の要点"), &json!("短い")),
        ("body", &json!("元の本文"), &json!("元の本文\n続き")),
        ("evidence", &gone, &json!([])),
        ("relations", &cut, &tie),
    ];
    assert_eq!(changes(&got), expected);
    assert_eq!(got["changes"][1]["unified"], "@@ -1,0 +2 @@\n+続き\n");
    assert!(got["changes"][0].get("unified").is_none());
    assert_eq!(
        (&got["needed"], &got["why"]),
        (&json!("person"), &json!("conflict"))
    );

    // 根拠だけの変更と、廃止
    let link =
        json!({"target": k, "evidence": [{"ref": entry, "role": "事例", "depth": "未照合"}]});
    let link = propose(&author, "link", "", link);
    let got = whole(&other, &link);
    let added = &got["changes"][0]["after"][0];
    assert_eq!((changes(&got).len(), &added["ref"]), (1, &json!(entry)));
    assert_eq!(
        (&got["title"], &got["needed"]),
        (&json!("元の題"), &json!("author"))
    );
    let retire = json!({"target": near_next, "replaced_by": k});
    let retire = propose(&author, "retire", "", retire);
    let got = whole(&other, &retire);
    let expected = [
        ("state", &json!("current"), &json!("retired")),
        ("replaced_by", &Value::Null, &json!(k)),
    ];
    assert_eq!(changes(&got), expected);

    // 決めた後
    let person = place.with(&[]);
    let mut judged = Vec::new();
    for (own, op, state, words) in [
        (&new, "accept", "accepted", "--note"),
        (&revise, "accept", "accepted", "--note"),
        (&link, "return", "returned", "--reason"),
        (&retire, "reject", "rejected", "--reason"),
    ] {
        let before = opened(&other, own);
        let args = [&**own, "--expect", "1", words, "訳"];
        let args = [&args[..], &PERSON, &["--source", REASON]].concat();
        let done = person.ok(&format!("proposal {op}"), &args, None);
        judged.push((own, before, state, ADMIN, done["op"].clone()));
    }
    let late = propose(&author, "new", "やめる", json!({}));
    let before = opened(&other, &late);
    let done = author.ok("proposal withdraw", &[&late, "--reason", "訳"], None);
    judged.push((&late, before, "withdrawn", AGENT, done["op"].clone()));
    for (own, before, state, by, op) in judged {
        let got = opened(&other, own);
        for name in [
            "changes", "reason", "authors", "basis", "needed", "why", "title", "summary",
        ] {
            assert_eq!(got[name], before[name], "{own} {name}");
        }
        assert_eq!((&got["state"], &got["rev"]), (&json!(state), &json!(2)));
        let mut told = got["decisions"][0].clone();
        assert!(told["at"].take().is_string() && told["record"].take().is_string());
        let source = if by == ADMIN { REASON } else { TURN };
        let expected = json!({
            "result": state, "decided_by": by, "recorded_by": by, "channel": "cli", "source": source,
            "at": null, "reason": "訳", "proxy": null, "by_author": by == AGENT, "record": null, "op": op,
            "withdrawn": null,
        });
        assert_eq!(told, expected);
        // 終わったものは、検査も、直すように促すこともしない
        let open = state == "returned";
        assert_eq!(got["checks"] != json!([]), open, "{own}");
        // 差し戻したものは、対象の知識が先に改訂されたので、照合例をまだ試せない
        let left = got["not_checked"].as_array().unwrap();
        assert!(if open {
            *left == ["examples"]
        } else {
            left.len() == 7
        });
        assert_eq!(got["similar"], json!([]));
        assert!(got["target"].is_null() || got["target"]["stale"] == open);
    }

    // 直した後も、前の版を開ける。判断は、どの版にも、全部が付く
    let input = plan(
        "link",
        "",
        json!({"target": k.replace("@1", "@2"), "evidence": [proof(&near)]}),
    );
    other.ok("proposal revise", &[&link], Some(&input.to_string()));
    let bare = link.replace("@1", "");
    let now = other.ok("proposal show", &[&bare], None)["data"].clone();
    let was = whole(&other, &link);
    assert_eq!((&now["version"], &was["version"]), (&json!(2), &json!(1)));
    assert_eq!(was["evidence"][0]["ref"], json!(entry));
    assert_eq!(now["evidence"][0]["ref"], json!(near));
    for name in ["state", "rev", "authors", "decisions"] {
        assert_eq!(now[name], was[name], "{name}");
    }
    assert_eq!(now["authors"], json!([AGENT, OTHER]));

    for (own, code) in [
        (&*bare.replace(&id(&bare), &id(&k)), "not_found"),
        (&*format!("{bare}@9"), "not_found"),
        (&*k, "invalid_input"),
        (&*format!("{bare}#line=1"), "invalid_input"),
    ] {
        other.refused("proposal show", &[own], None, code);
    }
}

/// 一部だけを codex に送れない変更案と、伏せる項目の名前。送れない中身には、どれも `mark` が入る
fn partly_hidden(place: &Place, mark: &str, other: bool) -> Vec<(String, String)> {
    let author = agent(place, AGENT, "ai:claude");
    let person = place.with(&[]);
    let [hidden, k] = [mark, "見える"].map(|mark| known(place, mark));
    deny_codex(place, ADMIN, &hidden);
    let role = if other { Proof::Case } else { Proof::Origin };
    let proofs = [(REPORT, Proof::Case, "", None), (&*hidden, role, "", None)];
    prove(place, &k, &proofs);
    let mut held = Vec::new();
    world::adopt(place, |now, _| {
        let now = now.knowledge(Obj::parse(&k).unwrap().id())?.unwrap();
        held.extend(now.evidence.iter().map(|own| own.0.to_string()));
        Ok(vec![])
    });
    // 変更案の、別の値を持つ文章のうち、`at` 番目だけを送れなくする
    let deny = |plan: &str, at: usize| {
        let mut texts = Vec::new();
        world::adopt(place, |now, _| {
            let own = now
                .adoption(
                    Obj::parse(plan).unwrap().id(),
                    &kbp_store::Looked::default(),
                )?
                .unwrap()
                .saved;
            let proof = own.evidence.iter().flat_map(|own| [own.excerpt, own.note]);
            texts.extend(proof.flatten().chain(own.cancel.iter().map(|own| own.1)));
            Ok(vec![])
        });
        deny_codex(place, ADMIN, &Obj::text(texts[at]).to_string());
    };
    let link =
        |name: &str, own: Value| propose(&author, "link", "", json!({"target": k, name: own}));
    let proof = |excerpt: &str, note: &str| {
        let own = json!({"ref": REPORT, "role": "反例", "depth": "要約だけ", "excerpt": excerpt, "note": note});
        link("evidence", json!([own]))
    };
    let cancel = |id: &str| link("cancel_evidence", json!([{"id": id, "reason": mark}]));

    let excerpt = proof(mark, "補足");
    deny(&excerpt, 0);
    let note = proof("抜粋", mark);
    deny(&note, 1);
    let ended = cancel(&held[0]);
    deny(&ended, 0);
    // 理由は送れても、指す先を送れない
    let pointed = cancel(&held[1]);
    // 会話の値が狭い担当が書いた理由
    let reason = propose(&author, "new", "別", json!({}));
    let judge = agent(place, OTHER, "ai:claude").set(AI_FILE.0, AI_FILE.1);
    write_ai_file(
        &judge,
        &[json!({"ai": {"all": "allow", "except": {"codex": "deny"}}})],
    );
    let args = [&*reason, "--expect", "1", "--reason", mark];
    judge.ok("proposal return", &args, None);
    // 見ていた版の後に、送れない今の版ができる。要る判断は、今の版の中身で変わる
    let near = known(place, "隣");
    let more = json!({"target": near, "body": "書き直した、別の長い本文"});
    let behind = propose(&author, "revise", "隣", more);
    let impact = if other { Impact::High } else { Impact::Normal };
    deny_codex(place, ADMIN, &version(place, Some(&near), mark, impact));
    // 直した版から送れなくなり、人が、その版を採用した。人が書いた一言には、制限が付かない
    let last = known(place, "三つ目");
    let more = json!({"target": last, "body": "送れる、別の長い本文"});
    let first = propose(&author, "revise", "三つ目", more);
    let more = json!({"target": last, "body": mark, "basis": [hidden]});
    let next = plan("revise", "三つ目", more).to_string();
    author.ok("proposal revise", &[&first], Some(&next));
    let args = [&first.replace("@1", "@2"), "--expect", "2", "--note", mark];
    person.ok("proposal accept", &[&args[..], &PERSON].concat(), None);
    [
        (excerpt, "evidence.0.excerpt"),
        (note, "evidence.0.note"),
        (ended, "changes.0.before.0.reason"),
        (
            pointed,
            "changes.0.before.0.ref changes.0.before.0.role changes.0.before.0.reason",
        ),
        (reason, "decisions.0.reason"),
        (behind, "needed why"),
        (first, "needed why decisions.0.reason"),
    ]
    .map(|(own, name)| (own, name.to_owned()))
    .into()
}

/// KBP-11。理由、抜粋、補足、取り消す根拠、対象の今の版などを、一つずつ送れなくする。伏せた項目の名前だけが分かり、伏せた
/// 中身だけが違う二つの領域で、返事は同じになる
#[test]
fn kbp_11_each_part_is_hidden_without_a_trace() {
    let replies = |other: bool| {
        let place = place();
        let mark = if other {
            "目印の、ずっと長い乙"
        } else {
            "目印甲"
        };
        let plans = partly_hidden(&place, mark, other);
        let ids = Regex::new("[0-9A-HJKMNP-TV-Z]{26}|2[0-9]{3}-[0-9T:.-]+Z").unwrap();
        let codex = agent(&place, AGENT, "ai:codex");
        let mut all = Vec::new();
        for (own, hidden) in &plans {
            let [shown, item] = ["proposal show", "show"].map(|op| codex.ok(op, &[own], None));
            let got = &shown["data"];
            // `show` では、伏せた項目の名前だけを、件の直下に置く
            let mut whole = item["data"]["items"][0]["detail"].clone();
            whole["hidden"] = item["data"]["items"][0]["hidden"].clone();
            assert_eq!(whole, *got);
            let names = got["hidden"].as_array().unwrap().iter();
            let names: Vec<_> = names.map(|own| own.as_str().unwrap()).collect();
            assert_eq!(names.join(" "), *hidden, "{got}");
            // 伏せた項目は、空になる。要る判断だけは、見ていた版で決めたものを返す
            for name in names.iter().filter(|own| own.contains('.')) {
                let at = format!("/{}", name.replace('.', "/"));
                assert_eq!(got.pointer(&at), Some(&Value::Null), "{name}");
            }
            for got in [shown, item] {
                let got = got.to_string();
                assert!(!got.contains("目印"), "{got}");
                all.push(ids.replace_all(&got, "U").into_owned());
            }
        }
        // 人には、全部を返す
        let person = place.with(&[("KBP_FOR", "human")]);
        let needed = plans.iter().map(|(own, _)| {
            let mut got = person.ok("proposal show", &[own, "--as", ADMIN], None);
            got["data"]["similar"].take();
            // 知識の今の版の中身は、変更案には出ない
            let told = *own != plans[5].0;
            assert!(got["data"].get("hidden").is_none());
            assert_eq!(got.to_string().contains(mark), told, "{got}");
            got["data"]["needed"].as_str().unwrap().to_owned()
        });
        (all, needed.collect::<Vec<_>>()[5].clone())
    };
    let [one, two] = std::thread::scope(|scope| {
        let replies = &replies;
        let all = [false, true].map(|other| scope.spawn(move || replies(other)));
        all.map(|own| own.join().unwrap())
    });
    assert_eq!(one.0, two.0);
    // 送れない今の版の中身は、要る判断を変えていた
    assert_eq!((&*one.1, &*two.1), ("other", "person"));
}

/// KBP-28。返した理由と根拠の値は、返す前に、会話の値のファイルに書く。ファイルがなければ、変更案より厳しい文章を
/// 伏せる。書き足せなければ、制限のあるものを返さない
#[test]
fn kbp_28_what_is_shown_tightens_the_conversation() {
    let place = place();
    let plans = partly_hidden(&place, "目印", false);
    let plain = agent(&place, AGENT, "ai:claude");
    let own = plain.clone().set(AI_FILE.0, AI_FILE.1);
    let open = json!({"all": "allow", "except": {}});
    let narrow = json!({"all": "allow", "except": {"codex": "deny"}});
    let start = || write_ai_file(&own, &[json!({"ai": open})]);
    let told = |all: &[(&Value, &Value)]| {
        let line = |own: &(&Value, &Value)| json!({"ref": own.0, "ai": own.1});
        let all: Vec<Value> = all.iter().map(line).collect();
        // 後ろには、似た知識が続くことがある
        assert_eq!(ai_file(&own)[1..=all.len()], all);
    };
    let (reason, pointed) = (json!(plans[4].0), json!(plans[3].0));
    for op in ["proposal show", "show"] {
        start();
        let got = own.ok(op, &[&plans[4].0], None);
        assert!(got.to_string().contains("目印") && got["warnings"] == json!([]));
        told(&[(&reason, &narrow)]);
        start();
        let got = own.ok(op, &[&plans[3].0], None);
        let data = got["data"]
            .pointer("/items/0/detail")
            .unwrap_or(&got["data"]);
        let gone = &data["changes"][0]["before"][0];
        assert_eq!(gone["reason"], "目印");
        told(&[(&pointed, &open), (&gone["ref"], &narrow)]);
    }
    for (own, hidden) in [&plans[0], &plans[1], &plans[2], &plans[4]] {
        let mut got = opened(&plain, own);
        got["similar"].take();
        assert_eq!(got["hidden"], json!([hidden]));
        assert!(!got.to_string().contains("目印"));
    }
    // 前の版を開いても、直した版への判断の理由には、直した版の値を合わせる
    let got = opened(&plain, &plans[6].0);
    assert_eq!(got["hidden"], json!(["decisions.0.reason"]));
    start();
    own.ok("proposal show", &[&plans[6].0], None);
    told(&[(&json!(plans[6].0), &narrow)]);
    // 根拠の指す先は、参照と一緒に知らせるので、伏せない
    let got = plain.ok("proposal show", &[&plans[3].0], None);
    assert_eq!(
        got["warnings"][0]["ref"],
        got["data"]["changes"][0]["before"][0]["ref"]
    );

    std::fs::write(place.dir.join("run/thread-K/ai.jsonl"), "{").unwrap();
    for (plan, _) in &plans[..5] {
        own.refused("proposal show", &[plan], None, "unavailable");
    }
    let wide = propose(&plain, "new", "見える", json!({}));
    let got = own.ok("show", &[&plans[4].0, &wide], None);
    let state = [0, 1].map(|at| got["data"]["items"][at]["status"].clone());
    assert_eq!(state, [json!("unavailable"), json!("ok")]);
    assert!(!got.to_string().contains("目印"));
    // 似た知識にも書き足せないが、知らせは一度だけ
    let near = &got["data"]["items"][1]["detail"]["similar"];
    assert!(!near.as_array().unwrap().is_empty());
    let codes = got["warnings"].as_array().unwrap().iter();
    let codes: Vec<_> = codes.map(|own| own["code"].clone()).collect();
    assert_eq!(codes, [json!("value_file_failed")]);
}
