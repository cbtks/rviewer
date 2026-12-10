//! 外観 (system / light / dark) の判定と配色。GUI には依存しない。
//!
//! 配色の値は xviewer の `appearance.py` と同じ (memo と共通の値は rmemo の `memo-core::theme` とも同じ)。
//! キーの用途は `Palette` の各フィールドに書いた。
//! OS の明暗の判定は、環境変数 (`Env`)、gsettings の実行、レジストリの読み取りを `SystemProbe` で
//! 差し替えられるので、どちらの OS の分岐も Linux 上でテストできる。

use std::time::Duration;

use crate::osdep::{Env, Os};
use crate::proc;

/// 外観の選択肢。
pub const APPEARANCES: [&str; 3] = ["system", "light", "dark"];

/// 外観の選択肢の表示名 (メニュー用)。
pub const APPEARANCE_LABELS: [(&str, &str); 3] = [
    ("system", "システムに合わせる"),
    ("light", "ライト"),
    ("dark", "ダーク"),
];

/// gsettings のタイムアウト。
const GSETTINGS_TIMEOUT: Duration = Duration::from_secs(2);

/// 色 (0xRRGGBB)。
pub type Rgb = u32;

/// 配色の表 (18 キー)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    /// 本文 (ツリー、一覧、プレビューなど) の背景。
    pub bg: Rgb,
    /// 本文の文字。
    pub fg: Rgb,
    /// 選択行の背景。
    pub sel_bg: Rgb,
    /// 入力欄のカーソル、フォーカスの枠。
    pub cursor: Rgb,
    /// ツールバー、ステータス、ダイアログなどの地。
    pub bar_bg: Rgb,
    /// ツールバーなどの文字。
    pub bar_fg: Rgb,
    /// ボタンなどの地。
    pub tab_bg: Rgb,
    /// スクロールバーの溝。
    pub trough: Rgb,
    /// スクロールバーのつまみ。
    pub scroll: Rgb,
    /// スクロールバーのつまみ (マウスが乗ったとき)。
    pub scroll_active: Rgb,
    /// 枠線。
    pub border: Rgb,
    /// 入力欄の背景。
    pub entry_bg: Rgb,
    /// ボタンの文字色。
    pub close_fg: Rgb,
    /// ボタンの乗った・押したときの文字色。
    pub close_hot_fg: Rgb,
    /// ボタンの乗った・押したときの背景。
    pub close_hot_bg: Rgb,
    /// 補足の文字 (xviewer 独自)。
    pub hint_fg: Rgb,
    /// エラーの文字 (xviewer 独自)。
    pub error_fg: Rgb,
    /// ダイアログの後ろの膜 (rviewer 独自)。半透明で重ねる (透明度は画面側で決める)。
    pub scrim: Rgb,
}

impl Palette {
    /// (キー名, 色) の並び。キー名は xviewer の `LIGHT` / `DARK` と同じ。
    pub fn entries(&self) -> [(&'static str, Rgb); 18] {
        [
            ("bg", self.bg),
            ("fg", self.fg),
            ("sel_bg", self.sel_bg),
            ("cursor", self.cursor),
            ("bar_bg", self.bar_bg),
            ("bar_fg", self.bar_fg),
            ("tab_bg", self.tab_bg),
            ("trough", self.trough),
            ("scroll", self.scroll),
            ("scroll_active", self.scroll_active),
            ("border", self.border),
            ("entry_bg", self.entry_bg),
            ("close_fg", self.close_fg),
            ("close_hot_fg", self.close_hot_fg),
            ("close_hot_bg", self.close_hot_bg),
            ("hint_fg", self.hint_fg),
            ("error_fg", self.error_fg),
            ("scrim", self.scrim),
        ]
    }
}

/// `Rgb` を `#rrggbb` にする。
pub fn hex(c: Rgb) -> String {
    format!("#{:06x}", c & 0xff_ffff)
}

/// ライトの配色。
pub const LIGHT: Palette = Palette {
    bg: 0xffffff,
    fg: 0x1e1e1e,
    sel_bg: 0xb5d5ff,
    cursor: 0x000000,
    bar_bg: 0xf0f0f0,
    bar_fg: 0x1e1e1e,
    tab_bg: 0xe4e4e4,
    trough: 0xf0f0f0,
    scroll: 0xc2c2c2,
    scroll_active: 0xa0a0a0,
    border: 0xc8c8c8,
    entry_bg: 0xffffff,
    close_fg: 0x8a8a8a,
    close_hot_fg: 0x1e1e1e,
    close_hot_bg: 0xd0d0d0,
    hint_fg: 0x6e6e6e,
    error_fg: 0xb00020,
    scrim: 0x000000,
};

/// ダークの配色。
pub const DARK: Palette = Palette {
    bg: 0x1e1e1e,
    fg: 0xdddddd,
    sel_bg: 0x264f78,
    cursor: 0xffffff,
    bar_bg: 0x2b2b2b,
    bar_fg: 0xd4d4d4,
    tab_bg: 0x2b2b2b,
    trough: 0x252526,
    scroll: 0x4d4d4d,
    scroll_active: 0x6b6b6b,
    border: 0x3c3c3c,
    entry_bg: 0x3c3c3c,
    close_fg: 0x808080,
    close_hot_fg: 0xffffff,
    close_hot_bg: 0x4a4a4a,
    hint_fg: 0x9a9a9a,
    error_fg: 0xff7b72,
    scrim: 0x000000,
};

/// 暗いか明るいかに応じた配色。
pub fn palette(dark: bool) -> &'static Palette {
    if dark { &DARK } else { &LIGHT }
}

/// 設定値を `APPEARANCES` のいずれかにする。不正な値 (無い、文字列でない、不明な文字列) は `"system"`。
pub fn normalize_appearance(value: Option<&str>) -> &'static str {
    APPEARANCES
        .iter()
        .copied()
        .find(|a| Some(*a) == value)
        .unwrap_or("system")
}

/// 暗くするかを決める。`appearance` は正規化済みの値、`system_dark` はシステムが暗いか
/// (判定できなければ `None`)。`system` で判定できないときは明るい。
pub fn resolve_dark(appearance: &str, system_dark: Option<bool>) -> bool {
    match appearance {
        "dark" => true,
        "light" => false,
        _ => system_dark.unwrap_or(false),
    }
}

/// OS の明暗の判定の入力。テストで差し替える。
pub trait SystemProbe {
    /// `gsettings get org.gnome.desktop.interface <key>` の結果 (引用符と空白を外したもの)。
    /// 実行できない・失敗・タイムアウトは `None`。
    fn gsettings(&self, key: &str) -> Option<String>;

    /// レジストリ `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize` の
    /// `AppsUseLightTheme` (DWORD)。読めなければ `None`。
    fn apps_use_light_theme(&self) -> Option<u32>;
}

/// 実環境の `SystemProbe`。
pub struct RealProbe;

/// gsettings の標準出力から値を取り出す (`'prefer-dark'\n` → `prefer-dark`)。
fn parse_gsettings(out: &[u8]) -> String {
    String::from_utf8_lossy(out)
        .trim()
        .trim_matches('\'')
        .trim()
        .to_owned()
}

impl SystemProbe for RealProbe {
    fn gsettings(&self, key: &str) -> Option<String> {
        let args = ["gsettings", "get", "org.gnome.desktop.interface", key];
        proc::run(&args, None, GSETTINGS_TIMEOUT)
            .ok()
            .map(|o| parse_gsettings(&o))
    }

    #[cfg(windows)]
    fn apps_use_light_theme(&self) -> Option<u32> {
        use windows_sys::Win32::System::Registry::{
            HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW,
        };
        let sub: Vec<u16> = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let name: Vec<u16> = "AppsUseLightTheme".encode_utf16().chain(Some(0)).collect();
        let mut data: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: 引数のポインタはどれもこの関数のローカルで、呼び出しの間は有効。
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                sub.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut data as *mut u32).cast(),
                &mut size,
            )
        };
        (rc == 0).then_some(data)
    }

    #[cfg(not(windows))]
    fn apps_use_light_theme(&self) -> Option<u32> {
        None
    }
}

/// システムが暗い配色なら `Some(true)`、明るければ `Some(false)`。判定できなければ `None`。
///
/// Windows はレジストリの `AppsUseLightTheme` (0 なら暗い)。
/// Linux は `GTK_THEME` (`:dark` で終わる、または `-dark` を含む)、次に gsettings の
/// `color-scheme` (`prefer-dark` / `prefer-light`)、次に `gtk-theme` (`dark` を含む) の順。
pub fn system_prefers_dark_with(os: Os, env: &Env, probe: &dyn SystemProbe) -> Option<bool> {
    if os == Os::Windows {
        return probe.apps_use_light_theme().map(|v| v == 0);
    }
    if let Some(theme) = env.get("GTK_THEME") {
        return Some(theme.ends_with(":dark") || theme.contains("-dark"));
    }
    match probe.gsettings("color-scheme").as_deref() {
        Some("prefer-dark") => return Some(true),
        Some("prefer-light") => return Some(false),
        _ => {}
    }
    probe
        .gsettings("gtk-theme")
        .filter(|t| !t.is_empty())
        .map(|t| t.to_lowercase().contains("dark"))
}

/// 実環境のシステムが暗いか。
pub fn system_prefers_dark() -> Option<bool> {
    system_prefers_dark_with(Os::current(), &Env::from_process(), &RealProbe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// 差し替え用。`gs` に無いキーは失敗 (None)。
    #[derive(Default)]
    struct Fake {
        gs: HashMap<&'static str, &'static str>,
        calls: RefCell<Vec<String>>,
        reg: Option<u32>,
    }

    impl Fake {
        fn gs(pairs: &[(&'static str, &'static str)]) -> Fake {
            Fake {
                gs: pairs.iter().copied().collect(),
                ..Fake::default()
            }
        }
    }

    impl SystemProbe for Fake {
        fn gsettings(&self, key: &str) -> Option<String> {
            self.calls.borrow_mut().push(key.to_owned());
            self.gs.get(key).map(|v| (*v).to_owned())
        }
        fn apps_use_light_theme(&self) -> Option<u32> {
            self.reg
        }
    }

    fn lin(p: &Fake) -> Option<bool> {
        system_prefers_dark_with(Os::Linux, &Env::new("/h"), p)
    }

    #[test]
    fn normalize_appearance_values() {
        for a in APPEARANCES {
            assert_eq!(normalize_appearance(Some(a)), a);
        }
        for bad in [None, Some(""), Some("blue"), Some("Dark")] {
            assert_eq!(normalize_appearance(bad), "system");
        }
    }

    #[test]
    fn color_scheme() {
        assert_eq!(
            lin(&Fake::gs(&[("color-scheme", "prefer-dark")])),
            Some(true)
        );
        assert_eq!(
            lin(&Fake::gs(&[("color-scheme", "prefer-light")])),
            Some(false)
        );
    }

    #[test]
    fn gtk_theme_fallback() {
        let dark = Fake::gs(&[("color-scheme", "default"), ("gtk-theme", "Yaru-dark")]);
        assert_eq!(lin(&dark), Some(true));
        let light = Fake::gs(&[("color-scheme", "default"), ("gtk-theme", "Yaru")]);
        assert_eq!(lin(&light), Some(false));
    }

    // gsettings が無い・タイムアウトした (どちらも probe からは None) ときは判定できない
    #[test]
    fn gsettings_missing_or_timeout() {
        assert_eq!(lin(&Fake::default()), None);
    }

    #[test]
    fn gtk_theme_env_skips_gsettings() {
        let p = Fake::gs(&[("color-scheme", "prefer-light")]);
        let env = Env::new("/h").with("GTK_THEME", "Adwaita:dark");
        assert_eq!(system_prefers_dark_with(Os::Linux, &env, &p), Some(true));
        assert!(p.calls.borrow().is_empty());
        let env = Env::new("/h").with("GTK_THEME", "Adwaita");
        assert_eq!(system_prefers_dark_with(Os::Linux, &env, &p), Some(false));
        let env = Env::new("/h").with("GTK_THEME", "Yaru-dark");
        assert_eq!(system_prefers_dark_with(Os::Linux, &env, &p), Some(true));
    }

    #[test]
    fn windows_registry() {
        let env = Env::new("/h").with("GTK_THEME", "Adwaita:dark");
        let at = |reg| {
            let p = Fake {
                reg,
                ..Fake::default()
            };
            system_prefers_dark_with(Os::Windows, &env, &p)
        };
        assert_eq!(at(Some(0)), Some(true));
        assert_eq!(at(Some(1)), Some(false));
        assert_eq!(at(None), None);
    }

    #[test]
    fn parse_gsettings_output() {
        assert_eq!(parse_gsettings(b"'prefer-dark'\n"), "prefer-dark");
        assert_eq!(parse_gsettings(b"  'Yaru' \n"), "Yaru");
    }

    #[test]
    fn resolve_dark_cases() {
        assert!(resolve_dark("dark", Some(false)));
        assert!(!resolve_dark("light", Some(true)));
        assert!(!resolve_dark("system", None));
        assert!(resolve_dark("system", Some(true)));
    }

    #[test]
    fn palettes_shape() {
        let keys = |p: &Palette| p.entries().map(|(k, _)| k);
        assert_eq!(keys(&LIGHT), keys(&DARK));
        for pal in [&LIGHT, &DARK] {
            for (k, v) in pal.entries() {
                assert!(v <= 0xff_ffff, "{k}");
                let h = hex(v);
                assert!(
                    h.len() == 7
                        && h[1..]
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                    "{k}: {h}"
                );
            }
        }
        // 膜の色も表から引く (画面に色を直接書かない)
        assert!(LIGHT.entries().iter().any(|(k, _)| *k == "scrim"));
        assert_eq!(hex(0x00b0_0020), "#b00020");
        assert_eq!(palette(true), &DARK);
        assert_eq!(palette(false), &LIGHT);
    }

    // rmemo の memo-core::theme の値 (2026-12-10 時点) を写して比べる。
    // memo-core は別のリポジトリで、依存にも実行時の参照にもできないため、値を直に書く。
    // xviewer の独自キー (hint_fg / error_fg) は memo に無いので対象外。
    #[test]
    fn palette_matches_memo() {
        assert_eq!(DARK.bar_bg, 0x2b2b2b);
        assert_eq!(DARK.sel_bg, 0x264f78);
        assert_eq!(LIGHT.bar_bg, 0xf0f0f0);
        let memo_dark: [(&str, Rgb); 15] = [
            ("bg", 0x1e1e1e),
            ("fg", 0xdddddd),
            ("sel_bg", 0x264f78),
            ("cursor", 0xffffff),
            ("bar_bg", 0x2b2b2b),
            ("bar_fg", 0xd4d4d4),
            ("tab_bg", 0x2b2b2b),
            ("trough", 0x252526),
            ("scroll", 0x4d4d4d),
            ("scroll_active", 0x6b6b6b),
            ("border", 0x3c3c3c),
            ("entry_bg", 0x3c3c3c),
            ("close_fg", 0x808080),
            ("close_hot_fg", 0xffffff),
            ("close_hot_bg", 0x4a4a4a),
        ];
        let d = DARK.entries();
        for (k, v) in memo_dark {
            assert_eq!(d.iter().find(|(n, _)| *n == k).unwrap().1, v, "{k}");
        }
        let memo_light: [(&str, Rgb); 15] = [
            ("bg", 0xffffff),
            ("fg", 0x1e1e1e),
            ("sel_bg", 0xb5d5ff),
            ("cursor", 0x000000),
            ("bar_bg", 0xf0f0f0),
            ("bar_fg", 0x1e1e1e),
            ("tab_bg", 0xe4e4e4),
            ("trough", 0xf0f0f0),
            ("scroll", 0xc2c2c2),
            ("scroll_active", 0xa0a0a0),
            ("border", 0xc8c8c8),
            ("entry_bg", 0xffffff),
            ("close_fg", 0x8a8a8a),
            ("close_hot_fg", 0x1e1e1e),
            ("close_hot_bg", 0xd0d0d0),
        ];
        let l = LIGHT.entries();
        for (k, v) in memo_light {
            assert_eq!(l.iter().find(|(n, _)| *n == k).unwrap().1, v, "{k}");
        }
    }
}
