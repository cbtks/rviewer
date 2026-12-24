//! テキストを開くコマンドの xmemo が、引数の `/ssh:` に対応しているかを調べる。
//!
//! xmemo には版を出力するオプションが無い (どんな引数でも画面が起動する) ので、実行せずに見分ける。
//!
//! - ふつうの実行ファイル: 中に `MARKER` の文言があるか。
//! - Windows の実行エイリアス (中身の無いリパース ポイント): リンク先のパッケージの版。
//!
//! 調べられないときは、すべて「対応していない」にする (写しを開くだけで、エラーにはならない)。

use std::io::{self, Read};
use std::path::Path;

use crate::opener;
use crate::osdep::Os;

/// `/ssh:` に対応した xmemo の実行ファイルにだけ入る文字列。rmemo の `crates/rmemo/src/startup.rs` の
/// `OpenTarget::Invalid` のエラーの文言 (rmemo#28 で追加)。
/// rviewer の実行ファイルにも入るが、調べるのは xmemo という名前のコマンドだけなので問題ない。
const MARKER: &str = "場所が不正です";

/// `MARKER` を探すときに 1 回に読むバイト数。
const CHUNK: usize = 1024 * 1024;

/// コマンドが xmemo か。ファイル名が `xmemo`、Windows では大文字と小文字を区別せずに
/// `xmemo` か `xmemo.exe`。別のコマンドを挟むもの (`env X=1 xmemo`) と、名前を変えたものは含まない。
pub fn is_xmemo(os: Os, cmd: &str) -> bool {
    match os {
        Os::Linux => cmd.rsplit('/').next() == Some("xmemo"),
        Os::Windows => cmd.rsplit(['/', '\\']).next().is_some_and(|name| {
            name.eq_ignore_ascii_case("xmemo") || name.eq_ignore_ascii_case("xmemo.exe")
        }),
    }
}

/// `MARKER` の UTF-8 のバイト列があるか。全部をメモリに載せず、`CHUNK` ずつ読む。
pub fn contains_marker(mut reader: impl Read) -> io::Result<bool> {
    let marker = MARKER.as_bytes();
    // 読む境目にまたがっても見つかるように、前の末尾 (文言より 1 バイト短い長さまで) を先頭に残す。
    let overlap = marker.len() - 1;
    let mut buf = vec![0u8; overlap + CHUNK];
    let mut kept = 0;
    loop {
        let n = match reader.read(&mut buf[kept..kept + CHUNK]) {
            Ok(0) => return Ok(false),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let filled = kept + n;
        if buf[..filled]
            .windows(marker.len())
            .any(|w| w[0] == marker[0] && w == marker)
        {
            return Ok(true);
        }
        kept = filled.min(overlap);
        buf.copy_within(filled - kept..filled, 0);
    }
}

/// 実行エイリアスのリパース ポイントのタグ (`IO_REPARSE_TAG_APPEXECLINK`)。
#[cfg(any(windows, test))]
const APPEXECLINK_TAG: u32 = 0x8000_001B;

/// エイリアスのリンク先の exe のパスから、パッケージ版の xmemo の版を取り、1.1.0.0 より新しいかを返す。
/// 1.1.0.0 (Store で公開したもの) は `/ssh:` に対応していない。版が取れなければ false。
#[cfg(any(windows, test))]
fn alias_supports_ssh(target: &str) -> bool {
    target
        .split(['/', '\\'])
        .find_map(|part| {
            // パッケージのフォルダは `<名前>_<版>_<アーキテクチャ>__<発行者のハッシュ>`。
            let part = part.to_ascii_lowercase();
            let (version, _) = part.strip_prefix("cbtks.xmemo_")?.split_once('_')?;
            let numbers: Vec<u16> = version
                .split('.')
                .map(str::parse)
                .collect::<Result<_, _>>()
                .ok()?;
            <[u16; 4]>::try_from(numbers).ok()
        })
        .is_some_and(|version| version > [1, 1, 0, 0])
}

/// リパース ポイントのデータのタグ。短すぎれば None。
#[cfg(any(windows, test))]
fn reparse_tag(buf: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(*buf.first_chunk()?))
}

/// 実行エイリアスのリパース ポイントのデータ (`REPARSE_DATA_BUFFER`) から、リンク先の exe のパスを取り出す。
/// 別のタグ、途中で切れたデータ、想定外の並びは None。
///
/// 並びは Microsoft の文書に無い (解析で知られているもの)。
/// ヘッダー (タグ u32、データの長さ u16、予約 u16) の後に、版 u32 (知られているのは 3)、
/// NUL で終わる UTF-16LE の文字列 (パッケージのファミリ名、AUMID、リンク先の exe、アプリの種類) が並ぶ。
#[cfg(any(windows, test))]
fn parse_app_exec_link(buf: &[u8]) -> Option<String> {
    if reparse_tag(buf)? != APPEXECLINK_TAG {
        return None;
    }
    let len = u16::from_le_bytes([*buf.get(4)?, *buf.get(5)?]);
    let data = buf.get(8..8 + usize::from(len))?;
    let (version, strings) = data.split_first_chunk()?;
    if u32::from_le_bytes(*version) != 3 {
        return None;
    }
    let mut units = strings.as_chunks().0.iter().map(|&c| u16::from_le_bytes(c));
    // NUL で終わっていない文字列は、途中で切れているので使わない。
    let mut next_string = || {
        let mut s = Vec::new();
        loop {
            match units.next()? {
                0 => return Some(s),
                c => s.push(c),
            }
        }
    };
    next_string()?; // ファミリ名
    next_string()?; // AUMID
    let target = String::from_utf16(&next_string()?).ok()?;
    (!target.is_empty()).then_some(target)
}

/// リパース ポイントのデータを、リンク先をたどらずに読む。リパース ポイントでないとき、失敗したときは None。
#[cfg(windows)]
fn read_reparse_data(path: &Path) -> Option<Vec<u8>> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, MAXIMUM_REPARSE_DATA_BUFFER_SIZE,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::FSCTL_GET_REPARSE_POINT;

    // ハンドルは file を捨てるときに閉じる。
    let file = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let mut buf = vec![0u8; MAXIMUM_REPARSE_DATA_BUFFER_SIZE as usize];
    let mut len = 0u32;
    // SAFETY: ハンドルは file が開いている間は有効。入力は無い (null、長さ 0)。buf と len は、
    // 呼び出しの間は生きている書き込める領域で、buf の長さを渡している。同期で開いたので OVERLAPPED は null。
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_GET_REPARSE_POINT,
            std::ptr::null(),
            0,
            buf.as_mut_ptr().cast(),
            buf.len() as u32,
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return None;
    }
    buf.truncate(len as usize);
    Some(buf)
}

/// `memo_command` のコマンドが xmemo で、`/ssh:` に対応しているか。コマンドは実行しない。
/// 引用符が閉じていない、見つからない、読めないなどの失敗は、すべて false。
pub fn supports_ssh(os: Os, memo_command: &str) -> bool {
    let Ok(parts) = opener::split_memo_command(os, memo_command) else {
        return false;
    };
    let Some(cmd) = parts.first().filter(|c| is_xmemo(os, c)) else {
        return false;
    };
    // `Launcher::command_exists` と違い、PATH に無いコマンドをカレント ディレクトリから探さない。
    let Some(path) = opener::find_command(os, cmd) else {
        return false;
    };
    // 実行エイリアスは中身を読めないので、先にリパース ポイントを調べる。
    #[cfg(windows)]
    if let Some(data) = read_reparse_data(&path)
        && reparse_tag(&data) == Some(APPEXECLINK_TAG)
    {
        return parse_app_exec_link(&data).is_some_and(|target| alias_supports_ssh(&target));
    }
    file_contains_marker(&path)
}

fn file_contains_marker(path: &Path) -> bool {
    std::fs::File::open(path)
        .and_then(contains_marker)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const LIN: Os = Os::Linux;
    const WIN: Os = Os::Windows;

    #[test]
    fn is_xmemo_by_file_name() {
        assert!(is_xmemo(LIN, "xmemo"));
        assert!(is_xmemo(LIN, "/usr/local/bin/xmemo"));
        assert!(is_xmemo(WIN, "xmemo"));
        assert!(is_xmemo(WIN, "xmemo.exe"));
        assert!(is_xmemo(WIN, r"C:\Tools\XMEMO.EXE"));
        assert!(is_xmemo(WIN, "C:/Tools/xmemo"));
        for (os, cmd) in [
            (LIN, "memo"),
            (LIN, "xmemo2"),
            (LIN, "xmemo.exe"),
            (LIN, "XMEMO"),
            (LIN, r"C:\Tools\xmemo"),
            (LIN, "/opt/xmemo/"),
            (LIN, ""),
            (WIN, "memo.exe"),
            (WIN, "xmemo2.exe"),
            (WIN, "xmemo.cmd"),
            (WIN, ""),
        ] {
            assert!(!is_xmemo(os, cmd), "{os:?} {cmd:?}");
        }
    }

    /// 1 回の read で少しずつしか返さない Read。
    struct Trickle<'a>(&'a [u8]);

    impl Read for Trickle<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf.len().min(5);
            self.0.read(&mut buf[..n])
        }
    }

    #[test]
    fn contains_marker_finds_anywhere() {
        let marker = MARKER.as_bytes();
        let found = |data: &[u8]| contains_marker(data).unwrap();
        // 先頭と末尾
        let mut data = marker.to_vec();
        data.extend_from_slice(b"abc");
        assert!(found(&data));
        let mut data = b"abc".to_vec();
        data.extend_from_slice(marker);
        assert!(found(&data));
        // 読む境目をまたぐ位置
        for before in 0..=marker.len() {
            let mut data = vec![0u8; CHUNK * 2 - before];
            data.extend_from_slice(marker);
            data.extend_from_slice(b"tail");
            assert!(found(&data), "{before}");
        }
        assert!(contains_marker(Trickle(&data)).unwrap());
        // 無い、空、途中まで
        assert!(!found(&vec![b'a'; CHUNK + 100]));
        assert!(!found(b""));
        assert!(!found(&marker[..marker.len() - 1]));
    }

    #[test]
    fn alias_supports_ssh_by_package_version() {
        let target = |package: &str| {
            format!(r"C:\Program Files\WindowsApps\{package}_x64__abc123\xmemo.exe")
        };
        for package in [
            "cbtks.xmemo_1.1.1.0",
            "cbtks.xmemo_1.2.0.0",
            "cbtks.xmemo_1.10.0.0",
            "cbtks.xmemo_2.0.0.0",
        ] {
            assert!(alias_supports_ssh(&target(package)), "{package}");
        }
        for package in [
            "cbtks.xmemo_1.1.0.0",
            "cbtks.xmemo_1.0.9.0",
            "cbtks.rviewer_1.2.0.0",
            "other.xmemo_1.2.0.0",
            "cbtks.xmemo_1.2.0",
            "cbtks.xmemo_1.2.0.0.0",
            "cbtks.xmemo_1.x.0.0",
            "cbtks.xmemo_",
        ] {
            assert!(!alias_supports_ssh(&target(package)), "{package}");
        }
        assert!(!alias_supports_ssh(r"C:\Tools\xmemo.exe"));
        assert!(!alias_supports_ssh(""));
    }

    /// リパース ポイントのデータを作る。
    fn reparse(tag: u32, version: u32, strings: &[&str]) -> Vec<u8> {
        let mut data = version.to_le_bytes().to_vec();
        for s in strings {
            for c in s.encode_utf16().chain(Some(0)) {
                data.extend_from_slice(&c.to_le_bytes());
            }
        }
        let mut buf = tag.to_le_bytes().to_vec();
        buf.extend_from_slice(&(data.len() as u16).to_le_bytes());
        buf.extend_from_slice(&[0, 0]);
        buf.extend_from_slice(&data);
        buf
    }

    #[test]
    fn parse_app_exec_link_takes_target() {
        let target = r"C:\Program Files\WindowsApps\cbtks.xmemo_1.2.0.0_x64__abc\xmemo.exe";
        let strings = [
            "cbtks.xmemo_abc",
            "cbtks.xmemo_abc!cbtks.xmemo",
            target,
            "0",
        ];
        let good = reparse(APPEXECLINK_TAG, 3, &strings);
        assert_eq!(parse_app_exec_link(&good).as_deref(), Some(target));
        // 別のタグ (シンボリック リンク) と、知らない版
        assert_eq!(
            parse_app_exec_link(&reparse(0xA000_000C, 3, &strings)),
            None
        );
        assert_eq!(
            parse_app_exec_link(&reparse(APPEXECLINK_TAG, 4, &strings)),
            None
        );
        // 文字列が足りない、空
        assert_eq!(
            parse_app_exec_link(&reparse(APPEXECLINK_TAG, 3, &strings[..2])),
            None
        );
        assert_eq!(
            parse_app_exec_link(&reparse(APPEXECLINK_TAG, 3, &["a", "b", "", "0"])),
            None
        );
        // どこで切れても panic しない
        for len in 0..good.len() {
            assert_eq!(parse_app_exec_link(&good[..len]), None, "{len}");
        }
        // データの長さがリンク先の途中までしか無い
        let mut short = good.clone();
        let cut = 4 + (strings[0].len() + 1 + strings[1].len() + 1) * 2 + 10;
        short[4..6].copy_from_slice(&(cut as u16).to_le_bytes());
        assert_eq!(parse_app_exec_link(&short), None);
    }

    /// `dir/sub/name` に、実行できる小さなファイルを作る。
    fn mk_exe(dir: &Path, sub: &str, name: &str, data: &[u8]) -> PathBuf {
        let dir = dir.join(sub);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, data).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }

    #[test]
    fn supports_ssh_looks_into_executable() {
        let t = tempfile::tempdir().unwrap();
        let os = Os::current();
        let with = format!("\0\0{MARKER}\0");
        let new = mk_exe(t.path(), "new", "xmemo", with.as_bytes());
        let old = mk_exe(t.path(), "old", "xmemo", b"\0\0old\0");
        let renamed = mk_exe(t.path(), "new", "memo", with.as_bytes());
        let command = |p: &Path| format!("\"{}\" {{file}}", p.display());
        assert!(supports_ssh(os, &command(&new)));
        assert!(!supports_ssh(os, &command(&old)));
        assert!(!supports_ssh(os, &command(&renamed)));
        assert!(!supports_ssh(os, &command(&t.path().join("none/xmemo"))));
        // 引用符が閉じていない
        assert!(!supports_ssh(os, &format!("\"{}", new.display())));
    }
}
