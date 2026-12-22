//! 公開範囲の計算の決まり（`docs/detail.md` の12章）。名前の始めの番号が、決まりの番号。
//!
//! 種は決めてあり、毎回同じ結果になる。別の値で長く流すときは、環境変数で変える。
//! 例: `PROPTEST_RNG_SEED=1 PROPTEST_CASES=100000 cargo test -p kbp-rules --test visibility`

use kbp_rules::visibility::*;
use proptest::collection::{btree_set, vec};
use proptest::prelude::*;
use proptest::test_runner::RngSeed;
use std::collections::{BTreeMap, BTreeSet};

/// 値に書くプロバイダ。`newcomer` は値に書かず、後から増えたプロバイダとして確かめる
const NAMED: [&str; 3] = ["claude", "codex", "agy"];
const EVERY: [&str; 4] = ["claude", "codex", "agy", "newcomer"];
const EXTERNALS: [External; 3] = [External::None, External::Limited, External::Public];
/// 相手の記録。ほかの数は、KBPの中のもの
const RECORD: usize = 0;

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

/// `all` と、それと逆の値にするプロバイダから作る
fn ai(all: bool, opposite: &[&str]) -> Ai {
    let except = opposite.iter().map(|name| (provider(name), permit(!all)));
    Ai::new(permit(all), except)
}

fn public(all: bool, opposite: &[&str]) -> Scope {
    Scope {
        ai: ai(all, opposite),
        external: External::Public,
    }
}

/// 答え合わせ用の表：プロバイダごとに可か、`external` が `limited` 以上か、`public` か
type Table = [bool; 6];

fn table(scope: &Scope) -> Table {
    let ok = EVERY.map(|name| {
        let reader = Reader::Provider(provider(name));
        scope.ai.readable_by(&reader)
    });
    let open = [External::Limited, External::Public].map(|x| scope.external >= x);
    [ok[0], ok[1], ok[2], ok[3], open[0], open[1]]
}

fn zip(a: Table, b: Table, rule: impl Fn(bool, bool) -> bool) -> Table {
    std::array::from_fn(|i| rule(a[i], b[i]))
}

/// `limited` にもできないものは、`public` にもできない
fn in_order(mut table: Table) -> Table {
    table[5] &= table[4];
    table
}

/// `a` が `b` より緩い所がない
fn no_looser(a: &Scope, b: &Scope) -> bool {
    a.ai.all() <= b.ai.all() && zip(table(a), table(b), |a, b| !a || b) == [true; 6]
}

fn any_ai() -> impl Strategy<Value = Ai> {
    // 一括と同じ値を書いたものも混ぜる
    let except = proptest::array::uniform3(proptest::option::of(any::<bool>()));
    (any::<bool>(), except).prop_map(|(all, except)| {
        let written = NAMED.iter().zip(except);
        Ai::new(
            permit(all),
            written.filter_map(|(name, x)| Some((provider(name), permit(x?)))),
        )
    })
}

fn any_scope() -> impl Strategy<Value = Scope> {
    (any_ai(), proptest::sample::select(&EXTERNALS[..]))
        .prop_map(|(ai, external)| Scope { ai, external })
}

/// 対象ごとの値と元。値はつながりと無関係に選ぶので、人が緩めたもの、間が先に不可のものを含む。
/// 元も自由に選ぶので、合流、枝分かれ、循環、自分自身を含む
#[derive(Clone, Debug)]
struct Graph(BTreeMap<usize, (Scope, BTreeSet<usize>)>);

fn any_graph() -> impl Strategy<Value = Graph> {
    let item = (any_scope(), btree_set(RECORD..7, 0..3));
    vec(item, 6).prop_map(|items| Graph((1..).zip(items).collect()))
}

impl Graph {
    fn items(&self) -> Derivations<usize> {
        let mut items = Derivations::default();
        for (key, (value, sources)) in &self.0 {
            let added = items.insert(*key, value.clone(), sources.iter().copied());
            assert_eq!(added, Ok(()));
        }
        items
    }

    /// 直接か間接に `root` を元にしたもの。増えなくなるまで、全部を見直す
    fn derived_from(&self, root: usize) -> BTreeSet<usize> {
        let mut found = BTreeSet::new();
        loop {
            let before = found.len();
            for (key, (_, sources)) in &self.0 {
                if sources.contains(&root) || !sources.is_disjoint(&found) {
                    found.insert(*key);
                }
            }
            if found.len() == before {
                return found;
            }
        }
    }

    fn apply(&mut self, changed: BTreeMap<usize, Scope>) {
        for (key, value) in changed {
            self.0.get_mut(&key).expect("対象").0 = value;
        }
    }
}

#[derive(Clone, Debug)]
enum Op {
    Reread(Scope),
    Resync(Scope),
    /// 人が、KBPの中のものを緩める
    Loosen(usize, Scope),
    /// KBPの中のものを、直に厳しくする
    Tighten(usize, Scope),
}

fn any_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => any_scope().prop_map(Op::Reread),
        1 => any_scope().prop_map(Op::Resync),
        2 => (1..7usize, any_scope()).prop_map(|(k, v)| Op::Loosen(k, v)),
        1 => (1..7usize, any_scope()).prop_map(|(k, v)| Op::Tighten(k, v)),
    ]
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn same_meaning_is_equal(all: bool, listed in btree_set(0..3usize, 0..4), a in any_scope(), b in any_scope()) {
        let same = listed.iter().map(|i| (provider(NAMED[*i]), permit(all)));
        prop_assert_eq!(Ai::new(permit(all), same), ai(all, &[]));
        prop_assert_eq!(table(&a) == table(&b), a == b);
        let copy = Ai::new(a.ai.all(), a.ai.except().map(|(p, x)| (p.clone(), x)));
        prop_assert_eq!(copy, a.ai);
    }

    #[test]
    fn readers_without_a_provider_name(value in any_scope()) {
        let each = &table(&value)[..4];
        prop_assert_eq!(value.ai.readable_by(&Reader::AnyAi), each.iter().all(|ok| *ok));
        prop_assert_eq!(value.ai.readable_by(&Reader::Index), each.iter().any(|ok| *ok));
        prop_assert!(value.ai.readable_by(&Reader::Human));
    }

    #[test]
    fn kbp_8_combined_value_is_the_strictest(first in any_scope(), rest in vec(any_scope(), 0..4)) {
        let sum = Scope::combine_all(&first, &rest);
        let mut want = table(&first);
        for value in &rest {
            prop_assert!(no_looser(&sum, value));
            want = zip(want, table(value), |a, b| a && b);
        }
        prop_assert!(no_looser(&sum, &first));
        prop_assert_eq!(table(&sum), want);
    }

    #[test]
    fn kbp_9_automatic_operations_never_loosen(
        value in any_scope(), before in any_scope(), after in any_scope(),
        graph in any_graph(), root in RECORD..7,
    ) {
        let change = Tightening::between(&before, &after);
        prop_assert!(no_looser(&value.combine(&after), &value));
        prop_assert!(no_looser(&value.tighten(&change), &value));
        for (key, new) in graph.items().propagate(&root, &change) {
            prop_assert!(no_looser(&new, &graph.0[&key].0));
        }
        let mut record = Mirror::stored(before, &value);
        let ours = record.ours().clone();
        let _ = record.resync(after);
        prop_assert!(no_looser(record.ours(), &ours));
    }

    #[test]
    fn kbp_9_reread_follows_only_what_they_changed(
        theirs in any_scope(), ours in any_scope(), now in any_scope(),
    ) {
        let mut record = Mirror::stored(theirs.clone(), &ours);
        let ours = record.ours().clone();
        let change = record.reread(now.clone());
        prop_assert_eq!(change, Tightening::between(&theirs, &now));
        let (was, is) = (table(&theirs), table(&now));
        let want: Table = std::array::from_fn(|i| {
            if was[i] == is[i] { table(&ours)[i] } else { is[i] }
        });
        prop_assert_eq!(table(record.ours()), in_order(want));
    }

    /// 伝えた後の値を、つながりの閉包から求めた値と比べる
    #[test]
    fn kbp_10_newly_denied_reaches_everything_derived(
        graph in any_graph(), root in RECORD..7, before in any_scope(), after in any_scope(),
    ) {
        let change = Tightening::between(&before, &after);
        let mut reached = graph.derived_from(root);
        reached.insert(root);
        let mut items = graph.items();
        let changed = items.propagate(&root, &change);
        let denied = zip(table(&before), table(&after), |was, is| was && !is);
        for (key, (old, _)) in &graph.0 {
            let new = items.value(key).expect("対象");
            // 新しく不可になった所だけが変わる。人が緩めたほかの所も、つながりのないものも変わらない
            let want = if reached.contains(key) {
                in_order(zip(table(old), denied, |ok, denied| ok && !denied))
            } else {
                table(old)
            };
            prop_assert_eq!(table(new), want);
            prop_assert_eq!(changed.get(key), (new != old).then_some(new));
        }
        // 同じ変化をもう一度伝えても、変わらない
        prop_assert!(items.propagate(&root, &change).is_empty());
    }

    /// 読み直し、戻り、人が緩める、直に厳しくする、を混ぜて続ける
    #[test]
    fn kbp_8_9_10_hold_through_any_history(
        first in any_scope(), graph in any_graph(), ops in vec(any_op(), 1..12),
    ) {
        let (mut graph, mut record) = (graph, Mirror::first(first));
        for op in ops {
            let (old, old_record) = (graph.clone(), record.clone());
            let (root, before, after, change) = match op {
                Op::Loosen(key, to) => {
                    let value = &mut graph.0.get_mut(&key).expect("対象").0;
                    let allowed = no_looser(value, &to);
                    let result = value.loosened_by_person(to.clone());
                    prop_assert_eq!(&result, &if allowed { Ok(to) } else { Err(Rejected::NotLooser) });
                    *value = result.unwrap_or(value.clone());
                    continue;
                }
                Op::Tighten(key, to) => {
                    let before = graph.0[&key].0.clone();
                    let after = before.combine(&to);
                    let change = Tightening::between(&before, &after);
                    (key, before, after, change)
                }
                Op::Reread(now) => {
                    let change = record.reread(now.clone());
                    (RECORD, old_record.theirs().clone(), now, change)
                }
                Op::Resync(now) => {
                    let change = record.resync(now.clone());
                    prop_assert!(no_looser(record.ours(), old_record.ours()));
                    (RECORD, old_record.theirs().clone(), now, change)
                }
            };
            let changed = graph.items().propagate(&root, &change);
            graph.apply(changed);
            prop_assert!(no_looser(record.ours(), record.theirs()));
            for (key, (value, _)) in &graph.0 {
                prop_assert!(no_looser(value, &old.0[key].0));
            }
            let denied = zip(table(&before), table(&after), |was, is| was && !is);
            for key in graph.derived_from(root) {
                let shown = zip(table(&graph.0[&key].0), denied, |ok, denied| ok && denied);
                prop_assert_eq!(shown, [false; 6]);
            }
        }
    }

    #[test]
    fn same_value_twice_keeps_what_a_person_loosened(
        first in any_scope(), now in any_scope(), graph in any_graph(),
    ) {
        let mut record = Mirror::first(first);
        let _ = record.reread(now.clone());
        let ours = record.ours().clone();
        for change in [record.reread(now.clone()), record.resync(now)] {
            prop_assert!(graph.items().propagate(&RECORD, &change).is_empty());
        }
        prop_assert_eq!(record.ours(), &ours);
    }

    #[test]
    fn kbp_29_written_value_is_no_looser_than_any_line(
        own in any_scope(), sources in vec(any_scope(), 0..3), lines in vec(any_ai(), 1..5),
    ) {
        let conversation = Conversation::from_lines(lines.clone()).expect("1行以上");
        let value = written_value(&own, &sources, &conversation);
        let without = written_value(&own, &sources, &Conversation::NoFile);
        prop_assert_eq!(&without, &Scope::combine_all(&own, &sources));
        prop_assert_eq!(value.external, without.external);
        let lines = lines.into_iter().map(|ai| Scope { ai, external: External::Public });
        let mut want = table(&without);
        for line in lines {
            prop_assert!(no_looser(&value, &line));
            want = zip(want, table(&line), |a, b| a && b);
        }
        prop_assert_eq!(table(&value), want);
    }
}

/// 間のK1は agy が先に不可。人がK2の claude と agy を緩めた後に、報告が変わる
#[test]
fn kbp_10_change_of_the_source_passes_an_already_denied_item() {
    let mut report = Mirror::first(public(true, &["claude"]));
    let mut items = Derivations::default();
    let k1 = public(true, &["claude", "agy"]);
    items.insert("K1", k1, ["R"]).unwrap();
    items.insert("K2", public(true, &[]), ["K1"]).unwrap();
    let change = report.reread(public(false, &["codex"]));
    let changed = items.propagate(&"R", &change);
    assert_eq!(changed["K1"], public(false, &["codex"]));
    assert_eq!(changed["K2"], public(false, &["claude", "codex"]));
}

#[test]
fn kbp_10_cycle_stops_and_reaches_everything() {
    let mut items = Derivations::default();
    for (key, source) in [("A", "C"), ("B", "A"), ("C", "B")] {
        items.insert(key, public(true, &[]), [source]).unwrap();
    }
    let change = Tightening::between(&public(true, &[]), &public(true, &["agy"]));
    let changed = items.propagate(&"B", &change);
    assert_eq!(changed.len(), 3);
    assert!(changed.values().all(|v| *v == public(true, &["agy"])));
}

/// 二つの元が続けて変わっても、先に伝えた不可は残る
#[test]
fn kbp_10_later_change_keeps_the_earlier_one() {
    let mut items = Derivations::default();
    items.insert("K", public(true, &[]), ["R", "N"]).unwrap();
    for (root, denied) in [("R", "codex"), ("N", "agy")] {
        let change = Tightening::between(&public(true, &[]), &public(true, &[denied]));
        let _ = items.propagate(&root, &change);
    }
    assert_eq!(items.value(&"K"), Some(&public(true, &["codex", "agy"])));
}

/// 相手が戻って codex の不可が消えた後に、agy だけが不可になる
#[test]
fn kbp_9_reread_after_resync_keeps_the_lost_denial() {
    let mut report = Mirror::first(public(true, &["codex"]));
    let _ = report.resync(public(true, &[]));
    assert_eq!(*report.ours(), public(true, &["codex"]));
    let _ = report.reread(public(true, &["agy"]));
    assert_eq!(*report.theirs(), public(true, &["agy"]));
    assert_eq!(*report.ours(), public(true, &["codex", "agy"]));
    // 保存した一組から作り直しても、同じになる
    let stored = Mirror::stored(report.theirs().clone(), report.ours());
    assert_eq!(stored, report);
}

/// 戻って消えた不可を、相手で人があらためて付けたら、KBPで人が緩めた知識にも、もう一度伝わる
#[test]
fn kbp_10_denied_again_after_resync_reaches_loosened_knowledge() {
    let mut report = Mirror::first(public(true, &["codex"]));
    let mut items = Derivations::default();
    items.insert("K", public(true, &[]), ["R"]).unwrap();
    let change = report.resync(public(true, &[]));
    assert!(items.propagate(&"R", &change).is_empty());
    let change = report.reread(public(true, &["codex"]));
    let changed = items.propagate(&"R", &change);
    assert_eq!(changed["K"], public(true, &["codex"]));
}

#[test]
fn unusable_input_is_rejected() {
    for name in ["", "Codex", "codex ", "ｃodex", "co_dex", "ai:codex"] {
        assert_eq!(Provider::new(name), Err(Rejected::ProviderName), "{name}");
        let reader = format!("ai:{name}");
        assert_eq!(Reader::parse(&reader), Err(Rejected::ProviderName));
    }
    assert_eq!(provider("gpt-5").as_str(), "gpt-5");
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
    let mut items = Derivations::default();
    assert_eq!(items.insert("K", public(false, &[]), ["R"]), Ok(()));
    let again = items.insert("K", public(true, &[]), []);
    assert_eq!(again, Err(Rejected::AlreadyPresent));
    assert_eq!(items.value(&"K"), Some(&public(false, &[])));
}
