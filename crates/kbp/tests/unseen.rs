//! KBP-11。送れないものを足した領域と、足さない領域で、送れない相手への返事が同じになるか（`docs/detail.md` の4章「見直しの印」）。
//! 見える操作は、どちらの領域でも、同じ時刻と同じIDで行う。

mod common;

use common::repos::{Change as File, commit, configure, file};
use common::world::{self, ADMIN, AGENT, OTHER, store};
use common::{Caller, Place, copy_folder};
use kbp_rules::actors::{Claim, Given};
use kbp_rules::change::{Change, Channel, Operation, Outcome, Request, State};
use kbp_rules::decision;
use kbp_rules::entry::{self, Capture};
use kbp_rules::ids::{Time, Ulid};
use kbp_rules::knowledge::{Depth, Draft, Excerpt, Impact, NewEvidence, Proof, Relation, create};
use kbp_rules::mark::{Act, Mark, mark};
use kbp_rules::matching::Axis;
use kbp_rules::objects::{Kind, Obj};
use kbp_rules::proposal::{self, Action, Edit, Proposal};
use kbp_rules::reason::Reason;
use kbp_rules::record::{Answer, Condition, Product, Status, Told, UNDONE, Used};
use kbp_rules::refs::Ref;
use kbp_rules::review::{self, Asked};
use kbp_rules::scope::Loosening;
use kbp_rules::visibility::{Ai, Conversation, External, Permit, Provider, Reader, Scope};
use kbp_rules::written::Basis;
use kbp_store::{ChangeError, Done, Followed, Looked, Now, Position, Records, Store};
use rusqlite::Connection;
use serde_json::{Value, json};

const REPORT: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCVF";
/// codex に送れない報告
const SECRET: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCVG";
/// 索引にだけ入れる文書。後のものは codex に送れない
const SEEN: &str = "wmh:doc/01QAP3ZZQ02A706JGGTDZR1KT1";
const DARK: &str = "wmh:doc/01QAP3ZZQ02A706JGGTDZR1KT2";
const TALK: &str = "acz:thread/01QAP8QZ00YYPN7BZNJT28ZW04";
/// 送れるTurnと、codex に送れないTurn
const SPOKEN: &str = "acz:thread/01QAP8QZ00YYPN7BZNJT28ZW04#turn=1";
const WHISPER: &str = "acz:thread/01QAP8QZ00YYPN7BZNJT28ZW04#turn=2";
const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];
/// でたらめな列の長さ
const STEPS: usize = 11;
const TOPICS: [&str; 2] = ["撮影日", "色分け"];

type Made<T> = Result<T, ChangeError>;

fn provider(name: &str) -> Provider {
    Provider::new(name).unwrap()
}

fn ai(denied: &[&str]) -> Ai {
    Ai::new(
        Permit::Allow,
        denied.iter().map(|own| (provider(own), Permit::Deny)),
    )
}

/// だれが行うか
#[derive(Clone, Copy, PartialEq)]
enum Who {
    /// codex の担当。結果も、どちらの領域でも同じになる
    Codex,
    Person,
    /// codex の、もう一人の担当。採用する
    Judge,
    /// 本人の判断を、代わりに記録する
    Proxy,
    /// 送れない領域だけで書く、claude の担当
    Whisper,
}

/// `n` 番目の操作の、発端のTurn
fn turn(n: u64) -> String {
    format!("{TALK}#turn={}", 1000 + n)
}

/// 相手の変化を読んだ所
fn place(seq: u64) -> Position {
    let generation = Ulid::from_bits(1);
    Position { generation, seq }
}

struct World {
    place: Place,
    store: Store,
    /// 初めの操作の時刻
    from: u64,
}

fn reference(own: Obj) -> Ref {
    Ref::parse(&own.to_string()).unwrap()
}

fn evidence(to: &Ref, role: Proof) -> NewEvidence {
    let (body, copied) = (format!("{to}の抜粋"), true);
    NewEvidence {
        to: to.clone(),
        role,
        depth: Depth::Checked,
        // KBPの中のものの抜粋は、原本と照らして断られる
        excerpt: to.is_foreign().then_some(Excerpt { body, copied }),
        note: Some("補足".into()),
    }
}

fn plan(action: Action, target: Option<Obj>) -> Proposal {
    Proposal {
        action,
        draft: Draft::default(),
        about: "変更".into(),
        reason: "理由".into(),
        target,
        replaces: vec![],
        replaced_by: None,
        basis: vec![],
        evidence: vec![],
        cancel: vec![],
        relations: vec![],
        remove: vec![],
        words: vec![],
        edits: vec![],
        show: vec![],
        hide: vec![],
        forget: vec![],
        scope: Loosening::default(),
    }
}

fn draft(name: &str, topic: &str) -> Draft {
    Draft {
        topics: vec![topic.into()],
        body: format!("# {name}\n{topic}の本文\n"),
        impact: Some(Impact::Normal),
        ..world::draft(name)
    }
}

impl World {
    /// 同じ初めの状態の、二つの領域
    fn pair() -> [Self; 2] {
        let [one, two] = [Place::new(), Place::new()];
        world::connected(&one);
        world::joined(&one, OTHER);
        let begun = store(&one)
            .restart(Product::Wmh, None, Some(place(1)))
            .unwrap();
        assert!(begun);
        let begun = store(&one)
            .restart(Product::Acz, None, Some(place(1)))
            .unwrap();
        assert!(begun);
        for own in [REPORT, SPOKEN] {
            world::read_from_peer(&one, own, None);
        }
        for own in [SECRET, WHISPER] {
            world::read_from_peer(&one, own, Some("codex"));
        }
        world::adopt(&one, |now, _| {
            let refs = [REPORT, SECRET, SPOKEN, WHISPER].map(|own| Ref::parse(own).unwrap());
            let told = refs.iter().map(|own| {
                let mut condition = Condition::only(Status::Ok);
                let talk = own.to_string().starts_with(TALK);
                condition.state = (!talk).then(|| "accepted".into());
                let (value, words) = (None, None);
                let told = Told {
                    condition,
                    value,
                    words,
                };
                (Used::all(own)[0], Answer::Told(told))
            });
            let looked = Records {
                positions: [(Product::Wmh, place(1)), (Product::Acz, place(1))].into(),
                answers: told.collect(),
            };
            now.use_records(&refs, &looked).map(|()| vec![])
        });
        world::read_from_peer(&one, SEEN, None);
        world::read_from_peer(&one, DARK, Some("codex"));
        copy_folder(&one.dir, &two.dir);
        // WMHの記録の索引。後の領域にだけ、送れないものも入れる。送れないものは新しく、探す語が多い
        let at = "2030-04-01T09:00:00.000Z";
        let later = "2030-04-01T10:00:00.000Z";
        let seen = "# 本文\n撮影日の本文\n";
        let dark = "# 本文\n撮影日の本文。撮影日と本文\n";
        let versioned = [SEEN, DARK].map(|own| format!("{own}@1"));
        let all = [
            [REPORT, at, "報告", "要点", seen],
            [&versioned[0], at, "文書", "要点", seen],
            [SECRET, later, "撮影日の本文", "本文", dark],
            [&versioned[1], later, "撮影日の本文", "本文", dark],
        ];
        world::indexed(&one, &all[..2]);
        world::indexed(&two, &all);
        let from = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let from = from.unwrap().as_millis() as u64;
        [one, two].map(|place| Self {
            store: store(&place),
            place,
            from,
        })
    }

    /// `n` 番目の操作。時刻とIDは、番号だけから決まる
    fn act(
        &self,
        n: u64,
        who: Who,
        operation: Operation,
        decide: impl FnOnce(&Now, &Request, &mut dyn FnMut() -> Ulid) -> Made<Outcome>,
    ) -> Made<Done> {
        let at = self.from + n * 1000;
        let mut last = u128::from(at) << 80 | u128::from(n) << 30;
        let mut ids = || {
            last += 1;
            Ulid::from_bits(last)
        };
        let (actor, reader) = match who {
            Who::Codex => (AGENT, Reader::Provider(provider("codex"))),
            Who::Judge => (OTHER, Reader::Provider(provider("codex"))),
            Who::Person => (ADMIN, Reader::Human),
            Who::Proxy => (OTHER, Reader::Provider(provider("claude"))),
            Who::Whisper => (AGENT, Reader::Provider(provider("claude"))),
        };
        // 代理の記録には、判断の発端が要る
        let source = match who {
            Who::Proxy => Some(TALK.to_owned()),
            Who::Codex | Who::Whisper => Some(turn(n)),
            Who::Person | Who::Judge => None,
        };
        let request = Request {
            op: ids(),
            op_given: true,
            operation,
            given: Given {
                actor_arg: Some(Claim::parse(actor).unwrap()),
                reader_arg: Some(reader),
                ..Given::default()
            },
            checked: Err(Reason::KindUnknown),
            channel: Channel::Cli,
            source: source.map(|own| Ref::parse(&own).unwrap().map(|_| unreachable!())),
            at: Time(at),
            source_failed: None,
            during: None,
            secret_checked: false,
            dry_run: false,
        };
        let done = self
            .store
            .change(&request, &json!({}), |now| decide(now, &request, &mut ids));
        assert!(!matches!(done, Err(ChangeError::Store(_))), "{done:?}");
        done
    }

    /// `n` 番目に、相手の記録の変化を読んだものとする
    fn follow(&self, n: u64, to: &str, change: usize) {
        self.follow_as(n, to, change, &[]);
    }

    /// `denied` は、新しく送れなくなった相手
    fn follow_as(&self, n: u64, to: &str, change: usize, denied: &[&str]) {
        let used = Used::all(&Ref::parse(to).unwrap())[0];
        let named = [used.obj].into();
        let product = Product::of(used.obj).unwrap();
        let asking = self.store.asking(product, &named, &[]).unwrap();
        let from = self.store.held(product, &[]).unwrap().unwrap().position;
        let (status, state) = match change {
            0 => (Status::Ok, "accepted"),
            1 => (Status::Ok, "returned"),
            2 => (Status::Ok, "corrected"),
            _ => (Status::Lost, "accepted"),
        };
        let state = match (product, change) {
            (Product::Wmh, _) => Some(state),
            (Product::Acz, 1) => Some(UNDONE),
            _ => None,
        };
        let told = |used: Used| {
            let condition = Condition {
                status,
                state: state.map(String::from),
                newest: None,
                corrected: false,
            };
            let value = Some(Scope {
                ai: match [SECRET, WHISPER].contains(&to) {
                    true => ai(&["codex"]),
                    false => ai(denied),
                },
                external: External::None,
            });
            let words = None;
            (
                used,
                Told {
                    condition,
                    value,
                    words,
                },
            )
        };
        let asked = asking.into_iter().filter(|own| own.obj == used.obj);
        let asked = asked.map(|own| kbp_store::Asked {
            told: own.all().into_iter().map(told).collect(),
            own,
            sure: true,
        });
        let erased = if change == 4 { vec![used] } else { vec![] };
        let quoted = self.store.quoted(&erased).unwrap().into_iter();
        let own = Followed {
            quoted: quoted.map(|own| (own.text, Some(false))).collect(),
            product,
            from: from.unwrap(),
            to: place(n),
            began: Time(self.from + n * 1000),
            named: Default::default(),
            asked: asked.collect(),
            erased,
            begun: vec![],
        };
        let at = self.from + n * 1000;
        let op = Ulid::from_bits(u128::from(at) << 80 | u128::from(n) << 30);
        assert!(self.store.follow(op, Time(at), &own).unwrap().is_some());
    }

    /// 値をまとめて変える
    fn set(&self, n: u64, change: impl FnOnce(&[Obj]) -> Change, all: &[Obj]) {
        let change = change(all);
        let done = self.act(n, Who::Person, Operation::Capture, |_, _, _| {
            Ok(Outcome {
                changes: vec![change],
                ..Outcome::default()
            })
        });
        done.unwrap();
    }

    /// 変更案を出し、その版を返す
    fn propose(&self, n: u64, who: Who, own: &Proposal, talk: Conversation) -> Made<Obj> {
        let done = self.act(n, who, Operation::ProposalAdd, |now, asked, ids| {
            let seen = now.view().seen(own, true)?;
            let known = |own: &Basis| Ok::<_, ChangeError>(now.known(own)?);
            proposal::write(ids, asked, &now.caller, own, None, &seen, Some(talk), known)
        })?;
        Ok(items(&done)[0].0)
    }

    /// 人が、出すのと一緒に採用する。変更案を返す
    fn propose_and_accept(&self, n: u64, own: &Proposal, talk: Conversation) -> Made<(Obj, Done)> {
        let done = self.act(n, Who::Person, Operation::ProposalAdd, |now, asked, ids| {
            let seen = now.view().seen(own, false)?;
            let known = |own: &Basis| Ok::<_, ChangeError>(now.known(own)?);
            let (caller, talk) = (&now.caller, Some(talk));
            let made = proposal::write(ids, asked, caller, own, None, &seen, talk, known)?;
            let (state, saved) = decision::unsaved(&made, asked, caller).unwrap();
            let read = now.adopting(state, saved, &Looked::default())?;
            let actors = &now.actors;
            decision::accept_new(ids, asked, actors, caller, made, &read, None, known)
        })?;
        Ok((items(&done)[0].0, done))
    }

    fn accept(&self, n: u64, who: Who, own: Obj) -> Made<Done> {
        self.act(n, who, Operation::ProposalAccept, |now, asked, ids| {
            let owner = Claim::parse(ADMIN).unwrap();
            let caller = match who {
                Who::Proxy => {
                    let unknown = Err(Reason::KindUnknown);
                    let own = now.actors.on_behalf(&now.caller, asked, &owner, unknown);
                    own?.0
                }
                _ => now.caller.clone(),
            };
            let read = now.adoption(own.id(), &Looked::default())?;
            let saved = read.as_ref().unwrap();
            let expect = (own.id(), own.part().unwrap(), saved.now.rev);
            let next = match saved.saved.own.action {
                Action::Revise => Some(now.next_version(saved.now.target.unwrap())?),
                _ => None,
            };
            let known = |own: &Basis| Ok::<_, ChangeError>(now.known(own)?);
            let (actors, talk) = (&now.actors, Some(Conversation::NoFile));
            let read = read.as_ref();
            decision::accept(
                ids, asked, actors, &caller, expect, read, next, "", talk, known,
            )
        })
    }

    /// 代理の採用を、本人が取り消す
    fn cancel(&self, n: u64, own: Obj) -> Made<Done> {
        let sql = "SELECT id FROM decisions WHERE proposal = ?1 ORDER BY rowid DESC";
        let found = self
            .db()
            .query_row(sql, [own.id().to_string()], |row| row.get::<_, String>(0));
        let record = Ulid::parse(&found.unwrap()).unwrap();
        self.act(n, Who::Person, Operation::Review, |now, asked, ids| {
            let (act, reason) = (review::Act::Cancel, "取り消す訳".to_owned());
            let own = Asked {
                record,
                act,
                reason,
            };
            let all = [(own, now.recorded(record)?)];
            let (edges, talk) = (now.edges()?, Some(Conversation::NoFile));
            let (actors, caller) = (&now.actors, &now.caller);
            let done = review::review(ids, asked, actors, caller, &all, &edges, talk);
            Ok(done?)
        })
    }

    fn mark(&self, n: u64, who: Who, of: Ulid, act: Act) -> Made<Done> {
        let operation = match act {
            Act::Add => Operation::MarkAdd,
            Act::Clear(_) => Operation::MarkClear,
        };
        self.act(n, who, operation, |now, asked, ids| {
            let talk = Some(Conversation::NoFile);
            let now = now.marked(of)?;
            let done = mark(ids, asked, now.as_ref(), None, act, "印の訳", talk);
            Ok(done?)
        })
    }

    fn capture(&self, n: u64, body: &str, basis: &[&str]) -> Obj {
        self.capture_as(n, Who::Person, body, basis)
    }

    fn capture_as(&self, n: u64, who: Who, body: &str, basis: &[&str]) -> Obj {
        let own = Capture {
            body: body.into(),
            refs: vec![],
            basis: basis.iter().map(|own| Ref::parse(own).unwrap()).collect(),
            own: Scope::OPEN,
        };
        let done = self.act(n, who, Operation::Capture, |now, asked, ids| {
            let known = |own: &Basis| Ok::<_, ChangeError>(now.known(own)?);
            entry::capture(ids, asked, &own, Some(Conversation::NoFile), known)
        });
        items(&done.unwrap())[0].0
    }

    fn drop_entry(&self, n: u64, who: Who, own: Obj) -> Made<Done> {
        self.act(n, who, Operation::EntryDrop, |now, asked, ids| {
            let all = [(own.id(), now.entry(own.id())?)];
            let talk = Some(Conversation::NoFile);
            Ok(entry::drop(ids, asked, &all, "不要の訳", talk)?)
        })
    }

    fn db(&self) -> Connection {
        Connection::open(self.place.db()).unwrap()
    }

    fn rows(&self, sql: &str) -> Vec<String> {
        let db = self.db();
        let mut found = db.prepare(sql).unwrap();
        let rows = found.query_map([], |row| row.get(0)).unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    }

    fn agent(&self, reader: &str) -> Caller<'_> {
        self.place
            .with(&[("KBP_ACTOR", OTHER), ("KBP_FOR", reader)])
    }
}

fn items(done: &Done) -> Vec<(Obj, Option<State>)> {
    let (Done::Applied(own) | Done::Replayed(own)) = done;
    own.items.iter().map(|own| (own.obj, own.state)).collect()
}

/// 担当への返事のうち、比べる所。更新番号は比べない
fn answer(done: &Made<Done>) -> String {
    match done {
        Ok(own) => {
            let (Done::Applied(reply) | Done::Replayed(reply)) = own;
            format!("{:?} {}", items(own), reply.withheld)
        }
        Err(ChangeError::Refused(own)) => {
            format!("{:?} {:?} {:?}", own.reason, own.shown, own.refs.len())
        }
        Err(own) => panic!("{own:?}"),
    }
}

/// 読む操作の返事。プロセスを起こす数を抑えるので、`show` のほかは三つに分け、`turn` 番目を見る
fn everything(own: &World, reader: &str, refs: &[Obj], turn: usize) -> Vec<(String, String)> {
    let mut agent = own.agent(reader);
    if reader == "human" {
        agent = own.place.with(&[]);
    }
    let more = if reader == "human" { &PERSON[..] } else { &[] };
    let refs: Vec<String> = refs.iter().map(ToString::to_string).collect();
    // 発端と一緒に送れなくなったものは、直に指すと断られる
    let closed = own.rows("SELECT key FROM scopes WHERE side = 'own' AND ai LIKE '%deny%'");
    let sent = |own: &&String| reader == "human" || !closed.contains(own);
    let sent: Vec<&String> = refs.iter().filter(sent).collect();
    let known = sent.iter().filter(|own| own.contains("knowledge"));
    let known: Vec<&String> = known.copied().collect();
    let sent: Vec<&str> = sent.iter().map(|own| &***own).collect();
    let all: Vec<&str> = refs.iter().map(|own| &**own).collect();
    let text = json!({"text": TOPICS.join("と")}).to_string();
    let first = own.rows("SELECT generation || ':0' FROM meta");
    let limit = (1 + turn % 7).to_string();
    let changes = vec!["changes", "--after", &first[0], "--limit", &limit];
    let mut asked: Vec<(Vec<&str>, Option<&str>)> = match turn % 3 {
        0 => vec![
            (vec!["match"], Some(&text)),
            (vec!["search", "本文", "--all"], None),
            (vec!["entry", "list", "--state", "unhandled"], None),
            (vec!["proposal", "list", "--state", "accepted"], None),
        ],
        1 => vec![
            (vec!["search", "撮影日", "--limit", "2"], None),
            (vec!["entry", "list", "--state", "used"], None),
            (vec!["entry", "list", "--limit", "50"], None),
            (vec!["example", "test"], None),
        ],
        _ => vec![
            (vec!["entry", "list", "--state", "dropped"], None),
            (vec!["proposal", "list", "--limit", "50"], None),
            (vec!["source", "list"], None),
            (vec!["search", "本文", "--limit", "1"], None),
        ],
    };
    let kinds = ["visibility,redacted,state", "state", "visibility"][turn % 3];
    asked.push(([&changes[..], &["--type", kinds]].concat(), None));
    asked.push((changes, None));
    for part in all.chunks(50) {
        asked.push(([&["show"][..], part].concat(), None));
        if turn % 3 == 2 {
            asked.push(([&["resolve"][..], part].concat(), None));
        }
    }
    for part in sent.chunks(50).filter(|_| turn % 3 == 1) {
        asked.push(([&["links"][..], part].concat(), None));
    }
    for own in known.iter().rev().take(2) {
        match turn % 3 {
            1 => asked.push((vec!["open", own, "--level", "4"], None)),
            2 => asked.push((vec!["open", own, "--level", "2"], None)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for (args, input) in &asked {
        let mut args = [args, more].concat();
        if input.is_some() {
            args.extend(["--input", "-"]);
        }
        args.push("--json");
        let got = agent.run(&args, input.map(str::as_bytes));
        assert_eq!(got.code, 0, "{args:?} {}", got.stdout);
        out.push((args.join(" "), plain(&args, &got.json())));
    }
    out
}

/// 比べない所を除く：更新番号、変化の位置、設計で認めた件数、探した日時、一つの操作の中で何番目のIDか
fn plain(args: &[&str], own: &Value) -> String {
    let mut own = own.clone();
    // 絞り込まない一覧と、結び付きの件数は、送れないものも数える
    let counted = ["links", "open", "entry", "proposal"].contains(&args[0])
        || args[0] == "changes" && !args.contains(&"--type");
    if counted {
        own["more"]["withheld"] = Value::Null;
    }
    if args[0] == "changes" {
        (own["data"]["position"], own["more"]["next"]) = (Value::Null, Value::Null);
    }
    if args[0] == "search" {
        own["data"]["indexed_at"] = Value::Null;
    }
    let mut own = own.to_string();
    for (from, to) in [
        (r#""rev":\d+"#, ""),
        ("([0-9A-HJKMNP-TV-Z]{20})[0-9A-HJKMNP-TV-Z]{6}", "$1"),
    ] {
        let from = regex::Regex::new(from).unwrap();
        own = from.replace_all(&own, to).into_owned();
    }
    own
}

/// 二つの領域で、同じになるか。`refs` は、見えるものの全部
fn same(worlds: &[World; 2], reader: &str, refs: &[Obj], turn: usize, why: &str) {
    let [bare, full] = std::thread::scope(|scope| {
        let all = worlds.each_ref();
        let all = all.map(|own| scope.spawn(move || everything(own, reader, refs, turn)));
        all.map(|own| own.join().unwrap())
    });
    for ((args, bare), (other, full)) in bare.iter().zip(&full) {
        assert_eq!(args, other, "{why}");
        assert_eq!(bare, full, "{why} {args}");
    }
}

/// 凍結した取り込み元の報告。`codex` に送れない報告のある枝は、前の領域が読んだ後に足すので、後の領域だけが読む
fn frozen(worlds: &[World; 2], reader: &str, seed: u64, why: &str) {
    const RUNS: [&str; 3] = ["x-0000aaaa", "x-0000bbbb", "x-0000cccc"];
    const WORKS: [&str; 2] = ["w-1111aaaa", "w-1111bbbb"];
    let mut dice = Dice(seed * 2 + 1);
    // 送れない報告の一つは、送れる報告と同じ実行のIDにする
    let also = RUNS[dice.roll(2)];
    let mut report = |folder: &str, run: &str| {
        let work = WORKS[dice.roll(2)];
        let body = format!("# 撮影日の記録\n作業: {work} / 実行: {run}\n\n撮影日の本文。\n");
        (format!("{folder}/{run}/RESULT.md"), body)
    };
    let [one, two] = worlds;
    let shown = [report("open", RUNS[0]), report("open", RUNS[1])];
    // 送れる報告と同じ実行のIDか、別のID
    let hidden = [report("hidden", also), report("hidden", RUNS[2])];
    configure(&one.place, "");
    configure(&two.place, "");
    fn at(own: &(String, String)) -> File<'_> {
        file(&own.0, &own.1)
    }
    commit(&one.place, "repo", "main", "", &[at(&shown[0])]);
    commit(&one.place, "repo", "side", "main", &[at(&shown[1])]);
    let denied = json!({"all": "allow", "except": {"codex": "deny"}});
    let rules = json!([
        {"pattern": "hidden/**", "class": "report", "ai": denied},
        {"pattern": "**", "class": "report"},
    ]);
    let input = json!({"name": "前のもの", "place": one.place.path("repo"), "repo_id": "a".repeat(40),
                       "ai": {"all": "allow"}, "rules": rules});
    let input = input.to_string();
    let act = |own: &World, args: &[&str], input: Option<&str>| {
        let person = own.place.with(&[]);
        person.ok(args[0], &[&args[1..], &PERSON].concat(), input);
    };
    for own in worlds {
        act(own, &["collection add"], Some(&input));
        act(own, &["collection freeze", "前のもの"], None);
    }
    act(one, &["sync"], None);
    let files = [at(&hidden[0]), at(&hidden[1])];
    commit(&one.place, "repo", "more", "main", &files);
    act(two, &["sync"], None);
    let asked = [
        [&["resolve"][..], &RUNS, &WORKS].concat(),
        vec!["search", "撮影日"],
        vec!["open", WORKS[0]],
        vec!["open", RUNS[2]],
    ];
    for args in asked {
        let args = [&args[..], &["--json"]].concat();
        let [bare, full] = all_of(worlds, |own| {
            let got = own.agent(reader).run(&args, None);
            plain(&args, &got.json())
        });
        assert_eq!(bare, full, "{why} {args:?}");
    }
}

/// 送れる相手と人には、すべての印と日時が出る
fn whole(own: &World, why: &str) {
    let sql = "SELECT id || ' ' || at || ' ' || ifnull((
                 SELECT group_concat(kind, ',') FROM (
                   SELECT kind FROM review_marks WHERE knowledge = k.id AND cleared IS NULL
                   GROUP BY mark ORDER BY mark)), '')
               FROM knowledge AS k JOIN operations AS o ON o.op_id = changed ORDER BY id";
    let expected = own.rows(sql);
    let refs = own.rows(
        "SELECT 'kbp:knowledge/' || id || '@' || max(version) FROM knowledge_versions
         GROUP BY id ORDER BY id",
    );
    let refs: Vec<&str> = refs.iter().map(|own| &**own).collect();
    for (agent, more) in [
        (own.agent("ai:claude"), &[][..]),
        (own.place.with(&[]), &PERSON[..]),
    ] {
        let mut found = Vec::new();
        for part in refs.chunks(50) {
            let got = agent.ok("show", &[part, more].concat(), None);
            for own in got["data"]["items"].as_array().unwrap() {
                let id = &own["ref"].as_str().unwrap()[14..40];
                let notes = own["detail"]["mark_notes"].as_array();
                let notes = notes.into_iter().flatten();
                let notes: Vec<_> = notes.map(|own| own["kind"].as_str().unwrap()).collect();
                let at = millis(own["updated_at"].as_str().unwrap());
                found.push(format!("{id} {at} {}", notes.join(",")));
            }
        }
        assert_eq!(found, expected, "{why}");
    }
}

/// 日時を、協定世界時のミリ秒にする
fn millis(own: &str) -> i64 {
    let db = Connection::open_in_memory().unwrap();
    let sql = "SELECT CAST(round(unixepoch(?1, 'subsec') * 1000) AS INTEGER)";
    db.query_row(sql, [own], |row| row.get(0)).unwrap()
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, most: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % most
    }

    fn pick<T: Clone>(&mut self, all: &[T]) -> Option<T> {
        (!all.is_empty()).then(|| all[self.roll(all.len())].clone())
    }
}

/// 見えるものと、送れないもの
#[derive(Default)]
struct Things {
    /// 知識の今の版。初めの方は、もう変えない
    known: Vec<Obj>,
    entries: Vec<Obj>,
    /// 代理で採用し、まだ取り消していない変更案と、変えた知識
    taken: Vec<(Obj, Option<Ulid>)>,
}

struct Game {
    worlds: [World; 2],
    dice: Dice,
    n: u64,
    open: Things,
    dark: Things,
    /// 見えるものの、すべての版
    refs: Vec<Obj>,
    /// 見える変更案を書いた操作のうち、発端のTurnをまだ確かめていないもの
    turns: Vec<u64>,
    /// 送れない操作で変えた、見える知識
    touched: Vec<Ulid>,
    /// 行った操作の種類ごとの数
    met: std::collections::BTreeMap<String, usize>,
}

const PROOFS: [Proof; 4] = [Proof::Counter, Proof::Counter, Proof::Support, Proof::Case];

impl Game {
    fn new(seed: u64) -> Self {
        let mut own = Self {
            worlds: World::pair(),
            dice: Dice(seed),
            n: 1,
            open: Things::default(),
            dark: Things::default(),
            refs: vec![],
            touched: vec![],
            turns: vec![],
            met: std::collections::BTreeMap::new(),
        };
        (0..2).for_each(|_| own.capture());
        // 初めの知識は、一つの操作でまとめて置く
        let n = own.next();
        all_of(&own.worlds, |world| {
            let done = world.act(n, Who::Person, Operation::Capture, |_, asked, ids| {
                let mut changes = vec![];
                for (name, topic) in ["一つ目", "二つ目", "三つ目"]
                    .into_iter()
                    .zip(TOPICS.iter().cycle())
                {
                    let own = world::write(&draft(name, topic), Ai::OPEN, &[]);
                    let talk = Some(Conversation::NoFile);
                    changes.extend(create(ids, asked, &own, talk)?.1);
                }
                Ok(Outcome {
                    changes,
                    ..Outcome::default()
                })
            });
            done.unwrap();
        });
        own.settle();
        own.refs.extend(&own.open.known);
        own
    }

    fn next(&mut self) -> u64 {
        self.n += 1;
        self.n
    }

    fn met(&mut self, name: &str) {
        *self.met.entry(name.into()).or_default() += 1;
    }

    /// 見える操作。どちらの領域でも行い、担当の操作なら、返事も同じか確かめる
    fn both(&mut self, who: Who, act: impl Fn(&World, u64) -> Made<Done> + Sync) -> Option<Done> {
        let n = self.next();
        let [bare, full] = all_of(&self.worlds, |own| act(own, n));
        if who == Who::Codex {
            assert_eq!(answer(&bare), answer(&full), "{n}");
        }
        assert!(
            who == Who::Codex || bare.is_ok() == full.is_ok() || full.is_ok(),
            "{n} {full:?}"
        );
        bare.ok()
    }

    fn capture(&mut self) {
        let n = self.next();
        let body = format!("投入{n}の本文");
        let [own, _] = all_of(&self.worlds, |own| own.capture(n, &body, &[]));
        self.open.entries.push(own);
        self.refs.push(own);
    }

    /// 見える変更案を出し、採用するか、そのままにする
    fn adopt(&mut self, own: &Proposal, accepts: bool) -> Option<Done> {
        let n = self.next();
        let [bare, full] = all_of(&self.worlds, |world| {
            world.propose(n, Who::Codex, own, Conversation::NoFile)
        });
        let shown = |own: &Made<Obj>| match own {
            Ok(own) => own.to_string(),
            Err(ChangeError::Refused(own)) => format!("{:?} {:?}", own.reason, own.shown),
            Err(own) => panic!("{own:?}"),
        };
        assert_eq!(shown(&bare), shown(&full), "{own:?}");
        let made = bare.ok()?;
        self.refs.push(made);
        self.turns.push(n);
        if !accepts {
            self.met("出しただけ");
            return None;
        }
        let who = [Who::Person, Who::Proxy][self.dice.roll(2)];
        // 人の判断は、送れないものも見るので、違ってよい。見えない循環だけがある
        let n = self.next();
        let [bare, full] = all_of(&self.worlds, |world| world.accept(n, who, made));
        assert_eq!(bare.is_ok(), full.is_ok(), "{bare:?} {full:?}");
        let done = bare.ok()?;
        let target = items(&done).get(1).map(|own| own.0);
        let target = target.filter(|own| own.kind() == Kind::Knowledge);
        if who == Who::Proxy {
            let known = target.map(|own| own.id());
            self.open.taken.push((made, known));
        }
        self.met(own.action.name());
        Some(done)
    }

    fn create(&mut self) {
        let topic = TOPICS[self.dice.roll(2)];
        let name = format!("知識{}", self.n);
        let mut own = plan(Action::New, None);
        own.draft = draft(&name, topic);
        let basis = self.dice.pick(&self.open.entries);
        own.basis = basis.into_iter().map(reference).collect();
        let old = self.dice.pick(&self.open.known);
        if let Some(old) = old.filter(|_| self.dice.roll(3) == 0) {
            own.replaces = vec![old];
        }
        if let Some(done) = self.adopt(&own, true) {
            let made = items(&done)[1].0;
            self.open.known.retain(|one| !own.replaces.contains(one));
            self.open.known.push(made);
            self.refs.push(made);
        }
    }

    /// 見える操作を一つ
    fn shown(&mut self) {
        let Some(k) = self.dice.pick(&self.open.known) else {
            return self.create();
        };
        let accepts = self.dice.roll(4) > 0;
        let mut link = plan(Action::Link, Some(k));
        match self.dice.roll(14) {
            0 => self.capture(),
            13 => {
                let (n, change) = (self.next(), self.dice.roll(5));
                let to = [REPORT, SPOKEN][self.dice.roll(2)];
                all_of(&self.worlds, |own| own.follow(n, to, change));
                self.met(&format!("見える記録の変化{change}"));
                // 見える変更案の、発端のTurnを初めて尋ねる。送れなくなれば、どちらの領域でも見えなくなる
                if let Some(at) = self.dice.pick(&self.turns) {
                    self.turns.retain(|own| *own != at);
                    let denied = [&["codex"][..], &[]][self.dice.roll(2)];
                    let n = self.next();
                    all_of(&self.worlds, |own| own.follow_as(n, &turn(at), 0, denied));
                    self.met("見える発端");
                }
            }
            1 | 2 => self.create(),
            3 => {
                let mut own = plan(Action::Revise, Some(k));
                own.draft = draft(&format!("改めた{}", self.n), TOPICS[self.dice.roll(2)]);
                if let Some(done) = self.adopt(&own, accepts) {
                    let made = items(&done)[1].0;
                    self.open.known.retain(|own| *own != k);
                    self.open.known.push(made);
                    self.refs.push(made);
                }
            }
            4 | 5 => {
                let all = [&self.open.entries[..], &self.open.known].concat();
                let to = self.dice.pick(&all).filter(|own| own.id() != k.id());
                let other = [REPORT, SPOKEN][self.dice.roll(2)];
                let to = to.map_or(Ref::parse(other).unwrap(), reference);
                link.evidence = vec![evidence(&to, PROOFS[self.dice.roll(4)])];
                self.adopt(&link, accepts);
            }
            6 => {
                let to = self.dice.pick(&self.open.known);
                if let Some(to) = to.filter(|own| own.id() != k.id()) {
                    let kinds = [Relation::Conflict, Relation::Conflict, Relation::Premise];
                    link.relations = vec![(kinds[self.dice.roll(3)], to)];
                    self.adopt(&link, accepts);
                }
            }
            7 => {
                // 足した時点で外れている例には、印が付く
                link.show = vec![format!("関わりのない作業{}", self.n)];
                self.adopt(&link, true);
            }
            8 | 9 => {
                let act = match self.dice.roll(4) {
                    0 => Act::Add,
                    1 => Act::Clear(Some(Mark::Counter)),
                    2 => Act::Clear(Some(Mark::Conflict)),
                    _ => Act::Clear(None),
                };
                let done = self.both(Who::Codex, |own, n| own.mark(n, Who::Codex, k.id(), act));
                self.met(if done.is_some() {
                    "担当の印"
                } else {
                    "印の断り"
                });
            }
            10 => {
                let done = self.dice.pick(&self.open.entries);
                if let Some(own) = done {
                    let act = |world: &World, n| world.drop_entry(n, Who::Codex, own);
                    let done = self.both(Who::Codex, act);
                    self.met(if done.is_some() {
                        "不要"
                    } else {
                        "不要の断り"
                    });
                }
            }
            11 => {
                let retire = plan(Action::Retire, Some(k));
                if self.adopt(&retire, accepts).is_some() {
                    self.open.known.retain(|own| *own != k);
                }
            }
            _ => {
                // 送れない変更が後にあると、戻せるかが違う（人の操作の結果）
                let ours = |own: &(Obj, Option<Ulid>), touched: &[Ulid]| {
                    own.1.is_none_or(|own| !touched.contains(&own))
                };
                let all = self.open.taken.iter().copied();
                let all: Vec<_> = all.filter(|own| ours(own, &self.touched)).collect();
                if let Some(own) = self.dice.pick(&all) {
                    self.open.taken.retain(|one| *one != own);
                    let act = |world: &World, n| world.cancel(n, own.0);
                    if let Some(done) = self.both(Who::Person, act) {
                        for (obj, _) in items(&done) {
                            let known = obj.kind() == Kind::Knowledge;
                            if known && !self.refs.contains(&obj) {
                                self.refs.push(obj);
                            }
                        }
                        self.settle();
                        self.met("取り消し");
                    }
                }
            }
        }
    }

    /// 有効な見える知識を、見える領域から読み直す
    fn settle(&mut self) {
        let sql = "SELECT 'kbp:knowledge/' || id || '@' || max(version) FROM knowledge_versions
                   JOIN knowledge USING (id) WHERE state = 'current' GROUP BY id ORDER BY id";
        let all = self.worlds[0].rows(sql);
        self.open.known = all.iter().map(|own| Obj::parse(own).unwrap()).collect();
    }

    /// 送れない変更案を、送れないものを足した領域にだけ出して、採用する
    fn sneak(&mut self, own: &Proposal, of: Option<Obj>) -> Option<Done> {
        let talk = Conversation::Lines(ai(&["codex"]), vec![]);
        // 取り消せるのは、代理で採用したものだけ
        let proxy = self.dice.roll(3) == 0;
        let (one, two) = (self.next(), self.next());
        let full = &self.worlds[1];
        let done = if proxy {
            let done = full.propose(one, Who::Person, own, talk);
            done.and_then(|made| Ok((made, full.accept(two, Who::Proxy, made)?)))
        } else {
            full.propose_and_accept(one, own, talk)
        };
        let (made, done) = match done {
            Ok(own) => own,
            Err(ChangeError::Refused(reject)) => {
                self.met(&format!(
                    "送れない{}の断り {:?}",
                    own.action.name(),
                    reject.reason
                ));
                return None;
            }
            Err(own) => panic!("{own:?}"),
        };
        self.touched.extend(of.map(|own| own.id()));
        if proxy {
            self.dark.taken.push((made, None));
        }
        self.met(&format!("送れない{}", own.action.name()));
        Some(done)
    }

    fn hidden(&mut self) {
        let k = self.dice.pick(&self.open.known);
        match self.dice.roll(12) {
            10 | 11 => {
                // 書いた後で、発端のTurnが送れなくなる
                let n = self.next();
                let body = format!("隠した会話の投入{n}");
                let made = self.worlds[1].capture_as(n, Who::Whisper, &body, &[]);
                let next = self.next();
                self.worlds[1].follow_as(next, &turn(n), 0, &["codex"]);
                self.dark.known.push(made);
                self.met("送れない発端");
            }
            8 | 9 => {
                let (n, change) = (self.next(), self.dice.roll(5));
                let to = [SECRET, WHISPER][self.dice.roll(2)];
                self.worlds[1].follow(n, to, change);
                self.met(&format!("送れない記録の変化{change}"));
            }
            0 | 1 => {
                let mut own = plan(Action::New, None);
                own.draft = draft(&format!("隠した{}", self.n), TOPICS[self.dice.roll(2)]);
                let basis = self.dice.pick(&self.open.entries);
                own.basis = basis.into_iter().map(reference).collect();
                let to = [SECRET, WHISPER][self.dice.roll(2)];
                own.basis.push(Ref::parse(to).unwrap());
                let kind = [Relation::Conflict, Relation::Premise][self.dice.roll(2)];
                own.relations = k.into_iter().map(|own| (kind, own)).collect();
                if let Some(done) = self.sneak(&own, None) {
                    self.dark.known.push(items(&done)[1].0);
                }
            }
            2..=4 => {
                let dark = self.dice.pick(&self.dark.known);
                let other = [SECRET, WHISPER][self.dice.roll(2)];
                let to = dark.map_or(Ref::parse(other).unwrap(), reference);
                let role = PROOFS[self.dice.roll(4)];
                let mut own = plan(Action::Link, k);
                own.evidence = vec![evidence(&to, role)];
                self.sneak(&own, k);
            }
            5 => {
                let mut own = plan(Action::Words, None);
                own.edits = vec![Edit {
                    to: Axis::Topic(TOPICS[self.dice.roll(2)].into()),
                    add: vec![format!("隠した語{}", self.n)],
                    cut: vec![],
                }];
                self.sneak(&own, None);
            }
            6 => {
                // 人が、見える印も見えない印も、まとめて消す
                if let Some(k) = k {
                    let act = Act::Clear(None);
                    self.both(Who::Person, |own, n| own.mark(n, Who::Person, k.id(), act));
                    self.met("人が印を消す");
                }
            }
            _ => {
                if let Some(own) = self.dice.pick(&self.dark.taken) {
                    self.dark.taken.retain(|one| *one != own);
                    let n = self.next();
                    self.worlds[1].cancel(n, own.0).unwrap();
                    self.met("送れない取り消し");
                }
            }
        }
    }

    /// 送れないものの、KBPの中の値の全部
    fn denied(&self) -> Vec<Obj> {
        let sql =
            r#"SELECT key FROM scopes WHERE side = 'own' AND ai LIKE '%"codex"%' ORDER BY key"#;
        let all = self.worlds[1].rows(sql);
        all.iter().map(|own| Obj::parse(own).unwrap()).collect()
    }
}

/// どちらの領域でも、同時に行う
fn all_of<T: Send>(worlds: &[World; 2], act: impl Fn(&World) -> T + Sync) -> [T; 2] {
    std::thread::scope(|scope| {
        let all = worlds.each_ref();
        let all = all.map(|own| scope.spawn(|| act(own)));
        all.map(|own| own.join().unwrap())
    })
}

fn tighten(all: &[Obj]) -> Change {
    let to = Scope {
        ai: ai(&["codex"]),
        ..Scope::OPEN
    };
    let to = all.iter().map(|own| (*own, to.clone())).collect();
    Change::Tighten { to, reason: None }
}

fn loosen(all: &[Obj]) -> Change {
    let to = all.iter().map(|own| (*own, Scope::OPEN)).collect();
    Change::Loosen { to, reason: None }
}

/// でたらめな操作の列。`steps` は、見える操作と送れない操作を合わせた数
fn play(seed: u64, steps: usize) -> Game {
    let mut own = Game::new(seed);
    for _ in 0..steps {
        match own.dice.roll(2) {
            0 => own.shown(),
            _ => own.hidden(),
        }
    }
    own
}

fn random(seed: u64) {
    let own = play(seed, STEPS);
    let why = format!("{seed} {:?}", own.met);
    // 相手の分からないAIにも、同じに見せない
    let reader = ["ai:codex", "ai:codex", "ai:codex", "ai"][seed as usize % 4];
    same(&own.worlds, reader, &own.refs, seed as usize, &why);
    whole(&own.worlds[1], &why);
    frozen(&own.worlds, reader, seed, &why);
}

/// 送れないものを緩めれば、印も日時も見える。もう一度厳しくすれば、また見えなくなる
fn turned(seed: u64) {
    let mut own = play(seed, STEPS);
    let why = format!("{seed} {:?}", own.met);
    let (denied, n) = (own.denied(), own.next());
    assert!(!denied.is_empty(), "{why}");
    let refs = &own.refs;
    let [_, full] = &own.worlds;
    let closed = r#"SELECT key FROM scopes WHERE side = 'peer' AND ai LIKE '%"codex"%'"#;
    let closed = full.rows(closed);
    let peers = |denied| {
        let all = closed.iter();
        all.for_each(|own| world::read_from_peer(&full.place, own, denied));
    };
    peers(None);
    full.set(n, loosen, &denied);
    let [codex, claude] = ["ai:codex", "ai:claude"].map(|reader| {
        let refs: Vec<String> = refs.iter().map(ToString::to_string).collect();
        let refs: Vec<&str> = refs.iter().map(|own| &**own).take(50).collect();
        full.agent(reader).ok("show", &refs, None)
    });
    assert_eq!(codex, claude, "{why}");
    peers(Some("codex"));
    let n = own.next();
    own.worlds[1].set(n, tighten, &denied);
    let refs = &own.refs;
    let shown = own.worlds.each_ref().map(|world| {
        let refs: Vec<String> = refs.iter().map(ToString::to_string).collect();
        let refs: Vec<&str> = refs.iter().map(|own| &**own).take(50).collect();
        plain(&["show"], &world.agent("ai:codex").ok("show", &refs, None))
    });
    assert_eq!(shown[0], shown[1], "{why}");
}

macro_rules! seeds {
    ($($name:ident = $act:ident($seed:expr),)*) => {$(
        #[test]
        fn $name() {
            $act($seed);
        }
    )*};
}

seeds! {
    kbp_11_nothing_unseen_shows_one = random(1),
    kbp_11_nothing_unseen_shows_two = random(2),
    kbp_11_nothing_unseen_shows_three = random(3),
    kbp_11_nothing_unseen_shows_four = random(4),
    kbp_11_nothing_unseen_shows_five = random(5),
    kbp_11_nothing_unseen_shows_six = random(6),
    kbp_11_nothing_unseen_shows_seven = random(7),
    kbp_11_nothing_unseen_shows_eight = random(8),
    kbp_11_what_turns_seen_shows_again_one = turned(3),
    kbp_11_what_turns_seen_shows_again_two = turned(104),
}

/// 決まった場面を作る、二つの領域
struct Scene {
    worlds: [World; 2],
    n: u64,
}

impl Scene {
    fn new() -> Self {
        let (worlds, n) = (World::pair(), 1);
        Self { worlds, n }
    }

    fn next(&mut self) -> u64 {
        self.n += 1;
        self.n
    }

    fn entry(&mut self, body: &str, basis: &[&str]) -> Obj {
        let n = self.next();
        all_of(&self.worlds, |own| own.capture(n, body, basis))[0]
    }

    /// どちらの領域でも、codex の担当が出して、人が採用する。変えた知識を返す
    fn adopt(&mut self, own: &Proposal) -> (Obj, Obj) {
        let (one, two) = (self.next(), self.next());
        let done = all_of(&self.worlds, |world| {
            let made = world.propose(one, Who::Codex, own, Conversation::NoFile);
            let made = made.unwrap();
            (
                made,
                items(&world.accept(two, Who::Person, made).unwrap())[1].0,
            )
        });
        assert_eq!(done[0], done[1]);
        done[0]
    }

    fn known(&mut self, name: &str) -> Obj {
        let mut own = plan(Action::New, None);
        own.draft = draft(name, TOPICS[0]);
        self.adopt(&own).1
    }

    /// 二つ目の領域だけで、送れない変更案を採用する。変更案と、変えた知識を返す
    fn sneak(&mut self, own: &Proposal) -> (Obj, Obj) {
        let (one, two) = (self.next(), self.next());
        let talk = Conversation::Lines(ai(&["codex"]), vec![]);
        let full = &self.worlds[1];
        let made = full.propose(one, Who::Person, own, talk).unwrap();
        let done = full.accept(two, Who::Person, made).unwrap();
        (made, items(&done)[1].0)
    }

    /// 送れない知識。`relations` を持つ
    fn dark(&mut self, name: &str, relations: &[(Relation, Obj)], basis: &[Obj]) -> (Obj, Obj) {
        let mut own = plan(Action::New, None);
        own.draft = draft(name, TOPICS[0]);
        own.relations = relations.to_vec();
        own.basis = basis.iter().map(|own| reference(*own)).collect();
        self.sneak(&own)
    }

    fn full(&self) -> &World {
        &self.worlds[1]
    }

    fn show(&self, reader: &str, own: Obj) -> Value {
        let mut agent = self.full().agent(reader);
        let mut args = vec![own.to_string()];
        if reader == "human" {
            agent = self.full().place.with(&[]);
            args.extend(PERSON.map(String::from));
        }
        let args: Vec<&str> = args.iter().map(|own| &**own).collect();
        agent.ok("show", &args, None)["data"]["items"][0].take()
    }

    fn same(&self, refs: &[Obj], why: &str) {
        same(&self.worlds, "ai:codex", refs, 0, why);
    }
}

fn kinds(item: &Value) -> Value {
    item["detail"]["marks"].clone()
}

/// codex の担当が、ほかの人の変更案を採用する
fn judged(own: &World, made: Obj) -> Value {
    let made = made.to_string();
    let rev = own.agent("ai:codex").ok("resolve", &[&made], None);
    let rev = rev["data"]["items"][0]["rev"].to_string();
    own.agent("ai:codex")
        .call("proposal accept", &[&made, "--expect", &rev], None)
}

/// 反例、相手の側からの矛盾、投入の使用は、印にも、状態にも、日時にも出ない。人がまとめて消しても、担当が不要にしても同じ
#[test]
fn kbp_11_ties_from_the_other_side_do_not_show() {
    let mut own = Scene::new();
    let e = own.entry("使う投入", &[]);
    let [k, near] = ["一つ目", "二つ目"].map(|name| own.known(name));
    let mut link = plan(Action::Link, Some(k));
    link.evidence = vec![evidence(&Ref::parse(SECRET).unwrap(), Proof::Counter)];
    own.sneak(&link);
    let (used, _) = own.dark("隠した", &[(Relation::Conflict, near)], &[e]);
    let refs = [e, k, near];
    own.same(&refs, "結んだ後");
    for reader in ["ai:claude", "human"] {
        assert_eq!(kinds(&own.show(reader, k)), json!(["counter"]));
        assert_eq!(kinds(&own.show(reader, near)), json!(["conflict"]));
        let item = own.show(reader, e);
        assert_eq!(
            (&item["state"], &item["detail"]["used_in"]),
            (&json!("used"), &json!(used.to_string()))
        );
    }
    let item = own.show("ai:codex", e);
    assert_eq!(
        (&item["state"], &item["hidden"]),
        (&json!("unhandled"), &Value::Null)
    );

    // 担当には、見えない印は「ない」。人が消しても、日時は動かない
    let n = own.next();
    let clear = Act::Clear(None);
    let [bare, full] = all_of(&own.worlds, |own| own.mark(n, Who::Codex, k.id(), clear));
    assert_eq!(answer(&bare), answer(&full));
    assert_eq!(kinds(&own.show("human", k)), json!(["counter"]));
    let n = own.next();
    own.full().mark(n, Who::Person, near.id(), clear).unwrap();
    own.same(&refs, "人が消した後");
}

/// 一つの操作で、送れるものと送れないものの両方から付いた印と日時は、送れる分で見せる
#[test]
fn a_mark_from_both_shows_the_part_that_can_be_sent() {
    let mut own = Scene::new();
    let mixed = own.known("三つ目");
    let mut link = plan(Action::Link, Some(mixed));
    link.evidence = [SECRET, REPORT]
        .map(|to| evidence(&Ref::parse(to).unwrap(), Proof::Counter))
        .into();
    own.sneak(&link);
    let [codex, person] = ["ai:codex", "human"].map(|reader| own.show(reader, mixed));
    assert_eq!(codex["updated_at"], person["updated_at"]);
    let notes = [&codex, &person].map(|own| own["detail"]["mark_notes"].as_array().unwrap().len());
    assert_eq!((notes, kinds(&codex)), ([1, 2], json!(["counter"])));
    let args = ["本文", "--in", "knowledge"];
    let found = own.full().agent("ai:codex").ok("search", &args, None);
    let first = &found["data"]["knowledge"]["items"][0];
    assert_eq!(
        (&first["ref"], &first["updated_at"]),
        (&json!(mixed.to_string()), &person["updated_at"])
    );
}

/// 送れない変更案が使った投入を、担当が使うか不要にしても、返事は変わらない。送れる相手と人には、使用済みのまま
#[test]
fn kbp_11_an_entry_used_unseen_can_be_used_or_dropped() {
    let mut own = Scene::new();
    let [e, f] = ["使う投入", "もう一つの投入"].map(|body| own.entry(body, &[]));
    let near = own.known("見える");
    own.dark("隠した", &[], &[e]);
    // 同じ投入を使った変更案を、担当が採用すると、使用済みになったと返る
    let mut more = plan(Action::Link, Some(near));
    more.evidence = vec![evidence(&reference(e), Proof::Case)];
    let n = own.next();
    let made = all_of(&own.worlds, |world| {
        let talk = Conversation::NoFile;
        world.propose(n, Who::Person, &more, talk).unwrap()
    })[0];
    let n = own.next();
    let [bare, full] = all_of(&own.worlds, |world| world.accept(n, Who::Judge, made));
    let states = items(bare.as_ref().unwrap()).into_iter();
    let states: Vec<_> = states.map(|own| own.1.unwrap()).collect();
    assert_eq!(states, [State::Accepted, State::Current, State::Used]);
    assert_eq!(answer(&bare), answer(&full));

    // 不要にしても、送れる相手には、使用済みのまま
    let (used, _) = own.dark("隠した次", &[], &[f]);
    let n = own.next();
    let done = all_of(&own.worlds, |world| world.drop_entry(n, Who::Codex, f));
    assert_eq!(answer(&done[0]), answer(&done[1]));
    same(&own.worlds, "ai:codex", &[e, f, near], 1, "不要にした後");
    assert_eq!(own.show("ai:codex", f)["state"], "dropped");
    let item = own.show("human", f);
    assert_eq!(
        (&item["state"], &item["detail"]["used_in"]),
        (&json!("used"), &json!(used.to_string()))
    );
    // 結び付きも消えない
    let links = own
        .full()
        .agent("ai:claude")
        .ok("links", &[&f.to_string()], None);
    let of = &links["data"]["results"][0]["items"];
    assert!(of.to_string().contains(&used.to_string()), "{links}");
}

/// 送れない矛盾があっても、`proposal show` には出ない。採用では止まるが、訳は、送れる矛盾のときと同じ文。人が採用した後も同じ
#[test]
fn kbp_11_an_unseen_conflict_stops_without_saying_why() {
    let mut own = Scene::new();
    let [k, near, open] = ["一つ目", "二つ目", "見える相手"].map(|name| own.known(name));
    own.dark("隠した", &[(Relation::Conflict, k)], &[]);
    let mut link = plan(Action::Link, Some(open));
    link.relations = vec![(Relation::Conflict, near)];
    own.adopt(&link);
    let mut asked = Vec::new();
    for of in [k, near] {
        let n = own.next();
        let retire = plan(Action::Retire, Some(of));
        let made = all_of(&own.worlds, |world| {
            let talk = Conversation::NoFile;
            world.propose(n, Who::Person, &retire, talk).unwrap()
        });
        asked.push(made[0]);
    }
    let refs = [k, near, open, asked[0], asked[1]];
    own.same(&refs, "出した後");
    let judge = |own: &Scene, reader, of| {
        let detail = own.show(reader, of)["detail"].take();
        [detail["needed"].clone(), detail["why"].clone()]
    };
    let (other, person) = (
        [json!("other"), Value::Null],
        [json!("person"), json!("conflict")],
    );
    assert_eq!(judge(&own, "ai:codex", asked[0]), other);
    assert_eq!(judge(&own, "ai:codex", asked[1]), person);
    assert_eq!(judge(&own, "ai:claude", asked[0]), person);
    let [unseen, seen] = [asked[0], asked[1]].map(|made| judged(own.full(), made)["error"].take());
    assert_eq!(unseen["code"], "needs_person");
    assert_eq!(unseen["refs"], json!([k.to_string()]));
    for name in ["code", "message", "rule", "next"] {
        assert_eq!(unseen[name], seen[name], "{name}");
    }
    let n = own.next();
    let done = all_of(&own.worlds, |world| world.accept(n, Who::Person, asked[0]));
    assert!(done.iter().all(Result::is_ok));
    own.same(&refs, "採用した後");
    assert_eq!(judge(&own, "ai:codex", asked[0]), other);
    assert_eq!(judge(&own, "ai:claude", asked[0]), person);
    // 自動処理は、値を見て後から絞るので、どの相手にも送れるものだけを受け取る
    let index = own
        .full()
        .place
        .with(&[("KBP_ACTOR", world::AUTOMATION), ("KBP_FOR", "index")]);
    let got = index.ok("show", &[&k.to_string()], None);
    assert_eq!(kinds(&got["data"]["items"][0]), json!([]));
}

/// 前からある根拠を送れなければ、同じ会話の、送れるTurnは、新しい根拠に見える。採用では止まるが、訳は示さない
#[test]
fn kbp_11_unseen_evidence_does_not_age_a_new_one() {
    let mut own = Scene::new();
    let [k, near] = ["一つ目", "二つ目"].map(|name| own.known(name));
    let turn = |of: &str| format!("{TALK}#turn={of}");
    for world in &own.worlds {
        world::read_from_peer(&world.place, &turn("1"), None);
        world::read_from_peer(&world.place, &turn("2"), Some("codex"));
        // 知らせに出る、確かめた日時もそろえる
        let sql = "UPDATE scopes SET checked_at = 5, reads = reads + 1 WHERE key GLOB 'acz:*'";
        assert!(world.db().execute(sql, []).unwrap() > 1);
    }
    let mut link = plan(Action::Link, Some(k));
    link.relations = vec![(Relation::Conflict, near)];
    own.adopt(&link);
    link = plan(Action::Link, Some(k));
    link.evidence = vec![evidence(&Ref::parse(&turn("1-2")).unwrap(), Proof::Counter)];
    own.sneak(&link);
    let mut merge = plan(Action::New, None);
    (merge.draft, merge.replaces) = (draft("まとめる", TOPICS[0]), vec![k]);
    merge.evidence = vec![evidence(&Ref::parse(&turn("1")).unwrap(), Proof::Support)];
    let n = own.next();
    let made = all_of(&own.worlds, |world| {
        let talk = Conversation::NoFile;
        world.propose(n, Who::Person, &merge, talk).unwrap()
    })[0];
    let judge = |own: &Scene, reader| {
        let detail = own.show(reader, made)["detail"].take();
        [detail["needed"].clone(), detail["why"].clone()]
    };
    let other = [json!("other"), Value::Null];
    let person = [json!("person"), json!("conflict")];
    own.same(&[k, near, made], "出した後");
    assert_eq!(judge(&own, "ai:codex"), other);
    assert_eq!(judge(&own, "ai:claude"), person);
    let error = judged(own.full(), made)["error"].take();
    assert_eq!(error["code"], "needs_person");
    assert!(!error["message"].to_string().contains("根拠"), "{error}");
    let n = own.next();
    own.full().accept(n, Who::Person, made).unwrap();
    assert_eq!(judge(&own, "ai:codex"), other);
    assert_eq!(judge(&own, "ai:claude"), person);
}

/// 同義語だけが送れなくなった印は、同義語を足した変更案を送れる相手にだけ見せる
#[test]
fn kbp_11_a_lost_synonym_is_marked_for_those_who_can_see_it() {
    let mut own = Scene::new();
    let mut heavy = plan(Action::New, None);
    heavy.draft = draft("大きい", TOPICS[0]);
    heavy.draft.impact = Some(Impact::High);
    let k = own.adopt(&heavy).1;
    let before = own.show("ai:codex", k)["updated_at"].take();
    let mut words = plan(Action::Words, None);
    words.edits = vec![Edit {
        to: Axis::Topic(TOPICS[0].into()),
        add: vec!["撮った日".into()],
        cut: vec![],
    }];
    let (one, two) = (own.next(), own.next());
    let talk = Conversation::NoFile;
    let made = own.full().propose(one, Who::Person, &words, talk).unwrap();
    own.full().accept(two, Who::Person, made).unwrap();
    let n = own.next();
    own.full().set(n, tighten, &[made]);
    for reader in ["ai:claude", "human"] {
        assert_eq!(kinds(&own.show(reader, k)), json!(["scope"]));
    }
    let item = own.show("ai:codex", k);
    assert_eq!((kinds(&item), &item["updated_at"]), (json!([]), &before));
}

/// 送れない関係と合わせてできる循環は、出す前にも `proposal show` にも出ず、採用でだけ、訳を示さずに止まる
#[test]
fn kbp_11_an_unseen_cycle_stops_without_saying_why() {
    let mut own = Scene::new();
    let [k, near] = ["一つ目", "二つ目"].map(|name| own.known(name));
    let (_, dark) = own.dark("隠した", &[(Relation::Premise, k)], &[]);
    let mut link = plan(Action::Link, Some(near));
    link.relations = vec![(Relation::Premise, dark)];
    own.sneak(&link);
    link = plan(Action::Link, Some(k));
    link.relations = vec![(Relation::Premise, near)];
    let n = own.next();
    let made = all_of(&own.worlds, |world| {
        let made = world.propose(n, Who::Codex, &link, Conversation::NoFile);
        made.unwrap()
    })[0];
    let [codex, claude] = ["ai:codex", "ai:claude"].map(|reader| {
        let checks = own.show(reader, made)["detail"]["checks"].take();
        checks.to_string().contains("循環する")
    });
    assert_eq!((codex, claude), (false, true));
    let error = judged(own.full(), made)["error"].take();
    assert_eq!(
        (&error["code"], &error["refs"]),
        (&json!("needs_person"), &json!([k.to_string()]))
    );
    assert!(!error.to_string().contains("循環"), "{error}");
    let n = own.next();
    let Err(ChangeError::Refused(own)) = own.full().accept(n, Who::Person, made) else {
        panic!("循環を断らない");
    };
    assert!(own.reason != Reason::PersonDecides);
}

/// 自分の側のものは、今までどおり示す：置き換えられた知識の有効性、送れない相手への関係、送れない照合例。矛盾の印は出さない
#[test]
fn what_belongs_to_the_knowledge_itself_is_still_told() {
    let mut own = Scene::new();
    let [old, tied, taught] = ["置き換える", "結ぶ", "例を足す"].map(|name| own.known(name));
    let before = [old, tied, taught].map(|of| own.show("ai:codex", of)["updated_at"].clone());
    let mut next = plan(Action::New, None);
    (next.draft, next.replaces) = (draft("隠した", TOPICS[0]), vec![old]);
    let (_, dark) = own.sneak(&next);
    let mut link = plan(Action::Link, Some(tied));
    link.relations = vec![(Relation::Conflict, dark)];
    own.sneak(&link);
    link = plan(Action::Link, Some(taught));
    link.show = vec!["隠した、関わりのない作業".into()];
    own.sneak(&link);
    let all = [
        (old, "superseded", "replaced_by"),
        (tied, "current", "relations"),
        (taught, "current", "examples"),
    ];
    for ((of, state, hidden), before) in all.into_iter().zip(before) {
        let item = own.show("ai:codex", of);
        assert_eq!(
            (&item["state"], &item["hidden"], kinds(&item)),
            (&json!(state), &json!([hidden]), json!([]))
        );
        assert_ne!(item["updated_at"], before);
        assert!(!item.to_string().contains("隠した"));
    }
    let marks = [old, tied, taught].map(|of| kinds(&own.show("ai:claude", of)));
    assert_eq!(marks, [json!([]), json!(["conflict"]), json!(["example"])]);
}

/// 二つの元から厳しくなった印は、どれかを送れれば、一つの印として出る。送れない前の版と、変更案の置き換える知識の値だけが
/// 変わっても、日時は動かない。控えから戻しても、見え方は変わらない
#[test]
fn kbp_11_marks_and_dates_follow_what_can_be_sent_now() {
    let mut own = Scene::new();
    let full = |own: &Scene, change: Change, n| own.full().set(n, |_| change, &[]);
    let deny = |of: &[Obj], names: &[&str]| {
        let to = Scope {
            ai: ai(names),
            ..Scope::OPEN
        };
        let to = of.iter().map(|own| (*own, to.clone())).collect();
        Change::Tighten { to, reason: None }
    };
    let [seen, dark] = ["見える元", "隠す元"].map(|body| own.entry(body, &[]));
    let mut both = plan(Action::New, None);
    both.draft = draft("二つから", TOPICS[0]);
    both.basis = [seen, dark].map(reference).into();
    let mut one = plan(Action::New, None);
    (one.draft, one.basis) = (draft("一つから", TOPICS[1]), vec![reference(dark)]);
    let [both, one] = [both, one].map(|own_| own.adopt(&own_).1);
    let old = own.known("前の版");
    let mut next = plan(Action::Revise, Some(old));
    next.draft = draft("次の版", TOPICS[0]);
    let newest = own.adopt(&next).1;
    let gone = own.known("置き換える");
    let mut merge = plan(Action::New, None);
    (merge.draft, merge.replaces) = (draft("まとめる", TOPICS[0]), vec![gone]);
    let n = own.next();
    let talk = Conversation::NoFile;
    let merge = own.full().propose(n, Who::Person, &merge, talk).unwrap();

    // 隠してから、元を使ったものだけを、人が緩める。前の版と置き換える知識は、隠したままにする
    let n = own.next();
    full(&own, deny(&[dark, old], &["codex"]), n);
    let n = own.next();
    full(&own, deny(&[gone], &["codex", "agy"]), n);
    let n = own.next();
    own.full().set(n, loosen, &[both, one, merge]);
    let n = own.next();
    let clear = Act::Clear(None);
    let done = own.full().mark(n, Who::Person, both.id(), clear);
    done.unwrap();
    let to = |of: Obj, names: &[&str]| {
        let own = Scope {
            ai: ai(names),
            ..Scope::OPEN
        };
        let (to, reason) = ([(of, own)].into(), None);
        Change::Loosen { to, reason }
    };
    let n = own.next();
    full(&own, to(newest, &[]), n);
    let n = own.next();
    full(&own, deny(&[newest], &["agy"]), n);
    let at = |own: &Scene, of| own.show("ai:codex", of)["updated_at"].clone();
    let before = [newest, merge].map(|of| at(&own, of));

    let n = own.next();
    full(&own, deny(&[seen, dark, old], &["agy"]), n);
    let n = own.next();
    full(&own, to(gone, &["codex"]), n);
    assert_eq!([newest, merge].map(|of| at(&own, of)), before);
    for (of, before) in [newest, merge].into_iter().zip(&before) {
        assert_ne!(own.show("human", of)["updated_at"], *before);
    }

    let shown = |own: &Scene| {
        let all = ["ai:codex", "ai:claude", "human"].into_iter();
        let all = all.flat_map(|reader| [both, one].map(|of| own.show(reader, of)));
        all.collect::<Vec<_>>()
    };
    let first = shown(&own);
    let marks: Vec<_> = first.iter().map(kinds).collect();
    let [scope, none] = [json!(["scope"]), json!([])];
    assert_eq!(marks[..2], [scope.clone(), none]);
    assert!(marks[2..].iter().all(|own| *own == scope), "{marks:?}");
    let notes = first
        .iter()
        .map(|own| own["detail"]["mark_notes"].as_array());
    let notes: Vec<_> = notes.map(|own| own.map_or(0, Vec::len)).collect();
    assert_eq!(notes, [1, 0, 1, 1, 1, 1]);

    let person = own.full().place.with(&[]);
    let made = person.ok("backup create", &PERSON, None);
    let id = made["data"]["backup"]["id"].as_str().unwrap().to_owned();
    person.ok(
        "mark add",
        &[&[&*one.to_string(), "--reason", "後の印"][..], &PERSON].concat(),
        None,
    );
    let input = json!({"backup": id}).to_string();
    person.ok("backup restore", &PERSON, Some(&input));
    let last = shown(&own);
    for (first, last) in first.iter().zip(&last) {
        let part = |own: &Value| [kinds(own), own["updated_at"].clone(), own["state"].clone()];
        assert_eq!(part(first), part(last));
    }
}

/// 手で広く探すときに、`KBP_SEEDS=<初め>-<終わり>` で流す
#[test]
#[ignore = "広く探すときだけ"]
fn kbp_11_nothing_unseen_shows_widely() {
    let own = std::env::var("KBP_SEEDS").unwrap();
    let (from, to) = own.split_once('-').unwrap();
    for seed in from.parse().unwrap()..=to.parse::<u64>().unwrap() {
        random(seed);
        if seed % 4 == 0 {
            turned(seed);
        }
    }
}
