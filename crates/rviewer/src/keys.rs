//! Slint のキーイベント (文字列と修飾キー) を `rviewer-core::model` の [`Key`] にする。
//!
//! 変換の規則は rmemo の `keys.rs` と同じ。キーはメニューのアクセラレータではなく、ここで変換して
//! `Input::Key` でモデルに渡す。
//!
//! - 文字キーは `text` の文字をそのまま使う。Ctrl が付いて制御文字 (`U+0001` など) で届いたときは、
//!   対応する英字に直す。
//! - 修飾キーだけの押下、Slint の私用領域の未知のキー、そのほかの制御文字は `None` (モデルに渡さない)。

use rviewer_core::model::{Key, KeyCode};
use slint::platform::Key as SKey;

fn is(c: char, k: SKey) -> bool {
    c == char::from(k)
}

/// 修飾キーそのものの文字か。
fn is_modifier(c: char) -> bool {
    [
        SKey::Control,
        SKey::ControlR,
        SKey::Alt,
        SKey::AltGr,
        SKey::Shift,
        SKey::ShiftR,
        SKey::Meta,
        SKey::MetaR,
        SKey::CapsLock,
    ]
    .into_iter()
    .any(|k| is(c, k))
}

fn named(c: char) -> Option<KeyCode> {
    let table = [
        (SKey::UpArrow, KeyCode::Up),
        (SKey::DownArrow, KeyCode::Down),
        (SKey::LeftArrow, KeyCode::Left),
        (SKey::RightArrow, KeyCode::Right),
        (SKey::Home, KeyCode::Home),
        (SKey::End, KeyCode::End),
        (SKey::PageUp, KeyCode::PageUp),
        (SKey::PageDown, KeyCode::PageDown),
        (SKey::Return, KeyCode::Enter),
        (SKey::Escape, KeyCode::Escape),
        (SKey::F5, KeyCode::F5),
    ];
    table.into_iter().find(|(k, _)| is(c, *k)).map(|(_, n)| n)
}

/// Slint のキーイベントから [`Key`] を作る。モデルに渡さないキーは `None`。
pub fn to_key(text: &str, ctrl: bool, alt: bool, shift: bool) -> Option<Key> {
    let c = text.chars().next()?;
    let code = if is_modifier(c) {
        return None;
    } else if let Some(k) = named(c) {
        k
    } else {
        match c {
            ' ' => KeyCode::Space,
            '\n' | '\r' => KeyCode::Enter,
            '\u{1b}' => KeyCode::Escape,
            // Ctrl 付きの制御文字は英字に直す (BackSpace `\u{8}`、Tab `\t`、改行、Slint の修飾キー `U+0010`〜`U+0019` は除く)
            '\u{1}'..='\u{7}' | '\u{b}'..='\u{c}' | '\u{e}'..='\u{f}' | '\u{1a}' if ctrl => {
                KeyCode::Char((b'a' + (c as u8) - 1) as char)
            }
            c if c.is_control() => return None,
            // Slint の私用領域 (未対応の特殊キー)
            '\u{f700}'..='\u{f8ff}' => return None,
            c => KeyCode::Char(c),
        }
    };
    Some(Key {
        code,
        ctrl,
        shift,
        alt,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(text: &str, ctrl: bool) -> Option<KeyCode> {
        to_key(text, ctrl, false, false).map(|k| k.code)
    }

    #[test]
    fn navigation_keys() {
        assert_eq!(
            code(&char::from(SKey::UpArrow).to_string(), false),
            Some(KeyCode::Up)
        );
        assert_eq!(
            code(&char::from(SKey::DownArrow).to_string(), false),
            Some(KeyCode::Down)
        );
        assert_eq!(
            code(&char::from(SKey::LeftArrow).to_string(), false),
            Some(KeyCode::Left)
        );
        assert_eq!(
            code(&char::from(SKey::RightArrow).to_string(), false),
            Some(KeyCode::Right)
        );
        assert_eq!(
            code(&char::from(SKey::PageDown).to_string(), false),
            Some(KeyCode::PageDown)
        );
        assert_eq!(
            code(&char::from(SKey::F5).to_string(), false),
            Some(KeyCode::F5)
        );
        assert_eq!(code("\n", false), Some(KeyCode::Enter));
        assert_eq!(code("\r", false), Some(KeyCode::Enter));
        assert_eq!(code(" ", false), Some(KeyCode::Space));
        assert_eq!(code("\u{1b}", false), Some(KeyCode::Escape));
    }

    #[test]
    fn ctrl_letters() {
        let k = to_key("n", true, false, false).unwrap();
        assert!(k.ctrl && k.is_char('n'));
        // 制御文字で届いたときは英字に直す
        assert!(to_key("\u{6}", true, false, false).unwrap().is_char('f'));
    }

    #[test]
    fn ignored_keys() {
        for k in [
            SKey::Control,
            SKey::Shift,
            SKey::Alt,
            SKey::Meta,
            SKey::CapsLock,
        ] {
            assert_eq!(
                to_key(&char::from(k).to_string(), false, false, false),
                None
            );
        }
        assert_eq!(to_key("", false, false, false), None);
        assert_eq!(to_key("\u{0}", false, false, false), None);
        assert_eq!(to_key("\u{8}", false, false, false), None);
        assert_eq!(
            to_key(&char::from(SKey::F1).to_string(), false, false, false),
            None
        );
    }
}
