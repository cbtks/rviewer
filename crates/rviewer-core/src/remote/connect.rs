//! (コピー元: rmemo の crates/memo-core/src/remote/connect.rs、コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07。rviewer 用に削ったり直したりしてある)
//!
//! 接続 (元の `_open_connection` / `_connect_target`): TCP (または踏み台のチャネル) → ホスト鍵の確認
//! → 認証 → SFTP。ProxyJump の各段を、config で解決し、ホスト鍵を確かめ、認証しながらつなぐ。
//! SFTP の手前まで ([`open_link`]) は、ポート転送 ([`super::forward`]) も使う。

use std::borrow::Cow;
use std::collections::HashSet;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use russh::client::{self, Config};
use russh::keys::PublicKeyOrCertificate;
use russh::{Channel, ChannelOpenFailure, Disconnect};
use russh_sftp::client::SftpSession;
use tokio::sync::{mpsc, watch};

use super::auth::{self, AuthFail};
use super::hostkey::{self, Check};
use super::{Conn, Ctx, Live, RemoteError, RemoteLocation};
use crate::sshconfig::{self, ResolvedTarget, SshConfig};

pub(crate) type Handle = client::Handle<ClientHandler>;

pub(crate) fn label(t: &ResolvedTarget) -> String {
    format!("{}@{}:{}", t.user, t.host, t.port)
}

pub(crate) async fn disconnect(h: &Handle) {
    let _ = h.disconnect(Disconnect::ByApplication, "", "en").await;
}

// ---- 時間の制限 (確認と入力を待つ間は数えない) ----

#[derive(Default)]
struct ClockState {
    paused_total: Duration,
    paused_since: Option<Instant>,
}

#[derive(Default)]
pub(crate) struct PauseClock(Mutex<ClockState>);

impl PauseClock {
    fn lock(&self) -> std::sync::MutexGuard<'_, ClockState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn pause(&self) {
        self.lock().paused_since.get_or_insert_with(Instant::now);
    }
    fn resume(&self) {
        let mut s = self.lock();
        if let Some(t) = s.paused_since.take() {
            s.paused_total += t.elapsed();
        }
    }
    /// 一時停止していた時間の合計 (いま止まっている分を含む)。
    fn paused(&self) -> Duration {
        let s = self.lock();
        s.paused_total + s.paused_since.map_or(Duration::ZERO, |t| t.elapsed())
    }
}

/// `fut` を `budget` で打ち切る。`clock` が止まっている間は、時間を数えない。時間切れは None。
async fn with_budget<T>(
    clock: &PauseClock,
    budget: Duration,
    fut: impl Future<Output = T>,
) -> Option<T> {
    let start = Instant::now();
    let base = clock.paused();
    tokio::pin!(fut);
    loop {
        let used = start
            .elapsed()
            .saturating_sub(clock.paused().saturating_sub(base));
        if used >= budget {
            return None;
        }
        tokio::select! {
            r = &mut fut => return Some(r),
            _ = tokio::time::sleep(budget - used) => {}
        }
    }
}

// ---- 転送のチャネルの送り先 ----

/// サーバーから来た転送のチャネルを渡す先。転送を頼む接続 (最終の接続先) の [`ClientHandler`] だけが持つ。
#[derive(Clone)]
pub(crate) struct ForwardSink {
    pub channels: mpsc::Sender<Channel<client::Msg>>,
    /// 送らない。持ち主の `ClientHandler` は接続の終わりで捨てられるので、受け側は終わりが分かる。
    pub _alive: Arc<watch::Sender<()>>,
}

// ---- ホスト鍵の確認 ----

pub(crate) struct ClientHandler {
    ctx: Arc<Ctx>,
    /// 照合の名前 (`host` か `[host]:port`)。
    name: String,
    host: String,
    port: u16,
    entries: Vec<russh::keys::PublicKey>,
    clock: Arc<PauseClock>,
    /// 拒否した理由 (接続の呼び出し元が受け取る)。
    verdict: Arc<Mutex<Option<RemoteError>>>,
    /// 無ければ、転送のチャネルは拒否する (閲覧の接続と踏み台)。
    forward: Option<ForwardSink>,
}

impl ClientHandler {
    fn refuse(&self, e: RemoteError) -> Result<bool, russh::Error> {
        *self.verdict.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
        Ok(false)
    }
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    // russh の既定は受け入れなので、必ず実装する。コールバックの中では接続の処理が止まるので、待たない。
    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<client::Msg>,
        _connected_address: &str,
        _connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let Some(sink) = &self.forward else {
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        };
        match sink.channels.try_reserve() {
            Ok(permit) => {
                reply.accept().await;
                permit.send(channel);
            }
            Err(_) => reply.reject(ChannelOpenFailure::ResourceShortage).await,
        }
        Ok(())
    }

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = server_public_key else {
            return self.refuse(RemoteError::ConnectError(format!(
                "{}: 証明書のホスト鍵には対応していません",
                self.name
            )));
        };
        let ctx = self.ctx.clone();
        match hostkey::check(&self.entries, key) {
            Check::Known => Ok(true),
            Check::Mismatch { known } => {
                ctx.log(&format!("ホスト鍵が一致しない: {}", self.name));
                self.refuse(RemoteError::HostKeyMismatch {
                    host: self.name.clone(),
                    got: hostkey::fingerprint_sha256(key),
                    known,
                    known_hosts: ctx
                        .known_hosts_read_paths()
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join(" / "),
                })
            }
            Check::Unknown => {
                // 未知のホスト: 指紋を見せて確認し、承認したら known_hosts に足す。
                let fp = hostkey::fingerprint_sha256(key);
                let kind = key.algorithm().to_string();
                let ok = match &ctx.prompter {
                    None => false,
                    Some(p) => {
                        self.clock.pause();
                        let ok = p.confirm_host_key(&self.name, &kind, &fp).await;
                        self.clock.resume();
                        ok
                    }
                };
                if !ok {
                    ctx.log(&format!("ホスト鍵を承認しなかった: {} {fp}", self.name));
                    return self.refuse(RemoteError::HostKeyRefused(self.name.clone()));
                }
                let r = {
                    let _g = ctx.known_lock.lock().unwrap_or_else(|e| e.into_inner());
                    hostkey::append_known_host(&ctx.known_hosts_path(), &self.name, key)
                };
                match r {
                    Ok(()) => {
                        ctx.log(&format!("known_hosts に追加: {} {kind}", self.name));
                        Ok(true)
                    }
                    Err(e) => self.refuse(RemoteError::ConnectError(format!(
                        "{}:{} に接続できません: {e}",
                        self.host, self.port
                    ))),
                }
            }
        }
    }
}

// ---- 接続 ----

fn timed_out(t: &ResolvedTarget) -> RemoteError {
    RemoteError::ConnectError(format!("{} に接続できません (時間切れ)", label(t)))
}

fn translate(t: &ResolvedTarget, e: russh::Error) -> RemoteError {
    match e {
        russh::Error::IO(e) => {
            RemoteError::ConnectError(format!("{} に接続できません: {e}", label(t)))
        }
        e => RemoteError::ConnectError(format!("{} との SSH の接続に失敗しました: {e}", label(t))),
    }
}

/// ハンドシェイクと認証までを行う (TCP またはチャネルの `stream` から)。
async fn handshake<R>(
    ctx: &Arc<Ctx>,
    tgt: &ResolvedTarget,
    stream: R,
    skip: &HashSet<String>,
    forward: Option<&ForwardSink>,
) -> Result<Handle, AuthFail>
where
    R: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let o = &ctx.opts;
    let name = hostkey::host_key_name(&tgt.host, tgt.port);
    // known_hosts 全体を読めないときは、確認を求めずに接続しない (読めない行は飛ばすだけ)
    let entries = match hostkey::lookup_all(&ctx.known_hosts_read_paths(), &tgt.host, tgt.port) {
        Ok(v) => v,
        Err(e) => {
            ctx.log(&format!("known_hosts を読めない: {e}"));
            return Err(RemoteError::ConnectError(format!(
                "{} に接続できません: known_hosts を読めません: {e}",
                label(tgt)
            ))
            .into());
        }
    };
    let mut cfg = Config {
        nodelay: true,
        keepalive_interval: Some(o.keepalive),
        ..Config::default()
    };
    if let Some(algs) = hostkey::restrict_algorithms(&entries, &cfg.preferred.key) {
        cfg.preferred.key = Cow::Owned(algs);
    }
    let clock = Arc::new(PauseClock::default());
    let verdict = Arc::new(Mutex::new(None));
    let handler = ClientHandler {
        ctx: ctx.clone(),
        name,
        host: tgt.host.clone(),
        port: tgt.port,
        entries,
        clock: clock.clone(),
        verdict: verdict.clone(),
        forward: forward.cloned(),
    };
    let r = with_budget(
        &clock,
        o.connect_timeout,
        client::connect_stream(Arc::new(cfg), stream, handler),
    )
    .await;
    let mut handle = match r {
        None => return Err(timed_out(tgt).into()),
        Some(Ok(h)) => h,
        Some(Err(e)) => {
            let v = verdict.lock().unwrap_or_else(|e| e.into_inner()).take();
            return Err(v.unwrap_or_else(|| translate(tgt, e)).into());
        }
    };
    if let Err(e) = auth::authenticate(ctx, &mut handle, tgt, skip).await {
        disconnect(&handle).await;
        return Err(e);
    }
    Ok(handle)
}

/// 1 段をつなぐ。エージェントの鍵で署名できず接続ごと壊れたときは、その鍵を除いて繋ぎ直す。
async fn connect_target(
    ctx: &Arc<Ctx>,
    tgt: &ResolvedTarget,
    via: Option<&Handle>,
    forward: Option<&ForwardSink>,
) -> Result<Handle, RemoteError> {
    let mut skip: HashSet<String> = HashSet::new();
    loop {
        let r = match via {
            None => {
                let tcp = match tokio::time::timeout(
                    ctx.opts.connect_timeout,
                    tokio::net::TcpStream::connect((tgt.host.as_str(), tgt.port)),
                )
                .await
                {
                    Err(_) => return Err(timed_out(tgt)),
                    Ok(Err(e)) => {
                        return Err(RemoteError::ConnectError(format!(
                            "{} に接続できません: {e}",
                            label(tgt)
                        )));
                    }
                    Ok(Ok(s)) => s,
                };
                let _ = tcp.set_nodelay(true);
                handshake(ctx, tgt, tcp, &skip, forward).await
            }
            Some(jump) => {
                let ch = tokio::time::timeout(
                    ctx.opts.connect_timeout,
                    jump.channel_open_direct_tcpip(
                        tgt.host.as_str(),
                        tgt.port as u32,
                        "127.0.0.1",
                        0,
                    ),
                )
                .await;
                let ch = match ch {
                    Ok(Ok(ch)) => ch,
                    Ok(Err(e)) => {
                        return Err(RemoteError::ConnectError(format!(
                            "踏み台から {} へ接続できません: {e}",
                            label(tgt)
                        )));
                    }
                    Err(_) => {
                        return Err(RemoteError::ConnectError(format!(
                            "踏み台から {} へ接続できません: 時間切れ",
                            label(tgt)
                        )));
                    }
                };
                handshake(ctx, tgt, ch.into_stream(), &skip, forward).await
            }
        };
        match r {
            Ok(h) => return Ok(h),
            Err(AuthFail::Remote(e)) => return Err(e),
            Err(AuthFail::AgentKeyFailed(fp)) => {
                skip.insert(fp);
                ctx.log(&format!(
                    "エージェントの鍵を使えないため、その鍵を除いて繋ぎ直す: {}",
                    tgt.host
                ));
            }
        }
    }
}

fn check_user(t: &ResolvedTarget) -> Result<(), RemoteError> {
    if t.user.is_empty() {
        Err(RemoteError::UserUnknown(t.alias.clone()))
    } else {
        Ok(())
    }
}

/// 踏み台を通して、最終の接続先まで張った接続 (認証まで)。
pub(crate) struct Link {
    pub handle: Handle,
    /// ProxyJump の途中の接続 (閉じるまで保つ)。
    pub hops: Vec<Handle>,
}

impl Link {
    /// 接続先から順に切る。
    pub async fn disconnect(&self) {
        disconnect(&self.handle).await;
        disconnect_all(&self.hops).await;
    }
}

async fn disconnect_all(hops: &[Handle]) {
    for h in hops.iter().rev() {
        disconnect(h).await;
    }
}

/// 接続を張る。戻り値は接続と、ログ用の `user@host:port`。
pub(crate) async fn open_connection(
    ctx: &Arc<Ctx>,
    loc: &RemoteLocation,
) -> Result<(Live, String), RemoteError> {
    let (link, tgt) = open_link(ctx, loc, None).await?;
    match open_sftp(ctx, &link.handle, &tgt).await {
        Ok(conn) => {
            let Link { handle, hops } = link;
            Ok((Live { handle, hops, conn }, label(&tgt)))
        }
        Err(e) => {
            link.disconnect().await;
            Err(e)
        }
    }
}

/// config を解いて、踏み台を通して最終の接続先まで張る。`forward` は、最終の接続先にだけ渡す。
/// config の誤り (ProxyCommand を含む) は、どこにも接続する前に返す。
pub(crate) async fn open_link(
    ctx: &Arc<Ctx>,
    loc: &RemoteLocation,
    forward: Option<&ForwardSink>,
) -> Result<(Link, ResolvedTarget), RemoteError> {
    let o = &ctx.opts;
    let cfg = SshConfig::load(o.os, &o.env)?;
    let tgt = sshconfig::resolve(&cfg, &loc.host, loc.user.as_deref(), loc.port, &o.env)?;
    check_user(&tgt)?;
    let mut chain = Vec::new();
    for spec in &tgt.proxy_jump {
        let hop = sshconfig::parse_hop(spec)?;
        let node = sshconfig::resolve(&cfg, &hop.host, hop.user.as_deref(), hop.port, &o.env)?;
        check_user(&node)?;
        chain.push(node);
    }
    let mut hops: Vec<Handle> = Vec::new();
    match build(ctx, &chain, &tgt, &mut hops, forward).await {
        Ok(handle) => Ok((Link { handle, hops }, tgt)),
        Err(e) => {
            disconnect_all(&hops).await;
            Err(e)
        }
    }
}

async fn build(
    ctx: &Arc<Ctx>,
    chain: &[ResolvedTarget],
    tgt: &ResolvedTarget,
    hops: &mut Vec<Handle>,
    forward: Option<&ForwardSink>,
) -> Result<Handle, RemoteError> {
    for node in chain {
        ctx.log(&format!(
            "踏み台に接続: {} (経由先 {})",
            label(node),
            label(tgt)
        ));
        let h = connect_target(ctx, node, hops.last(), None).await?;
        hops.push(h);
    }
    connect_target(ctx, tgt, hops.last(), forward).await
}

async fn open_sftp(ctx: &Ctx, handle: &Handle, tgt: &ResolvedTarget) -> Result<Conn, RemoteError> {
    let fail = || RemoteError::ConnectError(format!("{}: SFTP を開けません", label(tgt)));
    let to = ctx.opts.connect_timeout;
    let sftp = tokio::time::timeout(to, async {
        let ch = handle.channel_open_session().await.ok()?;
        ch.request_subsystem(true, "sftp").await.ok()?;
        SftpSession::new(ch.into_stream()).await.ok()
    })
    .await
    .map_err(|_| timed_out(tgt))?
    .ok_or_else(fail)?;
    sftp.set_timeout(ctx.opts.op_timeout.as_secs().max(1));
    Ok(Conn {
        sftp: Arc::new(sftp),
    })
}
