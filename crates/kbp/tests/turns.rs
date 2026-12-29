//! KBP-10、KBP-11、KBP-20。ACZの会話のTurnを、元、根拠、発端に使い、その後の変化を読んで反映する所を、代役のACZで確かめる
//! （`docs/detail.md` の8章「ACZの会話」）。
//!
//! この試験の実行ファイルを `acz` の名前で置くと、代役になる。隣の `world.json` から答え、呼ばれ方を `asked` に残す。`wmh` の名前で
//! 置くと、担当のことだけを答える。試験の一覧と `main` を自分で持ち、1件ずつ流せる。

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use common::example::{draft_of, example, replaced, same, same_with_file};
use common::world::{self, ADMIN, AGENT, AUTOMATION, OTHER, add, plan, propose};
use common::{Caller, Place, copy_folder};
use rusqlite::Connection;
use serde_json::{Value, json};

const K2: &str = "kbp:knowledge/01QAP6P1M0F3AADN9MSQ0EH7WR@1";
const TALK: &str = "acz:thread/01QAP30VM0P3WHJWZ8S2GTZJ0Y";
const FAR: &str = "acz:thread/01QAP30VM0SK2MJHHSDZYQQ1XE";
const FIRST: &str = "01QAP30VM0H4N8P2C6F0Q9D7ZA";
const SECOND: &str = "01QAP30VM0H4N8P2C6F0Q9D7ZB";
const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];
const FOR_AI: [&str; 4] = ["--as", ADMIN, "--for", "ai:claude"];
/// 代役の返事の題。KBPのどこにも残らない
const TITLE: &str = "代役の題";
/// 「届かない」と「まだ確かめていない」を、文で見分ける
const UNKNOWN: &str = "まだ一度も確かめていない";

type Test = (&'static str, fn());

macro_rules! tests {
    ($($name:ident,)+) => { const TESTS: &[Test] = &[$((stringify!($name), $name as fn())),+]; };
}

tests! {
    kbp_11_links_does_not_reveal_pending_evidence_of_withheld_knowledge,
    kbp_11_pending_source_matches_examples,
    kbp_11_pending_excerpt_matches_example,
    kbp_11_pending_range,
    kbp_11_pending_cycles,
    kbp_10_what_was_written_in_a_turn_follows_it,
    kbp_10_what_an_agent_writes_is_tied_to_its_turn,
    kbp_10_what_an_agent_writes_in_proposals_is_tied_to_its_turn,
    kbp_10_people_and_what_is_recorded_for_them_are_not_tied,
    kbp_10_a_turn_only_tightens_what_was_written_in_it,
    kbp_10_a_revised_source_follows_the_turn_of_the_version_before,
    kbp_10_an_earlier_version_reaches_the_next_as_in_proposals,
    kbp_10_a_given_source_does_not_untie_the_turn_it_is_written_in,
    kbp_10_a_broken_turn_stops_only_what_would_be_tied,
    kbp_10_what_is_given_again_in_a_revised_proposal_follows_the_version_before,
    kbp_10_what_was_denied_before_a_revision_stays_on_what_is_given_again,
    writing_does_not_wait_for_its_own_turn,
    without_acz_nothing_is_called_or_told,
    a_known_denial_of_the_turn_is_applied_at_once,
    turns_are_used_one_by_one,
    turns_that_cannot_be_used_are_refused,
    a_turn_can_be_used_once_it_is_sent,
    quotes_and_excerpts_are_compared_with_what_was_said,
    an_undone_or_lost_turn_marks_what_cites_it,
    an_erased_turn_takes_only_the_excerpts_that_are_gone,
    changes_from_several_turns_of_a_talk_are_read_at_once,
    an_excerpt_seen_before_the_time_ran_out_is_kept,
    kbp_11_after_a_restore_there_only_what_is_gone_is_erased,
    after_a_restore_there_slow_turns_are_read_over_several_calls,
    kbp_11_after_a_restore_there_a_lost_talk_is_erased_or_shut,
    kbp_11_after_a_restore_there_a_talk_erased_and_deleted_is_erased,
    kbp_11_an_excerpt_named_as_erased_is_held_back_until_it_is_compared,
    kbp_21_an_excerpt_of_a_turn_taken_unread_is_compared,
    kbp_10_a_stuck_wmh_does_not_keep_acz_from_being_read,
    kbp_20_one_unanswered_turn_stops_nothing,
    kbp_20_without_acz_the_last_known_values_are_used,
    a_turn_that_never_existed_is_asked_for_once,
    after_a_restore_there_only_stricter_values_are_taken,
    kbp_34_after_a_restore_here_the_turns_are_read_again,
    a_late_reader_does_not_undo_a_denial,
    a_first_use_is_asked_again_when_another_reader_has_passed_the_change,
    a_long_talk_is_read_in_a_few_calls,
    kbp_10_a_talk_closed_and_erased_before_reading_stays_closed,
    kbp_10_an_erased_talk_never_loosens_a_turn,
}

fn main() -> ExitCode {
    let program = std::env::current_exe().unwrap();
    let folder = program.parent().unwrap();
    match program.file_stem().unwrap().to_str().unwrap() {
        "acz" => return stand_in(folder),
        "wmh" => return actors(),
        _ => {}
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|own| own == "--list") {
        TESTS.iter().for_each(|own| println!("{}: test", own.0));
        return ExitCode::SUCCESS;
    }
    let named = args.iter().find(|own| !own.starts_with('-'));
    let some = TESTS.iter().filter(|own| match named {
        Some(name) if args.iter().any(|own| own == "--exact") => own.0 == name,
        Some(name) => own.0.contains(&**name),
        None => true,
    });
    let some: Vec<&Test> = some.collect();
    std::thread::scope(|scope| some.iter().for_each(|own| drop(scope.spawn(own.1))));
    println!(
        "test result: ok. {} passed; 0 failed; 0 ignored;",
        some.len()
    );
    ExitCode::SUCCESS
}

// ---- 代役 ----

fn stand_in(folder: &Path) -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let world: Value =
        serde_json::from_str(&fs::read_to_string(folder.join("world.json")).unwrap()).unwrap();
    // エージェントから渡されたものは、外してある
    let given = std::env::vars().filter(|own| own.0.starts_with("KBP_") || own.0 == "ACZ_TOKEN");
    assert_eq!(given.count(), 0);
    let reply = answer(&world, &args);
    let mut asked = fs::File::options();
    let asked = asked.create(true).append(true).open(folder.join("asked"));
    let line = json!(args).to_string() + "\n";
    asked.unwrap().write_all(line.as_bytes()).unwrap();
    pause(folder, &args[0]);
    match world["modes"][&args[0]]
        .as_str()
        .or(world["modes"]["all"].as_str())
    {
        Some("crash") => return ExitCode::from(3),
        Some("old") => println!("{}", reply.to_string().replacen("\"0.9\"", "\"0.8\"", 1)),
        Some(_) => std::thread::sleep(Duration::from_secs(5)),
        None => println!("{reply}"),
    }
    ExitCode::from(u8::from(reply["ok"] != true))
}

/// `pause` に書かれた操作の答えを決めた後に、`go` が置かれるまで待つ
fn pause(folder: &Path, operation: &str) {
    if fs::read_to_string(folder.join("pause")).is_ok_and(|own| own == operation) {
        fs::rename(folder.join("pause"), folder.join("paused")).unwrap();
        until(|| folder.join("go").exists());
    }
}

fn until(done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < end, "待っても進まない");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn told(data: Value, limited: usize, next: Option<String>) -> Value {
    json!({"contract": "0.9", "ok": true, "data": data,
           "more": {"limited": limited, "withheld": 0, "next": next}})
}

fn refused(code: &str) -> Value {
    json!({"contract": "0.9", "ok": false, "error": {"code": code}})
}

/// `wmh` の代役。尋ねられた担当は、最後に渡される
fn actors() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if std::env::current_exe()
        .unwrap()
        .with_file_name("stuck")
        .exists()
    {
        std::thread::sleep(Duration::from_secs(5));
    }
    let own = args.iter().rfind(|own| own.starts_with("wmh:actor/"));
    let kind = match own.map(|own| &**own) {
        Some(ADMIN) => "person",
        Some(AUTOMATION) => "automation",
        _ => "agent",
    };
    let own = json!({"ref": own, "status": "ok", "actor_kind": kind, "state": "active"});
    println!("{}", told(json!({"items": [own]}), 0, None));
    ExitCode::SUCCESS
}

/// 会話とTurnの範囲
fn spot(own: &str) -> (&str, usize, usize) {
    let (talk, turns) = own.split_once("#turn=").expect("Turnのない参照で尋ねた");
    let (from, to) = turns.split_once('-').unwrap_or((turns, turns));
    (talk, from.parse().unwrap(), to.parse().unwrap())
}

fn answer(world: &Value, args: &[String]) -> Value {
    // 本物の `acz` は、読む操作で担当を受けない
    let known = ["--for", "--space", "--json", "--after", "--limit", "--type"];
    let mut flags = args.iter().filter(|own| own.starts_with("--"));
    assert!(flags.all(|own| known.contains(&&**own)), "{args:?}");
    let option = |name: &str| {
        let at = args.iter().position(|own| own == name)?;
        Some(args[at + 1].as_str())
    };
    assert_eq!(option("--for"), Some("index"));
    let turns = |talk: &str| world["talks"][talk].as_array();
    match &*args[0] {
        "changes" => {
            let log = world["log"].as_array().unwrap();
            let generation = world["generation"].as_str().unwrap();
            let place = |seq: usize| format!("{generation}:{seq}");
            let Some(after) = option("--after") else {
                return told(json!({"position": place(log.len()), "items": []}), 0, None);
            };
            let (theirs, seq) = after.split_once(':').unwrap();
            let seq: usize = seq.parse().unwrap();
            if theirs != generation || seq > log.len() {
                return refused("resync");
            }
            let limit: usize = option("--limit").unwrap().parse().unwrap();
            let end = log.len().min(seq + limit);
            let kinds = option("--type").map(|own| own.split(',').collect::<Vec<_>>());
            let asked = |own: &&Value| {
                kinds
                    .iter()
                    .all(|all| all.iter().any(|kind| own[1] == *kind))
            };
            let items = log[seq..end].iter().filter(asked);
            let items = items.map(
                |own| json!({"ref": own[0], "type": own[1], "first_turn": own[2], "source": null, "at": own[3]}),
            );
            let items: Vec<Value> = items.collect();
            let next = (end < log.len()).then(|| place(end));
            let data = json!({"position": place(end), "items": items});
            told(data, log.len() - end, next)
        }
        "resolve" => {
            let refs = args.iter().filter(|own| own.starts_with("acz:"));
            let items: Vec<Value> = refs.map(|own| item(own, turns(spot(own).0))).collect();
            assert!((1..=50).contains(&items.len()));
            let mut reply = told(json!({"items": items}), 0, None);
            if world["stale"] == true {
                reply["warnings"] = json!([{"code":"stale_source","message":"知識の確認中"}]);
            }
            reply
        }
        _ => {
            assert_eq!(args[..2], ["thread", "read"]);
            let to = args.iter().find(|own| own.starts_with("acz:")).unwrap();
            let (talk, from, last) = spot(to);
            let slow = turns(talk).unwrap()[from - 1]["slow"].as_u64();
            std::thread::sleep(Duration::from_millis(slow.unwrap_or(0)));
            let from = option("--after").map_or(from, |own| own.parse().unwrap());
            // 一度に、2 Turnまで返す
            let end = last.min(from + 1);
            let all = (from..=end).map(|no| {
                let own = &turns(talk).unwrap()[no - 1];
                let said = own["said"].as_array().unwrap().iter();
                let said = said.map(|own| {
                    let masked = usize::from(own.as_str().unwrap().contains("[伏せた値]"));
                    json!({"no": 1, "text": own, "masked": masked})
                });
                json!({"no": no, "status": "ok", "ai": own["ai"], "utterances": said.collect::<Vec<_>>()})
            });
            let data = json!({"title": TITLE, "turns": all.collect::<Vec<_>>()});
            let next = (end < last).then(|| (end + 1).to_string());
            told(data, last - end, next)
        }
    }
}

fn item(name: &str, turns: Option<&Vec<Value>>) -> Value {
    let bare = |status: &str| json!({"ref": name, "status": status});
    let (_, from, to) = spot(name);
    assert_eq!(from, to, "範囲のまま尋ねた");
    let Some(own) = turns.and_then(|own| own.get(from - 1)) else {
        return bare("not_found");
    };
    if let Some(status) = own["status"].as_str() {
        let mut item = bare(status);
        for (key, value) in own["left"].as_object().into_iter().flatten() {
            item[key] = value.clone();
        }
        return item;
    }
    if own["ai"] == json!({"all": "deny", "except": {}}) {
        return bare("withheld");
    }
    let undone = own["undone"] == true;
    json!({
        "ref": name, "status": if undone { "undone" } else { "ok" }, "title": TITLE, "summary": null,
        "state": own["state"], "version": null, "current_version": null, "ai": own["ai"], "external": "none",
        "turns": [{"no": from, "state": own["state"], "undone": undone, "ai": own["ai"]}],
    })
}

// ---- 場所 ----

/// 代役の世界。書き換えて、変化を足す
struct Acz {
    folder: PathBuf,
}

fn denied(names: &[&str]) -> Value {
    let except: BTreeMap<_, _> = names.iter().map(|own| (*own, "deny")).collect();
    json!({"all": "allow", "except": except})
}

fn turn(said: &[&str]) -> Value {
    json!({"state": "completed", "ai": denied(&[]), "said": said})
}

impl Acz {
    fn write(&self, change: impl FnOnce(&mut Value)) {
        let path = self.folder.join("world.json");
        let mut own = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        change(&mut own);
        fs::write(path, own.to_string()).unwrap();
    }

    fn log(&self, talk: &str, kind: &str, first: impl Into<Option<usize>>) {
        let row = json!([talk, kind, first.into(), world::clock()]);
        self.write(|own| own["log"].as_array_mut().unwrap().push(row));
    }

    /// Turnの項目だけを変える。変化には出ない
    fn put(&self, no: usize, name: &str, value: Value) {
        self.write(|own| own["talks"][TALK][no - 1][name] = value);
    }

    /// 値を決めたTurnから後を、送れないものにして知らせる
    fn deny(&self, first: usize, names: &[&str]) {
        self.write(|own| {
            let all = own["talks"][TALK].as_array_mut().unwrap();
            let all = all.iter_mut().skip(first - 1);
            all.for_each(|own| own["ai"] = denied(names));
        });
        self.log(TALK, "visibility", first);
    }

    fn mode(&self, operation: &str, mode: Option<&str>) {
        self.write(|own| own["modes"][operation] = mode.into());
    }

    /// 前に見てから、`acz` が呼ばれた操作と、参照の数
    fn asked(&self) -> Vec<String> {
        let path = self.folder.join("asked");
        let text = fs::read_to_string(&path).unwrap_or_default();
        let _ = fs::remove_file(path);
        let all = text.lines().map(|own| {
            let own: Vec<String> = serde_json::from_str(own).unwrap();
            match &*own[0] {
                "resolve" => {
                    let refs = own.iter().filter(|own| own.starts_with("acz:"));
                    format!("resolve {}", refs.count())
                }
                name => name.to_owned(),
            }
        });
        all.collect()
    }
}

fn program(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

/// 領域と、20 Turnの会話のある代役
fn place() -> (Place, Acz) {
    let place = Place::new();
    world::connected(&place);
    world::answered(&place);
    world::joined(&place, OTHER);
    let folder = place.dir.join("bin");
    fs::create_dir_all(&folder).unwrap();
    let from = std::env::current_exe().unwrap();
    for name in ["acz", "wmh"] {
        let to = program(&folder, name);
        if fs::hard_link(&from, &to).is_err() {
            fs::copy(&from, &to).unwrap();
        }
    }
    settings(&place, &folder, Some("acz"));
    let talk: Vec<Value> = (1..=20)
        .map(|no| turn(&[&format!("{no}番目の問い。"), &format!("{no}番目の答え。")]))
        .collect();
    let own = json!({"generation": FIRST, "log": [], "talks": {TALK: talk, FAR: [turn(&["遠い話。"])]},
                     "modes": {}});
    fs::write(folder.join("world.json"), own.to_string()).unwrap();
    (place, Acz { folder })
}

fn settings(place: &Place, folder: &Path, acz: Option<&str>) {
    let config = place.root_of("APPDATA");
    fs::create_dir_all(&config).unwrap();
    let mut text = format!(
        "wmh = {}\npeer_wait_seconds = 20\nlock_wait_seconds = 60\n",
        json!(program(folder, "wmh"))
    );
    if let Some(name) = acz {
        text += &format!("acz = {}\n", json!(program(folder, name)));
    }
    fs::write(config.join("kbp.toml"), text).unwrap();
}

/// 同じ代役につないだ、領域の写し
fn copied(from: &Place, acz: &Acz) -> Place {
    let place = Place::new();
    copy_folder(
        &from.root_of("LOCALAPPDATA"),
        &place.root_of("LOCALAPPDATA"),
    );
    fs::create_dir_all(place.dir.join("bin")).unwrap();
    settings(&place, &acz.folder, Some("acz"));
    place
}

fn at(no: usize) -> String {
    format!("{TALK}#turn={no}")
}

fn agent<'a>(place: &'a Place, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", reader)])
}

/// `no` 番目のTurnの中の、claude の担当
fn during(place: &Place, no: usize) -> Caller<'_> {
    agent(place, "ai:claude").set("KBP_SOURCE", &at(no))
}

fn first(done: &Value) -> String {
    done["data"]["items"][0]["ref"].as_str().unwrap().into()
}

fn capture(own: &Caller, body: &str, more: &[&str]) -> String {
    first(&own.ok("capture", &[&["--body", body][..], more].concat(), None))
}

fn proof(to: &str, excerpt: Option<&str>) -> Value {
    json!([{"ref": to, "role": "裏付け", "depth": "原文と照合", "excerpt": excerpt}])
}

/// 人が採用した知識
fn known(place: &Place, mark: &str, more: Value) -> String {
    let args = [&["--accept"][..], &PERSON].concat();
    let input = plan("new", mark, more).to_string();
    let made = place.with(&[]).ok("proposal add", &args, Some(&input));
    made["data"]["items"][1]["ref"].as_str().unwrap().into()
}

/// 人が、変更案を採用する。変わった知識を返す
fn adopt(place: &Place, own: &str) -> String {
    let made = place.with(&[]).ok(
        "proposal accept",
        &[&[own, "--expect", "1"][..], &PERSON].concat(),
        None,
    );
    made["data"]["items"][1]["ref"].as_str().unwrap().into()
}

fn statuses(own: &Caller, all: &[&str]) -> Vec<String> {
    let got = own.ok("resolve", all, None);
    let all = got["data"]["items"].as_array().unwrap().iter();
    all.map(|own| own["status"].as_str().unwrap().into())
        .collect()
}

fn marks(own: &Caller, name: &str) -> Value {
    own.ok("show", &[name], None)["data"]["items"][0]["detail"]["marks"].clone()
}

fn codes(own: &Value) -> Vec<&str> {
    let all = own["warnings"].as_array().unwrap().iter();
    let all = all.map(|own| own["code"].as_str().unwrap());
    // 会話の値のファイルがないので、制限のあるものを返すたびに付く
    all.filter(|own| *own != "cite_source").collect()
}

fn rows(place: &Place, sql: &str) -> Vec<String> {
    let db = Connection::open(place.db()).unwrap();
    let mut found = db.prepare(sql).unwrap();
    let rows = found.query_map([], |row| row.get(0)).unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

fn value(place: &Place, key: &str) -> String {
    rows(place, &format!("SELECT ai FROM scopes WHERE key = '{key}'")).remove(0)
}

// ---- 発端 ----

/// 会話のTurnを厳しくした後の初めの操作から、そのTurnで書いた投入、変更案、そこからできた知識、それを元にした記録が、送れない相手に
/// 出ない。書く操作の返事にも出ない。操作ごとに、別の写しで試す
fn kbp_10_what_was_written_in_a_turn_follows_it() {
    let (first, acz) = place();
    let own = during(&first, 5);
    let e = capture(&own, "隠す投入", &[]);
    let p = propose(&own, "new", "隠す案", json!({}));
    let k = adopt(&first, &propose(&own, "new", "隠す", json!({})));
    let next = during(&first, 2);
    let based = capture(&next, "隠す知識から", &["--basis", &k]);
    let through = known(&first, "隠す投入の先", json!({"basis": [e]}));
    let before = capture(&next, "前のTurnの投入", &[]);
    let all = [&*e, &p, &k, &based, &through, &before];
    let codex = agent(&first, "ai:codex");
    assert_eq!(statuses(&codex, &all), ["ok"; 6]);

    acz.deny(5, &["codex"]);
    let text = json!({"text": "隠すの対象と隠すの語"}).to_string();
    let similar = plan("new", "隠す", json!({})).to_string();
    let tries: [(&str, Vec<&str>, Option<&str>); 8] = [
        ("show", all.to_vec(), None),
        ("links", vec![&e], None),
        ("search", vec!["隠すの本文", "--all"], None),
        ("match", vec![], Some(&text)),
        ("open", vec![&k, "--level", "2"], None),
        ("proposal list", vec![], None),
        ("entry list", vec![], None),
        ("proposal add", vec![], Some(&similar)),
    ];
    let id = &k[14..40];
    std::thread::scope(|scope| {
        for (operation, args, input) in &tries {
            let place = copied(&first, &acz);
            scope.spawn(move || {
                let got = agent(&place, "ai:codex").call(operation, args, *input);
                let got = got.to_string();
                for word in ["隠す投入", "隠す案", "隠すの要点", "隠す知識から"] {
                    let ours = *operation == "proposal add" && word == "隠すの要点";
                    assert!(ours || !got.contains(word), "{operation}: {got}");
                }
                assert!(*operation != "proposal add" || !got.contains(id), "{got}");
            });
        }
    });
    let gone = ["withheld"; 5];
    assert_eq!(statuses(&codex, &all), [&gone[..], &["ok"]].concat());
    assert_eq!(statuses(&agent(&first, "ai:claude"), &all), ["ok"; 6]);
    // 値のほかの印は付かず、`links` でも、元としては返さない
    assert_eq!(marks(&agent(&first, "ai:claude"), &k), json!(["scope"]));
    let got = agent(&first, "ai:claude").ok("links", &[&at(5)], None);
    let roles = got["data"]["results"][0]["items"]
        .as_array()
        .unwrap()
        .iter();
    let roles: BTreeSet<_> = roles.map(|own| own["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["source"].into());
    assert!(
        !rows(&first, "SELECT body FROM texts")
            .concat()
            .contains(TITLE)
    );
}

/// 発端を結んだ文章と、結んでいない文章。値を持つものごとに見る
fn tied(place: &Place, turn: &str) -> [Vec<String>; 2] {
    ["", "NOT"].map(|sign| {
        let sql = format!(
            "SELECT DISTINCT body FROM texts JOIN scopes ON key = obj OR text = texts.id
             WHERE {sign} EXISTS (SELECT 1 FROM basis WHERE item = key AND source = '{turn}')"
        );
        rows(place, &sql)
    })
}

/// 書いた文章のどれにも、発端が結ばれているか
fn all_tied(place: &Place, words: &str) {
    let [yes, no] = tied(place, &at(7));
    for word in words.split_whitespace() {
        assert!(yes.iter().any(|own| own == word), "{word} {yes:?}");
    }
    let loose: Vec<_> = no.iter().filter(|own| own.contains("書いた")).collect();
    assert_eq!(loose, [""; 0]);
}

/// エージェントが文章を書く、どの操作でも、書いたものに発端が結ばれる
fn kbp_10_what_an_agent_writes_is_tied_to_its_turn() {
    let (place, _) = place();
    let base = known(&place, "土台", json!({}));
    let e = capture(&agent(&place, "ai:claude"), "不要にする投入", &[]);
    let own = during(&place, 7);
    capture(&own, "書いた投入", &[]);
    let talk = own.clone().set("KBP_ACTOR", TALK);
    capture(&talk, "書いた投入（担当のない会話）", &[]);
    own.ok("entry drop", &[&e, "--reason", "書いた不要の訳"], None);
    own.ok("mark add", &[&base, "--reason", "書いた印の訳"], None);
    own.ok("mark clear", &[&base, "--reason", "書いた印を消す訳"], None);
    let args = [&*e, "--ai", "allow,agy=deny", "--reason", "書いた狭める訳"];
    own.ok("visibility", &args, None);
    let tool = |title: &str| {
        json!({"class": "tool", "title": title, "summary": "書いた用途", "place": "書いた場所"})
            .to_string()
    };
    let source = first(&own.ok("source add", &[], Some(&tool("書いた題"))));
    own.ok("source version", &[&source], Some(&tool("書いた次の題")));
    all_tied(
        &place,
        "書いた投入 書いた投入（担当のない会話） 書いた不要の訳 書いた印の訳 書いた印を消す訳 書いた狭める訳 書いた題 \
         書いた用途 書いた次の題",
    );
}

/// 変更案と採否で書くものも同じ。原本から写した抜粋には結ばれない
fn kbp_10_what_an_agent_writes_in_proposals_is_tied_to_its_turn() {
    let (place, acz) = place();
    acz.put(6, "said", json!(["鍵は token=[伏せた値] です。"]));
    let more = json!({"evidence": proof(&at(1), Some("1番目の問い。"))});
    let base = known(&place, "土台", more);
    let own = during(&place, 7);
    let judge = own.clone().set("KBP_ACTOR", OTHER);
    let ids = rows(&place, "SELECT id FROM evidence");
    let cited = json!([{"ref": at(2), "role": "裏付け", "depth": "原文と照合",
                        "excerpt": "2番目の問い。", "note": "書いた補足"},
                       {"ref": at(6), "role": "case", "depth": "unchecked", "excerpt": "書いた抜粋"}]);
    let more = json!({"target": base, "evidence": cited,
                      "cancel_evidence": [{"id": ids[0], "reason": "書いた取り消す訳"}]});
    let link = add(&own, &[], &plan("link", "", more));
    let args = [&*link, "--expect", "1", "--note", "書いた一言"];
    judge.ok("proposal accept", &args, None);
    let made = propose(&own, "new", "書いた案", json!({}));
    let args = [&*made, "--expect", "1", "--reason", "書いた差し戻す訳"];
    judge.ok("proposal return", &args, None);
    let revised = plan("new", "書いた直し", json!({})).to_string();
    let made = first(&own.ok("proposal revise", &[&made], Some(&revised)));
    let args = [&*made, "--reason", "書いた取り下げる訳"];
    own.ok("proposal withdraw", &args, None);
    let made = propose(&own, "new", "書いた案", json!({}));
    let args = [&*made, "--expect", "1", "--reason", "書いた却下の訳"];
    judge.ok("proposal reject", &args, None);
    let examples = ["--show", "書いた例", "--show", "土台の対象を直す"];
    own.ok("example add", &[&[&*base][..], &examples].concat(), None);
    all_tied(
        &place,
        "書いた補足 書いた抜粋 書いた取り消す訳 書いた一言 書いた差し戻す訳 書いた却下の訳 書いた案の題 書いた直しの本文 \
         書いた取り下げる訳 書いた例",
    );
    let copied = tied(&place, &at(7)).map(|own| own.contains(&"2番目の問い。".to_owned()));
    assert_eq!(copied, [false, true]);
}

/// 人が書いたものと、本人の判断を代わりに残したものは、発端のTurnが変わっても、そのまま
fn kbp_10_people_and_what_is_recorded_for_them_are_not_tied() {
    let (place, acz) = place();
    let [own, person] = [during(&place, 3), place.with(&[("KBP_SOURCE", &at(3))])];
    let e = [&["--body", "人の投入"][..], &PERSON].concat();
    let e = first(&person.ok("capture", &e, None));
    let p = propose(&agent(&place, "ai:claude"), "new", "採る", json!({}));
    let judge = own.clone().set("KBP_ACTOR", OTHER);
    let args = [
        &p,
        "--expect",
        "1",
        "--decided-by",
        ADMIN,
        "--note",
        "本人の一言",
    ];
    let done = judge.ok("proposal accept", &args, None);
    let k = done["data"]["items"][1]["ref"].as_str().unwrap();
    assert_eq!(
        rows(&place, "SELECT item FROM basis WHERE source GLOB 'acz:*'"),
        [""; 0]
    );
    assert_eq!(
        rows(&place, "SELECT key FROM scopes WHERE key GLOB 'acz:*'"),
        [""; 0]
    );
    // 一緒に、エージェントの書いた投入で、このTurnも覚える
    let ours = capture(&own, "エージェントの投入", &[]);
    acz.deny(1, &["codex"]);
    let codex = agent(&place, "ai:codex");
    assert_eq!(
        statuses(&codex, &[&ours, &e, &p, k]),
        ["withheld", "ok", "ok", "ok"]
    );
    let shown = codex.ok("proposal show", &[&p], None).to_string();
    assert!(shown.contains("本人の一言"), "{shown}");
}

/// Turnが戻っても緩まない。人が緩めた後は、もう一度厳しくなったときだけ、その分だけ厳しくする。`external` は変えない
fn kbp_10_a_turn_only_tightens_what_was_written_in_it() {
    let (place, acz) = place();
    let own = during(&place, 4);
    let e = capture(&own, "投入", &["--external", "public"]);
    let reader = agent(&place, "ai:claude");
    // 読んだ後に、送れない相手
    let all = |names: &[&str]| {
        reader.ok("resolve", &[&e], None);
        assert_eq!(value(&place, &e), denied(names).to_string());
    };
    all(&[]);
    acz.deny(4, &["codex", "agy"]);
    all(&["agy", "codex"]);
    acz.deny(4, &[]);
    all(&["agy", "codex"]);
    let args = [
        &[&*e, "--ai", "allow,agy=deny", "--reason", "確かめた"][..],
        &PERSON,
    ]
    .concat();
    place.with(&[]).ok("visibility", &args, None);
    all(&["agy"]);
    acz.log(TALK, "visibility", 4);
    all(&["agy"]);
    // 緩めた codex は、claude だけが新しく不可になっても、変わらない
    acz.deny(4, &["claude"]);
    all(&["agy", "claude"]);
    acz.deny(4, &["claude", "codex"]);
    all(&["agy", "claude", "codex"]);
    let external = format!("SELECT external FROM scopes WHERE key = '{e}'");
    assert_eq!(rows(&place, &external), ["public"]);
}

/// 一つのTurnだけを、`codex` に送れないものにして知らせる
fn deny_one(acz: &Acz, no: usize) {
    acz.put(no, "ai", denied(&["codex"]));
    acz.log(TALK, "visibility", no);
}

/// 3番目のTurnの中で登録した資料と、`by` が改訂した版
fn revised(place: &Place, by: &Caller, more: &[&str]) -> [String; 2] {
    let tool = json!({"class": "tool", "title": "道具", "summary": "用途", "place": "場所"});
    let tool = Some(tool.to_string());
    let old = first(&during(place, 3).ok("source add", &[], tool.as_deref()));
    let args = [&[&*old][..], more].concat();
    let new = first(&by.ok("source version", &args, tool.as_deref()));
    [old, new]
}

/// 資料を改訂しても、前の版を書いたTurnが後から厳しくなれば、だれが改訂した版にも、その先の知識にも伝わる。つながりは `links` に
/// 出さず、元が変わった印も付けない
fn kbp_10_a_revised_source_follows_the_turn_of_the_version_before() {
    let (place, acz) = place();
    let [person, plain] = [place.with(&[]), agent(&place, "ai:claude")];
    let (inside, mut all, mut ks) = (during(&place, 5), Vec::new(), Vec::new());
    for (by, more) in [(&person, &PERSON[..]), (&inside, &[]), (&plain, &[])] {
        let [old, new] = revised(&place, by, more);
        let links = plain.ok("links", &[&old], None);
        assert_eq!(links["data"]["results"][0]["items"], json!([]));
        let k = known(&place, &format!("元{}", ks.len()), json!({"basis": [new]}));
        let far = known(&place, &format!("先{}", ks.len()), json!({"basis": [k]}));
        all.extend([old, new, k.clone(), far]);
        ks.push(k);
    }
    let all: Vec<&str> = all.iter().map(|own| &**own).collect();
    let codex = agent(&place, "ai:codex");
    assert_eq!(statuses(&codex, &all), ["ok"; 12]);
    deny_one(&acz, 3);
    assert_eq!(statuses(&codex, &all), ["withheld"; 12]);
    for k in &ks {
        assert_eq!(marks(&plain, k), json!(["scope"]));
    }
}

/// 前の版だけを指して伏せても、新しい版に伝わる。人が新しい版を緩めた後は、前の版をもう一度伏せても変わらず、Turnが新しく不可になれば、
/// また厳しくなる。資料でも変更案でも同じ
fn kbp_10_an_earlier_version_reaches_the_next_as_in_proposals() {
    let (place, acz) = place();
    let own = agent(&place, "ai:claude");
    let p = propose(&during(&place, 3), "new", "初め", json!({}));
    let next = plan("new", "次", json!({})).to_string();
    let next = first(&own.ok("proposal revise", &[&p], Some(&next)));
    let all = [revised(&place, &own, &[]), [p, next]];
    let person = place.with(&[]);
    let (hide, loosen) = (["--ai", "allow,codex=deny"], ["--ai", "allow"]);
    let codex = agent(&place, "ai:codex");
    let sent = |expected: [&str; 2]| {
        for own in &all {
            assert_eq!(statuses(&codex, &[&own[0], &own[1]]), expected);
        }
    };
    let set = |at: usize, ai: [&str; 2]| {
        for own in &all {
            let args = [&[&*own[at]][..], &ai, &PERSON].concat();
            person.ok("visibility", &args, None);
        }
    };
    set(0, hide);
    sent(["withheld", "withheld"]);
    set(1, loosen);
    set(0, hide);
    sent(["withheld", "ok"]);
    deny_one(&acz, 3);
    sent(["withheld", "withheld"]);
}

/// `--source` を渡しても、今書いているTurn（`KBP_SOURCE`）と、渡したTurnの両方を結ぶ。返す発端は、渡されたもの
fn kbp_10_a_given_source_does_not_untie_the_turn_it_is_written_in() {
    let (place, acz) = place();
    // 渡した発端によらず、今書いているTurnは尋ねない
    for body in ["一つ目", "二つ目"] {
        capture(&during(&place, 9), body, &["--source", "x:なし"]);
    }
    assert_eq!(acz.asked(), [""; 0]);
    let file = place.dir.join("turn.txt");
    fs::write(&file, at(5) + "\n").unwrap();
    let plain = agent(&place, "ai:claude");
    let by_file = plain
        .clone()
        .set("KBP_SOURCE", &format!("@{}", file.display()));
    let (one, coded) = (at(1), format!("{TALK}#turn=%35"));
    let mut all = Vec::new();
    for own in [during(&place, 5), by_file] {
        for given in [&*one, TALK, "x:なし", &coded, ""] {
            let args = ["--source", given];
            let e = capture(&own, "投入", if given.is_empty() { &[] } else { &args });
            let shown = own.ok("show", &[&e], None);
            let expected = if given.is_empty() { &at(5) } else { given };
            assert_eq!(shown["data"]["items"][0]["detail"]["source"], expected);
            all.push(e);
        }
    }
    // 番号を符号で書いたTurnだけを渡しても、同じTurn
    all.push(capture(&plain, "投入", &["--source", &coded]));
    let all: Vec<&str> = all.iter().map(|own| &**own).collect();
    let codex = agent(&place, "ai:codex");
    deny_one(&acz, 1);
    let mut expected = ["ok"; 11];
    (expected[0], expected[5]) = ("withheld", "withheld");
    assert_eq!(statuses(&codex, &all), expected);
    deny_one(&acz, 5);
    assert_eq!(statuses(&codex, &all), ["withheld"; 11]);
}

/// `KBP_SOURCE` を読めないか、形が違えば、`--source` があっても、エージェントは書けない。結ばない人と代理の記録は、止めず、結ばない
fn kbp_10_a_broken_turn_stops_only_what_would_be_tied() {
    let (place, _) = place();
    let file = place.dir.join("turn.txt");
    fs::write(&file, "\n目印").unwrap();
    let bad = format!("@{}", file.display());
    let args = ["--body", "投入", "--source", "new:発端"];
    let many = format!("{TALK}#turn=1-201");
    for (source, code) in [
        ("@ない.txt", "unavailable"),
        (&bad, "invalid_input"),
        (&many, "invalid_input"),
    ] {
        let own = agent(&place, "ai:claude").set("KBP_SOURCE", source);
        own.refused("capture", &args, None, code);
    }
    for source in [&*at(3), "@ない.txt", &bad] {
        let person = place.with(&[("KBP_SOURCE", source)]);
        person.ok("capture", &[&args[..], &PERSON].concat(), None);
        let p = propose(&agent(&place, "ai:claude"), "new", "採る", json!({}));
        let judge = agent(&place, "ai:claude")
            .set("KBP_ACTOR", OTHER)
            .set("KBP_SOURCE", source);
        let args = [
            &*p,
            "--expect",
            "1",
            "--reason",
            "本人の訳",
            "--decided-by",
            ADMIN,
            "--source",
            &at(4),
        ];
        judge.ok("proposal return", &args, None);
    }
    let tied = "SELECT item FROM basis WHERE source GLOB 'acz:*'";
    assert_eq!(rows(&place, tied), [""; 0]);
}

/// 変更案を直すときに渡し直した補足、抜粋、根拠を取り消す理由にも、前の版を書いたTurnの、後の不可が伝わる。だれが直しても同じ。原本から
/// 写した抜粋には、伝わらない
fn kbp_10_what_is_given_again_in_a_revised_proposal_follows_the_version_before() {
    let (place, acz) = place();
    acz.put(6, "said", json!(["鍵は token=[伏せた値] です。"]));
    let (person, inside) = (place.with(&[]), during(&place, 5));
    let codex = agent(&place, "ai:codex");
    let given = ["書いた補足", "書いた抜粋", "書いた取り消す訳"];
    let mut all = Vec::new();
    for (by, more) in [(&person, &PERSON[..]), (&inside, &[])] {
        let old = json!({"evidence": proof(&at(1), Some("1番目の問い。"))});
        let k = known(&place, &format!("土台{}", all.len()), old);
        let id = rows(&place, "SELECT max(id) FROM evidence").remove(0);
        let evidence = json!([
            {"ref": at(2), "role": "case", "depth": "unchecked", "excerpt": "2番目の問い。", "note": given[0]},
            {"ref": at(6), "role": "case", "depth": "unchecked", "excerpt": given[1]}]);
        let cancel = json!([{"id": id, "reason": given[2]}]);
        let input = json!({"target": k, "evidence": evidence, "cancel_evidence": cancel});
        let input = plan("link", "", input).to_string();
        let p = first(&during(&place, 3).ok("proposal add", &[], Some(&input)));
        let args = [&[&*p][..], more].concat();
        let next = first(&by.ok("proposal revise", &args, Some(&input)));
        let args = [&[&*next, "--expect", "2"][..], &PERSON].concat();
        person.ok("proposal accept", &args, None);
        all.push(k);
    }
    let seen = || {
        let all = all.iter().map(|k: &String| {
            let got = codex.ok("open", &[k, "--level", "4"], None).to_string();
            [given[0], given[1], "2番目の問い。"].map(|own| got.contains(own))
        });
        all.collect::<Vec<_>>()
    };
    // 一部が伏せられていて照らせない抜粋は、値によらず、AIには返さない
    assert_eq!(seen(), [[true, false, true]; 2]);
    deny_one(&acz, 3);
    assert_eq!(seen(), [[false, false, true]; 2]);
    // 直す前と後の版の、どの文章も
    let sql = "SELECT body FROM texts JOIN scopes ON text = texts.id
               WHERE body GLOB '書いた*' AND ai NOT GLOB '*codex*'";
    assert_eq!(rows(&place, sql), [""; 0]);
}

/// 直す前に、もう分かっていた前の版の不可は、渡し直した補足と抜粋にも付く。採用した知識の根拠にも出ない
fn kbp_10_what_was_denied_before_a_revision_stays_on_what_is_given_again() {
    let (place, acz) = place();
    acz.put(6, "said", json!(["鍵は token=[伏せた値] です。"]));
    let person = place.with(&[]);
    let codex = agent(&place, "ai:codex");
    let k = known(&place, "土台", json!({}));
    let evidence = json!([{"ref": at(6), "role": "case", "depth": "unchecked",
                           "excerpt": "書いた抜粋", "note": "書いた補足"}]);
    let input = plan("link", "", json!({"target": k, "evidence": evidence})).to_string();
    let p = first(&during(&place, 3).ok("proposal add", &[], Some(&input)));
    deny_one(&acz, 3);
    assert_eq!(statuses(&codex, &[&p]), ["withheld"]);
    let args = [&[&*p][..], &PERSON].concat();
    let made = person.ok("proposal revise", &args, Some(&input));
    let (next, rev) = (first(&made), made["data"]["items"][0]["rev"].to_string());
    let args = [&[&*next, "--expect", &rev][..], &PERSON].concat();
    person.ok("proposal accept", &args, None);
    assert_eq!(statuses(&codex, &[&next, &k]), ["withheld", "ok"]);
    let got = codex.ok("open", &[&k, "--level", "4"], None).to_string();
    assert!(!got.contains("書いた"), "{got}");
    let sql = "SELECT body FROM texts JOIN scopes ON text = texts.id
               WHERE body GLOB '書いた*' AND ai NOT GLOB '*codex*'";
    assert_eq!(rows(&place, sql), [""; 0]);
    // 人には見える
    let args = [&[&*k, "--level", "4"][..], &PERSON].concat();
    let got = person.ok("open", &args, None).to_string();
    assert!(
        got.contains("書いた補足") && got.contains("書いた抜粋"),
        "{got}"
    );
}

/// 書く操作では、発端のためにACZを呼ばず、知らせもしない。同じTurnで続けて書いても、同じ。読む操作と、次のTurnで、初めて尋ねる
fn writing_does_not_wait_for_its_own_turn() {
    let (place, acz) = place();
    acz.mode("all", Some("crash"));
    let own = during(&place, 6);
    for body in ["一つ目", "二つ目"] {
        let got = own.ok("capture", &["--body", body], None);
        assert_eq!(codes(&got), [""; 0], "{got}");
    }
    propose(&own, "new", "案", json!({}));
    assert_eq!(acz.asked(), [""; 0]);
    // 本当に届かないときは、まだ確かめていないことを、日時なしで知らせる
    let got = own.ok("entry list", &[], None);
    let message = got["warnings"][0]["message"].as_str().unwrap();
    assert_eq!(codes(&got), ["stale_source"]);
    assert!(
        message.contains(UNKNOWN) && !message.contains("Z に確かめた"),
        "{message}"
    );
    let got = during(&place, 7).ok("capture", &["--body", "次のTurn"], None);
    assert_eq!(codes(&got), ["stale_source"]);
    // 書いたものを送れない相手には、まだ確かめていないものがあることも知らせない（KBP-11）
    for e in rows(&place, "SELECT key FROM scopes WHERE side = 'own'") {
        world::deny_codex(&place, ADMIN, &e);
    }
    let got = agent(&place, "ai:codex").ok("entry list", &[], None);
    assert_eq!(codes(&got), [""; 0], "{got}");

    acz.mode("all", None);
    acz.asked();
    // 6番目だけを尋ねる。今書いている7番目は、尋ねず、知らせない
    let got = during(&place, 7).ok("capture", &["--body", "続き"], None);
    assert_eq!(codes(&got), [""; 0], "{got}");
    // 初めて読むので、消したことと公開範囲の変化を、初めからも読む
    let first = ["changes", "changes", "changes", "resolve 1", "changes"];
    assert_eq!(acz.asked(), first);
    let due = "SELECT key FROM scopes WHERE due = 1 OR restored = 1";
    assert_eq!(rows(&place, due), [at(7)]);
    // 元に挙げれば、書いているTurnでも尋ねる
    capture(&during(&place, 7), "挙げる", &["--basis", &at(7)]);
    assert_eq!(rows(&place, due), [""; 0]);
    acz.asked();
    own.ok("entry list", &[], None);
    assert_eq!(acz.asked(), ["changes"]);
    // 確かめた後のTurnなら、同じTurnで書くときも、変化は読む。似た知識などを返すため
    during(&place, 7).ok("capture", &["--body", "もう一つ"], None);
    assert_eq!(acz.asked(), ["changes"]);
}

/// `acz` の場所が分からない領域と、つないでいない領域では、参照を手で渡していても、何も呼ばず、知らせない
fn without_acz_nothing_is_called_or_told() {
    let (place, acz) = place();
    settings(&place, &acz.folder, None);
    let own = during(&place, 6);
    let e = capture(&own, "投入", &[]);
    let p = propose(&own, "new", "案", json!({}));
    for got in [
        own.ok("show", &[&e, &p], None),
        during(&place, 8).ok("capture", &["--body", "次"], None),
        own.ok("changes", &[], None),
    ] {
        assert_eq!(codes(&got), [""; 0], "{got}");
    }
    for to in [at(6), format!("{TALK}#turn=1-2")] {
        let error = own.refused(
            "capture",
            &["--body", "x", "--basis", &to],
            None,
            "unsupported",
        );
        assert_eq!(error["next"], json!([]), "{error}");
    }
    let bare = Place::new();
    fs::create_dir_all(bare.dir.join("bin")).unwrap();
    settings(&bare, &acz.folder, Some("acz"));
    bare.init();
    let name = format!("name:{}", common::OWNER);
    let args = [
        "--name",
        "書き手",
        "--kind",
        "agent",
        "--as",
        &name,
        "--for",
        "human",
    ];
    bare.with(&[]).ok("actor add", &args, None);
    let own = during(&bare, 3).set("KBP_ACTOR", "name:書き手");
    let e = capture(&own, "投入", &[]);
    assert_eq!(codes(&own.ok("show", &[&e], None)), [""; 0]);
    own.refused(
        "capture",
        &["--body", "x", "--basis", &at(3)],
        None,
        "unsupported",
    );
    assert_eq!(acz.asked(), [""; 0]);

    // 場所が分かるようになれば、前に書いたものにも伝わる
    acz.deny(1, &["codex"]);
    settings(&place, &acz.folder, Some("acz"));
    assert_eq!(statuses(&agent(&place, "ai:codex"), &[&p]), ["withheld"]);
    // 元に使った後で分からなくなれば、最後に確かめた値を使って知らせる
    capture(
        &agent(&place, "ai:claude"),
        "元のある",
        &["--basis", &at(9)],
    );
    settings(&place, &acz.folder, None);
    acz.asked();
    let own = agent(&place, "ai:claude");
    assert_eq!(codes(&own.ok("entry list", &[], None)), ["stale_source"]);
    let got = own.ok("capture", &["--body", "続き", "--basis", &at(9)], None);
    assert!(codes(&got).contains(&"stale_source"), "{got}");
    assert_eq!(acz.asked(), [""; 0]);
}

/// 発端のTurnの不可をもう知っていれば、書いたときから合わせ、会話で読んだものとして知らせる。会話の値のファイルには、書いたものの行だけが増える
fn a_known_denial_of_the_turn_is_applied_at_once() {
    let (place, acz) = place();
    acz.deny(5, &["codex"]);
    let own = during(&place, 5);
    let e = capture(&own, "初め", &[]);
    assert!(!value(&place, &e).contains("codex"));
    own.ok("show", &[&e], None);
    assert!(value(&place, &e).contains("codex"));
    fs::write(
        place.dir.join("ai.jsonl"),
        "{\"ai\":{\"all\":\"allow\",\"except\":{}}}\n",
    )
    .unwrap();
    for own in [own.clone(), own.clone().set("KBP_AI", "@ai.jsonl")] {
        let got = own.ok("capture", &["--body", "続き"], None);
        assert_eq!(got["data"]["items"][0]["ai"], denied(&["codex"]));
        let told = &got["warnings"][0];
        assert_eq!(told["code"], "stricter_applied", "{got}");
        assert!(
            told["message"]
                .as_str()
                .unwrap()
                .contains("会話で読んだもの"),
            "{got}"
        );
        assert_eq!(value(&place, &first(&got)), denied(&["codex"]).to_string());
    }
    let file = fs::read_to_string(place.dir.join("ai.jsonl")).unwrap();
    assert!(!file.contains("acz:"), "{file}");
}

// ---- 元と根拠 ----

/// 値はTurnごとに持ち、範囲の中の最も厳しいものになる。変わった最初のTurnから後だけを、尋ね直す
fn turns_are_used_one_by_one() {
    let (place, acz) = place();
    acz.put(3, "ai", denied(&["codex"]));
    acz.put(4, "ai", json!({"all": "deny", "except": {}}));
    let own = agent(&place, "ai:claude");
    let range = |from: usize, to: usize| format!("{TALK}#turn={from}-{to}");
    let [open, one] = [range(1, 2), range(2, 3)];
    let k = known(
        &place,
        "甲",
        json!({"basis": [open], "evidence": proof(&open, None)}),
    );
    let e = capture(&own, "投入", &["--basis", &one]);
    let closed = capture(&own, "送れない", &["--basis", &range(3, 4)]);
    let codex = agent(&place, "ai:codex");
    assert_eq!(statuses(&codex, &[&k, &e]), ["ok", "withheld"]);
    assert_eq!(statuses(&own, &[&closed]), ["withheld"]);
    let keys = "SELECT key FROM scopes WHERE key GLOB 'acz:*' ORDER BY key";
    assert_eq!(rows(&place, keys), [1, 2, 3, 4].map(at));
    let external = format!("SELECT external FROM scopes WHERE key = '{e}'");
    assert_eq!(rows(&place, &external), ["none"]);
    // 送れない範囲は、根拠では断る
    let input = plan("new", "乙", json!({"evidence": proof(&one, None)})).to_string();
    codex.refused("proposal add", &[], Some(&input), "withheld");

    acz.asked();
    acz.deny(3, &["codex", "agy"]);
    assert_eq!(
        statuses(&agent(&place, "ai:agy"), &[&k, &e]),
        ["ok", "withheld"]
    );
    assert_eq!(acz.asked(), ["changes", "resolve 2", "changes"]);
    // 番号のない変化では、会話の全部。覚えていない会話の変化では、尋ねない
    acz.log(TALK, "new_kind", None);
    acz.log(FAR, "visibility", 1);
    own.ok("entry list", &[], None);
    assert_eq!(acz.asked(), ["changes", "resolve 4", "changes"]);
    acz.log(FAR, "visibility", 1);
    own.ok("entry list", &[], None);
    assert_eq!(acz.asked(), ["changes"]);
}

/// 会話の全体、長すぎる範囲、依頼、送る前のTurn、ないTurnは使えない
fn turns_that_cannot_be_used_are_refused() {
    let (place, acz) = place();
    let own = agent(&place, "ai:claude");
    acz.put(8, "state", json!("waiting"));
    acz.put(9, "status", json!("lost"));
    acz.put(10, "status", json!("unavailable"));
    let cases = [
        (TALK.to_owned(), "invalid_input"),
        (format!("{TALK}#turn=1-201"), "invalid_input"),
        (TALK.replace("thread", "message"), "unsupported"),
        (at(8), "unavailable"),
        (at(9), "not_found"),
        (at(10), "unavailable"),
        (format!("{TALK}#turn=7-8"), "unavailable"),
        (at(21), "not_found"),
        (format!("{TALK}#turn=20-21"), "not_found"),
    ];
    std::thread::scope(|scope| {
        for (to, code) in &cases {
            let own = &own;
            scope.spawn(move || {
                let error = own.refused("capture", &["--body", "x", "--basis", to], None, code);
                assert!(!error.to_string().contains(TITLE));
                let input = plan("new", "新しい", json!({"evidence": proof(to, None)}));
                let got = own.call("proposal add", &[], Some(&input.to_string()));
                assert_eq!(got["error"]["code"], *code, "{to} {got}");
            });
        }
    });
    let quote = json!({"basis": [at(1)], "body": format!("[Quote] 「1番目の問い。」（{TALK}）")});
    let quote = plan("new", "引く", quote).to_string();
    own.refused("proposal add", &[], Some(&quote), "invalid_input");
    let source = own.clone().set("KBP_SOURCE", &format!("{TALK}#turn=1-201"));
    source.refused("capture", &["--body", "x"], None, "invalid_input");
}

/// 送って値が決まれば使える。失われた後も、値が分かっていれば、本文の元には使える
fn a_turn_can_be_used_once_it_is_sent() {
    let (place, acz) = place();
    let own = agent(&place, "ai:claude");
    acz.put(8, "state", json!("waiting"));
    let args = ["--body", "x", "--basis", &at(8)];
    own.refused("capture", &args, None, "unavailable");
    acz.put(8, "state", json!("sent"));
    acz.put(8, "ai", denied(&["codex"]));
    let e = capture(&own, "送った後", &["--basis", &at(8)]);
    assert!(value(&place, &e).contains("codex"));
    acz.put(8, "status", json!("lost"));
    acz.log(TALK, "lost", None);
    let e = capture(&own, "失われた後", &["--basis", &at(8)]);
    assert!(value(&place, &e).contains("codex"));
    let input = plan("new", "新しい", json!({"evidence": proof(&at(8), None)})).to_string();
    own.refused("proposal add", &[], Some(&input), "not_found");
}

/// 引用と抜粋は、発言ごとに照らす。二つの発言にまたがるものは合わず、伏せた値に当たり得るものは、照らせなかったことを示す
fn quotes_and_excerpts_are_compared_with_what_was_said() {
    let (place, acz) = place();
    acz.put(6, "said", json!(["鍵は token=[伏せた値] です。"]));
    let own = agent(&place, "ai:claude");
    let range = format!("{TALK}#turn=1-5");
    let check = |more: Value| {
        let input = plan("new", "照らす", more).to_string();
        let got = own.ok("proposal check", &[], Some(&input));
        let checks = got["data"]["checks"].as_array().unwrap().iter();
        let bad = checks.filter(|own| own["ok"] == false).count();
        (bad == 0, got["data"]["not_checked_at"] == json!({}))
    };
    let quote = |text: &str, to: &str| json!({"basis": [to], "body": format!("[Quote] 「{text}」（{to}）")});
    for (more, expected) in [
        (quote("3番目の答え。", &at(3)), (true, true)),
        (quote("3番目の答え。", &range), (true, true)),
        (quote("3番目の答え。", &at(4)), (false, true)),
        (quote("3番目の問い。 3番目の答え。", &at(3)), (false, true)),
        (quote("鍵は token=abc です。", &at(6)), (true, false)),
        (
            json!({"evidence": proof(&range, Some("5番目の問い。"))}),
            (true, true),
        ),
        (
            json!({"evidence": proof(&range, Some("6番目の問い。"))}),
            (false, true),
        ),
    ] {
        assert_eq!(check(more.clone()), expected, "{more}");
    }
    // 抜粋がなければ、発言は読まない
    acz.asked();
    check(json!({"evidence": proof(&at(2), None)}));
    assert!(!acz.asked().contains(&"thread".into()));
    let k = known(
        &place,
        "写す",
        json!({"evidence": proof(&at(2), Some("2番目の答え。"))}),
    );
    let copied = format!(
        "SELECT body FROM evidence JOIN texts ON texts.id = excerpt WHERE knowledge = '{}'",
        &k[14..40]
    );
    assert_eq!(rows(&place, &copied), ["2番目の答え。"]);
    acz.mode("thread", Some("crash"));
    assert_eq!(check(quote("2番目の答え。", &at(2))), (true, false));
}

/// 根拠を並べた段の、返事の文
fn proofs(own: &Caller, of: &str) -> String {
    let got = own.ok("open", &[of, "--level", "4"], None);
    got["data"]["parts"].to_string()
}

/// 取り消したTurnと、失われたTurnは、直に挙げた知識に、一つずつ印を付ける。状態の移り変わりでは付けない。発端には付けない
fn an_undone_or_lost_turn_marks_what_cites_it() {
    let (place, acz) = place();
    let own = agent(&place, "ai:claude");
    acz.put(3, "state", json!("sent"));
    let range = format!("{TALK}#turn=2-4");
    let k = known(&place, "範囲", json!({"evidence": proof(&range, None)}));
    let other = known(&place, "前", json!({"basis": [at(1)]}));
    let from = adopt(
        &place,
        &propose(&during(&place, 3), "new", "発端", json!({})),
    );
    acz.put(3, "state", json!("completed"));
    acz.log(TALK, "state", 1);
    assert_eq!(marks(&own, &k), json!([]));
    assert!(proofs(&own, &k).contains("\"same\""));

    [3, 4]
        .into_iter()
        .for_each(|no| acz.put(no, "undone", json!(true)));
    acz.log(TALK, "undone", 3);
    let item = own.ok("show", &[&k], None)["data"]["items"][0].clone();
    assert_eq!(item["detail"]["marks"], json!(["source_changed"]));
    assert_eq!(item["detail"]["mark_notes"].as_array().unwrap().len(), 1);
    assert!(proofs(&own, &k).contains("\"changed\""));
    own.ok("mark clear", &[&k, "--reason", "見直した"], None);
    acz.log(TALK, "state", 1);
    assert_eq!(marks(&own, &k), json!([]));

    (1..=20).for_each(|no| acz.put(no, "status", json!("lost")));
    acz.log(TALK, "lost", None);
    assert_eq!(marks(&own, &k), json!(["source_lost"]));
    assert_eq!(marks(&own, &other), json!(["source_lost"]));
    assert_eq!(marks(&own, &from), json!([]));
    assert!(proofs(&own, &k).contains("\"missing\""));
}

/// `no` 番目の答えを写した抜粋を、`from` から `to` までのTurnを指す根拠に持つ知識
fn quoting(place: &Place, from: usize, to: usize, no: usize) -> String {
    let to = format!("{TALK}#turn={from}-{to}");
    let text = format!("{no}番目の答え。");
    known(
        place,
        &format!("抜粋{no}"),
        json!({"evidence": proof(&to, Some(&text))}),
    )
}

/// 写した知識の抜粋が、残っているか
fn stays(own: &Caller, all: &[&String], more: &[&str]) -> Vec<bool> {
    let all = all.iter().map(|of| {
        let got = own
            .ok(
                "open",
                &[&[&***of, "--level", "4"][..], more].concat(),
                None,
            )
            .to_string();
        assert_eq!(
            got.contains("番目の答え"),
            !got.contains("［消去］"),
            "{got}"
        );
        got.contains("番目の答え")
    });
    all.collect()
}

/// 消したと読んだTurnから後を指す抜粋は、そのTurnだけを、続いたTurnごとにまとめて読んで照らし、もうないものだけを消す。残ったものにも
/// 印は付く。伏せられた所は、原本を読めるまで待つ
fn an_erased_turn_takes_only_the_excerpts_that_are_gone() {
    let (place, acz) = place();
    let [before, across, gone, masked] = [(1, 3, 2), (3, 5, 4), (7, 8, 8), (12, 12, 12)]
        .map(|own| quoting(&place, own.0, own.1, own.2));
    let all = [&before, &across, &gone, &masked];
    let own = agent(&place, "ai:claude");
    acz.put(8, "said", json!(["8番目の問い。", "［消去］"]));
    acz.put(12, "said", json!(["12番目の問い。", "[伏せた値]"]));
    acz.log(TALK, "redacted", 5);
    acz.asked();
    assert_eq!(marks(&own, &before), json!([]));
    // 3〜5、7〜8、12。代役は、一度に2 Turnまで返す
    let asked = acz.asked();
    assert_eq!(
        asked.iter().filter(|own| *own == "thread").count(),
        4,
        "{asked:?}"
    );
    for of in &all[1..] {
        assert_eq!(marks(&own, of), json!(["source_changed"]));
    }
    let person = place.with(&[]);
    for (caller, more) in [(&own, &[][..]), (&person, &PERSON[..])] {
        assert_eq!(stays(caller, &all[..3], more), [true, true, false]);
    }
    assert!(proofs(&own, &masked).contains("hidden"));
    assert_eq!(stays(&person, &[&masked], &PERSON), [true]);
    acz.put(12, "said", json!(["12番目の答え。"]));
    assert_eq!(stays(&own, &[&masked], &[]), [true]);
}

/// 同じ会話の、違うTurnから始まる変化がいくつたまっても、種類が混ざっても、一度に読める。どのTurnも、一度だけ尋ねる
fn changes_from_several_turns_of_a_talk_are_read_at_once() {
    let (place, acz) = place();
    let all = [(3, 3, 3), (8, 8, 8), (10, 12, 11)];
    let all = all.map(|own| quoting(&place, own.0, own.1, own.2));
    let all: Vec<&String> = all.iter().collect();
    let own = agent(&place, "ai:claude");
    // 本物のACZは、Turnごとに変化を出す
    (1..=12).for_each(|no| acz.log(TALK, "visibility", no));
    acz.asked();
    let got = own.ok("changes", &[], None);
    assert_eq!(codes(&got), [""; 0], "{got}");
    assert_eq!(acz.asked(), ["changes", "resolve 5", "changes"]);

    acz.put(8, "said", json!(["8番目の問い。", "［消去］"]));
    acz.put(11, "said", json!(["11番目の問い。", "［消去］"]));
    acz.deny(9, &["codex"]);
    let mixed = [("redacted", 8), ("visibility", 5), ("redacted", 11)];
    let mixed = mixed.into_iter().chain([("redacted", 8), ("undone", 9)]);
    mixed.for_each(|(kind, no)| acz.log(TALK, kind, no));
    let got = own.ok("changes", &[], None);
    assert_eq!(codes(&got), [""; 0], "{got}");
    assert_eq!(stays(&own, &all, &[]), [true, false, false]);
    assert_eq!(marks(&own, all[0]), json!([]));
    assert_eq!(marks(&own, all[1]), json!(["source_changed"]));
    let codex = agent(&place, "ai:codex");
    let all: Vec<&str> = all.into_iter().map(|own| &**own).collect();
    assert_eq!(statuses(&codex, &all), ["ok", "ok", "withheld"]);

    // ACZが戻った後の、まだ尋ね直していないものと重なるとき
    acz.mode("thread", Some("crash"));
    acz.write(|own| own["generation"] = SECOND.into());
    let got = own.ok("changes", &[], None);
    assert_eq!(codes(&got), ["stale_source"], "{got}");
    acz.write(|own| own["modes"] = json!({}));
    acz.log(TALK, "visibility", 5);
    acz.log(TALK, "visibility", 2);
    let got = own.ok("changes", &[], None);
    assert_eq!(codes(&got), [""; 0], "{got}");
}

/// 時間が切れても、残っていると確かめた抜粋と照合を待つ抜粋を残し、位置を進める
fn an_excerpt_seen_before_the_time_ran_out_is_kept() {
    let (place, acz) = place();
    let [seen, late] = [(2, 2, 2), (8, 8, 8)].map(|own| quoting(&place, own.0, own.1, own.2));
    let config = place.root_of("APPDATA").join("kbp.toml");
    let text = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        text.replace("peer_wait_seconds = 20", "peer_wait_seconds = 8"),
    )
    .unwrap();
    acz.put(8, "slow", json!(30_000));
    acz.log(TALK, "redacted", 1);
    let own = agent(&place, "ai:claude");
    let got = own.ok("show", &[&seen], None);
    assert_eq!(codes(&got), ["stale_source"], "{got}");
    let sql = "SELECT body FROM texts WHERE field = 'excerpt' ORDER BY body";
    assert_eq!(rows(&place, sql), ["2番目の答え。", "8番目の答え。"]);
    let position = rows(
        &place,
        "SELECT seq || '' FROM positions WHERE product = 'acz'",
    );
    assert_eq!(position, ["1"]);
    // 次に届けば、残りを尋ね直すだけで、もう何も消さない
    acz.put(8, "slow", json!(0));
    assert_eq!(stays(&own, &[&seen, &late], &[]), [true, true]);
}

/// ACZが控えから戻った後は、写した抜粋を照らし、範囲の全部を読めて、もうないものだけを消す
fn kbp_11_after_a_restore_there_only_what_is_gone_is_erased() {
    let (place, acz) = place();
    let all = [(3, 5, 4), (7, 8, 8), (12, 12, 12), (14, 16, 14)];
    let all = all.map(|own| quoting(&place, own.0, own.1, own.2));
    let all: Vec<&String> = all.iter().collect();
    let own = agent(&place, "ai:claude");
    // KBPで一部を伏せた抜粋は、残りの文が今の発言にある間は残す
    let kept = quoting(&place, 1, 1, 1);
    let person = place.with(&[]);
    let args = ["redact", "--match", "-", "--reason", "誤り", "--json"];
    person.reply("redact", &[&args[..], &PERSON].concat(), Some("1番目の"));
    let backup = person.ok("backup create", &PERSON, None)["data"]["backup"]["id"].clone();
    let masked = || {
        rows(
            &place,
            "SELECT body FROM texts WHERE body = '［消去］答え。'",
        )
        .len()
    };
    for (no, said) in [(4, "［消去］"), (12, "[伏せた値]"), (14, "［消去］")] {
        acz.put(no, "said", json!([format!("{no}番目の問い。"), said]));
    }
    acz.put(16, "status", json!("lost"));
    acz.mode("thread", Some("crash"));
    acz.write(|own| {
        own["generation"] = SECOND.into();
        own["log"] = json!([]);
    });
    // 値は読めても、発言を読めない
    let got = own.ok("changes", &[], None);
    assert_eq!(codes(&got), ["stale_source"], "{got}");
    acz.mode("changes", Some("crash"));
    assert_eq!(stays(&own, &all, &[]), [true; 4]);
    acz.write(|own| own["modes"] = json!({}));
    let got = own.ok("changes", &[], None);
    assert_eq!(codes(&got), [""; 0], "{got}");
    assert_eq!(stays(&own, &all, &[]), [false, true, true, true]);
    assert_eq!(marks(&own, all[0]), json!(["source_changed"]));
    assert_eq!(marks(&own, all[1]), json!([]));
    assert_eq!((masked(), marks(&own, &kept)), (1, json!([])));
    // 失われたTurnと伏せられたTurnは、変化があったときに、また照らす
    acz.put(12, "said", json!(["12番目の問い。", "［消去］"]));
    acz.log(FAR, "state", None);
    own.ok("changes", &[], None);
    assert_eq!(stays(&own, &all, &[]), [false, true, false, true]);
    // KBPが戻ったとき
    let args = [&["--backup", backup.as_str().unwrap()][..], &PERSON].concat();
    for left in [1, 0] {
        person.ok("backup restore", &args, None);
        own.ok("changes", &[], None);
        assert_eq!(masked(), left);
        acz.put(1, "said", json!(["［消去］"]));
    }
}

/// 会話ごと失われても、消したTurnから後の抜粋は消し、送れなくしたTurnを元にしたものは、発端に使っただけでも、どのAIにも送らない。
/// `first_turn` がなければ、会話の全部に当たる
fn kbp_11_after_a_restore_there_a_lost_talk_is_erased_or_shut() {
    let (place, acz) = place();
    let [early, late] = [(1, 2, 2), (6, 7, 7)].map(|own| quoting(&place, own.0, own.1, own.2));
    let far = format!("{FAR}#turn=1");
    let far = known(
        &place,
        "遠い",
        json!({"evidence": proof(&far, Some("遠い話。"))}),
    );
    let written = capture(&during(&place, 9), "書いた話", &[]);
    acz.write(|own| {
        own["generation"] = SECOND.into();
        own["log"] = json!([]);
        own["talks"] = json!({});
    });
    acz.log(TALK, "redacted", 5);
    acz.log(TALK, "visibility", 9);
    acz.log(FAR, "visibility", None);
    let own = agent(&place, "ai:claude");
    let got = own.ok("changes", &[], None);
    assert_eq!(codes(&got), [""; 0], "{got}");
    let all = [&*early, &late, &far, &written];
    assert_eq!(statuses(&own, &all), ["ok", "ok", "withheld", "withheld"]);
    assert_eq!(stays(&own, &[&early, &late], &[]), [true, false]);
    let person = place.with(&[]);
    let got = person.ok(
        "open",
        &[&[&*far, "--level", "4"][..], &PERSON].concat(),
        None,
    );
    assert!(got.to_string().contains("遠い話。"), "{got}");
}

/// 文を消し、その会話も削除し、KBPが読む前に、ACZが控えから戻る。開くと値の付いた `lost` でも、抜粋は消す。値は、覚えている値との厳しい方に
/// するだけで、すべて不可にはしない
fn kbp_11_after_a_restore_there_a_talk_erased_and_deleted_is_erased() {
    let (place, acz) = place();
    acz.deny(1, &["agy"]);
    let known = quoting(&place, 7, 8, 8);
    acz.put(8, "said", json!(["8番目の問い。", "［消去］"]));
    acz.log(TALK, "redacted", 8);
    erased_talk(&acz, left(&["codex"]));
    acz.write(|own| {
        own["generation"] = SECOND.into();
        own["log"] = json!([]);
    });
    acz.log(TALK, "redacted", None);
    acz.log(TALK, "visibility", None);
    let own = agent(&place, "ai:claude");
    let got = own.ok("changes", &[], None);
    assert_eq!(codes(&got), [""; 0], "{got}");
    assert_eq!(stays(&own, &[&known], &[]), [false]);
    let all = ["claude", "codex", "agy"].map(|name| agent(&place, &format!("ai:{name}")));
    let all = all.map(|own| statuses(&own, &[&known]).remove(0));
    assert_eq!(all, ["ok", "withheld", "withheld"]);
    capture(&own, "次の変更", &[]);
    let sql = "SELECT body FROM texts WHERE instr(body, '8番目の答え')";
    assert_eq!(rows(&place, sql), [""; 0]);
}

/// WMHだけが固まっても、ACZの不可が、読む操作でも書く操作でも効く。取り置く時間は短いので、重いときは、何回目かに効けばよい
fn kbp_10_a_stuck_wmh_does_not_keep_acz_from_being_read() {
    for operation in ["show", "capture"] {
        let (place, acz) = place();
        let own = agent(&place, "ai:codex");
        let known = quoting(&place, 8, 8, 8);
        world::read_from_peer(&place, "wmh:report/01QAP85N20TS9V05PV3PMFBCVF", None);
        let config = place.root_of("APPDATA").join("kbp.toml");
        let text = fs::read_to_string(&config).unwrap();
        fs::write(&config, text.replace("seconds = 20", "seconds = 2")).unwrap();
        fs::write(acz.folder.join("stuck"), "").unwrap();
        acz.deny(8, &["codex"]);
        let reads = |_| {
            match operation {
                "show" => own.ok("show", &[&known], None),
                _ => own.ok("capture", &["--body", "続き"], None),
            };
            value(&place, &at(8)).contains("codex")
        };
        assert!((0..10).any(reads), "{operation}");
    }
}

/// 発端に使っただけのTurnでも、消したのが覚える前でも後でも、届かない間に渡された抜粋は、照らすまで伏せ、届くようになれば照らす。原本に
/// あるものは残る
fn kbp_21_an_excerpt_of_a_turn_taken_unread_is_compared() {
    for before in [false, true] {
        let (place, acz) = place();
        let own = agent(&place, "ai:claude");
        let learn = || {
            for no in [2, 8] {
                capture(&during(&place, no), "書いた話", &[]);
            }
            own.ok("changes", &[], None);
        };
        if !before {
            learn();
        }
        acz.put(8, "said", json!(["8番目の問い。", "［消去］"]));
        acz.log(TALK, "redacted", 5);
        learn();
        acz.mode("all", Some("crash"));
        let all = [2, 8].map(|no| quoting(&place, no, no, no));
        let all = all.each_ref();
        assert!(
            all.iter()
                .all(|of| !proofs(&own, of).contains("番目の答え"))
        );
        acz.mode("all", None);
        assert_eq!(stays(&own, &all, &[]), [true, false]);
        assert_eq!(stays(&place.with(&[]), &all, &PERSON), [true, false]);
        // 照らして残したものは、同じ消去がもう一度届き、会話ごと失われていても残る
        acz.write(|own| {
            own["generation"] = SECOND.into();
            own["talks"] = json!({});
            own["log"][0][2] = 1.into();
        });
        assert_eq!(stays(&own, &all, &[]), [true, false]);
    }
}

/// 戻した直後のACZが、まだ答えられない間は、消したと挙がった抜粋を、AIにも `index` にも返さない。知識と、挙がらない抜粋は返す。人には見せる。
/// 答えるようになれば、次の操作で照らし、残っていればまた返し、なければどのファイルからも消す
fn kbp_11_an_excerpt_named_as_erased_is_held_back_until_it_is_compared() {
    let (place, acz) = place();
    let [early, gone, stays] =
        [(2, 2, 2), (7, 8, 8), (9, 9, 9)].map(|own| quoting(&place, own.0, own.1, own.2));
    let more = json!({"evidence": proof(&at(8), Some("8番目の答え。"))});
    let own = agent(&place, "ai:claude");
    let plan = propose(&own, "new", "案", more);
    acz.write(|own| {
        own["generation"] = SECOND.into();
        own["log"] = json!([]);
        let all = own["talks"][TALK].as_array_mut().unwrap();
        all.iter_mut()
            .for_each(|own| own["status"] = "unavailable".into());
    });
    acz.log(TALK, "redacted", 5);
    let person = place.with(&[]);
    let index = place.with(&[("KBP_ACTOR", AUTOMATION), ("KBP_FOR", "index")]);
    let ways = [
        (&own, &[][..]),
        (&index, &[]),
        (&person, &PERSON),
        (&person, &FOR_AI),
    ];
    // 抜粋が返るか。伏せたら、その名前が `hidden` にある
    let shown = |of: &str, (own, more): (&Caller, &[&str])| {
        let got = own.ok("open", &[&[of, "--level", "4"][..], more].concat(), None);
        let item = &got["data"]["parts"][0]["items"][0];
        let hidden = item["hidden"] == json!(["excerpt"]);
        assert_eq!(item["excerpt"].is_null(), hidden, "{got}");
        assert_eq!(got["data"]["heading"]["ref"], of);
        !hidden
    };
    let got = own.ok("changes", &[], None);
    assert_eq!(codes(&got), ["stale_source"], "{got}");
    let eighth = at(8);
    for (at, way) in ways.into_iter().enumerate() {
        let all = [&early, &gone, &stays].map(|of| shown(of, way));
        assert_eq!(all, [true, at == 2, at == 2], "{at}");
        let args = [&[&*plan][..], way.1].concat();
        let got = way.0.ok("proposal show", &args, None).to_string();
        assert_eq!(got.contains("8番目の答え"), at == 2, "{got}");
        let args = [&["links", &*eighth][..], way.1, &["--json"]].concat();
        let got = way.0.reply("links", &args, None).to_string();
        assert_eq!(got.contains("\"excerpt_bytes\":0"), at != 2, "{got}");
    }

    acz.write(|own| {
        let all = own["talks"][TALK].as_array_mut().unwrap();
        all.iter_mut().for_each(|own| own["status"] = Value::Null);
        all[7]["status"] = "lost".into();
    });
    let all = [&early, &gone, &stays].map(|of| own.ok("open", &[of, "--level", "4"], None));
    let all = all.map(|got| got.to_string().contains("番目の答え"));
    assert_eq!(all, [true, false, true]);
    capture(&own, "次の変更", &[]);
    let sql = "SELECT body FROM texts WHERE instr(body, '8番目の答え')";
    assert_eq!(rows(&place, sql), [""; 0]);
}

/// 一度に読み切れなくても、読めた分は済み、続きは次の操作で読む。値は済んでいるので、間に相手で緩めば、不可は残らない
fn after_a_restore_there_slow_turns_are_read_over_several_calls() {
    let (place, acz) = place();
    for no in [1, 3, 5, 7, 9, 11] {
        quoting(&place, no, no, no);
        acz.put(no, "said", json!(["［消去］"]));
        acz.put(no, "slow", json!(700));
    }
    let config = place.root_of("APPDATA").join("kbp.toml");
    let text = fs::read_to_string(&config).unwrap();
    fs::write(&config, text.replace("seconds = 20", "seconds = 5")).unwrap();
    acz.put(11, "ai", denied(&["codex"]));
    acz.write(|own| own["generation"] = SECOND.into());
    let own = agent(&place, "ai:claude");
    let left = || {
        let got = own.ok("changes", &[], None);
        let sql = "SELECT body FROM texts WHERE field = 'excerpt' AND body GLOB '*番目*'";
        let left = rows(&place, sql).len();
        assert_eq!(codes(&got).is_empty(), left == 0, "{left} {got}");
        left
    };
    let first = left();
    assert!((1..6).contains(&first), "{first}");
    assert!(value(&place, &at(11)).contains("codex"));
    acz.put(11, "ai", denied(&[]));
    acz.log(TALK, "visibility", 11);
    assert!((0..6).any(|_| left() == 0));
    assert!(!value(&place, &at(11)).contains("codex"));
}

// ---- 届かないとき ----

/// 変わったTurnは、答えられるまで元にしたものだけを止める
fn kbp_20_one_unanswered_turn_stops_nothing() {
    let (place, acz) = place();
    let own = during(&place, 3);
    let k = adopt(&place, &propose(&own, "new", "同じTurnで開いた", json!({})));
    let e = capture(&own, "元のある", &["--basis", &at(4)]);
    own.ok("show", &[&k, &e], None);
    [3, 4]
        .into_iter()
        .for_each(|no| acz.put(no, "status", json!("unavailable")));
    acz.write(|own| own["talks"][TALK][5]["ai"] = denied(&["codex"]));
    let other = capture(&during(&place, 6), "ほかのTurn", &[]);
    acz.log(TALK, "visibility", 1);
    let codex = agent(&place, "ai:codex");
    let got = codex.ok("resolve", &[&k, &e, &other], None);
    assert_eq!(codes(&got), ["stale_source"], "{got}");
    assert!(
        got["warnings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("Z に確かめた")
    );
    assert_eq!(
        statuses(&codex, &[&k, &e, &other]),
        ["unavailable", "unavailable", "withheld"]
    );
    own.refused(
        "capture",
        &["--body", "続き", "--basis", &at(4)],
        None,
        "unavailable",
    );
    // ACZは `index` で読む。KBPは、ACZを呼ばずに、すぐ答える
    acz.asked();
    let index = place.with(&[("KBP_ACTOR", AUTOMATION), ("KBP_FOR", "index")]);
    assert_eq!(statuses(&index, &[&k, &e]), ["unavailable", "unavailable"]);
    assert_eq!(acz.asked(), [""; 0]);
    // 答えられるようになれば、変化がなくても尋ねて、伝える
    acz.write(|own| {
        for no in [2, 3] {
            own["talks"][TALK][no] =
                json!({"state": "completed", "ai": denied(&["codex"]), "said": []});
        }
        own["talks"][TALK][2]["ai"] = denied(&["codex"]);
        own["talks"][TALK][2]["status"] = Value::Null;
    });
    let got = codex.ok("resolve", &[&k, &e], None);
    assert_eq!(codes(&got), [""; 0], "{got}");
    assert_eq!(statuses(&codex, &[&k, &e]), ["withheld", "withheld"]);
}

/// 止まっているとき、版が違うとき、遅いとき：最後に確かめた値で答えて知らせる。書く操作も止まらない
fn kbp_20_without_acz_the_last_known_values_are_used() {
    let (place, acz) = place();
    let own = agent(&place, "ai:claude");
    let e = capture(&own, "元のある", &["--basis", &at(4)]);
    for (mode, code, refused) in [
        ("crash", "stale_source", "unavailable"),
        ("old", "product_mismatch", "unsupported"),
    ] {
        acz.mode("all", Some(mode));
        let got = own.ok("show", &[&e], None);
        assert_eq!(codes(&got), [code], "{got}");
        let message = got["warnings"][0]["message"].as_str().unwrap();
        assert!(
            message.contains("ACZ") && !message.contains("WMH"),
            "{message}"
        );
        assert_eq!(message.contains("ACZ を更新"), mode == "old", "{message}");
        let got = own.ok("capture", &["--body", "続き", "--basis", &at(4)], None);
        assert!(codes(&got).contains(&code), "{got}");
        own.refused(
            "capture",
            &["--body", "x", "--basis", &at(5)],
            None,
            refused,
        );
    }
    // 待つのは、どの製品も合わせて、決めた上限まで
    acz.mode("all", Some("late"));
    let config = place.root_of("APPDATA").join("kbp.toml");
    let text = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        text.replace("peer_wait_seconds = 20", "peer_wait_seconds = 1"),
    )
    .unwrap();
    let start = Instant::now();
    assert_eq!(codes(&own.ok("show", &[&e], None)), ["stale_source"]);
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "{:?}",
        start.elapsed()
    );
}

/// ないTurnと、確かめる前に失われたTurnが発端なら、一度だけ尋ね、もう尋ねない。知らせも出さず、書いたものは、自分の値のまま返す。
/// 元と根拠には使えない
fn a_turn_that_never_existed_is_asked_for_once() {
    let (place, acz) = place();
    acz.put(9, "status", json!("lost"));
    let own = agent(&place, "ai:claude");
    for to in [
        at(9),
        format!("{}#turn=1", TALK.replace("GTZJ0Y", "GTZJ0Z")),
    ] {
        let writer = own.clone().set("KBP_SOURCE", &to);
        let e = capture(&writer, "投入", &[]);
        assert!(codes(&own.ok("show", &[&e], None)).is_empty());
        assert!(acz.asked().contains(&"resolve 1".into()), "{to}");
        capture(&writer, "同じ発端の続き", &[]);
        assert!(codes(&own.ok("show", &[&e], None)).is_empty());
        // 書くときは、そのTurnしか覚えていなければ呼ばない
        let asked = acz.asked();
        assert!(asked.iter().all(|own| own == "changes"), "{to} {asked:?}");
        assert_eq!(statuses(&agent(&place, "ai:codex"), &[&e]), ["ok"]);
        own.refused(
            "capture",
            &["--body", "x", "--basis", &to],
            None,
            "not_found",
        );
        acz.asked();
    }
    // 見つかったと知らされれば、尋ねて伝える
    acz.write(|own| {
        own["talks"][TALK][8] = json!({"state": "completed", "ai": denied(&["codex"]), "said": []})
    });
    acz.log(TALK, "visibility", 9);
    let e = "SELECT item FROM basis WHERE source GLOB '*turn=9' LIMIT 1";
    let e = rows(&place, e).remove(0);
    assert_eq!(statuses(&agent(&place, "ai:codex"), &[&e]), ["withheld"]);
}

// ---- 戻したとき、重なったとき ----

/// ACZが控えから戻った後は、覚えているTurnを全部読み直し、厳しくなる向きだけを取り込む
fn after_a_restore_there_only_stricter_values_are_taken() {
    let (place, acz) = place();
    let [one, two] = [3, 6].map(|no| capture(&during(&place, no), "投入", &[]));
    acz.deny(5, &["codex"]);
    let codex = agent(&place, "ai:codex");
    assert_eq!(statuses(&codex, &[&one, &two]), ["ok", "withheld"]);
    acz.write(|own| {
        own["generation"] = SECOND.into();
        own["log"] = json!([]);
        own["talks"][TALK][5]["ai"] = denied(&[]);
        own["talks"][TALK][2]["ai"] = denied(&["codex"]);
    });
    let got = codex.ok("resolve", &[&one, &two], None);
    assert_eq!(codes(&got), [""; 0]);
    assert_eq!(statuses(&codex, &[&one, &two]), ["withheld", "withheld"]);
    assert!(value(&place, &at(6)).contains("codex"));
    let position = "SELECT generation || ':' || seq FROM positions WHERE product = 'acz'";
    assert_eq!(rows(&place, position), [format!("{SECOND}:0")]);
}

/// KBPを控えから戻した後は、覚えているTurnも、まだ確かめていない発端のTurnも、今の位置から読み直して伝える
fn kbp_34_after_a_restore_here_the_turns_are_read_again() {
    let (place, acz) = place();
    let seen = capture(&during(&place, 3), "確かめたTurn", &[]);
    let own = agent(&place, "ai:claude");
    own.ok("show", &[&seen], None);
    let unseen = capture(&during(&place, 5), "まだのTurn", &[]);
    let person = place.with(&[]);
    let backup = person.ok("backup create", &PERSON, None)["data"]["backup"]["id"].clone();
    acz.deny(1, &["codex"]);
    let codex = agent(&place, "ai:codex");
    assert_eq!(
        statuses(&codex, &[&seen, &unseen]),
        ["withheld", "withheld"]
    );
    let args = [&["--backup", backup.as_str().unwrap()][..], &PERSON].concat();
    person.ok("backup restore", &args, None);
    assert_eq!(rows(&place, "SELECT product FROM positions"), [""; 0]);
    assert_eq!(
        statuses(&codex, &[&seen, &unseen]),
        ["withheld", "withheld"]
    );
    // 緩める向きは、取り込まない
    acz.deny(1, &[]);
    assert_eq!(
        statuses(&codex, &[&seen, &unseen]),
        ["withheld", "withheld"]
    );
}

/// 値を可と読んだ `slow` が保存する前に、Turnが厳しくなり、別の会話が書いて、変化を読み終える。`slow` の返したものも、前からあるものも、
/// 不可のまま残る
fn overlapped(place: &Place, acz: &Acz, e: &str, slow: impl FnOnce() -> String + Send) {
    fs::write(acz.folder.join("pause"), "resolve").unwrap();
    let late = std::thread::scope(|scope| {
        let slow = scope.spawn(slow);
        until(|| acz.folder.join("paused").exists());
        acz.deny(3, &["codex"]);
        let made = capture(&during(place, 4), "間の投入", &[]);
        let codex = agent(place, "ai:codex");
        assert_eq!(statuses(&codex, &[e, &made]), ["withheld"; 2]);
        fs::write(acz.folder.join("go"), "").unwrap();
        slow.join().unwrap()
    });
    let all = [e, &late];
    assert_eq!(statuses(&agent(place, "ai:codex"), &all), ["withheld"; 2]);
}

/// 古い答えを持った読み手が後から保存しても、間に別の `kbp` が伝えた不可は消えない
fn a_late_reader_does_not_undo_a_denial() {
    let (place, acz) = place();
    let e = capture(&during(&place, 3), "投入", &[]);
    let own = agent(&place, "ai:claude");
    overlapped(&place, &acz, &e, || first(&own.ok("resolve", &[&e], None)));
}

/// 初めて元に使うTurnの値を尋ねている間に、別の会話が同じTurnを発端に使い、変化を読み終えても、緩い値のまま残らない
fn a_first_use_is_asked_again_when_another_reader_has_passed_the_change() {
    let (place, acz) = place();
    let e = capture(&during(&place, 3), "投入", &[]);
    let own = agent(&place, "ai:claude");
    own.ok("show", &[&e], None);
    overlapped(&place, &acz, &e, || {
        capture(&own, "元に使う", &["--basis", &at(4)])
    });
}

/// 1,000 Turnの会話で、覚えているTurnが100のとき。変化がなければ1回、あれば、覚えているTurnだけを50件ずつ尋ねる
fn a_long_talk_is_read_in_a_few_calls() {
    let (place, acz) = place();
    acz.write(|own| {
        let all = (1..=1000).map(|_| turn(&["文。"]));
        own["talks"][TALK] = all.collect::<Vec<_>>().into();
    });
    let own = agent(&place, "ai:claude");
    let e = capture(
        &own,
        "長い会話から",
        &["--basis", &format!("{TALK}#turn=401-500")],
    );
    acz.asked();
    let timed = |name: &str| {
        let start = Instant::now();
        let got = own.ok("resolve", &[&e], None);
        let took = start.elapsed();
        assert_eq!(codes(&got), [""; 0]);
        println!("{name}: {took:?} {:?}", acz.asked());
    };
    timed("変化がない");
    acz.log(TALK, "visibility", 1);
    timed("最初のTurnから、値は同じ");
    acz.deny(2, &["codex"]);
    timed("最初の方から、全部が厳しくなる");
    acz.log(TALK, "visibility", 900);
    acz.asked();
    own.ok("resolve", &[&e], None);
    assert_eq!(acz.asked(), ["changes"]);
    assert_eq!(statuses(&agent(&place, "ai:codex"), &[&e]), ["withheld"]);
}

// ---- 利用者が消した会話 ----

/// 全部のTurnを `lost` にして知らせる。`left` は、`resolve` の返事に足すもの
fn erased_talk(acz: &Acz, left: Value) {
    acz.write(|own| {
        for turn in own["talks"][TALK].as_array_mut().unwrap() {
            turn["status"] = "lost".into();
            turn["left"] = left.clone();
        }
    });
    acz.log(TALK, "lost", None);
}

/// 消した時の値。`codex` などに送れない
fn left(names: &[&str]) -> Value {
    json!({"ai": denied(names), "external": "none"})
}

/// 会話を codex に送れなくして、読む前に消す。発端、元、根拠の抜粋のどれも、codex に出ない。KBPを控えから戻しても同じ
fn kbp_10_a_talk_closed_and_erased_before_reading_stays_closed() {
    for (first_turn, early) in [(Some(1), false), (None, false), (Some(1), true)] {
        let (place, acz) = place();
        let own = during(&place, 3);
        let e = capture(&own, "投入", &[]);
        let p = propose(&own, "new", "案", json!({}));
        let tool = json!({"class": "tool", "title": "道具", "summary": "用途", "place": "場所"});
        let s = first(&own.ok("source add", &[], Some(&tool.to_string())));
        let based = known(&place, "元", json!({"basis": [at(2)]}));
        let proved = json!({"evidence": proof(&at(1), Some("1番目の答え。"))});
        let quoting = known(&place, "抜粋", proved);
        let all = [&*e, &p, &s, &based];
        let [codex, claude] = ["ai:codex", "ai:claude"].map(|own| agent(&place, own));
        assert_eq!(statuses(&codex, &all), ["ok"; 4]);
        assert!(proofs(&codex, &quoting).contains("1番目の答え"));
        let person = place.with(&[]);
        let backup = person.ok("backup create", &PERSON, None)["data"]["backup"]["id"].clone();
        let args = [&["--backup", backup.as_str().unwrap()][..], &PERSON].concat();

        acz.log(TALK, "visibility", first_turn);
        erased_talk(&acz, left(&["codex"]));
        if early {
            person.ok("backup restore", &args, None);
        }
        for restore in [false, true] {
            if restore {
                person.ok("backup restore", &args, None);
            }
            assert_eq!(statuses(&codex, &all), ["withheld"; 4]);
            let got = codex.call("open", &[&quoting, "--level", "4"], None);
            assert!(!got.to_string().contains("1番目の答え"), "{got}");
            assert_eq!(statuses(&claude, &all), ["ok"; 4]);
            assert!(proofs(&claude, &quoting).contains("1番目の答え"));
            for own in [&based, &quoting] {
                let got = marks(&claude, own).to_string();
                assert!(got.contains("source_lost"), "{got}");
            }
        }
    }
}

/// 消した会話に付いた値が、覚えている値より緩くても、値がなくても、片方だけでも、Turnの値も、後から書くものの値も緩まない
fn kbp_10_an_erased_talk_never_loosens_a_turn() {
    for given in [left(&[]), Value::Null, json!({"ai": denied(&[])})] {
        let (place, acz) = place();
        let e = capture(&during(&place, 3), "前の投入", &[]);
        acz.deny(3, &["codex"]);
        let [codex, claude] = ["ai:codex", "ai:claude"].map(|own| agent(&place, own));
        assert_eq!(statuses(&codex, &[&e]), ["withheld"]);
        erased_talk(&acz, given.clone());
        assert_eq!(statuses(&codex, &[&e]), ["withheld"]);
        assert!(value(&place, &at(3)).contains("codex"), "{given}");
        let later = capture(&during(&place, 3), "後の投入", &[]);
        let based = known(&place, "後の元", json!({"basis": [at(3)]}));
        let all = [&*e, &later, &based];
        assert_eq!(statuses(&codex, &all), ["withheld"; 3], "{given}");
        assert_eq!(statuses(&claude, &all), ["ok"; 3], "{given}");
    }
}

fn kbp_11_links_does_not_reveal_pending_evidence_of_withheld_knowledge() {
    use kbp_rules::knowledge::Proof;

    let (place, acz) = place();
    let ai = agent(&place, "ai:claude");
    let k = known(&place, "送れない知識", json!({}));
    let range = format!("{TALK}#turn=2-4");
    for no in 2..=4 {
        world::read_from_peer(&place, &at(no), None);
    }
    world::prove(&place, &k, &[(&range, Proof::Support, "", None)]);
    let args = [&[&*k, "--ai", "allow,claude=deny"][..], &PERSON].concat();
    place.with(&[]).ok("visibility", &args, None);
    assert_eq!(statuses(&ai, &[&k]), ["withheld"]);

    // links 自身は変化なしの答えを受ける。別の操作で4番を確認待ちにし、再照会の失敗による知らせと区別する
    fs::write(acz.folder.join("pause"), "changes").unwrap();
    let got = std::thread::scope(|scope| {
        let links = scope.spawn(|| agent(&place, "ai:claude").ok("links", &[&at(2)], None));
        until(|| acz.folder.join("paused").exists());
        acz.put(4, "status", json!("unavailable"));
        acz.log(TALK, "visibility", 4);
        ai.ok("changes", &[], None);
        fs::write(acz.folder.join("go"), "").unwrap();
        links.join().unwrap()
    });
    assert_eq!(
        rows(&place, "SELECT key FROM scopes WHERE pending"),
        [at(4)]
    );
    assert_eq!(got["more"]["withheld"], 1, "{got}");
    assert!(!codes(&got).contains(&"stale_source"), "{got}");
}

/// 公開範囲の変更を知ったTurnに基づく知識だけを、AIにも索引にも返さない。
fn kbp_11_pending_source_matches_examples() {
    use kbp_rules::knowledge::Proof;
    use kbp_rules::visibility::Ai;

    let (place, acz) = place();
    let k2 = known(&place, "確認待ち", json!({"basis": [at(13)]}));

    // 索引に一緒に返す知識は、変更の対象より前のTurnを根拠にする。
    let shown = example("show.index-source-pending");
    let method = draft_of(&shown["stdout"]["data"]["items"][1]);
    let old = draft_of(&example("show.superseded")["stdout"]["data"]["items"][0]);
    let k4 = world::knows(&place, None, &world::write(&old, Ai::OPEN, &[]));
    for no in 1..=4 {
        world::read_from_peer(&place, &at(no), None);
    }
    let k1 = world::knows(&place, None, &world::write(&method, Ai::OPEN, &[]));
    let revised = world::write(&method, Ai::OPEN, &[&at(1), &at(2)]);
    let k1 = world::knows(&place, Some(&k1), &revised);
    for no in 1..=2 {
        world::prove(&place, &k1, &[(&at(no), Proof::Origin, "", None)]);
    }
    let cases = [
        (&*at(3), Proof::Case, "", None),
        (&*at(4), Proof::Case, "", None),
    ];
    world::prove(&place, &k1, &cases);
    world::supersede(&place, &k1, &k4);

    acz.put(13, "status", json!("unavailable"));
    acz.log(TALK, "visibility", 13);
    let own = place.with(&[]);
    let ids = [
        (K2, k2.as_str()),
        ("kbp:knowledge/01QAP6EQ80VG2FJF7161CT8TCR@2", &k1),
        ("kbp:knowledge/01QAP5K8B07FB7RC9R9TR25VVN@1", &k4),
    ];
    same_with_file(
        &own,
        &replaced(&example("resolve.source-pending"), &ids[..1]),
    );
    same(&own, &replaced(&shown, &ids));
}

/// 消去の通知を受け、原本を読み直せない間は、根拠の抜粋だけを伏せる。
fn kbp_11_pending_excerpt_matches_example() {
    let (place, acz) = place();
    let wanted = example("open.level4-excerpt-pending");
    let heading = &wanted["stdout"]["data"]["heading"];
    let excerpt = "1000枚のうち34枚だった。";
    acz.put(13, "said", json!([excerpt]));
    let more = json!({
        "title": heading["title"], "summary": heading["summary"],
        "topics": heading["topics"], "applies_when": heading["applies_when"], "exceptions": [],
        "evidence": [{"ref": at(13), "role": "由来", "depth": "原文と照合", "excerpt": excerpt}],
    });
    let k2 = known(&place, "撮影日", more);
    assert!(proofs(&agent(&place, "ai:claude"), &k2).contains(excerpt));

    // ACZが控えから戻り、消去だけを知らせた。通常の消去通知と違い、原本を確かめるまでは印が付かない。
    acz.write(|own| {
        own["generation"] = SECOND.into();
        own["log"] = json!([]);
    });
    acz.put(13, "status", json!("unavailable"));
    acz.log(TALK, "redacted", 13);
    let ids = [
        (K2, k2.as_str()),
        ("acz:thread/01QAP30VM0NM418HTA2QJPQM4A", TALK),
    ];
    let got = same_with_file(&place.with(&[]), &replaced(&wanted, &ids));
    assert_eq!(
        got["data"]["parts"][0]["bytes"],
        wanted["stdout"]["data"]["parts"][0]["bytes"]
    );
}

fn kbp_11_pending_range() {
    for restored in [false, true] {
        let (place, acz) = place();
        let ai = agent(&place, "ai:claude");
        let index = place.with(&[("KBP_ACTOR", AUTOMATION), ("KBP_FOR", "index")]);
        let first = quoting(&place, 2, 4, 3);
        let next = known(&place, "未確認", json!({"basis":[first]}));
        let entry = capture(&ai, "未確認の投入", &["--basis", &next]);
        let safe = capture(&ai, "別の投入", &["--basis", &at(2)]);
        let writer = during(&place, 4);
        let tool =
            json!({"class":"tool","title":"未確認の資料","summary":"資料の用途","place":"場所"});
        let source = self::first(&writer.ok("source add", &[], Some(&tool.to_string())));
        let draft = propose(&writer, "new", "未確認の案", json!({}));
        let refs = [&*first, &next, &entry, &safe];
        acz.put(4, "status", json!("unavailable"));
        acz.log(TALK, "state", 2);
        assert_eq!(statuses(&ai, &refs), ["ok"; 4]);
        if restored {
            acz.write(|w| w["generation"] = SECOND.into());
        }
        acz.log(TALK, "visibility", 4);
        for own in [&ai, &index, &agent(&place, "ai")] {
            let got = own.ok("resolve", &refs, None);
            let show = own.ok("show", &refs, None);
            for (i, r) in refs[..3].iter().enumerate() {
                let item = &got["data"]["items"][i];
                assert_eq!(
                    item,
                    &json!({"ref":r,"status":"unavailable","note":item["note"]})
                );
                assert!(item["note"].is_string());
                assert_eq!(item, &show["data"]["items"][i]);
            }
            assert_eq!(show["data"]["items"][3]["status"], "ok");
            assert_eq!(statuses(own, &[&source, &draft]), ["unavailable"; 2]);
            own.refused("proposal show", &[&draft], None, "unavailable");
            own.refused(
                "proposal template",
                &["--target", &next],
                None,
                "unavailable",
            );
            own.refused("example test", &[&next], None, "unavailable");
            own.refused("open", &[&next], None, "unavailable");
            let links = own.ok("links", &[&entry, &at(2)], None);
            assert_eq!(links["data"]["results"][0]["items"], json!([]));
            assert_eq!(links["data"]["results"][0]["restricted"], json!([]));
            assert_eq!(
                links["data"]["results"][1]["items"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
            let empty = own.ok("links", &[&entry], None);
            for got in [&got, &show, &links, &empty] {
                assert!(codes(got).contains(&"stale_source"), "{got}");
            }
            for (op, args) in [
                ("entry list", &[][..]),
                ("source list", &[]),
                ("proposal list", &[]),
                ("proposal list", &["--state", "accepted"]),
                ("search", &["未確認"]),
                ("match", &["--title", "未確認の対象"]),
            ] {
                let got = own.ok(op, args, None);
                for name in ["未確認の題", "未確認の資料", "未確認の案"] {
                    assert!(!got["data"].to_string().contains(name), "{got}");
                }
                assert!(!got["data"].to_string().contains(&entry), "{got}");
                assert!(codes(&got).contains(&"stale_source"), "{got}");
            }
        }
        let args = [&refs[..], &PERSON].concat();
        assert_eq!(statuses(&place.with(&[]), &args), ["ok"; 4]);
        ai.refused(
            "capture",
            &["--body", "新しい投入", "--basis", &next],
            None,
            "unavailable",
        );
        let input = plan("new", "案", json!({"evidence":proof(&first,None)})).to_string();
        ai.refused("proposal add", &[], Some(&input), "unavailable");
        let quote = plan(
            "new",
            "引用",
            json!({"basis":[at(4)],"body":format!("[Quote] 「4番目の答え。」（{}）",at(4))}),
        )
        .to_string();
        ai.refused("proposal add", &[], Some(&quote), "unavailable");
        acz.put(4, "status", Value::Null);
        assert_eq!(statuses(&ai, &refs), ["ok"; 4]);
        assert_eq!(statuses(&index, &refs), ["ok"; 4]);
    }
}

fn kbp_11_pending_cycles() {
    let (place, acz) = place();
    let third = "acz:thread/01QAP30VM0SK2MJHHSDZYQQ1XF";
    acz.write(|w| w["talks"][third] = json!([turn(&["三番目"])]));
    let talks = [TALK, FAR, third];
    let writers =
        talks.map(|talk| agent(&place, "ai:claude").set("KBP_SOURCE", &format!("{talk}#turn=1")));
    let keys: Vec<_> = writers
        .iter()
        .enumerate()
        .map(|(i, own)| adopt(&place, &propose(own, "new", &format!("輪{i}"), json!({}))))
        .collect();
    let index = place.with(&[("KBP_ACTOR", AUTOMATION), ("KBP_FOR", "index")]);
    for n in [1, 3] {
        for i in 0..n {
            let opened = &keys[(i + 1) % n];
            assert_eq!(statuses(&writers[i], &[opened]), ["ok"]);
        }
        acz.write(|w| {
            for talk in &talks[..n] {
                w["talks"][talk][0]["status"] = "unavailable".into();
            }
        });
        for talk in &talks[..n] {
            acz.log(talk, "visibility", 1);
        }
        let refs: Vec<_> = keys[..n].iter().map(String::as_str).collect();
        assert_eq!(statuses(&writers[0], &refs), vec!["unavailable"; n]);
        assert_eq!(statuses(&index, &refs), vec!["unavailable"; n]);
        let entry = capture(&writers[0], "自動の発端", &[]);
        assert_eq!(statuses(&index, &[&entry]), ["unavailable"]);
        acz.write(|w| {
            w["stale"] = true.into();
            for talk in &talks[..n] {
                w["talks"][talk][0]["status"] = Value::Null;
            }
        });
        assert_eq!(statuses(&writers[0], &refs), vec!["ok"; n]);
        assert_eq!(statuses(&index, &refs), vec!["ok"; n]);
    }
}
