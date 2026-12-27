//! 決めた所に着いたときに、プロセスを待たせるか、割り込みを行う。試験のビルドだけにある。

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::sync::OnceLock;

type Action = Box<dyn FnOnce()>;

thread_local! {
    static INTERRUPT: RefCell<Option<(&'static str, Action)>> = const { RefCell::new(None) };
    static PART: Cell<u32> = const { Cell::new(0) };
}

/// 止められる所のすべて。試験は、この一覧を順に試す
pub const POINTS: [&str; 63] = [
    "claim:written",
    "claim:placed",
    "init:locked",
    "init:created",
    "init:written",
    "init:committed",
    "init:wal",
    "init:ready",
    "init:checked",
    "init:placed",
    "change:locked",
    "change:begun",
    "change:decided",
    "change:applied",
    "change:committed",
    "light:applied",
    "note:ready",
    "note:aside",
    "note:placed",
    "note:started",
    "note:written",
    "note:synced",
    "export:noted",
    "export:reading",
    "export:written",
    "export:placed",
    "backup:noted",
    "backup:copied",
    "backup:filled",
    "backup:named",
    "backup:placed",
    "backup:removed",
    "restore:kept",
    "restore:copying",
    "restore:noted",
    "restore:ready",
    "restore:writing",
    "restore:written",
    "restore:aside",
    "restore:cleared",
    "restore:placed",
    "index:locked",
    "index:made",
    "index:begun",
    "index:applied",
    "index:committed",
    "archive:staged",
    "archive:placed",
    "archive:listed",
    "redact:staged",
    "redact:placed",
    "redact:listed",
    "redact:copies",
    "redact:noted",
    "redact:committed",
    "redact:said",
    "redact:copying",
    "redact:rewritten",
    "redact:backup",
    "redact:index",
    "redact:packed",
    "redact:truncated",
    "redact:done",
];
/// 止める所の名前を渡す環境変数
pub const STOP_AT: &str = "KBP_STORE_TEST_STOP_AT";
/// 止まる所に着いた合図
pub const REACHED: &str = "<<reached>>";

/// このスレッドが次に `point` に着いたときに、一度だけ `action` を行う
pub fn interrupt(point: &'static str, action: impl FnOnce() + 'static) {
    INTERRUPT.set(Some((point, Box::new(action))));
}

/// 変更を一つ書く前。`change:part:<何番目か>` で止められる
pub fn part() {
    PART.set(PART.get() + 1);
    if stop_point().is_some() {
        stop_at(&format!("change:part:{}", PART.get()));
    }
}

/// 頼まれた割り込みを行う。`point` で止めるように頼まれていれば、合図を出し、
/// 強制終了されるまで待つ
pub fn at(point: &str) {
    assert!(POINTS.contains(&point), "一覧にない所: {point}");
    if INTERRUPT.with_borrow(|own| own.as_ref().is_some_and(|(at, _)| *at == point)) {
        let (_, action) = INTERRUPT.take().unwrap();
        action();
    }
    stop_at(point);
}

/// 頼まれた、止める所。1行書くたびに通るので、環境変数は一度だけ読む
fn stop_point() -> Option<&'static str> {
    static POINT: OnceLock<Option<String>> = OnceLock::new();
    POINT.get_or_init(|| std::env::var(STOP_AT).ok()).as_deref()
}

fn stop_at(point: &str) {
    if stop_point() == Some(point) {
        println!("{REACHED}");
        std::io::stdout().flush().unwrap();
        loop {
            std::thread::park();
        }
    }
}
