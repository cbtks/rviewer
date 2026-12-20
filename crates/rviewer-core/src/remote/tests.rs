//! (コピー元: rmemo の crates/memo-core/src/remote/tests.rs、コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07。rviewer 用に削ったり直したりしてある。
//! ポートの再利用で時々失敗するテストの修正を、rmemo のコミット 09d022bc58 から取り込んだ)
//!
//! 接続と認証のテスト (元の `tests/test_remote.py` の known_hosts、認証、config、ProxyJump、接続の管理)。
//! 試験用のサーバーは `remote::testkit`。本物の `~/.ssh` と `SSH_AUTH_SOCK` には触れない。

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::testkit::{PASSWORD, SftpEnv};
use super::*;
use crate::osdep::Os;

// ---- 道具 ----

#[derive(Default)]
struct TestPrompter {
    secrets: Mutex<VecDeque<Option<String>>>,
    /// queue が空になった後の答え。None なら取り消し。
    secret_fallback: Mutex<Option<String>>,
    secret_calls: Mutex<Vec<(SecretKind, String)>>,
    confirm: Mutex<bool>,
    confirm_calls: Mutex<Vec<(String, String, String)>>,
    confirm_delay: Mutex<Duration>,
    on_confirm: Mutex<Option<Box<dyn Fn() + Send>>>,
}

impl TestPrompter {
    fn answers(&self, a: &[Option<&str>]) {
        *self.secrets.lock().unwrap() = a.iter().map(|s| s.map(str::to_owned)).collect();
    }
    fn always(&self, s: &str) {
        *self.secret_fallback.lock().unwrap() = Some(s.to_owned());
    }
    fn set_confirm(&self, v: bool) {
        *self.confirm.lock().unwrap() = v;
    }
    fn asked(&self) -> Vec<(SecretKind, String)> {
        self.secret_calls.lock().unwrap().clone()
    }
    fn kinds(&self) -> Vec<SecretKind> {
        self.asked().into_iter().map(|(k, _)| k).collect()
    }
    fn confirms(&self) -> Vec<(String, String, String)> {
        self.confirm_calls.lock().unwrap().clone()
    }
}

impl Prompter for TestPrompter {
    fn ask_secret<'a>(
        &'a self,
        kind: SecretKind,
        prompt: &'a str,
        _attempt: usize,
    ) -> BoxFuture<'a, Option<Secret>> {
        self.secret_calls
            .lock()
            .unwrap()
            .push((kind, prompt.to_owned()));
        let a = match self.secrets.lock().unwrap().pop_front() {
            Some(a) => a,
            None => self.secret_fallback.lock().unwrap().clone(),
        };
        Box::pin(async move { a.map(Zeroizing::new) })
    }
    fn confirm_host_key<'a>(
        &'a self,
        name: &'a str,
        key_type: &'a str,
        fingerprint: &'a str,
    ) -> BoxFuture<'a, bool> {
        self.confirm_calls
            .lock()
            .unwrap()
            .push((name.into(), key_type.into(), fingerprint.into()));
        if let Some(f) = self.on_confirm.lock().unwrap().as_ref() {
            f();
        }
        let delay = *self.confirm_delay.lock().unwrap();
        let v = *self.confirm.lock().unwrap();
        Box::pin(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            v
        })
    }
}

struct T {
    env: Arc<SftpEnv>,
    p: Arc<TestPrompter>,
    logs: Arc<Mutex<Vec<String>>>,
}

impl T {
    /// config は `Host test` (鍵あり)、サーバーのホスト鍵は信頼済み。
    fn new() -> T {
        let env = SftpEnv::new();
        env.write_config(&env.default_config());
        env.trust();
        T {
            env: Arc::new(env),
            p: Arc::new(TestPrompter::default()),
            logs: Arc::new(Mutex::new(Vec::new())),
        }
    }
    fn opts(&self) -> RemoteOptions {
        let mut o = RemoteOptions::new(Os::current(), self.env.env().with("USER", "user"));
        o.use_agent = false;
        o.connect_timeout = Duration::from_secs(5);
        o
    }
    fn mgr_with(&self, o: RemoteOptions, prompter: bool) -> Arc<RemoteManager> {
        let logs = self.logs.clone();
        let logger: Logger = Arc::new(move |s: &str| logs.lock().unwrap().push(s.to_owned()));
        let p: Option<Arc<dyn Prompter>> = if prompter { Some(self.p.clone()) } else { None };
        Arc::new(RemoteManager::new(o, p, Some(logger)))
    }
    fn mgr(&self) -> Arc<RemoteManager> {
        self.mgr_with(self.opts(), true)
    }
    fn mgr_noprompt(&self) -> Arc<RemoteManager> {
        self.mgr_with(self.opts(), false)
    }
    fn loc(&self) -> RemoteLocation {
        RemoteLocation::new(None, "test", None, "/home/user").unwrap()
    }
    fn direct(&self) -> RemoteLocation {
        RemoteLocation::new(
            Some("user".into()),
            "127.0.0.1",
            Some(self.env.port()),
            "/home/user",
        )
        .unwrap()
    }
    fn joined_logs(&self) -> String {
        self.logs.lock().unwrap().join("\n")
    }
    /// config に鍵を書かない (Host test の User と Port だけ)。
    fn config_without_key(&self) {
        self.env.write_config(&format!(
            "Host test\n  HostName 127.0.0.1\n  Port {}\n  User user\n",
            self.env.port()
        ));
    }
    fn knobs_counts(&self) -> (u32, u32, u32) {
        let k = self.env.knobs();
        let k = k.lock().unwrap();
        (k.connections, k.key_attempts, k.password_attempts)
    }
    fn connections(&self) -> u32 {
        self.knobs_counts().0
    }
    /// rviewer 専用の known_hosts (書く先)。`~/.ssh/known_hosts` ではない。
    fn dedicated(&self) -> std::path::PathBuf {
        osdep::config_dir(Os::current(), &self.env.env()).join("known_hosts")
    }
    fn remove_client_key(&self) {
        std::fs::remove_file(self.env.client_key_path()).unwrap();
    }
}

async fn exists(
    mgr: &RemoteManager,
    loc: &RemoteLocation,
    path: &str,
) -> Result<bool, RemoteError> {
    let path = path.to_owned();
    mgr.call(loc, "exists", move |c| {
        let p = path.clone();
        async move { Ok::<_, CallError>(c.sftp.try_exists(p).await?) }
    })
    .await
}

async fn write(mgr: &RemoteManager, loc: &RemoteLocation, path: &str, data: &str) {
    let (path, data) = (path.to_owned(), data.to_owned());
    mgr.call(loc, "write", move |c| {
        let (p, d) = (path.clone(), data.clone());
        async move { Ok::<_, CallError>(c.sftp.write(p, d.as_bytes()).await?) }
    })
    .await
    .unwrap();
}

async fn read(mgr: &RemoteManager, loc: &RemoteLocation, path: &str) -> String {
    let path = path.to_owned();
    let v = mgr
        .call(loc, "read", move |c| {
            let p = path.clone();
            async move { Ok::<_, CallError>(c.sftp.read(p).await?) }
        })
        .await
        .unwrap();
    String::from_utf8(v).unwrap()
}

#[cfg(unix)]
fn mode_of(p: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

// ---- ホスト鍵 ----

#[tokio::test]
async fn unknown_host_accepted_appends_line() {
    let t = T::new();
    t.env.clear_known_hosts(); // 専用の known_hosts は新しく作られる (0600)
    t.p.set_confirm(true);
    let mgr = t.mgr();
    assert!(exists(&mgr, &t.loc(), "/home/user").await.unwrap());
    let calls = t.p.confirms();
    assert_eq!(calls.len(), 1);
    let (host, kind, fp) = &calls[0];
    assert_eq!(host, &format!("[127.0.0.1]:{}", t.env.port()));
    assert_eq!(kind, "ssh-ed25519");
    assert!(fp.starts_with("SHA256:") && !fp.contains('='));
    assert_eq!(fp, &fingerprint_sha256(&t.env.host_public_key()));
    // 書くのは rviewer 専用の known_hosts だけ。~/.ssh/known_hosts は触らない (空のまま)。
    let text = std::fs::read_to_string(t.dedicated()).unwrap();
    assert_eq!(
        text,
        format!("{}\n", t.env.known_hosts_line(&t.env.host_public_key()))
    );
    assert_eq!(
        std::fs::read_to_string(t.env.known_hosts_path()).unwrap(),
        ""
    );
    #[cfg(unix)]
    assert_eq!(mode_of(&t.dedicated()), 0o600);
    // 次の接続では尋ねない (専用の known_hosts に入っている。確認の手段が無くても通る)
    let mgr2 = t.mgr_noprompt();
    assert!(exists(&mgr2, &t.loc(), "/home/user").await.unwrap());
    assert!(t.joined_logs().contains("known_hosts に追加"));
}

#[tokio::test]
async fn unknown_host_creates_config_dir() {
    let t = T::new();
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("fresh");
    // config も鍵も無い home。パスワードで入る。
    let mut o = RemoteOptions::new(Os::current(), Env::new(&home).with("USER", "user"));
    o.use_agent = false;
    t.p.set_confirm(true);
    t.p.always(PASSWORD);
    let mgr = t.mgr_with(o, true);
    assert!(exists(&mgr, &t.direct(), "/home/user").await.unwrap());
    let kh = osdep::config_dir(Os::current(), &Env::new(&home)).join("known_hosts");
    assert_eq!(
        std::fs::read_to_string(&kh).unwrap(),
        format!("{}\n", t.env.known_hosts_line(&t.env.host_public_key()))
    );
    #[cfg(unix)]
    assert_eq!(mode_of(kh.parent().unwrap()), 0o700);
    // ~/.ssh は作らない
    assert!(!home.join(".ssh").exists());
}

#[tokio::test]
async fn unknown_host_refused() {
    let t = T::new();
    t.env.clear_known_hosts();
    let mgr = t.mgr(); // confirm は false
    let e = exists(&mgr, &t.loc(), "/").await.unwrap_err();
    assert_eq!(
        e,
        RemoteError::HostKeyRefused(format!("[127.0.0.1]:{}", t.env.port()))
    );
    assert!(
        e.to_string()
            .starts_with("ホスト鍵を承認しなかったため接続しません: ")
    );
    assert_eq!(
        std::fs::read_to_string(t.env.known_hosts_path()).unwrap(),
        ""
    );
    let (_, key, pw) = t.knobs_counts();
    assert_eq!((key, pw), (0, 0));
    // 確認の手段が無ければ拒否と同じ
    let e = exists(&t.mgr_noprompt(), &t.loc(), "/").await.unwrap_err();
    assert!(matches!(e, RemoteError::HostKeyRefused(_)));
}

#[tokio::test]
async fn changed_host_key_refuses_connection() {
    let t = T::new();
    t.env.clear_known_hosts();
    let other = russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519)
        .unwrap()
        .public_key()
        .clone();
    t.env.trust_key(&other);
    let before = std::fs::read_to_string(t.env.known_hosts_path()).unwrap();
    let mgr = t.mgr();
    let e = exists(&mgr, &t.loc(), "/").await.unwrap_err();
    let got = fingerprint_sha256(&t.env.host_public_key());
    let known = fingerprint_sha256(&other);
    match &e {
        RemoteError::HostKeyMismatch {
            got: g, known: k, ..
        } => {
            assert_eq!((g, k), (&got, &known));
        }
        e => panic!("{e:?}"),
    }
    let text = e.to_string();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 4);
    assert!(
        lines[0].starts_with(
            "ホスト鍵が known_hosts と一致しません。接続しません (なりすましの恐れ): "
        )
    );
    assert_eq!(lines[1], format!("  サーバーの鍵: {got}"));
    assert_eq!(lines[2], format!("  known_hosts の鍵: {known}"));
    assert!(lines[3].starts_with("  (") && lines[3].ends_with("known_hosts)"));
    assert_eq!(
        std::fs::read_to_string(t.env.known_hosts_path()).unwrap(),
        before
    );
    let (_, key, pw) = t.knobs_counts();
    assert_eq!((key, pw), (0, 0)); // 認証に進まない
    assert!(t.p.confirms().is_empty());
}

#[tokio::test]
async fn unparsable_known_hosts_line_does_not_hide_mismatch() {
    let t = T::new();
    t.env.clear_known_hosts();
    let other = russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519)
        .unwrap()
        .public_key()
        .clone();
    let host = format!("[127.0.0.1]:{}", t.env.port());
    let mut text: Vec<u8> = Vec::new();
    text.extend(
        format!("{host} sk-ssh-ed25519@openssh.com AAAAGnNrLXNzaC1lZDI1NTE5QG9wZW5zc2guY29t\n")
            .as_bytes(),
    );
    text.extend(b"\xff\xfe broken line\n");
    text.extend(format!("{}\n", t.env.known_hosts_line(&other)).as_bytes());
    std::fs::write(t.env.known_hosts_path(), text).unwrap();
    t.p.set_confirm(true); // 尋ねられても承認する (尋ねたら失敗)
    let e = exists(&t.mgr(), &t.loc(), "/").await.unwrap_err();
    assert!(matches!(e, RemoteError::HostKeyMismatch { .. }), "{e:?}");
    assert!(t.p.confirms().is_empty());
}

#[tokio::test]
async fn non_utf8_line_elsewhere_keeps_known_host() {
    let t = T::new();
    t.env.clear_known_hosts();
    std::fs::write(t.env.known_hosts_path(), b"\xff\xfe\n").unwrap();
    t.env.trust();
    assert!(
        exists(&t.mgr_noprompt(), &t.loc(), "/home/user")
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn unreadable_known_hosts_refuses_without_prompt() {
    let t = T::new();
    std::fs::remove_file(t.env.known_hosts_path()).unwrap();
    std::fs::create_dir(t.env.known_hosts_path()).unwrap(); // 読めない
    t.p.set_confirm(true);
    let e = exists(&t.mgr(), &t.loc(), "/").await.unwrap_err();
    match &e {
        RemoteError::ConnectError(m) => assert!(m.contains("known_hosts を読めません"), "{m}"),
        e => panic!("{e:?}"),
    }
    assert!(t.p.confirms().is_empty());
    let (_, key, pw) = t.knobs_counts();
    assert_eq!((key, pw), (0, 0));
}

#[tokio::test]
async fn hashed_known_hosts_entry() {
    let t = T::new();
    t.env.clear_known_hosts();
    t.env.trust_hashed();
    assert!(
        !std::fs::read_to_string(t.env.known_hosts_path())
            .unwrap()
            .contains("127.0.0.1")
    );
    let mgr = t.mgr_noprompt();
    assert!(exists(&mgr, &t.loc(), "/home/user").await.unwrap());
}

#[tokio::test]
async fn host_key_type_restricted_to_known_hosts() {
    // known_hosts に ssh-ed25519 だけがあるホストは、その種類の鍵だけを受け付ける。
    // サーバーが ed25519 しか持たないので、known_hosts に ECDSA の別の鍵だけがあると、種類が合わず接続できない。
    let t = T::new();
    t.env.clear_known_hosts();
    let ec = russh::keys::PrivateKey::random(
        &mut rand::rng(),
        russh::keys::Algorithm::Ecdsa {
            curve: russh::keys::EcdsaCurve::NistP256,
        },
    )
    .unwrap()
    .public_key()
    .clone();
    t.env.trust_key(&ec);
    let e = exists(&t.mgr(), &t.loc(), "/").await.unwrap_err();
    assert!(matches!(e, RemoteError::ConnectError(_)), "{e:?}");
    assert!(t.p.confirms().is_empty());
}

// ---- 認証 ----

#[tokio::test]
async fn key_auth_without_prompts() {
    let t = T::new();
    let mgr = t.mgr();
    assert!(exists(&mgr, &t.loc(), "/home/user").await.unwrap());
    assert!(t.p.asked().is_empty());
    assert_eq!(t.knobs_counts().2, 0);
}

#[tokio::test]
async fn default_key_in_ssh_dir_used_when_no_identityfile() {
    let t = T::new();
    std::fs::rename(t.env.client_key_path(), t.env.ssh_dir().join("id_rsa")).unwrap();
    t.config_without_key();
    let mgr = t.mgr();
    assert!(exists(&mgr, &t.loc(), "/home/user").await.unwrap());
    assert!(t.p.asked().is_empty());
}

#[tokio::test]
async fn password_auth_via_prompter() {
    let t = T::new();
    t.config_without_key();
    t.remove_client_key();
    t.p.answers(&[Some("wrong"), Some(PASSWORD)]);
    let mgr = t.mgr();
    assert!(exists(&mgr, &t.loc(), "/home/user").await.unwrap());
    assert_eq!(
        t.p.kinds(),
        vec![SecretKind::Password, SecretKind::Password]
    );
    let asked = t.p.asked();
    assert_eq!(
        asked[0].1,
        format!("user@127.0.0.1:{} のパスワード", t.env.port())
    );
    assert!(!asked[0].1.contains(PASSWORD) && !asked[1].1.contains("wrong"));
    assert_eq!(t.knobs_counts().2, 2);
}

#[tokio::test]
async fn password_wrong_three_times_fails() {
    let t = T::new();
    t.config_without_key();
    t.remove_client_key();
    t.p.always("bad");
    let e = exists(&t.mgr(), &t.loc(), "/").await.unwrap_err();
    assert_eq!(t.p.asked().len(), MAX_SECRET_TRIES);
    assert_eq!(
        e,
        RemoteError::AuthFailed(format!(
            "user@127.0.0.1:{}: パスワードが違います",
            t.env.port()
        ))
    );
    assert!(!e.to_string().contains("bad"));
}

#[tokio::test]
async fn password_cancel_raises_auth_cancelled() {
    let t = T::new();
    t.config_without_key();
    t.remove_client_key();
    t.p.answers(&[None]);
    let e = exists(&t.mgr(), &t.loc(), "/").await.unwrap_err();
    assert_eq!(e, RemoteError::AuthCancelled);
    assert_eq!(e.to_string(), "認証を取り消しました");
}

#[tokio::test]
async fn no_prompter_fails_without_key() {
    let t = T::new();
    t.config_without_key();
    t.remove_client_key();
    let e = exists(&t.mgr_noprompt(), &t.loc(), "/").await.unwrap_err();
    assert_eq!(
        e,
        RemoteError::AuthFailed(format!(
            "user@127.0.0.1:{}: 鍵で認証できませんでした",
            t.env.port()
        ))
    );
}

fn encrypted_key_config(t: &T, key: &std::path::Path) {
    t.env.write_config(&format!(
        "Host test\n  HostName 127.0.0.1\n  Port {}\n  User user\n  IdentityFile {}\n",
        t.env.port(),
        key.display()
    ));
}

#[tokio::test]
async fn encrypted_key_passphrase() {
    let t = T::new();
    let key = t.env.write_encrypted_key("enc_key", "pass phrase");
    encrypted_key_config(&t, &key);
    t.p.answers(&[Some("nope"), Some("pass phrase")]);
    let mgr = t.mgr();
    assert!(exists(&mgr, &t.loc(), "/home/user").await.unwrap());
    assert_eq!(
        t.p.kinds(),
        vec![SecretKind::Passphrase, SecretKind::Passphrase]
    );
    assert_eq!(
        t.p.asked()[0].1,
        format!("{} のパスフレーズ", key.display())
    );
    assert_eq!(t.knobs_counts().2, 0);
    // 接続は使い回すので、2 回目の操作では尋ねない
    assert!(!exists(&mgr, &t.loc(), "/home/user/x").await.unwrap());
    assert_eq!(t.p.asked().len(), 2);
}

#[tokio::test]
async fn encrypted_key_wrong_three_times() {
    let t = T::new();
    let key = t.env.write_encrypted_key("enc_key", "right");
    encrypted_key_config(&t, &key);
    t.p.always("wrong");
    let e = exists(&t.mgr(), &t.loc(), "/").await.unwrap_err();
    assert_eq!(t.p.asked().len(), MAX_SECRET_TRIES);
    assert_eq!(
        e,
        RemoteError::AuthFailed(format!("鍵のパスフレーズが違います: {}", key.display()))
    );
}

#[tokio::test]
async fn encrypted_key_passphrase_cancel() {
    let t = T::new();
    let key = t.env.write_encrypted_key("enc_key", "pw");
    encrypted_key_config(&t, &key);
    t.p.answers(&[None]);
    let e = exists(&t.mgr(), &t.loc(), "/").await.unwrap_err();
    assert_eq!(e, RemoteError::AuthCancelled);
}

#[tokio::test]
async fn key_not_accepted_and_password_disabled() {
    let t = T::new();
    {
        let k = t.env.knobs();
        let mut k = k.lock().unwrap();
        k.authorized.clear();
        k.password = None;
    }
    let e = exists(&t.mgr(), &t.loc(), "/").await.unwrap_err();
    assert_eq!(
        e,
        RemoteError::AuthFailed(format!(
            "user@127.0.0.1:{}: 鍵で認証できず、パスワード認証も許可されていません",
            t.env.port()
        ))
    );
    assert!(t.p.asked().is_empty());
}

#[tokio::test]
async fn ecdsa_and_rsa_keys() {
    let t = T::new();
    t.remove_client_key();
    let ec = t.env.write_ecdsa_key("ec_key");
    encrypted_key_config(&t, &ec);
    assert!(exists(&t.mgr(), &t.loc(), "/home/user").await.unwrap());
    let rsa = t.env.write_rsa_key("rsa_key");
    encrypted_key_config(&t, &rsa);
    assert!(exists(&t.mgr(), &t.loc(), "/home/user").await.unwrap());
    assert!(t.p.asked().is_empty());
    assert_eq!(t.knobs_counts().2, 0);
}

#[test]
fn load_key_wrong_passphrase_variants() {
    use russh::keys::{Algorithm, PrivateKey, encode_pkcs8_pem_encrypted};
    let d = tempfile::tempdir().unwrap();
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    // PKCS#8 (暗号化)
    let p8 = d.path().join("p8");
    let mut buf = Vec::new();
    encode_pkcs8_pem_encrypted(&key, b"pw", 10, &mut buf).unwrap();
    std::fs::write(&p8, &buf).unwrap();
    assert!(matches!(auth::load_key(&p8, None), auth::Loaded::Encrypted));
    assert!(matches!(
        auth::load_key(&p8, Some("bad")),
        auth::Loaded::Unreadable
    ));
    assert!(matches!(
        auth::load_key(&p8, Some("pw")),
        auth::Loaded::Key(_)
    ));
    // OpenSSH 形式 (暗号化)
    let enc = key.encrypt(&mut rand::rng(), "pw").unwrap();
    let os = d.path().join("os");
    std::fs::write(
        &os,
        enc.to_openssh(russh::keys::ssh_key::LineEnding::LF)
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    assert!(matches!(auth::load_key(&os, None), auth::Loaded::Encrypted));
    assert!(matches!(
        auth::load_key(&os, Some("bad")),
        auth::Loaded::Unreadable
    ));
    assert!(matches!(
        auth::load_key(&os, Some("pw")),
        auth::Loaded::Key(_)
    ));
    // ゴミ
    let g = d.path().join("g");
    std::fs::write(&g, "not a key").unwrap();
    assert!(matches!(auth::load_key(&g, None), auth::Loaded::Unreadable));
    // ssh-keygen があれば、PEM (PKCS#5、DEK-Info) の暗号化された RSA 鍵も確かめる (誤りは Unpad になる)。
    let pem = d.path().join("pem");
    let ok = std::process::Command::new("ssh-keygen")
        .args([
            "-q", "-t", "rsa", "-b", "2048", "-m", "PEM", "-N", "passw0rd", "-f",
        ])
        .arg(&pem)
        .stdin(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        assert!(matches!(
            auth::load_key(&pem, None),
            auth::Loaded::Encrypted
        ));
        assert!(matches!(
            auth::load_key(&pem, Some("bad")),
            auth::Loaded::Unreadable
        ));
        assert!(matches!(
            auth::load_key(&pem, Some("passw0rd")),
            auth::Loaded::Key(_)
        ));
    }
}

// ---- ssh-agent (Unix。偽のエージェントと、あれば一時のソケットの ssh-agent) ----

#[cfg(unix)]
mod agent {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

    /// 鍵を 1 つ見せ、署名の要求に失敗を返す偽のエージェント。署名の要求の度に `on_sign` を呼ぶ。
    struct FakeAgent {
        path: PathBuf,
        signs: Arc<std::sync::atomic::AtomicU32>,
        _dir: tempfile::TempDir,
    }

    fn put_string(out: &mut Vec<u8>, s: &[u8]) {
        out.extend((s.len() as u32).to_be_bytes());
        out.extend(s);
    }

    fn serve(
        mut s: std::os::unix::net::UnixStream,
        blob: Vec<u8>,
        on_sign: Arc<dyn Fn() + Send + Sync>,
        signs: Arc<std::sync::atomic::AtomicU32>,
    ) {
        loop {
            let mut len = [0u8; 4];
            if s.read_exact(&mut len).is_err() {
                return;
            }
            let mut body = vec![0u8; u32::from_be_bytes(len) as usize];
            if s.read_exact(&mut body).is_err() {
                return;
            }
            let mut reply = Vec::new();
            match body.first() {
                Some(11) => {
                    reply.push(12);
                    reply.extend(1u32.to_be_bytes());
                    put_string(&mut reply, &blob);
                    put_string(&mut reply, b"fake");
                }
                Some(13) => {
                    signs.fetch_add(1, Ordering::SeqCst);
                    on_sign();
                    reply.push(5); // SSH_AGENT_FAILURE
                }
                _ => reply.push(5),
            }
            let mut out = (reply.len() as u32).to_be_bytes().to_vec();
            out.extend(reply);
            if s.write_all(&out).is_err() {
                return;
            }
        }
    }

    impl FakeAgent {
        fn start(key: &russh::keys::PublicKey, on_sign: Arc<dyn Fn() + Send + Sync>) -> FakeAgent {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("agent.sock");
            let l = UnixListener::bind(&path).unwrap();
            let blob = key.to_bytes().unwrap();
            let signs = Arc::new(std::sync::atomic::AtomicU32::new(0));
            let sg = signs.clone();
            std::thread::spawn(move || {
                for s in l.incoming().flatten() {
                    let (b, f, sg) = (blob.clone(), on_sign.clone(), sg.clone());
                    std::thread::spawn(move || serve(s, b, f, sg));
                }
            });
            FakeAgent {
                path,
                signs,
                _dir: dir,
            }
        }
    }

    fn agent_opts(t: &T, sock: &std::path::Path) -> RemoteOptions {
        let mut o = t.opts();
        o.use_agent = true;
        o.env = t
            .env
            .env()
            .with("USER", "user")
            .with("SSH_AUTH_SOCK", sock.display().to_string());
        o
    }

    #[tokio::test]
    async fn agent_key_that_cannot_sign_falls_back_to_identity_file() {
        let t = T::new();
        let fa = FakeAgent::start(t.env.client_key().public_key(), Arc::new(|| {}));
        let mgr = t.mgr_with(agent_opts(&t, &fa.path), true);
        assert!(exists(&mgr, &t.loc(), "/home/user").await.unwrap());
        assert_eq!(fa.signs.load(Ordering::SeqCst), 1);
        assert!(t.p.asked().is_empty());
        assert_eq!(t.connections(), 1); // 接続が生きていれば、繋ぎ直さない
        assert_eq!(t.knobs_counts().2, 0);
        assert!(t.joined_logs().contains("鍵を使えない (エージェント)"));
    }

    #[tokio::test]
    async fn agent_key_that_cannot_sign_falls_back_to_password() {
        let t = T::new();
        t.config_without_key();
        t.remove_client_key();
        t.p.always(PASSWORD);
        let fa = FakeAgent::start(t.env.client_key().public_key(), Arc::new(|| {}));
        let mgr = t.mgr_with(agent_opts(&t, &fa.path), true);
        assert!(exists(&mgr, &t.loc(), "/home/user").await.unwrap());
        assert_eq!(t.knobs_counts().2, 1);
    }

    #[tokio::test]
    async fn agent_key_that_breaks_the_connection_is_skipped_on_reconnect() {
        let t = T::new();
        // 署名の要求のとき、サーバー側から接続を切る (署名の失敗と接続の切断が重なる)
        let env = t.env.clone();
        let fa = FakeAgent::start(
            t.env.client_key().public_key(),
            Arc::new(move || {
                env.drop_connections();
                std::thread::sleep(Duration::from_millis(300));
            }),
        );
        let mgr = t.mgr_with(agent_opts(&t, &fa.path), true);
        assert!(exists(&mgr, &t.loc(), "/home/user").await.unwrap());
        assert_eq!(fa.signs.load(Ordering::SeqCst), 1); // 繋ぎ直したあとは、その鍵を試さない
        assert!(t.connections() >= 2);
        assert!(t.joined_logs().contains("その鍵を除いて"));
        assert!(t.p.asked().is_empty());
    }

    /// 一時のソケットの本物の ssh-agent (無ければ、このテストは何もしない)。
    struct RealAgent {
        child: std::process::Child,
        path: PathBuf,
        _dir: tempfile::TempDir,
    }
    impl Drop for RealAgent {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn start_real_agent(key: &std::path::Path) -> Option<RealAgent> {
        let dir = tempfile::tempdir().ok()?;
        let path = dir.path().join("a.sock");
        let child = std::process::Command::new("ssh-agent")
            .args(["-D", "-a"])
            .arg(&path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        let a = RealAgent {
            child,
            path,
            _dir: dir,
        };
        for _ in 0..100 {
            if a.path.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let ok = std::process::Command::new("ssh-add")
            .arg(key)
            .env("SSH_AUTH_SOCK", &a.path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .ok()?
            .success();
        ok.then_some(a)
    }

    #[tokio::test]
    async fn real_ssh_agent_key_authenticates() {
        let t = T::new();
        let Some(a) = start_real_agent(t.env.client_key_path()) else {
            eprintln!("ssh-agent / ssh-add が使えないので省略");
            return;
        };
        t.config_without_key();
        t.remove_client_key();
        let mgr = t.mgr_with(agent_opts(&t, &a.path), true);
        assert!(exists(&mgr, &t.loc(), "/home/user").await.unwrap());
        assert!(t.p.asked().is_empty());
        assert!(t.knobs_counts().1 >= 1);
    }

    #[tokio::test]
    async fn missing_agent_socket_is_not_an_error() {
        let t = T::new();
        let mgr = t.mgr_with(
            agent_opts(&t, std::path::Path::new("/nonexistent/agent.sock")),
            true,
        );
        assert!(exists(&mgr, &t.loc(), "/home/user").await.unwrap());
        assert!(t.joined_logs().contains("エージェントを使えない"));
    }
}

// ---- config ----

#[tokio::test]
async fn config_user_port_override() {
    let t = T::new();
    t.env.write_config(&format!(
        "Host *\n  ServerAliveInterval 5\nHost alias1 alias2\n  HostName 127.0.0.1\n  Port 1\n  User wrong\n  IdentityFile {}\nHost other\n  HostName example.invalid\n",
        t.env.client_key_path().display()
    ));
    let mgr = t.mgr();
    // 場所に書いたユーザーとポートが config より優先する
    let loc = RemoteLocation::new(
        Some("user".into()),
        "alias1",
        Some(t.env.port()),
        "/home/user",
    )
    .unwrap();
    assert!(exists(&mgr, &loc, "/home/user").await.unwrap());
    // 無効な HostName は ConnectError
    let other = RemoteLocation::new(None, "other", None, "/").unwrap();
    let e = exists(&mgr, &other, "/").await.unwrap_err();
    assert!(matches!(e, RemoteError::ConnectError(_)), "{e:?}");
}

#[tokio::test]
async fn missing_config_uses_host_directly() {
    let t = T::new();
    std::fs::remove_file(t.env.ssh_dir().join("config")).ok();
    std::fs::rename(t.env.client_key_path(), t.env.ssh_dir().join("id_rsa")).unwrap();
    assert!(exists(&t.mgr(), &t.direct(), "/home/user").await.unwrap());
}

#[tokio::test]
async fn proxy_command_unsupported() {
    let t = T::new();
    t.env
        .write_config("Host test\n  HostName 127.0.0.1\n  ProxyCommand ssh -W %h:%p bastion\n");
    let mgr = t.mgr();
    let e = exists(&mgr, &t.loc(), "/").await.unwrap_err();
    assert_eq!(e, RemoteError::ProxyCommandUnsupported("test".into()));
    assert_eq!(
        e.to_string(),
        "ライブラリ版の SSH は ProxyCommand に対応していません: test"
    );
    assert_eq!(t.connections(), 0);
    // ProxyCommand none は無いのと同じ
    t.env
        .write_config(&format!("{}  ProxyCommand none\n", t.env.default_config()));
    assert!(exists(&mgr, &t.loc(), "/home/user").await.unwrap());
}

#[tokio::test]
async fn proxy_command_on_jump_hop_unsupported() {
    let t = T::new();
    t.env.write_config(
        "Host test\n  HostName 127.0.0.1\n  ProxyJump hop\nHost hop\n  ProxyCommand x\n",
    );
    let e = exists(&t.mgr(), &t.loc(), "/").await.unwrap_err();
    assert_eq!(e, RemoteError::ProxyCommandUnsupported("hop".into()));
}

#[tokio::test]
async fn bad_proxy_jump_spec_and_bad_port() {
    let t = T::new();
    t.env
        .write_config("Host test\n  HostName 127.0.0.1\n  ProxyJump [::1\n");
    let e = exists(&t.mgr(), &t.loc(), "/").await.unwrap_err();
    assert_eq!(e.to_string(), "ProxyJump の指定が不正です: [::1");
    t.env
        .write_config("Host test\n  HostName 127.0.0.1\n  Port x\n");
    let e = exists(&t.mgr(), &t.loc(), "/").await.unwrap_err();
    assert_eq!(e.to_string(), "~/.ssh/config の Port が不正です: test");
    assert_eq!(t.connections(), 0);
}

#[tokio::test]
async fn unknown_local_user_fails_before_connecting() {
    let t = T::new();
    t.env.write_config(&format!(
        "Host test\n  HostName 127.0.0.1\n  Port {}\n",
        t.env.port()
    ));
    let mut o = RemoteOptions::new(Os::current(), t.env.env()); // USER 無し
    o.use_agent = false;
    let mgr = t.mgr_with(o, true);
    let e = exists(&mgr, &t.loc(), "/").await.unwrap_err();
    assert_eq!(e, RemoteError::UserUnknown("test".into()));
    assert_eq!(
        e.to_string(),
        "ユーザー名を決められません。場所に user@ を書くか、~/.ssh/config に User を書いてください: test"
    );
    assert_eq!(t.connections(), 0);
}

// ---- ProxyJump ----

/// 踏み台 (転送を許し、この環境のクライアントの鍵を許す) を作り、この環境の known_hosts に足す。
fn make_jump(t: &T, trust: bool) -> SftpEnv {
    let jump = SftpEnv::new();
    {
        let k = jump.knobs();
        let mut k = k.lock().unwrap();
        k.allow_forward = true;
        k.authorized.push(t.env.client_key().public_key().clone());
    }
    if trust {
        t.env.trust_server(&jump);
    }
    jump
}

fn jump_config(t: &T, jump: &SftpEnv) {
    let key = t.env.client_key_path().display();
    t.env.write_config(&format!(
        "Host jump\n  HostName 127.0.0.1\n  Port {jp}\n  User user\n  IdentityFile {key}\nHost target\n  HostName 127.0.0.1\n  Port {tp}\n  User user\n  IdentityFile {key}\n  ProxyJump jump\n",
        jp = jump.port(),
        tp = t.env.port()
    ));
}

fn target_loc() -> RemoteLocation {
    RemoteLocation::new(None, "target", None, "/home/user").unwrap()
}

#[tokio::test]
async fn proxy_jump() {
    let t = T::new();
    let jump = make_jump(&t, true);
    jump_config(&t, &jump);
    let mgr = t.mgr();
    write(&mgr, &target_loc(), "/home/user/via.txt", "through jump\n").await;
    assert_eq!(
        read(&mgr, &target_loc(), "/home/user/via.txt").await,
        "through jump\n"
    );
    assert_eq!(
        std::fs::read_to_string(t.env.local_path("/home/user/via.txt")).unwrap(),
        "through jump\n"
    );
    let jk = jump.knobs();
    {
        let jk = jk.lock().unwrap();
        assert_eq!((jk.connections, jk.forwards), (1, 1));
    }
    assert_eq!(t.connections(), 1);
    assert!(t.joined_logs().contains("踏み台に接続: user@127.0.0.1:"));
    mgr.close_all().await;
    assert_eq!(mgr.pool_len(), 0);
}

#[tokio::test]
async fn proxy_jump_inline_user_port_and_chain() {
    let t = T::new();
    let jump = make_jump(&t, true);
    let key = t.env.client_key_path().display();
    t.env.write_config(&format!(
        "Host target\n  HostName 127.0.0.1\n  Port {tp}\n  User user\n  IdentityFile {key}\n  ProxyJump user@127.0.0.1:{jp},user@127.0.0.1:{jp}\nHost 127.0.0.1\n  IdentityFile {key}\n",
        jp = jump.port(),
        tp = t.env.port()
    ));
    let mgr = t.mgr();
    std::fs::write(t.env.local_path("/home/user/c.txt"), "chain\n").unwrap();
    assert_eq!(
        read(&mgr, &target_loc(), "/home/user/c.txt").await,
        "chain\n"
    );
    let jk = jump.knobs();
    let jk = jk.lock().unwrap();
    assert_eq!((jk.connections, jk.forwards), (2, 2)); // 1 段目 → 2 段目、2 段目 → 目的地
    assert_eq!(t.connections(), 1);
}

#[tokio::test]
async fn proxy_jump_unknown_hop_key_asks() {
    let t = T::new();
    let jump = make_jump(&t, false); // 踏み台の鍵は known_hosts に無い
    jump_config(&t, &jump);
    t.p.set_confirm(true);
    let mgr = t.mgr();
    assert!(exists(&mgr, &target_loc(), "/home/user").await.unwrap());
    let calls = t.p.confirms();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, format!("[127.0.0.1]:{}", jump.port()));
    let text = std::fs::read_to_string(t.dedicated()).unwrap();
    assert!(text.contains(&format!("[127.0.0.1]:{}", jump.port())));
    assert!(
        !std::fs::read_to_string(t.env.known_hosts_path())
            .unwrap()
            .contains(&format!("[127.0.0.1]:{}", jump.port()))
    );
}

#[tokio::test]
async fn proxy_jump_forward_refused() {
    let t = T::new();
    let jump = make_jump(&t, true);
    jump.knobs().lock().unwrap().allow_forward = false;
    jump_config(&t, &jump);
    let e = exists(&t.mgr(), &target_loc(), "/").await.unwrap_err();
    assert!(
        e.to_string().starts_with("踏み台から user@127.0.0.1:"),
        "{e}"
    );
    assert_eq!(t.connections(), 0);
}

// ---- 接続の管理 ----

#[tokio::test]
async fn connection_reuse() {
    let t = T::new();
    let mgr = t.mgr();
    let loc = t.loc();
    exists(&mgr, &loc, "/home/user").await.unwrap();
    exists(&mgr, &loc, "/home/user/x").await.unwrap();
    exists(&mgr, &loc, "/").await.unwrap();
    assert_eq!(t.connections(), 1);
    assert_eq!(mgr.pool_len(), 1);
    assert_eq!(mgr.connects(&loc), 1);
}

#[test]
fn pool_keyed_by_host_user_port() {
    let l = |u: Option<&str>, h: &str, p: Option<u16>| {
        RemoteLocation::new(u.map(Into::into), h, p, "/a").unwrap()
    };
    let k = RemoteManager::key;
    assert_eq!(k(&l(Some("u"), "H", Some(22))), k(&l(Some("u"), "h", None)));
    assert_ne!(
        k(&l(Some("v"), "h", Some(22))),
        k(&l(Some("u"), "h", Some(22)))
    );
    assert_ne!(
        k(&l(Some("u"), "h", Some(2222))),
        k(&l(Some("u"), "h", None))
    );
    assert_ne!(k(&l(None, "h", None)), k(&l(Some("u"), "h", None)));
    let t = T::new();
    let mgr = t.mgr_noprompt();
    let a = mgr.slot(&l(Some("u"), "H", Some(22)));
    assert!(Arc::ptr_eq(&a, &mgr.slot(&l(Some("u"), "h", None))));
    assert!(!Arc::ptr_eq(&a, &mgr.slot(&l(Some("v"), "h", None))));
    assert!(!Arc::ptr_eq(&a, &mgr.slot(&l(Some("u"), "h", Some(2222)))));
    assert_eq!(mgr.pool_len(), 3);
}

#[tokio::test]
async fn reconnect_once_after_server_drops_connection() {
    let t = T::new();
    let mgr = t.mgr();
    let loc = t.loc();
    write(&mgr, &loc, "/home/user/a.txt", "one\n").await;
    t.env.drop_connections();
    write(&mgr, &loc, "/home/user/a.txt", "two\n").await; // 切れていても、操作は成功する
    assert_eq!(
        std::fs::read_to_string(t.env.local_path("/home/user/a.txt")).unwrap(),
        "two\n"
    );
    assert_eq!(t.connections(), 2);
    assert_eq!(mgr.connects(&loc), 2);
    // 次の操作は新しい接続を使い回す
    assert_eq!(read(&mgr, &loc, "/home/user/a.txt").await, "two\n");
    assert_eq!(t.connections(), 2);
    assert!(t.joined_logs().contains("再接続"));
}

#[tokio::test]
async fn reconnect_gives_up_when_server_gone() {
    let t = T::new();
    let mgr = t.mgr();
    let loc = t.loc();
    exists(&mgr, &loc, "/home/user").await.unwrap();
    // 繋ぎ直す先を、待ち受けていないポートにする。ポートは listen しないソケットで持ち続ける
    // (手放すと、並行して動く別のテストのサーバーが同じポートで待ち受けることがある)
    let reserved = tokio::net::TcpSocket::new_v4().unwrap();
    reserved.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let dead = reserved.local_addr().unwrap().port();
    t.env.write_config(&format!(
        "Host test\n  HostName 127.0.0.1\n  Port {dead}\n  User user\n"
    ));
    t.env.drop_connections();
    let e = exists(&mgr, &loc, "/home/user").await.unwrap_err();
    assert!(matches!(e, RemoteError::ConnectError(_)), "{e:?}");
    assert!(e.to_string().contains("に接続できません"));
    // サーバーが戻れば (config を戻せば)、次の操作で使える
    t.env.write_config(&t.env.default_config());
    assert!(exists(&mgr, &loc, "/home/user").await.unwrap());
}

#[tokio::test]
async fn retry_happens_only_once() {
    // 操作の中で接続が切れ続けるとき、2 回目の失敗は ConnectError (接続が切れました) になる。
    let t = T::new();
    let mgr = t.mgr();
    let loc = t.loc();
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let n2 = n.clone();
    let e = mgr
        .call(&loc, "x", move |_c| {
            n2.fetch_add(1, Ordering::SeqCst);
            async { Err::<(), _>(CallError::Sftp(SftpError::IO("gone".into()))) }
        })
        .await
        .unwrap_err();
    assert_eq!(n.load(Ordering::SeqCst), 2);
    assert_eq!(
        e,
        RemoteError::ConnectError("接続が切れました: test".into())
    );
    assert_eq!(t.connections(), 2);
    // RemoteError は再実行しない
    let n3 = n.clone();
    let e = mgr
        .call(&loc, "x", move |_c| {
            n3.fetch_add(1, Ordering::SeqCst);
            async {
                Err::<(), _>(CallError::Remote(RemoteError::TooLarge {
                    size: 30 * 1024 * 1024,
                    limit: MAX_READ_BYTES,
                }))
            }
        })
        .await
        .unwrap_err();
    assert_eq!(n.load(Ordering::SeqCst), 3);
    assert_eq!(
        e.to_string(),
        "ファイルが大きすぎるため開けません (30.0 MB。上限は 20 MB)"
    );
}

#[tokio::test]
async fn sftp_status_errors_are_mapped() {
    let t = T::new();
    let mgr = t.mgr();
    let loc = RemoteLocation::new(None, "test", None, "/home/user/missing.txt").unwrap();
    let e = mgr
        .call(&loc, "read", |c| async move {
            Ok::<_, CallError>(c.sftp.read("/home/user/missing.txt").await?)
        })
        .await
        .unwrap_err();
    assert_eq!(e, RemoteError::NotFound("/home/user/missing.txt".into()));
    assert_eq!(e.to_string(), "見つかりません: /home/user/missing.txt");
    assert_eq!(t.connections(), 1);
}

#[tokio::test]
async fn close_all_and_use_after() {
    let t = T::new();
    let mgr = t.mgr();
    let loc = t.loc();
    exists(&mgr, &loc, "/home/user").await.unwrap();
    mgr.close_all().await;
    assert_eq!(mgr.pool_len(), 0);
    assert!(exists(&mgr, &loc, "/home/user").await.unwrap()); // 閉じた後に呼んでも、新しい接続で動く
    assert_eq!(t.connections(), 2);
}

#[tokio::test]
async fn disconnect_closes_and_next_call_reconnects() {
    let t = T::new();
    let mgr = t.mgr();
    let loc = t.loc();
    exists(&mgr, &loc, "/home/user").await.unwrap();
    mgr.disconnect(&loc);
    assert_eq!(mgr.pool_len(), 0);
    assert!(exists(&mgr, &loc, "/home/user").await.unwrap());
    assert_eq!(t.connections(), 2);
}

#[tokio::test]
async fn disconnect_while_connecting_leaves_no_connection() {
    let t = T::new();
    t.env.clear_known_hosts();
    t.p.set_confirm(true);
    *t.p.confirm_delay.lock().unwrap() = Duration::from_millis(200);
    let mgr = t.mgr();
    let loc = t.loc();
    // ホスト鍵の確認の最中 (接続の途中) に取り消される
    let (m, l) = (mgr.clone(), loc.clone());
    *t.p.on_confirm.lock().unwrap() = Some(Box::new(move || m.disconnect(&l)));
    let e = exists(&mgr, &loc, "/home/user").await.unwrap_err();
    assert_eq!(
        e,
        RemoteError::ConnectError("接続を閉じました: test".into())
    );
    assert_eq!(mgr.pool_len(), 0);
    // 承認する前に取り消したので、known_hosts は増えない
    assert_eq!(
        std::fs::read_to_string(t.env.known_hosts_path()).unwrap(),
        ""
    );
    // 次の呼び出しは、新しく接続できる
    *t.p.on_confirm.lock().unwrap() = None;
    *t.p.confirm_delay.lock().unwrap() = Duration::ZERO;
    assert!(exists(&mgr, &loc, "/home/user").await.unwrap());
}

#[tokio::test]
async fn abort_connecting_only_touches_unestablished() {
    let t = T::new();
    let mgr = t.mgr();
    let loc = t.loc();
    assert!(!mgr.abort_connecting(&loc)); // 何も無い
    exists(&mgr, &loc, "/home/user").await.unwrap();
    assert!(!mgr.abort_connecting(&loc)); // 確立済みの接続は閉じない
    assert_eq!(mgr.pool_len(), 1);
    assert!(exists(&mgr, &loc, "/home/user").await.unwrap());
    assert_eq!(t.connections(), 1);
    // 接続の最中
    t.env.clear_known_hosts();
    t.env.write_config(&t.env.default_config());
    let t2 = T::new();
    t2.env.clear_known_hosts();
    t2.p.set_confirm(true);
    *t2.p.confirm_delay.lock().unwrap() = Duration::from_millis(200);
    let mgr2 = t2.mgr();
    let loc2 = t2.loc();
    let (m, l) = (mgr2.clone(), loc2.clone());
    let aborted = Arc::new(Mutex::new(None));
    let a2 = aborted.clone();
    *t2.p.on_confirm.lock().unwrap() = Some(Box::new(move || {
        *a2.lock().unwrap() = Some(m.abort_connecting(&l));
    }));
    let e = exists(&mgr2, &loc2, "/home/user").await.unwrap_err();
    assert_eq!(*aborted.lock().unwrap(), Some(true));
    assert!(matches!(e, RemoteError::ConnectError(_)));
    assert_eq!(mgr2.pool_len(), 0);
}

#[tokio::test]
async fn dropping_the_call_future_cancels_cleanly() {
    // C-g: 呼び出しの future を捨てても、次の呼び出しは動く。
    let t = T::new();
    t.env.clear_known_hosts();
    t.p.set_confirm(true);
    *t.p.confirm_delay.lock().unwrap() = Duration::from_secs(30);
    let mgr = t.mgr();
    let loc = t.loc();
    let r =
        tokio::time::timeout(Duration::from_millis(300), exists(&mgr, &loc, "/home/user")).await;
    assert!(r.is_err()); // 確認の返事を待っている最中に打ち切った
    *t.p.confirm_delay.lock().unwrap() = Duration::ZERO;
    assert!(exists(&mgr, &loc, "/home/user").await.unwrap());
}

// ---- 時間の制限 ----

#[tokio::test]
async fn silent_server_times_out_on_connect() {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let _hold = tokio::spawn(async move {
        let mut socks = Vec::new();
        while let Ok((s, _)) = l.accept().await {
            socks.push(s); // 何も送らず、握っておく
        }
    });
    let t = T::new();
    let mut o = t.opts();
    o.connect_timeout = Duration::from_millis(400);
    let mgr = t.mgr_with(o, true);
    let loc = RemoteLocation::new(Some("user".into()), "127.0.0.1", Some(port), "/").unwrap();
    let start = Instant::now();
    let e = exists(&mgr, &loc, "/").await.unwrap_err();
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(
        e,
        RemoteError::ConnectError(format!("user@127.0.0.1:{port} に接続できません (時間切れ)"))
    );
}

#[tokio::test]
async fn waiting_for_host_key_confirmation_does_not_count_against_timeout() {
    let t = T::new();
    t.env.clear_known_hosts();
    t.p.set_confirm(true);
    *t.p.confirm_delay.lock().unwrap() = Duration::from_millis(900);
    let mut o = t.opts();
    o.connect_timeout = Duration::from_millis(500);
    let mgr = t.mgr_with(o, true);
    assert!(exists(&mgr, &t.loc(), "/home/user").await.unwrap());
}

#[tokio::test]
async fn operation_timeout_closes_the_connection() {
    let t = T::new();
    let mut o = t.opts();
    o.op_timeout = Duration::from_secs(1);
    let mgr = t.mgr_with(o, true);
    let loc = t.loc();
    exists(&mgr, &loc, "/home/user").await.unwrap();
    t.env.knobs().lock().unwrap().delay_once = Some(Duration::from_secs(3));
    let e = exists(&mgr, &loc, "/home/user").await.unwrap_err();
    assert_eq!(e, RemoteError::OperationTimeout("exists".into()));
    assert_eq!(e.to_string(), "サーバーの応答がありません (30 秒): exists");
    assert!(t.joined_logs().contains("時間切れ: test exists"));
    // 接続は閉じられ、次の操作は張り直す
    assert!(exists(&mgr, &loc, "/home/user").await.unwrap());
    assert_eq!(t.connections(), 2);
}

// ---- ログ ----

#[tokio::test]
async fn logger_never_gets_secrets_or_contents() {
    let t = T::new();
    t.config_without_key();
    t.remove_client_key();
    t.p.answers(&[Some("wrong-password-xyz"), Some(PASSWORD), Some(PASSWORD)]);
    let mgr = t.mgr();
    let loc = t.loc();
    write(&mgr, &loc, "/home/user/a.txt", "TOP-SECRET-CONTENT\n").await;
    t.env.drop_connections();
    assert_eq!(
        read(&mgr, &loc, "/home/user/a.txt").await,
        "TOP-SECRET-CONTENT\n"
    );
    let joined = t.joined_logs();
    assert!(
        joined.contains("接続") && joined.contains("再接続") && joined.contains("user@127.0.0.1")
    );
    assert!(!joined.contains(PASSWORD) && !joined.contains("wrong-password-xyz"));
    assert!(!joined.contains("TOP-SECRET-CONTENT"));
}

#[tokio::test]
async fn logger_never_gets_passphrases() {
    let t = T::new();
    let key = t.env.write_encrypted_key("enc_key", "very-secret-phrase");
    encrypted_key_config(&t, &key);
    t.p.answers(&[Some("bad-phrase-abc"), Some("very-secret-phrase")]);
    exists(&t.mgr(), &t.loc(), "/home/user").await.unwrap();
    let joined = t.joined_logs();
    assert!(!joined.contains("very-secret-phrase") && !joined.contains("bad-phrase-abc"));
}

#[test]
fn is_dead_classification() {
    use super::is_dead;
    use russh_sftp::client::error::Error as E;
    assert!(is_dead(&E::IO("broken pipe".into())));
    assert!(is_dead(&E::UnexpectedPacket));
    assert!(is_dead(&E::UnexpectedBehavior("session closed".into())));
    assert!(is_dead(&E::UnexpectedBehavior("sender dropped".into())));
    assert!(is_dead(&E::UnexpectedBehavior("SendError: x".into())));
    assert!(is_dead(&E::UnexpectedBehavior("RecvError: x".into())));
    // realpath が名前を返さない、などのサーバーの返事の異常は、接続を捨てない
    assert!(!is_dead(&E::UnexpectedBehavior("no file".into())));
    assert!(!is_dead(&E::UnexpectedBehavior(
        "Packet Some(3) for unknown recipient".into()
    )));
    assert!(!is_dead(&E::Timeout));
}

// ---- rviewer で足した試験 ----

#[tokio::test]
async fn known_hosts_are_read_from_both_files() {
    let t = T::new();
    // ~/.ssh/known_hosts を空にし、専用の方に信頼済みの鍵を置く
    t.env.clear_known_hosts();
    std::fs::create_dir_all(t.dedicated().parent().unwrap()).unwrap();
    std::fs::write(
        t.dedicated(),
        format!("{}\n", t.env.known_hosts_line(&t.env.host_public_key())),
    )
    .unwrap();
    // 確認の手段が無くても通る (どちらかのファイルにあれば既知)
    assert!(
        exists(&t.mgr_noprompt(), &t.loc(), "/home/user")
            .await
            .unwrap()
    );
    // どちらかのファイルに正しい鍵があれば既知 (OpenSSH と同じ)。もう一方に別の鍵があってもよい
    t.env.trust();
    let other = testkit::SftpEnv::new();
    std::fs::write(
        t.dedicated(),
        format!("{}\n", t.env.known_hosts_line(&other.host_public_key())),
    )
    .unwrap();
    assert!(
        exists(&t.mgr_noprompt(), &t.loc(), "/home/user")
            .await
            .unwrap()
    );
    // 正しい鍵がどちらにも無ければ、不一致で拒否する
    t.env.clear_known_hosts();
    let e = exists(&t.mgr_noprompt(), &t.loc(), "/").await.unwrap_err();
    assert!(matches!(e, RemoteError::HostKeyMismatch { .. }), "{e:?}");
}

#[tokio::test]
async fn passphrase_is_skipped_when_prompter_declines() {
    let t = T::new();
    let key = t.env.write_encrypted_key("enc_key", "pw");
    encrypted_key_config(&t, &key);
    // パスフレーズは答えず (None)、パスワードで入る
    t.p.answers(&[None, Some(PASSWORD)]);
    assert!(exists(&t.mgr(), &t.loc(), "/home/user").await.unwrap());
    assert_eq!(
        t.p.kinds(),
        vec![SecretKind::Passphrase, SecretKind::Password]
    );
}

#[test]
fn needs_proxy_command_cases() {
    let t = T::new();
    let env = t.env.env();
    let check = |cfg: &str, host: &str| {
        t.env.write_config(cfg);
        needs_proxy_command(Os::current(), &env, host, None, None)
    };
    assert!(!check("Host a\n  HostName x\n", "a"));
    assert!(check("Host a\n  ProxyCommand nc %h %p\n", "a"));
    assert!(!check("Host a\n  ProxyCommand none\n", "a"));
    assert!(!check("Host a\n  ProxyJump b\nHost b\n  HostName y\n", "a"));
    assert!(check(
        "Host a\n  ProxyJump b\nHost b\n  ProxyCommand x\n",
        "a"
    ));
    // 読めない config、ホストが config に無い: false (ライブラリ版が扱う)
    assert!(!check("Host *\n  Port x\n", "a"));
    assert!(!check("Host a\n", "zzz"));
    std::fs::remove_file(t.env.ssh_dir().join("config")).unwrap();
    assert!(!needs_proxy_command(Os::current(), &env, "a", None, None));
}

#[test]
fn location_validation() {
    assert!(RemoteLocation::new(None, "h", None, "/").is_ok());
    for bad in ["", "-oProxyCommand=x", "a b", "a\nb"] {
        assert!(
            RemoteLocation::new(None, bad, None, "/").is_err(),
            "{bad:?}"
        );
    }
    assert!(RemoteLocation::new(Some("-u".into()), "h", None, "/").is_err());
    assert!(RemoteLocation::new(None, "h", Some(0), "/").is_err());
}
