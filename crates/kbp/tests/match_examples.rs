//! 知識に付ける照合例を、実際のコマンドで足し、外し、読む。一つずつの条件は `kbp-rules`、無作為の列と、途中の停止は `kbp-store` の
//! 試験で確かめる。

mod common;

use common::world::{self, ADMIN, AGENT, OTHER, deny_codex, plan, propose};
use common::{Caller, Place};
use serde_json::{Value, json};

const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];
const TURN: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=1";

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    place
}

fn agent<'a>(place: &'a Place, who: &str, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", who), ("KBP_FOR", reader)])
}

/// 本人として、出して採用し、変わった知識を返す
fn adopt(place: &Place, action: &str, mark: &str, more: Value) -> String {
    let args = [&["--accept"][..], &PERSON].concat();
    let input = plan(action, mark, more).to_string();
    let made = place.with(&[]).ok("proposal add", &args, Some(&input));
    made["data"]["items"][1]["ref"].as_str().unwrap().into()
}

/// `show` の返す例の、側と文
fn shown(own: &Caller, known: &str) -> Vec<(String, String)> {
    let all = item(own, known)["detail"]["examples"].clone();
    let text = |own: &Value| own.as_str().unwrap().to_owned();
    let all = all.as_array().into_iter().flatten();
    all.map(|own| (text(&own["kind"]), text(&own["text"])))
        .collect()
}

fn item(own: &Caller, known: &str) -> Value {
    own.ok("show", &[known], None)["data"]["items"][0].clone()
}

/// 例のID
fn id(own: &Caller, known: &str, text: &str) -> String {
    let all = item(own, known)["detail"]["examples"].clone();
    let mut all = all.as_array().unwrap().iter();
    let found = all.find(|own| own["text"] == text).unwrap();
    found["id"].as_str().unwrap().into()
}

fn pairs(all: &[(&str, &str)]) -> Vec<(String, String)> {
    all.iter().map(|own| (own.0.into(), own.1.into())).collect()
}

/// 方法の、足りない項目
fn method(more: Value) -> Value {
    let mut own = json!({"kind": "方法", "works": ["修正"], "not_when": "ほかの場面",
                         "topics": ["撮影日"], "show": ["撮影日を直す"], "hide": ["画面を直す"]});
    own.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    own
}

/// `new` の例は、採用で知識に付く。`example add` は、エージェントが一人で足せ、版は上がらず、更新番号が上がる
#[test]
fn examples_are_kept_with_the_knowledge() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let k = adopt(&place, "new", "一", method(json!({})));
    let first = [("show", "撮影日を直す"), ("hide", "画面を直す")];
    assert_eq!(shown(&own, &k), pairs(&first));
    let args = [&*k, "--show", "撮影日を調べる", "--show", "日付の撮影日"];
    let done = own.ok("example add", &args, None);
    let items = &done["data"]["items"];
    assert_eq!(
        (&items[0]["made"], &items[1]["ref"]),
        (&json!(true), &json!(k))
    );
    assert_eq!(items[1]["rev"], 2);
    let more = [("show", "撮影日を調べる"), ("show", "日付の撮影日")];
    let all = [&first[..], &more].concat();
    assert_eq!(shown(&own, &k), pairs(&all));
    let made = items[0]["ref"].as_str().unwrap();
    let whole = own.ok("proposal show", &[made], None);
    let after = json!([{"kind": "show", "text": "撮影日を調べる"}, {"kind": "show", "text": "日付の撮影日"}]);
    let change = json!([{"field": "examples", "before": [], "after": after}]);
    assert_eq!(whole["data"]["changes"], change);
    // 知識の改訂では、そのまま残る
    let more = json!({"target": k, "topics": ["撮影日"]});
    let two = adopt(
        &place,
        "revise",
        "二",
        method(more)
            .as_object()
            .map(|own| {
                let mut own = own.clone();
                own.retain(|name, _| name != "show" && name != "hide");
                own.into()
            })
            .unwrap(),
    );
    assert_eq!(shown(&own, &two), pairs(&all));

    for (args, code) in [
        (&[&*two][..], "invalid_input"),
        (&[&two, "--show", "撮影日を直す"], "invalid_input"),
        (&[&two, "--hide", "撮影日を直す"], "invalid_input"),
        (&[&two, "--show", "一\n二"], "invalid_input"),
        (&[&k, "--show", "前の版を指す"], "conflict"),
        (
            &[
                "kbp:knowledge/01QAP30VM0NM418HTA2QJPQM4A@1",
                "--show",
                "ない",
            ],
            "not_found",
        ),
    ] {
        own.refused("example add", args, None, code);
    }
    // `new` と `link` のほかでは書けず、ひな形には、書ける項目が並ぶ
    let input = plan("revise", "三", json!({"target": two, "show": ["例"]})).to_string();
    own.refused("proposal add", &[], Some(&input), "invalid_input");
    let args = ["--target", &two, "--action", "link"];
    let text = own.ok("proposal template", &args, None)["data"]["text"].to_string();
    for name in ["show: []", "hide: []", "remove_examples: []"] {
        assert!(text.contains(name), "{text}");
    }
}

/// 外すのは別の人が決め、影響が「大」の知識の、出るべき例なら、人が決める。方法には、一つずつは残す
#[test]
fn removing_an_example_needs_another_judge() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let other = agent(&place, OTHER, "ai:claude");
    let hides = json!({"impact": "大", "hide": ["画面を直す", "検索を直す"]});
    let k = adopt(&place, "new", "一", method(hides));
    let [show, hide] = ["撮影日を直す", "画面を直す"].map(|text| id(&own, &k, text));
    let cut = |more: Value| plan("link", "", more).to_string();
    let last = cut(json!({"target": k, "remove_examples": [show]}));
    own.refused("proposal add", &[], Some(&last), "invalid_input");
    let input = cut(json!({"target": k, "remove_examples": [hide]}));
    own.refused("proposal add", &["--accept"], Some(&input), "not_permitted");

    let made = propose(
        &own,
        "link",
        "",
        json!({"target": k, "remove_examples": [hide]}),
    );
    let got = own.ok("proposal show", &[&made], None);
    assert_eq!(got["data"]["needed"], "other");
    let gone = json!([{"id": hide, "kind": "hide", "text": "画面を直す"}]);
    let change = json!([{"field": "examples", "before": gone, "after": []}]);
    assert_eq!(got["data"]["changes"], change);
    other.ok("proposal accept", &[&made, "--expect", "1"], None);
    // もう外したので、同じ案は採用できない
    let again = json!({"target": k, "remove_examples": [hide]});
    own.refused("proposal add", &[], Some(&cut(again)), "not_found");

    let swap = json!({"target": k, "show": ["撮影日の並べ替え"], "remove_examples": [show]});
    let made = propose(&own, "link", "", swap);
    let got = own.ok("proposal show", &[&made], None);
    let why = (&got["data"]["needed"], &got["data"]["why"]);
    assert_eq!(why, (&json!("person"), &json!("high_impact")));
    other.refused(
        "proposal accept",
        &[&made, "--expect", "1"],
        None,
        "needs_person",
    );
    let inbox = place.with(&[]).ok("inbox", &PERSON, None);
    let first = &inbox["data"]["items"][0];
    let both = (&first["before"], &first["after"]);
    assert_eq!(
        both,
        (&json!("show 撮影日を直す"), &json!("show 撮影日の並べ替え"))
    );
}

/// 例のない知見は、先に例を足してから、方法に変える
#[test]
fn a_finding_needs_examples_to_become_a_method() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let k = adopt(&place, "new", "一", json!({"topics": ["撮影日"]}));
    let mut more = method(json!({"target": k}));
    for name in ["show", "hide"] {
        more.as_object_mut().unwrap().remove(name);
    }
    let input = plan("revise", "二", more).to_string();
    let error = own.refused("proposal add", &[], Some(&input), "invalid_input");
    let missing: Vec<_> = error["missing"]
        .as_array()
        .unwrap()
        .iter()
        .map(|own| &own["field"])
        .collect();
    assert_eq!(missing, ["show", "hide"]);
    assert_eq!(error["next"], json!(["example add"]));
    own.ok(
        "example add",
        &[&k, "--show", "撮影日を直す", "--hide", "画面を直す"],
        None,
    );
    own.ok("proposal add", &[], Some(&input));
}

/// KBP-32。代理の記録を取り消すと、足した例を外し、外した例を、同じIDで戻す。足した例が、もうほかで外されていれば、戻さない
#[test]
fn kbp_32_cancelling_puts_the_examples_back() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let hides = json!({"hide": ["画面を直す", "検索を直す"]});
    let k = adopt(&place, "new", "一", method(hides));
    let before = item(&own, &k)["detail"]["examples"].clone();
    let hide = id(&own, &k, "画面を直す");
    let record = |more: Value| {
        let made = propose(&own, "link", "", more);
        let args = [
            &*made,
            "--expect",
            "1",
            "--decided-by",
            ADMIN,
            "--source",
            TURN,
        ];
        own.ok("proposal accept", &args, None);
        let got = own.ok("proposal show", &[&made], None);
        got["data"]["decisions"][0]["record"].clone()
    };
    let cancel = |record: Value| {
        let all = json!({"items": [{"record": record, "action": "cancel", "reason": "まだ決めていない"}]});
        place
            .with(&[])
            .ok("review", &PERSON, Some(&all.to_string()))
    };
    let swap = json!({"target": k, "hide": ["並べ方を直す"], "remove_examples": [hide]});
    let one = record(swap);
    assert_eq!(shown(&own, &k).len(), 3);
    let done = cancel(one);
    assert_eq!(done["warnings"], json!([]));
    assert_eq!(item(&own, &k)["detail"]["examples"], before);

    let one = record(json!({"target": k, "hide": ["並べ方を直す"]}));
    let two = id(&own, &k, "並べ方を直す");
    record(json!({"target": k, "remove_examples": [two]}));
    let done = cancel(one);
    assert_eq!(done["warnings"][0]["code"], "not_restored");
    assert!(
        done["warnings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("照合例")
    );
}

/// KBP-10、11。例の文の値は、足した変更案の版の値。送れない相手には、`show` で件数も示さず、外す案は、書くときは「ない」、採用では
/// 「送れない」とする
#[test]
fn kbp_11_a_withheld_example_is_left_out() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let codex = agent(&place, OTHER, "ai:codex");
    let k = adopt(&place, "new", "一", method(json!({})));
    let done = own.ok(
        "example add",
        &[&k, "--hide", "目印の文", "--hide", "目印の文の二"],
        None,
    );
    let plan_of = done["data"]["items"][0]["ref"].as_str().unwrap();
    deny_codex(&place, ADMIN, plan_of);
    let args = [&[&*k][..], &PERSON].concat();
    let all = place.with(&[]).ok("show", &args, None);
    let all = &all["data"]["items"][0]["detail"]["examples"];
    let third = (all.as_array().unwrap().len(), &all[2]["text"]);
    assert_eq!(third, (4, &json!("目印の文")));
    let two = &all[2]["id"];
    let first = [("show", "撮影日を直す"), ("hide", "画面を直す")];
    assert_eq!(shown(&codex, &k), pairs(&first));
    let whole = item(&codex, &k);
    assert_eq!(whole["hidden"], json!(["examples"]));
    assert!(!whole.to_string().contains("目印"));
    // 会話の値のファイルがなければ、知識だけを元に挙げても文の不可が引き継がれないので、伏せて、名前を示す
    assert_eq!(item(&own, &k)["hidden"], json!(["examples"]));

    let cut = json!({"target": k, "remove_examples": [two]});
    let input = plan("link", "", cut.clone()).to_string();
    codex.refused("proposal add", &[], Some(&input), "not_found");
    let made = propose(&own, "link", "", cut);
    codex.refused(
        "proposal accept",
        &[&made, "--expect", "1"],
        None,
        "withheld",
    );
    let got = codex.ok("proposal show", &[&made], None);
    assert_eq!(got["data"]["changes"][0]["before"][0]["text"], Value::Null);
    assert_eq!(got["data"]["hidden"], json!(["changes.0.before.0.text"]));
    // 出した変更案を緩めれば、見える
    let args = [&[plan_of, "--ai", "allow"][..], &PERSON].concat();
    place.with(&[]).ok("visibility", &args, None);
    assert_eq!(shown(&codex, &k).len(), 4);
}

/// 本人が、同義語を足し、その変更案だけを codex に送れなくする
fn hidden_synonym(place: &Place, topic: &str, word: &str) {
    let input = json!([{"topic": topic, "add": [word]}]);
    let input = plan("words", "", json!({"words": input})).to_string();
    let args = [&["--accept"][..], &PERSON].concat();
    let done = place.with(&[]).ok("proposal add", &args, Some(&input));
    deny_codex(
        place,
        ADMIN,
        done["data"]["items"][0]["ref"].as_str().unwrap(),
    );
}

/// KBP-11。足した例の印は、書き手に見えるものだけで決まる。送れない同義語を、文を変えながら言い当てられない
#[test]
fn kbp_11_a_mark_does_not_tell_a_hidden_synonym() {
    let place = place();
    let codex = agent(&place, OTHER, "ai:codex");
    let k = adopt(&place, "new", "一", json!({"topics": ["撮影日"]}));
    hidden_synonym(&place, "撮影日", "撮った日");
    let marks = || item(&codex, &k)["detail"]["marks"].clone();
    let own = agent(&place, AGENT, "ai:claude");
    codex.ok("example add", &[&k, "--show", "撮影日の件"], None);
    own.ok("example add", &[&k, "--show", "撮った日を直す"], None);
    assert_eq!(marks(), json!([]));
    let done = codex.ok("example add", &[&k, "--show", "撮った日の件"], None);
    assert_eq!(
        (&done["warnings"], marks()),
        (&json!([]), json!(["example"]))
    );
    let args = [&k, "--kind", "example", "--reason", "確かめた"];
    codex.ok("mark clear", &args, None);
    // 書き手でない人が採用しても、書き手に見えないもののことは、印から分からない
    let more = json!({"target": k, "show": ["撮った日を読む"]});
    let made = propose(&codex, "link", "", more);
    let args = [&[&*made, "--expect", "1"][..], &PERSON].concat();
    place.with(&[]).ok("proposal accept", &args, None);
    assert_eq!(marks(), json!(["example"]));
}

/// KBP-11。例を足すだけなら、送れない例が外れていても断らず、送れない例があっても、断る件数は変わらない
#[test]
fn kbp_11_the_number_of_hidden_examples_is_not_told() {
    let place = place();
    let own = agent(&place, AGENT, "ai:claude");
    let codex = agent(&place, OTHER, "ai:codex");
    let k = adopt(&place, "new", "一", json!({"topics": ["撮影日"]}));
    let add = |own: &Caller, mark: &str, count: usize| {
        let texts: Vec<_> = (0..count).map(|n| format!("{mark}{n}")).collect();
        let args = texts.iter().flat_map(|own| ["--show", own]);
        let args: Vec<_> = [&*k].into_iter().chain(args).collect();
        own.call("example add", &args, None)
    };
    let done = add(&own, "外れている文", 7);
    deny_codex(
        &place,
        ADMIN,
        done["data"]["items"][0]["ref"].as_str().unwrap(),
    );
    assert_eq!(add(&codex, "撮影日の", 20)["ok"], true);
    let error = &add(&codex, "撮影日その", 1)["error"];
    assert_eq!(error["code"], "invalid_input", "{error}");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("件数が多すぎる")
    );
    assert_eq!(shown(&codex, &k).len(), 20);
}

/// KBP-11。送れない版を指す関係との重なりは、断る理由にしない
#[test]
fn kbp_11_a_relation_to_a_hidden_version_is_not_told() {
    let place = place();
    let codex = agent(&place, OTHER, "ai:codex");
    let [k, old] = ["一", "二"].map(|own| adopt(&place, "new", own, json!({})));
    let tie = |to: &str| json!({"target": k, "relations": [{"kind": "前提", "ref": to}]});
    adopt(&place, "link", "", tie(&old));
    let new = adopt(&place, "revise", "三", json!({"target": old}));
    let check = || {
        let input = plan("link", "", tie(&new)).to_string();
        let done = codex.ok("proposal check", &[], Some(&input));
        done["data"]["checks"][0]["ok"].clone()
    };
    assert_eq!(check(), false);
    deny_codex(&place, ADMIN, &old);
    world::loosen(&place, &new);
    assert_eq!(check(), true);
}
