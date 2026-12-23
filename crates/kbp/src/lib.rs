//! `kbp` コマンドの中身。人向けの表示と、機械向けの入出力を受け持つ。
//!
//! ほかの製品に尋ねる所だけを、実行ファイルから受け取る。

#![forbid(unsafe_code)]

mod args;
mod call;
mod input;
mod ops;
mod place;
mod refusal;
mod reply;
mod stamp;
mod unsupported;
mod value_file;

use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;

use kbp_rules::actors::ActorKind;
use kbp_rules::ids::Ulid;

use call::Call;
use reply::SPACE;

/// WMHのActorの種別を、WMHに尋ねる。確かめられなければ `None`
pub type KindOf = fn(Ulid) -> Option<ActorKind>;

/// 返事を書けなかったときの終了コード（`internal`）
const EXIT_INTERNAL: u8 = 4;

/// 引数と環境変数のとおりに、一つの操作を行う
pub fn main(kind_of: KindOf) -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    // 引数の解釈に失敗しても、`--json` があれば約束の形で返す
    let as_json = args.iter().any(|a| a == "--json");
    let call = Call::new(&args, kind_of);
    let op = call.as_ref().ok().and_then(|call| call.op);
    if let Some(op) = op {
        // 途中で切れても、同じ操作IDで送り直せるように、実行の前に知らせる
        let _ = writeln!(std::io::stderr(), "op: {op}");
    }
    let result = call.and_then(|call| call.run());
    let exit = result.as_ref().map_or_else(|own| own.exit_code(), |_| 0);
    let written = match result {
        Ok(reply) if as_json => writeln!(std::io::stdout(), "{}", reply.json(op)),
        Ok(reply) => writeln!(std::io::stdout(), "{}", reply.text(op)),
        Err(refusal) if as_json => {
            let decided = !refusal.before_space && args::names_our_space(&args);
            let space = decided.then_some(SPACE);
            writeln!(std::io::stdout(), "{}", refusal.json(space, op))
        }
        Err(refusal) => writeln!(std::io::stderr(), "{}", refusal.text()),
    };
    ExitCode::from(if written.is_ok() { exit } else { EXIT_INTERNAL })
}
