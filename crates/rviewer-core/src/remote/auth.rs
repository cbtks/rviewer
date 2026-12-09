//! (コピー元: rmemo の crates/memo-core/src/remote/auth.rs、コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07。rviewer 用に削ったり直したりしてある)
//!
//! 認証 (元の `_authenticate`)。順は次のとおり。
//!
//! 1. none
//! 2. ssh-agent の鍵 (署名に失敗して接続が壊れたら、その鍵を除いて繋ぎ直す)
//! 3. 暗号化されていない鍵ファイル (`IdentityFile`、無ければ `id_ed25519`、`id_ecdsa`、`id_rsa`、`id_dsa`)
//! 4. 暗号化された鍵 (パスフレーズを最大 3 回)
//! 5. パスワード (最大 3 回)
//!
//! 秘密の値は保存せず、ログにも出さない。

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use russh::MethodKind;
use russh::client::AuthResult;
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{Error as KeyError, HashAlg, PrivateKey, PrivateKeyWithHashAlg, load_secret_key};

use super::connect::{Handle, label};
use super::hostkey::fingerprint_sha256;
use super::{Ctx, MAX_SECRET_TRIES, RemoteError, SecretKind};
use crate::sshconfig::ResolvedTarget;

const DEFAULT_KEY_NAMES: [&str; 4] = ["id_ed25519", "id_ecdsa", "id_rsa", "id_dsa"];

pub(crate) enum AuthFail {
    Remote(RemoteError),
    /// エージェントの鍵で署名できず、接続が壊れた (指紋)。呼び出し元がその鍵を除いて繋ぎ直す。
    AgentKeyFailed(String),
}

impl From<RemoteError> for AuthFail {
    fn from(e: RemoteError) -> Self {
        AuthFail::Remote(e)
    }
}

fn key_candidates(ctx: &Ctx, tgt: &ResolvedTarget) -> Vec<PathBuf> {
    let files: Vec<PathBuf> = if tgt.identity_files.is_empty() {
        let dir = ctx.ssh_dir();
        DEFAULT_KEY_NAMES.iter().map(|n| dir.join(n)).collect()
    } else {
        tgt.identity_files.clone()
    };
    files.into_iter().filter(|p| p.is_file()).collect()
}

pub(crate) enum Loaded {
    Key(Box<PrivateKey>),
    Encrypted,
    Unreadable,
}

pub(crate) fn load_key(path: &PathBuf, passphrase: Option<&str>) -> Loaded {
    match load_secret_key(path, passphrase) {
        Ok(k) => Loaded::Key(Box::new(k)),
        // パスフレーズ無しで、暗号化されていると分かった。PKCS#8 の暗号化は、誤りの種類が違うので、見出しでも見分ける
        // (`BEGIN ENCRYPTED PRIVATE KEY`、`Proc-Type: 4,ENCRYPTED`)。
        Err(e)
            if passphrase.is_none()
                && (matches!(e, KeyError::KeyIsEncrypted) || looks_encrypted(path)) =>
        {
            Loaded::Encrypted
        }
        // パスフレーズ違い: 形式ごとに SshKey(Crypto)、Unpad などになる。どれも「読めない」と扱う。
        Err(_) => Loaded::Unreadable,
    }
}

fn looks_encrypted(path: &PathBuf) -> bool {
    std::fs::read_to_string(path)
        .map(|t| t.contains("BEGIN ENCRYPTED PRIVATE KEY") || t.contains("Proc-Type: 4,ENCRYPTED"))
        .unwrap_or(false)
}

type DynAgent = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

async fn connect_agent(ctx: &Ctx) -> Option<DynAgent> {
    let o = &ctx.opts;
    #[cfg(unix)]
    {
        let path = o
            .agent_path
            .clone()
            .or_else(|| crate::osdep::ssh_auth_sock(&o.env))?;
        match AgentClient::connect_uds(path).await {
            Ok(c) => Some(c.dynamic()),
            Err(e) => {
                ctx.log(&format!("エージェントを使えない: {e}"));
                None
            }
        }
    }
    #[cfg(windows)]
    {
        let path = o
            .agent_path
            .clone()
            .unwrap_or_else(|| PathBuf::from(r"\\.\pipe\openssh-ssh-agent"));
        match AgentClient::connect_named_pipe(path).await {
            Ok(c) => Some(c.dynamic()),
            Err(e) => {
                ctx.log(&format!("エージェントを使えない: {e}"));
                None
            }
        }
    }
}

pub(crate) async fn authenticate(
    ctx: &Ctx,
    h: &mut Handle,
    tgt: &ResolvedTarget,
    skip: &HashSet<String>,
) -> Result<(), AuthFail> {
    let user = tgt.user.as_str();
    let label = label(tgt);
    let to: Duration = ctx.opts.auth_timeout;
    let timed_out = || RemoteError::ConnectError(format!("{label} に接続できません (時間切れ)"));
    let conn_err = |e: russh::Error| {
        RemoteError::ConnectError(format!("{label} との SSH の接続に失敗しました: {e}"))
    };

    // 1. none (サーバーが許す方式も分かる)
    let allowed = match tokio::time::timeout(to, h.authenticate_none(user)).await {
        Err(_) => return Err(timed_out().into()),
        Ok(Err(e)) => return Err(conn_err(e).into()),
        Ok(Ok(AuthResult::Success)) => return Ok(()),
        Ok(Ok(AuthResult::Failure {
            remaining_methods, ..
        })) => {
            if remaining_methods.is_empty() {
                None
            } else {
                Some(remaining_methods)
            }
        }
    };
    let can = |k: MethodKind| allowed.as_ref().is_none_or(|a| a.contains(&k));

    if can(MethodKind::PublicKey) {
        let hash: Option<HashAlg> = tokio::time::timeout(to, h.best_supported_rsa_hash())
            .await
            .ok()
            .and_then(|r| r.ok())
            .flatten()
            .flatten();

        // 2. ssh-agent
        if ctx.opts.use_agent
            && let Some(mut agent) = connect_agent(ctx).await
        {
            {
                let ids = match tokio::time::timeout(to, agent.request_identities()).await {
                    Ok(Ok(ids)) => ids,
                    Ok(Err(e)) => {
                        ctx.log(&format!("エージェントを使えない: {e}"));
                        Vec::new()
                    }
                    Err(_) => {
                        ctx.log("エージェントを使えない: 時間切れ");
                        Vec::new()
                    }
                };
                for id in ids {
                    let AgentIdentity::PublicKey { key, .. } = id else {
                        continue;
                    };
                    let fp = fingerprint_sha256(&key);
                    if skip.contains(&fp) {
                        continue;
                    }
                    let r = tokio::time::timeout(
                        to,
                        h.authenticate_publickey_with(user, key, hash, &mut agent),
                    )
                    .await;
                    match r {
                        Err(_) => return Err(timed_out().into()),
                        Ok(Ok(AuthResult::Success)) => return Ok(()),
                        Ok(Ok(_)) => {}
                        Ok(Err(e)) => {
                            // 署名できない鍵。接続が生きていれば、次の鍵 / 後の方式へ進む。
                            if closed_soon(h).await {
                                return Err(AuthFail::AgentKeyFailed(fp));
                            }
                            ctx.log(&format!("鍵を使えない (エージェント): {e}"));
                        }
                    }
                }
            }
        }

        // 3. 暗号化されていない鍵ファイル
        let mut encrypted = Vec::new();
        for path in key_candidates(ctx, tgt) {
            match load_key(&path, None) {
                Loaded::Encrypted => encrypted.push(path),
                Loaded::Key(k) => {
                    if try_key(ctx, h, user, k, hash, to, &timed_out, &conn_err).await? {
                        return Ok(());
                    }
                }
                Loaded::Unreadable => {}
            }
        }

        // 4. 暗号化された鍵: パスフレーズ
        for path in encrypted {
            let mut key = None;
            let mut skipped = false;
            for attempt in 0..MAX_SECRET_TRIES {
                let Some(pp) = ask(
                    ctx,
                    SecretKind::Passphrase,
                    &format!("{} のパスフレーズ", path.display()),
                    attempt,
                )
                .await?
                else {
                    // パスフレーズを答えられない (rviewer は尋ねない)。この鍵は使わず、次へ進む。
                    skipped = true;
                    break;
                };
                if let Loaded::Key(k) = load_key(&path, Some(pp.as_str())) {
                    key = Some(k);
                    break;
                }
            }
            let Some(key) = key else {
                if skipped {
                    ctx.log(&format!("暗号化された鍵を使わない: {}", path.display()));
                    continue;
                }
                return Err(RemoteError::AuthFailed(format!(
                    "鍵のパスフレーズが違います: {}",
                    path.display()
                ))
                .into());
            };
            if try_key(ctx, h, user, key, hash, to, &timed_out, &conn_err).await? {
                return Ok(());
            }
        }
    }

    // 5. パスワード
    if !can(MethodKind::Password) {
        return Err(RemoteError::AuthFailed(format!(
            "{label}: 鍵で認証できず、パスワード認証も許可されていません"
        ))
        .into());
    }
    if ctx.prompter.is_none() {
        return Err(RemoteError::AuthFailed(format!("{label}: 鍵で認証できませんでした")).into());
    }
    for attempt in 0..MAX_SECRET_TRIES {
        let Some(pw) = ask(
            ctx,
            SecretKind::Password,
            &format!("{label} のパスワード"),
            attempt,
        )
        .await?
        else {
            return Err(RemoteError::AuthCancelled.into());
        };
        // russh は `String` を取る。複製は russh の中に残る (こちらの pw は drop で消える)。
        let r = tokio::time::timeout(to, h.authenticate_password(user, pw.as_str())).await;
        drop(pw);
        match r {
            Err(_) => return Err(timed_out().into()),
            Ok(Err(e)) => return Err(conn_err(e).into()),
            Ok(Ok(AuthResult::Success)) => return Ok(()),
            Ok(Ok(_)) => {}
        }
    }
    Err(RemoteError::AuthFailed(format!("{label}: パスワードが違います")).into())
}

/// 接続が閉じているか。直前の失敗で閉じる途中かもしれないので、少しだけ (最大 100ms) 待つ。
async fn closed_soon(h: &Handle) -> bool {
    for _ in 0..10 {
        if h.is_closed() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    h.is_closed()
}

/// 鍵ファイルの鍵で公開鍵認証を試す。通れば true。
#[allow(clippy::too_many_arguments)]
async fn try_key(
    ctx: &Ctx,
    h: &mut Handle,
    user: &str,
    key: Box<PrivateKey>,
    hash: Option<HashAlg>,
    to: Duration,
    timed_out: &(dyn Fn() -> RemoteError + Sync),
    conn_err: &(dyn Fn(russh::Error) -> RemoteError + Sync),
) -> Result<bool, AuthFail> {
    let k = PrivateKeyWithHashAlg::new(Arc::new(*key), hash);
    match tokio::time::timeout(to, h.authenticate_publickey(user, k)).await {
        Err(_) => Err(timed_out().into()),
        Ok(Ok(r)) => Ok(r.success()),
        Ok(Err(e)) => {
            if closed_soon(h).await {
                // 接続が切れていて続けられない。
                return Err(conn_err(e).into());
            }
            ctx.log(&format!("鍵を使えない: {e}"));
            Ok(false)
        }
    }
}

/// 秘密を尋ねる。`None` は取り消し。
async fn ask(
    ctx: &Ctx,
    kind: SecretKind,
    prompt: &str,
    attempt: usize,
) -> Result<Option<super::Secret>, AuthFail> {
    match &ctx.prompter {
        None => Ok(None),
        Some(p) => Ok(p.ask_secret(kind, prompt, attempt).await),
    }
}
