// コピー元: /home/chiba/git/rmemo/crates/rmemo/src/winos.rs (コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07)。
// `fit_frame_to_menu`、`apply_chrome`、`hwnd` に絞った (エラーの記録は標準エラーへ)。
//! Windows 専用の仕上げ (メニューバーの分の窓の高さ、タイトルバーと枠の配色、`-h` の出力先、
//! 画面が点いたときの描き直し)。
//! best effort。Windows 以外では何もしない。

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

/// 窓の枠 (タイトルバー、メニューバー、ポップアップのメニュー) の配色を外観に合わせる。
///
/// `pref` は外観の選択 (None: システムに合わせる、Some(false): ライト、Some(true): ダーク)。
/// `dark` は今の外観が暗いか。成功したら true。Windows 以外、窓がまだ無いときは何もせず false。
///
/// - タイトルバー: `DWMWA_USE_IMMERSIVE_DARK_MODE` (属性 20、失敗したら 19)。winit の `set_theme` も合わせて呼ぶ。
/// - ポップアップのメニュー: uxtheme の非公開の関数 (序数 135 `SetPreferredAppMode`、136 `FlushMenuThemes`)。
/// - メニューバー: Slint の winit バックエンドはメニューバーの配色をシステムに固定するので、muda が窓に付ける
///   サブクラスの非公開のメッセージ (`MENU_UPDATE_THEME` = 201、lparam は Dark=0 / Light=1) を直接送って
///   上書きする。muda 0.21.2 の実装に依存する (rmemo と同じ)。
pub fn apply_chrome(window: &slint::Window, pref: Option<bool>, dark: bool) -> bool {
    #[cfg(windows)]
    {
        win::apply_chrome(window, pref, dark)
    }
    #[cfg(not(windows))]
    {
        let _ = (window, pref, dark);
        false
    }
}

/// `-h` / `-V` の出力を見えるようにする。`windows_subsystem = "windows"` の実行ファイルは標準出力を持たない
/// ので、親のコンソール (cmd や PowerShell) に付けて、標準出力をそこへ向ける。親のコンソールが無ければ
/// (エクスプローラーから起動したときなど) 何もしない。Windows 以外では何もしない。
pub fn attach_parent_console() {
    #[cfg(windows)]
    win::attach_parent_console();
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

/// 画面の状態 (`GUID_CONSOLE_DISPLAY_STATE` の値)。2 は減光。
#[cfg(any(windows, test))]
const DISPLAY_OFF: u32 = 0;
#[cfg(any(windows, test))]
const DISPLAY_ON: u32 = 1;

/// 画面の状態の通知 `new` を受けたときの、次に覚えておく状態と、窓を描き直すか。
///
/// 描き直すのは消灯から点灯に変わったときだけ。覚えるのは消灯と点灯だけで、減光 (と知らない値) では
/// 前の状態のままにする (消灯、減光、点灯の順でも描き直す)。`prev` の None は、まだ分からない。登録の
/// 直後に届く今の状態の通知がこれに当たり、描き直さない。
#[cfg(any(windows, test))]
fn next_display(prev: Option<u32>, new: u32) -> (Option<u32>, bool) {
    match new {
        DISPLAY_OFF => (Some(DISPLAY_OFF), false),
        DISPLAY_ON => (Some(DISPLAY_ON), prev == Some(DISPLAY_OFF)),
        _ => (prev, false),
    }
}

/// 画面の状態の通知の登録。落とすと解除する。
#[must_use]
pub struct DisplayWatch {
    #[cfg(windows)]
    _registration: Option<win::DisplayRegistration>,
}

/// 画面が点いたときに、窓の全体を描き直すようにする (#4)。UI スレッドで呼ぶ。
///
/// 消灯中に起動すると、画面が点いた後も窓の中が白いままになる (OpenGL で描くとき)。描き直せば直る。
/// Slint の `request_redraw` は、前の要求が残っていると何もしないので、`InvalidateRect` を使う。
/// 登録に失敗しても続ける。Windows 以外では何もしない。
pub fn watch_display(ui: &crate::MainWindow) -> DisplayWatch {
    #[cfg(not(windows))]
    let _ = ui;
    DisplayWatch {
        #[cfg(windows)]
        _registration: win::watch_display(ui),
    }
}

/// 画面が点いているか (減光を含む)。分からないときと Windows 以外では true。UI スレッドで呼ぶ。
pub fn display_on() -> bool {
    #[cfg(windows)]
    {
        win::display_on()
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// 呼んだスレッド (UI スレッド) が、メニューの表示か窓の移動の最中かを調べる関数を返す。返した関数は、
/// 別スレッドから呼べる。Windows の右クリックのメニューは、閉じるまでイベント ループに戻らないので、
/// 応答が無いことと区別するために使う。Windows 以外では常に false。
pub fn menu_probe() -> impl Fn() -> bool + Send + 'static {
    #[cfg(windows)]
    {
        win::menu_probe()
    }
    #[cfg(not(windows))]
    {
        || false
    }
}

#[cfg(windows)]
mod win {
    use std::cell::{Cell, RefCell};
    use std::ffi::c_void;

    use slint::ComponentHandle;
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    use windows_sys::Win32::Graphics::Gdi::{
        InvalidateRect, RDW_FRAME, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow,
    };
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
    };
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
    use windows_sys::Win32::System::Power::{
        DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, POWERBROADCAST_SETTING,
        PowerSettingRegisterNotification, PowerSettingUnregisterNotification,
    };
    use windows_sys::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DEVICE_NOTIFY_CALLBACK, DrawMenuBar, GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE,
        GUI_SYSTEMMENUMODE, GUITHREADINFO, GWL_EXSTYLE, GWL_STYLE, GetGUIThreadInfo, GetMenu,
        GetWindowLongPtrW, GetWindowRect, IsIconic, IsZoomed, PBT_POWERSETTINGCHANGE,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SendMessageW, SetWindowPos,
    };

    use super::hwnd;

    /// muda の `MENU_UPDATE_THEME`。
    const MUDA_UPDATE_THEME: u32 = 201;

    /// uxtheme.dll の関数を序数で取る。無ければ None。
    fn uxtheme(ordinal: u16) -> Option<unsafe extern "system" fn() -> isize> {
        // SAFETY: 文字列は NUL で終わる。序数は GetProcAddress の仕様どおり下位 16 ビットに入れる。
        unsafe {
            let lib = LoadLibraryA(c"uxtheme.dll".as_ptr().cast());
            if lib.is_null() {
                return None;
            }
            GetProcAddress(lib, usize::from(ordinal) as *const u8)
        }
    }

    /// `SetPreferredAppMode` (135) と `FlushMenuThemes` (136)。
    /// 値: AllowDark=1 (システムに従う)、ForceDark=2、ForceLight=3。
    fn set_preferred_app_mode(pref: Option<bool>) {
        let mode: i32 = match pref {
            None => 1,
            Some(true) => 2,
            Some(false) => 3,
        };
        if let Some(f) = uxtheme(135) {
            // SAFETY: Windows 10 1903 以降の `int SetPreferredAppMode(int)`。
            let f: unsafe extern "system" fn(i32) -> i32 = unsafe { std::mem::transmute(f) };
            // SAFETY: 引数は整数だけ。
            let r = unsafe { f(mode) };
            crate::errlog::debug(|| format!("winos: SetPreferredAppMode({mode}) -> {r}"));
        } else {
            crate::errlog::debug(|| "winos: uxtheme 135 (SetPreferredAppMode) が無い".into());
        }
        if let Some(f) = uxtheme(136) {
            // SAFETY: `void FlushMenuThemes(void)`。
            unsafe { f() };
            crate::errlog::debug(|| "winos: FlushMenuThemes を呼んだ".into());
        }
    }

    /// `AllowDarkModeForWindow` (133)。
    fn allow_dark_for_window(h: isize, allow: bool) {
        if let Some(f) = uxtheme(133) {
            // SAFETY: `BOOL AllowDarkModeForWindow(HWND, BOOL)`。
            let f: unsafe extern "system" fn(isize, i32) -> i32 = unsafe { std::mem::transmute(f) };
            // SAFETY: h は生きているウィンドウの HWND。
            let r = unsafe { f(h, i32::from(allow)) };
            crate::errlog::debug(|| format!("winos: AllowDarkModeForWindow({allow}) -> {r}"));
        }
    }

    pub fn apply_chrome(window: &slint::Window, pref: Option<bool>, dark: bool) -> bool {
        use slint::winit_030::WinitWindowAccessor;
        use slint::winit_030::winit::window::Theme;
        let Some(h) = hwnd(window) else {
            crate::errlog::debug(|| "winos::apply_chrome: HWND が無い".into());
            return false;
        };
        crate::errlog::debug(|| {
            format!("winos::apply_chrome: hwnd={h:#x} pref={pref:?} dark={dark}")
        });
        set_preferred_app_mode(pref);
        window.with_winit_window(|w| {
            w.set_theme(pref.map(|d| if d { Theme::Dark } else { Theme::Light }));
        });
        let value: i32 = i32::from(dark);
        let set = |attr: u32| -> i32 {
            // SAFETY: value はこの呼び出しの間生きている i32 で、サイズは 4 バイト。
            unsafe { DwmSetWindowAttribute(h as _, attr, (&raw const value).cast(), 4) }
        };
        // DWMWA_USE_IMMERSIVE_DARK_MODE は 20 (古い Windows 10 は 19)
        let r20 = set(20);
        let r19 = if r20 == 0 { 0 } else { set(19) };
        crate::errlog::debug(|| format!("winos: DwmSetWindowAttribute 20={r20:#x} 19={r19:#x}"));
        let ok = r20 == 0 || r19 == 0;
        if !ok {
            crate::errlog::write("[rviewer] DwmSetWindowAttribute (ダークなタイトルバー) に失敗");
        }
        allow_dark_for_window(h, dark);
        // メニューバー: 0 = Dark、1 = Light (muda の MenuTheme)
        // SAFETY: h は生きているウィンドウの HWND。メッセージは muda のサブクラスだけが解釈する。
        let (sm, dm, rw) = unsafe {
            (
                SendMessageW(h as _, MUDA_UPDATE_THEME, 0, isize::from(!dark)),
                DrawMenuBar(h as _),
                RedrawWindow(
                    h as _,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    RDW_FRAME | RDW_INVALIDATE | RDW_UPDATENOW,
                ),
            )
        };
        crate::errlog::debug(|| {
            format!("winos: SendMessageW={sm} DrawMenuBar={dm} RedrawWindow={rw}")
        });
        ok
    }

    /// 親のコンソールに付けて、標準出力と標準エラーを `CONOUT$` に向ける (`attach_parent_console`)。
    pub fn attach_parent_console() {
        use std::os::windows::io::IntoRawHandle;
        // SAFETY: 引数は定数だけ。失敗 (親のコンソールが無い) は 0。
        if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } == 0 {
            return;
        }
        let Ok(con) = std::fs::OpenOptions::new().write(true).open("CONOUT$") else {
            return;
        };
        // 標準出力と標準エラーの両方に使うので、閉じずに持ち続ける。
        let h = con.into_raw_handle();
        // SAFETY: h は開いたままの CONOUT$ のハンドル。
        unsafe {
            SetStdHandle(STD_OUTPUT_HANDLE, h as _);
            SetStdHandle(STD_ERROR_HANDLE, h as _);
        }
    }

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
        let r = hwnd(window).is_some_and(fit_hwnd_to_menu);
        crate::errlog::debug(|| format!("winos::fit_frame_to_menu -> {r}"));
        r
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

    thread_local! {
        /// 画面の状態 (`next_display` が覚えるもの)。UI スレッドだけで使う。
        static DISPLAY: Cell<Option<u32>> = const { Cell::new(None) };
        /// 描き直す窓。UI スレッドだけで使う。
        static TARGET: RefCell<Option<slint::Weak<crate::MainWindow>>> =
            const { RefCell::new(None) };
    }

    /// `PowerSettingRegisterNotification` の登録。落とすと解除する。
    pub struct DisplayRegistration {
        handle: isize,
        /// 登録に渡した値。解除が済むまで生かしておく。
        _params: Box<DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS>,
    }

    impl Drop for DisplayRegistration {
        fn drop(&mut self) {
            // SAFETY: handle は登録で得たもので、解除は 1 回だけ。
            let r = unsafe { PowerSettingUnregisterNotification(self.handle) };
            crate::errlog::debug(|| format!("画面の状態: 通知の解除 -> {r}"));
        }
    }

    pub fn watch_display(ui: &crate::MainWindow) -> Option<DisplayRegistration> {
        TARGET.with(|t| *t.borrow_mut() = Some(ui.as_weak()));
        let params = Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(display_callback),
            Context: std::ptr::null_mut(),
        });
        let mut handle: *mut c_void = std::ptr::null_mut();
        // SAFETY: GUID は定数。params は解除まで生きている。コールバックは static な関数で、Context は
        // 使わない。handle は書き込み先として有効。
        let r = unsafe {
            PowerSettingRegisterNotification(
                &GUID_CONSOLE_DISPLAY_STATE,
                DEVICE_NOTIFY_CALLBACK,
                (&raw const *params).cast_mut().cast(),
                &mut handle,
            )
        };
        if r != 0 {
            crate::errlog::debug(|| format!("画面の状態: 通知の登録に失敗 (エラー {r})"));
            return None;
        }
        crate::errlog::debug(|| "画面の状態: 通知を登録した".into());
        Some(DisplayRegistration {
            handle: handle as isize,
            _params: params,
        })
    }

    /// 画面の状態の通知。OS のスレッドで呼ばれるので、値を読んで UI スレッドに渡すだけにする。
    unsafe extern "system" fn display_callback(
        _context: *const c_void,
        kind: u32,
        setting: *const c_void,
    ) -> u32 {
        if kind != PBT_POWERSETTINGCHANGE || setting.is_null() {
            return 0;
        }
        let setting = setting.cast::<POWERBROADCAST_SETTING>();
        // SAFETY: PBT_POWERSETTINGCHANGE のとき、setting は POWERBROADCAST_SETTING を指す。Data の長さは
        // DataLength で、4 バイト以上のときだけ u32 として読む。境界がそろっていなくてもよい読み方をする。
        let state = unsafe {
            if (&raw const (*setting).DataLength).read_unaligned() < 4 {
                return 0;
            }
            (&raw const (*setting).Data).cast::<u32>().read_unaligned()
        };
        // パニックを OS の側に出さない (出すとプロセスが止まる)。イベント ループが終わっていたら何もしない。
        let _ = std::panic::catch_unwind(|| {
            let _ = slint::invoke_from_event_loop(move || on_display_state(state));
        });
        0
    }

    /// 画面の状態の通知の続き (UI スレッド)。
    fn on_display_state(new: u32) {
        let prev = DISPLAY.get();
        let (next, redraw) = super::next_display(prev, new);
        DISPLAY.set(next);
        crate::errlog::debug(|| {
            format!("画面の状態: {new} (0=消灯 1=点灯 2=減光、前: {prev:?}、描き直す: {redraw})")
        });
        if !redraw {
            return;
        }
        let ui = TARGET.with(|t| t.borrow().as_ref().and_then(slint::Weak::upgrade));
        let Some(h) = ui.and_then(|ui| hwnd(ui.window())) else {
            crate::errlog::debug(|| "画面の状態: 窓がまだ無いので描き直さない".into());
            return;
        };
        // SAFETY: h は生きているウィンドウの HWND。NULL の範囲は窓の全体。
        let r = unsafe { InvalidateRect(h as _, std::ptr::null(), 0) };
        crate::errlog::debug(|| format!("画面の状態: 点いたので描き直す (InvalidateRect={r})"));
    }

    pub fn display_on() -> bool {
        DISPLAY.get() != Some(super::DISPLAY_OFF)
    }

    pub fn menu_probe() -> impl Fn() -> bool + Send + 'static {
        // SAFETY: 引数の無い、失敗しない関数。
        let thread = unsafe { GetCurrentThreadId() };
        move || {
            let mut info = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: info は書き込み先として有効で、cbSize を入れてある。スレッドが無ければ 0 が返る。
            let ok = unsafe { GetGUIThreadInfo(thread, &mut info) } != 0;
            let busy = GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE | GUI_INMOVESIZE;
            ok && info.flags & busy != 0
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 通知を順に受けたとき、描き直すかの並び。
    fn redraws(states: &[u32]) -> Vec<bool> {
        let mut prev = None;
        states
            .iter()
            .map(|&s| {
                let (next, redraw) = next_display(prev, s);
                prev = next;
                redraw
            })
            .collect()
    }

    #[test]
    fn display_first_notice_does_not_redraw() {
        for s in [DISPLAY_OFF, DISPLAY_ON, 2] {
            assert_eq!(redraws(&[s]), [false]);
        }
    }

    #[test]
    fn display_redraws_only_when_turned_on_after_off() {
        assert_eq!(redraws(&[0, 1]), [false, true]);
        assert_eq!(redraws(&[0, 2, 1]), [false, false, true]);
        assert_eq!(redraws(&[1, 2, 0, 1]), [false, false, false, true]);
        assert_eq!(redraws(&[0, 1, 1]), [false, true, false], "1 回だけ");
    }

    #[test]
    fn display_dimming_does_not_redraw() {
        assert_eq!(redraws(&[1, 2, 1]), [false, false, false]);
        assert_eq!(redraws(&[2, 1]), [false, false]);
        assert_eq!(redraws(&[1, 9, 1]), [false, false, false], "知らない値");
    }
}
