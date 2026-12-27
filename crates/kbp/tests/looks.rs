//! 取り込み元の変化の確かめを並べて行う所。遅いものや読めないものがあっても、ほかの結果が変わらないことを確かめる。
//!
//! この試験の実行ファイルを `git` の名前で写すと、代役になる。隣の `slow` に書いた取り込み元だけを待たせて、本物の `git` に
//! 渡す。渡された環境変数しか見えないので、本物の場所は隣の `real` に書く。試験の一覧と `main` を、自分で持つ。

mod common;

use std::env::consts::EXE_SUFFIX;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::process::{Command, ExitCode};
use std::thread;
use std::time::Duration;

use common::Place;
use common::repos::*;
use serde_json::{Value, json};

const NAMES: [&str; 10] = ["r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9"];

const TESTS: &[(&str, fn())] = &[
    (
        "an_unchanged_collection_is_asked_once",
        an_unchanged_collection_is_asked_once,
    ),
    (
        "a_slow_or_unreadable_collection_changes_no_other_result",
        a_slow_or_unreadable_collection_changes_no_other_result,
    ),
    (
        "only_what_did_not_finish_in_time_is_left",
        only_what_did_not_finish_in_time_is_left,
    ),
];

fn main() -> ExitCode {
    let program = std::env::current_exe().unwrap();
    if program.file_stem().unwrap() == "git" {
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
    let some: Vec<_> = some.collect();
    thread::scope(|scope| some.iter().for_each(|own| drop(scope.spawn(own.1))));
    println!(
        "test result: ok. {} passed; 0 failed; 0 ignored;",
        some.len()
    );
    ExitCode::SUCCESS
}

/// 代役の `git`。呼ばれるたびに `asked` に1行足す。`slow` の1行は、取り込み元のフォルダの名前と、待たせる秒
fn stand_in(folder: &Path) -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let asked = File::options()
        .create(true)
        .append(true)
        .open(folder.join("asked"));
    asked.unwrap().write_all(b"git\n").unwrap();
    let of = args.iter().skip_while(|own| *own != "-C").nth(1).unwrap();
    let slow = fs::read_to_string(folder.join("slow")).unwrap_or_default();
    for (name, seconds) in slow.lines().filter_map(|own| own.split_once(' ')) {
        if Path::new(of).file_name() == Some(name.as_ref()) {
            thread::sleep(Duration::from_secs(seconds.parse().unwrap()));
        }
    }
    let real = fs::read_to_string(folder.join("real")).unwrap();
    let done = Command::new(real).args(&args).status().unwrap();
    ExitCode::from(u8::from(!done.success()))
}

/// 文書を一つ持つ取り込み元を10か所登録して、読んだ領域。`git` は代役で、`search` はいつも先に読み直し、`wait` 秒まで待つ
fn world(wait: u32) -> Place {
    let place = place();
    for name in NAMES {
        let body = format!("# {name}\n架空の文書\n");
        commit(&place, name, "main", "", &[file("a.md", &body)]);
        let rules = json!({"rules": [{"pattern": "**", "class": "document"}]});
        let own = with(new(name, &place.path(name)), rules);
        run(&person(&place), "collection add", &[], own);
    }
    let git = format!("git{EXE_SUFFIX}");
    let stand_in = place.dir.join(&git);
    fs::copy(std::env::current_exe().unwrap(), &stand_in).unwrap();
    let paths = std::env::var_os("PATH").unwrap();
    let real = std::env::split_paths(&paths).map(|own| own.join(&git));
    let real = real.into_iter().find(|own| own.is_file()).unwrap();
    fs::write(place.dir.join("real"), real.to_str().unwrap()).unwrap();
    let text = format!(
        "git = {}\ngit_wait_seconds = 600\nreread_interval_seconds = 0\nreread_wait_seconds = {wait}\n",
        json!(stand_in)
    );
    fs::write(place.root_of("APPDATA").join("kbp.toml"), text).unwrap();
    assert_eq!(results(&place), ["read"; 10]);
    place
}

/// `sync` の返事の、結果。取り込み元は、登録の順に並ぶ
fn results(place: &Place) -> Vec<String> {
    let done = person(place).ok("sync", &["--as", &me()], None);
    let all = done["data"]["items"].as_array().unwrap();
    let names: Vec<&Value> = all.iter().map(|own| &own["name"]).collect();
    assert_eq!(names, NAMES);
    all.iter()
        .map(|own| own["result"].as_str().unwrap().into())
        .collect()
}

fn change(place: &Place, name: &str) {
    let body = format!("# {name}\n架空の文書\n後から足した{name}の行\n");
    commit(place, name, "main", "main", &[file("a.md", &body)]);
}

fn an_unchanged_collection_is_asked_once() {
    let place = world(600);
    let asked = || fs::read_to_string(place.dir.join("asked")).unwrap();
    let before = asked().lines().count();
    assert_eq!(results(&place), ["unchanged"; 10]);
    assert_eq!(asked().lines().count() - before, 10);
}

fn a_slow_or_unreadable_collection_changes_no_other_result() {
    let place = world(600);
    fs::write(place.dir.join("slow"), "r1 2\n").unwrap();
    fs::rename(place.dir.join("r3"), place.dir.join("gone")).unwrap();
    change(&place, "r0");
    change(&place, "r9");
    let mut wanted = ["unchanged"; 10];
    (wanted[0], wanted[3], wanted[9]) = ("read", "unreadable", "read");
    assert_eq!(results(&place), wanted);
}

/// 登録の順で先の、変わったものは、遅いものの確かめを待たずに読む。後の、変わらないものは、確かめが済む。後の、変わったものは、
/// 順に読むので、間に合わない
fn only_what_did_not_finish_in_time_is_left() {
    let place = world(10);
    fs::write(place.dir.join("slow"), "r2 600\n").unwrap();
    change(&place, "r0");
    change(&place, "r5");
    let found = |word: &str| {
        let args = [word, "--in", "documents", "--as", &me()];
        person(&place).ok("search", &args, None)
    };
    let done = found("後から足したr0の行");
    let stale = done["warnings"].as_array().unwrap().iter();
    let stale: Vec<_> = stale.filter(|own| own["code"] == "index_stale").collect();
    let message = stale[0]["message"].as_str().unwrap();
    let left: Vec<_> = NAMES
        .iter()
        .filter(|own| message.contains(&format!("「{own}」")))
        .collect();
    assert_eq!(left, [&"r2", &"r5"], "{done}");
    let items = |done: &Value| done["data"]["documents"]["items"].as_array().unwrap().len();
    assert_eq!(items(&done), 1, "{done}");
}
