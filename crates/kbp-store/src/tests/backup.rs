//! 控えの試験。

use kbp_rules::actors::{ActorKind, By, Claim};
use kbp_rules::backup::Maker;
use kbp_rules::change::{Change, Operation, Request};
use kbp_rules::ids::Ulid;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::visibility::Reader;

use super::after::{read, shut};
use super::change::{AUTOMATION, OP, applied, dump, first_link, fresh, id, owner, request};
use super::scopes::{change_at, deny, new, note, obj, rows, tighten};
use super::*;
use crate::after::Read;
use crate::{BackedUp, Backup, ChangeError, Position, Problem, Reply, StoreError, Warning};

type Made = Result<BackedUp, ChangeError>;

fn day(number: u64) -> Time {
    Time(1_797_000_000_000 + number * 86_400_000)
}

fn entry(number: u128) -> Change {
    Change::Create([(obj(Kind::Entry, number), new(deny(&[]), &[]))].into())
}

/// `at` 日目に、一つ足す
fn use_on(store: &Store, at: u64) -> Reply {
    let number = u128::from(at) * 1000 + rows(store, "SELECT key FROM scopes").len() as u128;
    applied(change_at(store, fresh(), day(at), vec![entry(number)]))
}

fn back_up(store: &Store, at: u64, op: Ulid, by: Claim, to: Option<&Path>) -> Made {
    let own = Request {
        op,
        at: day(at),
        ..request(Operation::BackupCreate, Some(by))
    };
    store.back_up(&own, to)
}

fn names(folder: &Path) -> Vec<String> {
    let all = fs::read_dir(folder).unwrap();
    let mut all: Vec<_> = all
        .map(|own| own.unwrap().file_name().into_string().unwrap())
        .collect();
    all.sort();
    all
}

fn backups(root: &Path) -> PathBuf {
    folder(root).join("backups")
}

/// 一覧に出る控えはどれも壊れていない。`tidy` なら、記録と控えのほかには何もない
fn assert_sound(store: &Store, folder: &Path, tidy: bool) -> Vec<Backup> {
    let all = store.backups_in(folder).unwrap();
    for own in &all {
        assert_eq!(store.problems_of(&own.path), Ok(vec![]), "{own:?}");
    }
    // 名前を取っただけの空のファイルは、残ってよい
    let files = names(folder)
        .into_iter()
        .filter(|own| own != "after.jsonl" && fs::metadata(folder.join(own)).unwrap().len() > 0);
    assert!(!tidy || files.count() == all.len(), "{:?}", names(folder));
    all
}

/// その日の最初の変更の前に、一つだけ作る。中身は、その変更の前のもの。手で作った日には作らない
#[test]
fn the_first_change_of_a_day_is_backed_up_before() {
    let dir = TempDir::new("daily");
    let root = made(&dir, "root");
    let store = patient(&root);
    assert_eq!(store.backups(), Ok(vec![]));
    assert_eq!(use_on(&store, 0).warnings, []);
    use_on(&store, 0);
    use_on(&store, 1);
    back_up(&store, 2, fresh(), owner(), None).unwrap();
    use_on(&store, 2);
    let first = [crate::Reading {
        shut: false,
        obj: obj(Kind::Document, 1),
        reads: note(&store, obj(Kind::Document, 1)),
        seen: None,
        value: deny(&[]),
    }];
    store.reread(fresh(), day(3), &first).unwrap();
    let all = assert_sound(&store, &backups(&root), true);
    let brief: Vec<_> = all.iter().map(|own| (own.maker, own.objects)).collect();
    use Maker::{Auto, Person};
    assert_eq!(brief, [(Auto, 0), (Auto, 2), (Person, 3), (Auto, 4)]);
    let files: Vec<_> = names(&backups(&root)).into_iter().skip(1).collect();
    let days = ["1211", "1212", "1213", "1214"].map(|own| format!("kbp-2026{own}-1440.sqlite3"));
    assert_eq!(files, days);
    assert_eq!(
        all[0].position,
        Position {
            seq: 1,
            ..store.position().unwrap()
        }
    );
    // 記録の、どこから後を当てればよいかが分かる
    let note = all[0].note.clone().unwrap();
    assert_eq!((note.id, note.n), (read(&root).head.id, 1));
    assert_eq!(all[3].note, Some(note));
    assert_eq!((all[0].by, all[2].by.is_some()), (None, true));
}

/// 作り手を分け、再送には同じ控えを返す。ほかの場所へ写せるのは、人だけ（KBP-37）
#[test]
fn kbp_37_only_a_person_copies_a_backup_elsewhere() {
    let dir = TempDir::new("copy");
    let root = made(&dir, "root");
    let store = patient(&root);
    let out = dir.join("外の場所");
    fs::create_dir(&out).unwrap();
    use_on(&store, 0);
    applied(change_at(
        &store,
        fresh(),
        day(0),
        tighten([(obj(Kind::Entry, 0), deny(&["agy"]))]),
    ));
    let before = dump(&store);
    let op = fresh();
    let plain = back_up(&store, 0, op, owner(), None).unwrap();
    assert_eq!(back_up(&store, 0, op, owner(), None), Ok(plain.clone()));
    assert!(dump(&store) == before);

    // 前に写したものが残っていても、控えも記録も上書きしない
    fs::write(out.join("kbp-20261211-1440.after.jsonl"), "前の記録").unwrap();
    let to = |op| back_up(&store, 0, op, owner(), Some(&out));
    let first = to(id(OP)).unwrap();
    assert_eq!(to(id(OP)), Ok(first.clone()));
    let second = to(fresh()).unwrap();
    let paths = [&first, &second].map(|own| own.backup.path.clone());
    assert_eq!(
        paths,
        [2, 3].map(|at| out.join(format!("kbp-20261211-1440-{at}.sqlite3")))
    );
    assert_sound(&store, &out, false);
    assert_eq!(names(&out).len(), 5);
    let kept = fs::read_to_string(out.join("kbp-20261211-1440.after.jsonl"));
    assert_eq!(kept.unwrap(), "前の記録");
    let copy = Read::open(&out.join("kbp-20261211-1440-2.after.jsonl"), None, true);
    let copy = copy.unwrap().unwrap();
    assert_eq!(copy.lines(), read(&root).lines());
    assert_eq!(copy.head.copied_at, Some(day(0).0));
    assert_eq!(read(&root).head.copied_at, None);
    let place = out.to_str().unwrap();
    assert_eq!(
        rows(&store, "SELECT kind || place FROM copies"),
        vec![format!("backup{place}"); 2]
    );

    let refused = |own: Made, reason: Reason| {
        assert_eq!(own, Err(ChangeError::Refused(reason.into())));
    };
    for bad in [
        Path::new("外の場所"),
        &dir.join("ない場所"),
        &backups(&root),
    ] {
        refused(
            back_up(&store, 0, fresh(), owner(), Some(bad)),
            Reason::BadPlace,
        );
    }
    let mixed = back_up(&store, 0, id(OP), owner(), None);
    refused(mixed, Reason::OpMismatch);

    applied(first_link(&store, fresh(), owner()));
    let agent = Claim::Wmh(fresh());
    for (by, kind, reader, maker) in [
        (agent, ActorKind::Agent, Reader::AnyAi, Maker::Agent),
        (
            Claim::Wmh(id(AUTOMATION)),
            ActorKind::Automation,
            Reader::Index,
            Maker::Automation,
        ),
    ] {
        let mut own = request(Operation::BackupCreate, Some(by));
        (own.checked, own.given.reader_arg) = (super::change::is(kind), Some(reader));
        refused(store.back_up(&own, Some(&out)), Reason::CopyNeedsPerson);
        let made = store.back_up(&own, None).unwrap().backup;
        assert_eq!(
            (made.maker, matches!(made.by, Some(By::Wmh(_)))),
            (maker, true)
        );
        own.given.reader_arg = Some(Reader::Human);
        assert!(store.back_up(&own, Some(&out)).is_err());
    }
}

/// 一覧と確かめは、原本が壊れていても、鍵を取られていても働く。KBPが作ったと分からないファイルは、
/// 一覧に出さず、消さない
#[test]
fn backups_are_listed_without_the_database() {
    let dir = TempDir::new("list");
    let root = made(&dir, "root");
    let store = patient(&root);
    for at in [0, 1, 2] {
        use_on(&store, at);
    }
    let folder = backups(&root);
    let theirs = [
        "kbp-20200101-0000.sqlite3",
        "kbp-20200101-0001.sqlite3",
        "kbp-メモ.sqlite3",
    ];
    fs::write(folder.join(theirs[0]), "人が置いたもの").unwrap();
    // 控えではなく、原本を写したもの
    raw(&root)
        .pragma_update(None, "wal_checkpoint", "TRUNCATE")
        .unwrap();
    fs::copy(db(&root), folder.join(theirs[1])).unwrap();
    fs::copy(db(&root), folder.join(theirs[2])).unwrap();
    use_on(&store, 40);
    let all = store.backups().unwrap();
    // 12月の最初の1個と、直前の1個と、新しいもの
    let days: Vec<_> = all.iter().map(|own| own.at).collect();
    assert_eq!(days, [0, 2, 40].map(day));
    assert!(theirs.iter().all(|own| folder.join(own).exists()));

    let mut child = Process::init(&root, Some("init:locked"));
    child.wait_for(REACHED);
    for end in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(super::folder(&root).join(format!("kbp.sqlite3{end}")));
    }
    fs::write(db(&root), "壊れた原本").unwrap();
    let store = super::store(&root, Duration::ZERO);
    assert_eq!(store.backups().as_ref(), Ok(&all));
    assert_eq!(store.verify(all[0].id), Ok((all[0].clone(), vec![])));
    let missing = Err(ChangeError::Refused(Reason::BackupNotFound.into()));
    assert_eq!(store.verify(fresh()), missing);

    let mut bytes = fs::read(&all[0].path).unwrap();
    // 一覧では読まない、文章の表の最初のページ
    let page = "SELECT rootpage FROM sqlite_schema WHERE name = 'texts'";
    let conn = Connection::open(&all[0].path).unwrap();
    let page: u32 = conn.query_row(page, [], |row| row.get(0)).unwrap();
    drop(conn);
    let from = (page as usize - 1) * 4096;
    bytes[from..from + 4096].fill(0xff);
    fs::write(&all[0].path, bytes).unwrap();
    assert_eq!(store.verify(all[0].id).unwrap().1, [Problem::Damaged]);
    let conn = Connection::open(&all[1].path).unwrap();
    conn.execute_batch(
        "PRAGMA foreign_keys = OFF; UPDATE backup SET objects = 99;
                        INSERT INTO unwritten(op_id, tightened)
                          VALUES ('01QAP8QZ00NT9TMWC8GWBJWW7E', '[]');",
    )
    .unwrap();
    drop(conn);
    let found = store.verify(all[1].id).unwrap().1;
    assert_eq!(found, [Problem::Links, Problem::Count]);
}

/// 自動の控えを確かめられなければ、古いものを消さず、知らせて変更を続け、次の変更でまた試す。
/// 記録の途中の行が壊れていれば、控えのときに気づき、よけて新しく始める
#[test]
fn a_failed_backup_is_told_and_tried_again() {
    let dir = TempDir::new("failed");
    let root = made(&dir, "root");
    let store = patient(&root);
    for at in [0, 1, 2] {
        use_on(&store, at);
    }
    let folder = backups(&root);
    let before = names(&folder);
    let path = folder.clone();
    interrupt("backup:filled", move || {
        let new = names(&path).into_iter().find(|own| own.contains(".new-"));
        fs::write(path.join(new.unwrap()), "書けなかった").unwrap();
    });
    assert_eq!(use_on(&store, 40).warnings, [Warning::BackupFailed]);
    assert_eq!(names(&folder), before);

    applied(change_at(
        &store,
        fresh(),
        day(2),
        tighten([(obj(Kind::Entry, 0), deny(&["agy"]))]),
    ));
    let text = fs::read_to_string(folder.join("after.jsonl")).unwrap();
    let broken = text.replacen("\"n\":1,", "\"n\":x,", 1);
    assert_ne!(text, broken);
    fs::write(folder.join("after.jsonl"), broken).unwrap();
    let old = store.backups().unwrap()[0].note.clone();
    assert_eq!(use_on(&store, 40).warnings, [Warning::NoteRestarted]);
    let new = store.backups().unwrap().pop().unwrap();
    assert_eq!(new.at, day(40));
    assert_eq!(new.note, Some(read(&root).note()));
    assert_ne!(new.note, old);
}

/// 子のプロセスで行うこと
pub fn child(store: &Store, root: &Path, task: &str) {
    if task != "write" {
        println!("result={}", stopped(store, root, task));
        return;
    }
    let [x, y] = [1, 2].map(|at| obj(Kind::Knowledge, at));
    for at in (1..).take_while(|_| !root.join("止める").exists()) {
        // 一つの操作で、同じ不可を二つのものに足し、投入を一つ作る
        let name = format!("p{at}");
        let mut changes = tighten([x, y].map(|own| (own, deny(&[&name]))));
        changes.push(entry(at));
        applied(change_at(store, fresh(), day(0), changes));
        std::thread::sleep(Duration::from_millis(at as u64 % 4 * 5));
    }
    println!("finished");
}

/// 変更を続けるプロセスと、控えを作るプロセスを重ねる。どの控えも、ある一つの操作の直後の内容になる
#[test]
fn a_backup_holds_one_point_in_time() {
    let dir = TempDir::new("overlapping");
    let root = made(&dir, "root");
    let store = patient(&root);
    let both = [1, 2].map(|at| obj(Kind::Knowledge, at));
    let new = both.map(|own| (own, new(deny(&[]), &[])));
    applied(change_at(
        &store,
        fresh(),
        day(0),
        vec![Change::Create(new.into())],
    ));
    let mut child = Process::start(&root, None, Some(("backup", "write")));
    let mut points = Vec::new();
    while points.len() < 12 {
        let own = back_up(&store, 0, fresh(), owner(), None).unwrap().backup;
        let conn = Connection::open(&own.path).unwrap();
        let count =
            |sql: &str| conn.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap() as u128;
        let done = count("SELECT count(*) FROM scopes WHERE key GLOB 'kbp:entry/*'");
        assert_eq!(count("SELECT count(*) FROM operations"), done + 2);
        assert_eq!(u128::from(own.position.seq), 1 + 2 * done);
        assert_eq!(u128::from(own.objects), done + 2);
        for own in both {
            let own = crate::scopes::value(&conn, own).unwrap().unwrap();
            assert_eq!(own.ai.except().count() as u128, done);
        }
        assert!(points.last().is_none_or(|last| *last <= done));
        if points.last() != Some(&done) {
            points.push(done);
        }
        drop(conn);
        assert_eq!(store.problems_of(&own.path), Ok(vec![]));
        // 溜まると、一覧に時間がかかる。もう一方のプロセスが開いていれば、残る
        let _ = fs::remove_file(own.path);
    }
    fs::write(root.join("止める"), "").unwrap();
    child.wait_for("finished");
}

/// 途中の停止の試験でする操作。次の月の、最初の変更、手で作る控え、ほかの場所へ写す控え
fn stopped(store: &Store, root: &Path, task: &str) -> bool {
    let to = root.join("外の場所");
    match task {
        "change" => change_at(store, id(OP), day(40), vec![entry(9)]).is_ok(),
        "create" => back_up(store, 40, id(OP), owner(), None).is_ok(),
        _ => back_up(store, 40, id(OP), owner(), Some(&to)).is_ok(),
    }
}

/// どこで止めても、一覧に出るのは開けるものだけ。手元の控えは、送り直せば続けられ、作りかけは
/// 残らない。写しは、送り直しても、残ったものに触れずに、その名前を返して断る。新しい操作なら写せる
#[test]
fn stopped_anywhere_only_whole_backups_are_listed() {
    let dir = TempDir::new("backup-stop");
    let base = made(&dir, "base");
    for at in [0, 1, 2] {
        use_on(&patient(&base), at);
    }
    std::thread::scope(|scope| {
        for task in ["change", "create", "copy"] {
            for point in POINTS.iter().filter(|own| own.starts_with("backup:")) {
                if (task, *point) == ("change", "backup:noted")
                    || (task, *point) == ("copy", "backup:removed")
                {
                    continue;
                }
                let root = dir.join(format!("{task}-{}", point.replace(':', "-")));
                copy_to(&base, &root);
                scope.spawn(move || {
                    let store = patient(&root);
                    let out = root.join("外の場所");
                    fs::create_dir(&out).unwrap();
                    let mut child = Process::start(&root, Some(point), Some(("backup", task)));
                    child.wait_for(REACHED);
                    child.kill();
                    assert_sound(&store, &backups(&root), false);
                    for own in assert_sound(&store, &out, false) {
                        assert!(own.path.with_extension("after.jsonl").exists());
                    }
                    if task == "copy" {
                        let left = || {
                            let all = names(&out).into_iter().map(|own| out.join(own));
                            all.map(|own| (fs::read(&own).unwrap(), own))
                                .collect::<Vec<_>>()
                        };
                        let before = left();
                        let to = |op| back_up(&store, 41, op, owner(), Some(&out));
                        let Err(ChangeError::CopyIncomplete(mut told)) = to(id(OP)) else {
                            panic!("{point}");
                        };
                        told.sort();
                        assert!(told.iter().eq(before.iter().map(|own| &own.1)), "{told:?}");
                        assert!(left() == before, "{point}");
                        let op = fresh();
                        let own = to(op).unwrap();
                        assert_eq!(to(op), Ok(own));
                        assert!(to(id(OP)).is_err());
                    } else {
                        assert!(stopped(&store, &root, task), "{task} {point}");
                    }
                    // 消す前に止まっていれば、次の控えのときに消す
                    use_on(&store, 40);
                    use_on(&store, 41);
                    let all = assert_sound(&store, &backups(&root), true);
                    let days: Vec<_> = all.iter().map(|own| own.at).collect();
                    assert_eq!(days, [0, 40, 41].map(day), "{task} {point}");
                });
            }
        }
    });
}

/// 写し先にあるものは、名前を決めた後に置かれたものも、上書きも削除もしない。送り直しでも、
/// 触れずに断る。途中で止まった写しが取った名前は、まだファイルがなくても、ほかの操作は使わない
#[test]
fn a_copy_never_touches_files_that_are_not_its_own() {
    let dir = TempDir::new("not-ours");
    let root = made(&dir, "root");
    let store = patient(&root);
    use_on(&store, 0);
    let out = |name: &str| {
        let out = dir.join(name);
        fs::create_dir(&out).unwrap();
        out
    };
    for end in [".sqlite3", ".after.jsonl", ".sqlite3.new"] {
        let out = out(end);
        let theirs = out.join(format!("kbp-20261211-1440{end}"));
        let put = theirs.clone();
        interrupt("backup:noted", move || {
            fs::write(put, "人が置いたもの").unwrap();
        });
        let op = fresh();
        let copy = |op| back_up(&store, 0, op, owner(), Some(&out));
        assert!(copy(op).is_err());
        let left = Err(ChangeError::CopyIncomplete(vec![theirs.clone()]));
        assert_eq!(copy(op), left);
        let path = copy(fresh()).unwrap().backup.path;
        assert_eq!(path, out.join("kbp-20261211-1440-2.sqlite3"));
        assert_eq!(names(&out).len(), 3);
        assert_eq!(fs::read_to_string(theirs).unwrap(), "人が置いたもの");
    }

    let out = out("止まった写し");
    let (first, second) = (fresh(), fresh());
    let copy = |op| back_up(&store, 0, op, owner(), Some(&out));
    assert!(crash_at("backup:noted", || drop(copy(first))));
    let own = copy(second).unwrap();
    assert_eq!(copy(first), Err(ChangeError::CopyIncomplete(vec![])));
    assert_eq!(copy(second), Ok(own));
}

/// 送り直しで成功を返すのは、控えと記録の両方が、このDBのその操作のものとしてそろっているときだけ
#[test]
fn a_copy_is_done_only_with_its_record() {
    let dir = TempDir::new("pair");
    let [root, other] = ["root", "other"].map(|own| dir.join(own));
    init(&patient(&root), GENERATION).unwrap();
    init(&patient(&other), OTHER_GENERATION).unwrap();
    let store = patient(&root);
    for root in [&root, &other] {
        use_on(&patient(root), 0);
    }
    let live = backups(&root).join("after.jsonl");
    for lost in ["record", "path", "both", "live", "theirs"] {
        let out = dir.join(lost);
        fs::create_dir(&out).unwrap();
        let op = fresh();
        let copy = |root| back_up(&patient(root), 0, op, owner(), Some(&out));
        let own = copy(&root).unwrap();
        assert_eq!(copy(&root).as_ref(), Ok(&own));
        let path = own.backup.path;
        let record = path.with_extension("after.jsonl");
        if lost != "record" && lost != "live" {
            fs::remove_file(&path).unwrap();
        }
        if lost != "path" {
            fs::remove_file(&record).unwrap();
        }
        match lost {
            // 写したものではない、使い続けている記録
            "live" => drop(fs::copy(&live, &record).unwrap()),
            // 別のDBの、同じ操作ID、同じ日時、同じ名前の、そろった組
            "theirs" => assert_eq!(copy(&other).unwrap().backup.path, path),
            _ => {}
        }
        let left = names(&out);
        let again = copy(&root);
        assert!(
            matches!(again, Err(ChangeError::CopyIncomplete(_))),
            "{lost}"
        );
        assert_eq!(names(&out), left);
    }

    // 手元に作った操作IDでは、外へ写せない。記録を読めなければ、写さない
    let refused = |reason: Reason| Err(ChangeError::Refused(reason.into()));
    let out = dir.join("外の場所");
    fs::create_dir(&out).unwrap();
    let op = fresh();
    back_up(&store, 0, op, owner(), None).unwrap();
    let elsewhere = back_up(&store, 0, op, owner(), Some(&out));
    assert_eq!(elsewhere, refused(Reason::OpMismatch));
    let before = rows(&store, "SELECT op_id FROM copies");
    fs::remove_file(&live).unwrap();
    fs::create_dir(&live).unwrap();
    let blocked = back_up(&store, 0, fresh(), owner(), Some(&out));
    assert_eq!(blocked, refused(Reason::RecordNotCopied));
    assert_eq!(names(&out), Vec::<String>::new());
    assert_eq!(rows(&store, "SELECT op_id FROM copies"), before);
}

/// 記録を書けない間に番号が進み、最初の操作が写しなら、上限を伸ばした行も、写した記録に入る。
/// 記録が失われたことは、控えができるまで知らせたことにしない
#[test]
fn a_copy_holds_every_line_its_backup_names() {
    let dir = TempDir::new("settled");
    let root = made(&dir, "root");
    let store = patient(&root);
    let out = dir.join("外の場所");
    fs::create_dir(&out).unwrap();
    use_on(&store, 0);
    let live = backups(&root).join("after.jsonl");
    let writable = |on: bool| {
        let mut own = fs::metadata(&live).unwrap().permissions();
        own.set_readonly(!on);
        fs::set_permissions(&live, own).unwrap();
    };
    writable(false);
    let far = Obj::new(Kind::Knowledge, fresh(), Some(700)).unwrap();
    let far = Change::Create([(far, new(deny(&[]), &[]))].into());
    let far = applied(change_at(&store, fresh(), day(0), vec![far]));
    assert_eq!(far.warnings, [Warning::NoteFailed]);
    writable(true);
    let own = back_up(&store, 0, fresh(), owner(), Some(&out))
        .unwrap()
        .backup;
    let record = own.path.with_extension("after.jsonl");
    let record = Read::open(&record, own.note.as_ref(), true).unwrap();
    assert_eq!(record.unwrap().last.limit, 1700);

    for to in [None, Some(&*out)] {
        fs::remove_file(&live).unwrap();
        interrupt("backup:noted", {
            let folder = to.map_or_else(|| backups(&root), Path::to_owned);
            move || {
                // 使うはずの名前を、先に取っておく
                for at in 1..9 {
                    let again = if at == 1 {
                        String::new()
                    } else {
                        format!("-{at}")
                    };
                    let path = folder.join(format!("kbp-20261211-1440{again}.sqlite3"));
                    let _ = fs::File::create_new(path);
                }
            }
        });
        assert!(back_up(&store, 0, fresh(), owner(), to).is_err());
        assert_eq!(use_on(&store, 0).warnings, [Warning::NoteRestarted]);
        assert_eq!(use_on(&store, 0).warnings, []);
    }
}

/// 控えの場所でも、KBPの作りかけだと分からないものは消さない。`after.jsonl.new` は、いつもよける。
/// その日の控えがあるかは、控えの中の日付で決め、名前が変わっていても見つける
#[test]
fn cleaning_leaves_what_kbp_did_not_make() {
    let dir = TempDir::new("cleaning");
    let root = made(&dir, "root");
    let store = patient(&root);
    let folder = backups(&root);
    fs::create_dir(&folder).unwrap();
    let head = "{\"copied_at\":null,\"form\":1}";
    let theirs = format!("kbp-backup.new-{OP}");
    for (own, text) in [
        (&*theirs, "人が置いたもの"),
        ("after.jsonl.new", head),
        ("kbp-20200101-0000.sqlite3", ""),
        (&format!("kbp-backup.new-{GENERATION}"), ""),
    ] {
        fs::write(folder.join(own), text).unwrap();
    }
    assert_eq!(use_on(&store, 0).warnings, []);
    let text = |own: &str| fs::read_to_string(folder.join(own)).unwrap();
    assert_eq!(text(&theirs), "人が置いたもの");
    assert_eq!(text("after.jsonl.old-1"), head);
    assert_eq!(text("kbp-20200101-0000.sqlite3"), "");
    assert_eq!(names(&folder).len(), 5);

    let days = || {
        let all = store.backups().unwrap().into_iter();
        all.map(|own| own.at).collect::<Vec<_>>()
    };
    let first = store.backups().unwrap()[0].path.clone();
    let renamed = folder.join("kbp-20261212-0000.sqlite3");
    fs::rename(first, &renamed).unwrap();
    use_on(&store, 0);
    assert_eq!(days(), [day(0)]);
    use_on(&store, 1);
    assert_eq!(days(), [day(0), day(1)]);
}

/// KBP-5。開けない控えがある間の再送は、二つ目を作らずに断り、開ければ、最初の控えを返す
#[test]
fn kbp_5_no_second_backup_is_made_while_one_cannot_be_opened() {
    let dir = TempDir::new("backup-held");
    let root = made(&dir, "root");
    use_on(&patient(&root), 0);
    let store = store(&root, Duration::ZERO);
    let op = fresh();
    let make = || back_up(&store, 0, op, owner(), None);
    let own = make().unwrap();
    let all = names(&backups(&root));
    let held = shut(&own.backup.path);
    let again = make().map(drop);
    assert!(
        matches!(again, Err(ChangeError::Store(StoreError::Unavailable(_)))),
        "{again:?}"
    );
    drop(held);
    let held = Connection::open(&own.backup.path).unwrap();
    held.execute_batch("BEGIN EXCLUSIVE").unwrap();
    assert_eq!(make().map(drop), Err(ChangeError::Store(StoreError::Busy)));
    drop(held);
    assert_eq!(names(&backups(&root)), all);
    assert_eq!(make(), Ok(own));
}

/// 使用中の控えや、権限で読めない控えと記録を、そろっていないとも、ないとも答えない
#[test]
fn a_copy_that_cannot_be_read_for_a_while_is_not_called_incomplete() {
    let dir = TempDir::new("copy-shut");
    let root = made(&dir, "root");
    use_on(&patient(&root), 0);
    let store = store(&root, Duration::ZERO);
    let out = dir.join("out");
    fs::create_dir(&out).unwrap();
    let op = fresh();
    let copy = || back_up(&store, 0, op, owner(), Some(&out));
    let own = copy().unwrap();
    let path = own.backup.path.clone();
    let local = back_up(&store, 0, fresh(), owner(), None).unwrap().backup;
    let unread = |got: &Result<(), ChangeError>| {
        matches!(got, Err(ChangeError::Store(StoreError::Unavailable(_))))
    };
    let verify = |id| store.verify(id).map(drop);
    for file in [path.clone(), path.with_extension("after.jsonl")] {
        let held = shut(&file);
        let again = copy().map(drop);
        assert!(unread(&again), "{file:?} {again:?}");
        drop(held);
    }
    let held = shut(&local.path);
    let found = verify(local.id);
    assert!(unread(&found), "{found:?}");
    drop(held);
    let busy = Err(ChangeError::Store(StoreError::Busy));
    let exclusive = |file: &Path| {
        let held = Connection::open(file).unwrap();
        held.execute_batch("BEGIN EXCLUSIVE").unwrap();
        held
    };
    let held = exclusive(&path);
    assert_eq!(copy().map(drop), busy);
    drop(held);
    let held = exclusive(&local.path);
    assert_eq!(verify(local.id), busy);
    drop(held);
    assert_eq!(copy(), Ok(own));
    assert_eq!(verify(local.id), Ok(()));
    assert_eq!(verify(fresh()), Err(Reason::BackupNotFound.into()));
}
