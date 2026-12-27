//! 控えから戻すときの判断（`docs/detail.md` の9章）。

use std::collections::BTreeMap;

use kbp_rules::ids::{Time, Ulid};
use kbp_rules::objects::{Kind, LARGEST, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::restore::*;
use kbp_rules::visibility::*;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::test_runner::RngSeed;

const NAMES: [&str; 3] = ["claude", "codex", "agy"];
const DAY: u64 = 86_400_000;
/// 2026年1月1日
const START: u64 = 1_767_225_600_000;

fn deny(names: &[&str]) -> Scope {
    let deny = |own: &&str| (Provider::new(own).unwrap(), Permit::Deny);
    Scope {
        ai: Ai::new(Permit::Allow, names.iter().map(deny)),
        external: External::Public,
    }
}

fn report() -> Obj {
    Obj::new(Kind::WmhReport, Ulid::from_bits(1), None).unwrap()
}

fn knowledge(version: u64) -> Obj {
    Obj::new(Kind::Knowledge, Ulid::from_bits(2), Some(version)).unwrap()
}

fn proposal() -> Obj {
    Obj::new(Kind::Proposal, Ulid::from_bits(3), Some(1)).unwrap()
}

fn contents(report_is: Scope, items: &[(Obj, Scope, Obj)], number: u64) -> Contents {
    let mut builder = LedgerBuilder::default();
    builder
        .insert_record(report(), report_is.clone(), &report_is)
        .unwrap();
    for (obj, value, source) in items {
        builder.insert_item(*obj, value.clone(), [*source]).unwrap();
    }
    Contents {
        ledger: builder.build(),
        texts: BTreeMap::new(),
        number,
        numbers: BTreeMap::new(),
    }
}

fn later(all: &[(Obj, Scope)]) -> Later {
    let mut own = Later::default();
    for one in all {
        own.add(&[one.clone()].into(), &BTreeMap::new(), &BTreeMap::new());
    }
    own
}

fn ours(own: &Plan) -> Vec<&Scope> {
    own.values.values().map(|own| &own.ours).collect()
}

/// 古い控えに戻し、その後で新しい控えに戻す。今のDBにない変更案へも、今のDBにある知識を通って伝わる
#[test]
fn kbp_34_an_old_backup_and_then_a_newer_one() {
    let open = || deny(&[]);
    let items = [
        (knowledge(1), open(), report()),
        (knowledge(2), open(), report()),
        (proposal(), open(), knowledge(1)),
    ];
    let mut given = Given {
        backup: contents(open(), &items, 2),
        current: Some(contents(
            deny(&["codex"]),
            &[(knowledge(1), deny(&["codex"]), report())],
            1001,
        )),
        later: Some(later(&[
            (knowledge(2), deny(&["claude"])),
            (report(), deny(&["codex"])),
        ])),
        redacted: BTreeMap::new(),
        partial: false,
        unseen: None,
        doubtful: false,
        unwritten: BTreeMap::new(),
        documents: BTreeMap::new(),
        limit: 2000,
        made: Time(START),
        now: Time(START + 3 * DAY),
    };
    let own = plan(&given).unwrap();
    let codex = deny(&["codex"]);
    let both = deny(&["claude", "codex"]);
    let expected = [&codex, &both, &codex, &codex];
    let mut found = own.values.iter().map(|(obj, own)| (*obj, &own.ours));
    let order = [knowledge(1), knowledge(2), proposal(), report()];
    assert!(found.by_ref().eq(order.into_iter().zip(expected)));
    assert_eq!(own.values[&report()].theirs, Some(codex.clone()));
    assert_eq!((own.floor, own.carried), (1001, true));
    // 今のDBになかったものだけが、戻すことで不可になる
    assert_eq!(
        own.alone,
        [(knowledge(2), both.clone()), (proposal(), codex.clone())].into()
    );
    assert_eq!((own.lost.len(), own.unknown.len()), (0, 0));

    // 今のDBが古い写しに替わっていれば、後の行を当ててから比べる。番号は、上限の次から始める
    let mut old = given.clone();
    let before = [(knowledge(1), open(), report())];
    old.current = Some(contents(deny(&["claude"]), &before, 2));
    old.unseen = Some(later(&[(report(), deny(&["codex"]))]));
    let own = plan(&old).unwrap();
    assert_eq!(own.values[&knowledge(1)].ours, codex);
    // その行は、新しい控えより前のものかもしれないので、もう一度書く。最後に読んだ値は分からない
    assert_eq!(own.alone[&knowledge(1)], codex);
    assert_eq!(own.values[&report()].theirs, Some(Scope::OPEN));
    assert_eq!((own.floor, own.carried), (2000, false));

    // 今のDBが読めなくても、値は同じ。相手から最後に読んだ値は分からないので、すべて可から始める
    given.current = None;
    let own = plan(&given).unwrap();
    assert_eq!(ours(&own), expected);
    assert_eq!(own.values[&report()].theirs, Some(Scope::OPEN));
    assert_eq!((own.floor, own.carried), (2000, false));

    // 記録も使えなければ、どれも補えない。番号は、2026年からの経過秒の10倍から始める
    given.later = None;
    let own = plan(&given).unwrap();
    assert_eq!((own.unknown.len(), own.floor), (4, 2_592_000));

    // 今のDBにすべてあれば、記録がなくても足りる
    given.current = Some(contents(deny(&["agy"]), &items, 7));
    let own = plan(&given).unwrap();
    assert_eq!((own.unknown.len(), own.floor, own.carried), (0, 7, true));
    assert_eq!(own.values[&report()].theirs, Some(deny(&["agy"])));

    // 補えないものが一つでもあれば、今のDBにある相手の記録も、すべて可から始める。引き継ぐと、
    // 次の読み直しが「変わっていない」と見え、控えから戻ってきたものへ伝わらない
    given.current = Some(contents(deny(&["agy"]), &items[..2], 7));
    given.limit = 0;
    let own = plan(&given).unwrap();
    assert_eq!(own.unknown, [proposal()]);
    let expected = Value {
        ours: deny(&["agy"]),
        theirs: Some(Scope::OPEN),
    };
    assert_eq!(own.values[&report()], expected);
}

/// 今のDBも記録もない場面
fn nothing_left(limit: u64, made: u64, now: u64) -> Given {
    let items = [(knowledge(1), deny(&[]), report())];
    Given {
        backup: contents(deny(&[]), &items, 2),
        current: None,
        later: None,
        redacted: BTreeMap::new(),
        partial: false,
        unseen: None,
        doubtful: false,
        unwritten: BTreeMap::new(),
        documents: BTreeMap::new(),
        limit,
        made: Time(made),
        now: Time(now),
    }
}

/// KBP-33。番号の始まりは、引き継いだ上限と、2026年からの経過秒の10倍の、大きい方。時計が控えか2026年より前なら
/// 決められない。今のDBか記録で確かめられれば、時計によらない
#[test]
fn kbp_33_the_start_comes_from_the_clock() {
    let start = |limit, passed| {
        let given = nothing_left(limit, START, START + passed);
        plan(&given).map(|own| own.floor)
    };
    for (limit, passed, expected) in [
        (1000, 0, 1000),
        (1000, 100_099, 1000),
        (1000, 100_100, 1001),
        (1000, DAY - 1, 863_999),
        (1000, DAY, 864_000),
        (1000, 400 * DAY, 345_600_000),
        (400_000_000, 400 * DAY, 400_000_000),
    ] {
        assert_eq!(start(limit, passed), Ok(expected), "{limit} {passed}");
    }
    // 32ビットには、2039年から入らない
    assert_eq!(start(1000, 14 * 365 * DAY), Ok(4_415_040_000));
    // 大きすぎれば、小さく折り返さずに断る
    assert_eq!(start(0, LARGEST * 100 + 99), Ok(LARGEST));
    assert_eq!(start(LARGEST, 0), Ok(LARGEST));
    for (limit, passed) in [(0, (LARGEST + 1) * 100), (LARGEST + 1, 0)] {
        assert_eq!(start(limit, passed), Err(Reason::NumbersRunOut));
    }
    for (made, now) in [(START - DAY, START - 1), (START + DAY, START + DAY - 1)] {
        let mut given = nothing_left(1000, made, now);
        assert_eq!(plan(&given), Err(Reason::ClockBehind));
        given.later = Some(Later::default());
        assert_eq!(plan(&given).unwrap().floor, 1000);
        given.later = None;
        given.current = Some(given.backup.clone());
        assert!(plan(&given).unwrap().carried);
    }
}

/// 控え：使ってよい番号の上限と、作った日時
type Copied = (u64, u64);

/// `floor` の次の番号を使い、その後の手元の控えを返す
fn use_one(floor: u64, limit: u64, now: u64, used: &mut Vec<u64>) -> Copied {
    used.push(floor + 1);
    (limit.max(floor + 1000), now)
}

/// KBP-33。日時の違う二つの写しと、手元の控えから、3回まで戻すすべての順で、同じ番号を二度使わない。手元の
/// 上限が残るときと、残らないときがある。続けて短い間に戻す場合も同じ
#[test]
fn kbp_33_no_order_of_restores_uses_a_number_twice() {
    let old = START + 100 * DAY;
    let copies: [Copied; 2] = [(1000, old), (1400, old + 9 * DAY)];
    // `choices` は、下の `choice` のうち、試すもの
    let run = |step: u64, choices: &[usize]| {
        let count = choices.len();
        for order in 0..count.pow(3) {
            let (mut used, mut now) = (vec![], old + 10 * DAY);
            let mut ours = use_one(700, 1400, now, &mut used);
            for at in 0..3 {
                now += step;
                // どれから戻すかと、手元の上限が残るか
                let choice = choices[order / count.pow(at) % count];
                let (limit, made) = *copies.get(choice / 2).unwrap_or(&ours);
                let left = if choice % 2 == 1 { ours.0 } else { 0 };
                let given = nothing_left(limit.max(left), made, now);
                let floor = plan(&given).unwrap().floor;
                ours = use_one(floor, limit.max(left), now, &mut used);
            }
            assert!(used.is_sorted_by(|a, b| a < b), "{order} {used:?}");
        }
    };
    // 手元の上限が残れば、戻すたびに1000進む。時刻の分がそれに追いつくのは、100秒の後
    for step in [101_000, 3 * DAY] {
        run(step, &[0, 1, 2, 3, 4, 5]);
    }
    // 写しのほかに何も残らなければ、もっと短くてよい
    run(1000, &[0, 2]);
}

/// KBP-34。今のDBが古く、その後の行が分からなければ、今のDBにあるものも確かめられない
#[test]
fn kbp_34_a_doubtful_database_confirms_nothing() {
    let mut given = nothing_left(1000, START, START);
    given.current = Some(given.backup.clone());
    given.unseen = Some(later(&[(report(), deny(&["codex"]))]));
    given.doubtful = true;
    let own = plan(&given).unwrap();
    assert_eq!(
        (own.unknown.len(), own.carried, own.floor),
        (2, false, 1000)
    );
    assert_eq!(own.values[&knowledge(1)].ours, deny(&["codex"]));
    // 控えの後の行がすべてあれば、足りる
    given.later = Some(Later::default());
    assert!(plan(&given).unwrap().unknown.is_empty());
}

/// 文章は、今のDBにあれば今の内容、なければ記録で消す。別々に消していれば、全体を消す
#[test]
fn kbp_34_erased_text_stays_erased() {
    let text = |erasures, body| Text {
        erasures,
        body: [body; 32],
    };
    let id = |at| Ulid::from_bits(at);
    let mut backup = contents(deny(&[]), &[], 0);
    let mut current = backup.clone();
    // 6は、控えのファイルを直した後で、今のDBが、消す前の写しに替わった
    backup.texts = [1, 2, 3, 4, 5, 6].map(|at| (id(at), text(1, 1))).into();
    current.texts = [
        (id(1), text(1, 1)),
        (id(2), text(2, 2)),
        (id(3), text(1, 3)),
        (id(6), text(0, 6)),
    ]
    .into();
    let mut later = Later::default();
    // 5は、控えの回数が足りているので、もう一度は消さない
    let gone = [(1, 2), (4, 2), (5, 1), (9, 1)].map(|(at, erasures)| {
        let of = Vec::new();
        (id(at), Gone { erasures, of })
    });
    later.add(&BTreeMap::new(), &BTreeMap::new(), &gone.into());
    let mut given = Given {
        backup,
        current: Some(current),
        redacted: later.redacted.clone(),
        later: Some(later),
        partial: false,
        unseen: None,
        doubtful: false,
        unwritten: BTreeMap::new(),
        documents: BTreeMap::new(),
        limit: 0,
        made: Time(START),
        now: Time(START),
    };
    let fixes = [
        (id(2), Fix::Current),
        (id(3), Fix::Erase),
        (id(4), Fix::Erase),
    ];
    assert_eq!(plan(&given).unwrap().texts, fixes.into());
    // 今のDBが古ければ、今と同じ内容でも、後の行で消す
    given.unseen = given.later.take();
    let behind = plan(&given).unwrap();
    assert_eq!(behind.texts.get(&id(1)), Some(&Fix::Erase));
    given.unseen = None;
    assert_eq!(plan(&given).unwrap().unknown_texts, [id(4), id(5)]);
}

fn config() -> ProptestConfig {
    let mut config = ProptestConfig::default();
    if matches!(config.rng_seed, RngSeed::Random) {
        config.rng_seed = RngSeed::Fixed(8);
    }
    config.failure_persistence = None;
    config
}

/// KBP-33。今のDBが読めれば、対象ごとに大きい方を引き継ぐ。今のDBで分からない対象だけが飛ぶ
#[test]
fn kbp_33_numbers_are_carried_for_each_object() {
    let numbers = |all: &[(&str, u64)]| -> BTreeMap<String, u64> {
        all.iter()
            .map(|(key, last)| ((*key).into(), *last))
            .collect()
    };
    let mut backup = contents(deny(&[]), &[], 9);
    backup.numbers = numbers(&[("a", 2), ("b", 9), ("c", 1)]);
    let mut current = contents(deny(&[]), &[], 20);
    // `b` は、間に別の控えから戻していれば、控えの方が大きいことがある
    current.numbers = numbers(&[("a", 5), ("b", 3), ("d", 7)]);
    let mut given = Given {
        backup,
        current: Some(current),
        later: Some(Later::default()),
        redacted: BTreeMap::new(),
        partial: false,
        unseen: None,
        doubtful: false,
        unwritten: BTreeMap::new(),
        documents: BTreeMap::new(),
        limit: 1000,
        made: Time(START),
        now: Time(START),
    };
    let run = |given: &Given| {
        let own = plan(given).unwrap();
        (own.numbers, own.carried)
    };
    let carried = numbers(&[("a", 5), ("b", 9), ("c", 20), ("d", 7)]);
    assert_eq!(run(&given), (carried, true));
    // 今のDBが古い写しなら、どの対象も飛ぶ。失われた対象の番号も残す
    given.unseen = Some(Later::default());
    let all = numbers(&[("a", 1000), ("b", 1000), ("c", 1000), ("d", 1000)]);
    assert_eq!(run(&given), (all, false));
    given.current = None;
    let all = numbers(&[("a", 1000), ("b", 1000), ("c", 1000)]);
    assert_eq!(run(&given), (all, false));
}

proptest! {
    #![proptest_config(config())]

    /// 記録した「伝えた分」を、控えの台帳へまとめて当てると、一つずつ厳しくしたときと同じになる。
    /// `alone` は先へ伝わらない
    #[test]
    fn replaying_equals_tightening_one_by_one(
        links in vec(vec(0..8usize, 0..3), 8),
        steps in vec((0..8usize, 1..8usize), 0..12),
    ) {
        let key = |at: usize| Obj::new(Kind::Entry, Ulid::from_bits(at as u128), None).unwrap();
        let mut builder = LedgerBuilder::default();
        for (at, sources) in links.iter().enumerate() {
            builder.insert_item(key(at), deny(&[]), sources.iter().map(|own| key(*own))).unwrap();
        }
        let start = builder.build();
        let (mut after, mut notes) = (start.clone(), Later::default());
        for (at, names) in &steps {
            let names: Vec<_> = (0..3).filter(|bit| names >> bit & 1 == 1).map(|bit| NAMES[bit]).collect();
            let update = after.apply([Event::Tighten(key(*at), deny(&names))]).unwrap();
            notes.add(&update.spread, &BTreeMap::new(), &BTreeMap::new());
            after = update.after;
        }
        let mut replayed = start.clone();
        replayed.replay(&notes.tightened, &BTreeMap::new());
        prop_assert_eq!(&replayed, &after);

        let mut alone = start.clone();
        alone.replay(&BTreeMap::new(), &notes.tightened);
        for obj in start.keys() {
            let own = notes.tightened.get(obj).cloned().unwrap_or(Scope::OPEN);
            prop_assert_eq!(alone.value(obj), Some(&own));
        }
    }
}
