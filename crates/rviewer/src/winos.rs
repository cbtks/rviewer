// コピー元: /home/chiba/git/rmemo/crates/rmemo/src/winos.rs (コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07)。
// `fit_frame_to_menu` と `hwnd` だけにした (タイトルバーのダーク化などは S14 で足す)。
//! Windows 専用の仕上げ (メニューバーの分の窓の高さ)。best effort。Windows 以外では何もしない。

/// ウィンドウの HWND。取れなければ None (ウィンドウがまだ無い、テストのバックエンドなど)。
#[cfg(windows)]
fn hwnd(window: &slint::Window) -> Option<isize> {
    use slint::winit_030::WinitWindowAccessor;
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    window
        .with_winit_window(|w| match w.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            _ => None,
        })
        .flatten()
}

/// ネイティブのメニューバーを付けて縮んだクライアント領域を、窓をメニューバーの高さだけ高くして戻す (W2)。
///
/// winit はメニューの無い窓として大きさを決めて作り、そのあと muda が `SetMenu` でメニューバーを付ける。
/// するとクライアント領域がメニューバーの高さだけ縮むが、OpenGL (WGL) の描画面は作ったときの高さのまま
/// 残る。DWM がそれをクライアント領域に縮めて映すので、上にメニューバーの高さの黒い帯が出て、表示と
/// クリックの位置がずれる。窓の大きさが本当に変われば描画面も作り直されるので、ここで 1 回変える。
/// クライアント領域も Slint の頼んだ大きさに戻るので、保存する大きさも起動のたびに縮まない。
///
/// メニューバーがまだ付いていなければ何もせず false (あとでもう一度呼ぶ)。付いていれば true。
#[cfg_attr(not(windows), allow(dead_code))] // 呼ぶのは Windows のときだけ
pub fn fit_frame_to_menu(window: &slint::Window) -> bool {
    #[cfg(windows)]
    {
        win::fit_frame_to_menu(window)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        true
    }
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GetMenu, GetWindowLongPtrW, GetWindowRect, IsIconic, IsZoomed,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos,
    };

    use super::hwnd;

    /// メニューバーの有無で変わる、窓の枠の高さの差 (物理 px)。
    fn menu_bar_extra(h: isize) -> Option<i32> {
        // SAFETY: h は生きているウィンドウの HWND。RECT は書き込み先として有効。
        unsafe {
            let style = GetWindowLongPtrW(h as _, GWL_STYLE) as u32;
            let ex = GetWindowLongPtrW(h as _, GWL_EXSTYLE) as u32;
            let dpi = GetDpiForWindow(h as _);
            let adjust = |menu: i32| -> Option<i32> {
                let mut rc = RECT {
                    left: 0,
                    top: 0,
                    right: 100,
                    bottom: 100,
                };
                (AdjustWindowRectExForDpi(&mut rc, style, menu, ex, dpi) != 0)
                    .then_some(rc.bottom - rc.top)
            };
            Some(adjust(1)? - adjust(0)?)
        }
    }

    pub fn fit_frame_to_menu(window: &slint::Window) -> bool {
        hwnd(window).is_some_and(fit_hwnd_to_menu)
    }

    /// `fit_frame_to_menu` の本体 (テストのため HWND で受ける)。
    pub(super) fn fit_hwnd_to_menu(h: isize) -> bool {
        // SAFETY: h は生きているウィンドウの HWND。UI スレッドから呼ぶ。
        unsafe {
            if GetMenu(h as _).is_null() {
                return false;
            }
            // 最小化と最大化のときは大きさを変えない (最大化なら描画面も作り直されている)
            if IsIconic(h as _) != 0 || IsZoomed(h as _) != 0 {
                return true;
            }
        }
        let Some(extra) = menu_bar_extra(h).filter(|&e| e > 0) else {
            return true;
        };
        // SAFETY: 同上。rc は書き込み先として有効。
        unsafe {
            let mut rc: RECT = std::mem::zeroed();
            if GetWindowRect(h as _, &mut rc) == 0 {
                return true;
            }
            SetWindowPos(
                h as _,
                std::ptr::null_mut(),
                0,
                0,
                rc.right - rc.left,
                rc.bottom - rc.top + extra,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        true
    }

    #[cfg(test)]
    mod tests {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            AppendMenuW, CreateMenu, CreateWindowExW, DestroyWindow, GetClientRect, MF_STRING,
            SetMenu, WS_OVERLAPPEDWINDOW,
        };

        use super::*;

        fn wide(s: &str) -> Vec<u16> {
            s.encode_utf16().chain(Some(0)).collect()
        }

        fn client_height(h: isize) -> i32 {
            // SAFETY: h はこのテストで作った窓。rc は書き込み先として有効。
            unsafe {
                let mut rc: RECT = std::mem::zeroed();
                assert_ne!(GetClientRect(h as _, &mut rc), 0);
                rc.bottom - rc.top
            }
        }

        /// メニューバーを付けると縮むクライアント領域が、元の高さに戻る (W2)。
        /// メニューが無い窓は対象外 (false)、もう一度呼んでも同じ。
        #[test]
        fn fit_restores_client_height_after_menu() {
            let class = wide("STATIC");
            let title = wide("rviewer-test");
            // SAFETY: 見えない窓とメニューを作り、最後に壊す。ポインタはこの間生きている。
            unsafe {
                let h = CreateWindowExW(
                    0,
                    class.as_ptr(),
                    title.as_ptr(),
                    WS_OVERLAPPEDWINDOW,
                    0,
                    0,
                    400,
                    300,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                );
                assert!(!h.is_null());
                let h = h as isize;
                assert!(!fit_hwnd_to_menu(h), "メニューが無ければ何もしない");
                let before = client_height(h);
                let menu = CreateMenu();
                let item = wide("ファイル");
                AppendMenuW(menu, MF_STRING, 1, item.as_ptr());
                SetMenu(h as _, menu);
                assert!(client_height(h) < before, "メニューバーの分だけ縮む");
                assert!(fit_hwnd_to_menu(h));
                assert_eq!(client_height(h), before);
                DestroyWindow(h as _);
            }
        }
    }
}
