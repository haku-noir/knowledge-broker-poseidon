//! 架空の、廃止した製品の記録の写しを作って入れる。

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

use super::Place;
use super::world::ADMIN;

fn here(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(name)
}

/// `tools/check.py` からは、それを動かしているPythonを使う
pub fn python(args: &[&str]) -> String {
    let python = std::env::var_os("PYTHON");
    let python = python.unwrap_or(if cfg!(windows) { "python" } else { "python3" }.into());
    let out = Command::new(python)
        .args(["-I", "-B"])
        .arg(here("tests/archive.py"))
        .arg(here("../../archive"))
        .args(args)
        .output()
        .expect("Python が要る");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    String::from_utf8(out.stdout).unwrap()
}

/// 渡した名前と中身のファイルと、その一覧を作る
pub fn folder(place: &Place, name: &str, files: &[(&str, &str)]) -> String {
    let folder = place.dir.join(name);
    for (name, body) in files {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    let folder: String = folder.to_str().unwrap().into();
    python(&["relist", &folder]);
    folder
}

/// WMHにつないだ領域に、人が `files` を入れて、写しの参照を順に返す
pub fn put(place: &Place, files: &[(&str, &str)], ai: &str) -> Vec<String> {
    let first = files[0].0.replace(['/', '.'], "-");
    let given = folder(place, &first, files);
    let args = ["--place", &given, "--ai", ai, "--as", ADMIN];
    let done = place.with(&[]).ok("archive add", &args, None);
    let all = done["data"]["items"].as_array().unwrap().iter();
    all.map(|own| own["ref"].as_str().unwrap().into()).collect()
}

/// 架空の会話の記録。`at` は、9時の何分か
pub fn said(seq: u64, from: &str, at: u64, body: &str) -> String {
    format!("<!-- ad seq={seq} from={from} at=2030-04-01T09:{at:02}:00.000Z -->\n{body}\n\n")
}

/// 約束の例の会話のファイル
pub const EXAMPLE_TALK: &str = "ad-thread/0a1b2c3d4e5f.md";
/// 約束の例の、写しのID
pub const EXAMPLE_COPY: &str = "01QAP3FGC06M7H1FGQYFKAETK5";

/// 約束の例の会話。節は、6～11行と12～17行
pub fn example_talk() -> String {
    let records = [
        said(100, "user", 0, "前のアプリで、古い順に並びません。"),
        said(101, "assistant", 1, "並べる元を調べます。"),
        said(11762, "user", 7, "日付は、ファイルの更新日でよいですか。"),
        said(
            11765,
            "assistant",
            8,
            "写しを作ると変わるので、写真の中の記録を先に見ます。",
        ),
    ];
    let head = "---\narchive: ad-thread\nold: \"ad:thread/0a1b2c3d4e5f\"\ntitle: 日付の読み取りの相談\n---\n";
    format!("{head}{}", records.concat())
}

/// 例を、[`example_talk`] を入れた写し `talk` に合わせる。例と違うのは、次の3つ。
///
/// - IDは、入れるたびに新しい。
/// - 例の2つ目の節の行番号（41～47行）は、写しの形では作れない（2つの記録は、印、本文、空行の6行になる）。
///   実際の12～17行に替える。
/// - 例の要点は、どの記録の文でもない。要点は初めの記録の初めの行と決めてあるので、その文に替える。
pub fn as_copied(example: &Value, talk: &str) -> Value {
    let mut text = example.to_string();
    let id = &talk[11..37];
    for (from, to) in [
        (EXAMPLE_COPY, id),
        ("#line=41-47", "#line=12-17"),
        (
            "前のアプリで、日付の読み方を相談した会話",
            "前のアプリで、古い順に並びません。",
        ),
    ] {
        text = text.replace(from, to);
    }
    serde_json::from_str(&text).unwrap()
}
