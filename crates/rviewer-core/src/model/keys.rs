//! キーの表現。Slint に依存しない。
//!
//! rmemo の `keymap` と同じく、メニューにアクセラレータは登録せず、キーはモデルだけで解釈する
//! (`App::handle(Input::Key(..))`)。UI 側は Slint の `KeyEvent` からこの型を作る。
//!
//! - 文字キーは論理キーの文字を `KeyCode::Char` に入れる。Ctrl が付くと制御文字
//!   (`\u{1}` など) が届く環境があるので、`U+0020` 未満の文字を `Char` にしてはいけない。
//! - 空白は `Space`、Return とテンキーの Enter は `Enter` にする。
//! - IME が処理中のキーはモデルに渡さない (UI 側で除く)。

/// キーの種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCode {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Enter,
    Space,
    Escape,
    F5,
    /// 文字キー (論理キーの文字。英字は大文字小文字を区別しない)。
    Char(char),
}

/// 修飾キー付きのキー。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub code: KeyCode,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Key {
    /// 修飾キー無し。
    pub fn plain(code: KeyCode) -> Self {
        Key {
            code,
            ctrl: false,
            shift: false,
            alt: false,
        }
    }

    /// Ctrl 付き。
    pub fn ctrl(c: char) -> Self {
        Key {
            code: KeyCode::Char(c),
            ctrl: true,
            shift: false,
            alt: false,
        }
    }

    /// 文字キーか (小文字にして比べる)。
    pub fn is_char(&self, c: char) -> bool {
        matches!(self.code, KeyCode::Char(k) if k.to_lowercase().eq(c.to_lowercase()))
    }
}
