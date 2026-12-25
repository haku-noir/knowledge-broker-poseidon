//! 照合が、約束の参照用の実装（`contracts/kbp-io/rules.py`）と同じ答えになるか。

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::{Impact, Support, Work};
use kbp_rules::matching::{Asked, Condition, Dictionary, Synonym, Word};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::visibility::Ai;
use kbp_store::{even, word};
use serde_json::{Value, json};

/// 作った文に混ぜる文字。Unicodeの版で、そろえ方が変わらないものに限る
const PARTS: [&str; 44] = [
    "a",
    "b",
    "A",
    "ａ",
    "Ｂ",
    "ab",
    "Ab",
    "ﬁ",
    "K",
    "ſ",
    "ß",
    "İ",
    "Σ",
    "ς",
    "é",
    "e",
    "\u{301}",
    "1",
    "①",
    "１",
    " ",
    "　",
    "-",
    "_",
    ".",
    "*",
    "(",
    "[",
    "\\",
    "😀",
    "👩\u{200d}💻",
    "か",
    "\u{3099}",
    "が",
    "ｶ",
    "ﾞ",
    "カ",
    "㍿",
    "撮",
    "影",
    "日",
    "を",
    "\n",
    "+",
];

struct Dice(u64);

impl Dice {
    fn roll(&mut self, most: usize) -> usize {
        let next = self.0.wrapping_mul(6_364_136_223_846_793_005);
        self.0 = next.wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % most
    }

    fn text(&mut self, most: usize) -> String {
        let size = 1 + self.roll(most);
        (0..size).map(|_| PARTS[self.roll(PARTS.len())]).collect()
    }

    /// 語。空白だけのものと、改行のあるものは、保存できない
    fn word(&mut self) -> Word {
        loop {
            let own = self.text(3).replace('\n', "");
            if !own.trim().is_empty() {
                return word(own);
            }
        }
    }

    fn some<T: Clone>(&mut self, all: &[T], most: usize) -> Vec<T> {
        let size = self.roll(most + 1);
        (0..size)
            .map(|_| all[self.roll(all.len())].clone())
            .collect()
    }
}

fn plain(all: &[Word]) -> Vec<&str> {
    all.iter().map(|own| &*own.word).collect()
}

/// 問いと、参照用の実装に渡す同じもの
fn case(dice: &mut Dice) -> (Asked, String, Dictionary) {
    let pool: Vec<Word> = (0..8).map(|_| dice.word()).collect();
    let mut works = Vec::new();
    for work in Work::ALL {
        works.extend(dice.some(&pool, 2).into_iter().map(|own| (work, own)));
    }
    let known = (0..dice.roll(9)).map(|at| Condition {
        // 並びの同じものを、IDで比べる
        obj: Obj::new(
            Kind::Knowledge,
            Ulid::from_bits(97 * at as u128 % 11),
            Some(1),
        )
        .unwrap(),
        ai: Ai::OPEN,
        topics: dice.some(&pool, 3),
        cues: dice.some(&pool, 2),
        works: BTreeSet::from_iter(dice.some(&Work::ALL, 3))
            .into_iter()
            .collect(),
        env: dice.roll(4) == 0,
        impact: Impact::ALL[dice.roll(2)],
        support: Support::ALL[dice.roll(3)],
    });
    let known: Vec<_> = known.collect();
    let mut synonyms = Vec::new();
    // 三つに一つは、同義語を多くする。同じ同義語が、いくつもの語に付くこともある
    let most = if dice.roll(3) == 0 { 60 } else { 4 };
    for topic in dice.some(&pool, most) {
        synonyms.push(Synonym {
            topic: topic.even,
            word: dice.word(),
            of: Obj::new(Kind::Proposal, Ulid::from_bits(1), Some(1)).unwrap(),
            ai: Ai::OPEN,
        });
    }
    synonyms.sort_by(|a, b| a.word.word.cmp(&b.word.word));
    let mut text = dice.text(14);
    for own in dice
        .some(&pool, 2)
        .iter()
        .chain(synonyms.first().map(|own| &own.word))
    {
        text += &own.word;
        text += &dice.text(2);
    }
    // 指定する語は、ほかの書き方や同義語のないもの。約束の実装は、そこまで見ない
    let mut names: Vec<Word> = known.iter().flat_map(|own| own.topics.clone()).collect();
    names.retain(|own| {
        let mut all = pool.iter().filter(|one| one.word != own.word);
        !all.any(|one| one.even == own.even)
            && !synonyms.iter().any(|one| one.word.even == own.even)
    });
    names.push(word("どこにもない語".into()));
    let asked = Asked {
        text: even(&text),
        works: dice.some(&Work::ALL, 1),
        topics: dice.some(&names, 1),
    };
    let all = Dictionary {
        works,
        synonyms,
        known,
        ..Dictionary::default()
    };
    (asked, text, all)
}

fn question(asked: &Asked, text: &str, all: &Dictionary) -> Value {
    let mut works = BTreeMap::<_, Vec<_>>::new();
    for (work, own) in &all.works {
        works.entry(work.name()).or_default().push(&*own.word);
    }
    let mut topics = BTreeMap::new();
    for own in all.known.iter().flat_map(|own| &own.topics) {
        let more = all.synonyms.iter().filter(|one| one.topic == own.even);
        let more = more.map(|one| &*one.word.word);
        topics.insert(
            &*own.word,
            [&*own.word].into_iter().chain(more).collect::<Vec<_>>(),
        );
    }
    let known = all.known.iter().map(|own| {
        json!({"key": own.obj.to_string(), "id": own.obj.id().to_string(), "topics": plain(&own.topics),
               "cues": plain(&own.cues), "works": own.works.iter().map(|own| own.name()).collect::<Vec<_>>(),
               "env_note": if own.env { "条件" } else { "" }, "impact": own.impact.name(),
               "support": own.support.name()})
    });
    json!({"text": text, "works": works, "topics": topics, "knowledge": known.collect::<Vec<_>>(),
           "given_works": asked.works.iter().map(|own| own.name()).collect::<Vec<_>>(),
           "given_topics": plain(&asked.topics)})
}

fn answer(asked: &Asked, all: &Dictionary) -> Value {
    let (picked, found) = all.matched(asked);
    let rows = found.iter().map(|own| {
        let topics = own
            .topics
            .iter()
            .map(|own| json!(["topic", own, picked.topics[*own].word]));
        let cues = own.cues.iter().map(|own| json!(["cue", own, own]));
        let works = own.works.iter().map(|own| own.name());
        let works = works.map(|own| json!(["work", own, picked.works[own].word]));
        let unknown = [
            ("work", !own.fits),
            ("env", own.own.env),
            ("topic", own.topics.is_empty()),
        ];
        let unknown = unknown.iter().filter(|own| own.1).map(|own| own.0);
        json!([
            own.own.obj.to_string(),
            if own.full { "match" } else { "check" },
            topics.chain(cues).chain(works).collect::<Vec<_>>(),
            unknown.collect::<Vec<_>>()
        ])
    });
    let rows: Vec<_> = rows.collect();
    json!([
        picked.works.keys().collect::<Vec<_>>(),
        picked.topics.keys().collect::<Vec<_>>(),
        rows
    ])
}

/// `tools/check.py` からは、それを動かしているPythonを使う
#[test]
fn the_answers_are_the_same_as_the_reference() {
    let mut dice = Dice(6);
    let all: Vec<_> = (0..1500).map(|_| case(&mut dice)).collect();
    let asked: String = all
        .iter()
        .map(|(asked, text, all)| format!("{}\n", question(asked, text, all)))
        .collect();
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let python = std::env::var_os("PYTHON");
    let python = python.unwrap_or(if cfg!(windows) { "python" } else { "python3" }.into());
    let mut child = Command::new(python)
        .args(["-I", "-B"])
        .arg(here.join("tests/matching.py"))
        .arg(here.join("../../contracts/kbp-io"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("Python が要る");
    let mut to = child.stdin.take().unwrap();
    let sent = std::thread::spawn(move || to.write_all(asked.as_bytes()));
    let out = child.wait_with_output().unwrap();
    sent.join().unwrap().unwrap();
    let out = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.lines().count(), all.len());
    let (mut full, mut hits) = (0, 0);
    for ((asked, text, all), theirs) in all.iter().zip(out.lines()) {
        let (ours, theirs) = (
            answer(asked, all),
            serde_json::from_str::<Value>(theirs).unwrap(),
        );
        assert_eq!(ours, theirs, "{}", question(asked, text, all));
        full += ours[2]
            .as_array()
            .unwrap()
            .iter()
            .filter(|own| own[1] == "match")
            .count();
        hits += usize::from(ours[2] != json!([]));
    }
    // 何も当たらない問いばかりでは、確かめたことにならない
    assert!(hits > 500 && full > 150, "{hits} {full}");
}
