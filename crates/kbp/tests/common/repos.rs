//! 架空のGitのリポジトリと、取り込み元の登録。

use std::fs;
use std::process::Command;

use serde_json::{Value, json};

use super::{Caller, OWNER, Place};

pub fn git(place: &Place, args: &[&str]) -> String {
    let who = ["-c", "user.name=架空", "-c", "user.email=a@example.invalid"];
    let mut own = Command::new("git");
    own.current_dir(&place.dir).args(who).args(args);
    own.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null");
    let out = own.output().unwrap();
    assert!(
        out.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim_end().into()
}

/// 空のコミットを一つ持つリポジトリ。名前が違えば、別のリポジトリになる
pub fn repository(place: &Place, name: &str) -> String {
    git(place, &["init", "-q", "-b", "main", name]);
    git(
        place,
        &["-C", name, "commit", "-q", "--allow-empty", "-m", name],
    );
    place.path(name)
}

/// 領域と、`git` の場所の設定
pub fn place() -> Place {
    let place = Place::new();
    place.init();
    let file = format!("git{}", std::env::consts::EXE_SUFFIX);
    let paths = std::env::var_os("PATH").unwrap();
    let git = std::env::split_paths(&paths)
        .map(|own| own.join(&file))
        .find(|own| own.is_file());
    let config = place.root_of("APPDATA");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("kbp.toml"),
        format!("git = {}\n", json!(git.unwrap())),
    )
    .unwrap();
    place
}

/// 人が本人として行う
pub fn person(place: &Place) -> Caller<'_> {
    place.with(&[("KBP_FOR", "human")])
}

pub fn me() -> String {
    format!("name:{OWNER}")
}

/// 項目は `--input` で渡し、取り込み元一つの返事を返す
pub fn run(own: &Caller, op: &str, args: &[&str], input: Value) -> Value {
    let me = me();
    let args = [args, &["--as", &me]].concat();
    let input = (!input.is_null()).then(|| input.to_string());
    own.ok(op, &args, input.as_deref())["data"]["items"][0].take()
}

pub fn refused(own: &Caller, op: &str, args: &[&str], input: Value, code: &str) -> String {
    let me = me();
    let args = [args, &["--as", &me]].concat();
    let error = own.refused(op, &args, Some(&input.to_string()), code);
    error["message"].as_str().unwrap().into()
}

pub fn new(name: &str, place: &str) -> Value {
    json!({"name": name, "place": place, "ai": {"all": "allow"}})
}

pub fn with(mut own: Value, more: Value) -> Value {
    own.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    own
}
