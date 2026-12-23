//! 操作する人と読む相手の確かめと、担当を足す・結ぶ規則（`docs/detail.md` の11章）。

use kbp_rules::actors::{ActorKind, Actors, By, Caller, Claim, Given, Name};
use kbp_rules::change::{Channel, Operation, Outcome, Request, Source};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::{Code, Reason};
use kbp_rules::setup::{Checked, First, Link, NewActor, add, init, link};
use kbp_rules::visibility::Reader;

use ActorKind::{Agent, Automation, Person};

fn id(number: u128) -> Ulid {
    Ulid::from_bits(number)
}

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

fn named(text: &str) -> Claim {
    Claim::Name(name(text))
}

fn wmh(number: u128) -> Claim {
    Claim::Wmh(id(number))
}

fn checked(number: u128, kind: ActorKind) -> Checked {
    Checked {
        id: id(number),
        kind: Some(kind),
    }
}

fn request(operation: Operation, given: Given) -> Request {
    Request {
        op: id(1),
        operation,
        given,
        checked: None,
        channel: Channel::Cli,
        source: None,
        at: Time(1),
    }
}

fn by(claim: &Claim) -> Given {
    Given {
        actor_arg: Some(claim.clone()),
        ..Given::default()
    }
}

/// 担当の一覧と、次に付けるID
struct World(Actors, u128);

impl World {
    fn new(first: &First) -> Self {
        let mut own = Self(Actors::default(), 1000);
        let request = request(Operation::Init, Given::default());
        let (_, outcome) = init(&mut own.ids(), &request, first).unwrap();
        own.0.apply(&outcome.changes);
        own
    }

    fn alone() -> Self {
        Self::new(&First::Name(name("人")))
    }

    fn ids(&mut self) -> impl FnMut() -> Ulid + use<> {
        self.1 += 100;
        let mut last = self.1;
        move || {
            last += 1;
            id(last)
        }
    }

    fn run(
        &mut self,
        request: &Request,
        decide: impl FnOnce(&Actors, &Caller) -> Result<Outcome, Reason>,
    ) -> Result<Outcome, Reason> {
        let mut after = self.0.clone();
        let caller = after.caller(request.given.named()?, request.checked)?;
        after.begin(&caller, request)?;
        let outcome = decide(&after, &caller)?;
        after.apply(&outcome.changes);
        self.0 = after;
        Ok(outcome)
    }

    fn add(&mut self, given: Given, new: NewActor) -> Result<Outcome, Reason> {
        let (mut ids, request) = (self.ids(), request(Operation::ActorAdd, given));
        self.run(&request, |actors, caller| {
            add(&mut ids, &request, actors, caller, &new)
        })
    }

    fn link(
        &mut self,
        given: Given,
        own: &str,
        to: Checked,
        automation: Option<Checked>,
    ) -> Result<Outcome, Reason> {
        let request = request(Operation::ActorLink, given);
        let own = Link {
            name: name(own),
            to,
            automation,
        };
        self.run(&request, |actors, caller| {
            link(&request, actors, caller, &own)
        })
    }

    fn by_name(&self, own: &str) -> By {
        self.0.named(&name(own)).unwrap().by()
    }
}

/// KBP-35。環境変数で渡されたものは、引数で替えられない。読む相手を `ai` に狭めるのはよい
#[test]
fn kbp_35_values_from_the_environment_cannot_be_replaced() {
    let mut world = World::alone();
    world
        .add(by(&named("人")), NewActor::Name(name("係"), Agent))
        .unwrap();
    let reader = |text: &str| (!text.is_empty()).then(|| Reader::parse(text).unwrap());
    let claim = |text: &str| (!text.is_empty()).then(|| Claim::parse(text).unwrap());
    for (actor_env, actor_arg, reader_env, reader_arg, expected) in [
        ("name:係", "", "ai:claude", "", Ok("ai:claude")),
        (
            "name:係",
            "name:係",
            "ai:claude",
            "ai:claude",
            Ok("ai:claude"),
        ),
        ("name:係", "", "ai:claude", "ai", Ok("ai")),
        ("", "name:係", "", "ai:codex", Ok("ai:codex")),
        ("", "name:人", "", "", Ok("ai")),
        ("", "name:人", "human", "", Ok("human")),
        ("name:係", "name:人", "", "", Err(Reason::OtherActor)),
        (
            "name:係",
            "acz:thread/01QAP30VM05MV6ECG6W7CTEXBS",
            "",
            "",
            Err(Reason::OtherActor),
        ),
        (
            "name:係",
            "",
            "ai:claude",
            "ai:codex",
            Err(Reason::OtherReader),
        ),
        (
            "name:係",
            "",
            "ai:claude",
            "human",
            Err(Reason::OtherReader),
        ),
        ("name:係", "", "ai", "ai:claude", Err(Reason::OtherReader)),
        ("name:人", "", "", "", Err(Reason::PersonByEnvironment)),
        ("", "", "ai", "", Err(Reason::MissingActor)),
        ("", "name:誰か", "", "", Err(Reason::NotFound)),
        // 送れないものを読めてしまう相手
        ("name:係", "", "", "human", Err(Reason::ReaderNotAllowed)),
        ("name:係", "", "", "index", Err(Reason::ReaderNotAllowed)),
        ("", "name:人", "", "index", Err(Reason::ReaderNotAllowed)),
    ] {
        let given = Given {
            actor_env: claim(actor_env),
            actor_arg: claim(actor_arg),
            reader_env: reader(reader_env),
            reader_arg: reader(reader_arg),
        };
        let found = given.named().and_then(|own| world.0.caller(own, None));
        let found = found.map(|own| own.named.reader);
        assert_eq!(found, expected.map(|own| reader(own).unwrap()), "{given:?}");
    }
    assert_eq!(
        (Reason::OtherActor.rule(), Reason::OtherReader.rule()),
        (Some(35), Some(35))
    );
    assert_eq!(Reason::MissingActor.missing(), Some("as"));
}

/// KBP-7。人だけが行う操作は、エージェントも、エージェントが動かしたと分かる呼び出しもできない
#[test]
fn kbp_7_only_a_person_sets_up_actors() {
    let mut world = World::alone();
    world
        .add(by(&named("人")), NewActor::Name(name("係"), Agent))
        .unwrap();
    let claude = Reader::parse("ai:claude").ok();
    let from_agent = |given: Given| Given {
        reader_env: claude.clone(),
        ..given
    };
    let by_env = |claim: &Claim| Given {
        actor_env: Some(claim.clone()),
        ..Given::default()
    };
    let new = NewActor::Name(name("次"), Agent);
    for given in [
        by(&named("係")),
        by_env(&named("係")),
        from_agent(by(&named("人"))),
    ] {
        let to = checked(1, Person);
        let refused = world.link(given.clone(), "人", to, Some(checked(2, Automation)));
        assert_eq!(refused, Err(Reason::NeedsPerson));
        assert_eq!(world.add(given, new.clone()), Err(Reason::NeedsPerson));
    }
    let thread = by(&Claim::Thread(id(7)));
    assert_eq!(
        world.add(thread.clone(), new),
        Err(Reason::ThreadOnlyCaptures)
    );
    let capture = request(Operation::Capture, thread);
    assert!(world.run(&capture, |_, _| Ok(Outcome::default())).is_ok());

    for (given, expected) in [
        (from_agent(Given::default()), Reason::NeedsPerson),
        (by_env(&wmh(1)), Reason::NeedsPerson),
        (by(&named("人")), Reason::InitTakesNoActor),
    ] {
        let first = First::Name(name("人"));
        let refused = init(&mut || id(9), &request(Operation::Init, given), &first);
        assert_eq!(refused, Err(expected));
    }
}

/// KBP-6 の前提。結んだ後は、名前の記録もWMHのActorの記録も、同じ人のものになる
#[test]
fn kbp_6_linked_names_are_the_same_person() {
    let mut world = World::alone();
    for own in ["下書き係", "別の係"] {
        world
            .add(by(&named("人")), NewActor::Name(name(own), Agent))
            .unwrap();
    }
    let (writer, other) = (world.by_name("下書き係"), world.by_name("別の係"));
    let actor = By::Wmh(id(3));
    assert!(!world.0.same_person(writer, actor));
    world
        .link(
            by(&named("人")),
            "人",
            checked(1, Person),
            Some(checked(2, Automation)),
        )
        .unwrap();
    world
        .link(by(&wmh(1)), "下書き係", checked(3, Agent), None)
        .unwrap();
    for (a, b, same) in [
        (writer, actor, true),
        (writer, writer, true),
        (other, actor, false),
        (other, writer, false),
        (world.by_name("人"), By::Wmh(id(1)), true),
        // 同じ番号でも、会話とActorは別
        (actor, By::Thread(id(3)), false),
    ] {
        assert_eq!(world.0.same_person(a, b), same, "{a:?} {b:?}");
        assert_eq!(world.0.same_person(b, a), same, "{b:?} {a:?}");
    }
}

/// つなぐ手順と、結べないもの
#[test]
fn linking_follows_the_order_and_refuses_what_does_not_fit() {
    let mut world = World::alone();
    world
        .add(by(&named("人")), NewActor::Name(name("係"), Agent))
        .unwrap();
    world
        .add(by(&named("人")), NewActor::Name(name("別の人"), Person))
        .unwrap();
    let (me, person, reader) = (by(&named("人")), checked(1, Person), checked(2, Automation));
    let unsure = |own: Checked| Checked { kind: None, ..own };
    for (own, to, automation, expected) in [
        ("別の人", person, Some(reader), Reason::FirstLinkNotSelf),
        (
            "係",
            checked(3, Agent),
            Some(reader),
            Reason::FirstLinkNotSelf,
        ),
        ("いない", person, Some(reader), Reason::NotFound),
        ("人", person, None, Reason::MissingAutomation),
        ("人", unsure(person), Some(reader), Reason::KindUnknown),
        ("人", person, Some(unsure(reader)), Reason::KindUnknown),
        ("人", checked(1, Agent), Some(reader), Reason::KindDiffers),
        ("人", person, Some(checked(2, Agent)), Reason::WrongKind),
        (
            "人",
            person,
            Some(checked(1, Automation)),
            Reason::WrongKind,
        ),
    ] {
        assert_eq!(
            world.link(me.clone(), own, to, automation),
            Err(expected),
            "{own}"
        );
    }
    let early = world.add(me.clone(), NewActor::Wmh(checked(3, Agent)));
    assert_eq!(early, Err(Reason::NotConnected));
    assert_eq!(
        world.link(by(&wmh(1)), "人", person, Some(reader)),
        Err(Reason::NotConnected)
    );
    let made = world.link(me.clone(), "人", person, Some(reader)).unwrap();
    assert_eq!(
        made.items.iter().map(|own| own.made).collect::<Vec<_>>(),
        [false, true]
    );

    let late = world.link(me.clone(), "係", checked(3, Agent), None);
    assert_eq!(late, Err(Reason::NameAfterConnect));
    let me = by(&wmh(1));
    for (own, to, automation, expected) in [
        ("人", checked(4, Person), None, Reason::AlreadyLinked),
        ("別の人", person, None, Reason::AlreadyLinked),
        ("係", checked(4, Person), None, Reason::KindDiffers),
        // 覚えている種別は、渡された種別では変わらない
        ("係", checked(2, Agent), None, Reason::KindDiffers),
        (
            "係",
            checked(3, Agent),
            Some(reader),
            Reason::AutomationAlreadySet,
        ),
    ] {
        assert_eq!(
            world.link(me.clone(), own, to, automation),
            Err(expected),
            "{own}"
        );
    }
    let new = |own| world.0.clone().caller(by(&wmh(own)).named().unwrap(), None);
    assert_eq!(new(9).unwrap().kind, Agent);
    for (new, expected) in [
        (NewActor::Name(name("次"), Agent), Reason::NameAfterConnect),
        (NewActor::Wmh(person), Reason::AlreadyAdded),
        (
            NewActor::Wmh(unsure(checked(5, Agent))),
            Reason::KindUnknown,
        ),
    ] {
        assert_eq!(world.add(me.clone(), new), Err(expected));
    }
    world.add(me, NewActor::Wmh(checked(5, Agent))).unwrap();
    assert_eq!(Reason::KindUnknown.code(), Code::Unavailable);
}

/// 種別をWMHで確かめられない相手は、エージェントに許す操作だけができる。種別が要るときは、
/// 権限がないのではなく、確かめられないことを理由に断る
#[test]
fn an_unchecked_actor_is_refused_for_the_real_reason() {
    let mut world = World::new(&First::Wmh {
        admin: checked(1, Person),
        automation: checked(2, Automation),
    });
    let given = |by_env: bool, reader: &str| {
        let (claim, reader) = (Some(wmh(9)), Reader::parse(reader).ok());
        let (actor_env, actor_arg) = if by_env { (claim, None) } else { (None, claim) };
        Given {
            actor_env,
            actor_arg,
            reader_env: reader,
            reader_arg: None,
        }
    };
    let new = NewActor::Wmh(checked(5, Agent));
    for (by_env, reader, capture, setup) in [
        (false, "ai", None, Reason::KindUnknown),
        (false, "ai:claude", None, Reason::NeedsPerson),
        (
            false,
            "human",
            Some(Reason::KindUnknown),
            Reason::KindUnknown,
        ),
        (
            false,
            "index",
            Some(Reason::KindUnknown),
            Reason::KindUnknown,
        ),
        (true, "ai", None, Reason::NeedsPerson),
        (true, "ai:claude", None, Reason::NeedsPerson),
        // 環境変数では、人だと分かっても渡せない
        (
            true,
            "human",
            Some(Reason::ReaderNotAllowed),
            Reason::ReaderNotAllowed,
        ),
        (
            true,
            "index",
            Some(Reason::KindUnknown),
            Reason::KindUnknown,
        ),
    ] {
        let given = given(by_env, reader);
        let captured = request(Operation::Capture, given.clone());
        let captured = world.run(&captured, |_, _| Ok(Outcome::default()));
        assert_eq!(captured.err(), capture, "{by_env} {reader}");
        assert_eq!(
            world.add(given, new.clone()),
            Err(setup),
            "{by_env} {reader}"
        );
    }
    // 確かめられて、エージェントだと分かれば、権限がないと返す
    let mut agent = request(Operation::ActorAdd, given(false, "ai"));
    agent.checked = Some(Agent);
    let refused = world.run(&agent, |actors, caller| {
        add(&mut || id(50), &agent, actors, caller, &new)
    });
    assert_eq!(refused, Err(Reason::NeedsPerson));
}

/// 初めて来た人が自分を足すか、自分に名前を結ぶと、その操作で新しく作ったことになる
#[test]
fn a_newcomer_can_add_or_link_itself() {
    let mut world = World::alone();
    let own = NewActor::Name(name("別の人"), Person);
    world.add(by(&named("人")), own).unwrap();
    let automation = Some(checked(2, Automation));
    let me = by(&named("人"));
    world
        .link(me, "人", checked(1, Person), automation)
        .unwrap();
    let made = |outcome: Outcome| -> Vec<_> {
        let items = outcome.items.iter();
        items.map(|own| (own.obj.id(), own.made)).collect()
    };
    let newcomer = |number, operation| Request {
        checked: Some(Person),
        ..request(operation, by(&wmh(number)))
    };
    let request = newcomer(7, Operation::ActorAdd);
    let mut add_self = || {
        world.run(&request, |actors, caller| {
            let own = NewActor::Wmh(checked(7, Person));
            add(&mut || id(50), &request, actors, caller, &own)
        })
    };
    assert_eq!(add_self().map(made), Ok(vec![(id(7), true)]));
    assert_eq!(add_self(), Err(Reason::AlreadyAdded));

    let request = newcomer(8, Operation::ActorLink);
    let own = Link {
        name: name("別の人"),
        to: checked(8, Person),
        automation: None,
    };
    let linked = world.run(&request, |actors, caller| {
        link(&request, actors, caller, &own)
    });
    let other = world.by_name("別の人").id();
    let expected = vec![(other, false), (id(8), true)];
    assert_eq!(linked.map(made), Ok(expected));
}

/// 状態の決まりに反して断るときは、その番号を示す（約束1章）
#[test]
fn kbp_40_every_blocked_reason_has_a_rule() {
    let blocked = Reason::ALL.iter().filter(|own| own.code() == Code::Blocked);
    let blocked: Vec<_> = blocked.map(|own| (*own, own.rule())).collect();
    let expected = [
        Reason::AlreadyAdded,
        Reason::AlreadyLinked,
        Reason::KindDiffers,
    ];
    assert_eq!(blocked, expected.map(|own| (own, Some(40))));
}

/// WMHにつないで始めると、初めからWMHのActorだけを使う
#[test]
fn a_space_can_start_connected() {
    let start = |admin, automation| {
        let request = request(Operation::Init, Given::default());
        init(&mut || id(9), &request, &First::Wmh { admin, automation }).map(|(by, _)| by)
    };
    let (person, reader) = (checked(1, Person), checked(2, Automation));
    assert_eq!(start(person, reader), Ok(By::Wmh(id(1))));
    assert_eq!(start(checked(1, Agent), reader), Err(Reason::WrongKind));
    assert_eq!(
        start(person, checked(1, Automation)),
        Err(Reason::WrongKind)
    );
    let unsure = Checked {
        kind: None,
        ..person
    };
    assert_eq!(start(unsure, reader), Err(Reason::KindUnknown));
    let world = World::new(&First::Wmh {
        admin: person,
        automation: reader,
    });
    assert!(world.0.connected() && world.0.all.len() == 2);
}

#[test]
fn only_the_decided_forms_are_read() {
    let ulid = "01QAP30VM0WSGZ9J9NX2JTGCT9";
    assert_eq!(Ulid::parse(ulid).unwrap().to_string(), ulid);
    let small = ulid.to_lowercase();
    // 128ビットに収まらないもの、使わない文字、後ろに続くもの
    for wrong in [
        "",
        &small,
        "8ZZZZZZZZZZZZZZZZZZZZZZZZZ",
        "01QAP30VM0WSGZ9J9NX2JTGCTU",
        "01QAP30VM0WSGZ9J9NX2JTGCT9\0",
    ] {
        assert_eq!(Ulid::parse(wrong), None, "{wrong:?}");
        assert_eq!(
            Claim::parse(&format!("wmh:actor/{wrong}")),
            Err(Reason::BadActor)
        );
    }
    assert_eq!(Claim::parse(ulid), Err(Reason::BadActor));

    let long = "あ".repeat(120);
    for good in ["人", "山 田", &long] {
        assert_eq!(Name::new(good).unwrap().as_str(), good);
    }
    for wrong in [
        "",
        " 人",
        "人\u{3000}",
        "人\n係",
        "人\u{7f}",
        "人\u{85}係",
        "人\u{2028}係",
        &format!("{long}あ"),
    ] {
        assert_eq!(Name::new(wrong), Err(Reason::BadActor), "{wrong:?}");
    }

    let thread = format!("acz:thread/{ulid}");
    for good in ["", "#turn=3", "#turn=3-5", "#turn=3-3"].map(|end| format!("{thread}{end}")) {
        assert_eq!(Source::parse(&good).unwrap().as_str(), good);
    }
    assert!(Source::parse(&format!("wmh:report/{ulid}")).is_ok());
    for wrong in [
        "#turn=",
        "#turn=0",
        "#turn=05",
        "#turn=+3",
        "#turn=5-3",
        "#turn=3-",
        "#turn=3#sec=x",
        "#sec=見出し",
        "@2",
    ] {
        assert_eq!(
            Source::parse(&format!("{thread}{wrong}")),
            Err(Reason::SourceNotYet),
            "{wrong}"
        );
    }
    for wrong in [
        "git:9f1c2d3@1111aaaa:docs/架空.md",
        "wmh:report/x",
        &format!("wmh:report/{ulid}#turn=3"),
        &format!("wmh:other/{ulid}"),
    ] {
        assert_eq!(Source::parse(wrong), Err(Reason::SourceNotYet), "{wrong}");
    }
}

/// 対象の書き方は一通りで、種類に合わない番号を付けたものは受けない
#[test]
fn an_object_has_one_spelling() {
    let ulid = "01QAP30VM0WSGZ9J9NX2JTGCT9";
    for kind in Kind::ALL {
        let [plain, version, turn] = ["", "@2", "#turn=2"].map(|end| {
            let text = format!("{}/{ulid}{end}", kind.name());
            let read = Obj::parse(&text);
            assert!(read.is_none_or(|own| own.to_string() == text), "{text}");
            read.is_some()
        });
        let expected = match kind {
            Kind::Knowledge | Kind::Proposal => [false, true, false],
            Kind::Turn => [false, false, true],
            _ => [true, false, false],
        };
        assert_eq!([plain, version, turn], expected, "{kind:?}");
    }
    let wrong = [
        "",
        "kbp:entry",
        "kbp:entry/x",
        "kbp:other/01QAP30VM0WSGZ9J9NX2JTGCT9",
        "kbp:entry/01QAP30VM0WSGZ9J9NX2JTGCT9/",
        "kbp:knowledge/01QAP30VM0WSGZ9J9NX2JTGCT9@0",
        "kbp:knowledge/01QAP30VM0WSGZ9J9NX2JTGCT9@02",
        "kbp:knowledge/01QAP30VM0WSGZ9J9NX2JTGCT9@+2",
        "kbp:knowledge/01QAP30VM0WSGZ9J9NX2JTGCT9@",
        "acz:thread/01QAP30VM0WSGZ9J9NX2JTGCT9#turn=2-3",
    ];
    for text in wrong {
        assert_eq!(Obj::parse(text), None, "{text}");
    }
}
