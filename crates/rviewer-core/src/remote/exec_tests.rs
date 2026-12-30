//! コマンドの実行のテスト。接続先は `remote::testkit` のループバックのサーバーだけ。
//! `~/.ssh` (一時の home) の外と、本物の ssh-agent には触れない。

use std::fs as lfs;
use std::sync::Arc;
use std::time::Duration;

use super::exec::{EXEC_OUTPUT_LIMIT, ExecError, ExecOutput, run};
use super::hub::{self, Hub};
use super::testkit::{ExecEnd, ExecMode, ExecReply, PASSWORD, SftpEnv};
use super::*;
use crate::proc::{Failure, Interaction};

const ID: &str = "mcp-1";
const LIMIT: Duration = Duration::from_secs(20);

struct T {
    env: SftpEnv,
    hub: Arc<Hub>,
}

impl T {
    /// 鍵で入れて、exec に `mode` で応えるサーバー。
    fn new(mode: ExecMode) -> T {
        let env = SftpEnv::new();
        env.write_config(&env.default_config());
        env.trust();
        env.knobs().lock().unwrap().exec = mode;
        T {
            env,
            hub: Hub::new(),
        }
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

    async fn run(&self, stdin: &[u8]) -> Result<ExecOutput, ExecError> {
        run(&self.entry(), &location(), "do something", stdin, LIMIT).await
    }

    async fn run_error(&self) -> ExecError {
        self.run(b"in").await.expect_err("成功してしまう")
    }

    /// 接続がすべて閉じるまで待つ (サーバーは別のスレッドで後始末をする)。
    async fn wait_closed(&self) {
        wait_until(|| self.env.knobs().lock().unwrap().open_connections == 0).await;
    }
}

fn location() -> RemoteLocation {
    RemoteLocation::new(None, "test", None, "").unwrap()
}

async fn wait_until(mut f: impl FnMut() -> bool) {
    tokio::time::timeout(LIMIT, async {
        while !f() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("時間切れ")
}

fn reply(stdout: &[u8], stderr: &[u8], end: ExecEnd) -> ExecReply {
    ExecReply {
        stdout: stdout.to_vec(),
        stderr: stderr.to_vec(),
        end,
        before_stdin: false,
    }
}

fn ok() -> ExecMode {
    ExecMode::Reply(reply(b"out", b"", ExecEnd::Status(0)))
}

/// 接続の失敗の、メッセージとやり直せるか。
fn connect_error(e: ExecError) -> (Failure, bool) {
    match e {
        ExecError::Connect(e) => (e.failure, e.retryable),
        ExecError::Run(e) => panic!("接続の失敗でない: {e}"),
    }
}

fn run_message(e: ExecError) -> String {
    match e {
        ExecError::Run(e) => e.0,
        ExecError::Connect(e) => panic!("実行の失敗でない: {e}"),
    }
}

#[tokio::test]
async fn returns_output_and_exit_code_and_sends_stdin() {
    let t = T::new(ExecMode::Reply(reply(b"out", b"err", ExecEnd::Status(3))));
    // SFTP は開かない
    t.env.knobs().lock().unwrap().refuse_sftp = true;
    let input: Vec<u8> = (0..300_000).map(|i| (i % 251) as u8).collect();
    let got = t.run(&input).await.unwrap();
    assert_eq!(
        got,
        ExecOutput {
            code: 3,
            stdout: b"out".to_vec(),
            stderr: b"err".to_vec()
        }
    );
    {
        let knobs = t.env.knobs();
        let k = knobs.lock().unwrap();
        assert_eq!(k.execs.len(), 1);
        assert_eq!(k.execs[0].command, "do something");
        assert!(k.execs[0].stdin == input);
    }
    t.wait_closed().await;
}

#[tokio::test]
async fn result_is_received_when_stdin_is_not_read() {
    let mut r = reply(b"early", b"", ExecEnd::Status(1));
    r.before_stdin = true;
    let t = T::new(ExecMode::Reply(r));
    // 窓 (2 MB) より大きい
    let got = t.run(&vec![0; 8 * 1024 * 1024]).await.unwrap();
    assert_eq!((got.code, got.stdout), (1, b"early".to_vec()));
    t.wait_closed().await;
}

#[tokio::test]
async fn output_is_capped_and_the_exit_code_still_arrives() {
    let big = vec![b'a'; 200_000];
    let t = T::new(ExecMode::Reply(reply(&big, &big, ExecEnd::Status(7))));
    let got = t.run(b"").await.unwrap();
    assert_eq!(got.code, 7);
    assert_eq!(got.stdout.len() + got.stderr.len(), EXEC_OUTPUT_LIMIT);
}

#[tokio::test]
async fn refused_exec_is_an_error() {
    let t = T::new(ExecMode::Refuse);
    let m = run_message(t.run_error().await);
    assert!(m.contains("実行を拒否しました"), "{m}");
    t.wait_closed().await;
}

#[tokio::test]
async fn end_without_exit_code_is_an_error() {
    for (end, want) in [
        (ExecEnd::Signal, "シグナルで終了しました"),
        (ExecEnd::NoStatus, "終了コードが返りませんでした"),
    ] {
        let t = T::new(ExecMode::Reply(reply(b"", b"", end)));
        let m = run_message(t.run_error().await);
        assert!(m.contains(want), "{m}");
        t.wait_closed().await;
    }
}

#[tokio::test]
async fn timeout_disconnects() {
    let t = T::new(ExecMode::Silent);
    let e = run(&t.entry(), &location(), "x", b"in", Duration::from_secs(1))
        .await
        .unwrap_err();
    let m = run_message(e);
    assert!(m.contains("時間切れです (1 秒)"), "{m}");
    t.wait_closed().await;
}

#[tokio::test]
async fn dropping_the_future_disconnects() {
    let t = T::new(ExecMode::Silent);
    let entry = t.entry();
    let loc = location();
    {
        let running = run(&entry, &loc, "x", b"in", LIMIT);
        tokio::pin!(running);
        tokio::select! {
            r = &mut running => panic!("終わってしまう: {r:?}"),
            _ = wait_until(|| {
                t.env.knobs().lock().unwrap().execs.first().is_some_and(|e| e.stdin == b"in")
            }) => {}
        }
    }
    t.wait_closed().await;
}

#[tokio::test]
async fn lost_connection_is_retryable() {
    let t = T::new(ExecMode::Silent);
    let entry = t.entry();
    let loc = location();
    let running = run(&entry, &loc, "x", b"in", LIMIT);
    let cut = async {
        wait_until(|| !t.env.knobs().lock().unwrap().execs.is_empty()).await;
        t.env.drop_connections();
    };
    let (r, ()) = tokio::join!(running, cut);
    let (failure, retryable) = connect_error(r.unwrap_err());
    assert!(retryable);
    assert!(
        failure.to_string().contains("接続が切れました"),
        "{failure}"
    );
}

#[tokio::test]
async fn unknown_host_key_is_an_interaction_until_accepted() {
    let t = T::new(ok());
    lfs::write(t.env.known_hosts_path(), "").unwrap();
    let (failure, retryable) = connect_error(t.run_error().await);
    assert!(!retryable);
    let Failure::Interaction(Interaction::UnknownHostKey { fingerprint, .. }) = &failure else {
        panic!("{failure:?}");
    };
    t.hub.accept_host_key(ID, fingerprint);
    assert_eq!(t.run(b"").await.unwrap().code, 0);
}

#[tokio::test]
async fn password_is_asked_and_then_used() {
    let t = T::new(ok());
    t.env.write_config(&format!(
        "Host test\n  HostName 127.0.0.1\n  Port {}\n  User user\n",
        t.env.port()
    ));
    lfs::remove_file(t.env.client_key_path()).unwrap();
    let need = |retry| Failure::Interaction(Interaction::NeedPassword { retry });
    assert_eq!(connect_error(t.run_error().await), (need(false), false));
    t.hub.set_password(ID, "wrong");
    assert_eq!(connect_error(t.run_error().await), (need(true), false));
    t.hub.set_password(ID, PASSWORD);
    assert_eq!(t.run(b"").await.unwrap().stdout, b"out");
    // 答える前は、実行していない
    assert_eq!(t.env.knobs().lock().unwrap().execs.len(), 1);
}

#[tokio::test]
async fn runs_through_a_jump_host() {
    let jump = SftpEnv::new();
    jump.knobs().lock().unwrap().allow_forward = true;
    let t = T::new(ok());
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
    assert_eq!(t.run(b"").await.unwrap().stdout, b"out");
    assert_eq!(jump.knobs().lock().unwrap().forwards, 1);
    assert!(jump.knobs().lock().unwrap().execs.is_empty());
    t.wait_closed().await;
    wait_until(|| jump.knobs().lock().unwrap().open_connections == 0).await;
}

#[tokio::test]
async fn proxy_command_is_refused_without_connecting() {
    let t = T::new(ok());
    t.env.write_config(&format!(
        "{}  ProxyCommand nc %h %p\n",
        t.env.default_config()
    ));
    let (failure, retryable) = connect_error(t.run_error().await);
    assert!(!retryable);
    assert!(
        failure
            .to_string()
            .contains("ProxyCommand に対応していません"),
        "{failure}"
    );
    assert_eq!(t.env.knobs().lock().unwrap().connections, 0);
}

/// 閲覧の接続を使ったまま、実行できる。
#[test]
fn runs_while_browsing() {
    let t = T::new(ok());
    let browse = || {
        t.hub
            .exec(&t.entry(), |e| async move { e.home(&location()).await })
            .unwrap()
    };
    assert_eq!(browse(), t.env.remote_home());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    assert_eq!(rt.block_on(t.run(b"")).unwrap().stdout, b"out");
    assert_eq!(browse(), t.env.remote_home());
    assert_eq!(t.env.knobs().lock().unwrap().connections, 2);
}

/// 本物のシェルで実行する設定 (S5 で `rv` を試すのに使う)。
#[cfg(unix)]
#[tokio::test]
async fn shell_mode_runs_in_the_test_home() {
    let t = T::new(ExecMode::Shell);
    let command = "cat > got; printf %s \"$HOME\"; echo warn >&2; exit 5";
    let got = run(&t.entry(), &location(), command, b"hello", LIMIT)
        .await
        .unwrap();
    let home = t.env.local_path(&t.env.remote_home());
    assert_eq!(got.code, 5);
    assert_eq!(got.stdout, home.display().to_string().into_bytes());
    assert_eq!(got.stderr, b"warn\n");
    assert_eq!(lfs::read(home.join("got")).unwrap(), b"hello");
}

/// `rviewer-mcp` のスレッドで `spawn` できるように、future は `Send`。
#[test]
fn exec_future_is_send() {
    fn send<T: Send>(_: T) {}
    let t = T::new(ok());
    let entry = t.entry();
    let loc = location();
    send(run(&entry, &loc, "x", b"", LIMIT));
}
