//! 本文を消す試験。残りを探す道具は、消去のコードと別に、ここに書く。

use std::collections::BTreeSet;

use kbp_rules::change::{Operation, Request};
use kbp_rules::ids::Ulid;
use kbp_rules::objects::Obj;
use kbp_rules::reason::Reason;
use kbp_rules::visibility::Reader;
use unicode_normalization::UnicodeNormalization;

use super::change::{OP, fresh, id, init, owner, request};
use super::restore::back_up;
use super::scopes::rows;
use super::*;
use crate::{ChangeError, Redacted, Redacting, words};

/// 架空の秘密
pub const SECRET: &str = "ひみつの合言葉-甲乙";

pub fn asked(op: Ulid) -> Request {
    let mut own = request(Operation::Redact, Some(owner()));
    (own.op, own.given.reader_arg) = (op, Some(Reader::Human));
    own
}

pub fn redact_as(store: &Store, op: Ulid, secret: &str) -> Result<Redacted, ChangeError> {
    let words = words(secret).unwrap();
    let what = Redacting::Words {
        words: &words,
        count: None,
    };
    store.redact(&asked(op), &what, Some("貼り間違えた"))
}

pub fn redact(store: &Store, secret: &str) -> Redacted {
    let own = redact_as(store, fresh(), secret).unwrap();
    assert_eq!(own.remaining, Vec::<String>::new());
    own
}

pub fn refused(own: Result<Redacted, ChangeError>) -> Reason {
    match own {
        Err(ChangeError::Refused(own)) => own.reason,
        other => panic!("{other:?}"),
    }
}

/// 領域をここに作り、`body` を投入する
pub fn started(dir: &TempDir, name: &str, body: &str) -> (Store, PathBuf) {
    let root = dir.join(name);
    let store = patient(&root);
    init(&store, GENERATION).unwrap();
    entry::put(&store, fresh(), body).unwrap();
    (store, root)
}

/// 秘密の、思い付く限りの書き方
fn spellings(secret: &str) -> BTreeSet<Vec<u8>> {
    let mut all = BTreeSet::new();
    let forms = [
        secret.to_owned(),
        secret.nfc().collect(),
        secret.nfd().collect(),
    ];
    for own in forms {
        for own in [own.clone(), own.replace('\n', "\r\n")] {
            let quoted = serde_json::to_string(&own).unwrap();
            all.insert(quoted[1..quoted.len() - 1].into());
            for upper in [false, true] {
                let case = |own: String| if upper { own.to_uppercase() } else { own };
                let units = own.encode_utf16();
                let units = units.map(|own| format!("\\u{}", case(format!("{own:04x}"))));
                all.insert(units.collect::<String>().into());
                let bytes = own
                    .bytes()
                    .map(|own| format!("%{}", case(format!("{own:02x}"))));
                all.insert(bytes.collect::<String>().into());
            }
            all.insert(own.nfkc().collect::<String>().to_lowercase().into());
            all.insert(own.into());
        }
    }
    all
}

/// `root` の中で、秘密がバイトの並びとして残っているファイル
pub fn left_in(root: &Path, secret: &str) -> Vec<String> {
    let all = spellings(secret).into_iter();
    let all: Vec<_> = all.map(|own| String::from_utf8(own).unwrap()).collect();
    // 文字でないバイトは、置き換わるだけで、前後の文字は残る
    let holds = |bytes: &[u8]| {
        let text = String::from_utf8_lossy(bytes);
        all.iter().any(|own| text.contains(own))
    };
    let mut found: Vec<_> = contents(root)
        .into_iter()
        .filter(|own| holds(&own.1))
        .map(|own| own.0)
        .collect();
    found.sort();
    found
}

fn bodies(store: &Store) -> Vec<String> {
    rows(
        store,
        "SELECT body FROM texts WHERE field = 'body' ORDER BY id",
    )
}

/// 投入と、その控えから消すと、どのファイルにも残らない。秘密でない所は残る
#[test]
fn kbp_21_erased_text_is_left_in_no_file() {
    let dir = TempDir::new("redact-simple");
    let (store, root) = started(&dir, "root", &format!("前の話、{SECRET}、後の話"));
    back_up(&store, None);
    entry::put(&store, fresh(), "関係のない話").unwrap();
    back_up(&store, None);
    assert!(left_in(&root, SECRET).len() >= 3, "道具が見つけられるか");
    let own = redact(&store, SECRET);
    assert_eq!(left_in(&root, SECRET), Vec::<String>::new());
    assert!(own.erased && !own.elsewhere && !own.lost);
    let found: Vec<_> = own
        .found
        .iter()
        .map(|own| (own.field.name(), own.count))
        .collect();
    assert_eq!((found, own.backups), (vec![("body", 1)], 2));
    assert_eq!(bodies(&store), ["前の話、［消去］、後の話", "関係のない話"]);
    let told = "SELECT kind || ' ' || obj FROM events WHERE kind = 'redacted'";
    assert_eq!(
        rows(&store, told),
        [format!("redacted {}", own.found[0].obj)]
    );
    let revs = "SELECT CAST(rev AS TEXT) FROM entries ORDER BY id";
    assert_eq!(rows(&store, revs), ["2", "1"]);
    let after: Vec<Obj> = own.found.iter().map(|own| own.obj).collect();
    assert_eq!(after.len(), 1);
    for own in store.backups().unwrap() {
        assert_eq!(store.problems_of(&own.path).unwrap(), []);
    }
}

/// 改行、JSON、パーセント符号、まとめた形と分けた形の、どの書き方でも消える。改行と、ほかの所の書き方は残る
#[test]
fn kbp_21_every_spelling_is_erased() {
    let dir = TempDir::new("redact-spellings");
    let secret = "1行目の\"が\"\n2行目é";
    let all = spellings(secret);
    let all: Vec<_> = all
        .into_iter()
        .map(|own| String::from_utf8(own).unwrap())
        .collect();
    // 全角と半角、大文字と小文字は区別するので、索引でそろえた形は、ここでは除く
    let all: Vec<_> = all
        .iter()
        .filter(|own| **own != secret.to_uppercase())
        .collect();
    let body: String = all
        .iter()
        .map(|own| format!("a%20\\n「{own}」\r\n"))
        .collect();
    let (store, root) = started(&dir, "root", &body);
    let own = redact(&store, &format!("\u{feff}{secret}\r\n\n"));
    assert_eq!(own.found[0].count, all.len() as u64);
    assert_eq!(left_in(&root, secret), Vec::<String>::new());
    let left = bodies(&store).remove(0);
    for (line, was) in left.split("\r\n").zip(body.split("\r\n")) {
        let kept = was.is_empty() || line.starts_with("a%20\\n") || line.starts_with("［消去］");
        assert!(kept, "{was} → {line}");
    }
    let lines = |own: &str| own.matches('\n').count();
    assert_eq!(lines(&left), lines(&body));
}

/// 消した跡がつながっても、同じ文字列は残らない。短いもの、跡の一部、件数の違いは、消さずに断る
#[test]
fn kbp_21_short_words_need_their_count() {
    let dir = TempDir::new("redact-count");
    let (store, _) = started(&dir, "root", "1234、99、1234");
    for bad in ["", "\n", "消", "］", "［消去］\n［消去］"] {
        assert!(words(bad).is_none(), "{bad}");
    }
    let ask = |secret, count, reason| {
        let words = words(secret).unwrap();
        let what = Redacting::Words {
            words: &words,
            count,
        };
        store.redact(&asked(fresh()), &what, Some(reason))
    };
    for (secret, count) in [("1234", None), ("1234", Some(1)), ("99", None)] {
        let expected = if secret == "99" { 1 } else { 2 };
        let own = ask(secret, count, "数字");
        assert_eq!(own, Err(ChangeError::Unconfirmed(expected)));
    }
    assert_eq!(
        refused(ask("1234", Some(2), "1234を消す")),
        Reason::ReasonHoldsIt
    );
    assert_eq!(bodies(&store), ["1234、99、1234"]);
    // 日時や照合値の数字に当たっても、残っているとは数えない
    let own = ask("1234", Some(2), "数字").unwrap();
    assert_eq!(
        (own.remaining.len(), bodies(&store)),
        (0, vec!["［消去］、99、［消去］".into()])
    );
}

/// 人が本人として、読む相手を人にしたときだけ行える。あるかを探すより先に断る
#[test]
fn kbp_2_only_a_person_can_redact() {
    let dir = TempDir::new("redact-person");
    let (store, _) = started(&dir, "root", SECRET);
    let words = words(SECRET).unwrap();
    let what = Redacting::Words {
        words: &words,
        count: None,
    };
    let mut narrowed = asked(fresh());
    narrowed.given.reader_arg = Some(Reader::AnyAi);
    let claude = kbp_rules::visibility::Provider::new("claude").unwrap();
    let mut ai = asked(fresh());
    ai.given.reader_env = Some(Reader::Provider(claude));
    ai.given.reader_arg = None;
    for own in [narrowed, ai] {
        let why = Reason::RedactNeedsPerson;
        assert_eq!(refused(store.redact(&own, &what, None)), why);
        assert_eq!(refused(store.look_to_redact(&own, &what)), why);
    }
    let own = store.look_to_redact(&asked(fresh()), &what).unwrap();
    assert_eq!((own.found[0].count, own.erased), (1, false));
    assert_eq!(bodies(&store), [SECRET]);
}

pub fn child(store: &Store) {
    println!("result={:?}", redact_as(store, id(OP), SECRET).is_ok());
}

/// 秘密のある投入、二つの控え、索引
fn prepared(dir: &TempDir) -> PathBuf {
    let (store, root) = started(dir, "base", &format!("前、{SECRET}、後"));
    back_up(&store, None);
    entry::put(&store, fresh(), "関係のない話").unwrap();
    back_up(&store, None);
    fake_index(&store, SECRET);
    root
}

/// 秘密の入った索引を作る
fn fake_index(store: &Store, secret: &str) {
    drop(store.index().unwrap().unwrap());
    let conn = Connection::open(store.backups.with_file_name("index.sqlite3")).unwrap();
    let sql = "INSERT INTO documents(collection, path, blob, class, title, summary, size, others)
               VALUES ('a', 'b', 'c', 'd', ?1, 'e', 1, 0)";
    conn.execute(sql, [secret]).unwrap();
}

/// 前半は、確定の前と直後と、控えを直す間。後半は、その後の片付け
const STOPS: [&str; 12] = [
    "note:written",
    "note:synced",
    "redact:noted",
    "redact:committed",
    "redact:said",
    "redact:copying",
    "redact:rewritten",
    "redact:backup",
    "redact:index",
    "redact:packed",
    "redact:truncated",
    "redact:done",
];

/// どの所で止まっても、`next` で終わる。確定の前に止まれば何も変わらず、送り直すと消える
fn stopped_then(name: &str, points: &[&'static str], next: fn(&Store)) {
    let dir = TempDir::new(name);
    let base = prepared(&dir);
    let restores = name.ends_with("restore");
    std::thread::scope(|scope| {
        for &point in points {
            let root = dir.join(point.replace(':', "-"));
            copy_to(&base, &root);
            scope.spawn(move || {
                let mut child = Process::start(&root, Some(point), Some(("redact", "")));
                child.wait_for(REACHED);
                child.kill();
                let store = patient(&root);
                let begun = ["note:written", "note:synced", "redact:noted"].contains(&point);
                let body = bodies(&store).remove(0);
                assert_eq!(body == format!("前、{SECRET}、後"), begun, "{point}");
                if !begun {
                    let shown = store.documents().map(|own| own.is_some());
                    assert_ne!(shown, Ok(true), "{point}: 索引を読めた");
                }
                next(&store);
                if !begun {
                    assert_eq!(left_in(&root, SECRET), Vec::<String>::new(), "{point}");
                }
                let own = redact_as(&store, id(OP), SECRET).unwrap();
                assert!(own.erased && own.remaining.is_empty(), "{point}");
                // 確定しなかった行も、戻すときに当てるので、結果のない消去になる
                assert_eq!(own.lost, begun && restores, "{point}");
                let found = own.found.first().map(|own| own.count);
                assert_eq!(found, (!own.lost).then_some(1), "{point}");
                assert_eq!(left_in(&root, SECRET), Vec::<String>::new(), "{point}");
                let whole = if own.lost {
                    "［消去］"
                } else {
                    "前、［消去］、後"
                };
                assert_eq!(bodies(&store)[0], whole, "{point}");
                let told = "SELECT obj FROM events WHERE kind = 'redacted'";
                assert_eq!(rows(&store, told).len(), 1, "{point}");
            });
        }
    });
}

fn a_change(store: &Store) {
    entry::put(store, fresh(), "次の話").unwrap();
}

#[test]
fn kbp_21_stopped_early_a_change_finishes() {
    stopped_then("early-redact-then-change", &STOPS[..6], a_change);
}

#[test]
fn kbp_21_stopped_late_a_change_finishes() {
    stopped_then("late-redact-then-change", &STOPS[6..], a_change);
}

fn another_redaction(store: &Store) {
    redact(store, "まったく別の文字列");
}

#[test]
fn kbp_21_stopped_early_another_redaction_finishes() {
    stopped_then("early-redact-then-redact", &STOPS[..6], another_redaction);
}

#[test]
fn kbp_21_stopped_late_another_redaction_finishes() {
    stopped_then("late-redact-then-redact", &STOPS[6..], another_redaction);
}

fn the_same_redaction(store: &Store) {
    redact_as(store, id(OP), SECRET).unwrap();
}

#[test]
fn kbp_21_stopped_early_the_same_redaction_finishes() {
    stopped_then("early-redact-again", &STOPS[..6], the_same_redaction);
}

#[test]
fn kbp_21_stopped_late_the_same_redaction_finishes() {
    stopped_then("late-redact-again", &STOPS[6..], the_same_redaction);
}

/// DBが読めなくなった後、`own` の控えから戻す
fn ruined(root: &Path, store: &Store, own: &crate::Backup) {
    super::restore::ruin(root, 1);
    super::restore::again(store, own);
}

fn written(store: &Store) -> Option<Reason> {
    entry::put(store, fresh(), &format!("後から、{SECRET}")).unwrap();
    match redact_as(store, id(OP), SECRET) {
        Err(ChangeError::Refused(own)) => Some(own.reason),
        Ok(_) => None,
        other => panic!("{other:?}"),
    }
}

/// 済んだ消去の送り直しは、最初の返事を返す。後から同じ文字列を書いていれば、断って、何も消さない
#[test]
fn kbp_5_a_finished_redaction_is_not_done_again() {
    let dir = TempDir::new("redact-finished");
    for (n, secret) in [SECRET, "どこにもない文字列"].into_iter().enumerate() {
        let (store, _) = started(&dir, &n.to_string(), SECRET);
        let first = redact_as(&store, id(OP), secret).unwrap();
        assert_eq!((first.found.len(), first.erased), (1 - n, n == 0));
        assert_eq!(redact_as(&store, id(OP), secret).unwrap(), first);
        // 違う文字列でも、どこにもなければ、最初の返事
        assert_eq!(
            redact_as(&store, id(OP), "別の、ない文字列").unwrap(),
            first
        );
        entry::put(&store, fresh(), &format!("後から、{secret}")).unwrap();
        assert_eq!(
            refused(redact_as(&store, id(OP), secret)),
            Reason::WrittenAgain
        );
        assert!(bodies(&store)[1].contains(secret));
        // 理由が違えば、別の内容
        let words = words("別の、ない文字列").unwrap();
        let what = Redacting::Words {
            words: &words,
            count: None,
        };
        assert_eq!(
            refused(store.redact(&asked(id(OP)), &what, None)),
            Reason::OpMismatch
        );
    }
}

/// 済んだ行だけが残れば（DBが読めなくなった）、最初の返事を返し、後から書いた文章を消さない
#[test]
fn kbp_5_the_record_answers_when_the_database_was_lost() {
    let dir = TempDir::new("redact-noted");
    let (store, root) = started(&dir, "root", SECRET);
    let old = back_up(&store, None);
    let first = redact_as(&store, id(OP), SECRET).unwrap();
    ruined(&root, &store, &old);
    let again = redact_as(&store, id(OP), SECRET).unwrap();
    assert_eq!(
        (again.found, again.erased, again.lost),
        (first.found, true, false)
    );
    assert_eq!(written(&store), Some(Reason::WrittenAgain));
    assert!(bodies(&store)[1].contains(SECRET));
}

/// 確定した直後に止まり、DBも読めなくなれば、結果は失われている。空の項目を「なかった」と読ませず、後から書いた
/// 文章を消さない。何度送り直しても、もう一度戻しても、同じに答える
#[test]
fn kbp_5_a_lost_result_is_told() {
    let dir = TempDir::new("redact-lost");
    for later in [false, true] {
        let (store, root) = started(&dir, &format!("{later}"), &format!("前、{SECRET}"));
        let old = back_up(&store, None);
        let mut child = Process::start(&root, Some("redact:committed"), Some(("redact", "")));
        child.wait_for(REACHED);
        child.kill();
        ruined(&root, &store, &old);
        let left = left_in(&root, SECRET);
        assert!(
            left.iter().all(|own| own.starts_with("backups/broken-")),
            "{left:?}"
        );
        if later {
            assert_eq!(written(&store), Some(Reason::WrittenAgain));
            assert!(bodies(&store)[1].contains(SECRET));
            continue;
        }
        for round in 0..3 {
            let own = redact_as(&store, id(OP), SECRET).unwrap();
            assert_eq!(
                (own.lost, own.erased, own.found.len()),
                (true, true, 0),
                "{round}"
            );
            if round == 1 {
                ruined(&root, &store, &old);
            }
        }
        assert_eq!(written(&store), Some(Reason::WrittenAgain));
    }
}

/// 確定する前に止まったら、消し始めた文章に残っていれば消す。違う文字列なら0件、ほかの所だけにあれば断る
#[test]
fn kbp_5_an_unfinished_redaction_is_judged_by_what_it_began() {
    let dir = TempDir::new("redact-begun");
    let base = started(&dir, "base", &format!("前、{SECRET}")).1;
    for (n, secret) in [SECRET, "ない文字列", "後の秘密の話"]
        .into_iter()
        .enumerate()
    {
        let root = dir.join(n.to_string());
        copy_to(&base, &root);
        let mut child = Process::start(&root, Some("redact:noted"), Some(("redact", "")));
        child.wait_for(REACHED);
        child.kill();
        let store = patient(&root);
        entry::put(&store, fresh(), "後の秘密の話").unwrap();
        let own = redact_as(&store, id(OP), secret);
        match n {
            0 => assert_eq!(own.unwrap().found.len(), 1),
            1 => assert!(own.is_ok_and(|own| !own.lost && own.found.is_empty())),
            _ => assert_eq!(refused(own), Reason::WrittenAgain),
        }
        assert_eq!(bodies(&store)[1], "後の秘密の話");
    }
}

/// 控えの中だけにある文章も、一覧に出して消す。使用中の控えがあれば、何も変えずに断る
#[test]
fn kbp_21_text_only_in_a_backup_is_erased() {
    let dir = TempDir::new("redact-backup");
    let (store, root) = started(&dir, "root", "最初の話");
    let empty = back_up(&store, None);
    entry::put(&store, fresh(), SECRET).unwrap();
    back_up(&store, None);
    super::restore::again(&store, &empty);
    assert_eq!(bodies(&store).len(), 1);
    let own = redact(&store, SECRET);
    // 戻す前の内容の控えも含む
    assert_eq!((own.found.len(), own.backups), (1, 2));
    assert_eq!(left_in(&root, SECRET), Vec::<String>::new());
    let told = "SELECT obj FROM events WHERE kind = 'redacted'";
    assert_eq!(rows(&store, told), [own.found[0].obj.to_string()]);
}

/// 直せない控え、移したDB、人が置いたファイルは、消せたことにせず、場所を示す。WALを空にできなければ、済んだとしない
#[test]
fn kbp_21_what_cannot_be_erased_is_shown() {
    let dir = TempDir::new("redact-outside");
    let (store, root) = started(&dir, "root", SECRET);
    let old = back_up(&store, None);
    let outside = dir.join("外");
    fs::create_dir(&outside).unwrap();
    back_up(&store, Some(&outside));
    fs::create_dir(store.backups.join("broken-20300101-0000")).unwrap();
    fs::write(store.backups.join("手元の写し.txt"), SECRET).unwrap();
    // 表の中身だけを壊す
    let conn = Connection::open(&old.path).unwrap();
    conn.execute_batch(
        "PRAGMA foreign_keys = OFF; DROP TRIGGER operations_kept; DELETE FROM operations;",
    )
    .unwrap();
    drop(conn);
    let held = reader(&root);
    held.execute_batch("BEGIN; SELECT * FROM texts;").unwrap();
    let short = super::store(&root, Duration::from_millis(50));
    let own = redact_as(&short, id(OP), SECRET).unwrap();
    assert!(
        own.erased
            && own
                .remaining
                .iter()
                .any(|own| own.starts_with("kbp.sqlite3")),
        "{own:?}"
    );
    drop(held);
    let own = redact_as(&store, id(OP), SECRET).unwrap();
    assert_eq!(own.remaining, Vec::<String>::new());
    let kinds: BTreeSet<_> = own.outside.iter().map(|own| own.kind.name()).collect();
    assert_eq!(
        kinds,
        ["backup_copy", "broken", "source"].into(),
        "{:?}",
        own.outside
    );
    let count = |kind| {
        own.outside
            .iter()
            .filter(|own| own.kind.name() == kind)
            .count()
    };
    assert_eq!((count("backup_copy"), count("broken")), (2, 2));
    let name = old.path.file_name().unwrap().to_str().unwrap().to_owned();
    let left = [format!("backups/{name}"), "backups/手元の写し.txt".into()];
    assert_eq!(left_in(&root, SECRET), left);
}

/// `part` を消す。`stops` なら、確定した直後に落ちる。扱えない所に当たるなどで、断られれば偽
pub fn part(store: &Store, part: &str, stops: bool) -> bool {
    let words = words(part).unwrap();
    let ask = |count| {
        let what = Redacting::Words {
            words: &words,
            count,
        };
        store.redact(&asked(fresh()), &what, None)
    };
    // 短くなくても、件数が違えば、消さずに今の件数を返す
    let Err(ChangeError::Unconfirmed(count)) = ask(Some(u64::MAX)) else {
        return false;
    };
    if !stops || !crash_at("redact:committed", || drop(ask(Some(count)))) {
        let own = ask(Some(count)).unwrap();
        assert!(own.erased, "{own:?}");
    }
    true
}

fn a_restore(store: &Store) {
    let last = store.backups().unwrap().pop().unwrap();
    super::restore::again(store, &last);
}

#[test]
fn kbp_21_stopped_early_a_restore_finishes() {
    stopped_then("early-redact-then-restore", &STOPS[..6], a_restore);
}

#[test]
fn kbp_21_stopped_late_a_restore_finishes() {
    stopped_then("late-redact-then-restore", &STOPS[6..], a_restore);
}

/// どの所で止まり、DBも読めなくなっても、控えから戻せば終わる。確定の前に止まった分も、記録にあれば消える
fn stopped_and_ruined(name: &str, points: &[&'static str]) {
    let dir = TempDir::new(name);
    let base = prepared(&dir);
    std::thread::scope(|scope| {
        for &point in points {
            let root = dir.join(point.replace(':', "-"));
            copy_to(&base, &root);
            scope.spawn(move || {
                let mut child = Process::start(&root, Some(point), Some(("redact", "")));
                child.wait_for(REACHED);
                child.kill();
                let store = patient(&root);
                let last = store.backups().unwrap().pop().unwrap();
                ruined(&root, &store, &last);
                let left = left_in(&root, SECRET);
                let moved = left.iter().all(|own| own.starts_with("backups/broken-"));
                assert!(moved, "{point}: {left:?}");
                let own = redact_as(&store, id(OP), SECRET).unwrap();
                assert!(own.erased && own.remaining.is_empty(), "{point}");
                // 済んだ行がなければ、結果は失われている
                let unsaid = [
                    "note:written",
                    "note:synced",
                    "redact:noted",
                    "redact:committed",
                ];
                assert_eq!(own.lost, unsaid.contains(&point), "{point}");
                let told = "SELECT obj FROM events WHERE kind = 'redacted'";
                assert_eq!(rows(&store, told).len(), 1, "{point}");
                // 直し終えた控えなら、秘密でない所も残る
                let body = bodies(&store).remove(0);
                let whole = ["前、［消去］、後", "［消去］"].contains(&&*body);
                assert!(whole, "{point}: {body}");
            });
        }
    });
}

#[test]
fn kbp_34_stopped_early_and_ruined_a_restore_finishes() {
    stopped_and_ruined("redact-ruined-early", &STOPS[..6]);
}

#[test]
fn kbp_34_stopped_late_and_ruined_a_restore_finishes() {
    stopped_and_ruined("redact-ruined-late", &STOPS[6..]);
}

/// 戻す操作が、消し直した後の片付けの途中で止まっても、送り直せば終わり、消した文章はどこにも残らない
#[test]
fn kbp_34_a_restore_stopped_while_clearing_finishes() {
    let dir = TempDir::new("redact-clearing");
    let (store, base) = started(&dir, "base", &format!("前、{SECRET}、後"));
    let outside = dir.join("外");
    fs::create_dir(&outside).unwrap();
    // ほかの場所の控えは直らないので、戻すと、消し直すことになる
    let copy = back_up(&store, Some(&outside));
    redact(&store, SECRET);
    fake_index(&store, SECRET);
    drop(store);
    let points = [
        "redact:backup",
        "redact:index",
        "redact:packed",
        "redact:truncated",
    ];
    std::thread::scope(|scope| {
        for point in points {
            let root = dir.join(point.replace(':', "-"));
            copy_to(&base, &root);
            let copy = &copy;
            scope.spawn(move || {
                let task = format!("file:{}", copy.path.display());
                let mut child = Process::start(&root, Some(point), Some(("restore", &task)));
                child.wait_for(REACHED);
                child.kill();
                let store = patient(&root);
                let unpacked = "SELECT what FROM unpacked";
                assert!(!rows(&store, unpacked).is_empty(), "{point}");
                let which = crate::Which::File(&copy.path);
                super::restore::restore(&store, Ulid::from_bits(1), which, false).unwrap();
                assert_eq!(rows(&store, unpacked), Vec::<String>::new(), "{point}");
                assert_eq!(left_in(&root, SECRET), Vec::<String>::new(), "{point}");
                assert_eq!(bodies(&store), ["前、［消去］、後"], "{point}");
                let told = "SELECT obj FROM events WHERE kind = 'redacted'";
                assert_eq!(rows(&store, told).len(), 1, "{point}");
            });
        }
    });
}

/// 戻す操作と消去を重ねて走らせても、消した文章は、どれも戻らない
#[test]
fn kbp_34_erasing_while_restoring_brings_nothing_back() {
    let secrets = ["架空の鍵の一つ目", "架空の印の二つ目"];
    let dir = TempDir::new("redact-beside");
    let (store, root) = started(&dir, "root", &format!("前、{}、後", secrets[0]));
    entry::put(&store, fresh(), &format!("前、{}、後", secrets[1])).unwrap();
    let outside = dir.join("外");
    fs::create_dir(&outside).unwrap();
    let copy = back_up(&store, Some(&outside));
    let restored = || {
        let which = crate::Which::File(&copy.path);
        super::restore::restore(&patient(&root), fresh(), which, false).unwrap();
    };
    for (at, secret) in secrets.into_iter().enumerate() {
        let erase = || {
            let own = redact_as(&patient(&root), fresh(), secret);
            assert!(own.unwrap().erased, "{secret}");
        };
        // 片方が走り出してから、もう片方を始める。順番は、回ごとに入れ替える
        let mut both: [&(dyn Fn() + Sync); 2] = [&restored, &erase];
        both.rotate_left(at % 2);
        std::thread::scope(|scope| {
            scope.spawn(both[0]);
            std::thread::sleep(Duration::from_millis(30));
            both[1]();
        });
        assert_eq!(left_in(&root, secret), Vec::<String>::new(), "{secret}");
    }
    restored();
    for secret in secrets {
        assert_eq!(left_in(&root, secret), Vec::<String>::new(), "{secret}");
    }
    assert_eq!(bodies(&store), ["前、［消去］、後"; 2]);
}

/// 作る前、消す前、消した後の、どの控えから何度戻しても、消した文字列は戻らず、秘密でない所は残る。`redacted` は、
/// 元の操作で一度だけ出る
fn from_any_backup(name: &str, broken: bool) {
    let dir = TempDir::new(name);
    let root = dir.join("root");
    let store = patient(&root);
    init(&store, GENERATION).unwrap();
    let outside = dir.join("外");
    fs::create_dir(&outside).unwrap();
    let mut all = vec![back_up(&store, None)];
    entry::put(&store, fresh(), &format!("前、{SECRET}、後")).unwrap();
    all.push(back_up(&store, None));
    let copy = back_up(&store, Some(&outside));
    let first = redact_as(&store, id(OP), SECRET).unwrap();
    all.push(back_up(&store, None));
    entry::put(&store, fresh(), "後の話").unwrap();
    all.push(back_up(&store, None));
    for (n, at) in [0, 3, 1, 2, 0, 1].into_iter().enumerate() {
        match broken {
            true => ruined(&root, &store, &all[at]),
            false => _ = super::restore::again(&store, &all[at]),
        }
        let body = bodies(&store);
        assert_eq!(body.len(), [0, 1, 1, 2][at], "{at}");
        assert!(
            body.first().is_none_or(|own| own == "前、［消去］、後"),
            "{at}: {body:?}"
        );
        let told = "SELECT op_id || ' ' || obj FROM events WHERE kind = 'redacted'";
        assert_eq!(
            rows(&store, told),
            [format!("{OP} {}", first.found[0].obj)],
            "{at}"
        );
        assert_eq!(left_in(&root, SECRET), Vec::<String>::new(), "{at}");
        if n < 4 {
            continue;
        }
        let own = redact_as(&store, id(OP), SECRET).unwrap();
        assert_eq!(
            (&own.found, own.erased, own.lost),
            (&first.found, true, false),
            "{at}"
        );
    }
    // ほかの場所の控えは直っていないが、戻すときに当て直す
    let which = crate::Which::File(&copy.path);
    super::restore::restore(&store, fresh(), which, false).unwrap();
    assert!(!bodies(&store)[0].contains(SECRET));
    assert_eq!(left_in(&root, SECRET), Vec::<String>::new());
}

#[test]
fn kbp_34_no_backup_brings_erased_text_back() {
    from_any_backup("redact-again", false);
}

#[test]
fn kbp_34_no_backup_brings_erased_text_back_after_a_loss() {
    from_any_backup("redact-again-ruined", true);
}

/// 採用した変更案と、できた知識を作る。どの文章にも「目印」が入り、根拠には「新しいの抜粋」がある
fn adopted(dir: &TempDir) -> (Store, PathBuf, Obj, Obj) {
    let root = made(dir, "root");
    let store = patient(&root);
    let plan = super::proposal::whole(&store);
    back_up(&store, None);
    super::proposal::accept(&store, plan, fresh()).unwrap();
    let made = "SELECT 'kbp:knowledge/' || knowledge || '@' || made FROM decisions";
    let made = Obj::parse(&rows(&store, made)[0]).unwrap();
    (store, root, plan, made)
}

/// 対象で消すと、同じ知識の変更案にある同じ文も一緒に消え、題と語は残る。片方だけを消すと、もう片方に残るため
#[test]
fn kbp_21_a_target_is_erased_with_its_proposal() {
    let dir = TempDir::new("redact-target");
    let (store, _, plan, made) = adopted(&dir);
    let ask = |what: &Redacting, reason| store.redact(&asked(fresh()), what, reason);
    let odd = Obj::new(made.kind(), made.id(), Some(9)).unwrap();
    assert_eq!(
        refused(ask(&Redacting::Target(odd, None), None)),
        Reason::NothingToRedact
    );
    let what = Redacting::Target(made, None);
    let why = Some("目印の要点が要らない");
    assert_eq!(refused(ask(&what, why)), Reason::ReasonHoldsIt);
    let own = ask(&what, Some("要らない")).unwrap();
    let hit: BTreeSet<Obj> = own.found.iter().map(|own| own.obj).collect();
    assert_eq!(hit, [plan, made].into());
    for obj in [plan, made] {
        let sql = |filter: &str| {
            format!("SELECT DISTINCT field FROM texts WHERE obj = '{obj}' AND {filter} ORDER BY 1")
        };
        let erased = rows(&store, &sql("body GLOB '［消去］*'"));
        let fields = "applies_when,body,checked_scope,env_note,exception,not_when,summary";
        assert_eq!(erased.join(","), fields, "{obj}");
        let left = rows(&store, &sql("instr(body, '目印') > 0"));
        assert!(
            left.contains(&"title".into()) && left.contains(&"topic".into()),
            "{left:?}"
        );
    }
    let current = "SELECT state FROM knowledge WHERE id = (SELECT knowledge FROM decisions)";
    assert_eq!(rows(&store, current), ["current"]);
    // もう消してあれば、0件
    let again = ask(&what, None).unwrap();
    assert_eq!((again.found.len(), again.erased), (0, false));
}

/// 抜粋は、それを持つ知識と変更案の変化として出せる。作る前の控えに戻しても、持ち主を指して出る
#[test]
fn kbp_39_an_erased_excerpt_is_told_of_its_holders() {
    let dir = TempDir::new("redact-excerpt");
    let (store, _, plan, made) = adopted(&dir);
    let revs = "SELECT CAST(rev AS TEXT) FROM knowledge ORDER BY id";
    let before = rows(&store, revs);
    let own = redact(&store, "新しいの抜粋");
    assert_eq!(
        (own.found.len(), &own.found[0].of),
        (1, &vec![plan.min(made), plan.max(made)])
    );
    assert_ne!(rows(&store, revs), before);
    let told = "SELECT obj FROM events WHERE kind = 'redacted' ORDER BY obj";
    assert_eq!(rows(&store, told), [own.found[0].obj.to_string()]);
    // 初めの控えには、抜粋も、持ち主もない。次の控えには、変更案と抜粋はあるが、知識のその版がない。文章からは引けない
    // 持ち主は、並べて書く
    let all = store.backups().unwrap();
    for (at, expected) in [(0, [made, plan]), (1, [made, own.found[0].obj])] {
        super::restore::again(&store, &all[at]);
        assert_eq!(
            rows(&store, told),
            expected.map(|own| own.to_string()),
            "{at}"
        );
    }
}

/// 一つの文章の変化が、二つの持ち主の2件になるとき、上限が1でも、分けずに同じ回に返し、次の回はその後から続ける
#[test]
fn kbp_39_one_text_told_as_two_is_not_split_by_the_limit() {
    let dir = TempDir::new("redact-two");
    let (store, _, plan, made) = adopted(&dir);
    let mut at = store.position().unwrap();
    redact(&store, "新しいの抜粋");
    redact(&store, "目印の本文");
    // 初めの件は文章の変化で2件、後の2件は、持ち主ごとに記録されている
    for (holders, limited) in [(vec![plan, made], 2), (vec![plan], 1), (vec![made], 0)] {
        let page = store.changes_for(&Reader::Human, at, &super::changes::KINDS, 1);
        let page = page.unwrap();
        let found: BTreeSet<Obj> = page.items.iter().map(|own| own.obj).collect();
        assert_eq!(
            (page.items.len(), found),
            (holders.len(), holders.into_iter().collect())
        );
        assert_eq!(page.limited, limited);
        at = page.position;
    }
    assert_eq!(at, store.position().unwrap());
}

/// 索引は、消すまで、だれも読まない。読み直しは、消して作り直すことから始める。ほかの `kbp` が読み直していれば、残って
/// いると返す
#[test]
fn kbp_21_a_left_index_is_not_read() {
    let dir = TempDir::new("redact-index");
    let root = prepared(&dir);
    let mut child = Process::start(&root, Some("redact:committed"), Some(("redact", "")));
    child.wait_for(REACHED);
    child.kill();
    let store = patient(&root);
    // 鍵のファイルは、取られている間は読めない
    let held = || {
        let own = fs::read(folder(&root).join("index.sqlite3-wal")).unwrap_or_default();
        let own = [fs::read(folder(&root).join("index.sqlite3")).unwrap(), own].concat();
        String::from_utf8_lossy(&own).contains(SECRET)
    };
    assert!(held());
    assert!(matches!(store.documents(), Err(StoreError::Index(_))));
    let renewing = store.index().unwrap().unwrap();
    assert!(renewing.remade && !held());
    assert!(store.documents().unwrap().is_some());
    let own = redact_as(&store, id(OP), SECRET).unwrap();
    assert_eq!(own.remaining, ["index.sqlite3"]);
    drop(renewing);
    let own = redact_as(&store, id(OP), SECRET).unwrap();
    assert_eq!((own.remaining.len(), left_in(&root, SECRET).len()), (0, 0));
}

/// 記録の途中が欠けて、承知で戻すときも、読める行にある消去は当てる。記録がすべてなくなっても、直してある控えからは、
/// 消したことを知らせ、更新番号を上げる
#[test]
fn kbp_34_an_incomplete_record_still_erases() {
    let dir = TempDir::new("redact-incomplete");
    for lost in [false, true] {
        let (store, root) = started(&dir, &format!("{lost}"), &format!("前、{SECRET}"));
        let local = back_up(&store, None);
        let outside = dir.join(format!("外-{lost}"));
        fs::create_dir(&outside).unwrap();
        let copy = back_up(&store, Some(&outside));
        entry::put(&store, fresh(), "間の話").unwrap();
        redact(&store, SECRET);
        let from = match lost {
            true => {
                fs::remove_file(super::after::file(&root)).unwrap();
                crate::Which::Id(local.id)
            }
            false => {
                // 消し始めた行より前の、初めの行が欠けている
                let file = super::after::file(&root);
                let text = fs::read_to_string(&file).unwrap();
                let mut lines: Vec<_> = text.split_inclusive('\n').collect();
                lines.remove(1);
                fs::write(file, lines.concat()).unwrap();
                crate::Which::File(&copy.path)
            }
        };
        super::restore::ruin(&root, 1);
        super::restore::restore(&store, fresh(), from, true).unwrap();
        let expected = ["［消去］", "前、［消去］"][usize::from(lost)];
        assert_eq!(bodies(&store), [expected]);
        let told = "SELECT obj FROM events WHERE kind = 'redacted'";
        assert_eq!(rows(&store, told).len(), 1, "{lost}");
        assert_ne!(
            rows(&store, "SELECT CAST(rev AS TEXT) FROM entries"),
            ["1"],
            "{lost}"
        );
    }
}

/// 返事に挙げた対象がここにないか、値だけで中身がなくても、示せないだけで、消去は止まらない
#[test]
fn kbp_21_what_cannot_be_shown_is_still_erased() {
    use kbp_rules::change::{Change, Item, NewText, Outcome, Source};
    use kbp_rules::objects::Kind;
    let dir = TempDir::new("redact-unshown");
    let (store, root) = started(&dir, "root", "関係のない話");
    let bare = super::scopes::obj(Kind::Knowledge, 7);
    let make = |source: Option<&str>, outcome: Outcome| {
        let mut own = request(Operation::Capture, Some(owner()));
        let word = |body| kbp_rules::refs::Worded { id: fresh(), body };
        own.source =
            source.map(|own| -> Source { kbp_rules::refs::Ref::parse(own).unwrap().map(word) });
        let done = store.change(&own, &serde_json::json!({}), |_| Ok::<_, Reason>(outcome));
        super::change::applied(done);
    };
    let item = Item {
        obj: Obj::entry(fresh()),
        state: None,
        rev: None,
        made: false,
        ai: None,
        restored_from: None,
    };
    let new = super::scopes::new(super::scopes::deny(&[]), &[]);
    let (reason, body) = (fresh(), SECRET.to_owned());
    let text = NewText {
        id: reason,
        obj: Obj::text(reason),
        field: kbp_rules::change::Field::Reason,
        body,
    };
    let changes = vec![
        Change::Create([(bare, new.clone()), (Obj::text(reason), new)].into()),
        Change::Text(text),
    ];
    make(
        None,
        Outcome {
            changes,
            ..Outcome::default()
        },
    );
    let to = [(bare, super::scopes::deny(&["codex"]))].into();
    let tighten = Change::Tighten {
        to,
        reason: Some(reason),
    };
    make(
        None,
        Outcome {
            changes: vec![tighten],
            ..Outcome::default()
        },
    );
    let source = format!("x:{SECRET}");
    make(
        Some(&source),
        Outcome {
            items: vec![item],
            ..Outcome::default()
        },
    );
    let own = redact(&store, SECRET);
    let shown: Vec<_> = own
        .found
        .iter()
        .map(|own| (own.near.clone(), own.name.as_deref()))
        .collect();
    assert_eq!(shown, [(vec![], Some("x:［消去］")), (vec![bare], None)]);
    assert_eq!(left_in(&root, SECRET), Vec::<String>::new());
}

/// 前に消した文字列と、替わった後に消す文字列
const LATER: &str = "あとの合言葉-丙丁";

/// 本体が、消す前の写しに替わった領域。返すのは、文章を書く前と、書いた後の控え
fn swapped(dir: &TempDir, name: &str) -> (Store, PathBuf, [crate::Backup; 2]) {
    let root = dir.join(name);
    let store = patient(&root);
    init(&store, GENERATION).unwrap();
    let early = back_up(&store, None);
    let text = format!("前、{SECRET}、中、{LATER}、後");
    entry::put(&store, fresh(), &text).unwrap();
    entry::put(&store, fresh(), "関係のない話").unwrap();
    let held = back_up(&store, None);
    let old = super::restore::body(&root);
    redact(&store, SECRET);
    assert_eq!(left_in(&root, SECRET), Vec::<String>::new());
    super::restore::put(&root, &old);
    (store, root, [early, held])
}

/// 移したDBのほかに、前に消した文字列がない
fn assert_gone(root: &Path, why: &str) {
    let mut left = left_in(root, SECRET);
    left.retain(|own| !own.starts_with("backups/broken-"));
    assert_eq!(left, Vec::<String>::new(), "{why}");
}

/// 本体が古い写しに替わったまま `next` をし、DBか記録か両方を失って戻しても、前に消した文字列は、どの控えからも戻らない
fn on_an_older_database(name: &str, next: fn(&Store)) {
    let dir = TempDir::new(name);
    std::thread::scope(|scope| {
        for (n, (ruins, forgets)) in [(false, false), (true, false), (false, true), (true, true)]
            .into_iter()
            .enumerate()
        {
            for from in 0..3 {
                let dir = &dir;
                scope.spawn(move || {
                    let why = format!("{name} {n} {from}");
                    let (store, root, shots) = swapped(dir, &format!("{n}-{from}"));
                    next(&store);
                    if ruins {
                        super::restore::ruin(&root, 1);
                    }
                    if forgets {
                        fs::remove_file(super::after::file(&root)).unwrap();
                    }
                    let all = store.backups().unwrap();
                    let first = shots.get(from).or(all.last()).unwrap().id;
                    // 初めに戻した後は、残った控えのすべてから戻す
                    let rest = all.iter().map(|own| own.id).filter(|own| *own != first);
                    for own in [first].into_iter().chain(rest) {
                        let which = crate::Which::Id(own);
                        super::restore::restore(&store, fresh(), which, true).unwrap();
                        assert_gone(&root, &why);
                    }
                });
            }
        }
    });
}

#[test]
fn kbp_34_another_redaction_on_an_older_database_keeps_the_first() {
    on_an_older_database("older-redact", |store| {
        let own = redact(store, LATER);
        assert_eq!((own.found.len(), own.found[0].count), (1, 1));
        // 関係のない所は残る
        let body = "前、［消去］、中、［消去］、後";
        assert_eq!(bodies(store), [body, "関係のない話"]);
        for own in store.backups().unwrap().iter().skip(1) {
            let conn = Connection::open(&own.path).unwrap();
            let sql = "SELECT body FROM texts WHERE field = 'body' ORDER BY id LIMIT 1";
            let held: String = conn.query_row(sql, [], |row| row.get(0)).unwrap();
            assert_eq!(held, body);
        }
    });
}

#[test]
fn kbp_34_a_backup_of_an_older_database_keeps_no_erased_text() {
    on_an_older_database("older-backup", |store| _ = back_up(store, None));
}

#[test]
fn kbp_34_a_change_on_an_older_database_keeps_no_erased_text() {
    on_an_older_database("older-change", a_change);
}

/// 記録を先に失い、古い写しのまま始めた記録と、そのときの控えだけを見ても、直してある控えから、前に消したと分かる
#[test]
fn kbp_34_the_mended_backups_tell_what_was_erased() {
    let dir = TempDir::new("older-forgotten");
    for ruins in [false, true] {
        let (store, root, _) = swapped(&dir, &ruins.to_string());
        fs::remove_file(super::after::file(&root)).unwrap();
        let made = back_up(&store, None);
        if ruins {
            super::restore::ruin(&root, 1);
        }
        let which = crate::Which::Id(made.id);
        super::restore::restore(&store, fresh(), which, true).unwrap();
        assert_gone(&root, &ruins.to_string());
    }
}

/// 当たらない文章に残った、前に消した文字列は、その消去では消えないが、次に戻すときに消える
#[test]
fn kbp_34_a_redaction_elsewhere_leaves_it_to_the_restore() {
    let dir = TempDir::new("older-elsewhere");
    let (store, root, shots) = swapped(&dir, "root");
    redact(&store, "関係のない話");
    assert!(bodies(&store)[0].contains(SECRET));
    super::restore::again(&store, &shots[1]);
    assert_gone(&root, "戻した後");
    assert_eq!(
        bodies(&store),
        [&*format!("前、［消去］、中、{LATER}、後"), "［消去］"]
    );
}

/// 消した後の本文がどの控えにもなければ、全体を消す。確定の前に止まった、同じ操作の行は数えない
#[test]
fn kbp_21_a_text_only_the_record_knows_is_erased_whole() {
    let dir = TempDir::new("older-noted");
    let (store, root) = started(&dir, "root", &format!("前、{SECRET}、中、{LATER}、後"));
    let old = super::restore::body(&root);
    for own in store.backups().unwrap() {
        fs::remove_file(own.path).unwrap();
    }
    redact(&store, SECRET);
    super::restore::put(&root, &old);
    let send = || redact_as(&store, id(OP), LATER).unwrap();
    assert!(crash_at("note:synced", || drop(send())));
    assert!(send().erased);
    assert_eq!(bodies(&store), ["［消去］"]);
    assert_gone(&root, "消した後");
}

/// 控えの後の記録を読めない間でも、消し終えたら、終えたと返す。読めなかったファイルは、残りとして示す
#[test]
fn kbp_21_a_finished_redaction_is_told_while_the_record_is_shut() {
    let dir = TempDir::new("redact-shut");
    let (store, root) = started(&dir, "root", &format!("前、{SECRET}、後"));
    let held = super::after::shut(&super::after::file(&root));
    let own = redact_as(&store, id(OP), SECRET).unwrap();
    assert!(own.erased && own.warnings.contains(&crate::Warning::NoteFailed));
    assert_eq!(own.remaining, ["backups/after.jsonl"]);
    drop(held);
    let own = redact_as(&store, id(OP), SECRET).unwrap();
    assert!(own.erased && own.remaining.is_empty());
    assert_eq!(left_in(&root, SECRET), Vec::<String>::new());
}
