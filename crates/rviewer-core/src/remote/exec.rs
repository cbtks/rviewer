//! SSH でのコマンドの実行 (rviewer で足したもの。issue #46 の S4)。
//!
//! - 接続は、[`super::forward`] と同じく、閲覧とは別に張る。SFTP は開かず、端末 (pty) も使わない。
//! - 非同期の関数は、呼び出し側のランタイムの上で動く。
//! - ProxyJump は扱える。ProxyCommand は扱えない (接続せずにエラーにする)。
//! - コマンドは、サーバーのシェルが解釈する。外からの値を混ぜないのは、呼び出し側の役目。

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::ChannelMsg;

use super::connect::{self, Link};
use super::forward::{ForwardError, connect_failure};
use super::hub;
use super::{Ctx, Prompter, RemoteLocation};
use crate::proc::{BackendError, Failure};

/// 受け取る出力の上限 (標準出力と標準エラーの合計)。超えた分は捨てる。
pub const EXEC_OUTPUT_LIMIT: usize = 64 * 1024;

/// 終わったコマンドの結果。0 以外の終了コードも、値として返す。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecOutput {
    pub code: u32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// [`run`] の失敗。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecError {
    /// 接続の失敗と、実行の途中の切断。分け方は、転送と同じ。
    Connect(ForwardError),
    /// 接続はできたが、結果を得られない (拒否、シグナル、時間切れなど)。時間切れは、接続中も含む。
    Run(BackendError),
}

impl fmt::Display for ExecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExecError::Connect(e) => e.fmt(f),
            ExecError::Run(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ExecError {}

/// 途中で future を捨てた場合も含めて、接続 (踏み台を含む) を切る (完了は待たない)。
struct Disconnect(Arc<Link>);

impl Drop for Disconnect {
    fn drop(&mut self) {
        // 開いたチャネルが残っていると、Handle を捨てるだけでは接続が終わらない
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let link = self.0.clone();
            runtime.spawn(async move { link.disconnect().await });
        }
    }
}

/// `loc` に接続して `command` を実行し、`stdin` を渡して、終わるまで待つ。
/// `timeout` は、接続を含めた全体の上限。
///
/// `loc` の `path` は使わない。パスワードと未知のホスト鍵は、[`super::forward::open_forward`] と同じく、
/// `entry` のリソースに答えてから呼び直す。途中でやめるときは、future を捨てればよい
/// (サーバーのコマンドは、止まるとは限らない)。
pub async fn run(
    entry: &hub::Entry,
    loc: &RemoteLocation,
    command: &str,
    stdin: &[u8],
    timeout: Duration,
) -> Result<ExecOutput, ExecError> {
    tokio::time::timeout(timeout, execute(entry, loc, command, stdin))
        .await
        .unwrap_or_else(|_| {
            Err(ExecError::Run(BackendError(format!(
                "{}: コマンドの実行が時間切れです ({} 秒)",
                loc.host,
                timeout.as_secs()
            ))))
        })
}

async fn execute(
    entry: &hub::Entry,
    loc: &RemoteLocation,
    command: &str,
    stdin: &[u8],
) -> Result<ExecOutput, ExecError> {
    let base = entry.manager().ctx();
    let prompts = Arc::new(entry.state().fork());
    let prompter: Arc<dyn Prompter> = prompts.clone();
    let ctx = Arc::new(Ctx {
        opts: base.opts.clone(),
        prompter: Some(prompter),
        logger: base.logger.clone(),
        known_lock: Mutex::new(()),
    });

    ctx.log(&format!("コマンドの実行の接続: {}", loc.host));
    let (link, tgt) = connect::open_link(&ctx, loc, None).await.map_err(|e| {
        ctx.log(&format!(
            "コマンドの実行の接続に失敗: {}: {}",
            loc.host,
            e.kind_name()
        ));
        ExecError::Connect(connect_failure(&prompts, e))
    })?;
    let link = Disconnect(Arc::new(link));

    let who = connect::label(&tgt);
    let result = exchange(&link.0, &who, command, stdin).await;
    match &result {
        Ok(out) => ctx.log(&format!("コマンドが終了: {who}: 終了コード {}", out.code)),
        Err(e) => ctx.log(&e.to_string()),
    }
    result
}

/// 1 本のチャネルで、コマンドを実行する。
async fn exchange(
    link: &Link,
    who: &str,
    command: &str,
    stdin: &[u8],
) -> Result<ExecOutput, ExecError> {
    let fail = |what: &str| ExecError::Run(BackendError(format!("{who}: {what}")));
    let lost = || {
        ExecError::Connect(ForwardError {
            failure: Failure::Backend(BackendError(format!(
                "{who}: コマンドの実行中に接続が切れました"
            ))),
            retryable: true,
        })
    };

    let channel = link
        .handle
        .channel_open_session()
        .await
        .map_err(|_| fail("コマンドを実行するチャネルを開けません"))?;
    let (mut reader, writer) = channel.split();
    writer.exec(true, command).await.map_err(|_| lost())?;

    // 相手が標準入力を読まずに終わると、送信は失敗するか、終わらない。受信と同時に進める
    let send = async {
        if writer.data_bytes(stdin.to_vec()).await.is_ok() {
            let _ = writer.eof().await;
        }
    };
    let receive = async {
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let mut code = None;
        loop {
            match reader.wait().await {
                Some(ChannelMsg::Data { data }) => {
                    let room = EXEC_OUTPUT_LIMIT - stdout.len() - stderr.len();
                    stdout.extend_from_slice(&data[..data.len().min(room)]);
                }
                Some(ChannelMsg::ExtendedData { data, .. }) => {
                    let room = EXEC_OUTPUT_LIMIT - stdout.len() - stderr.len();
                    stderr.extend_from_slice(&data[..data.len().min(room)]);
                }
                // 終了コードは、EOF の前にも後にも届く。チャネルが閉じるまで読む
                Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
                Some(ChannelMsg::ExitSignal { signal_name, .. }) => {
                    return Err(fail(&format!(
                        "コマンドがシグナルで終了しました: {signal_name:?}"
                    )));
                }
                Some(ChannelMsg::Failure) => {
                    return Err(fail("サーバーがコマンドの実行を拒否しました"));
                }
                closed @ (Some(ChannelMsg::Close) | None) => {
                    return match code {
                        Some(code) => Ok(ExecOutput {
                            code,
                            stdout,
                            stderr,
                        }),
                        None if closed.is_none() => Err(lost()),
                        None => Err(fail("コマンドの終了コードが返りませんでした")),
                    };
                }
                Some(_) => {}
            }
        }
    };
    tokio::pin!(send, receive);
    let mut sent = false;
    loop {
        tokio::select! {
            _ = &mut send, if !sent => sent = true,
            r = &mut receive => return r,
        }
    }
}
