//! 一巡の試験（13章の7）。架空の案件を、`kbp` コマンドだけで、投入から照合まで進める。次の操作に渡す参照は、前の返事のものを
//! 使う。
//!
//! 代役の実行ファイルにもなるので、試験の一覧と `main` を自分で持つ。

#[path = "round/alone.rs"]
mod alone;
mod common;
#[path = "round/peers.rs"]
mod peers;
#[path = "round/team.rs"]
mod team;
#[path = "round/who.rs"]
mod who;

use std::process::ExitCode;

type Test = (&'static str, fn());

const TESTS: &[Test] = &[
    (
        "a_person_alone_from_capture_to_example",
        alone::from_capture_to_example,
    ),
    (
        "a_person_alone_from_retire_to_restore",
        alone::from_retire_to_restore,
    ),
    (
        "a_team_from_capture_to_judgement",
        team::from_capture_to_judgement,
    ),
    (
        "a_team_from_restriction_to_catching_up",
        team::from_restriction_to_catching_up,
    ),
];

fn main() -> ExitCode {
    let program = std::env::current_exe().unwrap();
    if ["wmh", "acz"]
        .iter()
        .any(|own| program.file_stem().unwrap() == *own)
    {
        return peers::answer(&program);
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
