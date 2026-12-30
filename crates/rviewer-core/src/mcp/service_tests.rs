//! 待ち受け (`service`、`server`、`rv_config`) のテスト。接続先は `remote::testkit` と
//! ループバックだけで、何も起動しない。`~/.ssh` と実際の設定には触れない。

use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::rv_config::{self, RvError};
use super::{McpEvent, McpMessage, McpService, McpSink, McpState, McpTiming};
use crate::config::{McpPlace, Resource, ResourceType};
use crate::model::{Backend, SystemBackend};
use crate::opener::{Launcher, OpenOptions, OpenedWith};
use crate::osdep::{Env, Os};
use crate::proc::{BackendError, Interaction};
use crate::remote::RemoteOptions;
use crate::remote::hub::Hub;
use crate::remote::testkit::{ExecEnd, ExecMode, ExecReply, PASSWORD, SftpEnv};

const TOKEN: &str = "0123456789abcdef0123456789abcdef-first";
const TOKEN2: &str = "fedcba9876543210fedcba9876543210-second";
const WAIT: Duration = Duration::from_secs(20);

/// 何も起動せず、呼び出しを覚える。`gate` があれば、合図が来るまで戻らない。
#[derive(Default)]
pub(super) struct Recorder {
    calls: Mutex<Vec<String>>,
    gate: Mutex<Option<Receiver<()>>>,
    panic: AtomicBool,
}

impl Recorder {
    fn record(&self, call: String) -> Result<(), BackendError> {
        assert!(!self.panic.load(Ordering::SeqCst), "テストの panic");
        if let Some(gate) = self.gate.lock().unwrap().as_ref() {
            let _ = gate.recv_timeout(WAIT);
        }
        self.calls.lock().unwrap().push(call);
        Ok(())
    }
    pub(super) fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl Launcher for Recorder {
    fn command_exists(&self, _cmd: &str) -> bool {
        true
    }
    fn spawn(&self, cmd: &[String]) -> Result<(), BackendError> {
        self.record(cmd.join(" "))
    }
    fn open_associated(&self, path: &Path) -> Result<(), BackendError> {
        self.record(path.display().to_string())
    }
    fn open_browser(&self, url: &str) -> Result<(), BackendError> {
        self.record(url.to_owned())
    }
}

pub(super) fn timing() -> McpTiming {
    McpTiming {
        retry_min: Duration::from_millis(20),
        retry_max: Duration::from_millis(100),
        ..McpTiming::default()
    }
}

fn options() -> OpenOptions {
    OpenOptions {
        memo_command: "memo".to_owned(),
        ..OpenOptions::default()
    }
}

pub(super) fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn port_is_free(port: u16) -> bool {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok()
}

/// ポートが空くのを確かめる。同時に動くほかのテストが子プロセスを起動すると、exec までの間、
/// 閉じた待ち受けが子に残ることがあるので、少しだけ待つ。
pub(super) fn assert_port_freed(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !port_is_free(port) {
        assert!(Instant::now() < deadline, "ポート {port} が空かない");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn config_json(port: u16, token: &str) -> String {
    json!({"port": port, "token": token, "extensions": [".pdf"]}).to_string()
}

pub(super) struct Events {
    tx: Sender<McpMessage>,
    rx: Receiver<McpMessage>,
}

impl Events {
    pub(super) fn new() -> Events {
        let (tx, rx) = mpsc::channel();
        Events { tx, rx }
    }

    pub(super) fn sink(&self) -> McpSink {
        let tx = self.tx.clone();
        Arc::new(move |m| {
            let _ = tx.send(m);
        })
    }

    pub(super) fn next(&self) -> McpMessage {
        let m = self.rx.recv_timeout(WAIT).expect("知らせが来ない");
        let text = format!("{m:?}");
        assert!(!text.contains(TOKEN) && !text.contains(TOKEN2), "{text}");
        m
    }

    pub(super) fn state(&self) -> McpState {
        match self.next().event {
            McpEvent::State(s) => s,
            e => panic!("状態でない: {e:?}"),
        }
    }

    /// `f` が値を返す知らせまで読み進める。
    fn until<T>(&self, mut f: impl FnMut(&McpEvent) -> Option<T>) -> T {
        loop {
            if let Some(v) = f(&self.next().event) {
                return v;
            }
        }
    }

    pub(super) fn listening(&self) -> u16 {
        self.until(|e| match e {
            McpEvent::State(McpState::Listening { port }) => Some(*port),
            _ => None,
        })
    }

    fn assert_quiet(&self, time: Duration) {
        match self.rx.recv_timeout(time) {
            Err(RecvTimeoutError::Timeout) => {}
            m => panic!("知らせが来た: {m:?}"),
        }
    }
}

pub(super) struct Fx {
    pub(super) service: McpService,
    pub(super) res: Resource,
    pub(super) rec: Arc<Recorder>,
    pub(super) events: Events,
    hub: Arc<Hub>,
    /// 開いてよいフォルダの、手元の実体。
    pub(super) work: PathBuf,
    /// 頼むときのフォルダ。
    pub(super) base: String,
    pub(super) config: PathBuf,
    ssh: Option<SftpEnv>,
    _tmp: tempfile::TempDir,
}

impl Fx {
    pub(super) fn local(timing: McpTiming) -> Fx {
        Fx::local_in(timing, true)
    }

    /// `rviewer_dir` が偽なら `RVIEWER_DIR` を使わず、`rv.json` はホームから決まる場所になる。
    pub(super) fn local_in(timing: McpTiming, rviewer_dir: bool) -> Fx {
        let tmp = tempfile::tempdir().unwrap();
        let top = PathBuf::from(super::policy::strip_verbatim(
            fs::canonicalize(tmp.path()).unwrap().to_str().unwrap(),
        ));
        let work = top.join("w");
        fs::create_dir(&work).unwrap();
        fs::create_dir(top.join("rv")).unwrap();
        fs::write(work.join("a.txt"), "text").unwrap();
        let mut env = Env::new(&top);
        if rviewer_dir {
            env = env.with("RVIEWER_DIR", top.join("rv").to_str().unwrap());
        }
        let config = crate::osdep::rv_config_path(Os::current(), &env);
        let rec = Arc::new(Recorder::default());
        let ctx = SystemBackend::with(Os::current(), env, rec.clone()).open_context();
        let service = McpService::new(ctx).with_timing(timing);
        service.set_options(options());
        let mut res = Resource::new(ResourceType::Mcp);
        res.mcp_place = Some(McpPlace::Local);
        res.path = "~/w".to_owned();
        Fx {
            service,
            res,
            rec,
            events: Events::new(),
            hub: Hub::new(),
            base: work.to_str().unwrap().to_owned(),
            config,
            work,
            ssh: None,
            _tmp: tmp,
        }
    }

    /// 鍵で入れて、転送を許すサーバー。
    pub(super) fn remote() -> Fx {
        let ssh = SftpEnv::new();
        ssh.write_config(&ssh.default_config());
        ssh.trust();
        ssh.knobs().lock().unwrap().allow_remote_forward = true;
        let work = ssh.local_path("/home/user/w");
        fs::create_dir_all(&work).unwrap();
        fs::write(work.join("a.txt"), "text").unwrap();
        let config = ssh.local_path("/home/user/.config/rviewer/rv.json");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let env = Env::new(tmp.path()).with("RVIEWER_DIR", tmp.path().to_str().unwrap());
        let mut opts = RemoteOptions::new(Os::current(), ssh.env().with("USER", "user"));
        opts.use_agent = false;
        opts.connect_timeout = Duration::from_secs(5);
        let rec = Arc::new(Recorder::default());
        let hub = Hub::new();
        let ctx = SystemBackend::with(Os::current(), env, rec.clone())
            .open_context()
            .with_remote(opts, hub.clone());
        let service = McpService::new(ctx).with_timing(timing());
        service.set_options(options());
        let mut res = Resource::new(ResourceType::Mcp);
        res.mcp_place = Some(McpPlace::Ssh);
        res.host = "test".to_owned();
        res.path = "~/w".to_owned();
        Fx {
            service,
            res,
            rec,
            events: Events::new(),
            hub,
            base: "/home/user/w".to_owned(),
            config,
            work,
            ssh: Some(ssh),
            _tmp: tmp,
        }
    }

    /// 鍵で入れない (パスワードだけ)。
    pub(super) fn password_only() -> Fx {
        let f = Fx::remote();
        let ssh = f.ssh();
        ssh.write_config(&format!(
            "Host test\n  HostName 127.0.0.1\n  Port {}\n  User user\n",
            ssh.port()
        ));
        fs::remove_file(ssh.client_key_path()).unwrap();
        f
    }

    pub(super) fn ssh(&self) -> &SftpEnv {
        self.ssh.as_ref().unwrap()
    }

    pub(super) fn write_config(&self, port: u16, token: &str) {
        fs::write(&self.config, config_json(port, token)).unwrap();
    }

    pub(super) fn start(&self, seq: u64) {
        self.service
            .start(self.res.clone(), seq, false, self.events.sink());
    }

    /// 準備をしてから始める。
    pub(super) fn start_setup(&self, seq: u64) {
        self.service
            .start(self.res.clone(), seq, true, self.events.sink());
    }

    /// 設定を書いて始め、待ち受けになるまで待つ。
    fn listen(&self) -> u16 {
        let port = free_port();
        self.write_config(port, TOKEN);
        self.start(1);
        assert_eq!(self.events.listening(), port);
        port
    }

    pub(super) fn file(&self, name: &str) -> String {
        format!("{}/{name}", self.base)
    }
}

// ---- HTTP の道具 ----

/// 要求をそのまま送り、相手が閉じるまで読む。
fn raw(port: u16, request: &[u8]) -> String {
    let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    // 断られると、送り切る前に閉じられることがある。
    let _ = s.write_all(request);
    let mut out = Vec::new();
    if let Err(e) = s.read_to_end(&mut out) {
        assert!(
            !matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ),
            "返事が無い: {e}"
        );
    }
    let out = String::from_utf8_lossy(&out).into_owned();
    assert!(!out.contains(TOKEN) && !out.contains(TOKEN2), "{out}");
    out
}

fn post(port: u16, target: &str, headers: &[(&str, &str)], body: &str) -> String {
    let mut request = format!("POST {target} HTTP/1.1\r\n");
    if !headers.iter().any(|(k, _)| *k == "Host") {
        request.push_str(&format!("Host: 127.0.0.1:{port}\r\n"));
    }
    for (k, v) in headers {
        request.push_str(&format!("{k}: {v}\r\n"));
    }
    request.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
    raw(port, request.as_bytes())
}

fn status(response: &str) -> u16 {
    response
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("返事でない: {response:?}"))
}

fn body(response: &str) -> Value {
    let body = response.split_once("\r\n\r\n").expect("本文が無い").1;
    serde_json::from_str(body).unwrap_or_else(|e| panic!("{e}: {response}"))
}

fn call_body(path: &str) -> String {
    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
        "name": "open_file",
        "arguments": {"path": path},
        "_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {}
        }
    }})
    .to_string()
}

fn headers(bearer: &str) -> Vec<(&str, &str)> {
    vec![
        ("Authorization", bearer),
        ("Content-Type", "application/json"),
        ("Accept", "application/json, text/event-stream"),
        ("MCP-Protocol-Version", "2026-07-28"),
        ("Mcp-Method", "tools/call"),
        ("Mcp-Name", "open_file"),
    ]
}

/// `rv` と同じ要求 (1 回の POST)。返すのは (isError, 文)。
fn call(port: u16, token: &str, path: &str) -> (bool, String) {
    let bearer = format!("Bearer {token}");
    let response = post(port, "/mcp", &headers(&bearer), &call_body(path));
    assert_eq!(status(&response), 200, "{response}");
    result(&body(&response))
}

fn result(v: &Value) -> (bool, String) {
    let r = &v["result"];
    (
        r["isError"].as_bool().unwrap_or(false),
        r["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{v}"))
            .to_owned(),
    )
}

// ---- rv.json ----

#[test]
fn parses_rv_config_and_hides_token() {
    let ok = rv_config::parse(config_json(8765, TOKEN).as_bytes()).unwrap();
    assert_eq!(ok.port, 8765);
    assert!(!format!("{ok:?}").contains(TOKEN));
    let bom = format!("\u{feff}{}", config_json(1, TOKEN));
    assert_eq!(rv_config::parse(bom.as_bytes()).unwrap().port, 1);
    let spaced = "a b".repeat(20);
    let japanese = "あ".repeat(40);
    let long = format!(
        "{}{}",
        config_json(1, TOKEN),
        " ".repeat(rv_config::MAX_SIZE)
    );
    for bad in [
        "".to_owned(),
        format!("{{\"token\": \"{TOKEN}\""),
        "[]".to_owned(),
        config_json(0, TOKEN),
        json!({"port": 65536, "token": TOKEN}).to_string(),
        json!({"port": "80", "token": TOKEN}).to_string(),
        json!({"port": 80}).to_string(),
        config_json(80, &TOKEN[..31]),
        config_json(80, &spaced),
        config_json(80, &japanese),
        long,
    ] {
        match rv_config::parse(bad.as_bytes()) {
            Err(RvError::Invalid(why)) => assert!(!why.contains(&TOKEN[..16]), "{why}"),
            other => panic!("{bad:.80}: {other:?}"),
        }
    }
}

// ---- HTTP ----

#[test]
fn serves_new_and_old_protocol_versions() {
    let f = Fx::local(timing());
    let port = f.listen();
    let (error, text) = call(port, TOKEN, &f.file("a.txt"));
    assert!(!error, "{text}");
    assert_eq!(text, "a.txt を memo で開きました");
    assert_eq!(
        f.events.next().event,
        McpEvent::Opened {
            name: "a.txt".to_owned(),
            how: OpenedWith::Memo("memo".to_owned())
        }
    );

    let bearer = format!("Bearer {TOKEN}");
    let mut old = vec![
        ("Authorization", bearer.as_str()),
        ("Content-Type", "application/json"),
        ("Accept", "application/json, text/event-stream"),
    ];
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": {"name": "t", "version": "1"}
    }});
    let response = post(port, "/mcp", &old, &init.to_string());
    assert_eq!(status(&response), 200, "{response}");
    assert_eq!(body(&response)["result"]["serverInfo"]["name"], "rviewer");
    old.push(("MCP-Protocol-Version", "2025-06-18"));
    let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
    let tools = body(&post(port, "/mcp", &old, &list.to_string()));
    let tools = tools["result"]["tools"].as_array().unwrap().clone();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "open_file");
    assert!(
        tools[0]["description"]
            .as_str()
            .unwrap()
            .contains("絶対パス")
    );
    assert_eq!(tools[0]["inputSchema"]["required"], json!(["path"]));
    let request = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
        "name": "open_file", "arguments": {"path": f.file("a.txt"), "extensions": [".pdf"]}
    }});
    let response = post(port, "/mcp", &old, &request.to_string());
    assert!(!result(&body(&response)).0, "{response}");
    assert_eq!(f.rec.calls().len(), 2);
}

#[test]
fn rejects_unauthorized_and_foreign_requests() {
    let f = Fx::local(timing());
    let port = f.listen();
    let request = call_body(&f.file("a.txt"));
    let good = format!("Bearer {TOKEN}");

    let mut none = headers(&good);
    none.remove(0);
    assert_eq!(status(&post(port, "/mcp", &none, &request)), 401);
    for bad in [
        format!("Bearer {TOKEN2}"),
        format!("Bearer {TOKEN}x"),
        format!("Bearer {}", &TOKEN[..TOKEN.len() - 1]),
        format!("Basic {TOKEN}"),
    ] {
        let response = post(port, "/mcp", &headers(&bad), &request);
        assert_eq!(status(&response), 401, "{response}");
        // トークンが無ければ、ほかの道も教えない。
        assert_eq!(status(&post(port, "/x", &headers(&bad), "")), 401);
    }
    for (name, value) in [
        ("Origin", "http://127.0.0.1"),
        ("Origin", "null"),
        ("Host", "evil.example"),
    ] {
        let mut h = headers(&good);
        h.push((name, value));
        let response = post(port, "/mcp", &h, &request);
        assert_eq!(status(&response), 403, "{name}: {response}");
    }
    for target in ["/", "/mcp/", "/mcpx"] {
        assert_eq!(status(&post(port, target, &headers(&good), &request)), 404);
    }
    let large = call_body(&"a".repeat(70 * 1024));
    assert_eq!(status(&post(port, "/mcp", &headers(&good), &large)), 413);
    assert!(f.rec.calls().is_empty());
}

#[test]
fn closes_slow_and_excess_connections() {
    let f = Fx::local(McpTiming {
        header_timeout: Duration::from_millis(500),
        ..timing()
    });
    let port = f.listen();
    let started = Instant::now();
    assert_eq!(raw(port, b"POST /mcp HTTP/1.1\r\n").lines().count(), 0);
    assert!(started.elapsed() >= Duration::from_millis(400));
    f.service.stop(&f.res.id);

    let f = Fx::local(timing());
    let port = f.listen();
    let idle: Vec<TcpStream> = (0..16)
        .map(|_| TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap())
        .collect();
    let started = Instant::now();
    // ヘッダーの時間切れ (10 秒) より前に、閉じられる。
    assert_eq!(raw(port, b""), "");
    assert!(started.elapsed() < Duration::from_secs(5));
    drop(idle);
    // 閉じた分は、また受け付ける。
    let deadline = Instant::now() + WAIT;
    let request = "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n";
    while !raw(port, request.as_bytes()).starts_with("HTTP/1.1 401") {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn replies_early_for_slow_opens_and_limits_them() {
    let f = Fx::local(McpTiming {
        call_timeout: Duration::from_millis(100),
        ..timing()
    });
    let (release, gate) = mpsc::channel();
    *f.rec.gate.lock().unwrap() = Some(gate);
    let port = f.listen();
    for _ in 0..4 {
        let (error, text) = call(port, TOKEN, &f.file("a.txt"));
        assert!(!error);
        assert_eq!(text, "取り寄せを続けています。終わったら開きます");
    }
    let (error, text) = call(port, TOKEN, &f.file("a.txt"));
    assert!(error);
    assert!(text.contains("込み合っています"), "{text}");
    assert!(f.rec.calls().is_empty());
    for _ in 0..4 {
        release.send(()).unwrap();
    }
    for _ in 0..4 {
        assert!(matches!(f.events.next().event, McpEvent::Opened { .. }));
    }
    assert_eq!(f.rec.calls().len(), 4);
}

#[test]
fn reports_refusals_and_survives_panics() {
    let f = Fx::local(timing());
    let port = f.listen();
    let (error, text) = call(port, TOKEN, "a.txt");
    assert!(error);
    assert!(text.contains("絶対パス"), "{text}");
    assert_eq!(f.events.next().event, McpEvent::Refused(text));
    let (error, text) = call(port, TOKEN, &f.file("none.txt"));
    assert!(error);
    assert_eq!(f.events.next().event, McpEvent::Refused(text));

    f.rec.panic.store(true, Ordering::SeqCst);
    let (error, text) = call(port, TOKEN, &f.file("a.txt"));
    assert!(error);
    assert!(text.contains("内部エラー"), "{text}");
    assert_eq!(f.events.next().event, McpEvent::Failed(text));
    f.rec.panic.store(false, Ordering::SeqCst);
    assert!(!call(port, TOKEN, &f.file("a.txt")).0);
}

// ---- ローカルの待ち受け ----

#[test]
fn listens_locally_and_frees_the_port_on_stop() {
    let f = Fx::local(timing());
    f.service.stop("none");
    f.service.stop_all();
    assert!(!f.service.has_thread());
    let port = free_port();
    f.write_config(port, TOKEN);
    f.start(7);
    assert!(f.service.has_thread());
    let first = f.events.next();
    assert_eq!((first.res_id.as_str(), first.seq), (f.res.id.as_str(), 7));
    assert_eq!(first.event, McpEvent::State(McpState::Connecting));
    assert_eq!(f.events.state(), McpState::Listening { port });
    assert!(!port_is_free(port));
    // 読みかけの接続があっても、止められる。
    let mut open = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    open.set_read_timeout(Some(WAIT)).unwrap();
    open.write_all(b"POST /mcp HTTP/1.1\r\n").unwrap();
    f.service.stop(&f.res.id);
    assert_port_freed(port);
    let mut rest = Vec::new();
    let _ = open.read_to_end(&mut rest);
    assert!(rest.is_empty());
    f.events.assert_quiet(Duration::from_millis(100));
}

#[test]
fn start_replaces_the_running_listener_and_rereads_the_config() {
    let f = Fx::local(timing());
    let old = f.listen();
    let new = free_port();
    f.write_config(new, TOKEN2);
    // 待ち受けている間は、読み直さない。
    assert!(!call(old, TOKEN, &f.file("a.txt")).0);
    f.events.next();
    f.start(2);
    let message = f.events.next();
    assert_eq!(message.seq, 2);
    assert_eq!(f.events.state(), McpState::Listening { port: new });
    assert_port_freed(old);
    let bearer = format!("Bearer {TOKEN}");
    let request = call_body(&f.file("a.txt"));
    assert_eq!(status(&post(new, "/mcp", &headers(&bearer), &request)), 401);
    assert!(!call(new, TOKEN2, &f.file("a.txt")).0);
    f.service.stop_all();
    assert_port_freed(new);
}

#[test]
fn sends_nothing_after_stop() {
    let f = Fx::local(timing());
    let (release, gate) = mpsc::channel();
    *f.rec.gate.lock().unwrap() = Some(gate);
    let port = f.listen();
    let path = f.file("a.txt");
    let client = std::thread::spawn(move || {
        let bearer = format!("Bearer {TOKEN}");
        post(port, "/mcp", &headers(&bearer), &call_body(&path))
    });
    // 開く処理が始まるのを待つ。
    let deadline = Instant::now() + WAIT;
    while f.rec.gate.try_lock().is_ok() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    f.service.stop(&f.res.id);
    assert_eq!(client.join().unwrap(), "");
    release.send(()).unwrap();
    f.events.assert_quiet(Duration::from_millis(300));
}

#[test]
fn retries_while_the_port_is_in_use() {
    let f = Fx::local(timing());
    let holder = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = holder.local_addr().unwrap().port();
    f.write_config(port, TOKEN);
    f.start(1);
    assert_eq!(f.events.state(), McpState::Connecting);
    let McpState::Disconnected { reason, port: p } = f.events.state() else {
        panic!("切断でない");
    };
    assert_eq!(p, Some(port));
    assert!(reason.contains("待ち受けられません"), "{reason}");
    // 同じ状態は、繰り返し知らせない。
    f.events.assert_quiet(Duration::from_millis(300));
    drop(holder);
    assert_eq!(f.events.state(), McpState::Listening { port });
}

#[test]
fn waits_for_a_config_and_explains_a_broken_one() {
    let f = Fx::local(timing());
    f.start(1);
    assert_eq!(f.events.state(), McpState::Connecting);
    let McpState::Waiting { reason } = f.events.state() else {
        panic!("準備待ちでない");
    };
    // 探した場所が分かる (rv --init が書いた場所と見比べられる)
    assert!(reason.contains(&f.config.display().to_string()), "{reason}");
    fs::write(&f.config, format!("{{\"token\": \"{TOKEN}\", ")).unwrap();
    let McpState::Disconnected { reason, port: None } = f.events.state() else {
        panic!("切断でない");
    };
    assert!(reason.contains("JSON"), "{reason}");
    let port = free_port();
    f.write_config(port, TOKEN);
    assert_eq!(f.events.listening(), port);
}

#[test]
fn system_backend_starts_and_stops() {
    let f = Fx::local(timing());
    let env = Env::new(f.work.parent().unwrap())
        .with("RVIEWER_DIR", f.config.parent().unwrap().to_str().unwrap());
    let backend = SystemBackend::with(Os::current(), env, f.rec.clone());
    backend.stop_mcp("none");
    let port = free_port();
    f.write_config(port, TOKEN);
    backend.start_mcp(&f.res, 3, false, &options(), f.events.sink());
    assert_eq!(f.events.listening(), port);
    assert!(!call(port, TOKEN, &f.file("a.txt")).0);
    backend.set_mcp_options(&OpenOptions {
        memo_command: "other".to_owned(),
        ..options()
    });
    assert_eq!(
        call(port, TOKEN, &f.file("a.txt")).1,
        "a.txt を other で開きました"
    );
    backend.stop_mcp(&f.res.id);
    assert_port_freed(port);
    backend.start_mcp(&f.res, 4, false, &options(), f.events.sink());
    assert_eq!(f.events.listening(), port);
    backend.close_all();
    assert_port_freed(port);
}

// ---- SSH の待ち受け ----

fn forwards(f: &Fx) -> Vec<u16> {
    f.ssh().knobs().lock().unwrap().remote_forwards.clone()
}

#[test]
fn opens_through_the_forwarded_port_and_reconnects() {
    let f = Fx::remote();
    let port = f.listen();
    assert_eq!(forwards(&f), [port]);
    let (error, text) = call(port, TOKEN, &f.file("a.txt"));
    assert!(!error, "{text}");
    assert_eq!(f.rec.calls().len(), 1);
    assert!(matches!(f.events.next().event, McpEvent::Opened { .. }));

    f.ssh().drop_connections();
    let McpState::Disconnected { port: p, .. } = f.events.state() else {
        panic!("切断でない");
    };
    assert_eq!(p, Some(port));
    assert_eq!(f.events.listening(), port);
    assert!(!call(port, TOKEN, &f.file("a.txt")).0);

    f.service.stop(&f.res.id);
    // サーバーの側の待ち受けは、取り消しの後に閉じる。
    let deadline = Instant::now() + WAIT;
    while !forwards(&f).is_empty() || !port_is_free(port) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn restarts_while_a_download_is_stalled() {
    let f = Fx::remote();
    let port = f.listen();
    // 開く処理の最初の SFTP の操作を止めて、接続を使っている状態にする。
    let stall = Duration::from_secs(15);
    f.ssh().knobs().lock().unwrap().delay_once = Some(stall);
    let body = call_body(&f.file("a.txt"));
    let bearer = format!("Bearer {TOKEN}");
    let mut request = format!("POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n");
    for (k, v) in headers(&bearer) {
        request.push_str(&format!("{k}: {v}\r\n"));
    }
    request.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
    let mut open = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    open.write_all(request.as_bytes()).unwrap();
    let deadline = Instant::now() + WAIT;
    while f.ssh().knobs().lock().unwrap().delay_once.is_some() {
        assert!(Instant::now() < deadline, "開く処理が始まらない");
        std::thread::sleep(Duration::from_millis(5));
    }

    let started = Instant::now();
    f.start(2);
    assert_eq!(f.events.listening(), port);
    assert!(started.elapsed() < stall / 2, "{:?}", started.elapsed());
    assert!(f.rec.calls().is_empty(), "開く処理は、まだ止まっている");
}

#[test]
fn retries_a_refused_forward_and_a_missing_config() {
    let f = Fx::remote();
    f.ssh().knobs().lock().unwrap().allow_remote_forward = false;
    f.start(1);
    assert_eq!(f.events.state(), McpState::Connecting);
    assert!(matches!(f.events.state(), McpState::Waiting { .. }));
    let port = free_port();
    f.write_config(port, TOKEN);
    let McpState::Disconnected { reason, .. } = f.events.state() else {
        panic!("切断でない");
    };
    assert!(reason.contains("拒否"), "{reason}");
    f.ssh().knobs().lock().unwrap().allow_remote_forward = true;
    assert_eq!(f.events.listening(), port);
}

#[test]
fn asks_for_a_password_and_continues_after_the_answer() {
    let f = Fx::password_only();
    let port = free_port();
    f.write_config(port, TOKEN);
    f.start(1);
    assert_eq!(f.events.state(), McpState::Connecting);
    assert_eq!(
        f.events.state(),
        McpState::NeedsAction(Interaction::NeedPassword { retry: false })
    );
    f.events.assert_quiet(Duration::from_millis(200));
    f.hub.set_password(&f.res.id, "wrong");
    f.start(2);
    assert_eq!(f.events.state(), McpState::Connecting);
    assert_eq!(
        f.events.state(),
        McpState::NeedsAction(Interaction::NeedPassword { retry: true })
    );
    f.hub.set_password(&f.res.id, PASSWORD);
    f.start(3);
    assert_eq!(f.events.listening(), port);

    // 開くときに尋ねる必要があれば、知らせる。待ち受けは続ける。
    f.hub.drop_resource(&f.res.id);
    let (error, text) = call(port, TOKEN, &f.file("a.txt"));
    assert!(error);
    assert!(text.contains("接続の確認が必要です"), "{text}");
    assert_eq!(
        f.events.next().event,
        McpEvent::Interaction(Interaction::NeedPassword { retry: false })
    );
    f.hub.set_password(&f.res.id, PASSWORD);
    assert!(!call(port, TOKEN, &f.file("a.txt")).0);
}

#[test]
fn asks_about_an_unknown_host_key() {
    let f = Fx::remote();
    f.ssh().clear_known_hosts();
    let port = free_port();
    f.write_config(port, TOKEN);
    f.start(1);
    assert_eq!(f.events.state(), McpState::Connecting);
    let McpState::NeedsAction(Interaction::UnknownHostKey { fingerprint, .. }) = f.events.state()
    else {
        panic!("ホスト鍵の確認でない");
    };
    f.hub.accept_host_key(&f.res.id, &fingerprint);
    f.start(2);
    assert_eq!(f.events.listening(), port);
}

#[test]
fn stops_with_an_error_when_retrying_cannot_help() {
    let f = Fx::password_only();
    f.ssh().knobs().lock().unwrap().password = None;
    f.start(1);
    assert_eq!(f.events.state(), McpState::Connecting);
    assert!(matches!(f.events.state(), McpState::Error { .. }));
    f.events.assert_quiet(Duration::from_millis(300));
    f.service.stop(&f.res.id);

    let f = Fx::remote();
    f.ssh()
        .write_config("Host test\n  ProxyCommand none-such %h\n");
    f.start(1);
    assert_eq!(f.events.state(), McpState::Connecting);
    let McpState::Error { reason } = f.events.state() else {
        panic!("エラーでない");
    };
    assert!(reason.contains("ProxyCommand"), "{reason}");
}

// ---- 準備 ----

fn reply(code: u32, stderr: &str) -> ExecMode {
    ExecMode::Reply(ExecReply {
        stdout: b"ignored".to_vec(),
        stderr: stderr.as_bytes().to_vec(),
        end: ExecEnd::Status(code),
        before_stdin: false,
    })
}

fn set_exec(f: &Fx, mode: ExecMode) {
    f.ssh().knobs().lock().unwrap().exec = mode;
}

fn execs(f: &Fx) -> usize {
    f.ssh().knobs().lock().unwrap().execs.len()
}

/// 準備中の知らせの次に、準備の結果が来る。
fn setup_result(f: &Fx) -> Result<(), String> {
    assert_eq!(f.events.state(), McpState::Preparing);
    match f.events.next().event {
        McpEvent::Setup(r) => r,
        e => panic!("準備の結果でない: {e:?}"),
    }
}

#[test]
fn sets_up_once_and_not_again_on_reconnect() {
    let f = Fx::remote();
    set_exec(&f, reply(0, ""));
    let port = free_port();
    f.write_config(port, TOKEN);
    f.start_setup(1);
    assert_eq!(setup_result(&f), Ok(()));
    assert_eq!(f.events.state(), McpState::Connecting);
    assert_eq!(f.events.state(), McpState::Listening { port });
    {
        let knobs = f.ssh().knobs();
        let knobs = knobs.lock().unwrap();
        assert_eq!(knobs.execs.len(), 1);
        assert_eq!(knobs.execs[0].command, super::setup::REMOTE_COMMAND);
        assert!(knobs.execs[0].stdin == super::setup::RV.as_bytes());
    }
    f.ssh().drop_connections();
    assert!(matches!(f.events.state(), McpState::Disconnected { .. }));
    assert_eq!(f.events.listening(), port);
    assert_eq!(execs(&f), 1);
}

#[test]
fn reads_the_config_after_a_failed_setup() {
    let silent_limit = Duration::from_secs(2);
    for (mode, expected) in [
        (
            reply(127, "sh: python3: not found"),
            "Python 3.9 以上が必要です (接続先で",
        ),
        (
            reply(1, "rv: 別の rv があるので、上書きしません: /x\n"),
            "別の rv があるので、上書きしません: /x",
        ),
        (ExecMode::Refuse, "拒否"),
        (ExecMode::Silent, "時間切れ"),
    ] {
        let mut f = Fx::remote();
        if matches!(mode, ExecMode::Silent) {
            f.service = f.service.with_timing(McpTiming {
                setup_timeout: silent_limit,
                ..timing()
            });
        }
        set_exec(&f, mode);
        let port = free_port();
        f.write_config(port, TOKEN);
        f.start_setup(1);
        let reason = setup_result(&f).unwrap_err();
        assert!(reason.contains(expected), "{reason}");
        assert_eq!(f.events.listening(), port);
    }
    // rv.json が無ければ、準備待ち。準備はやり直さない。
    let f = Fx::remote();
    set_exec(&f, reply(1, ""));
    f.start_setup(1);
    assert!(setup_result(&f).is_err());
    assert_eq!(f.events.state(), McpState::Connecting);
    assert!(matches!(f.events.state(), McpState::Waiting { .. }));
    f.events.assert_quiet(Duration::from_millis(300));
    assert_eq!(execs(&f), 1);
}

#[test]
fn sets_up_again_after_a_lost_connection() {
    let f = Fx::remote();
    set_exec(&f, ExecMode::Silent);
    let port = free_port();
    f.write_config(port, TOKEN);
    f.start_setup(1);
    assert_eq!(f.events.state(), McpState::Preparing);
    let deadline = Instant::now() + WAIT;
    while execs(&f) == 0 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    set_exec(&f, reply(0, ""));
    f.ssh().drop_connections();
    let McpState::Disconnected { port: None, .. } = f.events.state() else {
        panic!("切断でない");
    };
    assert_eq!(f.events.next().event, McpEvent::Setup(Ok(())));
    assert_eq!(f.events.listening(), port);
    assert_eq!(execs(&f), 2);
}

#[test]
fn sets_up_after_the_password_and_the_host_key() {
    let f = Fx::password_only();
    f.ssh().clear_known_hosts();
    set_exec(&f, reply(0, ""));
    let port = free_port();
    f.write_config(port, TOKEN);
    f.start_setup(1);
    assert_eq!(f.events.state(), McpState::Preparing);
    let McpState::NeedsAction(Interaction::UnknownHostKey { fingerprint, .. }) = f.events.state()
    else {
        panic!("ホスト鍵の確認でない");
    };
    f.hub.accept_host_key(&f.res.id, &fingerprint);
    f.start_setup(2);
    assert_eq!(f.events.state(), McpState::Preparing);
    assert_eq!(
        f.events.state(),
        McpState::NeedsAction(Interaction::NeedPassword { retry: false })
    );
    f.events.assert_quiet(Duration::from_millis(200));
    assert_eq!(execs(&f), 0);
    f.hub.set_password(&f.res.id, PASSWORD);
    f.start_setup(3);
    assert_eq!(setup_result(&f), Ok(()));
    assert_eq!(f.events.listening(), port);
    assert_eq!(execs(&f), 1);
}

#[test]
fn does_not_report_setup_when_the_connection_cannot_work() {
    let f = Fx::remote();
    f.ssh()
        .write_config("Host test\n  ProxyCommand none-such %h\n");
    f.start_setup(1);
    assert_eq!(f.events.state(), McpState::Preparing);
    let McpState::Error { reason } = f.events.state() else {
        panic!("エラーでない");
    };
    assert!(reason.contains("ProxyCommand"), "{reason}");
    f.events.assert_quiet(Duration::from_millis(300));
}

#[test]
fn a_running_setup_blocks_neither_others_nor_stop() {
    let f = Fx::remote();
    set_exec(&f, ExecMode::Silent);
    f.start_setup(1);
    assert_eq!(f.events.state(), McpState::Preparing);

    let mut other = Resource::new(ResourceType::Mcp);
    other.mcp_place = Some(McpPlace::Local);
    let port = free_port();
    // Fx::remote の手元の rv.json は RVIEWER_DIR の直下。
    fs::write(f._tmp.path().join("rv.json"), config_json(port, TOKEN)).unwrap();
    let events = Events::new();
    f.service.start(other, 1, false, events.sink());
    assert_eq!(events.listening(), port);

    let started = Instant::now();
    f.service.stop(&f.res.id);
    assert!(started.elapsed() < Duration::from_secs(2));
    f.events.assert_quiet(Duration::from_millis(100));
}

#[test]
fn places_nothing_without_setup() {
    let f = Fx::local(timing());
    f.listen();
    assert!(!f.work.parent().unwrap().join(".local").exists());
    let f = Fx::remote();
    set_exec(&f, reply(0, ""));
    f.listen();
    assert_eq!(execs(&f), 0);
}
