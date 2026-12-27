//! (コピー元: rmemo の crates/memo-core/src/remote/fs.rs、コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07。読み取りの部分 (`stat`、`home`、`listdir`、
//! `read_bytes`) だけを残し、書き込み、`atomic_write`、Document、実パスは削った。`special`、`read_head`、`realpath` を足した。)
//!
//! リモートのファイルの一覧と読み取り。すべて [`RemoteManager::call`] の上で動く
//! (切断のときの張り直し、応答の時間切れ、エラーの対応はそちら)。失敗は [`RemoteError`]。

use std::io::{self, Write};
use std::path::Path;

use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::FileAttributes;
use tokio::io::AsyncReadExt;

use super::{CallError, Conn, MAX_READ_BYTES, RemoteError, RemoteLocation, RemoteManager};

const S_IFMT: u32 = 0o170000;
const S_IFDIR: u32 = 0o040000;
const S_IFREG: u32 = 0o100000;
const S_IFLNK: u32 = 0o120000;
const S_IFIFO: u32 = 0o010000;
const S_IFCHR: u32 = 0o020000;
const S_IFBLK: u32 = 0o060000;
const S_IFSOCK: u32 = 0o140000;

fn is_dir_mode(mode: Option<u32>) -> bool {
    mode.is_some_and(|m| m & S_IFMT == S_IFDIR)
}

fn is_link_mode(mode: Option<u32>) -> bool {
    mode.is_some_and(|m| m & S_IFMT == S_IFLNK)
}

/// FIFO、ソケット、デバイス (開けない項目)。
fn is_special_mode(mode: Option<u32>) -> bool {
    mode.is_some_and(|m| matches!(m & S_IFMT, S_IFIFO | S_IFCHR | S_IFBLK | S_IFSOCK))
}

/// `stat` の結果 (シンボリックリンクは先をたどる)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteStat {
    pub size: u64,
    /// 秒の粒度。
    pub mtime: u64,
    pub mode: u32,
    pub is_dir: bool,
}

impl RemoteStat {
    /// ふつうのファイルか (ディレクトリ、FIFO、ソケット、デバイスでない)。
    pub fn is_regular(&self) -> bool {
        self.mode & S_IFMT == S_IFREG
    }

    fn of(a: &FileAttributes) -> Self {
        RemoteStat {
            size: a.size.unwrap_or(0),
            mtime: a.mtime.unwrap_or(0) as u64,
            mode: a.permissions.unwrap_or(0),
            is_dir: is_dir_mode(a.permissions),
        }
    }
}

/// `listdir` の 1 件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEntry {
    pub name: String,
    /// シンボリックリンクは、先がディレクトリならディレクトリ。壊れたリンクはディレクトリでない。
    pub is_dir: bool,
    /// FIFO、ソケット、デバイス (リンクなら先の種類)。
    pub special: bool,
    pub size: u64,
    pub mtime: u64,
    pub mode: u32,
}

fn join(a: &str, b: &str) -> String {
    if b.starts_with('/') || a.is_empty() {
        b.to_owned()
    } else if a.ends_with('/') {
        format!("{a}{b}")
    } else {
        format!("{a}/{b}")
    }
}

/// `File` の読み書きの `io::Error` を `CallError` にする。接続の失敗は元の SFTP のエラーに戻す
/// (切断なら張り直す)。サーバーの Status の失敗 (文字列だけ) は、その文言を出す。
fn io_err(e: io::Error, path: &str) -> CallError {
    if let Some(inner) = e.get_ref().and_then(|i| i.downcast_ref::<SftpError>()) {
        return CallError::Sftp(inner.clone());
    }
    if e.kind() == io::ErrorKind::TimedOut {
        return CallError::Sftp(SftpError::Timeout);
    }
    match e.kind() {
        io::ErrorKind::Other => CallError::Remote(RemoteError::Other(format!(
            "リモートの操作に失敗しました: {path}: {e}"
        ))),
        _ => CallError::Sftp(SftpError::IO(e.to_string())),
    }
}

/// ファイルの情報 (シンボリックリンクは先をたどる)。無ければ `NotFound`。
pub async fn stat(mgr: &RemoteManager, loc: &RemoteLocation) -> Result<RemoteStat, RemoteError> {
    mgr.call(loc, "stat", |c| {
        let path = loc.path.clone();
        async move { Ok(RemoteStat::of(&c.sftp.metadata(path).await?)) }
    })
    .await
}

/// `loc.path` を、リンクを解決した絶対パスにする (SFTP の realpath)。
pub async fn realpath(mgr: &RemoteManager, loc: &RemoteLocation) -> Result<String, RemoteError> {
    mgr.call(loc, "realpath", |c| {
        let path = loc.path.clone();
        async move { Ok(c.sftp.canonicalize(path).await?.to_string()) }
    })
    .await
}

/// そのホストのホームディレクトリ (`loc.path` は使わない)。
pub async fn home(mgr: &RemoteManager, loc: &RemoteLocation) -> Result<String, RemoteError> {
    mgr.call(loc, "home", |c| async move {
        Ok(c.sftp.canonicalize(".").await?.to_string())
    })
    .await
}

/// ディレクトリの一覧。ディレクトリが先、名前順 (大文字小文字を区別しない。同じなら名前の順)。
///
/// 名前の比較は `to_lowercase`。
pub async fn listdir(
    mgr: &RemoteManager,
    loc: &RemoteLocation,
) -> Result<Vec<RemoteEntry>, RemoteError> {
    mgr.call(loc, "listdir", |c| {
        let dir = loc.path.clone();
        async move {
            let mut out = Vec::new();
            for e in c.sftp.read_dir(dir.clone()).await? {
                let a = e.metadata();
                let name = e.file_name().to_string();
                let mut mode = a.permissions;
                if is_link_mode(mode) {
                    // リンク先の種類で扱う。壊れたリンクなど、たどれないものは、ディレクトリでも special でもない。
                    mode = c
                        .sftp
                        .metadata(join(&dir, &name))
                        .await
                        .ok()
                        .and_then(|t| t.permissions);
                }
                out.push(RemoteEntry {
                    name,
                    is_dir: is_dir_mode(mode),
                    special: is_special_mode(mode),
                    size: a.size.unwrap_or(0),
                    mtime: a.mtime.unwrap_or(0) as u64,
                    mode: a.permissions.unwrap_or(0),
                });
            }
            out.sort_by_cached_key(|e| (!e.is_dir, e.name.to_lowercase(), e.name.clone()));
            Ok(out)
        }
    })
    .await
}

/// 読む前の検査。ディレクトリと特殊なファイルを断り、ファイルの情報を返す。
async fn check_openable(c: &Conn, path: &str) -> Result<FileAttributes, CallError> {
    let st = c.sftp.metadata(path.to_owned()).await?;
    if is_dir_mode(st.permissions) {
        return Err(RemoteError::Other(format!("ディレクトリは開けません: {path}")).into());
    }
    if is_special_mode(st.permissions) {
        return Err(RemoteError::Other(format!("開けない種類のファイルです: {path}")).into());
    }
    Ok(st)
}

/// ファイルの中身を読む。20 MB を超えれば `TooLarge`。ディレクトリは開けない。
pub async fn read_bytes(mgr: &RemoteManager, loc: &RemoteLocation) -> Result<Vec<u8>, RemoteError> {
    let data = mgr
        .call(loc, "read", |c| {
            let path = loc.path.clone();
            async move {
                let st = check_openable(&c, &path).await?;
                let size = st.size.unwrap_or(0);
                if size > MAX_READ_BYTES {
                    return Err(RemoteError::TooLarge {
                        size,
                        limit: MAX_READ_BYTES,
                    }
                    .into());
                }
                let mut f = c.sftp.open(path.clone()).await?;
                let mut data = Vec::with_capacity(size as usize);
                // 上限を 1 バイト超えたところで読むのをやめる (stat の大きさが嘘でも守る)
                (&mut f)
                    .take(MAX_READ_BYTES + 1)
                    .read_to_end(&mut data)
                    .await
                    .map_err(|e| io_err(e, &path))?;
                let _ = f.close().await;
                if data.len() as u64 > MAX_READ_BYTES {
                    return Err(RemoteError::TooLarge {
                        size: data.len() as u64,
                        limit: MAX_READ_BYTES,
                    }
                    .into());
                }
                Ok(data)
            }
        })
        .await?;
    mgr.ctx
        .log(&format!("読み込み: {} {} バイト", loc.host, data.len()));
    Ok(data)
}

/// ファイルの先頭の `len` バイトまでを読む (ファイルが短ければ、全部)。大きさの上限は見ない。
/// ディレクトリは開けない。
pub async fn read_head(
    mgr: &RemoteManager,
    loc: &RemoteLocation,
    len: usize,
) -> Result<Vec<u8>, RemoteError> {
    let data = mgr
        .call(loc, "read", |c| {
            let path = loc.path.clone();
            async move {
                check_openable(&c, &path).await?;
                let mut f = c.sftp.open(path.clone()).await?;
                let mut data = Vec::new();
                (&mut f)
                    .take(len as u64)
                    .read_to_end(&mut data)
                    .await
                    .map_err(|e| io_err(e, &path))?;
                let _ = f.close().await;
                Ok(data)
            }
        })
        .await?;
    mgr.ctx
        .log(&format!("読み込み: {} {} バイト", loc.host, data.len()));
    Ok(data)
}

/// ファイルの中身を、大きさの上限なしで、ローカルの `dest` へ順に書く (全部をメモリに読まない)。
/// `dest` は作り直す (途中で接続が切れて張り直したときも、最初から書き直す)。
/// ディレクトリは開けない。書いたバイト数を返す。
pub async fn download(
    mgr: &RemoteManager,
    loc: &RemoteLocation,
    dest: &Path,
) -> Result<u64, RemoteError> {
    let total = mgr
        .call(loc, "read", |c| {
            let path = loc.path.clone();
            let dest = dest.to_path_buf();
            async move {
                check_openable(&c, &path).await?;
                let local_err = |e: io::Error| {
                    CallError::Remote(RemoteError::Other(format!("{}: {e}", dest.display())))
                };
                let mut f = c.sftp.open(path.clone()).await?;
                let mut out = std::fs::File::create(&dest).map_err(local_err)?;
                let mut buf = vec![0u8; 64 * 1024];
                let mut total = 0u64;
                loop {
                    let n = f.read(&mut buf).await.map_err(|e| io_err(e, &path))?;
                    if n == 0 {
                        break;
                    }
                    out.write_all(&buf[..n]).map_err(local_err)?;
                    total += n as u64;
                }
                out.flush().map_err(local_err)?;
                let _ = f.close().await;
                Ok(total)
            }
        })
        .await?;
    mgr.ctx
        .log(&format!("読み込み: {} {} バイト", loc.host, total));
    Ok(total)
}
