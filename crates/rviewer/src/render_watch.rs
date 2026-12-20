//! 起動の監視と描画の記録 (issue #4: 窓の中が黒いまま、白いままになる)。
//!
//! 窓を出してから 10 秒の時点で、最初の 1 枚が描かれていないか、UI スレッドが応答しないときだけ、
//! `error.log` に 1 回書く。`RVIEWER_DEBUG=1` のときは、描画の方式と最初の 1 枚も書く。
//! 描いたものが画面に出なかったことは、内側からは分からない (記録は正常なときと同じになる)。
//! 誤って「異常」と書かないよう、迷う状態では書かない。

use std::ffi::{CStr, c_char};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use slint::{ComponentHandle, GraphicsAPI, RenderingState};

use crate::{MainWindow, errlog, winos};

/// 窓を出してから確かめるまでの時間。
const DELAY: Duration = Duration::from_secs(10);
/// UI スレッドの応答を待つ時間。
const REPLY_LIMIT: Duration = Duration::from_secs(5);
/// 描かれていないと見えたときに、もう一度確かめるまでの時間。画面が点いた直後や、最小化から戻した直後で、
/// 描画がこれからのときに、誤って書かないため。
const RECHECK: Duration = Duration::from_secs(3);
/// 待つ時間を数える単位。
const TICK: Duration = Duration::from_millis(100);
/// 1 回の `TICK` がこれより長くかかったら、PC がスリープしていたとみなす。
const JUMP: Duration = Duration::from_secs(2);

const WORKAROUND: &str = "続くときは、環境変数 SLINT_BACKEND=winit-software を付けて起動すると、直ることがあります (OpenGL を使わずに描きます)。";

/// 判定の入力。
#[derive(Debug, Clone, Copy)]
struct Status {
    /// 描画の通知を使えるか (software は使えない)。
    notifier: bool,
    /// 最初の 1 枚が描かれたか (`notifier` が false なら意味が無い)。
    drawn: bool,
    /// UI スレッドが応答したか。
    responded: bool,
    /// 窓が見える状態か (最小化していない、かつ画面が点いている)。応答が無ければ分からないので false。
    visible: bool,
}

/// `error.log` に書く文。正常なときと、異常と言い切れないときは None。
fn verdict(s: Status) -> Option<String> {
    let what = if !s.responded {
        let first = match (s.notifier, s.drawn) {
            (false, _) => "不明",
            (true, true) => "描いた",
            (true, false) => "描いていない",
        };
        format!(
            "起動の監視: UI スレッドが {} 秒以内に応答しません (最初の 1 枚: {first})。",
            REPLY_LIMIT.as_secs()
        )
    } else if s.notifier && !s.drawn && s.visible {
        "起動の監視: 窓を出しましたが、最初の 1 枚が描かれていません (UI スレッドは応答しています)。"
            .to_string()
    } else {
        return None;
    };
    Some(format!("[rviewer] {what}{WORKAROUND}"))
}

#[derive(Debug, PartialEq, Eq)]
enum Waited<T> {
    Got(T),
    TimedOut,
    /// 送り手が無くなった (イベント ループが終わり、確認の処理が捨てられた)。
    Closed,
}

/// `rx` に届くのを `limit` だけ待つ。時刻の差ではなく `TICK` の回数で数えるので、PC のスリープで時間が
/// 飛んでも、待ったことにはならない。スリープしていたときと `paused` の間は、数え直す。
fn wait<T>(rx: &Receiver<T>, limit: Duration, paused: impl Fn() -> bool) -> Waited<T> {
    let mut left = limit;
    while !left.is_zero() {
        let start = Instant::now();
        match rx.recv_timeout(TICK) {
            Ok(v) => return Waited::Got(v),
            Err(RecvTimeoutError::Disconnected) => return Waited::Closed,
            Err(RecvTimeoutError::Timeout) => {}
        }
        left = if start.elapsed() > JUMP || paused() {
            limit
        } else {
            left.saturating_sub(TICK)
        };
    }
    Waited::TimedOut
}

/// 監視の終わりを伝える。イベント ループが終わったら落とす。落とした後は何も書かない。
#[must_use]
pub struct Watch {
    finished: Arc<AtomicBool>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.finished.store(true, Ordering::SeqCst);
    }
}

/// 描画の通知を登録し、監視を始める。UI スレッドで、`ui.show()` の前に呼ぶ。
pub fn install(ui: &MainWindow) -> Watch {
    let drawn = Arc::new(AtomicBool::new(false));
    let flag = drawn.clone();
    let registered = ui.window().set_rendering_notifier(move |state, api| {
        match state {
            RenderingState::RenderingSetup => errlog::debug(|| describe(api)),
            // 2 枚目からはフラグを見るだけ
            RenderingState::AfterRendering if !flag.load(Ordering::Relaxed) => {
                flag.store(true, Ordering::Relaxed);
                errlog::debug(|| "描画: 最初の 1 枚を描いた".into());
            }
            _ => {}
        }
    });
    if let Err(e) = &registered {
        errlog::debug(|| format!("描画: 通知を使えない (software では正常): {e}"));
    }
    let notifier = registered.is_ok();
    let finished = Arc::new(AtomicBool::new(false));
    let watch = Watch {
        finished: finished.clone(),
    };
    let weak = ui.as_weak();
    let in_menu = winos::menu_probe();
    let spawned = std::thread::Builder::new()
        .name("render-watch".into())
        .spawn(move || monitor(&weak, notifier, &drawn, &finished, in_menu));
    if let Err(e) = spawned {
        errlog::debug(|| format!("起動の監視を始められない: {e}"));
    }
    watch
}

/// 監視の本体 (別スレッド)。
fn monitor(
    weak: &slint::Weak<MainWindow>,
    notifier: bool,
    drawn: &AtomicBool,
    finished: &AtomicBool,
    in_menu: impl Fn() -> bool,
) {
    std::thread::sleep(DELAY);
    // 描かれていないときだけ、もう一度確かめてから書く。応答なしは、固まったまま終了されることが
    // あるので、すぐ書く。
    for last in [false, true] {
        let (tx, rx) = channel();
        let weak = weak.clone();
        let sent = slint::invoke_from_event_loop(move || {
            let _ = tx.send(weak.upgrade().is_some_and(|ui| is_visible(&ui)));
        });
        if sent.is_err() {
            return; // イベント ループが終わっている
        }
        // 右クリックのメニューを開いている間は、応答が無くても正常
        let reply = match wait(&rx, REPLY_LIMIT, &in_menu) {
            Waited::Got(visible) => Some(visible),
            Waited::TimedOut => None,
            Waited::Closed => return,
        };
        let Some(text) = verdict(Status {
            notifier,
            drawn: drawn.load(Ordering::Relaxed),
            responded: reply.is_some(),
            visible: reply.unwrap_or(false),
        }) else {
            return;
        };
        if finished.load(Ordering::SeqCst) {
            return;
        }
        if last || reply.is_none() {
            errlog::write(&text);
            return;
        }
        std::thread::sleep(RECHECK);
    }
}

/// 窓が見える状態か。分からなければ false。UI スレッドで呼ぶ。
fn is_visible(ui: &MainWindow) -> bool {
    use slint::winit_030::WinitWindowAccessor;
    let window = ui.window();
    window.is_visible()
        && window.with_winit_window(|w| w.is_minimized() != Some(true)) == Some(true)
        && winos::display_on()
}

/// 描画の方式と、OpenGL の製造元、名前、版。
fn describe(api: &GraphicsAPI<'_>) -> String {
    let GraphicsAPI::NativeOpenGL { get_proc_address } = api else {
        return "描画の準備: OpenGL 以外".into();
    };
    let get = get_proc_address(c"glGetString");
    let [vendor, renderer, version] =
        // GL_VENDOR、GL_RENDERER、GL_VERSION
        [0x1F00, 0x1F01, 0x1F02].map(|name| gl_string(get, name));
    format!("描画の準備: OpenGL (製造元: {vendor}、名前: {renderer}、版: {version})")
}

/// `glGetString` の値。取れなければ「不明」。
fn gl_string(get: *const std::ffi::c_void, name: u32) -> String {
    if get.is_null() {
        return "不明".into();
    }
    // SAFETY: get は NULL でない glGetString の番地。型は `const GLubyte *glGetString(GLenum)` で、
    // 呼び出し規約は Windows では stdcall、ほかは C (extern "system")。
    let get: unsafe extern "system" fn(u32) -> *const c_char = unsafe { std::mem::transmute(get) };
    // SAFETY: 描画の通知の中なので、OpenGL のコンテキストは有効。値を読むだけで状態は変えない。
    let s = unsafe { get(name) };
    if s.is_null() {
        return "不明".into();
    }
    // SAFETY: NULL でなければ、NUL で終わる静的な文字列。
    unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: Status = Status {
        notifier: true,
        drawn: true,
        responded: true,
        visible: true,
    };

    #[test]
    fn normal_start_writes_nothing() {
        assert_eq!(verdict(OK), None);
    }

    #[test]
    fn missing_first_frame_is_reported_with_workaround() {
        let t = verdict(Status { drawn: false, ..OK }).unwrap();
        assert!(t.contains("最初の 1 枚が描かれていません"));
        assert!(t.contains("SLINT_BACKEND=winit-software"));
    }

    #[test]
    fn no_response_is_reported_even_if_not_visible() {
        for notifier in [true, false] {
            for drawn in [true, false] {
                for visible in [true, false] {
                    let t = verdict(Status {
                        notifier,
                        drawn,
                        responded: false,
                        visible,
                    })
                    .unwrap();
                    assert!(t.contains("応答しません"));
                    assert!(t.contains("SLINT_BACKEND=winit-software"));
                    assert_eq!(t.contains("不明"), !notifier);
                }
            }
        }
    }

    #[test]
    fn without_notifier_a_responding_window_is_fine() {
        let s = Status {
            notifier: false,
            drawn: false,
            ..OK
        };
        assert_eq!(verdict(s), None);
    }

    /// 最小化と消灯では、描かれていなくても異常としない。
    #[test]
    fn hidden_window_is_not_reported() {
        let s = Status {
            drawn: false,
            visible: false,
            ..OK
        };
        assert_eq!(verdict(s), None);
    }

    #[test]
    fn wait_tells_reply_timeout_and_end() {
        let (tx, rx) = channel();
        tx.send(1).unwrap();
        assert_eq!(wait(&rx, TICK, || false), Waited::Got(1));
        assert_eq!(wait(&rx, TICK, || false), Waited::TimedOut);
        drop(tx);
        assert_eq!(wait(&rx, TICK, || false), Waited::Closed);
    }

    #[test]
    fn wait_restarts_while_paused() {
        let (_tx, rx) = channel::<()>();
        let n = std::cell::Cell::new(0);
        let paused = || {
            n.set(n.get() + 1);
            n.get() == 2
        };
        assert_eq!(wait(&rx, TICK * 2, paused), Waited::TimedOut);
        assert_eq!(n.get(), 4, "2 回目で数え直し、そこから 2 回待つ");
    }
}
