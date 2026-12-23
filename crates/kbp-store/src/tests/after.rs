//! 控えの後の記録の試験。

use std::collections::{BTreeMap, BTreeSet};

use kbp_rules::change::{Change, Item, Operation, Outcome, Request};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::visibility::{External, Scope};
use serde_json::json;

use super::change::{applied, dump, fresh, owner, request};
use super::scopes::{change, deny, levels, loosen, new, now, obj, reread, rows, tighten};
use super::*;
use crate::after::{Line, Read, add_line};
use crate::{ChangeError, Reply, Warning};

const RESTARTED: [Warning; 1] = [Warning::NoteRestarted];
const FAILED: [Warning; 1] = [Warning::NoteFailed];

fn file(root: &Path) -> PathBuf {
    folder(root).join("backups").join("after.jsonl")
}

pub fn read(root: &Path) -> Read {
    Read::open(&file(root)).unwrap().expect("記録を読めない")
}

/// すべての行。途中に読めない行があれば失敗
pub fn lines(root: &Path) -> Vec<Line> {
    read(root).lines().expect("途中の行が壊れている")
}

/// `n` より後の行の、厳しくした分をすべて合わせたもの
fn noted(root: &Path, n: u64) -> Vec<(Obj, Scope)> {
    let all = lines(root).into_iter().filter(|own| own.n > n);
    all.flat_map(|own| own.tightened).collect()
}

fn number(store: &Store) -> [u32; 2] {
    let all = rows(store, "SELECT number || ' ' || note_limit FROM meta").remove(0);
    let (number, limit) = all.split_once(' ').unwrap();
    [number, limit].map(|own| own.parse().unwrap())
}

fn version(number: u32) -> Obj {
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
    pub fn take(store: &Store, root: &Path) -> Self {
        let n = file(root).exists().then(|| read(root).last.n);
        let values = values(store);
        Self {
            values,
            n: n.unwrap_or(0),
        }
    }

    /// KBPのものの今の値は、前の値に、自分と元のどれかの行の分を合わせたものと、ちょうど同じ。
    /// 相手の記録も、厳しくなった所は、自分の行にある。元は、保存とは別に、素朴にたどる
    pub fn assert_explained(&self, store: &Store, root: &Path) {
        let noted: Vec<_> = noted(root, self.n);
        let mut basis: BTreeMap<Obj, Vec<Obj>> = BTreeMap::new();
        for own in rows(store, "SELECT item || ' ' || source FROM basis") {
            let (item, source) = own.split_once(' ').unwrap();
            let [item, source] = [item, source].map(|own| Obj::parse(own).unwrap());
            basis.entry(item).or_default().push(source);
        }
        for (obj, after) in values(store) {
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

fn values(store: &Store) -> BTreeMap<Obj, [u8; 5]> {
    let all = rows(
        store,
        "SELECT key || ' ' || external || ' ' || ai FROM scopes",
    );
    let read = |own: &String| {
        let own: Vec<_> = own.splitn(3, ' ').collect();
        let external = External::from_name(own[1]).unwrap();
        let ai = crate::value::read_ai(own[2]).unwrap();
        (Obj::parse(own[0]).unwrap(), levels(&Scope { ai, external }))
    };
    all.iter().map(read).collect()
}

/// KBP-34。使う値が変わらなくても、先へ伝えたものは書く。書くのは新しく不可になった分だけで、
/// 前からの不可は書かない。初めて読んだ相手の記録は、すべて可からの差を書く
#[test]
fn kbp_34_only_the_new_denials_are_noted() {
    let dir = TempDir::new("noted");
    let root = made(&dir, "root");
    let store = patient(&root);
    let [r, k] = [obj(Kind::WmhReport, 1), version(1)];
    let next = |values: &[Scope]| {
        let n = lines(&root).len() - values.len();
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
    next(&[deny(&["claude", "codex"])]);
    loosen(&root, k, &deny(&[]));
    // 使う値はもう不可。相手が追いついた分だけが、先へ伝わる
    resync(deny(&["codex"]));
    assert_eq!(resync(deny(&["claude", "codex"])).changed, [k]);
    next(&[deny(&["claude"])]);
    assert_eq!(now(&store, k), Some(deny(&["claude"])));
    let mut to = deny(&["claude", "agy"]);
    to.external = External::Limited;
    done(&store, tighten([(k, to)]));
    let mut fresh = deny(&["agy"]);
    fresh.external = External::Limited;
    next(&[fresh]);
}

/// 強制終了の試験でする操作。初めは記録を作り、上限を伸ばし、厳しくする
pub fn child(root: &Path) {
    println!("result={:?}", tighten_far(&patient(root)));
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
                    && (lost.is_some() || !["note:ready", "note:placed"].contains(own))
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
    let next = next.replace("\"n\":2", "\"n\":3");
    for end in 0..line.len() {
        // 切れただけのものと、長さだけが先に伸びて、中身が届かなかったもの
        let zeros = [vec![0; line.len() - end - 1], vec![b'\n']].concat();
        for rest in [vec![], zeros] {
            let torn = [&line[..end], &rest].concat();
            if torn == line {
                continue;
            }
            fs::write(&path, [&good[..], &torn].concat()).unwrap();
            let own = Read::open(&path).unwrap().unwrap();
            assert_eq!(own.lines().unwrap(), kept, "{end}");
            add_line(&path, good.len(), &next).unwrap();
            let own = Read::open(&path).unwrap().unwrap().lines().unwrap();
            assert_eq!((own.len(), &own[..2]), (3, &kept[..]), "{end}");
        }
    }
    // 保存を通しても同じ
    fs::write(file(&root), [&good[..], &line[..20]].concat()).unwrap();
    let reply = done(&store, tighten([(version(1), deny(&["agy"]))]));
    assert_eq!((reply.warnings, lines(&root).len()), (vec![], 3));
}

fn set_writable(root: &Path, on: bool) {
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
    };
    let rev = store.change(&own, &json!({}), |_| {
        let (changes, items) = (Vec::new(), vec![item]);
        Ok::<_, Reason>(Outcome { changes, items })
    });
    applied(rev);
    assert_eq!(number(&store), [20_000, 21_000]);

    let conn = raw(&root);
    let copy = "INSERT INTO scopes(key, ai, external, op_id)
                SELECT ?1, ai, external, op_id FROM scopes WHERE side = 'own' LIMIT 1";
    let put = |number| conn.execute(copy, [version(number).to_string()]);
    assert_eq!(put(20_000), Ok(1));
    assert!(put(20_001).is_err());
    assert!(conn.execute("UPDATE meta SET number = 1", []).is_err());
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
        let reply = done(&store, vec![make(version(10 + at as u32))]);
        assert_eq!(reply.warnings, RESTARTED, "{at}");
        assert!(ids.insert(read(&moved).head.id), "{at}");
        assert_eq!(lines(&moved).len(), 1);
        if let Some(bytes) = own {
            let aside = format!("after.jsonl.old-{}", at + 1);
            assert_eq!(fs::read(file(&moved).with_file_name(aside)).unwrap(), bytes);
        }
        assert_eq!(
            done(&store, vec![make(version(20 + at as u32))]).warnings,
            []
        );
    }
}
