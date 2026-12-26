//! 場所と設定（docs/detail.md 2章「場所と設定」）。

use std::fs;
use std::path::PathBuf;
use std::sync::Barrier;
use std::time::Duration;

use kbp_store::{
    ConfigError, CosmosFile, DataRoot, Places, Settings, Space, claim_data_root, data_root,
    settings,
};

mod common;
use common::TempDir;

const COSMOS: &str = "cosmos.toml";
const KBP: &str = "kbp.toml";

/// 設定のフォルダはまだなく、渡された値もない
fn places(dir: &TempDir) -> Places {
    Places {
        data: None,
        config_dir: dir.join("config"),
        default_root: dir.join("default"),
    }
}

fn write(places: &Places, name: &str, text: &str) {
    fs::create_dir_all(&places.config_dir).unwrap();
    fs::write(places.config_dir.join(name), text).unwrap();
}

fn root(path: PathBuf) -> DataRoot {
    DataRoot::new(path).unwrap()
}

/// パスを、TOMLの加工しない文字列にする
fn literal(path: PathBuf) -> String {
    format!("'{}'", path.to_str().unwrap())
}

#[test]
fn data_root_is_looked_up_in_order() {
    let dir = TempDir::new("order");
    let mut places = places(&dir);
    assert_eq!(data_root(&places), Ok(root(dir.join("default"))));

    let shared = literal(dir.join("shared"));
    let text = format!("# 共通の注記\ndata_root = {shared}\nother = 1\n[product]\nname = 'x'\n");
    write(&places, COSMOS, &text);
    assert_eq!(data_root(&places), Ok(root(dir.join("shared"))));

    places.data = Some(dir.join("given"));
    assert_eq!(data_root(&places), Ok(root(dir.join("given"))));
}

#[test]
fn a_wrong_cosmos_file_is_refused_instead_of_falling_back() {
    let dir = TempDir::new("wrong");
    let places = places(&dir);
    for (text, expected) in [
        ("data_root = 'relative/place'", ConfigError::NotAbsolute),
        ("data_root = ''", ConfigError::NotAbsolute),
        (
            "data_root = 3",
            ConfigError::BadValue {
                file: COSMOS,
                key: "data_root",
            },
        ),
        ("data_root = ", ConfigError::Syntax(COSMOS)),
        // 製品がこの形を作ることはないので、補わずに、人に書いてもらう
        ("", ConfigError::MissingRoot),
        ("other = 1", ConfigError::MissingRoot),
    ] {
        write(&places, COSMOS, text);
        assert_eq!(data_root(&places), Err(expected.clone()), "{text}");
        assert_eq!(claim_data_root(&places), Err(expected), "{text}");
        let left = fs::read_to_string(places.config_dir.join(COSMOS)).unwrap();
        assert_eq!(left, text);
    }
}

#[test]
fn relative_given_place_is_refused() {
    let dir = TempDir::new("relative");
    let mut places = places(&dir);
    places.data = Some("relative".into());
    assert_eq!(data_root(&places), Err(ConfigError::NotAbsolute));
    let made = DataRoot::new("relative".into());
    assert_eq!(made, Err(ConfigError::NotAbsolute));
}

#[test]
fn claiming_writes_the_root_once_and_refuses_another_place() {
    let dir = TempDir::new("claim");
    let mut places = places(&dir);
    // 引用符と、Windowsでは区切りの「\」も、そのまま書いて読み戻せる
    places.data = Some(dir.join("架空の'\"場所"));
    let given = root(places.data.clone().unwrap());
    let claimed = claim_data_root(&places);
    assert_eq!(claimed, Ok((given.clone(), CosmosFile::Created)));
    let claimed = claim_data_root(&places);
    assert_eq!(claimed, Ok((given.clone(), CosmosFile::Same)));

    // 次からは、渡さなくても同じ場所になる
    places.data = None;
    assert_eq!(data_root(&places), Ok(given.clone()));

    let file = places.config_dir.join(COSMOS);
    let before = fs::read_to_string(&file).unwrap();
    places.data = Some(dir.join("another"));
    let other = ConfigError::OtherPlace(given.path().to_owned());
    assert_eq!(claim_data_root(&places), Err(other));
    assert_eq!(fs::read_to_string(&file).unwrap(), before);
    assert_eq!(fs::read_dir(&places.config_dir).unwrap().count(), 1);
}

/// 3製品が同時に作っても、書けるのは一つだけで、ほかは書かれた場所と照らす
#[test]
fn only_one_place_wins_when_claimed_at_the_same_time() {
    const RIVALS: usize = 4;
    for round in 0..10 {
        let dir = TempDir::new("rivals");
        let start = Barrier::new(RIVALS);
        let claims: Vec<_> = std::thread::scope(|scope| {
            let rivals: Vec<_> = (0..RIVALS)
                .map(|n| {
                    let mut places = places(&dir);
                    places.data = Some(dir.join(format!("place-{n}")));
                    let start = &start;
                    scope.spawn(move || {
                        start.wait();
                        claim_data_root(&places)
                    })
                })
                .collect();
            rivals.into_iter().map(|r| r.join().unwrap()).collect()
        });

        let places = places(&dir);
        let winner = data_root(&places).unwrap();
        let won = Ok((winner.clone(), CosmosFile::Created));
        let lost = Err(ConfigError::OtherPlace(winner.path().to_owned()));
        assert_eq!(claims.iter().filter(|c| **c == won).count(), 1, "{round}");
        let refused = claims.iter().filter(|c| **c == lost).count();
        assert_eq!(refused, RIVALS - 1, "{round}: {claims:?}");
        assert_eq!(fs::read_dir(&places.config_dir).unwrap().count(), 1);
    }
}

/// 同じ名前のファイルが先にあっても、上書きも削除もしない
#[test]
fn claiming_leaves_files_it_did_not_make() {
    let dir = TempDir::new("leftover");
    let places = places(&dir);
    let id = std::process::id();
    // 番号は使い回さないので、同じプロセスのほかの試験が先に進めていても、当たるだけ置く
    let names = (0..100).map(|n| format!("{COSMOS}.{id}-{n}.new"));
    let names: Vec<_> = names.collect();
    for name in &names {
        write(&places, name, "ほかの誰かの中身");
    }
    let claimed = claim_data_root(&places);
    let expected = root(dir.join("default"));
    assert_eq!(claimed, Ok((expected, CosmosFile::Created)));
    for name in &names {
        let left = fs::read_to_string(places.config_dir.join(name));
        assert_eq!(left.unwrap(), "ほかの誰かの中身");
    }
    let left = fs::read_dir(&places.config_dir).unwrap().count();
    assert_eq!(left, names.len() + 1);
}

/// 別の場所を指すか、OSが読み替える名前は、領域の名前にできない
#[test]
fn a_space_name_cannot_point_outside_its_folder() {
    let long = "a".repeat(33);
    for name in ["main", "work-2", "2", "console", "com10", &long[1..]] {
        assert_eq!(Space::new(name).unwrap().name(), name);
    }
    for name in [
        "", ".", "..", "../x", "a/b", "a\\b", "/", "\\", "c:", "c:x", "main:x", "main.", "main ",
        "Main", "a.b", "a\0", "-a", "領域", "con", "nul", "com1", "lpt9", &long,
    ] {
        assert_eq!(Space::new(name), Err(ConfigError::BadSpace), "{name:?}");
    }
}

#[test]
fn settings_have_defaults_and_can_be_changed() {
    let dir = TempDir::new("settings");
    let places = places(&dir);
    let seconds = Duration::from_secs_f64;
    let initial = Settings {
        wmh: None,
        acz: None,
        git: None,
        lock_wait: seconds(5.0),
        peer_wait: seconds(2.0),
        git_wait: seconds(10.0),
        reread_interval: seconds(600.0),
        reread_wait: seconds(3.0),
        backup_keep_days: 30,
    };
    assert_eq!(settings(&places.config_dir), Ok(initial.clone()));
    write(&places, KBP, "");
    assert_eq!(settings(&places.config_dir), Ok(initial));

    let program = |name| dir.join(name);
    for (interval, wait, days) in [(0, 0.0, 30), (86400, 3600.0, 3650), (7, 0.5, 31)] {
        let text = format!(
            "wmh = {}\nacz = {}\ngit = {}\nlock_wait_seconds = {wait}\npeer_wait_seconds = {wait}\n\
             git_wait_seconds = {wait}\n\
             reread_interval_seconds = {interval}\nreread_wait_seconds = {wait}\n\
             backup_keep_days = {days}\n",
            literal(program("w")),
            literal(program("a")),
            literal(program("g")),
        );
        write(&places, KBP, &text);
        let expected = Settings {
            wmh: Some(program("w")),
            acz: Some(program("a")),
            git: Some(program("g")),
            lock_wait: seconds(wait),
            peer_wait: seconds(wait),
            git_wait: seconds(wait),
            reread_interval: Duration::from_secs(interval),
            reread_wait: seconds(wait),
            backup_keep_days: days,
        };
        assert_eq!(settings(&places.config_dir), Ok(expected), "{text}");
    }
}

#[test]
fn wrong_settings_are_refused() {
    let dir = TempDir::new("wrong-settings");
    let places = places(&dir);
    let refused = |text: &str, expected| {
        write(&places, KBP, text);
        assert_eq!(settings(&places.config_dir), Err(expected), "{text}");
    };
    let (long, short) = (
        ["-1", "'5'", "nan", "1e300"],
        ["'git'", "'./git'", "''", "3"],
    );
    for (key, values, over) in [
        ("lock_wait_seconds", long, "3601"),
        ("peer_wait_seconds", long, "3600.5"),
        ("git_wait_seconds", long, "3601"),
        ("reread_interval_seconds", long, "86401"),
        ("reread_wait_seconds", long, "3601"),
        ("backup_keep_days", ["29", "'30'", "30.0", "-30"], "3651"),
        ("wmh", short, "true"),
        ("acz", short, "true"),
        ("git", short, "true"),
    ] {
        for value in values.into_iter().chain([over]) {
            let bad = ConfigError::BadValue { file: KBP, key };
            refused(&format!("{key} = {value}"), bad);
        }
    }
    let root = format!("data_root = {}", literal(dir.join("x")));
    refused(&root, ConfigError::UnknownKey(KBP));
    refused("lock_wait_seconds 5", ConfigError::Syntax(KBP));
}
