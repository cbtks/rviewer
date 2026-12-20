//! ウィンドウの位置とディスプレイの構成。保存した位置を、次の起動で使ってよいかを判定する。
//!
//! 座標と大きさは物理 px。窓やディスプレイから値を取るのは UI の層で、ここは計算だけをする。

use serde::Serialize;
use serde_json::Value;

/// 窓の上端の帯の高さ。つかんで動かせる部分 (タイトル バー) とみなす。
const BAND_HEIGHT: u32 = 32;
/// 帯が 1 つのディスプレイと重なっていなければならない幅と高さ。
const MIN_VISIBLE: (i64, i64) = (100, 16);

/// ディスプレイ 1 台の、左上の座標と解像度。項目の順は、並べ替えの順 (左上の座標が先) でもある。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Display {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Display {
    fn from_value(v: &Value) -> Option<Self> {
        let size = |k| u32_of(v, k).filter(|n| *n > 0);
        Some(Display {
            x: i32_of(v, "x")?,
            y: i32_of(v, "y")?,
            width: size("width")?,
            height: size("height")?,
        })
    }
}

/// 終了したときの窓の位置 (枠を含む左上) と、そのときのディスプレイの構成。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WindowPosition {
    pub x: i32,
    pub y: i32,
    pub displays: Vec<Display>,
}

impl WindowPosition {
    /// `displays` は左上の座標の順に並べる。
    pub fn new(x: i32, y: i32, mut displays: Vec<Display>) -> Self {
        displays.sort_unstable();
        WindowPosition { x, y, displays }
    }

    /// JSON の値から作る。形が違う、範囲に入らない値がある、`displays` が空のときは `None`。
    pub fn from_value(v: &Value) -> Option<Self> {
        let displays = v
            .get("displays")?
            .as_array()?
            .iter()
            .map(Display::from_value)
            .collect::<Option<Vec<_>>>()?;
        if displays.is_empty() {
            return None;
        }
        Some(Self::new(i32_of(v, "x")?, i32_of(v, "y")?, displays))
    }
}

fn i32_of(v: &Value, key: &str) -> Option<i32> {
    v.get(key)?.as_i64()?.try_into().ok()
}

fn u32_of(v: &Value, key: &str) -> Option<u32> {
    v.get(key)?.as_u64()?.try_into().ok()
}

/// 保存した位置を使わない理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Discard {
    /// ディスプレイの構成 (数、解像度、並べ方) が違う。今の一覧が空のときも含む。
    DisplaysChanged,
    /// 窓の上端が、どのディスプレイにも十分に見えない。
    OffScreen,
}

/// 保存した位置を使ってよければ返す。`now` は今のディスプレイの一覧 (順序は問わない)、
/// `width` は窓の幅 (物理 px)。
pub fn restore(saved: &WindowPosition, now: &[Display], width: u32) -> Result<(i32, i32), Discard> {
    let sorted = |displays: &[Display]| {
        let mut v = displays.to_vec();
        v.sort_unstable();
        v
    };
    if now.is_empty() || sorted(now) != sorted(&saved.displays) {
        return Err(Discard::DisplaysChanged);
    }
    let visible = now.iter().any(|d| {
        overlap((saved.x, width), (d.x, d.width)) >= MIN_VISIBLE.0
            && overlap((saved.y, BAND_HEIGHT), (d.y, d.height)) >= MIN_VISIBLE.1
    });
    if visible {
        Ok((saved.x, saved.y))
    } else {
        Err(Discard::OffScreen)
    }
}

/// (始点, 長さ) の 2 つの区間が重なる長さ (離れていれば 0 以下)。あふれないよう `i64` で計算する。
fn overlap(a: (i32, u32), b: (i32, u32)) -> i64 {
    let end = |(start, len): (i32, u32)| i64::from(start) + i64::from(len);
    end(a).min(end(b)) - i64::from(a.0.max(b.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Display = display(0, 0, 1920, 1080);
    /// 主ディスプレイの左上にある 2 台目 (座標が負)。
    const LEFT: Display = display(-2560, -200, 2560, 1440);
    const WIDTH: u32 = 1000;

    const fn display(x: i32, y: i32, width: u32, height: u32) -> Display {
        Display {
            x,
            y,
            width,
            height,
        }
    }

    /// 構成が変わっていないときの判定。
    fn same(x: i32, y: i32, displays: &[Display], width: u32) -> Result<(i32, i32), Discard> {
        restore(
            &WindowPosition::new(x, y, displays.to_vec()),
            displays,
            width,
        )
    }

    #[test]
    fn new_sorts_displays() {
        let p = WindowPosition::new(1, 2, vec![MAIN, LEFT]);
        assert_eq!(p.displays, [LEFT, MAIN]);
    }

    #[test]
    fn same_displays_restore() {
        assert_eq!(same(120, 80, &[MAIN], WIDTH), Ok((120, 80)));
    }

    #[test]
    fn order_of_displays_is_ignored() {
        let saved = WindowPosition::new(120, 80, vec![MAIN, LEFT]);
        assert_eq!(restore(&saved, &[MAIN, LEFT], WIDTH), Ok((120, 80)));
        assert_eq!(restore(&saved, &[LEFT, MAIN], WIDTH), Ok((120, 80)));
    }

    #[test]
    fn changed_displays_discard() {
        let saved = WindowPosition::new(120, 80, vec![MAIN, LEFT]);
        let cases: [(&str, &[Display]); 6] = [
            ("数が減った", &[MAIN]),
            ("数が増えた", &[MAIN, LEFT, display(1920, 0, 1920, 1080)]),
            ("幅が違う", &[display(0, 0, 1680, 1080), LEFT]),
            ("高さが違う", &[display(0, 0, 1920, 1200), LEFT]),
            ("並べ方が違う", &[MAIN, display(1920, -200, 2560, 1440)]),
            ("一覧が空", &[]),
        ];
        for (name, now) in cases {
            assert_eq!(
                restore(&saved, now, WIDTH),
                Err(Discard::DisplaysChanged),
                "{name}"
            );
        }
        // 保存した側も空なら同じ構成だが、使わない
        assert_eq!(same(120, 80, &[], WIDTH), Err(Discard::DisplaysChanged));
    }

    #[test]
    fn off_screen_discards() {
        for (x, y) in [(3000, 100), (-1500, 100), (100, 2000), (100, -2000)] {
            assert_eq!(
                same(x, y, &[MAIN], WIDTH),
                Err(Discard::OffScreen),
                "{x},{y}"
            );
        }
        // 上端だけが画面の外 (窓の下の方は見えるが、つかめない)
        assert_eq!(same(100, -40, &[MAIN], WIDTH), Err(Discard::OffScreen));
    }

    #[test]
    fn slightly_outside_restores() {
        for (x, y) in [(-8, 0), (1000, 100), (100, -8), (100, 1040)] {
            assert_eq!(same(x, y, &[MAIN], WIDTH), Ok((x, y)), "{x},{y}");
        }
    }

    #[test]
    fn second_display_with_negative_origin_restores() {
        assert_eq!(same(-2000, -150, &[MAIN, LEFT], WIDTH), Ok((-2000, -150)));
    }

    #[test]
    fn visible_threshold() {
        // 幅 100 / 99 (右端と左端)
        assert!(same(1820, 100, &[MAIN], WIDTH).is_ok());
        assert!(same(1821, 100, &[MAIN], WIDTH).is_err());
        assert!(same(-900, 100, &[MAIN], WIDTH).is_ok());
        assert!(same(-901, 100, &[MAIN], WIDTH).is_err());
        // 高さ 16 / 15 (下端と上端)
        assert!(same(100, 1064, &[MAIN], WIDTH).is_ok());
        assert!(same(100, 1065, &[MAIN], WIDTH).is_err());
        assert!(same(100, -16, &[MAIN], WIDTH).is_ok());
        assert!(same(100, -17, &[MAIN], WIDTH).is_err());
        // 2 台にまたがるときは、合計ではなく、どれか 1 台で満たす
        let right = display(1920, 0, 1920, 1080);
        assert!(same(1821, 100, &[MAIN, right], 198).is_err());
        assert!(same(1820, 100, &[MAIN, right], 198).is_ok());
    }

    #[test]
    fn extreme_values_do_not_overflow() {
        for (x, y) in [(i32::MAX, i32::MAX), (i32::MIN, i32::MIN)] {
            assert_eq!(same(x, y, &[MAIN], u32::MAX), Err(Discard::OffScreen));
        }
        let huge = display(i32::MIN, i32::MIN, u32::MAX, u32::MAX);
        assert_eq!(same(0, 0, &[huge], u32::MAX), Ok((0, 0)));
        let far = display(i32::MAX, i32::MAX, u32::MAX, u32::MAX);
        assert_eq!(
            same(i32::MAX, i32::MAX, &[far], u32::MAX),
            Ok((i32::MAX, i32::MAX))
        );
    }
}
