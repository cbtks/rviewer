#![cfg_attr(windows, windows_subsystem = "windows")]
// コピー元: /home/chiba/git/rmemo/crates/rmemo/src/main.rs (コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07)。窓を出すだけに削った。

// S4 以降で使う。それまでは依存だけ宣言しておく。
use rviewer_core as _;

slint::include_modules!();

fn main() -> Result<(), slint::PlatformError> {
    let ui = MainWindow::new()?;
    // .desktop の StartupWMClass と揃える。ウィンドウを作った後、表示の前に呼ぶ。
    slint::set_xdg_app_id("io.github.cbtks.Rviewer")?;
    ui.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    // 画面なしで空のウィンドウを作れる。
    #[test]
    fn main_window_can_be_created() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = MainWindow::new().unwrap();
        assert!(ui.window().size().width > 0);
    }
}
