//! MCP の待ち受け: 専用のスレッド `rviewer-mcp` (tokio の current_thread) で、すべてのリソースを受け持つ。
//!
//! - スレッドは、最初に [`McpService::start`] を呼ぶまで作らない。
//! - 始めるときと張り直すときに `rv.json` を読む。取り寄せと起動は `spawn_blocking` に出す。
//! - 知らせ ([`McpMessage`]) は、すべてこのスレッドから [`McpSink`] を呼んで送る。ロックは持たない。
//!   [`McpService::stop`] が戻った後は、止めたリソースの知らせは送らない。
//! - 状態は、変わったときだけ知らせる。張り直しを繰り返す間、同じ状態は送らない。

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc as std_mpsc};
use std::thread::ThreadId;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, mpsc, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::Instant;

use super::rv_config::{self, RvConfig, RvError};
use super::server::{Endpoint, MAX_CONNECTIONS, MAX_OPENS, Opener, serve_io};
use super::setup;
use crate::config::{McpPlace, Resource};
use crate::model::OpenContext;
use crate::opener::{OpenOptions, OpenedWith};
use crate::proc::{Failure, Interaction};
use crate::remote::forward::open_forward;

/// [`McpService::stop`] が、ポートが空くのを待つ時間の上限。
const STOP_WAIT: Duration = Duration::from_secs(3);

/// リソースの待ち受けの状態。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpState {
    /// 接続中 (開始か、切れた後の張り直しの途中)。
    Connecting,
    /// 準備中: `rv` を置いて、`rv --init` を実行している。
    Preparing,
    /// 準備待ち: `rv.json` が無い。`reason` に探した場所を入れる。張り直しを続ける。
    Waiting { reason: String },
    /// 待ち受け中。
    Listening { port: u16 },
    /// 切断。張り直しを続ける。`port` は、`rv.json` が読めていれば入る。
    Disconnected { reason: String, port: Option<u16> },
    /// 操作待ち: パスワードか、未知のホスト鍵の確認が要る。答えたら、もう一度始める。
    NeedsAction(Interaction),
    /// エラー: 続けても直らない。もう一度始める (再接続) まで止まる。
    Error { reason: String },
}

/// 知らせの中身。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpEvent {
    /// 状態が変わった。
    State(McpState),
    /// 準備が終わった (失敗なら理由)。始めるときに準備を頼むと、多くて 1 回送る。
    /// 操作待ちや接続の失敗の間は送らない。
    Setup(Result<(), String>),
    /// 頼まれたファイルを開いた。
    Opened { name: String, how: OpenedWith },
    /// 決まりにより開かなかった。理由 (どのファイルかを含む)。
    Refused(String),
    /// 開こうとして失敗した。理由 (どのファイルかを含む)。
    Failed(String),
    /// 開くのに、利用者の操作が要る。待ち受けは続いている。
    Interaction(Interaction),
}

/// 知らせ 1 件。`seq` は [`McpService::start`] に渡した値。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpMessage {
    pub res_id: String,
    pub seq: u64,
    pub event: McpEvent,
}

/// 知らせの受け手。待ち受けのスレッドから呼ぶので、待たずに戻ること。
pub type McpSink = Arc<dyn Fn(McpMessage) + Send + Sync>;

/// 時間の設定 (テストで短くする)。
#[derive(Debug, Clone, Copy)]
pub struct McpTiming {
    /// 張り直しの最初の間隔。失敗するたびに倍にする。
    pub retry_min: Duration,
    /// 張り直しの間隔の上限。
    pub retry_max: Duration,
    /// これだけ待ち受けが続いたら、次の間隔を最初に戻す。
    pub stable: Duration,
    /// `open_file` が、結果を待たずに返事をするまでの時間。
    pub call_timeout: Duration,
    /// 要求のヘッダーを読む時間の上限。
    pub header_timeout: Duration,
    /// 準備 (`rv --install`) の時間の上限。
    pub setup_timeout: Duration,
}

impl Default for McpTiming {
    fn default() -> Self {
        McpTiming {
            retry_min: Duration::from_secs(1),
            retry_max: Duration::from_secs(60),
            stable: Duration::from_secs(60),
            call_timeout: Duration::from_secs(50),
            header_timeout: Duration::from_secs(10),
            setup_timeout: Duration::from_secs(60),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// リソース 1 回分の開始の、知らせを送る口。
#[derive(Clone)]
pub(super) struct Emitter {
    res_id: String,
    seq: u64,
    sink: McpSink,
    cancelled: Arc<AtomicBool>,
}

impl Emitter {
    /// 待ち受けのスレッドから呼ぶ (止めた後に送らないことを、それで保つ)。
    pub(super) fn send(&self, event: McpEvent) {
        if self.cancelled.load(Ordering::SeqCst) {
            return;
        }
        let message = McpMessage {
            res_id: self.res_id.clone(),
            seq: self.seq,
            event,
        };
        let _ = catch_unwind(AssertUnwindSafe(|| (self.sink)(message)));
    }
}

enum Cmd {
    Start(Box<Task>),
    Stop {
        /// None はすべて。
        res_id: Option<String>,
        done: std_mpsc::Sender<()>,
    },
}

/// リソース 1 つの待ち受けに要るもの。
struct Task {
    ctx: OpenContext,
    res: Resource,
    /// 始めるときに準備をする。
    setup: bool,
    options: Arc<Mutex<OpenOptions>>,
    timing: McpTiming,
    emit: Emitter,
}

#[derive(Clone)]
struct Thread {
    tx: mpsc::UnboundedSender<Cmd>,
    id: ThreadId,
}

#[derive(Default)]
struct Inner {
    thread: Option<Thread>,
    /// 始めたリソースの、知らせを止める印。
    running: HashMap<String, Arc<AtomicBool>>,
}

/// MCP のリソースの待ち受けを受け持つもの。どのスレッドから呼んでもよい。
pub struct McpService {
    ctx: OpenContext,
    timing: McpTiming,
    options: Arc<Mutex<OpenOptions>>,
    inner: Mutex<Inner>,
}

impl McpService {
    pub fn new(ctx: OpenContext) -> Self {
        McpService {
            ctx,
            timing: McpTiming::default(),
            options: Arc::default(),
            inner: Mutex::default(),
        }
    }

    /// 時間の設定を変える (テスト用)。始める前に指定する。
    pub fn with_timing(mut self, timing: McpTiming) -> Self {
        self.timing = timing;
        self
    }

    /// 開くときの設定を変える。動いている待ち受けは、次の要求から使う。
    pub fn set_options(&self, options: OpenOptions) {
        *lock(&self.options) = options;
    }

    /// MCP のリソース `res` の待ち受けを始める。同じ id が動いていれば、止めてから始め直す。待たない。
    /// `setup` なら、`rv.json` を読む前に準備 (`rv` の配置と `rv --init`) をする。
    pub fn start(&self, res: Resource, seq: u64, setup: bool, sink: McpSink) {
        let cancelled = Arc::new(AtomicBool::new(false));
        let emit = Emitter {
            res_id: res.id.clone(),
            seq,
            sink,
            cancelled: cancelled.clone(),
        };
        let task = Box::new(Task {
            ctx: self.ctx.clone(),
            res,
            setup,
            options: self.options.clone(),
            timing: self.timing,
            emit: emit.clone(),
        });
        let sent = {
            let mut inner = lock(&self.inner);
            if inner.thread.is_none() {
                inner.thread = spawn_thread();
            }
            if let Some(old) = inner.running.insert(emit.res_id.clone(), cancelled) {
                old.store(true, Ordering::SeqCst);
            }
            inner
                .thread
                .as_ref()
                .is_some_and(|t| t.tx.send(Cmd::Start(task)).is_ok())
        };
        if !sent {
            emit.send(McpEvent::State(McpState::Error {
                reason: "MCP の処理のスレッドを起動できません".to_owned(),
            }));
        }
    }

    /// 待ち受けと接続と転送を閉じ、終わるまで待つ (最大 3 秒)。始めていない id は何もしない。
    /// 始まっている開く処理は、途中でやめない (結果は知らせない)。
    pub fn stop(&self, res_id: &str) {
        let thread = {
            let mut inner = lock(&self.inner);
            let Some(cancelled) = inner.running.remove(res_id) else {
                return;
            };
            cancelled.store(true, Ordering::SeqCst);
            inner.thread.clone()
        };
        wait_stop(thread, Some(res_id.to_owned()));
    }

    /// すべての待ち受けを止める (最大 3 秒)。
    pub fn stop_all(&self) {
        let thread = {
            let mut inner = lock(&self.inner);
            for (_, cancelled) in inner.running.drain() {
                cancelled.store(true, Ordering::SeqCst);
            }
            inner.thread.clone()
        };
        wait_stop(thread, None);
    }

    /// 待ち受けのスレッドを作ったか (テスト用)。
    #[cfg(test)]
    pub(super) fn has_thread(&self) -> bool {
        lock(&self.inner).thread.is_some()
    }
}

fn wait_stop(thread: Option<Thread>, res_id: Option<String>) {
    let Some(thread) = thread else {
        return;
    };
    let (done, finished) = std_mpsc::channel();
    // 知らせの受け手の中から呼ばれたときは、待たない (自分を待ち続けてしまう)。
    if thread.tx.send(Cmd::Stop { res_id, done }).is_ok()
        && std::thread::current().id() != thread.id
    {
        // スレッドの側の上限より、少し長く待つ。
        let _ = finished.recv_timeout(STOP_WAIT + Duration::from_millis(500));
    }
}

fn spawn_thread() -> Option<Thread> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let (tx, rx) = mpsc::unbounded_channel();
    let handle = std::thread::Builder::new()
        .name("rviewer-mcp".to_owned())
        .spawn(move || {
            runtime.block_on(supervise(rx));
            // 開く処理の残りは待たない。
            runtime.shutdown_background();
        })
        .ok()?;
    Some(Thread {
        tx,
        id: handle.thread().id(),
    })
}

struct Running {
    stop: watch::Sender<bool>,
    handle: JoinHandle<()>,
}

/// 命令を順に処理する。`McpService` が捨てられたら、すべて止めて終わる。
async fn supervise(mut rx: mpsc::UnboundedReceiver<Cmd>) {
    let mut running: HashMap<String, Running> = HashMap::new();
    while let Some(cmd) = rx.recv().await {
        match cmd {
            Cmd::Start(task) => {
                let id = task.res.id.clone();
                // 前のものがポートを手放してから始める。
                let previous = running.remove(&id).map(|r| {
                    let _ = r.stop.send(true);
                    r.handle
                });
                let (stop, stopped) = watch::channel(false);
                let handle = tokio::spawn(guard(task, stopped, previous));
                running.insert(id, Running { stop, handle });
            }
            Cmd::Stop { res_id, done } => {
                let stopping: Vec<Running> = match res_id {
                    Some(id) => running.remove(&id).into_iter().collect(),
                    None => running.drain().map(|(_, r)| r).collect(),
                };
                for r in &stopping {
                    let _ = r.stop.send(true);
                }
                tokio::spawn(async move {
                    let _ = tokio::time::timeout(STOP_WAIT, async {
                        for r in stopping {
                            let _ = r.handle.await;
                        }
                    })
                    .await;
                    let _ = done.send(());
                });
            }
        }
    }
    for r in running.values() {
        let _ = r.stop.send(true);
    }
    let _ = tokio::time::timeout(STOP_WAIT, async {
        for (_, r) in running {
            let _ = r.handle.await;
        }
    })
    .await;
}

/// 待ち受けが panic しても、状態を知らせる (ほかのリソースは動き続ける)。
async fn guard(task: Box<Task>, stop: watch::Receiver<bool>, previous: Option<JoinHandle<()>>) {
    if let Some(previous) = previous {
        let _ = previous.await;
    }
    let emit = task.emit.clone();
    if tokio::spawn(run(task, stop)).await.is_err() {
        emit.send(McpEvent::State(McpState::Error {
            reason: "内部エラーで待ち受けを止めました".to_owned(),
        }));
    }
}

async fn stopped(stop: &mut watch::Receiver<bool>) {
    // 送り手が捨てられたときも、止める。
    let _ = stop.wait_for(|s| *s).await;
}

/// 1 回の接続の終わり方。
enum End {
    Stopped,
    /// 時間をおいて張り直す。
    Retry(McpState),
    /// 始め直されるまで止まる。
    Halt(McpState),
}

/// 状態を、変わったときだけ知らせる。
struct Reporter {
    emit: Emitter,
    last: Option<McpState>,
    /// 待ち受けを始めた時刻。
    listening_since: Option<Instant>,
}

impl Reporter {
    fn state(&mut self, state: McpState) {
        if matches!(state, McpState::Listening { .. }) {
            self.listening_since = Some(Instant::now());
        }
        if self.last.as_ref() != Some(&state) {
            self.last = Some(state.clone());
            self.emit.send(McpEvent::State(state));
        }
    }
}

/// 待ち受けと張り直しの繰り返し。
async fn run(task: Box<Task>, mut stop: watch::Receiver<bool>) {
    let permits = Arc::new(Semaphore::new(MAX_OPENS));
    let opener = Arc::new(Opener {
        ctx: task.ctx.clone(),
        res: task.res.clone(),
        options: task.options.clone(),
        emit: task.emit.clone(),
        permits,
        call_timeout: task.timing.call_timeout,
    });
    let mut report = Reporter {
        emit: task.emit.clone(),
        last: None,
        listening_since: None,
    };
    let timing = task.timing;
    let mut delay = timing.retry_min;
    // 準備がまだ要る。
    let mut setup = task.setup;
    while !*stop.borrow() {
        if matches!(report.last, None | Some(McpState::Listening { .. })) {
            report.state(if setup {
                McpState::Preparing
            } else {
                McpState::Connecting
            });
        }
        match session(&task, &opener, &mut setup, &mut report, &mut stop).await {
            End::Stopped => return,
            End::Halt(state) => return report.state(state),
            End::Retry(state) => {
                if report
                    .listening_since
                    .take()
                    .is_some_and(|t| t.elapsed() >= timing.stable)
                {
                    delay = timing.retry_min;
                }
                report.state(state);
                tokio::select! {
                    _ = stopped(&mut stop) => return,
                    _ = tokio::time::sleep(delay) => {}
                }
                delay = (delay * 2).min(timing.retry_max);
            }
        }
    }
}

/// (`setup` なら準備をしてから) `rv.json` を読み、待ち受けを始めて、止められるか切れるまで続ける。
async fn session(
    task: &Task,
    opener: &Arc<Opener>,
    setup: &mut bool,
    report: &mut Reporter,
    stop: &mut watch::Receiver<bool>,
) -> End {
    if *setup {
        let outcome = tokio::select! {
            _ = stopped(stop) => return End::Stopped,
            r = setup::run(&task.ctx, &task.res, task.timing.setup_timeout) => r,
        };
        match outcome {
            setup::Outcome::Finished(result) => {
                *setup = false;
                task.emit.send(McpEvent::Setup(result));
                if report.last == Some(McpState::Preparing) {
                    report.state(McpState::Connecting);
                }
            }
            setup::Outcome::Retry(reason) => {
                return End::Retry(McpState::Disconnected { reason, port: None });
            }
            setup::Outcome::Interaction(i) => return End::Halt(McpState::NeedsAction(i)),
            setup::Outcome::Fatal(reason) => return End::Halt(McpState::Error { reason }),
        }
    }
    let (ctx, res) = (task.ctx.clone(), task.res.clone());
    let read = tokio::task::spawn_blocking(move || rv_config::load(&ctx, &res));
    let config = tokio::select! {
        _ = stopped(stop) => return End::Stopped,
        r = read => r,
    };
    let RvConfig { port, token } = match config {
        Ok(Ok(c)) => c,
        Ok(Err(e)) => return config_failure(e),
        Err(_) => {
            return End::Halt(McpState::Error {
                reason: "内部エラーで rv.json を読めません".to_owned(),
            });
        }
    };
    let endpoint = Endpoint::new(token, opener.clone(), task.timing.header_timeout);
    let disconnected = |reason: String| McpState::Disconnected {
        reason,
        port: Some(port),
    };
    let mut connections = JoinSet::new();

    if task.res.mcp_place != Some(McpPlace::Ssh) {
        let listener = match TcpListener::bind(("127.0.0.1", port)).await {
            Ok(l) => l,
            Err(e) => {
                return End::Retry(disconnected(format!(
                    "ポート {port} で待ち受けられません: {e}"
                )));
            }
        };
        report.state(McpState::Listening { port });
        loop {
            tokio::select! {
                _ = stopped(stop) => break,
                accepted = listener.accept() => match accepted {
                    Ok((io, _)) => serve(&mut connections, io, &endpoint),
                    // ファイルの数の上限などは、少し待つと直る。
                    Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                },
            }
        }
        drop(listener);
        connections.shutdown().await;
        return End::Stopped;
    }

    let (_hub, entry, loc) = match task.ctx.mcp_view(&task.res).connection() {
        Ok(c) => c,
        Err(e) => return End::Halt(McpState::Error { reason: e.0 }),
    };
    let opened = tokio::select! {
        _ = stopped(stop) => return End::Stopped,
        r = open_forward(&entry, &loc, port) => r,
    };
    let mut forward = match opened {
        Ok(f) => f,
        Err(e) => {
            return match e.failure {
                Failure::Interaction(i) => End::Halt(McpState::NeedsAction(i)),
                Failure::Backend(m) if e.retryable => End::Retry(disconnected(m.0)),
                Failure::Backend(m) => End::Halt(McpState::Error { reason: m.0 }),
            };
        }
    };
    report.state(McpState::Listening { port });
    let end = loop {
        tokio::select! {
            _ = stopped(stop) => break End::Stopped,
            io = forward.accept() => match io {
                Some(io) => serve(&mut connections, io, &endpoint),
                None => break End::Retry(disconnected("SSH の接続が切れました".to_owned())),
            },
        }
    };
    connections.shutdown().await;
    forward.close().await;
    end
}

/// 接続を受け持つタスクを作る。上限を超えたら、閉じる。
fn serve<IO>(connections: &mut JoinSet<()>, io: IO, endpoint: &Arc<Endpoint>)
where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    while connections.try_join_next().is_some() {}
    if connections.len() < MAX_CONNECTIONS {
        connections.spawn(serve_io(io, endpoint.clone()));
    }
}

fn config_failure(e: RvError) -> End {
    match e {
        RvError::Missing(place) => End::Retry(McpState::Waiting {
            reason: format!("rv の設定がありません: {place}"),
        }),
        RvError::Invalid(reason) => End::Retry(McpState::Disconnected { reason, port: None }),
        RvError::Interaction(i) => End::Halt(McpState::NeedsAction(i)),
        RvError::Read {
            message,
            retryable: true,
        } => End::Retry(McpState::Disconnected {
            reason: message,
            port: None,
        }),
        RvError::Read { message, .. } => End::Halt(McpState::Error { reason: message }),
    }
}
