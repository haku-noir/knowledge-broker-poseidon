//! 操作する人と読む相手の確かめと、担当を足す・結ぶ規則（`docs/detail.md` の11章）。

use kbp_rules::actors::{
    ActorKind, Actors, Answer, By, Caller, Claim, Found, Given, Name, Standing,
};
use kbp_rules::change::{Channel, Operation, Outcome, Request};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::{Kind, LARGEST, Obj};
use kbp_rules::reason::{Code, Reason};
use kbp_rules::restore::restorer;
use kbp_rules::setup::{Checked, First, Link, NewActor, add, init, link, replace};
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

/// WMHにいて、活動中
fn is(kind: ActorKind) -> Answer {
    Ok(Found {
        kind,
        active: true,
        admin: None,
        before: None,
    })
}

fn retired(kind: ActorKind) -> Answer {
    Ok(Found {
        kind,
        active: false,
        admin: None,
        before: None,
    })
}

/// 答えがない
const NONE: Answer = Err(Reason::KindUnknown);

fn checked(number: u128, kind: ActorKind) -> Checked {
    Checked {
        id: id(number),
        answer: is(kind),
    }
}

fn request(operation: Operation, given: Given) -> Request {
    Request {
        op: id(1),
        op_given: true,
        operation,
        given,
        checked: NONE,
        channel: Channel::Cli,
        source: None,
        at: Time(1),
        source_failed: None,
        during: None,
        secret_checked: false,
        dry_run: false,
    }
}

fn by(claim: &Claim) -> Given {
    Given {
        actor_arg: Some(claim.clone()),
        ..Given::default()
    }
}

/// 担当の一覧と、次に付けるID
#[derive(Clone)]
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
        after.begin(&caller, request).map_err(|own| own.reason)?;
        let outcome = decide(&after, &caller)?;
        after.apply(&outcome.changes);
        self.0 = after;
        Ok(outcome)
    }

    fn add(&mut self, given: Given, new: NewActor) -> Result<Outcome, Reason> {
        let (mut ids, request) = (self.ids(), request(Operation::ActorAdd, given));
        self.run(&request, |actors, caller| {
            add(&mut ids, &request, actors, caller, &new).map_err(|own| own.reason)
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
        let found = given.named().and_then(|own| world.0.caller(own, NONE));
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
    for (given, reason) in [
        (by(&named("係")), Reason::NeedsPerson),
        (by_env(&named("係")), Reason::NeedsPerson),
        (from_agent(by(&named("人"))), Reason::PersonFromAgent),
    ] {
        let to = checked(1, Person);
        let refused = world.link(given.clone(), "人", to, Some(checked(2, Automation)));
        assert_eq!(refused, Err(reason));
        assert_eq!(world.add(given, new.clone()), Err(reason));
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
        assert_eq!(refused, Err(expected.into()));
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
    let unsure = |own: Checked| Checked {
        answer: NONE,
        ..own
    };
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
    let new = |own| world.0.clone().caller(by(&wmh(own)).named().unwrap(), NONE);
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

/// 付け替え先は、WMHの答えだけで決める。覚えている担当でも、答えがなければ断る
#[test]
fn the_automation_is_replaced_only_by_what_wmh_says_now() {
    let mut world = World::new(&First::Wmh {
        admin: checked(1, Person),
        automation: checked(2, Automation),
    });
    let mut asked = request(Operation::ActorAutomation, by(&wmh(1)));
    asked.checked = is(Person).map(|own| Found {
        admin: Some(true),
        ..own
    });
    for (answer, expected) in [
        (is(Agent), Some(Reason::CannotReadWmh)),
        (retired(Automation), Some(Reason::CannotReadWmh)),
        (NONE, Some(Reason::KindUnknown)),
        (is(Automation), None),
    ] {
        let to = Checked { id: id(2), answer };
        let done = world.run(&asked, |all, caller| replace(&asked, all, caller, to));
        assert_eq!(done.err(), expected);
    }
}

/// WMHで確かめられない、覚えていない担当は、何も変更できない。権限がないのではなく、確かめられないことを理由に断る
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
    for (by_env, reader, expected) in [
        (false, "ai", Reason::KindUnknown),
        (false, "ai:claude", Reason::KindUnknown),
        (false, "human", Reason::KindUnknown),
        (false, "index", Reason::KindUnknown),
        (true, "ai:claude", Reason::KindUnknown),
        // 環境変数では、人だと分かっても渡せない
        (true, "human", Reason::ReaderNotAllowed),
        (true, "index", Reason::KindUnknown),
    ] {
        let given = given(by_env, reader);
        let captured = request(Operation::Capture, given.clone());
        let captured = world.run(&captured, |_, _| Ok(Outcome::default()));
        let added = world.add(given, new.clone());
        assert_eq!(captured, Err(expected), "{by_env} {reader}");
        assert_eq!(added, Err(expected), "{by_env} {reader}");
    }
    // 確かめられて、エージェントだと分かれば、権限がないと返す
    let mut agent = request(Operation::ActorAdd, given(false, "ai"));
    agent.checked = is(Agent);
    let refused = world.run(&agent, |actors, caller| {
        add(&mut || id(50), &agent, actors, caller, &new).map_err(|own| own.reason)
    });
    assert_eq!(refused, Err(Reason::NeedsPerson));
}

/// 約束3章。WMHの今の答えを、覚えている状態より先に使う。答えがなければ、覚えている状態で決める。名乗りを確かめる
/// 所までは通るので、送り直しには最初の返事を返せる
#[test]
fn a_change_follows_what_wmh_says_now_or_said_last() {
    let world = World::new(&First::Wmh {
        admin: checked(1, Person),
        automation: checked(2, Automation),
    });
    let missing = Err(Reason::NotFound);
    let old = Err(Reason::WmhOutdated);
    let (no, gone) = (Some(Reason::NotFound), Some(Reason::ActorRetired));
    // 覚えている状態、WMHの答え、断る理由
    for (last, now, expected) in [
        (Some(Standing::Active), is(Person), None),
        (Some(Standing::Active), retired(Person), gone),
        (Some(Standing::Active), missing, no),
        (Some(Standing::Active), NONE, None),
        (Some(Standing::Retired), is(Person), None),
        (Some(Standing::Retired), NONE, gone),
        (Some(Standing::Missing), is(Person), None),
        (Some(Standing::Missing), NONE, no),
        (None, is(Person), None),
        (None, retired(Person), gone),
        (None, missing, no),
        (None, NONE, Some(Reason::KindUnknown)),
        // 約束の版が合わない。覚えていれば、答えがないのと同じ
        (Some(Standing::Active), old, None),
        (Some(Standing::Retired), old, gone),
        (None, old, Some(Reason::WmhOutdated)),
    ] {
        let mut actors = world.0.clone();
        match last {
            Some(_) => actors.all.get_mut(&id(1)).unwrap().seen = last.map(|own| (own, Time(1))),
            None => drop(actors.all.remove(&id(1))),
        }
        let seen = last.map(|own| (own, Time(1)));
        let now = now.map(|own| Found {
            before: seen,
            ..own
        });
        let request = Request {
            checked: now,
            ..request(Operation::Capture, by(&wmh(1)))
        };
        let caller = actors.caller(request.given.named().unwrap(), now).unwrap();
        let done = actors.begin(&caller, &request).map_err(|own| own.reason);
        assert_eq!(done.err(), expected, "{last:?} {now:?}");
        // 人は、覚えている種別でも、環境変数では渡せない
        let by_env = Given {
            actor_env: Some(wmh(1)),
            ..Given::default()
        };
        if last.is_some() {
            let refused = actors.caller(by_env.named().unwrap(), now);
            assert_eq!(refused, Err(Reason::PersonByEnvironment));
        }
    }
    let codes = [Reason::ActorRetired, Reason::NotFound].map(Reason::code);
    assert_eq!(codes, [Code::NotPermitted, Code::NotFound]);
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
        checked: is(Person),
        ..request(operation, by(&wmh(number)))
    };
    let request = newcomer(7, Operation::ActorAdd);
    let mut add_self = || {
        world.run(&request, |actors, caller| {
            let own = NewActor::Wmh(checked(7, Person));
            add(&mut || id(50), &request, actors, caller, &own).map_err(|own| own.reason)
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
        (Reason::LoosenKnowledge, 7),
        (Reason::NothingToLoosen, 7),
        (Reason::ExternalTightened, 7),
        (Reason::RestoringStays, 7),
        (Reason::ExamplesFall, 14),
        (Reason::HiddenExamplesFall, 14),
        (Reason::EntryHandled, 3),
        (Reason::NotCurrent, 3),
        (Reason::Cycle, 16),
        (Reason::ProposalFinished, 3),
        (Reason::ProposalReturned, 3),
        (Reason::AlreadyReviewed, 31),
        (Reason::MarkHeld, 3),
        (Reason::SecretFound, 30),
        (Reason::NoAutomation, 42),
        (Reason::AlreadyAdded, 40),
        (Reason::AlreadyLinked, 40),
        (Reason::KindDiffers, 40),
        (Reason::CountNeeded, 21),
        (Reason::OwnNameHit, 21),
        (Reason::CannotReapply, 34),
        (Reason::MayBeRestored, 5),
        (Reason::BackupsLeft, 34),
        (Reason::AlreadyCollected, 41),
        (Reason::CollectionNameTaken, 41),
        (Reason::AlreadyFrozen, 41),
        (Reason::NotFrozen, 41),
        (Reason::OtherRepository, 41),
        (Reason::NoCommit, 41),
        (Reason::ManyRoots, 41),
        (Reason::ShallowClone, 41),
    ];
    assert_eq!(blocked, expected.map(|(own, rule)| (own, Some(rule))));
}

/// 控えから戻せるのは人だけ。今のDBが読めれば今の担当で確かめ、控えの中の、同じ名前の人として残す
#[test]
fn kbp_34_only_a_person_known_to_the_backup_restores() {
    let mut backup = World::alone();
    let mut current = backup.clone();
    current
        .add(by(&named("人")), NewActor::Name(name("後の人"), Person))
        .unwrap();
    current
        .add(by(&named("人")), NewActor::Name(name("係"), Agent))
        .unwrap();
    backup
        .add(by(&named("人")), NewActor::Name(name("係"), Agent))
        .unwrap();
    let run = |given: &Given, now: Option<&World>| {
        let request = request(Operation::BackupRestore, given.clone());
        let named = given.named()?;
        restorer(now.map(|own| &own.0), &backup.0, named, &request).map_err(|own| own.reason)
    };
    let person = Ok(By::Name(backup.by_name("人").id()));
    for now in [Some(&current), None] {
        assert_eq!(run(&by(&named("人")), now), person);
        assert_eq!(run(&by(&named("係")), now), Err(Reason::RestoreNeedsPerson));
        let mut agent = by(&named("人"));
        agent.reader_arg = Some(Reader::parse("ai:claude").unwrap());
        assert_eq!(run(&agent, now), Err(Reason::RestoreNeedsPerson));
    }
    let after = by(&named("後の人"));
    assert_eq!(
        run(&after, Some(&current)),
        Err(Reason::RestorerNotInBackup)
    );
    assert_eq!(run(&after, None), Err(Reason::NotFound));
    // 別に始めた領域の控えでも、同じ名前なら、控えの中のその人になる
    let mut other = backup.clone();
    let mine = other.0.all.pop_first().unwrap().1;
    let mine = kbp_rules::actors::Actor { id: id(7), ..mine };
    other.0.all.insert(id(7), mine);
    assert_eq!(run(&by(&named("人")), Some(&other)), person);
}

/// 名乗り、読む相手、種別、つなぎの、すべての組み合わせ。許す条件は、決まりの文から別に書く
#[test]
fn every_combination_matches_the_written_rules() {
    let names = ["人", "係", "自動", "いない"].map(named);
    // 初めの三つは覚えている人、エージェント、自動処理。四つ目は知らない
    let actors = [1, 3, 2, 4].map(wmh);
    let claims = names.into_iter().chain(actors);
    let claims = claims.chain([Claim::Thread(id(5))]).map(Some);
    let claims: Vec<_> = [None].into_iter().chain(claims).collect();
    let readers = ["human", "index", "ai", "ai:claude", "ai:codex"];
    let readers = readers.map(|own| Reader::parse(own).ok());
    let readers: Vec<_> = [None].into_iter().chain(readers).collect();
    let answers = [
        NONE,
        Err(Reason::NotFound),
        is(Person),
        is(Agent),
        is(Automation),
        retired(Person),
    ];

    let mut alone = World::alone();
    for (own, kind) in [("係", Agent), ("自動", Automation)] {
        let new = NewActor::Name(name(own), kind);
        alone.add(by(&named("人")), new).unwrap();
    }
    let mut connected = alone.clone();
    let automation = Some(checked(2, Automation));
    let me = by(&named("人"));
    connected
        .link(me, "人", checked(1, Person), automation)
        .unwrap();
    let agent = NewActor::Wmh(checked(3, Agent));
    connected.add(by(&wmh(1)), agent).unwrap();

    let (mut tried, mut allowed) = (0, 0);
    for (world, connected) in [(alone, false), (connected, true)] {
        for (actor_env, actor_arg) in pairs(&claims) {
            for (reader_env, reader_arg) in pairs(&readers) {
                let given = Given {
                    actor_env: actor_env.clone(),
                    actor_arg: actor_arg.clone(),
                    reader_env: reader_env.clone(),
                    reader_arg: reader_arg.clone(),
                };
                for checked in answers {
                    for operation in [Operation::ActorAdd, Operation::Capture] {
                        let expected = permitted(connected, &given, checked, operation);
                        let found = attempt(world.clone(), connected, &given, checked, operation);
                        let case = (connected, &given, checked, operation);
                        assert_eq!(found.as_ref().ok(), expected.as_ref(), "{case:?} {found:?}");
                        tried += 1;
                        allowed += usize::from(expected.is_some());
                    }
                }
            }
        }
    }
    assert_eq!(tried, 86_400);
    assert!(allowed > 1_000, "{allowed}");
}

fn pairs<T>(all: &[T]) -> impl Iterator<Item = (&T, &T)> {
    all.iter().flat_map(|a| all.iter().map(move |b| (a, b)))
}

/// 操作を行い、通れば、使った読む相手を返す
fn attempt(
    mut world: World,
    connected: bool,
    given: &Given,
    answer: Answer,
    operation: Operation,
) -> Result<Reader, Reason> {
    let request = Request {
        checked: answer,
        ..request(operation, given.clone())
    };
    let new = match connected {
        true => NewActor::Wmh(checked(99, Agent)),
        false => NewActor::Name(name("新しい係"), Agent),
    };
    let (mut ids, mut used) = (world.ids(), None);
    world.run(&request, |actors, caller| {
        used = Some(caller.named.reader.clone());
        match operation {
            Operation::ActorAdd => {
                add(&mut ids, &request, actors, caller, &new).map_err(|own| own.reason)
            }
            _ => Ok(Outcome::default()),
        }
    })?;
    Ok(used.unwrap())
}

/// 決まりの文だけから書いた条件。許すなら、使う読む相手を返す
fn permitted(
    connected: bool,
    given: &Given,
    checked: Answer,
    operation: Operation,
) -> Option<Reader> {
    // 環境変数で渡されたものは、引数で替えられない。読む相手を `ai` に狭めるのはよい
    let same_actor = match (&given.actor_env, &given.actor_arg) {
        (Some(env), Some(arg)) => env == arg,
        _ => true,
    };
    let same_reader = match (&given.reader_env, &given.reader_arg) {
        (Some(env), Some(arg)) => env == arg || *arg == Reader::AnyAi,
        _ => true,
    };
    let reader = given.reader_arg.as_ref().or(given.reader_env.as_ref());
    let reader = reader.cloned().unwrap_or(Reader::AnyAi);
    // つなぐ前は名前だけ、つないだ後はWMHのActorだけ。会話にできるのは投入だけ。
    // 種別は、覚えているもの、WMHで確かめたものの順。分からなければ `None`
    let who = given.actor_env.as_ref().or(given.actor_arg.as_ref())?;
    let (usable, kind) = match who {
        Claim::Name(own) => match own.as_str() {
            "人" => (!connected, Some(Person)),
            "係" => (!connected, Some(Agent)),
            "自動" => (!connected, Some(Automation)),
            _ => (false, None),
        },
        Claim::Wmh(own) if *own == id(1) => (connected, Some(Person)),
        Claim::Wmh(own) if *own == id(3) => (connected, Some(Agent)),
        Claim::Wmh(own) if *own == id(2) => (connected, Some(Automation)),
        Claim::Wmh(_) => (
            connected && checked.is_ok(),
            checked.ok().map(|own| own.kind),
        ),
        Claim::Thread(_) => (operation == Operation::Capture, Some(Agent)),
    };
    let (person, by_env) = (kind == Some(Person), given.actor_env.is_some());
    // `human` は人だけ、`index` は自動処理だけが使える
    let may_read = match reader {
        Reader::Human => person,
        Reader::Index => kind == Some(Automation),
        _ => true,
    };
    // WMHが、いないか、活動を終えたと答えた担当は、覚えていても、何も変更できない
    let refused = match checked {
        Ok(own) => !own.active,
        Err(own) => own == Reason::NotFound,
    };
    let usable = usable && !(matches!(who, Claim::Wmh(_)) && refused);
    // 担当を足せるのは、人が本人として行うときだけ
    let by_agent = !matches!(given.reader_env, None | Some(Reader::Human));
    let from_agent = by_env || matches!(reader, Reader::Provider(_));
    let may_act = operation == Operation::Capture || (person && !from_agent);
    // 環境変数の読む相手が人のほかなら、人を名乗る変更は、投入も、できない
    let named = !(person && (by_env || by_agent));
    let fits = same_actor && same_reader && usable && named && may_read && may_act;
    fits.then_some(reader)
}

/// WMHにつないで始めると、初めからWMHのActorだけを使う
#[test]
fn a_space_can_start_connected() {
    let start = |admin, automation| {
        let request = request(Operation::Init, Given::default());
        init(&mut || id(9), &request, &First::Wmh { admin, automation })
            .map(|(by, _)| by)
            .map_err(|own| own.reason)
    };
    let (person, reader) = (checked(1, Person), checked(2, Automation));
    assert_eq!(start(person, reader), Ok(By::Wmh(id(1))));
    assert_eq!(start(checked(1, Agent), reader), Err(Reason::WrongKind));
    assert_eq!(
        start(person, checked(1, Automation)),
        Err(Reason::WrongKind)
    );
    let unsure = Checked {
        answer: NONE,
        ..person
    };
    assert_eq!(start(unsure, reader), Err(Reason::KindUnknown));
    let gone = Checked {
        answer: retired(Person),
        ..person
    };
    assert_eq!(start(gone, reader), Err(Reason::ActorRetired));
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
            Kind::Knowledge | Kind::Proposal | Kind::Source => [false, true, false],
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
        // 2^53
        "kbp:knowledge/01QAP30VM0WSGZ9J9NX2JTGCT9@9007199254740992",
        "acz:thread/01QAP30VM0WSGZ9J9NX2JTGCT9#turn=2-3",
    ];
    for text in wrong {
        assert_eq!(Obj::parse(text), None, "{text}");
    }
    let last = Obj::parse("kbp:knowledge/01QAP30VM0WSGZ9J9NX2JTGCT9@9007199254740991");
    assert_eq!(last.unwrap().part(), Some(LARGEST));
}

/// 読むだけなら、操作する人の指定はなくてもよい。`human` と `index` は、使える人かを確かめる
#[test]
fn readers_are_checked_without_a_change() {
    let mut world = World::alone();
    world
        .add(by(&named("人")), NewActor::Name(name("係"), Agent))
        .unwrap();
    for (actor, reader, expected) in [
        ("", "ai", Ok(())),
        ("", "ai:claude", Ok(())),
        ("", "human", Err(Reason::MissingActor)),
        ("", "index", Err(Reason::MissingActor)),
        ("name:人", "human", Ok(())),
        ("name:係", "human", Err(Reason::ReaderNotAllowed)),
        ("name:人", "index", Err(Reason::ReaderNotAllowed)),
        ("name:いない", "ai", Err(Reason::NotFound)),
    ] {
        let given = Given {
            actor_arg: (!actor.is_empty()).then(|| Claim::parse(actor).unwrap()),
            reader_arg: Some(Reader::parse(reader).unwrap()),
            ..Given::default()
        };
        let got = world.0.reader(given.named().unwrap(), NONE);
        let expected = expected.map(|()| Reader::parse(reader).unwrap());
        assert_eq!(got, expected, "{actor} {reader}");
    }
}
