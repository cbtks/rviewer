//! ダイアログの部品 (S13)。画面に出す中身 (`ui/dialogs.slint` の `Dlg`) を埋めることと、
//! フォルダの選択 (`rfd`)。ダイアログの流れ (OK / 取り消しの答えを `Input` にする) は `shell.rs`。
//!
//! 窓の中に膜を張る形 (rmemo と同じ)。OS のダイアログを使うのは、フォルダの選択だけ。

use std::cell::RefCell;
use std::collections::HashMap;

use rviewer_core::config::{McpPlace, Resource, ResourceType};
use rviewer_core::help::HelpKind;
use rviewer_core::model::{AskId, Request, ResourceForm, url_judgement};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::{Dlg, HelpRow, MainWindow};

/// フォルダを 1 つ選ぶ部品。`done` には選んだ場所 (取り消しは `None`) を渡す。
/// 本物は別スレッドで `rfd` を呼び、結果を UI スレッドに戻してから `done` を呼ぶ。
/// テストは偽物に差し替える (`done` は呼び出しの中で呼ばなくてよい)。
pub trait FolderPicker {
    fn pick(&self, initial: String, done: PickDone);
}

/// 選び終わったときに呼ぶ部品。
pub type PickDone = Box<dyn FnOnce(Option<String>)>;

thread_local! {
    /// 別スレッドの結果の戻り先 (UI スレッドだけが触る。`done` は `Send` ではないので、スレッドには番号だけ渡す)。
    static WAITING: RefCell<(u64, HashMap<u64, PickDone>)> =
        RefCell::new((0, HashMap::new()));
}

/// 本物。Linux は xdg-portal (`rfd` の feature)、Windows は OS 標準のダイアログ。
pub struct RfdPicker;

impl FolderPicker for RfdPicker {
    fn pick(&self, initial: String, done: PickDone) {
        let id = WAITING.with(|w| {
            let mut w = w.borrow_mut();
            w.0 += 1;
            let id = w.0;
            w.1.insert(id, done);
            id
        });
        std::thread::spawn(move || {
            let mut dlg = rfd::FileDialog::new().set_title("フォルダを選択");
            if !initial.is_empty() && std::path::Path::new(&initial).is_dir() {
                dlg = dlg.set_directory(&initial);
            }
            let picked = dlg.pick_folder().map(|p| p.to_string_lossy().into_owned());
            // イベント ループが終わっていたら、結果は捨てる (待ちは終了とともに消える)。
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(done) = WAITING.with(|w| w.borrow_mut().1.remove(&id)) {
                    done(picked);
                }
            });
        });
    }
}

/// いま画面に出しているダイアログ (答えの宛先)。
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)] // 1 つしか持たない (出しているダイアログ)
pub enum Active {
    /// `orig` は編集のとき元のリソース (id を引き継ぐ)。`confirm` は「このまま登録しますか?」の確認中の登録内容。
    Resource {
        orig: Option<Resource>,
        confirm: Option<Resource>,
    },
    Remove(String),
    MemoCommand,
    Password(AskId),
    HostKey(AskId),
    Help,
    About,
    Error,
}

fn kind_index(k: ResourceType) -> i32 {
    match k {
        ResourceType::Local => 0,
        ResourceType::Ssh => 1,
        ResourceType::Git => 2,
        ResourceType::Mcp => 3,
    }
}

pub fn index_kind(i: i32) -> ResourceType {
    match i {
        1 => ResourceType::Ssh,
        2 => ResourceType::Git,
        3 => ResourceType::Mcp,
        _ => ResourceType::Local,
    }
}

/// 入力欄の値を `ResourceForm` にする。
pub fn read_form(ui: &MainWindow) -> ResourceForm {
    let d = ui.global::<Dlg>();
    ResourceForm {
        kind: Some(index_kind(d.get_f_type())),
        name: d.get_f_name().into(),
        path: d.get_f_path().into(),
        host: d.get_f_host().into(),
        port: d.get_f_port().into(),
        rpath: d.get_f_rpath().into(),
        url: d.get_f_url().into(),
        mcp_place: if d.get_f_mcp_ssh() {
            McpPlace::Ssh
        } else {
            McpPlace::Local
        },
        mcp_path: d.get_f_mcp_path().into(),
    }
}

fn set_form(d: &Dlg<'_>, f: &ResourceForm) {
    d.set_f_type(kind_index(f.kind.unwrap_or(ResourceType::Local)));
    d.set_f_name(f.name.as_str().into());
    d.set_f_path(f.path.as_str().into());
    d.set_f_host(f.host.as_str().into());
    d.set_f_port(f.port.as_str().into());
    d.set_f_rpath(f.rpath.as_str().into());
    d.set_f_url(f.url.as_str().into());
    d.set_f_mcp_ssh(f.mcp_place == McpPlace::Ssh);
    d.set_f_mcp_path(f.mcp_path.as_str().into());
    d.set_f_error("".into());
    d.set_f_info(url_judgement(&f.url).into());
    d.set_sub_message("".into());
}

/// ダイアログを出す (種類ごとに `Dlg` を埋める)。ダイアログにならない要求は `None`。
pub fn present(ui: &MainWindow, req: &Request) -> Option<Active> {
    let d = ui.global::<Dlg>();
    d.set_yes_no(false);
    d.set_password(false);
    d.set_text("".into());
    d.set_message("".into());
    let active = match req {
        Request::AddResource => {
            d.set_title("リソースの追加".into());
            set_form(&d, &ResourceForm::default());
            d.set_f_mcp_edit(false);
            d.set_kind(1);
            Active::Resource {
                orig: None,
                confirm: None,
            }
        }
        Request::EditResource(res) => {
            d.set_title("リソースの編集".into());
            set_form(&d, &ResourceForm::from_resource(res));
            d.set_f_mcp_edit(res.kind == ResourceType::Mcp);
            d.set_kind(1);
            Active::Resource {
                orig: Some(res.clone()),
                confirm: None,
            }
        }
        Request::ConfirmRemove { id, title, message } => {
            d.set_title(title.as_str().into());
            d.set_message(message.as_str().into());
            d.set_yes_no(true);
            d.set_kind(2);
            Active::Remove(id.clone())
        }
        Request::AskMemoCommand {
            title,
            message,
            initial,
        } => {
            d.set_title(title.as_str().into());
            d.set_message(message.as_str().into());
            d.set_text(initial.as_str().into());
            d.set_kind(3);
            Active::MemoCommand
        }
        Request::Help { title, lines } => {
            d.set_title(title.as_str().into());
            let rows: Vec<HelpRow> = lines
                .iter()
                .map(|l| HelpRow {
                    heading: l.kind == HelpKind::Heading,
                    bullet: l.kind == HelpKind::Bullet,
                    text: l.text.as_str().into(),
                })
                .collect();
            d.set_help_lines(ModelRc::new(VecModel::from(rows)));
            // 開くたびに先頭から
            d.set_help_y(0.0);
            d.set_kind(6);
            Active::Help
        }
        Request::About { title, message } => {
            d.set_title(title.as_str().into());
            d.set_message(message.as_str().into());
            d.set_kind(5);
            Active::About
        }
        Request::Error { title, message } => {
            d.set_title(title.as_str().into());
            d.set_message(message.as_str().into());
            d.set_kind(2);
            Active::Error
        }
        Request::AskPassword {
            ask, title, prompt, ..
        } => {
            d.set_title(title.as_str().into());
            d.set_message(prompt.as_str().into());
            d.set_password(true);
            d.set_kind(3);
            Active::Password(*ask)
        }
        Request::ConfirmHostKey {
            ask,
            title,
            message,
            ..
        } => {
            d.set_title(title.as_str().into());
            d.set_message(message.as_str().into());
            d.set_yes_no(true);
            d.set_kind(2);
            Active::HostKey(*ask)
        }
        Request::CopyToClipboard(_) | Request::Quit => return None,
    };
    Some(active)
}

/// ダイアログを閉じる。入力した文字 (パスワードを含む) は消す。
pub fn clear(ui: &MainWindow) {
    let d = ui.global::<Dlg>();
    d.set_kind(0);
    d.set_text("".into());
    d.set_password(false);
    d.set_sub_message("".into());
    d.set_f_error("".into());
}
