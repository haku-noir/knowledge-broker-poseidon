//! 公開範囲の計算の決まり（`docs/detail.md` の12章）。名前の始めの番号が、決まりの番号。
//!
//! 種は決めてあり、毎回同じ結果になる。別の値で長く流すときは、環境変数で変える。
//! 例: `PROPTEST_RNG_SEED=1 PROPTEST_CASES=100000 cargo test -p kbp-rules --test visibility`

use kbp_rules::visibility::*;
use proptest::collection::{btree_set, vec};
use proptest::prelude::*;
use proptest::test_runner::RngSeed;
use std::collections::{BTreeMap, BTreeSet};

/// 値に書くプロバイダ。今ある3つのほかに、後から書かれるものを一つ混ぜる
const NAMED: [&str; 4] = ["claude", "codex", "agy", "gpt-5"];
/// 値のどこにも書かれないプロバイダ
const NEWCOMER: &str = "newcomer";

fn config() -> ProptestConfig {
    let mut config = ProptestConfig::default();
    if matches!(config.rng_seed, RngSeed::Random) {
        config.rng_seed = RngSeed::Fixed(8);
    }
    config.failure_persistence = None;
    config
}

fn provider(name: &str) -> Provider {
    Provider::new(name).expect("名前")
}

fn permit(allow: bool) -> Permit {
    if allow { Permit::Allow } else { Permit::Deny }
}

/// `external` が `public` の値。`all` と、それと逆の値にするプロバイダから作る
fn public(all: bool, opposite: &[&str]) -> Scope {
    let except = opposite.iter().map(|name| (provider(name), permit(!all)));
    Scope {
        ai: Ai::new(permit(all), except),
        external: External::Public,
    }
}

/// 値を表にしたもの：`NAMED` の順に可か、一括の値、`external` が `limited` 以上か、`public` か。
/// 期待する値は、製品の計算を使わずに、入力の表から求める
type Table = [bool; 7];
const ALL: usize = 4;

fn any_table() -> impl Strategy<Value = Table> {
    (any::<[bool; 5]>(), 0..3usize)
        .prop_map(|(ok, x)| std::array::from_fn(|i| if i < 5 { ok[i] } else { x > i - 5 }))
}

/// 表から値を作る。一括と同じ値も、`except` に書く
fn write(table: Table) -> Scope {
    let except = NAMED.iter().zip(table);
    let except = except.map(|(name, ok)| (provider(name), permit(ok)));
    Scope {
        ai: Ai::new(permit(table[ALL]), except),
        external: match (table[5], table[6]) {
            (false, _) => External::None,
            (true, false) => External::Limited,
            (true, true) => External::Public,
        },
    }
}

/// 製品の値を、読む相手ごとに確かめて表にする
fn read(scope: &Scope) -> Table {
    let ok = |name| {
        let reader = Reader::Provider(provider(name));
        scope.ai.readable_by(&reader)
    };
    assert_eq!(scope.ai.all(), permit(ok(NEWCOMER)));
    let [a, b, c, d] = NAMED.map(ok);
    let external = [External::Limited, External::Public].map(|x| scope.external >= x);
    [a, b, c, d, ok(NEWCOMER), external[0], external[1]]
}

fn external(own: Table) -> usize {
    usize::from(own[5]) + usize::from(own[6])
}

fn and(a: Table, b: Table) -> Table {
    std::array::from_fn(|i| a[i] && b[i])
}

/// `limited` にもできないものは、`public` にもできない
fn in_order(mut table: Table) -> Table {
    table[6] &= table[5];
    table
}

/// `before` から `after` で新しく不可になった所
fn denied(before: Table, after: Table) -> Table {
    std::array::from_fn(|i| before[i] && !after[i])
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Reread(usize, Table),
    Resync(usize, Table),
    Tighten(usize, Table),
}

fn any_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => (0..2usize, any_table()).prop_map(|(k, v)| Op::Reread(k, v)),
        1 => (0..2usize, any_table()).prop_map(|(k, v)| Op::Resync(k, v)),
        1 => (2..8usize, any_table()).prop_map(|(k, v)| Op::Tighten(k, v)),
    ]
}

fn event(op: &Op) -> Event<usize> {
    match *op {
        Op::Reread(key, now) => Event::Reread(key, write(now)),
        Op::Resync(key, now) => Event::Resync(key, write(now)),
        Op::Tighten(key, to) => Event::Tighten(key, write(to)),
    }
}

#[derive(Clone, Debug)]
enum Step {
    Automatic(Vec<Op>),
    /// 人が、KBPの中のものを緩める
    Loosen(usize, Table),
    /// 保存したものから、台帳を作り直す
    Reopen,
}

fn any_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        4 => vec(any_op(), 0..4).prop_map(Step::Automatic),
        2 => (2..8usize, any_table()).prop_map(|(k, v)| Step::Loosen(k, v)),
        1 => Just(Step::Reopen),
    ]
}

/// 答え合わせ用の台帳。0と1は相手の記録（相手の値、使う値）、2から7はKBPの中のもの（値、元）。
/// KBPの中の値はつながりと無関係に選ぶので、人が緩めたもの、間が先に不可のものを含む。
/// 元も自由に選ぶので、合流、枝分かれ、循環、自分自身を含む
#[derive(Clone, Debug, PartialEq)]
struct World {
    records: BTreeMap<usize, (Table, Table)>,
    items: BTreeMap<usize, (Table, BTreeSet<usize>)>,
}

fn any_world() -> impl Strategy<Value = World> {
    let record = (any_table(), any_table()).prop_map(|(theirs, x)| (theirs, and(theirs, x)));
    let item = (any_table(), btree_set(0..8usize, 0..3));
    (vec(record, 2), vec(item, 6)).prop_map(|(records, items)| World {
        records: (0..).zip(records).collect(),
        items: (2..).zip(items).collect(),
    })
}

impl World {
    fn ledger(&self) -> Ledger<usize> {
        let mut builder = LedgerBuilder::default();
        for (key, (theirs, ours)) in &self.records {
            let added = builder.insert_record(*key, write(*theirs), &write(*ours));
            assert_eq!(added, Ok(()));
        }
        for (key, (value, sources)) in &self.items {
            let added = builder.insert_item(*key, write(*value), sources.iter().copied());
            assert_eq!(added, Ok(()));
        }
        builder.build()
    }

    /// `root` と、直接か間接にそれを元にしたもの。増えなくなるまで、全部を見直す
    fn reached(&self, root: usize) -> BTreeSet<usize> {
        let mut found = BTreeSet::from([root]);
        loop {
            let before = found.len();
            let items = self.items.iter();
            let more = items.filter(|(_, (_, sources))| !sources.is_disjoint(&found));
            let more: Vec<_> = more.map(|(key, _)| *key).collect();
            found.extend(more);
            if found.len() == before {
                return found;
            }
        }
    }

    fn step(&mut self, op: &Op) {
        let (root, new) = match *op {
            Op::Tighten(key, to) => (key, denied(self.items[&key].0, to)),
            Op::Reread(key, now) => {
                let (theirs, ours) = self.records[&key];
                let moved = |i| if theirs[i] == now[i] { ours[i] } else { now[i] };
                let ours = in_order(std::array::from_fn(moved));
                self.records.insert(key, (now, ours));
                (key, denied(theirs, now))
            }
            Op::Resync(key, now) => {
                let (theirs, ours) = self.records[&key];
                self.records.insert(key, (now, and(ours, now)));
                (key, denied(theirs, now))
            }
        };
        for key in self.reached(root) {
            if let Some((value, _)) = self.items.get_mut(&key) {
                *value = in_order(denied(*value, new));
            }
        }
    }

    /// 台帳のすべての値が、この表と同じか
    fn check(&self, ledger: &Ledger<usize>) -> Result<(), TestCaseError> {
        let records = self.records.iter().map(|(key, (_, ours))| (key, ours));
        let items = self.items.iter().map(|(key, (value, _))| (key, value));
        for (key, want) in records.chain(items) {
            prop_assert_eq!(ledger.value(key).map(read), Some(*want), "{}", key);
        }
        Ok(())
    }

    /// 結果が、`old` から変わったものだけを、もれなく含むか
    fn check_update(&self, old: &Self, update: &Update<usize>) -> Result<(), TestCaseError> {
        let records = update.records.iter();
        let records = records.map(|(key, x)| (*key, (read(x.theirs()), read(x.ours()))));
        let mut want = self.records.clone();
        want.retain(|key, value| old.records[key] != *value);
        prop_assert_eq!(records.collect::<BTreeMap<_, _>>(), want);
        let items = update.items.iter().map(|(key, x)| (*key, read(x)));
        let want = self.items.iter().map(|(key, (value, _))| (*key, *value));
        let want = want.filter(|(key, value)| old.items[key].0 != *value);
        prop_assert_eq!(items.collect::<BTreeMap<_, _>>(), want.collect());
        self.check(&update.after)
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn written_value_is_read_back(a in any_table(), b in any_table()) {
        let value = write(a);
        prop_assert_eq!(read(&value), a);
        prop_assert_eq!(value == write(b), a == b);
        // 一括と違うものだけを書いても、同じ値になる
        let brief: Vec<_> = NAMED.iter().zip(a).filter(|(_, ok)| *ok != a[ALL]).map(|(name, _)| *name).collect();
        prop_assert_eq!(&public(a[ALL], &brief).ai, &value.ai);
        let except: Vec<_> = value.ai.except().map(|(name, x)| (name.as_str(), x)).collect();
        let mut want: Vec<_> = brief.into_iter().map(|name| (name, permit(!a[ALL]))).collect();
        want.sort_by_key(|(name, _)| *name);
        prop_assert_eq!(except, want);
        prop_assert_eq!(value.ai.readable_by(&Reader::AnyAi), a[..=ALL] == [true; 5]);
        prop_assert_eq!(value.ai.readable_by(&Reader::Index), a[..=ALL] != [false; 5]);
        prop_assert!(value.ai.readable_by(&Reader::Human));
    }

    #[test]
    fn kbp_8_combined_value_is_the_strictest(first in any_table(), rest in vec(any_table(), 0..4)) {
        let values: Vec<_> = rest.iter().map(|x| write(*x)).collect();
        let sum = Scope::combine_all(&write(first), &values);
        prop_assert_eq!(read(&sum), rest.into_iter().fold(first, and));
    }

    /// 保存から戻した値は、保存してあったどちらの値よりも緩くない
    #[test]
    fn kbp_9_stored_record_is_no_looser_than_either(theirs in any_table(), ours in any_table()) {
        let mut builder = LedgerBuilder::default();
        builder.insert_record(0, write(theirs), &write(ours)).expect("空");
        prop_assert_eq!(builder.build().value(&0).map(read), Some(and(theirs, ours)));
    }

    /// 緩める変更案は、書いたときに不可で、渡した値では可の所だけを緩める。後から不可になった所は保ち、今より厳しくもしない
    #[test]
    fn kbp_7_only_the_seen_difference_is_loosened(now in any_table(), from in any_table(), to in any_table()) {
        let to = std::array::from_fn(|i| from[i] || to[i]);
        let got = read(&write(now).with_loosened(&write(from), &write(to)));
        let stricter = external(now) < external(from);
        let want: Table = std::array::from_fn(|i| match i {
            0..=ALL => now[i] || (!from[i] && to[i]),
            _ => now[i] || (!stricter && to[i]),
        });
        prop_assert_eq!(got, want);
        // 変わっていなければ、渡した値になる
        prop_assert_eq!(write(from).with_loosened(&write(from), &write(to)), write(to));
    }

    #[test]
    fn kbp_9_automatic_events_never_loosen(world in any_world(), op in any_op()) {
        let update = world.ledger().apply([event(&op)]).expect("対象");
        for (key, new) in &update.items {
            let new = read(new);
            prop_assert_eq!(and(new, world.items[key].0), new);
        }
        for (key, new) in &update.records {
            let (theirs, ours) = world.records[key];
            // 緩んでよいのは、ふつうの読み直しで、相手が可に変えた所だけ
            let opened = match op {
                Op::Reread(_, now) => denied(now, theirs),
                _ => [false; 7],
            };
            let new = read(new.ours());
            prop_assert!((0..7).all(|i| !new[i] || ours[i] || opened[i]));
        }
    }

    #[test]
    fn kbp_10_newly_denied_reaches_everything_derived(world in any_world(), op in any_op()) {
        let update = world.ledger().apply([event(&op)]).expect("対象");
        let (root, new) = match op {
            Op::Reread(key, now) | Op::Resync(key, now) => (key, denied(world.records[&key].0, now)),
            Op::Tighten(key, to) => (key, denied(world.items[&key].0, to)),
        };
        for key in world.reached(root) {
            let shown = read(update.after.value(&key).expect("対象"));
            prop_assert_eq!(and(shown, new), [false; 7]);
        }
        // 新しく不可になった所のほかは、人が緩めた所も、つながりのないものも変わらない
        let mut want = world.clone();
        want.step(&op);
        want.check_update(&world, &update)?;
        // 同じことをもう一度知らされても、変わらない
        let again = update.after.apply([event(&op)]).expect("対象");
        want.check_update(&want, &again)?;
    }

    /// まとめて読む、人が緩める、保存したものから作り直す、を混ぜて続ける
    #[test]
    fn kbp_8_9_10_hold_through_any_history(world in any_world(), steps in vec(any_step(), 1..12)) {
        let (mut world, mut ledger) = (world.clone(), world.ledger());
        for step in steps {
            match step {
                Step::Automatic(ops) => {
                    let old = world.clone();
                    ops.iter().for_each(|op| world.step(op));
                    let update = ledger.apply(ops.iter().map(event)).expect("対象");
                    world.check_update(&old, &update)?;
                    // 渡した台帳は変わらないので、保存に失敗しても、同じ結果をもう一度作れる
                    old.check(&ledger)?;
                    prop_assert_eq!(&ledger.apply(ops.iter().map(event)), &Ok(update.clone()));
                    ledger = update.after;
                }
                Step::Loosen(key, to) => {
                    let value = &mut world.items.get_mut(&key).expect("対象").0;
                    let result = write(*value).loosened_by_person(write(to));
                    if and(*value, to) == *value {
                        prop_assert_eq!(result, Ok(write(to)));
                        *value = to;
                    } else {
                        prop_assert_eq!(result, Err(Rejected::NotLooser));
                    }
                    ledger = world.ledger();
                }
                Step::Reopen => ledger = world.ledger(),
            }
            world.check(&ledger)?;
            for (theirs, ours) in world.records.values() {
                prop_assert_eq!(and(*ours, *theirs), *ours);
            }
        }
    }

    #[test]
    fn kbp_29_written_value_is_no_looser_than_any_line(
        own in any_table(), sources in vec(any_table(), 0..3), lines in vec(any_table(), 1..5),
    ) {
        let written = |conversation| {
            let sources: Vec<_> = sources.iter().map(|x| write(*x)).collect();
            read(&written_value(&write(own), &sources, &conversation))
        };
        let without = sources.iter().copied().fold(own, and);
        prop_assert_eq!(written(Conversation::NoFile), without);
        let conversation = Conversation::from_lines(lines.iter().map(|x| write(*x).ai));
        // 会話の値に `external` はないので、`external` には効かない
        let lines = lines.iter().map(|x| [x[0], x[1], x[2], x[3], x[4], true, true]);
        prop_assert_eq!(written(conversation.expect("1行以上")), lines.fold(without, and));
    }
}

type Names = Ledger<&'static str>;

/// 相手の記録Rと、KBPの中のもの（名前、値、元）
fn ledger(record: Scope, items: &[(&'static str, Scope, &'static str)]) -> Names {
    let mut builder = LedgerBuilder::default();
    builder.insert_record("R", record.clone(), &record).unwrap();
    for (key, value, source) in items {
        builder.insert_item(*key, value.clone(), [*source]).unwrap();
    }
    builder.build()
}

fn reread(ledger: &Names, now: Scope) -> Update<&'static str> {
    ledger.apply([Event::Reread("R", now)]).unwrap()
}

/// codex の不可が、相手が控えから戻って消えた後。Kは人が緩めてある
fn restored() -> Names {
    let k = ("K", public(true, &[]), "R");
    let ledger = ledger(public(true, &["codex"]), &[k]);
    let update = ledger.apply([Event::Resync("R", public(true, &[]))]);
    let after = update.unwrap().after;
    assert_eq!(after.value(&"R"), Some(&public(true, &["codex"])));
    assert_eq!(after.value(&"K"), Some(&public(true, &[])));
    after
}

/// 間のK1は agy が先に不可。人がK2の claude と agy を緩めた後に、報告が変わる
#[test]
fn kbp_10_change_of_the_source_passes_an_already_denied_item() {
    let k1 = ("K1", public(true, &["claude", "agy"]), "R");
    let k2 = ("K2", public(true, &[]), "K1");
    let ledger = ledger(public(true, &["claude"]), &[k1, k2]);
    let items = reread(&ledger, public(false, &["codex"])).items;
    assert_eq!(items["K1"], public(false, &["codex"]));
    assert_eq!(items["K2"], public(false, &["claude", "codex"]));
}

/// KBPの中のものを直に厳しくすると、循環の中でも一度で全部に伝わる
#[test]
fn kbp_10_cycle_stops_and_reaches_everything() {
    let open = || public(true, &[]);
    let items = [("A", open(), "C"), ("B", open(), "A"), ("C", open(), "B")];
    let update = ledger(open(), &items).apply([Event::Tighten("B", public(true, &["agy"]))]);
    let update = update.unwrap();
    assert!(update.records.is_empty());
    assert_eq!(update.items.len(), 3);
    assert!(update.items.values().all(|v| *v == public(true, &["agy"])));
}

/// 戻って消えた不可を、相手で人があらためて付けたとき。使う値は同じでも、人が緩めた知識に伝わる
#[test]
fn kbp_10_change_is_spread_even_when_ours_stays_the_same() {
    let before = restored();
    let update = reread(&before, public(true, &["codex"]));
    assert_eq!(update.after.value(&"R"), before.value(&"R"));
    assert_eq!(update.records["R"].theirs(), &public(true, &["codex"]));
    assert_eq!(update.items["K"], public(true, &["codex"]));
}

/// 覚えていない記録を初めて読んだときは、その不可をすべて伝える
#[test]
fn kbp_10_first_read_spreads_every_denial() {
    let mut builder = LedgerBuilder::default();
    builder.insert_item("K", public(true, &[]), ["R"]).unwrap();
    let update = reread(&builder.build(), public(true, &["codex"]));
    assert_eq!(update.records["R"].ours(), &public(true, &["codex"]));
    assert_eq!(update.items["K"], public(true, &["codex"]));
}

/// 相手が戻って codex の不可が消えた後に、agy だけが不可になる
#[test]
fn kbp_9_reread_after_resync_keeps_the_lost_denial() {
    let update = reread(&restored(), public(true, &["agy"]));
    assert_eq!(update.records["R"].theirs(), &public(true, &["agy"]));
    let ours = update.records["R"].ours();
    assert_eq!(*ours, public(true, &["codex", "agy"]));
}

/// 相手の値を読めなかったときは、きっかけにしない。すべて不可に置き換えると、次に読めたときに緩む
#[test]
fn kbp_9_unreadable_value_is_not_an_event() {
    let (known, open) = (restored(), public(true, &[]));
    let skipped = reread(&known, open.clone()).after;
    assert_eq!(skipped.value(&"R"), Some(&public(true, &["codex"])));
    let replaced = reread(&known, public(false, &[])).after;
    let replaced = reread(&replaced, open.clone()).after;
    assert_eq!(replaced.value(&"R"), Some(&open)); // してはいけない使い方。守っていた不可が消える
}

#[test]
fn wrong_target_changes_nothing() {
    let open = public(true, &[]);
    let ledger = ledger(open.clone(), &[("K", open, "R")]);
    let (closed, first) = (public(false, &[]), Event::Reread("R", public(false, &[])));
    for wrong in [
        Event::Reread("K", closed.clone()),
        Event::Resync("K", closed.clone()),
        Event::Tighten("R", closed.clone()),
        Event::Tighten("none", closed.clone()),
    ] {
        let result = ledger.apply([first.clone(), wrong]);
        assert_eq!(result, Err(Rejected::WrongTarget));
    }
}

#[test]
fn same_target_is_not_replaced() {
    let (open, closed) = (public(true, &[]), public(false, &[]));
    let mut builder = LedgerBuilder::default();
    builder.insert_record("R", closed.clone(), &closed).unwrap();
    builder.insert_item("K", closed.clone(), ["R"]).unwrap();
    for key in ["R", "K"] {
        let again = builder.insert_record(key, open.clone(), &open);
        assert_eq!(again, Err(Rejected::AlreadyPresent));
        let again = builder.insert_item(key, open.clone(), []);
        assert_eq!(again, Err(Rejected::AlreadyPresent));
    }
    let ledger = builder.build();
    assert_eq!(ledger.value(&"R"), Some(&closed));
    assert_eq!(ledger.value(&"K"), Some(&closed));
}

#[test]
fn unusable_input_is_rejected() {
    let long = "a".repeat(33);
    for name in ["new-ai_2", &long[1..]] {
        assert_eq!(provider(name).as_str(), name);
    }
    for name in ["", "Codex", "codex ", "ｃodex", "co.dex", "ai:codex", &long] {
        assert_eq!(Provider::new(name), Err(Rejected::ProviderName), "{name}");
        let reader = format!("ai:{name}");
        assert_eq!(Reader::parse(&reader), Err(Rejected::ProviderName));
    }
    for reader in ["", "AI", "codex", "Human", "index "] {
        assert_eq!(Reader::parse(reader), Err(Rejected::Reader), "{reader}");
    }
    let empty = Conversation::from_lines([]);
    assert_eq!(empty, Err(Rejected::EmptyConversation));
    // 同じプロバイダに両方を書いたら、順番によらず不可
    for all in [true, false] {
        for order in [[true, false], [false, true]] {
            let both = order.map(|x| (provider("codex"), permit(x)));
            let value = Ai::new(permit(all), both);
            assert_eq!(value.of(&provider("codex")), Permit::Deny);
        }
    }
}
