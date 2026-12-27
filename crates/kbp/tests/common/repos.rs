//! 架空のGitのリポジトリと、取り込み元の登録。

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use serde_json::{Value, json};

use super::{Caller, OWNER, Place};

/// `folder` の下の全部の、更新日時と中身
pub fn state(folder: &Path) -> BTreeMap<PathBuf, (SystemTime, Vec<u8>)> {
    let mut all = BTreeMap::new();
    for own in fs::read_dir(folder).unwrap() {
        let path = own.unwrap().path();
        let time = path.metadata().unwrap().modified().unwrap();
        if path.is_dir() {
            all.extend(state(&path));
            all.insert(path, (time, Vec::new()));
        } else {
            let body = fs::read(&path).unwrap();
            all.insert(path, (time, body));
        }
    }
    all
}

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

/// 一つの変更。中身がなければ、消す
pub type Change<'a> = (&'a str, &'a str, Option<&'a [u8]>);

pub fn file<'a>(path: &'a str, body: &'a str) -> Change<'a> {
    ("100644", path, Some(body.as_bytes()))
}

/// 枝 `branch` を、`from` に続く新しいコミットにする。`from` が空なら、初めのコミットにする
pub fn commit(place: &Place, name: &str, branch: &str, from: &str, files: &[Change]) {
    commit_at(place, name, branch, from, files, 1_900_000_000);
}

/// [`commit`] で、コミットした日時の秒を `at` にする
pub fn commit_at(place: &Place, name: &str, branch: &str, from: &str, files: &[Change], at: u64) {
    if !place.dir.join(name).exists() {
        git(place, &["init", "-q", "-b", "main", name]);
    }
    // `reset` がなければ、今ある枝は、`from` で決めた所から続く
    let (reset, from) = match from {
        "" => (format!("reset refs/heads/{branch}\n"), String::new()),
        own => (String::new(), format!("from {own}^0\n")),
    };
    let own = format!(
        "{reset}commit refs/heads/{branch}\ncommitter 架空 <a@example.invalid> {at} +0900\n\
         data {}\n{name}\n{from}",
        name.len()
    );
    let mut own = own.into_bytes();
    for (mode, path, body) in files {
        match body {
            None => own.extend(format!("D {path}\n").bytes()),
            Some(id) if *mode == "160000" => {
                let id = str::from_utf8(id).unwrap();
                own.extend(format!("M {mode} {id} {path}\n").bytes());
            }
            Some(body) => {
                own.extend(format!("M {mode} inline {path}\ndata {}\n", body.len()).bytes());
                own.extend(*body);
                own.push(b'\n');
            }
        }
    }
    let input = place.dir.join(format!("{name}.input"));
    fs::write(&input, own).unwrap();
    let mut import = Command::new("git");
    import.arg("-C").arg(place.dir.join(name));
    import.args([
        "-c",
        "core.protectNTFS=false",
        "fast-import",
        "--quiet",
        "--force",
    ]);
    let done = import.stdin(File::open(&input).unwrap()).status();
    assert!(done.unwrap().success());
}

pub fn index(place: &Place) -> PathBuf {
    place.db().with_file_name("index.sqlite3")
}

/// 領域と、`git` の場所の設定
pub fn place() -> Place {
    let place = Place::new();
    place.init();
    configure(&place, "");
    place
}

/// `git` の場所と、`more` を、設定に書く。先に読み直す上限と、文書を読む上限は、混んだPCでも時間切れにならないように、`more` で
/// 決めなければ長くする
pub fn configure(place: &Place, more: &str) {
    let file = format!("git{}", std::env::consts::EXE_SUFFIX);
    let paths = std::env::var_os("PATH").unwrap();
    let git = std::env::split_paths(&paths)
        .map(|own| own.join(&file))
        .find(|own| own.is_file());
    let config = place.root_of("APPDATA");
    fs::create_dir_all(&config).unwrap();
    let wait = ["reread_wait_seconds", "git_wait_seconds"].into_iter();
    let wait = wait.filter(|own| !more.contains(own));
    let wait: String = wait.map(|own| format!("{own} = 600\n")).collect();
    let text = format!("git = {}\n{wait}{more}", json!(git.unwrap()));
    fs::write(config.join("kbp.toml"), text).unwrap();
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
