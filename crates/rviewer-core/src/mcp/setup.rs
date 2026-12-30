//! MCP の準備: Claude Code が動くコンピューターで `rv --install` を実行する (issue #46)。
//!
//! 埋め込んだ `rv` を、標準入力で Python に渡す。ローカルは子プロセス、リモートは SSH の exec で、
//! コマンドは固定の 1 行だけ (利用者の入力や設定の値を混ぜない)。成否は終了コードで決め、
//! 失敗の理由は標準エラーから作る。標準出力は使わない。

use std::collections::HashMap;
use std::time::Duration;

use crate::config::{McpPlace, Resource};
use crate::model::OpenContext;
use crate::osdep::Os;
use crate::proc::{Failure, Interaction, run_with_input};
use crate::remote::exec::{self, ExecError};

/// `tools/rv/rv` の中身。
pub(super) const RV: &str = include_str!("../../../../tools/rv/rv");

/// 標準入力の `rv` を読んで実行する、Python の 1 行。引用符 `'` を含めないこと。
macro_rules! bootstrap {
    () => {
        r#"import sys;s=sys.stdin.buffer.read();exec(compile(s,"rv","exec"),{"__name__":"__main__","RV_SOURCE":s})"#
    };
}

/// SSH の接続先で実行するコマンド。
pub(super) const REMOTE_COMMAND: &str = concat!("python3 -I -B -c '", bootstrap!(), "' --install");

/// 失敗の理由の長さの上限 (文字数)。
const REASON_LIMIT: usize = 500;

const HERE: &str = "このコンピューター";
const THERE: &str = "接続先";

/// 準備の結果。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    /// 終わった (失敗なら理由)。`rv.json` を読みに進む。
    Finished(Result<(), String>),
    /// 接続できないか、切れた。時間をおいて、準備からやり直す。
    Retry(String),
    /// パスワードか、ホスト鍵の確認が要る。
    Interaction(Interaction),
    /// 続けても直らない接続の失敗。
    Fatal(String),
}

/// リソース `res` の準備をする。途中でやめるときは、future を捨てる
/// (ローカルの子プロセスは、終わるか時間切れになるまで残る)。
pub(super) async fn run(ctx: &OpenContext, res: &Resource, timeout: Duration) -> Outcome {
    match res.mcp_place {
        Some(McpPlace::Ssh) => remote(ctx, res, timeout).await,
        _ => Outcome::Finished(local(ctx, timeout).await),
    }
}

async fn remote(ctx: &OpenContext, res: &Resource, timeout: Duration) -> Outcome {
    let (_hub, entry, loc) = match ctx.mcp_view(res).connection() {
        Ok(c) => c,
        Err(e) => return Outcome::Fatal(e.0),
    };
    match exec::run(&entry, &loc, REMOTE_COMMAND, RV.as_bytes(), timeout).await {
        Ok(out) => Outcome::Finished(judge(Some(out.code.into()), &out.stderr, THERE, "python3")),
        Err(ExecError::Run(e)) => Outcome::Finished(Err(clean(&e.0))),
        Err(ExecError::Connect(e)) => match e.failure {
            Failure::Interaction(i) => Outcome::Interaction(i),
            Failure::Backend(m) if e.retryable => Outcome::Retry(m.0),
            Failure::Backend(m) => Outcome::Fatal(m.0),
        },
    }
}

async fn local(ctx: &OpenContext, timeout: Duration) -> Result<(), String> {
    // 相対パスだと、作業フォルダに置いてしまう。
    if !ctx.env.home.is_absolute() {
        return Err("ホーム フォルダが分かりません".to_owned());
    }
    let python = match ctx.os {
        Os::Windows => "python",
        Os::Linux => "python3",
    };
    let env = local_env(ctx);
    let child = tokio::task::spawn_blocking(move || {
        let args = [python, "-I", "-B", "-c", bootstrap!(), "--install"];
        run_with_input(&args, Some(&env), RV.as_bytes(), timeout)
    });
    match child.await {
        Ok(Ok(out)) => judge(out.code.map(i64::from), &out.stderr, HERE, python),
        Ok(Err(e)) if e.0 == format!("コマンドが見つかりません: {python}") => {
            Err(no_python(HERE, python))
        }
        Ok(Err(e)) => Err(clean(&e.0)),
        Err(_) => Err("内部エラーで準備できません".to_owned()),
    }
}

/// ローカルの子プロセスの環境。実行中のプロセスの環境に、`rv` が場所を決めるのに使う変数を
/// `ctx.env` のとおりに上書きする (`ctx.env` に無いものは渡さない)。
fn local_env(ctx: &OpenContext) -> HashMap<String, String> {
    // Windows の環境変数の名前は、大文字と小文字を区別しない。
    let same = |a: &str, b: &str| {
        if cfg!(windows) {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };
    let mut vars: HashMap<String, String> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect();
    let home = ctx.env.home.to_str();
    let places = [
        ("HOME", home),
        ("USERPROFILE", home),
        ("APPDATA", ctx.env.get("APPDATA")),
        ("LOCALAPPDATA", ctx.env.get("LOCALAPPDATA")),
        ("CLAUDE_CONFIG_DIR", ctx.env.get("CLAUDE_CONFIG_DIR")),
        ("RVIEWER_DIR", ctx.env.get("RVIEWER_DIR")),
    ];
    // PATH は、指定があるときだけ差し替える。
    let path = ctx.env.get("PATH").map(|p| ("PATH", Some(p)));
    for (name, value) in places.into_iter().chain(path) {
        vars.retain(|k, _| !same(k, name));
        if let Some(value) = value {
            vars.insert(name.to_owned(), value.to_owned());
        }
    }
    vars
}

fn no_python(place: &str, python: &str) -> String {
    format!("Python 3.9 以上が必要です ({place}で {python} を実行できません)")
}

/// 終了コードと標準エラーから、成否と理由を決める。
fn judge(code: Option<i64>, stderr: &[u8], place: &str, python: &str) -> Result<(), String> {
    match code {
        Some(0) => Ok(()),
        // 127 はシェルの、9009 は Windows の (Store の案内だけの python を含む)「見つからない」。
        Some(127 | 9009) => Err(no_python(place, python)),
        _ => {
            let reason = clean(&String::from_utf8_lossy(stderr));
            Err(if !reason.is_empty() {
                reason
            } else if let Some(code) = code {
                format!("rv --install が失敗しました (終了コード {code})")
            } else {
                "rv --install がシグナルで終了しました".to_owned()
            })
        }
    }
}

/// 画面に出せるように整える。端末のエスケープと制御文字を除き、空の行を詰め、長ければ切る。
fn clean(text: &str) -> String {
    let mut plain = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                // CSI は終わりの文字まで、OSC は BEL か ST まで。
                Some('[') => {
                    chars.find(|c| ('@'..='~').contains(c));
                }
                Some(']') => {
                    let end = chars.find(|&c| c == '\x07' || c == '\x1b');
                    if end == Some('\x1b') {
                        chars.next();
                    }
                }
                _ => {}
            },
            '\n' | '\r' => plain.push('\n'),
            '\t' => plain.push(' '),
            c if c.is_control() => {}
            c => plain.push(c),
        }
    }
    let lines: Vec<&str> = plain
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let joined = lines.join("\n");
    let joined = joined.strip_prefix("rv: ").unwrap_or(&joined);
    match joined.char_indices().nth(REASON_LIMIT) {
        Some((end, _)) => format!("{}…", &joined[..end]),
        None => joined.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::model::SystemBackend;
    use crate::opener::SystemLauncher;
    use crate::osdep::Env;

    #[test]
    fn embeds_rv_and_runs_only_a_fixed_line() {
        assert!(RV.starts_with("#!/usr/bin/env python3\n"));
        assert!(!RV.contains('\r'));
        assert!(!bootstrap!().contains('\''));
        assert_eq!(
            REMOTE_COMMAND,
            "python3 -I -B -c 'import sys;s=sys.stdin.buffer.read();\
             exec(compile(s,\"rv\",\"exec\"),{\"__name__\":\"__main__\",\"RV_SOURCE\":s})' --install"
        );
    }

    /// 実際のホームや設定が子に渡らないこと。
    #[test]
    fn local_child_uses_only_the_given_places() {
        let tmp = tempfile::tempdir().unwrap();
        let top = tmp.path().to_str().unwrap();
        let context = |env: Env| {
            SystemBackend::with(Os::current(), env, Arc::new(SystemLauncher::new())).open_context()
        };
        let bare = local_env(&context(Env::new(tmp.path())));
        assert_eq!(bare["HOME"], top);
        assert_eq!(bare["USERPROFILE"], top);
        for name in [
            "APPDATA",
            "LOCALAPPDATA",
            "CLAUDE_CONFIG_DIR",
            "RVIEWER_DIR",
        ] {
            assert!(!bare.contains_key(name), "{name}");
        }
        // Windows では、名前が `Path` のことがある。
        let path = bare.iter().find(|(k, _)| k.eq_ignore_ascii_case("PATH"));
        assert_eq!(path.map(|(_, v)| v), std::env::var("PATH").ok().as_ref());
        let set = local_env(&context(
            Env::new(tmp.path())
                .with("APPDATA", "a")
                .with("CLAUDE_CONFIG_DIR", "c")
                .with("RVIEWER_DIR", "r")
                .with("PATH", "p"),
        ));
        let got = ["APPDATA", "CLAUDE_CONFIG_DIR", "RVIEWER_DIR", "PATH"].map(|n| &set[n][..]);
        assert_eq!(got, ["a", "c", "r", "p"]);
    }

    #[test]
    fn judges_by_the_exit_code_and_cleans_the_reason() {
        let of = |code, stderr: &[u8]| judge(code, stderr, THERE, "python3");
        assert_eq!(of(Some(0), b"warning"), Ok(()));
        for code in [127, 9009] {
            assert_eq!(
                of(Some(code), b"sh: python3: not found").unwrap_err(),
                "Python 3.9 以上が必要です (接続先で python3 を実行できません)"
            );
        }
        let noisy =
            "rv: \x1b[31m別の rv があります\x1b[0m\x07\r\n\r\n  \x1b]0;t\x07次の行\t!\x00\n";
        assert_eq!(
            of(Some(1), noisy.as_bytes()).unwrap_err(),
            "別の rv があります\n次の行 !"
        );
        assert_eq!(
            of(Some(3), b" \n").unwrap_err(),
            "rv --install が失敗しました (終了コード 3)"
        );
        assert_eq!(
            of(None, b"").unwrap_err(),
            "rv --install がシグナルで終了しました"
        );
        let long = of(Some(1), "あ".repeat(600).as_bytes()).unwrap_err();
        assert_eq!(long, format!("{}…", "あ".repeat(REASON_LIMIT)));
    }
}
