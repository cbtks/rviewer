//! 同期の View からリモートを使うための入口 (rviewer で足したもの。rmemo の `worker` の代わり)。
//!
//! ## 構成
//!
//! - [`Worker`]: 専用スレッド 1 本。中で tokio の current_thread のランタイムを動かす。接続の保守 (keepalive、
//!   russh のセッションのタスク) はこのランタイムの上で動く。呼び出し側は [`Hub::run`] で future を渡し、
//!   終わるまで待つ (同期)。どのスレッドからも呼べ、複数のスレッドから同時に呼んでもよい
//!   (同じ接続への操作は [`RemoteManager::call`] が順番にする)。
//! - [`Hub`]: リソース ID ごとに [`Entry`] (RemoteManager と、メモリ上の [`PromptState`]) を持つ。
//! - [`PromptState`]: [`Prompter`] の実装。尋ねられたとき、その場で利用者には尋ねず、持っている答え
//!   (パスワード、承認済みのホスト鍵の指紋) で答える。答えが無ければ「何が要るか」を [`Interaction`]
//!   として覚え、接続は失敗させる。呼び出し元は、その失敗を `Interaction` に直して返す。
//!
//! ## 利用者に尋ねるときの流れ (S11)
//!
//! 1. `View::list_dir` などが `Err(Failure::Interaction(i))` を返す。
//! 2. UI が `i` に応じて尋ねる。
//!    - `NeedPassword { retry }`: パスワードを入力させ、[`set_password`] で渡す (`retry` なら「違います」と添える)。
//!    - `UnknownHostKey { fingerprint, .. }`: 指紋を見せて確認し、了承されたら [`accept_host_key`] で渡す。
//! 3. 同じ操作をやり直す。了承されたホスト鍵は、このとき専用の known_hosts (`config_dir()/known_hosts`) に書かれる。
//!
//! パスワードはメモリにだけ持つ。通らなければ捨てる。リソースの編集・削除と終了では [`drop_resource`] /
//! [`close_all`] で、接続とパスワードを捨てる。
//!
//! ## 制限
//!
//! - ProxyJump の途中のホストにも、同じパスワードを先に試す (その段がパスワード認証を許すとき)。
//! - 暗号化された鍵のパスフレーズは尋ねない。その鍵は使わず、次の方式へ進む。

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use tokio::sync::mpsc as tmpsc;
use zeroize::Zeroizing;

use super::{
    BoxFuture, Logger, Prompter, RemoteError, RemoteLocation, RemoteManager, RemoteOptions, Secret,
    SecretKind,
};
use crate::proc::{BackendError, Failure, Interaction};

/// `close_all` が接続を閉じるのを待つ時間。
const CLOSE_WAIT: Duration = Duration::from_secs(3);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- ワーカー

type Job = Pin<Box<dyn Future<Output = ()> + Send>>;

/// tokio のランタイムを持つ専用スレッド。`Worker` を drop するとスレッドは終わる。
struct Worker {
    tx: tmpsc::UnboundedSender<Job>,
}

impl Worker {
    fn start() -> Worker {
        let (tx, mut rx) = tmpsc::unbounded_channel::<Job>();
        let spawned = std::thread::Builder::new()
            .name("rviewer-ssh".to_owned())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                rt.block_on(async move {
                    while let Some(job) = rx.recv().await {
                        tokio::spawn(job);
                    }
                });
            });
        drop(spawned); // 起動できなければ、`run` が「止まりました」を返す
        Worker { tx }
    }

    fn submit(&self, job: Job) -> Result<(), BackendError> {
        self.tx.send(job).map_err(|_| stopped())
    }
}

fn stopped() -> BackendError {
    BackendError::new("SSH の処理のスレッドが止まっています")
}

// ---------------------------------------------------------------- 尋ねる代わりの状態

/// 利用者の答え。[`PromptState::fork`] で作ったものと共有する。
#[derive(Default)]
struct Answers {
    password: Option<Secret>,
    /// `password` を渡されるたびに増える。
    generation: u64,
    /// 渡したパスワードが通らなかった (新しく渡されるまで true)。
    rejected: bool,
    /// 承認された未知のホスト鍵の指紋。使ったら消える。
    accepted: HashSet<String>,
}

/// 接続の使い手ごとの状態。
#[derive(Default)]
struct Asked {
    /// 直前の操作で、答えられなかった問い合わせ。
    pending: Option<Interaction>,
    /// 最後に接続に渡したパスワードの `generation`。
    given: Option<u64>,
}

/// リソース 1 つ分の、利用者の答え。[`Prompter`] として接続に渡る。
#[derive(Default)]
pub struct PromptState {
    answers: Arc<Mutex<Answers>>,
    asked: Mutex<Asked>,
}

impl PromptState {
    pub fn set_password(&self, password: impl Into<String>) {
        {
            let mut g = lock(&self.answers);
            g.password = Some(Zeroizing::new(password.into()));
            g.generation += 1;
            g.rejected = false;
        }
        lock(&self.asked).pending = None;
    }

    pub fn accept_host_key(&self, fingerprint: &str) {
        lock(&self.answers).accepted.insert(fingerprint.to_owned());
        lock(&self.asked).pending = None;
    }

    /// パスワードを持っているか (テスト用)。
    pub fn has_password(&self) -> bool {
        lock(&self.answers).password.is_some()
    }

    /// 答え (パスワードと承認) は共有し、答えられなかった問い合わせは別に覚えるもの。
    /// `op` を握らずに、閲覧と同時に接続する処理 ([`super::forward`]、[`Hub::exec_aside`]) が使う。
    pub(super) fn fork(&self) -> PromptState {
        PromptState {
            answers: self.answers.clone(),
            asked: Mutex::default(),
        }
    }

    /// 操作の前に、前回の問い合わせを忘れる。
    fn begin(&self) {
        lock(&self.asked).pending = None;
    }

    /// 失敗 `e` を、利用者の操作が要るものか、そうでないものに分ける。
    pub(super) fn failure(&self, e: RemoteError) -> Failure {
        match lock(&self.asked).pending.take() {
            Some(i) => Failure::Interaction(i),
            None => Failure::Backend(BackendError(e.to_string())),
        }
    }
}

impl Prompter for PromptState {
    fn ask_secret<'a>(
        &'a self,
        kind: SecretKind,
        _prompt: &'a str,
        attempt: usize,
    ) -> BoxFuture<'a, Option<Secret>> {
        let mut asked = lock(&self.asked);
        let mut g = lock(&self.answers);
        let answer = match kind {
            // パスフレーズは尋ねない (その鍵を使わない)。
            SecretKind::Passphrase => None,
            // 1 回目か、通らなかった後で新しいパスワードが渡されていれば、それを試す
            // (同時に接続している使い手の失敗で、新しいパスワードを捨てないため)。
            SecretKind::Password
                if g.password.is_some() && (attempt == 0 || asked.given != Some(g.generation)) =>
            {
                asked.given = Some(g.generation);
                g.password.clone()
            }
            SecretKind::Password => {
                // 1 回目で持っていない、または、渡したものが通らなかった。
                if g.password.take().is_some() {
                    g.rejected = true;
                }
                asked.pending = Some(Interaction::NeedPassword { retry: g.rejected });
                None
            }
        };
        Box::pin(async move { answer })
    }

    fn confirm_host_key<'a>(
        &'a self,
        name: &'a str,
        key_type: &'a str,
        fingerprint: &'a str,
    ) -> BoxFuture<'a, bool> {
        let ok = lock(&self.answers).accepted.remove(fingerprint);
        if !ok {
            lock(&self.asked).pending = Some(Interaction::UnknownHostKey {
                host: name.to_owned(),
                key_type: key_type.to_owned(),
                fingerprint: fingerprint.to_owned(),
            });
        }
        Box::pin(async move { ok })
    }
}

// ---------------------------------------------------------------- リソースごとの入れ物

/// リソース 1 つ分の接続の入れ物。
pub struct Entry {
    mgr: Arc<RemoteManager>,
    state: Arc<PromptState>,
    /// 接続先の字面 (host、user、port)。変わったら作り直す。
    sig: String,
    /// サーバーのホーム (`~` の解決用)。接続ごとの値だが、接続先が同じなら変わらないので覚える。
    home: Mutex<Option<String>>,
    /// `exec` の「問い合わせを消す → 実行 → 問い合わせを読む」を 1 つずつにする鎖。
    /// 答えられなかった問い合わせは入れ物で 1 つなので、重なると別の操作の問い合わせを消したり取ったりする。
    /// ([`super::forward`] と [`Hub::exec_aside`] は、[`PromptState::fork`] を使うので、この鎖を握らない。)
    /// 同じ接続の操作は `RemoteManager::call` が元々順番にするので、待ちは増えない。
    op: Mutex<()>,
}

impl Entry {
    pub fn manager(&self) -> &Arc<RemoteManager> {
        &self.mgr
    }

    pub fn state(&self) -> &Arc<PromptState> {
        &self.state
    }

    /// サーバーのホーム。最初の 1 回だけ尋ねる。
    pub async fn home(&self, loc: &RemoteLocation) -> Result<String, RemoteError> {
        if let Some(h) = lock(&self.home).clone() {
            return Ok(h);
        }
        let h = super::fs::home(&self.mgr, loc).await?;
        *lock(&self.home) = Some(h.clone());
        Ok(h)
    }
}

/// ホストの字面から接続先を決める文字列。
pub fn signature(host: &str, user: Option<&str>, port: Option<u16>) -> String {
    format!("{host}\0{}\0{}", user.unwrap_or(""), port.unwrap_or(0))
}

#[derive(Default)]
struct Inner {
    entries: HashMap<String, Arc<Entry>>,
    /// パスワードなどは、接続の入れ物より先に渡されることがあるので、別に持つ。
    states: HashMap<String, Arc<PromptState>>,
}

/// リソースごとの接続と、答えの置き場。
pub struct Hub {
    worker: Worker,
    inner: Mutex<Inner>,
}

impl Hub {
    pub fn new() -> Arc<Hub> {
        Arc::new(Hub {
            worker: Worker::start(),
            inner: Mutex::new(Inner::default()),
        })
    }

    /// future をワーカーで動かし、終わるまで待つ。
    pub fn run<T, F>(&self, fut: F) -> Result<T, BackendError>
    where
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
    {
        let (tx, rx) = mpsc::channel();
        self.worker.submit(Box::pin(async move {
            let _ = tx.send(fut.await);
        }))?;
        // future が panic すると tx が捨てられる。
        rx.recv().map_err(|_| stopped())
    }

    /// future をワーカーで動かし、待たない。
    fn run_detached(&self, fut: impl Future<Output = ()> + Send + 'static) {
        let _ = self.worker.submit(Box::pin(fut));
    }

    fn state(&self, inner: &mut Inner, res_id: &str) -> Arc<PromptState> {
        inner.states.entry(res_id.to_owned()).or_default().clone()
    }

    /// リソースの入れ物。無い、または接続先 (`sig`) が変わっていれば作る (古い接続は捨てる)。
    pub fn entry(
        &self,
        res_id: &str,
        sig: &str,
        opts: &RemoteOptions,
        logger: Option<Logger>,
    ) -> Arc<Entry> {
        let mut inner = lock(&self.inner);
        if let Some(e) = inner.entries.get(res_id)
            && e.sig == sig
        {
            return e.clone();
        }
        if inner.entries.contains_key(res_id) {
            // 接続先が変わった: 前の接続先のパスワードと承認は引き継がない。
            inner.states.remove(res_id);
        }
        let state = self.state(&mut inner, res_id);
        let prompter: Arc<dyn Prompter> = state.clone();
        let e = Arc::new(Entry {
            mgr: Arc::new(RemoteManager::new(opts.clone(), Some(prompter), logger)),
            state,
            sig: sig.to_owned(),
            home: Mutex::new(None),
            op: Mutex::new(()),
        });
        if let Some(old) = inner.entries.insert(res_id.to_owned(), e.clone()) {
            self.close_detached(old);
        }
        e
    }

    fn close_detached(&self, e: Arc<Entry>) {
        self.run_detached(async move { e.mgr.close_all().await });
    }

    /// 操作 `f` を、`entry` の接続でワーカーに実行させ、終わるまで待つ。利用者の操作が要る失敗は
    /// `Failure::Interaction`、それ以外は `Failure::Backend` (日本語のメッセージ)。
    pub fn exec<T, F, Fut>(&self, entry: &Arc<Entry>, f: F) -> Result<T, Failure>
    where
        T: Send + 'static,
        F: FnOnce(Arc<Entry>) -> Fut,
        Fut: Future<Output = Result<T, RemoteError>> + Send + 'static,
    {
        // 他のスレッドの同じリソースの操作が終わるまで待つ (問い合わせの取り違えを防ぐ)。
        let _op = lock(&entry.op);
        entry.state.begin();
        match self.run(f(entry.clone()))? {
            Ok(v) => Ok(v),
            Err(e) => Err(entry.state.failure(e)),
        }
    }

    /// `f` を、`entry` の接続とは別の、その場限りの接続で実行する。`entry` からは設定と利用者の答え
    /// (パスワード、承認したホスト鍵) だけを使う。`exec` の鎖と接続の順番を待たないので、
    /// 長い取り寄せの間でも進む。失敗の分け方は `exec` と同じ。
    pub fn exec_aside<T, F, Fut>(&self, entry: &Arc<Entry>, f: F) -> Result<T, Failure>
    where
        T: Send + 'static,
        F: FnOnce(Arc<RemoteManager>) -> Fut,
        Fut: Future<Output = Result<T, RemoteError>> + Send + 'static,
    {
        let base = entry.mgr.ctx();
        let state = Arc::new(entry.state.fork());
        let prompter: Arc<dyn Prompter> = state.clone();
        let mgr = Arc::new(RemoteManager::new(
            base.opts.clone(),
            Some(prompter),
            base.logger.clone(),
        ));
        let done = f(mgr.clone());
        let result = self.run(async move {
            let result = done.await;
            mgr.close_all().await;
            result
        })?;
        result.map_err(|e| state.failure(e))
    }

    /// パスワードを覚える (次の操作で使う)。
    pub fn set_password(&self, res_id: &str, password: impl Into<String>) {
        let mut inner = lock(&self.inner);
        self.state(&mut inner, res_id).set_password(password);
    }

    /// ホスト鍵 (指紋 `SHA256:...`) を承認する。次の操作で、専用の known_hosts に書いて続ける。
    pub fn accept_host_key(&self, res_id: &str, fingerprint: &str) {
        let mut inner = lock(&self.inner);
        self.state(&mut inner, res_id).accept_host_key(fingerprint);
    }

    /// リソースの接続とパスワードを捨てる。待たない (UI のスレッドから呼んでよい)。
    pub fn drop_resource(&self, res_id: &str) {
        let (e, _s) = {
            let mut inner = lock(&self.inner);
            (inner.entries.remove(res_id), inner.states.remove(res_id))
        };
        if let Some(e) = e {
            self.close_detached(e);
        }
    }

    /// すべての接続とパスワードを捨てる。接続を閉じるのを、最大 3 秒待つ (終了時用)。
    pub fn close_all(&self) {
        let entries: Vec<Arc<Entry>> = {
            let mut inner = lock(&self.inner);
            inner.states.clear();
            inner.entries.drain().map(|(_, e)| e).collect()
        };
        if entries.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let sent = self.worker.submit(Box::pin(async move {
            for e in entries {
                e.mgr.close_all().await;
            }
            let _ = tx.send(());
        }));
        if sent.is_ok() {
            let _ = rx.recv_timeout(CLOSE_WAIT);
        }
    }

    /// そのリソースがパスワードを覚えているか (テスト用)。
    pub fn has_password(&self, res_id: &str) -> bool {
        lock(&self.inner)
            .states
            .get(res_id)
            .is_some_and(|s| s.has_password())
    }

    /// 接続の入れ物の数 (テスト用)。
    pub fn entry_count(&self) -> usize {
        lock(&self.inner).entries.len()
    }

    /// 持っているパスワードなどの状態の数 (テスト用)。
    pub fn state_count(&self) -> usize {
        lock(&self.inner).states.len()
    }
}

// ---------------------------------------------------------------- プロセスで 1 つ

static GLOBAL: OnceLock<Arc<Hub>> = OnceLock::new();

/// プロセスで共有する `Hub`。最初に使うときにスレッドを起こす。
pub fn global() -> &'static Arc<Hub> {
    GLOBAL.get_or_init(Hub::new)
}

/// [`Interaction::NeedPassword`] の答え。次に同じ操作をやり直すと、このパスワードを使う。
pub fn set_password(res_id: &str, password: impl Into<String>) {
    global().set_password(res_id, password);
}

/// [`Interaction::UnknownHostKey`] の答え (了承)。`fingerprint` は Interaction にあった `SHA256:...`。
pub fn accept_host_key(res_id: &str, fingerprint: &str) {
    global().accept_host_key(res_id, fingerprint);
}

/// リソースの接続と記憶したパスワードを捨てる。リソースの編集・削除のときに呼ぶ。待たない。
pub fn drop_resource(res_id: &str) {
    global().drop_resource(res_id);
}

/// すべての接続とパスワードを捨てる。終了のときに呼ぶ (最大 3 秒待つ)。
/// スレッドを起こしていなければ (SSH を一度も使っていなければ) 何もしない。
pub fn close_all() {
    if let Some(h) = GLOBAL.get() {
        h.close_all();
    }
}
