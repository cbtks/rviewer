#![cfg_attr(windows, windows_subsystem = "windows")]
// コピー元: /home/chiba/git/rmemo/crates/rmemo/src/main.rs (コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07)。起動の流れ (窓を作る、app_id、Windows のメニューバーの分の窓の高さ) を写した。

mod cli;
mod clipboard;
mod dialogs;
mod keys;
mod menu;
mod session;
mod shell;
mod theme;
mod winos;

#[cfg(test)]
mod tests;

use std::rc::Rc;
use std::sync::Arc;

use rviewer_core::appearance;
use rviewer_core::config::Config;
use rviewer_core::model::SystemBackend;
use rviewer_core::osdep::{Env, Os};
use slint::ComponentHandle;

slint::include_modules!();

fn main() -> Result<(), slint::PlatformError> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match cli::parse(&args) {
        cli::Cli::Run => {}
        cli::Cli::Help => {
            winos::attach_parent_console();
            let path = Config::at(Os::current(), &Env::from_process()).path;
            println!("{}", cli::help_text(&path));
            return Ok(());
        }
        cli::Cli::Version => {
            winos::attach_parent_console();
            println!("{}", cli::version_text());
            return Ok(());
        }
    }
    let result = run();
    if let Err(e) = &result {
        eprintln!("[rviewer] 起動に失敗: {e}");
    }
    result
}

fn run() -> Result<(), slint::PlatformError> {
    // 設定の場所は osdep が決める (`RVIEWER_DIR` があればその下)。
    let cfg = Config::at(Os::current(), &Env::from_process()).load();
    let ui = MainWindow::new()?;
    // .desktop の StartupWMClass と揃える。ウィンドウを作った後、表示の前に呼ぶ。
    slint::set_xdg_app_id("io.github.cbtks.Rviewer")?;
    let handle = shell::Shell::install(
        &ui,
        cfg,
        Arc::new(SystemBackend::new()),
        shell::Deps {
            clipboard: Box::new(clipboard::SystemClipboard::new()),
            runner: shell::thread_runner(),
            system_dark: Arc::new(appearance::system_prefers_dark),
            probe_runner: shell::thread_probe_runner(),
            clock: shell::real_clock(),
            picker: Rc::new(dialogs::RfdPicker),
            os: Os::current(),
            env: Env::from_process(),
        },
    );
    ui.show()?;
    shell::focus_initial(&ui);
    #[cfg(windows)]
    {
        // 窓 (HWND) はイベントループが回り出してから作られる。作られたら、メニューバーの分だけ窓を
        // 高くする (W2)。メニューバーが遅れて付いたときのために、もう一度行う。
        let weak = ui.as_weak();
        let shell_weak = Rc::downgrade(&handle);
        let _ = slint::spawn_local(async move {
            use slint::winit_030::WinitWindowAccessor;
            let Some(ui) = weak.upgrade() else { return };
            if ui.window().winit_window().await.is_err() {
                return;
            }
            // 窓ができたので、タイトルバーなどに外観を当てる (起動時はまだ窓が無く当てられない)
            if let Some(shell) = shell_weak.upgrade() {
                shell.borrow().apply_chrome();
            }
            let fitted = winos::fit_frame_to_menu(ui.window());
            let weak = ui.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_millis(300), move || {
                if !fitted && let Some(ui) = weak.upgrade() {
                    winos::fit_frame_to_menu(ui.window());
                }
            });
        });
    }
    slint::run_event_loop()?;
    drop(handle);
    Ok(())
}
