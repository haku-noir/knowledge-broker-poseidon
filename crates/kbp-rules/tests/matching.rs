//! 照合の規則（`docs/detail.md` の5章）。約束の参照用の実装との比べは、`kbp-store` の試験で行う。

use kbp_rules::ids::Ulid;
use kbp_rules::knowledge::{Impact, Support, Work};
use kbp_rules::matching::{Asked, Condition, Dictionary, Synonym, Word, has};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::visibility::{Ai, Permit, Provider};

fn word(own: &str) -> Word {
    Word {
        word: own.into(),
        even: own.to_lowercase(),
    }
}

fn no(names: &[&str]) -> Ai {
    let names = names.iter().map(|own| Provider::new(own).unwrap());
    Ai::new(Permit::Allow, names.map(|own| (own, Permit::Deny)))
}

fn known(id: u128, topics: &[&str], cues: &[&str], ai: Ai) -> Condition {
    let words = |own: &[&str]| own.iter().map(|own| word(own)).collect();
    Condition {
        obj: Obj::new(Kind::Knowledge, Ulid::from_bits(id), Some(1)).unwrap(),
        ai,
        topics: words(topics),
        cues: words(cues),
        works: vec![Work::Fix],
        env: false,
        impact: Impact::Normal,
        support: Support::Confirmed,
    }
}

fn synonym(topic: &str, own: &str, of: u128, ai: Ai) -> Synonym {
    Synonym {
        topic: topic.to_lowercase(),
        word: word(own),
        of: Obj::new(Kind::Proposal, Ulid::from_bits(of), Some(1)).unwrap(),
        ai,
    }
}

fn asked(text: &str, topics: &[&str]) -> Asked {
    Asked {
        text: text.to_lowercase(),
        works: Vec::new(),
        topics: topics.iter().map(|own| word(own)).collect(),
    }
}

#[test]
fn letters_beside_a_word_hide_it() {
    for (text, own, found) in [
        ("fix the bug", "fix", true),
        ("prefix", "fix", false),
        ("fixes", "fix", false),
        ("prefix fix", "fix", true),
        ("fix1 を", "fix", true),
        ("exifを読む", "exif", true),
        ("aba aba", "ba", false),
        ("aaa", "aa", false),
        ("ab日", "b日", false),
        ("日ab", "日a", false),
        ("撮影日", "影", true),
        ("ああい", "あい", true),
        ("", "a", false),
    ] {
        assert_eq!(has(text, own), found, "{text} {own}");
    }
}

/// 指定された語は、書き方の違いと同義語を、対象の語に直す。知らない語は、渡されたまま返す
#[test]
fn a_given_word_is_turned_into_the_topic() {
    let all = Dictionary {
        synonyms: vec![synonym("EXIF", "撮影情報", 1, Ai::OPEN)],
        known: vec![
            known(1, &["EXIF"], &[], Ai::OPEN),
            known(2, &["exif"], &[], Ai::OPEN),
        ],
        ..Dictionary::default()
    };
    for (given, names) in [
        ("Exif", vec!["EXIF", "exif"]),
        ("撮影情報", vec!["EXIF", "exif"]),
        ("ない語", vec!["ない語"]),
    ] {
        let (picked, found) = all.matched(&asked("", &[given]));
        assert_eq!(picked.topics.keys().collect::<Vec<_>>(), names);
        assert!(picked.topics.values().all(|own| own.word == given));
        assert_eq!(found.len(), if names.len() == 2 { 2 } else { 0 });
    }
}

/// 語を持つ対象の語と、それを示すときに知らせるもの。使う知識のない語と、ない語は、返さない
#[test]
fn a_word_is_tied_to_every_topic_that_has_it() {
    let all = Dictionary {
        synonyms: vec![
            synonym("EXIF", "撮影情報", 1, no(&["codex", "agy"])),
            synonym("EXIF", "撮影情報", 2, no(&["agy"])),
            synonym("日付", "撮影情報", 3, Ai::OPEN),
            synonym("使わない", "撮った日", 3, Ai::OPEN),
        ],
        known: vec![
            known(1, &["EXIF"], &[], Ai::OPEN),
            known(2, &["日付"], &[], no(&["codex"])),
        ],
        ..Dictionary::default()
    };
    let tied = |own: &str| -> Vec<_> {
        let all = all.tied(&word(own)).into_iter();
        let ids = |own: Vec<(Obj, Ai)>| own.iter().map(|own| own.0.to_string()).collect();
        all.map(|own| (own.topic.word, ids(own.told))).collect()
    };
    let of = |own: Obj| vec![own.to_string()];
    let plan = Obj::new(Kind::Proposal, Ulid::from_bits(2), Some(1)).unwrap();
    let (date, day) = (all.known[1].obj, "日付".to_owned());
    assert_eq!(tied("Exif"), [("EXIF".into(), vec![])]);
    assert_eq!(tied("日付"), [(day.clone(), of(date))]);
    let both = [("EXIF".into(), of(plan)), (day, of(date))];
    assert_eq!(tied("撮影情報"), both);
    assert_eq!((tied("撮った日"), tied("使わない")), (vec![], vec![]));
}

/// KBP-12、KBP-13。合わない知識をいくつ足しても、どこに足しても、返すものと並びが変わらない
#[test]
fn kbp_13_unrelated_knowledge_changes_nothing() {
    let mut all = Dictionary {
        works: vec![(Work::Fix, word("直す"))],
        ..Dictionary::default()
    };
    for id in 0..14 {
        let topics: &[&str] = if id % 3 == 0 {
            &["日付", "写真"]
        } else {
            &["日付"]
        };
        let mut own = known(1000 + id, topics, &["読み取り"], Ai::OPEN);
        own.impact = Impact::ALL[id as usize % 2];
        own.env = id % 5 == 0;
        all.known.push(own);
    }
    let asked = asked("写真の日付の読み取りを直す", &[]);
    let before = all.clone();
    let before = before.matched(&asked);
    assert_eq!(before.1.len(), 14);
    for id in 0..1000 {
        // 作業の種類だけが合うものは、候補にしない
        let own = known(
            id * 7919 % 2003 + 5000 * (id % 2),
            &["無関係"],
            &["別の場面"],
            Ai::OPEN,
        );
        all.known.insert((id as usize * 31) % all.known.len(), own);
    }
    assert_eq!(all.matched(&asked), before);
}

/// 見出しで足りない語だけ、それを見せられる、いちばん緩い元を足す
#[test]
fn the_loosest_source_of_a_shown_word_is_told() {
    let of = |own: u128| Obj::new(Kind::Proposal, Ulid::from_bits(own), Some(1)).unwrap();
    let rows = |rows: &[(u128, &[&str])]| -> Vec<Synonym> {
        let rows = rows.iter();
        rows.map(|(id, names)| synonym("日付", "撮った日", *id, no(names)))
            .collect()
    };
    let told = |synonyms, ai: &[&str], shown: usize, now: &[&str]| {
        let all = Dictionary {
            synonyms,
            known: vec![known(1, &["日付"], &[], no(ai))],
            ..Dictionary::default()
        };
        let (picked, found) = all.matched(&asked("撮った日", &[]));
        let all = all.beside(&picked, &found[..shown], &no(now));
        all.into_iter().collect::<Vec<_>>()
    };
    // 見出しと同じか、それより緩ければ、足さない
    assert_eq!(told(rows(&[(1, &["codex"])]), &["codex"], 1, &[]), []);
    assert_eq!(told(rows(&[(1, &["codex"]), (2, &[])]), &[], 1, &[]), []);
    // いくつもあれば、会話を最も厳しくしないもの
    let two = rows(&[(1, &["codex", "agy"]), (2, &["agy"])]);
    assert_eq!(told(two, &[], 1, &[]), [(of(2), no(&["agy"]))]);
    let two = rows(&[(1, &["codex"]), (2, &["agy"])]);
    assert_eq!(told(two, &[], 1, &["agy"]), [(of(2), no(&["agy"]))]);
    // 件数の上限で、見出しを返さなかった語
    let own = told(rows(&[(1, &["codex"])]), &["agy"], 0, &[]);
    assert_eq!(own.len(), 2);
}

/// 新しく不可になる所の多さは、緩い方が、いつも小さい
#[test]
fn a_looser_value_loses_less() {
    let ai = |own: &str| {
        let mut own = own.split(',');
        let all = Permit::from_name(own.next().unwrap()).unwrap();
        let other = Permit::ALL.into_iter().find(|own| *own != all).unwrap();
        Ai::new(all, own.map(|own| (Provider::new(own).unwrap(), other)))
    };
    let texts = [
        "allow",
        "allow,a",
        "allow,a,b",
        "deny,a,b",
        "deny,a",
        "deny",
    ];
    let all = texts.map(ai);
    for now in &all {
        for looser in &all {
            for own in all.iter().filter(|own| own.combine(looser) == **own) {
                let [less, more] = [looser, own].map(|own| now.lost_by(own));
                let same = now.combine(looser) == now.combine(own);
                assert!(
                    less < more || same && less == more,
                    "{now:?} {looser:?} {own:?}"
                );
            }
        }
    }
}

/// 作業の種類を拾う語も、変更案で足したものなら、見出しより厳しい分を、会話の値のファイルに書く。初めの語と、送れない語（渡さない語）では
/// 書かない
#[test]
fn a_taught_work_word_is_told_with_its_proposal() {
    let row = |own: &str, of, ai| synonym("fix", own, of, ai);
    let mut all = Dictionary {
        works: vec![(Work::Fix, word("直す"))],
        taught: vec![
            row("治す", 1, no(&["codex"])),
            row("治す", 2, no(&["codex", "agy"])),
        ],
        known: vec![known(9, &["対象"], &[], Ai::OPEN)],
        ..Dictionary::default()
    };
    let look = |all: &Dictionary, text: &str| {
        let (picked, found) = all.matched(&asked(text, &[]));
        let told = all.beside(&picked, &found, &Ai::OPEN).into_iter();
        let told: Vec<_> = told.map(|own| own.0.id()).collect();
        let hit = picked.works.get("fix").map(|own| own.word.clone());
        (hit, found.iter().filter(|own| own.full).count(), told)
    };
    let hit = |own: &str| Some(own.to_owned());
    assert_eq!(
        look(&all, "対象を治す"),
        (hit("治す"), 1, vec![Ulid::from_bits(1)])
    );
    assert_eq!(
        look(&all, "治す"),
        (hit("治す"), 0, vec![Ulid::from_bits(1)])
    );
    // 初めの語があれば、そちらで示す
    assert_eq!(look(&all, "治すか直す"), (hit("直す"), 0, vec![]));
    all.known[0].ai = no(&["codex"]);
    assert_eq!(look(&all, "対象を治す"), (hit("治す"), 1, vec![]));
    all.taught.clear();
    assert_eq!(look(&all, "対象を治す"), (None, 0, vec![]));
}
