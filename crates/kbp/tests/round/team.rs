//! B　エージェント二人（甲は claude、乙は codex）と人の案件。代役のWMHとACZにつなぐ。行の「場面」は、`docs/design.md` 12章の番号。
//!
//! 前半：投入と採用 → 失敗が100件 → 二人の改訂 → 人の判断と代理の記録。
//! 後半：投入と採用 → WMHの文書を codex に送れなくする → 受入の取り消しと見直し → 控えから戻す → ほかの製品が追い付く。

use serde_json::{Value, json};

use crate::common::Place;
use crate::common::world::{ADMIN, AGENT, AUTOMATION, OTHER};
use crate::peers::{DOC, World, report};
use crate::who::{Who, fill, made, refs, rows, text};

const TALK: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A";
const DOC_TITLE: &str = "撮影した場所の扱いの覚書";
const DOC_BODY: &str = "写真の中の位置の記録から、住んでいる所が分かる。";
const TITLE: &str = "撮影場所の記録は消してから配る";
const SUMMARY: &str = "配る写真には、緯度と経度を残さない";
const EXCEPTION: &str = "社内だけで見る写真は、残してよい";
const BODY: &str = "書き出しの前に、位置の項目を消す。";
const BY_FIRST: &str = "消えたかは、一枚で確かめる。";
const BY_SECOND: &str = "動画の撮影場所も、同じに消す。";
const AFTER: &str = "受入が取り消されたので、消し方は確かめ直す。";
const DRAFT: &str = "まだ誰も認めていない下書き";
const WORK: &str = "位置情報を含む写真を配る";

struct Team<'a> {
    person: Who<'a>,
    claude: Who<'a>,
    codex: Who<'a>,
}

/// 投入から、人の判断と代理の記録の確かめまで
pub fn from_capture_to_judgement() {
    let place = Place::new();
    World::new(&place, (DOC_TITLE, DOC_BODY));
    let team = team(&place);
    let first = adopted(&team);
    let many = piled(&team, &first);
    let both = both_revised(&team, &many);
    judged(&team, &both);
}

/// WMHの文書を送れなくする所から、控えから戻してほかの製品が追い付くまで
pub fn from_restriction_to_catching_up() {
    let place = Place::new();
    let world = World::new(&place, (DOC_TITLE, DOC_BODY));
    let team = team(&place);
    let first = adopted(&team);
    let kept = hidden(&team, &world, &first);
    restored(&team, &kept);
}

/// WMHにつないだ領域を、人が作り、エージェントを二人足す
fn team(place: &Place) -> Team<'_> {
    let args = ["--admin", ADMIN, "--automation", AUTOMATION];
    place.with(&[]).ok("init", &args, None);
    let person = Who::new(place.with(&[("KBP_FOR", "human")]), ADMIN);
    for agent in [AGENT, OTHER] {
        person.send("actor add", &[], &json!({"actor": agent}));
    }
    let agent =
        |actor, reader| Who::new(place.with(&[("KBP_ACTOR", actor), ("KBP_FOR", reader)]), "");
    let mut claude = agent(AGENT, "ai:claude");
    claude.own = claude.own.set("KBP_SOURCE", &format!("{TALK}#turn=1"));
    let codex = agent(OTHER, "ai:codex");
    Team {
        person,
        claude,
        codex,
    }
}

/// 一覧にある参照と更新番号で、採用する。知識の参照を返す
fn accept(by: &Who, proposal: &str, more: &[&str]) -> String {
    let listed = by.ok("proposal list", &[]);
    let row = rows(&listed["data"]["items"])
        .iter()
        .find(|own| own["ref"] == proposal);
    let rev = row.unwrap_or_else(|| panic!("一覧にない: {listed}"))["rev"].to_string();
    let args = [&[proposal, "--expect", &rev][..], more].concat();
    made(&by.ok("proposal accept", &args), "knowledge")
}

/// ひな形を直して、変更案を出し、参照を返す
fn revision(by: &Who, target: &str, edit: impl FnOnce(String) -> String) -> String {
    let template = by.ok("proposal template", &["--target", target]);
    let own = fill(&text(&template["data"]["text"]), "about", "内容を直す");
    let own = edit(fill(&own, "reason", "使って分かったため"));
    made(
        &by.done("proposal add", &["--file", "-"], Some(&own)),
        "proposal",
    )
}

/// 甲が会話を発端に投入し、WMHの文書と報告を根拠に出し、乙が採用する
fn adopted(team: &Team) -> String {
    let Team { claude, codex, .. } = team;
    let body = "写真を配ったら、地図で家が分かると言われた";
    let entry = made(&claude.ok("capture", &["--body", body]), "entry");
    let new = json!({
        "action": "new", "kind": "方法", "support": "確認済み", "impact": "大", "reason": "配った後に指摘されたため",
        "title": TITLE, "summary": SUMMARY, "body": BODY, "exceptions": [EXCEPTION], "works": ["公開"],
        "topics": ["位置情報"], "cues": ["配る"], "applies_when": "写真を人に渡すとき", "not_when": "手元で見るとき",
        "checked_scope": "架空の写真で確かめた", "show": [WORK], "hide": ["動画の字幕を直す"], "basis": [entry],
        "evidence": [
            {"ref": format!("{DOC}@1"), "role": "由来", "depth": "原文と照合", "excerpt": DOC_BODY},
            {"ref": report(0), "role": "事例", "depth": "原文と照合"},
        ],
    });
    let proposal = made(&claude.send("proposal add", &[], &new), "proposal");
    claude.refused(
        "proposal accept",
        &[&proposal, "--expect", "1"],
        "not_permitted",
    );
    accept(codex, &proposal, &[])
}

/// 場面3：失敗が100件になっても、渡す要点は一つで、根拠は全部たどれる
fn piled(team: &Team, first: &str) -> String {
    let claude = &team.claude;
    let point = |got: &Value| {
        let items = rows(&got["data"]["items"]).iter();
        items
            .map(|own| (text(&own["ref"]), text(&own["summary"])))
            .collect::<Vec<_>>()
    };
    let before = point(&claude.ok("match", &["--title", WORK]));
    assert_eq!(before, [(first.into(), SUMMARY.into())]);
    for numbers in [1..51, 51..100] {
        let proofs =
            numbers.map(|no| json!({"ref": report(no), "role": "事例", "depth": "原文と照合"}));
        let link = json!({"action": "link", "target": first, "about": "失敗の事例", "reason": "同じ失敗のため",
                          "evidence": proofs.collect::<Vec<_>>()});
        claude.send("proposal add", &["--accept"], &link);
    }
    assert_eq!(point(&claude.ok("match", &["--title", WORK])), before);
    let all = claude.ok("open", &[first, "--level", "4", "--all"]);
    assert_eq!(rows(&all["data"]["parts"][0]["items"]).len(), 101, "{all}");
    first.into()
}

/// 場面8：二人が同じ版を直しても、片方が黙って消えない
fn both_revised(team: &Team, first: &str) -> String {
    let Team { claude, codex, .. } = team;
    let add = |line: &'static str| move |own: String| own.replace(BODY, &format!("{BODY}{line}"));
    let by_first = revision(claude, first, add(BY_FIRST));
    let by_second = revision(codex, first, add(BY_SECOND));
    let second = accept(codex, &by_first, &[]);
    let error = claude.refused(
        "proposal accept",
        &[&by_second, "--expect", "1"],
        "conflict",
    );
    assert_eq!(error["next"], json!(["proposal revise"]), "{error}");

    // 断りの `next` のとおりに、今の版のひな形から直す
    let template = codex.ok("proposal template", &["--target", &second]);
    let own = fill(&text(&template["data"]["text"]), "about", "内容を直す");
    let own = add(BY_SECOND)(fill(&own, "reason", "今の版に合わせる"));
    let revised = codex.done("proposal revise", &[&by_second, "--file", "-"], Some(&own));
    let third = accept(claude, &made(&revised, "proposal"), &[]);
    let read = claude.ok("open", &[&third, "--level", "5"])["data"].to_string();
    assert!(
        read.contains(BY_FIRST) && read.contains(BY_SECOND),
        "{read}"
    );
    third
}

/// 影響が大きい知識を弱める案は、人の番になる。会話の返事を甲が代わりに記録し、本人が確かめる
fn judged(team: &Team, now: &str) {
    let Team {
        person,
        claude,
        codex,
    } = team;
    let weaker = revision(claude, now, |own| {
        own.replace(&format!("- {EXCEPTION}\n"), "")
    });
    codex.refused(
        "proposal accept",
        &[&weaker, "--expect", "1"],
        "needs_person",
    );

    let inbox = person.ok("inbox", &[]);
    let item = &inbox["data"]["items"][0];
    assert_eq!(
        (&item["ref"], &item["why"]),
        (&json!(weaker), &json!("high_impact")),
        "{inbox}"
    );
    let (rev, said) = (item["rev"].to_string(), format!("{TALK}#turn=2"));
    let args = [
        &*weaker,
        "--expect",
        &rev,
        "--decided-by",
        ADMIN,
        "--source",
        &said,
    ];
    let recorder = Who::new(claude.own.clone().unset("KBP_SOURCE"), "");
    recorder.ok("proposal accept", &args);

    let inbox = person.ok("inbox", &[]);
    let item = &inbox["data"]["items"][0];
    assert_eq!(item["kind"], "proxy_review", "{inbox}");
    let review = json!({"items": [{"record": item["record"], "action": "confirm"}]});
    person.send("review", &["--for", "human"], &review);
    assert_eq!(person.ok("inbox", &[])["data"]["items"], json!([]));
}

/// codex に送れない相手への返事に、どこにも出ないことを見る文字
fn secrets() -> Vec<String> {
    let all = [DOC_TITLE, DOC_BODY, TITLE, SUMMARY, EXCEPTION, BODY, AFTER];
    all.map(String::from).to_vec()
}

/// `after` の後の変化を、`more.next` で最後まで読む。対象の参照と、読み終えた位置
fn changes(by: &Who, after: &str) -> (Vec<String>, String) {
    let (mut all, mut next) = (Vec::new(), json!(after));
    let mut position = String::new();
    while let Some(after) = next.as_str() {
        let got = by.ok("changes", &["--after", after]);
        all.extend(refs(&got["data"]["items"]));
        position = text(&got["data"]["position"]);
        next = got["more"]["next"].clone();
    }
    (all, position)
}

/// 場面9：codex の読む操作を一通り呼び、知識が件数のほかに何も出ないことを見る
fn unseen(codex: &Who, knowledge: &str, after: &str) {
    // 参照を渡さない操作には、知識のIDも出ない
    let id = knowledge.split(['/', '@']).nth(1).unwrap();
    let clean = |got: Value| {
        assert!(!got.to_string().contains(id), "{got}");
        got
    };
    let found = clean(codex.ok("match", &["--title", WORK]));
    assert_eq!(
        (&found["data"]["items"], &found["more"]["withheld"]),
        (&json!([]), &Value::Null)
    );
    let found = clean(codex.ok("search", &["位置情報", "--all"]));
    let none = &found["data"]["knowledge"]["items"];
    assert_eq!(
        (none, &found["more"]["withheld"]),
        (&json!([]), &Value::Null)
    );
    let found = clean(codex.ok("search", &["覚書", "--in", "documents"]));
    assert_eq!(found["data"]["documents"]["items"], json!([]), "{found}");
    codex.refused("open", &[knowledge], "withheld");
    codex.ok("show", &[knowledge]);
    clean(codex.call("links", &[DOC], None));
    clean(codex.ok("links", &[&report(0)]));
    clean(codex.ok("entry list", &[]));
    clean(codex.ok("proposal list", &[]));
    clean(codex.call("inbox", &[], None));
    let (changed, _) = changes(codex, after);
    assert!(changed.iter().all(|own| !own.contains(id)), "{changed:?}");
}

/// 人がWMHの文書を codex に送れなくする。戻すかの問いと、受入の取り消し後の見直し。控えの番号、ほかの製品の読んだ位置、
/// 控えた時の知識を返す
fn hidden(team: &Team, world: &World, now: &str) -> (String, String, String) {
    let Team {
        person,
        claude,
        codex,
    } = team;
    // 場面9：未採用の案は、書いた本人の照合と検索にも出ない
    let draft = json!({"action": "new", "kind": "知見", "support": "仮説", "impact": "通常", "reason": "下書き",
                       "title": DRAFT, "summary": DRAFT, "body": DRAFT, "applies_when": "下書き",
                       "checked_scope": "なし", "topics": ["位置情報"]});
    claude.send("proposal add", &[], &draft);
    for (op, args) in [
        ("match", ["--title", WORK]),
        ("search", ["位置情報", "--all"]),
    ] {
        let got = claude.ok(op, &args).to_string();
        assert!(!got.contains(DRAFT), "{got}");
    }
    let backup = person.ok("backup create", &[]);
    let backup = text(&backup["data"]["backup"]["id"]);
    person.ok("sync", &[]);
    let found = codex.ok("search", &["覚書", "--in", "documents"]);
    assert_eq!(
        refs(&found["data"]["documents"]["items"]),
        [format!("{DOC}@1")]
    );
    let position = |by: &Who| text(&by.ok("changes", &[])["data"]["position"]);
    let product = Who::new(person.own.clone().set("KBP_FOR", "index"), AUTOMATION);
    let (seen, followed) = (position(codex), position(&product));

    world.set(
        DOC,
        "ai",
        json!({"all": "allow", "except": {"codex": "deny"}}),
        "visibility",
    );
    let mut codex = Who::new(codex.own.clone(), "");
    codex.hidden = secrets();
    unseen(&codex, now, &seen);
    assert_eq!(
        refs(&claude.ok("match", &["--title", WORK])["data"]["items"]),
        [now]
    );

    // 影響が大きいので、戻すかは人に尋ねる。緩めるのは、代わりにも記録できない
    let inbox = person.ok("inbox", &[]);
    let item = &inbox["data"]["items"][0];
    assert_eq!(item["why"], "hidden_high_impact", "{inbox}");
    let (restore, rev) = (text(&item["ref"]), item["rev"].to_string());
    let args = [&*restore, "--expect", &rev];
    claude.refused("proposal accept", &args, "needs_person");
    let said = format!("{TALK}#turn=3");
    let proxy = [&args[..], &["--decided-by", ADMIN, "--source", &said]].concat();
    let recorder = Who::new(claude.own.clone().unset("KBP_SOURCE"), "");
    recorder.refused("proposal accept", &proxy, "needs_person");
    let keep = json!({"reason": "codex には送らないままにする"});
    person.send(
        "proposal reject",
        &[&args[..], &["--for", "human"]].concat(),
        &keep,
    );

    // 場面7（一覧は後の版）：報告の受入が取り消されると、印が付く
    world.set(&report(0), "state", json!("returned"), "state");
    let shown = claude.ok("show", &[now]);
    let marks = &shown["data"]["items"][0]["detail"]["marks"];
    assert_eq!(*marks, json!(["scope", "source_changed"]), "{shown}");
    let proofs = claude.ok("open", &[now, "--level", "4", "--all"]);
    let proof = rows(&proofs["data"]["parts"][0]["items"]).iter();
    let proof: Vec<_> = proof.filter(|own| own["now"] == "changed").collect();
    assert_eq!(proof.len(), 1, "{proofs}");
    let cancel = format!("[\"{} | 受入の取り消し\"]", text(&proof[0]["id"]));
    let proposal = revision(claude, now, |own| {
        let own = own.replace(BODY, &format!("{BODY}{AFTER}"));
        fill(&own, "cancel_evidence", &cancel)
    });
    let fifth = accept(person, &proposal, &["--for", "human"]);
    person.ok("mark clear", &[&fifth, "--reason", "根拠を外して直した"]);
    unseen(&codex, &fifth, &seen);
    (backup, followed, now.into())
}

/// 場面10と、ほかの製品の追い付き：控えから戻しても、厳しくした値が残る
fn restored(team: &Team, (backup, followed, kept): &(String, String, String)) {
    let Team {
        person,
        claude,
        codex,
    } = team;
    let product = Who::new(person.own.clone().set("KBP_FOR", "index"), AUTOMATION);
    // 厳しくした時の版の値が、変化に出る（後から作った版は、初めから厳しいので、変化ではない）
    // 変更案の状態の変化から、書いた会話が分かる
    let states = product.ok("changes", &["--after", followed, "--type", "state"]);
    let mut wrote = rows(&states["data"]["items"]).iter();
    let talk = format!("{TALK}#turn=1");
    assert!(wrote.any(|own| own["source"] == talk), "{states}");
    let (changed, followed) = changes(&product, followed);
    assert!(changed.contains(kept), "{changed:?}");
    let resolved = product.ok("resolve", &[kept]);
    assert_eq!(
        resolved["data"]["items"][0]["ai"]["except"]["codex"],
        "deny"
    );

    person.ok("backup restore", &["--backup", backup, "--for", "human"]);
    let got = claude.ok("match", &["--title", WORK]);
    let old = refs(&got["data"]["items"]).remove(0);
    assert_eq!(old, *kept, "控えの版に戻る");
    let mut codex = Who::new(codex.own.clone(), "");
    codex.hidden = secrets();
    let seen = text(&codex.ok("changes", &[])["data"]["position"]);
    unseen(&codex, &old, &seen);

    product.refused("changes", &["--after", &followed], "resync");
    let again = text(&product.ok("changes", &[])["data"]["position"]);
    let entry = made(
        &claude.ok("capture", &["--body", "戻した後の気づき"]),
        "entry",
    );
    person.ok("visibility", &[&entry, "--ai", "allow,codex=deny"]);
    let caught = product.ok("changes", &["--after", &again]);
    assert_eq!(refs(&caught["data"]["items"]), [&*entry], "{caught}");
}
