//! MCP のリソース: Claude Code などから頼まれたファイルを開く (issue #41)。
//!
//! 頼む側 (SSH 先の Claude Code など) は信用しない。何を開いてよいかは、rviewer の側の
//! [`policy`] と [`open`] だけで決める。

//!
//! - [`rv_config`]: ポートとトークン (`rv.json`) を読む。
//! - `server`: HTTP の保護と `open_file` のツール。
//! - `setup`: `rv` の配置と `rv --init` (準備)。
//! - [`service`]: リソースごとの待ち受けと張り直し (専用のスレッド)。

pub mod open;
pub mod policy;
pub mod rv_config;
mod server;
pub mod service;
mod setup;

pub use service::{McpEvent, McpMessage, McpService, McpSink, McpState, McpTiming};

#[cfg(test)]
mod rv_tests;
#[cfg(test)]
mod service_tests;
#[cfg(test)]
mod tests;
