//! 人の番の一覧（`inbox`）。縮め方の細かい所は、`kbp` の中の試験で確かめる。

mod common;

use common::example::{example, replaced, same};
use common::world::{
    self, ADMIN, AGENT, OTHER, add, deny_codex, draft, knows, plan, propose, version, write,
};
use common::{Caller, Place};
use kbp_rules::knowledge::{Draft, Impact};
use kbp_rules::visibility::{Ai, Permit};
use serde_json::{Value, json};

const TURNS: [&str; 2] = [
    "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=15",
    "acz:thread/01QAP30VM0P3WHJWZ8S2GTZJ0Y#turn=16",
];

fn place() -> Place {
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    place
}

fn agent<'a>(place: &'a Place, who: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", who), ("KBP_FOR", "ai:claude")])
}

/// `whose` の判断として採用する
fn record(own: &Caller, plan: &str, whose: &str, turn: &str) {
    let proxy = ["--decided-by", whose, "--source", turn];
    let args = [&[plan, "--expect", "1"][..], &proxy].concat();
    own.ok("proposal accept", &args, None);
}

/// 人の番。どれも、書いてある大きさのとおりで、2KBを超えない
fn inbox(place: &Place, who: &str) -> Vec<Value> {
    let got = place
        .with(&[])
        .ok("inbox", &["--as", who, "--for", "human"], None);
    let items = got["data"]["items"].as_array().unwrap().clone();
    for own in &items {
        let mut bare = own.clone();
        let bytes = bare.as_object_mut().unwrap().remove("bytes").unwrap();
        assert_eq!(bytes, json!(bare.to_string().len()));
        assert!(own.to_string().len() <= 2048, "{own}");
    }
    items
}

/// 影響が「大」の知識
fn titled(place: &Place, title: &str) -> String {
    let own = Draft {
        title: title.into(),
        ..draft("元")
    };
    knows(place, None, &write(&own, Ai::new(Permit::Allow, []), &[]))
}

fn refs(all: &[Value]) -> Vec<&str> {
    all.iter().map(|own| own["ref"].as_str().unwrap()).collect()
}

fn bare(own: &str) -> &str {
    own.split(['/', '@']).nth(1).unwrap()
}

/// 約束の例。変更案は出した順、代理の記録は新しい順
#[test]
fn the_inbox_matches_the_example() {
    let place = place();
    let [author, other] = [AGENT, OTHER].map(|who| agent(&place, who));
    let known = |title: &str, impact| version(&place, None, title, impact);
    let [k1, k7] = ["撮影日", "取り込み"].map(|own| known(own, Impact::Normal));
    let revise = |target: &str, title: &str, about: &str| {
        let more = json!({"target": target, "title": title, "about": about});
        propose(&author, "revise", "次", more)
    };
    let p8 = revise(
        &k7,
        "取り込みは、1枚ずつ保存する",
        "途中で止まったときの扱いを加える",
    );
    record(&other, &p8, ADMIN, TURNS[1]);
    let p7 = revise(
        &k1,
        "撮影日は、写真の中の記録から読む",
        "ファイルの更新日を使わない、と加える",
    );
    record(&author, &p7, ADMIN, TURNS[0]);
    // 緩める変更案と、廃止の題は、対象の題になる
    let normal = Draft {
        title: "預かった写真は、別の場所で試す".into(),
        impact: Some(Impact::Normal),
        ..draft("元")
    };
    let k5 = knows(
        &place,
        None,
        &write(&normal, Ai::new(Permit::Allow, []), &[]),
    );
    deny_codex(&place, ADMIN, &k5);
    let more = json!({
        "target": k5, "about": "codex にも送れるようにする", "ai": {"all": "allow", "except": {}},
        "reason": "預かった写真の名前を、知識から除いたため",
    });
    let p5 = propose(&author, "scope", "", more);
    let k3 = titled(&place, "元の写真ファイルを書き換えない");
    let more = json!({
        "target": k3, "about": "写真ファイルの扱いを変えたので、廃止する",
        "reason": "書き込みを止める仕組みを入れたので、知識として持つ必要がなくなったため",
    });
    let retire = plan("retire", "", more);
    let p2 = add(&other, &[], &retire);
    other.ok("proposal revise", &[&p2], Some(&retire.to_string()));

    let k6 = titled(&place, "公開する前に、位置の記録を消す");
    let why = "リードが、送れない資料に基づくと考えて、すべてのAIに送らない設定にした";
    let hidden = other.ok("visibility", &[&k6, "--ai", "deny", "--reason", why], None);
    let p4 = hidden["data"]["items"][1]["ref"].as_str().unwrap();
    let own = example("inbox.person");
    let ids = [
        ("01QAP76GZ0B3BKJWNZQ4Q4XSH7", bare(&p5)),
        ("01QAP6SPT0GGHTZ1X9J5EK0YYZ", bare(&k5)),
        ("01QAP8CZE0CQCG8T4KDM7D87J7", bare(&p2)),
        ("01QAP5WDA0RTFV0V8ZCQZMGR7F", bare(&k3)),
        ("01QAP8ET10X1EY15PYQ9FPT0B1", bare(p4)),
        ("01QAP602G011MTP3EAJV5HZZJR", bare(&k6)),
        ("01QAP85N20EQQAQWJ11MN8KJYA", bare(&p7)),
        ("01QAP6EQ80VG2FJF7161CT8TCR", bare(&k1)),
        ("01QAP7Q0A09TJSZCGEGEAHZ85D", bare(&p8)),
        ("01QAP63QP0RW8FGP0885WWP7PX", bare(&k7)),
    ];
    same(&place.with(&[]), &replaced(&own, &ids));
    inbox(&place, ADMIN);
}

const PEOPLE: [&str; 2] = ["name:架空の持ち主", "name:ほかの人"];
const AGENTS: [&str; 2] = ["name:甲", "name:乙"];

/// 二人の人と、二つのエージェントがいる領域
fn people() -> Place {
    let place = Place::new();
    place.init();
    for (name, kind) in [("甲", "agent"), ("乙", "agent"), ("ほかの人", "person")] {
        let args = ["--name", name, "--kind", kind, "--as", PEOPLE[0]];
        place.with(&[]).ok("actor add", &args, None);
    }
    place
}

fn both(place: &Place) -> [Vec<Value>; 2] {
    PEOPLE.map(|who| inbox(place, who))
}

/// 影響が「大」の知識を、甲が書き、乙が採用する
fn adopted(place: &Place) -> String {
    let [one, other] = AGENTS.map(|who| agent(place, who));
    let new = propose(&one, "new", "元", json!({"impact": "大"}));
    // 別の人が決められる変更案は、番ではない
    assert!(both(place).iter().all(Vec::is_empty));
    let got = other.ok("proposal accept", &[&new, "--expect", "1"], None);
    got["data"]["items"][1]["ref"].as_str().unwrap().into()
}

/// 影響を下げる改訂
fn weaken(known: &str, impact: &str, body: &str) -> Value {
    plan(
        "revise",
        "元",
        json!({"target": known, "impact": impact, "body": body}),
    )
}

/// KBP-7。人だけが決める変更案は、どの人にも出し、エージェントには返さない。直しと差し戻しで、今の状態のとおりに出入りする
#[test]
fn kbp_7_proposals_for_a_person_come_and_go() {
    let place = people();
    let [one, other] = AGENTS.map(|who| agent(&place, who));
    let own = place.with(&[]);
    one.refused("inbox", &[], None, "needs_person");
    own.refused("inbox", &["--as", PEOPLE[0]], None, "needs_person");
    own.refused("inbox", &["--for", "human"], None, "invalid_input");
    let args = ["--as", AGENTS[0], "--for", "human"];
    own.refused("inbox", &args, None, "not_permitted");

    let k = adopted(&place);
    let first = add(&one, &[], &weaken(&k, "通常", "一行目\n二行目"));
    let merge = propose(&one, "new", "統合", json!({"replaces": [k]}));
    for all in both(&place) {
        assert_eq!(refs(&all), [&*first, &*merge]);
        let part = ["action", "why", "impact", "target", "from"].map(|name| all[0][name].clone());
        assert_eq!(
            json!(part),
            json!(["revise", "high_impact", "high", k, AGENTS[0]])
        );
        assert_eq!(all[0]["before"], "impact: high\nbody: 元の本文");
        assert_eq!(all[0]["after"], "impact: normal\nbody: 一行目\n二行目");
        assert_eq!(
            json!([all[1]["before"], all[1]["target"]]),
            json!([k, null])
        );
    }
    // 弱めないように直すと消え、また弱めると戻る。書いた人は、今の版の担当になる
    let kept = weaken(&k, "大", "弱めない、別の長い本文").to_string();
    one.ok("proposal revise", &[&first], Some(&kept));
    assert_eq!(refs(&inbox(&place, PEOPLE[0])), [&*merge]);
    let again = weaken(&k, "通常", "元の本文").to_string();
    other.ok(
        "proposal revise",
        &[&first.replace("@1", "@2")],
        Some(&again),
    );
    let last = first.replace("@1", "@3");
    let all = inbox(&place, PEOPLE[0]);
    assert_eq!(
        (refs(&all), &all[0]["from"]),
        (vec![&*last, &*merge], &json!(AGENTS[1]))
    );
    let args = [
        &*merge, "--expect", "1", "--reason", "直す", "--as", PEOPLE[0], "--for", "human",
    ];
    own.ok("proposal return", &args, None);
    let args = [&*last, "--expect", "3", "--as", PEOPLE[0], "--for", "human"];
    own.ok("proposal accept", &args, None);
    assert!(both(&place).iter().all(Vec::is_empty));
}

/// KBP-31。代理の記録は、判断したとされた本人にだけ出し、認めるか取り消すと消える。取り消した変更案は、直すまで番にならない
#[test]
fn kbp_31_records_are_shown_to_the_person_named() {
    let place = people();
    let [one, other] = AGENTS.map(|who| agent(&place, who));
    let k = adopted(&place);
    let proxy = ["--decided-by", PEOPLE[1], "--source", TURNS[0]];
    let review = |action: &str, record: &Value| {
        let input = json!({"items": [{"record": record, "action": action, "reason": "まだ"}]});
        let args = ["--as", PEOPLE[1], "--for", "human"];
        place
            .with(&[])
            .ok("review", &args, Some(&input.to_string()));
        assert!(both(&place).iter().all(Vec::is_empty));
    };
    let next = add(&one, &[], &weaken(&k, "通常", "元の本文"));
    let names = ["kind", "judgment", "by_author", "from", "source", "target"];
    record(&one, &next, PEOPLE[1], TURNS[0]);
    let [ours, theirs] = both(&place);
    assert_eq!((ours.len(), refs(&theirs)), (0, vec![&*next]));
    let made = k.replace("@1", "@2");
    let part = names.map(|name| theirs[0][name].clone());
    let wanted = json!([
        "proxy_review",
        "proposal accept",
        true,
        AGENTS[0],
        TURNS[0],
        made
    ]);
    assert_eq!(json!(part), wanted);
    // 記録した操作は、変更案の判断と同じ
    let shown = other.ok("proposal show", &[&next], None);
    let op = &shown["data"]["decisions"][0]["op"];
    assert_eq!((op.is_string(), op), (true, &theirs[0]["op"]));
    review("cancel", &theirs[0]["record"]);

    // 差し戻しでは、変更案の対象を示す。直した版が出ても、判断した版で残る
    let k = k.replace("@1", "@3");
    let next = add(&one, &[], &weaken(&k, "大", "一つ目の、長い本文"));
    let args = [&[&*next, "--expect", "1", "--reason", "訳"][..], &proxy].concat();
    other.ok("proposal return", &args, None);
    let again = weaken(&k, "大", "二つ目の、もっと長い本文").to_string();
    one.ok("proposal revise", &[&next], Some(&again));
    let [ours, theirs] = both(&place);
    assert_eq!(
        (ours.len(), refs(&theirs), &theirs[0]["rev"]),
        (0, vec![&*next], &json!(3))
    );
    let part = names.map(|name| theirs[0][name].clone());
    let wanted = json!([
        "proxy_review",
        "proposal return",
        false,
        AGENTS[1],
        TURNS[0],
        k
    ]);
    assert_eq!(json!(part), wanted);
    review("confirm", &theirs[0]["record"]);
}

/// 長い文、絵文字、改行、引用符は、終わりを「…」にして縮める。題、参照、記録の番号は、縮めない。何件あっても、全部を返す
#[test]
fn long_words_are_cut_within_two_kilobytes() {
    let place = place();
    let own = agent(&place, AGENT);
    let title = "👪".repeat(118);
    let k = titled(&place, &title);
    let long = "「長い」 \"文\"\\\n👩\u{200d}💻".repeat(60);
    let about = "👪".repeat(240);
    let more = json!({"target": k, "impact": "通常", "title": title, "about": about, "reason": long.chars().take(900).collect::<String>(), "body": long.repeat(3)});
    let made: Vec<_> = (0..11)
        .map(|_| propose(&own, "revise", "次", more.clone()))
        .collect();
    let all = inbox(&place, ADMIN);
    assert_eq!(
        refs(&all),
        made.iter().map(|own| &**own).collect::<Vec<_>>()
    );
    for own in &all {
        assert_eq!((&own["title"], &own["target"]), (&json!(title), &json!(k)));
        for name in ["reason", "after", "summary"] {
            assert!(own[name].as_str().unwrap().ends_with('…'), "{own}");
        }
    }
    record(&agent(&place, OTHER), &made[0], ADMIN, TURNS[0]);
    let all = inbox(&place, ADMIN);
    let own = all
        .iter()
        .find(|own| own["kind"] == "proxy_review")
        .unwrap();
    assert_eq!(
        (&own["title"], own["record"].as_str().unwrap().len()),
        (&json!(title), 26)
    );
}

/// `external` が変わる変更案も、JSONと人向けの両方で開ける
#[test]
fn changes_of_external_are_shown() {
    external_is_shown("allow,codex=deny", "理由");
}

/// 理由が長く、プロバイダが多くて縮めるときも、`external` の値は残る
#[test]
fn changes_of_external_are_never_cut() {
    let many: String = (0..120).map(|at| format!(",p-{at:03}=deny")).collect();
    external_is_shown(&format!("allow{many}"), &"長い理由。".repeat(180));
}

/// `external` だけ、`ai` と両方、狭まる改訂、両方を戻す「元に戻す」変更案を出して、開く
fn external_is_shown(deny: &str, reason: &str) {
    let place = place();
    let own = agent(&place, AGENT);
    let hide = |known: &str, args: &[&str]| {
        let args = [&[known, "--ai", deny, "--reason", reason][..], args].concat();
        own.ok("visibility", &args, None)
    };
    let widen = |known: &str, mut more: Value| {
        (more["target"], more["external"]) = (json!(known), json!("public"));
        more["reason"] = json!(reason);
        propose(&own, "scope", "", more)
    };
    let only = widen(&titled(&place, "題"), json!({}));
    let k = version(&place, None, "元", Impact::Normal);
    hide(&k, &[]);
    let both = widen(&k, json!({"ai": {"all": "allow", "except": {}}}));
    // どのAIにも、外部にも出せる知識
    let [k, other] = [(); 2].map(|()| titled(&place, "題"));
    world::loosen(&place, &k);
    world::loosen(&place, &other);
    let mut weak = weaken(&k, "通常", &"本文".repeat(900));
    weak["reason"] = json!(reason);
    let weak = add(&own, &[], &weak);
    hide(&weak, &[]);
    let asked = hide(&other, &["--external", "none"]);
    let asked = asked["data"]["items"][1]["ref"].as_str().unwrap();

    let all = inbox(&place, ADMIN);
    let person = ["--as", ADMIN, "--for", "human"];
    let text = place.run(&[&["inbox"][..], &person].concat());
    assert_eq!(text.code, 0, "{}", text.stderr);
    for (plan, from, to) in [
        (&*only, "none", "public"),
        (&*both, "external: none", "external: public"),
        (&*weak, "external: public", "external: none"),
        (asked, "external: none", "external: public"),
    ] {
        assert!(text.stdout.contains(plan));
        let item = all.iter().find(|own| own["ref"] == plan).unwrap();
        for (side, value) in [("before", from), ("after", to)] {
            let side = item[side].as_str().unwrap();
            assert!(side.lines().any(|own| own == value), "{item}");
            let ai = side.starts_with("ai: {\"all\": \"allow\"");
            assert_eq!(ai, plan != only, "{item}");
        }
    }
    let plans = [&*only, &both, &weak, asked];
    let shown = place
        .with(&[])
        .ok("show", &[&plans[..], &person].concat(), None);
    for own in shown["data"]["items"].as_array().unwrap() {
        assert!(
            own["detail"]["changes"]
                .to_string()
                .contains("\"external\"")
        );
    }
}
