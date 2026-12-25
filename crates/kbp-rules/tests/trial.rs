//! 照合例を試す規則。試すものを減らしても、全部を試したときと同じ答えになるかを、でたらめな変更で確かめる。

use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::{Impact, Support, Work};
use kbp_rules::matching::{Condition, Dictionary, Index, KINDS, Side, Synonym, Word};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::trial::{Case, Fallen, refusal, trial};
use kbp_rules::visibility::{Ai, Provider, Reader};

struct Dice(u64);

fn number(own: usize) -> Ulid {
    Ulid::from_bits(own as u128)
}

impl Dice {
    fn roll(&mut self, most: usize) -> usize {
        let next = self.0.wrapping_mul(6_364_136_223_846_793_005);
        self.0 = next.wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % most
    }

    fn word(&mut self) -> Word {
        // 英字の語は、続きの字によって当たらないことがある
        let own = [
            "日付",
            "日",
            "exif",
            "ex",
            "写真",
            "並び",
            "撮影",
            "撮影日",
            "字幕",
            "索引",
        ];
        let own = own[self.roll(own.len())].to_owned();
        Word {
            even: own.clone(),
            word: own,
        }
    }

    fn words(&mut self, most: usize) -> Vec<Word> {
        (0..self.roll(most + 1)).map(|_| self.word()).collect()
    }

    fn known(&mut self, id: Ulid) -> Condition {
        Condition {
            obj: Obj::new(Kind::Knowledge, id, Some(1)).unwrap(),
            ai: Ai::OPEN,
            topics: self.words(2),
            cues: self.words(1),
            works: [Work::Fix, Work::Test][..self.roll(3)].to_vec(),
            env: self.roll(5) == 0,
            impact: Impact::ALL[self.roll(2)],
            support: Support::ALL[self.roll(3)],
        }
    }

    fn synonym(&mut self) -> Synonym {
        Synonym {
            topic: self.word().even,
            word: self.word(),
            of: Obj::new(Kind::Proposal, Ulid::from_bits(1), Some(1)).unwrap(),
            ai: Ai::OPEN,
        }
    }

    /// 改訂、新規、廃止か置き換え、版だけの変更、同義語の追加と削除、種類を拾う語の追加と削除
    fn changed(&mut self, own: &Dictionary) -> Dictionary {
        let mut own = own.clone();
        for _ in 0..1 + self.roll(2) {
            if own.known.is_empty() {
                break;
            }
            let at = self.roll(own.known.len());
            let id = own.known[at].obj.id();
            match self.roll(8) {
                0 => own.known[at] = self.known(id),
                1 => own.known.push(self.known(number(100 + own.known.len()))),
                2 => drop(own.known.remove(at)),
                3 => own.known[at].obj = Obj::new(Kind::Knowledge, id, Some(2)).unwrap(),
                4 => own.synonyms.push(self.synonym()),
                5 => own.taught.push(Synonym {
                    topic: Work::Test.name().into(),
                    ..self.synonym()
                }),
                6 => own.works.retain(|own| own.1.word != "直す"),
                _ => drop(own.synonyms.pop()),
            }
        }
        own
    }
}

/// KBP-14
#[test]
fn kbp_14_trying_fewer_examples_gives_the_same_answer() {
    let (mut dice, mut met) = (Dice(14), [0; 3]);
    for round in 0..1500 {
        let size = 1 + dice.roll(28);
        let mut before = Dictionary {
            known: (0..size).map(|own| dice.known(number(own))).collect(),
            ..Dictionary::default()
        };
        let works = KINDS
            .iter()
            .flat_map(|own| own.words().map(|one| (own.work, one)));
        before.works = works
            .map(|(work, own)| {
                let own: String = own.into();
                (
                    work,
                    Word {
                        even: own.to_lowercase(),
                        word: own,
                    },
                )
            })
            .collect();
        before.synonyms = (0..dice.roll(4)).map(|_| dice.synonym()).collect();
        let after = dice.changed(&before);
        let all = (0..12).map(|_| Case {
            knowledge: number(dice.roll(size + 2)),
            side: Side::ALL[dice.roll(2)],
            even: format!("{}{}を直す", dice.word().even, dice.word().even),
            fresh: dice.roll(6) == 0,
        });
        let all: Vec<_> = all.collect();
        let own = number(dice.roll(size));
        let live = |of: &Dictionary, id| of.known.iter().any(|own| own.obj.id() == id);
        let [was, now] = [&before, &after].map(Index::new);
        let mut expected = Vec::new();
        for (at, case) in all.iter().enumerate() {
            let id = case.knowledge;
            if !live(&after, id) || now.holds(case) {
                continue;
            }
            let refused = !live(&before, id) || !case.fresh && was.holds(case);
            // 前から外れているものは、`own` の例のほかでは、返すか決めていない
            if refused || case.fresh || id == own {
                expected.push((at, refused));
            }
            met[if refused {
                0
            } else {
                1 + usize::from(case.fresh)
            }] += 1;
        }
        let mut found = trial(&before, &after, Some(own), &all);
        found.retain(|(at, refused)| *refused || all[*at].fresh || all[*at].knowledge == own);
        assert_eq!(found, expected, "{round}");
    }
    assert!(met.iter().all(|own| *own > 50), "{met:?}");
}

/// 6件目からは件数にし、送れない例は、件数も示さない
#[test]
fn a_refusal_shows_five_and_counts_the_rest() {
    let one = |at: u128| Fallen {
        side: Side::ALL[at as usize % 2],
        text: format!("文{at}"),
        known: (at > 0).then(|| {
            let obj = Obj::new(Kind::Knowledge, Ulid::from_bits(at), Some(1)).unwrap();
            ("題".into(), obj)
        }),
        told: vec![],
    };
    let codex = Reader::Provider(Provider::new("codex").unwrap());
    let look = |count: u128, hidden: bool| {
        let all: Vec<_> = (0..count).map(one).collect();
        let own = refusal(&all, hidden.then_some(&codex))?;
        Some((own.reason, own.refs.len(), own.overlap.unwrap().examples))
    };
    assert_eq!(look(0, false), None);
    let (reason, refs, all) = look(7, false).unwrap();
    assert_eq!((reason, refs, all.len()), (Reason::ExamplesFall, 4, 6));
    let first = ["「文0」に、この知識が出ない", "「文1」に、「題」が出る"];
    assert_eq!(
        (&all[..2], &*all[5]),
        (&first.map(String::from)[..], "ほかに2件")
    );
    let (reason, refs, all) = look(0, true).unwrap();
    assert_eq!(
        (reason, refs, all.len()),
        (Reason::HiddenExamplesFall, 0, 1)
    );
    assert!(all[0].starts_with("codex に送れない"));
    assert_eq!(look(2, true).unwrap().2.len(), 3);
}
