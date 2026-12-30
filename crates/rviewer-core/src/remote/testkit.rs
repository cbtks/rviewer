//! (コピー元: rmemo の crates/memo-core/src/remote/testkit.rs、コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07。rviewer 用に削ったり直したりしてある。
//! ポートの再利用で時々失敗するテストの修正を、rmemo のコミット 09d022bc58 から、
//! `drop_connections` が接続の閉じるまで待つ修正を、aa7a492e27 と 78b91687d3 から取り込んだ)
//!
//! 試験用の SSH / SFTP サーバー (russh + russh-sftp)。元の memo の `tests/sftp_server.py` に相当する。
//!
//! - 127.0.0.1 の空きポートで待ち受け、一時ディレクトリを根にした仮想の POSIX 名前空間を見せる。
//!   クライアントが送る `/home/user/a.txt` は `root/home/user/a.txt` に対応する。相対パスは home からの相対で、
//!   `..` は根を越えない。realpath / readlink が返すパスも POSIX 形式 (先頭は `/`) になる。
//! - サーバーは専用のスレッドと tokio のランタイムで動く。呼び出し側は同期のテストでもよい。`Drop` で止まる。
//! - [`Knobs`] を実行中に書き換えて、認証、posix-rename、rename の失敗、stat の書き換え、遅延、
//!   direct-tcpip (踏み台)、リモート ポート転送と exec (どちらも rviewer で足した)、切断を切り替える。
//! - パーミッションは Unix では本物のファイルの mode。Windows では仮想の表に持つ (どちらも同じ結果になる)。
//!   Windows では symlink / readlink は使えない (`OpUnsupported`)。
//! - [`SftpEnv`] は、サーバー、ホスト鍵、クライアントの鍵、一時の `home/.ssh` (config と known_hosts)、
//!   それを指す [`Env`] をまとめたもの。本物の `~/.ssh` と `SSH_AUTH_SOCK` には触れない。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use russh::keys::ssh_key::LineEnding;
use russh::keys::{Algorithm, EcdsaCurve, PrivateKey, PublicKey};
use russh::server::{Auth, ChannelOpenHandle, Msg, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId};
pub use russh_sftp::protocol::FileAttributes;
use russh_sftp::protocol::{
    Attrs, Data, File, Handle, Name, OpenFlags, Packet, SftpHandle, SftpString, Status, StatusCode,
    Version,
};
use sha1::{Digest, Sha1};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, oneshot};
use tokio::task::{JoinHandle, JoinSet};

use crate::osdep::Env;

/// stat の結果を書き換えるフック。引数は仮想の絶対パス (`/home/user/a.txt`) と、返す属性。
pub type StatHook = Arc<dyn Fn(&str, &mut FileAttributes) + Send + Sync>;
/// rename の失敗の判定。引数は仮想の絶対パスの (old, new)。true なら権限エラーにする。
pub type RenameFail = Arc<dyn Fn(&str, &str) -> bool + Send + Sync>;
/// データを書く直前に呼ぶフック。引数は仮想の絶対パス。
pub type WriteHook = Arc<dyn Fn(&str) + Send + Sync>;

/// exec の要求への応え方 (rviewer で足した)。
#[derive(Debug, Clone, Default)]
pub enum ExecMode {
    /// 断る。
    #[default]
    Refuse,
    /// 決めた結果を返す。
    Reply(ExecReply),
    /// 受け付けて、何も返さない。
    Silent,
    /// 標準入力を読み終えてから、`sh -c` で実行する。`HOME` と作業ディレクトリは仮想の home の
    /// ローカルのパス、ほかの環境変数は `PATH` だけ。
    #[cfg(unix)]
    Shell,
}

/// [`ExecMode::Reply`] の結果 (rviewer で足した)。
#[derive(Debug, Clone)]
pub struct ExecReply {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub end: ExecEnd,
    /// true なら、標準入力の終わりを待たずに返して閉じる。
    pub before_stdin: bool,
}

/// コマンドの終わり方 (rviewer で足した)。
#[derive(Debug, Clone, Copy)]
pub enum ExecEnd {
    Status(u32),
    Signal,
    /// 終了コードもシグナルも送らずに、チャネルを閉じる。
    NoStatus,
}

/// 受けた exec の要求 (rviewer で足した)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecRecord {
    pub command: String,
    /// 標準入力。終わり (EOF) まで受け取るまでは空。
    pub stdin: Vec<u8>,
}

/// 実行中に切り替えられる設定と、カウンタ。
#[derive(Clone)]
pub struct Knobs {
    /// 受け付けるユーザー名。
    pub user: String,
    /// パスワード認証のパスワード。None ならパスワード認証を許さない。
    pub password: Option<String>,
    /// 公開鍵認証で許す鍵。空なら公開鍵認証を許さない。
    pub authorized: Vec<PublicKey>,
    /// posix-rename@openssh.com を宣言するか。false なら宣言せず、要求も `OpUnsupported` で断る。
    pub posix_rename: bool,
    /// true なら posix-rename を (errno なしの一般の) `Failure` で失敗させる。
    pub posix_rename_failure: bool,
    /// true の rename / posix-rename を権限エラーにする。
    pub fail_rename: Option<RenameFail>,
    /// stat / lstat / fstat / readdir の結果を書き換える。
    pub stat_hook: Option<StatHook>,
    /// データを書く直前に呼ぶ。
    pub on_write: Option<WriteHook>,
    /// すべての操作 (open / read / write / stat / readdir など) の前に待つ時間 (止まった通信の模擬)。
    pub delay: Duration,
    /// 次の 1 回の操作だけの待ち (使うと None に戻る)。
    pub delay_once: Option<Duration>,
    /// direct-tcpip (ProxyJump) の転送を許すか。
    pub allow_forward: bool,
    /// リモート ポート転送 (tcpip-forward) を許すか (rviewer で足した)。
    pub allow_remote_forward: bool,
    /// 転送のために、いま待ち受けているポート (rviewer で足した)。
    pub remote_forwards: Vec<u16>,
    /// true なら sftp サブシステムの要求を断る (認証の後の失敗の模擬。rviewer で足した)。
    pub refuse_sftp: bool,
    /// exec の要求への応え方と、受けた要求 (rviewer で足した)。
    pub exec: ExecMode,
    pub execs: Vec<ExecRecord>,
    /// stat が返す uid / gid (本物のファイルの持ち主ではなく、これを返す)。
    pub uid: u32,
    pub gid: u32,
    /// 試みられたパスワード認証と公開鍵認証の回数、接続の数、posix-rename の呼び出しの数、転送した数。
    pub password_attempts: u32,
    pub key_attempts: u32,
    pub connections: u32,
    /// いま開いている接続の数 (rviewer で足した。接続の後始末の確認用)。
    pub open_connections: u32,
    pub posix_rename_calls: u32,
    pub forwards: u32,
}

impl Knobs {
    fn new(user: &str, password: &str) -> Self {
        Knobs {
            user: user.to_owned(),
            password: Some(password.to_owned()),
            authorized: Vec::new(),
            posix_rename: true,
            posix_rename_failure: false,
            fail_rename: None,
            stat_hook: None,
            on_write: None,
            delay: Duration::ZERO,
            delay_once: None,
            allow_forward: false,
            allow_remote_forward: false,
            remote_forwards: Vec::new(),
            refuse_sftp: false,
            exec: ExecMode::Refuse,
            execs: Vec::new(),
            uid: 1000,
            gid: 1000,
            password_attempts: 0,
            key_attempts: 0,
            connections: 0,
            open_connections: 0,
            posix_rename_calls: 0,
            forwards: 0,
        }
    }
}

/// [`Knobs`] への共有の口。ロックを持ったまま await や待ちをしない。
pub type KnobsHandle = Arc<Mutex<Knobs>>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Shared {
    root: PathBuf,
    home: String,
    knobs: KnobsHandle,
    /// Windows 用の仮想の mode の表 (キーはローカルのパス)。Unix では使わない。
    modes: Mutex<HashMap<PathBuf, u32>>,
    /// 接続を切る合図。各接続は、閉じてから、受け取ったものを捨てる。
    kill: broadcast::Sender<std::sync::mpsc::Sender<()>>,
    /// サーバーのランタイム (rviewer で足した)。
    runtime: OnceLock<tokio::runtime::Handle>,
    /// 認証が済んだ接続 (キーは接続の番号。rviewer で足した)。
    sessions: Mutex<HashMap<u64, russh::server::Handle>>,
}

/// 動いている試験用のサーバー。`Drop` で止める。
pub struct SftpServer {
    port: u16,
    root: PathBuf,
    shared: Arc<Shared>,
    host_key: PrivateKey,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl SftpServer {
    /// `root` を仮想の `/` として、127.0.0.1 の空きポートで待ち受ける。home は仮想の `home` (例 `/home/user`)。
    pub fn start(
        root: &Path,
        host_key: PrivateKey,
        user: &str,
        password: &str,
        home: &str,
    ) -> Self {
        let root = fs::canonicalize(root).expect("root");
        let (kill, _) = broadcast::channel(4);
        let shared = Arc::new(Shared {
            root: root.clone(),
            home: home.to_owned(),
            knobs: Arc::new(Mutex::new(Knobs::new(user, password))),
            modes: Mutex::new(HashMap::new()),
            kill,
            runtime: OnceLock::new(),
            sessions: Mutex::new(HashMap::new()),
        });
        let (port_tx, port_rx) = std::sync::mpsc::channel();
        let (stop_tx, stop_rx) = oneshot::channel();
        let (sh, hk) = (shared.clone(), host_key.clone());
        let thread = std::thread::Builder::new()
            .name("sftp-testkit".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("runtime");
                rt.block_on(serve(sh, hk, port_tx, stop_rx));
            })
            .expect("thread");
        let port = port_rx.recv().expect("port");
        SftpServer {
            port,
            root,
            shared,
            host_key,
            stop: Some(stop_tx),
            thread: Some(thread),
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// 仮想の `/` に当たるローカルのディレクトリ。
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn knobs(&self) -> KnobsHandle {
        self.shared.knobs.clone()
    }

    pub fn host_key(&self) -> &PrivateKey {
        &self.host_key
    }

    /// 仮想の絶対パスを、ローカルのパスにする (`..` は根を越えない)。
    pub fn local_path(&self, remote: &str) -> PathBuf {
        local_of(&self.shared, remote)
    }

    /// 接続中のクライアントをすべて切り、閉じるまで待つ (待ち受けは続ける)。戻った後の操作が、
    /// 前の接続で成功することはない。
    ///
    /// 切断のメッセージは送らず、ソケットを閉じる。russh のサーバーは、メッセージを送ると
    /// クライアントが閉じるのを待つ。1 スレッドのテストでは、ここで待つ間クライアントも止まるので、
    /// 互いに待ち続けてしまう。
    ///
    /// 待つのは SSH の接続だけ。既に受け取っていた SFTP の操作 (`delay_once` で待たせたものなど) は、
    /// 戻った後に動くことがある。
    pub fn drop_connections(&self) {
        let (done, closed) = std::sync::mpsc::channel();
        let _ = self.shared.kill.send(done);
        // すべての接続が done を捨てると Disconnected になる (接続が無ければすぐ)
        assert_eq!(
            closed.recv_timeout(Duration::from_secs(10)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected),
            "接続が閉じない"
        );
        // 転送の待ち受けは、接続を捨てた後に、サーバーのランタイムの上で閉じる
        let end = Instant::now() + Duration::from_secs(5);
        while !lock(&self.shared.knobs).remote_forwards.is_empty() {
            assert!(Instant::now() < end, "転送の待ち受けが閉じない");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// 接続中の各クライアントに、転送のチャネルを開こうとする (転送を頼んでいない接続にも)。
    /// 接続ごとに、受け入れられたかを返す。受け入れられたチャネルは、すぐ閉じる。
    /// クライアントが同じスレッドで動いていると、返事が来ない (別のスレッドから呼ぶ)。
    pub fn open_forwarded_channels(&self) -> Vec<bool> {
        let handles: Vec<_> = lock(&self.shared.sessions).values().cloned().collect();
        let runtime = self.shared.runtime.get().expect("runtime");
        handles
            .into_iter()
            .map(|h| {
                let (tx, rx) = std::sync::mpsc::channel();
                runtime.spawn(async move {
                    let r = h
                        .channel_open_forwarded_tcpip("127.0.0.1", 1, "127.0.0.1", 1)
                        .await;
                    let _ = tx.send(r.is_ok());
                });
                rx.recv_timeout(Duration::from_secs(5)).expect("返事が無い")
            })
            .collect()
    }
}

impl Drop for SftpServer {
    fn drop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

async fn serve(
    shared: Arc<Shared>,
    host_key: PrivateKey,
    port_tx: std::sync::mpsc::Sender<u16>,
    mut stop: oneshot::Receiver<()>,
) {
    let config = Arc::new(russh::server::Config {
        keys: vec![host_key],
        nodelay: true,
        auth_rejection_time: Duration::from_millis(0),
        auth_rejection_time_initial: Some(Duration::from_millis(0)),
        ..Default::default()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let _ = shared.runtime.set(tokio::runtime::Handle::current());
    let _ = port_tx.send(port);
    let mut next_id = 0u64;
    loop {
        tokio::select! {
            _ = &mut stop => break,
            acc = listener.accept() => {
                let Ok((stream, _)) = acc else { continue };
                let _ = stream.set_nodelay(true);
                {
                    let mut k = lock(&shared.knobs);
                    k.connections += 1;
                    k.open_connections += 1;
                }
                let guard = OpenGuard(shared.clone());
                next_id += 1;
                let handler = Ssh {
                    shared: shared.clone(),
                    id: next_id,
                    chans: HashMap::new(),
                    opened: HashSet::new(),
                    listeners: HashMap::new(),
                    execs: HashMap::new(),
                };
                let mut kill = shared.kill.subscribe();
                let config = config.clone();
                tokio::spawn(async move {
                    let mut session = Box::pin(async move {
                        // クライアントが鍵の確認で切った場合などは、ここで Err になるだけ
                        if let Ok((_, run)) = russh::server::start_stream(config, stream, handler).await {
                            let _ = run.await;
                        }
                    });
                    tokio::select! {
                        _ = &mut session => {}
                        done = kill.recv() => {
                            drop(session); // ソケットを閉じる
                            drop(kill); // 接続の数 (`receiver_count`) から外す
                            drop(guard); // `open_connections` を減らす (rviewer で足した)
                            drop(done);
                        }
                    }
                });
            }
        }
    }
}

/// 接続の終わりで `open_connections` を減らす。
struct OpenGuard(Arc<Shared>);

impl Drop for OpenGuard {
    fn drop(&mut self) {
        let mut k = lock(&self.0.knobs);
        k.open_connections = k.open_connections.saturating_sub(1);
    }
}

struct Ssh {
    shared: Arc<Shared>,
    id: u64,
    chans: HashMap<ChannelId, Channel<Msg>>,
    /// クライアントが開いたチャネル (EOF でこちらから閉じるのは、これだけ)。
    opened: HashSet<ChannelId>,
    /// 転送の待ち受け (キーはポート)。
    listeners: HashMap<u32, JoinHandle<()>>,
    /// 標準入力を受け取っている exec のチャネル (rviewer で足した)。
    execs: HashMap<ChannelId, Exec>,
}

/// 実行中の exec (rviewer で足した)。
struct Exec {
    /// [`Knobs::execs`] の中の位置。
    index: usize,
    stdin: Vec<u8>,
    mode: ExecMode,
}

/// exec の結果を送って、チャネルを閉じる。終了コードは、EOF より後に送る。
async fn send_reply(handle: russh::server::Handle, id: ChannelId, reply: ExecReply) {
    if !reply.stdout.is_empty() {
        let _ = handle.data(id, reply.stdout).await;
    }
    if !reply.stderr.is_empty() {
        let _ = handle.extended_data(id, 1, reply.stderr).await;
    }
    let _ = handle.eof(id).await;
    match reply.end {
        ExecEnd::Status(code) => {
            let _ = handle.exit_status_request(id, code).await;
        }
        ExecEnd::Signal => {
            let _ = handle
                .exit_signal_request(id, russh::Sig::KILL, false, String::new(), String::new())
                .await;
        }
        ExecEnd::NoStatus => {}
    }
    let _ = handle.close(id).await;
}

/// `sh -c` で実行して、結果を送る。サーバーのランタイムを止めないよう、子は別のスレッドで待つ。
#[cfg(unix)]
fn run_shell(
    shared: &Shared,
    command: String,
    stdin: Vec<u8>,
    handle: russh::server::Handle,
    id: ChannelId,
) {
    let home = local_of(shared, &shared.home);
    let mut env = HashMap::from([("HOME".to_owned(), home.display().to_string())]);
    if let Ok(path) = std::env::var("PATH") {
        env.insert("PATH".to_owned(), path);
    }
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let script = "cd \"$HOME\" && exec sh -c \"$1\"";
        let args = ["sh", "-c", script, "sh", &command];
        let _ = tx.send(crate::proc::run_with_input(
            &args,
            Some(&env),
            &stdin,
            Duration::from_secs(60),
        ));
    });
    tokio::spawn(async move {
        let reply = match rx.await {
            Ok(Ok(out)) => ExecReply {
                stdout: out.stdout,
                stderr: out.stderr,
                end: out
                    .code
                    .map_or(ExecEnd::Signal, |c| ExecEnd::Status(c as u32)),
                before_stdin: false,
            },
            r => ExecReply {
                stdout: Vec::new(),
                stderr: format!("{r:?}").into_bytes(),
                end: ExecEnd::Status(126),
                before_stdin: false,
            },
        };
        send_reply(handle, id, reply).await;
    });
}

impl Drop for Ssh {
    fn drop(&mut self) {
        // 接続が切れたら待ち受けを止める (止めないと、ポートが空かない)
        for task in self.listeners.values() {
            task.abort();
        }
        lock(&self.shared.sessions).remove(&self.id);
    }
}

/// 転送の待ち受け。フィールドは宣言の順に捨てられるので、ソケットを閉じてから記録を消す。
struct Forwarding {
    listener: TcpListener,
    _record: ForwardRecord,
}

struct ForwardRecord {
    shared: Arc<Shared>,
    port: u16,
}

impl Drop for ForwardRecord {
    fn drop(&mut self) {
        let mut k = lock(&self.shared.knobs);
        k.remote_forwards.retain(|p| *p != self.port);
    }
}

/// 受けた TCP の接続ごとに、クライアントへチャネルを開いて中継する。止めると、中継中の接続も閉じる。
async fn forward_loop(forwarding: Forwarding, handle: russh::server::Handle, port: u32) {
    let mut relays = JoinSet::new();
    loop {
        let Ok((mut tcp, peer)) = forwarding.listener.accept().await else {
            break;
        };
        let handle = handle.clone();
        relays.spawn(async move {
            // クライアントが拒否したら、TCP の接続を閉じる
            let Ok(channel) = handle
                .channel_open_forwarded_tcpip(
                    "127.0.0.1",
                    port,
                    peer.ip().to_string(),
                    peer.port().into(),
                )
                .await
            else {
                return;
            };
            let mut s = channel.into_stream();
            let _ = tokio::io::copy_bidirectional(&mut tcp, &mut s).await;
        });
    }
}

/// いまの設定で使える認証の方式 (パスワードが無ければ password を挙げない)。
fn offered_methods(k: &Knobs) -> russh::MethodSet {
    // 公開鍵は常に挙げる (方式が 1 つも無いと、サーバーが切ってしまう)。
    let mut v = vec![russh::MethodKind::PublicKey];
    if k.password.is_some() {
        v.push(russh::MethodKind::Password);
    }
    russh::MethodSet::from(v.as_slice())
}

fn reject_with(k: &Knobs) -> Auth {
    Auth::Reject {
        proceed_with_methods: Some(offered_methods(k)),
        partial_success: false,
    }
}

impl russh::server::Handler for Ssh {
    type Error = russh::Error;

    async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
        Ok(reject_with(&lock(&self.shared.knobs)))
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        let mut k = lock(&self.shared.knobs);
        k.password_attempts += 1;
        let ok = k.password.as_deref() == Some(password) && user == k.user;
        Ok(if ok { Auth::Accept } else { reject_with(&k) })
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        let mut k = lock(&self.shared.knobs);
        k.key_attempts += 1;
        let ok = user == k.user
            && k.authorized
                .iter()
                .any(|a| a.key_data() == key.public_key.key_data());
        Ok(if ok { Auth::Accept } else { reject_with(&k) })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.opened.insert(channel.id());
        self.chans.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _originator: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        if !lock(&self.shared.knobs).allow_forward {
            return Ok(()); // reply を捨てると拒否になる
        }
        let Ok(tcp) = tokio::net::TcpStream::connect((host, port as u16)).await else {
            return Ok(());
        };
        let _ = tcp.set_nodelay(true);
        lock(&self.shared.knobs).forwards += 1;
        self.opened.insert(channel.id());
        reply.accept().await;
        tokio::spawn(async move {
            let mut s = channel.into_stream();
            let mut tcp = tcp;
            let _ = tokio::io::copy_bidirectional(&mut s, &mut tcp).await;
        });
        Ok(())
    }

    async fn exec_request(
        &mut self,
        id: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        // 受け取り側を捨てる (読まないチャネルがあると、サーバーの処理が止まる)
        self.chans.remove(&id);
        let (mode, index) = {
            let mut k = lock(&self.shared.knobs);
            k.execs.push(ExecRecord {
                command: String::from_utf8_lossy(data).into_owned(),
                stdin: Vec::new(),
            });
            (k.exec.clone(), k.execs.len() - 1)
        };
        if matches!(mode, ExecMode::Refuse) {
            session.channel_failure(id)?;
            return Ok(());
        }
        session.channel_success(id)?;
        // EOF でこちらから閉じない
        self.opened.remove(&id);
        match mode {
            ExecMode::Reply(reply) if reply.before_stdin => {
                tokio::spawn(send_reply(session.handle(), id, reply));
            }
            mode => {
                let stdin = Vec::new();
                self.execs.insert(id, Exec { index, stdin, mode });
            }
        }
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        if let Some(exec) = self.execs.get_mut(&channel) {
            exec.stdin.extend_from_slice(data);
        }
        Ok(())
    }

    async fn channel_eof(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if let Some(exec) = self.execs.remove(&channel) {
            let command = {
                let mut k = lock(&self.shared.knobs);
                let record = &mut k.execs[exec.index];
                record.stdin.clone_from(&exec.stdin);
                record.command.clone()
            };
            match exec.mode {
                ExecMode::Reply(reply) => {
                    tokio::spawn(send_reply(session.handle(), channel, reply));
                }
                #[cfg(unix)]
                ExecMode::Shell => {
                    let handle = session.handle();
                    run_shell(&self.shared, command, exec.stdin, handle, channel);
                }
                ExecMode::Refuse | ExecMode::Silent => {}
            }
            #[cfg(not(unix))]
            let _ = command;
        }
        // 転送のチャネル (こちらが開いた) の EOF は片側だけの終了なので、閉じない
        if self.opened.contains(&channel) {
            session.close(channel)?;
        }
        Ok(())
    }

    async fn auth_succeeded(&mut self, session: &mut Session) -> Result<(), Self::Error> {
        lock(&self.shared.sessions).insert(self.id, session.handle());
        Ok(())
    }

    async fn tcpip_forward(
        &mut self,
        address: &str,
        port: &mut u32,
        session: &mut Session,
    ) -> Result<bool, Self::Error> {
        if !lock(&self.shared.knobs).allow_remote_forward || address != "127.0.0.1" {
            return Ok(false);
        }
        let Ok(requested) = u16::try_from(*port) else {
            return Ok(false);
        };
        // 使用中のポートは断る
        let Ok(listener) = TcpListener::bind(("127.0.0.1", requested)).await else {
            return Ok(false);
        };
        let actual = listener.local_addr()?.port();
        *port = actual.into();
        lock(&self.shared.knobs).remote_forwards.push(actual);
        let forwarding = Forwarding {
            listener,
            _record: ForwardRecord {
                shared: self.shared.clone(),
                port: actual,
            },
        };
        let task = tokio::spawn(forward_loop(forwarding, session.handle(), actual.into()));
        self.listeners.insert(actual.into(), task);
        Ok(true)
    }

    async fn cancel_tcpip_forward(
        &mut self,
        _address: &str,
        port: u32,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        let Some(task) = self.listeners.remove(&port) else {
            return Ok(false);
        };
        task.abort();
        let _ = task.await; // ポートが空いてから答える
        Ok(true)
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let refuse = lock(&self.shared.knobs).refuse_sftp;
        match (name, self.chans.remove(&id)) {
            ("sftp", Some(ch)) if !refuse => {
                session.channel_success(id)?;
                let h = Sftp {
                    shared: self.shared.clone(),
                    next: 0,
                    handles: HashMap::new(),
                };
                russh_sftp::server::run(ch.into_stream(), h).await;
            }
            _ => session.channel_failure(id)?,
        }
        Ok(())
    }
}

// ---- パスの対応 ----

/// 仮想の絶対パスに正規化する (相対は home から。`..` は根を越えない)。
fn norm(shared: &Shared, p: &str) -> String {
    let joined = if p.starts_with('/') {
        p.to_owned()
    } else {
        format!("{}/{}", shared.home, p)
    };
    let mut parts: Vec<&str> = Vec::new();
    for c in joined.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            x => parts.push(x),
        }
    }
    format!("/{}", parts.join("/"))
}

fn local_of(shared: &Shared, p: &str) -> PathBuf {
    let mut out = shared.root.clone();
    for c in norm(shared, p).split('/').filter(|c| !c.is_empty()) {
        out.push(c);
    }
    out
}

/// ローカルのパス (根の下) を仮想の POSIX パスに戻す。根の外なら `/`。
fn remote_of(shared: &Shared, l: &Path) -> String {
    match l.strip_prefix(&shared.root) {
        Ok(rel) => {
            let v: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            format!("/{}", v.join("/"))
        }
        Err(_) => "/".to_owned(),
    }
}

// ---- SFTP ----

enum H {
    File { f: fs::File, virt: String },
    Dir(Vec<File>, bool),
}

struct Sftp {
    shared: Arc<Shared>,
    next: u64,
    handles: HashMap<String, H>,
}

fn status(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "Ok".into(),
        language_tag: "en-US".into(),
    }
}

fn ioerr(e: std::io::Error) -> StatusCode {
    match e.kind() {
        std::io::ErrorKind::NotFound => StatusCode::NoSuchFile,
        std::io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
        _ => StatusCode::Failure,
    }
}

fn hkey(h: &SftpHandle) -> String {
    String::from_utf8_lossy(h.as_bytes()).into_owned()
}

impl Sftp {
    fn norm(&self, p: &SftpString) -> String {
        norm(&self.shared, &p.to_string())
    }

    fn local(&self, p: &SftpString) -> PathBuf {
        local_of(&self.shared, &p.to_string())
    }

    fn newh(&mut self, h: H) -> String {
        self.next += 1;
        let k = format!("h{}", self.next);
        self.handles.insert(k.clone(), h);
        k
    }

    async fn stall(&self) {
        let d = {
            let mut k = lock(&self.shared.knobs);
            k.delay_once.take().unwrap_or(k.delay)
        };
        if !d.is_zero() {
            tokio::time::sleep(d).await;
        }
    }

    fn mode_of(&self, local: &Path, m: &fs::Metadata) -> u32 {
        #[cfg(unix)]
        {
            let _ = local;
            use std::os::unix::fs::PermissionsExt;
            m.permissions().mode() & 0o7777
        }
        #[cfg(not(unix))]
        {
            lock(&self.shared.modes)
                .get(local)
                .copied()
                .unwrap_or(if m.is_dir() { 0o755 } else { 0o644 })
        }
    }

    fn set_mode(&self, local: &Path, mode: u32) -> std::io::Result<()> {
        let mode = mode & 0o7777;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(local, fs::Permissions::from_mode(mode))
        }
        #[cfg(not(unix))]
        {
            fs::symlink_metadata(local)?;
            lock(&self.shared.modes).insert(local.to_path_buf(), mode);
            Ok(())
        }
    }

    fn attrs(&self, m: &fs::Metadata, local: &Path, virt: &str) -> FileAttributes {
        let mut a = FileAttributes::from(m);
        let (uid, gid, hook) = {
            let k = lock(&self.shared.knobs);
            (k.uid, k.gid, k.stat_hook.clone())
        };
        a.uid = Some(uid);
        a.gid = Some(gid);
        let ty = a.permissions.unwrap_or(0) & 0o170000;
        a.permissions = Some(ty | self.mode_of(local, m));
        if let Some(h) = hook {
            h(virt, &mut a);
        }
        a
    }

    fn rename_denied(&self, a: &str, b: &str) -> bool {
        let f = lock(&self.shared.knobs).fail_rename.clone();
        f.is_some_and(|f| f(a, b))
    }

    fn do_rename(&self, old: &Path, new: &Path, replace: bool) -> Result<(), StatusCode> {
        if !replace && fs::symlink_metadata(new).is_ok() {
            return Err(StatusCode::Failure);
        }
        if replace {
            // Windows の rename は上書きできるが、ディレクトリへの上書きは Unix に合わせて失敗させる
            if fs::symlink_metadata(new).is_ok_and(|m| m.is_dir()) {
                return Err(StatusCode::Failure);
            }
        }
        fs::rename(old, new).map_err(ioerr)?;
        let mut t = lock(&self.shared.modes);
        if let Some(m) = t.remove(old) {
            t.insert(new.to_path_buf(), m);
        } else {
            t.remove(new);
        }
        Ok(())
    }

    fn apply_attrs(&self, local: &Path, a: &FileAttributes) -> std::io::Result<()> {
        if let Some(m) = a.permissions {
            self.set_mode(local, m)?;
        }
        if let Some(sz) = a.size {
            fs::OpenOptions::new()
                .write(true)
                .open(local)?
                .set_len(sz)?;
        }
        if let Some(t) = a.mtime {
            let when = std::time::UNIX_EPOCH + Duration::from_secs(t.into());
            if let Ok(f) = fs::OpenOptions::new().write(true).open(local) {
                f.set_modified(when)?;
            }
        }
        Ok(())
    }
}

impl russh_sftp::server::Handler for Sftp {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn init(
        &mut self,
        _version: u32,
        _extensions: HashMap<String, String>,
    ) -> Result<Version, StatusCode> {
        let mut v = Version::new();
        if lock(&self.shared.knobs).posix_rename {
            v.extensions
                .insert("posix-rename@openssh.com".into(), "1".into());
        }
        Ok(v)
    }

    async fn open(
        &mut self,
        id: u32,
        filename: SftpString,
        pflags: OpenFlags,
        attrs: FileAttributes,
    ) -> Result<Handle, StatusCode> {
        self.stall().await;
        let local = self.local(&filename);
        let existed = fs::symlink_metadata(&local).is_ok();
        let mut o = fs::OpenOptions::new();
        o.read(pflags.contains(OpenFlags::READ))
            .write(pflags.contains(OpenFlags::WRITE))
            .append(pflags.contains(OpenFlags::APPEND))
            .truncate(pflags.contains(OpenFlags::TRUNCATE));
        if pflags.contains(OpenFlags::CREATE) {
            if pflags.contains(OpenFlags::EXCLUDE) {
                o.create_new(true);
            } else {
                o.create(true);
            }
        }
        let f = o.open(&local).map_err(ioerr)?;
        if !existed && let Some(m) = attrs.permissions {
            self.set_mode(&local, m).map_err(ioerr)?;
        }
        let virt = self.norm(&filename);
        let h = self.newh(H::File { f, virt });
        Ok(Handle {
            id,
            handle: h.into(),
        })
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, StatusCode> {
        self.handles.remove(&hkey(&handle));
        Ok(status(id))
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, StatusCode> {
        self.stall().await;
        let Some(H::File { f, .. }) = self.handles.get_mut(&hkey(&handle)) else {
            return Err(StatusCode::Failure);
        };
        f.seek(SeekFrom::Start(offset)).map_err(ioerr)?;
        let mut buf = vec![0u8; len as usize];
        let n = f.read(&mut buf).map_err(ioerr)?;
        if n == 0 {
            return Err(StatusCode::Eof);
        }
        buf.truncate(n);
        Ok(Data { id, data: buf })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, StatusCode> {
        self.stall().await;
        let hook = lock(&self.shared.knobs).on_write.clone();
        let Some(H::File { f, virt }) = self.handles.get_mut(&hkey(&handle)) else {
            return Err(StatusCode::Failure);
        };
        if let Some(h) = hook {
            h(virt);
        }
        f.seek(SeekFrom::Start(offset)).map_err(ioerr)?;
        f.write_all(&data).map_err(ioerr)?;
        Ok(status(id))
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        self.stall().await;
        let l = self.local(&path);
        let m = fs::symlink_metadata(&l).map_err(ioerr)?;
        Ok(Attrs {
            id,
            attrs: self.attrs(&m, &l, &self.norm(&path)),
        })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        self.stall().await;
        let l = self.local(&path);
        let m = fs::metadata(&l).map_err(ioerr)?;
        Ok(Attrs {
            id,
            attrs: self.attrs(&m, &l, &self.norm(&path)),
        })
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, StatusCode> {
        self.stall().await;
        let Some(H::File { f, virt }) = self.handles.get(&hkey(&handle)) else {
            return Err(StatusCode::Failure);
        };
        let m = f.metadata().map_err(ioerr)?;
        let l = local_of(&self.shared, virt);
        Ok(Attrs {
            id,
            attrs: self.attrs(&m, &l, virt),
        })
    }

    async fn setstat(
        &mut self,
        id: u32,
        path: SftpString,
        attrs: FileAttributes,
    ) -> Result<Status, StatusCode> {
        self.stall().await;
        self.apply_attrs(&self.local(&path), &attrs)
            .map_err(ioerr)?;
        Ok(status(id))
    }

    async fn fsetstat(
        &mut self,
        id: u32,
        handle: SftpHandle,
        attrs: FileAttributes,
    ) -> Result<Status, StatusCode> {
        self.stall().await;
        let Some(H::File { virt, .. }) = self.handles.get(&hkey(&handle)) else {
            return Err(StatusCode::Failure);
        };
        self.apply_attrs(&local_of(&self.shared, virt), &attrs)
            .map_err(ioerr)?;
        Ok(status(id))
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusCode> {
        self.stall().await;
        let l = self.local(&path);
        let virt = self.norm(&path);
        let mut v = Vec::new();
        for e in fs::read_dir(&l).map_err(ioerr)? {
            let e = e.map_err(ioerr)?;
            let name = e.file_name().to_string_lossy().into_owned();
            let m = fs::symlink_metadata(e.path()).map_err(ioerr)?;
            let child = format!("{}/{}", virt.trim_end_matches('/'), name);
            v.push(File::new(name, self.attrs(&m, &e.path(), &child)));
        }
        let h = self.newh(H::Dir(v, false));
        Ok(Handle {
            id,
            handle: h.into(),
        })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
        self.stall().await;
        let Some(H::Dir(v, done)) = self.handles.get_mut(&hkey(&handle)) else {
            return Err(StatusCode::Failure);
        };
        if *done {
            return Err(StatusCode::Eof);
        }
        *done = true;
        Ok(Name {
            id,
            files: std::mem::take(v),
        })
    }

    async fn remove(&mut self, id: u32, filename: SftpString) -> Result<Status, StatusCode> {
        self.stall().await;
        let l = self.local(&filename);
        fs::remove_file(&l).map_err(ioerr)?;
        lock(&self.shared.modes).remove(&l);
        Ok(status(id))
    }

    async fn mkdir(
        &mut self,
        id: u32,
        path: SftpString,
        attrs: FileAttributes,
    ) -> Result<Status, StatusCode> {
        self.stall().await;
        let l = self.local(&path);
        fs::create_dir(&l).map_err(ioerr)?;
        if let Some(m) = attrs.permissions {
            self.set_mode(&l, m).map_err(ioerr)?;
        }
        Ok(status(id))
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, StatusCode> {
        self.stall().await;
        let l = self.local(&path);
        fs::remove_dir(&l).map_err(ioerr)?;
        lock(&self.shared.modes).remove(&l);
        Ok(status(id))
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
        self.stall().await;
        let l = self.local(&path);
        let v = match fs::canonicalize(&l) {
            Ok(c) if c.starts_with(&self.shared.root) => remote_of(&self.shared, &c),
            Ok(_) => "/".to_owned(),
            // OpenSSH の動き: 最後の部分が無くても、親を解決して付ける。親も無ければ NoSuchFile
            Err(_) => {
                let n = self.norm(&path);
                let (parent, base) = n.rsplit_once('/').unwrap_or(("", &n));
                let pl = local_of(&self.shared, if parent.is_empty() { "/" } else { parent });
                match fs::canonicalize(&pl) {
                    Ok(c) if c.starts_with(&self.shared.root) => {
                        let p = remote_of(&self.shared, &c);
                        format!("{}/{}", p.trim_end_matches('/'), base)
                    }
                    _ => return Err(StatusCode::NoSuchFile),
                }
            }
        };
        Ok(Name {
            id,
            files: vec![File::dummy(v)],
        })
    }

    async fn rename(
        &mut self,
        id: u32,
        oldpath: SftpString,
        newpath: SftpString,
    ) -> Result<Status, StatusCode> {
        self.stall().await;
        if self.rename_denied(&self.norm(&oldpath), &self.norm(&newpath)) {
            return Err(StatusCode::PermissionDenied);
        }
        // SFTP v3 の rename は、行き先があれば失敗する
        self.do_rename(&self.local(&oldpath), &self.local(&newpath), false)?;
        Ok(status(id))
    }

    /// OpenSSH の癖: 第 1 引数が対象 (リンクの指す先)、第 2 引数がリンクのパス。
    async fn symlink(
        &mut self,
        id: u32,
        linkpath: SftpString,
        targetpath: SftpString,
    ) -> Result<Status, StatusCode> {
        self.stall().await;
        #[cfg(unix)]
        {
            let target = linkpath.to_string();
            // 絶対パスの対象は、根の下のローカルのパスに写す
            let t = if target.starts_with('/') {
                local_of(&self.shared, &target)
            } else {
                PathBuf::from(target)
            };
            std::os::unix::fs::symlink(t, self.local(&targetpath)).map_err(ioerr)?;
            Ok(status(id))
        }
        #[cfg(not(unix))]
        {
            let _ = (id, linkpath, targetpath);
            Err(StatusCode::OpUnsupported)
        }
    }

    async fn readlink(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
        self.stall().await;
        let t = fs::read_link(self.local(&path)).map_err(ioerr)?;
        let s = if t.is_absolute() {
            remote_of(&self.shared, &t)
        } else {
            t.to_string_lossy().replace('\\', "/")
        };
        Ok(Name {
            id,
            files: vec![File::dummy(s)],
        })
    }

    async fn extended(
        &mut self,
        id: u32,
        request: String,
        data: Vec<u8>,
    ) -> Result<Packet, StatusCode> {
        self.stall().await;
        if request != "posix-rename@openssh.com" {
            return Err(StatusCode::OpUnsupported);
        }
        let (advertised, failure) = {
            let mut k = lock(&self.shared.knobs);
            k.posix_rename_calls += 1;
            (k.posix_rename, k.posix_rename_failure)
        };
        if !advertised {
            return Err(StatusCode::OpUnsupported);
        }
        if failure {
            return Err(StatusCode::Failure);
        }
        // data = string oldpath, string newpath
        let rd = |b: &[u8]| -> Option<(String, usize)> {
            let n = u32::from_be_bytes(b.get(0..4)?.try_into().ok()?) as usize;
            Some((
                String::from_utf8_lossy(b.get(4..4 + n)?).into_owned(),
                4 + n,
            ))
        };
        let (a, n) = rd(&data).ok_or(StatusCode::BadMessage)?;
        let (b, _) = rd(&data[n..]).ok_or(StatusCode::BadMessage)?;
        if self.rename_denied(&norm(&self.shared, &a), &norm(&self.shared, &b)) {
            return Err(StatusCode::PermissionDenied);
        }
        self.do_rename(
            &local_of(&self.shared, &a),
            &local_of(&self.shared, &b),
            true,
        )?;
        Ok(Packet::Status(status(id)))
    }
}

// ---- フィクスチャ ----

/// 試験用のサーバー、ホスト鍵、クライアントの鍵、一時の `home/.ssh` をまとめたもの。
///
/// 仮想の根の下に `home/<user>` を作る (仮想のパスでは `/home/<user>`)。ローカルの一時の home は別で、
/// `.ssh/` に `id_ed25519` と `id_ed25519.pub`、空の `known_hosts` を置く。`env()` は、その home を指し、
/// `SSH_AUTH_SOCK` を持たない [`Env`]。
pub struct SftpEnv {
    server: SftpServer,
    user: String,
    password: String,
    client_key: PrivateKey,
    client_key_path: PathBuf,
    home: PathBuf,
    ssh_dir: PathBuf,
    // 一時ディレクトリは、サーバーを止めてから消すため、サーバーより後ろに置く
    _srv_tmp: tempfile::TempDir,
    _home_tmp: tempfile::TempDir,
}

pub const USER: &str = "user";
pub const PASSWORD: &str = "secret";

fn new_key(alg: Algorithm) -> PrivateKey {
    PrivateKey::random(&mut rand::rng(), alg).expect("key")
}

impl SftpEnv {
    pub fn new() -> Self {
        let srv_tmp = tempfile::tempdir().expect("tempdir");
        let home_tmp = tempfile::tempdir().expect("tempdir");
        let vhome = format!("/home/{USER}");
        fs::create_dir_all(srv_tmp.path().join("home").join(USER)).expect("mkdir");
        let home = home_tmp.path().to_path_buf();
        let ssh_dir = home.join(".ssh");
        fs::create_dir_all(&ssh_dir).expect("mkdir");
        let client_key = new_key(Algorithm::Ed25519);
        let client_key_path = ssh_dir.join("id_ed25519");
        write_key_files(&client_key, &client_key_path, None);
        fs::write(ssh_dir.join("known_hosts"), "").expect("known_hosts");
        let server = SftpServer::start(
            srv_tmp.path(),
            new_key(Algorithm::Ed25519),
            USER,
            PASSWORD,
            &vhome,
        );
        lock(&server.shared.knobs)
            .authorized
            .push(client_key.public_key().clone());
        SftpEnv {
            server,
            user: USER.to_owned(),
            password: PASSWORD.to_owned(),
            client_key,
            client_key_path,
            home,
            ssh_dir,
            _srv_tmp: srv_tmp,
            _home_tmp: home_tmp,
        }
    }

    pub fn server(&self) -> &SftpServer {
        &self.server
    }
    pub fn host(&self) -> &'static str {
        "127.0.0.1"
    }
    pub fn port(&self) -> u16 {
        self.server.port()
    }
    pub fn user(&self) -> &str {
        &self.user
    }
    pub fn password(&self) -> &str {
        &self.password
    }
    pub fn knobs(&self) -> KnobsHandle {
        self.server.knobs()
    }
    /// 仮想の `/` に当たるローカルのディレクトリ。
    pub fn root(&self) -> &Path {
        self.server.root()
    }
    /// 仮想の home (`/home/user`)。
    pub fn remote_home(&self) -> String {
        format!("/home/{}", self.user)
    }
    /// 仮想の絶対パス (`/home/user/a.txt`) に当たるローカルのパス。
    pub fn local_path(&self, remote: &str) -> PathBuf {
        self.server.local_path(remote)
    }
    /// ローカルの一時の home (`.ssh` の親)。
    pub fn home(&self) -> &Path {
        &self.home
    }
    pub fn ssh_dir(&self) -> &Path {
        &self.ssh_dir
    }
    /// 一時の home を指す環境。`SSH_AUTH_SOCK` は持たない。
    pub fn env(&self) -> Env {
        Env::new(&self.home)
    }
    pub fn client_key(&self) -> &PrivateKey {
        &self.client_key
    }
    pub fn client_key_path(&self) -> &Path {
        &self.client_key_path
    }
    pub fn host_public_key(&self) -> PublicKey {
        self.server.host_key.public_key().clone()
    }
    pub fn known_hosts_path(&self) -> PathBuf {
        self.ssh_dir.join("known_hosts")
    }

    /// `[127.0.0.1]:port <鍵>` の行 (known_hosts の 1 行、改行なし)。
    pub fn known_hosts_line(&self, key: &PublicKey) -> String {
        format!("[127.0.0.1]:{} {}", self.port(), key_line(key))
    }
    /// known_hosts にこのサーバーのホスト鍵を足す (平文のホスト名)。
    pub fn trust(&self) {
        self.trust_key(&self.host_public_key());
    }
    /// known_hosts に、このサーバーのホスト名で、任意の鍵を足す (鍵の不一致の試験用)。
    pub fn trust_key(&self, key: &PublicKey) {
        self.append_known_hosts(&format!("{}\n", self.known_hosts_line(key)));
    }
    /// known_hosts にこのサーバーのホスト鍵を足す (`|1|salt|hash` のハッシュ化したホスト名)。
    pub fn trust_hashed(&self) {
        let salt: [u8; 20] = {
            let mut s = [0u8; 20];
            getrandom::fill(&mut s).expect("random");
            s
        };
        let b64 = base64::engine::general_purpose::STANDARD;
        let mac = hmac_sha1(&salt, format!("[127.0.0.1]:{}", self.port()).as_bytes());
        self.append_known_hosts(&format!(
            "|1|{}|{} {}\n",
            b64.encode(salt),
            b64.encode(mac),
            key_line(&self.host_public_key())
        ));
    }
    /// 別のサーバーのホスト鍵を、known_hosts に足す。
    pub fn trust_server(&self, other: &SftpEnv) {
        self.append_known_hosts(&format!(
            "{}\n",
            other.known_hosts_line(&other.host_public_key())
        ));
    }
    /// known_hosts を空にする。
    pub fn clear_known_hosts(&self) {
        fs::write(self.known_hosts_path(), "").expect("known_hosts");
    }
    fn append_known_hosts(&self, text: &str) {
        let mut f = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(self.known_hosts_path())
            .expect("known_hosts");
        f.write_all(text.as_bytes()).expect("known_hosts");
    }

    /// `.ssh/config` を書く。
    pub fn write_config(&self, text: &str) {
        fs::write(self.ssh_dir.join("config"), text).expect("config");
    }
    /// 既定の config (`Host test`: このサーバー、クライアントの鍵) の本文。
    pub fn default_config(&self) -> String {
        format!(
            "Host test\n  HostName 127.0.0.1\n  Port {}\n  User {}\n  IdentityFile {}\n",
            self.port(),
            self.user,
            self.client_key_path.display()
        )
    }

    /// 新しい鍵を作って `.ssh/<name>` (と `.pub`) に書き、公開鍵をサーバーの許可に足す。
    /// `passphrase` があれば秘密鍵を暗号化する。返すのは秘密鍵のパス。
    pub fn write_key(&self, name: &str, alg: Algorithm, passphrase: Option<&str>) -> PathBuf {
        let key = new_key(alg);
        let path = self.ssh_dir.join(name);
        write_key_files(&key, &path, passphrase);
        lock(&self.server.shared.knobs)
            .authorized
            .push(key.public_key().clone());
        path
    }
    /// ed25519 の鍵を、パスフレーズで暗号化して書く。
    pub fn write_encrypted_key(&self, name: &str, passphrase: &str) -> PathBuf {
        self.write_key(name, Algorithm::Ed25519, Some(passphrase))
    }
    /// ECDSA (P-256) の鍵を書く。
    pub fn write_ecdsa_key(&self, name: &str) -> PathBuf {
        self.write_key(
            name,
            Algorithm::Ecdsa {
                curve: EcdsaCurve::NistP256,
            },
            None,
        )
    }
    /// RSA の鍵を書く (生成に時間がかかる)。
    pub fn write_rsa_key(&self, name: &str) -> PathBuf {
        self.write_key(name, Algorithm::Rsa { hash: None }, None)
    }

    /// 接続中のクライアントをすべて切り、閉じるまで待つ ([`SftpServer::drop_connections`])。
    pub fn drop_connections(&self) {
        self.server.drop_connections();
    }
}

impl Default for SftpEnv {
    fn default() -> Self {
        Self::new()
    }
}

/// `ssh-ed25519 AAAA...` (コメントなし)。
fn key_line(key: &PublicKey) -> String {
    key.to_openssh().expect("openssh").trim().to_owned()
}

fn write_key_files(key: &PrivateKey, path: &Path, passphrase: Option<&str>) {
    let sk = match passphrase {
        Some(p) => key.encrypt(&mut rand::rng(), p).expect("encrypt"),
        None => key.clone(),
    };
    let pem = sk.to_openssh(LineEnding::LF).expect("openssh");
    fs::write(path, pem.as_bytes()).expect("key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    let mut pubp = path.as_os_str().to_owned();
    pubp.push(".pub");
    fs::write(
        PathBuf::from(pubp),
        format!("{}\n", key_line(key.public_key())),
    )
    .expect("pub");
}

fn hmac_sha1(key: &[u8], msg: &[u8]) -> Vec<u8> {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..20].copy_from_slice(&Sha1::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha1::new();
    inner.update(k.map(|b| b ^ 0x36));
    inner.update(msg);
    let mut outer = Sha1::new();
    outer.update(k.map(|b| b ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::client;
    use russh::keys::{PrivateKeyWithHashAlg, PublicKeyOrCertificate};
    use russh_sftp::client::SftpSession;
    use tokio::io::AsyncWriteExt;

    struct Cli;
    impl client::Handler for Cli {
        type Error = russh::Error;
        async fn check_server_key(
            &mut self,
            _: &PublicKeyOrCertificate,
        ) -> Result<bool, Self::Error> {
            Ok(true)
        }
    }

    fn cfg() -> Arc<client::Config> {
        Arc::new(client::Config {
            nodelay: true,
            ..Default::default()
        })
    }

    async fn pw(env: &SftpEnv) -> client::Handle<Cli> {
        let mut h = client::connect(cfg(), ("127.0.0.1", env.port()), Cli)
            .await
            .unwrap();
        assert!(
            h.authenticate_password(env.user(), env.password())
                .await
                .unwrap()
                .success()
        );
        h
    }

    async fn sftp(h: &client::Handle<Cli>) -> SftpSession {
        let ch = h.channel_open_session().await.unwrap();
        ch.request_subsystem(true, "sftp").await.unwrap();
        SftpSession::new(ch.into_stream()).await.unwrap()
    }

    #[tokio::test]
    async fn testkit_pubkey_and_password_auth() {
        let env = SftpEnv::new();
        let mut h = client::connect(cfg(), ("127.0.0.1", env.port()), Cli)
            .await
            .unwrap();
        let hash = h.best_supported_rsa_hash().await.unwrap().flatten();
        let key = PrivateKeyWithHashAlg::new(Arc::new(env.client_key().clone()), hash);
        assert!(
            h.authenticate_publickey(env.user(), key)
                .await
                .unwrap()
                .success()
        );
        sftp(&h).await;
        pw(&env).await;
        // 誤ったパスワード / 許可していない鍵は失敗
        let mut h = client::connect(cfg(), ("127.0.0.1", env.port()), Cli)
            .await
            .unwrap();
        assert!(
            !h.authenticate_password(env.user(), "bad")
                .await
                .unwrap()
                .success()
        );
        let other = PrivateKeyWithHashAlg::new(Arc::new(new_key(Algorithm::Ed25519)), None);
        assert!(
            !h.authenticate_publickey(env.user(), other)
                .await
                .unwrap()
                .success()
        );
        // パスワード認証を止める
        env.knobs().lock().unwrap().password = None;
        let mut h = client::connect(cfg(), ("127.0.0.1", env.port()), Cli)
            .await
            .unwrap();
        assert!(
            !h.authenticate_password(env.user(), env.password())
                .await
                .unwrap()
                .success()
        );
        assert!(env.knobs().lock().unwrap().password_attempts >= 3);
    }

    #[tokio::test]
    async fn testkit_read_write_stat_mode() {
        let env = SftpEnv::new();
        let h = pw(&env).await;
        let s = sftp(&h).await;
        assert_eq!(s.canonicalize(".").await.unwrap(), "/home/user");
        assert_eq!(
            s.canonicalize("/home/user/../../../x/..").await.unwrap(),
            "/"
        );
        s.write("/home/user/a.txt", b"hello").await.unwrap();
        assert_eq!(
            fs::read(env.local_path("/home/user/a.txt")).unwrap(),
            b"hello"
        );
        assert_eq!(s.read("a.txt").await.unwrap(), b"hello");
        let mut f = s
            .open_with_flags(
                "/home/user/big",
                OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE,
            )
            .await
            .unwrap();
        f.write_all(&vec![7u8; 200_000]).await.unwrap();
        f.shutdown().await.unwrap();
        assert_eq!(s.read("/home/user/big").await.unwrap().len(), 200_000);

        let m = s.metadata("/home/user/a.txt").await.unwrap();
        assert_eq!(m.size, Some(5));
        assert!(m.is_regular());
        let local = fs::metadata(env.local_path("/home/user/a.txt")).unwrap();
        let secs = local
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(u64::from(m.mtime.unwrap()), secs);
        assert_eq!(m.uid, Some(1000));
        assert!(s.metadata("/nope").await.is_err());

        // chmod と、型のビット
        let a = FileAttributes {
            permissions: Some(0o600),
            ..Default::default()
        };
        s.set_metadata("/home/user/a.txt", a).await.unwrap();
        let p = s
            .metadata("/home/user/a.txt")
            .await
            .unwrap()
            .permissions
            .unwrap();
        assert_eq!(p & 0o170000, 0o100000);
        assert_eq!(p & 0o7777, 0o600);
        let d = s.metadata("/home/user").await.unwrap();
        assert!(d.is_dir());

        // stat フック (changed on disk の模擬) と uid
        {
            let k = env.knobs();
            let mut k = k.lock().unwrap();
            k.uid = 0;
            k.stat_hook = Some(Arc::new(|p, a| {
                if p.ends_with("a.txt") {
                    a.mtime = Some(1_000_000_000);
                    a.size = Some(99);
                }
            }));
        }
        let m = s.metadata("/home/user/a.txt").await.unwrap();
        assert_eq!(
            (m.mtime, m.size, m.uid),
            (Some(1_000_000_000), Some(99), Some(0))
        );
        let names: Vec<_> = s.read_dir("/home/user").await.unwrap().collect();
        assert_eq!(names.len(), 2);
        s.remove_file("/home/user/a.txt").await.unwrap();
        assert!(!env.local_path("/home/user/a.txt").exists());
    }

    #[tokio::test]
    async fn testkit_rename_semantics_and_toggle() {
        let env = SftpEnv::new();
        let h = pw(&env).await;
        let s = sftp(&h).await;
        s.write("/home/user/a", b"A").await.unwrap();
        s.write("/home/user/b", b"B").await.unwrap();
        assert!(s.rename("/home/user/a", "/home/user/b").await.is_err());
        assert!(
            s.posix_rename("/home/user/a", "/home/user/b")
                .await
                .unwrap()
        );
        assert_eq!(fs::read(env.local_path("/home/user/b")).unwrap(), b"A");
        // 失敗の注入
        env.knobs().lock().unwrap().fail_rename = Some(Arc::new(|_, n| n.ends_with("/nope")));
        s.write("/home/user/c", b"C").await.unwrap();
        assert!(
            s.posix_rename("/home/user/c", "/home/user/nope")
                .await
                .is_err()
        );
        assert!(s.rename("/home/user/c", "/home/user/nope").await.is_err());
        assert!(env.local_path("/home/user/c").exists());
        // 宣言なし: Ok(false)
        let env2 = SftpEnv::new();
        env2.knobs().lock().unwrap().posix_rename = false;
        let h2 = pw(&env2).await;
        let s2 = sftp(&h2).await;
        s2.write("/home/user/a", b"A").await.unwrap();
        assert!(
            !s2.posix_rename("/home/user/a", "/home/user/b")
                .await
                .unwrap()
        );
        assert!(env2.local_path("/home/user/a").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn testkit_symlink() {
        let env = SftpEnv::new();
        let s = sftp(&pw(&env).await).await;
        s.write("/home/user/a", b"A").await.unwrap();
        s.symlink("/home/user/a", "/home/user/ln").await.unwrap();
        assert!(
            s.symlink_metadata("/home/user/ln")
                .await
                .unwrap()
                .is_symlink()
        );
        assert_eq!(s.read_link("/home/user/ln").await.unwrap(), "/home/user/a");
        assert_eq!(
            s.canonicalize("/home/user/ln").await.unwrap(),
            "/home/user/a"
        );
    }

    #[tokio::test]
    async fn testkit_direct_tcpip_jump() {
        let a = SftpEnv::new();
        let b = SftpEnv::new();
        fs::write(b.local_path("/home/user/onb.txt"), "from B").unwrap();
        let ha = pw(&a).await;
        // 転送を許さない間は拒否
        assert!(
            ha.channel_open_direct_tcpip("127.0.0.1", u32::from(b.port()), "127.0.0.1", 0)
                .await
                .is_err()
        );
        a.knobs().lock().unwrap().allow_forward = true;
        let ch = ha
            .channel_open_direct_tcpip("127.0.0.1", u32::from(b.port()), "127.0.0.1", 0)
            .await
            .unwrap();
        let mut hb = client::connect_stream(cfg(), ch.into_stream(), Cli)
            .await
            .unwrap();
        assert!(
            hb.authenticate_password(b.user(), b.password())
                .await
                .unwrap()
                .success()
        );
        assert_eq!(
            sftp(&hb).await.read("/home/user/onb.txt").await.unwrap(),
            b"from B"
        );
        assert_eq!(a.knobs().lock().unwrap().forwards, 1);
    }

    #[tokio::test]
    async fn testkit_force_disconnect_and_stall() {
        let env = SftpEnv::new();
        let h = pw(&env).await;
        let s = sftp(&h).await;
        s.write("/home/user/a", b"A").await.unwrap();
        // 1 回だけの待ち: クライアント側のタイムアウトで観測できる
        env.knobs().lock().unwrap().delay_once = Some(Duration::from_millis(400));
        let t = std::time::Instant::now();
        s.read("/home/user/a").await.unwrap();
        assert!(t.elapsed() >= Duration::from_millis(350));
        env.drop_connections();
        let t = std::time::Instant::now();
        while !h.is_closed() && t.elapsed() < Duration::from_secs(5) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(h.is_closed());
        assert!(s.read("/home/user/a").await.is_err());
        // 待ち受けは続いている
        pw(&env).await;
    }

    #[tokio::test]
    async fn testkit_drop_connections_waits_until_closed() {
        let env = SftpEnv::new();
        env.drop_connections(); // 接続が無ければ、すぐ戻る
        for _ in 0..20 {
            let h = pw(&env).await;
            let s = sftp(&h).await;
            s.write("/home/user/a", b"A").await.unwrap();
            // クライアントが切断に気付く前でも、戻った後の操作は届かない
            assert_eq!(env.server().shared.kill.receiver_count(), 1);
            env.drop_connections();
            assert_eq!(env.server().shared.kill.receiver_count(), 0);
            assert!(s.read("/home/user/a").await.is_err());
        }
        pw(&env).await; // 待ち受けは続いている
    }

    #[test]
    fn testkit_env_isolated_and_stops() {
        let env = SftpEnv::new();
        assert!(env.env().home.starts_with(env.home()));
        assert!(env.ssh_dir().join("id_ed25519.pub").exists());
        env.trust();
        env.trust_hashed();
        let kh = fs::read_to_string(env.known_hosts_path()).unwrap();
        assert!(kh.contains(&format!("[127.0.0.1]:{} ssh-ed25519", env.port())));
        assert!(kh.contains("|1|"));
        let enc = env.write_encrypted_key("id_enc", "pw");
        assert!(
            fs::read_to_string(enc)
                .unwrap()
                .contains("OPENSSH PRIVATE KEY")
        );
        env.write_config(&env.default_config());
        let port = env.port();
        let knobs = env.knobs();
        let before = lock(&knobs).connections;
        drop(env);
        // 止めた後は待ち受けていない。並行して動く別のテストのサーバーが同じポートを取ることがある
        // ので、繋がったときは、このサーバーが受け付けていない (接続数が増えていない) ことを確かめる
        if let Ok(c) = std::net::TcpStream::connect(("127.0.0.1", port)) {
            drop(c);
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(lock(&knobs).connections, before);
        }
    }

    #[test]
    fn testkit_ecdsa_and_rsa_keys() {
        let env = SftpEnv::new();
        let p = env.write_ecdsa_key("id_ecdsa");
        assert!(p.exists());
        let p = env.write_rsa_key("id_rsa");
        assert!(p.exists());
    }
}
