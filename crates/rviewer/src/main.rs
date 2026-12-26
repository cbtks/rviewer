#![cfg_attr(windows, windows_subsystem = "windows")]
// コピー元: /home/chiba/git/rmemo/crates/rmemo/src/main.rs (コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07)。起動の流れ (窓を作る、app_id、Windows のメニューバーの分の窓の高さ) を写した。

mod cli;
mod clipboard;
mod dialogs;
mod errlog;
mod keys;
mod menu;
mod placement;
mod render_watch;
mod session;
mod shell;
mod theme;
mod winit_hook;
mod winos;

#[cfg(test)]
mod icon_file;
#[cfg(test)]
mod tests;

use std::rc::Rc;
use std::sync::Arc;

use rviewer_core::appearance;
use rviewer_core::config::Config;
use rviewer_core::model::{Input, SystemBackend};
use rviewer_core::osdep::{Env, Os};
use rviewer_core::xmemo;
use slint::ComponentHandle;

slint::include_modules!();

fn main() -> Result<(), slint::PlatformError> {
    errlog::install_panic_hook();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match cli::parse(&args) {
        cli::Cli::Run => {}
        cli::Cli::Help => {
            winos::attach_parent_console();
            let path = Config::at(Os::current(), &Env::from_process()).path;
            println!("{}", cli::help_text(&path, &errlog::log_path()));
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
        errlog::write(&format!("[rviewer] 起動に失敗: {e}"));
    }
    result
}

fn run() -> Result<(), slint::PlatformError> {
    // 設定の場所は osdep が決める (`RVIEWER_DIR` があればその下)。
    errlog::debug(|| {
        format!(
            "起動: rviewer {} (ログ: {})",
            env!("CARGO_PKG_VERSION"),
            errlog::log_path().display()
        )
    });
    errlog::debug(|| "Config の読み込み".into());
    let cfg = Config::at(Os::current(), &Env::from_process()).load();
    // 保存した位置は、窓を作る直前に渡す (#19)。バックエンドを選ぶので、MainWindow::new の前に登録する。
    let restorer = placement::Restorer::register();
    errlog::debug(|| "MainWindow::new の前".into());
    let ui = MainWindow::new()?;
    errlog::debug(|| "MainWindow::new の後".into());
    restorer.set(&ui, &cfg);
    // .desktop の StartupWMClass と揃える。ウィンドウを作った後、表示の前に呼ぶ。
    slint::set_xdg_app_id("io.github.cbtks.Rviewer")?;
    errlog::debug(|| "set_xdg_app_id の後".into());
    // xmemo が `/ssh:` に対応しているかは、起動時に別スレッドで 1 回だけ調べる (#37)。
    let memo_command = cfg.memo_command.clone();
    let backend = SystemBackend::new().with_ssh_probe(memo_command.clone(), move || {
        let supported = xmemo::supports_ssh(Os::current(), &memo_command);
        errlog::debug(|| format!("xmemo の /ssh: への対応: {supported}"));
        supported
    });
    backend.start_ssh_probe();
    errlog::debug(|| "Shell::install の前".into());
    let handle = shell::Shell::install(
        &ui,
        cfg,
        Arc::new(backend),
        shell::Deps {
            clipboard: Box::new(clipboard::SystemClipboard::new()),
            runner: shell::thread_runner(),
            mcp_sink: shell::thread_mcp_sink(),
            system_dark: Arc::new(appearance::system_prefers_dark),
            probe_runner: shell::thread_probe_runner(),
            clock: shell::real_clock(),
            picker: Rc::new(dialogs::RfdPicker),
            os: Os::current(),
            env: Env::from_process(),
            end_state: Box::new(placement::end_state),
        },
    );
    errlog::debug(|| "Shell::install の後".into());
    // CapsLock を Ctrl にする設定でも Ctrl として扱う (U10)
    winit_hook::install(&ui);
    // 画面が点いたときの描き直しと、起動の監視 (#4)。どちらも、この関数を抜けるまで持つ。
    let _display = winos::watch_display(&ui);
    let watch = render_watch::install(&ui);
    errlog::debug(|| "show の前".into());
    ui.show()?;
    errlog::debug(|| "show の後".into());
    shell::focus_initial(&ui);
    // MCP のリソースの待ち受けを始める。
    handle.borrow_mut().dispatch(Input::Startup);
    #[cfg(windows)]
    {
        // 窓 (HWND) はイベントループが回り出してから作られる。作られたら、メニューバーの分だけ窓を
        // 高くする (W2)。メニューバーが遅れて付いたときのために、もう一度行う。
        let weak = ui.as_weak();
        let shell_weak = Rc::downgrade(&handle);
        let _ = slint::spawn_local(async move {
            use slint::winit_030::WinitWindowAccessor;
            errlog::debug(|| "spawn_local: winit_window の取得を待つ".into());
            let Some(ui) = weak.upgrade() else { return };
            if let Err(e) = ui.window().winit_window().await {
                errlog::debug(|| format!("spawn_local: winit_window の取得に失敗: {e}"));
                return;
            }
            errlog::debug(|| "spawn_local: winit_window を取得".into());
            // 窓ができたので、タイトルバーなどに外観を当てる (起動時はまだ窓が無く当てられない)
            if let Some(shell) = shell_weak.upgrade() {
                errlog::debug(|| "apply_chrome の前".into());
                let r = shell.borrow().apply_chrome();
                errlog::debug(|| format!("apply_chrome の後: {r}"));
            }
            errlog::debug(|| "fit_frame_to_menu の前".into());
            let fitted = winos::fit_frame_to_menu(ui.window());
            errlog::debug(|| format!("fit_frame_to_menu の後: {fitted}"));
            let weak = ui.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_millis(300), move || {
                errlog::debug(|| format!("300ms 後 (fitted={fitted})"));
                if !fitted && let Some(ui) = weak.upgrade() {
                    let r = winos::fit_frame_to_menu(ui.window());
                    errlog::debug(|| format!("300ms 後の fit_frame_to_menu: {r}"));
                }
            });
        });
    }
    errlog::debug(|| "run_event_loop の前".into());
    slint::run_event_loop()?;
    drop(watch);
    errlog::debug(|| "run_event_loop の後".into());
    drop(handle);
    Ok(())
}
