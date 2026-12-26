//! リモート ポート転送のテスト。接続先は `remote::testkit` のループバックのサーバーだけ。
//! 転送は、テストのランタイムで動かす (`hub` のワーカーとは別のランタイムで使えることも確かめる)。
//! `~/.ssh` (一時の home) の外と、本物の ssh-agent には触れない。

use std::fs as lfs;
use std::future::Future;
use std::net::TcpListener as StdListener;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::task::JoinSet;

use super::forward::{FORWARD_BACKLOG, Forward, ForwardError, ForwardStream, open_forward};
use super::hub::{self, Hub, PromptState};
use super::testkit::{PASSWORD, SftpEnv};
use super::*;
use crate::proc::{Failure, Interaction};

const ID: &str = "mcp-1";

struct T {
    env: SftpEnv,
    hub: Arc<Hub>,
}

impl T {
    /// 鍵で入れて、転送を許すサーバー。
    fn new() -> T {
        let env = SftpEnv::new();
        env.write_config(&env.default_config());
        env.trust();
        env.knobs().lock().unwrap().allow_remote_forward = true;
        T {
            env,
            hub: Hub::new(),
        }
    }

    /// 鍵で入れない (パスワードだけ)。
    fn password_only() -> T {
        let t = T::new();
        t.env.write_config(&format!(
            "Host test\n  HostName 127.0.0.1\n  Port {}\n  User user\n",
            t.env.port()
        ));
        lfs::remove_file(t.env.client_key_path()).unwrap();
        t
    }

    fn entry(&self) -> Arc<hub::Entry> {
        let env = self.env.env().with("USER", "user");
        assert!(env.get("SSH_AUTH_SOCK").is_none());
        let mut o = RemoteOptions::new(Os::current(), env);
        o.use_agent = false;
        o.connect_timeout = Duration::from_secs(5);
        let sig = hub::signature("test", None, None);
        self.hub.entry(ID, &sig, &o, None)
    }

    async fn open(&self, port: u16) -> Result<Forward, ForwardError> {
        within(open_forward(&self.entry(), &location(), port)).await
    }

    async fn open_error(&self, port: u16) -> ForwardError {
        self.open(port).await.expect_err("転送が張れてしまう")
    }

    /// 閲覧の接続で 1 回操作する。
    fn browse(&self) -> Result<String, Failure> {
        self.hub
            .exec(&self.entry(), |e| async move { e.home(&location()).await })
    }

    fn forwards(&self) -> Vec<u16> {
        self.env.knobs().lock().unwrap().remote_forwards.clone()
    }
}

fn location() -> RemoteLocation {
    RemoteLocation::new(None, "test", None, "").unwrap()
}

async fn within<T>(f: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), f)
        .await
        .expect("時間切れ")
}

/// 条件が成り立つまで待つ (サーバーは別のスレッドで後始末をする)。
async fn wait_until(mut f: impl FnMut() -> bool) {
    within(async {
        while !f() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
}

async fn connect_to(port: u16) -> TcpStream {
    within(TcpStream::connect(("127.0.0.1", port)))
        .await
        .unwrap()
}

/// 転送したポートに接続して、そのチャネルを受け取る。
async fn pair(f: &mut Forward) -> (TcpStream, ForwardStream) {
    let tcp = connect_to(f.port()).await;
    let ch = within(f.accept()).await.expect("接続が終わった");
    (tcp, ch)
}

async fn send_recv(
    from: &mut (impl AsyncWriteExt + Unpin),
    to: &mut (impl AsyncReadExt + Unpin),
    data: &[u8],
) {
    within(async {
        from.write_all(data).await.unwrap();
        from.flush().await.unwrap();
        let mut got = vec![0; data.len()];
        to.read_exact(&mut got).await.unwrap();
        assert_eq!(got, data);
    })
    .await
}

/// 相手が閉じた (EOF か、切断のエラー)。
async fn assert_closed(s: &mut (impl AsyncReadExt + Unpin)) {
    let mut buf = Vec::new();
    let _ = within(s.read_to_end(&mut buf)).await;
    assert!(buf.is_empty());
}

fn message(e: &ForwardError) -> &str {
    let Failure::Backend(m) = &e.failure else {
        panic!("{e:?}");
    };
    &m.0
}

#[tokio::test]
async fn forwarded_connection_carries_data_both_ways() {
    let t = T::new();
    // SFTP は開かない
    t.env.knobs().lock().unwrap().refuse_sftp = true;
    let mut f = t.open(0).await.unwrap();
    assert_ne!(f.port(), 0);
    assert_eq!(t.forwards(), [f.port()]);
    let (mut tcp, mut ch) = pair(&mut f).await;
    send_recv(&mut tcp, &mut ch, b"request").await;
    // 要求を送り終えて片側を閉じても、返事は届く
    within(tcp.shutdown()).await.unwrap();
    assert_closed(&mut ch).await;
    let big: Vec<u8> = (0..300_000).map(|i| (i % 251) as u8).collect();
    let writer = tokio::spawn({
        let big = big.clone();
        async move {
            ch.write_all(&big).await.unwrap();
            ch.shutdown().await.unwrap();
        }
    });
    let mut got = Vec::new();
    within(tcp.read_to_end(&mut got)).await.unwrap();
    assert!(got == big);
    within(writer).await.unwrap();
    f.close().await;
}

#[tokio::test]
async fn two_forwarded_connections_at_once() {
    let t = T::new();
    let mut f = t.open(0).await.unwrap();
    let (mut tcp1, mut ch1) = pair(&mut f).await;
    let (mut tcp2, mut ch2) = pair(&mut f).await;
    send_recv(&mut tcp2, &mut ch2, b"two").await;
    send_recv(&mut tcp1, &mut ch1, b"one").await;
    send_recv(&mut ch1, &mut tcp1, b"back one").await;
    send_recv(&mut ch2, &mut tcp2, b"back two").await;
    f.close().await;
}

#[tokio::test]
async fn connections_beyond_the_backlog_are_refused() {
    let t = T::new();
    let mut f = t.open(0).await.unwrap();
    let mut clients = JoinSet::new();
    for _ in 0..=FORWARD_BACKLOG {
        let mut tcp = connect_to(f.port()).await;
        clients.spawn(async move {
            assert_closed(&mut tcp).await;
        });
    }
    // 受け取らないでいると、1 本だけが拒否される
    within(clients.join_next()).await.unwrap().unwrap();
    for _ in 0..FORWARD_BACKLOG {
        assert!(within(f.accept()).await.is_some());
    }
    f.close().await;
}

#[tokio::test]
async fn refused_forward_is_retryable_and_leaves_no_connection() {
    let t = T::new();
    t.env.knobs().lock().unwrap().allow_remote_forward = false;
    let e = t.open_error(0).await;
    assert!(e.retryable, "{e:?}");
    assert!(message(&e).contains("転送を拒否しました"), "{e}");
    wait_until(|| t.env.knobs().lock().unwrap().open_connections == 0).await;
}

#[tokio::test]
async fn port_in_use_is_retryable_until_it_is_free() {
    let t = T::new();
    let busy = StdListener::bind("127.0.0.1:0").unwrap();
    let port = busy.local_addr().unwrap().port();
    let e = t.open_error(port).await;
    assert!(e.retryable, "{e:?}");
    assert!(
        message(&e).contains(&format!("ポート {port} の転送を拒否")),
        "{e}"
    );
    drop(busy);
    let f = t.open(port).await.unwrap();
    assert_eq!(f.port(), port);
    f.close().await;
}

#[tokio::test]
async fn lost_connection_ends_the_forward_and_it_can_be_reopened() {
    let t = T::new();
    let mut f = t.open(0).await.unwrap();
    let port = f.port();
    let (mut tcp, mut ch) = pair(&mut f).await;
    t.env.server().drop_connections();
    within(f.closed()).await;
    assert!(within(f.accept()).await.is_none());
    assert_closed(&mut ch).await;
    assert_closed(&mut tcp).await;
    f.close().await;
    let mut f = t.open(port).await.unwrap();
    let (mut tcp, mut ch) = pair(&mut f).await;
    send_recv(&mut tcp, &mut ch, b"again").await;
    f.close().await;
}

#[tokio::test]
async fn close_cancels_the_forward_and_disconnects() {
    let t = T::new();
    let mut f = t.open(0).await.unwrap();
    let port = f.port();
    let (mut tcp, _idle) = pair(&mut f).await;
    within(f.close()).await;
    assert_closed(&mut tcp).await;
    wait_until(|| t.forwards().is_empty()).await;
    wait_until(|| t.env.knobs().lock().unwrap().open_connections == 0).await;
    assert!(StdListener::bind(("127.0.0.1", port)).is_ok());
}

#[tokio::test]
async fn dropping_the_forward_disconnects_even_with_open_streams() {
    let t = T::new();
    let mut f = t.open(0).await.unwrap();
    let (mut tcp, _idle) = pair(&mut f).await;
    drop(f);
    assert_closed(&mut tcp).await;
    wait_until(|| t.forwards().is_empty()).await;
    wait_until(|| t.env.knobs().lock().unwrap().open_connections == 0).await;
}

#[tokio::test]
async fn unknown_host_key_is_an_interaction_until_accepted() {
    let t = T::new();
    lfs::write(t.env.known_hosts_path(), "").unwrap();
    let e = t.open_error(0).await;
    assert!(!e.retryable);
    let Failure::Interaction(Interaction::UnknownHostKey { fingerprint, .. }) = &e.failure else {
        panic!("{e:?}");
    };
    assert_eq!(fingerprint, &fingerprint_sha256(&t.env.host_public_key()));
    t.hub.accept_host_key(ID, fingerprint);
    t.open(0).await.unwrap().close().await;
}

#[tokio::test]
async fn password_is_asked_and_shared_with_browsing() {
    let t = T::password_only();
    let need = |retry| Failure::Interaction(Interaction::NeedPassword { retry });
    let e = t.open_error(0).await;
    assert_eq!((e.failure, e.retryable), (need(false), false));
    t.hub.set_password(ID, "wrong");
    assert_eq!(t.open_error(0).await.failure, need(true));
    assert!(!t.hub.has_password(ID));
    t.hub.set_password(ID, PASSWORD);
    let f = t.open(0).await.unwrap();
    // 閲覧も、同じパスワードで入れる
    assert_eq!(t.browse().unwrap(), t.env.remote_home());
    f.close().await;
}

#[test]
fn interactions_of_browsing_and_forwarding_do_not_mix() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let browse = PromptState::default();
    let forward = browse.fork();
    let ask = |s: &PromptState, attempt| {
        rt.block_on(s.ask_secret(SecretKind::Password, "", attempt))
            .map(|p| p.to_string())
    };
    let failure = |s: &PromptState| s.failure(RemoteError::Other("x".into()));
    // 片方の問い合わせは、もう片方の失敗にならない
    assert_eq!(ask(&forward, 0), None);
    assert!(matches!(failure(&browse), Failure::Backend(_)));
    assert!(matches!(failure(&forward), Failure::Interaction(_)));
    // 古いパスワードが通らなかった使い手は、その間に渡された新しいものを捨てない
    browse.set_password("old");
    assert_eq!(ask(&forward, 0).as_deref(), Some("old"));
    browse.set_password("new");
    assert_eq!(ask(&forward, 1).as_deref(), Some("new"));
    assert!(browse.has_password());
    // 新しいものも通らなければ捨てる
    assert_eq!(ask(&forward, 2), None);
    assert!(!browse.has_password());
    assert_eq!(
        failure(&forward),
        Failure::Interaction(Interaction::NeedPassword { retry: true })
    );
}

#[tokio::test]
async fn auth_failure_and_changed_host_key_are_not_retryable() {
    let t = T::new();
    t.env.knobs().lock().unwrap().authorized.clear();
    t.env.knobs().lock().unwrap().password = None;
    let e = t.open_error(0).await;
    assert!(!e.retryable, "{e:?}");
    assert!(message(&e).contains("鍵で認証できず"), "{e}");

    let other = SftpEnv::new();
    lfs::write(t.env.known_hosts_path(), "").unwrap();
    t.env.trust_key(&other.host_public_key());
    let e = t.open_error(0).await;
    assert!(!e.retryable, "{e:?}");
    assert!(message(&e).contains("一致しません"), "{e}");
}

#[tokio::test]
async fn unreachable_server_is_retryable() {
    let t = T::new();
    let port = {
        let l = StdListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    t.env.write_config(&format!(
        "Host test\n  HostName 127.0.0.1\n  Port {port}\n  User user\n"
    ));
    let e = t.open_error(0).await;
    assert!(e.retryable, "{e:?}");
    assert!(message(&e).contains("接続できません"), "{e}");
}

#[tokio::test]
async fn proxy_command_is_refused_without_connecting() {
    let t = T::new();
    let base = t.env.default_config();
    for config in [
        format!("{base}  ProxyCommand nc %h %p\n"),
        // 踏み台のほうに ProxyCommand がある
        format!("{base}  ProxyJump jump\nHost jump\n  User user\n  ProxyCommand nc %h %p\n"),
    ] {
        t.env.write_config(&config);
        let e = t.open_error(0).await;
        assert!(!e.retryable, "{e:?}");
        assert!(
            message(&e).contains("ProxyCommand に対応していません"),
            "{e}"
        );
    }
    assert_eq!(t.env.knobs().lock().unwrap().connections, 0);
}

#[tokio::test]
async fn forward_through_a_jump_host() {
    let jump = SftpEnv::new();
    jump.knobs().lock().unwrap().allow_forward = true;
    let t = T::new();
    jump.knobs()
        .lock()
        .unwrap()
        .authorized
        .push(t.env.client_key().public_key().clone());
    t.env.trust_server(&jump);
    t.env.write_config(&format!(
        "{}  ProxyJump jump\nHost jump\n  HostName 127.0.0.1\n  Port {}\n  User user\n  IdentityFile {}\n",
        t.env.default_config(),
        jump.port(),
        t.env.client_key_path().display()
    ));
    let mut f = t.open(0).await.unwrap();
    assert_eq!(jump.knobs().lock().unwrap().forwards, 1);
    let (mut tcp, mut ch) = pair(&mut f).await;
    send_recv(&mut tcp, &mut ch, b"via jump").await;
    // 踏み台は、転送のチャネルを受け入れない。サーバーの返事を待つ間もランタイムを動かす
    let (jump, refused) = within(tokio::task::spawn_blocking(move || {
        let r = jump.server().open_forwarded_channels();
        (jump, r)
    }))
    .await
    .unwrap();
    assert_eq!(refused, [false]);
    // 踏み台が切れたら、転送も終わる
    jump.server().drop_connections();
    within(f.closed()).await;
    assert!(within(f.accept()).await.is_none());
    f.close().await;
}

/// 閲覧の接続は、サーバーが勝手に開く転送のチャネルを拒否する (russh の既定は受け入れ)。
#[test]
fn browsing_connection_rejects_forwarded_channels() {
    let t = T::new();
    t.browse().unwrap();
    assert_eq!(t.env.server().open_forwarded_channels(), [false]);
    t.browse().unwrap();
    assert_eq!(t.env.knobs().lock().unwrap().connections, 1);
}

/// 上の確認の対照: 転送を頼んだ接続は受け入れる。
#[tokio::test]
async fn forwarding_connection_accepts_forwarded_channels() {
    let t = Arc::new(T::new());
    let mut f = t.open(0).await.unwrap();
    let t2 = t.clone();
    let opened = within(tokio::task::spawn_blocking(move || {
        t2.env.server().open_forwarded_channels()
    }));
    assert_eq!(opened.await.unwrap(), [true]);
    assert!(within(f.accept()).await.is_some());
    f.close().await;
}

/// `rviewer-mcp` のスレッドで `spawn` できるように、future は `Send`。
#[test]
fn forward_futures_are_send() {
    fn send<T: Send>(_: T) {}
    let t = T::new();
    let entry = t.entry();
    let loc = location();
    send(open_forward(&entry, &loc, 0));
    let _ = |mut f: Forward| {
        send(async move {
            f.accept().await;
            f.closed().await;
            f.close().await;
        })
    };
}
