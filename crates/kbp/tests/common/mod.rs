//! ビルドしたコマンドを、一時フォルダの場所を渡して起動する。返事は、いつも約束の形と照らす。

#![allow(dead_code, reason = "読み込む側ごとに、使うものが違う")]

pub mod copies;
pub mod example;
pub mod opening;
pub mod repos;
pub mod shape;
pub mod world;

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::Value;

/// 場所を決める環境変数。どの試験でも、一時フォルダを指すか、なくす
pub const PLACES: [&str; 5] = [
    "LOCALAPPDATA",
    "APPDATA",
    "HOME",
    "XDG_DATA_HOME",
    "XDG_CONFIG_HOME",
];
const OURS: [&str; 8] = [
    "TZ",
    "KBP_ACTOR",
    "KBP_FOR",
    "KBP_AI",
    "KBP_SOURCE",
    "KBP_SPACE",
    "KBP_DATA",
    "KBP_CONFIG",
];

/// 最初の人の名前（架空）
pub const OWNER: &str = "架空の持ち主";

/// 一時フォルダと、そこに作る領域。終わりに消す
pub struct Place {
    pub dir: PathBuf,
    env: Vec<(String, String)>,
}

pub struct Out {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Out {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.stdout).unwrap_or_else(|_| panic!("{}", self.stdout))
    }
}

impl Place {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        // プロセスの番号は使い回されるので、途中で止まった試験の残りと、名前が重なることがある
        let dir = loop {
            let next = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("kbp-cli-{}-{next}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            match fs::create_dir(&dir) {
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                made => {
                    made.unwrap();
                    break dir;
                }
            }
        };
        let env = PLACES.map(|name| (name.into(), dir.join(name).to_str().unwrap().into()));
        let mut own = Self {
            dir,
            env: env.into(),
        };
        // このPCに本物の `wmh` があっても、呼ばない
        own.env.push(("PATH".into(), own.path("PATH")));
        own
    }

    pub fn path(&self, name: &str) -> String {
        self.dir.join(name).to_str().unwrap().into()
    }

    /// 環境変数を足した、同じ場所
    pub fn with(&self, env: &[(&str, &str)]) -> Caller<'_> {
        let mut own = Caller {
            place: self,
            program: env!("CARGO_BIN_EXE_kbp").into(),
            env: self.env.clone(),
        };
        for (name, value) in env {
            own = own.set(name, value);
        }
        own
    }

    pub fn run(&self, args: &[&str]) -> Out {
        self.with(&[]).run(args, None)
    }

    /// 名前だけの担当で、領域を作る
    pub fn init(&self) {
        self.with(&[]).ok("init", &["--admin-name", OWNER], None);
    }

    /// OSごとの決まった場所。`name` は、Windowsでの環境変数の名前
    pub fn root_of(&self, name: &str) -> PathBuf {
        self.dir.join(match name {
            _ if cfg!(windows) => format!("{name}/cosmos"),
            _ if cfg!(target_os = "macos") => "HOME/Library/Application Support/cosmos".into(),
            "APPDATA" => "XDG_CONFIG_HOME/cosmos".into(),
            _ => "XDG_DATA_HOME/cosmos".into(),
        })
    }

    pub fn db(&self) -> PathBuf {
        self.root_of("LOCALAPPDATA").join("main/ocean/kbp.sqlite3")
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let removed = fs::remove_dir_all(&self.dir);
        if !std::thread::panicking() {
            removed.expect("一時フォルダが消せない");
        }
    }
}

/// 領域を、フォルダごと写す
pub fn copy_folder(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for own in fs::read_dir(from).unwrap() {
        let own = own.unwrap();
        let next = to.join(own.file_name());
        match own.file_type().unwrap().is_dir() {
            true => copy_folder(&own.path(), &next),
            false => drop(fs::copy(own.path(), next).unwrap()),
        }
    }
}

#[derive(Clone)]
pub struct Caller<'a> {
    pub place: &'a Place,
    pub program: PathBuf,
    env: Vec<(String, String)>,
}

impl Caller<'_> {
    pub fn set(mut self, name: &str, value: &str) -> Self {
        self = self.unset(name);
        self.env.push((name.into(), value.into()));
        self
    }

    pub fn unset(mut self, name: &str) -> Self {
        self.env.retain(|(own, _)| own != name);
        self
    }

    pub fn run(&self, args: &[&str], input: Option<&[u8]>) -> Out {
        let mut command = Command::new(&self.program);
        PLACES
            .iter()
            .chain(&OURS)
            .for_each(|name| _ = command.env_remove(name));
        let mut child = command
            .args(args)
            .envs(self.env.iter().map(|(name, value)| (name, value)))
            .current_dir(&self.place.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // 読まずに断る操作では、書けないことがある
        let _ = child
            .stdin
            .take()
            .unwrap()
            .write_all(input.unwrap_or_default());
        let out = child.wait_with_output().unwrap();
        let text = |own| String::from_utf8(own).unwrap();
        Out {
            code: out.status.code().unwrap(),
            stdout: text(out.stdout),
            stderr: text(out.stderr),
        }
    }

    /// `--json` で呼び、返事の全体を、約束の形、終了コード、標準エラーの操作IDと照らして返す。
    ///
    /// ふつうの試験にはWMHがないので、覚えている状態で決めた、WMHの報告と文書をまだ読んでいないか読めない、という知らせが
    /// 付く。例と比べられるように、ここで除く。代役のWMHに尋ねる呼び出し（`stand_in.rs`）では、除かない
    pub fn call(&self, op: &str, args: &[&str], input: Option<&str>) -> Value {
        let mut all: Vec<&str> = op.split(' ').chain(args.iter().copied()).collect();
        if input.is_some() {
            all.extend(["--input", "-"]);
        }
        all.push("--json");
        self.reply(op, &all, input)
    }

    pub fn reply(&self, op: &str, args: &[&str], input: Option<&str>) -> Value {
        let out = self.run(args, input.map(str::as_bytes));
        let mut own = out.json();
        // 試すだけの返事は、約束の形にない。外側だけを確かめる
        let dry = args.contains(&"--dry-run");
        shape::check(if dry { "--dry-run" } else { op }, &own, out.code);
        let told = match own["op"].as_str() {
            Some(op) => format!("op: {op}\n"),
            None => String::new(),
        };
        assert_eq!(out.stderr, told, "{args:?}");
        let moved = self.env.iter().any(|(name, _)| name == "KBP_CONFIG");
        let asks = self.place.dir.join("bin").exists() && !moved;
        if let Some(all) = own.get_mut("warnings").and_then(Value::as_array_mut)
            && !asks
        {
            let unread = ["WMHの報告と文書は、まだ", "「WMH」を読めない"];
            all.retain(|own| {
                let message = own["message"].as_str().unwrap_or_default();
                own["code"] != "stale_source" && !unread.iter().any(|one| message.starts_with(one))
            });
        }
        own
    }

    pub fn ok(&self, op: &str, args: &[&str], input: Option<&str>) -> Value {
        let own = self.call(op, args, input);
        assert_eq!(own["ok"], true, "{op} {args:?}: {own}");
        own
    }

    /// 断られることを確かめ、`error` を返す
    pub fn refused(&self, op: &str, args: &[&str], input: Option<&str>, code: &str) -> Value {
        let own = self.call(op, args, input);
        assert_eq!(own["error"]["code"], code, "{op} {args:?}: {own}");
        own["error"].clone()
    }
}

pub fn contract(path: &str) -> Value {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contracts");
    serde_json::from_str(&fs::read_to_string(root.join(path)).unwrap()).unwrap()
}

/// 二つの操作を、別々のプロセスから同時に行い、二つの返事を返す
pub fn at_once(
    one: impl FnOnce() -> Value + Send,
    two: impl FnOnce() -> Value + Send,
) -> [Value; 2] {
    std::thread::scope(|scope| {
        let (one, two) = (scope.spawn(one), scope.spawn(two));
        [one.join().unwrap(), two.join().unwrap()]
    })
}

/// 抜けるとき（失敗して抜けるときも）に、並んで回る側へ終わりを知らせる
pub struct End<'a>(pub &'a std::sync::atomic::AtomicBool);

impl Drop for End<'_> {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}
