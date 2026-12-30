//! 外部コマンド (ssh / git など) の実行。
//!
//! - 標準入力は null (バイト列を渡すのは `run_with_input` だけ)。端末で入力させない。
//! - Windows ではコンソール窓を出さない (`CREATE_NO_WINDOW`)。
//! - 失敗は日本語のメッセージを持つ `BackendError`。利用者の操作が要る失敗は `Interaction`。
//!   両方を 1 つの `Result` で返したい層 (backends / remote / model) は `Failure` を使う。

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fmt;
use std::io::{self, Read, Write};
use std::process::{Command, ExitStatus, Stdio};
use std::thread;
use std::time::Duration;

use wait_timeout::ChildExt;

/// ssh / git の 1 回の実行に許す時間の既定。
pub const TIMEOUT: Duration = Duration::from_secs(120);

/// Windows の `CREATE_NO_WINDOW`。
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Windows の `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`。
#[cfg(windows)]
const DETACHED_FLAGS: u32 = 0x0000_0008 | 0x0000_0200;

/// 外部コマンドやバックエンドの失敗。メッセージは利用者にそのまま見せる日本語。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendError(pub String);

impl BackendError {
    pub fn new(msg: impl Into<String>) -> Self {
        BackendError(msg.into())
    }
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BackendError {}

/// 利用者の操作 (パスワード入力、ホスト鍵の確認) が要る。UI が尋ねてから同じ処理をやり直す。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Interaction {
    /// パスワードが要る。`retry` は、前に入れたパスワードが通らなかったとき true。
    NeedPassword { retry: bool },
    /// 未知のホスト鍵。`fingerprint` は `SHA256:<base64>`。
    UnknownHostKey {
        host: String,
        key_type: String,
        fingerprint: String,
    },
}

impl fmt::Display for Interaction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Interaction::NeedPassword { retry: false } => f.write_str("パスワードが必要です"),
            Interaction::NeedPassword { retry: true } => {
                f.write_str("パスワードが違います。もう一度入力してください")
            }
            Interaction::UnknownHostKey {
                host,
                key_type,
                fingerprint,
            } => write!(f, "未知のホスト鍵です: {host} ({key_type} {fingerprint})"),
        }
    }
}

impl std::error::Error for Interaction {}

/// バックエンドの操作が返す失敗。`BackendError` と `Interaction` をまとめる。
/// `?` で両方から変換できる。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Backend(BackendError),
    Interaction(Interaction),
}

impl From<BackendError> for Failure {
    fn from(e: BackendError) -> Self {
        Failure::Backend(e)
    }
}

impl From<Interaction> for Failure {
    fn from(e: Interaction) -> Self {
        Failure::Interaction(e)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Backend(e) => e.fmt(f),
            Failure::Interaction(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Failure {}

/// 外部コマンドを起動できなかったときの `BackendError`。
fn spawn_error(name: &str, e: &io::Error) -> BackendError {
    if e.kind() == io::ErrorKind::NotFound {
        BackendError(format!("コマンドが見つかりません: {name}"))
    } else {
        BackendError(format!("コマンドを実行できません: {name}: {e}"))
    }
}

fn build<S: AsRef<OsStr>>(
    args: &[S],
    env: Option<&HashMap<String, String>>,
) -> Result<Command, BackendError> {
    let (prog, rest) = args
        .split_first()
        .ok_or_else(|| BackendError::new("コマンドが空です"))?;
    let mut cmd = Command::new(prog);
    cmd.args(rest).stdin(Stdio::null());
    if let Some(env) = env {
        cmd.env_clear().envs(env);
    }
    Ok(cmd)
}

fn drain(mut r: impl Read + Send + 'static) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = r.read_to_end(&mut buf);
        buf
    })
}

/// [`run_with_input`] の結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// 終了コード。シグナルで終わったときは None。
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// 子を起動し、終了を待って、終了の状態と出力を返す。`input` があれば標準入力に渡して閉じる。
/// 子が読まずに終わっても失敗にしない。
fn capture<S: AsRef<OsStr>>(
    args: &[S],
    env: Option<&HashMap<String, String>>,
    input: Option<&[u8]>,
    timeout: Duration,
) -> Result<(ExitStatus, Vec<u8>, Vec<u8>), BackendError> {
    let mut cmd = build(args, env)?;
    let name = args[0].as_ref().to_string_lossy().into_owned();
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    if input.is_some() {
        cmd.stdin(Stdio::piped());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| spawn_error(&name, &e))?;
    // パイプが満杯で子が止まらないよう、別スレッドで読み書きする。
    let out = drain(child.stdout.take().expect("piped"));
    let err = drain(child.stderr.take().expect("piped"));
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        let input = input.to_vec();
        // 読まれないまま終わると書き込みは失敗する。孫がパイプを握ると終わらないので、待たない。
        thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }
    let status = match child.wait_timeout(timeout) {
        Ok(Some(s)) => s,
        Ok(None) => {
            let _ = child.kill();
            let _ = child.wait();
            // 孫がパイプを握ったままだと読み取りが終わらないので、待たずに手放す。
            let head: Vec<String> = args
                .iter()
                .take(3)
                .map(|a| a.as_ref().to_string_lossy().into_owned())
                .collect();
            return Err(BackendError(format!(
                "時間切れ ({} 秒): {} ...",
                timeout.as_secs(),
                head.join(" ")
            )));
        }
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(BackendError(format!("コマンドを待てません: {name}: {e}")));
        }
    };
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    Ok((status, stdout, stderr))
}

/// コマンドを実行して標準出力を返す。
///
/// `env` が `Some` なら、その環境変数だけを子に渡す (親の環境は引き継がない)。`None` なら引き継ぐ。
/// `timeout` を過ぎたら子を kill して `BackendError`。終了コードが 0 でなければ、
/// `<コマンド名> が失敗しました (終了コード N): <標準エラー>` の `BackendError` (標準エラーが空なら前置きだけ)。
pub fn run<S: AsRef<OsStr>>(
    args: &[S],
    env: Option<&HashMap<String, String>>,
    timeout: Duration,
) -> Result<Vec<u8>, BackendError> {
    let (status, stdout, stderr) = capture(args, env, None, timeout)?;
    if !status.success() {
        let name = args[0].as_ref().to_string_lossy().into_owned();
        // 例: `git が失敗しました (終了コード 128): fatal: ...`。stderr が空なら前置きだけ。
        let base = std::path::Path::new(&name)
            .file_name()
            .map_or_else(|| name.clone(), |n| n.to_string_lossy().into_owned());
        let how = match status.code() {
            Some(c) => format!("終了コード {c}"),
            None => "シグナルで終了".to_owned(),
        };
        let head = format!("{base} が失敗しました ({how})");
        let msg = String::from_utf8_lossy(&stderr).trim().to_owned();
        return Err(BackendError(if msg.is_empty() {
            head
        } else {
            format!("{head}: {msg}")
        }));
    }
    Ok(stdout)
}

/// コマンドを実行し、`input` を標準入力に渡して、終了コードと出力を返す。
///
/// 0 以外の終了も値として返す。`BackendError` は、起動できないときと時間切れだけ。
/// `env`、`timeout`、Windows の窓の扱いは [`run`] と同じ。
pub fn run_with_input<S: AsRef<OsStr>>(
    args: &[S],
    env: Option<&HashMap<String, String>>,
    input: &[u8],
    timeout: Duration,
) -> Result<Output, BackendError> {
    let (status, stdout, stderr) = capture(args, env, Some(input), timeout)?;
    Ok(Output {
        code: status.code(),
        stdout,
        stderr,
    })
}

/// 外部プロセスを、rviewer から切り離して起動する (待たない)。
/// Linux は新しいセッション (`setsid`)、Windows は `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`。
/// 標準入出力は null。`env` の扱いは `run` と同じ。
pub fn spawn_detached<S: AsRef<OsStr>>(
    args: &[S],
    env: Option<&HashMap<String, String>>,
) -> Result<(), BackendError> {
    let mut cmd = build(args, env)?;
    let name = args[0].as_ref().to_string_lossy().into_owned();
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: fork 後 exec 前に呼ぶのは async-signal-safe な setsid だけ。
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(DETACHED_FLAGS);
    }
    let mut child = cmd.spawn().map_err(|e| spawn_error(&name, &e))?;
    // 終了したあとのゾンビを残さないよう、別スレッドで回収する。
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::time::Instant;

    #[cfg(unix)]
    fn sh(script: &str) -> Vec<String> {
        vec!["sh".to_owned(), "-c".to_owned(), script.to_owned()]
    }

    #[test]
    fn run_missing_command() {
        let e = run(&["rviewer-no-such-command-xyz"], None, TIMEOUT).unwrap_err();
        assert_eq!(e.0, "コマンドが見つかりません: rviewer-no-such-command-xyz");
    }

    #[test]
    fn run_empty_args() {
        let e = run::<&str>(&[], None, TIMEOUT).unwrap_err();
        assert_eq!(e.0, "コマンドが空です");
    }

    #[cfg(unix)]
    #[test]
    fn run_returns_stdout() {
        let out = run(&sh("printf hello"), None, TIMEOUT).unwrap();
        assert_eq!(out, b"hello");
    }

    #[cfg(unix)]
    #[test]
    fn run_nonzero_uses_stderr() {
        let e = run(&sh("echo boom >&2; exit 3"), None, TIMEOUT).unwrap_err();
        assert_eq!(e.0, "sh が失敗しました (終了コード 3): boom");
    }

    #[cfg(unix)]
    #[test]
    fn run_nonzero_without_stderr_uses_exit_code() {
        let e = run(&sh("exit 3"), None, TIMEOUT).unwrap_err();
        assert_eq!(e.0, "sh が失敗しました (終了コード 3)");
    }

    #[cfg(unix)]
    #[test]
    fn run_timeout_kills_child() {
        let t = Instant::now();
        let e = run(&sh("sleep 30"), None, Duration::from_millis(200)).unwrap_err();
        assert!(
            e.0.starts_with("時間切れ (0 秒): sh -c sleep 30"),
            "{}",
            e.0
        );
        assert!(t.elapsed() < Duration::from_secs(10));
    }

    #[cfg(unix)]
    #[test]
    fn run_stdin_is_null() {
        // stdin が null なら cat はすぐ終わる (端末や親の stdin を待たない)
        let out = run(&["cat"], None, Duration::from_secs(10)).unwrap();
        assert!(out.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn run_env_replaces_environment() {
        let mut env = HashMap::new();
        env.insert("FOO".to_owned(), "bar".to_owned());
        let out = run(
            &sh("printf %s \"$FOO-${HOME:-nohome}\""),
            Some(&env),
            TIMEOUT,
        )
        .unwrap();
        assert_eq!(out, b"bar-nohome");
    }

    #[cfg(unix)]
    #[test]
    fn run_large_output_does_not_deadlock() {
        let out = run(&sh("head -c 1000000 /dev/zero"), None, TIMEOUT).unwrap();
        assert_eq!(out.len(), 1_000_000);
    }

    #[cfg(unix)]
    #[test]
    fn spawn_detached_new_session() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("out");
        let script = format!("ps -o sid= -p $$ > {0}.tmp; mv {0}.tmp {0}", f.display());
        spawn_detached(&sh(&script), None).unwrap();
        for _ in 0..100 {
            if f.exists() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let sid: i32 = std::fs::read_to_string(&f).unwrap().trim().parse().unwrap();
        // 新しいセッションの先頭になるので、sid は子自身の pid で、こちらの sid とは違う
        assert_ne!(sid, unsafe { libc::getsid(0) });
    }

    #[cfg(unix)]
    #[test]
    fn run_with_input_passes_stdin_and_returns_nonzero() {
        let input: Vec<u8> = (0..300_000).map(|i| (i % 251) as u8).collect();
        let out = run_with_input(&sh("cat; echo warn >&2; exit 3"), None, &input, TIMEOUT).unwrap();
        assert_eq!(out.code, Some(3));
        assert!(out.stdout == input);
        assert_eq!(out.stderr, b"warn\n");
    }

    #[cfg(unix)]
    #[test]
    fn run_with_input_ignores_unread_stdin() {
        let input = vec![b'x'; 4_000_000];
        let out = run_with_input(&sh("echo done"), None, &input, TIMEOUT).unwrap();
        assert_eq!((out.code, out.stdout), (Some(0), b"done\n".to_vec()));
    }

    #[cfg(unix)]
    #[test]
    fn run_with_input_reports_signal_as_no_code() {
        let out = run_with_input(&sh("kill -KILL $$"), None, b"", TIMEOUT).unwrap();
        assert_eq!(out.code, None);
    }

    #[cfg(unix)]
    #[test]
    fn run_with_input_timeout() {
        let t = Instant::now();
        let input = vec![0; 1_000_000];
        let e = run_with_input(&sh("sleep 30"), None, &input, Duration::from_millis(200));
        assert!(e.unwrap_err().0.starts_with("時間切れ"));
        assert!(t.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn run_with_input_missing_command() {
        let e = run_with_input(&["rviewer-no-such-command-xyz"], None, b"x", TIMEOUT).unwrap_err();
        assert_eq!(e.0, "コマンドが見つかりません: rviewer-no-such-command-xyz");
    }

    #[test]
    fn spawn_detached_missing_command() {
        let e = spawn_detached(&["rviewer-no-such-command-xyz"], None).unwrap_err();
        assert_eq!(e.0, "コマンドが見つかりません: rviewer-no-such-command-xyz");
    }

    #[test]
    fn failure_from_both() {
        fn f(i: bool) -> Result<(), Failure> {
            if i {
                Err(Interaction::NeedPassword { retry: false })?
            }
            Err(BackendError::new("x"))?
        }
        assert!(matches!(f(true), Err(Failure::Interaction(_))));
        assert_eq!(f(false).unwrap_err().to_string(), "x");
    }
}
