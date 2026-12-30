//! `rv` コマンド (`tools/rv/rv`) と待ち受けをつないだテスト。本物のスクリプトを Python で動かす。
//!
//! 子のプロセスの `HOME`、`RVIEWER_DIR` などは一時フォルダに向けるので、実際の設定と `~/.claude`、
//! `~/.ssh` には触れない。アプリは起動しない (記録するだけの `Launcher`)。
//! Python 3.9 以上が無ければ飛ばす。環境変数 `CI` があれば、失敗にする。

use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::Duration;

use serde_json::{Value, json};

#[cfg(unix)]
use super::McpService;
use super::policy::DEFAULT_EXTENSIONS;
#[cfg(unix)]
use super::service_tests::Events;
use super::service_tests::{Fx, assert_port_freed, free_port, timing};
use super::{McpEvent, McpState, rv_config, setup};
use crate::model::SystemBackend;
use crate::osdep::{Env, Os};
#[cfg(unix)]
use crate::remote::testkit::ExecMode;

/// `rv` 1 回の実行を待つ時間の上限。
const RUN_LIMIT: Duration = Duration::from_secs(30);
/// Markdown でもテキストでもない中身。
const BINARY: &[u8] = b"%PDF-1.7\n\x00\x01\x02\x03";

const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

/// Python 3.9 以上があるか。無ければ理由を出す (CI では失敗にする)。
fn python_available() -> bool {
    static FOUND: OnceLock<Result<(), String>> = OnceLock::new();
    let found = FOUND.get_or_init(|| {
        let check = "import sys; sys.exit(0 if sys.version_info >= (3, 9) else 1)";
        match Command::new(PYTHON)
            .args(["-I", "-B", "-c", check])
            .stdin(Stdio::null())
            .output()
        {
            Ok(o) if o.status.success() => Ok(()),
            Ok(o) => Err(format!(
                "{PYTHON} が 3.9 より古いか、動きません ({})",
                o.status
            )),
            Err(e) => Err(format!("{PYTHON} を実行できません: {e}")),
        }
    });
    match found {
        Ok(()) => true,
        Err(why) => {
            assert!(std::env::var_os("CI").is_none(), "{why}");
            eprintln!("rv のテストを飛ばします: {why}");
            false
        }
    }
}

struct Output {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// `rv` を動かすコンピューター 1 台分の環境。
struct Rv {
    /// 動かす `rv`。
    script: PathBuf,
    home: PathBuf,
    /// None なら、`RVIEWER_DIR` を渡さない。
    rviewer_dir: Option<PathBuf>,
    /// この `rv` が使う `rv.json`。
    config: PathBuf,
    /// これまでに `rv.json` にあったトークン。どの実行の出力にも出てはいけない。
    tokens: Mutex<Vec<String>>,
    _claude: tempfile::TempDir,
}

impl Rv {
    fn new(home: &Path, rviewer_dir: Option<&Path>, config: &Path) -> Rv {
        Rv {
            script: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/rv/rv"),
            home: home.to_owned(),
            rviewer_dir: rviewer_dir.map(Path::to_owned),
            config: config.to_owned(),
            tokens: Mutex::default(),
            _claude: tempfile::tempdir().unwrap(),
        }
    }

    /// 手元の待ち受け `f` と同じコンピューターの `rv`。
    fn beside(f: &Fx, rviewer_dir: bool) -> Rv {
        let dir = rviewer_dir.then(|| f.config.parent().unwrap());
        Rv::new(f.work.parent().unwrap(), dir, &f.config)
    }

    fn run_in<S: AsRef<OsStr>>(&self, cwd: &Path, args: &[S]) -> Output {
        let appdata = self.home.join("AppData");
        let mut command = Command::new(PYTHON);
        command
            .args(["-I", "-B"])
            .arg(&self.script)
            .args(args)
            .current_dir(cwd)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("APPDATA", appdata.join("Roaming"))
            .env("LOCALAPPDATA", appdata.join("Local"))
            .env("CLAUDE_CONFIG_DIR", self._claude.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        match &self.rviewer_dir {
            Some(d) => command.env("RVIEWER_DIR", d),
            None => command.env_remove("RVIEWER_DIR"),
        };
        let mut child = command.spawn().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        // 出力が閉じる (= 終わる) のを、時間の上限を付けて待つ。
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let errors = std::thread::spawn(move || {
                let mut s = Vec::new();
                stderr.read_to_end(&mut s).map(|_| s)
            });
            let mut out = Vec::new();
            let out = stdout.read_to_end(&mut out).map(|_| out);
            let _ = tx.send((out, errors.join().unwrap()));
        });
        let Ok((out, err)) = rx.recv_timeout(RUN_LIMIT) else {
            let _ = child.kill();
            let _ = child.wait();
            panic!("rv が終わらない");
        };
        let output = Output {
            code: child.wait().unwrap().code(),
            stdout: String::from_utf8(out.unwrap()).unwrap(),
            stderr: String::from_utf8(err.unwrap()).unwrap(),
        };
        let mut tokens = self.tokens.lock().unwrap();
        if self.config.exists() {
            tokens.push(self.token());
        }
        for token in tokens.iter() {
            assert!(!output.stdout.contains(token), "標準出力にトークンが出た");
            assert!(!output.stderr.contains(token), "標準エラーにトークンが出た");
        }
        output
    }

    fn run<S: AsRef<OsStr>>(&self, args: &[S]) -> Output {
        self.run_in(&self.home, args)
    }

    /// 成功して、標準出力の行を返す。
    fn ok<S: AsRef<OsStr>>(&self, args: &[S]) -> Vec<String> {
        let o = self.run(args);
        assert_eq!(o.code, Some(0), "{}{}", o.stdout, o.stderr);
        assert_eq!(o.stderr, "");
        o.stdout.lines().map(str::to_owned).collect()
    }

    /// 終了コード 1 で、標準エラーを返す。
    fn fail<S: AsRef<OsStr>>(&self, args: &[S]) -> String {
        let o = self.run(args);
        assert_eq!(o.code, Some(1), "{}{}", o.stdout, o.stderr);
        assert_eq!(o.stdout, "");
        o.stderr
    }

    fn init(&self, port: u16) {
        self.ok(&["--init", "--port", &port.to_string()]);
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&fs::read(&self.config).unwrap()).unwrap()
    }

    fn token(&self) -> String {
        self.json()["token"].as_str().unwrap().to_owned()
    }

    fn set_extensions(&self, change: impl FnOnce(&mut Vec<String>)) {
        let mut v = self.json();
        let mut list: Vec<String> = serde_json::from_value(v["extensions"].take()).unwrap();
        change(&mut list);
        v["extensions"] = json!(list);
        fs::write(&self.config, v.to_string()).unwrap();
    }
}

/// `rv --init` で設定を作り、待ち受けになるまで待つ。
fn listen(f: &Fx, rv: &Rv) -> u16 {
    let port = free_port();
    rv.init(port);
    f.start(1);
    assert_eq!(f.events.listening(), port);
    port
}

fn opens_files(rviewer_dir: bool) {
    let f = Fx::local_in(timing(), rviewer_dir);
    let rv = Rv::beside(&f, rviewer_dir);
    let port = free_port();
    rv.init(port);

    // rviewer の側が、同じ場所の同じ内容を読める。
    let env = Env::new(&rv.home);
    let env = match &rv.rviewer_dir {
        Some(d) => env.with("RVIEWER_DIR", d.to_str().unwrap()),
        None => env,
    };
    assert_eq!(crate::osdep::rv_config_path(Os::current(), &env), rv.config);
    let ctx = SystemBackend::with(Os::current(), env, f.rec.clone()).open_context();
    let loaded = rv_config::load(&ctx, &f.res).unwrap();
    assert_eq!(loaded.port, port);
    assert!(loaded.token.matches(rv.token().as_bytes()));

    f.start(1);
    assert_eq!(f.events.listening(), port);

    fs::write(f.work.join("m.md"), "# title\n").unwrap();
    fs::write(f.work.join("d.pdf"), BINARY).unwrap();
    fs::create_dir(f.work.join("sub")).unwrap();
    let japanese = "報告 書 (2026).txt";
    fs::write(f.work.join(japanese), "本文").unwrap();

    // 1 回の呼び出しで、複数のファイル。
    let lines = rv.ok(&[f.file("m.md"), f.file("a.txt"), f.file("d.pdf")]);
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[0].starts_with("m.md を "), "{lines:?}");
    assert_eq!(lines[1], "a.txt を memo で開きました");
    assert!(lines[2].starts_with("d.pdf を "), "{lines:?}");
    let calls = f.rec.calls();
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert!(calls[0].starts_with("file:"), "{calls:?}");
    assert!(calls[1].starts_with("memo "), "{calls:?}");
    assert!(calls[1].ends_with("a.txt"), "{calls:?}");
    assert!(calls[2].ends_with("d.pdf"), "{calls:?}");

    // 作業フォルダからの相対パスと、空白と日本語の名前。
    for relative in [format!("../{japanese}"), "../a.txt".to_owned()] {
        let o = rv.run_in(&f.work.join("sub"), &[&relative]);
        assert_eq!(o.code, Some(0), "{}", o.stderr);
        let name = relative.strip_prefix("../").unwrap();
        assert_eq!(o.stdout.trim_end(), format!("{name} を memo で開きました"));
    }
    assert_eq!(f.rec.calls().len(), 5);
    assert!(f.rec.calls()[3].ends_with(japanese));
}

#[test]
fn opens_files_with_rviewer_dir() {
    if python_available() {
        opens_files(true);
    }
}

#[test]
fn opens_files_with_the_home_based_config() {
    if python_available() {
        opens_files(false);
    }
}

#[test]
fn writes_the_same_default_extensions_as_the_policy() {
    if !python_available() {
        return;
    }
    let f = Fx::local(timing());
    let rv = Rv::beside(&f, true);
    rv.init(8765);
    assert_eq!(rv.json()["extensions"], json!(DEFAULT_EXTENSIONS));
}

#[test]
fn reports_refusals_without_launching() {
    if !python_available() {
        return;
    }
    let f = Fx::local(timing());
    let rv = Rv::beside(&f, true);
    listen(&f, &rv);
    fs::write(f.work.join("p.exe"), b"MZ\x00\x00").unwrap();
    let outside = f.work.parent().unwrap().join("outside.txt");
    fs::write(&outside, "text").unwrap();
    rv.set_extensions(|e| e.push(".exe".to_owned()));

    for (path, reason) in [
        (f.file("p.exe"), "開けない種類"),
        (outside.to_str().unwrap().to_owned(), "開いてよいフォルダ"),
        (f.file("none.txt"), "ファイルがありません"),
    ] {
        let errors = rv.fail(&[&path]);
        assert!(errors.contains(reason), "{errors}");
        assert!(matches!(f.events.next().event, McpEvent::Refused(_)));
    }
    assert!(f.rec.calls().is_empty());

    // 1 つ断られても、残りは開く。
    let o = rv.run(&[f.file("p.exe"), f.file("a.txt")]);
    assert_eq!(o.code, Some(1));
    assert!(o.stderr.contains("開けない種類"), "{}", o.stderr);
    assert_eq!(o.stdout.trim_end(), "a.txt を memo で開きました");
    assert_eq!(f.rec.calls().len(), 1);
}

#[test]
fn follows_the_extensions_in_rv_json() {
    if !python_available() {
        return;
    }
    let f = Fx::local(timing());
    let rv = Rv::beside(&f, true);
    listen(&f, &rv);
    fs::write(f.work.join("d.pdf"), BINARY).unwrap();
    fs::write(f.work.join("z.zip"), b"PK\x03\x04\x00\x00").unwrap();

    let errors = rv.fail(&[f.file("z.zip")]);
    assert!(errors.contains("開けない種類"), "{errors}");
    rv.set_extensions(|e| e.retain(|x| x != ".pdf"));
    let errors = rv.fail(&[f.file("d.pdf")]);
    assert!(errors.contains("開けない種類"), "{errors}");
    assert!(f.rec.calls().is_empty());

    // 待ち受けを張り直さなくても、次の呼び出しから使われる。
    rv.set_extensions(|e| e.push(".zip".to_owned()));
    rv.ok(&[f.file("z.zip")]);
    let calls = f.rec.calls();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].ends_with("z.zip"), "{calls:?}");
}

#[test]
fn guides_after_a_new_token_and_a_stopped_listener() {
    if !python_available() {
        return;
    }
    let f = Fx::local(timing());
    let rv = Rv::beside(&f, true);
    let port = listen(&f, &rv);
    let old = rv.token();
    rv.ok(&["--init", "--new-token"]);
    assert_ne!(rv.token(), old);

    let errors = rv.fail(&[f.file("a.txt")]);
    assert!(errors.contains("401"), "{errors}");
    assert!(errors.contains("再接続"), "{errors}");
    assert!(f.rec.calls().is_empty());

    f.start(2);
    assert_eq!(f.events.listening(), port);
    rv.ok(&[f.file("a.txt")]);
    assert_eq!(f.rec.calls().len(), 1);

    f.service.stop(&f.res.id);
    assert_port_freed(port);
    let errors = rv.fail(&[f.file("a.txt")]);
    assert!(errors.contains("接続できません"), "{errors}");
    assert!(errors.contains("待ち受け中"), "{errors}");
    assert_eq!(f.rec.calls().len(), 1);
}

/// `rv` は接続先の側で動かす。テストのサーバーのパスは仮想なので、Windows では `rv` が
/// ドライブを補ってしまい、試せない。
#[cfg(unix)]
#[test]
fn opens_through_ssh_from_the_remote_side() {
    if !python_available() {
        return;
    }
    let f = Fx::remote();
    let home = f.ssh().local_path("/home/user");
    let rv = Rv::new(&home, None, &f.config);
    listen(&f, &rv);
    let lines = rv.ok(&[f.file("a.txt")]);
    assert_eq!(lines, ["a.txt を memo で開きました"]);
    assert_eq!(f.rec.calls().len(), 1);
    f.service.stop(&f.res.id);
}

/// 準備が成功して待ち受けになるまで待ち、置かれたものと、置いた `rv` で開けることを確かめる。
/// `home` は、`rv` を動かすコンピューターのホーム。
fn assert_set_up(f: &Fx, home: &Path, rviewer_dir: Option<&Path>, port: u16) {
    let mut seen = String::new();
    let mut result = None;
    loop {
        let message = f.events.next();
        seen.push_str(&format!("{message:?}"));
        match message.event {
            McpEvent::Setup(r) => result = Some(r),
            McpEvent::State(McpState::Listening { port: p }) => {
                assert_eq!(p, port);
                break;
            }
            _ => {}
        }
    }
    assert_eq!(result, Some(Ok(())));
    let mut rv = Rv::new(home, rviewer_dir, &f.config);
    rv.script = home.join(".local/bin/rv");
    assert_eq!(fs::read(&rv.script).unwrap(), setup::RV.as_bytes());
    assert!(home.join(".claude/skills/rv/SKILL.md").is_file());
    assert!(!seen.contains(&rv.token()), "知らせにトークンが出た");
    let lines = rv.ok(&[f.file("a.txt")]);
    assert_eq!(lines, ["a.txt を memo で開きました"]);
    assert_eq!(f.rec.calls().len(), 1);
    f.service.stop(&f.res.id);
}

/// ポートだけを先に書く。既定のポート (8765) は、実際の rviewer が使うかもしれない。
/// `rv --init` は、ポートを残してトークンを足す。
fn write_port(f: &Fx) -> u16 {
    let port = free_port();
    fs::write(&f.config, json!({"port": port}).to_string()).unwrap();
    port
}

#[test]
fn sets_up_locally_from_nothing() {
    if !python_available() {
        return;
    }
    for rviewer_dir in [true, false] {
        let f = Fx::local_in(timing(), rviewer_dir);
        let home = f.work.parent().unwrap();
        if !rviewer_dir {
            fs::create_dir_all(f.config.parent().unwrap()).unwrap();
        }
        let port = write_port(&f);
        f.start_setup(1);
        let dir = rviewer_dir.then(|| f.config.parent().unwrap());
        assert_set_up(&f, home, dir, port);
    }
}

#[cfg(unix)]
#[test]
fn sets_up_through_ssh_from_nothing() {
    if !python_available() {
        return;
    }
    let f = Fx::remote();
    f.ssh().knobs().lock().unwrap().exec = ExecMode::Shell;
    let port = write_port(&f);
    f.start_setup(1);
    assert_set_up(&f, &f.ssh().local_path("/home/user"), None, port);
}

/// 本物の `rv` の失敗の理由が、知らせになる。
#[test]
fn reports_another_rv_and_keeps_it() {
    if !python_available() {
        return;
    }
    let f = Fx::local(timing());
    let other = f.work.parent().unwrap().join(".local/bin/rv");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, "別のコマンド\n").unwrap();
    f.start_setup(1);
    assert_eq!(f.events.state(), McpState::Preparing);
    let McpEvent::Setup(Err(reason)) = f.events.next().event else {
        panic!("準備の失敗でない");
    };
    assert!(reason.starts_with("別の rv があるので"), "{reason}");
    assert_eq!(f.events.state(), McpState::Connecting);
    assert!(matches!(f.events.state(), McpState::Waiting { .. }));
    assert_eq!(fs::read_to_string(&other).unwrap(), "別のコマンド\n");
}

/// Windows は、子の `PATH` に無いコマンドを、ほかの場所からも探すので試せない。
#[cfg(unix)]
#[test]
fn explains_a_missing_python() {
    let tmp = tempfile::tempdir().unwrap();
    let env = Env::new(tmp.path())
        .with("RVIEWER_DIR", tmp.path().to_str().unwrap())
        .with("PATH", tmp.path().to_str().unwrap());
    let f = Fx::local(timing());
    let ctx = SystemBackend::with(Os::current(), env, f.rec.clone()).open_context();
    let service = McpService::new(ctx).with_timing(timing());
    let events = Events::new();
    service.start(f.res.clone(), 1, true, events.sink());
    assert_eq!(events.state(), McpState::Preparing);
    assert_eq!(
        events.next().event,
        McpEvent::Setup(Err(
            "Python 3.9 以上が必要です (このコンピューターで python3 を実行できません)".to_owned()
        ))
    );
    assert!(!tmp.path().join(".local").exists());
}
