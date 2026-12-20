//! ウィンドウの位置を、窓から取って返すことと、次の起動で戻すこと。戻してよいかの判定は
//! `rviewer_core::placement`。
//!
//! 窓はイベント ループが回り出してから作られる。winit の `resumed` は、その直前にディスプレイの一覧を
//! 調べられる形で呼ばれるので、そこで位置を渡す。窓は見えないまま位置が決まるので、違う位置に出てから
//! 動くことがない。Wayland では、アプリから位置を取ることも決めることもできないので、何もしない。

use std::cell::RefCell;
use std::rc::Rc;

use rviewer_core::config::Config;
use rviewer_core::placement::{Discard, Display, WindowPosition, restore};
use slint::winit_030::{CustomApplicationHandler, EventResult, WinitWindowAccessor, winit};
use slint::{ComponentHandle, PhysicalPosition};
use winit::event_loop::ActiveEventLoop;
use winit::monitor::MonitorHandle;

use crate::session::{DEFAULT_SIZE, parse_geometry};
use crate::{MainWindow, errlog};

/// 終了するときの窓の状態。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndState {
    /// ふつうの窓。位置が取れないとき (Wayland など) は `None`。
    Normal(Option<WindowPosition>),
    /// 最大化か最小化。大きさも位置も、ふつうの窓のものではない。
    MaximizedOrMinimized,
}

/// 終了するときの窓の状態を取る部品。
pub type EndStateProbe = Box<dyn Fn(&slint::Window) -> EndState>;

/// 実際の窓から取る。`slint::Window::position` は、取れないときに (0, 0) を返すので使わない。
pub fn end_state(window: &slint::Window) -> EndState {
    window
        .with_winit_window(|w| {
            if w.is_minimized() == Some(true) || w.is_maximized() {
                return EndState::MaximizedOrMinimized;
            }
            let displays: Vec<Display> =
                w.available_monitors().filter_map(|m| display(&m)).collect();
            // 一覧が空のものを保存すると、次の起動で読めない
            let position = w
                .outer_position()
                .ok()
                .filter(|_| !displays.is_empty())
                .map(|p| WindowPosition::new(p.x, p.y, displays));
            EndState::Normal(position)
        })
        .unwrap_or(EndState::Normal(None))
}

/// 窓を作る直前に、保存した位置を渡す部品。窓を作る前に登録し、中身 (`set`) は窓の部品ができてから入れる。
pub struct Restorer(Rc<RefCell<Option<Pending>>>);

struct Pending {
    ui: slint::Weak<MainWindow>,
    saved: Option<WindowPosition>,
    /// 窓の幅 (論理 px)。
    width: f32,
}

impl Restorer {
    /// バックエンドを選んで登録する。`MainWindow::new` より前に呼ぶ。失敗したとき (`SLINT_BACKEND` が
    /// 使えない名前のときなど) は、記録だけして続ける。位置は戻らず、`MainWindow::new` がバックエンドを選ぶ。
    pub fn register() -> Self {
        let pending = Rc::default();
        if let Err(e) = slint::BackendSelector::new()
            .with_winit_custom_application_handler(Handler(Rc::clone(&pending)))
            .select()
        {
            errlog::write(&format!(
                "[rviewer] ウィンドウの位置を復元せずに起動します: {e}"
            ));
        }
        Restorer(pending)
    }

    /// 窓と、保存した位置を渡す。イベント ループを回す前に呼ぶ。
    pub fn set(&self, ui: &MainWindow, cfg: &Config) {
        *self.0.borrow_mut() = Some(Pending {
            ui: ui.as_weak(),
            saved: cfg.window_position.clone(),
            width: parse_geometry(&cfg.geometry).unwrap_or(DEFAULT_SIZE).0,
        });
    }
}

struct Handler(Rc<RefCell<Option<Pending>>>);

impl CustomApplicationHandler for Handler {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) -> EventResult {
        // 最初の 1 回だけ動く
        let pending = self.0.borrow_mut().take();
        if let Some(pending) = pending {
            let result = pending.apply(event_loop);
            errlog::debug(|| format!("ウィンドウの位置: {result}"));
        }
        EventResult::Propagate
    }
}

impl Pending {
    /// 位置を戻せるなら窓に渡す。返すのは記録に書く結果。
    fn apply(self, event_loop: &ActiveEventLoop) -> String {
        if is_wayland(event_loop) {
            return "復元しない (Wayland)".into();
        }
        let Some(saved) = self.saved else {
            return "復元しない (保存なし)".into();
        };
        let monitors: Vec<MonitorHandle> = event_loop.available_monitors().collect();
        let now: Vec<Display> = monitors.iter().filter_map(display).collect();
        let width = physical_width(self.width, monitors.iter().map(|m| m.scale_factor()));
        match restore(&saved, &now, width) {
            Ok((x, y)) => {
                let Some(ui) = self.ui.upgrade() else {
                    return "復元しない (窓が無い)".into();
                };
                ui.window().set_position(PhysicalPosition::new(x, y));
                format!("復元した ({x}, {y})")
            }
            Err(reason) => {
                let reason = match reason {
                    Discard::DisplaysChanged => "ディスプレイの構成が違う",
                    Discard::OffScreen => "画面の外",
                };
                format!("破棄した ({reason})。保存: {saved:?}、今のディスプレイ: {now:?}")
            }
        }
    }
}

/// Wayland で動いているか。
fn is_wayland(event_loop: &ActiveEventLoop) -> bool {
    #[cfg(target_os = "linux")]
    {
        use winit::platform::wayland::ActiveEventLoopExtWayland;
        event_loop.is_wayland()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = event_loop;
        false
    }
}

/// winit のモニターを `Display` にする。大きさが 0 のものは `None`。
fn display(m: &MonitorHandle) -> Option<Display> {
    let (pos, size) = (m.position(), m.size());
    (size.width > 0 && size.height > 0).then_some(Display {
        x: pos.x,
        y: pos.y,
        width: size.width,
        height: size.height,
    })
}

/// 論理 px の幅を物理 px にする。どのディスプレイの拡大率になるかは窓を作るまで決まらないので、
/// 最も小さい拡大率を使う (幅を小さめに見て、迷う位置では戻さない)。
fn physical_width(logical: f32, scales: impl Iterator<Item = f64>) -> u32 {
    let scale = scales.reduce(f64::min).unwrap_or(1.0);
    (f64::from(logical) * scale).round() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_width_uses_the_smallest_scale() {
        assert_eq!(physical_width(1000.0, [1.5, 1.25, 2.0].into_iter()), 1250);
        assert_eq!(physical_width(1000.0, [1.0].into_iter()), 1000);
        assert_eq!(physical_width(1000.0, std::iter::empty()), 1000);
    }
}
