//! 消すと形が変わるもの（docs/detail.md 9章）の試験：照合の語と例、担当の名前、取り込み元の登録。

use kbp_rules::actors::{ActorKind, Claim, Name};
use kbp_rules::change::Operation;
use kbp_rules::collection::{Class, Edit, Rule};
use kbp_rules::matching::Asked;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::scope::Wanted;
use kbp_rules::setup::{NewActor, add};
use kbp_rules::visibility::{Reader, Scope};
use serde_json::json;

use super::change::{applied, dump, fresh, owner, request};
use super::collection::register;
use super::documents;
use super::redact::{SECRET, left_in, redact, redact_as, refused, started};
use super::restore::{again, back_up, put, ruin};
use super::scopes::{deny, now, rows};
use super::*;
use crate::{ChangeError, even};

/// 移したDBのほかに、残りがないか
fn clean(root: &Path, secret: &str) {
    let mut left = left_in(root, secret);
    left.retain(|own| !own.starts_with("backups/broken-"));
    assert_eq!(left, Vec::<String>::new());
}

/// 消した跡どうしや、跡の文字で当たらない。対象の語が残っていない知識は出ず、跡のある例は試さない。ほかの語と例は、そのまま使う。
/// 消した後の採用も止まらない
#[test]
fn erased_words_and_examples_are_not_used() {
    use super::proposal::{accept, draft_of, propose};
    let dir = TempDir::new("erased-words");
    let (store, root) = started(&dir, "root", "関係のない話");
    super::review::join(&store);
    let adopted = |topics: &[&str], cues: &[&str], show: &[&str]| {
        let mut own = draft_of(&format!("架空{}", topics.concat()), None, &[], &[]);
        let all = |own: &[&str]| own.iter().map(|own| (*own).to_owned()).collect::<Vec<_>>();
        (own.draft.topics, own.draft.cues) = (all(topics), all(cues));
        own.draft.env_note.clear();
        (own.show, own.hide) = (all(show), vec!["無関係".into()]);
        let plan = applied(propose(&store, &own, None)).items[0].obj;
        let done = applied(accept(&store, plan, fresh()));
        let mut all = done.items.iter().map(|own| own.obj);
        all.find(|own| own.kind() == Kind::Knowledge).unwrap()
    };
    let secret = format!("{SECRET}語");
    let gone = adopted(
        &[&secret],
        &["残る場面"],
        &[&format!("{secret}と残る場面の話")],
    );
    let left = adopted(
        &[&format!("別の{secret}"), "残る対象"],
        &[&secret],
        &["残る対象の話"],
    );
    let found = |text: &str| -> Vec<Obj> {
        let asked = Asked {
            text: even(text),
            ..Asked::default()
        };
        let read = |view: &crate::View| {
            let all = view.dictionary()?;
            Ok(all
                .matched(&asked)
                .1
                .iter()
                .map(|own| own.own.obj)
                .collect())
        };
        store.view(&Reader::Human, read).unwrap()
    };
    assert_eq!(found("残る場面"), [gone]);
    redact(&store, &secret);
    assert_eq!(left_in(&root, &secret), Vec::<String>::new());
    for text in ["残る場面", "［消去］", "[消去]", "別の［消去］"] {
        assert_eq!(found(text), [], "{text}");
    }
    assert_eq!(found("残る対象"), [left]);
    let tested = |only| {
        let all = store.view(&Reader::Human, |view| view.tested(only));
        let all = all.unwrap().into_iter();
        all.map(|own| (own.own.own.text, own.ok))
            .collect::<Vec<_>>()
    };
    assert_eq!(tested(None), []);
    assert_eq!(tested(Some(gone.id())), []);
    assert_eq!(
        tested(Some(left.id())),
        [("残る対象の話".into(), true), ("無関係".into(), true)]
    );
    let more = adopted(&["新しい対象"], &[], &["新しい対象の話"]);
    assert_eq!(found("新しい対象"), [more]);
}

/// 担当の名前も消え、その名前では操作できなくなる。操作する人自身の、結んでいない名前なら、何も消さない
#[test]
fn kbp_21_an_actor_name_is_erased() {
    let dir = TempDir::new("erased-name");
    let (store, root) = started(&dir, "root", "関係のない話");
    let name = Name::new(&format!("架空の担当 {SECRET}")).unwrap();
    let asked = request(Operation::ActorAdd, Some(owner()));
    let new = NewActor::Name(name.clone(), ActorKind::Agent);
    applied(store.change(&asked, &json!({}), |now| {
        add(&mut fresh, &asked, &now.actors, &now.caller, &new)
    }));
    let old = back_up(&store, None);
    let own = redact(&store, SECRET);
    let found: Vec<_> = own
        .found
        .iter()
        .map(|own| (own.obj.kind(), own.name.as_deref()))
        .collect();
    assert_eq!(found, [(Kind::Actor, Some("架空の担当 ［消去］"))]);
    clean(&root, SECRET);
    let capture = || {
        let asked = request(Operation::Capture, Some(Claim::Name(name.clone())));
        store.change(&asked, &json!({}), |_| Ok::<_, Reason>(Default::default()))
    };
    assert!(matches!(capture(), Err(ChangeError::Refused(_))));
    // DBを失って、控えと記録だけから戻しても、名前は戻らない
    ruin(&root, 1);
    again(&store, &old);
    clean(&root, SECRET);
    assert!(matches!(capture(), Err(ChangeError::Refused(_))));

    let before = dump(&store);
    let own = redact_as(&store, fresh(), super::change::OWNER);
    assert_eq!(refused(own), Reason::OwnNameHit);
    assert_eq!(dump(&store), before);
}

/// 型の一つだけが codex に送れない登録と、使った文書、`docs/a.md` を元にした知識
fn collected(store: &Store) -> (documents::Used, Obj) {
    let used = documents::begin(store);
    let rule = |pattern: &str, denied: &[&str]| Rule {
        pattern: pattern.into(),
        class: Class::Document,
        wanted: Wanted {
            ai: Some(deny(denied).ai),
            external: None,
        },
    };
    let rules = Some(vec![rule("docs/x/**", &["codex"]), rule("**", &[])]);
    let to = Edit {
        rules,
        ..Edit::default()
    };
    applied(documents::set(store, fresh(), &to));
    let known = documents::known(store, "docs/a.md");
    (used, known)
}

/// 厳しい型の文字が消えても、外れない。文書の値は、全体とすべての型を合わせたものになり、元にした知識へも伝わる。どこから戻しても、
/// 緩まず、消した文字も戻らない
fn a_pattern_is_erased(name: &str, back: impl Fn(&Store, &Path, [&crate::Backup; 2])) {
    let dir = TempDir::new(name);
    let (store, root) = started(&dir, "root", "関係のない話");
    let (used, known) = collected(&store);
    let outside = dir.join("外");
    fs::create_dir(&outside).unwrap();
    let shots = [None, Some(&*outside)].map(|to| back_up(&store, to));
    let codex: Scope = deny(&["codex"]);
    assert_eq!(now(&store, known), Some(deny(&[])));
    let strict = |why: &str| {
        for own in used.keys().chain([&known]) {
            assert_eq!(now(&store, *own), Some(codex.clone()), "{why}: {own}");
        }
        assert!(documents::registered(&store).settings.is_erased());
        clean(&root, "docs/x");
    };
    let own = redact(&store, "docs/x");
    let kinds: Vec<_> = own.found.iter().map(|own| own.obj.kind()).collect();
    assert_eq!(kinds, [Kind::Document, Kind::Collection]);
    strict("消した");
    let asks = "SELECT target FROM proposals WHERE restores = 1 AND state = 'open'";
    assert_eq!(rows(&store, asks), [known.id().to_string()]);
    back(&store, &root, [&shots[0], &shots[1]]);
    strict("戻した");

    // 直すと、また型のとおりになる。パスを消した文書だけは、厳しいまま
    let rules = Some(vec![Rule {
        pattern: "**".into(),
        class: Class::Document,
        wanted: Wanted::default(),
    }]);
    let to = Edit {
        rules,
        ..Edit::default()
    };
    applied(documents::set(&store, fresh(), &to));
    documents::check(&store, &documents::paths(&store), "直した");
}

#[test]
fn kbp_21_an_erased_pattern_never_loosens() {
    a_pattern_is_erased("erased-pattern", |store, _, shots| {
        drop(again(store, shots[0]))
    });
}

#[test]
fn kbp_21_an_erased_pattern_never_loosens_without_the_database() {
    a_pattern_is_erased("erased-pattern-lost", |store, root, shots| {
        ruin(root, 1);
        again(store, shots[0]);
    });
}

/// 外へ写した控えは直せないので、消す前の文字のまま。そこから戻しても同じ
#[test]
fn kbp_21_an_erased_pattern_never_loosens_from_an_outside_copy() {
    a_pattern_is_erased("erased-pattern-outside", |store, root, shots| {
        ruin(root, 1);
        let from = crate::Which::File(&shots[1].path);
        super::restore::restore(store, fresh(), from, false).unwrap();
    });
}

/// DBが、消す前の古い写しに替わっているとき
#[test]
fn kbp_21_an_erased_pattern_never_loosens_from_an_older_database() {
    let dir = TempDir::new("erased-pattern-old");
    let (store, root) = started(&dir, "root", "関係のない話");
    let (used, _) = collected(&store);
    let shot = back_up(&store, None);
    let old = super::restore::body(&root);
    redact(&store, "docs/x");
    put(&root, &old);
    again(&store, &shot);
    for own in used.keys() {
        assert_eq!(now(&store, *own), Some(deny(&["codex"])), "{own}");
    }
    clean(&root, "docs/x");
}

/// 消した名前が重なれば、番号を付けて、名指しできる。DBを失って戻しても同じ
#[test]
fn kbp_21_erased_collection_names_stay_distinct() {
    let dir = TempDir::new("erased-names");
    let (store, root) = started(&dir, "root", "関係のない話");
    for repo in ["a", "b"] {
        applied(register(&store, fresh(), repo));
    }
    let old = back_up(&store, None);
    let names = || {
        let all = store.collections().unwrap().into_iter();
        let mut all: Vec<_> = all.map(|own| own.settings.name).collect();
        all.sort();
        all
    };
    for repo in ["a", "b"] {
        let own = redact(&store, &format!("取り込み元 {repo}"));
        assert_eq!(
            own.found[0].name,
            names()
                .into_iter()
                .find(|own| own.contains('消') && (repo == "a" || own.ends_with('2')))
        );
    }
    assert_eq!(names(), ["［消去］", "［消去］2"]);
    ruin(&root, 1);
    again(&store, &old);
    assert_eq!(names(), ["［消去］", "［消去］2"]);
    clean(&root, "取り込み元");
}
