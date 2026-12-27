//! 写しの本文を消す所の試験。消した後も、同じ読み方で読め、行も記録も動かない。

use kbp_rules::archive::{Erased, Erasing, erase, read, sections};
use kbp_rules::redact::Words;

const HEAD: &str = "---\narchive: wp-goal\nold: \"wp:goal/秘密の鍵\"\ntitle: \"秘密の鍵の\\\"題\\\"\"\nproject: 計画\n---\n";

fn unquote(own: &str) -> Option<String> {
    serde_json::from_str(own).ok()
}

fn words(own: &str) -> Words {
    Words::new(own, |own| [own.into(), own.into()]).unwrap()
}

fn erased(text: &str, what: Erasing) -> Erased {
    erase(text, what, &unquote, &|own| {
        serde_json::to_string(own).unwrap()
    })
    .unwrap()
}

fn spots(own: &Erased) -> Vec<(u64, u64)> {
    own.found.iter().map(|own| (own.line, own.count)).collect()
}

/// 題と本文と、人の決めた値だけが消える。番号、日時、旧い参照は残り、行はずれない
#[test]
fn only_what_people_wrote_is_erased() {
    let body = "前、秘密の鍵、後、秘密の鍵\n\\<!-- wp 秘密の鍵\n終わり";
    let text = format!(
        "{HEAD}<!-- wp id=秘密の鍵 kind=run state=done at=2030-04-01T09:03:00.000Z report=git:a/%E7%A7%98%E5%AF%86%E3%81%AE%E9%8D%B5 -->\n{body}\n\n<!-- wp id=b kind=goal state=open at=2030-04-01T09:03:00.000Z -->\n関係のない話\n\n"
    );
    let own = erased(&text, Erasing::Words(&words("秘密の鍵")));
    assert_eq!(spots(&own), [(4, 1), (7, 1), (8, 2), (9, 1)]);
    assert!(own.elsewhere, "旧い参照と番号");
    let (before, after) = (
        read(&text, &unquote).unwrap(),
        read(&own.text, &unquote).unwrap(),
    );
    assert_eq!(after.head["title"], "［消去］の\"題\"");
    assert_eq!(
        (&after.head["old"], &after.head["project"]),
        (&before.head["old"], &before.head["project"])
    );
    let [run, goal] = &after.records[..] else {
        panic!("記録の数が変わった");
    };
    assert_eq!(
        run.body(),
        "前、［消去］、後、［消去］\n<!-- wp ［消去］\n終わり"
    );
    assert_eq!(
        (&*run.fields["report"], &*run.fields["id"]),
        ("［消去］", "秘密の鍵")
    );
    assert_eq!(goal.body(), "関係のない話");
    for (own, was) in after.records.iter().zip(&before.records) {
        assert_eq!((own.start, own.end), (was.start, was.end));
    }
    // 消した報告の参照は、引かない
    let marks = sections(&own.text, &unquote).unwrap().all;
    assert!(
        marks
            .iter()
            .flat_map(|own| &own.marks)
            .all(|own| own.report.is_none())
    );
    // もう一度消しても、変わらない
    let again = erased(&own.text, Erasing::Words(&words("秘密の鍵")));
    assert_eq!((again.text, again.found), (own.text, vec![]));
}

/// 本文の全体か、行のかかる記録の本文だけを消す。題は残る
#[test]
fn bodies_are_erased_whole() {
    let record = |id, body: &str| {
        format!("<!-- wp id={id} kind=goal state=open at=2030-04-01T09:03:00.000Z -->\n{body}\n\n")
    };
    let text = format!(
        "{HEAD}{}{}{}",
        record("a", "一\n\n二"),
        record("b", ""),
        record("c", "三")
    );
    let whole = erased(&text, Erasing::Bodies(None));
    assert_eq!(spots(&whole), [(8, 1), (16, 1)]);
    assert_eq!(whole.found[0].old.as_deref(), Some("一\n\n二"));
    let bodies = |own: &Erased| {
        let read = read(&own.text, &unquote).unwrap();
        read.records
            .iter()
            .map(|own| own.body())
            .collect::<Vec<_>>()
    };
    assert_eq!(bodies(&whole), ["［消去］\n\n［消去］", "", "［消去］"]);
    assert!(whole.text.contains("秘密の鍵"));
    for (lines, expected) in [
        ((10, 10), vec![8]),
        ((15, 40), vec![16]),
        ((1, 6), vec![]),
        ((9, 15), vec![8, 16]),
    ] {
        let own = erased(&text, Erasing::Bodies(Some(lines)));
        assert_eq!(
            own.found.iter().map(|own| own.line).collect::<Vec<_>>(),
            expected,
            "{lines:?}"
        );
    }
}

/// 紛らわしい行を無作為に並べても、記録も行も動かず、消した文字列は本文と題に残らず、関係のない行は変わらない
#[test]
fn any_file_keeps_its_shape() {
    let mut seed = 7_u64;
    let mut roll = |most: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % most as u64).unwrap()
    };
    const PARTS: [&str; 12] = [
        "",
        "鍵",
        "鍵鍵",
        "<!-- ad 鍵",
        "\\<!-- wp x",
        "\\\\<!-- ad 鍵",
        "---",
        "鍵=1",
        "\\u9375",
        "%E9%8D%B5",
        "話",
        "<!-- ad seq=1 -->鍵",
    ];
    let secrets = ["鍵", "話\n鍵", "<!-- ad 鍵", "\\<!-- ad 鍵", "鍵=1"];
    let mut hits = 0;
    for round in 0..3000 {
        let mut text = String::from(HEAD);
        for seq in 1..=1 + roll(3) {
            text +=
                &format!("<!-- ad seq={seq} from=user at=2030-04-01T09:03:00.000Z peer=鍵 -->\n");
            for _ in 0..=roll(4) {
                let line = PARTS[roll(PARTS.len())];
                // 書く側の決まりのとおり、印に似た行の前に足す
                let like = line.trim_start_matches('\\').starts_with("<!-- ");
                text += &format!("{}{line}\n", if like { "\\" } else { "" });
            }
            text += "\n";
        }
        let secret = secrets[roll(secrets.len())];
        let words = words(secret);
        let own = erased(&text, Erasing::Words(&words));
        let (was, now) = (
            read(&text, &unquote).unwrap(),
            read(&own.text, &unquote).unwrap(),
        );
        assert_eq!(was.records.len(), now.records.len(), "{round}");
        for (was, now) in was.records.iter().zip(&now.records) {
            assert_eq!((was.start, was.end), (now.start, now.end), "{round}");
            assert_eq!(was.fields["seq"], now.fields["seq"]);
            assert!(
                !words.is_in(&now.body()) && !words.is_in(now.raw),
                "{round} {secret} {}",
                now.raw
            );
            if !words.is_in(&was.body()) && !words.is_in(was.raw) {
                assert_eq!(was.raw, now.raw, "{round}");
            }
            hits += usize::from(was.raw != now.raw);
        }
        assert_eq!(own.found.is_empty(), own.text == text, "{round}");
    }
    assert!(hits > 500, "{hits}");
}
