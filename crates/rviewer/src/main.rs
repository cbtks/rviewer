#![cfg_attr(windows, windows_subsystem = "windows")]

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
