//! 変更案の規則。機械検査、要る判断、直しと取り下げと採否の順、値の元。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::actors::{Actor, ActorKind, Actors, By, Caller, Claim, Given, Origin, Standing};
use kbp_rules::change::{Change, Channel, EventKind, Field, Operation, Outcome, Request, State};
use kbp_rules::decision::*;
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::knowledge::{
    self, Depth, Draft, Excerpt, Impact, NewEvidence, Proof, Relation, Sort, Support, Work,
};
use kbp_rules::matching::{Axis, Example, Side, Tied, Word};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::*;
use kbp_rules::reason::{Place, Reason, Reject};
use kbp_rules::refs::{Ref, Role};
use kbp_rules::scope::{Loosening, Wanted};
use kbp_rules::trial::Tried;
use kbp_rules::visibility::{Ai, Conversation, External, Permit, Provider, Reader, Scope};
use kbp_rules::written::Basis;

const DOC: &str = "wmh:doc/01QAP30VM0NM418HTA2QJPQM4A@1";
const REPORT: &str = "wmh:report/01QAP30VM0NM418HTA2QJPQM4A";

fn id(number: u128) -> Ulid {
    Ulid::from_bits(number)
}

fn known(number: u128, version: u64) -> Obj {
    Obj::new(Kind::Knowledge, id(number), Some(version)).unwrap()
}

fn to(own: &str) -> Ref {
    Ref::parse(own).unwrap()
}

fn key() -> String {
    format!("{}{}", "sk-ant-", "a1B2".repeat(6))
}

fn draft() -> Draft {
    let text = String::from;
    Draft {
        sort: Some(Sort::Method),
        title: text("題"),
        summary: text("要点"),
        applies_when: text("場面"),
        not_when: text("ほかの場面"),
        env_note: text("環境"),
        exceptions: vec![text("例外")],
        checked_scope: text("範囲\n欠落"),
        body: text("## 本文\n\n一行"),
        works: vec![Work::Build],
        topics: vec![text("対象")],
        cues: vec![text("語")],
        support: Some(Support::Confirmed),
        impact: Some(Impact::High),
    }
}

fn proof(own: &str, role: Proof) -> NewEvidence {
    let body = "抜粋".into();
    NewEvidence {
        to: to(own),
        role,
        depth: Depth::Checked,
        excerpt: Some(Excerpt {
            body,
            copied: false,
        }),
        note: Some("補足".into()),
    }
}

/// `on` のときだけ、1件の並び
fn some<T>(on: bool, own: T) -> Vec<T> {
    on.then_some(own).into_iter().collect()
}

/// 種類ごとの、すべての検査を通る変更案。対象は、知識9の第2版
fn good(action: Action) -> Proposal {
    let new = action == Action::New;
    let ties = matches!(action, Action::Revise | Action::Link);
    let mut draft = draft();
    match action {
        Action::New => {}
        Action::Revise => draft.title = "新しい題".into(),
        _ => draft = Draft::default(),
    }
    Proposal {
        action,
        draft,
        about: if new { "" } else { "何を変えるか" }.into(),
        reason: "一行目\n理由".into(),
        target: (!new && action != Action::Words).then(|| known(9, 2)),
        replaces: some(new, known(8, 1)),
        replaced_by: (action == Action::Retire).then(|| known(8, 1)),
        basis: some(ties || new, to(DOC)),
        evidence: some(ties, proof(REPORT, Proof::Case)),
        cancel: some(ties, (id(20), "誤り".into())),
        relations: some(ties, (Relation::General, known(7, 1))),
        remove: some(ties, id(30)),
        words: vec![],
        edits: match action {
            Action::Words => vec![
                edit(topic("対象"), &["別"], &["旧"]),
                edit(Axis::Work(Work::Fix), &["治す"], &["直す"]),
            ],
            _ => vec![],
        },
        show: some(new, "出る作業".into()),
        hide: some(new, "出ない作業".into()),
        forget: vec![],
        scope: match action {
            Action::Scope => loosening(&[], None),
            _ => Default::default(),
        },
    }
}

fn edit(to: Axis, add: &[&str], cut: &[&str]) -> Edit {
    let [add, cut] = [add, cut].map(|own| own.iter().map(|own| (*own).into()).collect());
    Edit { to, add, cut }
}

fn topic(own: &str) -> Axis {
    Axis::Topic(own.into())
}

/// `denied` だけが不可で、外部には出せない値
fn denying(denied: &[&str]) -> Scope {
    let except = denied
        .iter()
        .map(|own| (Provider::new(own).unwrap(), Permit::Deny));
    Scope {
        ai: Ai::new(Permit::Allow, except),
        external: External::None,
    }
}

fn loosening(to: &[&str], written: Option<&[&str]>) -> Loosening {
    let ai = Some(denying(to).ai);
    let wanted = Wanted { ai, external: None };
    let written = written.map(denying);
    Loosening {
        wanted,
        written,
        restores: false,
    }
}

fn example(at: u128, side: Side, text: &str) -> Example {
    let (id, text) = (id(at), text.into());
    Example { id, side, text }
}

/// 知識9の第2版には、codex に送れない値と、根拠20と、知識8への関係30（前提）と31（置き換え）、例60（出る）と61（出ない）が
/// ある
fn seen() -> Seen {
    let state = State::Current;
    let mut own = Seen {
        closed: vec![],
        target: Some(Target {
            now: knowledge::Current {
                version: 2,
                rev: 4,
                state,
                evidence: vec![(id(20), to(REPORT), Proof::Case)],
                relations: vec![
                    (id(30), Relation::Premise, known(8, 1)),
                    (id(31), Relation::Supersedes, known(6, 1)),
                ],
            },
            own: draft().checked(&request()).unwrap(),
            value: denying(&["codex"]),
            basis: [DOC.to_owned()].into(),
            unseen: vec![],
            examples: vec![
                example(60, Side::Show, "今の例"),
                example(61, Side::Hide, "今の外"),
            ],
        }),
        newest: [(id(9), (2, state)), (id(8), (1, state))].into(),
        edges: vec![
            (Relation::Premise, id(9), id(8)),
            (Relation::Supersedes, id(9), id(6)),
        ],
        originals: BTreeMap::new(),
        words: BTreeMap::new(),
        saved: false,
        unread: Vec::new(),
        tried: Some(Tried::default()),
    };
    // 使われている対象の語と、その同義語「旧」、修正を拾う語「直す」
    tied(&mut own, "対象", &["対象"]);
    tied(&mut own, "旧", &["対象"]);
    bind(&mut own, "旧", topic("対象"), &[(50, &["codex"])]);
    bind(&mut own, "直す", Axis::Work(Work::Fix), &[]);
    own
}

/// 語 `own` は、`to` に、変更案 `by` が足して結ばれている。`by` がなければ、初めからある語
fn bind(seen: &mut Seen, own: &str, to: Axis, by: &[(u128, &[&str])]) {
    let looked = seen.words.entry(own.into()).or_default();
    looked.even = own.to_lowercase();
    let rows = by.iter().map(|(at, denied)| {
        let of = Obj::new(Kind::Proposal, id(*at), Some(1)).unwrap();
        (to.clone(), Some((of, denying(denied).ai)))
    });
    looked.bound = rows.collect();
    if by.is_empty() {
        looked.bound.push((to, None));
    }
}

/// 対象の語 `topic` に、同義語を足す
fn teach(own: &mut Proposal, topic: &str, add: &[&str]) {
    let add = add.iter().map(|own| (*own).into()).collect();
    let topic = topic.into();
    own.words.push(Added { topic, add });
}

/// 語 `own` は、`topics` の名前か同義語として、辞書にある
fn tied(seen: &mut Seen, own: &str, topics: &[&str]) {
    let tied = topics.iter().zip(50..).map(|(topic, at)| Tied {
        topic: Word {
            word: (*topic).into(),
            even: topic.to_lowercase(),
        },
        told: vec![(known(at, 1), denying(&["codex"]).ai)],
        users: Vec::new(),
    });
    let (even, tied, bound) = (own.to_lowercase(), tied.collect(), vec![]);
    seen.words.insert(own.into(), Looked { even, tied, bound });
}

fn request() -> Request {
    Request {
        op: id(1),
        op_given: true,
        operation: Operation::ProposalAdd,
        given: Given::default(),
        checked: Err(Reason::KindUnknown),
        channel: Channel::Cli,
        source: None,
        at: Time(1),
        source_failed: None,
        during: None,
        secret_checked: false,
        dry_run: false,
    }
}

fn failed(own: &Proposal, seen: &Seen) -> Vec<(Check, Reason, String)> {
    let all = own.examine(false, seen).into_iter();
    all.map(|(check, own)| {
        let place = own.place.map(|own| own.to_string());
        (check, own.reason, place.unwrap_or_default())
    })
    .collect()
}

fn long(size: usize) -> String {
    "長".repeat(size)
}

fn newest(seen: &mut Seen, number: u128, version: u64, state: State) {
    seen.newest.insert(id(number), (version, state));
}

/// 根拠と関係を、足しも取り消しもしない
fn bare(own: &mut Proposal) {
    (own.evidence, own.cancel, own.relations, own.remove) = Default::default();
}

/// 通る変更案を一か所だけ壊すと、その検査だけが、壊した場所を示して外れる
#[test]
fn each_check_fails_alone() {
    use Action::*;
    use Check::*;
    type Break = fn(&mut Proposal, &mut Seen);
    for action in Action::ALL {
        assert_eq!(failed(&good(action), &seen()), [], "{action:?}");
    }
    // 種類、壊し方、外れる検査、理由、場所
    #[rustfmt::skip]
    let cases: &[(Action, Break, Check, Reason, &str)] = &[
        (New, |own, _| own.reason = " \n".into(), Fields, Reason::Lacking, ""),
        (New, |own, _| own.show.clear(), Fields, Reason::Lacking, ""),
        (New, |own, _| own.draft.title = long(121), Fields, Reason::BadKnowledge, "title"),
        (New, |own, _| own.show[0] = long(241), Fields, Reason::BadKnowledge, "show の1番目"),
        (New, |own, _| own.hide.push(String::new()), Fields, Reason::BadKnowledge, "hide の2番目"),
        (New, |own, _| own.hide = (0..21).map(|own| own.to_string()).collect(), Fields, Reason::TooManyItems, "hide"),
        (New, |own, _| own.draft.works = vec![Work::Fix; 2], Fields, Reason::BadWorks, "works"),
        (New, |own, _| own.draft.checked_scope = "一\n## 本文".into(), Fields, Reason::HeadingInText, "checked_scope"),
        (New, |own, _| own.draft.not_when = "## 例外".into(), Fields, Reason::HeadingInText, "not_when"),
        (New, |own, _| own.replaces.push(known(8, 1)), Fields, Reason::BadRelation, "replaces の2番目"),
        (New, |own, _| own.replaces[0] = known(8, 2), Base, Reason::KnowledgeChanged, "replaces の1番目"),
        (New, |_, seen| newest(seen, 8, 1, State::Superseded), Base, Reason::NotCurrent, "replaces の1番目"),
        (New, |own, _| own.draft.body = format!("一\n{}", key()), Secret, Reason::SecretFound, "body の2行目"),
        (New, |own, _| own.hide[0] = key(), Secret, Reason::SecretFound, "hide の1番目"),
        (New, |own, _| own.basis.push(to(&format!("{DOC}#sec={}", key()))), Secret, Reason::SecretFound, "basis の2番目"),
        (New, |own, _| teach(own, "別", &["語"]), Fields, Reason::NotTopic, "words の1番目"),
        (New, |own, _| teach(own, "対象", &["別", &long(81)]), Fields, Reason::BadKnowledge, "words の同義語の2番目"),
        (New, |own, _| teach(own, "対象", &["別"; 21]), Fields, Reason::TooManyItems, "words"),
        (New, |own, _| teach(own, "対象", &[&key()]), Secret, Reason::SecretFound, "words の同義語の1番目"),
        (New, |own, _| { own.draft.topics.push("別".into()); teach(own, "対象", &["別"]) }, Fields, Reason::SynonymTaken, "words の同義語の1番目"),
        (New, |own, seen| { teach(own, "対象", &["別", "語"]); tied(seen, "語", &["対象", "他"]) }, Fields, Reason::SynonymTaken, "words の同義語の2番目"),
        (New, |_, seen| tied(seen, "対象", &["他"]), Fields, Reason::TopicTaken, "topics の1番目"),
        (Revise, |own, seen| { own.draft.topics.push("別".into()); tied(seen, "別", &["他"]) }, Fields, Reason::TopicTaken, "topics の2番目"),
        (Revise, |own, seen| { bare(own); own.draft = draft(); teach(own, "対象", &["別", "対象"]); tied(seen, "別", &["対象"]) }, Fields, Reason::NoChange, ""),
        (Revise, |own, _| own.about.clear(), Fields, Reason::Lacking, ""),
        (Revise, |own, _| own.about = "a\nb".into(), Fields, Reason::BadKnowledge, "about"),
        (Revise, |own, _| own.reason = long(1001), Fields, Reason::BadKnowledge, "reason"),
        (Revise, |own, _| own.cancel.clear(), Fields, Reason::EvidenceRepeated, "evidence の1番目の ref"),
        (Revise, |own, _| own.cancel.push(own.cancel[0].clone()), Fields, Reason::NoEvidence, "cancel_evidence の2番目"),
        (Revise, |own, _| own.cancel[0].1 = long(1001), Fields, Reason::BadKnowledge, "cancel_evidence の1番目の reason"),
        (Revise, |own, _| own.cancel[0].1 = key(), Secret, Reason::SecretFound, "cancel_evidence の1番目の reason"),
        (Revise, |own, _| own.evidence[0].note = Some(key()), Secret, Reason::SecretFound, "evidence の1番目の note"),
        (Revise, |own, _| own.evidence[0].note = Some(long(1001)), Fields, Reason::BadKnowledge, "evidence の1番目の note"),
        (Revise, |own, _| own.remove[0] = id(99), Fields, Reason::NoRelation, "remove_relations の1番目"),
        (Revise, |own, _| own.remove[0] = id(31), Fields, Reason::UseReplaces, "remove_relations の1番目"),
        (Revise, |own, _| own.relations[0].0 = Relation::Supersedes, Fields, Reason::UseReplaces, "relations の1番目"),
        (Revise, |own, _| own.relations[0].1 = known(9, 1), Fields, Reason::BadRelation, "relations の1番目"),
        (Revise, |own, _| { bare(own); own.draft = draft() }, Fields, Reason::NoChange, ""),
        (Revise, |_, seen| newest(seen, 9, 3, State::Current), Base, Reason::KnowledgeChanged, "target"),
        (Revise, |_, seen| newest(seen, 9, 2, State::Retired), Base, Reason::NotCurrent, "target"),
        (Link, |own, _| bare(own), Fields, Reason::NoChange, ""),
        (Link, |_, seen| seen.edges.push((Relation::General, id(7), id(9))), Cycle, Reason::Cycle, "relations の1番目"),
        (Link, |own, _| own.show = vec!["今の外".into()], Fields, Reason::ExampleRepeated, "show の1番目"),
        (Link, |own, _| (own.show, own.hide) = (vec!["別".into()], vec!["別".into()]), Fields, Reason::ExampleRepeated, "hide の1番目"),
        (Link, |own, _| own.hide = (0..20).map(|own| own.to_string()).collect(), Fields, Reason::TooManyItems, "hide"),
        (Link, |own, _| own.show = vec![key()], Secret, Reason::SecretFound, "show の1番目"),
        (Link, |own, _| own.forget = vec![id(62)], Fields, Reason::NoExample, "remove_examples の1番目"),
        (Link, |own, _| own.forget = vec![id(60)], Fields, Reason::LastExample, "show"),
        // 知見を方法に変える
        (Revise, |_, seen| { let own = seen.target.as_mut().unwrap(); own.own.sort = Sort::Finding; own.examples.pop(); }, Fields, Reason::NoExamples, ""),
        (Retire, |own, _| own.replaced_by = Some(known(9, 2)), Fields, Reason::BadState, "replaced_by"),
        (Retire, |own, _| own.target = None, Fields, Reason::Lacking, ""),
        (Scope, |own, _| own.scope = Default::default(), Fields, Reason::Lacking, ""),
        (Words, |own, _| own.about.clear(), Fields, Reason::Lacking, ""),
        (Words, |own, _| own.edits.clear(), Fields, Reason::NoChange, ""),
        (Words, |own, seen| { let own = &mut own.edits[0]; (own.to, own.cut) = (topic(&long(81)), vec![]); tied(seen, &long(81), &[&long(81)]) }, Fields, Reason::BadKnowledge, "words の1番目"),
        (Words, |own, seen| { own.edits[0].cut.push(long(81)); bind(seen, &long(81), topic("対象"), &[]) }, Fields, Reason::BadKnowledge, "words の外す語の2番目"),
        (Words, |own, _| own.edits[1].add = (0..20).map(|own| own.to_string()).collect(), Fields, Reason::TooManyItems, "words の add"),
        (Words, |own, _| own.edits[1].add.push(key()), Secret, Reason::SecretFound, "words の同義語の3番目"),
        (Words, |own, _| own.edits[0].to = topic("使わない"), Fields, Reason::TopicUnused, "words の1番目"),
        (Words, |own, _| own.edits[0].cut.push("ない".into()), Fields, Reason::WordMissing, "words の外す語の2番目"),
        (Words, |own, _| own.edits[1].cut[0] = "旧".into(), Fields, Reason::WordMissing, "words の外す語の2番目"),
        (Words, |own, _| own.edits[0].cut.push("対象".into()), Fields, Reason::TopicName, "words の外す語の2番目"),
        (Words, |own, _| own.edits[0].cut.push("旧".into()), Fields, Reason::WordRepeated, "words の外す語の2番目"),
        (Words, |own, _| own.edits[0].add.push("旧".into()), Fields, Reason::WordRepeated, "words の同義語の2番目"),
        (Words, |own, _| own.edits[1].add.push("直す".into()), Fields, Reason::WordRepeated, "words の同義語の3番目"),
        (Words, |own, _| own.edits[1].add.push("治す".into()), Fields, Reason::WordRepeated, "words の同義語の3番目"),
        (Words, |own, _| { own.edits[1].cut.clear(); own.edits[1].add.push("直す".into()) }, Fields, Reason::WordRepeated, "words の同義語の3番目"),
        (Words, |_, seen| tied(seen, "別", &["他"]), Fields, Reason::SynonymTaken, "words の同義語の1番目"),
        (Words, |own, seen| { tied(seen, "他", &["他"]); own.edits.push(edit(topic("対象"), &["他"], &[])) }, Fields, Reason::SynonymTaken, "words の同義語の3番目"),
        (Scope, |own, _| own.scope = loosening(&["codex"], None), Fields, Reason::NoChange, ""),
        (Scope, |own, _| own.scope = loosening(&["agy"], None), Fields, Reason::NotLooser, ""),
        // 書いた後に、もう緩められていた
        (Scope, |own, _| own.scope = loosening(&["codex"], Some(&["codex", "agy"])), Base, Reason::NothingToLoosen, ""),
        (Scope, |_, seen| newest(seen, 9, 3, State::Current), Base, Reason::KnowledgeChanged, "target"),
        (Scope, |_, seen| newest(seen, 9, 2, State::Retired), Base, Reason::NotCurrent, "target"),
        (Retire, |_, seen| newest(seen, 8, 1, State::Retired), Base, Reason::NotCurrent, "replaced_by"),
        (Retire, |_, seen| seen.edges.push((Relation::Supersedes, id(9), id(8))), Cycle, Reason::Cycle, "replaced_by"),
    ];
    for (at, (action, ruin, check, reason, place)) in cases.iter().enumerate() {
        let (mut own, mut seen) = (good(*action), seen());
        ruin(&mut own, &mut seen);
        let found = failed(&own, &seen);
        assert_eq!(found, [(*check, *reason, (*place).to_owned())], "{at}");
        // 確かめた印は、秘密の検査だけを外す
        let checked = own.examine(true, &seen);
        assert_eq!(checked.is_empty(), *check == Secret, "{at}");
    }
    // 根拠と関係を足すだけなら、置き換え済みでもよい
    let mut old = seen();
    old.newest.insert(id(9), (2, State::Superseded));
    assert_eq!(failed(&good(Link), &old), []);
    // 照合例だけを変えるのも、変わる所になる。外した文は、また足せる。知見からは、すべて外せる
    let mut own = good(Link);
    bare(&mut own);
    (own.show, own.forget) = (vec!["今の例".into()], vec![id(60)]);
    assert_eq!(failed(&own, &seen()), []);
    (own.show, own.forget) = (vec![], vec![id(60), id(61)]);
    let mut finding = seen();
    finding.target.as_mut().unwrap().own.sort = Sort::Finding;
    assert_eq!(failed(&own, &finding), []);
    // 出した後に、同じ文がほかから足されても、断らない
    (own.show, own.forget) = (vec!["今の例".into()], vec![]);
    finding.saved = true;
    assert_eq!(failed(&own, &finding), []);
    // 本文の元だけを直すのも、変わる所になる
    let mut own = good(Revise);
    own.draft = draft();
    bare(&mut own);
    assert_eq!(failed(&own, &seen()).len(), 1);
    own.basis.clear();
    assert_eq!(failed(&own, &seen()), []);
}

/// 重ならない語は、書き方の違うものも、もう結ばれているものも、断らない。改訂の前からある語は、後でほかの語の同義語になっていても
/// 断らない。重なれば、その対象の語と、会話の値のファイルに書くものを返す
#[test]
fn only_a_new_overlap_of_words_is_refused() {
    let words = |own: &Proposal, seen: &Seen| {
        let all = own.examine(false, seen).into_iter();
        all.map(|(_, own)| {
            let overlap = own.overlap.unwrap_or_default();
            (own.reason, overlap.word, overlap.told.len())
        })
        .collect::<Vec<_>>()
    };
    let (mut own, mut dictionary) = (good(Action::New), seen());
    own.draft.topics = vec!["EXIF".into(), "exif".into()];
    teach(&mut own, "EXIF", &["Exif", "撮影情報", "撮影情報"]);
    teach(&mut own, "exif", &["撮影情報"]);
    for word in ["EXIF", "exif", "Exif", "撮影情報"] {
        tied(&mut dictionary, word, &["exif"]);
    }
    assert_eq!(words(&own, &dictionary), []);
    // 同じ変更案の、二つの語に結ぶ
    own.draft.topics.push("日付".into());
    teach(&mut own, "日付", &["撮影情報"]);
    let taken = |own: &str, told| (Reason::SynonymTaken, Some(own.into()), told);
    let mut expected = vec![taken("日付", 0); 3];
    expected.push(taken("EXIF", 0));
    assert_eq!(words(&own, &dictionary), expected);

    let (mut own, mut dictionary) = (good(Action::Revise), seen());
    tied(&mut dictionary, "対象", &["日付"]);
    assert_eq!(words(&own, &dictionary), []);
    teach(&mut own, "対象", &["別"]);
    tied(&mut dictionary, "別", &["日付"]);
    assert_eq!(words(&own, &dictionary), [taken("日付", 1)]);

    // もう結ばれていることが分かるので、変わる所がないときも、書くものがある。出した後は、変わるものとする
    bare(&mut own);
    own.draft = draft();
    tied(&mut dictionary, "別", &["対象"]);
    assert_eq!(words(&own, &dictionary), [(Reason::NoChange, None, 1)]);
    dictionary.saved = true;
    assert_eq!(words(&own, &dictionary), []);
}

/// 外してから足した形で見るので、付け替えられ、二つの種類を拾う語にもできる。重なりは、外さない分だけで断り、結ばれている語を示す
#[test]
fn a_word_can_be_moved_in_one_proposal() {
    let reasons = |own: &Proposal, seen: &Seen| -> Vec<_> {
        let all = failed(own, seen).into_iter();
        all.map(|own| (own.1, own.2)).collect()
    };
    let mut now = seen();
    tied(&mut now, "日付", &["日付"]);
    let mut own = good(Action::Words);
    own.edits = vec![
        edit(topic("日付"), &["旧"], &[]),
        edit(topic("対象"), &[], &["旧"]),
        edit(Axis::Work(Work::Test), &["直す", "旧"], &[]),
    ];
    assert_eq!(reasons(&own, &now), []);
    let first = || "words の同義語の1番目".to_owned();
    own.edits[1].cut.clear();
    assert_eq!(reasons(&own, &now), [(Reason::SynonymTaken, first())]);
    // 送れない結び付きは見えないので、重なっても、残っても、断らない
    now.words.remove("旧");
    assert_eq!(reasons(&own, &now), []);
    // もう結ばれている語を足すだけなら、変わらない。種類の語は、出した後に、ほかから足されていても断らない
    let mut now = seen();
    own.edits = vec![edit(topic("対象"), &["旧"], &[])];
    assert_eq!(reasons(&own, &now), [(Reason::NoChange, String::new())]);
    own.edits[0] = edit(Axis::Work(Work::Fix), &["直す"], &[]);
    assert_eq!(reasons(&own, &now), [(Reason::WordRepeated, first())]);
    now.saved = true;
    assert_eq!(reasons(&own, &now), []);
}

/// KBP-10。外す語を足した変更案を、書き手が挙げなくても元につなぐ。いくつもあれば最も緩いもので、比べられなければ、会話の値を
/// 厳しくしないもの、IDの順に選ぶ。初めからある語なら、つながない
#[test]
fn kbp_10_a_cut_word_brings_the_proposal_that_added_it() {
    let own = good(Action::Words);
    let linked = |rows: &[(u128, &[&str])], talk: &[&str]| {
        let mut now = seen();
        bind(&mut now, "旧", topic("対象"), rows);
        let talk = Conversation::from_lines([denying(talk).ai]).ok();
        let known = |own: &Basis| Ok::<_, Reject>(open(own));
        let actors = actors();
        let caller = called(&actors, 60, Reader::AnyAi);
        let done = write(
            &mut ids(),
            &request(),
            &caller,
            &own,
            None,
            &now,
            talk,
            known,
        )
        .unwrap();
        let all = done.changes.iter().find_map(|own| match own {
            Change::Refs {
                role: Role::Basis,
                all,
                ..
            } => Some(all.clone()),
            _ => None,
        });
        let all = all
            .unwrap()
            .into_iter()
            .map(|own| own.map(|own| own.body).to_string());
        assert_eq!(done.items[0].state, Some(State::Open));
        all.collect::<Vec<_>>()
    };
    let plan = |at: u128| vec![format!("kbp:proposal/{}@1", id(at))];
    let (codex, agy) = (&["codex"][..], &["agy"][..]);
    assert_eq!(
        linked(&[(50, &["codex", "agy"]), (51, codex)], &[]),
        plan(51)
    );
    assert_eq!(
        linked(&[(50, &["codex", "agy"]), (51, codex)], &["codex", "agy"]),
        plan(51)
    );
    assert_eq!(linked(&[(50, codex), (51, agy)], &[]), plan(50));
    assert_eq!(linked(&[(50, codex), (51, agy)], agy), plan(51));
    assert_eq!(linked(&[(52, &[]), (51, codex)], codex), plan(52));
    assert_eq!(linked(&[], &[]), Vec::<String>::new());
}

/// 外れたものは、一つ目で止めずに全部を返し、並びは、いつも検査の順
#[test]
fn every_failure_is_told_in_order() {
    let mut own = good(Action::New);
    own.draft = Draft {
        summary: long(241),
        body: key(),
        title: String::new(),
        ..own.draft
    };
    (own.reason, own.show) = Default::default();
    own.replaces[0] = known(8, 2);
    let all = own.examine(false, &seen());
    assert_eq!(all[0].1.missing, ["title", "reason", "show"]);
    let codes: Vec<_> = all.iter().map(|own| own.0.name()).collect();
    assert_eq!(codes, ["fields", "fields", "base", "secret"]);
    let link = Proposal {
        reason: String::new(),
        about: String::new(),
        target: None,
        cancel: vec![],
        remove: vec![],
        ..good(Action::Link)
    };
    let all = link.examine(false, &Seen::default());
    assert_eq!(all[0].1.missing, ["target", "about", "reason"]);
}

/// KBP-11。使えない参照があれば、対象と比べた結果は、何も言わない。中身を言い当てられるため
#[test]
fn kbp_11_a_closed_reference_hides_every_comparison() {
    let mut own = good(Action::Revise);
    own.draft = draft();
    own.cancel[0].0 = id(77);
    own.remove[0] = id(78);
    let closed = (Place::Named("target"), Reason::RefWithheld, own.target);
    let hidden = Seen {
        closed: vec![closed],
        edges: seen().edges,
        ..Seen::default()
    };
    let expected = (Check::Refs, Reason::RefWithheld, "target".to_owned());
    assert_eq!(failed(&own, &hidden), [expected]);
    assert_eq!(own.examine(false, &hidden)[0].1.refs, [known(9, 2)]);
}

/// 外れた所は、同じ種類の誤りでも、場所ごとに全部を返す
#[test]
fn every_place_of_a_failure_is_told() {
    let mut own = good(Action::Revise);
    own.about.clear();
    own.draft.works = vec![Work::Fix; 2];
    for all in [
        &mut own.draft.exceptions,
        &mut own.draft.topics,
        &mut own.draft.cues,
    ] {
        *all = vec!["語".into(); 21];
    }
    // 1番目は、取り消した根拠と同じなので足せる
    own.evidence = vec![proof(REPORT, Proof::Case); 3];
    own.relations = vec![own.relations[0]; 3];
    own.basis = vec![to(DOC); 51];
    own.remove = vec![id(30); 51];
    let all = failed(&own, &seen());
    let of = |reason| {
        let all = all.iter().filter(|own| own.1 == reason);
        all.map(|own| &*own.2).collect::<Vec<_>>()
    };
    assert_eq!(of(Reason::Lacking), [""]);
    assert_eq!(of(Reason::BadWorks), ["works"]);
    let many = ["exceptions", "topics", "cues", "basis", "remove_relations"];
    assert_eq!(of(Reason::TooManyItems), many);
    let second = ["evidence の2番目の ref", "evidence の3番目の ref"];
    assert_eq!(of(Reason::EvidenceRepeated), second);
    let second = ["relations の2番目", "relations の3番目"];
    assert_eq!(of(Reason::BadRelation), second);
}

/// KBP-11。送れない参照があれば、ほかの誤りや、直す変更案との食い違いより先に、それを返す
#[test]
fn kbp_11_a_withheld_reference_is_told_first() {
    let mut own = good(Action::Link);
    own.reason.clear();
    let evidence = Place::Part(Field::Reference, 1);
    let seen = Seen {
        closed: vec![
            (evidence, Reason::SourceUnknown, None),
            (Place::Relation(1), Reason::RefWithheld, None),
        ],
        ..seen()
    };
    let codes: Vec<_> = failed(&own, &seen).into_iter().map(|own| own.1).collect();
    assert_eq!(
        codes,
        [Reason::RefWithheld, Reason::Lacking, Reason::SourceUnknown]
    );
    let last = Revised {
        seen: 1,
        ..last(State::Withdrawn, true)
    };
    for last in [None, Some((&last, 5))] {
        let talk = Some(Conversation::NoFile);
        let known = |own: &Basis| Ok::<_, Reject>(open(own));
        let caller = called(&actors(), 60, Reader::AnyAi);
        let done = write(
            &mut ids(),
            &request(),
            &caller,
            &own,
            last,
            &seen,
            talk,
            known,
        );
        assert_eq!(done.unwrap_err().reason, Reason::RefWithheld);
    }
}

/// 古い版への改訂は、今の版と同じ内容でも、版の食い違いとして断る
#[test]
fn a_stale_revision_is_a_conflict_even_when_nothing_changes() {
    let mut own = good(Action::Revise);
    bare(&mut own);
    (own.draft, own.target) = (draft(), Some(known(9, 1)));
    let expected = (Check::Base, Reason::KnowledgeChanged, "target".to_owned());
    assert_eq!(failed(&own, &seen()), [expected]);
}

/// KBP-16。循環のない関係に足すと循環になるかは、足した後の全体を調べたのと同じ。種類は混ぜない
#[test]
fn kbp_16_a_cycle_is_found_exactly_when_there_is_one() {
    let mut seed = 7_u64;
    let mut roll = |most: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % most
    };
    let kinds = [Relation::Premise, Relation::General, Relation::Supersedes];
    // 矢の先のないものを、順に外す。残れば循環している
    let looped = |edges: &[(Relation, Ulid, Ulid)], kind| {
        let mut left: Vec<_> = edges.iter().filter(|own| own.0 == kind).collect();
        loop {
            let from: BTreeSet<_> = left.iter().map(|own| own.1).collect();
            let before = left.len();
            left.retain(|own| from.contains(&own.2));
            if left.len() == before {
                return before > 0;
            }
        }
    };
    let (mut met, mut free) = (0, 0);
    for _ in 0..3000 {
        let mut edges: Vec<(Relation, Ulid, Ulid)> = Vec::new();
        for _ in 0..roll(12) {
            let mut end = || id(6 + u128::from(roll(5)));
            let (from, to) = (end(), end());
            let edge = (kinds[roll(3) as usize], from, to);
            edges.push(edge);
            if looped(&edges, edge.0) {
                edges.pop();
            }
        }
        let kind = kinds[roll(3) as usize];
        let other = known(6 + u128::from(roll(3)), 1);
        let retire = kind == Relation::Supersedes;
        let mut own = good(if retire { Action::Retire } else { Action::Link });
        let added = match retire {
            true => (kind, other.id(), id(9)),
            false => (kind, id(9), other.id()),
        };
        (own.replaced_by, own.relations) = match retire {
            true => (Some(other), vec![]),
            false => (None, vec![(kind, other)]),
        };
        let mut seen = seen();
        seen.newest.insert(other.id(), (1, State::Current));
        seen.edges.clone_from(&edges);
        edges.push(added);
        let expected = looped(&edges, kind);
        let found = failed(&own, &seen).iter().any(|own| own.0 == Check::Cycle);
        assert_eq!(found, expected, "{edges:?}");
        *if expected { &mut met } else { &mut free } += 1;
    }
    assert!(met > 100 && free > 100, "{met} {free}");
}

fn ids() -> impl FnMut() -> Ulid {
    let mut next = 100;
    move || {
        next += 1;
        id(next)
    }
}

/// 一つだけの元を、どこにも送れるものとする
fn open(own: &Basis) -> BTreeMap<Obj, Scope> {
    [(own.first().unwrap(), Scope::OPEN)].into()
}

fn written(own: &Proposal, last: Option<&Revised>) -> Result<Outcome, Reject> {
    let talk = Some(Conversation::NoFile);
    let (ids, request, seen) = (&mut ids(), request(), seen());
    let known = |own: &Basis| Ok::<_, Reject>(open(own));
    let last = last.map(|own| (own, 5));
    let caller = called(&actors(), 60, Reader::AnyAi);
    write(ids, &request, &caller, own, last, &seen, talk, known)
}

fn last(state: State, readable: bool) -> Revised {
    let now = Current {
        version: 2,
        rev: 4,
        state,
        action: Action::Revise,
        target: Some(id(9)),
        authors: vec![By::Name(id(50)), By::Wmh(id(60))],
        source: None,
        readable,
        restores: None,
    };
    Revised {
        id: id(40),
        seen: 2,
        now: Some(now),
    }
}

/// 値の元には、対象、置き換える知識、根拠、本文の元、前の版のすべてが入る。`links` で返すのは、本文の元、対象、
/// 置き換える知識だけ。文章は、全部が一度ずつ書かれる
#[test]
fn kbp_8_a_proposal_is_tied_to_everything_it_shows() {
    let sources = |own: &Proposal, last| {
        let changes = written(own, last).unwrap().changes;
        let (mut all, mut cited, mut texts) = (vec![], vec![], vec![]);
        for change in changes {
            match change {
                Change::Create(new) => {
                    for (obj, own) in new.iter().filter(|own| own.0.kind() == Kind::Proposal) {
                        all.extend(own.basis.iter().map(|own| own.first().unwrap().to_string()));
                        assert_eq!(obj.part(), Some(if last.is_some() { 5 } else { 1 }));
                    }
                }
                // 発端はないので、本文の元だけ
                Change::Refs { all, .. } => cited.extend(all.iter().map(ToString::to_string)),
                Change::Text(own) => texts.push((own.field, own.body)),
                Change::Event(own) => {
                    assert_eq!((own.kind, last.is_some()), (EventKind::State, true))
                }
                _ => {}
            }
        }
        (all, cited, texts)
    };
    let doc = DOC.replace("@1", "");
    let [nine, eight] = [known(9, 2), known(8, 1)].map(|own| own.to_string());
    let (all, cited, texts) = sources(&good(Action::New), None);
    assert_eq!(all, [&*doc, &eight]);
    assert_eq!(cited, [DOC, &*eight]);
    // 何を変えるかを省けば、要点になる
    assert!(texts.contains(&(Field::About, "要点".into())) && texts.len() == 14);
    let open = last(State::Returned, true);
    let (all, cited, _) = sources(&good(Action::Revise), Some(&open));
    let before = format!("kbp:proposal/{}@2", id(40));
    assert_eq!(all, [doc, nine.clone(), REPORT.into(), before]);
    assert_eq!(cited, [DOC, &nine]);
    let (.., texts) = sources(&good(Action::Retire), None);
    assert!(texts.contains(&(Field::Title, "題".into())));
}

/// 51、60、61はエージェントで、50は51と同じ人の名前。70は人、80は自動処理
fn actors() -> Actors {
    let actor = |number, kind, linked: Option<Ulid>| {
        let (text, name) = (id(1), None);
        let own = Actor {
            id: id(number),
            kind,
            origin: linked.map_or(Origin::Wmh, |own| {
                let linked = Some(own);
                Origin::Kbp { text, name, linked }
            }),
            seen: linked.is_none().then_some((Standing::Active, Time(1))),
            source: None,
        };
        (own.id, own)
    };
    let agents = [51, 60, 61].map(|own| actor(own, ActorKind::Agent, None));
    let more = [
        actor(50, ActorKind::Agent, Some(id(51))),
        actor(70, ActorKind::Person, None),
        actor(80, ActorKind::Automation, None),
    ];
    Actors {
        all: agents.into_iter().chain(more).collect(),
        automation: Some(id(1)),
    }
}

fn called(actors: &Actors, who: u128, reader: Reader) -> Caller {
    let given = Given {
        actor_arg: Some(Claim::Wmh(id(who))),
        reader_arg: Some(reader),
        ..Given::default()
    };
    let named = given.named().unwrap();
    actors.caller(named, Err(Reason::KindUnknown)).unwrap()
}

/// 直しと取り下げは、送れるか、今の版か、終わっていないか、の順に見る。取り下げは、書いた担当か人だけ
#[test]
fn a_revision_or_withdrawal_is_refused_in_order() {
    let own = good(Action::Revise);
    let old = |own: Revised| Revised { seen: 1, ..own };
    let refused = |last: Revised| written(&own, Some(&last)).unwrap_err().reason;
    let done = State::Withdrawn;
    assert_eq!(refused(old(last(done, false))), Reason::RefWithheld);
    assert_eq!(refused(old(last(done, true))), Reason::ProposalChanged);
    assert_eq!(refused(last(done, true)), Reason::ProposalFinished);
    let mut none = last(done, true);
    none.now = None;
    assert_eq!(refused(none), Reason::NoProposal);
    let other = written(&good(Action::Link), Some(&last(State::Open, true)));
    assert_eq!(other.unwrap_err().reason, Reason::OtherTarget);

    let actors = actors();
    let withdraw = |who: u128, last: Revised, reader: Reader| {
        let caller = called(&actors, who, reader);
        let done = withdraw(&mut ids(), &request(), &actors, &caller, &last, "", None);
        done.map(|own| own.items[0].state).map_err(|own| own.reason)
    };
    let gone = Ok(Some(State::Withdrawn));
    let open = |readable| last(State::Open, readable);
    // 前の版を書いた担当と、名前で書いた後に結んだ同じ人は、読めなくなっていても取り下げられる
    for (who, last, expected) in [
        (60, open(false), gone),
        (51, open(false), gone),
        (61, open(true), Err(Reason::NotAuthor)),
        (61, old(last(done, false)), Err(Reason::RefWithheld)),
        (60, old(last(done, true)), Err(Reason::ProposalChanged)),
        (60, last(done, true), Err(Reason::ProposalFinished)),
    ] {
        assert_eq!(withdraw(who, last, Reader::AnyAi), expected, "{who}");
    }
    assert_eq!(withdraw(70, open(true), Reader::Human), gone);
    // 「元に戻す」変更案は、だれも取り下げられない。エージェントには、採否と同じに、人が決めることを示す
    for (who, reader, reason) in [
        (60, Reader::AnyAi, Reason::RestoringNeedsPerson),
        (61, Reader::AnyAi, Reason::RestoringNeedsPerson),
        (70, Reader::Human, Reason::RestoringStays),
        (70, Reader::AnyAi, Reason::RestoringStays),
    ] {
        let mut last = open(true);
        last.now.as_mut().unwrap().restores = Some(known(1, 1));
        assert_eq!(withdraw(who, last, reader), Err(reason), "{who}");
    }
}

/// KBP-3、6、7。採否は、送れるか、見ていた版と更新番号か、状態、決めてよい人か、機械検査、の順に断る。人は、自分の案も
/// 決められる。知識が変わったために外れた検査は、直して出し直せるように、食い違いとして返す
#[test]
fn kbp_6_a_judgment_is_refused_in_order() {
    use Reason::*;
    use State::*;
    let actors = actors();
    let ai = || Reader::AnyAi;
    let person = Claim::Wmh(id(70));
    let behalf = |who| proxied(&actors, who, &person, Err(KindUnknown), Some(TURN)).unwrap();
    // 判断する人、読む相手、読めるか、見ていた更新番号、今の状態、判断、理由
    let turned = |who, reader, readable, rev, state, to| {
        let caller = match who {
            // 60が、70の判断を代わりに記録する
            0 => behalf(60).0,
            _ => called(&actors, who, reader),
        };
        let mut last = last(state, readable);
        last.now.as_mut().unwrap().authors[0] = By::Wmh(id(if who == 61 { 70 } else { 50 }));
        let (ids, asked, talk) = (&mut ids(), request(), Some(Conversation::NoFile));
        let done = turn_down(ids, &asked, &actors, &caller, &last, rev, to, "理由", talk);
        done.map(|own| assert_eq!(own.items[0].state, Some(to)))
            .map_err(|own| own.reason)
    };
    #[rustfmt::skip]
    let cases = [
        (turned(60, ai(), false, 9, Accepted, Returned), Err(RefWithheld)),
        (turned(60, ai(), true, 9, Accepted, Returned), Err(ProposalChanged)),
        (turned(60, ai(), true, 4, Accepted, Returned), Err(ProposalFinished)),
        (turned(60, ai(), true, 4, Returned, Returned), Err(ProposalReturned)),
        (turned(60, ai(), true, 4, Open, Returned), Err(OwnJudged)),
        (turned(80, ai(), true, 4, Open, Returned), Err(AutomationJudges)),
        (turned(70, ai(), true, 4, Open, Returned), Err(JudgeAsPerson)),
        (turned(61, ai(), true, 4, Open, Rejected), Err(PersonsProposal)),
        (turned(61, ai(), true, 4, Open, Returned), Ok(())),
        (turned(70, Reader::Human, true, 4, Returned, Rejected), Ok(())),
        // 代わりに記録するなら、自分の案でも決められる。読めるかは、記録する担当で見る
        (turned(0, ai(), true, 4, Open, Rejected), Ok(())),
        (turned(0, ai(), false, 4, Open, Rejected), Err(RefWithheld)),
        (turned(0, ai(), true, 4, Accepted, Rejected), Err(ProposalFinished)),
    ];
    for (at, (found, expected)) in cases.into_iter().enumerate() {
        assert_eq!(found, expected, "{at}");
    }

    type Edit = fn(&mut Adoption);
    type Answer = Result<(), Reason>;
    let accepted = |who, reader, edit: Edit| {
        let own = plain(Action::Link);
        let now = last(Open, true).now.unwrap();
        let mut read = Adoption {
            now: kbp_rules::proposal::Current {
                action: own.action,
                ..now
            },
            seen: seen(),
            around: Around {
                target: Some(held(9)),
                replaces: vec![],
                narrowed: vec![],
            },
            kept: vec![],
            used: vec![],
            loops_unseen: false,
            erased: false,
            saved: Version {
                obj: Obj::new(Kind::Proposal, id(40), Some(2)).unwrap(),
                own: Proposal {
                    evidence: vec![proof(DOC, Proof::Case)],
                    ..own
                },
                texts: vec![],
                evidence: vec![],
                cancel: vec![],
                author: By::Wmh(id(60)),
            },
        };
        edit(&mut read);
        let caller = match who {
            0 => behalf(60).0,
            _ => called(&actors, who, reader),
        };
        let known = |own: &Basis| Ok::<_, Reject>(open(own));
        let (ids, asked, given) = (&mut ids(), request(), (id(40), 2, 4));
        accept(
            ids,
            &asked,
            &actors,
            &caller,
            given,
            Some(&read),
            None,
            "",
            None,
            known,
        )
        .map(|own| {
            assert_eq!(own.items.len(), 2);
            let decided = own.changes.iter().find_map(|own| match own {
                Change::Decide(own) => Some((own.by_author, own.decided)),
                _ => None,
            });
            let proxy = who == 0;
            let author = proxy || who == 60;
            assert_eq!(decided, Some((author, proxy.then(|| By::Wmh(id(70))))));
        })
        .map_err(|own| own.reason)
    };
    let untie: Edit = |own| {
        conflict(own.around.target.as_mut().unwrap());
        own.seen.target = own.around.target.as_ref().map(|own| own.own.clone());
        own.saved.own.evidence.clear();
        own.saved.own.remove = vec![id(40)];
    };
    let scope: Edit = |own| {
        let now = Some(&["codex"][..]);
        (own.saved.own, own.now.action) = (good(Action::Scope), Action::Scope);
        own.saved.own.scope = loosening(&[], now);
    };
    let hidden: Edit = |own| {
        let closed = (Place::Named("target"), RefWithheld, None);
        (own.seen.closed, own.now.state) = (vec![closed], State::Accepted);
    };
    #[rustfmt::skip]
    let cases: [(u128, Reader, Edit, Answer); 20] = [
        // 根拠を足すだけなら、作成者も決められる
        (60, ai(), |_| {}, Ok(())),
        (61, ai(), |_| {}, Ok(())),
        (60, ai(), hidden, Err(RefWithheld)),
        (60, ai(), untie, Err(OwnProposal)),
        (61, ai(), untie, Err(PersonDecides)),
        (70, Reader::Human, untie, Ok(())),
        (0, ai(), untie, Ok(())),
        (0, ai(), hidden, Err(RefWithheld)),
        (0, ai(), |own| own.saved.own.remove = vec![id(99)], Err(KnowledgeMoved)),
        (61, ai(), |own| newest(&mut own.seen, 9, 3, State::Current), Err(KnowledgeMoved)),
        (61, ai(), |own| own.saved.own.evidence = vec![proof(REPORT, Proof::Case)], Err(KnowledgeMoved)),
        (61, ai(), |own| own.saved.own.remove = vec![id(99)], Err(KnowledgeMoved)),
        // 消した文章があることは、送れるかを見てから示す
        (61, ai(), |own| own.erased = true, Err(TextErased)),
        (61, ai(), |own| (own.erased, own.seen.closed) = (true, vec![(Place::Named("target"), RefWithheld, None)]), Err(RefWithheld)),
        // 緩めるのは、人が本人として行うときだけ。代わりでも、送れるかを先に見る
        (61, ai(), scope, Err(ScopeNeedsPerson)),
        (70, ai(), scope, Err(JudgeAsPerson)),
        (70, Reader::Human, scope, Ok(())),
        (0, ai(), scope, Err(ScopeNeedsPerson)),
        (0, ai(), |own| (own.saved.own.action, own.now.readable) = (Action::Scope, false), Err(RefWithheld)),
        // 鍵の形の文字列は、書き手が確かめているので、採用では見ない
        (61, ai(), |own| own.saved.own.reason = key(), Ok(())),
    ];
    for (at, (who, reader, edit, expected)) in cases.into_iter().enumerate() {
        assert_eq!(accepted(who, reader, edit), expected, "{at}");
    }
}

const TURN: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=3";

/// `who` が、`decided` の判断を代わりに記録する。足した担当も返す
fn proxied(
    actors: &Actors,
    who: u128,
    decided: &Claim,
    checked: kbp_rules::actors::Answer,
    source: Option<&str>,
) -> Result<(Caller, Vec<Ulid>), Reason> {
    let word = |body| kbp_rules::refs::Worded { id: id(2), body };
    let request = Request {
        source: source.map(|own| to(own).map(word)),
        ..request()
    };
    let caller = called(actors, who, Reader::AnyAi);
    let done = actors.on_behalf(&caller, &request, decided, checked);
    let (caller, outcome) = done.map_err(|own| own.reason)?;
    let added = outcome.changes.iter().filter_map(|own| match own {
        Change::Actor(own) => Some(own.id),
        _ => None,
    });
    let added = added.collect();
    Ok((caller, added))
}

/// KBP-6、31。代わりに記録できるのは、エージェントが、活動中の人の、発端を付けて記録するときだけ。発端は、どの参照でもよい。ほかの
/// エージェント、自動処理、会話、つなぐ前の名前の判断は、記録できない
#[test]
fn kbp_31_only_the_word_of_a_person_is_recorded() {
    use Reason::*;
    let mut joined = actors();
    let named = |number, name: &str, kind, linked| {
        let name = Some(kbp_rules::actors::Name::new(name).unwrap());
        let text = id(1);
        let origin = Origin::Kbp { text, name, linked };
        let (id, seen, source) = (id(number), None, None);
        let own = Actor {
            id,
            kind,
            origin,
            seen,
            source,
        };
        (id, own)
    };
    joined.all.extend([
        named(52, "代わり", ActorKind::Agent, Some(id(60))),
        named(72, "持ち主", ActorKind::Person, Some(id(70))),
    ]);
    for (number, standing) in [(73, Standing::Retired), (74, Standing::Missing)] {
        let mut own = joined.all[&id(70)].clone();
        (own.id, own.seen) = (id(number), Some((standing, Time(1))));
        joined.all.insert(own.id, own);
    }
    let mut alone = joined.clone();
    alone.automation = None;
    let found = |kind, active| {
        let before = None;
        Ok(kbp_rules::actors::Found {
            kind,
            active,
            admin: None,
            before,
        })
    };
    let wmh = |number| Claim::Wmh(id(number));
    let name = |own: &str| Claim::Name(kbp_rules::actors::Name::new(own).unwrap());
    let (none, person) = (Err(KindUnknown), ActorKind::Person);
    let turn = Some(TURN);
    #[rustfmt::skip]
    let cases = [
        (&joined, 60, wmh(70), none, turn, Ok(vec![])),
        (&joined, 60, wmh(70), none, Some("acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=3-5"), Ok(vec![])),
        // 初めて知った人は、一緒に足す
        (&joined, 60, wmh(90), found(person, true), turn, Ok(vec![id(90)])),
        (&joined, 60, wmh(90), found(person, false), turn, Err(ActorRetired)),
        (&joined, 60, wmh(90), none, turn, Err(KindUnknown)),
        (&joined, 60, wmh(90), Err(NotFound), turn, Err(NotFound)),
        (&joined, 60, wmh(90), found(ActorKind::Agent, true), turn, Err(ProxyForAgent)),
        (&joined, 60, wmh(73), none, turn, Err(ActorRetired)),
        (&joined, 60, wmh(74), none, turn, Err(NotFound)),
        (&joined, 60, wmh(60), none, turn, Err(ProxyForAgent)),
        (&joined, 60, wmh(61), none, turn, Err(ProxyForAgent)),
        (&joined, 60, wmh(80), none, turn, Err(ProxyForAgent)),
        (&joined, 60, Claim::Thread(id(70)), none, turn, Err(ProxyForAgent)),
        (&joined, 60, name("代わり"), none, turn, Err(ProxyForAgent)),
        (&joined, 60, name("持ち主"), none, turn, Err(NameAfterConnect)),
        (&joined, 60, name("いない"), none, turn, Err(NotFound)),
        // 人と自動処理は、代わりに記録できない
        (&joined, 70, wmh(70), none, turn, Err(ProxyByOther)),
        (&joined, 80, wmh(70), none, turn, Err(ProxyByOther)),
        // 発端は要る。形の分からない参照や、旧い参照でもよい
        (&joined, 60, wmh(70), none, None, Err(ProxyWithoutSource)),
        (&joined, 60, wmh(70), none, Some("git:1111aaaa@2222bbbb:議事.md#sec=決定"), Ok(vec![])),
        (&joined, 60, wmh(70), none, Some(DOC), Ok(vec![])),
        (&joined, 60, wmh(70), none, Some("wp:goal/1"), Ok(vec![])),
        // つなぐ前の領域
        (&alone, 60, name("持ち主"), none, turn, Ok(vec![])),
        (&alone, 60, name("代わり"), none, turn, Err(ProxyForAgent)),
        (&alone, 60, wmh(70), none, turn, Err(NotConnected)),
    ];
    for (at, (actors, who, decided, checked, source, expected)) in cases.into_iter().enumerate() {
        let done = proxied(actors, who, &decided, checked, source).map(|own| own.1);
        assert_eq!(done, expected, "{at}");
    }
    // 自分を書いたなら、代理ではない。結んだ名前も、同じ人のもの
    for (by, decided, itself) in [
        (wmh(70), wmh(70), true),
        (wmh(70), name("持ち主"), true),
        (wmh(60), name("代わり"), true),
        (wmh(99), wmh(99), true),
        (wmh(60), wmh(70), false),
        (wmh(60), name("持ち主"), false),
        (wmh(70), name("いない"), false),
        (wmh(70), Claim::Thread(id(70)), false),
    ] {
        assert_eq!(
            joined.is_itself(&by, &decided),
            itself,
            "{by:?} {decided:?}"
        );
    }
}

/// 影響が通常の、矛盾のない知識。中身と根拠は [`seen`] の対象と同じ
fn held(number: u128) -> Held {
    let mut own = seen().target.unwrap();
    own.own.impact = Impact::Normal;
    let (obj, opposed, slip) = (known(number, 2), vec![], false);
    Held {
        obj,
        own,
        opposed,
        slip,
    }
}

/// 種類ごとの、根拠も関係も中身も変えない変更案。`new` は、知識8を置き換える
fn plain(action: Action) -> Proposal {
    let mut own = good(action);
    bare(&mut own);
    own.draft = draft();
    own.draft.impact = Some(Impact::Normal);
    own
}

fn judge(own: &Proposal, held: Held) -> (Needed, Option<Why>, usize) {
    let mut around = Around::default();
    match own.action {
        Action::New => around.replaces = some(!own.replaces.is_empty(), held),
        _ => around.target = Some(held),
    }
    let own = needed(own, &around);
    (own.needed, own.why, own.of.len())
}

fn conflict(held: &mut Held) {
    let tie = (id(40), Relation::Conflict, known(5, 1));
    held.own.now.relations.push(tie);
}

fn high(held: &mut Held) {
    held.own.own.impact = Impact::High;
}

/// 設計書4章「誰が決めるか」の表と箇条書き。影響が「大」の知識では、影響も「大」のまま渡す
#[test]
fn kbp_7_who_decides_follows_the_design() {
    use Action::*;
    type Edit = fn(&mut Proposal, &mut Held);
    type Answer = (Needed, Option<Why>);
    const AUTHOR: Answer = (Needed::Author, None);
    const OTHER: Answer = (Needed::Other, None);
    const IMPACT: Answer = (Needed::Person, Some(Why::HighImpact));
    const CONFLICT: Answer = (Needed::Person, Some(Why::Conflict));
    fn add(own: &mut Proposal, to_: &str) {
        own.evidence.push(proof(to_, Proof::Counter));
    }
    fn untie(own: &mut Proposal, held: &mut Held) {
        conflict(held);
        own.remove = vec![id(40)];
    }
    const NEW: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCVF";
    #[rustfmt::skip]
    let cases: &[(Action, Edit, Answer)] = &[
        // 根拠を足すだけ。反例でも、影響が「大」でも
        (Link, |own, held| { high(held); add(own, NEW) }, AUTHOR),
        // 照合例を足すだけ。外すのは別の人で、影響が「大」の知識の、出るべき例なら人
        (Link, |own, held| { high(held); own.show = vec!["例".into()]; own.hide = vec!["外".into()] }, AUTHOR),
        (Link, |own, _| own.forget = vec![id(60)], OTHER),
        (Link, |own, held| { high(held); own.forget = vec![id(61)] }, OTHER),
        (Link, |own, held| { high(held); own.forget = vec![id(61), id(60)] }, IMPACT),
        // 誤字の直し：題、要点、本文の、合わせて20字以下。影響が「大」なら使えない
        (Revise, |own, _| own.draft.title = "代".into(), AUTHOR),
        (Revise, |own, held| { keep_high(own, held); own.draft.summary = "用点".into() }, OTHER),
        (Revise, |own, _| own.draft.body = format!("## 本{}文\n\n一行", long(20)), AUTHOR),
        (Revise, |own, _| own.draft.body = format!("## 本{}文\n\n一行", long(21)), OTHER),
        (Revise, |own, _| { own.draft.body += &long(10); own.draft.title += &long(10) }, AUTHOR),
        (Revise, |own, _| { own.draft.body += &long(10); own.draft.title += &long(11) }, OTHER),
        // 数字：変わった所か、その両隣の1字
        (Revise, |own, held| { held.own.own.title = "1.5".into(); own.draft.title = "15".into() }, OTHER),
        (Revise, |own, held| { held.own.own.title = "１度目".into(); own.draft.title = "１回目".into() }, OTHER),
        (Revise, |own, held| { held.own.own.title = "二つ".into(); own.draft.title = "三つ".into() }, OTHER),
        (Revise, |own, held| { held.own.own.title = "3回目だ".into(); own.draft.title = "3回目た".into() }, AUTHOR),
        // 続けては使えない。ほかを一つでも変えれば、誤字の直しではない
        (Revise, |own, held| { held.slip = true; own.draft.title = "代".into() }, OTHER),
        (Revise, |own, _| { own.draft.title = "代".into(); own.draft.env_note = "環".into() }, OTHER),
        (Revise, |own, _| { own.draft.title = "代".into(); own.basis.clear() }, OTHER),
        (Revise, |own, _| { own.draft.title = "代".into(); add(own, NEW) }, OTHER),
        (Revise, |own, _| own.draft.support = Some(Support::Refuted), OTHER),
        (Revise, |own, _| { own.draft.title = "代".into(); teach(own, "対象", &["別"]) }, OTHER),
        // 別の人：新規、統合、廃止、根拠の取り消し、関係の変更
        (New, |own, _| own.replaces.clear(), OTHER),
        (New, |_, _| {}, OTHER),
        (Retire, |_, _| {}, OTHER),
        (Link, |own, held| { high(held); own.cancel = vec![(id(20), "誤り".into())] }, OTHER),
        (Link, |own, _| own.relations = vec![(Relation::Conflict, known(7, 1))], OTHER),
        (Link, |own, held| { conflict(held); own.remove = vec![id(30)] }, OTHER),
        // 影響が「大」の知識を弱める
        (Retire, |_, held| high(held), IMPACT),
        (New, |_, held| high(held), IMPACT),
        (Revise, |own, held| { keep_high(own, held); own.draft.exceptions.clear() }, IMPACT),
        (Revise, |own, held| { keep_high(own, held); own.draft.exceptions = vec!["例外だ".into()] }, IMPACT),
        (Revise, |own, held| { keep_high(own, held); own.draft.exceptions.insert(0, "別".into()) }, OTHER),
        (Revise, |_, held| high(held), IMPACT),
        (Revise, |own, _| own.draft.impact = Some(Impact::High), OTHER),
        (Revise, |own, held| { keep_high(own, held); own.draft.topics = vec!["別".into()] }, IMPACT),
        (Revise, |own, held| { keep_high(own, held); own.draft.cues.clear() }, IMPACT),
        (Revise, |own, held| { keep_high(own, held); own.draft.works = vec![Work::Fix] }, IMPACT),
        (Revise, |own, held| { keep_high(own, held); own.draft.works.push(Work::Fix) }, OTHER),
        (Revise, |own, held| { keep_high(own, held); held.own.own.works.clear() }, IMPACT),
        (Revise, |own, held| { keep_high(own, held); own.draft.works.clear() }, OTHER),
        (Revise, |own, _| own.draft.exceptions.clear(), OTHER),
        // 矛盾の決着。どちらの側からの関係でも。新しい、原文と照合した根拠があれば、別の人
        (Link, untie, CONFLICT),
        (Revise, untie, CONFLICT),
        (Retire, |_, held| conflict(held), CONFLICT),
        (Retire, |_, held| held.opposed = vec![known(8, 1)], CONFLICT),
        (Retire, |_, held| { high(held); held.opposed = vec![known(8, 1)] }, IMPACT),
        (New, |_, held| held.opposed = vec![known(8, 1)], CONFLICT),
        (New, |own, held| { held.opposed = vec![known(8, 1)]; add(own, NEW) }, OTHER),
        (Link, |own, held| { untie(own, held); add(own, NEW) }, OTHER),
        (Link, |own, held| { untie(own, held); add(own, NEW); own.evidence[0].depth = Depth::Secondary }, CONFLICT),
        // 写した根拠と、箇所だけを変えた根拠は、新しくない。新しい版なら、新しい
        (New, |own, held| { held.opposed = vec![known(8, 1)]; add(own, REPORT) }, CONFLICT),
        (Link, |own, held| { untie(own, held); add(own, &format!("{REPORT}#sec=別")) }, CONFLICT),
        (Link, |own, held| { untie(own, held); held.own.now.evidence[0].1 = to(DOC); add(own, &DOC.replace("@1", "@2")) }, OTHER),
        (Link, |own, held| { untie(own, held); held.own.now.evidence[0].1 = to(DOC); add(own, &format!("{DOC}#line=3")) }, CONFLICT),
    ];
    for (at, (action, edit, expected)) in cases.iter().enumerate() {
        let (mut own, mut held) = (plain(*action), held(9));
        edit(&mut own, &mut held);
        let (needed, why, of) = judge(&own, held);
        assert_eq!((needed, why), *expected, "{at}");
        assert_eq!(of, usize::from(why.is_some()), "{at}");
    }
}

/// 一か所だけを変えた変更案を無作為に作り、何を変えたかから直に決めた答えと比べる
#[test]
fn kbp_7_who_decides_agrees_with_a_plain_reading() {
    let mut seed = 11_u64;
    let mut roll = |most: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize % most
    };
    // 変わった所の、最も短い取り方を総当たりで探し、字数と、数字が触れるかを返す
    let region = |old: &[char], new: &[char]| {
        let most = old.len().min(new.len());
        let fits = |head: &usize| old[..*head] == new[..*head];
        let head = (0..=most).rev().find(fits).unwrap();
        let ends = |tail: &usize| old[old.len() - tail..] == new[new.len() - tail..];
        let tail = (0..=most - head).rev().find(ends).unwrap();
        let near = [old, new].iter().any(|own| {
            let last = own.len() - tail;
            let near = |(at, c): (usize, &char)| {
                at + 1 >= head && at <= last && ['3', '４', '五'].contains(c)
            };
            own.iter().enumerate().any(near)
        });
        (old.len().max(new.len()) - head - tail, near)
    };
    let mut met: BTreeMap<String, u32> = BTreeMap::new();
    for _ in 0..6000 {
        let action = Action::ALL[roll(4)];
        let (mut own, mut held) = (plain(action), held(9));
        let (is_high, tied, opposed) = (roll(3) == 0, roll(3) == 0, roll(4) == 0);
        (held.slip, held.opposed) = (roll(6) == 0, some(opposed, known(8, 1)));
        if is_high {
            keep_high(&mut own, &mut held);
        }
        if tied {
            conflict(&mut held);
        }
        let mut fresh = false;
        let mut prove = |own: &mut Proposal, at: usize| {
            // 新しい資料、前と同じ資料、箇所だけが違うもの、照合していないもの
            let moved = format!("{REPORT}#line=2");
            let to_ = [DOC, REPORT, &moved, DOC][at];
            own.evidence.push(proof(to_, Proof::Support));
            if at == 3 {
                own.evidence[0].depth = Depth::Unchecked;
            }
            fresh = at == 0;
        };
        let (mut weak, mut settles, mut author) = (false, false, false);
        match action {
            Action::New | Action::Retire => {
                (weak, settles) = (true, tied || opposed);
                if action == Action::New && roll(2) == 0 {
                    prove(&mut own, roll(4));
                }
            }
            Action::Scope | Action::Words => unreachable!(),
            Action::Link => match roll(5) {
                0 => {
                    prove(&mut own, roll(4));
                    author = true;
                }
                1 => own.cancel = vec![(id(20), "a".into())],
                2 => own.relations = vec![(Relation::Premise, known(7, 1))],
                3 => own.remove = vec![id(30)],
                _ if tied => {
                    own.remove = vec![id(40)];
                    settles = true;
                    if roll(2) == 0 {
                        prove(&mut own, roll(4));
                    }
                }
                _ => continue,
            },
            Action::Revise => match roll(9) {
                0 => {
                    own.draft.exceptions.clear();
                    weak = true;
                }
                1 => {
                    own.draft.cues = vec!["ほか".into()];
                    weak = true;
                }
                2 => own.draft.topics.push("足す".into()),
                3 => {
                    own.draft.works = vec![Work::Test];
                    weak = true;
                }
                4 => own.draft.checked_scope = "別".into(),
                5 => own.basis.clear(),
                _ => {
                    let old: Vec<char> = (0..30).map(|_| letter(&mut roll)).collect();
                    let most = [4, 26][roll(2)];
                    let (from, size) = (roll(31), roll(most));
                    let mut new = old.clone();
                    let more: Vec<char> = (0..roll(most)).map(|_| letter(&mut roll)).collect();
                    new.splice(from..(from + size).min(30), more);
                    let place = |own: &mut [&mut String; 3], at: usize, text: &[char]| {
                        *own[at] = text.iter().collect();
                    };
                    let (at, draft, was) = (roll(3), &mut own.draft, &mut held.own.own);
                    let parts = [&mut draft.title, &mut draft.summary, &mut draft.body];
                    place(&mut { parts }, at, &new);
                    let parts = [&mut was.title, &mut was.summary, &mut was.body];
                    place(&mut { parts }, at, &old);
                    let (size, near) = region(&old, &new);
                    // 空にはできない
                    if new.iter().collect::<String>().trim().is_empty() || old == new {
                        continue;
                    }
                    author = size <= 20 && !near && !held.slip && !is_high;
                }
            },
        }
        let expected = match (weak && is_high, settles && !fresh, author) {
            (true, ..) => (Needed::Person, Some(Why::HighImpact)),
            (_, true, _) => (Needed::Person, Some(Why::Conflict)),
            (.., true) => (Needed::Author, None),
            _ => (Needed::Other, None),
        };
        let (needed, why, _) = judge(&own, held.clone());
        assert_eq!((needed, why), expected, "{own:?}\n{held:?}");
        *met.entry(format!("{action:?} {needed:?} {why:?}"))
            .or_default() += 1;
    }
    // どの種類でも、あり得る答えのすべてが、十分に出ている
    assert!(
        met.len() == 12 && met.values().all(|own| *own > 50),
        "{met:#?}"
    );
}

/// 時々、数字を混ぜる
fn letter(roll: &mut impl FnMut(usize) -> usize) -> char {
    match roll(40) {
        0 => ['3', '４', '五'][roll(3)],
        _ => ['あ', 'い', 'う', 'え'][roll(4)],
    }
}

/// 影響が「大」のままにする
fn keep_high(own: &mut Proposal, held: &mut Held) {
    high(held);
    own.draft.impact = Some(Impact::High);
}
