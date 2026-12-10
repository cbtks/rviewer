//! クリップボード (arboard)。rmemo の `clipboard.rs` から、書くだけに削った。
//!
//! Wayland (data-control) と X11 では、`arboard::Clipboard` を作った側が内容を配る。インスタンスを
//! 捨てると貼り付けられなくなるので、アプリが終わるまで持ち続ける。パスは 1 行なので、改行の変換は要らない。
//! テストでは実際のクリップボードに触れない `Clip` の実装を差し込む。

/// クリップボードに文字列を書くもの。
pub trait Clip {
    fn set_text(&mut self, text: &str) -> Result<(), String>;
}

enum Inner {
    System(Box<arboard::Clipboard>),
    /// 作れなかった (表示先が無いなど)。理由を持つ。
    Unavailable(String),
}

/// 実際のクリップボード。作れなければ、使うたびにエラーを返す。
pub struct SystemClipboard(Inner);

impl SystemClipboard {
    pub fn new() -> Self {
        SystemClipboard(match arboard::Clipboard::new() {
            Ok(c) => Inner::System(Box::new(c)),
            Err(e) => Inner::Unavailable(e.to_string()),
        })
    }
}

impl Default for SystemClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Clip for SystemClipboard {
    fn set_text(&mut self, text: &str) -> Result<(), String> {
        match &mut self.0 {
            Inner::System(c) => c.set_text(text.to_owned()).map_err(|e| e.to_string()),
            Inner::Unavailable(e) => Err(e.clone()),
        }
    }
}
