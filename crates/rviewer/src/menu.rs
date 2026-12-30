//! メニューバーの項目。項目と並びは xviewer の `app.py` の `_build_menu` と同じ。
//!
//! rmemo の `menu.rs` と同じく、キーはラベルに併記するだけでアクセラレータは登録しない (キーは
//! `Input::Key` だけが受ける)。チェックとラジオは、Linux の (Slint が描く) メニューが印を描かないので、
//! OS で見え方が変わらないように、`checkable` を使わずラベルの先頭に印を付ける。
//! ラジオは選んでいる項目が `● `、ほかが `○ `。チェックは入っていれば `✓ `、切れていれば全角空白。
//!
//! 状態 (`MenuState`) が変わったら、`Shell` がメニューを作り直す。

use rviewer_core::appearance::APPEARANCE_LABELS;
use rviewer_core::config::Config;
use rviewer_core::model::Command;
use slint::{ModelRc, SharedString, VecModel};

use crate::{MainWindow, MenuRow};

/// 「Markdown の HTML タグ」の (値, ラベル)。xviewer の `MD_HTML_CHOICES` と同じ。
pub const MD_HTML_CHOICES: [(&str, &str); 3] = [
    ("text", "テキスト表示"),
    ("safe", "安全なタグのみHTML表示"),
    ("raw", "全てのタグをHTML表示(危険)"),
];

/// 項目の id (`menu-activated` で届く)。
pub mod id {
    pub const ADD: &str = "add";
    pub const EDIT: &str = "edit";
    pub const REMOVE: &str = "remove";
    pub const QUIT: &str = "quit";
    pub const REFRESH: &str = "refresh";
    pub const HIDDEN: &str = "hidden";
    pub const MD_LINES: &str = "md-lines";
    pub const HTML: &str = "html:";
    pub const APPEARANCE: &str = "appearance:";
    pub const MEMO_COMMAND: &str = "memo-command";
    pub const HELP: &str = "help";
    pub const ABOUT: &str = "about";
}

/// ラジオとチェックの印に使う状態。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuState {
    pub show_hidden: bool,
    pub markdown_line_numbers: bool,
    pub markdown_html: String,
    pub appearance: String,
}

impl MenuState {
    pub fn of(cfg: &Config) -> Self {
        MenuState {
            show_hidden: cfg.show_hidden,
            markdown_line_numbers: cfg.markdown_line_numbers,
            markdown_html: cfg.markdown_html.clone(),
            appearance: cfg.appearance.clone(),
        }
    }
}

/// 1 つの項目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub title: String,
    pub id: String,
}

/// メニューごとの項目。`app.slint` の `menu-*` に 1 対 1 で対応する。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MenuModel {
    /// ファイル → リソースの操作 3 つ (区切りの前)
    pub file_resource: Vec<Entry>,
    /// ファイル → 終了 (区切りの後)
    pub file_quit: Vec<Entry>,
    /// 表示のうち、「Markdown の HTML タグ」より前
    pub view: Vec<Entry>,
    pub html: Vec<Entry>,
    pub appearance: Vec<Entry>,
    pub settings: Vec<Entry>,
    pub help: Vec<Entry>,
}

impl MenuModel {
    /// すべての項目 (上から順)。
    #[cfg(test)]
    pub fn all(&self) -> impl Iterator<Item = &Entry> {
        self.file_resource
            .iter()
            .chain(&self.file_quit)
            .chain(&self.view)
            .chain(&self.html)
            .chain(&self.appearance)
            .chain(&self.settings)
            .chain(&self.help)
    }
}

fn cmd(label: &str, key: Option<&str>, id: &str) -> Entry {
    let title = match key {
        Some(k) => format!("{label} ({k})"),
        None => label.to_owned(),
    };
    Entry {
        title,
        id: id.to_owned(),
    }
}

fn check(on: bool, label: &str, id: &str) -> Entry {
    Entry {
        title: format!("{}{label}", if on { "✓ " } else { "　" }),
        id: id.to_owned(),
    }
}

fn radio(on: bool, label: &str, id: String) -> Entry {
    Entry {
        title: format!("{}{label}", if on { "● " } else { "○ " }),
        id,
    }
}

/// いまの状態からメニューを作る。
pub fn build(st: &MenuState) -> MenuModel {
    MenuModel {
        file_resource: vec![
            cmd("リソースを追加...", Some("Ctrl+N"), id::ADD),
            cmd("リソースを編集...", None, id::EDIT),
            cmd("リソースを削除", None, id::REMOVE),
        ],
        file_quit: vec![cmd("終了", Some("Ctrl+Q"), id::QUIT)],
        view: vec![
            cmd("再読み込み", Some("F5"), id::REFRESH),
            check(st.show_hidden, "隠しファイルを表示", id::HIDDEN),
            check(
                st.markdown_line_numbers,
                "Markdown に行番号を付ける",
                id::MD_LINES,
            ),
        ],
        html: MD_HTML_CHOICES
            .iter()
            .map(|(v, label)| radio(*v == st.markdown_html, label, format!("{}{v}", id::HTML)))
            .collect(),
        appearance: APPEARANCE_LABELS
            .iter()
            .map(|(v, label)| radio(*v == st.appearance, label, format!("{}{v}", id::APPEARANCE)))
            .collect(),
        settings: vec![cmd("テキストを開くコマンド...", None, id::MEMO_COMMAND)],
        help: vec![
            cmd("rviewer について", None, id::HELP),
            cmd("バージョン情報", None, id::ABOUT),
        ],
    }
}

/// 項目の id (`Entry::id`) に対応するモデルのコマンド。
pub fn command_for(item: &str) -> Option<Command> {
    Some(match item {
        id::ADD => Command::Add,
        id::EDIT => Command::Edit,
        id::REMOVE => Command::Remove,
        id::QUIT => Command::Quit,
        id::REFRESH => Command::Refresh,
        id::HIDDEN => Command::ToggleHidden,
        id::MD_LINES => Command::ToggleMarkdownLineNumbers,
        id::MEMO_COMMAND => Command::AskMemoCommand,
        id::HELP => Command::Help,
        id::ABOUT => Command::About,
        other => {
            if let Some(v) = other.strip_prefix(id::HTML) {
                Command::SetMarkdownHtml(v.to_owned())
            } else {
                Command::SetAppearance(other.strip_prefix(id::APPEARANCE)?.to_owned())
            }
        }
    })
}

fn rows(v: &[Entry]) -> ModelRc<MenuRow> {
    let rows: Vec<MenuRow> = v
        .iter()
        .map(|e| MenuRow {
            title: SharedString::from(e.title.as_str()),
            id: SharedString::from(e.id.as_str()),
        })
        .collect();
    ModelRc::new(VecModel::from(rows))
}

/// 画面にメニューを入れる。
pub fn set_menu(ui: &MainWindow, m: &MenuModel) {
    ui.set_menu_file_resource(rows(&m.file_resource));
    ui.set_menu_file_quit(rows(&m.file_quit));
    ui.set_menu_view(rows(&m.view));
    ui.set_menu_html(rows(&m.html));
    ui.set_menu_appearance(rows(&m.appearance));
    ui.set_menu_settings(rows(&m.settings));
    ui.set_menu_help(rows(&m.help));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> MenuState {
        MenuState {
            show_hidden: true,
            markdown_line_numbers: false,
            markdown_html: "safe".to_owned(),
            appearance: "dark".to_owned(),
        }
    }

    #[test]
    fn labels_carry_keys_and_marks() {
        let m = build(&state());
        let titles = |v: &[Entry]| v.iter().map(|e| e.title.clone()).collect::<Vec<_>>();
        assert_eq!(
            titles(&m.file_resource),
            [
                "リソースを追加... (Ctrl+N)",
                "リソースを編集...",
                "リソースを削除"
            ]
        );
        assert_eq!(titles(&m.file_quit), ["終了 (Ctrl+Q)"]);
        assert_eq!(
            titles(&m.view),
            [
                "再読み込み (F5)",
                "✓ 隠しファイルを表示",
                "　Markdown に行番号を付ける"
            ]
        );
        assert_eq!(
            titles(&m.html),
            [
                "○ テキスト表示",
                "● 安全なタグのみHTML表示",
                "○ 全てのタグをHTML表示(危険)"
            ]
        );
        assert_eq!(
            titles(&m.appearance),
            ["○ システムに合わせる", "○ ライト", "● ダーク"]
        );
        assert_eq!(titles(&m.settings), ["テキストを開くコマンド..."]);
        assert_eq!(titles(&m.help), ["rviewer について", "バージョン情報"]);
    }

    /// どの項目の id も、モデルのコマンドになる。
    #[test]
    fn every_entry_maps_to_a_command() {
        let m = build(&state());
        for e in m.all() {
            assert!(
                command_for(&e.id).is_some(),
                "{} がコマンドにならない",
                e.id
            );
        }
        assert_eq!(
            command_for("html:raw"),
            Some(Command::SetMarkdownHtml("raw".into()))
        );
        assert_eq!(
            command_for("appearance:light"),
            Some(Command::SetAppearance("light".into()))
        );
        assert_eq!(command_for("nothing"), None);
    }
}
