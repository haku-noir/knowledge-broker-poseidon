//! まだコマンドでは作れない状態を、保存の側で直に作る。

use std::fs;
use std::num::NonZeroU32;

use kbp_rules::actors::{ActorKind, By, Claim, Found, Given};
use kbp_rules::archive::time;
use kbp_rules::backup::Local;
use kbp_rules::change::{Change, Channel, EventKind, Operation, Outcome, Request, State};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::knowledge::{
    Depth, Draft, Excerpt, Impact, NewEvidence, Proof, Relation, Sort, Support, Write,
    add_evidence, create, relate, revise, set_state,
};
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::reason::Reason;
use kbp_rules::refs::Ref;
use kbp_rules::setup::{self, Checked, First, NewActor};
use kbp_rules::visibility::{Ai, Conversation, External, Permit, Provider, Scope};
use kbp_rules::written::New;
use kbp_store::{
    ChangeError, CosmosFile, DataRoot, Now, Position, Reading, Seen, Settings, Space, Store,
    WmhFile,
};
use serde_json::{Value, json};

use super::{Caller, Place};

/// 約束の例の利用者、自動処理の担当、エージェント
pub const ADMIN: &str = "wmh:actor/01QAP30VM0M9AH7HZ0YVNAG2HK";
pub const AUTOMATION: &str = "wmh:actor/01QAP386009DMAPE27ZVD7TV32";
pub const AGENT: &str = "wmh:actor/01QAP36BD0GTZ9MNBP5MRPMC16";
/// 例の、もう一人のエージェント
pub const OTHER: &str = "wmh:actor/01QAP34GT0EBFWZC64E2P2AQ6Y";

/// 呼ぶたびに違うID
pub fn fresh() -> Ulid {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ulid::from_bits(u128::from(now().0) << 80 | u128::from(next))
}

fn now() -> Time {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    Time(now.unwrap().as_millis() as u64)
}

pub fn store(place: &Place) -> Store {
    let root = DataRoot::new(place.root_of("LOCALAPPDATA")).unwrap();
    let utc = |at: Time| Local((at.0 / 60_000) as i64);
    Store::new(
        &root,
        &Space::new("main").unwrap(),
        &Settings::default(),
        utc,
    )
}

fn request(operation: Operation, by: Option<&str>) -> Request {
    let actor_arg = by.map(|own| Claim::parse(own).unwrap());
    let given = Given {
        actor_arg,
        ..Given::default()
    };
    Request {
        op: fresh(),
        op_given: true,
        operation,
        given,
        checked: Err(Reason::KindUnknown),
        channel: Channel::Cli,
        source: None,
        at: now(),
        source_failed: None,
        during: None,
        secret_checked: false,
        dry_run: false,
    }
}

fn checked(actor: &str, kind: ActorKind) -> Checked {
    Checked {
        id: Ulid::parse(actor.strip_prefix("wmh:actor/").unwrap()).unwrap(),
        answer: Ok(Found {
            kind,
            active: true,
            admin: None,
            before: None,
        }),
    }
}

/// WMHにつないだ領域。エージェントを足す前に、自動の控えが一つできる
pub fn connected(place: &Place) {
    let store = store(place);
    let first = First::Wmh {
        admin: checked(ADMIN, ActorKind::Person),
        automation: checked(AUTOMATION, ActorKind::Automation),
    };
    let init = request(Operation::Init, None);
    let made = CosmosFile::Same;
    store
        .init(fresh(), &mut fresh, &init, &json!({}), &first, made)
        .unwrap();
    // 相手の実行ファイルがない場所では、抜粋を照らせず、AIに伏せたままになる。値や件数を見る試験のために、受けたときに照らし終えたものとする
    let sql = "CREATE TRIGGER compared AFTER UPDATE OF matched ON texts WHEN NEW.matched IS NULL
               BEGIN UPDATE texts SET matched = 1 WHERE id = NEW.id; END";
    execute(place, sql);
    joined(place, AGENT);
}

/// 代役の相手がいるので、照らせないまま受けた抜粋を、本物と同じに扱う
pub fn answered(place: &Place) {
    execute(place, "DROP TRIGGER compared");
}

fn execute(place: &Place, sql: &str) {
    let db = rusqlite::Connection::open(place.db()).unwrap();
    db.execute(sql, []).unwrap();
}

/// エージェントを足す
pub fn joined(place: &Place, agent: &str) {
    let request = request(Operation::ActorAdd, Some(ADMIN));
    let agent = NewActor::Wmh(checked(agent, ActorKind::Agent));
    let add =
        |now: &kbp_store::Now| setup::add(&mut fresh, &request, &now.actors, &now.caller, &agent);
    store(place).change(&request, &json!({}), add).unwrap();
}

fn change(place: &Place, by: &str, change: Change) {
    let request = request(Operation::Capture, Some(by));
    let changes = vec![change];
    let outcome = Outcome {
        changes,
        ..Outcome::default()
    };
    let done = store(place).change(&request, &json!({}), |_| Ok::<_, Reason>(outcome));
    done.unwrap();
}

/// 知識の第1版を置き、参照を返す
pub fn knowledge(place: &Place, by: &str) -> String {
    let obj = Obj::new(Kind::Knowledge, fresh(), Some(1)).unwrap();
    let new = New {
        own: Scope::OPEN,
        conversation: Conversation::NoFile,
        basis: Vec::new(),
    };
    change(place, by, Change::Create([(obj, new)].into()));
    obj.to_string()
}

/// 採用の代わりに、部品の返した変更を、一つの操作で当てる
pub fn adopt(place: &Place, make: impl FnOnce(&Now, &Request) -> Result<Vec<Change>, ChangeError>) {
    let request = request(Operation::Capture, Some(ADMIN));
    let done = store(place).change(&request, &json!({}), |now| {
        Ok::<_, ChangeError>(Outcome {
            changes: make(now, &request)?,
            ..Outcome::default()
        })
    });
    done.unwrap();
}

fn talk() -> Option<Conversation> {
    Some(Conversation::NoFile)
}

fn parsed(all: &[&str]) -> Vec<Ref> {
    all.iter().map(|own| Ref::parse(own).unwrap()).collect()
}

/// どの文章にも `mark` が入る中身
pub fn draft(mark: &str) -> Draft {
    let text = |own: &str| format!("{mark}{own}");
    Draft {
        sort: Some(Sort::Finding),
        title: text("の題"),
        summary: text("の要点"),
        applies_when: text("の場面"),
        exceptions: vec![text("の例外")],
        checked_scope: text("の範囲"),
        body: text("の本文"),
        topics: vec![text("の対象")],
        cues: vec![text("の語")],
        support: Some(Support::Hypothesis),
        impact: Some(Impact::High),
        ..Draft::default()
    }
}

/// 案を書いた人は、例のエージェント
pub fn write(draft: &Draft, own: Ai, basis: &[&str]) -> Write {
    Write {
        draft: draft.clone(),
        basis: parsed(basis),
        also: Vec::new(),
        own: Scope {
            ai: own,
            external: External::None,
        },
        author: By::Wmh(Ulid::parse(AGENT.strip_prefix("wmh:actor/").unwrap()).unwrap()),
    }
}

/// 知識を作るか、`last` の次の版を作り、版まで付いた参照を返す
pub fn knows(place: &Place, last: Option<&str>, own: &Write) -> String {
    let mut made = String::new();
    adopt(place, |now, asked| {
        let (obj, all) = match last.map(|own| Obj::parse(own).unwrap()) {
            None => create(&mut fresh, asked, own, talk())?,
            Some(last) => {
                let next = now.next_version(last.id())?;
                let at = (last.id(), next, last.part().unwrap());
                revise(&mut fresh, asked, at, own, talk())?
            }
        };
        made = obj.to_string();
        Ok(all)
    });
    made
}

/// 根拠を足す：参照、役割、抜粋、補足
pub fn prove(place: &Place, of: &str, all: &[(&str, Proof, &str, Option<&str>)]) {
    let of = Obj::parse(of).unwrap();
    let new = all.iter().map(|(to, role, excerpt, note)| NewEvidence {
        to: Ref::parse(to).unwrap(),
        role: *role,
        depth: Depth::Checked,
        excerpt: (!excerpt.is_empty()).then(|| Excerpt {
            body: (*excerpt).into(),
            copied: true,
        }),
        note: note.map(String::from),
    });
    let new: Vec<_> = new.collect();
    adopt(place, |now, asked| {
        let now = now.knowledge(of.id())?;
        Ok(add_evidence(
            &mut fresh,
            asked,
            of,
            now.as_ref(),
            &new,
            talk(),
        )?)
    });
}

/// `old` を、`new` に置き換える
pub fn supersede(place: &Place, new: &str, old: &str) {
    let [new, old] = [new, old].map(|own| Obj::parse(own).unwrap());
    adopt(place, |_, _| {
        let mut all = relate(&mut fresh, new, None, &[(Relation::Supersedes, old)])?;
        all.extend(set_state(old.id(), State::Superseded, Some(new.id()))?);
        Ok(all)
    });
}

/// codex に送れなくする
pub fn deny_codex(place: &Place, by: &str, own: &str) {
    let codex = (Provider::new("codex").unwrap(), Permit::Deny);
    let to = Scope {
        ai: Ai::new(Permit::Allow, [codex]),
        external: External::Public,
    };
    let to = [(Obj::parse(own).unwrap(), to)].into();
    change(place, by, Change::Tighten { to, reason: None });
}

/// 人が、すべてのAIに送れるように緩める
pub fn loosen(place: &Place, own: &str) {
    let to = [(Obj::parse(own).unwrap(), Scope::OPEN)].into();
    change(place, ADMIN, Change::Loosen { to, reason: None });
}

/// 相手の記録の値を、読んだものとして覚える。`denied` には送れない
pub fn read_from_peer(place: &Place, obj: &str, denied: Option<&str>) {
    let (store, obj) = (store(place), Obj::parse(obj).unwrap());
    let denied = denied.map(|own| (Provider::new(own).unwrap(), Permit::Deny));
    let seen = Ulid::from_bits(1);
    let read = Reading {
        shut: false,
        obj,
        reads: store.reads(&[obj]).unwrap()[&obj],
        seen: Some(Seen {
            before: seen,
            after: seen,
        }),
        value: Scope {
            ai: Ai::new(Permit::Allow, denied),
            external: External::None,
        },
    };
    store.reread(fresh(), now(), &[read]).unwrap();
}

/// 索引に、WMHの報告と文書を直に入れる：参照、直した日時、題、要点、本文。値は、呼ぶ側が先に覚える。WMHの実行ファイルのない場所では、
/// 届かないので、入れたままのもので答える
pub fn indexed(place: &Place, all: &[[&str; 5]]) {
    let files: Vec<WmhFile> = all
        .iter()
        .map(|[name, at, title, summary, text]| {
            let (target, id, version) = Ref::parse(name).unwrap().object().unwrap();
            let kind = Kind::from_name(target.name()).unwrap();
            WmhFile {
                obj: Obj::new(kind, id, None).unwrap(),
                version,
                title: (*title).into(),
                summary: (*summary).into(),
                updated_at: time(at).unwrap(),
                task: None,
                text: (*text).into(),
            }
        })
        .collect();
    let mut index = store(place).index().unwrap().unwrap();
    // DBと同じ所まで読んでいる。DBがまだ読んでいなければ、そこから読み始めたものとする
    let db = rusqlite::Connection::open(place.db()).unwrap();
    let sql = "INSERT OR IGNORE INTO positions(product, generation, seq, since)
               VALUES ('wmh', ?1, 1, 1)";
    db.execute(sql, [fresh().to_string()]).unwrap();
    let sql = "SELECT generation || ':' || seq FROM positions WHERE product = 'wmh'";
    let position: String = db.query_row(sql, [], |row| row.get(0)).unwrap();
    let position = Position::parse(&position).unwrap();
    let listed = files.iter().map(|own| own.obj).collect();
    // 読んだ日時は、二つの領域を比べられるように、決まったもの
    let at = time("2030-04-02T00:00:00.000Z").unwrap();
    index.wmh_reload(position, at, &listed).unwrap();
    index.wmh_apply(&files, &[]).unwrap();
}

/// `act` の間に残った、公開範囲の変化の記録の対象
pub fn narrowed(place: &Place, act: impl FnOnce()) -> Vec<String> {
    let store = store(place);
    let from = store.position().unwrap();
    act();
    let kinds = [EventKind::Visibility];
    let all = store.changes(from, &kinds, NonZeroU32::MAX).unwrap().items;
    all.iter().map(|own| own.event.obj.to_string()).collect()
}

/// 今のDBを読めなくする
pub fn ruin(place: &Place) {
    let mut bytes = fs::read(place.db()).unwrap();
    bytes[..100].fill(7);
    fs::write(place.db(), bytes).unwrap();
}

/// 知識を作るか、`last` の次の版を作る
pub fn version(place: &Place, last: Option<&str>, mark: &str, impact: Impact) -> String {
    let own = Draft {
        impact: Some(impact),
        ..draft(mark)
    };
    knows(place, last, &write(&own, Ai::new(Permit::Allow, []), &[]))
}

/// [`version`] と同じ中身に、`more` を重ねた変更案
pub fn plan(action: &str, mark: &str, more: Value) -> Value {
    let mut own = json!({"action": action, "about": "変更", "reason": "理由"});
    if ["new", "revise"].contains(&action) {
        own = json!({
            "action": action, "about": "変更", "reason": "理由", "kind": "知見", "support": "仮説",
            "impact": "通常", "title": format!("{mark}の題"), "summary": format!("{mark}の要点"),
            "applies_when": format!("{mark}の場面"), "exceptions": [format!("{mark}の例外")],
            "checked_scope": format!("{mark}の範囲"), "body": format!("{mark}の本文"),
            "topics": [format!("{mark}の対象")], "cues": [format!("{mark}の語")],
        });
    }
    let more = more.as_object().unwrap().clone();
    own.as_object_mut().unwrap().extend(more);
    own
}

pub fn add(own: &Caller, args: &[&str], input: &Value) -> String {
    let made = own.ok("proposal add", args, Some(&input.to_string()));
    made["data"]["items"][0]["ref"].as_str().unwrap().into()
}

/// 同義語を、知識と一緒に辞書に入れ、知識だけを廃止する
pub fn teach(place: &Place, topic: &str, words: &[&str]) {
    let (own, args) = (
        place.with(&[]),
        ["--accept", "--as", ADMIN, "--for", "human"],
    );
    let more = json!({"topics": [topic], "words": [{"topic": topic, "add": words}]});
    let input = plan("new", "同義語", more).to_string();
    let made = own.ok("proposal add", &args, Some(&input));
    let target = &made["data"]["items"][1]["ref"];
    add(&own, &args, &plan("retire", "", json!({"target": target})));
}

/// [`plan`] の変更案を出す
pub fn propose(own: &Caller, action: &str, mark: &str, more: Value) -> String {
    add(own, &[], &plan(action, mark, more))
}

/// 今の時刻。ほかの製品の、変化の1件に入れる
pub fn clock() -> String {
    format!("{:.3}", jiff::Timestamp::now())
}
