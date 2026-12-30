//! MCP のリソースの状態の見せ方 (issue #41)。行に出す短い状態と、右側に出す内容 ([`McpPanel`])。
//!
//! 待ち受けの開始と停止、知らせの扱いは `app` が行う。ここは通信もしない値の組み立てだけ。
//! トークンは、モデルには届かない。

use crate::config::{McpPlace, Resource};
use crate::mcp::McpState;
use crate::proc::Interaction;

/// MCP のリソースの状態 (画面の色分けに使う)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpStatus {
    /// 始める前 (`Input::Startup` の前)。
    Stopped,
    Connecting,
    Preparing,
    Waiting,
    Listening,
    Disconnected,
    NeedsAction,
    Error,
}

impl McpStatus {
    pub fn label(self) -> &'static str {
        match self {
            McpStatus::Stopped => "停止中",
            McpStatus::Connecting => "接続中",
            McpStatus::Preparing => "準備中",
            McpStatus::Waiting => "準備待ち",
            McpStatus::Listening => "待ち受け中",
            McpStatus::Disconnected => "切断",
            McpStatus::NeedsAction => "操作待ち",
            McpStatus::Error => "エラー",
        }
    }

    pub(super) fn of(state: Option<&McpState>) -> McpStatus {
        match state {
            None => McpStatus::Stopped,
            Some(McpState::Connecting) => McpStatus::Connecting,
            Some(McpState::Preparing) => McpStatus::Preparing,
            Some(McpState::Waiting { .. }) => McpStatus::Waiting,
            Some(McpState::Listening { .. }) => McpStatus::Listening,
            Some(McpState::Disconnected { .. }) => McpStatus::Disconnected,
            Some(McpState::NeedsAction(_)) => McpStatus::NeedsAction,
            Some(McpState::Error { .. }) => McpStatus::Error,
        }
    }
}

/// MCP のリソースを選んでいる間、右側 (ファイルのツリーの場所) に出す内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpPanel {
    pub res_id: String,
    /// リソースの表示名。
    pub title: String,
    /// 待ち受ける場所 (「ローカル」か「SSH: 接続先」)。
    pub place: String,
    pub status: McpStatus,
    /// 状態の文言 (「待ち受け中」など)。
    pub state: String,
    /// 理由。無ければ空。
    pub reason: String,
    /// 分かっていれば、ポート。
    pub port: Option<u16>,
    /// 開いてよいフォルダ。
    pub folder: String,
    /// 次にすること。無ければ空。
    pub guide: String,
}

/// `setup_error` は、前の準備が失敗した理由。
pub(super) fn panel(
    res: &Resource,
    state: Option<&McpState>,
    setup_error: Option<&str>,
) -> McpPanel {
    let status = McpStatus::of(state);
    let port = match state {
        Some(McpState::Listening { port }) => Some(*port),
        Some(McpState::Disconnected { port, .. }) => *port,
        _ => None,
    };
    let reason = match state {
        Some(
            McpState::Waiting { reason }
            | McpState::Disconnected { reason, .. }
            | McpState::Error { reason },
        ) => reason.clone(),
        Some(McpState::NeedsAction(Interaction::NeedPassword { .. })) => {
            "パスワードの入力が必要です".to_owned()
        }
        Some(McpState::NeedsAction(Interaction::UnknownHostKey { .. })) => {
            "ホスト鍵の確認が必要です".to_owned()
        }
        _ => String::new(),
    };
    let reason = match setup_error {
        Some(e) if reason.is_empty() => format!("準備に失敗しました: {e}"),
        Some(e) => format!("準備に失敗しました: {e}\n{reason}"),
        None => reason,
    };
    let guide = match status {
        McpStatus::Preparing => "rv と SKILL を置いています。",
        McpStatus::Waiting => {
            "「再接続」を押すと、rv を置き直して初期化します。手で行うなら、Claude Code が動くコンピューターで \
             rv --init を実行してください (実行すると、自動で待ち受けを始めます)。"
        }
        McpStatus::Listening if setup_error.is_some() => {
            "原因を直してから「再接続」を押すと、もう一度置きます。"
        }
        McpStatus::Disconnected => "自動で接続し直します。",
        McpStatus::NeedsAction => "「再接続」を押すと、もう一度尋ねます。",
        McpStatus::Error => "原因を直してから「再接続」を押してください。",
        _ => "",
    };
    McpPanel {
        res_id: res.id.clone(),
        title: res.display_name(),
        place: match res.mcp_place {
            Some(McpPlace::Ssh) => format!("SSH: {}", res.host),
            _ => "ローカル".to_owned(),
        },
        status,
        state: status.label().to_owned(),
        reason,
        port,
        folder: match res.path.trim() {
            "" => "~".to_owned(),
            p => p.to_owned(),
        },
        guide: guide.to_owned(),
    }
}
