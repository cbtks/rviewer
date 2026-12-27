//! UI のモデル層 (状態機械)。Slint に依存しない。画面なしでテストできる。
//!
//! 構成:
//! - `tree`: 汎用の平らなツリー (ノード、深さ、開閉、選択、目印の行、行の差分、キーの意味)。
//! - `resources`: リソース一覧 (リソースとブランチの行、#14 の開閉、#16 の差分更新、通し番号)。
//! - `files`: ファイル ツリー (遅延読み込みの目印の行、「(読めません)」、隠しファイル)。
//! - `keys`: Slint に依存しないキーの型。
//! - `job`: 別スレッドで実行する仕事 (`Job`) と、その実行が使う `Backend`。
//! - `mcp`: MCP のリソースの状態の見せ方。
//! - `app`: 全体の状態機械 `App`。入力 (`Input`) を受けて出力 (`Update`) を返す。

pub mod app;
pub mod files;
pub mod form;
pub mod job;
pub mod keys;
pub mod mcp;
pub mod resources;
pub mod tree;

pub use app::{
    App, AskId, Command, ContextItem, ContextMenu, Input, Pane, Request, SAVE_DELAY_MS, Status,
    Update,
};
pub use form::{Check, ResourceForm, check as check_form, url_judgement};
pub use job::{Backend, Job, JobId, JobOutput, JobResult, OpenContext, SystemBackend};
pub use keys::{Key, KeyCode};
pub use mcp::{McpPanel, McpStatus};
pub use resources::default_name;
pub use tree::{Icon, Row, RowsChange};

#[cfg(test)]
mod tests;
