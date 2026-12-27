//! 文書の索引の試験。途中の停止、壊れた索引、新しい索引、鍵、消した所の上書き。

use kbp_rules::collection::{Class, Skipped};
use kbp_rules::ids::Ulid;
use kbp_rules::markdown::{Document, RULES_VERSION};
use sha2::{Digest, Sha256};

use super::*;
use crate::{File, Index, Renewed, even};

const COLLECTION: &str = "01QAP30VM0WSGZ9J9NX2JTGCT9";
const OLD: &str = "# 前の題\n\n要点Ａ。\n\n## 節\n前の本文\n";

fn collection() -> Ulid {
    Ulid::parse(COLLECTION).unwrap()
}

fn renew(index: &mut Index, commit: &str, removed: &[&str], files: &[(&str, &str)]) {
    let files = files.iter().map(|(path, text)| File {
        path: (*path).into(),
        blob: format!("{:x}", Sha256::digest(text)),
        class: Class::Design,
        text: (*text).into(),
        elsewhere: None,
        others: 0,
    });
    let files: Vec<_> = files.collect();
    let removed: Vec<String> = removed.iter().map(|own| (*own).into()).collect();
    let own = Renewed {
        commit: (commit, Time(1_000)),
        at: Time(2_000),
        indexing: "印",
        removed: &removed,
        files: &files,
        skipped: &[("大きい.md".into(), Skipped::TooLarge, None)],
        until: Instant::now() + Duration::from_secs(60),
    };
    assert!(index.renew(collection(), &own).unwrap());
    // 期限を過ぎていれば、何も当てない
    let late = Renewed {
        until: Instant::now(),
        commit: ("過ぎた", Time(1_000)),
        ..own
    };
    assert!(files.is_empty() || !index.renew(collection(), &late).unwrap());
}

/// 今ある索引を開き、一つの文書を入れ替え、一つを外し、一つを足す
pub fn child(store: &Store) {
    let mut index = store.index().unwrap().unwrap();
    renew(
        &mut index,
        "二",
        &["b.md"],
        &[("a.md", "# 後"), ("c.md", "")],
    );
}

fn index_of(root: &Path) -> PathBuf {
    folder(root).join("index.sqlite3")
}

/// 領域と、二つの文書のある索引
fn indexed(dir: &TempDir, name: &str) -> (PathBuf, Store) {
    let root = dir.join(name);
    let store = patient(&root);
    init(&store, GENERATION).unwrap();
    let mut index = store.index().unwrap().unwrap();
    assert!(!index.remade);
    renew(
        &mut index,
        "一",
        &[],
        &[("a.md", OLD), ("b.md", "本文だけ")],
    );
    drop(index);
    (root, store)
}

/// 索引の中身。行の番号は含めない
fn rows(root: &Path) -> Vec<String> {
    let conn = Connection::open(index_of(root)).unwrap();
    let sql = "SELECT concat_ws('|', path, class, title, summary, size, n, ifnull(depth, '-'),
                                ifnull(heading, '-'), first, last, s.body, e.body)
               FROM documents AS d LEFT JOIN sections AS s ON s.document = d.id
               LEFT JOIN evened AS e ON e.section = s.id ORDER BY path, n";
    let mut found = conn.prepare(sql).unwrap();
    let all = found.query_map([], |row| row.get(0)).unwrap();
    all.map(Result::unwrap).collect()
}

#[test]
fn a_document_is_kept_by_its_sections() {
    let dir = TempDir::new("index");
    let (root, store) = indexed(&dir, "root");
    let size = OLD.len();
    let expected = [
        format!(
            "a.md|design|前の題|要点Ａ。|{size}|1|1|前の題|1|4|# 前の題\n\n要点Ａ。\n\n|# 前の題\n\n要点a。\n\n"
        ),
        format!(
            "a.md|design|前の題|要点Ａ。|{size}|2|2|節|5|6|## 節\n前の本文\n|## 節\n前の本文\n"
        ),
        "b.md|design|b.md|本文だけ|12|1|-|-|1|1|本文だけ|本文だけ".into(),
    ];
    assert_eq!(rows(&root), expected);
    let own = &store.indexed().unwrap()[&collection()];
    assert_eq!(own.commit, Some(("一".into(), Time(1_000))));
    assert_eq!(
        (own.read_at, own.checked_at),
        (Some(Time(2_000)), Time(2_000))
    );
    assert_eq!(own.skipped, [("大きい.md".into(), Skipped::TooLarge, None)]);

    // KBP-17。読めなくても、確かめた日時と訳のほかは変わらない
    let mut index = store.index().unwrap().unwrap();
    index
        .checked(collection(), Time(3_000), Some("訳"), None)
        .unwrap();
    let after = &index.states().unwrap()[&collection()];
    assert_eq!(
        (after.read_at, after.checked_at),
        (Some(Time(2_000)), Time(3_000))
    );
    assert_eq!(
        (&after.commit, after.unread.as_deref()),
        (&own.commit, Some("訳"))
    );
    index
        .checked(collection(), Time(4_000), None, None)
        .unwrap();
    let after = &index.states().unwrap()[&collection()];
    assert_eq!((after.read_at, &after.unread), (Some(Time(4_000)), &None));
    assert_eq!(rows(&root), expected);
    // 外した取り込み元の行は、どの表にも残らない
    index.keep(&[].into()).unwrap();
    assert!(index.states().unwrap().is_empty());
    let conn = Connection::open(index_of(&root)).unwrap();
    for table in ["documents", "sections", "evened", "skipped", "index_state"] {
        let sql = format!("SELECT count(*) FROM {table}");
        assert_eq!(
            conn.query_one(&sql, [], |row| row.get::<_, u32>(0)),
            Ok(0),
            "{table}"
        );
    }
}

/// KBP-4。読み直しをどこで止めても、前のままか、全部が新しい。鍵は外れ、やり直せる。原本は変わらない
#[test]
fn kbp_4_a_renewal_stopped_anywhere_is_whole_or_absent() {
    let dir = TempDir::new("index-stop");
    for point in [
        "index:locked",
        "index:begun",
        "index:applied",
        "index:committed",
    ] {
        let (root, store) = indexed(&dir, &point.replace(':', "-"));
        let (before, original) = (rows(&root), fs::read(db(&root)).unwrap());
        let mut child = Process::start(&root, Some(point), Some(("index", "")));
        child.wait_for(REACHED);
        // 止まっている間も読め、書こうとすれば、待たずに返る
        assert_eq!(store.indexed().unwrap().len(), 1, "{point}");
        assert!(store.index().unwrap().is_none(), "{point}");
        child.kill();
        assert_eq!(rows(&root) == before, point != "index:committed", "{point}");
        super::index::child(&store);
        let now = rows(&root);
        assert_eq!(now.len(), 2, "{now:?}");
        assert!(
            now[0].starts_with("a.md|design|後||5|1|") && now[1].starts_with("c.md|design|c.md||0")
        );
        assert_eq!(fs::read(db(&root)).unwrap(), original, "{point}");
    }
}

/// 作る途中で止まった索引は、次に作り直す
#[test]
fn an_index_stopped_while_being_made_is_made_again() {
    let dir = TempDir::new("index-made");
    let root = dir.join("root");
    let store = patient(&root);
    init(&store, GENERATION).unwrap();
    let mut child = Process::start(&root, Some("index:made"), Some(("index", "")));
    child.wait_for(REACHED);
    child.kill();
    super::index::child(&store);
    assert_eq!(rows(&root).len(), 2);
}

/// 消すのは、壊れているか、前の形のときだけ
#[test]
fn only_a_broken_or_older_index_is_made_again() {
    let dir = TempDir::new("index-broken");
    let version = |root: &Path, own: i32| {
        let conn = Connection::open(index_of(root)).unwrap();
        conn.pragma_update(None, "user_version", own).unwrap();
    };
    for name in ["other", "older", "halved"] {
        let (root, store) = indexed(&dir, name);
        let own = fs::read(index_of(&root)).unwrap();
        match name {
            "other" => fs::write(index_of(&root), "別のもの").unwrap(),
            "older" => version(&root, 0),
            _ => fs::write(index_of(&root), &own[..own.len() / 2]).unwrap(),
        }
        let mut index = store.index().unwrap().unwrap();
        // 途中で切れたものは、開けても、読むと分かる
        if let Err(error) = index.states().and_then(|_| index.files(collection())) {
            assert!(matches!(error, StoreError::Damaged(_)), "{name}: {error}");
            index = index.remake().unwrap();
        }
        assert!(index.remade, "{name}");
        assert!(index.states().unwrap().is_empty(), "{name}");
        // 別の名前で残さない（KBP-21）
        drop(index);
        let left = fs::read_dir(folder(&root)).unwrap();
        let left = left.filter(|own| {
            let name = own.as_ref().unwrap().file_name();
            name.to_str().unwrap().starts_with("index")
        });
        assert_eq!(left.count(), 2, "{name}");
    }

    let (root, store) = indexed(&dir, "newer");
    version(&root, crate::index::INDEX_VERSION + 1);
    let before = fs::read(index_of(&root)).unwrap();
    for error in [store.index().err(), store.indexed().err()] {
        let error = error.unwrap();
        assert!(matches!(error, StoreError::Index(_)));
        assert!(error.to_string().contains("新しい kbp を使う"), "{error}");
    }
    assert_eq!(fs::read(index_of(&root)).unwrap(), before);

    // 開けないだけのものは、消さない
    let (root, store) = indexed(&dir, "folder");
    fs::remove_file(index_of(&root)).unwrap();
    fs::create_dir(index_of(&root)).unwrap();
    assert!(matches!(store.index().err(), Some(StoreError::Index(_))));
    assert!(index_of(&root).is_dir());
}

/// KBP-21。外した文書の文字は、索引のファイルに残らない
#[test]
fn kbp_21_a_removed_document_leaves_no_text() {
    let dir = TempDir::new("index-erased");
    let (root, store) = indexed(&dir, "root");
    let held = || {
        let all = fs::read_dir(folder(&root)).unwrap();
        let all = all.map(|own| fs::read(own.unwrap().path()).unwrap_or_default());
        all.filter(|own| own.windows(12).any(|own| own == "前の本文".as_bytes()))
            .count()
    };
    assert_eq!(held(), 1);
    let mut index = store.index().unwrap().unwrap();
    renew(&mut index, "二", &["a.md"], &[]);
    drop(index);
    assert_eq!(held(), 0);
}

/// 分け方かそろえ方を変えたら、[`RULES_VERSION`] を上げ、ここも直す。上げないと、前の索引が残る
#[test]
fn a_change_of_the_section_rules_raises_their_version() {
    let sample = "\u{feff}---\ntitle: 設定の題\n---\n前の文\n\n#  題 `a` ##\n- 項目\n\n初めの　段落\n続き\n\n\
                  ```\n# 中\n```\n<!--\n# 中\n-->\n   ## C#\n下線\n===\n| 表 |\n|---|\n#### 深い\r\n";
    let own = format!("{:?}{}", Document::parse(sample), even("Ａｂ㌔ｶﾞ\u{3000}İ"));
    let hash = format!("{:x}", Sha256::digest(own));
    assert_eq!((RULES_VERSION, &hash[..16]), (2, "5f8bd5f30a3490a4"));
}

/// 速くそろえても、答えは同じ
#[test]
fn evening_in_parts_gives_the_same_text() {
    let pool =
        "aA~Ａ1か\u{3099}\u{309a}ｶﾞ㌔、。「」\n\r Σσ\u{301}é漢々ーハﾟ\u{1100}\u{1161}가\u{11a8}";
    let pool: Vec<char> = pool.chars().collect();
    let mut dice = super::scopes::dice(7);
    for _ in 0..3000 {
        let text: String = (0..dice(12))
            .map(|_| pool[dice(pool.len() as u32) as usize])
            .collect();
        assert_eq!(crate::search::evened(&text), even(&text), "{text:?}");
    }
}

/// 節の多い一つの文書でも、期限を過ぎれば、途中でやめて、前の索引を残す
#[test]
fn a_deadline_is_kept_within_one_file() {
    let dir = TempDir::new("deadline");
    let (root, store) = indexed(&dir, "root");
    let before = rows(&root);
    let mut index = store.index().unwrap().unwrap();
    let file = File {
        path: "a.md".into(),
        blob: "二".into(),
        class: Class::Design,
        text: "#\n".repeat(200_000),
        elsewhere: None,
        others: 0,
    };
    let own = Renewed {
        commit: ("二", Time(1_000)),
        at: Time(2_000),
        indexing: "印",
        removed: &[],
        files: &[file],
        skipped: &[],
        until: Instant::now() + Duration::from_millis(50),
    };
    assert!(!index.renew(collection(), &own).unwrap());
    drop(index);
    assert_eq!(rows(&root), before);
}
