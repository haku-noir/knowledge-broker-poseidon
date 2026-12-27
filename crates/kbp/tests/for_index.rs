//! KBP-11。`index` に返した1件を、受け取った側が、件の値（`ai` と `external`）だけで後から絞っても、送れないものが残らないか。
//! 中に出るものの全部の種類を一度作り、値だけをでたらめに替えて、読む操作の返事の中の参照と文章を、一つずつ確かめる。

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use common::copies::put;
use common::repos::{commit, configure, file, git};
use common::world::{self, ADMIN, AGENT, AUTOMATION, OTHER, adopt, plan};
use common::{Caller, Place};
use kbp_rules::knowledge::{Draft, Impact, Proof, Relation, relate};
use kbp_rules::objects::Obj;
use kbp_rules::refs::Ref;
use kbp_rules::visibility::{Ai, External, Permit, Provider, Reader, Scope};
use rusqlite::Connection;
use serde_json::{Value, json};

const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];
const THREAD: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A";
const TURN: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=5";
const OPEN: &str = "acz:thread/01QAP30VM0NM418HTA2QJPQM4A#turn=1";
const DOC: &str = "wmh:doc/01QAP54KK05PG9W7XCE7RJAZGE@1";
const REPORT: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCVF";
/// 受け取った側が渡し得る相手。後から増えたプロバイダも入れる
const SENT: [&str; 3] = ["claude", "codex", "new"];
/// どの題と本文にもある語
const COMMON: &str = "共通の語";

/// 文章ごとに違う目印を付ける
fn text(own: &str) -> String {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("印{next:04}{own}")
}

/// 中にある目印
fn marks(own: &str) -> impl Iterator<Item = &str> {
    own.match_indices('印')
        .filter_map(|(at, _)| own.get(at..at + 7))
}

fn scope(all: Permit, except: &[(&str, Permit)], external: External) -> Scope {
    let except = except.iter();
    let except = except.map(|(name, own)| (Provider::new(name).unwrap(), *own));
    Scope {
        ai: Ai::new(all, except),
        external,
    }
}

fn first(done: &Value) -> String {
    done["data"]["items"][0]["ref"].as_str().unwrap().into()
}

struct World {
    place: Place,
    /// 開くもの
    refs: Vec<String>,
    /// 取り込み元の文書の、参照と値
    files: Vec<(String, Scope)>,
    /// 対象の語と、同義語
    topics: Vec<String>,
    synonym: String,
    copies: Copies,
}

/// 廃止した製品の記録の写し。`goals` は、同じIDの記録を持つ2つ
struct Copies {
    talk: String,
    goals: [String; 2],
    /// ファイルにだけある本文の目印と、その写し
    marks: Vec<(String, String)>,
}

/// 同じIDの記録を持つ写しが二つあるので、二つ以上に当たる旧い参照
const SHARED: &str = "d-5a3e0000";
/// 凍結した取り込み元の報告から引く、旧いID。一つ目は本線の報告、二つ目は枝にだけある報告で、作業は同じ
const RUNS: [&str; 2] = ["x-0000aaaa", "x-0000bbbb"];
const WORK: &str = "w-1111aaaa";

/// 凍結した取り込み元を足して読み、報告の参照と値を返す。枝にだけある報告は、`codex` に送れない
fn frozen(place: &Place, syncing: &Mutex<()>) -> [(String, Scope); 2] {
    let person = place.with(&[]);
    let paths = [("open", RUNS[0]), ("hidden", RUNS[1])];
    let paths = paths.map(|(folder, run)| format!("{folder}/{run}/RESULT.md"));
    let bodies = RUNS.map(|run| {
        let title = text("の報告");
        format!("# {title}\n作業: {WORK} / 実行: {run}\n\n{COMMON}\n")
    });
    commit(place, "old", "main", "", &[file(&paths[0], &bodies[0])]);
    commit(place, "old", "side", "main", &[file(&paths[1], &bodies[1])]);
    let denied = json!({"all": "allow", "except": {"codex": "deny"}});
    let rules = json!([
        {"pattern": "hidden/**", "class": "report", "ai": denied, "external": "public"},
        {"pattern": "**", "class": "report", "external": "none"},
    ]);
    let id = "b".repeat(40);
    let input = json!({"name": "前のもの", "place": place.path("old"), "repo_id": id,
                       "ai": {"all": "allow"}, "external": "public", "rules": rules});
    {
        // 登録してから読むまでの間に、ほかの手が検索すると、読めていないと知らされる
        let _alone = syncing.lock().unwrap();
        person.ok("collection add", &PERSON, Some(&input.to_string()));
        person.ok(
            "collection freeze",
            &[&["前のもの"], &PERSON[..]].concat(),
            None,
        );
        person.ok("sync", &[&["前のもの"], &PERSON[..]].concat(), None);
    }
    let values = [
        scope(Permit::Allow, &[], External::None),
        scope(Permit::Allow, &[("codex", Permit::Deny)], External::Public),
    ];
    let mut all =
        ["main", "side"]
            .into_iter()
            .zip(paths)
            .zip(values)
            .map(|((branch, path), value)| {
                let tip = git(place, &["-C", "old", "rev-parse", branch]);
                (format!("git:{id}@{tip}:{path}"), value)
            });
    [all.next().unwrap(), all.next().unwrap()]
}

/// 会話の写しの、旧い参照
const OLD_TALK: &str = "ad:thread/cafe0000";

fn copies(place: &Place) -> Copies {
    let mut marks = Vec::new();
    // 要点にならない2つ目の記録は、ファイルにだけある
    let mut put_one = |name: &str, head: String, first: &str, second: &str| {
        let later = text(COMMON);
        let body = format!("{head}{first}{}\n\n{second}{later}\n\n", text(COMMON));
        let to = put(place, &[(name, &body)], "allow").remove(0);
        marks.push((later[..7].to_owned(), to.clone()));
        to
    };
    let said = |seq| format!("<!-- ad seq={seq} from=user at=2030-04-01T09:00:00.000Z -->\n");
    let head = format!(
        "---\narchive: ad-thread\nold: \"{OLD_TALK}\"\ntitle: {}\n---\n",
        text(COMMON)
    );
    let talk = put_one("ad-thread/cafe0000.md", head, &said(1), &said(2));
    let goals = ["aaaaaaaa", "bbbbbbbb"].map(|id| {
        let head = format!(
            "---\narchive: wp-goal\nold: \"wp:goal/photo/g-{id}\"\ntitle: {}\n\
             project: photo\nstate: closed\n---\n",
            text(COMMON)
        );
        let at = "state=current at=2030-04-01T09:00:00.000Z -->\n";
        let first = format!("<!-- wp id={SHARED} kind=decision {at}");
        let second = format!("<!-- wp id=d-{id} kind=decision {at}");
        put_one(&format!("wp-goal/g-{id}.md"), head, &first, &second)
    });
    Copies { talk, goals, marks }
}

struct Random(u64);

impl Random {
    fn roll(&mut self, most: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % most as u64) as usize
    }

    fn scope(&mut self) -> Scope {
        use Permit::{Allow, Deny};
        let external = [External::None, External::Limited, External::Public];
        let external = external[self.roll(3)];
        match self.roll(8) {
            0..4 => scope(Allow, &[], external),
            4 | 5 => scope(Allow, &[("codex", Deny)], external),
            6 => scope(Deny, &[("codex", Allow)], external),
            _ => [
                scope(Allow, &[("claude", Deny)], external),
                scope(Deny, &[("claude", Allow), ("codex", Allow)], external),
                scope(Deny, &[], external),
            ][self.roll(3)]
            .clone(),
        }
    }
}

fn agent<'a>(place: &'a Place, actor: &str, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", actor), ("KBP_FOR", reader)])
}

/// 知識。`topic` は、ほかと同じでもよい対象の語
fn known(place: &Place, topic: &str, basis: &[&str]) -> String {
    let own = Draft {
        title: text(&format!("{COMMON}の題")),
        summary: text("の要点"),
        applies_when: text("の場面"),
        exceptions: vec![text("の例外")],
        checked_scope: text("の範囲"),
        body: format!("# {}\n{COMMON}\n", text("の節")),
        topics: vec![topic.into()],
        cues: vec![text("の語")],
        impact: Some(Impact::Normal),
        ..world::draft("")
    };
    world::knows(place, None, &world::write(&own, Ai::OPEN, basis))
}

/// 知識の中身を書く変更案
fn content(action: &str, topic: &str, more: Value) -> Value {
    let mut own = json!({
        "about": text("の一言"), "reason": text("の理由"), "title": text(&format!("{COMMON}の題")),
        "summary": text("の要点"), "applies_when": text("の場面"), "exceptions": [text("の例外")],
        "checked_scope": text("の範囲"), "body": text(&format!("の本文。{COMMON}")),
        "topics": [topic], "cues": [text("の語")],
    });
    let more = more.as_object().unwrap().clone();
    own.as_object_mut().unwrap().extend(more);
    plan(action, "", own)
}

/// 型ごとに値の違う取り込み元を足し、その文書の参照と値、文書を使った投入、道具の資料を返す
fn documents(place: &Place, syncing: &Mutex<()>) -> (Vec<(String, Scope)>, String, String) {
    let claude = agent(place, AGENT, "ai:claude");
    let person = place.with(&[]);
    let bodies = ["a", "b", "c"].map(|own| format!("# {}\n{COMMON}\n", text(own)));
    let all: Vec<_> = ["a/1.md", "b/2.md", "c/3.md"]
        .into_iter()
        .zip(&bodies)
        .collect();
    let changes: Vec<_> = all.iter().map(|own| file(own.0, own.1)).collect();
    commit(place, "repo", "main", "", &changes);
    let deny = json!({"all": "allow", "except": {"codex": "deny"}});
    let rules = json!([
        {"pattern": "a/**", "class": "report", "ai": deny, "external": "public"},
        {"pattern": "b/**", "class": "report", "external": "none"},
        {"pattern": "**", "class": "document"},
    ]);
    let input = json!({"name": "架空", "place": place.path("repo"), "ai": {"all": "allow"},
                       "external": "public", "rules": rules});
    person.ok("collection add", &PERSON, Some(&input.to_string()));
    let found = {
        let _alone = syncing.lock().unwrap();
        let done = person.ok("sync", &[&["架空"], &PERSON[..]].concat(), None);
        assert_eq!(done["data"]["items"][0]["result"], "read", "{done}");
        let found = person.ok(
            "search",
            &[&[COMMON, "--in", "documents"], &PERSON[..]].concat(),
            None,
        );
        assert_eq!(found["warnings"], json!([]), "{found}");
        found
    };
    let mut files = Vec::new();
    for own in found["data"]["documents"]["items"].as_array().unwrap() {
        let name = own["ref"].as_str().unwrap().to_owned();
        let value = match name.split(':').nth(2).unwrap().chars().next() {
            Some('a') => scope(Permit::Allow, &[("codex", Permit::Deny)], External::Public),
            Some('b') => scope(Permit::Allow, &[], External::None),
            _ => Scope::OPEN,
        };
        files.push((name, value));
    }
    assert_eq!(files.len(), 3);

    // 文書は、一度使えば、保存の側から直に挙げられる
    let docs: Vec<&str> = files.iter().map(|own| &*own.0).collect();
    let used = json!({"body": text("の投入"), "basis": docs});
    let used = first(&claude.ok("capture", &[], Some(&used.to_string())));
    let tool = json!({"class": "tool", "title": text(COMMON), "summary": text("の要点"), "place": text("の場所"),
                      "caution": text("の注意"), "terms": text("の条件")});
    let source = first(&claude.ok("source add", &[], Some(&tool.to_string())));
    (files, used, source)
}

fn world() -> World {
    let place = Place::new();
    world::connected(&place);
    world::joined(&place, OTHER);
    configure(&place, "");
    for own in [TURN, OPEN, DOC.trim_end_matches("@1"), REPORT] {
        world::read_from_peer(&place, own, None);
    }
    let claude = agent(&place, AGENT, "ai:claude");
    let person = place.with(&[]);
    // 写しと凍結した取り込み元は、ほかと関係がないので、同時に作る。`sync` だけは、順に流す。ほかの `kbp` が読み直して
    // いる間の `sync` は、待たずに `busy` を返して、何も読まない
    let syncing = Mutex::new(());
    let (copies, old_reports, mut files, used, source) = std::thread::scope(|scope| {
        let copies = scope.spawn(|| copies(&place));
        let old_reports = scope.spawn(|| frozen(&place, &syncing));
        let (files, used, source) = documents(&place, &syncing);
        let (copies, old_reports) = (copies.join().unwrap(), old_reports.join().unwrap());
        (copies, old_reports, files, used, source)
    });

    let topics: Vec<String> = (0..3).map(|_| text("の対象")).collect();
    let docs: Vec<&str> = files.iter().map(|own| &*own.0).collect();
    person.ok("sync", &PERSON, None);
    let cites = known(&place, &topics[0], &[&copies.talk]);
    world::prove(
        &place,
        &cites,
        &[(
            &copies.talk,
            Proof::Case,
            &text("の抜粋"),
            Some(&text("の補足")),
        )],
    );
    let [a, b, c, d] = [0, 0, 1, 2].map(|at| known(&place, &topics[at], &[&source, docs[at]]));
    let old = known(&place, &topics[1], &[&a, REPORT]);
    world::supersede(&place, &b, &old);
    let tie = |own: &str, all: &[(Relation, &String)]| {
        let of = Obj::parse(own).unwrap();
        let all: Vec<_> = all
            .iter()
            .map(|own| (own.0, Obj::parse(own.1).unwrap()))
            .collect();
        adopt(&place, |_, _| {
            Ok(relate(&mut world::fresh, of, None, &all)?)
        });
    };
    tie(
        &a,
        &[
            (Relation::Premise, &b),
            (Relation::Conflict, &c),
            (Relation::Exception, &d),
        ],
    );
    tie(&d, &[(Relation::Conflict, &a), (Relation::General, &c)]);
    let entry =
        json!({"body": text(COMMON), "refs": [a, source, DOC, docs[0], docs[1], THREAD, "wp:a"]});
    let writer = claude.clone().set("KBP_SOURCE", TURN);
    let entry = first(&writer.ok("capture", &[], Some(&entry.to_string())));
    let said = writer.clone().set("KBP_ACTOR", THREAD);
    let said = first(&said.ok("capture", &["--body", &text("の投入")], None));
    for of in [&a, &c] {
        let notes: [_; 4] = std::array::from_fn(|_| [text("の抜粋"), text("の補足")]);
        let to = [REPORT, TURN, docs[1], &b];
        let roles = [Proof::Support, Proof::Case, Proof::Counter, Proof::Applied];
        let all = to.iter().zip(roles).zip(&notes);
        let all: Vec<_> = all
            .map(|((to, role), [own, note])| (*to, role, &**own, Some(&**note)))
            .collect();
        world::prove(&place, of, &all);
    }
    claude.ok("mark add", &[&a, "--reason", &text("の訳")], None);
    claude.ok(
        "example add",
        &[
            &a,
            "--show",
            &format!("{}を直す", topics[0]),
            "--show",
            &text("の例"),
        ],
        None,
    );

    // 判断の理由、代理の記録とその取り消し、同義語
    let judge = agent(&place, OTHER, "ai:claude").set("KBP_SOURCE", TURN);
    let mut refs = vec![
        a.clone(),
        b.clone(),
        c.clone(),
        d.clone(),
        old,
        entry.clone(),
        said,
        source.clone(),
        cites,
        copies.talk.clone(),
    ];
    refs.extend(copies.goals.iter().cloned());
    let mut put = |action: &str, own: Value| {
        let own = match action {
            "new" | "revise" => content(action, &topics[2], own),
            _ => plan(action, "", world_with(own)),
        };
        // 発端のTurnの値は、書いたものとは別に決まる
        let by = if action == "new" { &claude } else { &writer };
        let own = world::add(by, &[], &own);
        refs.push(own.clone());
        own
    };
    let taken = put("new", json!({"basis": [used, REPORT]}));
    judge.ok(
        "proposal accept",
        &[
            &taken,
            "--expect",
            "1",
            "--decided-by",
            ADMIN,
            "--note",
            &text("の一言"),
        ],
        None,
    );
    let waiting = person.ok("inbox", &PERSON, None);
    let record = &waiting["data"]["items"].as_array().unwrap().last().unwrap()["record"];
    let input = json!({"items": [{"record": record, "action": "cancel", "reason": text("の訳")}]});
    person.ok(
        "review",
        &[&PERSON[..], &["--source", TURN]].concat(),
        Some(&input.to_string()),
    );
    let synonym = text("の同義語");
    let words = put(
        "words",
        json!({"words": [{"topic": topics[0], "add": [synonym]}]}),
    );
    let two = agent(&place, OTHER, "ai:claude");
    two.ok("proposal accept", &[&words, "--expect", "1"], None);
    for op in ["proposal return", "proposal reject"] {
        let own = put(
            "revise",
            json!({"target": a, "topics": [topics[0]], "basis": [source, DOC]}),
        );
        judge.ok(
            op,
            &[
                &own,
                "--expect",
                "1",
                "--reason",
                &text("の理由"),
                "--decided-by",
                ADMIN,
            ],
            None,
        );
    }
    let proof = |to: &str| json!({"ref": to, "role": "support", "depth": "unchecked", "excerpt": text("の抜粋"), "note": text("の補足")});
    let mut ids = Vec::new();
    adopt(&place, |now, _| {
        let now = now.knowledge(Obj::parse(&a).unwrap().id())?.unwrap();
        ids.extend([now.relations[0].0, now.evidence[0].0].map(|own| own.to_string()));
        Ok(Vec::new())
    });
    let shown = person.ok("show", &[&[&*a], &PERSON[..]].concat(), None);
    let example = &shown["data"]["items"][0]["detail"]["examples"][1]["id"];
    put(
        "revise",
        json!({"target": d, "basis": [docs[0], b, TURN], "evidence": [proof(REPORT), proof(OPEN)],
                         "relations": [{"kind": "premise", "ref": b}]}),
    );
    put(
        "new",
        json!({"replaces": [c], "basis": [a, entry], "evidence": [proof(DOC)],
                      "relations": [{"kind": "conflict", "ref": d}]}),
    );
    put("retire", json!({"target": c, "replaced_by": b}));
    put(
        "link",
        json!({"target": a, "remove_relations": [ids[0]], "cancel_evidence": [{"id": ids[1], "reason": text("の訳")}],
                       "relations": [{"kind": "general", "ref": c}], "evidence": [proof(REPORT), proof(TURN)],
                       "show": [text("の例")], "remove_examples": [example]}),
    );
    refs.extend(docs.iter().map(|own| (*own).to_owned()));
    // 索引に入れた、WMHの報告と文書
    let mut copies = copies;
    let indexed = [REPORT, DOC].map(|to| {
        let [title, summary, body] = [(); 3].map(|()| text(COMMON));
        let of = to.trim_end_matches("@1");
        let marked = [&title, &summary, &body].map(|own| (own[..7].into(), of.into()));
        copies.marks.extend(marked);
        [to.into(), title, summary, format!("# 本文\n{body}\n")]
    });
    let at = "2030-04-01T09:00:00.000Z";
    let indexed = indexed
        .each_ref()
        .map(|[to, title, summary, text]| [to.as_str(), at, title, summary, text]);
    world::indexed(&place, &indexed);
    for own in old_reports {
        refs.push(own.0.clone());
        files.push(own);
    }
    World {
        place,
        refs,
        files,
        topics,
        synonym,
        copies,
    }
}

/// 一言と理由に、目印を付ける
fn world_with(mut own: Value) -> Value {
    own["about"] = text("の一言").into();
    own["reason"] = text("の理由").into();
    own
}

/// 今のDBの、値と、目印のある文章の持ち主
struct Truth<'a> {
    own: &'a World,
    values: BTreeMap<String, Scope>,
    texts: BTreeMap<String, BTreeSet<String>>,
}

/// 返事の中に見つけたもの
#[derive(Default)]
struct Told {
    /// 件の値と、中の参照。直に開いて確かめる
    refs: BTreeSet<(Scope, String)>,
    /// 件の値より厳しかったもの
    faults: BTreeSet<String>,
}

impl World {
    /// 値を持つもののすべてに、`choose` の値を入れる
    fn set(&self, mut choose: impl FnMut() -> Scope) -> Truth<'_> {
        let mut db = Connection::open(self.place.db()).unwrap();
        let tx = db.transaction().unwrap();
        let read = |sql: &str| -> Vec<[String; 2]> {
            let mut found = tx.prepare(sql).unwrap();
            let rows = found
                .query_map([], |row| Ok([row.get(0)?, row.get(1)?]))
                .unwrap();
            rows.collect::<Result<_, _>>().unwrap()
        };
        let mut values = BTreeMap::new();
        for [key, _] in read("SELECT key, '' FROM scopes ORDER BY key") {
            let own = choose();
            let except = own
                .ai
                .except()
                .map(|(name, own)| (name.as_str().to_owned(), own.name().into()));
            let ai = json!({"all": own.ai.all().name(), "except": Value::Object(except.collect())});
            let sql = "UPDATE scopes SET ai = ?2, external = ?3 WHERE key = ?1";
            tx.execute(sql, (&key, ai.to_string(), own.external.name()))
                .unwrap();
            values.insert(key, own);
        }
        let mut texts = BTreeMap::<_, BTreeSet<_>>::new();
        for [obj, body] in read("SELECT obj, body FROM texts WHERE body GLOB '*印*'") {
            marks(&body)
                .for_each(|own| _ = texts.entry(own.to_owned()).or_default().insert(obj.clone()));
        }
        for (mark, of) in &self.copies.marks {
            _ = texts.entry(mark.clone()).or_default().insert(of.clone());
        }
        tx.commit().unwrap();
        Truth {
            own: self,
            values,
            texts,
        }
    }

    fn index(&self, op: &str, args: &[&str], input: Option<&Value>) -> Value {
        let own = agent(&self.place, AUTOMATION, "index");
        own.ok(op, args, input.map(ToString::to_string).as_deref())
    }
}

impl Truth<'_> {
    /// 参照の指す先の値。値を持たないものでは `None`。`field` は、参照のある項目
    fn pointed(&self, own: &str, field: &str) -> Option<Scope> {
        if own.starts_with("git:") {
            let mut files = self.own.files.iter();
            let whole = |own: &str| own.split('#').next().unwrap().to_owned();
            return files
                .find(|one| one.0 == whole(own))
                .map(|own| own.1.clone());
        }
        if own.starts_with(THREAD) {
            // 会話が書いた投入では、発端のTurnの値で決める
            let turns = if field == "created_by" {
                vec![TURN]
            } else {
                vec![TURN, OPEN]
            };
            let turns = turns
                .iter()
                .filter(|turn| own == THREAD || own.starts_with(*turn));
            let turns: Vec<_> = turns.map(|own| &self.values[*own]).collect();
            return Some(Scope::combine_all(&Scope::OPEN, turns));
        }
        let own = Ref::parse(own)?;
        let (target, id, _) = own.object()?;
        let whole = format!("{}/{id}", target.name());
        let exact = own.without_spot().to_string();
        let mut all = self
            .values
            .iter()
            .filter(|own| own.0.split('@').next() == Some(&*whole));
        self.values
            .get(&exact)
            .or_else(|| all.next_back().map(|own| own.1))
            .cloned()
    }

    /// `item` は、返された1件の値。まだ1件の中でなければ `None` で、どの相手にも送れるものだけがあってよい
    fn walk(&self, own: &Value, field: &str, item: Option<&Scope>, why: &str, told: &mut Told) {
        let bound = &item.cloned().unwrap_or(Scope::OPEN);
        match own {
            Value::Object(all) => {
                // `open` の値は、見出しにある
                let head = all
                    .get("heading")
                    .filter(|own| own.is_object())
                    .unwrap_or(own);
                let external = head["external"].as_str().and_then(External::from_name);
                let found = external
                    .filter(|_| head["ai"].is_object())
                    .map(|external| Scope {
                        ai: ai(&head["ai"]),
                        external,
                    });
                let item = item.or(found.as_ref());
                all.iter()
                    .for_each(|(name, own)| self.walk(own, name, item, why, told));
            }
            Value::Array(all) => all
                .iter()
                .for_each(|own| self.walk(own, field, item, why, told)),
            Value::String(text) => {
                if let Some(value) = self.pointed(text, field) {
                    if !fits(&value, bound) {
                        told.faults.insert(format!("{why} {field}: {text}"));
                    }
                    told.refs.insert((bound.clone(), text.clone()));
                }
                // `note` に並べた参照
                let named = text
                    .match_indices("kbp:source/")
                    .filter(|_| field == "note");
                for (at, head) in named {
                    let to = &text[at..at + head.len() + 28];
                    if !fits(&self.pointed(to, field).unwrap(), bound) {
                        told.faults.insert(format!("{why} {field}: {to}"));
                    }
                }
                for mark in marks(text) {
                    // 取り込み元の文書の文は、参照と一緒に見ている
                    let of = self.texts.get(mark).into_iter().flatten();
                    let mut of = of.filter_map(|own| self.values.get(own)).peekable();
                    if of.peek().is_some() && !of.any(|own| fits(own, bound)) {
                        told.faults.insert(format!("{why} {field}: {text}"));
                    }
                }
            }
            _ => {}
        }
    }

    /// 同義語で当たった訳は、足した変更案の値で決まる
    fn tied(&self, found: &Value, told: &mut Told) {
        let of = &self.texts[&self.own.synonym[..7]];
        let of = of.iter().find_map(|own| self.values.get(own)).unwrap();
        for item in found["data"]["items"].as_array().unwrap() {
            let mut reasons = item["reasons"].as_array().unwrap().iter();
            let external = External::from_name(item["external"].as_str().unwrap()).unwrap();
            let value = Scope {
                ai: ai(&item["ai"]),
                external,
            };
            if reasons.any(|own| own["word"] == *self.own.synonym) && !fits(of, &value) {
                told.faults
                    .insert(format!("match reasons: {}", item["ref"]));
            }
        }
    }
}

/// 件の値で送れる相手のどれにも、この値のものを送れるか
fn fits(own: &Scope, item: &Scope) -> bool {
    let sent = SENT.iter().map(|name| Provider::new(name).unwrap());
    let mut sent = sent.filter(|name| item.ai.of(name) == Permit::Allow);
    own.external >= item.external && sent.all(|name| own.ai.of(&name) == Permit::Allow)
}

fn ai(own: &Value) -> Ai {
    let permit = |own: &Value| Permit::from_name(own.as_str().unwrap()).unwrap();
    let except = own["except"].as_object().into_iter().flatten();
    Ai::new(
        permit(&own["all"]),
        except.map(|(name, own)| (Provider::new(name).unwrap(), permit(own))),
    )
}

/// 開けたものだけを残し、渡した参照だけの行を除く
fn opened(own: &Value) -> Value {
    let all = own["data"]["items"].as_array().unwrap().iter();
    all.filter(|own| own["status"] == "ok").cloned().collect()
}

/// 読む操作の一つ。`part` は、返事のうち確かめる所で、渡した語と参照だけの所を除く
struct Job<'a> {
    op: &'a str,
    args: Vec<&'a str>,
    input: Option<Value>,
    part: fn(&World, Value) -> Value,
}

fn whole(_: &World, own: Value) -> Value {
    own["data"].clone()
}

/// 渡した同義語を除く。同義語で当たった訳は、[`Truth::tied`] で見る
fn matched(world: &World, own: Value) -> Value {
    let mut own = whole(world, own);
    let ours = |one: &Value| *one != *world.synonym && one["word"] != *world.synonym;
    own["picked"]["topics"].as_array_mut().unwrap().retain(ours);
    for item in own["items"].as_array_mut().unwrap() {
        item["reasons"].as_array_mut().unwrap().retain(ours);
    }
    own
}

/// 同時に流し、渡した順に返す
fn at_once<T: Sync, U: Send>(all: &[T], act: impl Fn(&T) -> U + Sync) -> Vec<U> {
    let mut done = Vec::new();
    for part in all.chunks(12) {
        done.extend(std::thread::scope(|scope| {
            let all: Vec<_> = part.iter().map(|own| scope.spawn(|| act(own))).collect();
            all.into_iter()
                .map(|own| own.join().unwrap())
                .collect::<Vec<_>>()
        }));
    }
    done
}

/// 読む操作の全部を流し、件の値より厳しいものがないかを見る。見た参照の数を返す
fn read(own: &World, truth: &Truth, random: &mut Random, why: &str) -> usize {
    let refs: Vec<&str> = own.refs.iter().map(|own| &**own).collect();
    let mut sent = refs.clone();
    sent.retain(|own| {
        truth
            .pointed(own, "")
            .unwrap()
            .ai
            .readable_by(&Reader::Index)
    });
    let of = |kinds: &[&str]| {
        let mut all = sent.clone();
        all.retain(|own| kinds.iter().any(|kind| own.starts_with(kind)));
        all
    };
    let mut places = Vec::new();
    let job = |op, args: Vec<_>, part| Job {
        op,
        args,
        input: None,
        part,
    };
    let mut jobs = vec![
        job("show", refs.clone(), |_, own| opened(&own)),
        job("resolve", refs, |_, own| opened(&own)),
        job("links", sent.clone(), |_, own| {
            let all = own["data"]["results"].as_array().unwrap().iter();
            all.map(|own| own["items"].clone()).collect()
        }),
    ];
    for op in [
        "entry list",
        "source list",
        "proposal list",
        "collection list",
        "example test",
    ] {
        jobs.push(job(op, vec![], |world, own| {
            let own = whole(world, own);
            let mut all = own["items"].as_array().unwrap().iter();
            assert!(all.all(|own| own["ai"].is_object() && own["external"].is_string()));
            own
        }));
    }
    let plans = of(&["kbp:proposal/"]);
    jobs.push(job(
        "proposal show",
        vec![plans[random.roll(plans.len())]],
        whole,
    ));
    for (kinds, level) in [
        (&["kbp:knowledge/"][..], "4"),
        (&["kbp:source/", "git:"], "4"),
        (
            &["kbp:knowledge/", "kbp:source/", "git:"],
            ["1", "2"][random.roll(2)],
        ),
    ] {
        let all = of(kinds);
        if !all.is_empty() {
            let args = vec![all[random.roll(all.len())], "--level", level, "--all"];
            jobs.push(job("open", args, whole));
        }
    }
    let known = of(&["kbp:knowledge/"]);
    jobs.push(job(
        "proposal template",
        vec!["--target", known[random.roll(known.len())]],
        whole,
    ));
    for words in [COMMON, &own.synonym] {
        jobs.push(job("search", vec![words, "--limit", "50"], |_, mut own| {
            own["data"]["words"].take();
            own["data"].take()
        }));
    }
    // 索引のWMHの記録
    jobs.push(job(
        "search",
        vec![COMMON, "--collection", "WMH"],
        |_, mut own| {
            own["data"]["words"].take();
            own["data"].take()
        },
    ));
    for to in [REPORT, DOC] {
        let value = truth.pointed(to, "").unwrap();
        if value.ai.readable_by(&Reader::Index) {
            let level = ["1", "2", "3", "5"][random.roll(4)];
            jobs.push(job("open", vec![to, "--level", level], whole));
        }
    }
    // 写しと、旧い参照
    jobs.push(job("source list", vec!["--class", "archive"], whole));
    jobs.push(job("archive verify", vec![], whole));
    let goals = own.copies.goals.iter().map(|own| &**own);
    let old = vec![SHARED, OLD_TALK, "d-aaaaaaaa", "wp:goal/photo/g-bbbbbbbb"];
    jobs.push(job("resolve", old, whole));
    // 報告から引く旧い参照。二つの報告に当たる作業のIDは、`index` には送れる方だけ
    let reports = vec![RUNS[0], RUNS[1], WORK, "wp:run/x-0000bbbb"];
    jobs.push(job("resolve", reports, whole));
    for (to, spot) in [(&*own.copies.talk, "6-8")]
        .into_iter()
        .chain(goals.map(|own| (own, "8-10")))
        .filter(|own| sent.contains(&own.0))
    {
        let level = ["1", "2", "3", "5"][random.roll(4)];
        let to = match level {
            "3" => format!("{to}#line={spot}"),
            _ => to.into(),
        };
        places.push((to, level));
    }
    if sent.contains(&&*own.copies.talk) {
        places.push((format!("{OLD_TALK}#seq=1..1"), "3"));
        // 根拠にしている知識は、この写しにある
        places.push((own.copies.talk.clone(), "4"));
    }
    for (to, level) in &places {
        jobs.push(job(
            "open",
            vec![to.as_str(), "--level", level, "--all"],
            whole,
        ));
    }
    let text = format!("{} {}", own.topics[1], own.topics[2]);
    let input = json!({"text": text, "topics": [own.synonym]});
    jobs.push(Job {
        input: Some(input),
        ..job("match", vec![], matched)
    });
    let input = content("new", &own.topics[0], json!({}));
    jobs.push(Job {
        input: Some(input),
        ..job("proposal check", vec![], whole)
    });

    let done = at_once(&jobs, |job| {
        own.index(job.op, &job.args, job.input.as_ref())
    });
    let mut told = Told::default();
    for (job, done) in jobs.iter().zip(done) {
        if job.op == "match" {
            truth.tied(&done, &mut told);
        }
        truth.walk(&(job.part)(own, done), "", None, job.op, &mut told);
    }
    // 二つ以上に当たれば断り、一つだけなら開く。どちらの返事も確かめる
    let ambiguous = agent(&own.place, AUTOMATION, "index");
    for old in [SHARED, WORK] {
        let done = ambiguous.call("open", &[old, "--level", "1"], None);
        for part in [&done["data"], &done["error"]["refs"]] {
            truth.walk(part, "", None, "open", &mut told);
        }
    }
    // 件の値で送れる相手は、どれも、その参照を直に開ける
    let mut all: Vec<&str> = told.refs.iter().map(|own| &*own.1).collect();
    all.retain(|own| own.starts_with("kbp:") || own.starts_with("git:"));
    all.dedup();
    let asked: Vec<_> = SENT
        .iter()
        .flat_map(|name| all.chunks(50).map(move |part| (*name, part)))
        .collect();
    let open = at_once(&asked, |(name, part)| {
        let caller = agent(&own.place, AGENT, &format!("ai:{name}"));
        let done = opened(&caller.ok("resolve", part, None));
        let done = done.as_array().unwrap().iter();
        done.map(|own| own["ref"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    });
    for ((name, part), open) in asked.iter().zip(open) {
        let reader = Reader::Provider(Provider::new(name).unwrap());
        for (item, to) in told.refs.iter().filter(|own| part.contains(&&*own.1)) {
            if item.ai.readable_by(&reader) && !open.contains(to) {
                told.faults.insert(format!("{name} が開けない: {to}"));
            }
        }
    }
    assert!(
        told.faults.is_empty(),
        "{why}\n{}",
        Vec::from_iter(told.faults).join("\n")
    );
    told.refs.len()
}

fn random(seeds: std::ops::Range<u64>) {
    let own = world();
    for seed in seeds {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let truth = own.set(|| random.scope());
        let count = read(&own, &truth, &mut random, &seed.to_string());
        assert!(count > 20, "{seed} {count}");
    }
}

#[test]
fn kbp_11_nothing_stricter_than_the_item_reaches_the_index_one() {
    random(1..2);
}

#[test]
fn kbp_11_nothing_stricter_than_the_item_reaches_the_index_two() {
    random(2..3);
}

/// 手で広く探すときに、`KBP_SEEDS=<初め>-<終わり>` で流す
#[test]
#[ignore = "広く探すときだけ"]
fn kbp_11_nothing_stricter_reaches_the_index_widely() {
    let own = std::env::var("KBP_SEEDS").unwrap();
    let (from, to) = own.split_once('-').unwrap();
    random(from.parse().unwrap()..to.parse::<u64>().unwrap() + 1);
}

/// 中のものが、どれも件の値より厳しくなければ、人に返すものと同じで、何も伏せない
#[test]
fn what_is_no_stricter_than_the_item_is_all_told_to_the_index() {
    let own = world();
    own.set(|| scope(Permit::Deny, &[("claude", Permit::Allow)], External::None));
    let refs: Vec<&str> = own.refs.iter().map(|own| &**own).collect();
    let person = own.place.with(&[]);
    let person = person.ok("show", &[&refs[..], &PERSON].concat(), None);
    let mut index = own.index("show", &refs, None);
    // 値を付けた行のほかは、どの項目も同じ
    for item in index["data"]["items"].as_array_mut().unwrap() {
        let near = item.pointer_mut("/detail/similar");
        let near = near.and_then(Value::as_array_mut);
        for own in near.into_iter().flatten() {
            assert!(own.as_object_mut().unwrap().remove("external").is_some());
        }
    }
    assert_eq!(person["data"], index["data"]);
}

/// 件の値を渡し忘れても、漏れずに、伏せる側に倒れる
#[test]
fn what_is_read_outside_an_item_must_be_open_to_all() {
    let place = Place::new();
    world::connected(&place);
    world::read_from_peer(&place, REPORT, None);
    let k = world::version(&place, None, "知識", Impact::Normal);
    world::prove(&place, &k, &[(REPORT, Proof::Case, "抜粋", None)]);
    let id = Obj::parse(&k).unwrap().id();
    let item = scope(Permit::Allow, &[], External::None);
    let count = world::store(&place).view(&Reader::Index, |view| {
        let outside = view.evidence_of(id)?;
        let inside = view.within(&item, || view.evidence_of(id))?;
        let texts = inside
            .0
            .iter()
            .filter(|own| matches!(own.excerpt, Some(Some(_))));
        Ok([(outside.0.len(), outside.1), (texts.count(), inside.1)])
    });
    // 報告の `external` は none なので、件の外では出さない
    assert_eq!(count.unwrap(), [(0, 1), (1, 0)]);
}
