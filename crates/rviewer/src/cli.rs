//! コマンド ラインの解釈。xviewer (`main`) に合わせる: 先頭の引数だけを見て、`-h` / `--help` は使い方、
//! `-V` / `--version` はバージョンを出して終わる。それ以外の引数は無視して起動する。

use std::path::Path;

/// 解釈の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Cli {
    /// 通常の起動。
    Run,
    /// 使い方を出して終わる。
    Help,
    /// バージョンを出して終わる。
    Version,
}

/// 引数 (プログラム名を除く) を解釈する。
pub fn parse<S: AsRef<str>>(args: &[S]) -> Cli {
    match args.first().map(AsRef::as_ref) {
        Some("-h" | "--help") => Cli::Help,
        Some("-V" | "--version") => Cli::Version,
        _ => Cli::Run,
    }
}

/// `-h` の文章 (設定ファイルとエラーログのパス、`RVIEWER_DEBUG=1` の説明を含む)。
pub fn help_text(config_path: &Path, log_path: &Path) -> String {
    format!(
        "使い方: rviewer [-h | --help] [-V | --version]\n設定ファイル: {}\nエラーログ: {}\n環境変数 RVIEWER_DEBUG=1 で、起動の段階などの詳しい記録もエラーログに書く",
        config_path.display(),
        log_path.display()
    )
}

/// `-V` の文章。
pub fn version_text() -> String {
    format!("rviewer {}", env!("CARGO_PKG_VERSION"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_first_argument_only() {
        assert_eq!(parse::<&str>(&[]), Cli::Run);
        assert_eq!(parse(&["-h"]), Cli::Help);
        assert_eq!(parse(&["--help"]), Cli::Help);
        assert_eq!(parse(&["-V"]), Cli::Version);
        assert_eq!(parse(&["--version"]), Cli::Version);
        // それ以外は無視して起動する (xviewer と同じ)
        assert_eq!(parse(&["foo"]), Cli::Run);
        assert_eq!(parse(&["foo", "-h"]), Cli::Run);
        assert_eq!(parse(&["--unknown"]), Cli::Run);
    }

    #[test]
    fn help_has_config_path_and_version_has_number() {
        let h = help_text(
            Path::new("/x/rviewer/config.json"),
            Path::new("/x/rviewer/data/error.log"),
        );
        assert!(h.starts_with("使い方: "), "{h}");
        assert!(h.contains("設定ファイル: /x/rviewer/config.json"), "{h}");
        assert!(h.contains("エラーログ: /x/rviewer/data/error.log"), "{h}");
        assert!(h.contains("RVIEWER_DEBUG=1"), "{h}");
        assert_eq!(
            version_text(),
            format!("rviewer {}", env!("CARGO_PKG_VERSION"))
        );
    }
}
