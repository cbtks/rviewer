//! `rv` コマンドの設定 (`rv.json`) から、待ち受けるポートとトークンを読む。
//!
//! ローカルの MCP は手元のファイル ([`osdep::rv_config_path`])、SSH の MCP は接続先の
//! `~/.config/rviewer/rv.json` を SFTP で読む。トークンはメモリにだけ持ち、エラーの文にも入れない。

use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

use crate::config::{McpPlace, Resource};
use crate::model::OpenContext;
use crate::osdep;
use crate::proc::{Failure, Interaction};
use crate::remote::{self, RemoteError, RemoteLocation};

/// `rv.json` の大きさの上限。
pub const MAX_SIZE: usize = 64 * 1024;
/// トークンの長さの下限。
pub const MIN_TOKEN_LEN: usize = 32;
/// 接続先の `rv.json` の場所 (ホームから)。
const REMOTE_PATH: &str = ".config/rviewer/rv.json";

/// 待ち受けのトークン。`Debug` では中身を出さない。
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    /// `given` が同じトークンか。比べる時間が、中身に左右されないようにする。
    pub(crate) fn matches(&self, given: &[u8]) -> bool {
        let expected = self.0.as_bytes();
        given.len() == expected.len()
            && std::hint::black_box(
                given
                    .iter()
                    .zip(expected)
                    .fold(0u8, |d, (a, b)| d | (a ^ b)),
            ) == 0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(***)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RvConfig {
    pub port: u16,
    pub token: Token,
}

/// 読めなかった理由。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RvError {
    /// ファイルが無い。探した場所。
    Missing(String),
    /// 読めたが使えない。利用者がファイルを直せば通る。
    Invalid(String),
    /// パスワードの入力か、ホスト鍵の確認が要る。
    Interaction(Interaction),
    /// 読めない。`retryable` なら、時間をおいてやり直せば通る見込みがある。
    Read { message: String, retryable: bool },
}

/// `rv.json` の中身を解釈する。`extensions` などの、ほかの項目は見ない。
pub fn parse(data: &[u8]) -> Result<RvConfig, RvError> {
    let invalid = |why: &str| RvError::Invalid(format!("rv.json が使えません: {why}"));
    if data.len() > MAX_SIZE {
        return Err(invalid("大きすぎます (64 KB まで)"));
    }
    // メモ帳などで付く BOM は読み飛ばす。
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let value: Value = serde_json::from_slice(data).map_err(|e| {
        invalid(&format!(
            "JSON として読めません ({} 行 {} 文字目)",
            e.line(),
            e.column()
        ))
    })?;
    let port = value
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p != 0)
        .ok_or_else(|| invalid("port は 1 から 65535 の数にしてください"))?;
    let token = value
        .get("token")
        .and_then(Value::as_str)
        .filter(|t| t.len() >= MIN_TOKEN_LEN && t.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or_else(|| invalid("token は 32 文字以上の英数字と記号にしてください"))?;
    Ok(RvConfig {
        port,
        token: Token(token.to_owned()),
    })
}

/// MCP のリソース `res` が使う `rv.json` を読む。通信と読み書きをするので、別スレッドで呼ぶ。
pub fn load(ctx: &OpenContext, res: &Resource) -> Result<RvConfig, RvError> {
    let data = match res.mcp_place {
        Some(McpPlace::Ssh) => read_remote(ctx, res)?,
        _ => read_local(ctx)?,
    };
    parse(&data)
}

fn read_local(ctx: &OpenContext) -> Result<Vec<u8>, RvError> {
    let path = osdep::rv_config_path(ctx.os, &ctx.env);
    let failed = |e: io::Error| {
        if e.kind() == io::ErrorKind::NotFound {
            RvError::Missing(path.display().to_string())
        } else {
            RvError::Read {
                message: format!("読めません: {}: {e}", path.display()),
                retryable: true,
            }
        }
    };
    // FIFO などは、開くと止まる。
    if !fs::metadata(&path).map_err(failed)?.is_file() {
        return Err(RvError::Invalid(format!(
            "ふつうのファイルではありません: {}",
            path.display()
        )));
    }
    let mut data = Vec::new();
    fs::File::open(&path)
        .and_then(|f| f.take(MAX_SIZE as u64 + 1).read_to_end(&mut data))
        .map_err(failed)?;
    Ok(data)
}

/// 時間をおいてやり直す見込みがある失敗か。
fn retryable(e: &RemoteError) -> bool {
    matches!(
        e,
        RemoteError::ConnectError(_)
            | RemoteError::OperationTimeout(_)
            | RemoteError::PermissionDenied(_)
            | RemoteError::Other(_)
    )
}

fn read_remote(ctx: &OpenContext, res: &Resource) -> Result<Vec<u8>, RvError> {
    let fatal = Arc::new(AtomicBool::new(false));
    let failed = fatal.clone();
    let result = ctx
        .mcp_view(res)
        .connection()
        .map_err(|e| RvError::Read {
            message: e.0,
            retryable: false,
        })
        .map(|(hub, entry, loc)| {
            // 閲覧や取り寄せの接続は使わない (長い取り寄せの間、張り直しが待たされる)。
            hub.exec_aside(&entry, move |mgr| async move {
                let read = async {
                    let home = remote::fs::home(&mgr, &loc).await?;
                    let path = format!("{}/{REMOTE_PATH}", home.trim_end_matches('/'));
                    let loc = RemoteLocation { path, ..loc };
                    remote::fs::read_head(&mgr, &loc, MAX_SIZE + 1).await
                };
                match read.await {
                    Ok(data) => Ok(Some(data)),
                    Err(RemoteError::NotFound(_)) => Ok(None),
                    Err(err) => {
                        failed.store(!retryable(&err), Ordering::SeqCst);
                        Err(match err {
                            RemoteError::ProxyCommandUnsupported(h) => {
                                RemoteError::Other(format!(
                                    "MCP の待ち受けは ProxyCommand に対応していません (ProxyJump を使ってください): {h}"
                                ))
                            }
                            other => other,
                        })
                    }
                }
            })
        })?;
    match result {
        Ok(Some(data)) => Ok(data),
        Ok(None) => Err(RvError::Missing(format!("接続先の ~/{REMOTE_PATH}"))),
        Err(Failure::Interaction(i)) => Err(RvError::Interaction(i)),
        Err(Failure::Backend(e)) => Err(RvError::Read {
            message: format!("rv.json を読めません: {e}"),
            retryable: !fatal.load(Ordering::SeqCst),
        }),
    }
}
