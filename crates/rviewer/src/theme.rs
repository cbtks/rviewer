//! 配色を Slint の `Pal` に入れる。配色は `rviewer-core::appearance::palette()` の表から引く。
//!
//! 外観 (system / light / dark) の切り替えと、システムの明暗への追従は S14。ここでは、起動時と
//! メニューで選んだときに、その時点の明暗を当てる。

use rviewer_core::appearance::{self, Palette, Rgb};
use slint::ComponentHandle;

use crate::{MainWindow, Pal};

fn rgb(c: Rgb) -> slint::Color {
    slint::Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn fill(g: &Pal<'_>, p: &Palette) {
    g.set_bg(rgb(p.bg));
    g.set_fg(rgb(p.fg));
    g.set_sel_bg(rgb(p.sel_bg));
    g.set_cursor(rgb(p.cursor));
    g.set_bar_bg(rgb(p.bar_bg));
    g.set_bar_fg(rgb(p.bar_fg));
    g.set_tab_bg(rgb(p.tab_bg));
    g.set_trough(rgb(p.trough));
    g.set_scroll(rgb(p.scroll));
    g.set_scroll_active(rgb(p.scroll_active));
    g.set_border(rgb(p.border));
    g.set_entry_bg(rgb(p.entry_bg));
    g.set_close_fg(rgb(p.close_fg));
    g.set_close_hot_fg(rgb(p.close_hot_fg));
    g.set_close_hot_bg(rgb(p.close_hot_bg));
    g.set_hint_fg(rgb(p.hint_fg));
    g.set_error_fg(rgb(p.error_fg));
    g.set_scrim(rgb(p.scrim));
}

/// 暗いか明るいかの配色を当てる。
pub fn apply(ui: &MainWindow, dark: bool) {
    fill(&ui.global::<Pal>(), appearance::palette(dark));
    ui.set_dark(dark);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_splits_channels() {
        assert_eq!(rgb(0xb5d5ff), slint::Color::from_rgb_u8(0xb5, 0xd5, 0xff));
    }
}
