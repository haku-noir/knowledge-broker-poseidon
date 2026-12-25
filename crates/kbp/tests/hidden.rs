//! 読めるものの中に出る、送れない対象の参照を伏せる（KBP-11）。つながりを全部の種類で作り、指す先を送れなくする前と後、終わらせた
//! 後、緩めた後に、読む操作の返事を見る。

mod common;

use common::world::{self, ADMIN, AGENT, AUTOMATION, OTHER, adopt, plan, propose, version};
use common::{Caller, Place};
use kbp_rules::change::{Change, State};
use kbp_rules::knowledge::{Impact, Proof, Relation, relate, set_state};
use kbp_rules::objects::Obj;
use kbp_rules::visibility::{Ai, External, Permit, Provider, Scope};
use serde_json::{Value, json};

const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];
const THREAD: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A";
/// 送れなくするTurnと、同じ会話の、送れるTurn
const TURN: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=5";
const OPEN: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=1";
const DOC: &str = "wmh:doc/01QAP54KK05PG9W7XCE7RJAZGE@1";
/// 送れなくする対象の題に入れる
const MARK: &str = "伏印";

struct Scene {
    place: Place,
    /// 参照が出る所：持っている対象、返事の中の場所、`hidden` に入る名前、指す先
    slots: Vec<(String, String, String, String)>,
    /// 送れなくする知識、投入、資料、変更案
    closed: [String; 4],
    /// 伝わって送れなくなった後で、人が緩めて、また読めるようにするもの。初めは知識
    loosened: Vec<String>,
}

fn agent<'a>(place: &'a Place, actor: &str, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", actor), ("KBP_FOR", reader)])
}

fn first(done: &Value) -> String {
    done["data"]["items"][0]["ref"].as_str().unwrap().into()
}

/// 参照の中のID。Turnまで書いたものは、そのTurnまで
fn id(own: &str) -> &str {
    match own.starts_with(THREAD) {
        true => own,
        false => &own[own.find('/').unwrap() + 1..][..26],
    }
}

fn peers(place: &Place, denied: Option<&str>) {
    world::read_from_peer(place, TURN, denied);
    world::read_from_peer(place, DOC.trim_end_matches("@1"), denied);
}

/// 値を、まとめて変える
fn set<'a>(place: &Place, all: impl IntoIterator<Item = &'a String>, denied: bool) {
    let codex = (Provider::new("codex").unwrap(), Permit::Deny);
    let to = Scope {
        ai: Ai::new(Permit::Allow, denied.then_some(codex)),
        external: External::Public,
    };
    let to = all
        .into_iter()
        .map(|own| (Obj::parse(own).unwrap(), to.clone()));
    let (to, reason) = (to.collect(), None);
    let change = match denied {
        true => Change::Tighten { to, reason },
        false => Change::Loosen { to, reason },
    };
    adopt(place, |_, _| Ok(vec![change]));
}

fn tie(place: &Place, own: &str, kinds: &[Relation], to: &str) {
    let [own, to] = [own, to].map(|own| Obj::parse(own).unwrap());
    let all: Vec<_> = kinds.iter().map(|kind| (*kind, to)).collect();
    adopt(place, |_, _| {
        Ok(relate(&mut world::fresh, own, None, &all)?)
    });
}

// 参照が出る所と指す先の組を、1行ずつ並べる
#[rustfmt::skip]
fn scene() -> Scene {
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    peers(&place, None);
    world::read_from_peer(&place, OPEN, None);
    let mut slots = Vec::new();
    let mut put = |of: &str, at: &str, to: &str| {
        // 並びの中の項目の名前は、点でつなぐ
        slots.push((of.into(), format!("/{at}"), at.replace("detail/", "").replace('/', "."), to.into()));
    };
    let claude = agent(&place, AGENT, "ai:claude");
    let judge = agent(&place, OTHER, "ai:claude").set("KBP_SOURCE", TURN);
    let known = |mark: &str| version(&place, None, mark, Impact::Normal);

    let k = known(MARK);
    let entry = first(&claude.ok("capture", &["--body", MARK], None));
    let tool = json!({"class": "tool", "title": MARK, "summary": MARK, "place": MARK}).to_string();
    let source = first(&claude.ok("source add", &[], Some(&tool)));
    let used = first(&claude.ok("capture", &["--body", "使う投入"], None));
    let taken = propose(&claude, "new", "採用した", json!({"basis": [used]}));
    judge.ok("proposal accept", &[&taken, "--expect", "1"], None);
    put(&used, "detail/used_in", &taken);

    // 箇所のあるもの、形の分からないもの、版のないもの、ない版、送れないTurnを含む会話も、指す対象で見る
    let pointed = [
        format!("{entry}#sec=見出し"),
        format!("{entry}/見出し"),
        source.replace("@1", ""),
        k.replace("@1", "@7"),
        taken.clone(),
        TURN.into(),
        DOC.into(),
        THREAD.into(),
    ];
    let refs: Vec<&str> = pointed.iter().map(|own| &**own).chain([OPEN, "wp:a"]).collect();
    let input = json!({"body": "広い投入", "refs": refs}).to_string();
    let writer = claude.clone().set("KBP_SOURCE", TURN);
    let holder = first(&writer.ok("capture", &[], Some(&input)));
    pointed.iter().take(7).for_each(|to| put(&holder, "detail/refs", to));
    put(&holder, "detail/source", TURN);
    let said = first(&writer.set("KBP_ACTOR", THREAD).ok("capture", &["--body", "会話の投入"], None));
    put(&said, "detail/source", TURN);
    put(&said, "detail/created_by", THREAD);

    let old = known("前の");
    world::supersede(&place, &k, &old);
    put(&old, "replaced_by", &k);
    let tied = known("つながる");
    use Relation::{Exception, General, Premise};
    tie(&place, &tied, &[Premise, General, Exception], &k);
    put(&tied, "detail/relations", &k);

    // 本文の元が送れなくなった知識を、人が緩めた形
    let based = world::write(&world::draft("元のある"), Ai::OPEN, &[&k]);
    let based = world::knows(&place, None, &based);
    let mut loosened = vec![based.clone()];
    let mut plans = |action: &str, mark: &str, more: Value, all: &[(&str, &str)]| {
        let own = propose(&claude, action, mark, more);
        all.iter().for_each(|(at, to)| put(&own, &format!("detail/{at}"), to));
        loosened.push(own.clone());
        own
    };
    plans("revise", "改める", json!({"target": k}), &[("target", &k), ("basis", &k)]);
    plans("new", "まとめる", json!({"replaces": [k]}), &[("replaces", &k)]);
    let more = json!({"target": based, "basis": [source, DOC]});
    let row = [("changes/5/before", &*k), ("changes/5/after", &source), ("basis", DOC)];
    plans("revise", "元を替える", more, &row);
    let more = json!({"target": known("終える"), "replaced_by": k});
    plans("retire", "", more, &[("changes/1/after", &k)]);
    // 取り消す根拠、外す関係、足す関係。足す根拠は、件数だけになる
    world::prove(&place, &tied, &[(&entry, Proof::Case, "", None)]);
    let mut ids = Vec::new();
    adopt(&place, |now, _| {
        let now = now.knowledge(Obj::parse(&tied).unwrap().id())?.unwrap();
        ids.extend([now.relations[0].0, now.evidence[0].0].map(|own| own.to_string()));
        Ok(Vec::new())
    });
    let more = json!({
        "target": tied, "remove_relations": [ids[0]], "cancel_evidence": [{"id": ids[1], "reason": "訳"}],
        "relations": [{"kind": "conflict", "ref": k}],
        "evidence": [{"ref": entry, "role": "origin", "depth": "unchecked"}],
    });
    let rows = [("changes/0/before", &*entry), ("changes/1/before", &k), ("changes/1/after", &k)];
    plans("link", "", more, &rows);

    // 判断と、その取り消しの発端
    let rows = [("decisions/0/source", TURN), ("decisions/0/withdrawn/source", TURN)];
    let own = plans("new", "決めた", json!({}), &rows);
    judge.ok("proposal accept", &[&own, "--expect", "1", "--decided-by", ADMIN], None);
    let waiting = place.with(&[]).ok("inbox", &PERSON, None);
    let record = &waiting["data"]["items"].as_array().unwrap().last().unwrap()["record"];
    let input = json!({"items": [{"record": record, "action": "cancel", "reason": "訳"}]});
    let args = [&PERSON[..], &["--source", TURN]].concat();
    place.with(&[]).ok("review", &args, Some(&input.to_string()));
    Scene {
        place,
        slots,
        closed: [k, entry, source, taken],
        loosened,
    }
}

impl Scene {
    fn close(&self) {
        peers(&self.place, Some("codex"));
        set(&self.place, &self.closed, true);
        set(&self.place, &self.loosened, false);
    }

    /// 参照を持っているもの。どれも `codex` が読める
    fn holders(&self) -> Vec<&str> {
        let mut all: Vec<&str> = self.slots.iter().map(|own| &*own.0).collect();
        all.dedup();
        all
    }

    fn shown(&self, reader: &str) -> Value {
        let (own, more) = match reader {
            "human" => (self.place.with(&[]), &PERSON[..]),
            "index" => (agent(&self.place, AUTOMATION, reader), &[][..]),
            _ => (agent(&self.place, AGENT, reader), &[][..]),
        };
        own.ok("show", &[&self.holders(), more].concat(), None)["data"]["items"].clone()
    }

    /// どの所にも、指す先が出ているか。伏せているなら、名前を、一度ずつ示しているか
    fn check(&self, reader: &str, hidden: bool, why: &str) {
        let shown = self.shown(reader);
        for (of, at, name, to) in &self.slots {
            let mut all = shown.as_array().unwrap().iter();
            let item = all.find(|own| own["ref"] == **of).unwrap();
            let own = item
                .pointer(at)
                .unwrap_or_else(|| panic!("{why} {at} {}", item["detail"]["changes"]));
            assert_eq!(
                own.to_string().contains(id(to)),
                !hidden,
                "{why} {at} {item}"
            );
            let names = item["hidden"].as_array().into_iter().flatten();
            let names: Vec<_> = names.map(|own| own.as_str().unwrap()).collect();
            // 取り消す根拠では、`changes.0.before.0.ref` のように、続きが付く
            let count = names.iter().filter(|own| own.starts_with(&**name)).count();
            assert_eq!(count > 0, hidden, "{why} {at} {names:?}");
            let once: std::collections::BTreeSet<_> = names.iter().collect();
            assert_eq!(once.len(), names.len(), "{why} {names:?}");
        }
    }
}

/// KBP-11。指す先を送れなくすれば伏せ、終わらせても伏せたままで、緩めれば、また出る。人、`index`、送れる相手には、いつも出る
#[test]
fn kbp_11_references_to_what_cannot_be_sent_are_hidden() {
    let own = scene();
    own.check("ai:codex", false, "初め");
    own.close();
    own.check("ai:codex", true, "送れない");
    let closed = own.shown("ai:codex");
    // 値を覚えていないものと、送れるものは、そのまま出る
    let mut all = closed.as_array().unwrap().iter();
    let holder = all.find(|own| own["title"] == "広い投入").unwrap();
    assert_eq!(holder["detail"]["refs"], json!([OPEN, "wp:a"]));
    for reader in ["ai:claude", "human", "index"] {
        own.check(reader, false, reader);
    }

    // 終わっても、伏せ方が変わらない
    let [k, entry, ..] = &own.closed;
    let k = Obj::parse(k).unwrap();
    adopt(&own.place, |_, _| {
        Ok(set_state(k.id(), State::Retired, None)?)
    });
    let args = [&[&**entry, "--reason", "訳"], &PERSON[..]].concat();
    own.place.with(&[]).ok("entry drop", &args, None);
    assert_eq!(own.shown("ai:codex"), closed);

    peers(&own.place, None);
    set(&own.place, &own.closed, false);
    own.check("ai:codex", false, "緩めた後");
}

/// 投入の1件を、日時を除いて返す
fn item(place: &Place, own: &str) -> Value {
    let got = agent(place, OTHER, "ai:codex").ok("show", &[own], None);
    let mut item = got["data"]["items"][0].clone();
    item.as_object_mut().unwrap().remove("updated_at");
    item["detail"].as_object_mut().unwrap().remove("created_at");
    item
}

/// 約束の次の束の例 `show.hidden-refs` と `show.hidden-thread` と、同じ中身
#[test]
fn hidden_names_are_shown_once_beside_the_heading() {
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    world::read_from_peer(&place, TURN, None);
    let own = agent(&place, AGENT, "ai:claude");
    let k = version(&place, None, "狭い", Impact::Normal);
    let input = json!({"body": "撮影日のない写真がある。", "refs": [k, "wp:goal/g-1"]});
    let linked = first(&own.ok("capture", &[], Some(&input.to_string())));
    let said = own.set("KBP_ACTOR", THREAD).set("KBP_SOURCE", TURN);
    let body = "一覧の色分けは、三つまでが見やすい。";
    let said = first(&said.ok("capture", &["--body", body], None));
    world::deny_codex(&place, ADMIN, &k);
    world::read_from_peer(&place, TURN, Some("codex"));
    let expected = |own: &str, body: &str, hidden: Value, refs: Value, by: Value| {
        json!({
            "ref": own, "status": "ok", "title": body.trim_end_matches('。'), "summary": null,
            "state": "unhandled", "version": null, "current_version": null, "changed": false,
            "rev": 1, "replaced_by": null, "ai": {"all": "allow", "except": {}}, "external": "none",
            "hidden": hidden,
            "detail": {"body": body, "refs": refs, "source": null, "created_by": by,
                       "used_in": null, "dropped_reason": null},
        })
    };
    let (refs, by) = (json!(["wp:goal/g-1"]), json!(AGENT));
    let wanted = expected(
        &linked,
        "撮影日のない写真がある。",
        json!(["refs"]),
        refs,
        by,
    );
    assert_eq!(item(&place, &linked), wanted);
    let names = json!(["source", "created_by"]);
    let wanted = expected(&said, body, names, json!([]), Value::Null);
    assert_eq!(item(&place, &said), wanted);
}

/// KBP-11。会話が書いた投入では、発端が同じ会話なら、書いた人も、発端と一緒に伏せるか返す。発端が別のものか、なければ、会話の全体で決める
#[test]
fn kbp_11_a_thread_that_wrote_an_entry_is_hidden_with_its_source() {
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    for own in [TURN, OPEN] {
        world::read_from_peer(&place, own, None);
    }
    let writer = agent(&place, THREAD, "ai:claude");
    let both = json!(["source", "created_by"]);
    let cases = [
        (Some(TURN), both.clone()),
        (Some(THREAD), both),
        // 送れないのは、別のTurnだけ
        (Some(OPEN), Value::Null),
        (Some("wp:goal/g-1"), json!(["created_by"])),
        (None, json!(["created_by"])),
    ];
    let made = cases.map(|(source, hidden)| {
        let own = source.map_or(writer.clone(), |own| writer.clone().set("KBP_SOURCE", own));
        let made = first(&own.ok("capture", &["--body", "話"], None));
        let shown = item(&place, &made);
        assert_eq!(shown["detail"]["created_by"], THREAD);
        assert_eq!(
            (&shown["detail"]["source"], &shown["hidden"]),
            (&json!(source), &Value::Null)
        );
        (made, source, hidden)
    });
    world::read_from_peer(&place, TURN, Some("codex"));
    for (own, source, hidden) in made {
        let shown = item(&place, &own);
        assert_eq!(shown["hidden"], hidden, "{source:?}");
        for (name, own) in [("source", json!(source)), ("created_by", json!(THREAD))] {
            let gone = hidden.to_string().contains(name);
            let own = if gone { Value::Null } else { own };
            assert_eq!(shown["detail"][name], own, "{source:?} {name}");
        }
        let got = writer.ok("show", &[&own], None);
        assert_eq!(got["data"]["items"][0]["detail"]["created_by"], THREAD);
    }
}

/// KBP-11。どの読む操作の返事にも、人向けの表示にも、送れない対象のIDと題が出ない。渡すのは、読めるものだけにする
#[test]
fn kbp_11_no_reading_operation_names_what_cannot_be_sent() {
    let own = scene();
    own.close();
    let codex = agent(&own.place, AGENT, "ai:codex");
    let (holders, based) = (own.holders(), &*own.loosened[0]);
    let input = plan("revise", "改める", json!({"target": based})).to_string();
    let mut calls: Vec<Vec<&str>> = [
        "entry list",
        "entry list --state used",
        "source list",
        "proposal list",
        "proposal list --action revise",
        "match --title 前の対象とつながるの対象と元のあるの対象",
        "proposal check --input -",
    ]
    .iter()
    .map(|own| own.split(' ').collect())
    .collect();
    for op in ["show", "resolve", "links"] {
        calls.push([&[op, based], &holders[..]].concat());
    }
    calls.push(vec!["proposal", "template", "--target", based]);
    // `show` と同じ中身なので、参照の出る所の多いものだけにする
    let plans = holders.iter().rev().take(2);
    calls.extend(plans.map(|own| vec!["proposal", "show", own]));
    let mut hidden: Vec<&str> = own.closed.iter().map(|own| id(own)).collect();
    hidden.extend([TURN, id(DOC), MARK]);
    let mut names = Vec::new();
    for args in &calls {
        for json in [&["--json"][..], &[]] {
            let out = codex.run(&[args, json].concat(), Some(input.as_bytes()));
            assert_eq!(out.code, 0, "{args:?} {}", out.stderr);
            let told = out.stdout.clone() + &out.stderr;
            for own in &hidden {
                assert!(
                    !told.contains(own) && !input.contains(own),
                    "{args:?} {own} {told}"
                );
            }
            // 件数も、検査の文では示さない
            assert!(
                !told.contains("示していない対象は") && !told.contains("--for"),
                "{told}"
            );
            if !json.is_empty() && args[..2] != ["proposal", "show"] {
                names.push((args[..2].join(" "), out.json()));
            }
        }
    }
    let found = |op: &str| &names.iter().find(|own| own.0 == op).unwrap().1["data"];
    assert_eq!(found("proposal template")["hidden"], json!(["basis"]));
    let all = found("proposal list")["items"].as_array().unwrap();
    let gone = all
        .iter()
        .filter(|own| own["hidden"] == json!(["target"]) && own["target"].is_null());
    assert_eq!(gone.count(), 1);
    let (_, got) = names
        .iter()
        .find(|own| own.0.starts_with("resolve"))
        .unwrap();
    let all = got["data"]["items"].as_array().unwrap();
    let old = all.iter().find(|own| own["state"] == "superseded").unwrap();
    assert_eq!(
        (&old["replaced_by"], &old["hidden"]),
        (&Value::Null, &json!(["replaced_by"]))
    );
}
