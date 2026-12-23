//! `kbp` の実行ファイル。

#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    // `wmh` を呼ぶ所は、まだない。どのActorの種別も確かめられない
    kbp::main(|_| None)
}
