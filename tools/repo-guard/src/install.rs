//! 使い始めと、写した道具の版の確認（G10）。

use crate::git;
use crate::scan;
use std::path::{Path, PathBuf};

/// この道具をビルドしたソース。
const SOURCES: [(&str, &str); 6] = [
    ("Cargo.toml", include_str!("../Cargo.toml")),
    ("src/lib.rs", include_str!("lib.rs")),
    ("src/main.rs", include_str!("main.rs")),
    ("src/git.rs", include_str!("git.rs")),
    ("src/scan.rs", include_str!("scan.rs")),
    ("src/install.rs", include_str!("install.rs")),
];

const AGAIN: &str =
    "cargo run --manifest-path tools/repo-guard/Cargo.toml -- install --words <語の一覧>";

pub fn check_version() -> Result<(), String> {
    match scan::same_sources("tools/repo-guard/", &SOURCES)? {
        true => Ok(()),
        false => Err(format!(
            "写した道具の版が、索引の道具のソースと違う。入れ直す: {AGAIN}"
        )),
    }
}

/// Git は、実行権のないフックを黙って飛ばす。
fn runnable(hook: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        hook.metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        hook.is_file()
    }
}

pub fn install(words: &str) -> Result<(), String> {
    let top = PathBuf::from(git::line(&["rev-parse", "--show-toplevel"])?);
    if !["pre-commit", "commit-msg"]
        .iter()
        .all(|h| runnable(&top.join(".githooks").join(h)))
    {
        return Err(".githooks の pre-commit と commit-msg がないか、実行できない".into());
    }
    let words = std::path::absolute(words).map_err(|_| "語の一覧を読めない")?;
    let words = words.to_str().ok_or("語の一覧の場所が UTF-8 でない")?;
    scan::read_words(words)?;

    let copy = |_| "道具を .git の中へ写せない".to_string();
    let dir = PathBuf::from(git::line(&["rev-parse", "--git-common-dir"])?).join("repo-guard");
    std::fs::create_dir_all(&dir).map_err(copy)?;
    let to = dir.join(format!("repo-guard{}", std::env::consts::EXE_SUFFIX));
    let from = std::env::current_exe().map_err(copy)?;
    if from.canonicalize().ok() != to.canonicalize().ok() {
        std::fs::copy(from, to).map_err(copy)?;
    }

    for (key, value) in [("repoguard.words", words), ("core.hooksPath", ".githooks")] {
        let status = git::command(&["config", "--local", key, value]).status();
        if !status.is_ok_and(|s| s.success()) {
            return Err("Git の設定を書けない".into());
        }
    }
    Ok(())
}
