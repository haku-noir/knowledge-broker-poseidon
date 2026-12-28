//! ほかの製品の変化を、値、様子、印、位置とも、まとめて保存する所の試験。尋ねる所は、`kbp` の `tests/follow.rs` で確かめる。

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU32, Ordering};

use kbp_rules::actors::{ActorKind, Claim, Name};
use kbp_rules::change::{Change, Operation, Outcome};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::knowledge::{Depth, Excerpt, NewEvidence, Proof};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::record::{Answer, Condition, Product, Status, Told, Used};
use kbp_rules::refs::Ref;
use kbp_rules::setup::{NewActor, add};
use kbp_rules::visibility::{Provider, Reader, Scope};

use super::change::{OP, applied, dump, fresh, id, owner, request};
use super::knowledge::{adopt, made as knows, prove, write};
use super::redact::left_in;
use super::restore::{again, back_up};
use super::scopes::{deny, new, now, obj, rows};
use super::*;
use crate::{Asked, ChangeError, Followed, Position, Records};
use serde_json::json;

const PRODUCT: Product = Product::Wmh;

fn at(seq: u64) -> Position {
    let generation = Ulid::from_bits(1);
    Position { generation, seq }
}

fn doc(number: u128) -> Obj {
    obj(Kind::WmhDoc, number)
}

fn told(value: Scope, newest: u64) -> Told {
    let condition = Condition {
        status: Status::Ok,
        state: Some("current".into()),
        newest: Some(newest),
        corrected: false,
    };
    Told {
        condition,
        value: Some(value),
        words: None,
    }
}

fn to(own: Obj) -> Ref {
    Ref::parse(&format!("{own}@1")).unwrap()
}

/// `position` で尋ねた値で、初めて使う
fn answers(all: &[Obj], position: Position) -> Records {
    let answers = all.iter().map(|own| {
        let used = Used::all(&to(*own))[0];
        (used, Answer::Told(told(deny(&[]), 1)))
    });
    Records {
        positions: [(PRODUCT, position)].into(),
        answers: answers.collect(),
    }
}

/// 文書を元と根拠に挙げ、抜粋も写した知識
fn cites(store: &Store, own: Obj, position: Position) -> Result<Obj, ChangeError> {
    let refs = [to(own)];
    let used = |now: &crate::Now| now.use_records(&refs, &answers(&[own], position));
    adopt(store, |now, _| used(now).map(|()| Vec::new()))?;
    let known = knows(store, &write("元のある", deny(&[]), &[own]));
    let excerpt = Excerpt {
        body: "写した文".into(),
        copied: true,
    };
    let proof = NewEvidence {
        to: to(own),
        role: Proof::Support,
        depth: Depth::Checked,
        excerpt: Some(excerpt),
        note: None,
    };
    applied(prove(store, known, &[proof]));
    Ok(known)
}

/// 読んだ変化。`all` は、記録と、答えの値と今の版
fn read(
    store: &Store,
    from: Position,
    to: Position,
    all: &[(Obj, Option<(Scope, u64)>)],
) -> Followed {
    let named: BTreeSet<Obj> = all.iter().map(|own| own.0).collect();
    let asked = store
        .asking(PRODUCT, &named, &[])
        .unwrap()
        .into_iter()
        .map(|own| {
            let answer = all.iter().find(|one| one.0 == own.obj);
            let answer = answer.and_then(|own| own.1.clone());
            let told = answer.map(|(value, newest)| {
                let every = own.all().into_iter();
                every
                    .map(|used| (used, told(value.clone(), newest)))
                    .collect()
            });
            Asked {
                told: told.unwrap_or_default(),
                own,
                sure: true,
            }
        });
    Followed {
        product: PRODUCT,
        from,
        to,
        began: Time(50),
        named,
        asked: asked.collect(),
        erased: Vec::new(),
        quoted: Default::default(),
        begun: Vec::new(),
    }
}

/// 記録の第1版が消されたと知らされ、照らした結果が `stays` だったもの
fn erased(store: &Store, mut own: Followed, of: Obj, stays: bool) -> Followed {
    own.erased = Used::all(&to(of));
    let quoted = store.quoted(&own.erased).unwrap().into_iter();
    own.quoted = quoted.map(|own| (own.text, Some(stays))).collect();
    own
}

fn follow(store: &Store, own: &Followed) -> bool {
    store.follow(fresh(), Time(50), own).unwrap().is_some()
}

fn marks(store: &Store, known: Obj) -> Vec<&'static str> {
    let found = store.view(&Reader::Human, |view| view.knowledge(known.id(), None));
    let crate::Found::Shown(own) = found.unwrap() else {
        panic!("{known}")
    };
    own.marks.iter().map(|own| own.kind.name()).collect()
}

/// 抜粋の、返る文
fn excerpts(store: &Store, known: Obj) -> Vec<Option<String>> {
    let (all, _) = store
        .view(&Reader::Human, |view| view.evidence_of(known.id()))
        .unwrap();
    let all = all.into_iter().filter_map(|own| own.excerpt);
    all.map(|own| own.map(|own| own.0)).collect()
}

fn gone() -> Option<String> {
    Some("［消去］".into())
}

/// 途中の停止の試験でする、一回の読み取り。もう済んでいれば、何もしない
pub fn child(store: &Store, task: &str) {
    println!("result={}", stopped(store, task));
    println!("finished");
}

/// 発端の3つのTurnと、それで書いたもの、書いたものを元にしたもの
fn talked() -> ([Obj; 3], [Obj; 2]) {
    let talk = Ulid::parse("01QAP30VM0NM418HTA2QJPQM4A").unwrap();
    let turns = [3, 4, 5].map(|no| Obj::new(Kind::Turn, talk, Some(no)).unwrap());
    (turns, [1, 2].map(|own| obj(Kind::Entry, own)))
}

/// エージェントが、会話の中で書く
fn talks(store: &Store) {
    let agent = NewActor::Name(Name::new("書き手").unwrap(), ActorKind::Agent);
    let asked = request(Operation::ActorAdd, Some(owner()));
    let add = |now: &crate::Now| add(&mut fresh, &asked, &now.actors, &now.caller, &agent);
    applied(store.change(&asked, &json!({}), add));
    let (_, [own, next]) = talked();
    let writer = Claim::Name(Name::new("書き手").unwrap());
    for (by, item, basis) in [(writer, own, vec![]), (owner(), next, vec![own])] {
        let outcome = Outcome {
            changes: vec![Change::Create([(item, new(deny(&[]), &basis))].into())],
            ..Outcome::default()
        };
        let asked = request(Operation::Capture, Some(by));
        applied(store.change(&asked, &json!({}), |_| Ok::<_, Reason>(outcome)));
    }
    assert!(store.restart(Product::Acz, None, Some(at(3))).unwrap());
    let read = store.look_back(Product::Acz, at(0), None, (&[], &[]));
    assert!(read.unwrap());
}

/// 初めて尋ねた答え：送れない、ない、まだ答えない
fn heard(store: &Store) -> Followed {
    let (turns, _) = talked();
    let asked = store.asking(Product::Acz, &BTreeSet::new(), &[]).unwrap();
    let asked = asked.into_iter().map(|own| {
        let value = |status, value| Told {
            condition: Condition::only(status),
            value,
            words: None,
        };
        let told = match turns.iter().position(|turn| *turn == own.obj) {
            Some(0) => vec![value(Status::Ok, Some(deny(&["codex"])))],
            Some(1) => vec![value(Status::Missing, None)],
            _ => vec![],
        };
        Asked {
            told: own.all().into_iter().zip(told).collect(),
            own,
            sure: true,
        }
    });
    Followed {
        product: Product::Acz,
        from: at(3),
        to: at(9),
        began: Time(50),
        named: BTreeSet::new(),
        asked: asked.collect(),
        erased: Vec::new(),
        quoted: Default::default(),
        begun: Vec::new(),
    }
}

/// KBP-4。発端のTurnを初めて尋ねた答えも、値が分からないまま終わったものも、どこで止めても、同じに残る
#[test]
fn kbp_4_the_first_answer_about_an_origin_is_kept_whole() {
    stops("turn");
    let dir = TempDir::new("follow-origin");
    let store = patient(&made(&dir, "root"));
    talks(&store);
    let (turns, items) = talked();
    assert_eq!(
        items.map(|own| now(&store, own)),
        [Some(deny(&[])), Some(deny(&[]))]
    );
    let own = heard(&store);
    assert!(own.is_urgent() && follow(&store, &own));
    let denied = Some(deny(&["codex"]));
    assert_eq!(items.map(|own| now(&store, own)), [denied.clone(), denied]);
    let claude = Reader::Provider(Provider::new("claude").unwrap());
    // 値が分かったのは初めだけ。ないものは、もう尋ねない
    let known = turns.map(|own| store.remembers(own).unwrap());
    assert_eq!(known, [true, false, false]);
    let left = store.asking(Product::Acz, &BTreeSet::new(), &[]).unwrap();
    assert_eq!(
        left.iter().map(|own| own.obj).collect::<Vec<_>>(),
        [turns[2]]
    );
    assert!(store.awaits(Product::Acz, &claude, &[]).unwrap());
    // 今書いているTurnだけが残っているなら、待つものはない
    assert!(
        !store
            .awaits(Product::Acz, &Reader::AnyAi, &turns[2..])
            .unwrap()
    );
    assert!(!store.held(Product::Acz, &turns[2..]).unwrap().unwrap().due);
}

/// 値だけが変わるか、値のほかが変わる
fn stopped(store: &Store, task: &str) -> bool {
    if task == "turn" {
        return store
            .follow(id(OP), Time(50), &heard(store))
            .unwrap()
            .is_some();
    }
    let value = task == "value";
    let answer = if value {
        (deny(&["codex"]), 1)
    } else {
        (deny(&[]), 2)
    };
    let mut own = read(
        store,
        at(3),
        at(9),
        &[(doc(1), Some(answer)), (doc(2), None)],
    );
    if !value {
        own = erased(store, own, doc(1), false);
    }
    store.follow(id(OP), Time(50), &own).unwrap().is_some()
}

/// KBP-4。どこで止めても、値、印、消した抜粋、位置は、前のままか、全部ある。もう一度読めば、止めなかったときと同じになる
#[test]
fn kbp_4_following_stopped_midway_loses_no_value() {
    stops("value");
}

/// 同じことを、新しい版と消去で確かめる
#[test]
fn kbp_4_following_stopped_midway_loses_no_mark() {
    stops("mark");
}

fn stops(task: &str) {
    let dir = TempDir::new(&format!("follow-stop-{task}"));
    let base = made(&dir, "base");
    // 尋ね切れなかった記録も入れるのは、片方だけにする
    let both = match task {
        "turn" => 0,
        "value" => 1,
        _ => 2,
    };
    if task == "turn" {
        talks(&patient(&base));
    }
    for own in 1..=both {
        cites(&patient(&base), doc(own), at(3)).unwrap();
    }
    let copy = |name: &str| {
        let root = dir.join(name);
        copy_to(&base, &root);
        root
    };
    let before = dump(&patient(&base));
    let whole = patient(&copy("whole"));
    assert!(stopped(&whole, task));
    let first = dump(&whole);
    // 済んだ消去を記録に足すのは、次の操作
    assert!(!stopped(&whole, task));
    let whole = dump(&whole);
    let named = ["change:begun", "change:applied", "change:committed"];
    let next = AtomicU32::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let n = next.fetch_add(1, Ordering::Relaxed) as usize;
                    let part = || format!("change:part:{}", n - named.len() + 1);
                    let point = named.get(n).map_or_else(part, |own| own.to_string());
                    let root = copy(&point.replace(':', "-"));
                    let mut child = Process::start(&root, Some(&point), Some(("records", task)));
                    if !child.reaches(REACHED) {
                        assert!(n > 8, "{point}");
                        break;
                    }
                    child.kill();
                    let store = patient(&root);
                    let done = point == "change:committed";
                    assert!(
                        dump(&store) == *if done { &first } else { &before },
                        "{point}"
                    );
                    // 済んでいれば、位置が進んでいるので、同じ変化は当たらない
                    assert_eq!(stopped(&store, task), !done, "{point}");
                    assert!(!stopped(&store, task), "{point}");
                    assert!(dump(&store) == whole, "{point}");
                }
            });
        }
    });
}

/// 二つの `kbp` が同時に読んでも、先に保存された方が残り、古い答えで値が緩まない。尋ねる前の位置から進んでいれば、初めて使う記録も断る
#[test]
fn kbp_10_an_old_answer_never_loosens_what_another_has_read() {
    let dir = TempDir::new("follow-race");
    let store = patient(&made(&dir, "root"));
    let known = cites(&store, doc(1), at(3)).unwrap();
    let old = read(&store, at(3), at(4), &[(doc(1), Some((deny(&[]), 1)))]);
    let same = read(&store, at(3), at(3), &[(doc(1), Some((deny(&[]), 1)))]);
    let new = read(
        &store,
        at(3),
        at(5),
        &[(doc(1), Some((deny(&["codex"]), 1)))],
    );
    assert!(new.is_urgent() && !old.is_urgent());
    assert!(follow(&store, &new));
    let after = dump(&store);
    // 位置が違うものも、位置が同じで、値を読んだ回数だけが違うものも、入らない
    for own in [&old, &same, &new] {
        assert!(!follow(&store, own));
    }
    let late = Followed {
        from: at(5),
        to: at(5),
        ..same
    };
    assert!(!follow(&store, &late));
    let error = cites(&store, doc(2), at(3)).unwrap_err();
    assert_eq!(error, ChangeError::Again);
    assert!(dump(&store) == after);
    assert_eq!(now(&store, known), Some(deny(&["codex"])));
    cites(&store, doc(2), at(5)).unwrap();
    // 尋ね切れなかったものは、位置が進んでも残り、変化がなくても、次に尋ねる
    let left = read(&store, at(5), at(6), &[(doc(1), None), (doc(2), None)]);
    assert!(follow(&store, &left));
    let held = store.held(PRODUCT, &[]).unwrap().unwrap();
    assert_eq!((held.position, held.due), (Some(at(6)), true));
    let asked = store.asking(PRODUCT, &BTreeSet::new(), &[]).unwrap();
    assert_eq!(asked.len(), 2);
}

/// 尋ねている間に相手が戻っていないかを確かめられなければ、厳しくなった所だけを取り込み、まだ尋ね直していないものとして残す
#[test]
fn kbp_10_an_unconfirmed_answer_only_tightens() {
    let dir = TempDir::new("follow-unsure");
    let store = patient(&made(&dir, "root"));
    let known = cites(&store, doc(1), at(3)).unwrap();
    let first = read(&store, at(3), at(4), &[(doc(1), Some((deny(&["agy"]), 1)))]);
    assert!(follow(&store, &first));
    let answer = [(doc(1), Some((deny(&["codex"]), 2)))];
    let mut unsure = read(&store, at(4), at(5), &answer);
    unsure.asked[0].sure = false;
    assert!(follow(&store, &unsure));
    assert_eq!(now(&store, doc(1)), Some(deny(&["agy", "codex"])));
    assert_eq!(marks(&store, known), ["scope"]);
    assert!(store.held(PRODUCT, &[]).unwrap().unwrap().due);
    // 確かめられれば、緩んだ所も、新しい版も分かる
    assert!(follow(&store, &read(&store, at(5), at(5), &answer)));
    assert_eq!(now(&store, doc(1)), Some(deny(&["codex"])));
    assert_eq!(marks(&store, known), ["scope", "source_changed"]);
    assert!(!store.held(PRODUCT, &[]).unwrap().unwrap().due);
}

/// 控えから戻すと、位置は消え、次は始め直しになる。消した抜粋は戻らず、控えの後に変わったことには、読み直したときに印が付く
#[test]
fn kbp_34_erased_excerpts_stay_erased_after_a_restore() {
    let dir = TempDir::new("follow-restore");
    let store = patient(&made(&dir, "root"));
    let known = cites(&store, doc(1), at(3)).unwrap();
    let backup = back_up(&store, None);
    assert_eq!(excerpts(&store, known), [Some("写した文".into())]);
    let own = read(&store, at(3), at(4), &[(doc(1), Some((deny(&[]), 2)))]);
    let own = erased(&store, own, doc(1), false);
    assert!(follow(&store, &own));
    assert_eq!(excerpts(&store, known), [gone()]);
    assert_eq!(marks(&store, known), ["source_changed"]);
    again(&store, &backup);
    assert_eq!(excerpts(&store, known), [gone()]);
    assert_eq!(marks(&store, known), [""; 0]);
    let held = store.held(PRODUCT, &[]).unwrap().unwrap();
    assert_eq!((held.position, held.due), (None, true));

    // 間に別のものが始め直していれば、何もしない
    assert!(store.restart(PRODUCT, None, Some(at(4))).unwrap());
    let after = dump(&store);
    assert!(!store.restart(PRODUCT, None, Some(at(2))).unwrap());
    assert!(dump(&store) == after);
    assert!(follow(
        &store,
        &read(&store, at(4), at(4), &[(doc(1), Some((deny(&[]), 2)))])
    ));
    assert_eq!(marks(&store, known), ["source_changed"]);
}

/// 控えから戻った後に照らした結果は、値と一緒に保存する。照らせなかったものは、変わったと知らされるまで待ち、その間に値を読み切れなくても、
/// 抜粋のことも、値を尋ね直すことも忘れない。間に相手で緩めば、不可は残らない
#[test]
fn kbp_11_what_could_not_be_compared_waits_for_a_change() {
    let dir = TempDir::new("follow-waits");
    let store = patient(&made(&dir, "root"));
    let known = cites(&store, doc(1), at(3)).unwrap();
    assert!(store.restart(PRODUCT, Some(at(3)), Some(at(3))).unwrap());
    let sql = "SELECT restored || ' ' || due FROM scopes WHERE key GLOB 'wmh:*'";
    let due = || rows(&store, sql);
    let own = |named: &[Obj], answer: Option<(&[&str], u64)>, kept: Option<bool>| {
        let all: Vec<_> = named.iter().map(|own| (*own, None)).collect();
        let mut own = read(&store, at(3), at(3), &all);
        let asking: Vec<_> = own.asked.iter().map(|own| own.own.clone()).collect();
        let back = store.unsettled(&asking).unwrap().into_iter();
        own.quoted = back.map(|own| (own.text, kept)).collect();
        for own in &mut own.asked {
            let told = |used| answer.map(|(deny_to, newest)| (used, told(deny(deny_to), newest)));
            own.told = own.own.all().into_iter().filter_map(told).collect();
        }
        own
    };
    let (denied, open) = (Some((&["codex"][..], 1)), Some((&[][..], 1)));
    // 照らした後に増えた抜粋は、消さずに、次に照らす
    let early = own(&[], denied, Some(false));
    let late = cites(&store, doc(1), at(3)).unwrap();
    assert!(follow(&store, &early));
    let there = || [known, late].map(|own| excerpts(&store, own)[0].clone());
    assert_eq!(there(), [gone(), Some("写した文".into())]);
    assert_eq!(due(), ["0 3"]);
    for (named, answer, expected) in [
        (&[][..], denied, "0 2"),
        (&[], None, "0 2"),
        (&[doc(1)], None, "0 3"),
        (&[], None, "0 3"),
        (&[], open, "0 2"),
    ] {
        assert!(follow(&store, &own(named, answer, None)));
        assert_eq!(due(), [expected]);
    }
    assert_eq!(now(&store, doc(1)), Some(deny(&[])));
    // 照らすのを待つだけでも、変わったと知らされれば、そうとはみなさない
    let calm = |named: &[Obj]| {
        let named = named.iter().copied().collect();
        store.asking(PRODUCT, &named, &[]).unwrap()[0].only_waits()
    };
    assert_eq!((calm(&[]), calm(&[doc(1)])), (true, false));
    // 届かないときに、別の版を初めて使っても同じ
    let next = [Ref::parse(&format!("{}@2", doc(1))).unwrap()];
    let used = |now: &crate::Now| now.use_records(&next, &Records::default());
    adopt(&store, |now, _| used(now).map(|()| Vec::new())).unwrap();
    assert_eq!(due(), ["0 3"]);
    assert!(follow(&store, &own(&[], open, Some(false))));
    assert_eq!((due(), there()), (vec!["0 0".into()], [gone(), gone()]));
    assert_eq!(marks(&store, late), ["source_changed", "scope"]);
}

/// 相手が戻った後に初めから読んだことは、開き直しても残り、二度は取り込まない。読む前に尋ねた答えでは、済んだことにしない。もう開けないものは、
/// 使う値だけをすべて不可にし、相手から読んだ値は変えないので、相手に戻って可と読めても緩まない
#[test]
fn kbp_11_what_was_read_from_the_start_is_kept_until_it_is_applied() {
    let dir = TempDir::new("follow-back");
    let root = made(&dir, "root");
    let store = patient(&root);
    cites(&store, doc(1), at(3)).unwrap();
    assert!(store.restart(PRODUCT, Some(at(3)), Some(at(300))).unwrap());
    let lost = |store: &Store| {
        let mut own = read(store, at(300), at(300), &[(doc(1), Some((deny(&[]), 1)))]);
        for told in own.asked.iter_mut().flat_map(|own| &mut own.told) {
            told.1 = Told {
                condition: Condition::only(Status::Missing),
                value: None,
                words: None,
            };
        }
        own
    };
    let early = lost(&store);
    let look = |store: &Store| store.look_back(PRODUCT, at(0), Some(200), (&[doc(1)], &[]));
    assert_eq!((look(&store), look(&store)), (Ok(true), Ok(false)));
    assert!(!follow(&store, &early));
    drop(store);
    let store = patient(&root);
    let held = store.held(PRODUCT, &[]).unwrap().unwrap();
    assert_eq!((held.back, held.due), (Some(200), true));
    assert!(follow(&store, &lost(&store)));
    let nobody = |own: Option<Scope>| !own.unwrap().ai.readable_by(&Reader::Index);
    assert!(nobody(now(&store, doc(1))));
    for _ in 0..2 {
        let own = read(&store, at(300), at(300), &[(doc(1), Some((deny(&[]), 1)))]);
        assert!(follow(&store, &own) && nobody(now(&store, doc(1))));
    }
}

/// 値も印も変わらなければ、操作も変化も残さず、控えの後の記録も書かない
#[test]
fn what_stays_the_same_is_not_an_operation() {
    let dir = TempDir::new("follow-same");
    let store = patient(&made(&dir, "root"));
    cites(&store, doc(1), at(3)).unwrap();
    let operations = |store: &Store| {
        let of = |own: &&String| own.starts_with("operations") || own.starts_with("events");
        dump(store).iter().filter(of).cloned().collect::<Vec<_>>()
    };
    let (before, first) = (operations(&store), dump(&store));
    let own = read(&store, at(3), at(8), &[(doc(1), Some((deny(&[]), 1)))]);
    assert!(follow(&store, &own));
    assert_eq!(operations(&store), before);
    assert!(dump(&store) != first);
    assert_eq!(
        store.held(PRODUCT, &[]).unwrap().unwrap().position,
        Some(at(8))
    );
}

/// 消した抜粋は、次の変更で、控えとWALからも、バイトとして消える。索引は消さず、間も使える。DBを失って、消す前の控えから戻しても
/// 戻らず、消したことを一度だけ、読み直した操作の名で知らせる
#[test]
fn kbp_21_an_excerpt_erased_there_leaves_every_file_at_the_next_change() {
    let dir = TempDir::new("follow-erase");
    let root = made(&dir, "root");
    let store = patient(&root);
    let known = cites(&store, doc(1), at(3)).unwrap();
    let backup = back_up(&store, None);
    drop(store.index().unwrap().unwrap());
    let revs = "SELECT CAST(rev AS TEXT) FROM knowledge";
    let before: u64 = rows(&store, revs)[0].parse().unwrap();
    let own = read(&store, at(3), at(4), &[(doc(1), Some((deny(&[]), 1)))]);
    assert!(follow(&store, &erased(&store, own, doc(1), false)));
    assert_eq!(excerpts(&store, known), [gone()]);
    assert_eq!(rows(&store, revs), [(before + 1).to_string()]);
    assert!(
        !left_in(&root, "写した文").is_empty(),
        "道具が見つけられるか"
    );
    let indexed = || store.documents().unwrap().is_some();
    assert!(indexed());
    super::entry::put(&store, fresh(), "次の話").unwrap();
    assert_eq!(left_in(&root, "写した文"), Vec::<String>::new());
    assert!(indexed());

    let told = "SELECT name || ' ' || obj FROM events JOIN operations USING (op_id)
                WHERE kind = 'redacted' AND obj GLOB 'kbp:text/*'";
    let first = rows(&store, told);
    assert!(
        first.len() == 1 && first[0].starts_with("reread "),
        "{first:?}"
    );
    super::restore::ruin(&root, 1);
    again(&store, &backup);
    assert_eq!(excerpts(&store, known), [gone()]);
    assert_eq!(rows(&store, told), first);
}

/// 残っていた抜粋は消さず、印だけを付ける。照らした後に増えた抜粋があれば、何も変えずに、尋ね直す
#[test]
fn an_excerpt_that_stays_there_is_kept_and_a_new_one_is_asked_again() {
    let dir = TempDir::new("follow-stays");
    let store = patient(&made(&dir, "root"));
    let known = cites(&store, doc(1), at(3)).unwrap();
    let own = || read(&store, at(3), at(4), &[(doc(1), Some((deny(&[]), 1)))]);
    let early = erased(&store, own(), doc(1), true);
    let late = cites(&store, doc(1), at(3)).unwrap();
    let before = dump(&store);
    assert!(!follow(&store, &early));
    assert!(dump(&store) == before);
    assert!(follow(&store, &erased(&store, own(), doc(1), true)));
    for own in [known, late] {
        assert_eq!(excerpts(&store, own), [Some("写した文".into())]);
        assert_eq!(marks(&store, own), ["source_changed"]);
    }
}

/// KBP-4。値も印も変わらない読み取りの保存と、読み取りの始め直しは、確定の前に止まれば、何も変わらない
#[test]
fn kbp_4_a_reading_stopped_before_it_is_kept_changes_nothing() {
    let dir = TempDir::new("follow-light");
    let store = patient(&made(&dir, "root"));
    cites(&store, doc(1), at(3)).unwrap();
    let before = dump(&store);
    let own = read(&store, at(3), at(8), &[(doc(1), Some((deny(&[]), 1)))]);
    assert!(crash_at("light:applied", || {
        follow(&store, &own);
    }));
    assert!(dump(&store) == before);
    assert!(follow(&store, &own));
    let after = dump(&store);
    assert!(after != before);
    let restart = || store.restart(PRODUCT, Some(at(8)), Some(at(1))).unwrap();
    assert!(crash_at("light:applied", || {
        restart();
    }));
    assert!(dump(&store) == after);
    assert!(restart());
    assert!(dump(&store) != after);
}
