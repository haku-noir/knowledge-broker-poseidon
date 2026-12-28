//! 控えの後の記録の試験。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::change::{Change, Item, Operation, Outcome, Request};
use kbp_rules::ids::Time;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::visibility::{External, Scope};
use serde_json::json;

use super::change::{applied, dump, fresh, owner, request};
use super::scopes::{
    change, deny, dice, levels, loosen, new, now, obj, reading_in, reread, rows, rows_of, scope,
    tighten,
};
use super::*;
use crate::after::{Line, Read, add_line};
use crate::{ChangeError, Reply, Warning, Which};

const RESTARTED: [Warning; 1] = [Warning::NoteRestarted];
const FAILED: [Warning; 1] = [Warning::NoteFailed];

pub fn file(root: &Path) -> PathBuf {
    folder(root).join("backups").join("after.jsonl")
}

pub fn read(root: &Path) -> Read {
    let own = Read::open(&file(root), None, true);
    own.unwrap().expect("記録を読めない")
}

/// すべての行。つながっていなければ失敗
pub fn lines(root: &Path) -> Vec<Line> {
    let all = read(root).lines().into_iter();
    all.map(|(line, _)| line).collect()
}

/// `n` より後の行の、厳しくした分をすべて合わせたもの
fn noted(root: &Path, n: u64) -> Vec<(Obj, Scope)> {
    let all = lines(root).into_iter().filter(|own| own.n > n);
    all.flat_map(|own| own.tightened).collect()
}

fn number(store: &Store) -> [u64; 2] {
    let all = rows(store, "SELECT number || ' ' || note_limit FROM meta").remove(0);
    let (number, limit) = all.split_once(' ').unwrap();
    [number, limit].map(|own| own.parse().unwrap())
}

fn version(number: u64) -> Obj {
    let id = obj(Kind::Knowledge, 1).id();
    Obj::new(Kind::Knowledge, id, Some(number)).unwrap()
}

fn make(own: Obj) -> Change {
    Change::Create([(own, new(deny(&[]), &[]))].into())
}

fn done(store: &Store, changes: Vec<Change>) -> Reply {
    applied(change(store, fresh(), changes))
}

/// 前の値と、そこまでの記録
pub struct Snapshot {
    values: BTreeMap<Obj, [u8; 5]>,
    n: u64,
}

impl Snapshot {
    pub fn take(reader: &Connection, root: &Path) -> Self {
        let n = file(root).exists().then(|| read(root).last.n);
        let values = values_of(&rows_of(reader, VALUES));
        Self {
            values,
            n: n.unwrap_or(0),
        }
    }

    /// KBPのものの今の値は、前の値に、自分と元のどれかの行の分を合わせたものと、ちょうど同じ。
    /// 相手の記録も、厳しくなった所は、自分の行にある。元は、保存とは別に、素朴にたどる
    pub fn assert_explained(&self, reader: &Connection, root: &Path) {
        let noted: Vec<_> = noted(root, self.n);
        let mut basis: BTreeMap<Obj, Vec<Obj>> = BTreeMap::new();
        for own in rows_of(reader, "SELECT item || ' ' || source FROM basis") {
            let (item, source) = own.split_once(' ').unwrap();
            let [item, source] = [item, source].map(|own| Obj::parse(own).unwrap());
            basis.entry(item).or_default().push(source);
        }
        for (obj, after) in values_of(&rows_of(reader, VALUES)) {
            let Some(before) = self.values.get(&obj) else {
                continue;
            };
            let (mut sources, mut waiting) = (BTreeSet::new(), vec![obj]);
            while let Some(own) = waiting.pop() {
                if sources.insert(own) {
                    waiting.extend(basis.get(&own).into_iter().flatten());
                }
            }
            let mut expected = *before;
            for (_, own) in noted.iter().filter(|(root, _)| sources.contains(root)) {
                for (level, own) in expected.iter_mut().zip(levels(own)) {
                    *level = own.min(*level);
                }
            }
            for ((before, after), expected) in before.iter().zip(after).zip(expected) {
                // 緩むのは、人が緩めたものと、相手の側で緩んだ記録
                let same = after == expected || (after > *before && expected == *before);
                let looser = !obj.kind().is_own() && after > expected;
                let tightened = after < *before;
                assert!(same || (looser && !tightened), "{obj} {noted:?}");
            }
        }
    }
}

pub const VALUES: &str = "SELECT key || ' ' || external || ' ' || ai FROM scopes";

pub fn values_of(all: &[String]) -> BTreeMap<Obj, [u8; 5]> {
    let read = |own: &String| {
        let own: Vec<_> = own.splitn(3, ' ').collect();
        let external = External::from_name(own[1]).unwrap();
        let ai = crate::value::read_ai(own[2]).unwrap();
        (Obj::parse(own[0]).unwrap(), levels(&Scope { ai, external }))
    };
    all.iter().map(read).collect()
}

/// KBP-34。使う値が変わらなくても、先へ伝えたものは書く。書くのは新しく不可になった分だけで、
/// 前からの不可は書かない。初めて読んだ相手の記録は、すべて可からの差を書く。伝わって厳しくなったものの分も書く
#[test]
fn kbp_34_only_the_new_denials_are_noted() {
    let dir = TempDir::new("noted");
    let root = made(&dir, "root");
    let store = patient(&root);
    let [r, k] = [obj(Kind::WmhReport, 1), version(1)];
    let next = |values: &[Scope]| {
        let n = lines(&root).len() - 1;
        let own: Vec<_> = noted(&root, n as u64)
            .into_iter()
            .map(|own| own.1)
            .collect();
        assert_eq!(own, values);
    };
    reread(&store, 1, r, deny(&["claude"]));
    next(&[deny(&["claude"])]);
    done(
        &store,
        vec![Change::Create([(k, new(deny(&[]), &[r]))].into())],
    );
    // 相手が控えから戻って可に見え、不可を保った。その間に、人がKを緩めた
    let mut at = 1;
    let mut seen = || {
        at += 1;
        let [before, after] = [at; 2].map(kbp_rules::ids::Ulid::from_bits);
        Some(crate::Seen { before, after })
    };
    let mut resync = |value: Scope| {
        let reads = store.reads(&[r]).unwrap()[&r];
        let (obj, seen) = (r, seen());
        let read = [crate::Reading {
            shut: false,
            obj,
            reads,
            seen,
            value,
        }];
        store
            .reread(fresh(), kbp_rules::ids::Time(2), &read)
            .unwrap()
    };
    let before = lines(&root);
    resync(deny(&[]));
    assert_eq!(lines(&root), before);
    loosen(&root, k, &deny(&[]));
    assert_eq!(resync(deny(&["claude", "codex"])).changed, [k]);
    next(&[(); 2].map(|()| deny(&["claude", "codex"])));
    loosen(&root, k, &deny(&[]));
    // 使う値はもう不可。相手が追いついた分だけが、先へ伝わる
    resync(deny(&["codex"]));
    assert_eq!(resync(deny(&["claude", "codex"])).changed, [k]);
    next(&[(); 2].map(|()| deny(&["claude"])));
    assert_eq!(now(&store, k), Some(deny(&["claude"])));
    let mut to = deny(&["claude", "agy"]);
    to.external = External::Limited;
    done(&store, tighten([(k, to)]));
    let mut fresh = deny(&["agy"]);
    fresh.external = External::Limited;
    next(&[fresh]);
}

/// 強制終了の試験でする操作。初めは記録を作り、上限を伸ばし、厳しくする
/// `first` は、初めの変更だけを行う
pub fn child(root: &Path, task: &str) {
    let store = patient(root);
    match task {
        "first" => drop(done(&store, vec![make(version(600))])),
        _ => println!("result={:?}", tighten_far(&store)),
    }
}

fn tighten_far(store: &Store) -> Result<Reply, ChangeError> {
    let mut changes = vec![make(version(900))];
    changes.extend(tighten([(version(1), deny(&["codex"]))]));
    change(store, fresh(), changes).map(|own| applied(Ok(own)))
}

/// KBP-33、34。どこで止めても、確定した「厳しくしたこと」は記録にあり、使った番号は上限以下で、
/// 記録は読める。同じ記録か、失われていれば新しい記録で、続けられる
#[test]
fn kbp_34_stopped_anywhere_the_record_is_ahead_of_the_database() {
    let dir = TempDir::new("after-stop");
    std::thread::scope(|scope| {
        for lost in [None, Some("missing"), Some("broken")] {
            for point in POINTS.iter().filter(|own| {
                let used = own.starts_with("change:") || own.starts_with("note:");
                used && (**own != "note:aside" || lost == Some("broken"))
                    && (lost.is_some()
                        || !["note:ready", "note:placed", "note:started"].contains(own))
            }) {
                let root = made(
                    &dir,
                    &format!("{lost:?}-{point}").replace([':', '"', '(', ')'], ""),
                );
                scope.spawn(move || {
                    let store = patient(&root);
                    done(&store, vec![make(version(1))]);
                    let first = read(&root).head;
                    match lost {
                        Some("missing") => fs::remove_file(file(&root)).unwrap(),
                        Some(_) => fs::write(file(&root), "壊れた中身\n").unwrap(),
                        None => {}
                    }
                    let mut child = Process::start(&root, Some(point), Some(("after", "")));
                    child.wait_for(REACHED);
                    child.kill();
                    let committed = now(&store, version(1)) == Some(deny(&["codex"]));
                    assert_eq!(committed, *point == "change:committed", "{point}");
                    if committed {
                        assert_eq!(noted(&root, 0), [(version(1), deny(&["codex"]))]);
                        assert!(read(&root).last.limit >= 900);
                        assert_eq!(number(&store), [900, 1900]);
                    }
                    // 続けられる。失われたことは、確定するまで知らせる
                    let again = done(&store, tighten([(version(1), deny(&["agy"]))]));
                    let known = lost.is_none() || committed;
                    assert_eq!(again.warnings == RESTARTED, !known, "{point}");
                    let all = noted(&root, 0);
                    assert!(all.contains(&(version(1), deny(&["agy"]))), "{point}");
                    assert_eq!(read(&root).head == first, lost.is_none(), "{point}");
                    assert_eq!(read(&root).last.limit, number(&store)[1]);
                });
            }
        }
    });
}

/// 途中で切れた最後の行は、どこで切れていても、読むときに捨て、次の行とつながらない
#[test]
fn a_torn_last_line_is_dropped_and_not_joined() {
    let dir = TempDir::new("torn");
    let root = made(&dir, "root");
    let store = patient(&root);
    done(&store, vec![make(version(1))]);
    done(&store, tighten([(version(1), deny(&["codex"]))]));
    let good = fs::read(file(&root)).unwrap();
    let kept = lines(&root);
    let path = dir.join("copy.jsonl");
    let line = good.split_inclusive(|b| *b == b'\n').next_back().unwrap();
    let next = String::from_utf8(line.to_vec()).unwrap();
    let old = &lines(&root)[1].chain;
    let next = next.replace("\"n\":2", "\"n\":3");
    let next = next.replace(old.as_str(), &read(&root).chain);
    let lines_of = |own: Option<Read>| {
        let own = own.unwrap().lines().into_iter();
        own.map(|(line, _)| line).collect::<Vec<_>>()
    };
    for end in 0..line.len() {
        // 切れただけのものと、長さだけが先に伸びて、中身が届かなかったもの
        let zeros = [vec![0; line.len() - end - 1], vec![b'\n']].concat();
        for rest in [vec![], zeros] {
            let torn = [&line[..end], &rest].concat();
            if torn == line {
                continue;
            }
            let torn = [&good[..], &torn].concat();
            let own = Read::parse(torn.clone(), None, true).unwrap();
            assert_eq!(lines_of(own), kept, "{end}");
            // 書き足すときは、残りの長さだけが効く
            if end % 40 == 0 || end + 1 == line.len() {
                fs::write(&path, torn).unwrap();
                add_line(&path, good.len(), &next).unwrap();
                let own = lines_of(Read::open(&path, None, true).unwrap());
                assert_eq!((own.len(), &own[..2]), (3, &kept[..]), "{end}");
            }
        }
    }
    // 保存を通しても同じ
    fs::write(file(&root), [&good[..], &line[..20]].concat()).unwrap();
    let reply = done(&store, tighten([(version(1), deny(&["agy"]))]));
    assert_eq!((reply.warnings, lines(&root).len()), (vec![], 3));
}

pub fn set_writable(root: &Path, on: bool) {
    let mut own = fs::metadata(file(root)).unwrap().permissions();
    own.set_readonly(!on);
    fs::set_permissions(file(root), own).unwrap();
}

/// 記録を書けなくても、厳しくすることは止めずに知らせ、書けるようになったら足す。番号は、
/// 上限に届いたら断り、何も変えない
#[test]
fn kbp_34_a_record_that_cannot_be_written_is_caught_up_later() {
    let dir = TempDir::new("read-only");
    let root = made(&dir, "root");
    let store = patient(&root);
    let [a, b] = [version(1), version(2)];
    done(&store, vec![make(a), make(b)]);
    let reads = |own: &Reply| own.warnings.clone();
    set_writable(&root, false);
    assert_eq!(
        reads(&done(&store, tighten([(a, deny(&["codex"]))]))),
        FAILED
    );
    assert_eq!(reads(&done(&store, tighten([(b, deny(&["agy"]))]))), FAILED);
    let late = done(&store, tighten([(a, deny(&["claude"]))]));
    assert_eq!(reads(&late), FAILED);
    assert_eq!(now(&store, a), Some(deny(&["claude", "codex"])));
    assert_eq!(noted(&root, 0), []);

    // 上限までは続け、伸ばせないことを知らせる
    let reply = done(&store, vec![make(version(1000))]);
    assert_eq!(
        (reads(&reply), number(&store)),
        (FAILED.into(), [1000, 1000])
    );
    let before = dump(&store);
    let over = change(&store, fresh(), vec![make(version(1001))]);
    let refused = Err(ChangeError::Refused(Reason::NumbersRunOut.into()));
    assert_eq!(over, refused);
    let mut over = vec![make(version(1001))];
    over.extend(tighten([(b, deny(&["claude"]))]));
    assert_eq!(change(&store, fresh(), over), refused);
    assert!(dump(&store) == before);

    // 何も変えない読み直しでも、足される
    set_writable(&root, true);
    let doc = obj(Kind::Document, 1);
    reread(&store, 1, doc, deny(&[]));
    let expected = [(a, deny(&["claude", "codex"])), (b, deny(&["agy"]))];
    assert_eq!(noted(&root, 0), expected);
    assert_eq!(number(&store), [1000, 2000]);
    let reply = done(&store, vec![make(version(1001))]);
    assert_eq!((reads(&reply), lines(&root).len()), (vec![], 3));
    assert_eq!(noted(&root, 0), expected);
}

/// 記録を初めから作れない場所では、番号を使う操作だけを断る
#[test]
fn kbp_33_no_number_is_used_without_a_record() {
    let dir = TempDir::new("no-record");
    let root = made(&dir, "root");
    let store = patient(&root);
    fs::write(folder(&root).join("backups"), "フォルダではない").unwrap();
    let both = [Warning::NoteFailed, Warning::BackupFailed];
    let entry = obj(Kind::Entry, 1);
    assert_eq!(done(&store, vec![make(entry)]).warnings, both);
    assert_eq!(
        done(&store, tighten([(entry, deny(&["agy"]))])).warnings,
        both
    );
    let refused = Err(ChangeError::Refused(Reason::NumbersRunOut.into()));
    assert_eq!(change(&store, fresh(), vec![make(version(1))]), refused);
    fs::remove_file(folder(&root).join("backups")).unwrap();
    assert_eq!(done(&store, vec![make(version(1))]).warnings, []);
    assert_eq!(noted(&root, 0), [(entry, deny(&["agy"]))]);
}

/// 上限は、残りが半分を切ったら1000先へ伸ばす。版にも、返事の更新番号にも効く。DBは、
/// 使ったことになっていない番号の行を受けない
#[test]
fn kbp_33_every_number_is_within_the_noted_limit() {
    let dir = TempDir::new("limit");
    let root = made(&dir, "root");
    let store = patient(&root);
    for (used, limit) in [
        (500, 1000),
        (501, 1501),
        (1001, 1501),
        (1002, 2002),
        (9000, 10_000),
    ] {
        done(&store, vec![make(version(used))]);
        assert_eq!(number(&store), [used, limit]);
        assert_eq!(read(&root).last.limit, limit);
    }
    // 相手のTurnの番号は、KBPの番号ではない
    let turn = Obj::new(Kind::Turn, fresh(), Some(70_000)).unwrap();
    reread(&store, 1, turn, deny(&[]));
    assert_eq!(number(&store), [9000, 10_000]);
    let own = Request {
        op: fresh(),
        ..request(Operation::Capture, Some(owner()))
    };
    let item = Item {
        obj: obj(Kind::Entry, 1),
        state: None,
        rev: Some(20_000),
        made: false,
        ai: None,
        restored_from: None,
    };
    let rev = store.change(&own, &json!({}), |_| {
        Ok::<_, Reason>(Outcome {
            items: vec![item],
            ..Outcome::default()
        })
    });
    applied(rev);
    assert_eq!(number(&store), [20_000, 21_000]);

    let conn = raw(&root);
    let copy = "INSERT INTO scopes(key, ai, external, op_id)
                SELECT ?1, ai, external, op_id FROM scopes WHERE side = 'own' LIMIT 1";
    let put = |number| conn.execute(copy, [version(number).to_string()]);
    assert_eq!(put(20_000), Ok(1));
    assert!(put(20_001).is_err());
    for smaller in ["number = 1", "note_limit = note_limit - 1"] {
        let smaller = format!("UPDATE meta SET {smaller}");
        assert!(conn.execute(&smaller, []).is_err());
    }
}

/// フォルダごと動かした後は、場所だけを直して続ける。記録だけが古いものか、別のものに替わるか、
/// 消えれば、よけて新しく始め、知らせる
#[test]
fn kbp_34_a_replaced_record_is_noticed_and_a_moved_one_is_not() {
    let dir = TempDir::new("moved");
    let root = made(&dir, "root");
    done(&patient(&root), vec![make(version(1))]);
    let old = fs::read(file(&root)).unwrap();
    done(&patient(&root), tighten([(version(1), deny(&["codex"]))]));
    let before = read(&root);

    let moved = dir.join("moved");
    fs::rename(&root, &moved).unwrap();
    let store = patient(&moved);
    assert_eq!(done(&store, vec![make(version(2))]).warnings, []);
    let after = read(&moved);
    assert_eq!((after.head.id, after.last), (before.head.id, before.last));
    assert!(read(&moved).head != before.head);
    assert_eq!(noted(&moved, 0).len(), 1);

    let mut ids = BTreeSet::from([after.head.id]);
    let other = fs::read(file(&{
        let other = made(&dir, "other");
        done(&patient(&other), vec![make(version(1))]);
        other
    }));
    let replaced = [Some(old), Some(other.unwrap()), Some("{}\n".into()), None];
    for (at, own) in replaced.into_iter().enumerate() {
        match &own {
            Some(bytes) => fs::write(file(&moved), bytes).unwrap(),
            None => fs::remove_file(file(&moved)).unwrap(),
        }
        let reply = done(&store, vec![make(version(10 + 2 * at as u64))]);
        assert_eq!(reply.warnings, RESTARTED, "{at}");
        assert!(ids.insert(read(&moved).head.id), "{at}");
        assert_eq!(lines(&moved).len(), 1);
        if let Some(bytes) = own {
            let aside = format!("after.jsonl.old-{}", at + 1);
            assert_eq!(fs::read(file(&moved).with_file_name(aside)).unwrap(), bytes);
        }
        assert_eq!(
            done(&store, vec![make(version(11 + 2 * at as u64))]).warnings,
            []
        );
    }
}

/// 二組に写して別々に進め、一方の記録をもう一方に置いても、同じ番号と大きい `n` にだまされない
#[test]
fn kbp_34_a_record_that_went_another_way_is_not_continued() {
    let dir = TempDir::new("forked");
    let root = made(&dir, "root");
    done(&patient(&root), vec![make(version(1)), make(version(2))]);
    let other = dir.join("other");
    copy_to(&root, &other);
    done(&patient(&root), tighten([(version(1), deny(&["codex"]))]));
    done(&patient(&root), vec![make(version(3000))]);
    for name in ["claude", "agy", "p1"] {
        done(&patient(&other), tighten([(version(2), deny(&[name]))]));
    }
    let (ours, theirs) = (read(&root), read(&other));
    assert_eq!(ours.head.id, theirs.head.id);
    assert!(theirs.last.n > ours.last.n);
    fs::copy(file(&other), file(&root)).unwrap();
    assert_eq!(done(&patient(&root), vec![]).warnings, RESTARTED);
    assert_ne!(read(&root).head.id, ours.head.id);
    assert!(read(&root).last.limit >= 4000);
    // 二組のどちらで新しく始めても、同じ番号にはならない
    let op = fresh();
    for root in [&root, &other] {
        fs::remove_file(file(root)).unwrap();
        let again = applied(change(&patient(root), op, vec![]));
        assert_eq!(again.warnings, RESTARTED);
    }
    assert_ne!(read(&root).head.id, read(&other).head.id);
}

/// 記録が消えた後に、それを始めた操作を同じ時刻で送り直しても、同じ番号の記録にはならない
#[test]
fn kbp_34_a_resend_does_not_forge_the_lost_record() {
    let dir = TempDir::new("resent");
    let root = made(&dir, "root");
    let (store, op) = (patient(&root), fresh());
    applied(change(&store, op, vec![make(version(1))]));
    let noted = store.backups().unwrap()[0].note.clone().unwrap();
    done(&store, tighten([(version(1), deny(&["codex"]))]));
    assert_eq!(read(&root).head.id, noted.id);
    fs::remove_file(file(&root)).unwrap();
    match change(&store, op, vec![make(version(1))]) {
        Ok(crate::Done::Replayed(own)) => assert_eq!(own.warnings, RESTARTED),
        other => panic!("{other:?}"),
    }
    assert_ne!(read(&root).head.id, noted.id);
}

/// 断られた操作が始めた記録は、確定した記録になる。後から古いものに戻されても、続きには使わず、
/// 上限は小さくならない。失われたことは、確定した変更が知らせるまで残る
#[test]
fn kbp_33_the_record_of_a_refused_change_does_not_lower_the_limit() {
    let dir = TempDir::new("refused");
    let root = made(&dir, "root");
    let store = patient(&root);
    done(&store, vec![make(version(1))]);
    let first = fs::read(file(&root)).unwrap();
    fs::remove_file(file(&root)).unwrap();
    // 担当のいない結びつけ。当てる所で断られる
    let wrong = || {
        vec![Change::Link {
            name: fresh(),
            to: fresh(),
        }]
    };
    assert!(change(&store, fresh(), wrong()).is_err());
    let second = fs::read(file(&root)).unwrap();
    assert!(change(&store, fresh(), wrong()).is_err());
    assert_eq!(fs::read(file(&root)).unwrap(), second);
    assert_eq!(done(&store, vec![make(version(9000))]).warnings, RESTARTED);
    assert_eq!(done(&store, vec![]).warnings, []);
    for old in [first, second] {
        fs::write(file(&root), old).unwrap();
        assert_eq!(done(&store, vec![]).warnings, RESTARTED);
        assert_eq!(read(&root).last.limit, 10_000);
        assert_eq!(number(&store), [9000, 10_000]);
    }
}

/// 記録を始め、それを指す控えを作った直後に落ちて、フォルダを動かしても、同じ記録を続ける
#[test]
fn kbp_34_a_record_named_by_a_backup_survives_a_crash_and_a_move() {
    let dir = TempDir::new("crash-move");
    for point in ["note:started", "backup:placed", "note:synced"] {
        let root = made(&dir, &point.replace(':', "-"));
        let mut child = Process::start(&root, Some(point), Some(("after", "first")));
        child.wait_for(REACHED);
        child.kill();
        let first = read(&root).head.id;
        let moved = dir.join(format!("moved-{}", point.replace(':', "-")));
        fs::rename(&root, &moved).unwrap();
        let store = patient(&moved);
        assert_eq!(done(&store, vec![make(version(1))]).warnings, []);
        assert_eq!(read(&moved).head.id, first);
        let noted = store.backups().unwrap()[0].note.clone().unwrap();
        let all = read(&moved).lines();
        assert!(
            all.iter()
                .any(|(line, chain)| (line.n, chain) == (noted.n, &noted.chain))
        );
    }
}

/// 控え一つと、その後の行だけから、値を組み立てる単純な計算
struct Held {
    note: crate::Note,
    /// 当て終わった行
    n: u64,
    values: BTreeMap<Obj, [u8; 5]>,
    derived: BTreeMap<Obj, Vec<Obj>>,
}

impl Held {
    fn new(own: &crate::Backup) -> Self {
        let conn = Connection::open(&own.path).unwrap();
        let note = own.note.clone().unwrap();
        let mut derived: BTreeMap<Obj, Vec<Obj>> = BTreeMap::new();
        for own in rows_of(&conn, "SELECT source || ' ' || item FROM basis") {
            let (source, item) = own.split_once(' ').unwrap();
            let [source, item] = [source, item].map(|own| Obj::parse(own).unwrap());
            derived.entry(source).or_default().push(item);
        }
        Self {
            n: note.n,
            note,
            values: values_of(&rows_of(&conn, VALUES)),
            derived,
        }
    }

    /// 控えが指す行が、記録の中にあるか。あれば、まだ当てていない行を当てる
    fn follow(&mut self, all: &[(Line, String)]) -> bool {
        let same =
            |(line, chain): &(Line, String)| (line.n, chain) == (self.note.n, &self.note.chain);
        if !all.iter().any(same) {
            return false;
        }
        let from = self.n;
        for (line, _) in all.iter().filter(|(line, _)| line.n > from) {
            for (root, own) in &line.tightened {
                let (mut reached, mut waiting) = (BTreeSet::new(), vec![*root]);
                while let Some(obj) = waiting.pop() {
                    if reached.insert(obj) {
                        waiting.extend(self.derived.get(&obj).into_iter().flatten());
                    }
                }
                for obj in reached {
                    let Some(value) = self.values.get_mut(&obj) else {
                        continue;
                    };
                    for (level, own) in value.iter_mut().zip(levels(own)) {
                        *level = own.min(*level);
                    }
                }
            }
            self.n = line.n;
        }
        true
    }
}

/// KBP-33、34。作る、厳しくする、読み直す、人が緩める、断られる、途中で落ちる、記録を書けない、
/// フォルダを動かす、記録が消えるか別のものに替わる、を無作為に行う。どの控えに、その後の行を当てても、
/// 書けていない分がなければ、本当の値より緩くない。記録の上限は、いつも確定した番号以上
#[test]
fn kbp_34_a_backup_and_the_later_lines_are_never_looser() {
    let dir = TempDir::new("replay");
    let counts = std::thread::scope(|scope| {
        let rounds = [10, 11, 12, 13, 14, 15].map(|round| {
            let dir = &dir;
            scope.spawn(move || replay(dir, round))
        });
        rounds.map(|own| own.join().unwrap())
    });
    // どの場面も、十分に起きている
    let sums = [0, 1, 2, 3, 4].map(|at| counts.iter().map(|own| own[at]).sum::<usize>());
    assert!(sums.iter().all(|sum| *sum > 10), "{counts:?}");
}

/// 控えと比べた、書けていない分があった、途中で落ちた、新しく始めた、確定しなかった行が残った、の
/// それぞれの回数を返す
fn replay(dir: &TempDir, round: u32) -> [usize; 5] {
    let mut dice = dice(round);
    let roll = &mut dice;
    let place = |at: u32| dir.join(format!("{round}-{at}"));
    let (mut root, mut moves) = (made(dir, &format!("{round}-0")), 0);
    let peers = [1, 2, 3].map(|at| obj(Kind::WmhReport, at));
    let mut world = [1_u128; 3];
    for peer in peers {
        reread(&patient(&root), 1, peer, deny(&[]));
    }
    let (mut items, mut last): (Vec<Obj>, u64) = (Vec::new(), 0);
    let (mut held, mut counts): (Vec<Held>, _) = (Vec::new(), [0; 5]);
    let (mut writable, mut fork, mut old): (_, Option<PathBuf>, _) =
        (true, None, fs::read(file(&root)).unwrap());
    let mut reader = Some(super::reader(&root));
    for step in 0..110 {
        let store = patient(&root);
        let mut some = vec![];
        for _ in 0..1 + roll(2) {
            some.push(match items.is_empty() || roll(4) == 0 {
                true => peers[roll(3) as usize],
                false => items[roll(items.len() as u32) as usize],
            });
        }
        let own = some.iter().copied().find(|own| own.kind().is_own());
        let next = version(last + 1 + u64::from(roll(400)));
        let create = vec![Change::Create([(next, new(scope(roll), &some))].into())];
        // 番号が上限に届いて断られるのも、あってよい
        let mut made = |changes| match change(&store, fresh(), changes) {
            Ok(_) => (last, _) = (next.part().unwrap(), items.push(next)),
            Err(error) => {
                assert_eq!(error, ChangeError::Refused(Reason::NumbersRunOut.into()));
            }
        };
        match roll(18) {
            0..4 => made(create),
            4..7 if own.is_some() => {
                done(&store, tighten([(own.unwrap(), scope(roll))]));
            }
            7..10 => {
                // 時々、相手が控えから戻る
                let at = roll(3) as usize;
                world[at] += u128::from(roll(3) == 0);
                let reads = store.reads(&[peers[at]]).unwrap()[&peers[at]];
                let read = [reading_in(peers[at], reads, scope(roll), [world[at]; 2])];
                store.reread(fresh(), Time(1), &read).unwrap();
            }
            10 if own.is_some() => loosen(&root, own.unwrap(), &deny(&[])),
            11 => {
                let (name, to) = (fresh(), fresh());
                let wrong = [create, vec![Change::Link { name, to }]].concat();
                assert!(change(&store, fresh(), wrong).is_err());
            }
            12 | 13 => {
                // 途中で落ちる。取引は取り消され、足した行だけが残ることがある
                let points = [
                    "change:decided",
                    "change:applied",
                    "note:written",
                    "note:synced",
                ];
                let mut both = create;
                let at = points[roll(4) as usize];
                both.extend(
                    own.into_iter()
                        .flat_map(|own| tighten([(own, scope(roll))])),
                );
                let mut saved = false;
                let run = || saved = change(&store, fresh(), both).is_ok();
                if crash_at(at, run) {
                    counts[2] += 1;
                } else if saved {
                    (last, _) = (next.part().unwrap(), items.push(next));
                }
            }
            14 => {
                writable = !writable;
                set_writable(&root, writable);
            }
            15 => {
                if writable {
                    let request = request(Operation::BackupCreate, Some(owner()));
                    held.push(Held::new(&store.back_up(&request, None).unwrap().backup));
                }
            }
            16 => {
                moves += 1;
                let to = place(moves);
                // 開いたままでは、動かせない
                reader = None;
                fs::rename(&root, &to).unwrap();
                root = to;
            }
            17 if writable => {
                // 記録が、古いもの、別に進んだもの、ないもののどれかに替わる
                let theirs = fork.as_ref().map(|own| fs::read(file(own)).unwrap());
                match (roll(3), theirs) {
                    (0, _) => fs::remove_file(file(&root)).unwrap(),
                    (1, Some(theirs)) => fs::write(file(&root), theirs).unwrap(),
                    _ => fs::write(file(&root), &old).unwrap(),
                }
                let kept = rows(&store, "SELECT note_n || ' ' || note_chain FROM meta").remove(0);
                let found = Read::open(&file(&root), None, true).unwrap();
                let fits = found.is_some_and(|own| {
                    let mut all = own.lines().into_iter();
                    all.any(|(line, chain)| format!("{} {chain}", line.n) == kept)
                });
                let told = done(&store, vec![]).warnings.contains(&RESTARTED[0]);
                assert_eq!(told, !fits, "{round} {step}");
                if told {
                    counts[3] += 1;
                    let all = read(&root).lines();
                    assert!(
                        held.iter_mut().all(|own| !own.follow(&all)),
                        "{round} {step}"
                    );
                    held.clear();
                }
                // 次に使う、古い記録と、これから別に進む写し
                old = fs::read(file(&root)).unwrap();
                let other = place(1000 + step);
                copy_to(&root, &other);
                for name in ["claude", "codex", "agy"] {
                    if let Some(own) = own {
                        done(&patient(&other), tighten([(own, deny(&[name]))]));
                    }
                }
                fork = Some(other);
            }
            _ => made(create),
        }
        let reader = reader.get_or_insert_with(|| super::reader(&root));
        let sql = "SELECT concat_ws(' ', number, note_limit, note_n,
                                    (SELECT count(*) FROM unwritten)) FROM meta";
        let known = rows_of(reader, sql).remove(0);
        let known = known.split(' ').map(|own| own.parse().unwrap());
        let [number, limit, n, late]: [u64; 4] = known.collect::<Vec<_>>().try_into().unwrap();
        let read = read(&root);
        assert!(
            read.last.limit >= limit && limit >= number,
            "{round} {step}"
        );
        counts[4] += usize::from(n != read.last.n);
        let (all, late) = (read.lines(), late > 0);
        counts[1] += usize::from(late);
        let real = values_of(&rows_of(reader, VALUES));
        for own in &mut held {
            assert!(own.follow(&all), "{round} {step}");
            for (obj, value) in own.values.iter().filter(|_| !late) {
                let looser = value.iter().zip(real[obj]).any(|(own, real)| *own > real);
                assert!(!looser, "{round} {step} {obj}");
                counts[0] += 1;
            }
        }
    }
    set_writable(&root, true);
    counts
}

/// 名前を変えられないようにする。返したものを捨てるまで続く
#[cfg(windows)]
fn pin(root: &Path) -> impl Drop {
    use std::os::windows::fs::OpenOptionsExt;
    struct Held(#[allow(dead_code)] fs::File);
    impl Drop for Held {
        fn drop(&mut self) {}
    }
    // 読み書きは許し、消すことと名前を変えることを許さない
    Held(
        fs::File::options()
            .read(true)
            .share_mode(3)
            .open(file(root))
            .unwrap(),
    )
}

#[cfg(unix)]
fn pin(root: &Path) -> impl Drop {
    use std::os::unix::fs::PermissionsExt;
    struct Held(PathBuf);
    impl Drop for Held {
        fn drop(&mut self) {
            fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let folder = folder(root).join("backups");
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    Held(folder)
}

/// 記録が別のものに替わっていて、よけることもできなければ、番号を進める操作を、上限の前でも断る。
/// 番号を進めない操作は続け、よけられるようになれば、新しく始める
#[test]
fn kbp_33_no_number_is_used_beside_a_foreign_record() {
    let dir = TempDir::new("foreign");
    let root = made(&dir, "root");
    let store = patient(&root);
    done(&store, vec![make(version(1))]);
    let old = fs::read(file(&root)).unwrap();
    done(&store, vec![make(version(3000))]);
    fs::write(file(&root), old).unwrap();
    let held = pin(&root);
    let refused = Err(ChangeError::Refused(Reason::NumbersRunOut.into()));
    let more = || change(&store, fresh(), vec![make(version(3001))]);
    assert_eq!(more(), refused);
    let same = done(&store, tighten([(version(1), deny(&["codex"]))]));
    assert_eq!(same.warnings, FAILED);
    assert_eq!(number(&store), [3000, 4000]);
    assert_eq!(read(&root).last.limit, 1000);
    drop(held);
    assert_eq!(applied(more()).warnings, RESTARTED);
    assert_eq!(read(&root).last.limit, 4000);
    assert_eq!(noted(&root, 0), [(version(1), deny(&["codex"]))]);
}

/// ファイルを読めないようにする。返したものを捨てるまで続く
#[cfg(windows)]
pub(super) fn shut(path: &Path) -> impl Drop + use<> {
    use std::os::windows::fs::OpenOptionsExt;
    struct Held(#[allow(dead_code)] fs::File);
    impl Drop for Held {
        fn drop(&mut self) {}
    }
    let mut only = fs::File::options();
    // 読むことだけを断る。書くことと置き換えることは、できるままにする
    Held(only.read(true).share_mode(6).open(path).unwrap())
}

#[cfg(unix)]
pub(super) fn shut(path: &Path) -> impl Drop + use<> {
    use std::os::unix::fs::PermissionsExt;
    struct Held(PathBuf);
    impl Drop for Held {
        fn drop(&mut self) {
            fs::set_permissions(&self.0, fs::Permissions::from_mode(0o644)).unwrap();
        }
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
    Held(path.to_owned())
}

/// KBP-34。記録を一時的に読めない間の変更は、知らせて続け、記録を始め直さない。読めるようになれば、続きに足す
#[test]
fn kbp_34_a_record_that_cannot_be_read_for_a_while_is_kept() {
    let dir = TempDir::new("shut-change");
    let root = made(&dir, "root");
    let store = patient(&root);
    done(&store, vec![make(version(1))]);
    let (before, id) = (fs::read(file(&root)).unwrap(), read(&root).head.id);
    let held = shut(&file(&root));
    let own = done(&store, tighten([(version(1), deny(&["codex"]))]));
    assert_eq!(own.warnings, FAILED);
    drop(held);
    assert!(fs::read(file(&root)).unwrap() == before);
    assert!(done(&store, vec![]).warnings.is_empty());
    assert_eq!(read(&root).head.id, id);
    assert_eq!(noted(&root, 0), [(version(1), deny(&["codex"]))]);
}

/// KBP-34。記録を読めなければ、控えから戻す操作は、承知があっても断り、何も変えない。今のDBが読めなくても同じ
#[test]
fn kbp_34_a_restore_does_not_go_on_without_reading_the_record() {
    let dir = TempDir::new("shut-restore");
    let root = made(&dir, "root");
    let store = patient(&root);
    done(&store, vec![make(version(1))]);
    let own = super::restore::back_up(&store, None);
    done(&store, tighten([(version(1), deny(&["codex"]))]));
    for broken in [false, true] {
        if broken {
            super::restore::ruin(&root, 0);
        }
        let before = fs::read(file(&root)).unwrap();
        let held = shut(&file(&root));
        let asked = request(Operation::BackupRestore, Some(owner()));
        let shown = store.preview_restore(&asked, Which::Id(own.id));
        assert!(shown.is_err(), "{broken}");
        let which = Which::Id(own.id);
        let refused = super::restore::restore(&store, fresh(), which, true);
        assert!(
            matches!(
                refused,
                Err(ChangeError::Store(_) | ChangeError::Refused(_))
            ),
            "{broken}: {refused:?}"
        );
        assert_eq!(store.position().is_ok(), !broken);
        drop(held);
        assert!(fs::read(file(&root)).unwrap() == before, "{broken}");
    }
}
