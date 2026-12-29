//! `changes`（KBP-39）。約束の例と、読む相手ごとに返すもの、待つ所。ほかの製品の変化を先に読むことは、`follow.rs` で確かめる。

mod common;

use std::thread::{scope, sleep};
use std::time::{Duration, Instant};

use common::example::{example, replaced, same, write_ai_file};
use common::world::{self, ADMIN, AGENT, AUTOMATION, OTHER, plan, propose, store, version};
use common::{Caller, Place};
use kbp_rules::change::{Change, Event, EventKind};
use kbp_rules::knowledge::{Impact, Proof};
use kbp_rules::objects::Obj;
use kbp_rules::refs::Ref;
use rusqlite::Connection;
use serde_json::{Value, json};

const REPORT: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCVF";
const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];
const THREAD: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A";
const OTHER_TURN: &str = "acz:thread/01QAP30VM0P3WHJWZ8S2GTZJ0Y#turn=12";
const DENY: [&str; 4] = ["--ai", "deny", "--reason", "伏せる"];

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    place
}

fn agent<'a>(place: &'a Place, who: &str, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", who), ("KBP_FOR", reader)])
}

fn position(place: &Place) -> String {
    store(place).position().unwrap().to_string()
}

fn text(own: &Value) -> String {
    own.as_str().unwrap().to_owned()
}

/// 返った変化の、対象と種類
fn told(reply: &Value) -> Vec<(String, String)> {
    let all = reply["data"]["items"].as_array().unwrap().iter();
    all.map(|own| (text(&own["ref"]), text(&own["type"])))
        .collect()
}

fn line(own: &str, kind: &str) -> (String, String) {
    (own.into(), kind.into())
}

/// `from` の後の変化を、`reader` として読む
fn read(place: &Place, reader: &str, from: &str, more: &[&str]) -> Value {
    let args = [&["--after", from], more].concat();
    match reader {
        "human" => {
            let args = [&args[..], &PERSON].concat();
            place.with(&[]).ok("changes", &args, None)
        }
        "index" => agent(place, AUTOMATION, "index").ok("changes", &args, None),
        reader => agent(place, OTHER, reader).ok("changes", &args, None),
    }
}

fn capture(own: &Caller, body: &str, more: &[&str]) -> String {
    let made = own.ok("capture", &[&["--body", body], more].concat(), None);
    text(&made["data"]["items"][0]["ref"])
}

/// 控えの後に作った知識を一つは消し、もう一つは送れなくしてから戻す。
#[test]
fn changes_after_a_restore_match_the_example() {
    let place = place();
    let own = place.with(&[]);
    let made = own.ok("backup create", &PERSON, None);
    let backup = text(&made["data"]["backup"]["id"]);
    let [erased, shut] = ["消す", "伏せる"].map(|mark| version(&place, None, mark, Impact::Normal));
    let args = ["--target", &erased, "--reason", "消す"];
    own.ok("redact", &[&args[..], &PERSON].concat(), None);
    let args = [&[shut.split('@').next().unwrap()][..], &DENY, &PERSON].concat();
    own.ok("visibility", &args, None);
    let args = [&["--backup", &backup, "--accept-loss"][..], &PERSON].concat();
    own.ok("backup restore", &args, None);

    let end = position(&place);
    let pairs = [
        ("01QAP8QZ00Z9EXTKHHWNB2ME8J", end.split(':').next().unwrap()),
        ("kbp:knowledge/01QAP8QZ00F7GYYMP8TE468D6E@1", &erased),
        ("kbp:knowledge/01QAP8QZ001XD2JMD6Y5HRFVEP@1", &shut),
    ];
    let got = same(&own, &replaced(&example("changes.after-restore"), &pairs));
    assert_eq!(got["data"]["position"], end);
}

/// 約束の8件。消した変化だけは、直に残す
#[test]
fn changes_match_the_examples() {
    let place = place();
    let writer = |who, turn: u32| {
        let from = format!("{THREAD}#turn={turn}");
        agent(&place, who, "ai:claude").set("KBP_SOURCE", &from)
    };
    let accept = |who, own: &str, more: &[&str]| {
        let args = [&[own, "--expect", "1"], more].concat();
        agent(&place, who, "ai:claude").ok("proposal accept", &args, None)
    };
    let known = version(&place, None, "伏せる知識", Impact::Normal);
    let source = ["--source", OTHER_TURN];
    let entry = capture(&agent(&place, AGENT, "ai:claude"), "消す投入", &source);
    let plans = [(AGENT, 9), (AGENT, 11), (AGENT, 14), (OTHER, 14)].map(|(who, turn)| {
        propose(
            &writer(who, turn),
            "new",
            &format!("案{turn}{who}"),
            json!({}),
        )
    });
    let mut places = vec![position(&place)];
    let mut note = || places.push(position(&place));

    let proxy = ["--decided-by", ADMIN, "--source", OTHER_TURN];
    accept(AGENT, &plans[0], &proxy);
    note();
    let shown = agent(&place, AGENT, "ai:claude").ok("proposal show", &[&plans[0]], None);
    let record = &shown["data"]["decisions"][0]["record"];
    let input = json!({"items": [{"record": record, "action": "cancel", "reason": "まだ"}]});
    let person = place.with(&[]);
    person.ok("review", &PERSON, Some(&input.to_string()));
    note();
    for (who, own) in [(OTHER, &plans[1]), (OTHER, &plans[2]), (AGENT, &plans[3])] {
        accept(who, own, &[]);
        note();
    }
    let args = [&known, "--ai", "allow,claude=deny", "--reason", "伏せる"];
    agent(&place, OTHER, "ai:codex").ok("visibility", &args, None);
    note();
    world::adopt(&place, |_, _| {
        let source = Ref::parse(OTHER_TURN).unwrap().map(|_| unreachable!());
        Ok(vec![Change::Event(Event {
            kind: EventKind::Redacted,
            obj: Obj::parse(&entry).unwrap(),
            source: Some(source),
        })])
    });
    note();
    assert_eq!(places.len(), 8);
    // 発端のTurnは、本物の会話と同じに、`external` が `none` の値を確かめ終えたものにする
    let turns = [9, 11, 14].map(|turn| format!("{THREAD}#turn={turn}"));
    for turn in turns.iter().map(String::as_str).chain([OTHER_TURN]) {
        world::read_from_peer(&place, turn, None);
    }

    let refs = [
        ("kbp:proposal/01QAP7FNY006WFRZ7X27VEE3JM@1", &plans[0]),
        ("kbp:proposal/01QAP7Q0A09TJSZCGEGEAHZ85D@1", &plans[1]),
        ("kbp:proposal/01QAP81ZW0ZBM15RXY8XKAWRXX@1", &plans[2]),
        ("kbp:proposal/01QAP85N20EQQAQWJ11MN8KJYA@1", &plans[3]),
        ("kbp:knowledge/01QAP602G011MTP3EAJV5HZZJR@1", &known),
        ("kbp:entry/01QAP5A3C0JT1FQ65Q8ZDDT55Z", &entry),
    ];
    let numbers = (105..).map(|own| format!("01QAP30VM075HTQ8CENW45A0EK:{own}"));
    let numbers: Vec<_> = numbers.zip(&places).collect();
    let numbers = numbers.iter().map(|own| (&*own.0, own.1));
    let all: Vec<_> = refs.into_iter().chain(numbers).collect();
    for name in "agent more ok resync start visibility wait-timeout withdrawn".split(' ') {
        let own = example(&format!("changes.{name}"));
        let has = own.to_string();
        let pairs = all.iter().filter(|own| has.contains(own.0));
        let mut pairs: Vec<_> = pairs.map(|own| (own.0, &**own.1)).collect();
        if name == "wait-timeout" {
            pairs.push(("\"30\"", "\"1\""));
        }
        let own = replaced(&own, &pairs);
        let caller = place.with(&[]);
        if name == "agent" {
            write_ai_file(&caller, own["ai_file"]["before"].as_array().unwrap());
        }
        let start = Instant::now();
        let got = same(&caller, &own);
        assert!(name != "wait-timeout" || start.elapsed() >= Duration::from_secs(1));
        // `same` は、位置の番号と操作を比べない
        if got["ok"] == true {
            assert_eq!(got["data"]["position"], own["stdout"]["data"]["position"]);
        }
        if name == "agent" {
            let file = common::example::ai_file(&caller);
            assert_eq!(&file, own["ai_file"]["after"].as_array().unwrap());
        }
    }
    // 変更案の操作は、判断の記録と同じ
    let got = read(&place, "index", &places[0], &["--limit", "2"]);
    let shown = agent(&place, AGENT, "ai:claude").ok("proposal show", &[&plans[0]], None);
    let own = &shown["data"]["decisions"][0];
    let ops = [&own["op"], &own["withdrawn"]["op"]];
    let items = got["data"]["items"].as_array().unwrap();
    assert_eq!(items.iter().map(|own| &own["op"]).collect::<Vec<_>>(), ops);
}

/// どこにも送れない対象は、`index` にだけ、参照を返す。初めから送れない対象を作ったことは、件数だけにする
#[test]
fn kbp_39_the_index_is_told_what_nobody_may_read() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let person = place.with(&[]);
    let secret = capture(&own, "初めから伏せる投入", &["--ai", "deny"]);
    let turned = capture(&own, "後から伏せる投入", &[]);
    let made = propose(&own, "new", "後から伏せる案", json!({}));
    let begun = position(&place);
    let from = begun.clone();

    let input = plan("new", "初めから伏せる案", json!({"basis": [secret]})).to_string();
    let args = [&PERSON[..], &["--accept"]].concat();
    let born = person.ok("proposal add", &args, Some(&input));
    let born = text(&born["data"]["items"][0]["ref"]);
    for one in [&turned, &made] {
        person.ok(
            "visibility",
            &[&[&**one], &DENY[..], &PERSON].concat(),
            None,
        );
    }
    let args = [&*made, "--expect", "2", "--reason", "直す"];
    person.ok("proposal return", &[&args[..], &PERSON].concat(), None);

    let all = [
        line(&born, "state"),
        line(&turned, "visibility"),
        line(&made, "visibility"),
        line(&made, "state"),
    ];
    let got = read(&place, "human", &from, &[]);
    assert_eq!(
        (told(&got), &got["more"]["withheld"]),
        (all.to_vec(), &json!(0))
    );
    let got = read(&place, "index", &from, &[]);
    assert_eq!(
        (told(&got), &got["more"]["withheld"]),
        (all[1..].to_vec(), &json!(1))
    );
    for reader in ["ai", "ai:codex"] {
        let got = read(&place, reader, &from, &[]);
        assert_eq!((told(&got), &got["more"]["withheld"]), (vec![], &json!(4)));
        let got = read(&place, reader, &from, &["--type", "state", "--limit", "1"]);
        let more = json!({"limited": 0, "withheld": null, "next": null});
        assert_eq!((told(&got), &got["more"]), (vec![], &more));
    }
    // 作った後の操作で起きたことは、初めから送れない対象でも返る
    let from = position(&place);
    for ai in ["allow", "deny"] {
        let args = [&*secret, "--ai", ai, "--reason", "変える"];
        person.ok("visibility", &[&args[..], &PERSON].concat(), None);
    }
    let twice = [0, 1].map(|_| line(&secret, "visibility"));
    assert_eq!(told(&read(&place, "index", &from, &[])), twice);
    // 作った操作に付いた件は、今の値が元に戻っても、件数だけ
    let got = read(&place, "index", &begun, &["--limit", "1"]);
    assert_eq!(
        (told(&got), &got["more"]["withheld"]),
        (vec![all[1].clone()], &json!(1))
    );
}

/// 抜粋と補足だけの値が変わったことは、`index` には、持ち主の参照でいつも1件返す。AIには、きっかけを送れるときだけ返し、
/// ほかは件数にも入れない
#[test]
fn kbp_39_a_change_of_a_text_is_told_as_its_holder() {
    let place = place();
    world::read_from_peer(&place, REPORT, None);
    let known = version(&place, None, "根拠のある", Impact::Normal);
    let proofs = [Proof::Support, Proof::Case].map(|role| (REPORT, role, "抜粋", Some("補足")));
    world::prove(&place, &known, &proofs);
    let from = position(&place);
    world::read_from_peer(&place, REPORT, Some("codex"));
    // 四つの文章が変わっても、1件
    let one = vec![line(&known, "visibility")];
    for reader in ["index", "human", "ai:claude"] {
        let got = read(&place, reader, &from, &["--limit", "1"]);
        let more = json!({"limited": 0, "withheld": 0, "next": null});
        assert_eq!((told(&got), &got["more"]), (one.clone(), &more), "{reader}");
    }
    let got = read(&place, "ai:codex", &from, &[]);
    assert_eq!((told(&got), &got["more"]["withheld"]), (vec![], &json!(0)));

    // 持ち主も一緒に変われば、持ち主の件だけにする
    let from = position(&place);
    world::adopt(&place, |now, _| {
        let own = now.knowledge(Obj::parse(&known).unwrap().id())?.unwrap();
        assert_eq!(own.evidence.len(), 2);
        Ok(vec![])
    });
    agent(&place, AGENT, "ai:claude").ok("visibility", &[&[&*known], &DENY[..]].concat(), None);
    assert_eq!(told(&read(&place, "index", &from, &[])), one);
}

/// 控えから戻して失われた対象と版を消したことは、人と `index` には、発端のない参照で、AIには件数だけで返す
#[test]
fn kbp_39_erasing_what_a_restore_lost_is_told_by_reference() {
    let place = place();
    let known = version(&place, None, "今もある", Impact::Normal);
    let entry = capture(&agent(&place, AGENT, "ai:claude"), "今もある投入", &[]);
    let from = position(&place);
    let id = "01QAP602G011MTP3EAJV5HZZJR";
    let lost = [
        format!("kbp:knowledge/{id}@1"),
        known.replace("@1", "@9"),
        format!("kbp:proposal/{id}@2"),
        format!("kbp:source/{id}@1"),
        format!("kbp:entry/{id}"),
    ];
    // 参照で示せないもの。件数にも入れない
    let others = [format!("kbp:text/{id}"), format!("kbp:example/{id}")];
    let db = Connection::open(place.db()).unwrap();
    db.execute_batch("PRAGMA foreign_keys = 0").unwrap();
    for own in [&lost[..], &others, std::slice::from_ref(&entry)].concat() {
        let sql = "INSERT INTO events(kind, obj, source, op_id)
                   SELECT 'redacted', ?1, ?2, op_id FROM operations ORDER BY rowid DESC LIMIT 1";
        assert_eq!(db.execute(sql, [&own, OTHER_TURN]).unwrap(), 1);
    }
    let all = lost.iter().chain([&entry]);
    let all: Vec<_> = all.map(|own| line(own, "redacted")).collect();
    for reader in ["index", "human"] {
        let (mut at, mut found) = (from.clone(), vec![]);
        loop {
            let got = read(&place, reader, &at, &["--limit", "2"]);
            assert_eq!(got["more"]["withheld"], 0);
            found.extend(got["data"]["items"].as_array().unwrap().clone());
            at = text(&got["data"]["position"]);
            if got["more"]["limited"] == 0 {
                break;
            }
        }
        let refs = found.iter().map(|own| line(&text(&own["ref"]), "redacted"));
        let refs: Vec<_> = refs.collect();
        assert_eq!(refs, all, "{reader}");
        for (at, own) in found.iter().enumerate() {
            let source = if at < lost.len() {
                Value::Null
            } else {
                json!(OTHER_TURN)
            };
            assert_eq!(
                (&own["source"], &own["hidden"]),
                (&source, &Value::Null),
                "{own}"
            );
        }
    }
    let one = &all[lost.len()..];
    for reader in ["ai", "ai:codex"] {
        let got = read(&place, reader, &from, &["--limit", "1"]);
        let more = json!({"limited": 0, "withheld": lost.len(), "next": null});
        assert_eq!(
            (told(&got), &got["more"]),
            (one.to_vec(), &more),
            "{reader}"
        );
        let got = read(
            &place,
            reader,
            &from,
            &["--limit", "1", "--type", "redacted"],
        );
        let more = json!({"limited": 0, "withheld": null, "next": null});
        assert_eq!(
            (told(&got), &got["more"]),
            (one.to_vec(), &more),
            "{reader}"
        );
    }
}

/// 控えの後に作って送れなくしたものは、控えから戻すと対象ごと失われるが、公開範囲の変化を、発端のない参照で返す。今のDBを読めて、人が
/// 緩め直したと分かるものは返さない。読めなければ、分からないので返す。何度戻しても重ならない
#[test]
fn kbp_39_what_was_shut_and_lost_by_a_restore_is_told_by_reference() {
    let place = place();
    let made = place.with(&[]).ok("backup create", &["--as", ADMIN], None);
    let backup = text(&made["data"]["backup"]["id"]);
    let own = agent(&place, AGENT, "ai:claude");
    let entry = capture(&own, "後の投入", &[]);
    let known = version(&place, None, "後の知識", Impact::Normal);
    let derived = capture(&own, "元のある投入", &["--basis", &known]);
    let plan = propose(&own, "new", "後の案", json!({}));
    let [loose, open] = ["緩め直す", "開いたまま"].map(|body| capture(&own, body, &[]));
    let set = |of: &str, ai: &str| {
        let args = [&[of, "--ai", ai, "--reason", "決めた"][..], &PERSON].concat();
        place.with(&[]).ok("visibility", &args, None);
    };
    for own in [&entry, &known, &plan, &loose] {
        set(own.split('@').next().unwrap(), "allow,codex=deny");
    }
    set(&loose, "allow");
    let restore = || {
        let args = ["--backup", &backup, "--as", ADMIN, "--accept-loss"];
        place.with(&[]).ok("backup restore", &args, None);
        let from = position(&place).split(':').next().unwrap().to_owned() + ":0";
        let kinds = ["--type", "redacted,visibility"];
        [("index", &kinds[..]), ("human", &kinds), ("ai:codex", &[])]
            .map(|(reader, more)| read(&place, reader, &from, more))
    };
    let lines = |all: &[&String]| {
        let mut all: Vec<_> = all.iter().map(|own| line(own, "visibility")).collect();
        all.sort();
        all
    };
    let mut wanted = vec![&entry, &known, &derived, &plan];
    for _ in 0..2 {
        let [index, human, codex] = restore();
        for got in [&index, &human] {
            let mut all = told(got);
            all.sort();
            assert_eq!(all, lines(&wanted), "{got}");
            let mut items = got["data"]["items"].as_array().unwrap().iter();
            assert!(items.all(|own| own["source"].is_null()), "{got}");
        }
        assert_eq!(
            (told(&codex).len(), &codex["more"]["withheld"]),
            (0, &json!(4))
        );
    }
    world::ruin(&place);
    wanted.push(&loose);
    let mut all = told(&restore()[0]);
    all.sort();
    assert_eq!(all, lines(&wanted), "{open}");
}

/// 発端は、どのAIにも送れるときだけ返す。`index` でも `external` は見ない
#[test]
fn kbp_11_the_source_is_hidden_when_someone_may_not_see_it() {
    let place = place();
    let turn = format!("{THREAD}#turn=5");
    let writer = agent(&place, AGENT, "ai:claude");
    let own = capture(&writer, "会話の投入", &["--source", &turn]);
    let from = position(&place);
    let args = [&*own, "--ai", "allow,agy=deny", "--reason", "伏せる"];
    writer.ok("visibility", &args, None);
    let readers = ["index", "ai:claude", "human"];
    let parts = |own: &Value| {
        let own = &own["data"]["items"][0];
        ["source", "hidden"].map(|name| own[name].clone())
    };
    // 値を覚えていないTurnは、`show` と同じに返す
    let shown = [json!(turn), Value::Null];
    for reader in readers {
        assert_eq!(parts(&read(&place, reader, &from, &[])), shown, "{reader}");
    }
    // 確かめ終えた会話の `external` は、いつも `none`
    world::read_from_peer(&place, &turn, None);
    for reader in readers {
        assert_eq!(parts(&read(&place, reader, &from, &[])), shown, "{reader}");
    }
    world::read_from_peer(&place, &turn, Some("codex"));
    let hidden = [Value::Null, json!(["source"])];
    for (reader, wanted) in readers.into_iter().zip([&hidden, &hidden, &shown]) {
        assert_eq!(
            &parts(&read(&place, reader, &from, &[])),
            wanted,
            "{reader}"
        );
    }
}

/// 読む相手に返すものがあるまで待つ。返せない変化では終わらず、待つ間も、ほかの変更を止めない
#[test]
fn kbp_39_waiting_ends_only_for_what_can_be_told() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let secret = capture(&own, "伏せた投入", &["--ai", "allow,codex=deny"]);
    let seen = capture(&own, "見える投入", &[]);
    let from = position(&place);
    let tries = [
        ("ai:codex", None),
        ("ai:codex", Some("visibility")),
        ("index", None),
    ];
    scope(|all| {
        let waiting = tries.map(|(reader, kind)| {
            let (place, from) = (&place, &from);
            all.spawn(move || {
                let kinds = kind.map(|own| ["--type", own]);
                let more = kinds.iter().flatten().copied();
                let more: Vec<_> = more.chain(["--wait", "60"]).collect();
                read(place, reader, from, &more)
            })
        });
        let deny = |one: &str| {
            let args = [one, "--ai", "deny,claude=allow", "--reason", "狭める"];
            let own = agent(&place, OTHER, "ai:claude");
            own.ok("visibility", &args, None);
        };
        sleep(Duration::from_millis(300));
        deny(&secret);
        sleep(Duration::from_millis(900));
        let args = [&*seen, "--ai", "allow,agy=deny", "--reason", "狭める"];
        agent(&place, OTHER, "ai:claude").ok("visibility", &args, None);
        let [plain, narrowed, index] = waiting.map(|own| own.join().unwrap());
        let one = vec![line(&seen, "visibility")];
        assert_eq!(
            (told(&plain), &plain["more"]["withheld"]),
            (one.clone(), &json!(1))
        );
        assert_eq!(
            (told(&narrowed), &narrowed["more"]["withheld"]),
            (one, &Value::Null)
        );
        assert_eq!(told(&index)[0], line(&secret, "visibility"));
    });
}

#[test]
fn what_cannot_be_asked_is_refused() {
    let place = place();
    let own = agent(&place, AUTOMATION, "index");
    let from = position(&place);
    let (generation, seq) = from.split_once(':').unwrap();
    let ahead = format!("{generation}:{}", seq.parse::<u64>().unwrap() + 1);
    for args in [
        &["--wait", "1"][..],
        &["--after", &from, "--wait", "3601"],
        &["--after", &from, "--type", "actor_added"],
        &["--after", &from, "--type", "visibility,edited"],
        &["--after", &from, "--limit", "0"],
        &["--after", "7"],
    ] {
        own.refused("changes", args, None, "invalid_input");
    }
    // まだない位置では、待たずに断る
    let error = own.refused(
        "changes",
        &["--after", &ahead, "--wait", "60"],
        None,
        "resync",
    );
    assert_eq!(error["next"], json!(["resolve", "changes"]));
}

/// DBを失って戻すと、控えの後の記録に、戻した後の値の全部が入る。その後に失われても、厳しくしていないものと、人が緩め直したものは返さない
#[test]
fn kbp_39_a_restore_without_the_database_does_not_make_everything_look_shut() {
    for ruined in [false, true] {
        let place = place();
        let person = place.with(&[]);
        let backup = || {
            let made = person.ok("backup create", &["--as", ADMIN], None);
            text(&made["data"]["backup"]["id"])
        };
        let empty = backup();
        let own = agent(&place, AGENT, "ai:claude");
        version(&place, None, "開いた知識", Impact::Normal);
        let [shut, loose, _open] =
            ["閉じる", "緩め直す", "開いたまま"].map(|body| capture(&own, body, &[]));
        let set = |of: &str, ai: &str| {
            let args = [&[of, "--ai", ai, "--reason", "決めた"][..], &PERSON].concat();
            person.ok("visibility", &args, None);
        };
        set(&shut, "allow,codex=deny");
        set(&loose, "allow,codex=deny");
        let full = backup();
        let restore = |id: &str| {
            let args = ["--backup", id, "--as", ADMIN, "--accept-loss"];
            person.ok("backup restore", &args, None);
        };
        world::ruin(&place);
        restore(&full);
        set(&loose, "allow");
        ruined.then(|| world::ruin(&place));
        restore(&empty);
        // もう一度失えば、緩め直したかは分からない
        let both = [&shut, &loose].map(|own| line(own, "visibility"));
        let wanted = if ruined { &both[..] } else { &both[..1] };
        let from = position(&place).split(':').next().unwrap().to_owned() + ":0";
        for reader in ["human", "index"] {
            let got = read(&place, reader, &from, &["--type", "visibility"]);
            assert_eq!(told(&got), wanted, "{got}");
        }
    }
}
