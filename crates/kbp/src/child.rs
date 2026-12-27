//! ほかの実行ファイルを、決めた環境で起こし、上限までの時間と大きさで、返事を読む（`docs/detail.md` の2章）。

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread::{sleep, spawn};
use std::time::{Duration, Instant};

/// 渡す環境変数。OSの部品と、一時ファイルと、暦に要るもの。エージェントから渡された担当、読む相手、
/// 会話の値のファイル、発端、鍵が混ざらないように、ほかは渡さない
const PASSED: [&str; 5] = ["SystemRoot", "TEMP", "TMP", "TMPDIR", "TZ"];
/// 終わったかを見る間隔
const INTERVAL: Duration = Duration::from_millis(5);

/// 読む警告の大きさの上限。バイト数
const HEARD: u64 = 64 << 10;

/// 返事を読めなかった訳
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// 起こせない
    NotStarted,
    /// 上限までに終わらない
    TimedOut,
    /// 返事が大きすぎるか、途中で切れた
    Broken,
}

/// 決めた環境変数だけを渡す命令。引数と、足す環境変数は、呼ぶ側が付ける
pub fn command(program: &Path) -> Command {
    let passed = PASSED
        .iter()
        .filter_map(|name| Some((*name, std::env::var_os(name)?)));
    let mut own = Command::new(program);
    own.env_clear().envs(passed);
    if let Some(folder) = program.parent() {
        // 今のフォルダにある部品を、読み込ませない
        own.current_dir(folder);
    }
    own
}

/// 標準出力と、成功で終わったか。`deadline` までに終わらないか、`largest` バイトを超えれば、止める
pub fn run(
    command: &mut Command,
    input: Option<Vec<u8>>,
    largest: u64,
    deadline: Instant,
) -> Result<(Vec<u8>, bool), Stopped> {
    run_heard(command, input, largest, deadline, None)
}

/// [`run`] と同じ。`heard` があれば、標準エラーの初めの方も読む
pub fn run_heard(
    command: &mut Command,
    input: Option<Vec<u8>>,
    largest: u64,
    deadline: Instant,
    heard: Option<&mut Vec<u8>>,
) -> Result<(Vec<u8>, bool), Stopped> {
    let given = input.as_ref().map_or_else(Stdio::null, |_| Stdio::piped());
    let errors = heard.as_ref().map_or_else(Stdio::null, |_| Stdio::piped());
    let mut child = command
        .stdin(given)
        .stdout(Stdio::piped())
        .stderr(errors)
        .spawn()
        .map_err(|_| Stopped::NotStarted)?;
    if let Some((mut to, input)) = child.stdin.take().zip(input) {
        // 相手が先に終われば書けないが、終了コードで分かる
        spawn(move || drop(to.write_all(&input)));
    }
    let told = child.stderr.take().map(|mut own| {
        let (send, receive) = channel();
        spawn(move || {
            let mut all = Vec::new();
            let _ = (&mut own).take(HEARD).read_to_end(&mut all);
            // 上限を超えた分も受けて、相手を止めない
            let _ = std::io::copy(&mut own, &mut std::io::sink());
            let _ = send.send(all);
        });
        receive
    });
    let output = child.stdout.take();
    let (send, receive) = channel();
    // 読み続けないと、出力の多い相手が書けずに止まる。相手がさらに起こしたものが出力を持ち続けても
    // 待たないように、このスレッドの終わりは待たない
    spawn(move || {
        let mut all = Vec::new();
        let read = output.map(|own| own.take(largest + 1).read_to_end(&mut all));
        let _ = send.send(matches!(read, Some(Ok(_))).then_some(all));
    });
    let left = deadline.saturating_duration_since(Instant::now());
    let read = match receive.recv_timeout(left) {
        Ok(Some(all)) if all.len() as u64 <= largest => Ok(all),
        Err(RecvTimeoutError::Timeout) => Err(Stopped::TimedOut),
        _ => Err(Stopped::Broken),
    };
    let done = read.and_then(|all| Ok((all, ended(&mut child, deadline)?)));
    let done = done.and_then(|own| {
        if let Some((to, told)) = heard.zip(told) {
            let left = deadline.saturating_duration_since(Instant::now());
            *to = told.recv_timeout(left).map_err(|_| Stopped::TimedOut)?;
        }
        Ok(own)
    });
    if done.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    done
}

/// `deadline` までに終われば、成功したか
fn ended(child: &mut Child, deadline: Instant) -> Result<bool, Stopped> {
    loop {
        if let Some(status) = child.try_wait().map_err(|_| Stopped::Broken)? {
            return Ok(status.success());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Stopped::TimedOut);
        }
        sleep(left.min(INTERVAL));
    }
}

/// `PATH` から探す。OSに任せると、今のフォルダも見ることがあるので、絶対パスのフォルダだけを見る
pub fn find(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let folders = std::env::var_os("PATH")?;
    let mut all = std::env::split_paths(&folders).filter(|own| Path::is_absolute(own));
    all.find_map(|folder| Some(folder.join(&file)).filter(|own| own.is_file()))
}
