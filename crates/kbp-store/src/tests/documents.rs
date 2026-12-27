//! 元か根拠に使ったGitの文書の試験。値は、登録から素朴に求めたものと比べる。無作為の列は、`scopes.rs` と `restore.rs` に混ぜる。

use std::collections::BTreeMap;

use kbp_rules::change::{Change, Operation, Outcome};
use kbp_rules::collection::{Class, Collection, Edit, Rule, Settings, edit};
use kbp_rules::ids::Ulid;
use kbp_rules::in_git::InGit;
use kbp_rules::knowledge::{Impact, create};
use kbp_rules::objects::Obj;
use kbp_rules::refs::Ref;
use kbp_rules::scope::Wanted;
use kbp_rules::visibility::{Ai, External, Scope};
use serde_json::json;

use super::change::{OP, applied, dump, fresh, id, owner, request};
use super::collection::register;
use super::scopes::{deny, now, rows, scope};
use super::*;
use crate::{ChangeError, Done};

const COMMIT: &str = "2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb";
/// 空なら、コミットの全体
const PATHS: [&str; 5] = ["", "docs/a.md", "docs/x/b.md", "src/a.rs", "README.md"];

/// 使った文書と、パス
pub type Used = BTreeMap<Obj, Option<String>>;

fn to(path: &str) -> Ref {
    let mark = if path.is_empty() { "" } else { ":" };
    Ref::parse(&format!("git:a@{COMMIT}{mark}{path}")).unwrap()
}

/// 今のDBにある、使った文書のすべて。パスを消したものは、`None`
pub fn paths(store: &Store) -> Used {
    let sql = "SELECT documents.own || ' ' || ifnull(body, '') FROM documents LEFT JOIN texts ON texts.id = path";
    let all = rows(store, sql).into_iter().map(|own| {
        let (obj, path) = own.split_once(' ').unwrap();
        let path = !path.is_empty() && !path.contains("［消去］");
        let path = path.then(|| own.split_once(' ').unwrap().1.to_owned());
        (Obj::parse(obj).unwrap(), path)
    });
    all.collect()
}

/// 登録した取り込み元の、文書を使う
pub fn begin(store: &Store) -> Used {
    applied(register(store, fresh(), "a"));
    let own = request(Operation::Capture, Some(owner()));
    let refs = PATHS.map(to);
    applied(store.change(&own, &json!({}), |now| {
        now.use_documents(&refs, &InGit::default())?;
        // もう覚えていれば、増えない
        now.use_documents(&refs, &InGit::default())?;
        Ok::<_, ChangeError>(Outcome::default())
    }));
    let used = paths(store);
    assert_eq!(used.len(), PATHS.len());
    used
}

/// 一文字ずつ見る、型の照合
fn fits(pattern: &str, path: &str) -> bool {
    let Some(c) = pattern.chars().next() else {
        return path.is_empty();
    };
    let ends = |stop: Option<char>| {
        let end = path.find(|c| Some(c) == stop).unwrap_or(path.len());
        (0..=end).filter(|at| path.is_char_boundary(*at))
    };
    if let Some(rest) = pattern.strip_prefix("**/") {
        let deeper = path
            .match_indices('/')
            .any(|own| fits(rest, &path[own.0 + 1..]));
        return deeper || fits(rest, path);
    }
    if pattern == "**" {
        return !path.is_empty();
    }
    match c {
        '*' => ends(Some('/')).any(|at| fits(&pattern[1..], &path[at..])),
        _ => path
            .strip_prefix(c)
            .is_some_and(|rest| fits(&pattern[c.len_utf8()..], rest)),
    }
}

/// 登録から素朴に求めた値
pub fn plain(own: &Settings, path: Option<&str>) -> Scope {
    let of = |rule: &Rule| Scope {
        ai: rule.wanted.ai.clone().unwrap_or(own.scope.ai.clone()),
        external: rule.wanted.external.unwrap_or(own.scope.external),
    };
    let patterns = own.rules.iter().map(|own| &own.pattern);
    let mut texts = patterns.chain([&own.name, &own.place, &own.branch]);
    let erased = texts.any(|own| own.contains("［消去］"));
    // 消した跡のある登録では、どの型に当たるか分からない
    match path.filter(|_| !erased) {
        Some(path) => {
            let rule = own.rules.iter().find(|own| fits(&own.pattern, path));
            rule.map_or(own.scope.clone(), of)
        }
        None => own
            .rules
            .iter()
            .fold(own.scope.clone(), |sum, own| sum.combine(&of(own))),
    }
}

pub fn registered(store: &Store) -> Collection {
    store.collections().unwrap().remove(0)
}

/// 使った文書の値が、いつも今の登録のとおりか
pub fn check(store: &Store, used: &Used, why: &str) {
    let own = registered(store).settings;
    for (obj, path) in used {
        if let Some(value) = now(store, *obj) {
            assert_eq!(value, plain(&own, path.as_deref()), "{why} {path:?}");
        }
    }
}

pub fn set(store: &Store, op: Ulid, to: &Edit) -> Result<Done, ChangeError> {
    let mut own = request(Operation::CollectionEdit, Some(owner()));
    own.op = op;
    store.change(&own, &json!([]), |now| {
        let all = now.collections()?;
        let name = &all[0].settings.name;
        let done = edit(&mut fresh, &own, &now.caller, &all, name, to, None);
        done.map(|own| own.1).map_err(ChangeError::from)
    })
}

/// 登録を無作為に変える：全体の値、型一つの値、型の並び。変わる所がなければ、何もしない
pub fn change_at_random(store: &Store, roll: &mut (impl FnMut(u32) -> u32 + ?Sized)) {
    let now = registered(store).settings;
    let mut to = Edit::default();
    let wanted = |own: Scope, both: bool| Wanted {
        ai: Some(own.ai),
        external: both.then_some(own.external),
    };
    match roll(3) {
        0 => to.scope = wanted(scope(roll), roll(2) == 0),
        1 => {
            let mut rules = now.rules;
            let at = roll(rules.len() as u32) as usize;
            rules[at].wanted = match roll(3) {
                0 => Wanted::default(),
                own => wanted(scope(roll), own == 1),
            };
            to.rules = Some(rules);
        }
        _ => {
            let all = ["docs/**", "docs/*.md", "**/a.*", "src/*", "**"];
            let rules = (0..1 + roll(3)).map(|_| Rule {
                pattern: all[roll(5) as usize].into(),
                class: Class::Document,
                wanted: if roll(2) == 0 {
                    Wanted::default()
                } else {
                    wanted(scope(roll), true)
                },
            });
            to.rules = Some(rules.collect());
        }
    }
    match set(store, fresh(), &to) {
        Err(ChangeError::Refused(own)) => {
            assert_eq!(own.reason, kbp_rules::reason::Reason::NoChange)
        }
        done => drop(applied(done)),
    }
}

/// 型の値と、型の並びを、一度に厳しくする
pub fn close(store: &Store) -> Result<Done, ChangeError> {
    let rule = |pattern: &str, denied: &[&str]| Rule {
        pattern: pattern.into(),
        class: Class::Document,
        wanted: Wanted {
            ai: Some(deny(denied).ai),
            external: None,
        },
    };
    let rules = Some(vec![rule("docs/x/**", &["codex"]), rule("**", &[])]);
    set(
        store,
        id(OP),
        &Edit {
            rules,
            ..Edit::default()
        },
    )
}

/// 影響が「大」の知識を、`path` を元に作る
pub fn known(store: &Store, path: &str) -> Obj {
    let mut write = super::knowledge::write("架空", deny(&[]), &[]);
    write.basis = vec![to(path)];
    write.draft.impact = Some(Impact::High);
    let mut made = None;
    applied(super::knowledge::adopt(store, |now, asked| {
        now.use_documents(&write.basis, &InGit::default())?;
        let (obj, all) = create(&mut fresh, asked, &write, super::knowledge::talk())?;
        made = Some(obj);
        Ok::<Vec<Change>, ChangeError>(all)
    }));
    made.unwrap()
}

/// KBP-4、7、10。登録を変える途中のどこで止めても、登録、値、尋ねる変更案の全部があるか、何もない。送り直せば、一度だけ変わる
#[test]
fn kbp_4_a_changed_registration_reaches_everything_or_nothing() {
    let dir = TempDir::new("documents-stop");
    let base = made(&dir, "base");
    let store = patient(&base);
    begin(&store);
    let [near, far] = ["docs/x/b.md", "docs/a.md"].map(|path| known(&store, path));
    let asks = "SELECT target FROM proposals WHERE restores = 1 AND state = 'open'";
    let settled = |store: &Store| {
        let codex = Ai::new(
            kbp_rules::visibility::Permit::Allow,
            deny(&["codex"])
                .ai
                .except()
                .map(|own| (own.0.clone(), own.1)),
        );
        let value = |own| now(store, own).unwrap().ai;
        value(near) == codex
            && value(far) == deny(&[]).ai
            && rows(store, asks) == [near.id().to_string()]
    };
    let before = dump(&store);
    let whole = dir.join("whole");
    copy_to(&base, &whole);
    applied(close(&patient(&whole)));
    assert!(settled(&patient(&whole)));
    let all = [
        "change:decided",
        "change:applied",
        "note:synced",
        "change:committed",
    ]
    .map(String::from);
    let parts = (1..60).step_by(3).map(|at| format!("change:part:{at}"));
    let points: Vec<String> = all.into_iter().chain(parts).collect();
    std::thread::scope(|scope| {
        for points in points.chunks(6) {
            let (dir, base, before, settled) = (&dir, &base, &before, &settled);
            scope.spawn(move || {
                for point in points {
                    let root = dir.join(point.replace(':', "-"));
                    copy_to(base, &root);
                    let mut child = Process::start(&root, Some(point), Some(("close", "")));
                    let stopped = child.reaches(REACHED);
                    child.kill();
                    let store = patient(&root);
                    let saved = !stopped || point == "change:committed";
                    assert_eq!(settled(&store), saved, "{point}");
                    assert_eq!(dump(&store) == *before, !saved, "{point}");
                    let again = close(&store).unwrap();
                    assert_eq!(matches!(again, Done::Replayed(_)), saved, "{point}");
                    assert!(settled(&store), "{point}");
                }
            });
        }
    });
}

/// 元にしていない文書と、外部への範囲も、登録のとおりになる
#[test]
fn a_document_follows_its_registration_exactly() {
    let dir = TempDir::new("documents-exact");
    let store = patient(&made(&dir, "root"));
    let used = begin(&store);
    let external = Wanted {
        ai: None,
        external: Some(External::None),
    };
    for scope in [
        external,
        Wanted {
            ai: Some(deny(&["agy"]).ai),
            external: Some(External::Public),
        },
    ] {
        applied(set(
            &store,
            fresh(),
            &Edit {
                scope,
                ..Edit::default()
            },
        ));
        check(&store, &used, "");
    }
}
