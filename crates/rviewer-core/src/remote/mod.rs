//! (コピー元: rmemo の crates/memo-core/src/remote/mod.rs、コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07。rviewer 用に削ったり直したりしてある)
//!
//! SSH / SFTP によるリモートの閲覧 (issue #1 の S10)。
//!
//! rmemo の `remote` から、読み取りに要るものだけを写した。書き込み、`atomic_write`、Document、
//! 保護操作、worker は持たない。
//!
//! - [`forward`] は、リモート ポート転送。閲覧の接続とは別に、SFTP を開かない接続を張る。
//! - [`exec`] は、コマンドの実行 (rviewer で足した)。これも別の接続を使う。
//! - [`RemoteManager`] が接続のプールを持つ。キーは `(host 小文字, user, port or 22)` (config で解決する前の字面)。
//!   rviewer では、リソースごとに 1 つ作る ([`hub`])。
//! - 非同期の関数で、tokio の current_thread のランタイムの上で使う。同期の View からは [`hub::Hub`] 越しに呼ぶ
//!   (専用スレッド 1 本にランタイムを置く)。
//! - 秘密 (パスワードとパスフレーズ) とホスト鍵の確認は [`Prompter`] で受け取る。rviewer では
//!   [`hub`] の実装が、メモリ上の状態から答え、答えられなければ `Interaction` として呼び出し元へ返す。
//! - 秘密は [`Secret`] (`zeroize::Zeroizing<String>`) で受け取り、使ったら消える。ログには出さない。
//!   (russh は、渡したパスワードを内部で複製する。そちらは消せない。)
//! - known_hosts は、読むのが `~/.ssh/known_hosts` と rviewer 専用 (`config_dir()/known_hosts`)、
//!   書くのは専用だけ。
//! - ログは [`Logger`]。パスワード、パスフレーズ、ファイルの内容は出さない。

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::StatusCode;
use tokio::sync::Notify;
use zeroize::Zeroizing;

use crate::osdep::{self, Env, Os};
use crate::proc::BackendError;
use crate::sshconfig::{self, SshConfigError};

mod auth;
mod connect;
pub mod exec;
#[cfg(test)]
mod exec_tests;
pub mod forward;
#[cfg(test)]
mod forward_tests;
pub mod fs;
#[cfg(test)]
mod fs_tests;
mod hostkey;
pub mod hub;
#[cfg(test)]
mod hub_tests;
#[cfg(any(test, feature = "testkit"))]
pub mod testkit;
#[cfg(test)]
mod tests;

pub use hostkey::fingerprint_sha256;
pub use hub::{accept_host_key, close_all, drop_resource, set_password};

/// 接続 (TCP、バナー、SFTP を開く) の時間の制限。
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// 認証 (1 回の応答待ち) の時間の制限。
pub const AUTH_TIMEOUT: Duration = Duration::from_secs(20);
/// SFTP の 1 回の応答待ち。
pub const OP_TIMEOUT: Duration = Duration::from_secs(30);
pub const KEEPALIVE: Duration = Duration::from_secs(30);
/// パスワードとパスフレーズを尋ねる回数の上限。
pub const MAX_SECRET_TRIES: usize = 3;
/// 読むファイルの大きさの上限。
pub const MAX_READ_BYTES: u64 = 20 * 1024 * 1024;

// ---- エラー ----

/// リモートの操作の失敗。`Display` が日本語のメッセージ (利用者に見せてよい。秘密は含めない)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteError {
    /// 認証の入力を取り消した。
    AuthCancelled,
    AuthFailed(String),
    /// ホスト鍵を承認しなかった (引数は照合の名前)。
    HostKeyRefused(String),
    HostKeyMismatch {
        host: String,
        got: String,
        known: String,
        known_hosts: String,
    },
    /// 引数はホスト名。ライブラリ版は ProxyCommand を扱えない (`backends::ssh_view` は ssh コマンド版に回す)。
    ProxyCommandUnsupported(String),
    /// 接続できない、切れた、時間切れ。
    ConnectError(String),
    /// 引数は、何をしていたか。
    OperationTimeout(String),
    NotFound(String),
    PermissionDenied(String),
    TooLarge {
        size: u64,
        limit: u64,
    },
    /// ユーザー名を決められない (引数はホスト)。
    UserUnknown(String),
    /// ~/.ssh/config の読み込みと解決のエラー。
    Config(SshConfigError),
    /// 上のどれでもない失敗 (そのままの文言)。
    Other(String),
}

impl fmt::Display for RemoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RemoteError::AuthCancelled => f.write_str("認証を取り消しました"),
            RemoteError::AuthFailed(s) | RemoteError::ConnectError(s) | RemoteError::Other(s) => {
                f.write_str(s)
            }
            RemoteError::HostKeyRefused(h) => {
                write!(f, "ホスト鍵を承認しなかったため接続しません: {h}")
            }
            RemoteError::HostKeyMismatch {
                host,
                got,
                known,
                known_hosts,
            } => {
                write!(
                    f,
                    "ホスト鍵が known_hosts と一致しません。接続しません (なりすましの恐れ): {host}\n  サーバーの鍵: {got}\n  known_hosts の鍵: {known}"
                )?;
                if !known_hosts.is_empty() {
                    write!(f, "\n  ({known_hosts})")?;
                }
                Ok(())
            }
            RemoteError::ProxyCommandUnsupported(h) => write!(
                f,
                "ライブラリ版の SSH は ProxyCommand に対応していません: {h}"
            ),
            RemoteError::OperationTimeout(what) => write!(
                f,
                "サーバーの応答がありません ({} 秒): {what}",
                OP_TIMEOUT.as_secs()
            ),
            RemoteError::NotFound(p) => write!(f, "見つかりません: {p}"),
            RemoteError::PermissionDenied(p) => write!(f, "権限がありません: {p}"),
            RemoteError::TooLarge { size, limit } => write!(
                f,
                "ファイルが大きすぎるため開けません ({:.1} MB。上限は {} MB)",
                *size as f64 / 1024.0 / 1024.0,
                limit / 1024 / 1024
            ),
            // 元の版に無い文言 (ユーザー名を得られる環境変数が無いときだけ起きる)。
            RemoteError::UserUnknown(h) => write!(
                f,
                "ユーザー名を決められません。場所に user@ を書くか、~/.ssh/config に User を書いてください: {h}"
            ),
            RemoteError::Config(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RemoteError {}

impl From<SshConfigError> for RemoteError {
    fn from(e: SshConfigError) -> Self {
        match e {
            SshConfigError::ProxyCommandUnsupported(h) => RemoteError::ProxyCommandUnsupported(h),
            e => RemoteError::Config(e),
        }
    }
}

impl RemoteError {
    /// ログ用の種類の名前 (元の `type(e).__name__`)。メッセージは含めない。
    pub fn kind_name(&self) -> &'static str {
        match self {
            RemoteError::AuthCancelled => "AuthCancelled",
            RemoteError::AuthFailed(_) => "AuthFailed",
            RemoteError::HostKeyRefused(_) => "HostKeyRefused",
            RemoteError::HostKeyMismatch { .. } => "HostKeyMismatch",
            RemoteError::ProxyCommandUnsupported(_) => "ProxyCommandUnsupported",
            RemoteError::ConnectError(_) => "ConnectError",
            RemoteError::OperationTimeout(_) => "OperationTimeout",
            RemoteError::NotFound(_) => "NotFound",
            RemoteError::PermissionDenied(_) => "PermissionDenied",
            RemoteError::TooLarge { .. } => "TooLarge",
            RemoteError::UserUnknown(_) => "UserUnknown",
            RemoteError::Config(_) => "RemoteError",
            RemoteError::Other(_) => "RemoteError",
        }
    }
}

/// [`RemoteManager::call`] に渡す操作の失敗。`?` で両方を返せる。
#[derive(Debug)]
pub enum CallError {
    /// そのまま返す失敗 (再接続しない)。
    Remote(RemoteError),
    /// SFTP のエラー。切断なら再接続し、時間切れなら接続を閉じ、それ以外は `RemoteError` にする。
    Sftp(SftpError),
}

impl From<RemoteError> for CallError {
    fn from(e: RemoteError) -> Self {
        CallError::Remote(e)
    }
}

impl From<SftpError> for CallError {
    fn from(e: SftpError) -> Self {
        CallError::Sftp(e)
    }
}

// ---- 場所 ----

/// リモートの場所。`path` は、サーバー上の絶対パス (呼び出し側が決める)。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RemoteLocation {
    pub user: Option<String>,
    /// IPv6 は括弧なしで持つ。
    pub host: String,
    pub port: Option<u16>,
    pub path: String,
}

fn valid_name(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && !s.chars().any(|c| c.is_whitespace() || c.is_control())
}

impl RemoteLocation {
    /// 検証して作る。ホストとユーザーは空でなく、空白や制御文字を含まず、`-` で始まらない
    /// (ssh コマンドへ渡るときにオプションと取り違えない)。ポートは 0 でない。
    pub fn new(
        user: Option<String>,
        host: impl Into<String>,
        port: Option<u16>,
        path: &str,
    ) -> Result<Self, BackendError> {
        let host = host.into();
        if user.as_deref().is_some_and(|u| !valid_name(u)) {
            return Err(BackendError(format!(
                "ユーザー名が不正です: {}",
                user.unwrap_or_default()
            )));
        }
        if !valid_name(&host) {
            return Err(BackendError(format!("ホスト名が不正です: {host}")));
        }
        if port == Some(0) {
            return Err(BackendError(
                "ポートは 1 から 65535 の整数で指定してください: 0".to_owned(),
            ));
        }
        Ok(RemoteLocation {
            user,
            host,
            port,
            path: path.to_owned(),
        })
    }

    /// xmemo の remote-ssh の表記 `/ssh:[user@]host[#port]:/path` にする。
    /// xmemo が受け付けないホストかユーザー名、絶対でないパス、`..` の要素 (xmemo はサーバーに尋ねずに
    /// 畳むので、別のファイルを指しうる) か NUL を含むパスは `None`。
    pub fn to_xmemo(&self) -> Option<String> {
        // xmemo の `is_name_char` と同じ規則 (rmemo の crates/memo-core/src/location.rs)
        let name = |s: &str| {
            !s.is_empty()
                && !s
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_ascii_control() || "@:#/[]".contains(c))
        };
        if self.user.as_deref().is_some_and(|u| !name(u)) {
            return None;
        }
        // IPv6 は、リソースの指定で初めから囲まれていることがある
        let bracketed = self
            .host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'));
        let host = bracketed.unwrap_or(&self.host);
        let host = if bracketed.is_some() || host.contains(':') {
            let ipv6 = host.contains(':')
                && host
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.');
            if !ipv6 {
                return None;
            }
            format!("[{host}]")
        } else if name(host) {
            host.to_owned()
        } else {
            return None;
        };
        if !self.path.starts_with('/')
            || self.path.contains('\0')
            || self.path.split('/').any(|p| p == "..")
        {
            return None;
        }
        let user = self
            .user
            .as_ref()
            .map(|u| format!("{u}@"))
            .unwrap_or_default();
        let port = self.port.map(|p| format!("#{p}")).unwrap_or_default();
        Some(format!("/ssh:{user}{host}{port}:{}", self.path))
    }
}

// ---- 入力 (Prompter) とログ ----

/// 尋ねる秘密の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKind {
    Passphrase,
    Password,
}

impl SecretKind {
    /// 元の版の `kind` の文字列。
    pub fn as_str(self) -> &'static str {
        match self {
            SecretKind::Passphrase => "passphrase",
            SecretKind::Password => "password",
        }
    }
}

/// 秘密の値。使い終わって drop されると、メモリを消す。
pub type Secret = Zeroizing<String>;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 利用者への問い合わせ。ワーカーの上で呼ばれ、UI への受け渡し (S8、S10) は実装側が行う。
/// 非同期なので、返事を待つ間もワーカーのランタイムは動く。
pub trait Prompter: Send + Sync {
    /// 秘密を尋ねる。`None` は取り消し。`attempt` は、この認証での何回目の問い合わせか (0 が最初)。
    /// 1 以上なら、前に渡した秘密が通らなかったということ。
    fn ask_secret<'a>(
        &'a self,
        kind: SecretKind,
        prompt: &'a str,
        attempt: usize,
    ) -> BoxFuture<'a, Option<Secret>>;
    /// 未知のホスト鍵を承認するか。`name` は照合の名前、`fingerprint` は `SHA256:...`。
    fn confirm_host_key<'a>(
        &'a self,
        name: &'a str,
        key_type: &'a str,
        fingerprint: &'a str,
    ) -> BoxFuture<'a, bool>;
}

/// ログの出し先 (rmemo の `errlog`)。
pub type Logger = Arc<dyn Fn(&str) + Send + Sync>;

// ---- 設定 ----

#[derive(Debug, Clone)]
pub struct RemoteOptions {
    pub os: Os,
    /// ホーム (`~/.ssh` の場所) と環境変数 (`SSH_AUTH_SOCK`、ユーザー名) を持つ。
    pub env: Env,
    /// ssh-agent を使うか。テストは false にするか、`SSH_AUTH_SOCK` を持たない Env にする。
    pub use_agent: bool,
    /// ssh-agent のソケットの上書き (Unix)。無ければ `SSH_AUTH_SOCK`。Windows は OpenSSH の名前付きパイプ。
    pub agent_path: Option<PathBuf>,
    pub connect_timeout: Duration,
    /// 認証の 1 回の応答待ち。
    pub auth_timeout: Duration,
    pub op_timeout: Duration,
    pub keepalive: Duration,
}

impl RemoteOptions {
    pub fn new(os: Os, env: Env) -> Self {
        RemoteOptions {
            os,
            env,
            use_agent: true,
            agent_path: None,
            connect_timeout: CONNECT_TIMEOUT,
            auth_timeout: AUTH_TIMEOUT,
            op_timeout: OP_TIMEOUT,
            keepalive: KEEPALIVE,
        }
    }
    /// この OS と実際のプロセスの環境。
    pub fn from_process() -> Self {
        RemoteOptions::new(Os::current(), Env::from_process())
    }
}

/// 接続の部品が共有するもの。
pub(crate) struct Ctx {
    pub opts: RemoteOptions,
    pub prompter: Option<Arc<dyn Prompter>>,
    pub logger: Option<Logger>,
    /// known_hosts への追記を直列にする。
    pub known_lock: Mutex<()>,
}

impl Ctx {
    pub fn log(&self, text: &str) {
        if let Some(l) = &self.logger {
            // ログの失敗 (panic) で操作を止めない。
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| l(text)));
        }
    }
    pub fn ssh_dir(&self) -> PathBuf {
        osdep::ssh_dir(self.opts.os, &self.opts.env)
    }
    /// 書く known_hosts (rviewer 専用)。`~/.ssh/known_hosts` には書かない。
    pub fn known_hosts_path(&self) -> PathBuf {
        osdep::config_dir(self.opts.os, &self.opts.env).join("known_hosts")
    }
    /// 読む known_hosts (`~/.ssh/known_hosts` と専用)。
    pub fn known_hosts_read_paths(&self) -> Vec<PathBuf> {
        vec![self.ssh_dir().join("known_hosts"), self.known_hosts_path()]
    }
}

// ---- セッションとプール ----

/// 使える接続 (SFTP のセッション)。操作の関数に渡す。
#[derive(Clone)]
pub struct Conn {
    pub sftp: Arc<SftpSession>,
}

pub(crate) struct Live {
    pub handle: connect::Handle,
    /// ProxyJump の途中の接続 (閉じるまで保つ)。
    pub hops: Vec<connect::Handle>,
    pub conn: Conn,
}

impl Live {
    fn alive(&self) -> bool {
        !self.handle.is_closed() && self.hops.iter().all(|h| !h.is_closed())
    }
    async fn close(self) {
        let Live {
            handle, hops, conn, ..
        } = self;
        let _ = conn.sftp.close().await;
        drop(conn);
        connect::disconnect(&handle).await;
        for h in hops.iter().rev() {
            connect::disconnect(h).await;
        }
    }
}

type PoolKey = (String, Option<String>, u16);

struct Slot {
    live: tokio::sync::Mutex<Option<Live>>,
    /// 閉じられた (`disconnect` / `close_all` / `abort_connecting`)。閉じたスロットは使い捨て。
    closed: AtomicBool,
    /// 接続が確立している (`abort_connecting` は、確立済みの接続に触らない)。
    established: AtomicBool,
    cancel: Notify,
    connects: AtomicU32,
}

impl Slot {
    fn new() -> Arc<Slot> {
        Arc::new(Slot {
            live: tokio::sync::Mutex::new(None),
            closed: AtomicBool::new(false),
            established: AtomicBool::new(false),
            cancel: Notify::new(),
            connects: AtomicU32::new(0),
        })
    }
    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
    /// 閉じられるまで待つ。
    async fn cancelled(&self) {
        loop {
            if self.is_closed() {
                return;
            }
            self.cancel.notified().await;
        }
    }
    /// 待たずに閉じる。実行中の操作は、`cancelled` で気づいて自分で片付ける。
    fn close_now(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.established.store(false, Ordering::SeqCst);
        self.cancel.notify_one();
        if let Ok(mut g) = self.live.try_lock() {
            drop(g.take());
        }
    }
}

fn closed_error(loc: &RemoteLocation) -> RemoteError {
    RemoteError::ConnectError(format!("接続を閉じました: {}", loc.host))
}

/// 接続のプール。`&self` で使え、`Arc` で共有してよい。
pub struct RemoteManager {
    ctx: Arc<Ctx>,
    pool: Mutex<HashMap<PoolKey, Arc<Slot>>>,
}

impl RemoteManager {
    /// `prompter` が None なら、秘密は尋ねられず (鍵で入れなければ失敗)、未知のホスト鍵は拒否する。
    pub fn new(
        opts: RemoteOptions,
        prompter: Option<Arc<dyn Prompter>>,
        logger: Option<Logger>,
    ) -> Self {
        RemoteManager {
            ctx: Arc::new(Ctx {
                opts,
                prompter,
                logger,
                known_lock: Mutex::new(()),
            }),
            pool: Mutex::new(HashMap::new()),
        }
    }

    /// プールのキー。config で解決する前の字面で作る。
    fn key(loc: &RemoteLocation) -> PoolKey {
        (
            loc.host.to_lowercase(),
            loc.user.clone(),
            loc.port.unwrap_or(sshconfig::DEFAULT_PORT),
        )
    }

    fn pool(&self) -> std::sync::MutexGuard<'_, HashMap<PoolKey, Arc<Slot>>> {
        self.pool.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn slot(&self, loc: &RemoteLocation) -> Arc<Slot> {
        let mut pool = self.pool();
        let s = pool.entry(Self::key(loc)).or_insert_with(Slot::new);
        if s.is_closed() {
            *s = Slot::new();
        }
        s.clone()
    }

    /// 接続の部品が共有するもの ([`forward`] が、閲覧と同じ設定で別の接続を張るのに使う)。
    pub(crate) fn ctx(&self) -> &Ctx {
        &self.ctx
    }

    /// プールにある接続先の数。
    pub fn pool_len(&self) -> usize {
        self.pool().len()
    }

    /// その接続先で、これまでに張った接続の数 (再接続を含む)。
    pub fn connects(&self, loc: &RemoteLocation) -> u32 {
        self.pool()
            .get(&Self::key(loc))
            .map_or(0, |s| s.connects.load(Ordering::SeqCst))
    }

    /// 接続だけを先に行う (UI の「接続しています...」用)。
    pub async fn connect(&self, loc: &RemoteLocation) -> Result<(), RemoteError> {
        let slot = self.slot(loc);
        let mut live = slot.live.lock().await;
        if slot.is_closed() {
            return Err(closed_error(loc));
        }
        self.ensure(&slot, &mut live, loc).await.map(|_| ())
    }

    /// その接続を閉じる (実行中の操作は `ConnectError` で終わる)。
    pub fn disconnect(&self, loc: &RemoteLocation) {
        let slot = self.pool().remove(&Self::key(loc));
        if let Some(s) = slot {
            s.close_now();
        }
    }

    /// 接続を張っている最中 (まだ使える状態でない) なら閉じて true。確立済みの接続には触らない。
    /// 取り消し (C-g) で使う。確立済みの接続は、他のタブや実行中の保存と共有しているので閉じない。
    pub fn abort_connecting(&self, loc: &RemoteLocation) -> bool {
        let key = Self::key(loc);
        let slot = {
            let mut pool = self.pool();
            match pool.get(&key) {
                Some(s) if !s.established.load(Ordering::SeqCst) => pool.remove(&key),
                _ => None,
            }
        };
        match slot {
            Some(s) => {
                s.close_now();
                true
            }
            None => false,
        }
    }

    /// すべての接続を閉じる (終了時)。
    pub async fn close_all(&self) {
        let slots: Vec<Arc<Slot>> = self.pool().drain().map(|(_, s)| s).collect();
        for s in slots {
            s.closed.store(true, Ordering::SeqCst);
            s.established.store(false, Ordering::SeqCst);
            s.cancel.notify_one();
            // 実行中の操作があれば、その操作が自分で片付ける。
            if let Ok(mut g) = s.live.try_lock()
                && let Some(l) = g.take()
            {
                l.close().await;
            }
        }
    }

    /// 使える接続を返す。無ければ (または切れていれば) 張る。
    async fn ensure(
        &self,
        slot: &Slot,
        live: &mut Option<Live>,
        loc: &RemoteLocation,
    ) -> Result<Conn, RemoteError> {
        if let Some(l) = live.as_ref()
            && l.alive()
        {
            return Ok(l.conn.clone());
        }
        if let Some(old) = live.take() {
            old.close().await;
        }
        slot.established.store(false, Ordering::SeqCst);
        let reconnect = slot.connects.load(Ordering::SeqCst) > 0;
        let who = match &loc.user {
            Some(u) => format!("{u}@{}", loc.host),
            None => loc.host.clone(),
        };
        let port = loc.port.map(|p| format!(":{p}")).unwrap_or_default();
        self.ctx.log(&format!(
            "{}: {who}{port}",
            if reconnect { "再接続" } else { "接続" }
        ));
        let opened = tokio::select! {
            r = connect::open_connection(&self.ctx, loc) => r,
            _ = slot.cancelled() => Err(closed_error(loc)),
        };
        let (opened, label) = match opened {
            Ok(v) => v,
            Err(e) => {
                self.ctx
                    .log(&format!("接続に失敗: {}: {}", loc.host, e.kind_name()));
                return Err(e);
            }
        };
        if slot.is_closed() {
            // 接続している間に閉じられた (取り消し): 残さない。
            opened.close().await;
            self.ctx
                .log(&format!("接続を閉じました (取り消し): {}", loc.host));
            return Err(closed_error(loc));
        }
        slot.connects.fetch_add(1, Ordering::SeqCst);
        slot.established.store(true, Ordering::SeqCst);
        self.ctx.log(&format!("接続しました: {label}"));
        let conn = opened.conn.clone();
        *live = Some(opened);
        Ok(conn)
    }

    /// SFTP の操作 `f(conn)` を、接続を使い回して行う。
    ///
    /// - 切れていたら (SFTP の I/O のエラー、接続の終了) 1 回だけ張り直して再実行する。`RemoteError` では再実行しない。
    /// - 応答の時間切れ (`op_timeout`) は、接続を閉じて `OperationTimeout(what)`。
    /// - `NoSuchFile` は `NotFound(loc.path)`、`PermissionDenied` は `PermissionDenied(loc.path)`
    ///   (`what == "home"` のときは path の代わりにホスト)。
    /// - 接続ごとに 1 度に 1 つの操作だけを行う (待たされる)。
    pub async fn call<T, F, Fut>(
        &self,
        loc: &RemoteLocation,
        what: &str,
        mut f: F,
    ) -> Result<T, RemoteError>
    where
        F: FnMut(Conn) -> Fut,
        Fut: Future<Output = Result<T, CallError>>,
    {
        let slot = self.slot(loc);
        let mut live = slot.live.lock().await;
        let mut retried = false;
        loop {
            if slot.is_closed() {
                return Err(closed_error(loc));
            }
            let conn = self.ensure(&slot, &mut live, loc).await?;
            let res = tokio::select! {
                r = f(conn) => r,
                _ = slot.cancelled() => {
                    if let Some(l) = live.take() {
                        l.close().await;
                    }
                    return Err(closed_error(loc));
                }
            };
            let e = match res {
                Ok(v) => return Ok(v),
                Err(CallError::Remote(e)) => return Err(e),
                Err(CallError::Sftp(e)) => e,
            };
            if matches!(e, SftpError::Timeout) {
                // 応答の順序が分からなくなるので閉じる。
                self.drop_live(&slot, &mut live).await;
                self.ctx.log(&format!("時間切れ: {} {what}", loc.host));
                return Err(RemoteError::OperationTimeout(what.to_owned()));
            }
            if slot.is_closed() {
                return Err(closed_error(loc));
            }
            let dead = is_dead(&e) || live.as_ref().is_none_or(|l| !l.alive());
            if dead {
                self.drop_live(&slot, &mut live).await;
                if retried {
                    self.ctx
                        .log(&format!("接続が切れた (張り直しても失敗): {}", loc.host));
                    return Err(RemoteError::ConnectError(format!(
                        "接続が切れました: {}",
                        loc.host
                    )));
                }
                retried = true;
                self.ctx
                    .log(&format!("接続が切れた: {} (張り直して再実行)", loc.host));
                continue;
            }
            let path = if what == "home" { &loc.host } else { &loc.path };
            return Err(map_sftp_error(&e, path));
        }
    }

    async fn drop_live(&self, slot: &Slot, live: &mut Option<Live>) {
        slot.established.store(false, Ordering::SeqCst);
        if let Some(l) = live.take() {
            l.close().await;
        }
    }
}

/// 接続が使えなくなったことを示すエラーか (張り直して再実行する)。
///
/// `UnexpectedBehavior` は russh-sftp (版を固定している) が、セッションの終わり (チャネルが閉じた) のほかに、
/// 「realpath が名前を返さない」といったサーバーの返事の異常にも使う。後者で接続を捨てると、
/// 無駄な再接続と「接続が切れました」の誤った表示になるので、前者だけを数える。
/// (SSH の接続そのものが閉じている場合は、呼び出し側が `Live::alive` で見る。)
fn is_dead(e: &SftpError) -> bool {
    match e {
        SftpError::IO(_) | SftpError::UnexpectedPacket => true,
        SftpError::UnexpectedBehavior(m) => {
            ["session closed", "sender dropped", "SendError", "RecvError"]
                .iter()
                .any(|p| m.starts_with(p))
        }
        SftpError::Status(s) => matches!(
            s.status_code,
            StatusCode::NoConnection | StatusCode::ConnectionLost
        ),
        _ => false,
    }
}

/// SFTP のエラーを `RemoteError` にする (S7 も使う)。
pub fn map_sftp_error(e: &SftpError, path: &str) -> RemoteError {
    match e {
        SftpError::Status(s) if s.status_code == StatusCode::NoSuchFile => {
            RemoteError::NotFound(path.to_owned())
        }
        SftpError::Status(s) if s.status_code == StatusCode::PermissionDenied => {
            RemoteError::PermissionDenied(path.to_owned())
        }
        SftpError::Status(s) => RemoteError::Other(format!(
            "リモートの操作に失敗しました: {path}: {}",
            if s.error_message.is_empty() {
                s.status_code.to_string()
            } else {
                s.error_message.clone()
            }
        )),
        e => RemoteError::Other(format!("リモートの操作に失敗しました: {e}")),
    }
}

/// ライブラリ版では扱えない ProxyCommand が、接続先 (または ProxyJump の途中) にあるか。
/// `~/.ssh/config` を読めないときや、解けないときは false (ライブラリ版が理由を表示する)。
pub fn needs_proxy_command(
    os: Os,
    env: &Env,
    host: &str,
    user: Option<&str>,
    port: Option<u16>,
) -> bool {
    let Ok(cfg) = sshconfig::SshConfig::load(os, env) else {
        return false;
    };
    let unsupported = |r: Result<sshconfig::ResolvedTarget, SshConfigError>| {
        matches!(r, Err(SshConfigError::ProxyCommandUnsupported(_)))
    };
    match sshconfig::resolve(&cfg, host, user, port, env) {
        Err(SshConfigError::ProxyCommandUnsupported(_)) => true,
        Err(_) => false,
        Ok(t) => t.proxy_jump.iter().any(|spec| {
            sshconfig::parse_hop(spec).ok().is_some_and(|h| {
                unsupported(sshconfig::resolve(
                    &cfg,
                    &h.host,
                    h.user.as_deref(),
                    h.port,
                    env,
                ))
            })
        }),
    }
}

#[cfg(test)]
mod to_xmemo_tests {
    use super::RemoteLocation;

    fn loc(user: Option<&str>, host: &str, port: Option<u16>, path: &str) -> Option<String> {
        RemoteLocation::new(user.map(str::to_owned), host, port, path)
            .unwrap()
            .to_xmemo()
    }

    #[test]
    fn to_xmemo_formats() {
        let ok = |v: Option<String>, want: &str| assert_eq!(v.as_deref(), Some(want));
        ok(loc(None, "test", None, "/a.txt"), "/ssh:test:/a.txt");
        ok(
            loc(Some("user"), "test", Some(2222), "/a.txt"),
            "/ssh:user@test#2222:/a.txt",
        );
        ok(loc(None, "::1", None, "/a"), "/ssh:[::1]:/a");
        ok(loc(None, "[::1]", Some(22), "/a"), "/ssh:[::1]#22:/a");
        ok(
            loc(None, "test", None, "/d e/メモ #1:2.txt"),
            "/ssh:test:/d e/メモ #1:2.txt",
        );
        // 名前の一部の `..` はよい
        ok(loc(None, "test", None, "/a..b/..."), "/ssh:test:/a..b/...");
        ok(loc(None, "test", None, "/"), "/ssh:test:/");
    }

    #[test]
    fn to_xmemo_rejects() {
        assert_eq!(loc(Some("a@b"), "test", None, "/a"), None);
        assert_eq!(loc(Some("a:b"), "test", None, "/a"), None);
        for host in ["a#b", "a/b", "a@b", "[test]", "[::1", "fe80::1%eth0"] {
            assert_eq!(loc(None, host, None, "/a"), None, "{host}");
        }
        for path in ["/a/../b", "/..", "a", "~/a", "", "/a\0b"] {
            assert_eq!(loc(None, "test", None, path), None, "{path:?}");
        }
    }
}
