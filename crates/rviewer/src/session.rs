//! ウィンドウの大きさ (`WxH`、論理 px) の変換。保存と復元は `config` の `geometry` (大きさだけ。位置は `placement`)。

/// 既定の大きさ (論理 px)。
pub const DEFAULT_SIZE: (f32, f32) = (1000.0, 650.0);
/// 小さすぎる値は使わない。
const MIN_SIZE: (f32, f32) = (480.0, 240.0);

/// `WxH` を (幅, 高さ) にする。形が違う、小さすぎるときは `None`。
pub fn parse_geometry(s: &str) -> Option<(f32, f32)> {
    let (w, h) = s.split_once('x')?;
    let (w, h) = (w.parse::<f32>().ok()?, h.parse::<f32>().ok()?);
    (w >= MIN_SIZE.0 && h >= MIN_SIZE.1).then_some((w, h))
}

/// 論理 px の大きさを `WxH` にする。
pub fn format_geometry(w: f32, h: f32) -> String {
    format!("{}x{}", w.round() as i64, h.round() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_roundtrip() {
        assert_eq!(parse_geometry("1000x650"), Some((1000.0, 650.0)));
        assert_eq!(format_geometry(1000.4, 649.6), "1000x650");
        assert_eq!(
            parse_geometry(&format_geometry(812.0, 500.0)),
            Some((812.0, 500.0))
        );
        assert_eq!(parse_geometry(""), None);
        assert_eq!(parse_geometry("garbage"), None);
        assert_eq!(parse_geometry("10x10"), None);
    }
}
