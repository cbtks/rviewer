// コピー元: /home/chiba/git/rmemo/crates/rmemo/src/errlog.rs (コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07)。
// 環境変数を `RVIEWER_DEBUG` に、ログの場所を rviewer の `data_dir` にし、キーの記録を、起動の段階などの
// 詳しい記録 (`debug`) に置き換えた。
//! エラーとパニックの記録。
//!
//! Windows の GUI アプリ (`windows_subsystem = "windows"`) には標準エラー出力が無く、パニックや
//! エラーが見えない。そのため、記録は両方の OS で、標準エラー出力 (あれば) と、データの場所の
//! `error.log` (`osdep::data_dir` の下。Windows は `%LOCALAPPDATA%\rviewer\error.log`) へ追記する。ファイルは `MAX_BYTES` を
//! 超えたら、後ろの `KEEP_BYTES` だけ残して縮める。`RVIEWER_DEBUG=1` のときは、起動の段階などの
//! 詳しい記録 (`debug`) も書く。ここでは決してパニックしない。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use rviewer_core::osdep::{self, Env, Os};

pub const LOG_NAME: &str = "error.log";
pub const MAX_BYTES: usize = 200 * 1024;
pub const KEEP_BYTES: usize = 100 * 1024;

/// ログファイルの場所 (`RVIEWER_DIR` があればその下の data)。
pub fn log_path() -> PathBuf {
    osdep::data_dir(Os::current(), &Env::from_process()).join(LOG_NAME)
}

/// `RVIEWER_DEBUG=1` か。
pub fn debug_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("RVIEWER_DEBUG").is_ok_and(|v| v == "1"))
}

/// ファイルの中身が `MAX_BYTES` を超えていたら、縮めた中身を返す (超えていなければ None)。
/// 後ろの `KEEP_BYTES` を残し、途中から始まる最初の行は捨てる。
pub fn shrink(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() <= MAX_BYTES {
        return None;
    }
    let tail = &data[data.len() - KEEP_BYTES..];
    Some(match tail.iter().position(|&b| b == b'\n') {
        Some(nl) => tail[nl + 1..].to_vec(),
        None => tail.to_vec(),
    })
}

/// 各行の先頭に時刻を付ける。最後は改行で終わる。
pub fn format_lines(stamp: &str, text: &str) -> String {
    text.trim_end_matches('\n')
        .split('\n')
        .map(|l| format!("{stamp} {l}\n"))
        .collect()
}

/// ディレクトリを自分だけが読める (Unix は 0700) ようにして作る。
fn create_private_dir(d: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(d)?;
        fs::set_permissions(d, fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(d)
    }
}

/// `path` に追記する。大きすぎれば先に縮める。
pub fn append_to(path: &Path, line: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.exists()
    {
        create_private_dir(parent)?;
    }
    if fs::metadata(path).is_ok_and(|m| m.len() as usize > MAX_BYTES)
        && let Ok(data) = fs::read(path)
        && let Some(small) = shrink(&data)
    {
        fs::write(path, small)?;
    }
    let mut opts = fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(line.as_bytes())
}

/// 標準エラー出力 (あれば) とログファイルへ書く。
pub fn write(text: &str) {
    let stamp = chrono::Local::now()
        .format("%Y-%m-%d %H:%M:%S%.3f")
        .to_string();
    let line = format_lines(&stamp, text);
    // 標準エラー出力が無い (Windows の GUI アプリ) ときの書き込みの失敗は無視する
    let _ = std::io::stderr().write_all(line.as_bytes());
    let _ = append_to(&log_path(), &line);
}

/// `RVIEWER_DEBUG=1` のときだけ、詳しい記録 (起動の段階など) を書く。
pub fn debug(text: impl FnOnce() -> String) {
    if debug_enabled() {
        write(&format!("[rviewer] {}", text()));
    }
}

/// 値のデバッグ表示の先頭の名前 (列挙型の変種名) だけを返す。中身 (パスワードなど) は含めない。
pub fn variant_name(debug: &str) -> &str {
    let end = debug
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(debug.len());
    &debug[..end]
}

/// パニックを記録するようにする。元のフックも呼ぶ (プロセスの終了は標準の動きに任せる)。
pub fn install_panic_hook() {
    let orig = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let bt = std::backtrace::Backtrace::force_capture();
        write(&format!("[rviewer] パニック: {info}\n{bt}"));
        orig(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_data_is_kept() {
        assert_eq!(shrink(&vec![b'a'; MAX_BYTES]), None);
        assert_eq!(shrink(b""), None);
    }

    #[test]
    fn large_data_keeps_tail_from_next_line() {
        let mut d = Vec::new();
        let mut i = 0;
        while d.len() <= MAX_BYTES {
            d.extend_from_slice(format!("line {i:08}\n").as_bytes());
            i += 1;
        }
        let s = shrink(&d).unwrap();
        assert!(s.len() < KEEP_BYTES && s.len() > KEEP_BYTES - 40);
        assert!(s.starts_with(b"line "), "途中の行は捨てる");
        assert!(d.ends_with(&s));
    }

    #[test]
    fn large_data_without_newline_keeps_raw_tail() {
        let d = vec![b'x'; MAX_BYTES + 1];
        assert_eq!(shrink(&d).unwrap().len(), KEEP_BYTES);
    }

    #[test]
    fn lines_get_stamp() {
        assert_eq!(format_lines("T", "a\nb\n\n"), "T a\nT b\n");
        assert_eq!(format_lines("T", "a"), "T a\n");
    }

    #[test]
    fn variant_name_drops_contents() {
        assert_eq!(variant_name("Password { secret: \"x\" }"), "Password");
        assert_eq!(variant_name("Quit"), "Quit");
        assert_eq!(variant_name("Key(Enter)"), "Key");
        assert_eq!(variant_name(""), "");
    }

    #[test]
    fn append_creates_dir_and_truncates() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("sub").join(LOG_NAME);
        append_to(&p, "T one\n").unwrap();
        append_to(&p, "T two\n").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "T one\nT two\n");
        let big = "T filler line\n".repeat(MAX_BYTES / 14 + 10);
        fs::write(&p, big).unwrap();
        append_to(&p, "T last\n").unwrap();
        let after = fs::read_to_string(&p).unwrap();
        assert!(after.len() <= KEEP_BYTES + 20);
        assert!(after.ends_with("T last\n"));
    }

    #[cfg(unix)]
    #[test]
    fn new_log_and_dir_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("sub").join(LOG_NAME);
        append_to(&p, "T one\n").unwrap();
        let mode = |q: &Path| fs::metadata(q).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&p), 0o600);
        assert_eq!(mode(p.parent().unwrap()), 0o700);
    }
}
