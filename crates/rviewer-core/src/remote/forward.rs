//! SSH のリモート ポート転送 (rviewer で足したもの。issue #41 の S3)。
//!
//! サーバーの `127.0.0.1:<port>` に来た接続を、SSH のチャネル ([`ForwardStream`]) として受け取る。
//! 手元ではポートを開かない。
//!
//! - 接続は、閲覧や取り寄せの接続とは別に張り、SFTP は開かない。`hub` の [`hub::Entry`] からは、
//!   設定と利用者の答え (パスワード、承認したホスト鍵) だけを使う。`Hub::exec` の鎖は握らない。
//! - 非同期の関数は、呼び出し側のランタイムの上で動く (`hub` のワーカーは使わない)。接続の保守の
//!   タスクもそのランタイムに載るので、[`Forward`] を使う間は、ランタイムを動かし続ける。
//! - ProxyJump は扱える。ProxyCommand は扱えない (接続せずにエラーにする)。

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::ChannelStream;
use russh::client::Msg;
use tokio::sync::{mpsc, watch};

use super::connect::{self, ForwardSink, Link};
use super::hub::{self, PromptState};
use super::{Ctx, Prompter, RemoteError, RemoteLocation};
use crate::proc::{BackendError, Failure};

/// 転送の接続の keepalive の間隔。3 回応答が無ければ、切断とみなす。
pub const FORWARD_KEEPALIVE: Duration = Duration::from_secs(15);
/// 受け取っていないチャネルを待たせる数。超えた分は拒否する。
pub const FORWARD_BACKLOG: usize = 16;
/// [`Forward::close`] にかける時間の上限。
const CLOSE_WAIT: Duration = Duration::from_secs(3);
/// 閉じるときに、転送の取り消しの返事を待つ時間。
const CANCEL_WAIT: Duration = Duration::from_secs(1);
/// 転送を頼む先。サーバーの外からは届かないようにする。
const ADDRESS: &str = "127.0.0.1";

/// 転送されてきた 1 本の接続 (`AsyncRead + AsyncWrite`)。捨てると閉じる。
pub type ForwardStream = ChannelStream<Msg>;

/// [`open_forward`] の失敗。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardError {
    /// 利用者の操作が要るもの (`Failure::Interaction`) か、日本語のメッセージ。
    pub failure: Failure,
    /// 時間をおいてやり直せば通る見込みがある (通信の失敗、時間切れ、転送の拒否)。
    /// false は、操作や設定の変更が要るもの (認証、ホスト鍵、config、ProxyCommand、パスワードなどの入力)。
    pub retryable: bool,
}

impl fmt::Display for ForwardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.failure.fmt(f)
    }
}

impl std::error::Error for ForwardError {}

/// 接続の失敗を分ける ([`super::exec`] も使う)。
pub(super) fn connect_failure(prompts: &PromptState, e: RemoteError) -> ForwardError {
    let retryable = matches!(
        e,
        RemoteError::ConnectError(_) | RemoteError::OperationTimeout(_) | RemoteError::Other(_)
    );
    let proxy_command = match &e {
        RemoteError::ProxyCommandUnsupported(h) => Some(format!(
            "MCP の待ち受けは ProxyCommand に対応していません (ProxyJump を使ってください): {h}"
        )),
        _ => None,
    };
    let failure = match proxy_command {
        Some(m) => Failure::Backend(BackendError(m)),
        None => prompts.failure(e),
    };
    ForwardError {
        retryable: retryable && !matches!(failure, Failure::Interaction(_)),
        failure,
    }
}

/// 張ってある転送。[`Forward::close`] で閉じる。捨てても接続は切る (完了は待たない)。
pub struct Forward {
    /// `close` で取り出すまで Some。
    link: Option<Link>,
    channels: mpsc::Receiver<russh::Channel<Msg>>,
    ended: watch::Receiver<()>,
    port: u16,
}

impl fmt::Debug for Forward {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Forward")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

/// `loc` に接続し、サーバーの `127.0.0.1:<port>` の転送を頼む。`port` が 0 なら、サーバーが選ぶ。
///
/// `loc` の `path` は使わない。パスワードと未知のホスト鍵は、`entry` のリソースに `hub::set_password` /
/// `hub::accept_host_key` で答えてから、呼び直す。途中でやめるときは、future を捨てればよい。
pub async fn open_forward(
    entry: &hub::Entry,
    loc: &RemoteLocation,
    port: u16,
) -> Result<Forward, ForwardError> {
    let base = entry.manager().ctx();
    let prompts = Arc::new(entry.state().fork());
    let prompter: Arc<dyn Prompter> = prompts.clone();
    let mut opts = base.opts.clone();
    opts.keepalive = FORWARD_KEEPALIVE;
    let ctx = Arc::new(Ctx {
        opts,
        prompter: Some(prompter),
        logger: base.logger.clone(),
        known_lock: Mutex::new(()),
    });

    let (tx, channels) = mpsc::channel(FORWARD_BACKLOG);
    let (alive, ended) = watch::channel(());
    let sink = ForwardSink {
        channels: tx,
        _alive: Arc::new(alive),
    };
    ctx.log(&format!("転送の接続: {}", loc.host));
    let opened = connect::open_link(&ctx, loc, Some(&sink)).await;
    // 送り先は、接続の `ClientHandler` だけが持つようにする (接続が終われば閉じる)
    drop(sink);
    let (link, tgt) = opened.map_err(|e| {
        ctx.log(&format!(
            "転送の接続に失敗: {}: {}",
            loc.host,
            e.kind_name()
        ));
        connect_failure(&prompts, e)
    })?;

    let who = connect::label(&tgt);
    let request = link.handle.tcpip_forward(ADDRESS, port.into());
    let message = match tokio::time::timeout(ctx.opts.connect_timeout, request).await {
        // ポートを指定したときの返事は 0
        Ok(Ok(got)) => match u16::try_from(got) {
            Ok(got) => {
                let port = if port == 0 { got } else { port };
                ctx.log(&format!("転送を開始: {who} のポート {port}"));
                return Ok(Forward {
                    link: Some(link),
                    channels,
                    ended,
                    port,
                });
            }
            Err(_) => format!("{who}: サーバーが返したポートが不正です: {got}"),
        },
        Ok(Err(russh::Error::RequestDenied)) => format!(
            "{who}: サーバーがポート {port} の転送を拒否しました (ポートが使用中か、サーバーで転送が許可されていません)"
        ),
        Ok(Err(e)) => format!("{who}: ポート {port} の転送を頼めません: {e}"),
        Err(_) => format!("{who}: ポート {port} の転送の返事がありません (時間切れ)"),
    };
    ctx.log(&message);
    link.disconnect().await;
    Err(ForwardError {
        failure: Failure::Backend(BackendError(message)),
        retryable: true,
    })
}

impl Forward {
    /// サーバーで待ち受けているポート。
    pub fn port(&self) -> u16 {
        self.port
    }

    /// 次の接続を受け取る。転送の接続 (踏み台を含む) が終わったら None。途中でやめても、接続は失われない。
    ///
    /// 受け取った接続は、別のタスクで読み書きする。読まずに持っていると、ほかの接続の処理も止まりうる。
    pub async fn accept(&mut self) -> Option<ForwardStream> {
        self.channels.recv().await.map(|c| c.into_stream())
    }

    /// 転送の接続 (踏み台を含む) が終わるまで待つ。
    pub async fn closed(&self) {
        let mut ended = self.ended.clone();
        // 値は送られない。送り手が捨てられると Err
        while ended.changed().await.is_ok() {}
    }

    /// 転送を取り消して、接続 (踏み台を含む) を閉じる。最大 3 秒待つ。
    /// 受け取り済みの [`ForwardStream`] も使えなくなる。
    pub async fn close(mut self) {
        let Some(link) = self.link.take() else {
            return;
        };
        // 受け取っていないチャネルを先に捨てる (読まれないチャネルで接続の処理が止まらないように)
        self.channels.close();
        while self.channels.try_recv().is_ok() {}
        let _ = tokio::time::timeout(CLOSE_WAIT, async {
            let cancel = link.handle.cancel_tcpip_forward(ADDRESS, self.port.into());
            let _ = tokio::time::timeout(CANCEL_WAIT, cancel).await;
            link.disconnect().await;
            self.closed().await;
        })
        .await;
    }
}

impl Drop for Forward {
    fn drop(&mut self) {
        // 受け取り済みのチャネルが残っていると、Handle を捨てるだけでは接続が終わらない
        if let Some(link) = self.link.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(async move { link.disconnect().await });
        }
    }
}
