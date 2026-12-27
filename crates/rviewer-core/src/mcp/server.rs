//! MCP の HTTP のサーバー: 要求の確認と、`open_file` のツール。
//!
//! 1 本の接続 (手元の TCP か、SSH の転送のチャネル) を [`serve_io`] が受け持つ。最初にトークンを
//! 確かめ、通ったものだけを `rmcp` に渡す (`Host` と `Origin` と本文の大きさは `rmcp` が確かめる)。
//! 要求の内容もトークンも、記録しない。

use std::convert::Infallible;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, combinators::BoxBody};
use hyper::body::Incoming;
use hyper::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
};
use rmcp::{ServerHandler, schemars, tool, tool_handler, tool_router};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Semaphore, oneshot};

use super::open::{self, Outcome};
use super::rv_config::Token;
use super::service::{Emitter, McpEvent};
use crate::config::Resource;
use crate::model::OpenContext;
use crate::opener::OpenOptions;

/// 本文の大きさの上限。
const MAX_BODY: usize = 64 * 1024;
/// 待ち受け 1 つの、同時の接続の上限。超えた分は、受けてすぐ閉じる。
pub(super) const MAX_CONNECTIONS: usize = 16;
/// 待ち受け 1 つの、同時に開く処理の上限。超えた分は断る。
pub(super) const MAX_OPENS: usize = 4;

const STILL_OPENING: &str = "取り寄せを続けています。終わったら開きます";
const BUSY: &str =
    "開く処理が込み合っています (同時に 4 つまで)。少し待ってから、もう一度頼んでください";
const NEEDS_ACTION: &str = "rviewer の画面で接続の確認が必要です";

/// `open_file` の中身。リソース 1 つ分。
pub(super) struct Opener {
    pub ctx: OpenContext,
    pub res: Resource,
    pub options: Arc<Mutex<OpenOptions>>,
    pub emit: Emitter,
    pub permits: Arc<Semaphore>,
    /// この時間を過ぎたら、開くのを続けたまま返事をする。
    pub call_timeout: Duration,
}

impl Opener {
    /// Ok は成功の文、Err はツールのエラー (`isError`) の文。
    async fn open(
        self: Arc<Self>,
        path: String,
        extensions: Option<Vec<String>>,
    ) -> Result<String, String> {
        let Ok(permit) = self.permits.clone().try_acquire_owned() else {
            return Err(BUSY.to_owned());
        };
        let me = self.clone();
        let (tx, rx) = oneshot::channel();
        // 接続が切れても、時間を過ぎても、開く処理と結果の知らせは続ける。
        tokio::spawn(async move {
            let options = me
                .options
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let worker = me.clone();
            let shown = path.clone();
            let outcome = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                open::open(
                    &worker.ctx,
                    &worker.res,
                    &path,
                    extensions.as_deref(),
                    &options,
                )
            })
            .await
            .unwrap_or_else(|_| Outcome::Failure(format!("内部エラーで開けませんでした: {shown}")));
            let _ = tx.send(me.report(outcome, &shown));
        });
        match tokio::time::timeout(self.call_timeout, rx).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => Err("内部エラーで開けませんでした".to_owned()),
            Err(_) => Ok(STILL_OPENING.to_owned()),
        }
    }

    /// 結果を画面に知らせて、返事の文にする。
    fn report(&self, outcome: Outcome, path: &str) -> Result<String, String> {
        match outcome {
            Outcome::Opened { name, how } => {
                let message = format!("{name} を {} で開きました", how.label());
                self.emit.send(McpEvent::Opened { name, how });
                Ok(message)
            }
            Outcome::Refused(why) => {
                self.emit.send(McpEvent::Refused(why.clone()));
                Err(why)
            }
            Outcome::Failure(why) => {
                self.emit.send(McpEvent::Failed(why.clone()));
                Err(why)
            }
            Outcome::Interaction(i) => {
                self.emit.send(McpEvent::Interaction(i));
                Err(format!("{NEEDS_ACTION}: {path}"))
            }
        }
    }
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
struct OpenFileArgs {
    /// 開くファイルの絶対パス
    path: String,
    /// 関連付けられたアプリで開いてよい拡張子 (例: ".pdf")。省くと、文書、画像、音声、動画
    #[serde(default)]
    extensions: Option<Vec<String>>,
}

#[derive(Clone)]
struct Viewer {
    opener: Arc<Opener>,
}

#[tool_router]
impl Viewer {
    #[tool(
        description = "ファイルを利用者の画面 (rviewer) で開く。path は絶対パスで渡す。開くだけで、ファイルの中身は返らない"
    )]
    async fn open_file(
        &self,
        Parameters(args): Parameters<OpenFileArgs>,
    ) -> Result<String, String> {
        self.opener.clone().open(args.path, args.extensions).await
    }
}

#[tool_handler(name = "rviewer")]
impl ServerHandler for Viewer {}

/// 1 回の待ち受けで共有するもの。
pub(super) struct Endpoint {
    token: Token,
    mcp: StreamableHttpService<Viewer, NeverSessionManager>,
    header_timeout: Duration,
    /// 接続 1 本にかける時間の上限 (本文を送らない、返事を読まない相手を切る)。
    connection_timeout: Duration,
}

impl Endpoint {
    pub(super) fn new(
        token: Token,
        opener: Arc<Opener>,
        header_timeout: Duration,
    ) -> Arc<Endpoint> {
        let connection_timeout = header_timeout * 2 + opener.call_timeout;
        let config = StreamableHttpServerConfig::default() // Host はループバックの名前だけ
            .with_legacy_session_mode(false)
            .with_json_response(true)
            .with_max_request_body_bytes(MAX_BODY)
            .enforce_origin_validation(); // 許す Origin は無いので、付いていれば 403
        let mcp = StreamableHttpService::new(
            move || {
                Ok(Viewer {
                    opener: opener.clone(),
                })
            },
            Arc::new(NeverSessionManager::default()),
            config,
        );
        Arc::new(Endpoint {
            token,
            mcp,
            header_timeout,
            connection_timeout,
        })
    }

    fn authorized(&self, req: &Request<Incoming>) -> bool {
        req.headers()
            .get(AUTHORIZATION)
            .and_then(|v| v.as_bytes().strip_prefix(b"Bearer "))
            .is_some_and(|given| self.token.matches(given))
    }
}

type Reply = Response<BoxBody<Bytes, Infallible>>;

fn plain(status: StatusCode, text: &'static str) -> Reply {
    let mut res = Response::new(Full::new(Bytes::from_static(text.as_bytes())).boxed());
    *res.status_mut() = status;
    res
}

async fn route(mut req: Request<Incoming>, ep: Arc<Endpoint>) -> Result<Reply, Infallible> {
    if !ep.authorized(&req) {
        let mut res = plain(StatusCode::UNAUTHORIZED, "Unauthorized");
        res.headers_mut().insert(
            WWW_AUTHENTICATE,
            hyper::header::HeaderValue::from_static("Bearer"),
        );
        return Ok(res);
    }
    // トークンは、この先に渡さない。
    req.headers_mut().remove(AUTHORIZATION);
    if req.uri().path() != "/mcp" {
        return Ok(plain(StatusCode::NOT_FOUND, "Not Found"));
    }
    Ok(ep.mcp.handle(req).await)
}

/// 接続 1 本に応える。要求は 1 本の接続につき 1 つ (`Connection: close`)。
pub(super) async fn serve_io<IO>(io: IO, ep: Arc<Endpoint>)
where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let shared = ep.clone();
    let service = service_fn(move |req| route(req, shared.clone()));
    let connection = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(ep.header_timeout)
        .keep_alive(false)
        .serve_connection(TokioIo::new(io), service);
    // 失敗は相手の都合 (切断、不正な要求) なので、何もしない。
    let _ = tokio::time::timeout(ep.connection_timeout, connection).await;
}
