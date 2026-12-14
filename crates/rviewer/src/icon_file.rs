//! アプリのアイコン `assets/icons/rviewer.ico` を、同じ場所の PNG から作り、検証する (テスト専用)。
//!
//! ICO は 6 つの PNG をそのまま並べたもの。`build.rs` が Windows の exe に埋め込む。
//! PNG を変えたら、`RVIEWER_UPDATE_ICO=1` を付けて `cargo test -p rviewer ico_` を実行して作り直す。

use std::path::PathBuf;

/// ICO に入れる大きさ (px)。昇順。
const SIZES: [u32; 6] = [16, 32, 48, 64, 128, 256];
/// ICONDIR の大きさ (バイト)。
const DIR_LEN: usize = 6;
/// ICONDIRENTRY の大きさ (バイト)。
const ENTRY_LEN: usize = 16;

/// `assets/icons` の下のファイル。
fn icon_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets/icons")
        .join(name)
}

/// 元の PNG を `SIZES` の順に読む。大きさがファイル名の数字と違えば失敗する。
fn read_pngs() -> Vec<Vec<u8>> {
    SIZES
        .iter()
        .map(|&size| {
            let name = format!("rviewer-{size}.png");
            let png = std::fs::read(icon_path(&name)).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(png_size(&png), (size, size), "{name} の大きさ");
            png
        })
        .collect()
}

/// PNG の幅と高さを IHDR (シグネチャの直後のチャンク) から読む。
fn png_size(png: &[u8]) -> (u32, u32) {
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "PNG ではない");
    assert_eq!(&png[12..16], b"IHDR");
    let be = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
    (be(16), be(20))
}

/// PNG をそのまま入れた ICO を作る。
fn build_ico(pngs: &[Vec<u8>]) -> Vec<u8> {
    // 幅と高さは 1 バイト。256 は 0 で表す。
    let dim = |v: u32| {
        assert!((1..=256).contains(&v), "ICO に入らない大きさ: {v}");
        (v % 256) as u8
    };
    let mut ico = Vec::new();
    // ICONDIR: reserved、type (1 はアイコン)、項目の数。
    ico.extend(0u16.to_le_bytes());
    ico.extend(1u16.to_le_bytes());
    ico.extend((pngs.len() as u16).to_le_bytes());
    let mut offset = DIR_LEN + ENTRY_LEN * pngs.len();
    for png in pngs {
        let (w, h) = png_size(png);
        // ICONDIRENTRY: 幅、高さ、色数、reserved、planes、bitcount、大きさ、オフセット。
        ico.extend([dim(w), dim(h), 0, 0]);
        ico.extend(1u16.to_le_bytes());
        ico.extend(32u16.to_le_bytes());
        ico.extend((png.len() as u32).to_le_bytes());
        ico.extend((offset as u32).to_le_bytes());
        offset += png.len();
    }
    for png in pngs {
        ico.extend(png);
    }
    ico
}

#[test]
fn ico_matches_pngs() {
    let path = icon_path("rviewer.ico");
    let built = build_ico(&read_pngs());
    if std::env::var("RVIEWER_UPDATE_ICO").as_deref() == Ok("1") {
        std::fs::write(&path, &built).unwrap();
    }
    let saved = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    // 違っても中身のバイト列は出さない。
    assert!(
        saved == built,
        "rviewer.ico が PNG と合わない。RVIEWER_UPDATE_ICO=1 で作り直す"
    );
}

#[test]
fn ico_header() {
    let ico = build_ico(&read_pngs());
    let le16 = |at: usize| u16::from_le_bytes(ico[at..at + 2].try_into().unwrap());
    let le32 = |at: usize| u32::from_le_bytes(ico[at..at + 4].try_into().unwrap()) as usize;
    assert_eq!((le16(0), le16(2), le16(4)), (0, 1, 6));

    let mut sizes = Vec::new();
    // 中身は見出しの直後から、重ならずに並ぶ。
    let mut end = DIR_LEN + ENTRY_LEN * 6;
    for i in 0..6 {
        let at = DIR_LEN + ENTRY_LEN * i;
        assert_eq!(ico[at], ico[at + 1], "幅と高さ");
        sizes.push(if ico[at] == 0 { 256 } else { ico[at] as u32 });
        assert_eq!((le16(at + 4), le16(at + 6)), (1, 32));
        let (len, offset) = (le32(at + 8), le32(at + 12));
        assert!(offset >= end, "項目 {i} が前と重なる");
        end = offset + len;
        assert_eq!(png_size(&ico[offset..end]), (sizes[i], sizes[i]));
    }
    assert_eq!(end, ico.len());
    assert!(sizes.is_sorted());
    assert_eq!(sizes, SIZES);
}
