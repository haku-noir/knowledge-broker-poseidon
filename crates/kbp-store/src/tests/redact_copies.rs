//! 写しの本文を消す試験。どこで止めても終わり、どの控えから戻しても、台帳とファイルが合い、消した文字列も戻らない。

use kbp_rules::change::Operation;
use kbp_rules::objects::Obj;
use kbp_rules::reason::Reason;
use kbp_rules::visibility::Reader;
use serde_json::json;
use sha2::{Digest, Sha256};

use super::change::{OP, fresh, id, owner, request};
use super::redact::{SECRET, asked, left_in, redact, redact_as, refused};
use super::restore::{again, back_up, restore, ruin};
use super::scopes::{deny, rows};
use super::*;
use crate::{Backup, Redacting, Which, read_copies, words};

/// 会話の写し一つ。題と、初めの記録と、終わりの記録の相手の参照に `secret` がある
fn talk(old: &str, secret: &str) -> String {
    // 題は119字で切るので、秘密の途中で切れる
    let long = "長い前置き".repeat(23) + "甲乙";
    format!(
        "---\narchive: ad-thread\nold: \"{old}\"\ntitle: \"{long}{secret}の相談\"\n---\n\
         <!-- ad seq=11 from=user at=2030-04-01T09:03:00.000Z -->\n{secret}を貼った。\n次の行\n\n\
         <!-- ad seq=12 from=peer at=2030-04-01T09:04:00.000Z peer={} -->\n\\<!-- ad 印に似た行\n関係のない話\n\n",
        secret
            .bytes()
            .map(|own| format!("%{own:02x}"))
            .collect::<String>()
    )
}

fn list(files: &[(&str, &str, &str)]) -> String {
    let lines = files.iter().map(|(file, old, text)| {
        let sha: String = Sha256::digest(text)
            .iter()
            .map(|own| format!("{own:02x}"))
            .collect();
        json!({"file": file, "archive": "ad-thread", "old": old, "records": 2,
               "bytes": text.len(), "sha256": sha})
        .to_string()
            + "\n"
    });
    lines.collect()
}

const FILE: &str = "ad-thread/a.md";

/// 渡すフォルダを作り、入れる
fn put(store: &Store, dir: &Path) {
    let from = dir.join(format!("写し-{}", fresh()));
    fs::create_dir_all(from.join("ad-thread")).unwrap();
    let (one, other) = (talk("ad:thread/a", SECRET), talk("ad:thread/b", "別の話"));
    let files = [
        (FILE, "ad:thread/a", &*one),
        ("ad-thread/b.md", "ad:thread/b", &*other),
    ];
    for (name, _, text) in files {
        fs::write(from.join(name), text).unwrap();
    }
    fs::write(from.join("manifest.jsonl"), list(&files)).unwrap();
    let mut own = request(Operation::ArchiveAdd, Some(owner()));
    own.op = fresh();
    let read = read_copies(&from, false);
    let value = deny(&[]);
    store
        .add_copies(&own, &json!(["写し"]), &from, read, &mut fresh, &value)
        .unwrap();
}

/// 写しを入れる前、入れた後、別の投入の後の、三つの控えのある領域
fn prepared(dir: &TempDir, name: &str) -> (Store, PathBuf, Vec<Backup>) {
    let root = made(dir, name);
    let store = patient(&root);
    let mut all = vec![back_up(&store, None)];
    put(&store, &dir.join("元"));
    all.push(back_up(&store, None));
    entry::put(&store, fresh(), "関係のない話").unwrap();
    all.push(back_up(&store, None));
    (store, root, all)
}

/// 台帳と2か所のファイルが合い、残りがない。壊れて移したDBは除く
fn sound(store: &Store, root: &Path, why: &str) {
    let found = store.verify_copies(&Reader::Human).unwrap();
    assert_eq!(found.differ, [], "{why}");
    let mut left = left_in(root, SECRET);
    left.retain(|own| !own.starts_with("backups/broken-"));
    assert_eq!(left, Vec::<String>::new(), "{why}");
    for place in ["archive", "backups/archive"] {
        for new in ["archive.new", "archive.part"] {
            assert!(
                !folder(root).join(place).with_file_name(new).exists(),
                "{why}"
            );
        }
        let place = folder(root).join(place);
        let all = fs::read_to_string(place.join("manifest.jsonl")).unwrap();
        for own in all
            .lines()
            .map(|own| serde_json::from_str::<serde_json::Value>(own).unwrap())
        {
            let raw = fs::read(place.join(own["file"].as_str().unwrap())).unwrap();
            assert_eq!(own["bytes"], raw.len(), "{why}: 一覧");
        }
    }
}

/// 題、要点、本文、相手の参照が消え、行はずれず、ほかの写しは変わらない。どの控えから戻しても、合ったまま
#[test]
fn kbp_21_a_copy_is_erased_in_every_place() {
    let dir = TempDir::new("copies");
    let (store, root, shots) = prepared(&dir, "root");
    let before = fs::read_to_string(folder(&root).join("archive").join(FILE)).unwrap();
    let looked = {
        let words = words(SECRET).unwrap();
        let what = Redacting::Words {
            words: &words,
            count: None,
        };
        store.look_to_redact(&asked(fresh()), &what).unwrap()
    };
    let own = redact(&store, SECRET);
    assert_eq!(own.found, looked.found);
    let lines: Vec<_> = own.found.iter().map(|own| (own.line, own.count)).collect();
    assert_eq!(lines, [(Some(4), 1), (Some(7), 1), (Some(10), 1)]);
    assert_eq!((own.backups, own.elsewhere), (2, false));
    sound(&store, &root, "消した");
    let after = fs::read_to_string(folder(&root).join("archive").join(FILE)).unwrap();
    let same = |at: usize| before.lines().nth(at) == after.lines().nth(at);
    assert_eq!(before.lines().count(), after.lines().count());
    let differ: Vec<_> = (0..before.lines().count())
        .filter(|at| !same(*at))
        .collect();
    assert_eq!(differ, [3, 6, 9]);
    // 題は途中で切ってある。切れた一部も、消した跡の一部も残さない
    let titles = "SELECT body FROM texts WHERE field = 'title' AND erasures > 0";
    let title = rows(&store, titles).pop().unwrap();
    assert!(
        title.ends_with("［消去］") && title.starts_with("長い前置き"),
        "{title}"
    );
    let summary = "SELECT body FROM texts WHERE field = 'summary' AND erasures > 0";
    assert_eq!(rows(&store, summary), ["［消去］を貼った。"]);
    let told = "SELECT obj FROM events WHERE kind = 'redacted'";
    assert_eq!(rows(&store, told), [own.found[0].obj.to_string()]);
    for (at, shot) in shots.iter().enumerate().rev() {
        again(&store, shot);
        sound(&store, &root, &format!("控え {at}"));
        ruin(&root, 1);
        again(&store, shot);
        sound(&store, &root, &format!("DBを失って、控え {at}"));
    }
    // もう一度入れようとしても、戻らない
    let own = redact(&store, SECRET);
    assert_eq!((own.found, own.erased), (vec![], false));
}

/// 外へ写した控えは直せないので、消す前の照合値のまま。そこから戻しても、実際のファイルと合わせる
#[test]
fn kbp_21_an_outside_copy_of_a_backup_meets_the_erased_file() {
    let dir = TempDir::new("copies-outside");
    let (store, root, _) = prepared(&dir, "root");
    let outside = dir.join("外");
    fs::create_dir(&outside).unwrap();
    let shot = back_up(&store, Some(&outside));
    redact(&store, SECRET);
    for lost in [false, true] {
        if lost {
            ruin(&root, 1);
        }
        restore(&store, fresh(), Which::File(&shot.path), false).unwrap();
        sound(&store, &root, &format!("{lost}"));
    }
}

/// 写しの消去で止まる所。初めの4つでは、まだ確定していない
const STOPS: [&str; 12] = [
    "redact:staged",
    "note:written",
    "note:synced",
    "redact:noted",
    "redact:committed",
    "redact:said",
    "redact:placed",
    "redact:listed",
    "redact:copies",
    "redact:rewritten",
    "redact:backup",
    "redact:index",
];

/// どの所で止まっても、`next` で終わり、送り直せば消えている
fn stopped_then(name: &str, points: &[&'static str], next: fn(&Store, &Path, &[Backup])) {
    let dir = TempDir::new(name);
    let (_, base, shots) = prepared(&dir, "base");
    std::thread::scope(|scope| {
        for &point in points {
            let root = dir.join(point.replace(':', "-"));
            copy_to(&base, &root);
            let shots = &shots;
            scope.spawn(move || {
                let mut child = Process::start(&root, Some(point), Some(("redact", "")));
                child.wait_for(REACHED);
                child.kill();
                let begun = STOPS[..4].contains(&point);
                let store = patient(&root);
                next(&store, &root, shots);
                if !begun {
                    sound(&store, &root, point);
                }
                assert_eq!(
                    store.verify_copies(&Reader::Human).unwrap().differ,
                    [],
                    "{point}"
                );
                let own = redact_as(&store, id(OP), SECRET).unwrap();
                assert!(own.erased && own.remaining.is_empty(), "{point} {own:?}");
                sound(&store, &root, point);
            });
        }
    });
}

fn a_change(store: &Store, _: &Path, _: &[Backup]) {
    entry::put(store, fresh(), "次の話").unwrap();
}

fn another(store: &Store, _: &Path, _: &[Backup]) {
    redact(store, "まったく別の文字列");
}

fn a_backup(store: &Store, _: &Path, _: &[Backup]) {
    back_up(store, None);
}

/// 控えの場所を写したので、同じIDの控えを探し直す
fn shot(store: &Store, own: &Backup) -> Backup {
    let mut all = store.backups().unwrap().into_iter();
    all.find(|one| one.id == own.id).unwrap()
}

fn a_restore(store: &Store, _: &Path, shots: &[Backup]) {
    again(store, &shot(store, &shots[1]));
}

fn a_loss(store: &Store, root: &Path, shots: &[Backup]) {
    ruin(root, 1);
    again(store, &shot(store, &shots[1]));
}

fn a_loss_of_the_ledger(store: &Store, root: &Path, shots: &[Backup]) {
    ruin(root, 1);
    again(store, &shot(store, &shots[0]));
    again(store, &shot(store, &shots[2]));
}

/// 止まる所の半分ずつを、別の試験にする
macro_rules! stopped {
    ($($name:ident: $next:ident, $half:literal;)*) => {$(
        #[test]
        fn $name() {
            let (early, late) = STOPS.split_at(6);
            let points = if $half == 0 { early } else { late };
            stopped_then(stringify!($name), points, $next);
        }
    )*};
}

stopped! {
    kbp_21_copies_stopped_early_a_change_finishes: a_change, 0;
    kbp_21_copies_stopped_late_a_change_finishes: a_change, 1;
    kbp_21_copies_stopped_early_another_redaction_finishes: another, 0;
    kbp_21_copies_stopped_late_another_redaction_finishes: another, 1;
    kbp_21_copies_stopped_early_a_backup_finishes: a_backup, 0;
    kbp_21_copies_stopped_late_a_backup_finishes: a_backup, 1;
    kbp_21_copies_stopped_early_a_restore_finishes: a_restore, 0;
    kbp_21_copies_stopped_late_a_restore_finishes: a_restore, 1;
    kbp_21_copies_stopped_early_a_loss_is_mended: a_loss, 0;
    kbp_21_copies_stopped_late_a_loss_is_mended: a_loss, 1;
    kbp_21_copies_stopped_early_any_backup_mends_a_loss: a_loss_of_the_ledger, 0;
    kbp_21_copies_stopped_late_any_backup_mends_a_loss: a_loss_of_the_ledger, 1;
}

/// 台帳と違うファイルは、直しても合うとは認めない。もう一方が台帳のとおりなら、替える。台帳にないもの、形の読めないもの、一覧の
/// 読めない行からも消す
#[test]
fn kbp_21_odd_copies_are_erased_too() {
    let dir = TempDir::new("copies-odd");
    let (store, root, _) = prepared(&dir, "root");
    let place = |name: &str| folder(&root).join(name);
    let odd = |name: &str, text: &str| fs::write(place(name), text).unwrap();
    // 一方だけが違う
    odd(
        "backups/archive/ad-thread/a.md",
        &format!("書き換えた {SECRET}"),
    );
    // 両方が違う。台帳は変えない
    let other = talk("ad:thread/b", SECRET);
    odd("archive/ad-thread/b.md", &other);
    odd(
        "backups/archive/ad-thread/b.md",
        &format!("一\n二 {SECRET}"),
    );
    // 台帳にない。一つは形が読めず、一つは、消せない旧い参照にもある
    let named = format!("ad:thread/{SECRET}");
    odd("archive/ad-thread/e.md", &talk(&named, SECRET));
    odd("archive/ad-thread/c.md", &talk("ad:thread/c", SECRET));
    odd("archive/ad-thread/d.md", &format!("一\n二\n{SECRET}"));
    let list = place("archive/manifest.jsonl");
    let text = fs::read_to_string(&list).unwrap() + &format!("読めない行 {SECRET}\n");
    fs::write(&list, text).unwrap();
    let ledger = "SELECT sha256 FROM source_files ORDER BY id";
    let before = rows(&store, ledger);
    let own = redact(&store, SECRET);
    let loose: Vec<_> = own.loose.iter().map(|own| (&*own.old, own.line)).collect();
    let c = [4, 7, 10].map(|line| ("ad:thread/c", line));
    let e = [4, 7, 10].map(|line| ("ad:thread/［消去］", line));
    assert_eq!(loose, [&c[..], &[("ad:thread/d", 3)], &e[..]].concat());
    // 旧い参照は、変えると別のものを指すので残し、知らせる。記録には写さない
    assert!(own.elsewhere);
    assert_eq!(left_in(&root, SECRET), ["archive/ad-thread/e.md"]);
    let after = rows(&store, ledger);
    assert_eq!(
        (before[0] == after[0], before[1] == after[1]),
        (false, true)
    );
    let differ = store.verify_copies(&Reader::Human).unwrap().differ;
    let differ: Vec<_> = differ.iter().map(|own| (&*own.file, own.place)).collect();
    assert_eq!(
        differ,
        [
            ("ad-thread/b.md", crate::ORIGINAL),
            ("ad-thread/b.md", crate::SECOND)
        ]
    );
}

/// 対象で、本文の全部か、行のかかる記録だけを消す。題は残る。番号だけに当たるものは、消せないと知らせ、残りとは数えない
#[test]
fn kbp_21_a_copy_is_erased_by_its_reference() {
    let dir = TempDir::new("copies-target");
    let (store, root, _) = prepared(&dir, "root");
    let made: Obj = {
        let sql = "SELECT v.own FROM source_versions AS v JOIN texts ON texts.id = old WHERE body = 'ad:thread/a'";
        Obj::parse(&rows(&store, sql)[0]).unwrap()
    };
    let ask = |lines, reason| {
        let what = Redacting::Target(made, lines);
        store.redact(&asked(fresh()), &what, Some(reason))
    };
    let text = || fs::read_to_string(folder(&root).join("archive").join(FILE)).unwrap();
    assert_eq!(refused(ask(Some((1, 3)), "架空")), Reason::NothingToRedact);
    let whole = "本文は、<!-- ad 印に似た行\n関係のない話 です";
    assert_eq!(refused(ask(Some((12, 12)), whole)), Reason::ReasonHoldsIt);
    let own = ask(Some((12, 12)), "架空").unwrap();
    assert_eq!((own.found.len(), own.found[0].line), (1, Some(11)));
    assert!(text().contains(SECRET) && !text().contains("関係のない話"));
    ask(None, "架空").unwrap();
    assert!(!text().contains("次の行") && text().contains(&format!("{SECRET}の相談")));
    assert_eq!(store.verify_copies(&Reader::Human).unwrap().differ, []);
    let own = {
        let words = words("11").unwrap();
        let what = Redacting::Words {
            words: &words,
            count: None,
        };
        store.redact(&asked(fresh()), &what, None).unwrap()
    };
    assert_eq!(
        (own.found, own.remaining, own.elsewhere),
        (vec![], vec![], true)
    );
}

/// 控えから戻して台帳から消えた写しを、もう一度入れると、同じファイルを別の資料が指す。どちらの控えも直る
#[test]
fn kbp_21_a_file_known_by_two_names_is_mended_in_every_backup() {
    let dir = TempDir::new("copies-twice");
    let (store, root, shots) = prepared(&dir, "root");
    again(&store, &shots[0]);
    put(&store, &dir.join("元"));
    let last = back_up(&store, None);
    redact(&store, SECRET);
    for own in [&shots[1], &last, &shots[2]] {
        again(&store, own);
        sound(&store, &root, "戻した");
    }
}

/// 使用中で置き換えられなければ、済んだと答えない。次の変更で終わる
#[cfg(windows)]
#[test]
fn kbp_21_a_copy_in_use_is_told_as_remaining() {
    let dir = TempDir::new("copies-busy");
    let (store, root, _) = prepared(&dir, "root");
    use std::os::windows::fs::OpenOptionsExt;
    // 読めるが、名前を変えられない
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(folder(&root).join("archive").join(FILE));
    let own = redact_as(&store, id(OP), SECRET).unwrap();
    assert!(
        own.erased && own.remaining.iter().any(|own| own.starts_with("archive")),
        "{own:?}"
    );
    drop(held);
    entry::put(&store, fresh(), "次の話").unwrap();
    sound(&store, &root, "続き");
}

/// 本体が、写しを直す前のものに替わったまま、同じ写しの別の文字列を消すか、写しを入れる前の控えに戻しても、前に消した文字列は
/// 戻らず、記録を失っても、戻す前に残した控えの台帳は、ファイルと合う
#[test]
fn kbp_34_copies_on_an_older_database_stay_erased() {
    let dir = TempDir::new("copies-older");
    for redacts in [true, false] {
        let (store, root, shots) = prepared(&dir, &format!("root-{redacts}"));
        let old = super::restore::body(&root);
        redact(&store, SECRET);
        super::restore::put(&root, &old);
        let from = if redacts {
            redact(&store, "関係のない話");
            assert_eq!(left_in(&root, "関係のない話"), Vec::<String>::new());
            sound(&store, &root, "別の消去の後");
            shots[2].id
        } else {
            let done = again(&store, &shots[0]);
            sound(&store, &root, "戻した後");
            let all = store.backups().unwrap().into_iter();
            all.filter(|own| Some(&own.path) == done.previous.as_ref())
                .map(|own| own.id)
                .next()
                .unwrap()
        };
        fs::remove_file(super::after::file(&root)).unwrap();
        restore(&store, fresh(), Which::Id(from), true).unwrap();
        sound(&store, &root, "記録を失って戻した後");
    }
}

/// 直した写しを置き終える前に止まり、本体が消す前の写しに替わったまま、別の消去をしても、前に消した文字列は写しに残らない。
/// 別の消去が、その写しに当たっても、当たらなくても、別の対象を消しても同じ
#[test]
fn kbp_34_unplaced_copies_survive_an_older_database() {
    let dir = TempDir::new("copies-unplaced");
    let (_, base, shots) = prepared(&dir, "base");
    let points = [
        "redact:committed",
        "redact:said",
        "redact:placed",
        "redact:copies",
    ];
    std::thread::scope(|scope| {
        for point in points {
            for how in ["hit", "none", "target"] {
                let root = dir.join(format!("{how}-{}", point.replace(':', "-")));
                copy_to(&base, &root);
                let shots = &shots;
                scope.spawn(move || {
                    let (store, why) = (patient(&root), format!("{point} {how}"));
                    let old = super::restore::body(&root);
                    assert!(crash_at(point, || drop(redact(&store, SECRET))));
                    super::restore::put(&root, &old);
                    match how {
                        "hit" => drop(redact(&store, "関係のない話")),
                        "none" => drop(redact(&store, "どこにもない文字列")),
                        _ => {
                            let entry = rows(&store, "SELECT 'kbp:entry/' || id FROM entries");
                            let what = Redacting::Target(Obj::parse(&entry[0]).unwrap(), None);
                            let own = store.redact(&asked(fresh()), &what, None).unwrap();
                            assert_eq!(own.remaining, Vec::<String>::new());
                        }
                    }
                    let mut left = left_in(&root, SECRET);
                    left.retain(|own| own.contains("archive"));
                    assert_eq!(left, Vec::<String>::new(), "{why}");
                    again(&store, &shot(&store, &shots[2]));
                    sound(&store, &root, &why);
                    ruin(&root, 1);
                    again(&store, &shot(&store, &shots[1]));
                    sound(&store, &root, &why);
                });
            }
        }
    });
}

/// 要点は、初めの行のタブを空白に変えて作る。空白で書いた文字列を消すと、その行も消え、後の消去で戻らない
#[test]
fn kbp_21_a_summary_made_from_tabs_is_erased() {
    let dir = TempDir::new("copies-tab");
    let (store, root, _) = prepared(&dir, "root");
    let spaced = "あい ことば鍵";
    let text =
        talk("ad:thread/c", "別の話").replace("別の話を貼った。", "あい\tことば鍵を\n二つ目の行");
    let text = text.replace("関係のない話", spaced);
    let from = dir.join("タブ");
    fs::create_dir_all(from.join("ad-thread")).unwrap();
    fs::write(from.join("ad-thread/c.md"), &text).unwrap();
    let all = list(&[("ad-thread/c.md", "ad:thread/c", &text)]);
    fs::write(from.join("manifest.jsonl"), all).unwrap();
    let own = request(Operation::ArchiveAdd, Some(owner()));
    let (read, value) = (read_copies(&from, false), deny(&[]));
    store
        .add_copies(&own, &json!(["タブ"]), &from, read, &mut fresh, &value)
        .unwrap();
    for secret in [spaced, "二つ目の行"] {
        redact(&store, secret);
        for left in [spaced, "あい\tことば鍵"] {
            assert_eq!(left_in(&root, left), Vec::<String>::new(), "{secret}");
        }
    }
    assert_eq!(store.verify_copies(&Reader::Human).unwrap().differ, []);
}
