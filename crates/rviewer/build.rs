// コピー元: /home/chiba/git/rmemo/crates/rmemo/build.rs (コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07)
// Windows の exe には、アイコンとバージョン情報のリソースを埋め込む。エクスプローラーでの見た目と、プロパティの「詳細」のため。
use std::path::Path;

fn main() {
    // 画面なしのテスト (`i-slint-backend-testing` の `ElementHandle`) が要素を探すには、デバッグ情報が要る。
    // リリースの実行ファイルには入れない。
    let release = std::env::var("PROFILE").as_deref() == Ok("release");
    let config = slint_build::CompilerConfiguration::new().with_debug_info(!release);
    slint_build::compile_with_config("ui/app.slint", config).unwrap();

    // `cfg!(windows)` はビルドする側の OS なので、クロス ビルドのためにターゲットの OS を見る。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_resource();
    }
}

/// `OUT_DIR` に `rviewer.rc` を作ってリンクする。作れないときはビルドを失敗にする。
fn embed_windows_resource() {
    let icon = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons/rviewer.ico");
    // slint_build が `rerun-if-changed` を出すので、書かないと .ico の変更に気付かない。
    println!("cargo:rerun-if-changed={}", icon.display());

    // .rc からは名前だけで参照する。絶対パスを書くと、リポジトリの場所が日本語を含むときに rc.exe が読めない。
    let out = std::env::var("OUT_DIR").unwrap();
    let out = Path::new(&out);
    std::fs::copy(&icon, out.join("rviewer.ico")).unwrap();
    let rc = out.join("rviewer.rc");
    std::fs::write(&rc, resource_script()).unwrap();
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_required()
        .unwrap();
}

/// リソース スクリプトの中身。rc.exe は文字コードを取り違えうるので、ここに ASCII 以外を書かない。
fn resource_script() -> String {
    let version = env!("CARGO_PKG_VERSION");
    let numbers = concat!(
        env!("CARGO_PKG_VERSION_MAJOR"),
        ",",
        env!("CARGO_PKG_VERSION_MINOR"),
        ",",
        env!("CARGO_PKG_VERSION_PATCH"),
        ",0"
    );
    // FILEOS 0x40004 は VOS_NT_WINDOWS32、FILETYPE 0x1 は VFT_APP。041104B0 は日本語 (0x0411) と Unicode (1200)。
    format!(
        r#"1 ICON "rviewer.ico"

1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "041104B0"
        BEGIN
            VALUE "FileDescription", "rviewer"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "rviewer"
            VALUE "LegalCopyright", "Copyright (c) 2026 cbtks"
            VALUE "OriginalFilename", "rviewer.exe"
            VALUE "ProductName", "rviewer"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0411, 1200
    END
END
"#
    )
}
