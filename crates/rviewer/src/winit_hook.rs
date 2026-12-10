// コピー元: /home/chiba/git/rmemo/crates/rmemo/src/winit_hook.rs (コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07)。
// 1 番目の処理 (`ModifiersChanged`) だけを写した。IME の処理は写していない。
//! winit のイベントを Slint より先に見る。
//!
//! `ModifiersChanged`: xkb の Control の状態 (CapsLock を Ctrl にする `caps:ctrl_modifier` を含む) を、
//! Slint に Control キーの押下として教える。Slint は Ctrl が押されているかを Ctrl キーそのものの
//! 押下だけで判断するので、これが無いと CapsLock を Ctrl として使えない (U10)。
//! 離したときは、Slint が次のイベントで保持していない修飾キーを自分で下ろす。

use std::cell::Cell;

use slint::ComponentHandle;
use slint::platform::{Key, WindowEvent};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use winit::event::WindowEvent as WE;

use crate::MainWindow;

/// Control の状態が「離れている」から「押されている」に変わったときだけ true (Slint に押下を教える)。
fn ctrl_pressed_edge(last: bool, now: bool) -> bool {
    now && !last
}

pub fn install(ui: &MainWindow) {
    let last_ctrl = Cell::new(false);
    ui.window().on_winit_window_event(move |win, ev| {
        if let WE::ModifiersChanged(m) = ev {
            let c = m.state().control_key();
            if ctrl_pressed_edge(last_ctrl.get(), c) {
                win.dispatch_event(WindowEvent::KeyPressed {
                    text: char::from(Key::Control).to_string().into(),
                });
            }
            last_ctrl.set(c);
        }
        EventResult::Propagate
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_press_edge_is_reported() {
        assert!(ctrl_pressed_edge(false, true));
        assert!(!ctrl_pressed_edge(true, true));
        assert!(!ctrl_pressed_edge(true, false));
        assert!(!ctrl_pressed_edge(false, false));
    }
}
