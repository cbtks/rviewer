//! 外観 (system / light / dark)。S4 では config が使う設定値の正規化だけを置く。
//! 配色の表と OS の明暗の判定は S5 で足す。

/// 外観の選択肢。
pub const APPEARANCES: [&str; 3] = ["system", "light", "dark"];

/// 設定値を `APPEARANCES` のいずれかにする。不正な値 (無い、文字列でない、不明な文字列) は `"system"`。
pub fn normalize_appearance(value: Option<&str>) -> &'static str {
    APPEARANCES
        .iter()
        .copied()
        .find(|a| Some(*a) == value)
        .unwrap_or("system")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_appearance_values() {
        for a in APPEARANCES {
            assert_eq!(normalize_appearance(Some(a)), a);
        }
        for bad in [None, Some(""), Some("blue"), Some("Dark")] {
            assert_eq!(normalize_appearance(bad), "system");
        }
    }
}
