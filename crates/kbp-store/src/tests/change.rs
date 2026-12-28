//! 一つの変更と、変化を読む所の試験。判断は `kbp-rules` のものを使う。

use std::cell::RefCell;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use kbp_rules::actors::{ActorKind, Answer, By, Claim, Found, Given, Name, Standing};
use kbp_rules::change::{
    Change, Channel, EventKind, Item, Operation, Outcome, Request, Source, State, Stricter,
};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::{Kind, LARGEST, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::refs::{Ref, Worded};
use kbp_rules::setup::{Checked, First, Link, NewActor, add, link};
use kbp_rules::visibility::{Ai, Permit, Provider, Reader};
use rusqlite::types::Value as Cell;
use serde_json::{Value, json};

use super::*;
use crate::change::{read_reply, reply_text};
use crate::value::{ai_text, read_ai};
use crate::{ChangeError, Done, GivenAi, Position, Reply};

/// WMHにいて、活動中
pub fn is(kind: ActorKind) -> Answer {
    Ok(Found {
        kind,
        active: true,
        admin: None,
        before: None,
    })
}

type Changed = Result<Done, ChangeError>;

pub const OWNER: &str = "架空の持ち主";
const AGENT_OP: &str = "01QAP8QZ007SQ6DTPW9R5A2B28";
/// 送り直す操作のID
pub const OP: &str = "01QAP8QZ00NT9TMWC8GWBJWW7E";
const OWNER_AT_WMH: &str = "01QAP30VM0M9AH7HZ0YVNAG2HK";
pub const AUTOMATION: &str = "01QAP386009DMAPE27ZVD7TV32";

/// ほかのプロセスとも重ならないID
pub fn fresh() -> Ulid {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let time = (now.as_millis() & 0xffff_ffff_ffff) << 80;
    let process = u128::from(std::process::id()) << 32;
    Ulid::from_bits(time | process | u128::from(COUNT.fetch_add(1, Ordering::Relaxed)))
}

pub fn id(text: &str) -> Ulid {
    Ulid::parse(text).unwrap()
}

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

pub fn owner() -> Claim {
    Claim::Name(name(OWNER))
}

fn at_wmh() -> Claim {
    Claim::Wmh(id(OWNER_AT_WMH))
}

pub fn source(text: &str) -> Source {
    let worded = |body| Worded { id: fresh(), body };
    Ref::parse(text).unwrap().map(worded)
}

pub fn request(operation: Operation, by: Option<Claim>) -> Request {
    Request {
        op: fresh(),
        op_given: true,
        operation,
        given: Given {
            actor_arg: by,
            ..Given::default()
        },
        checked: Err(Reason::KindUnknown),
        channel: Channel::Cli,
        source: Some(source("acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=3-5")),
        at: Time(1_797_000_000_000),
        source_failed: None,
        during: None,
        secret_checked: false,
        dry_run: false,
    }
}

pub fn init_with(store: &Store, generation: &str, op: Ulid) -> Changed {
    let request = Request {
        op,
        ..request(Operation::Init, None)
    };
    let (first, input) = (First::Name(name(OWNER)), json!({"admin_name": OWNER}));
    let made = CosmosFile::Created;
    store.init(id(generation), &mut fresh, &request, &input, &first, made)
}

/// 毎回、新しい操作として作る
pub fn init(store: &Store, generation: &str) -> Result<(), StoreError> {
    match init_with(store, generation, fresh()) {
        Ok(Done::Applied(_)) => Ok(()),
        Err(ChangeError::Store(error)) => Err(error),
        other => panic!("{other:?}"),
    }
}

fn add_name(store: &Store, request: &Request, own: &str, kind: ActorKind) -> Changed {
    let new = NewActor::Name(name(own), kind);
    store.change(request, &json!({"name": own}), |now| {
        add(&mut fresh, request, &now.actors, &now.caller, &new)
    })
}

fn add_by(store: &Store, by: Claim, own: &str) -> Changed {
    let request = request(Operation::ActorAdd, Some(by));
    add_name(store, &request, own, ActorKind::Agent)
}

/// DBがどんな形でも、変更を試みる
pub fn attempt(store: &Store) -> Result<(), StoreError> {
    match add_by(store, owner(), "架空の担当") {
        Err(ChangeError::Store(error)) => Err(error),
        other => panic!("{other:?}"),
    }
}

/// 持ち主の名前を、WMHのActorに結ぶ最初の `actor link`
pub fn first_link(store: &Store, op: Ulid, by: Claim) -> Changed {
    let request = Request {
        op,
        ..request(Operation::ActorLink, Some(by))
    };
    let checked = |own, kind| Checked {
        id: id(own),
        answer: is(kind),
    };
    let own = Link {
        name: name(OWNER),
        to: checked(OWNER_AT_WMH, ActorKind::Person),
        automation: Some(checked(AUTOMATION, ActorKind::Automation)),
    };
    let input = json!({"name": OWNER, "to": OWNER_AT_WMH, "automation": AUTOMATION});
    store.change(&request, &input, |now| {
        link(&request, &now.actors, &now.caller, &own)
    })
}

/// 何も変えない操作。頼みだけが残る
fn capture(store: &Store, request: &Request, input: &Value) -> Changed {
    store.change(request, input, |_| Ok::<_, Reason>(Outcome::default()))
}

pub fn applied(changed: Changed) -> Reply {
    match changed {
        Ok(Done::Applied(reply)) => reply,
        other => panic!("{other:?}"),
    }
}

fn refused(reason: Reason) -> Changed {
    Err(ChangeError::Refused(reason.into()))
}

/// すべての表の、すべての行。控えの後の記録は、変更より先に始めて
/// 確定し、どこまで書いたかも止めた所で変わるので、除く
pub fn dump(store: &Store) -> Vec<String> {
    let read = |conn: &rusqlite::Transaction| -> Result<_, StoreError> {
        let mut all = Vec::new();
        for table in [
            "meta",
            "operations",
            "texts",
            "actors",
            "events",
            "scopes",
            "basis",
            "scope_changes",
            "unwritten",
            "copies",
            "entries",
            "entry_results",
            "refs",
            "review_marks",
            "positions",
            "named_records",
            "record_versions",
        ] {
            let columns = match table {
                "meta" => "space, schema_version, generation, automation, number",
                _ => "*",
            };
            let mut rows = conn.prepare(&format!("SELECT {columns} FROM {table}"))?;
            let count = rows.column_count();
            let rows = rows.query_map([], |row| {
                let cells = (0..count).map(|at| row.get::<_, Cell>(at));
                cells.collect::<rusqlite::Result<Vec<_>>>()
            })?;
            all.extend(rows.map(|row| format!("{table} {:?}", row.unwrap())));
        }
        Ok(all)
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    store.read_until(deadline, read).unwrap()
}

/// 子のプロセスで行うこと。`link` は最初の結びつけ、ほかは、同じ操作の再送と違う操作を重ねる
pub fn child(store: &Store, task: &str) {
    if task == "link" {
        println!("result={:?}", first_link(store, id(OP), owner()));
        return;
    }
    for at in 0..8 {
        let shared = Request {
            op: id(OP),
            ..request(Operation::ActorAdd, Some(owner()))
        };
        let same = add_name(store, &shared, "共に足す担当", ActorKind::Agent);
        println!("same={}", matches!(same, Ok(Done::Applied(_))));
        assert!(same.is_ok(), "{same:?}");
        applied(add_by(store, owner(), &format!("担当{task}の{at}")));
    }
    println!("finished");
}

/// KBP-4。断られた変更と、途中まで書いてから当てられなくなった変更は、操作IDも残さない
#[test]
fn kbp_4_a_change_that_fails_leaves_nothing() {
    let dir = TempDir::new("fails");
    let store = patient(&made(&dir, "root"));
    let before = dump(&store);
    let request = request(Operation::ActorAdd, Some(owner()));
    let taken = add_name(&store, &request, OWNER, ActorKind::Agent);
    assert_eq!(taken, refused(Reason::AlreadyAdded));

    type Edit = fn(&mut Outcome);
    let edits: [(&str, Edit); 5] = [
        ("二度足す", |own| {
            own.changes.extend(own.changes.clone())
        }),
        ("文章がない", |own| drop(own.changes.remove(0))),
        ("いない担当を結ぶ", |own| {
            let (name, to) = (fresh(), fresh());
            own.changes.push(Change::Link { name, to });
        }),
        ("いない自動処理", |own| {
            own.changes.push(Change::Automation(fresh()));
        }),
        ("いない担当の変化", |own| {
            for change in &mut own.changes {
                if let Change::Event(event) = change {
                    event.obj = Obj::actor(fresh());
                }
            }
        }),
    ];
    for (what, edit) in edits {
        let new = NewActor::Name(name("担当"), ActorKind::Agent);
        let changed = store.change(&request, &json!({}), |now| {
            let made = add(&mut fresh, &request, &now.actors, &now.caller, &new);
            let mut own = made.map_err(|own| own.reason)?;
            edit(&mut own);
            Ok::<_, Reason>(own)
        });
        let internal = matches!(changed, Err(ChangeError::Store(StoreError::Internal(_))));
        assert!(internal, "{what}: {changed:?}");
        assert!(dump(&store) == before, "{what}");
    }
    applied(add_name(&store, &request, "担当", ActorKind::Agent));
}

/// KBP-40。一つの結果に同じ名前が二つあっても、書く順番によらず、入るのは一つもない
#[test]
fn kbp_40_one_outcome_cannot_hold_the_same_name_twice() {
    let dir = TempDir::new("same-name");
    let store = patient(&made(&dir, "root"));
    let before = dump(&store);
    let put = |names: [&str; 2], swapped: [bool; 2]| {
        let own = request(Operation::ActorAdd, Some(owner()));
        store.change(&own, &json!({}), |now| {
            let mut both = Outcome::default();
            for (text, swapped) in names.into_iter().zip(swapped) {
                let new = NewActor::Name(name(text), ActorKind::Agent);
                let made = add(&mut fresh, &own, &now.actors, &now.caller, &new);
                let mut one = made.map_err(|own| own.reason)?;
                if swapped {
                    // 「文章→担当」を「担当→文章」にする
                    one.changes.swap(0, 1);
                }
                both.changes.extend(one.changes);
            }
            Ok::<_, Reason>(both)
        })
    };
    for first in [false, true] {
        for second in [false, true] {
            let changed = put(["担当", "担当"], [first, second]);
            let internal = matches!(changed, Err(ChangeError::Store(StoreError::Internal(_))));
            assert!(internal, "{first} {second}: {changed:?}");
            assert!(dump(&store) == before, "{first} {second}");
        }
    }
    applied(put(["担当", "別の担当"], [false, false]));
}

/// 初めて来た人が自分を足すと、1行だけ入り、再送にも同じ返事を返す
#[test]
fn a_newcomer_adding_itself_is_saved_once() {
    let dir = TempDir::new("newcomer");
    let store = patient(&made(&dir, "root"));
    applied(first_link(&store, id(OP), owner()));
    let me = fresh();
    let own = Request {
        checked: is(ActorKind::Person),
        ..request(Operation::ActorAdd, Some(Claim::Wmh(me)))
    };
    let new = NewActor::Wmh(Checked {
        id: me,
        answer: own.checked,
    });
    let add_self = || {
        store.change(&own, &json!({"id": me.to_string()}), |now| {
            add(&mut fresh, &own, &now.actors, &now.caller, &new)
        })
    };
    let before = store.position().unwrap().seq;
    let reply = applied(add_self());
    let item = Item {
        obj: Obj::actor(me),
        state: None,
        rev: None,
        made: true,
        ai: None,
        restored_from: None,
    };
    assert_eq!(reply.items, [item]);
    assert_eq!(add_self(), Ok(Done::Replayed(reply)));
    assert!(store.actors().unwrap().all.contains_key(&me));
    assert_eq!(store.position().unwrap().seq, before + 1);
}

/// KBP-4、KBP-5。最初の `actor link` を、決めた所のすべてで強制終了する。確定の前なら前のまま、
/// 後なら全部ある。どちらも、同じ名前で送り直せる。直後なら、最初の返事が返る
#[test]
fn kbp_4_a_change_stopped_midway_leaves_all_or_nothing() {
    let dir = TempDir::new("change-stop");
    let named = POINTS.iter().filter(|point| point.starts_with("change:"));
    // 書く行は、操作、担当2つと変化2つ、自動処理の印、結びつけとその変化の、8つ
    let parts = (1..=8).map(|at| format!("change:part:{at}"));
    let points: Vec<String> = named.map(|point| point.to_string()).chain(parts).collect();
    std::thread::scope(|scope| {
        for point in points {
            let root = made(&dir, &point.replace(':', "-"));
            scope.spawn(move || stop_and_resend(&root, &point));
        }
    });
}

fn stop_and_resend(root: &Path, point: &str) {
    let store = patient(root);
    let before = dump(&store);
    let mut child = Process::start(root, Some(point), Some(("link", "")));
    child.wait_for(REACHED);
    child.kill();
    let left = dump(&store);
    let done = point == "change:committed";
    assert_eq!(left == before, !done, "{point}");
    match first_link(&store, id(OP), owner()) {
        Ok(Done::Replayed(reply)) if done => {
            assert_eq!(reply.items.len(), 2);
            assert!(dump(&store) == left);
        }
        Ok(Done::Applied(_)) if !done => {}
        other => panic!("{point}: {other:?}"),
    }
    let (actors, last) = (store.actors().unwrap(), store.position().unwrap().seq);
    assert_eq!((actors.all.len(), last), (3, 4), "{point}");
    let own = actors.named(&name(OWNER)).unwrap().by();
    assert!(actors.same_person(own, By::Wmh(id(OWNER_AT_WMH))));
    let conn = Connection::open(db(root)).unwrap();
    let check = |pragma| conn.pragma_query_value(None, pragma, |r| r.get::<_, String>(0));
    assert_eq!(check("integrity_check").unwrap(), "ok", "{point}");
}

/// KBP-5。同じ操作には最初の返事を返し、内容、操作、名乗り、読む相手が違えば断る
#[test]
fn kbp_5_a_resend_gets_the_first_reply() {
    let dir = TempDir::new("resend");
    let root = dir.join("root");
    let store = patient(&root);
    // `init` の照合では、もういる最初の人も「いない」とする
    let op = fresh();
    let first = applied(init_with(&store, GENERATION, op));
    assert_eq!(first.settings, Some(CosmosFile::Created));
    let again = init_with(&store, OTHER_GENERATION, op);
    assert_eq!(again, Ok(Done::Replayed(first)));
    assert_eq!(init(&store, GENERATION), Err(StoreError::AlreadyExists));

    applied(add_by(&store, owner(), "担当"));
    let base = request(Operation::Capture, Some(Claim::Name(name("担当"))));
    let input = json!({"a": {"b": 1, "c": [1, 2]}, "d": null});
    let reply = applied(capture(&store, &base, &input));
    let before = dump(&store);
    let edited = |edit: fn(&mut Request)| {
        let mut own = base.clone();
        edit(&mut own);
        own
    };
    // 環境変数で渡し直しても、発端、経路、時刻が変わっても、同じ操作とみなす
    let same = edited(|own| {
        own.given.actor_env = own.given.actor_arg.take();
        (own.source, own.channel, own.at) = (None, Channel::Screen, Time(9));
    });
    let moved = json!({"d": null, "a": {"c": [1, 2], "b": 1}});
    let changed = json!({"a": {"b": 1, "c": [2, 1]}, "d": null});
    let others = [
        edited(|own| own.operation = Operation::ActorAdd),
        edited(|own| own.given.actor_arg = Some(owner())),
        edited(|own| own.given.actor_arg = Some(Claim::Thread(own.op))),
        edited(|own| own.given.reader_arg = Some(claude())),
    ];
    for erased in [false, true] {
        let never = |own: &Request, input: &Value| {
            store.change(own, input, |_| -> Result<_, Reason> {
                panic!("もう一度判断した")
            })
        };
        assert_eq!(never(&same, &moved), Ok(Done::Replayed(reply.clone())));
        for other in &others {
            assert_eq!(
                never(other, &input),
                refused(Reason::OpMismatch),
                "{erased}"
            );
        }
        // 消去で入力の照合値を消した後は、内容を問わない
        let expected = match erased {
            false => refused(Reason::OpMismatch),
            true => Ok(Done::Replayed(reply.clone())),
        };
        assert_eq!(never(&base, &changed), expected);
        if !erased {
            assert!(dump(&store) == before);
            let erase = "UPDATE operations SET input = NULL";
            raw(&root).execute(erase, []).unwrap();
        }
    }
}

fn claude() -> Reader {
    Reader::Provider(Provider::new("claude").unwrap())
}

/// 残した返事は、どの項目があっても、同じものに読み戻せる
#[test]
fn kbp_5_every_field_of_a_reply_is_read_back() {
    let mut kinds = Kind::ALL.into_iter().cycle();
    let items: Vec<Item> = State::ALL
        .into_iter()
        .map(Some)
        .chain([None; 6])
        .enumerate()
        .map(|(at, state)| {
            let (kind, part) = (kinds.next().unwrap(), at as u64 + 1);
            let version = Obj::new(kind, fresh(), Some(part));
            Item {
                obj: version.or_else(|| Obj::new(kind, fresh(), None)).unwrap(),
                state,
                rev: (at % 2 == 0).then_some(LARGEST),
                made: at % 3 == 0,
                ai: (at % 2 == 1).then(|| Ai::new(Permit::Deny, [(codex(), Permit::Allow)])),
                restored_from: Some(Obj::new(Kind::Knowledge, fresh(), Some(3)).unwrap()),
            }
        })
        .collect();
    for settings in [None, Some(CosmosFile::Created), Some(CosmosFile::Same)] {
        let items = items.clone();
        let denied = super::scopes::deny(&["codex"]);
        let stricter = [None, Some(3)].map(|basis| Stricter {
            basis,
            made: basis.is_none().then_some(items[0].obj),
            denied: denied.clone(),
        });
        let reply = Reply {
            items,
            stricter: stricter.into(),
            settings,
            ..Reply::default()
        };
        assert_eq!(read_reply(&reply_text(&reply)), Some(reply));
    }
}

fn codex() -> Provider {
    Provider::new("codex").unwrap()
}

/// 公開範囲の値は、読み方が部品で分かれる書き方を断り、決まった並びでだけ残す
#[test]
fn a_value_is_read_strictly_and_written_one_way() {
    let read = |text: &str| serde_json::from_str::<GivenAi>(text).ok();
    let own = |all, except: &[Permit]| {
        let except = except.iter().map(|own| (codex(), *own));
        Some(GivenAi(Ai::new(all, except)))
    };
    use Permit::{Allow, Deny};
    for (text, expected) in [
        (r#"{"all":"allow"}"#, own(Allow, &[])),
        (r#"{"except":{},"all":"deny"}"#, own(Deny, &[])),
        (
            r#"{"all":"allow","except":{"codex":"deny"}}"#,
            own(Allow, &[Deny]),
        ),
        (r#"{"all":"allow","all":"allow"}"#, None),
        (r#"{"all":"deny","\u0061ll":"allow"}"#, None),
        (
            r#"{"all":"allow","except":{"codex":"deny","codex":"allow"}}"#,
            None,
        ),
        (r#"{"all":"allow","except":{},"except":{}}"#, None),
        (r#"{"all":"allow","other":"deny"}"#, None),
        (r#"{"all":"allow","except":"deny"}"#, None),
        (r#"{"all":"allow","except":{"codex":{}}}"#, None),
        (r#"{"all":"allow","except":{"CODEX":"deny"}}"#, None),
        (r#"{"all":"allow","except":null}"#, None),
        (r#"{"all":"Allow"}"#, None),
        (r#"{"all":true}"#, None),
        (r#"{"all":{}}"#, None),
        (r#"{"except":{}}"#, None),
        (r#"{}"#, None),
        (r#""allow""#, None),
        (r#"{"all":"allow"} "x""#, None),
    ] {
        assert_eq!(read(text), expected, "{text}");
        if let Some(GivenAi(ai)) = expected {
            assert_eq!(read_ai(&ai_text(&ai)), Some(ai));
        }
    }
    let kept = r#"{"all":"allow","except":{"agy":"deny","codex":"deny"}}"#;
    assert_eq!(read_ai(kept).map(|ai| ai_text(&ai)).as_deref(), Some(kept));
    for other in [
        r#"{"all":"allow"}"#,
        r#"{"all":"allow","except":{"codex":"deny","agy":"deny"}}"#,
        r#"{"all":"allow","except":{"codex":"allow"}}"#,
        r#"{"all": "allow","except":{}}"#,
    ] {
        assert_eq!(read_ai(other), None, "{other}");
    }
}

/// 3製品に共通の試験データの、値の文字を読むもの（`parse`）のすべてに合う
#[test]
fn values_are_read_as_the_shared_cases_say() {
    let cases = include_str!("../../../../contracts/kbp-io/visibility-cases.json");
    let cases: Value = serde_json::from_str(cases).unwrap();
    let cases = cases["parse"].as_array().unwrap();
    assert_eq!(cases.len(), 17);
    for case in cases {
        let read = |own: &str| serde_json::from_str::<GivenAi>(own).ok();
        let found = read(case["text"].as_str().unwrap());
        assert_eq!(Some(found.is_some()), case["ok"].as_bool(), "{case}");
        // 期待する値は、断る例にはない。並びと書き方が違っても、同じ意味なら同じ値になる
        let expected = case.get("value").and_then(|own| read(&own.to_string()));
        assert_eq!(found, expected, "{case}");
    }
}

/// KBP-35。再送でも、食い違いと名乗りを先に確かめる。人が受けた返事を、エージェントは受け取れない
#[test]
fn kbp_35_the_caller_is_checked_before_a_resend_is_answered() {
    let dir = TempDir::new("caller-first");
    let store = patient(&made(&dir, "root"));
    let mut first = request(Operation::ActorAdd, Some(owner()));
    first.given.reader_arg = Some(Reader::Human);
    applied(add_name(&store, &first, "担当", ActorKind::Agent));
    let resend = |edit: fn(&mut Given)| {
        let mut own = first.clone();
        edit(&mut own.given);
        add_name(&store, &own, "担当", ActorKind::Agent)
    };
    assert!(matches!(resend(|_| ()), Ok(Done::Replayed(_))));
    let other = resend(|own| own.reader_env = Some(claude()));
    assert_eq!(other, refused(Reason::OtherReader));
    let other = resend(|own| own.actor_env = Some(Claim::Name(name("担当"))));
    assert_eq!(other, refused(Reason::OtherActor));
    let by_env = resend(|own| own.actor_env = own.actor_arg.clone());
    assert_eq!(by_env, refused(Reason::PersonByEnvironment));
    let nobody = resend(|own| own.actor_arg = None);
    assert_eq!(nobody, refused(Reason::MissingActor));
}

/// つないだ後、名前では、前の操作を送り直せるが、新しい操作はできない。WMHで種別を確かめた相手は
/// 覚え、確かめられなかった相手は、操作の記録にIDだけを残す
#[test]
fn a_connected_space_takes_wmh_actors_only() {
    let dir = TempDir::new("connected");
    let store = patient(&made(&dir, "root"));
    assert_eq!(
        add_by(&store, at_wmh(), "担当"),
        refused(Reason::NotConnected)
    );
    let reply = applied(first_link(&store, id(OP), owner()));
    let again = first_link(&store, id(OP), owner());
    assert_eq!(again, Ok(Done::Replayed(reply)));
    let as_actor = first_link(&store, id(OP), at_wmh());
    assert_eq!(as_actor, refused(Reason::OpMismatch));
    let new = add_by(&store, owner(), "担当");
    assert_eq!(new, refused(Reason::NameAfterConnect));

    let agent = fresh();
    let with = |checked| Request {
        checked,
        op: id(AGENT_OP),
        ..request(Operation::Capture, Some(Claim::Wmh(agent)))
    };
    let run = |checked| capture(&store, &with(checked), &json!({}));
    // 確かめられない間は断り、何も残さない。同じ操作IDで送り直せる
    let before = dump(&store);
    let unknown = Err(Reason::KindUnknown);
    assert_eq!(run(unknown), refused(Reason::KindUnknown));
    assert!(dump(&store) == before);
    let first = applied(run(is(ActorKind::Agent)));
    // 後で状態や、確かめられるかが変わっても、同じ操作には、最初の返事を返す
    let gone = Ok(Found {
        kind: ActorKind::Agent,
        active: false,
        admin: None,
        before: None,
    });
    for checked in [unknown, gone, Err(Reason::NotFound)] {
        assert_eq!(run(checked), Ok(Done::Replayed(first.clone())));
    }
}

/// 担当の状態を覚えるだけでは、操作も変化も番号も動かない。間にほかの操作が確かめていれば、活動中とは書かない
#[test]
fn seeing_an_actor_again_changes_nothing_else() {
    let dir = TempDir::new("seen");
    let store = patient(&made(&dir, "root"));
    applied(first_link(&store, id(OP), owner()));
    let me = id(OWNER_AT_WMH);
    let rest = || {
        let all = dump(&store).into_iter();
        all.filter(|row| !row.starts_with("actors "))
            .collect::<Vec<_>>()
    };
    let seen = || store.actors().unwrap().all[&me].seen.unwrap();
    let (before, first) = (rest(), seen().1);
    assert_eq!(seen().0, Standing::Active);
    let [two, three, four] = [1, 2, 3].map(|more| Time(first.0 + more));
    let (active, gone) = (Standing::Active, Standing::Retired);
    for (since, standing, at, expected) in [
        ((active, first), gone, two, (gone, two)),
        // 終えたと分かる前に尋ねた答え
        ((active, first), active, three, (gone, two)),
        ((gone, two), active, three, (active, three)),
        // 時計が戻っていても、覚える
        ((active, three), active, first, (active, first)),
        (
            (active, three),
            Standing::Missing,
            four,
            (Standing::Missing, four),
        ),
    ] {
        store.saw(me, since, standing, at).unwrap();
        assert_eq!(seen(), expected);
        assert!(rest() == before);
    }
    // 覚えていない担当と、名前だけの担当には、書かない
    let all = store.actors().unwrap();
    let name = all.named(&name(OWNER)).unwrap();
    for own in [name.id, fresh()] {
        store.saw(own, (active, first), gone, two).unwrap();
    }
    assert_eq!(store.actors().unwrap(), all);
}

/// 尋ねている間に、別の操作が、終えたかいないと確かめていれば、遅れて届いた「活動中」では変更できない。送り直しには
/// 最初の返事を返す
#[test]
fn a_late_answer_does_not_bring_an_actor_back() {
    let dir = TempDir::new("late");
    let store = patient(&made(&dir, "root"));
    applied(first_link(&store, id(OP), owner()));
    let me = id(OWNER_AT_WMH);
    let seen = || store.actors().unwrap().all[&me].seen;
    let capture_with = |op, before| {
        let found = Found {
            kind: ActorKind::Person,
            active: true,
            admin: None,
            before,
        };
        let own = Request {
            op,
            checked: Ok(found),
            ..request(Operation::Capture, Some(at_wmh()))
        };
        capture(&store, &own, &json!({}))
    };
    let sent = id(AGENT_OP);
    let first = applied(capture_with(sent, seen()));
    for (standing, reason) in [
        (Standing::Retired, Reason::ActorRetired),
        (Standing::Missing, Reason::NotFound),
    ] {
        let before = seen().unwrap();
        // 同じ時刻に確かめても、終えた方が残る
        store.saw(me, before, standing, before.1).unwrap();
        assert_eq!(capture_with(fresh(), Some(before)), refused(reason));
        // まだ覚えていない時に尋ねた答えも同じ
        assert_eq!(capture_with(fresh(), None), refused(reason));
        store.saw(me, before, Standing::Active, before.1).unwrap();
        assert_eq!(seen(), Some((standing, before.1)));
        assert_eq!(
            capture_with(sent, Some(before)),
            Ok(Done::Replayed(first.clone()))
        );
        // 終えたと覚えた後で尋ねれば、戻る
        let now = seen().unwrap();
        applied(capture_with(fresh(), Some(now)));
        store.saw(me, now, Standing::Active, now.1).unwrap();
        assert_eq!(seen(), Some((Standing::Active, now.1)));
    }
}

/// 控えの後に、活動を終えたと分かったことは、確かめた時刻が同じか前でも、戻した後も覚えている。失われる担当には
/// 数えない
#[test]
fn a_restore_keeps_what_was_last_seen_of_an_actor() {
    let dir = TempDir::new("seen-restore");
    let store = patient(&made(&dir, "root"));
    applied(first_link(&store, id(OP), owner()));
    let agent = fresh();
    let own = Request {
        checked: is(ActorKind::Agent),
        ..request(Operation::Capture, Some(Claim::Wmh(agent)))
    };
    applied(capture(&store, &own, &json!({})));
    let by = |operation| Request {
        checked: is(ActorKind::Person),
        ..request(operation, Some(at_wmh()))
    };
    let made = store.back_up(&by(Operation::BackupCreate), None).unwrap();
    let first = store.actors().unwrap().all[&agent].seen.unwrap().1;
    let which = crate::Which::Id(made.backup.id);
    for at in [first.0 + 1, first.0, first.0 - 1].map(Time) {
        let since = store.actors().unwrap().all[&agent].seen.unwrap();
        store.saw(agent, since, Standing::Retired, at).unwrap();
        let asked = by(Operation::BackupRestore);
        let shown = store.preview_restore(&asked, which).unwrap();
        assert_eq!(shown.lost_actors, []);
        store.restore(&asked, fresh(), which, false).unwrap();
        let seen = store.actors().unwrap().all[&agent].seen;
        assert_eq!(seen, Some((Standing::Retired, at)));
    }
}

/// KBP-2。足すだけの表は、SQLで直に触っても書き換わらない。書き換えられるのは、消去のときの
/// 本文と、入力の照合値だけ。KBP-11。文章は `texts` にだけある
#[test]
fn kbp_2_kept_rows_cannot_be_rewritten() {
    let dir = TempDir::new("kept");
    let root = made(&dir, "root");
    let store = patient(&root);
    applied(add_by(&store, owner(), "別の担当"));
    applied(first_link(&store, id(OP), owner()));
    // 自動処理の担当は、`actor automation` の操作だけが付け替えられる
    let conn = raw(&root);
    let swap = "INSERT INTO operations(op_id, name, who, input, reply, by_kind, by_id, at)
                SELECT ?1, 'actor automation', who, input, reply, by_kind, by_id, at
                FROM operations WHERE op_id = ?2";
    conn.execute(swap, [AGENT_OP, OP]).unwrap();
    let before = dump(&store);
    for row in &before {
        assert!(row.is_ascii() || row.starts_with("texts "), "{row}");
    }
    let mut wrong = vec![
        "UPDATE texts SET body = '別の本文'".to_owned(),
        "UPDATE texts SET body = '別の本文', erasures = erasures + 1".into(),
        "UPDATE texts SET body = '［消去］'".into(),
        "UPDATE texts SET erasures = erasures + 1".into(),
        "UPDATE operations SET input = who".into(),
        "UPDATE actors SET kind = 'agent'".into(),
        "UPDATE actors SET linked_to = NULL WHERE linked_to IS NOT NULL".into(),
        format!("UPDATE actors SET linked_to = '{OWNER_AT_WMH}' WHERE kind = 'agent'"),
        format!("UPDATE actors SET linked_to = '{AUTOMATION}' WHERE kind = 'agent'"),
        format!("UPDATE meta SET automation = '{OWNER_AT_WMH}'"),
        format!("UPDATE meta SET automation = '{AUTOMATION}'"),
        "UPDATE meta SET automation_op = (SELECT op_id FROM operations WHERE name = 'init')".into(),
        format!("UPDATE meta SET automation_op = '{AGENT_OP}', automation = '{OWNER_AT_WMH}'"),
        "UPDATE events SET kind = 'x'".into(),
    ];
    for table in ["operations", "texts", "actors", "events"] {
        wrong.push(format!("DELETE FROM {table}"));
        // 計算列は、一覧に入らない
        let columns = "SELECT group_concat(name) FROM pragma_table_info(?1)";
        let columns: String = conn.query_row(columns, [table], |r| r.get(0)).unwrap();
        wrong.push(format!(
            "INSERT OR REPLACE INTO {table}({columns}) SELECT {columns} FROM {table}"
        ));
    }
    for sql in &wrong {
        let refused = conn.execute(sql, []).unwrap_err();
        let by_trigger = Some(rusqlite::ffi::SQLITE_CONSTRAINT_TRIGGER);
        let code = refused.sqlite_extended_error_code();
        assert_eq!(code, by_trigger, "{sql}: {refused:?}");
    }
    assert!(dump(&store) == before);

    let swap = format!("UPDATE meta SET automation_op = '{AGENT_OP}', automation = automation");
    assert_eq!(conn.execute(&swap, []), Ok(1));
    let erase = "UPDATE texts SET body = '［消去］', erasures = erasures + 1";
    assert_eq!(conn.execute(erase, []), Ok(2));
    let actors = store.actors().unwrap();
    assert_eq!(actors.named(&name("［消去］")), None);
    // 消去した名前では、名乗れない
    let lost = add_by(&store, owner(), "担当");
    assert_eq!(lost, refused(Reason::NotFound));
}

/// KBP-5。複数のプロセスから、同じ操作の再送と違う操作を重ねても、反映は一度だけで、
/// 通し番号に抜けも重なりもない
#[test]
fn kbp_5_overlapping_processes_apply_each_operation_once() {
    let dir = TempDir::new("overlap");
    let root = made(&dir, "root");
    let start = |task| Process::start(&root, None, Some(("overlap", task)));
    let children: Vec<_> = ["1", "2", "3", "4"].map(start).into();
    let mut same = 0;
    for mut child in children {
        let output = BufReader::new(child.0.stdout.as_mut().unwrap());
        let lines: Vec<String> = output.lines().map(Result::unwrap).collect();
        same += lines.iter().filter(|l| l.contains("same=true")).count();
        assert!(lines.iter().any(|l| l.contains("finished")), "{lines:?}");
    }
    assert_eq!(same, 1);
    let all = everything(&patient(&root));
    let seqs: Vec<u64> = all.iter().map(|own| own.seq).collect();
    assert_eq!(seqs, (1..=2 + 4 * 8).collect::<Vec<_>>());
}

pub fn everything(store: &Store) -> Vec<crate::Recorded> {
    let start = Position {
        seq: 0,
        ..store.position().unwrap()
    };
    let all = store.changes(start, &EventKind::ALL, NonZeroU32::MAX);
    all.unwrap().items
}

/// 無作為の操作の列の途中で、変化を小分けに読んでも、全部を一度ずつ読める。保存した担当は、
/// 規則が決めたものと同じになる
#[test]
fn kbp_39_changes_read_in_pieces_are_complete() {
    let mut seed = 0x9e37_79b9_u32;
    let mut roll = move |sides: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % sides
    };
    let dir = TempDir::new("pieces");
    for round in 0..4 {
        let root = made(&dir, &round.to_string());
        let (store, _open) = (patient(&root), reader(&root));
        let mut at = Position {
            seq: 0,
            ..store.position().unwrap()
        };
        let (mut linked_at, mut read, mut only) = (at, Vec::new(), Vec::new());
        let mut expected = store.actors().unwrap();
        for step in 0..60 {
            let by = if roll(4) > 0 && expected.connected() {
                at_wmh()
            } else {
                owner()
            };
            let own = match roll(12) {
                0 => first_link(&store, fresh(), by),
                1..6 => {
                    let own = request(Operation::ActorAdd, Some(by));
                    let new = match expected.connected() {
                        true => NewActor::Wmh(Checked {
                            id: Ulid::from_bits(roll(40).into()),
                            answer: ActorKind::ALL
                                .get(roll(4) as usize)
                                .map_or(Err(Reason::KindUnknown), |own| is(*own)),
                        }),
                        false => NewActor::Name(name(&roll(40).to_string()), ActorKind::Agent),
                    };
                    store.change(&own, &json!(step), |now| {
                        add(&mut fresh, &own, &now.actors, &now.caller, &new)
                            .inspect(|made| expected.apply(&made.changes))
                    })
                }
                _ => {
                    let limit = NonZeroU32::new(1 + roll(3)).unwrap();
                    let some = store.changes(at, &EventKind::ALL, limit).unwrap();
                    let left = store.position().unwrap().seq - at.seq;
                    assert_eq!(some.items.len() as u64 + some.remaining, left);
                    (at, _) = (some.position, read.extend(some.items));
                    // 除いた種類しか残っていなければ、最後まで進む
                    let some = store.changes(linked_at, &[EventKind::ActorLinked], limit);
                    let some = some.unwrap();
                    assert_eq!(
                        (some.position, some.remaining),
                        (store.position().unwrap(), 0)
                    );
                    (linked_at, _) = (some.position, only.extend(some.items));
                    continue;
                }
            };
            if own.is_ok() && !expected.connected() && store.actors().unwrap().connected() {
                expected = store.actors().unwrap();
            }
            assert!(
                matches!(own, Ok(_) | Err(ChangeError::Refused(_))),
                "{own:?}"
            );
            assert_eq!(store.actors().unwrap(), expected);
        }
        let limit = NonZeroU32::MIN;
        while at != store.position().unwrap() {
            let some = store.changes(at, &EventKind::ALL, limit).unwrap();
            (at, _) = (some.position, read.extend(some.items));
        }
        let all = everything(&store);
        assert!(all.len() > 5);
        assert_eq!(read, all);
        only.extend(
            store
                .changes(linked_at, &[EventKind::ActorLinked], limit)
                .unwrap()
                .items,
        );
        assert!(
            only.iter().eq(all
                .iter()
                .filter(|own| own.event.kind == EventKind::ActorLinked))
        );
    }
}

/// 位置は `<世代>:<通し番号>`。世代が違うか、まだない番号なら、空ではなく `resync` を返す
#[test]
fn a_position_that_cannot_be_used_asks_for_a_resync() {
    let dir = TempDir::new("resync");
    let store = patient(&made(&dir, "root"));
    let now = store.position().unwrap();
    assert_eq!(now.to_string(), format!("{GENERATION}:1"));
    assert_eq!(Position::parse(&now.to_string()), Some(now));
    for wrong in [
        "",
        GENERATION,
        "x:1",
        &format!("{GENERATION}:"),
        &format!("{GENERATION}:+1"),
    ] {
        assert_eq!(Position::parse(wrong), None, "{wrong}");
    }
    let read = |at| store.changes(at, &EventKind::ALL, NonZeroU32::MIN);
    assert_eq!(read(now).unwrap().items, []);
    let generation = id(OTHER_GENERATION);
    for at in [2, u64::MAX].map(|seq| Position { seq, ..now }) {
        assert_eq!(read(at), refused(Reason::Resync).map(|_| unreachable!()));
    }
    let restored = read(Position { generation, ..now });
    assert_eq!(restored, refused(Reason::Resync).map(|_| unreachable!()));
}

/// DBを置いた後に確かめられなければ、`busy` ではなく、確定したか分からないと返す。送り直せば決まる
#[test]
fn init_that_cannot_be_checked_is_not_reported_as_busy() {
    let dir = TempDir::new("init-unsure");
    let root = dir.join("root");
    let holder = Rc::new(RefCell::new(None));
    let (held, path) = (holder.clone(), db(&root));
    interrupt("init:placed", move || {
        let conn = Connection::open(path).unwrap();
        let hold = "PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; UPDATE meta SET one = 1;";
        conn.execute_batch(hold).unwrap();
        *held.borrow_mut() = Some(conn);
    });
    let op = fresh();
    let unsure = init_with(
        &super::store(&root, Duration::from_millis(25)),
        GENERATION,
        op,
    );
    let unavailable = matches!(unsure, Err(ChangeError::Store(StoreError::Unavailable(_))));
    assert!(unavailable, "{unsure:?}");
    holder.take();
    let again = init_with(&patient(&root), GENERATION, op);
    assert!(matches!(again, Ok(Done::Replayed(_))), "{again:?}");
}
