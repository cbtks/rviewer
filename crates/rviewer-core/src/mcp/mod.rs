//! MCP のリソース: Claude Code などから頼まれたファイルを開く (issue #41)。
//!
//! 頼む側 (SSH 先の Claude Code など) は信用しない。何を開いてよいかは、rviewer の側の
//! [`policy`] と [`open`] だけで決める。

pub mod open;
pub mod policy;

#[cfg(test)]
mod tests;
