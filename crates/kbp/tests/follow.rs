//! KBP-10、KBP-11、KBP-20。WMHの記録を元と根拠に使い、その後の変化を読んで反映する所と、報告と文書を索引に入れて探し、開く所を、
//! 代役のWMHで確かめる。
//!
//! この試験の実行ファイルを `wmh` の名前で置くと、代役になる。隣の `world.json` の記録と変化から答え、呼ばれ方を `asked` に残す。
//! 試験の一覧と `main` を自分で持ち、1件ずつ流せる。

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use common::example::{example, replaced, same, same_with_file};
use common::world::{self, ADMIN, AGENT, AUTOMATION, OTHER, add, clock, plan, propose};
use common::{Caller, Place, copy_folder};
use rusqlite::Connection;
use serde_json::{Value, json};

const DOC: &str = "wmh:doc/01QAP3ZZQ02A706JGGTDZR1KT1";
const FAR: &str = "wmh:doc/01QAP3ZZQ02A706JGGTDZR1KT2";
const REPORT: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCVF";
const TASK: &str = "wmh:task/01QAP4EMF01XGQQACED87M4S8Q";
const FIRST: &str = "01QAP30VM0WSGZ9J9NX2JTGCT9";
const SECOND: &str = "01QAP30VM0EQENM13ZDN1N3G4V";
const PERSON: [&str; 4] = ["--as", ADMIN, "--for", "human"];
/// 代役の返事の題。KBPのどこにも残らない
const TITLE: &str = "代役の題";

type Test = (&'static str, fn());

macro_rules! tests {
    ($($name:ident,)+) => { const TESTS: &[Test] = &[$((stringify!($name), $name as fn())),+]; };
}

tests! {
    kbp_11_pending_document,
    kbp_11_pending_busy,
    kbp_10_a_record_tightened_there_is_gone_from_the_next_reply,
    kbp_20_without_wmh_the_last_known_values_are_used_and_told,
    kbp_20_an_answer_that_cannot_be_used_changes_nothing,
    all_the_waiting_is_shared,
    without_records_wmh_is_not_called,
    people_read_without_calling_wmh,
    a_first_use_is_asked_again_when_another_reader_has_passed_the_change,
    what_changed_there_marks_what_cites_it,
    a_corrected_or_returned_report_marks_what_cites_it,
    kbp_11_marks_from_unsendable_records_do_not_show,
    a_lost_or_missing_record_is_only_a_basis,
    erased_text_is_gone_from_every_file,
    an_excerpt_that_cannot_be_checked_is_kept,
    kbp_21_pending_excerpts,
    quotes_and_excerpts_are_compared_with_the_record,
    after_a_restore_there_only_stricter_values_are_taken,
    kbp_11_what_was_erased_before_a_restore_is_gone_too,
    after_a_restore_there_nothing_unread_is_erased,
    kbp_11_after_a_restore_there_what_was_erased_or_shut_is_read_from_the_start,
    kbp_11_reading_from_the_start_is_continued_until_it_is_done,
    after_a_restore_a_reworded_summary_erases_nothing,
    after_a_restore_an_excerpt_masked_here_stays,
    an_excerpt_of_a_section_with_an_erased_heading_stays,
    kbp_10_after_a_restore_there_every_value_is_asked_at_once,
    many_records_are_read_over_several_calls,
    what_cannot_be_saved_is_refused_only_when_it_got_stricter,
    an_unconnected_space_cannot_use_records,
    a_dry_run_keeps_what_was_read_but_not_the_change,
    the_index_is_filled_by_sync_and_then_searched,
    what_is_in_the_index_is_opened_by_levels,
    opening_a_document_waiting_to_be_read_again_matches_the_example,
    what_changes_there_is_gone_or_new_in_the_next_search,
    what_is_tightened_or_erased_there_is_gone_from_the_next_search,
    a_document_that_is_no_longer_current_leaves_the_index,
    kbp_11_a_changed_task_title_is_not_returned_again,
    kbp_11_a_task_tightened_alone_takes_its_title_away,
    a_report_whose_task_cannot_be_read_again_is_not_returned,
    kbp_20_while_wmh_does_not_answer_the_copies_are_used_and_told,
    after_wmh_is_restored_nothing_is_returned_until_sync,
    a_slow_reader_does_not_bring_back_an_old_text,
    kbp_10_a_denial_learned_while_reading_again_is_not_lost,
    kbp_39_changes_there_are_told_to_everyone,
    kbp_39_what_changes_there_while_waiting_is_told_too,
    kbp_18_wmh_records_are_found_the_same_in_a_remade_index,
    kbp_10_a_new_automation_reads_everything_there_again,
    replacing_the_automation_matches_the_examples,
    only_an_administrator_there_replaces_the_automation,
    kbp_5_replacing_the_automation_is_resent_and_tried,
    kbp_11_replacing_the_automation_goes_on_when_disturbed,
    after_kbp_is_restored_the_automation_is_replaced_again,
    kbp_11_an_index_behind_a_new_automation_returns_nothing,
    kbp_11_what_was_read_while_replacing_the_automation_is_not_forgotten,
    kbp_11_what_is_known_to_have_changed_is_not_returned_while_wmh_is_away,
    kbp_11_an_index_older_than_a_known_restore_returns_nothing,
    kbp_11_an_answer_cut_midway_returns_no_old_text,
    kbp_21_an_excerpt_taken_unread_is_compared_whenever_it_was_erased,
    kbp_21_an_excerpt_taken_unread_waits_for_any_record,
    kbp_21_what_was_compared_and_kept_survives_an_older_erasure,
    kbp_11_a_first_use_after_a_restore_does_not_vouch_for_the_index,
}

fn main() -> ExitCode {
    let program = std::env::current_exe().unwrap();
    if program.file_stem().unwrap() == "wmh" {
        return stand_in(program.parent().unwrap());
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
    let line = json!(args).to_string() + "\n";
    let mut asked = fs::File::options();
    let mut asked = asked
        .create(true)
        .append(true)
        .open(folder.join("asked"))
        .unwrap();
    asked.write_all(line.as_bytes()).unwrap();
    let world: Value =
        serde_json::from_str(&fs::read_to_string(folder.join("world.json")).unwrap()).unwrap();
    let reply = answer(&world, &args);
    pause(folder, &args[0]);
    // `back` は、控えから戻った後に、初めから読む `changes`
    let back = args.iter().any(|own| own == "--type").then_some("back");
    let mode = back.and_then(|own| world["modes"][own].as_str());
    let mode = mode
        .or(world["modes"][&args[0]].as_str())
        .or(world["modes"]["all"].as_str());
    let (mode, much) = mode
        .unwrap_or("")
        .split_once(' ')
        .unwrap_or((mode.unwrap_or(""), "0"));
    let mut text = reply.to_string();
    match mode {
        "late" => std::thread::sleep(Duration::from_millis(much.parse().unwrap())),
        "crash" => return ExitCode::from(3),
        "torn" => text.truncate(text.len() / 2),
        "old" => text = text.replacen("\"0.9\"", "\"0.8\"", 1),
        "value" => text = text.replace("\"allow\"", "\"maybe\""),
        "status" => text = text.replace("\"ok\",", "\"fine\","),
        "position" => text = text.replace(FIRST, "x"),
        _ => {}
    }
    println!("{text}");
    ExitCode::from(u8::from(reply["ok"] != true))
}

/// `pause` に書かれた操作の、何番目かの答えを決めた後に、`go` が置かれるまで待つ
fn pause(folder: &Path, operation: &str) {
    let Ok(text) = fs::read_to_string(folder.join("pause")) else {
        return;
    };
    let (name, left) = text.split_once(' ').unwrap();
    let left: u32 = left.parse().unwrap();
    if name != operation {
        return;
    }
    if left > 1 {
        return fs::write(folder.join("pause"), format!("{name} {}", left - 1)).unwrap();
    }
    fs::rename(folder.join("pause"), folder.join("paused")).unwrap();
    until(|| folder.join("go").exists());
}

fn until(done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < end, "待っても進まない");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn answer(world: &Value, args: &[String]) -> Value {
    let refused = |code: &str| json!({"contract": "0.9", "ok": false, "error": {"code": code}});
    let told = |data: Value, limited: usize| {
        json!({"contract": "0.9", "ok": true, "data": data,
               "more": {"limited": limited, "withheld": 0, "next": null}})
    };
    let option = |name: &str| {
        let at = args.iter().position(|own| own == name)?;
        Some(args[at + 1].as_str())
    };
    assert_eq!(option("--for"), Some("index"));
    let by = actor(world, option("--as").unwrap());
    if by.is_null() {
        return refused("not_found");
    }
    if world["retired"] == true || by["kind"] != "automation" || by["state"] == "retired" {
        return refused("not_permitted");
    }
    if args[0] == "changes" {
        let log = world["log"].as_array().unwrap();
        let generation = world["generation"].as_str().unwrap();
        let place = |seq: usize| format!("{generation}:{seq}");
        let Some(after) = option("--after") else {
            return told(json!({"position": place(log.len()), "items": []}), 0);
        };
        let (theirs, seq) = after.split_once(':').unwrap();
        let seq: usize = seq.parse().unwrap();
        if theirs != generation || seq > log.len() {
            return refused("resync");
        }
        let limit: usize = option("--limit").unwrap().parse().unwrap();
        let kinds = option("--type").map(|own| own.split(',').collect::<Vec<_>>());
        let asked = |own: &Value| {
            kinds
                .iter()
                .all(|all| all.iter().any(|kind| own[1] == *kind))
        };
        let all: Vec<usize> = (seq..log.len()).filter(|at| asked(&log[*at])).collect();
        let some = &all[..all.len().min(limit)];
        let end = match some.len() < all.len() {
            true => some.last().unwrap() + 1,
            false => log.len(),
        };
        // どこにも送れないものの変化は、公開範囲と消去のほかは、件数だけになる
        let items = some
            .iter()
            .map(|at| &log[*at])
            .filter(|own| !own[0].is_null());
        let items = items.map(|own| json!({"ref": own[0], "type": own[1], "at": own[2]}));
        let items: Vec<Value> = items.collect();
        return told(
            json!({"position": place(end), "items": items}),
            all.len() - some.len(),
        );
    }
    if args[0] == "list" {
        let prefix = format!("wmh:{}/", args[1]);
        let states: Vec<&str> = option("--state").unwrap().split(',').collect();
        let records = world["records"].as_object().unwrap().iter();
        let items = records.filter(|(id, own)| {
            let state = own["state"].as_str().unwrap();
            id.starts_with(&prefix) && states.contains(&state) && own["ai"] != nobody()
        });
        // 2件ずつにして、続きを読ませる
        let items: Vec<Value> = items.map(|(id, _)| json!({"ref": id})).collect();
        let from: usize = option("--after").map_or(0, |own| own.parse().unwrap());
        let to = items.len().min(from + 2);
        let next = (to < items.len()).then(|| to.to_string());
        let mut own = told(json!({"items": items[from..to]}), items.len() - to);
        own["more"]["next"] = json!(next);
        return own;
    }
    let refs = args[1..].iter().skip_while(|own| *own != "index").skip(1);
    let refs = refs.take_while(|own| *own != "--space");
    let items: Vec<Value> = refs
        .map(|own| item(world, own, args[0] == "show"))
        .collect();
    assert!(items.len() <= 50);
    told(json!({"items": items}), 0)
}

/// 担当。`actors` に書いてあれば、そのとおり。いなければ `null`
fn actor(world: &Value, name: &str) -> Value {
    let kind = match name {
        ADMIN => "person",
        AUTOMATION => "automation",
        _ => "agent",
    };
    let own = world["actors"].get(name).cloned();
    own.unwrap_or_else(|| json!({"kind": kind, "admin": name == ADMIN}))
}

fn item(world: &Value, name: &str, whole: bool) -> Value {
    if name.starts_with("wmh:actor/") {
        let own = actor(world, name);
        if own.is_null() {
            return json!({"ref": name, "status": "not_found"});
        }
        let state = own["state"].as_str().unwrap_or("active");
        let mut item =
            json!({"ref": name, "status": "ok", "actor_kind": own["kind"], "state": state});
        if whole {
            item["detail"] = json!({"admin": own["admin"]});
        }
        return item;
    }
    let (id, version) = name.split_once('@').unwrap_or((name, ""));
    let own = &world["records"][id];
    let version: Option<u64> = version.parse().ok();
    if own.is_null() || version > own["newest"].as_u64() {
        return json!({"ref": name, "status": "not_found"});
    }
    if own["unavailable"] == true {
        return json!({"ref":name,"status":"unavailable"});
    }
    if own["ai"] == nobody() {
        return json!({"ref": name, "status": "withheld"});
    }
    let lost = own["lost"].as_array().into_iter().flatten();
    let lost = lost.filter(|own| own.as_u64() == version).count() > 0;
    let title = own["title"].as_str().unwrap_or(TITLE);
    let version = version.or_else(|| own["newest"].as_u64().filter(|_| whole));
    let summary = own["summary"].as_str().unwrap_or("要点");
    let mut item = json!({
        "ref": name, "status": if lost { "lost" } else { "ok" }, "title": title, "summary": summary,
        "state": own["state"], "version": version, "current_version": own["newest"],
        "ai": own["ai"], "external": own["external"], "updated_at": "2030-04-01T10:00:00.000Z",
    });
    if whole && !lost {
        item["detail"] = own["detail"].clone();
        if own["hidden"].is_array() {
            item["hidden"] = own["hidden"].clone();
        }
    }
    item
}

// ---- 場所 ----

/// 代役の世界。書き換えて、変化を足す
struct Wmh {
    folder: PathBuf,
}

/// どのプロバイダにも送れない値
fn nobody() -> Value {
    json!({"all": "deny", "except": {}})
}

fn denied(names: &[&str]) -> Value {
    let except: BTreeMap<_, _> = names.iter().map(|own| (*own, "deny")).collect();
    json!({"all": "allow", "except": except})
}

fn record(state: &str, newest: Option<u64>, body: &str) -> Value {
    json!({"state": state, "newest": newest, "ai": denied(&[]), "external": "none",
           "detail": {"body": body, "checked": "三回確かめた", "unchecked": null}})
}

impl Wmh {
    fn read(&self) -> Value {
        serde_json::from_str(&fs::read_to_string(self.folder.join("world.json")).unwrap()).unwrap()
    }

    fn write(&self, change: impl FnOnce(&mut Value)) {
        let mut own = self.read();
        change(&mut own);
        fs::write(self.folder.join("world.json"), own.to_string()).unwrap();
    }

    /// 記録の項目を変え、変化を足す
    fn set(&self, id: &str, name: &str, value: Value, kind: &str) {
        self.write(|own| {
            own["records"][id][name] = value;
            let row = json!([id, kind, clock()]);
            own["log"].as_array_mut().unwrap().push(row);
        });
    }

    fn log(&self, name: &str, kind: &str) {
        let row = json!([name, kind, clock()]);
        self.write(|own| own["log"].as_array_mut().unwrap().push(row));
    }

    /// 控えから戻る。変化は、初めからの全部を替える
    fn back(&self, generation: &str, log: Value) {
        self.write(|own| (own["generation"], own["log"]) = (generation.into(), log));
    }

    fn mode(&self, operation: &str, mode: &str) {
        self.write(|own| own["modes"][operation] = mode.into());
    }

    /// 前に見てから、呼ばれた操作の名前
    fn asked(&self) -> Vec<String> {
        let path = self.folder.join("asked");
        let text = fs::read_to_string(&path).unwrap_or_default();
        let _ = fs::remove_file(path);
        let all = text
            .lines()
            .map(|own| serde_json::from_str::<Vec<String>>(own).unwrap());
        all.map(|own| own[0].clone()).collect()
    }
}

/// 領域と、記録のある代役
fn place(wait: &str) -> (Place, Wmh) {
    let place = Place::new();
    world::connected(&place);
    world::answered(&place);
    world::joined(&place, OTHER);
    let folder = place.dir.join("bin");
    fs::create_dir_all(&folder).unwrap();
    let to = folder.join(format!("wmh{}", std::env::consts::EXE_SUFFIX));
    let from = std::env::current_exe().unwrap();
    if fs::hard_link(&from, &to).is_err() {
        fs::copy(from, &to).unwrap();
    }
    settings(&place, &to, wait);
    let records = json!({
        DOC: record("current", Some(1), "# 甲\n甲の文。\n# 乙\n乙の文。\n"),
        FAR: record("current", Some(1), "遠い文。\n"),
        REPORT: record("accepted", None, "報告の文。\n"),
        TASK: record("in_progress", Some(1), ""),
    });
    let own =
        json!({"generation": FIRST, "log": [[DOC, "created"]], "records": records, "modes": {}});
    fs::write(folder.join("world.json"), own.to_string()).unwrap();
    (place, Wmh { folder })
}

fn settings(place: &Place, wmh: &Path, wait: &str) {
    let config = place.root_of("APPDATA");
    fs::create_dir_all(&config).unwrap();
    // 鍵を待つ上限は、ふつうより長くする。変化の保存では、WMHを待つ残りまでしか待たない
    let text = format!(
        "wmh = {}\npeer_wait_seconds = {wait}\nlock_wait_seconds = 60\n",
        json!(wmh)
    );
    fs::write(config.join("kbp.toml"), text).unwrap();
}

/// 同じ代役につないだ、領域の写し
fn copied(from: &Place, wmh: &Wmh) -> Place {
    let place = Place::new();
    copy_folder(
        &from.root_of("LOCALAPPDATA"),
        &place.root_of("LOCALAPPDATA"),
    );
    fs::create_dir_all(place.dir.join("bin")).unwrap();
    let program = format!("wmh{}", std::env::consts::EXE_SUFFIX);
    settings(&place, &wmh.folder.join(program), "20");
    place
}

fn agent<'a>(place: &'a Place, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", AGENT), ("KBP_FOR", reader)])
}

fn capture(own: &Caller, body: &str, basis: &str) -> String {
    let made = own.ok("capture", &["--body", body, "--basis", basis], None);
    made["data"]["items"][0]["ref"].as_str().unwrap().into()
}

fn proof(to: &str, excerpt: Option<&str>) -> Value {
    json!([{"ref": to, "role": "裏付け", "depth": "原文と照合", "excerpt": excerpt}])
}

/// 人が採用した知識
fn known(place: &Place, mark: &str, more: Value) -> String {
    let own = place.with(&[]);
    let args = [&["--accept"][..], &PERSON].concat();
    let made = own.ok(
        "proposal add",
        &args,
        Some(&plan("new", mark, more).to_string()),
    );
    made["data"]["items"][1]["ref"].as_str().unwrap().into()
}

fn shown(own: &Caller, name: &str) -> Value {
    own.ok("show", &[name], None)["data"]["items"][0].clone()
}

fn marks(own: &Caller, name: &str) -> Value {
    shown(own, name)["detail"]["marks"].clone()
}

fn codes(own: &Value) -> Vec<&str> {
    let all = own["warnings"].as_array().unwrap().iter();
    all.map(|own| own["code"].as_str().unwrap()).collect()
}

fn rows(place: &Place, sql: &str) -> Vec<String> {
    let db = Connection::open(place.db()).unwrap();
    let mut found = db.prepare(sql).unwrap();
    let rows = found.query_map([], |row| row.get(0)).unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

const POSITION: &str = "SELECT generation || ':' || seq FROM positions";

// ---- 試験 ----

/// 値を厳しくした後の初めの操作から、それを元にした知識、抜粋、引用、変更案が、送れない相手に出ない。操作ごとに、別の写しで試す
fn kbp_10_a_record_tightened_there_is_gone_from_the_next_reply() {
    let (first, wmh) = place("20");
    let doc = format!("{DOC}@1");
    let body = format!("[Quote] 「甲の文。」（{doc}）");
    let more = json!({"basis": [doc], "evidence": proof(&doc, Some("甲の文。")), "body": body});
    let k = known(&first, "隠す", more.clone());
    let p = propose(&agent(&first, "ai:claude"), "new", "隠す案", more);
    let e = capture(&agent(&first, "ai:claude"), "隠す投入", &doc);
    let seen = agent(&first, "ai:codex")
        .ok("show", &[&k, &p, &e], None)
        .to_string();
    assert!(
        seen.contains("甲の文。") && seen.contains("隠す案"),
        "{seen}"
    );
    assert!(
        !seen.contains(TITLE)
            && !rows(&first, "SELECT body FROM texts")
                .concat()
                .contains(TITLE)
    );

    wmh.set(DOC, "ai", denied(&["codex"]), "visibility");
    let text = json!({"text": "隠すの対象と隠すの語"}).to_string();
    let similar = plan("new", "隠す", json!({})).to_string();
    let tries: [(&str, Vec<&str>, Option<&str>); 9] = [
        ("show", vec![&k, &p, &e], None),
        ("resolve", vec![&k, &p, &e], None),
        ("links", vec![&doc], None),
        ("search", vec!["隠すの本文", "--all"], None),
        ("match", vec![], Some(&text)),
        ("open", vec![&k, "--level", "2"], None),
        ("open", vec![&k, "--level", "4"], None),
        ("proposal show", vec![&p], None),
        ("proposal add", vec![], Some(&similar)),
    ];
    let id = rows(&first, "SELECT id FROM knowledge")[0].clone();
    std::thread::scope(|scope| {
        for (operation, args, input) in &tries {
            let (place, id) = (copied(&first, &wmh), &id);
            scope.spawn(move || {
                let got = agent(&place, "ai:codex")
                    .call(operation, args, *input)
                    .to_string();
                let ours = *operation == "proposal add";
                for word in ["甲の文", "隠すの題", "隠す案", "隠す投入"] {
                    let bare = word == "隠すの題" && ours;
                    assert!(bare || !got.contains(word), "{operation}: {got}");
                }
                assert!(!ours || !got.contains(id), "{got}");
            });
        }
        // 送れる相手には出て、会話の値のファイルに、新しい値が書かれる
        let place = copied(&first, &wmh);
        let k = &k;
        scope.spawn(move || {
            fs::write(
                place.dir.join("ai.jsonl"),
                "{\"ai\":{\"all\":\"allow\",\"except\":{}}}\n",
            )
            .unwrap();
            let own = agent(&place, "ai:claude").set("KBP_AI", "@ai.jsonl");
            assert!(own.ok("show", &[k], None).to_string().contains("隠すの題"));
            let file = fs::read_to_string(place.dir.join("ai.jsonl")).unwrap();
            assert!(file.lines().last().unwrap().contains("codex"), "{file}");
        });
    });
    // 緩んでも、元にしたものは、自動では戻らない
    agent(&first, "ai:codex").ok("match", &[], Some(&text));
    wmh.set(DOC, "ai", denied(&[]), "visibility");
    let got = agent(&first, "ai:codex").ok("resolve", &[&k], None);
    assert_eq!(got["data"]["items"][0]["status"], "withheld");
    let value = rows(
        &first,
        &format!("SELECT ai FROM scopes WHERE key = '{DOC}'"),
    );
    assert!(!value[0].contains("codex"), "{value:?}");
}

/// 止まっているとき、版が違うとき、担当が使えないとき：最後に確かめた値で答え、確かめた日時と一緒に知らせる。書く操作も止まらず、覚えて
/// いない記録だけを断る
fn kbp_20_without_wmh_the_last_known_values_are_used_and_told() {
    let (place, wmh) = place("20");
    let k = known(&place, "元のある", json!({"basis": [REPORT]}));
    let own = agent(&place, "ai:claude");
    own.ok("capture", &["--body", "覚える担当"], None);
    let before = rows(&place, POSITION);
    let far = format!("{FAR}@1");
    for (mode, code, refused) in [
        ("crash", "stale_source", "unavailable"),
        ("old", "product_mismatch", "unsupported"),
    ] {
        wmh.mode("all", mode);
        let got = own.ok("show", &[&k], None);
        assert_eq!(codes(&got), [code], "{got}");
        assert_eq!(got["data"]["items"][0]["status"], "ok");
        let message = got["warnings"][0]["message"].as_str().unwrap();
        assert!(message.contains("20") && message.contains('Z'), "{message}");
        assert_eq!(message.contains("WMH を更新"), mode == "old", "{message}");

        let args = ["--body", "続き", "--basis", REPORT];
        let got = own.ok("capture", &args, None);
        assert!(codes(&got).contains(&code), "{got}");
        let error = own.refused("capture", &["--body", "x", "--basis", &far], None, refused);
        assert!(!error.to_string().contains(TITLE), "{error}");
    }
    wmh.mode("all", "");
    wmh.write(|own| own["retired"] = true.into());
    assert_eq!(codes(&own.ok("show", &[&k], None)), ["stale_source"]);
    assert_eq!(rows(&place, POSITION), before);
    wmh.write(|own| own["retired"] = false.into());
    let got = own.ok("capture", &["--body", "戻った後", "--basis", &far], None);
    assert_eq!(codes(&got), [""; 0], "{got}");
}

/// 壊れた返事は、一つでも使わない。値も位置も変えず、直れば、同じ所から読む
fn kbp_20_an_answer_that_cannot_be_used_changes_nothing() {
    let (place, wmh) = place("20");
    let k = known(&place, "元のある", json!({"basis": [REPORT]}));
    let codex = agent(&place, "ai:codex");
    codex.ok("show", &[&k], None);
    let kept = "SELECT key || ai || reads FROM scopes WHERE key LIKE 'wmh:%' ORDER BY key";
    let before = [rows(&place, POSITION), rows(&place, kept)];
    wmh.set(REPORT, "ai", denied(&["codex"]), "visibility");
    for (operation, mode) in [
        ("changes", "torn"),
        ("changes", "position"),
        ("changes", "crash"),
    ] {
        wmh.mode(operation, mode);
        assert_eq!(
            codes(&codex.ok("show", &[&k], None)),
            ["stale_source"],
            "{mode}"
        );
        assert_eq!(
            [rows(&place, POSITION), rows(&place, kept)],
            before,
            "{mode}"
        );
        wmh.mode(operation, "");
    }
    // 通知を保存した1回だけ reads を増やし、古い値のまま確認待ちにする
    let waiting = "SELECT key || ai || (reads - 1) FROM scopes WHERE key LIKE 'wmh:%' AND pending ORDER BY key";
    for mode in ["torn", "value", "status", "crash"] {
        wmh.mode("show", mode);
        let got = codex.ok("show", &[&k], None);
        assert_eq!(codes(&got), ["stale_source"], "{mode}");
        assert_eq!(got["data"]["items"][0]["status"], "unavailable", "{mode}");
        assert_eq!(rows(&place, waiting), before[1], "{mode}");
    }
    assert_ne!(rows(&place, POSITION), before[0]);
    wmh.mode("show", "");
    let got = codex.ok("show", &[&k], None);
    assert_eq!(
        (codes(&got), &got["data"]["items"][0]["status"]),
        (vec![], &json!("withheld"))
    );
}

/// 遅いとき、待つのは、担当、変化、値、本文の全部を合わせて、決めた上限まで
fn all_the_waiting_is_shared() {
    let (place, wmh) = place("20");
    let k = known(&place, "元のある", json!({"basis": [REPORT]}));
    let own = agent(&place, "ai:claude");
    own.ok("capture", &["--body", "覚える担当"], None);
    let program = wmh
        .folder
        .join(format!("wmh{}", std::env::consts::EXE_SUFFIX));
    settings(&place, &program, "0.8");
    wmh.mode("all", "late 500");
    wmh.asked();
    let got = own.ok("capture", &["--body", "遅い間", "--basis", REPORT], None);
    assert!(codes(&got).contains(&"stale_source"), "{got}");
    // 担当の答えは間に合い、変化を待つ間に、残りが尽きる。本文や値は、もう尋ねない
    let asked = wmh.asked();
    assert!(asked.len() <= 2, "{asked:?}");
    assert_eq!(rows(&place, POSITION).len(), 1);
    own.ok("show", &[&k], None);
}

/// 値を覚えていない領域では、読む操作はWMHを起こさず、書く操作は担当だけを尋ねる
fn without_records_wmh_is_not_called() {
    let (place, wmh) = place("20");
    let own = agent(&place, "ai:claude");
    let e = own.ok("capture", &["--body", "元のない投入"], None);
    let e = e["data"]["items"][0]["ref"].as_str().unwrap().to_owned();
    assert_eq!(wmh.asked(), ["resolve"]);
    own.ok("show", &[&e], None);
    own.ok("search", &["投入"], None);
    assert_eq!(wmh.asked(), [""; 0]);
    capture(&own, "元のある投入", REPORT);
    assert_eq!(wmh.asked(), ["resolve", "changes", "show", "changes"]);
    own.ok("show", &[&e], None);
    assert_eq!(wmh.asked(), ["changes"]);
}

/// 人に返すときは読まない。記録を挙げた操作では、人でも読む
fn people_read_without_calling_wmh() {
    let (place, wmh) = place("20");
    let own = place.with(&[]);
    let e = [&["--body", "人の投入", "--basis", REPORT][..], &PERSON].concat();
    let e = own.ok("capture", &e, None)["data"]["items"][0]["ref"]
        .as_str()
        .unwrap()
        .to_owned();
    wmh.set(REPORT, "state", "returned".into(), "acceptance");
    wmh.asked();
    own.ok("show", &[&[&*e][..], &PERSON].concat(), None);
    assert_eq!(wmh.asked(), [""; 0]);
    own.ok(
        "capture",
        &[&["--body", "続き"][..], &PERSON].concat(),
        None,
    );
    assert_eq!(wmh.asked(), ["resolve"]);
    own.ok(
        "capture",
        &[&["--body", "続き", "--basis", REPORT][..], &PERSON].concat(),
        None,
    );
    assert!(rows(&place, POSITION)[0].ends_with(":2"));
}

/// 初めて使う記録の値を読んでから保存するまでに、その記録が厳しくなり、別の `kbp` が、まだ使っていない記録の変化として読み飛ばしても、
/// 緩い値のまま残らない
fn a_first_use_is_asked_again_when_another_reader_has_passed_the_change() {
    for used in [true, false] {
        let (place, wmh) = place("20");
        let own = agent(&place, "ai:claude");
        own.ok("capture", &["--body", "覚える担当"], None);
        // 位置があるときと、まだ何も覚えていないとき
        if used {
            capture(&own, "先の投入", REPORT);
        }
        fs::write(wmh.folder.join("pause"), "changes 2").unwrap();
        let slow = std::thread::scope(|scope| {
            let slow = scope.spawn(|| capture(&own, "遅い投入", &format!("{DOC}@1")));
            until(|| wmh.folder.join("paused").exists());
            wmh.set(DOC, "ai", denied(&["codex"]), "visibility");
            if used {
                own.ok("search", &["投入"], None);
            } else {
                capture(&own, "先の投入", REPORT);
            }
            assert!(rows(&place, POSITION)[0].ends_with(":2"));
            fs::write(wmh.folder.join("go"), "").unwrap();
            slow.join().unwrap()
        });
        let got = agent(&place, "ai:codex").ok("resolve", &[&slow], None);
        assert_eq!(got["data"]["items"][0]["status"], "withheld", "{used}");
    }
}

/// 根拠を並べた段の、返事の文
fn proofs(own: &Caller, of: &str) -> String {
    let got = own.ok("open", &[of, "--level", "4"], None);
    got["data"]["parts"].to_string()
}

fn clear(own: &Caller, of: &str) {
    own.ok("mark clear", &[of, "--reason", "見直した"], None);
}

/// 新しい版と、やめたことで、直に挙げた知識に印が付き、根拠の `now` が変わる。消した印は、同じ訳では付け直さない
fn what_changed_there_marks_what_cites_it() {
    let (place, wmh) = place("20");
    let own = agent(&place, "ai:claude");
    let (doc, task) = (format!("{DOC}@1"), format!("{TASK}@1"));
    let cites = known(
        &place,
        "文書から",
        json!({"basis": [doc], "evidence": proof(&doc, None)}),
    );
    let works = known(&place, "作業から", json!({"basis": [task]}));
    let entry = capture(&own, "挟む投入", &doc);
    let through = known(&place, "投入から", json!({"basis": [entry]}));
    assert!(proofs(&own, &cites).contains("\"same\""));

    // 訳にならない変化では、付かない
    wmh.set(TASK, "state", "done".into(), "state");
    wmh.set(DOC, "newest", 2.into(), "version");
    let item = shown(&own, &cites);
    assert_eq!(item["detail"]["marks"], json!(["source_changed"]), "{item}");
    let notes = item["detail"]["mark_notes"].as_array().unwrap();
    assert_eq!((notes.len(), &notes[0]["by"]), (1, &json!(AUTOMATION)));
    assert!(proofs(&own, &cites).contains("\"changed\""));
    assert_eq!(marks(&own, &works), json!([]));
    clear(&own, &cites);
    wmh.log(DOC, "edited");
    assert_eq!(marks(&own, &cites), json!([]));
    wmh.set(DOC, "newest", 3.into(), "version");
    wmh.set(TASK, "state", "cancelled".into(), "state");
    assert_eq!(marks(&own, &cites), json!(["source_changed"]));
    assert_eq!(marks(&own, &works), json!(["source_changed"]));
    assert_eq!(marks(&own, &through), json!([]));
}

/// 受け入れられた報告は、訂正されても、状態が変わらない。訂正した報告を送れなければ、項目の名前だけが分かる
fn a_corrected_or_returned_report_marks_what_cites_it() {
    let (place, wmh) = place("20");
    let own = agent(&place, "ai:claude");
    let told = known(&place, "報告から", json!({"evidence": proof(REPORT, None)}));
    let at = shown(&own, &told)["updated_at"].clone();
    wmh.set(REPORT, "hidden", json!(["corrected_by"]), "replaced");
    let item = shown(&own, &told);
    assert_eq!(item["detail"]["marks"], json!(["source_changed"]));
    assert_ne!(item["updated_at"], at);
    clear(&own, &told);
    wmh.write(|own| {
        own["records"][REPORT]["hidden"] = json!([]);
        own["records"][REPORT]["detail"]["corrected_by"] = REPORT.into();
    });
    wmh.log(REPORT, "link");
    assert_eq!(marks(&own, &told), json!([]));
    assert!(proofs(&own, &told).contains("\"changed\""));
    // その後、受入も取り消される
    wmh.set(REPORT, "state", "returned".into(), "acceptance");
    assert_eq!(marks(&own, &told), json!(["source_changed"]));
}

/// 送れない記録から付いた印と日時は、送れる相手にだけ見える。届かないときの知らせも、送れる記録があるときだけ
fn kbp_11_marks_from_unsendable_records_do_not_show() {
    let (place, wmh) = place("20");
    let [codex, claude] = ["ai:codex", "ai:claude"].map(|reader| agent(&place, reader));
    let k = known(&place, "見える", json!({}));
    wmh.write(|own| own["records"][DOC]["ai"] = denied(&["codex"]));
    let link = plan(
        "link",
        "",
        json!({"target": k, "evidence": proof(&format!("{DOC}@1"), None)}),
    );
    let args = [&["--accept"][..], &PERSON].concat();
    place
        .with(&[])
        .ok("proposal add", &args, Some(&link.to_string()));
    let before = shown(&codex, &k);
    for (name, value, kind, mark) in [
        ("newest", json!(2), "version", "source_changed"),
        ("lost", json!([1]), "lost", "source_lost"),
    ] {
        wmh.set(DOC, name, value, kind);
        let mut after = shown(&codex, &k);
        after["rev"] = before["rev"].clone();
        assert_eq!(after, before);
        assert!(marks(&claude, &k).to_string().contains(mark));
    }
    wmh.mode("all", "crash");
    assert_eq!(codes(&codex.ok("show", &[&k], None)), [""; 0]);
    assert_eq!(codes(&claude.ok("show", &[&k], None)), ["stale_source"]);
}

/// 失われた記録は、値が分かれば本文の元には挙げられ、根拠と引用には挙げられない。ない記録は、どちらにも挙げられない
fn a_lost_or_missing_record_is_only_a_basis() {
    let (place, wmh) = place("20");
    let own = agent(&place, "ai:claude");
    let doc = format!("{DOC}@1");
    let k = known(&place, "元のある", json!({"evidence": proof(&doc, None)}));
    wmh.set(DOC, "newest", 2.into(), "version");
    wmh.set(DOC, "lost", json!([1]), "lost");
    capture(&own, "失われた元", &doc);
    assert_eq!(marks(&own, &k), json!(["source_lost"]));
    let refused = |more: Value| {
        let input = plan("new", "新しい", more).to_string();
        own.refused("proposal add", &[], Some(&input), "not_found")
    };
    refused(json!({"evidence": proof(&doc, None)}));
    refused(json!({"basis": [doc], "body": format!("[Quote] 「甲の文。」（{doc}）")}));
    let none = "wmh:doc/01QAP3ZZQ02A706JGGTDZR1KT9@1";
    refused(json!({"basis": [none]}));
    own.refused(
        "capture",
        &["--body", "x", "--basis", none],
        None,
        "not_found",
    );
    own.refused(
        "capture",
        &["--body", "x", "--basis", &format!("{DOC}@9")],
        None,
        "not_found",
    );
    // もう挙げているものは、改訂を止めない
    let more = json!({"target": k, "evidence": [], "basis": []});
    add(&own, &[], &plan("revise", "直した", more));
}

/// 消された版の、原本にもうない抜粋は、終わった変更案と、統合で写したものも含めて消える。だれに返す文にも、次の変更の後は、どのファイルにも
/// 残らない。補足と `[Quote]` は残り、印で気づける。原本に残っている抜粋、ほかの版の抜粋、消した後の原本から写した抜粋は消えない
fn erased_text_is_gone_from_every_file() {
    let (place, wmh) = place("20");
    let own = agent(&place, "ai:claude");
    let [one, two] = [1, 2].map(|own| format!("{DOC}@{own}"));
    wmh.write(|own| {
        let body = "# 甲\n甲の文。\n丙の文。\n# 乙\n乙の文。\n";
        own["records"][DOC] = record("current", Some(2), body);
    });
    let with = |to: &str, text: &str| json!({"evidence": proof(to, Some(text))});
    let mut noted = with(&one, "甲の文。");
    noted["evidence"][0]["note"] = "残る補足".into();
    let k = known(&place, "消す", noted.clone());
    let stays = known(&place, "残す", with(&one, "乙の文。"));
    let other = known(&place, "ほかの版", with(&two, "丙の文。"));
    let p = propose(&own, "new", "案", noted);
    let quote = json!({"basis": [one], "body": format!("[Quote] 「甲の」（{one}）")});
    let quoted = known(&place, "引用", quote);
    wmh.write(|own| {
        own["records"][DOC]["detail"]["body"] = "# 甲\n［消去］\n# 乙\n乙の文。\n".into();
        let log = own["log"].as_array_mut().unwrap();
        log.push(json!([one, "redacted"]));
    });
    wmh.asked();
    assert_eq!(marks(&own, &k), json!(["source_changed"]));
    // 照らす分を先に読み、相手が戻っていないかを確かめてから、残りを尋ねる
    let asked = wmh.asked();
    assert_eq!(
        asked[..4],
        ["changes", "show", "changes", "resolve"],
        "{asked:?}"
    );
    for (of, expected) in [
        (&stays, json!(["source_changed"])),
        (&quoted, json!(["source_changed"])),
        (&other, json!([])),
    ] {
        assert_eq!(marks(&own, of), expected);
    }
    let merged = known(&place, "まとめた", json!({"replaces": [k]}));
    let person = place.with(&[]);
    for (caller, more) in [(&own, &[][..]), (&person, &PERSON[..])] {
        for of in [&k, &merged, &p] {
            for (op, level) in [
                ("show", &[][..]),
                ("open", &["--level", "4"]),
                ("proposal show", &[]),
            ] {
                if (op == "proposal show") != (of == &p) {
                    continue;
                }
                let got = caller
                    .ok(op, &[&[&**of][..], level, more].concat(), None)
                    .to_string();
                assert!(!got.contains("甲の文"), "{op} {got}");
                assert!(
                    op == "show" || got.contains("［消去］") && got.contains("残る補足"),
                    "{got}"
                );
            }
        }
        let got = caller.ok("show", &[&[&*quoted][..], more].concat(), None);
        assert!(got.to_string().contains("「甲の」"), "{got}");
        for (of, text) in [(&stays, "乙の文"), (&other, "丙の文")] {
            let args = [&[&**of, "--level", "4"][..], more].concat();
            let got = caller.ok("open", &args, None).to_string();
            assert!(got.contains(text), "{got}");
        }
    }
    let got = accept_error(&person, &p);
    assert_eq!(
        (&got["code"], &got["next"]),
        (&json!("conflict"), &json!(["proposal revise"]))
    );
    let new = json!({"evidence": proof(&format!("{one}#sec=乙"), None)});
    let new = known(&place, "写し直す", new);
    let got = own.ok("open", &[&new, "--level", "4"], None);
    assert!(got.to_string().contains("乙の文"), "{got}");
    assert_eq!(left(&place, "甲の文"), Vec::<PathBuf>::new());
    assert!(!left(&place, "丙の文").is_empty(), "道具が見つけられるか");
}

fn accept_error(own: &Caller, plan: &str) -> Value {
    let rev = own.ok("proposal show", &[&[plan][..], &PERSON].concat(), None);
    let rev = rev["data"]["rev"].to_string();
    let args = [&[plan, "--expect", &rev][..], &PERSON].concat();
    own.refused("proposal accept", &args, None, "conflict")
}

/// 領域のファイルのうち、`text` がバイトの並びとして残っているもの
fn left(place: &Place, text: &str) -> Vec<PathBuf> {
    let (mut found, mut waiting) = (Vec::new(), vec![place.root_of("LOCALAPPDATA")]);
    while let Some(folder) = waiting.pop() {
        for own in fs::read_dir(folder).unwrap() {
            let path = own.unwrap().path();
            match path.is_dir() {
                true => waiting.push(path),
                false if String::from_utf8_lossy(&fs::read(&path).unwrap()).contains(text) => {
                    found.push(path)
                }
                false => {}
            }
        }
    }
    found
}

/// 送れない、一部が伏せられた、読めない原本の抜粋は待つ。失われたもの、ないものだけを消す
fn an_excerpt_that_cannot_be_checked_is_kept() {
    let (place, wmh) = place("20");
    let own = agent(&place, "ai:claude");
    let docs: Vec<String> = (1..=6)
        .map(|no| format!("wmh:doc/01QAP3ZZQ02A706JGGTDZR1KV{no}"))
        .collect();
    let texts: Vec<String> = (1..=6).map(|no| format!("{no}つ目の文。")).collect();
    wmh.write(|own| {
        for (doc, text) in docs.iter().zip(&texts) {
            own["records"][doc] = record("current", Some(1), &format!("始め\n{text}\n"));
        }
    });
    let proofs = docs
        .iter()
        .zip(&texts)
        .map(|(doc, text)| proof(&format!("{doc}@1"), Some(text))[0].clone());
    let k = known(
        &place,
        "六つ",
        json!({"evidence": proofs.collect::<Vec<_>>()}),
    );
    let there = || {
        let bodies = rows(&place, "SELECT body FROM texts WHERE field = 'excerpt'");
        texts
            .iter()
            .map(|own| bodies.contains(own))
            .collect::<Vec<_>>()
    };
    wmh.mode("changes", "crash");
    docs.iter()
        .for_each(|own| wmh.log(&format!("{own}@1"), "redacted"));
    let before = rows(&place, POSITION);
    let got = own.ok("show", &[&k], None);
    assert_eq!(codes(&got), ["stale_source"], "{got}");
    assert_eq!((there(), rows(&place, POSITION)), (vec![true; 6], before));

    wmh.mode("changes", "");
    let other = copied(&place, &wmh);
    let world = wmh.read();
    wmh.write(|own| {
        let all = &mut own["records"];
        all[&docs[1]]["ai"] = nobody();
        all[&docs[2]]["lost"] = json!([1]);
        all[&docs[3]] = Value::Null;
        all[&docs[4]]["hidden"] = json!(["body"]);
        all[&docs[4]]["detail"]["body"] = Value::Null;
        all[&docs[5]]["detail"]["body"] = "始め\n［消去］\n".into();
    });
    own.ok("show", &[&k], None);
    assert_eq!(there(), [true, true, false, false, true, false]);

    // もう一つの領域では、原本を読む間に、相手が控えから戻る
    fs::write(wmh.folder.join("world.json"), world.to_string()).unwrap();
    fs::write(wmh.folder.join("pause"), "show 1").unwrap();
    std::thread::scope(|scope| {
        let slow = scope.spawn(|| agent(&other, "ai:claude").ok("show", &[&k], None));
        until(|| wmh.folder.join("paused").exists());
        wmh.write(|own| own["generation"] = SECOND.into());
        fs::write(wmh.folder.join("go"), "").unwrap();
        slow.join().unwrap();
    });
    let sql = "SELECT body FROM texts WHERE body = '［消去］'";
    assert_eq!(rows(&other, sql), [""; 0]);
    assert!(rows(&other, POSITION)[0].starts_with(SECOND));

    // 変化だけを読めて、原本を読めない
    wmh.log(&format!("{}@1", docs[0]), "redacted");
    wmh.mode("show", "crash");
    let got = agent(&other, "ai:claude").ok("show", &[&k], None);
    assert_eq!(codes(&got), ["stale_source"], "{got}");
    assert!(rows(&other, sql).is_empty());
    assert!(
        rows(&other, POSITION)[0].ends_with(":8"),
        "{:?}",
        rows(&other, POSITION)
    );
}

/// 引用と抜粋を、原本の示した箇所と照らす。抜粋を省けば、箇所から写す。原本を読めなければ、そのことを示す
fn quotes_and_excerpts_are_compared_with_the_record() {
    let (place, wmh) = place("20");
    let own = agent(&place, "ai:claude");
    let doc = format!("{DOC}@1");
    let check = |more: Value| {
        let got = own.ok(
            "proposal check",
            &[],
            Some(&plan("new", "照らす", more).to_string()),
        );
        let checks = got["data"]["checks"].as_array().unwrap().iter();
        let bad = checks.filter(|own| own["ok"] == false);
        let bad: Vec<String> = bad
            .map(|own| own["code"].as_str().unwrap().into())
            .collect();
        (bad, got["data"]["not_checked_at"].clone())
    };
    let quote = |text: &str, to: &str| json!({"basis": [doc, REPORT], "body": format!("[Quote] 「{text}」（{to}）")});
    for (more, good) in [
        (quote("甲の文。", &doc), true),
        (quote("甲の文。", &format!("{doc}#sec=甲")), true),
        (quote("甲の文。", &format!("{doc}#sec=乙")), false),
        (quote("乙の文。", &format!("{doc}#line=4-4")), true),
        (quote("報告の文。", REPORT), true),
        (quote("三回確かめた", REPORT), true),
        (quote("ない文", REPORT), false),
        (json!({"evidence": proof(&doc, Some("ない文"))}), false),
    ] {
        let (bad, unread) = check(more.clone());
        assert_eq!(
            (bad.is_empty(), unread),
            (good, json!({})),
            "{more} {bad:?}"
        );
    }
    let k = known(
        &place,
        "写す",
        json!({"evidence": proof(&format!("{doc}#sec=乙"), None)}),
    );
    let got = own.ok("open", &[&k, "--level", "4"], None).to_string();
    assert!(got.contains("乙の文。"), "{got}");
    capture(&own, "報告も覚える", REPORT);
    wmh.mode("show", "crash");
    let (bad, unread) = check(quote("甲の文。", &doc));
    assert_eq!((bad, unread["quote"].is_array()), (vec![], true));
}

/// WMHが控えから戻った後は、今の位置から始め直して全部を読み直し、厳しくなる向きだけを取り込む。対象ごと失われれば、印を付ける
fn after_a_restore_there_only_stricter_values_are_taken() {
    let (place, wmh) = place("20");
    let doc = format!("{DOC}@1");
    let far = format!("{FAR}@1");
    let k = known(&place, "文書から", json!({"basis": [doc]}));
    let other = known(&place, "遠くから", json!({"basis": [far]}));
    let told = known(&place, "報告から", json!({"basis": [REPORT]}));
    let codex = agent(&place, "ai:codex");
    wmh.set(DOC, "ai", denied(&["codex"]), "visibility");
    codex.ok("show", &[&k], None);
    wmh.write(|own| {
        own["generation"] = SECOND.into();
        own["log"] = json!([[DOC, "created"]]);
        own["records"][DOC]["ai"] = denied(&[]);
        own["records"][FAR]["ai"] = denied(&["codex"]);
        own["records"].as_object_mut().unwrap().remove(REPORT);
    });
    let got = codex.ok("resolve", &[&k, &other], None);
    let all = got["data"]["items"].as_array().unwrap().iter();
    assert!(
        all.map(|own| &own["status"]).all(|own| own == "withheld"),
        "{got}"
    );
    assert_eq!(codes(&got), [""; 0]);
    assert_eq!(marks(&codex, &told), json!(["source_lost"]));
    assert_eq!(rows(&place, POSITION), [format!("{SECOND}:1")]);
    let value = |of: &str| rows(&place, &format!("SELECT ai FROM scopes WHERE key = '{of}'"));
    assert!(value(DOC)[0].contains("codex"));
    // 一度不可にしてから可に戻せば、解ける
    for names in [&["codex"][..], &[]] {
        wmh.set(DOC, "ai", denied(names), "visibility");
        codex.ok("show", &[&told], None);
    }
    assert!(!value(DOC)[0].contains("codex"));
    // 同じ世代で、位置だけが前に戻っても、始め直す
    wmh.write(|own| own["log"] = json!([]));
    codex.ok("show", &[&told], None);
    assert_eq!(rows(&place, POSITION), [format!("{SECOND}:0")]);
}

/// 消した後、KBPが読む前に、WMHかKBPが控えから戻ると、消したという変化は読めない。それでも、原本にもうない抜粋だけが消え、次の変更の後は
/// どのファイルにも残らない
fn kbp_11_what_was_erased_before_a_restore_is_gone_too() {
    let (there, wmh) = place("20");
    let doc = format!("{DOC}@1");
    let with = |text: &str| json!({"evidence": proof(&doc, Some(text))});
    let k = known(&there, "消す", with("甲の文。"));
    let stays = known(&there, "残す", with("乙の文。"));
    let p = propose(&agent(&there, "ai:claude"), "new", "案", with("甲の文。"));
    let backup =
        (there.with(&[])).ok("backup create", &PERSON, None)["data"]["backup"]["id"].clone();
    let here = copied(&there, &wmh);
    let erased = json!("# 甲\n［消去］\n# 乙\n乙の文。\n");
    wmh.write(|own| own["records"][DOC]["detail"]["body"] = erased);
    wmh.log(&doc, "redacted");
    let args = [&["--backup", backup.as_str().unwrap()][..], &PERSON].concat();
    here.with(&[]).ok("backup restore", &args, None);
    for place in [&here, &there] {
        let own = agent(place, "ai:claude");
        let got = own.ok("open", &[&k, "--level", "4"], None);
        assert_eq!(codes(&got), [""; 0], "{got}");
        let got = got.to_string() + &own.ok("proposal show", &[&p], None).to_string();
        assert!(!got.contains("甲の文"), "{got}");
        assert_eq!(marks(&own, &k), json!(["source_changed"]));
        let got = own.ok("open", &[&stays, "--level", "4"], None).to_string();
        assert!(got.contains("乙の文"), "{got}");
        capture(&own, "次の変更", &doc);
        assert_eq!(left(place, "甲の文"), Vec::<PathBuf>::new());
        assert!(!left(place, "乙の文").is_empty(), "道具が見つけられるか");
        // もう一つの領域では、WMHが戻る
        wmh.write(|own| {
            own["generation"] = SECOND.into();
            own["log"] = json!([]);
        });
    }
}

/// WMHの控えの後に作ったものを、消すか、送れなくしてから、KBPが読む前に戻ると、原本はもう開けない。変化を初めから読み、消したものの抜粋は
/// 消し、送れなくしたものは、どのAIにも送らない。失われただけのもの、消した後に写したもの、原本に残るもの、KBPで伏せたものは残す
fn kbp_11_after_a_restore_there_what_was_erased_or_shut_is_read_from_the_start() {
    let (place, wmh) = place("20");
    let docs = [1, 2, 3, 4, 5, 6].map(|no| format!("wmh:doc/01QAP3ZZQ02A706JGGTDZR1KV{no}"));
    let text = |no: usize| format!("写した{no}番の文。");
    let cite = |no: usize| {
        let body = record("current", Some(1), &text(no));
        wmh.write(|own| own["records"][&docs[no]] = body);
        let more = proof(&format!("{}@1", docs[no]), Some(&text(no)));
        known(&place, &format!("知識{no}"), json!({"evidence": more}))
    };
    let mut all: Vec<String> = [0, 1, 2, 4, 5].map(cite).into();
    let between = clock();
    std::thread::sleep(Duration::from_millis(5));
    all.insert(3, cite(3));
    let person = place.with(&[]);
    let args = ["redact", "--match", "-", "--reason", "誤り", "--json"];
    person.reply("redact", &[&args[..], &PERSON].concat(), Some("した5番の"));

    let named = |no: usize, kind: &str, at: &str| json!([format!("{}@1", docs[no]), kind, at]);
    let now = &*clock();
    let mut log = [0, 4, 5].map(|no| named(no, "redacted", now)).to_vec();
    log.extend([
        named(3, "redacted", &between),
        json!([docs[1], "visibility", now]),
    ]);
    wmh.write(|own| {
        docs[..4]
            .iter()
            .for_each(|doc| own["records"][doc] = Value::Null)
    });
    wmh.back(SECOND, json!(log));
    let refs: Vec<&str> = all.iter().map(|own| &**own).collect();
    let shut = |reader: &str| {
        let got = agent(&place, reader).ok("resolve", &refs, None);
        let got = got["data"]["items"].as_array().unwrap().clone();
        let shut = got.iter().map(|own| own["status"] == "withheld");
        shut.collect::<Vec<_>>()
    };
    let only = [false, true, false, false, false, false];
    let got = agent(&place, "ai:claude").ok("changes", &[], None);
    assert_eq!(codes(&got), [""; 0], "{got}");
    assert_eq!(
        (shut("ai:claude"), shut("ai:codex")),
        (only.into(), only.into())
    );
    let kept = |no: usize| {
        let args = [&[refs[no], "--level", "4"][..], &PERSON].concat();
        let text = text(no).replace("した5番の", "［消去］");
        person.ok("open", &args, None).to_string().contains(&text)
    };
    let all_kept: Vec<bool> = (0..6).map(kept).collect();
    assert_eq!(all_kept, [false, true, true, true, true, true]);
    let own = agent(&place, "ai:claude");
    assert!(marks(&own, refs[0]).to_string().contains("source_changed"));
    for no in [4, 5] {
        assert_eq!(marks(&own, refs[no]), json!([]), "{no}");
    }
    capture(&own, "次の変更", &format!("{DOC}@1"));
    assert_eq!(left(&place, &text(0)), Vec::<PathBuf>::new());

    // 送れなくしたものが、WMHに戻っても、自動では緩まない。前に済ませたものをまた読んでも、変わらない
    let open = record("current", Some(1), &text(1));
    wmh.write(|own| own["records"][&docs[1]] = open);
    wmh.back(FIRST, json!(log));
    for _ in 0..2 {
        assert_eq!(shut("ai:claude"), only);
        wmh.log(&docs[1], "visibility");
    }
    let all_kept: Vec<bool> = (0..6).map(kept).collect();
    assert_eq!(all_kept, [false, true, true, true, true, true]);
}

/// 初めから読む変化が何回分もあり、途中で届かない、遅い、相手がまた戻る、別の `kbp` が同時に読む、原本だけを読めない、のどれでも、読み
/// 終えるまで知らせて続ける。読んだ所は残り、読めないだけの抜粋は消さない
fn kbp_11_reading_from_the_start_is_continued_until_it_is_done() {
    let (first, wmh) = place("20");
    let [gone, shut, alive] = [1, 2, 3].map(|no| format!("wmh:doc/01QAP3ZZQ02A706JGGTDZR1KV{no}"));
    let all = [&gone, &shut, &alive];
    let body = |doc: &str| format!("{}番の文。", &doc[doc.len() - 1..]);
    let more = json!({"evidence": proof(&format!("{TASK}@1"), Some("要点"))});
    known(&first, "作業", more);
    wmh.write(|own| own["records"][TASK]["summary"] = "直した文".into());
    let known = all.map(|doc| {
        wmh.write(|own| own["records"][doc] = record("current", Some(1), &body(doc)));
        let more = proof(&format!("{doc}@1"), Some(&body(doc)));
        known(&first, doc, json!({"evidence": more}))
    });
    let row = |doc: &String, kind: &str| json!([doc, kind, clock()]);
    let mut log = vec![row(&gone, "redacted")];
    log.extend((0..1000).map(|_| json!([null, "visibility", clock()])));
    log.extend([row(&alive, "redacted"), row(&shut, "visibility")]);
    wmh.write(|own| {
        for doc in [&gone, &shut] {
            own["records"][doc] = Value::Null;
        }
    });
    wmh.back(SECOND, json!(log));
    let world = wmh.read();
    let program = wmh
        .folder
        .join(format!("wmh{}", std::env::consts::EXE_SUFFIX));

    // 知らせ、読んだ所、消した抜粋の数、送れない知識
    let see = |place: &Place| {
        let refs = known.each_ref().map(|own| &**own);
        let got = agent(place, "ai:claude").ok("resolve", &refs, None);
        let items = got["data"]["items"].as_array().unwrap().iter();
        let shut: Vec<bool> = items.map(|own| own["status"] == "withheld").collect();
        // 戻ったと分かっただけで、今の位置を読めていなければ、行がない
        let back = rows(place, "SELECT ifnull(back, 'なし') || '' FROM positions");
        let back = back.concat();
        let erased = "SELECT id FROM texts WHERE field = 'excerpt' AND body = '［消去］'";
        (codes(&got).len(), back, rows(place, erased).len(), shut)
    };
    // 人には抜粋を出し、AIには出さない知識
    let held = |place: &Place| {
        let shown = |of: &String, own: &Caller, more: &[&str]| {
            let got = own.call("open", &[&[&**of, "--level", "4"][..], more].concat(), None);
            got.to_string().contains("番の文。")
        };
        let (own, person) = (agent(place, "ai:claude"), place.with(&[]));
        let held = |of| shown(of, &person, &PERSON) && !shown(of, &own, &[]);
        known.each_ref().map(held)
    };
    let done = |shuts: bool| (0, "なし".to_owned(), 1, vec![false, shuts, false]);
    let nothing = vec![false; 3];
    for case in ["down", "crash", "again", "beside", "late", "unread"] {
        fs::write(wmh.folder.join("world.json"), world.to_string()).unwrap();
        let place = copied(&first, &wmh);
        match case {
            "late" => {
                // 1回で上限の半分を過ぎるので、どれだけ混んでいても、読み終えずに、値を尋ねる方へ移る
                settings(&place, &program, "20");
                wmh.mode("back", "late 10100");
                let read = |_| {
                    let (told, back, ..) = see(&place);
                    assert!(told == 1 && back != "なし", "{told} {back}");
                    let due = "SELECT due || restored FROM scopes WHERE key GLOB 'wmh:task/*'";
                    rows(&place, due).remove(0)
                };
                // 混んでいて尋ねる時間がなければ、続きを読む。直しただけに見えても、読み終えるまでは伏せる
                let asked = (0..5).map(read).find(|own| !own.starts_with(['1', '3']));
                assert_eq!(asked.as_deref(), Some("20"));
            }
            "down" => {
                // 戻ったと答えた直後に、届かなくなる
                fs::write(wmh.folder.join("pause"), "changes 1").unwrap();
                std::thread::scope(|scope| {
                    let slow = scope.spawn(|| see(&place));
                    until(|| wmh.folder.join("paused").exists());
                    wmh.mode("changes", "crash");
                    fs::write(wmh.folder.join("go"), "").unwrap();
                    assert_eq!(slow.join().unwrap().0, 1);
                });
                assert_eq!(held(&place), [true; 3]);
                for own in ["go", "paused"] {
                    fs::remove_file(wmh.folder.join(own)).unwrap();
                }
            }
            "unread" => {
                wmh.mode("show", "crash");
                assert_eq!(see(&place), (1, "なし".into(), 0, nothing.clone()));
                // 2番は公開範囲が確認待ちなので、知識ごと伏せる
                assert_eq!(held(&place), [true; 3]);
                let ai = agent(&place, "ai:claude");
                assert_eq!(shown(&ai, &known[1])["status"], "unavailable");
            }
            _ => {
                // 初めから読む1回目の返事を決めた所で待たせる。前の2回は、戻ったことと、今の位置
                fs::write(wmh.folder.join("pause"), "changes 3").unwrap();
                std::thread::scope(|scope| {
                    let slow = scope.spawn(|| see(&place));
                    until(|| wmh.folder.join("paused").exists());
                    match case {
                        "crash" => wmh.mode("changes", "crash"),
                        "again" => wmh.back(FIRST, json!([row(&gone, "redacted")])),
                        _ => assert_eq!(see(&place), done(true)),
                    }
                    fs::write(wmh.folder.join("go"), "").unwrap();
                    let slow = slow.join().unwrap();
                    match case {
                        "crash" => assert_eq!(slow, (1, "200".into(), 0, nothing.clone())),
                        _ => assert_eq!(slow, done(case != "again"), "{case}"),
                    }
                    assert!(case != "crash" || held(&place) == [true; 3]);
                });
                for own in ["go", "paused"] {
                    fs::remove_file(wmh.folder.join(own)).unwrap();
                }
            }
        }
        wmh.write(|own| own["modes"] = json!({}));
        settings(&place, &program, "20");
        assert_eq!(see(&place), done(case != "again"), "{case}");
        assert_eq!(held(&place), [false, case != "again", false], "{case}");
    }
}

/// 六つの文書の文を一つずつ写した知識を作り、どの原本からもその文を消して、WMHを控えから戻す
fn six() -> (Place, Wmh, Vec<String>) {
    let (place, wmh) = place("20");
    let docs = (1..=6).map(|no| format!("wmh:doc/01QAP3ZZQ02A706JGGTDZR1KV{no}"));
    let docs: Vec<String> = docs.collect();
    let put = |doc: &str, body: &str| {
        wmh.write(|own| own["records"][doc] = record("current", Some(1), body));
    };
    docs.iter().for_each(|doc| put(doc, "写した文。"));
    let all = docs
        .iter()
        .map(|doc| proof(&format!("{doc}@1"), Some("写した文。"))[0].clone());
    known(&place, "六つ", json!({"evidence": all.collect::<Vec<_>>()}));
    docs.iter().for_each(|doc| put(doc, "［消去］"));
    wmh.write(|own| own["generation"] = SECOND.into());
    (place, wmh, docs)
}

/// AIとして読み、知らせと、消していない抜粋の数を返す
fn kept(place: &Place) -> (Vec<String>, usize) {
    let got = agent(place, "ai:claude").ok("changes", &[], None);
    let told = codes(&got).into_iter().map(String::from).collect();
    let sql = "SELECT id FROM texts WHERE body = '写した文。'";
    (told, rows(place, sql).len())
}

/// 戻った後に、原本を読めないか、確かめ切れなければ、一つも消さない。消すと戻せないので、一度に全部を失わないようにする。続きを読めば済むものは
/// 知らせて次に尋ね、失われたか送れないものは、変化があるまで尋ねない
fn after_a_restore_there_nothing_unread_is_erased() {
    let (first, wmh, docs) = six();
    let world = wmh.read();
    let program = wmh
        .folder
        .join(format!("wmh{}", std::env::consts::EXE_SUFFIX));
    let late = ["stale_source".to_owned()];
    for case in "late 9000,torn,crash,again,cut,lost,ai,hidden,gone".split(',') {
        fs::write(wmh.folder.join("world.json"), world.to_string()).unwrap();
        let place = copied(&first, &wmh);
        let value = match case {
            "lost" => json!([1]),
            "ai" => nobody(),
            "hidden" => json!(["body"]),
            "gone" => Value::Null,
            "again" | "cut" => {
                // 読む間に、もう一度戻って届かなくなるか、読んだ後の確かめだけが届かない
                let again = case == "again";
                fs::write(wmh.folder.join("pause"), "show 1").unwrap();
                std::thread::scope(|scope| {
                    let slow = scope.spawn(|| kept(&place));
                    until(|| wmh.folder.join("paused").exists());
                    wmh.write(|own| own["generation"] = if again { FIRST } else { SECOND }.into());
                    wmh.mode(if again { "show" } else { "changes" }, "crash");
                    fs::write(wmh.folder.join("go"), "").unwrap();
                    assert_eq!(slow.join().unwrap(), (late.to_vec(), 6), "{case}");
                });
                let clear = |own| fs::remove_file(wmh.folder.join(own)).unwrap();
                ["go", "paused"].into_iter().for_each(clear);
                json!(0)
            }
            mode => {
                settings(&place, &program, "3");
                wmh.mode("show", mode);
                json!(0)
            }
        };
        if value == json!(0) {
            assert_eq!(kept(&place), (late.to_vec(), 6), "{case}");
            // 読めるようになれば、変化がなくても、次に続きを尋ねる
            wmh.write(|own| own["modes"] = json!({}));
            settings(&place, &program, "20");
            assert_eq!(kept(&place), (vec![], 0), "{case}");
            continue;
        }
        wmh.write(|own| {
            for doc in &docs {
                match case {
                    "gone" => own["records"][doc] = Value::Null,
                    name => own["records"][doc][name] = value.clone(),
                }
            }
        });
        assert_eq!(kept(&place), (vec![], 6), "{case}");
        wmh.asked();
        kept(&place);
        assert_eq!(wmh.asked(), ["changes"], "{case}");
        // 読めるように戻れば、どれかの変化を知ったときに照らす。値も、ふつうの読み直しと同じに緩む
        fs::write(wmh.folder.join("world.json"), world.to_string()).unwrap();
        wmh.log(FAR, "state");
        assert_eq!(kept(&place), (vec![], 0), "{case}");
        let denied = "SELECT key FROM scopes WHERE their_ai GLOB '*deny*'";
        assert_eq!(rows(&place, denied), [""; 0], "{case}");
    }
}

/// 題と要点は、版を増やさずに直せる。控えから戻った後、直しただけなら、写した抜粋を消さず、照らし終えたものとする。消した跡があれば消す。
/// 版ごとに本文のある文書では、跡がなくても消す。消したと知らされたときは、跡がなくても消す
fn after_a_restore_a_reworded_summary_erases_nothing() {
    let (first, wmh) = place("20");
    let of = |kind: &str| format!("wmh:{kind}/01QAP3ZZQ02A706JGGTDZR1KV1");
    let short: Vec<String> = ["task", "question", "goal", "artifact"].map(of).into();
    let doc = of("doc");
    let put = |id: &String, title: &str, summary: &str, body: &str| {
        let mut new = record("current", Some(1), body);
        (new["title"], new["summary"]) = (title.into(), summary.into());
        wmh.write(|own| own["records"][id] = new);
    };
    short.iter().for_each(|id| put(id, "題", "写した文。", ""));
    put(&short[1], "写した文。", "要点", "");
    put(&doc, "文書", "要点", "写した文。");
    let all = short.iter().chain([&doc]);
    let all = all.map(|id| proof(&format!("{id}@1"), Some("写した文。"))[0].clone());
    known(&first, "五つ", json!({"evidence": all.collect::<Vec<_>>()}));

    wmh.write(|own| own["generation"] = SECOND.into());
    for (title, summary, left) in [
        ("直した題", "直した要点", 4),
        ("題", "［消去］を直す", 0),
        ("［消去］の題", "要点", 0),
    ] {
        let place = copied(&first, &wmh);
        short.iter().for_each(|id| put(id, title, summary, ""));
        put(&doc, "文書", "要点", "書き直した文。");
        assert_eq!(kept(&place), (vec![], left), "{title}");
        // 変化があっても、もう照らさない
        wmh.log(FAR, "state");
        wmh.asked();
        assert_eq!(kept(&place), (vec![], left), "{title}");
        assert_eq!(wmh.asked(), ["changes"], "{title}");
        wmh.log(&format!("{}@1", short[0]), "redacted");
        assert_eq!(kept(&place).1, left.max(1) - 1, "{title}");
        wmh.write(|own| own["log"] = json!([]));
    }
}

/// KBPで一部を伏せた抜粋は、残りの文がどれも今の原本にあれば、どちらが控えから戻っても残し、印も付けない。一つでもなければ、全体を消す
fn after_a_restore_an_excerpt_masked_here_stays() {
    let (first, wmh) = place("20");
    let (doc, text) = (format!("{DOC}@1"), "鍵は架空77で、灯台の話。");
    let masked = "鍵は［消去］で、灯台の話。";
    let put = |body: &str| wmh.write(|own| own["records"][DOC]["detail"]["body"] = body.into());
    put(text);
    let k = known(&first, "鍵", json!({"evidence": proof(&doc, Some(text))}));
    let person = first.with(&[]);
    let args = ["redact", "--match", "-", "--reason", "誤り", "--json"];
    person.reply("redact", &[&args[..], &PERSON].concat(), Some("架空77"));
    let backup = person.ok("backup create", &PERSON, None)["data"]["backup"]["id"].clone();
    let back = [&["--backup", backup.as_str().unwrap()][..], &PERSON].concat();
    let see = |place: &Place| {
        let marks = marks(&agent(place, "ai:claude"), &k) == json!(["source_changed"]);
        let sql = "SELECT body FROM texts WHERE field = 'excerpt'";
        (rows(place, sql).concat(), marks)
    };
    for (body, left) in [
        (text, masked),
        (masked, masked),
        ("鍵は［消去］", "［消去］"),
    ] {
        put(body);
        let [here, there] = [(); 2].map(|()| copied(&first, &wmh));
        here.with(&[]).ok("backup restore", &back, None);
        for (place, generation) in [(&here, SECOND), (&there, FIRST)] {
            assert_eq!(see(place), (left.into(), left != masked), "{body}");
            wmh.write(|own| own["generation"] = generation.into());
        }
    }
    // 消したと知らされたときは、残しても印を付ける
    wmh.write(|own| own["log"] = json!([[DOC, "created"], [&doc, "redacted"]]));
    put(text);
    assert_eq!(see(&first), (masked.into(), true));
}

/// 節を指す抜粋は、見出しの文字がKBPか原本で消されて節を選べなくなっても、残りの文が文書のどこかにあれば残す。なければ、全体を消す
fn an_excerpt_of_a_section_with_an_erased_heading_stays() {
    let (first, wmh) = place("20");
    let put = |head: &str, text: &str| {
        let body = format!("# 灯台\n\n## {head}\n\n{text}\n\n## 次\n\n別の話\n");
        wmh.write(|own| own["records"][DOC]["detail"]["body"] = body.into());
    };
    let (head, text) = ("架空77の節", "架空77は北。\n\n窓口は南。");
    let (hidden, gone) = ("［消去］の節", "［消去］は北。\n\n窓口は南。");
    put(head, text);
    let spot = format!("{DOC}@1#sec={head}");
    for own in ["架空77は北。", "窓口は南。"] {
        known(&first, own, json!({"evidence": proof(&spot, Some(own))}));
    }
    let place = copied(&first, &wmh);
    let args = ["redact", "--match", "-", "--reason", "誤り", "--json"];
    let args = [&args[..], &PERSON].concat();
    place.with(&[]).reply("redact", &args, Some("架空77"));
    let see = |from: &Place| {
        let place = copied(from, &wmh);
        agent(&place, "ai:claude").ok("changes", &[], None);
        rows(
            &place,
            "SELECT body FROM texts WHERE field = 'excerpt' ORDER BY body",
        )
    };
    let told = json!([[DOC, "created"], [format!("{DOC}@1"), "redacted"]]);
    for (generation, log) in [(SECOND, json!([])), (FIRST, told)] {
        wmh.write(|own| (own["generation"], own["log"]) = (generation.into(), log));
        put(head, text);
        assert_eq!(see(&place), ["窓口は南。", "［消去］は北。"]);
        put(hidden, gone);
        assert_eq!(see(&place), ["窓口は南。", "［消去］は北。"]);
        assert_eq!(see(&first), ["窓口は南。", "［消去］"]);
        put(hidden, "ほかの話");
        assert_eq!(see(&place), ["［消去］"; 2]);
    }
}

/// 控えから戻った後、一度に照らす上限を超えた分も、値だけは初めに尋ねる。変わったと知らされたものも同じ。値を確かめ終えたものを、何度も
/// 全部は尋ねない
fn kbp_10_after_a_restore_there_every_value_is_asked_at_once() {
    let (place, wmh) = place("60");
    let ids = (0..610).map(|own| format!("wmh:doc/01QAP3ZZQ02A706JGGTDZR{own:04}"));
    let ids: Vec<String> = ids.collect();
    wmh.write(|own| {
        for id in &ids {
            own["records"][id] = record("current", Some(1), "写した文。");
        }
    });
    let cited = |some: &[String]| {
        let all = some.iter();
        let all = all.map(|id| proof(&format!("{id}@1"), Some("写した文。"))[0].clone());
        let more = json!({"evidence": all.collect::<Vec<_>>()});
        known(&place, &format!("元{}", some[0]), more)
    };
    ids[..608].chunks(50).for_each(|some| _ = cited(some));
    let [first, second] = [608, 609].map(|no| cited(&ids[no..=no]));
    let own = agent(&place, "ai:claude");
    let status = |of: &str| {
        let got = own.ok("resolve", &[of], None);
        let status = got["data"]["items"][0]["status"].clone();
        (status, codes(&got).contains(&"stale_source"))
    };
    let calls = |resolve, show| {
        let all = [("changes", 1), ("resolve", resolve), ("show", show)];
        let all = all.into_iter().chain([("changes", 1)]);
        all.flat_map(|own| vec![own.0; own.1]).collect::<Vec<_>>()
    };
    wmh.write(|own| {
        own["records"][&ids[608]]["ai"] = denied(&["claude"]);
        own["generation"] = SECOND.into();
        own["log"] = json!([]);
    });
    assert_eq!(status(&first), (json!("withheld"), true));
    wmh.asked();
    assert_eq!(status(&second), (json!("ok"), true));
    assert_eq!(wmh.asked(), calls(4, 4));
    wmh.set(&ids[609], "ai", denied(&["claude"]), "visibility");
    assert_eq!(status(&second), (json!("withheld"), true));
    assert_eq!(status(&second), (json!("withheld"), false));
    wmh.asked();
    assert_eq!(kept(&place), (vec![], 610));
    assert_eq!(wmh.asked(), ["changes"]);
}

/// 一度に読み切れなければ、残りを次の操作で続ける。終わるまで知らせる。変化がなくなれば、位置だけを見る
fn many_records_are_read_over_several_calls() {
    let (place, wmh) = place("20");
    let ids: Vec<String> = (0..120)
        .map(|own| format!("wmh:doc/01QAP3ZZQ02A706JGGTDZR{own:04}"))
        .collect();
    wmh.write(|own| {
        for id in &ids {
            own["records"][id] = record("current", Some(1), "文。\n");
        }
    });
    let own = agent(&place, "ai:claude");
    for some in ids.chunks(50) {
        let basis = some
            .iter()
            .flat_map(|own| ["--basis".to_owned(), format!("{own}@1")]);
        let args: Vec<String> = ["--body".into(), "まとめて".into()]
            .into_iter()
            .chain(basis)
            .collect();
        own.ok(
            "capture",
            &args.iter().map(|own| &**own).collect::<Vec<_>>(),
            None,
        );
    }
    wmh.write(|own| {
        for id in &ids {
            own["records"][id]["ai"] = denied(&["codex"]);
            own["log"]
                .as_array_mut()
                .unwrap()
                .push(json!([id, "visibility"]));
            own["log"]
                .as_array_mut()
                .unwrap()
                .push(json!([null, "state"]));
        }
        own["modes"]["resolve"] = "late 1500".into();
    });
    let program = wmh
        .folder
        .join(format!("wmh{}", std::env::consts::EXE_SUFFIX));
    settings(&place, &program, "4");
    let left = || {
        let sql = "SELECT CAST(count(*) AS TEXT) FROM scopes WHERE due = 1";
        rows(&place, sql)[0].parse::<usize>().unwrap()
    };
    let got = own.ok("entry list", &[], None);
    assert!(codes(&got).contains(&"stale_source"), "{got}");
    // 変化は読み終えたので、位置は進み、尋ね切れなかった分だけが残る
    assert!(left() > 0);
    assert!(rows(&place, POSITION)[0].ends_with(":241"));
    wmh.mode("resolve", "");
    settings(&place, &program, "20");
    own.ok("entry list", &[], None);
    assert_eq!(left(), 0);
    wmh.asked();
    let got = own.ok("entry list", &[], None);
    assert!(!codes(&got).contains(&"stale_source"), "{got}");
    assert_eq!(wmh.asked(), ["changes"]);
}

/// 鍵を取れないとき、厳しくなったと分かっていれば断り、ほかの変化なら、今の値で答える。位置は進めない
fn what_cannot_be_saved_is_refused_only_when_it_got_stricter() {
    let (place, wmh) = place("20");
    let k = known(&place, "元のある", json!({"basis": [REPORT]}));
    let own = agent(&place, "ai:claude");
    own.ok("show", &[&k], None);
    let program = wmh
        .folder
        .join(format!("wmh{}", std::env::consts::EXE_SUFFIX));
    settings(&place, &program, "2");
    let before = rows(&place, POSITION);
    let lock = place.db().with_file_name("lock");
    let lock = fs::File::options().write(true).open(lock).unwrap();
    lock.lock().unwrap();
    wmh.set(REPORT, "state", "returned".into(), "acceptance");
    let start = Instant::now();
    assert_eq!(marks(&own, &k), json!([]));
    assert!(
        start.elapsed() < Duration::from_secs(30),
        "{:?}",
        start.elapsed()
    );
    wmh.set(REPORT, "ai", denied(&["codex"]), "visibility");
    own.refused("show", &[&k], None, "busy");
    assert_eq!(rows(&place, POSITION), before);
    lock.unlock().unwrap();
    assert_eq!(marks(&own, &k), json!(["scope", "source_changed"]));
}

fn an_unconnected_space_cannot_use_records() {
    let (first, wmh) = place("20");
    let place = Place::new();
    fs::create_dir_all(place.dir.join("bin")).unwrap();
    settings(
        &place,
        &wmh.folder
            .join(format!("wmh{}", std::env::consts::EXE_SUFFIX)),
        "20",
    );
    place.init();
    let name = format!("name:{}", common::OWNER);
    let args = [
        "--body", "x", "--basis", REPORT, "--as", &name, "--for", "human",
    ];
    let error = place
        .with(&[])
        .refused("capture", &args, None, "unsupported");
    assert_eq!(error["next"], json!(["actor link"]));
    assert_eq!(wmh.asked(), [""; 0]);
    drop(first);
}

/// 試すだけでも、読んだ変化は残す。挙げた記録は、残さない
fn a_dry_run_keeps_what_was_read_but_not_the_change() {
    let (place, wmh) = place("20");
    let k = known(&place, "元のある", json!({"basis": [REPORT]}));
    wmh.set(REPORT, "ai", denied(&["codex"]), "visibility");
    let own = agent(&place, "ai:claude");
    let far = format!("{FAR}@1");
    own.ok(
        "capture",
        &["--body", "試す", "--basis", &far, "--dry-run"],
        None,
    );
    assert!(rows(&place, POSITION)[0].ends_with(":2"));
    let keys = rows(&place, "SELECT key FROM scopes WHERE key LIKE 'wmh:%'");
    assert_eq!(keys, [REPORT]);
    let value = rows(&place, &format!("SELECT ai FROM scopes WHERE key = '{k}'"));
    assert!(value[0].contains("codex"), "{value:?}");
}

// ---- 索引に入れる ----

const FAILED: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCV1";
const DONE: &str = "wmh:report/01QAP85N20TS9V05PV3PMFBCV2";

/// 受け入れた報告、失敗の記録、有効な文書を一つずつと、入れないものがある領域。どれにも「林檎」がある
fn library() -> (Place, Wmh) {
    let (place, wmh) = place("20");
    wmh.write(|own| {
        let report = |state: &str, title: &str, result: &str| {
            let mut own = record(state, None, "林檎の本文。\n");
            own["title"] = title.into();
            own["detail"]["task"] = format!("{TASK}@1").into();
            own["detail"]["result"] = result.into();
            own
        };
        let records = &mut own["records"];
        records[REPORT] = report("accepted", "表題甲", "succeeded");
        records[FAILED] = report("recorded", "表題乙", "failed");
        records[DONE] = report("recorded", "表題丙", "succeeded");
        records[DOC] = record("current", Some(1), "# 甲\n林檎の甲。\n# 乙\n林檎の乙。\n");
        records[DOC]["title"] = "林檎の文書".into();
        records[FAR] = record("draft", Some(1), "林檎の下書き。\n");
    });
    (place, wmh)
}

/// 変化は届いたが、文書を読み直せない。会話の値も変わらない。
fn opening_a_document_waiting_to_be_read_again_matches_the_example() {
    let (place, wmh) = library();
    wmh.write(|own| own["records"][DOC]["newest"] = 2.into());
    synced(&place);
    wmh.log(DOC, "edited");
    wmh.mode("show", "crash");
    let wanted = example("open.reread-pending");
    let ids = [("wmh:doc/01QAP5DRJ0PYFMEZVD8D8HC5AV", DOC)];
    same_with_file(&place.with(&[]), &replaced(&wanted, &ids));
}

fn synced(place: &Place) -> Value {
    place.with(&[]).ok("sync", &PERSON, None)["data"]["items"][0].clone()
}

/// 「林檎」で探した、文書の欄
fn found(own: &Caller) -> (Vec<Value>, Value) {
    let got = own.ok("search", &["林檎"], None);
    let items = got["data"]["documents"]["items"].as_array().unwrap();
    (items.clone(), got)
}

fn titles(own: &Caller) -> Vec<String> {
    let all = found(own).0.into_iter();
    let mut all: Vec<String> = all
        .map(|own| own["title"].as_str().unwrap().into())
        .collect();
    all.sort_unstable();
    all
}

fn the_index_is_filled_by_sync_and_then_searched() {
    let (place, wmh) = library();
    let own = agent(&place, "ai:claude");
    own.ok("capture", &["--body", "覚える担当"], None);
    wmh.asked();
    // まだ読んでいなければ、WMHを呼ばずに知らせる
    let (items, got) = found(&own);
    assert_eq!(
        (items.len(), codes(&got)),
        (0, vec!["index_stale"]),
        "{got}"
    );
    assert_eq!(wmh.asked(), [""; 0]);

    let row = synced(&place);
    assert_eq!(
        (&row["name"], &row["result"], &row["added"]),
        (&json!("WMH"), &json!("read"), &json!(3)),
        "{row}"
    );
    let row = own.ok("sync", &["WMH"], None)["data"]["items"][0].clone();
    for name in ["result", "added", "removed", "removed_names", "skipped"] {
        assert_eq!(row[name], Value::Null, "{name}: {row}");
    }
    let all = ["林檎の文書", "表題乙", "表題甲"];
    assert_eq!(titles(&own), all);
    let count = |args: &[&str]| {
        let got = own.ok("search", &[&["林檎"], args].concat(), None);
        got["data"]["documents"]["items"].as_array().unwrap().len()
    };
    assert_eq!(
        [
            count(&["--class", "report"]),
            count(&["--class", "document"]),
            count(&["--collection", "WMH"]),
            count(&["--class", "design"]),
        ],
        [2, 1, 3, 0]
    );
    wmh.asked();
    assert_eq!(titles(&own), all);
    // 変化がなければ、尋ね直さない。覚えている記録の変化と、索引の変化を読むだけ
    assert!(wmh.asked().iter().all(|own| own == "changes"));
}

fn what_is_in_the_index_is_opened_by_levels() {
    let (place, _wmh) = library();
    synced(&place);
    let own = agent(&place, "ai:claude");
    let open =
        |to: &str, level: &str| own.ok("open", &[to, "--level", level], None)["data"].clone();
    let toc = open(REPORT, "2");
    let toc: Vec<_> = toc["parts"][0]["items"]
        .as_array()
        .unwrap()
        .iter()
        .collect();
    let toc: Vec<_> = toc.iter().map(|own| own["heading"].clone()).collect();
    assert_eq!(toc, [json!("本文"), json!("確かめたこと")]);
    let got = open(&format!("{REPORT}#sec=確かめたこと"), "3");
    assert_eq!(got["parts"][0]["text"], "三回確かめた");
    assert_eq!(got["next"][0]["label"], "原本（WMH）");
    let got = open(&format!("{DOC}@1"), "5");
    assert_eq!(
        (&got["owner"]["ref"], &got["parts"]),
        (&json!(format!("{DOC}@1")), &json!([]))
    );
    assert_eq!(open(DOC, "1")["heading"]["collection"], "WMH");
    for to in [format!("{FAR}@1"), DONE.into(), format!("{DOC}@2")] {
        let error = own.refused("open", &[&to], None, "not_found");
        assert!(error["message"].as_str().unwrap().contains("版") == to.ends_with("@2"));
    }

    // つないでいない領域には、WMHの行も、名前もない
    let alone = Place::new();
    alone.init();
    let person = alone.with(&[]);
    let name = format!("name:{}", common::OWNER);
    let by = ["--as", &name, "--for", "human"];
    let got = person.ok("sync", &by, None);
    assert_eq!(got["data"]["items"], json!([]));
    let args = [&["林檎", "--collection", "WMH"][..], &by].concat();
    person.refused("search", &args, None, "not_found");
}

/// WMHで変わったものは、次の返事から、ないか、新しい文になる
fn what_changes_there_is_gone_or_new_in_the_next_search() {
    let (place, wmh) = library();
    synced(&place);
    let own = agent(&place, "ai:claude");
    assert_eq!(titles(&own), ["林檎の文書", "表題乙", "表題甲"]);

    wmh.set(REPORT, "state", "returned".into(), "acceptance");
    assert_eq!(titles(&own), ["林檎の文書", "表題乙"]);
    own.refused("open", &[REPORT], None, "not_found");
    wmh.set(FAILED, "state", "corrected".into(), "replaced");
    assert_eq!(titles(&own), ["林檎の文書"]);
    wmh.set(REPORT, "state", "accepted".into(), "acceptance");
    assert_eq!(titles(&own), ["林檎の文書", "表題甲"]);

    wmh.write(|own| own["records"][DOC]["newest"] = 2.into());
    wmh.set(
        DOC,
        "detail",
        json!({"body": "林檎の第二版。\n"}),
        "version",
    );
    let (items, _) = found(&own);
    let doc = items.iter().find(|own| own["class"] == "document").unwrap();
    assert_eq!(doc["ref"], format!("{DOC}@2"));
    assert_eq!(doc["hit"]["excerpt"], "林檎の第二版。");
    let error = own.refused("open", &[&format!("{DOC}@1")], None, "not_found");
    assert_eq!(error["refs"], json!([format!("{DOC}@2")]));
}

fn what_is_tightened_or_erased_there_is_gone_from_the_next_search() {
    let (place, wmh) = library();
    synced(&place);
    let own = agent(&place, "ai:claude");
    let codex = agent(&place, "ai:codex");
    wmh.set(FAILED, "state", "corrected".into(), "replaced");
    wmh.set(DOC, "ai", denied(&["codex"]), "visibility");
    assert_eq!(titles(&codex), ["表題甲"]);
    codex.refused("open", &[DOC], None, "withheld");
    assert_eq!(titles(&own), ["林檎の文書", "表題甲"]);
    wmh.set(DOC, "ai", denied(&[]), "visibility");
    wmh.set(
        DOC,
        "detail",
        json!({"body": "［消去］林檎。\n"}),
        "redacted",
    );
    assert!(!found(&own).1.to_string().contains("林檎の甲"));
}

fn a_document_that_is_no_longer_current_leaves_the_index() {
    let (place, wmh) = library();
    synced(&place);
    let own = agent(&place, "ai:claude");
    wmh.set(FAILED, "state", "corrected".into(), "replaced");
    for state in ["rejected", "current", "replaced"] {
        wmh.set(DOC, "state", state.into(), "state");
        let kept = state == "current";
        assert_eq!(titles(&own).len(), 1 + usize::from(kept), "{state}");
    }
    wmh.set(REPORT, "ai", nobody(), "visibility");
    assert_eq!(titles(&own), [""; 0]);
    own.refused("open", &[REPORT], None, "withheld");
    // 索引にも、文が残らない
    let index = place.db().with_file_name("index.sqlite3");
    let db = Connection::open(index).unwrap();
    let sql = "SELECT count(*) FROM wmh_records";
    let left: i64 = db.query_row(sql, [], |row| row.get(0)).unwrap();
    assert_eq!(left, 0);
}

/// 作業の題を変えて、作業の変化だけを残す。報告の題は、作業の題
fn retitled(wmh: &Wmh, title: &str, kind: &str) {
    wmh.write(|own| own["records"][REPORT]["title"] = title.into());
    wmh.log(&format!("{TASK}@2"), kind);
}

/// 探しても開いても、`title` で、`old` は出ない
fn titled(own: &Caller, title: &str, old: &str) {
    let got = found(own).1.to_string();
    assert!(got.contains(title) && !got.contains(old), "{got}");
    let got = own.ok("open", &[REPORT, "--level", "1"], None);
    assert_eq!(got["data"]["heading"]["title"], title);
}

/// 作業だけが変わっても、前の題を返さない
fn kbp_11_a_changed_task_title_is_not_returned_again() {
    let (place, wmh) = library();
    synced(&place);
    let own = agent(&place, "ai:claude");
    retitled(&wmh, "直した題", "edited");
    titled(&own, "直した題", "表題甲");
    retitled(&wmh, "［消去］", "redacted");
    titled(&own, "［消去］", "直した題");
}

/// 作業だけを codex に不可にすると、報告の値は変わらず、題が「報告」になる
fn kbp_11_a_task_tightened_alone_takes_its_title_away() {
    let (place, wmh) = library();
    synced(&place);
    let codex = agent(&place, "ai:codex");
    assert!(found(&codex).1.to_string().contains("表題甲"));
    retitled(&wmh, "報告", "visibility");
    titled(&codex, "報告", "表題甲");
}

/// 作業が変わったと分かって読み直せなければ、前の題の報告は返さない
fn a_report_whose_task_cannot_be_read_again_is_not_returned() {
    let (place, wmh) = library();
    synced(&place);
    let own = agent(&place, "ai:claude");
    wmh.write(|own| own["records"][REPORT]["title"] = "次の題".into());
    wmh.log(&format!("{TASK}@2"), "edited");
    wmh.mode("show", "crash");
    // 同じ作業の題を借りる二つの報告が、どちらも返らない
    assert_eq!(titles(&own), ["林檎の文書"]);
    assert_eq!(codes(&found(&own).1), ["stale_source", "index_stale"]);
    own.refused("open", &[REPORT], None, "unavailable");
    wmh.mode("show", "");
    let got = found(&own).1.to_string();
    assert!(got.contains("次の題") && !got.contains("表題甲"), "{got}");
}

fn kbp_20_while_wmh_does_not_answer_the_copies_are_used_and_told() {
    let (place, wmh) = library();
    for name in [REPORT, FAILED, DOC] {
        wmh.write(|own| own["records"][name]["ai"] = denied(&["codex"]));
    }
    synced(&place);
    let own = agent(&place, "ai:claude");
    let codex = agent(&place, "ai:codex");
    let before = found(&own).1;
    let program = wmh
        .folder
        .join(format!("wmh{}", std::env::consts::EXE_SUFFIX));
    for (mode, wait) in [("crash", "20"), ("late 5000", "1")] {
        settings(&place, &program, wait);
        wmh.mode("all", mode);
        let got = found(&own).1;
        assert_eq!(got["data"], before["data"], "{mode}");
        assert!(codes(&got).contains(&"stale_source"), "{got}");
        // 送れる記録がない相手には、知らせない
        let got = found(&codex).1;
        assert_eq!(got["warnings"], json!([]), "{mode}");
        assert_eq!(got["data"]["documents"]["items"], json!([]));
        let got = own.ok("open", &[REPORT], None);
        assert!(codes(&got).contains(&"stale_source"), "{got}");
    }
    // 人には、送れる記録がなくても知らせる
    wmh.mode("all", "crash");
    let row = place.with(&[]).ok("sync", &PERSON, None);
    assert_eq!(codes(&row), ["collection_unreadable"], "{row}");
    assert_eq!(row["data"]["items"][0]["result"], "unreadable");
}

fn after_wmh_is_restored_nothing_is_returned_until_sync() {
    let (place, wmh) = library();
    synced(&place);
    let own = agent(&place, "ai:claude");
    assert_eq!(titles(&own).len(), 3);
    wmh.write(|own| {
        own["generation"] = SECOND.into();
        own["log"] = json!([]);
        own["records"].as_object_mut().unwrap().remove(REPORT);
        own["records"][DOC]["detail"]["body"] = "戻した林檎。\n".into();
    });
    let (items, got) = found(&own);
    assert!(items.is_empty(), "{got}");
    assert!(codes(&got).contains(&"index_stale"), "{got}");
    own.refused("open", &[FAILED], None, "unavailable");
    let row = synced(&place);
    assert_eq!(
        (&row["changed"], &row["removed"]),
        (&json!(1), &json!(1)),
        "{row}"
    );
    assert_eq!(titles(&own), ["林檎の文書", "表題乙"]);
    assert!(found(&own).1.to_string().contains("戻した林檎"));
    // 全部を読み直しても、同じ
    let got = place
        .with(&[])
        .ok("sync", &[&["--rebuild"][..], &PERSON].concat(), None);
    assert_eq!(got["data"]["items"][0]["result"], "unchanged", "{got}");
    assert_eq!(titles(&own), ["林檎の文書", "表題乙"]);
}

/// 読んでいる間にほかが探しても、古い文は、返らず、残らない
fn a_slow_reader_does_not_bring_back_an_old_text() {
    let (place, wmh) = library();
    synced(&place);
    let own = agent(&place, "ai:claude");
    let version = |n: u64, body: &str| {
        wmh.write(|own| own["records"][DOC]["newest"] = n.into());
        wmh.set(DOC, "detail", json!({"body": body}), "version");
    };
    version(2, "林檎の第二版。\n");
    fs::write(wmh.folder.join("pause"), "show 1").unwrap();
    std::thread::scope(|scope| {
        let slow = scope.spawn(|| found(&own));
        until(|| wmh.folder.join("paused").exists());
        version(3, "林檎の第三版。\n");
        // 索引に当てられないので、変わったものは返さない
        let got = found(&own).1.to_string();
        assert!(
            !got.contains("第二版") && !got.contains("林檎の甲"),
            "{got}"
        );
        assert!(got.contains("表題甲"), "{got}");
        fs::write(wmh.folder.join("go"), "").unwrap();
        slow.join().unwrap();
    });
    assert!(found(&own).1.to_string().contains("第三版"));
}

/// KBP-10。索引の読み直しのために相手に尋ねている間に、ほかの `kbp` が不可を知っても、遅れて返る側は渡さない
fn kbp_10_a_denial_learned_while_reading_again_is_not_lost() {
    let (place, wmh) = library();
    synced(&place);
    let own = agent(&place, "ai:codex");
    wmh.write(|own| own["records"][DOC]["newest"] = 2.into());
    wmh.set(
        DOC,
        "detail",
        json!({"body": "林檎の第二版。\n"}),
        "version",
    );
    fs::write(wmh.folder.join("pause"), "resolve 1").unwrap();
    let kept = |got: &str| !got.contains("第二版") && !got.contains("林檎の甲");
    std::thread::scope(|scope| {
        let slow = scope.spawn(|| found(&own).1.to_string());
        until(|| wmh.folder.join("paused").exists());
        wmh.set(DOC, "ai", denied(&["codex"]), "visibility");
        let got = found(&own).1.to_string();
        assert!(kept(&got), "{got}");
        fs::write(wmh.folder.join("go"), "").unwrap();
        let late = slow.join().unwrap();
        assert!(kept(&late), "{late}");
    });
    let got = found(&own).1.to_string();
    assert!(kept(&got), "{got}");
}

/// `changes` だけは、`index` と人に返すときも、先に変化を読んで伝える。届かなければ、最後に確かめた値で答えて知らせる
fn kbp_39_changes_there_are_told_to_everyone() {
    let (first, wmh) = place("20");
    let k = known(&first, "元のある", json!({"basis": [REPORT]}));
    let from = rows(
        &first,
        "SELECT generation || ':' || (SELECT max(seq) FROM events) FROM meta",
    );
    let from = &from[0];
    wmh.set(REPORT, "ai", denied(&["codex"]), "visibility");
    wmh.asked();
    place_as(&first, AUTOMATION, "index").ok("show", &[&k], None);
    assert_eq!(wmh.asked(), [""; 0]);
    let args = ["--after", from];
    for reader in ["index", "human", "ai:claude", "ai:codex"] {
        let place = copied(&first, &wmh);
        let (own, args) = match reader {
            "index" => (place_as(&place, AUTOMATION, "index"), args.to_vec()),
            "human" => (place.with(&[]), [&args[..], &PERSON].concat()),
            _ => (agent(&place, reader), args.to_vec()),
        };
        let got = own.ok("changes", &args, None);
        assert_eq!(wmh.asked()[0], "changes", "{reader}");
        let refs: Vec<_> = refs_of(&got);
        // 送れなくなった相手には、変更案と知識の2件とも、件数だけ
        match reader {
            "ai:codex" => assert_eq!((refs.len(), &got["more"]["withheld"]), (0, &json!(2))),
            _ => assert!(refs.len() == 2 && refs.contains(&k), "{reader} {got}"),
        }
    }
    // 位置だけを尋ねても、読んだ後の位置を返す
    let got = place_as(&first, AUTOMATION, "index").ok("changes", &[], None);
    let now = rows(&first, "SELECT max(seq) || '' FROM events");
    let position = got["data"]["position"].as_str().unwrap();
    assert!(position.ends_with(&format!(":{}", now[0])) && position != from);

    wmh.mode("all", "crash");
    let got = place_as(&first, AUTOMATION, "index").ok("changes", &["--after", position], None);
    assert_eq!(
        (refs_of(&got).len(), codes(&got)),
        (0, vec!["stale_source"])
    );
}

fn place_as<'a>(place: &'a Place, who: &str, reader: &str) -> Caller<'a> {
    place.with(&[("KBP_ACTOR", who), ("KBP_FOR", reader)])
}

fn refs_of(own: &Value) -> Vec<String> {
    let all = own["data"]["items"].as_array().unwrap().iter();
    all.map(|own| own["ref"].as_str().unwrap().into()).collect()
}

/// 待つ間に相手で変わったことも、答える前に読む。初めに届かなくても、待つ間に戻れば、古いとは知らせない
fn kbp_39_what_changes_there_while_waiting_is_told_too() {
    let (place, wmh) = place("20");
    let k = known(&place, "元のある", json!({"basis": [REPORT]}));
    let e = capture(&agent(&place, "ai:claude"), "投入", REPORT);
    let own = place_as(&place, AUTOMATION, "index");
    let from = own.ok("changes", &[], None)["data"]["position"].clone();
    wmh.mode("all", "crash");
    wmh.asked();
    std::thread::scope(|scope| {
        let args = ["--after", from.as_str().unwrap(), "--wait", "60"];
        let waiting = scope.spawn(move || own.ok("changes", &args, None));
        // 読んで消すと、代役が書く前に消して、待ち続けることがある
        until(|| wmh.folder.join("asked").exists());
        wmh.mode("all", "");
        wmh.set(REPORT, "ai", denied(&["codex"]), "visibility");
        // 人の操作では、変化を読まない
        let args = [
            &[&*e, "--ai", "allow,agy=deny", "--reason", "狭める"][..],
            &PERSON,
        ]
        .concat();
        place.with(&[]).ok("visibility", &args, None);
        let got = waiting.join().unwrap();
        let refs = refs_of(&got);
        assert!(refs[0] == e && refs.contains(&k), "{got}");
        assert_eq!(codes(&got), [""; 0]);
    });
}

/// KBP-18。索引のファイルを消して作り直しても、WMHの記録は、同じ検索の結果になる
fn kbp_18_wmh_records_are_found_the_same_in_a_remade_index() {
    let (place, _wmh) = library();
    synced(&place);
    let own = agent(&place, "ai:claude");
    let mut before = found(&own).1["data"].take();
    assert_eq!(titles(&own).len(), 3);
    fs::remove_file(place.db().with_file_name("index.sqlite3")).unwrap();
    assert_eq!(titles(&own), Vec::<String>::new());
    synced(&place);
    let mut again = found(&own).1["data"].take();
    again["indexed_at"] = before["indexed_at"].take();
    before["indexed_at"] = again["indexed_at"].clone();
    assert_eq!(again, before);
}

/// WMHを、答えないか（真）、答えるものにする
fn away(wmh: &Wmh, own: bool) {
    let modes = if own {
        json!({"all": "crash"})
    } else {
        json!({})
    };
    wmh.write(|own| own["modes"] = modes);
}

/// 変わったとDBが読み終えた記録は、ほかの操作が読んで、索引がまだ知らなくても、索引が読み直すまで、だれにも返さない。挙がっていない記録は、
/// 届かなくても返す
fn kbp_11_what_is_known_to_have_changed_is_not_returned_while_wmh_is_away() {
    let (first, wmh) = library();
    synced(&first);
    let world = wmh.read();
    let all = ["林檎の文書", "表題乙", "表題甲"];
    let erased = json!({"body": "［消去］林檎。\n"});
    let retitled = [all[0], all[1], "［消去］"];
    // 変わる記録、その項目、変化の種類。届かない間に残るものと、また届いた後に出るもの
    type Case<'a> = (
        &'a str,
        &'a str,
        Value,
        &'a str,
        &'a [&'a str],
        &'a [&'a str],
    );
    let cases: [Case; 5] = [
        (DOC, "detail", erased.clone(), "redacted", &all[1..], &all),
        (
            DOC,
            "state",
            json!("replaced"),
            "replaced",
            &all[1..],
            &all[1..],
        ),
        (
            REPORT,
            "state",
            json!("returned"),
            "acceptance",
            &all[..2],
            &all[..2],
        ),
        // 作業だけが挙がっても、題を借りている報告は、どちらも返さない
        (
            REPORT,
            "title",
            json!("［消去］"),
            "redacted",
            &all[..1],
            &retitled,
        ),
        (FAR, "detail", erased, "version", &all, &all),
    ];
    for (name, item, value, kind, left, after) in cases {
        fs::write(wmh.folder.join("world.json"), world.to_string()).unwrap();
        let place = copied(&first, &wmh);
        let own = agent(&place, "ai:claude");
        wmh.write(|own| own["records"][name][item] = value);
        wmh.log(if item == "title" { TASK } else { name }, kind);
        own.ok("changes", &[], None);
        away(&wmh, true);
        let (person, index) = (place.with(&[]), place_as(&place, AUTOMATION, "index"));
        for (reader, args) in [(&own, &[][..]), (&index, &[]), (&person, &PERSON)] {
            let got = reader.ok("search", &[&["林檎"], args].concat(), None);
            let items = got["data"]["documents"]["items"].to_string();
            let shown = all.iter().copied().filter(|own| items.contains(own));
            assert_eq!(shown.collect::<Vec<_>>(), left, "{name} {kind}");
            assert_eq!(
                codes(&got).contains(&"index_stale"),
                left.len() < 3,
                "{got}"
            );
            assert!(codes(&got).contains(&"stale_source"), "{got}");
            for (to, title) in [DOC, FAILED, REPORT].iter().zip(all) {
                let got = reader.call("open", &[&[*to, "--level", "1"], args].concat(), None);
                assert_eq!(got["ok"], left.contains(&title), "{got}");
                assert!(
                    got["ok"] == true || got["error"]["code"] == "unavailable",
                    "{got}"
                );
            }
            // 索引にないものは、届かなくても、ない
            reader.refused("open", &[&[DONE], args].concat(), None, "not_found");
        }
        away(&wmh, false);
        assert_eq!(titles(&own), after, "{name} {kind}");
        // 索引を消して作り直した後も、読み終えたものは、届かなくても返る
        fs::remove_file(place.db().with_file_name("index.sqlite3")).unwrap();
        synced(&place);
        away(&wmh, true);
        assert_eq!(titles(&own), after, "{name} {kind}");
    }

    // 送れない記録だけが待つなら、待っていることは知らせない。索引が変化を読んでから、読み直せなかったときも同じ
    fs::write(wmh.folder.join("world.json"), world.to_string()).unwrap();
    wmh.set(DOC, "ai", denied(&["codex"]), "visibility");
    let [claude, codex] = ["ai:claude", "ai:codex"].map(|own| agent(&first, own));
    assert_eq!(titles(&codex), all[1..]);
    wmh.log(DOC, "redacted");
    codex.ok("changes", &[], None);
    for operation in ["all", "show"] {
        away(&wmh, false);
        wmh.mode(operation, "crash");
        codex.refused("open", &[DOC], None, "withheld");
        for (own, told) in [(&codex, false), (&claude, true)] {
            let got = found(own).1;
            assert_eq!(codes(&got).contains(&"index_stale"), told, "{got}");
        }
    }
}

/// 相手が戻ったか、KBPが戻って、どこまで読んだかが分からなければ、索引が今の相手から読むまで、どれも返さない。読めば、また届かなくなっても返す
fn kbp_11_an_index_older_than_a_known_restore_returns_nothing() {
    let (first, wmh) = library();
    synced(&first);
    // 戻る前に挙がったことは、戻った後の通し番号とは比べない
    (0..9).for_each(|_| wmh.log(FAILED, "edited"));
    assert_eq!(titles(&agent(&first, "ai:claude")).len(), 3);
    let made = first.with(&[]).ok("backup create", &PERSON, None);
    let backup = made["data"]["backup"]["id"].as_str().unwrap();
    let args = [&["--backup", backup][..], &PERSON].concat();
    let world = wmh.read();
    for (case, left) in [("lost", 2), ("kept", 3), ("kbp", 3), ("kbp read", 3)] {
        fs::write(wmh.folder.join("world.json"), world.to_string()).unwrap();
        let place = copied(&first, &wmh);
        let own = agent(&place, "ai:claude");
        wmh.write(|own| own["records"][DOC]["detail"]["body"] = "［消去］林檎。\n".into());
        if case.starts_with("kbp") {
            wmh.log(DOC, "redacted");
            own.ok("changes", &[], None);
            place.with(&[]).ok("backup restore", &args, None);
        } else {
            wmh.back(SECOND, json!([[DOC, "redacted", clock()]]));
        }
        if case == "lost" {
            wmh.write(|own| drop(own["records"].as_object_mut().unwrap().remove(DOC)));
        }
        if case != "kbp" {
            own.ok("changes", &[], None);
        }
        away(&wmh, true);
        let (items, got) = found(&own);
        assert!(items.is_empty(), "{case} {got}");
        assert!(codes(&got).contains(&"index_stale"), "{case} {got}");
        own.refused("open", &[FAILED], None, "unavailable");
        away(&wmh, false);
        // KBPだけが戻ったなら、続きを読めば足りる。相手が戻ったなら、並べ直す
        if !case.starts_with("kbp") {
            synced(&place);
        }
        for down in [false, true] {
            away(&wmh, down);
            let (items, got) = found(&own);
            assert_eq!(items.len(), left, "{case} {got}");
            assert!(!got.to_string().contains("林檎の甲"), "{case} {got}");
        }
    }
}

/// 答えの途中で届かなくなっても、それまでに知ったことが効く。何回目の `changes` の後でも、消した文は出ない
fn kbp_11_an_answer_cut_midway_returns_no_old_text() {
    let (first, wmh) = library();
    synced(&first);
    let world = wmh.read();
    for (restored, time) in [
        (false, 1),
        (false, 2),
        (false, 3),
        (true, 1),
        (true, 2),
        (true, 4),
    ] {
        fs::write(wmh.folder.join("world.json"), world.to_string()).unwrap();
        let place = copied(&first, &wmh);
        wmh.write(|own| own["records"][DOC]["detail"]["body"] = "［消去］林檎。\n".into());
        match restored {
            true => wmh.back(SECOND, json!([[DOC, "redacted", clock()]])),
            false => wmh.log(DOC, "redacted"),
        }
        fs::write(wmh.folder.join("pause"), format!("changes {time}")).unwrap();
        let got = std::thread::scope(|scope| {
            let slow = scope.spawn(|| found(&agent(&place, "ai:claude")).1.to_string());
            until(|| wmh.folder.join("paused").exists());
            away(&wmh, true);
            fs::write(wmh.folder.join("go"), "").unwrap();
            slow.join().unwrap()
        });
        let shown = ["林檎の甲", "表題甲"].map(|own| got.contains(own));
        assert_eq!(shown, [false, !restored], "{restored} {time} {got}");
        let clear = |own| fs::remove_file(wmh.folder.join(own)).unwrap();
        ["go", "paused"].into_iter().for_each(clear);
    }
}

/// WMHに届かない間に渡された抜粋は、原本と照らせていないので、消したことを読んだのが前でも後でも、届くようになれば照らす。照らして写したものは、
/// 消した後に写したものなら残る
fn kbp_21_an_excerpt_taken_unread_is_compared_whenever_it_was_erased() {
    let (first, wmh) = place("20");
    let doc = format!("{DOC}@1");
    let with = |text: &str| json!({"evidence": proof(&doc, Some(text))});
    let old = known(&first, "元", with("甲の文。"));
    let world = wmh.read();
    for case in ["unread", "known", "back", "back known", "copied"] {
        fs::write(wmh.folder.join("world.json"), world.to_string()).unwrap();
        let place = copied(&first, &wmh);
        let (own, person) = (agent(&place, "ai:claude"), place.with(&[]));
        let erased = json!("# 甲\n［消去］\n# 乙\n乙の文。\n");
        wmh.write(|own| own["records"][DOC]["detail"]["body"] = erased);
        let log = json!([[doc, "redacted", clock()]]);
        std::thread::sleep(Duration::from_millis(5));
        let stays = known(&place, "後で写した", with("乙の文。"));
        if case.contains("known") || case == "unread" {
            wmh.log(&doc, "redacted");
        }
        if !["unread", "known"].contains(&case) {
            wmh.back(SECOND, log);
            wmh.write(|own| own["records"][DOC] = Value::Null);
        }
        // 写す場合は、消したことは読んだが、まだ照らせていない
        wmh.mode("show", if case == "copied" { "crash" } else { "" });
        if case.contains("known") || case == "copied" {
            own.ok("changes", &[], None);
        }
        away(&wmh, true);
        let p = match case {
            "copied" => known(&place, "写し", json!({"replaces": [old]})),
            _ => propose(&own, "new", "案", with("甲の文。")),
        };
        let see = |own: &Caller, more: &[&str]| {
            let args = [&[&*p, "--level", "4"], more].concat();
            let rows = own.call("open", &args, None).to_string();
            rows + &own
                .call("proposal show", &[&args[..1], more].concat(), None)
                .to_string()
        };
        // 照らすまで、人にだけ見せる
        assert!(see(&person, &PERSON).contains("甲の文"), "{case}");
        assert!(!see(&own, &[]).contains("甲の文"), "{case}");
        away(&wmh, false);
        let got = see(&own, &[]) + &see(&person, &PERSON);
        assert!(!got.contains("甲の文"), "{case} {got}");
        own.ok("capture", &["--body", "次の変更"], None);
        assert_eq!(left(&place, "甲の文"), Vec::<PathBuf>::new(), "{case}");
        assert!(proofs(&own, &stays).contains("乙の文"), "{case}");
    }
}

/// 照らせないまま受けた抜粋は、消したことを読んでいない記録のものでも、照らすまで人にだけ見せ、届けば照らす。原本にあるものは、また出て、
/// その後は届かなくても出る。原本を開けないだけなら、消さずに待つ
fn kbp_21_an_excerpt_taken_unread_waits_for_any_record() {
    let (first, wmh) = place("20");
    let world = wmh.read();
    for case in ["cited", "indexed", "lost", "task"] {
        fs::write(wmh.folder.join("world.json"), world.to_string()).unwrap();
        let place = copied(&first, &wmh);
        let (of, kept) = match case {
            "task" => (format!("{TASK}@1"), "要点"),
            _ => (format!("{DOC}@1"), "乙の文。"),
        };
        // KBPがこの記録を覚える前に、消しておく
        wmh.write(|own| own["records"][DOC]["detail"]["body"] = "［消去］\n乙の文。\n".into());
        wmh.log(DOC, "redacted");
        match case {
            "indexed" => drop(synced(&place)),
            _ => drop(known(&place, "先に", json!({"basis": [of]}))),
        }
        let (person, codex) = (place.with(&[]), place_as(&place, OTHER, "ai:codex"));
        let index = place_as(&place, AUTOMATION, "index");
        codex.ok("changes", &[], None);
        away(&wmh, true);
        let with = |text: &str| json!({"evidence": proof(&of, Some(text))});
        let gone = propose(&codex, "new", "消した文の案", with("甲の文。"));
        let right = propose(&codex, "new", "正しい案", with(kept));
        // 消した文と、原本にある文が、AI、`index`、人に出るか
        let see = |shown: [bool; 2], to_person: [bool; 2]| {
            for (own, args, shown) in [
                (&codex, &[][..], shown),
                (&index, &[], shown),
                (&person, &PERSON, to_person),
            ] {
                let got = [(&gone, "甲の文。"), (&right, kept)].map(|(of, text)| {
                    let got = own.ok("proposal show", &[&[&**of], args].concat(), None);
                    got["data"].to_string().contains(&format!("\"{text}\""))
                });
                assert_eq!(got, shown, "{case}");
            }
        };
        see([false; 2], [true; 2]);
        if case == "lost" {
            let held = wmh.read()["records"][DOC].clone();
            wmh.write(|own| own["records"][DOC] = Value::Null);
            away(&wmh, false);
            see([false; 2], [true; 2]);
            wmh.write(|own| own["records"][DOC] = held);
            wmh.log(DOC, "state");
        }
        away(&wmh, false);
        see([false, true], [false, true]);
        // 届かない間に採用しても、根拠を写しても、照らし終えた抜粋を、また伏せることはない
        away(&wmh, true);
        let args = [&[&*right, "--expect", "1"][..], &PERSON].concat();
        let made = person.ok("proposal accept", &args, None)["data"]["items"][1]["ref"].take();
        let made = made.as_str().unwrap();
        assert!(proofs(&codex, made).contains(kept), "{case}");
        let copy = known(&place, "統合", json!({"replaces": [made]}));
        assert!(proofs(&codex, &copy).contains(kept), "{case}");
    }
}

/// WMHの記録を覚えていない控えにKBPを戻し、索引だけが残った後、記録を初めて使っても、索引が手前の変化を読んだことにはならない
fn kbp_11_a_first_use_after_a_restore_does_not_vouch_for_the_index() {
    let (place, wmh) = library();
    let (own, person) = (agent(&place, "ai:claude"), place.with(&[]));
    let made = person.ok("backup create", &PERSON, None);
    let backup = made["data"]["backup"]["id"].as_str().unwrap();
    synced(&place);
    let args = [&["--backup", backup][..], &PERSON].concat();
    person.ok("backup restore", &args, None);
    let erased = json!({"body": "［消去］林檎。\n"});
    wmh.set(DOC, "detail", erased, "redacted");
    capture(&own, "投入", &format!("{DOC}@1"));
    away(&wmh, true);
    assert_eq!(titles(&own), [""; 0]);
    own.refused("open", &[DOC], None, "unavailable");
    for down in [false, true] {
        away(&wmh, down);
        let (items, got) = found(&own);
        assert!(
            items.len() == 3 && !got.to_string().contains("林檎の甲"),
            "{got}"
        );
    }
}

// ---- 自動処理の担当の付け替え ----

/// WMHが控えから戻った後に作った担当と、KBPの知らない管理者
const NEXT: &str = "wmh:actor/01QAP3BV6033TKGKARQJRVQ85W";
const THIRD: &str = "wmh:actor/01QAP3G1A0NEXTAVT0MAT10N02";
const BOSS: &str = "wmh:actor/01QAP3FGC033DJHY4GZRWFNGQX";

fn replace(place: &Place, to: &str, me: &str, more: &[&str]) -> Value {
    let args = ["--actor", to, "--as", me, "--for", "human"];
    let args = [&args[..], more].concat();
    place.with(&[]).call("actor automation", &args, None)
}

fn replacing_the_automation_matches_the_examples() {
    let alone = Place::new();
    alone.init();
    let wanted = example("actor-automation.not-connected");
    same(
        &alone.with(&[]),
        &replaced(&wanted, &[("利用者", common::OWNER)]),
    );

    // 二つの成功例は、それぞれ新しい担当を初めて覚える。
    for name in ["actor-automation.ok", "actor-automation.other-admin"] {
        let (place, wmh) = place("20");
        used(&place);
        before_automation(&wmh);
        wmh.write(|own| own["actors"][BOSS] = json!({"kind": "person", "admin": true}));
        same(&place.with(&[]), &example(name));
        assert_eq!(state(&place), [NEXT, &format!("{SECOND}:2")]);
    }

    let (place, wmh) = place("20");
    before_automation(&wmh);
    wmh.write(|own| {
        let actors = &mut own["actors"];
        actors["wmh:actor/01QAP3HAZ0GXF8B26JGK3VNXZK"] = json!({"kind": "person", "admin": false});
        actors["wmh:actor/01QAP3DNS0CE1B7K482G9BEYZW"] = Value::Null;
    });
    for name in [
        "actor-automation.needs-person",
        "actor-automation.not-admin",
        "actor-automation.not-automation",
        "actor-automation.unknown",
    ] {
        same(&place.with(&[]), &example(name));
    }
}

/// 三つの記録を使った知識。DOCからは、抜粋も写す
fn used(place: &Place) -> [String; 3] {
    let quoted = json!({"evidence": proof(&format!("{DOC}@1"), Some("甲の文。"))});
    let far = json!({"basis": [format!("{FAR}@1")]});
    let report = json!({"basis": [REPORT]});
    [("抜粋", quoted), ("遠い", far), ("報告", report)].map(|own| known(place, own.0, own.1))
}

/// 担当 `AUTOMATION` ができる前の控えに戻り、`NEXT` と `THIRD` を作る。戻す前に、DOCの文を消し、FARを codex に送れなくしてあった
fn before_automation(wmh: &Wmh) {
    let doc = json!([format!("{DOC}@1"), "redacted", clock()]);
    wmh.back(SECOND, json!([doc, [FAR, "visibility", clock()]]));
    let next = json!({"kind": "automation", "admin": false});
    wmh.write(|own| {
        own["actors"] = json!({AUTOMATION: null, NEXT: next, THIRD: next});
        own["records"][DOC]["detail"]["body"] = "［消去］".into();
        own["records"][FAR]["ai"] = denied(&["codex"]);
    });
}

/// codex に送れる知識、AIと人に見える抜粋（どちらも1が真）、知らせ
fn sees(place: &Place, all: &[String; 3]) -> String {
    let refs = all.each_ref().map(|own| &**own);
    let got = agent(place, "ai:codex").ok("resolve", &refs, None);
    let sent = [0, 1, 2].map(|at| u8::from(got["data"]["items"][at]["status"] == "ok"));
    let shown = |own: Caller, more: &[&str]| {
        let args = [&[refs[0], "--level", "4"][..], more].concat();
        let got = own.ok("open", &args, None).to_string();
        u8::from(got.contains("甲の文。"))
    };
    let (ai, person) = (agent(place, "ai:claude"), place.with(&[]));
    let shown = [shown(ai, &[]), shown(person, &PERSON)];
    format!("{sent:?} {shown:?} {}", codes(&got).join(" "))
}

/// 今の自動処理の担当と、WMHの読んだ所
fn state(place: &Place) -> [String; 2] {
    let automation = "SELECT 'wmh:actor/' || automation FROM meta";
    let back = "SELECT generation || ':' || seq || ifnull(' ' || back, '') FROM positions";
    [automation, back].map(|sql| rows(place, sql).remove(0))
}

/// 担当ができる前の控えにWMHが戻っても、付け替えれば、厳しくしたことと消したことが、その操作の中で伝わる。世代が同じでも読み直し、緩めない
fn kbp_10_a_new_automation_reads_everything_there_again() {
    let (place, wmh) = place("20");
    let all = used(&place);
    before_automation(&wmh);
    assert_eq!(sees(&place, &all), "[1, 1, 1] [1, 1] stale_source");
    let actors = "SELECT id || kind || standing || checked_at || op_id FROM actors";
    let before = rows(&place, actors);
    wmh.asked();
    let got = replace(&place, NEXT, ADMIN, &[]);
    let item = json!({"ref": NEXT, "state": "active", "version": null, "rev": null, "made": true});
    assert_eq!(got["data"]["items"], json!([item]));
    assert_eq!(got["warnings"], json!([]));
    assert_eq!(wmh.asked()[..3], ["show", "changes", "changes"]);
    assert_eq!(state(&place), [NEXT, &format!("{SECOND}:2")]);
    // 前の担当の行は、そのまま残る。今確かめた人の日時だけが進む
    let after = rows(&place, actors);
    let same = before.iter().filter(|own| after.contains(own)).count();
    assert_eq!((after.len(), same), (before.len() + 1, before.len() - 1));
    assert_eq!(sees(&place, &all), "[1, 0, 1] [0, 0] ");
    let listed = place.with(&[]).ok("actor list", &[], None);
    let mut listed = listed["data"]["items"].as_array().unwrap().iter();
    assert!(listed.all(|own| (own["automation"] == true) == (own["ref"] == NEXT)));

    // 知らせのない変化。今と同じ担当を渡しても読み直し、厳しくする方だけを取り込む
    wmh.write(|own| {
        own["records"][REPORT]["ai"] = denied(&["codex"]);
        own["records"][FAR]["ai"] = denied(&[]);
    });
    assert_eq!(sees(&place, &all), "[1, 0, 1] [0, 0] ");
    let got = replace(&place, NEXT, ADMIN, &[]);
    assert_eq!(got["data"]["items"][0]["made"], false);
    assert_eq!(sees(&place, &all), "[1, 0, 0] [0, 0] ");

    // 同じ控えにもう一度戻ると、付け替えた担当もいなくなる。いる担当に付け替えれば、また伝わる
    let doc = json!([DOC, "visibility", clock()]);
    wmh.back(FIRST, json!([doc]));
    wmh.write(|own| {
        own["actors"][NEXT] = Value::Null;
        own["records"][DOC]["ai"] = denied(&["codex"]);
    });
    assert_eq!(sees(&place, &all), "[1, 0, 0] [0, 0] stale_source");
    let got = replace(&place, NEXT, ADMIN, &[]);
    assert_eq!(got["error"]["code"], "not_found");
    assert_eq!(replace(&place, THIRD, ADMIN, &[])["warnings"], json!([]));
    assert_eq!(state(&place), [THIRD, &format!("{FIRST}:1")]);
    assert_eq!(sees(&place, &all), "[0, 0, 0] [0, 0] ");

    // 覚えている記録がなければ、読んだ所も残さない。後から初めて使える
    let (place, wmh) = self::place("20");
    before_automation(&wmh);
    assert_eq!(replace(&place, NEXT, ADMIN, &[])["ok"], true);
    wmh.log(FAR, "created");
    known(&place, "初めて", json!({"basis": [REPORT]}));
}

/// 断る組と、KBPの初めの管理者でない、WMHの管理者
fn only_an_administrator_there_replaces_the_automation() {
    let (place, wmh) = place("20");
    used(&place);
    before_automation(&wmh);
    let actor = |kind: &str, admin: Value, state: &str| json!({"kind": kind, "admin": admin, "state": state});
    let boss = actor("person", json!(true), "active");
    wmh.write(|own| own["actors"][BOSS] = boss.clone());
    let (before, world) = (state(&place), wmh.read());
    for (own, given, code) in [
        ("crash", Value::Null, "unavailable"),
        ("old", Value::Null, "unsupported"),
        (NEXT, Value::Null, "not_found"),
        (NEXT, actor("agent", json!(true), "active"), "invalid_input"),
        (NEXT, boss, "invalid_input"),
        (
            NEXT,
            actor("automation", json!(false), "retired"),
            "invalid_input",
        ),
        // 操作する人
        ("", Value::Null, "not_found"),
        ("", actor("person", json!(false), "active"), "not_permitted"),
        ("", actor("person", json!(null), "active"), "unavailable"),
        ("", actor("person", json!(true), "retired"), "not_permitted"),
    ] {
        // KBPの知っている人でも、知らない人でも、同じに断る
        for me in [ADMIN, BOSS] {
            wmh.write(|now| match own {
                "crash" | "old" => now["modes"]["all"] = own.into(),
                "" => now["actors"][me] = given.clone(),
                _ => now["actors"][own] = given.clone(),
            });
            let got = replace(&place, NEXT, me, &[]);
            assert_eq!(got["error"]["code"], code, "{own} {me} {given}");
            assert_eq!(state(&place), before);
            // 担当ごと断られた答えを、操作する人の状態として覚えない
            let standing = "SELECT standing FROM actors WHERE kind = 'person'";
            assert!(own.is_empty() || rows(&place, standing) == ["active"]);
            wmh.write(|now| *now = world.clone());
        }
    }
    // 終えたと覚えていても、今の答えで決める。試すだけでも同じ
    let got = replace(&place, NEXT, ADMIN, &["--dry-run"]);
    assert_eq!((&got["ok"], &state(&place)), (&json!(true), &before));
    let got = replace(&place, NEXT, ADMIN, &["--decided-by", ADMIN]);
    assert_eq!(got["error"]["code"], "needs_person");
    let by = |own| place.with(&[("KBP_ACTOR", own), ("KBP_FOR", "ai:claude")]);
    by(AGENT).refused("actor automation", &["--actor", NEXT], None, "needs_person");
    assert_eq!(state(&place), before);

    // 今の管理者なら、KBPの知らない人でも行え、一緒に覚える
    wmh.write(|own| own["actors"][ADMIN] = Value::Null);
    let input = json!({"actor": NEXT}).to_string();
    let args = ["--as", BOSS, "--for", "human"];
    let got = place.with(&[]).ok("actor automation", &args, Some(&input));
    assert_eq!(got["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(state(&place)[0], NEXT);
    let id = "SELECT 'wmh:actor/' || id FROM actors";
    assert!(rows(&place, id).contains(&BOSS.to_owned()));

    let alone = Place::new();
    alone.init();
    for me in [ADMIN, &format!("name:{}", common::OWNER)] {
        let error = replace(&alone, NEXT, me, &[])["error"].take();
        assert_eq!(
            (&error["code"], &error["next"][0]),
            (&json!("blocked"), &json!("actor link"))
        );
    }
}

/// 試すだけなら何も変えない。送り直しには、WMHが止まっていても、新しい担当がいなくなっても、最初の返事を返す
fn kbp_5_replacing_the_automation_is_resent_and_tried() {
    let (place, wmh) = place("20");
    used(&place);
    before_automation(&wmh);
    let op = ["--op", "01QAP8QZ00YYPN7BZNJT28ZW04"];
    let before = state(&place);
    let dry = replace(&place, NEXT, ADMIN, &["--dry-run"]);
    assert_eq!(state(&place), before);
    let first = replace(&place, NEXT, ADMIN, &op);
    assert_eq!((&first["ok"], &dry["data"]), (&json!(true), &first["data"]));
    let after = state(&place);
    for modes in [json!({"all": "crash"}), json!({})] {
        wmh.write(|own| (own["modes"], own["actors"][NEXT]) = (modes, Value::Null));
        assert_eq!(replace(&place, NEXT, ADMIN, &op), first);
    }
    let other = replace(&place, THIRD, ADMIN, &op);
    assert_eq!(other["error"]["code"], "op_mismatch");
    assert_eq!(state(&place), after);
}

/// 読み直しの途中で届かなくなっても、付け替えは残り、抜粋をAIに出さず、次の操作が続ける。途中で変わったものも落とさない。位置を控えた後に
/// 別の人が付け替えても、どちらも通り、後に確定した方が今の担当になる
fn kbp_11_replacing_the_automation_goes_on_when_disturbed() {
    for case in ["cut", "changed", "other"] {
        let (place, wmh) = place("20");
        let all = used(&place);
        before_automation(&wmh);
        wmh.write(|own| own["actors"][BOSS] = json!({"kind": "person", "admin": true}));
        // 1回目は今の位置、2回目は初めから読むもの
        let at = if case == "changed" { 2 } else { 1 };
        fs::write(wmh.folder.join("pause"), format!("changes {at}")).unwrap();
        let got = std::thread::scope(|scope| {
            let slow = scope.spawn(|| replace(&place, NEXT, ADMIN, &[]));
            until(|| wmh.folder.join("paused").exists());
            if case == "other" {
                assert_eq!(replace(&place, THIRD, BOSS, &[])["ok"], true);
                assert_eq!(state(&place)[0], THIRD);
            }
            wmh.set(REPORT, "ai", denied(&["codex"]), "visibility");
            wmh.mode("all", if case == "cut" { "crash" } else { "" });
            fs::write(wmh.folder.join("go"), "").unwrap();
            slow.join().unwrap()
        });
        assert_eq!((&got["ok"], &*state(&place)[0]), (&json!(true), NEXT));
        if case == "cut" {
            assert_eq!(codes(&got), ["stale_source"]);
            assert_eq!(state(&place)[1], format!("{SECOND}:2 0"));
            assert_eq!(sees(&place, &all), "[1, 1, 1] [0, 1] stale_source");
            wmh.mode("all", "");
        }
        assert_eq!(sees(&place, &all), "[1, 0, 0] [0, 0] ", "{case}");
    }
}

/// KBPを控えから戻すと、控えの担当に戻る。その担当がWMHにいなければ、最後に確かめた値で答え、もう一度付け替えられる
fn after_kbp_is_restored_the_automation_is_replaced_again() {
    let (place, wmh) = place("20");
    let all = used(&place);
    let next = json!({"kind": "automation", "admin": false});
    wmh.write(|own| own["actors"] = json!({NEXT: next}));
    let own = place.with(&[]);
    // 担当としては、控えの前から覚えている
    own.ok(
        "actor add",
        &[&["--actor", NEXT][..], &PERSON].concat(),
        None,
    );
    let kept = own.ok("backup create", &PERSON, None);
    let kept = kept["data"]["backup"]["id"].as_str().unwrap();
    replace(&place, NEXT, ADMIN, &[]);
    before_automation(&wmh);
    let args = [&["--backup", kept][..], &PERSON, &["--dry-run"]].concat();
    let dry = own.ok("backup restore", &args, None);
    assert_eq!(dry["data"]["lost_actors"], json!([NEXT]));
    own.ok("backup restore", &args[..args.len() - 1], None);
    assert_eq!(
        rows(&place, "SELECT automation FROM meta"),
        [&AUTOMATION[10..]]
    );
    assert_eq!(sees(&place, &all), "[1, 1, 1] [0, 1] stale_source");
    replace(&place, NEXT, ADMIN, &[]);
    assert_eq!(sees(&place, &all), "[1, 0, 1] [0, 0] ");
}

/// 付け替えが今の位置を控えた後に、別の `kbp` が消したことを読めば、控え直す。届かなくなって控え直せなければ、替えずに断る。どちらも、消した文は出ない
fn kbp_11_what_was_read_while_replacing_the_automation_is_not_forgotten() {
    for cut in [false, true] {
        let (place, wmh) = library();
        synced(&place);
        let own = agent(&place, "ai:claude");
        let next = json!({"kind": "automation", "admin": false});
        wmh.write(|own| own["actors"] = json!({NEXT: next}));
        fs::write(wmh.folder.join("pause"), "changes 1").unwrap();
        let got = std::thread::scope(|scope| {
            let slow = scope.spawn(|| replace(&place, NEXT, ADMIN, &[]));
            until(|| wmh.folder.join("paused").exists());
            wmh.write(|own| own["records"][DOC]["detail"]["body"] = "［消去］林檎。\n".into());
            wmh.log(DOC, "redacted");
            own.ok("changes", &[], None);
            away(&wmh, cut);
            fs::write(wmh.folder.join("go"), "").unwrap();
            slow.join().unwrap()
        });
        assert_eq!(got["ok"], !cut, "{got}");
        let now = if cut { AUTOMATION } else { NEXT };
        assert_eq!(state(&place)[0], now);
        away(&wmh, true);
        let (_, got) = found(&own);
        assert!(!got.to_string().contains("林檎の甲"), "{cut} {got}");
        assert!(codes(&got).contains(&"stale_source"), "{cut} {got}");
    }
}

/// 索引は、付け替えた時の位置まで変化を読むまで、どれも返さない。DBが飛ばした変化に、何が挙がっていたか分からないため。世代が同じなら、届いた次の
/// `search` が追いつき、`sync` は要らない。世代が変わっていれば、`sync` で並べ直すまで返さない
fn kbp_11_an_index_behind_a_new_automation_returns_nothing() {
    let (place, wmh) = library();
    synced(&place);
    let own = agent(&place, "ai:claude");
    let next = json!({"kind": "automation", "admin": false});
    let gone = json!({"kind": "automation", "admin": false, "state": "retired"});
    wmh.write(|own| {
        own["actors"] = json!({AUTOMATION: gone, NEXT: next});
        own["records"][DOC]["newest"] = 2.into();
    });
    wmh.set(
        DOC,
        "detail",
        json!({"body": "林檎の第二版。\n"}),
        "version",
    );
    assert_eq!(titles(&own).len(), 3);
    for (case, returned) in [("手前", 0), ("追いついた後", 3)] {
        assert_eq!(replace(&place, NEXT, ADMIN, &[])["warnings"], json!([]));
        wmh.mode("all", "crash");
        let (items, got) = found(&own);
        assert_eq!(items.len(), returned, "{case} {got}");
        assert_eq!(codes(&got).contains(&"index_stale"), returned == 0, "{got}");
        wmh.mode("all", "");
        let (items, got) = found(&own);
        assert_eq!((items.len(), codes(&got).len()), (3, 0), "{case} {got}");
        assert!(got.to_string().contains("第二版"), "{got}");
    }
    wmh.back(SECOND, json!([]));
    assert_eq!(replace(&place, NEXT, ADMIN, &[])["warnings"], json!([]));
    let (items, got) = found(&own);
    assert!(items.is_empty() && codes(&got) == ["index_stale"], "{got}");
    synced(&place);
    assert_eq!(titles(&own).len(), 3);
}

/// 照らして残した抜粋は、その前の消去がもう一度届き、原本が失われていても残る。照らした後か、尋ねている間に消したものは消える
fn kbp_21_what_was_compared_and_kept_survives_an_older_erasure() {
    let (first, wmh) = place("20");
    let doc = format!("{DOC}@1");
    known(&first, "先に", json!({"basis": [doc]}));
    let world = wmh.read();
    for (case, stays) in [
        ("kept", true),
        ("down", true),
        ("later", false),
        ("beside", false),
    ] {
        fs::write(wmh.folder.join("world.json"), world.to_string()).unwrap();
        let place = copied(&first, &wmh);
        let (own, person) = (agent(&place, "ai:claude"), place.with(&[]));
        let cite = || {
            known(
                &place,
                "残す",
                json!({"evidence": proof(&doc, Some("乙の文。"))}),
            )
        };
        let erase = || {
            let own = json!([doc, "redacted", clock()]);
            std::thread::sleep(Duration::from_millis(5));
            own
        };
        let before = (case != "down").then(cite);
        let mut log = vec![erase()];
        wmh.write(|own| {
            own["records"][DOC]["detail"]["body"] = "［消去］\n乙の文。\n".into();
            own["log"].as_array_mut().unwrap().extend(log.clone());
        });
        let known = before.unwrap_or_else(|| {
            own.ok("changes", &[], None);
            away(&wmh, true);
            let known = cite();
            away(&wmh, false);
            known
        });
        if case == "beside" {
            // 原本の文を読んだ後、保存する前に消す
            fs::write(wmh.folder.join("pause"), "show 1").unwrap();
            std::thread::scope(|scope| {
                let slow = scope.spawn(|| own.ok("changes", &[], None));
                until(|| wmh.folder.join("paused").exists());
                log.push(erase());
                fs::write(wmh.folder.join("go"), "").unwrap();
                slow.join().unwrap();
            });
        }
        assert!(proofs(&own, &known).contains("乙の文"), "{case}");
        log.extend((case == "later").then(erase));
        wmh.back(SECOND, json!(log));
        wmh.write(|own| own["records"][DOC] = Value::Null);
        assert_eq!(proofs(&own, &known).contains("乙の文"), stays, "{case}");
        let got = person.ok(
            "open",
            &[&[&*known, "--level", "4"], &PERSON[..]].concat(),
            None,
        );
        assert_eq!(got.to_string().contains("乙の文"), stays, "{case}");
    }
}

fn kbp_11_pending_document() {
    for restored in [false, true] {
        let (place, wmh) = library();
        synced(&place);
        let k = known(&place, "林檎の知識", json!({"basis":[format!("{DOC}@1")]}));
        let ai = agent(&place, "ai:claude");
        let index = place.with(&[("KBP_ACTOR", AUTOMATION), ("KBP_FOR", "index")]);
        wmh.set(DOC, "unavailable", true.into(), "visibility");
        if restored {
            wmh.back(SECOND, json!([[DOC, "visibility", clock()]]));
        }
        for own in [&ai, &index] {
            assert_eq!(shown(own, &k)["status"], "unavailable");
            own.refused("open", &[DOC], None, "unavailable");
            let (_, got) = found(own);
            assert!(
                !got["data"].to_string().contains("林檎の文書")
                    && !got["data"].to_string().contains("林檎の知識"),
                "{got}"
            );
            for code in ["index_stale", "stale_source"] {
                assert!(codes(&got).contains(&code), "{got}");
            }
        }
        wmh.write(|w| {
            w["records"][DOC]["unavailable"] = false.into();
            w["records"][DOC]["ai"] = denied(&["claude"]);
        });
        assert_eq!(shown(&ai, &k)["status"], "withheld");
        assert_eq!(shown(&index, &k)["status"], "ok");
        wmh.set(DOC, "unavailable", true.into(), "visibility");
        assert_eq!(shown(&ai, &k)["status"], "withheld");
        ai.refused("links", &[&k, DOC], None, "withheld");
        let input = plan("new", "別", json!({"evidence":proof(&k,None)})).to_string();
        ai.refused("proposal add", &[], Some(&input), "withheld");
    }
}

fn kbp_11_pending_busy() {
    for kind in ["visibility", "redacted"] {
        let (place, wmh) = place("20");
        let k = known(&place, "元のある", json!({"basis":[REPORT]}));
        let ai = agent(&place, "ai:claude");
        wmh.back(SECOND, json!([[REPORT, kind, clock()]]));
        // 始め直した位置だけを先に残し、初めから読んだ印の保存で鍵を取れなくする
        wmh.mode("back", "crash");
        ai.ok("changes", &[], None);
        wmh.mode("back", "");
        let program = wmh
            .folder
            .join(format!("wmh{}", std::env::consts::EXE_SUFFIX));
        settings(&place, &program, "3");
        let lock = fs::File::options()
            .write(true)
            .open(place.db().with_file_name("lock"))
            .unwrap();
        lock.lock().unwrap();
        ai.refused("show", &[&k], None, "busy");
        lock.unlock().unwrap();
        assert_eq!(shown(&ai, &k)["status"], "ok");
    }
}

fn kbp_21_pending_excerpts() {
    let (place, wmh) = place("20");
    let doc = format!("{DOC}@1");
    let [a, b] = ["甲の文。", "乙の文。"]
        .map(|text| known(&place, text, json!({"evidence":proof(&doc,Some(text))})));
    let safe = known(
        &place,
        "無関係",
        json!({"evidence":proof(&format!("{FAR}@1"),Some("遠い文。"))}),
    );
    let ai = agent(&place, "ai:claude");
    let index = place.with(&[("KBP_ACTOR", AUTOMATION), ("KBP_FOR", "index")]);
    let sql = "SELECT body FROM texts WHERE field='excerpt' ORDER BY body";
    let before = rows(&place, sql);
    wmh.write(|w| w["records"][DOC]["detail"]["body"] = "［消去］\n乙の文。".into());
    wmh.log(&doc, "redacted");
    let program = wmh
        .folder
        .join(format!("wmh{}", std::env::consts::EXE_SUFFIX));
    // 時間は原本を尋ねる方だけが必ず使い切る
    settings(&place, &program, "4");
    wmh.mode("show", "late 30000");
    wmh.asked();
    let got = ai.ok("open", &[&a, "--level", "4"], None);
    assert!(wmh.asked().contains(&"show".to_owned()));
    assert_eq!(rows(&place, sql), before);
    assert!(
        got["data"]["parts"][0]["items"][0]["excerpt"].is_null(),
        "{got}"
    );
    settings(&place, &program, "20");
    wmh.mode("show", "");
    wmh.write(|w| w["records"][DOC]["unavailable"] = true.into());
    for reader in [&index, &ai] {
        for k in [&a, &b] {
            let got = reader.ok("open", &[k, "--level", "4"], None);
            let item = &got["data"]["parts"][0]["items"][0];
            assert!(
                item["excerpt"].is_null() && item["hidden"] == json!(["excerpt"]),
                "{got}"
            );
            assert!(
                got["warnings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|w| w["code"] == "stale_source"
                        && w["message"]
                            .as_str()
                            .unwrap()
                            .contains("原本を確かめ直している")),
                "{got}"
            );
        }
        assert!(proofs(reader, &safe).contains("遠い文"));
        let got = reader.ok("links", &[&doc], None);
        assert!(
            got["data"]["results"][0]["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|i| i["excerpt_bytes"] == 0)
        );
    }
    assert_eq!(rows(&place, sql), before);
    wmh.write(|w| w["records"][DOC]["unavailable"] = false.into());
    for _ in 0..2 {
        assert!(proofs(&ai, &a).contains("［消去］"));
        assert!(proofs(&index, &b).contains("乙の文"));
        assert!(proofs(&ai, &b).contains("乙の文"));
        assert!(!rows(&place, sql).contains(&"甲の文。".to_owned()));
    }
}
