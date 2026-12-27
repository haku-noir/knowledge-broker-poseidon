//! 鍵とDBを開く所の試験。ほかのプロセスは、この試験の実行ファイルをもう一度起こして作る。

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use kbp_rules::backup::Local;
use kbp_rules::ids::Time;
use kbp_rules::objects::Obj;
use rusqlite::config::DbConfig;
use rusqlite::{Connection, OpenFlags};

use crate::common::TempDir;
use crate::lock::wait_until;
use crate::stop::{POINTS, REACHED, STOP_AT, interrupt};
use crate::store::{APPLICATION_ID, configure, connect};
use crate::{
    ConfigError, CosmosFile, DataRoot, Places, SCHEMA_VERSION, Settings, Space, Store, StoreError,
};
use crate::{claim_data_root, data_root};

mod after;
mod archive;
mod backup;
mod change;
mod changes;
mod collection;
mod documents;
mod entry;
mod erased;
mod examples;
mod export;
mod index;
mod knowledge;
mod mark;
mod material;
mod proposal;
mod records;
mod redact;
mod redact_copies;
mod restore;
mod review;
mod scopes;
mod visible;
use change::init;

const GENERATION: &str = "01QAP30VM0WSGZ9J9NX2JTGCT9";
const OTHER_GENERATION: &str = "01QAP30VM0EQENM13ZDN1N3G4V";
/// 子のプロセスに、データの根元を渡す環境変数
const ROOT: &str = "KBP_STORE_TEST_ROOT";
/// 子のプロセスに、`init` の代わりにすることと、その値を渡す環境変数。`claim` は、値の場所を書いた
/// 設定ファイルを作る
const TASK: [&str; 2] = ["KBP_STORE_TEST_TASK", "KBP_STORE_TEST_VALUE"];

fn store(root: &Path, lock_wait: Duration) -> Store {
    store_in(root, "main", lock_wait)
}

fn store_in(root: &Path, space: &str, lock_wait: Duration) -> Store {
    let settings = Settings {
        lock_wait,
        ..Settings::default()
    };
    let root = DataRoot::new(root.to_owned()).unwrap();
    let utc = |at: Time| Local((at.0 / 60_000) as i64);
    Store::new(&root, &Space::new(space).unwrap(), &settings, utc)
}

/// 待たされるはずのない所で使う。上限が長いので、待てば時間で分かる
fn patient(root: &Path) -> Store {
    store(root, Duration::from_secs(60))
}

/// DBの世代。読めるかも、これで確かめる
fn generation(store: &Store) -> Result<String, StoreError> {
    Ok(store.position()?.generation.to_string())
}

fn folder(root: &Path) -> PathBuf {
    root.join("main").join("ocean")
}

fn db(root: &Path) -> PathBuf {
    folder(root).join("kbp.sqlite3")
}

fn wal(root: &Path) -> PathBuf {
    folder(root).join("kbp.sqlite3-wal")
}

fn journal(root: &Path) -> PathBuf {
    folder(root).join("kbp.sqlite3-journal")
}

/// 起こしたプロセス。試験が途中で失敗しても残さない
struct Process(Child);

impl Process {
    /// `init` を行う子のプロセスを起こす。`stop_at` があれば、そこで止まる
    fn init(root: &Path, stop_at: Option<&str>) -> Self {
        Self::start(root, stop_at, None)
    }

    fn start(root: &Path, stop_at: Option<&str>, task: Option<(&str, &str)>) -> Self {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "tests::child_process", "--ignored"])
            .arg("--nocapture")
            .env(ROOT, root)
            .env_remove(STOP_AT)
            .stdout(Stdio::piped());
        if let Some((task, value)) = task {
            command.envs([(TASK[0], task), (TASK[1], value)]);
        }
        if let Some(point) = stop_at {
            command.env(STOP_AT, point);
        }
        Self(command.spawn().unwrap())
    }

    /// 出力に `mark` が出るまで待つ。出ないまま終われば失敗
    fn wait_for(&mut self, mark: &str) {
        assert!(self.reaches(mark), "「{mark}」が出ないまま終わった");
    }

    /// 出力に `mark` が出たら真。出ないまま終われば偽
    fn reaches(&mut self, mark: &str) -> bool {
        let output = BufReader::new(self.0.stdout.as_mut().unwrap());
        output.lines().any(|line| line.unwrap().contains(mark))
    }

    fn kill(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// 子のプロセスの中身。単独で流したときは何もしない
#[test]
#[ignore = "ほかの試験が、別のプロセスとして起こす"]
fn child_process() {
    let Some(root) = std::env::var_os(ROOT) else {
        return;
    };
    let root = Path::new(&root);
    let [task, value] = TASK.map(|name| std::env::var(name).unwrap_or_default());
    match &*task {
        "" => println!("result={:?}", init(&patient(root), GENERATION)),
        "claim" => {
            let claimed = claim_data_root(&places(root, Path::new(&value)));
            println!("result={claimed:?}");
        }
        "after" => after::child(root, &value),
        "backup" => backup::child(&patient(root), root, &value),
        "restore" => restore::child(&patient(root), root, &value),
        "redact" => redact::child(&patient(root)),
        "scopes" => scopes::child(&patient(root), &value),
        "records" => records::child(&patient(root), &value),
        "capture" => println!(
            "result={:?}",
            entry::put(&patient(root), change::id(change::OP), "架空の気づき")
        ),
        "export" => println!(
            "{:?}",
            export::write_to(&patient(root), change::id(change::OP), Path::new(&value))
        ),
        "accept" => {
            let own = Obj::parse(&value).unwrap();
            println!(
                "{:?}",
                proposal::accept(&patient(root), own, change::id(change::OP))
            );
        }
        "once" => {
            let own = Obj::parse(&value).unwrap();
            let done = proposal::once(&patient(root), own, change::id(change::OP));
            println!("{done:?}");
        }
        "hide" => {
            let own = Obj::parse(&value).unwrap();
            println!(
                "{:?}",
                visible::hide(&patient(root), own, change::id(change::OP))
            );
        }
        "record" => {
            let own = Obj::parse(&value).unwrap();
            let done = review::record_at(&patient(root), own, change::id(change::OP));
            println!("{done:?}");
        }
        "review" => {
            let own = Obj::parse(&value).unwrap();
            println!(
                "{:?}",
                review::cancel(&patient(root), own, change::id(change::OP))
            );
        }
        "index" => index::child(&patient(root)),
        "link" => change::child(&patient(root), "link"),
        "archive" => drop(archive::put(&patient(root), change::id(change::OP))),
        "close" => println!("result={}", documents::close(&patient(root)).is_ok()),
        "collection" => drop(collection::register(
            &patient(root),
            change::id(change::OP),
            "a",
        )),
        _ => change::child(&patient(root), &value),
    }
}

fn places(root: &Path, place: &Path) -> Places {
    Places {
        data: Some(place.to_owned()),
        config_dir: root.join("config"),
        default_root: root.join("default"),
    }
}

/// 設定ファイルを作る途中で止まっても、書きかけは見えず、やり直せる
#[test]
fn claiming_stopped_midway_can_be_done_again() {
    for point in POINTS.iter().filter(|point| point.starts_with("claim:")) {
        let expected = match *point {
            "claim:placed" => CosmosFile::Same,
            _ => CosmosFile::Created,
        };
        let dir = TempDir::new("claim-stop");
        let (root, place) = (dir.join("root"), dir.join("place"));
        let mut child =
            Process::start(&root, Some(point), Some(("claim", place.to_str().unwrap())));
        child.wait_for(REACHED);
        child.kill();
        let mut places = places(&root, &place);
        let cosmos = places.config_dir.join("cosmos.toml");
        assert_eq!(cosmos.exists(), expected == CosmosFile::Same, "{point}");
        let (claimed, file) = claim_data_root(&places).unwrap();
        assert_eq!((claimed.path(), file), (&*place, expected));
        places.data = None;
        assert_eq!(data_root(&places), Ok(claimed));
    }
}

/// 二つのプロセスが同時に設定ファイルを作り、書き終えてから置くまでの間に、相手が先に置いた。
/// 書かれた場所は相手のものだけで、負けた側はそれと照らす
#[test]
fn a_process_that_loses_the_claim_follows_the_written_place() {
    for same in [true, false] {
        let dir = TempDir::new("claim-race");
        let (root, theirs) = (dir.join("root"), dir.join("theirs"));
        let ours = if same {
            theirs.clone()
        } else {
            dir.join("ours")
        };
        let rival = (root.clone(), theirs.clone());
        interrupt("claim:written", move || {
            let place = rival.1.to_str().unwrap();
            Process::start(&rival.0, None, Some(("claim", place))).wait_for("Created");
        });
        let mut places = places(&root, &ours);
        let written = DataRoot::new(theirs.clone()).unwrap();
        let expected = match same {
            true => Ok((written.clone(), CosmosFile::Same)),
            false => Err(ConfigError::OtherPlace(theirs)),
        };
        assert_eq!(claim_data_root(&places), expected);
        places.data = None;
        assert_eq!(data_root(&places), Ok(written));
        assert_eq!(fs::read_dir(&places.config_dir).unwrap().count(), 1);
    }
}

#[test]
fn init_creates_the_database_once() {
    let dir = TempDir::new("init");
    let root = dir.join("root");
    let store = patient(&root);
    assert_eq!(init(&store, GENERATION), Ok(()));
    assert_eq!(generation(&store).as_deref(), Ok(GENERATION));
    assert_eq!(
        init(&store, OTHER_GENERATION),
        Err(StoreError::AlreadyExists)
    );
    assert_eq!(generation(&store).as_deref(), Ok(GENERATION));
}

#[test]
fn only_init_creates_the_database() {
    let dir = TempDir::new("missing");
    let root = dir.join("root");
    assert_eq!(generation(&patient(&root)), Err(StoreError::Missing));
    assert!(!root.exists());

    fs::create_dir_all(folder(&root)).unwrap();
    assert_eq!(generation(&patient(&root)), Err(StoreError::Missing));
    assert!(!db(&root).exists());
}

#[test]
fn connections_use_the_required_settings() {
    let dir = TempDir::new("pragmas");
    let root = dir.join("root");
    let store = patient(&root);
    init(&store, GENERATION).unwrap();
    let conn = connect(
        &db(&root),
        OpenFlags::SQLITE_OPEN_READ_WRITE,
        Instant::now(),
    )
    .unwrap();
    configure(&conn).unwrap();
    for (name, expected) in [
        ("secure_delete", 1),
        ("foreign_keys", 1),
        ("synchronous", 2),
        ("fullfsync", 1),
        ("checkpoint_fullfsync", 1),
    ] {
        let value: i64 = conn.pragma_query_value(None, name, |r| r.get(0)).unwrap();
        assert_eq!(value, expected, "{name}");
    }
    let mode: String = conn
        .pragma_query_value(None, "journal_mode", |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
}

/// KBP-4。`init` の途中で止まると、名前を変える前なら何もなく、やり直せる。後ならすべてある
#[test]
fn kbp_4_init_stopped_midway_leaves_all_or_nothing() {
    for point in POINTS.iter().filter(|point| point.starts_with("init:")) {
        let done = *point == "init:placed";
        let dir = TempDir::new("init-stop");
        let root = dir.join("root");
        let mut child = Process::init(&root, Some(point));
        child.wait_for(REACHED);
        child.kill();

        let store = patient(&root);
        let started = Instant::now();
        if done {
            assert_eq!(generation(&store).as_deref(), Ok(GENERATION), "{point}");
            let again = init(&store, OTHER_GENERATION);
            assert_eq!(again, Err(StoreError::AlreadyExists), "{point}");
        } else {
            assert_eq!(generation(&store), Err(StoreError::Missing), "{point}");
            assert_eq!(init(&store, OTHER_GENERATION), Ok(()), "{point}");
            let generation = generation(&store);
            assert_eq!(generation.as_deref(), Ok(OTHER_GENERATION), "{point}");
        }
        assert_eq!(store.actors().unwrap().all.len(), 1, "{point}");
        assert!(started.elapsed() < Duration::from_secs(30), "{point}");
        let names: Vec<_> = contents(&root).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["kbp.sqlite3", "lock"], "{point}");
        let conn = Connection::open(db(&root)).unwrap();
        let check: String = conn
            .pragma_query_value(None, "integrity_check", |r| r.get(0))
            .unwrap();
        assert_eq!(check, "ok", "{point}");
    }
}

/// 9章「同じ鍵」。上限まで待って `busy` を返し、放されれば待っていた方が取る
#[test]
fn the_lock_is_waited_for_and_freed_when_its_holder_dies() {
    let dir = TempDir::new("lock");
    let root = dir.join("root");
    let mut child = Process::init(&root, Some("init:locked"));
    child.wait_for(REACHED);

    let limit = Duration::from_millis(300);
    let started = Instant::now();
    assert_eq!(
        init(&store(&root, limit), GENERATION),
        Err(StoreError::Busy)
    );
    assert!(started.elapsed() >= limit);
    assert!(!db(&root).exists());

    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| init(&patient(&root), OTHER_GENERATION));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!waiting.is_finished());
        let killed = Instant::now();
        child.kill();
        assert_eq!(waiting.join().unwrap(), Ok(()));
        assert!(killed.elapsed() < Duration::from_secs(30));
    });
}

/// 眠っている間に上限を過ぎたら、その時に空いていても取らない
#[test]
fn nothing_is_tried_after_the_deadline() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    for (limit, freed, expected) in [
        (25, 25, false),
        (25, 26, false),
        (25, 15, true),
        (0, 0, true),
    ] {
        let clock = std::cell::Cell::new(start);
        let taken = wait_until(
            at(limit),
            || clock.get(),
            |time| clock.set(clock.get() + time),
            || Ok::<_, ()>(clock.get() >= at(freed)),
        );
        assert_eq!(taken, Ok(expected), "{limit} {freed}");
    }
}

/// 読むだけなら、鍵を取らない
#[test]
fn reading_does_not_take_the_lock() {
    let dir = TempDir::new("read");
    let root = dir.join("root");
    init(&patient(&root), GENERATION).unwrap();
    let mut child = Process::init(&root, Some("init:locked"));
    child.wait_for(REACHED);
    let reader = store(&root, Duration::ZERO);
    assert_eq!(generation(&reader).as_deref(), Ok(GENERATION));
}

/// 読むだけの操作は、待ちの設定が0でも、DBと索引の短い間の鍵を待つ。書く側が接続を閉じる間などに当たる
#[test]
fn a_short_database_lock_does_not_make_a_read_busy() {
    let dir = TempDir::new("read-held");
    let root = made(&dir, "root");
    drop(patient(&root).index().unwrap());
    let reader = store(&root, Duration::ZERO);
    // SQLiteの鍵を、少しの間だけ持つ
    let held = |name: &str| {
        let conn = Connection::open(folder(&root).join(name)).unwrap();
        let hold = "PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; CREATE TABLE held(a);";
        conn.execute_batch(hold).unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(conn);
        })
    };
    let release = held("kbp.sqlite3");
    assert_eq!(generation(&reader).as_deref(), Ok(GENERATION));
    release.join().unwrap();
    let release = held("index.sqlite3");
    assert!(reader.documents().unwrap().is_some());
    release.join().unwrap();
}

#[test]
fn concurrent_init_creates_the_database_once() {
    let dir = TempDir::new("init-race");
    let root = dir.join("root");
    let children: Vec<_> = (0..6).map(|_| Process::init(&root, None)).collect();
    let mut results: Vec<String> = children
        .into_iter()
        .map(|mut child| {
            let output = BufReader::new(child.0.stdout.as_mut().unwrap());
            let line = output.lines().map(Result::unwrap);
            line.filter_map(|l| Some(l.split_once("result=")?.1.to_owned()))
                .next()
                .unwrap()
        })
        .collect();
    results.sort();
    assert_eq!(results[..5], ["Err(AlreadyExists)"; 5]);
    assert_eq!(results[5], "Ok(())");
    assert_eq!(generation(&patient(&root)).as_deref(), Ok(GENERATION));
}

/// フォルダの中も含めた、あるもの全部の、名前と中身。共有メモリと、空のWALは、読むだけでもできてよいので除く
fn contents(root: &Path) -> Vec<(String, Vec<u8>)> {
    let (mut files, mut waiting) = (Vec::new(), vec![folder(root)]);
    while let Some(own) = waiting.pop() {
        let all = fs::read_dir(own).unwrap().map(|own| own.unwrap().path());
        let (folders, more): (Vec<_>, Vec<_>) = all.partition(|path| path.is_dir());
        files.extend(more);
        waiting.extend(folders);
    }
    let mut all: Vec<_> = files
        .into_iter()
        .map(|path| {
            let name = path.strip_prefix(folder(root)).unwrap();
            let name = name.to_str().unwrap().replace('\\', "/");
            (name, fs::read(path).unwrap())
        })
        .filter(|(name, bytes)| {
            !name.ends_with("-shm") && !(name.ends_with("-wal") && bytes.is_empty())
        })
        .collect();
    all.sort();
    all
}

/// 同じ中身の、別の場所を作る
fn copy_to(from: &Path, root: &Path) {
    for (name, bytes) in contents(from) {
        let to = folder(root).join(name);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::write(to, bytes).unwrap();
    }
}

/// このプロセスの中で、`point` で落ちたことにする。取引は取り消される。着いたかを返す
fn crash_at(point: &'static str, work: impl FnOnce()) -> bool {
    interrupt(point, || std::panic::resume_unwind(Box::new(())));
    let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
    // 着かなかった割り込みを、残さない
    interrupt("claim:written", || ());
    done.is_err()
}

/// 読んでも、`init` でも、変更でも、`expected` で断り、何も変えない
fn assert_left_alone(root: &Path, name: &str, expected: impl Fn(&StoreError) -> bool) {
    // `init` が作る鍵のファイルは、先に置いておく
    fs::write(folder(root).join("lock"), "").unwrap();
    let before = contents(root);
    let store = patient(root);
    for step in 0..3 {
        let result = match step {
            0 => generation(&store).map(drop),
            1 => init(&store, OTHER_GENERATION),
            _ => change::attempt(&store),
        };
        let refused = result.as_ref().is_err_and(&expected);
        assert!(refused, "{name}: {result:?}");
        assert!(contents(root) == before, "{name}: 中身が変わった");
    }
}

fn unavailable(error: &StoreError) -> bool {
    matches!(error, StoreError::Unavailable(_) | StoreError::Damaged(_))
}

fn newer(error: &StoreError) -> bool {
    *error
        == StoreError::NewerSchema {
            found: i64::from(SCHEMA_VERSION) + 1,
            known: SCHEMA_VERSION,
        }
}

/// 消えかけのファイルに触れて断られても、少し待って見直す。断られ続ければ、そのまま伝える
#[test]
fn a_brief_refusal_by_the_os_is_looked_at_again() {
    let denied = || std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    let times = std::cell::Cell::new(0);
    let look = || {
        times.set(times.get() + 1);
        if times.get() < 4 {
            Err(denied())
        } else {
            Ok(())
        }
    };
    assert_eq!(crate::store::settled(look).is_ok(), cfg!(windows));
    let refused = crate::store::settled(|| Err::<(), _>(denied())).unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied);
}

/// 落ちた後のように、閉じてもWALを残す接続
fn raw(root: &Path) -> Connection {
    fs::create_dir_all(folder(root)).unwrap();
    let conn = Connection::open(db(root)).unwrap();
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
        .unwrap();
    conn
}

/// 開いたままにする、読むだけの接続。操作のたびにWALを書き戻して消すのを、省く
fn reader(root: &Path) -> Connection {
    let conn = Connection::open_with_flags(db(root), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    conn.query_row("SELECT 1 FROM meta", [], |_| Ok(()))
        .unwrap();
    conn
}

/// KBPの原本だという印と、形の版を書く
fn mark(conn: &Connection, version: u32) {
    conn.pragma_update(None, "application_id", APPLICATION_ID)
        .unwrap();
    conn.pragma_update(None, "user_version", version).unwrap();
}

/// `init` で作ったDB
fn made(dir: &TempDir, name: &str) -> PathBuf {
    let root = dir.join(name);
    init(&patient(&root), GENERATION).unwrap();
    root
}

fn set_newer(conn: &Connection) {
    mark(conn, SCHEMA_VERSION + 1);
    conn.execute("UPDATE meta SET schema_version = schema_version + 1", [])
        .unwrap();
}

/// 新しい版が本体にあっても、落ちた後のWALにだけあっても、変えない
#[test]
fn a_newer_database_is_left_untouched() {
    let dir = TempDir::new("newer");
    let root = made(&dir, "in-wal");
    set_newer(&raw(&root));
    assert!(!fs::read(wal(&root)).unwrap().is_empty());
    assert_left_alone(&root, "in-wal", newer);

    let root = made(&dir, "in-body");
    set_newer(&Connection::open(db(&root)).unwrap());
    assert_left_alone(&root, "in-body", newer);
    // 開く前に断るので、共有メモリもWALもできない
    assert!(!wal(&root).exists());
    assert_eq!(fs::read_dir(folder(&root)).unwrap().count(), 2);
}

/// 書き込みの途中で落ちて、復旧用のジャーナルが残ったDBを、読むだけで復旧しない
#[test]
fn a_left_journal_is_not_rolled_back() {
    let dir = TempDir::new("journal");
    for (name, is_newer) in [("same", false), ("newer", true)] {
        let source = made(&dir, &format!("{name}-source"));
        let conn = Connection::open(db(&source)).unwrap();
        if is_newer {
            set_newer(&conn);
        }
        let mode =
            conn.pragma_update_and_check(None, "journal_mode", "delete", |r| r.get::<_, String>(0));
        assert_eq!(mode.unwrap(), "delete");
        conn.execute_batch(
            "CREATE TABLE filler(x);
             INSERT INTO filler VALUES (zeroblob(400000));
             PRAGMA cache_size = 5;
             BEGIN IMMEDIATE;
             UPDATE filler SET x = randomblob(400000);",
        )
        .unwrap();
        let root = dir.join(name);
        fs::create_dir_all(folder(&root)).unwrap();
        fs::copy(db(&source), db(&root)).unwrap();
        fs::copy(journal(&source), journal(&root)).unwrap();
        assert!(fs::metadata(journal(&root)).unwrap().len() > 100_000);
        assert_left_alone(&root, name, if is_newer { newer } else { unavailable });
    }
}

/// 確定した内容がWALにだけあり、そのWALが壊れていても、未作成とみなして作り直さない
#[test]
fn a_database_with_a_broken_wal_is_not_replaced() {
    let dir = TempDir::new("broken-wal");
    for marked in [false, true] {
        // WALの印、検査値、フレームの見出し、フレームの中身
        for at in [0, 24, 40, 100] {
            let name = format!("{marked}-{at}");
            let root = dir.join(&name);
            let conn = raw(&root);
            if marked {
                mark(&conn, SCHEMA_VERSION);
            }
            conn.pragma_update(None, "journal_mode", "wal").unwrap();
            conn.execute_batch(
                "CREATE TABLE meta(one, space, schema_version, generation);
                 INSERT INTO meta VALUES (1, 'main', 1, '01QAP30VM0WSGZ9J9NX2JTGCT9');",
            )
            .unwrap();
            drop(conn);
            let mut bytes = fs::read(wal(&root)).unwrap();
            bytes[at] ^= 0xff;
            fs::write(wal(&root), bytes).unwrap();
            assert_left_alone(&root, &name, unavailable);
        }
    }
}

/// `init` の途中で、鍵を取らない操作が置いたファイルを、上書きしない
#[test]
fn files_placed_during_init_are_not_overwritten() {
    let dir = TempDir::new("placed");
    let other = made(&dir, "other");
    set_newer(&Connection::open(db(&other)).unwrap());
    for name in ["kbp.sqlite3", "kbp.sqlite3-wal", "kbp.sqlite3-journal"] {
        let root = dir.join(name);
        let (from, to) = (db(&other), folder(&root).join(name));
        interrupt("init:ready", move || {
            fs::copy(from, to).unwrap();
        });
        let refused = init(&patient(&root), GENERATION);
        assert!(
            refused.as_ref().is_err_and(unavailable),
            "{name}: {refused:?}"
        );
        let placed = (name.to_owned(), fs::read(db(&other)).unwrap());
        assert!(contents(&root) == [placed, ("lock".into(), Vec::new())]);
    }
}

/// 名前を変えるのと同時に、別のDBのWALが置かれたら、作れたことにしない
#[test]
fn init_reads_back_what_it_made() {
    let dir = TempDir::new("mixed");
    let other = made(&dir, "other");
    raw(&other)
        .execute("UPDATE meta SET generation = ?1", [OTHER_GENERATION])
        .unwrap();
    let root = dir.join("root");
    let (from, to) = (wal(&other), wal(&root));
    interrupt("init:checked", move || {
        fs::copy(from, to).unwrap();
    });
    let refused = init(&patient(&root), GENERATION);
    assert!(refused.as_ref().is_err_and(unavailable), "{refused:?}");
}

/// WMHのDBが置かれていても、KBPのDBとして開かない。WMHの形の版が新しくても、WALが残っていても同じ
#[test]
fn a_database_of_another_product_is_left_untouched() {
    let dir = TempDir::new("other-product");
    for version in [SCHEMA_VERSION, SCHEMA_VERSION + 1] {
        for in_wal in [false, true] {
            let name = format!("{version}-{in_wal}");
            let root = dir.join(&name);
            let conn = raw(&root);
            conn.execute_batch(&format!(
                "PRAGMA application_id = 0x574d4864;
                 PRAGMA user_version = {version};
                 CREATE TABLE meta(one, schema_version, generation);
                 PRAGMA journal_mode = wal;"
            ))
            .unwrap();
            if in_wal {
                let insert = "INSERT INTO meta VALUES (1, 1, ?1)";
                conn.execute(insert, [GENERATION]).unwrap();
            }
            drop(conn);
            assert_eq!(fs::metadata(wal(&root)).is_ok_and(|w| w.len() > 0), in_wal);
            assert_left_alone(&root, &name, unavailable);
        }
    }
}

/// 別の領域のDBが置かれていたら、読まない
#[test]
fn a_database_of_another_space_is_not_read() {
    let dir = TempDir::new("space");
    let root = made(&dir, "root");
    let second = store_in(&root, "second", Duration::from_secs(60));
    assert_eq!(generation(&second), Err(StoreError::Missing));
    assert_eq!(init(&second, OTHER_GENERATION), Ok(()));
    assert_eq!(generation(&second).as_deref(), Ok(OTHER_GENERATION));
    assert_eq!(generation(&patient(&root)).as_deref(), Ok(GENERATION));

    fs::copy(
        root.join("second").join("ocean").join("kbp.sqlite3"),
        db(&root),
    )
    .unwrap();
    assert_left_alone(&root, "second", unavailable);
}

/// KBPのものと分からないDBと、壊れたDBは、作り直さず、変えない
#[test]
fn an_unknown_or_broken_database_is_not_replaced() {
    let dir = TempDir::new("unknown");
    for (name, sql) in [
        ("no-mark", "CREATE TABLE meta(x);"),
        (
            "other-mark",
            "PRAGMA application_id = 7; PRAGMA user_version = 1;",
        ),
        ("only-mark", ""),
    ] {
        let root = dir.join(name);
        let conn = raw(&root);
        if name == "only-mark" {
            mark(&conn, SCHEMA_VERSION);
        }
        conn.pragma_update(None, "journal_mode", "wal").unwrap();
        conn.execute_batch(sql).unwrap();
        drop(conn);
        assert_left_alone(&root, name, unavailable);
    }

    let text = "架空の、DBではない中身";
    for (name, body, beside) in [
        ("not-a-database", Some(text.repeat(300)), None),
        ("too-short", Some("SQLite format 3\0".into()), None),
        ("empty-with-wal", Some(String::new()), Some("-wal")),
        ("empty-with-journal", Some(String::new()), Some("-journal")),
        ("only-wal", None, Some("-wal")),
        ("only-journal", None, Some("-journal")),
    ] {
        let root = dir.join(name);
        fs::create_dir_all(folder(&root)).unwrap();
        if let Some(body) = body {
            fs::write(db(&root), body).unwrap();
        }
        if let Some(end) = beside {
            fs::write(folder(&root).join(format!("kbp.sqlite3{end}")), text).unwrap();
        }
        assert_left_alone(&root, name, unavailable);
    }

    // 空の本体だけなら、まだ作っていないのと同じ
    let root = dir.join("empty");
    fs::create_dir_all(folder(&root)).unwrap();
    fs::write(db(&root), "").unwrap();
    assert_eq!(generation(&patient(&root)), Err(StoreError::Missing));
    assert_eq!(init(&patient(&root), GENERATION), Ok(()));
}

/// 印と版が合っていても、`meta` の中身が決まった形でなければ読まない
#[test]
fn a_database_with_wrong_meta_is_not_read() {
    let dir = TempDir::new("meta");
    let all = "one, space, schema_version, generation";
    for (name, columns, rows) in [
        ("good", all, "(1, 'main', 1, G)"),
        ("no-row", all, ""),
        ("no-column", "one, space, schema_version", "(1, 'main', 1)"),
        ("two-rows", all, "(1, 'main', 1, G), (2, 'main', 1, G)"),
        ("not-one", all, "(2, 'main', 1, G)"),
        ("other-space", all, "(1, 'second', 1, G)"),
        ("null-space", all, "(1, NULL, 1, G)"),
        ("old-version", all, "(1, 'main', 0, G)"),
        ("bad-generation", all, "(1, 'main', 1, 'x')"),
        ("nul-generation", all, "(1, 'main', 1, G || char(0) || 'x')"),
        ("null-generation", all, "(1, 'main', 1, NULL)"),
    ] {
        let root = dir.join(name);
        let conn = raw(&root);
        mark(&conn, SCHEMA_VERSION);
        conn.pragma_update(None, "journal_mode", "wal").unwrap();
        conn.execute_batch(&format!(
            "CREATE TABLE meta({columns}); CREATE TABLE events(seq);"
        ))
        .unwrap();
        if !rows.is_empty() {
            let rows = rows.replace('G', &format!("'{GENERATION}'"));
            conn.execute_batch(&format!("INSERT INTO meta VALUES {rows};"))
                .unwrap();
        }
        drop(conn);
        if name == "good" {
            // ほかの行が断られるのは、変えた所のせいだと分かるようにする
            assert_eq!(generation(&patient(&root)).as_deref(), Ok(GENERATION));
        } else {
            assert_left_alone(&root, name, unavailable);
        }
    }
}
