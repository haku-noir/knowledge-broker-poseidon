//! `kbp` コマンドの中身。人向けの表示と、機械向けの入出力を受け持つ。

#![forbid(unsafe_code)]

mod args;
mod call;
mod child;
mod diff;
mod documents;
pub mod git;
mod input;
mod old;
mod ops;
mod peer;
mod place;
mod proposal_file;
mod reading;
mod records;
mod refusal;
mod reply;
mod stamp;
mod unsupported;
mod usage;
mod value_file;

use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;

use call::Call;
use reply::SPACE;

/// 返事を書けなかったときの終了コード（`internal`）
const EXIT_INTERNAL: u8 = 4;

/// 引数と環境変数のとおりに、一つの操作を行う
pub fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    // 領域も `--json` も見ない（約束の1章）
    if let Some(text) = usage::asked(&args) {
        let written = writeln!(std::io::stdout(), "{text}");
        return ExitCode::from(if written.is_ok() { 0 } else { EXIT_INTERNAL });
    }
    // 引数の解釈に失敗しても、`--json` があれば約束の形で返す
    let as_json = args.iter().any(|a| a == "--json");
    let call = Call::new(&args);
    let op = call.as_ref().ok().and_then(|call| call.op);
    if let Some(op) = op {
        // 途中で切れても、同じ操作IDで送り直せるように、実行の前に知らせる
        let _ = writeln!(std::io::stderr(), "op: {op}");
    }
    let result = call.and_then(|call| call.run());
    let exit = result.as_ref().map_or_else(|own| own.exit_code(), |_| 0);
    let written = match result {
        Ok(reply) if as_json => writeln!(std::io::stdout(), "{}", reply.json(op)),
        Ok(reply) => {
            // そのままファイルにできる文には、知らせを混ぜない
            let told = reply.warnings.iter().filter(|_| reply.text.is_some());
            for own in told.filter_map(|own| own["message"].as_str()) {
                let _ = writeln!(std::io::stderr(), "知らせ: {own}");
            }
            writeln!(std::io::stdout(), "{}", reply.text(op))
        }
        Err(refusal) if as_json => {
            let decided = !refusal.before_space && args::names_our_space(&args);
            let space = decided.then_some(SPACE);
            writeln!(std::io::stdout(), "{}", refusal.json(space, op))
        }
        Err(refusal) => writeln!(std::io::stderr(), "{}", refusal.text()),
    };
    ExitCode::from(if written.is_ok() { exit } else { EXIT_INTERNAL })
}
