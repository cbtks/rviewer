//! 結合テスト。`i-slint-backend-testing` で画面を出さずに、ウィンドウに本物のイベントを送って動かす。
//!
//! 実際の設定 (`~/.config/rviewer`) には触れない (`RVIEWER_DIR` 相当を一時ディレクトリにする)。
//! ファイルは実際には何も起動しない (偽の `Launcher`)。クリップボードもメモリ上の偽物。
//! 仕事は別スレッドではなく、`pump()` で順に実行する (同じ `Job::run` / `Input::JobDone` の経路)。
//!
//! 画面なしで描いたスナップショット (PNG) は、`RVIEWER_SHOTS=<出力先> cargo test -p rviewer snapshots -- --ignored`
//! で撮る (見た目の確認用。普段のテストでは動かさない)。

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use i_slint_backend_testing::{ElementHandle, TestingBackend, TestingBackendOptions};
use rviewer_core::backends::View;
use rviewer_core::config::{Config, McpPlace, Resource, ResourceType};
use rviewer_core::mcp::{McpEvent, McpMessage, McpSink, McpState};
use rviewer_core::model::{Backend, Command as Cmd, Input, Job, Pane, SystemBackend};
use rviewer_core::opener::{Launcher, OpenOptions, OpenedWith};
use rviewer_core::osdep::{Env, Os};
use rviewer_core::placement::{Display, WindowPosition};
use rviewer_core::proc::{BackendError, Failure, Interaction};
use slint::ComponentHandle;
use slint::Model;
use slint::platform::{PointerEventButton, WindowEvent};

use crate::clipboard::Clip;
use crate::dialogs::{FolderPicker, PickDone};
use crate::placement::EndState;
use crate::shell::{APPEARANCE_POLL, Deps, Handle, Shell, SystemDark};
use crate::{Dlg, MainWindow};

/// 実際に何も起動せず、呼ばれた内容を覚える `Launcher`。
#[derive(Default)]
struct FakeLauncher {
    log: Mutex<Vec<String>>,
}

impl Launcher for FakeLauncher {
    fn command_exists(&self, _cmd: &str) -> bool {
        true
    }
    fn spawn(&self, cmd: &[String]) -> Result<(), BackendError> {
        self.log
            .lock()
            .unwrap()
            .push(format!("spawn {}", cmd.join(" ")));
        Ok(())
    }
    fn open_associated(&self, path: &Path) -> Result<(), BackendError> {
        self.log
            .lock()
            .unwrap()
            .push(format!("associated {}", path.display()));
        Ok(())
    }
    fn open_browser(&self, url: &str) -> Result<(), BackendError> {
        self.log.lock().unwrap().push(format!("browser {url}"));
        Ok(())
    }
}

struct MemClip(Rc<RefCell<Vec<String>>>);

impl Clip for MemClip {
    fn set_text(&mut self, text: &str) -> Result<(), String> {
        self.0.borrow_mut().push(text.to_owned());
        Ok(())
    }
}

/// 「参照...」の偽物。呼ばれた初期の場所と、答えの `done` を覚える (テストが好きなときに答える)。
#[derive(Default)]
struct FakePicker {
    calls: RefCell<Vec<(String, PickDone)>>,
}

impl FolderPicker for FakePicker {
    fn pick(&self, initial: String, done: PickDone) {
        self.calls.borrow_mut().push((initial, done));
    }
}

/// 差し替えられる OS の明暗 (`None` は判定できない状態)。
#[derive(Clone)]
struct FakeSystem(Arc<Mutex<Option<bool>>>);

impl FakeSystem {
    fn as_fn(&self) -> SystemDark {
        let v = self.0.clone();
        Arc::new(move || *v.lock().unwrap())
    }
    fn set(&self, v: Option<bool>) {
        *self.0.lock().unwrap() = v;
    }
}

/// `close_all` が呼ばれたことを覚える `Backend`。ほかは本物の `SystemBackend` に任せる。
struct LogBackend {
    inner: SystemBackend,
    log: Arc<Mutex<Vec<String>>>,
}

impl Backend for LogBackend {
    fn make_view(&self, res: &Resource, branch: &str) -> Result<Arc<dyn View>, BackendError> {
        self.inner.make_view(res, branch)
    }
    fn branches(&self, url: &str) -> Result<Vec<String>, BackendError> {
        self.inner.branches(url)
    }
    fn refresh_git(&self, url: &str, branch: &str) -> Result<(), BackendError> {
        self.inner.refresh_git(url, branch)
    }
    fn open_file(
        &self,
        view: &dyn View,
        rel: &str,
        options: &OpenOptions,
    ) -> Result<OpenedWith, Failure> {
        self.inner.open_file(view, rel, options)
    }
    fn set_password(&self, res_id: &str, password: &str) {
        self.inner.set_password(res_id, password);
    }
    fn accept_host_key(&self, res_id: &str, fingerprint: &str) {
        self.inner.accept_host_key(res_id, fingerprint);
    }
    fn drop_resource(&self, res_id: &str) {
        self.inner.drop_resource(res_id);
    }
    fn start_mcp(&self, res: &Resource, seq: u64, setup: bool, _: &OpenOptions, _: McpSink) {
        let setup = if setup { ":setup" } else { "" };
        self.log
            .lock()
            .unwrap()
            .push(format!("start_mcp:{}:{seq}{setup}", res.id));
    }
    fn stop_mcp(&self, res_id: &str) {
        self.log.lock().unwrap().push(format!("stop_mcp:{res_id}"));
    }
    fn set_mcp_options(&self, _: &OpenOptions) {
        self.log.lock().unwrap().push("mcp_options".to_owned());
    }
    fn close_all(&self) {
        self.log.lock().unwrap().push("close_all".to_owned());
        self.inner.close_all();
    }
}

/// 画面なしのバックエンドを入れる。スレッドごとに 1 回 (テストは別スレッドで動く)。
/// `software` の描画器を持つので、`take_snapshot` でスナップショットも撮れる。
fn init_platform() {
    thread_local! {
        static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if DONE.with(|d| d.replace(true)) {
        return;
    }
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
    })))
    .expect("platform already initialized");
}

/// 一時ディレクトリの設定で作った、画面なしのアプリ。
struct T {
    tmp: tempfile::TempDir,
    ui: MainWindow,
    shell: Handle,
    jobs: Rc<RefCell<VecDeque<Job>>>,
    copied: Rc<RefCell<Vec<String>>>,
    launcher: Arc<FakeLauncher>,
    picker: Rc<FakePicker>,
    sys: FakeSystem,
    probes: Rc<RefCell<VecDeque<SystemDark>>>,
    backend_log: Arc<Mutex<Vec<String>>>,
    /// `Deps::mcp_sink` に届いた知らせ (`pump_mcp` で UI に渡す)。
    mcp_messages: Arc<Mutex<VecDeque<McpMessage>>>,
    mcp_sink: McpSink,
    /// `Deps::clock` が返す時刻 (ミリ秒)。`advance` で進める。
    clock: Rc<std::cell::Cell<u64>>,
    /// `Deps::end_state` が返す状態。初めは「ふつうの窓で、位置は取れない」。
    end_state: Rc<RefCell<EndState>>,
}

impl T {
    /// `resources` を入れた設定で起動する。`prepare` はリソースを作るのに一時ディレクトリを使うため。
    fn new(prepare: impl FnOnce(&Path) -> Vec<Resource>) -> T {
        T::with(prepare, |_| {}, Some(false))
    }

    /// `new` に、設定の調整 (`tweak`) と、OS の明暗の初期値 (`system`。`None` は判定できない) を足したもの。
    fn with(
        prepare: impl FnOnce(&Path) -> Vec<Resource>,
        tweak: impl FnOnce(&mut Config),
        system: Option<bool>,
    ) -> T {
        init_platform();
        let backend_log: Arc<Mutex<Vec<String>>> = Arc::default();
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let env = Env::new(&home).with("RVIEWER_DIR", tmp.path().join("rv").to_str().unwrap());
        let home_for_deps = home.clone();
        let mut cfg = Config::at(Os::Linux, &env);
        for r in prepare(tmp.path()) {
            cfg.add(r);
        }
        tweak(&mut cfg);
        let has_geometry = !cfg.geometry.is_empty();
        let launcher = Arc::new(FakeLauncher::default());
        let backend = Arc::new(LogBackend {
            inner: SystemBackend::with(Os::Linux, env, launcher.clone()),
            log: backend_log.clone(),
        });
        let sys = FakeSystem(Arc::new(Mutex::new(system)));
        let probes: Rc<RefCell<VecDeque<SystemDark>>> = Rc::default();
        let probes_for_deps = probes.clone();
        let clock: Rc<std::cell::Cell<u64>> = Rc::default();
        let clock_for_deps = clock.clone();
        let end_state = Rc::new(RefCell::new(EndState::Normal(None)));
        let end_state_for_deps = end_state.clone();
        let mcp_messages: Arc<Mutex<VecDeque<McpMessage>>> = Arc::default();
        let messages = mcp_messages.clone();
        let mcp_sink: McpSink = Arc::new(move |m| messages.lock().unwrap().push_back(m));
        let ui = MainWindow::new().unwrap();
        let jobs: Rc<RefCell<VecDeque<Job>>> = Rc::default();
        let copied: Rc<RefCell<Vec<String>>> = Rc::default();
        let queue = jobs.clone();
        let picker = Rc::new(FakePicker::default());
        let shell = Shell::install(
            &ui,
            cfg,
            backend,
            Deps {
                clipboard: Box::new(MemClip(copied.clone())),
                runner: Box::new(move |job| queue.borrow_mut().push_back(job)),
                mcp_sink: mcp_sink.clone(),
                system_dark: sys.as_fn(),
                probe_runner: Box::new(move |f| probes_for_deps.borrow_mut().push_back(f)),
                clock: Box::new(move || clock_for_deps.get()),
                picker: picker.clone(),
                os: Os::current(),
                env: Env::new(&home_for_deps),
                end_state: Box::new(move |_| end_state_for_deps.borrow().clone()),
            },
        );
        if !has_geometry {
            ui.window().set_size(slint::LogicalSize::new(900.0, 600.0));
        }
        ui.show().unwrap();
        crate::shell::focus_initial(&ui);
        T {
            tmp,
            ui,
            shell,
            jobs,
            copied,
            launcher,
            picker,
            sys,
            probes,
            backend_log,
            mcp_messages,
            mcp_sink,
            clock,
            end_state,
        }
    }

    /// 別スレッドで行うはずの明暗の判定を、ここで実行して結果を戻す。何回行ったかを返す。
    fn run_probes(&self) -> usize {
        let mut n = 0;
        loop {
            let f = self.probes.borrow_mut().pop_front();
            let Some(f) = f else { break };
            let dark = f();
            self.shell.borrow_mut().system_dark_probed(dark);
            n += 1;
        }
        n
    }

    /// 時計を進めて、タイマーを動かす。
    fn advance(&self, d: Duration) {
        self.clock.set(self.clock.get() + d.as_millis() as u64);
        i_slint_backend_testing::mock_elapsed_time(d);
        slint::platform::update_timers_and_animations();
    }

    /// 仕事を順に実行して、結果をアプリに戻す (新しい仕事が出れば、それも)。
    fn pump(&self) {
        loop {
            let job = self.jobs.borrow_mut().pop_front();
            let Some(job) = job else { break };
            let result = job.run();
            self.shell.borrow_mut().dispatch(Input::JobDone(result));
        }
        self.settle();
    }

    /// 後回しの処理 (行の差し替え) を済ませる。
    fn settle(&self) {
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(5));
        slint::platform::update_timers_and_animations();
    }

    fn element(&self, id: &str) -> ElementHandle {
        ElementHandle::find_by_element_id(&self.ui, &format!("MainWindow::{id}"))
            .next()
            .unwrap_or_else(|| panic!("要素 {id} が無い"))
    }

    /// ツリー (`res-tree` / `file-tree`) の `row` 行目の中央の窓の座標 (論理 px)。`dx` は部品の左端から。
    fn row_pos(&self, tree: &str, row: usize, dx: f32) -> (f32, f32) {
        let el = self.element(tree);
        let p = el.absolute_position();
        (p.x + dx, p.y + 1.0 + 22.0 * row as f32 + 11.0)
    }

    fn pointer(&self, pos: (f32, f32), button: PointerEventButton) {
        let position = slint::LogicalPosition::new(pos.0, pos.1);
        let w = self.ui.window();
        w.dispatch_event(WindowEvent::PointerMoved { position });
        w.dispatch_event(WindowEvent::PointerPressed { position, button });
        w.dispatch_event(WindowEvent::PointerReleased { position, button });
    }

    fn click(&self, pos: (f32, f32)) {
        self.pointer(pos, PointerEventButton::Left);
    }

    fn key(&self, text: impl Into<slint::SharedString>) {
        let text: slint::SharedString = text.into();
        let w = self.ui.window();
        w.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        w.dispatch_event(WindowEvent::KeyReleased { text });
    }

    fn key_with_ctrl(&self, text: &str) {
        use slint::platform::Key;
        let w = self.ui.window();
        w.dispatch_event(WindowEvent::KeyPressed {
            text: Key::Control.into(),
        });
        self.key(text);
        w.dispatch_event(WindowEvent::KeyReleased {
            text: Key::Control.into(),
        });
    }

    fn file_texts(&self) -> Vec<String> {
        let m = self.ui.get_file_rows();
        (0..m.row_count())
            .map(|i| m.row_data(i).unwrap().text.to_string())
            .collect()
    }

    fn res_texts(&self) -> Vec<String> {
        let m = self.ui.get_res_rows();
        (0..m.row_count())
            .map(|i| m.row_data(i).unwrap().text.to_string())
            .collect()
    }

    fn config_json(&self) -> String {
        std::fs::read_to_string(self.tmp.path().join("rv").join("config.json")).unwrap_or_default()
    }
}

fn local(dir: &Path, name: &str) -> Resource {
    let mut r = Resource::new(ResourceType::Local);
    r.name = name.to_owned();
    r.path = dir.to_string_lossy().into_owned();
    r
}

/// フォルダ `docs` (中に `a.md`)、`b.txt`、`.hidden` を持つ一時のフォルダ。
fn sample_dir(root: &Path) -> PathBuf {
    let d = root.join("sample");
    std::fs::create_dir_all(d.join("docs")).unwrap();
    std::fs::write(d.join("docs/a.md"), "# a\n").unwrap();
    std::fs::write(d.join("b.txt"), "hello\n").unwrap();
    std::fs::write(d.join(".hidden"), "x\n").unwrap();
    d
}

// ---------------------------------------------------------------- 起動

#[test]
fn starts_with_empty_screen() {
    let t = T::new(|_| Vec::new());
    assert!(t.ui.window().size().width > 0);
    assert_eq!(t.res_texts(), Vec::<String>::new());
    assert_eq!(t.file_texts(), Vec::<String>::new());
    assert_eq!(t.ui.get_status_text(), "準備完了");
    assert!(!t.ui.get_status_error());
    // 最初のフォーカスはリソース一覧
    assert!(t.ui.get_res_focused());
    assert!(!t.ui.get_file_focused());
    // メニュー (項目の文言は menu.rs のテストで確かめる)
    assert_eq!(t.ui.get_menu_file_resource().row_count(), 3);
    assert_eq!(t.ui.get_menu_view().row_count(), 3);
    assert_eq!(t.ui.get_menu_html().row_count(), 3);
    assert_eq!(t.ui.get_menu_appearance().row_count(), 3);
    // 配色は palette() から入る (ライト)
    assert!(!t.ui.get_dark());
}

// ---------------------------------------------------------------- ローカル リソースの表示

impl T {
    fn res_selected(&self) -> Option<usize> {
        let m = self.ui.get_res_rows();
        (0..m.row_count()).find(|&i| m.row_data(i).unwrap().selected)
    }

    fn file_selected(&self) -> Option<usize> {
        let m = self.ui.get_file_rows();
        (0..m.row_count()).find(|&i| m.row_data(i).unwrap().selected)
    }
}

#[test]
fn selecting_local_resource_lists_files() {
    let t = T::new(|root| vec![local(&sample_dir(root), "sample")]);
    assert_eq!(t.res_texts(), ["sample"]);
    // リソースをクリックする。ファイル一覧は別スレッドの仕事なので、実行するまで空。
    t.click(t.row_pos("res-tree", 0, 80.0));
    t.settle();
    assert_eq!(t.res_selected(), Some(0));
    assert!(t.ui.get_res_focused());
    assert_eq!(t.file_texts(), Vec::<String>::new());
    assert!(t.ui.get_busy());
    t.pump();
    assert!(!t.ui.get_busy());
    // フォルダが先、隠しファイルは出さない
    assert_eq!(t.file_texts(), ["docs", "b.txt"]);
    assert!(
        t.ui.get_location().contains("sample"),
        "{}",
        t.ui.get_location()
    );
    // ファイル ツリーの行は、フォルダのアイコン (1) と、ファイルのアイコン (2)
    let rows = t.ui.get_file_rows();
    assert_eq!(rows.row_data(0).unwrap().icon, 1);
    assert!(rows.row_data(0).unwrap().has_children);
    assert_eq!(rows.row_data(1).unwrap().icon, 2);
}

// ---------------------------------------------------------------- ファイルを開く

#[test]
fn opening_a_file_asks_the_launcher() {
    let t = T::new(|root| vec![local(&sample_dir(root), "sample")]);
    t.click(t.row_pos("res-tree", 0, 80.0));
    t.pump();
    // b.txt (2 行目) をクリックしてから、ダブルクリックで開く。
    let pos = t.row_pos("file-tree", 1, 80.0);
    t.click(pos);
    t.click(pos);
    t.settle();
    assert_eq!(t.file_selected(), Some(1));
    assert!(t.ui.get_file_focused());
    assert!(!t.ui.get_res_focused());
    t.pump();
    let log = t.launcher.log.lock().unwrap().clone();
    assert_eq!(log.len(), 1, "{log:?}");
    assert!(log[0].contains("b.txt"), "{log:?}");
    assert!(
        t.ui.get_status_text().contains("b.txt"),
        "{}",
        t.ui.get_status_text()
    );
    assert!(!t.ui.get_status_error());
}

// ---------------------------------------------------------------- キー

#[test]
fn keys_go_to_the_model() {
    use slint::platform::Key;
    let t = T::new(|root| vec![local(&sample_dir(root), "sample")]);
    t.click(t.row_pos("res-tree", 0, 80.0));
    t.pump();
    // ファイル ツリーに移って、↓ で選び、→ でフォルダを開く
    t.click(t.row_pos("file-tree", 0, 80.0));
    t.settle();
    t.key(Key::DownArrow);
    assert_eq!(t.file_selected(), Some(1));
    t.key(Key::UpArrow);
    assert_eq!(t.file_selected(), Some(0));
    t.key(Key::RightArrow);
    t.pump();
    assert_eq!(t.file_texts(), ["docs", "a.md", "b.txt"]);
    // F5 は再読み込み (仕事が出て、待ちカーソルになる)
    t.key(Key::F5);
    assert!(t.ui.get_busy());
    t.pump();
    assert!(!t.ui.get_busy());
    // Ctrl+N は追加ダイアログ
    t.key_with_ctrl("n");
    t.settle();
    assert_eq!(t.ui.global::<Dlg>().get_kind(), 1);
}

// ---------------------------------------------------------------- 行の差し替えは後回し

#[test]
fn replacing_rows_is_deferred_after_click() {
    let t = T::new(|root| vec![local(&sample_dir(root), "sample")]);
    t.click(t.row_pos("res-tree", 0, 80.0));
    t.pump();
    // フォルダの開閉の印をクリックして開く (読み込みの仕事の結果で行が増える)。
    let mark = t.row_pos("file-tree", 0, 4.0 + 8.0);
    t.click(mark);
    t.pump();
    assert_eq!(t.file_texts(), ["docs", "a.md", "b.txt"]);
    // もう一度クリックして閉じる。行数が変わる差し替えは、クリックの処理の中では行わない。
    t.click(mark);
    assert_eq!(
        t.file_texts(),
        ["docs", "a.md", "b.txt"],
        "クリックの処理の中では差し替えない"
    );
    t.settle();
    assert_eq!(t.file_texts(), ["docs", "b.txt"]);
    assert_eq!(t.shell.borrow().app().file_rows().len(), 2);
}

// ---------------------------------------------------------------- 空き領域

#[test]
fn double_click_on_blank_area_of_resources_requests_add() {
    let t = T::new(|root| vec![local(&sample_dir(root), "sample")]);
    let el = t.element("res-tree");
    let (p, sz) = (el.absolute_position(), el.size());
    let blank = (p.x + 80.0, p.y + sz.height - 40.0);
    t.click(blank);
    t.click(blank);
    t.settle();
    // 追加ダイアログが開く
    assert_eq!(t.ui.global::<Dlg>().get_kind(), 1);
    // 閉じる。行の上のダブルクリックは何もしない
    t.key(slint::platform::Key::Escape);
    t.settle();
    assert_eq!(t.ui.global::<Dlg>().get_kind(), 0);
    let row = t.row_pos("res-tree", 0, 80.0);
    t.click(row);
    t.click(row);
    t.settle();
    assert_eq!(t.ui.global::<Dlg>().get_kind(), 0);
}

#[test]
fn clicking_blank_area_moves_model_focus() {
    use rviewer_core::model::Pane;
    let t = T::new(|root| vec![local(&sample_dir(root), "sample")]);
    assert_eq!(t.shell.borrow().app().focus(), Pane::Resources);
    // 右のツリーの空いた所のクリックで、モデルのフォーカスも右に移る
    let el = t.element("file-tree");
    let (p, sz) = (el.absolute_position(), el.size());
    t.click((p.x + 80.0, p.y + sz.height - 40.0));
    t.settle();
    assert!(t.ui.get_file_focused());
    assert_eq!(t.shell.borrow().app().focus(), Pane::Files);
    // ダイアログを閉じると、右のツリーにフォーカスが戻る
    t.open_add();
    t.press(slint::platform::Key::Escape);
    assert!(t.ui.get_file_focused());
    // 左の空いた所をクリックすると、左に戻る
    let el = t.element("res-tree");
    let (p, sz) = (el.absolute_position(), el.size());
    t.click((p.x + 80.0, p.y + sz.height - 40.0));
    t.settle();
    assert!(t.ui.get_res_focused());
    assert_eq!(t.shell.borrow().app().focus(), Pane::Resources);
}

// ---------------------------------------------------------------- 選択行の追従スクロールと PageDown

#[test]
fn selection_scrolls_into_view() {
    use slint::platform::Key;
    let t = T::new(|root| {
        let d = root.join("many");
        std::fs::create_dir_all(&d).unwrap();
        for i in 0..80 {
            std::fs::write(d.join(format!("f{i:02}.txt")), "x").unwrap();
        }
        vec![local(&d, "many")]
    });
    t.click(t.row_pos("res-tree", 0, 80.0));
    t.pump();
    t.click(t.row_pos("file-tree", 0, 80.0));
    t.settle();
    assert_eq!(t.ui.get_file_scroll_y(), 0.0);
    // PageDown は、見えている行数だけ動く
    let page = t.ui.get_file_page_rows();
    assert!(page > 5, "{page}");
    t.key(Key::PageDown);
    assert_eq!(t.file_selected(), Some(page as usize));
    // End で最後の行を選ぶと、見える位置までスクロールする
    t.key(Key::End);
    assert_eq!(t.file_selected(), Some(79));
    // 最後の行の下端が、ツリーの見える範囲の中に入る
    let tree_h = t.element("file-tree").size().height;
    let bottom = 80.0 * 22.0 + t.ui.get_file_scroll_y();
    assert!(
        bottom <= tree_h && bottom > tree_h - 22.0 - 4.0,
        "{bottom} / {tree_h}"
    );
    t.key(Key::Home);
    assert_eq!(t.ui.get_file_scroll_y(), 0.0);
}

// ---------------------------------------------------------------- git リソースの右クリック

fn have_git() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

#[test]
fn context_menu_of_git_resource_only() {
    if !have_git() {
        return;
    }
    let t = T::new(|root| {
        let mut g = Resource::new(ResourceType::Git);
        g.url = sample_repo(root);
        vec![local(&sample_dir(root), "sample"), g]
    });
    let labels = |t: &T| -> Vec<String> {
        t.ui.get_res_ctx_items()
            .iter()
            .map(|s| s.to_string())
            .collect()
    };
    // local の行には出さない
    t.pointer(t.row_pos("res-tree", 0, 80.0), PointerEventButton::Right);
    t.settle();
    assert!(labels(&t).is_empty());
    // git の行には「ブランチ一覧を更新」。選択は移さない
    t.pointer(t.row_pos("res-tree", 1, 80.0), PointerEventButton::Right);
    t.settle();
    assert_eq!(labels(&t), ["ブランチ一覧を更新"]);
    assert_eq!(t.res_selected(), None);
    // 選ぶと、ブランチ一覧の取得の仕事が出る
    t.ui.invoke_res_ctx_activated(0);
    assert!(t.ui.get_busy());
    t.pump();
    assert_eq!(t.res_texts()[2..], ["main", "develop", "feature/ui"]);
}

// ---------------------------------------------------------------- 終了

#[test]
fn quit_saves_size_and_sash_and_close_button_quits() {
    let t = T::new(|root| vec![local(&sample_dir(root), "sample")]);
    t.ui.set_split_pos(321.0);
    // Ctrl+Q で、大きさ (論理 px) と分割の位置を保存して終了する
    t.key_with_ctrl("q");
    let json = t.config_json();
    assert!(json.contains("\"geometry\": \"900x600\""), "{json}");
    assert!(json.contains("\"sash\": 321"), "{json}");
    // ウィンドウを閉じるボタンも同じ扱い
    t.ui.set_split_pos(200.0);
    t.ui.window().dispatch_event(WindowEvent::CloseRequested);
    assert!(
        t.config_json().contains("\"sash\": 200"),
        "{}",
        t.config_json()
    );
}

/// ディスプレイが 1 台のときの窓の位置。
fn window_at(x: i32, y: i32) -> WindowPosition {
    let display = Display {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };
    WindowPosition::new(x, y, vec![display])
}

/// 前回の大きさ (`812x500`) と位置 (120, 80) が保存されている状態で起動する。
fn with_saved_window() -> T {
    T::with(
        |_| Vec::new(),
        |c| {
            c.geometry = "812x500".into();
            c.window_position = Some(window_at(120, 80));
        },
        Some(false),
    )
}

/// 保存された `config.json` の (大きさ, 位置, 分割の位置)。
fn saved_window(t: &T) -> (String, Option<WindowPosition>, i64) {
    let dir = t.tmp.path().join("rv");
    let env = Env::new(t.tmp.path()).with("RVIEWER_DIR", dir.to_str().unwrap());
    let cfg = Config::at(Os::Linux, &env).load();
    (cfg.geometry, cfg.window_position, cfg.sash)
}

#[test]
fn quit_saves_position_and_displays() {
    let t = with_saved_window();
    *t.end_state.borrow_mut() = EndState::Normal(Some(window_at(-30, 400)));
    t.ui.window()
        .set_size(slint::LogicalSize::new(900.0, 600.0));
    t.key_with_ctrl("q");
    assert_eq!(
        saved_window(&t),
        ("900x600".into(), Some(window_at(-30, 400)), 250)
    );
    // ウィンドウを閉じるボタンも同じ扱い
    *t.end_state.borrow_mut() = EndState::Normal(Some(window_at(7, 8)));
    t.ui.window().dispatch_event(WindowEvent::CloseRequested);
    assert_eq!(saved_window(&t).1, Some(window_at(7, 8)));
}

/// 位置が取れないとき (Wayland) は、大きさだけを保存し、前の位置を残す。
#[test]
fn quit_without_position_keeps_the_previous_one() {
    let t = with_saved_window();
    t.ui.window()
        .set_size(slint::LogicalSize::new(900.0, 600.0));
    t.key_with_ctrl("q");
    assert_eq!(
        saved_window(&t),
        ("900x600".into(), Some(window_at(120, 80)), 250)
    );
}

/// 最大化か最小化のまま終了したら、大きさも位置も前の値を残す。分割の位置は保存する。
#[test]
fn quit_maximized_or_minimized_keeps_size_and_position() {
    let t = with_saved_window();
    *t.end_state.borrow_mut() = EndState::NotNormal;
    t.ui.window()
        .set_size(slint::LogicalSize::new(1920.0, 1000.0));
    t.ui.set_split_pos(321.0);
    t.key_with_ctrl("q");
    assert_eq!(
        saved_window(&t),
        ("812x500".into(), Some(window_at(120, 80)), 321)
    );
}

// ---------------------------------------------------------------- 外観とウィンドウ

fn rgb(c: u32) -> slint::Color {
    slint::Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn set_appearance(t: &T, v: &str) {
    t.shell
        .borrow_mut()
        .dispatch(Input::Command(Cmd::SetAppearance(v.into())));
}

/// 外観が dark の設定で起動すると、最初からダークの配色。判定は呼ばれない (xviewer の test_appearance_dark_at_start)。
#[test]
fn dark_at_start() {
    let t = T::with(
        |_| Vec::new(),
        |c| c.appearance = "dark".into(),
        Some(false),
    );
    assert!(t.ui.get_dark());
    assert_eq!(
        t.ui.global::<crate::Pal>().get_bg(),
        rgb(rviewer_core::appearance::palette(true).bg)
    );
    // ダイアログの膜の色も表から入る
    assert_eq!(
        t.ui.global::<crate::Pal>().get_scrim(),
        rgb(rviewer_core::appearance::palette(true).scrim)
    );
}

/// メニューからの切り替え。light にすればライトの配色になり、保存の予約が入る (test_set_appearance_light、
/// test_appearance_menu)。
#[test]
fn menu_switches_appearance_and_saves_later() {
    let t = T::with(|_| Vec::new(), |c| c.appearance = "dark".into(), Some(true));
    assert!(t.ui.get_dark());
    set_appearance(&t, "light");
    assert!(!t.ui.get_dark());
    assert_eq!(
        t.ui.global::<crate::Pal>().get_bg(),
        rgb(rviewer_core::appearance::palette(false).bg)
    );
    set_appearance(&t, "dark");
    assert!(t.ui.get_dark());
    // 保存は 1 秒後 (すぐには書かない)
    assert!(!t.config_json().contains("\"appearance\": \"dark\""));
    t.advance(Duration::from_millis(900));
    assert!(!t.config_json().contains("\"appearance\": \"dark\""));
    t.advance(Duration::from_millis(200));
    assert!(
        t.config_json().contains("\"appearance\": \"dark\""),
        "{}",
        t.config_json()
    );
    // メニューのラジオ印も追従する
    let m = t.ui.get_menu_appearance();
    let titles: Vec<String> = (0..3)
        .map(|i| m.row_data(i).unwrap().title.to_string())
        .collect();
    assert!(
        titles.iter().filter(|s| s.contains('●')).count() == 1,
        "{titles:?}"
    );
}

/// system のとき、2 秒ごとに判定して、変われば配色が変わる。判定は UI スレッドで呼ばれず、
/// 結果が戻るまで配色は変わらない (test_follow_system_appearance)。
#[test]
fn follows_system_every_two_seconds() {
    let t = T::with(|_| Vec::new(), |_| {}, Some(false));
    assert!(!t.ui.get_dark());
    assert_eq!(t.probes.borrow().len(), 0);
    t.sys.set(Some(true));
    t.advance(APPEARANCE_POLL - Duration::from_millis(100));
    assert_eq!(t.probes.borrow().len(), 0, "2 秒たつまで調べない");
    t.advance(Duration::from_millis(100));
    assert_eq!(t.probes.borrow().len(), 1);
    assert!(!t.ui.get_dark(), "判定の結果が戻るまでは変わらない");
    // 判定の途中に次の周期が来ても、重ねて始めない
    t.advance(APPEARANCE_POLL);
    assert_eq!(t.probes.borrow().len(), 1);
    assert_eq!(t.run_probes(), 1);
    assert!(t.ui.get_dark());
    // 戻る (次の周期)
    t.sys.set(Some(false));
    t.advance(APPEARANCE_POLL);
    t.run_probes();
    assert!(!t.ui.get_dark());
    // 外観を固定すると追従しない (調べもしない)
    set_appearance(&t, "light");
    t.sys.set(Some(true));
    t.advance(APPEARANCE_POLL * 2);
    assert_eq!(t.run_probes(), 0);
    assert!(!t.ui.get_dark());
    // 判定の結果が来ても、固定なら変えない
    t.shell.borrow_mut().system_dark_probed(Some(true));
    assert!(!t.ui.get_dark());
}

/// 追従中に判定が失敗 (None) しても、今の外観を保つ (test_system_check_failure_keeps_appearance)。
#[test]
fn failed_probe_keeps_appearance() {
    let t = T::with(|_| Vec::new(), |_| {}, Some(true));
    assert!(t.ui.get_dark());
    t.sys.set(None);
    t.advance(APPEARANCE_POLL);
    t.run_probes();
    assert!(t.ui.get_dark());
    t.shell.borrow_mut().system_dark_probed(None);
    assert!(t.ui.get_dark());
}

/// 起動時に判定できなければ、ライトで始め、あとの判定で追従する。
#[test]
fn unknown_at_start_then_follows() {
    let t = T::with(|_| Vec::new(), |_| {}, None);
    assert!(!t.ui.get_dark());
    t.sys.set(Some(true));
    t.advance(APPEARANCE_POLL);
    t.run_probes();
    assert!(t.ui.get_dark());
}

/// 「システムに合わせる」を選んでも判定を待たない。最後に取れた値で先に切り替え、すぐ別スレッドで
/// 調べ直す (test_choose_system_does_not_block)。固定のあいだに OS が変わっていても、結果が戻れば追従する。
#[test]
fn choosing_system_does_not_block() {
    let t = T::with(
        |_| Vec::new(),
        |c| c.appearance = "light".into(),
        Some(true),
    );
    assert!(!t.ui.get_dark());
    set_appearance(&t, "system");
    // 起動時は判定していない (固定だった) ので、値が分からず今の配色 (ライト) のまま。調べ直しは始まっている
    assert!(!t.ui.get_dark());
    assert_eq!(t.probes.borrow().len(), 1);
    t.run_probes();
    assert!(t.ui.get_dark());
    // 固定にして、また system にすると、最後に取れた値 (ダーク) ですぐに切り替わる
    set_appearance(&t, "light");
    assert!(!t.ui.get_dark());
    t.sys.set(Some(false));
    set_appearance(&t, "system");
    assert!(t.ui.get_dark(), "判定を待たず、最後に取れた値で切り替える");
    t.run_probes();
    assert!(!t.ui.get_dark());
}

/// Windows 以外ではタイトル バーの処理は何もしない (test_title_bar_dark_noop_off_windows)。
#[cfg(not(windows))]
#[test]
fn title_bar_is_noop_off_windows() {
    let t = T::new(|_| Vec::new());
    assert!(!crate::winos::apply_chrome(t.ui.window(), Some(true), true));
    assert!(!t.shell.borrow().apply_chrome());
}

/// ウィンドウのアイコンが設定されている (test_wm_class_and_icon の、アイコンの件)。
#[test]
fn window_has_icon() {
    let t = T::new(|_| Vec::new());
    let size = t.ui.get_app_icon().size();
    assert!(size.width >= 16 && size.height >= 16, "{size:?}");
}

/// 起動時に、保存した大きさと分割の位置が戻る。無ければ既定 (1000x650)。位置は `placement` が戻す。
#[test]
fn restores_size_and_sash_at_start() {
    let t = T::with(
        |_| Vec::new(),
        |c| {
            c.geometry = "812x500".into();
            c.sash = 333;
        },
        Some(false),
    );
    let s =
        t.ui.window()
            .size()
            .to_logical(t.ui.window().scale_factor());
    assert_eq!((s.width, s.height), (812.0, 500.0));
    assert_eq!(t.ui.get_split_pos(), 333.0);
    // 保存が無ければ既定 (1000x650)
    assert_eq!(crate::session::DEFAULT_SIZE, (1000.0, 650.0));
    let t = T::with(|_| Vec::new(), |_| {}, Some(false));
    assert_eq!(t.ui.get_split_pos(), 250.0);
}

/// 終了 (Ctrl+Q、窓の閉じるボタン) で、SSH の接続を閉じる (`close_all`)。
#[test]
fn quit_closes_connections() {
    let t = T::new(|_| Vec::new());
    assert!(t.backend_log.lock().unwrap().is_empty());
    t.key_with_ctrl("q");
    assert_eq!(*t.backend_log.lock().unwrap(), ["close_all"]);
    t.ui.window().dispatch_event(WindowEvent::CloseRequested);
    assert_eq!(t.backend_log.lock().unwrap().len(), 2);
}

/// 場所の変更は 1 秒後、リソースの変更はすぐ保存する。
#[test]
fn saves_location_later_and_resources_at_once() {
    let t = T::new(|root| vec![local(&sample_dir(root), "sample")]);
    t.shell
        .borrow_mut()
        .dispatch(Input::Command(Cmd::ToggleHidden));
    assert!(
        !t.config_json().contains("show_hidden\": true"),
        "{}",
        t.config_json()
    );
    t.advance(Duration::from_millis(1100));
    assert!(
        t.config_json().contains("\"show_hidden\": true"),
        "{}",
        t.config_json()
    );
    // リソースの追加はすぐ保存する
    let dir = t.tmp.path().join("sample");
    t.shell
        .borrow_mut()
        .dispatch(Input::ResourceAdded(local(&dir, "second")));
    assert!(t.config_json().contains("second"), "{}", t.config_json());
}

// ---------------------------------------------------------------- 右クリック

#[test]
fn context_menu_copies_path() {
    let t = T::new(|root| vec![local(&sample_dir(root), "sample")]);
    t.click(t.row_pos("res-tree", 0, 80.0));
    t.pump();
    t.pointer(t.row_pos("file-tree", 1, 80.0), PointerEventButton::Right);
    t.settle();
    let items: Vec<String> =
        t.ui.get_file_ctx_items()
            .iter()
            .map(|s| s.to_string())
            .collect();
    assert_eq!(items, ["開く", "パスをコピー"]);
    // 右クリックした行が選ばれる
    assert_eq!(t.file_selected(), Some(1));
    // 項目の「パスをコピー」を選ぶ (メニューの表示そのものは Slint の部品)
    t.ui.invoke_file_ctx_activated(1);
    assert_eq!(t.copied.borrow().as_slice(), ["b.txt"]);
}

// ---------------------------------------------------------------- ダイアログ

impl T {
    fn dlg(&self) -> Dlg<'_> {
        self.ui.global::<Dlg>()
    }

    /// 1 文字ずつ打つ (フォーカスのある入力欄に入る)。
    fn type_text(&self, text: &str) {
        for c in text.chars() {
            self.key(c.to_string());
        }
        self.settle();
    }

    fn press(&self, k: slint::platform::Key) {
        self.key(k);
        self.settle();
    }

    /// ダイアログを開く (Ctrl+N)。
    fn open_add(&self) {
        self.key_with_ctrl("n");
        self.settle();
    }

    fn answers(&self) -> Vec<String> {
        self.shell.borrow().answers.clone()
    }

    fn open_dir(&self, name: &str) -> String {
        let d = self.tmp.path().join(name);
        std::fs::create_dir_all(&d).unwrap();
        d.to_string_lossy().into_owned()
    }

    fn radio(&self, i: usize) -> ElementHandle {
        ElementHandle::find_by_element_type_name(&self.ui, "Radio")
            .nth(i)
            .expect("ラジオが無い")
    }

    fn click_el(&self, el: &ElementHandle) {
        let (p, s) = (el.absolute_position(), el.size());
        self.click((p.x + s.width / 2.0, p.y + s.height / 2.0));
    }
}

use slint::platform::Key as K;

#[test]
fn add_dialog_local_enter_adds_and_returns_focus() {
    let t = T::new(|_| Vec::new());
    t.open_add();
    assert_eq!(t.dlg().get_kind(), 1);
    assert_eq!(t.dlg().get_title(), "リソースの追加");
    // 初期フォーカスはフォルダの欄 (そのまま打てる)
    let dir = t.open_dir("docs");
    t.type_text(&dir);
    assert_eq!(t.dlg().get_f_path(), dir);
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 0);
    // 表示名は自動 (フォルダの名前)
    assert_eq!(t.res_texts(), ["docs"]);
    let json = t.config_json();
    assert!(json.contains("\"name\": \"docs\""), "{json}");
    assert!(
        t.shell.borrow().answers[0].starts_with("ResourceAdded"),
        "{:?}",
        t.answers()
    );
    // フォーカスはリソース一覧に戻る
    assert!(t.ui.get_res_focused());
}

#[test]
fn escape_and_cancel_button_close_without_answer() {
    let t = T::new(|_| Vec::new());
    t.open_add();
    t.type_text("/tmp/x");
    t.press(K::Escape);
    assert_eq!(t.dlg().get_kind(), 0);
    assert!(t.answers().is_empty());
    assert_eq!(t.res_texts(), Vec::<String>::new());
    // 開き直すと、前の入力は残らない
    t.open_add();
    assert_eq!(t.dlg().get_f_path(), "");
    // 「キャンセル」ボタン
    t.dlg().invoke_cancel();
    t.settle();
    assert_eq!(t.dlg().get_kind(), 0);
    assert!(t.answers().is_empty());
}

#[test]
fn keys_do_not_reach_the_tree_while_dialog_is_open() {
    let t = T::new(|root| {
        let d = sample_dir(root);
        vec![local(&d, "a"), local(&d, "b"), local(&d, "c")]
    });
    t.click(t.row_pos("res-tree", 0, 80.0));
    t.pump();
    assert_eq!(t.res_selected(), Some(0));
    t.open_add();
    // 矢印、F5、Delete、Ctrl+N、Ctrl+Q は、ツリーにもモデルにも届かない
    t.press(K::DownArrow);
    t.press(K::DownArrow);
    t.press(K::F5);
    t.key_with_ctrl("n");
    t.key_with_ctrl("q");
    t.settle();
    assert_eq!(t.res_selected(), Some(0));
    assert!(!t.ui.get_busy());
    assert!(
        !t.config_json().contains("geometry"),
        "終了していない: {}",
        t.config_json()
    );
    assert_eq!(t.dlg().get_kind(), 1);
    // ダイアログの外のクリックも下に届かない (膜が止める)
    t.click(t.row_pos("res-tree", 2, 80.0));
    t.settle();
    assert_eq!(t.res_selected(), Some(0));
    // メニューも使えない
    t.ui.invoke_menu_activated(crate::menu::id::REFRESH.into());
    assert!(!t.ui.get_busy());
    t.press(K::Escape);
    // 閉じれば、ツリーのキーが効く
    t.press(K::DownArrow);
    assert_eq!(t.res_selected(), Some(1));
}

#[test]
fn switching_kind_swaps_fields_and_focus() {
    let t = T::new(|_| Vec::new());
    t.open_add();
    assert_eq!(t.dlg().get_f_type(), 0);
    // ラジオをクリックして SSH にする。接続先の欄にフォーカスが移る
    t.click_el(&t.radio(1));
    t.settle();
    assert_eq!(t.dlg().get_f_type(), 1);
    t.type_text("user@srv");
    assert_eq!(t.dlg().get_f_host(), "user@srv");
    assert_eq!(t.dlg().get_f_path(), "");
    // git にする
    t.click_el(&t.radio(2));
    t.settle();
    assert_eq!(t.dlg().get_f_type(), 2);
    t.type_text("x");
    assert_eq!(t.dlg().get_f_url(), "x");
    // ローカルに戻す
    t.click_el(&t.radio(0));
    t.settle();
    assert_eq!(t.dlg().get_f_type(), 0);
    // 欄の値は種別ごとに残る
    assert_eq!(t.dlg().get_f_host(), "user@srv");
    // SSH で登録する (表示名は ホスト:最後のフォルダ)
    t.click_el(&t.radio(1));
    t.settle();
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 0);
    assert_eq!(t.res_texts(), ["user@srv:~"]);
    let json = t.config_json();
    assert!(
        json.contains("\"type\": \"ssh\"") && json.contains("\"host\": \"user@srv\""),
        "{json}"
    );
}

#[test]
fn validation_errors_keep_dialog_open() {
    let t = T::new(|_| Vec::new());
    t.open_add();
    // フォルダが空
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 1);
    assert_eq!(t.dlg().get_f_error(), "フォルダを指定してください。");
    // SSH: 接続先が空
    t.click_el(&t.radio(1));
    t.settle();
    t.press(K::Return);
    assert_eq!(t.dlg().get_f_error(), "接続先を指定してください。");
    // ポートが数字でない
    t.dlg().set_f_host("srv".into());
    t.dlg().set_f_port("22a".into());
    t.press(K::Return);
    assert_eq!(t.dlg().get_f_error(), "ポートは数字で指定してください。");
    // git: URL が空
    t.click_el(&t.radio(2));
    t.settle();
    t.press(K::Return);
    assert_eq!(t.dlg().get_f_error(), "URL を指定してください。");
    assert_eq!(t.dlg().get_kind(), 1);
    assert!(t.answers().is_empty());
    // 直せば通る
    t.type_text("https://github.com/o/repo.git");
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 0);
    // git の行は、ブランチ読み込み前の目印の行 ("...") を持つ
    assert_eq!(t.res_texts(), ["repo", "..."]);
}

#[test]
fn missing_local_folder_asks_before_registering() {
    let t = T::new(|_| Vec::new());
    t.open_add();
    let missing = t.tmp.path().join("nothing").to_string_lossy().into_owned();
    t.type_text(&missing);
    t.press(K::Return);
    // 確認 (このまま登録しますか?)
    assert_eq!(t.dlg().get_kind(), 1);
    let msg = t.dlg().get_sub_message().to_string();
    assert!(
        msg.starts_with("フォルダが見つかりません:") && msg.ends_with("このまま登録しますか?"),
        "{msg}"
    );
    // いいえ (Esc): 入力に戻る。入力は残っている
    t.press(K::Escape);
    assert_eq!(t.dlg().get_sub_message(), "");
    assert_eq!(t.dlg().get_kind(), 1);
    assert_eq!(t.dlg().get_f_path(), missing);
    assert!(t.answers().is_empty());
    // もう一度 OK → はい (Enter)
    t.press(K::Return);
    assert!(!t.dlg().get_sub_message().is_empty());
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 0);
    assert_eq!(t.res_texts(), ["nothing"]);
}

#[test]
fn git_url_judgement_follows_typing() {
    let t = T::new(|_| Vec::new());
    t.open_add();
    t.click_el(&t.radio(2));
    t.settle();
    assert_eq!(t.dlg().get_f_info(), "");
    t.type_text("https://github.com/o/r");
    assert_eq!(t.dlg().get_f_info(), "判定: GitHub / https / github.com");
    t.dlg().set_f_url("".into());
    t.type_text("git@gitlab.com:g/r.git");
    assert_eq!(t.dlg().get_f_info(), "判定: GitLab / ssh / gitlab.com");
}

#[test]
fn browse_puts_picked_folder_into_field() {
    let t = T::new(|_| Vec::new());
    t.open_add();
    t.type_text("/start");
    t.dlg().invoke_browse();
    assert_eq!(t.picker.calls.borrow().len(), 1);
    assert_eq!(t.picker.calls.borrow()[0].0, "/start");
    let dir = t.open_dir("picked");
    let (_, done) = t.picker.calls.borrow_mut().pop().unwrap();
    done(Some(dir.clone()));
    assert_eq!(t.dlg().get_f_path(), dir);
    // 取り消しは欄をそのままにする
    t.dlg().invoke_browse();
    let (_, done) = t.picker.calls.borrow_mut().pop().unwrap();
    done(None);
    assert_eq!(t.dlg().get_f_path(), dir);
    // 閉じたあとの答えは捨てる (次のダイアログに入らない)
    t.dlg().invoke_browse();
    let (_, late) = t.picker.calls.borrow_mut().pop().unwrap();
    t.press(K::Escape);
    t.open_add();
    late(Some("/late".into()));
    assert_eq!(t.dlg().get_f_path(), "");
    t.press(K::Escape);
}

#[test]
fn edit_dialog_returns_resource_edited_with_same_id() {
    let t = T::new(|root| vec![local(&sample_dir(root), "sample")]);
    t.click(t.row_pos("res-tree", 0, 80.0));
    t.pump();
    t.ui.invoke_button("edit".into());
    t.settle();
    assert_eq!(t.dlg().get_kind(), 1);
    assert_eq!(t.dlg().get_title(), "リソースの編集");
    assert_eq!(t.dlg().get_f_name(), "sample");
    let before = t.dlg().get_f_path().to_string();
    assert!(before.ends_with("sample"), "{before}");
    // 表示名を変えて OK
    t.dlg().set_f_name("renamed".into());
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 0);
    assert_eq!(t.res_texts(), ["renamed"]);
    assert!(
        t.answers()[0].starts_with("ResourceEdited"),
        "{:?}",
        t.answers()
    );
    // 取り消しは変えない
    t.ui.invoke_button("edit".into());
    t.settle();
    t.dlg().set_f_name("x".into());
    t.press(K::Escape);
    assert_eq!(t.res_texts(), ["renamed"]);
}

#[test]
fn remove_confirmation_yes_and_no() {
    let t = T::new(|root| vec![local(&sample_dir(root), "sample")]);
    t.click(t.row_pos("res-tree", 0, 80.0));
    t.pump();
    t.ui.invoke_button("remove".into());
    t.settle();
    assert_eq!(t.dlg().get_kind(), 2);
    assert!(t.dlg().get_yes_no());
    assert_eq!(t.dlg().get_title(), "確認");
    assert_eq!(
        t.dlg().get_message(),
        "「sample」を一覧から削除しますか?\n(ファイルそのものは削除しません)"
    );
    // いいえ (Esc)
    t.press(K::Escape);
    assert_eq!(t.res_texts(), ["sample"]);
    // はい (Enter)
    t.ui.invoke_button("remove".into());
    t.settle();
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 0);
    assert_eq!(t.res_texts(), Vec::<String>::new());
    assert!(
        t.answers()[0].starts_with("RemoveConfirmed"),
        "{:?}",
        t.answers()
    );
}

fn ask_password(retry: bool) -> Request {
    Request::AskPassword {
        ask: 7,
        title: "SSH 認証".into(),
        prompt: if retry {
            "srv\nパスワードが違います。もう一度入力してください:".into()
        } else {
            "srv\n鍵で認証できませんでした。パスワード:".into()
        },
        retry,
    }
}

use rviewer_core::model::Request;

#[test]
fn password_dialog_hides_input_and_answers() {
    let t = T::new(|_| Vec::new());
    t.shell.borrow_mut().show_request(ask_password(false));
    t.settle();
    assert_eq!(t.dlg().get_kind(), 3);
    assert!(t.dlg().get_password());
    assert_eq!(t.dlg().get_title(), "SSH 認証");
    assert!(t.dlg().get_message().contains("鍵で認証できませんでした"));
    t.type_text("s3cret");
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 0);
    assert_eq!(
        t.answers(),
        ["Password { ask: 7, password: Some(\"s3cret\") }"]
    );
    // 入力は消してある
    assert_eq!(t.dlg().get_text(), "");
    // 取り消しは None
    t.shell.borrow_mut().show_request(ask_password(true));
    t.settle();
    assert!(t.dlg().get_message().contains("パスワードが違います"));
    t.type_text("x");
    t.press(K::Escape);
    assert_eq!(t.answers()[1], "Password { ask: 7, password: None }");
    assert_eq!(t.dlg().get_text(), "");
}

#[test]
fn host_key_dialog_shows_fingerprint_and_answers() {
    let t = T::new(|_| Vec::new());
    let req = || {
        Request::ConfirmHostKey {
        ask: 3,
        title: "ホスト鍵の確認".into(),
        message: "srv のホスト鍵は未登録です。\n\nssh-ed25519\nSHA256:abc\n\nこの鍵を信頼して接続しますか?\n(rviewer の known_hosts に記録します)".into(),
        host: "srv".into(),
        key_type: "ssh-ed25519".into(),
        fingerprint: "SHA256:abc".into(),
    }
    };
    t.shell.borrow_mut().show_request(req());
    t.settle();
    assert_eq!(t.dlg().get_kind(), 2);
    assert!(t.dlg().get_yes_no());
    assert!(t.dlg().get_message().contains("SHA256:abc"));
    assert!(t.dlg().get_message().contains("ssh-ed25519"));
    t.press(K::Return);
    assert_eq!(t.answers()[0], "HostKey { ask: 3, accept: true }");
    t.shell.borrow_mut().show_request(req());
    t.settle();
    t.press(K::Escape);
    assert_eq!(t.answers()[1], "HostKey { ask: 3, accept: false }");
    assert_eq!(t.dlg().get_kind(), 0);
}

#[test]
fn memo_command_dialog_trims_and_ignores_empty() {
    let t = T::new(|_| Vec::new());
    t.ui.invoke_menu_activated(crate::menu::id::MEMO_COMMAND.into());
    t.settle();
    assert_eq!(t.dlg().get_kind(), 3);
    assert!(!t.dlg().get_password());
    assert_eq!(t.dlg().get_title(), "テキストを開くコマンド");
    assert!(t.dlg().get_message().contains("{file}"));
    // 初期値は今のコマンド。消して打ち直す
    let initial = t.dlg().get_text().to_string();
    assert!(!initial.is_empty());
    t.dlg().set_text("  mycmd {file} ".into());
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 0);
    assert!(
        t.config_json()
            .contains("\"memo_command\": \"mycmd {file}\""),
        "{}",
        t.config_json()
    );
    // 空は無視する
    t.ui.invoke_menu_activated(crate::menu::id::MEMO_COMMAND.into());
    t.settle();
    t.dlg().set_text("   ".into());
    t.press(K::Return);
    assert!(
        t.config_json()
            .contains("\"memo_command\": \"mycmd {file}\"")
    );
    // 取り消し
    t.ui.invoke_menu_activated(crate::menu::id::MEMO_COMMAND.into());
    t.settle();
    t.dlg().set_text("other".into());
    t.press(K::Escape);
    assert!(!t.config_json().contains("other"));
}

#[test]
fn about_and_error_dialogs_close_with_enter_or_escape() {
    let t = T::new(|_| Vec::new());
    t.ui.invoke_menu_activated(crate::menu::id::ABOUT.into());
    t.settle();
    assert_eq!(t.dlg().get_kind(), 5);
    assert_eq!(t.dlg().get_title(), "バージョン情報");
    assert!(t.dlg().get_message().contains(env!("CARGO_PKG_VERSION")));
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 0);
    t.ui.invoke_menu_activated(crate::menu::id::ABOUT.into());
    t.settle();
    t.press(K::Escape);
    assert_eq!(t.dlg().get_kind(), 0);
    // エラー
    t.shell.borrow_mut().show_request(Request::Error {
        title: "rviewer".into(),
        message: "壊れました".into(),
    });
    t.settle();
    assert_eq!(t.dlg().get_kind(), 2);
    assert!(!t.dlg().get_yes_no());
    assert_eq!(t.dlg().get_message(), "壊れました");
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 0);
    assert!(t.answers().is_empty());
}

impl T {
    fn open_help(&self) {
        self.ui.invoke_menu_activated(crate::menu::id::HELP.into());
        self.settle();
    }

    /// 説明の文が `text` の行の、窓の中での上端と下端 (スクロールで変わる)。
    /// 範囲の外に隠れた行は `None`。
    fn help_line(&self, text: &str) -> Option<(f32, f32)> {
        let el = ElementHandle::find_by_accessible_label(&self.ui, text).next()?;
        let y = el.absolute_position().y;
        Some((y, y + el.size().height))
    }

    /// 説明のスクロールする範囲の上端と下端。
    fn help_view(&self) -> (f32, f32) {
        let el = ElementHandle::find_by_element_id(&self.ui, "DialogLayer::help-sv")
            .next()
            .expect("説明の表示が無い");
        let y = el.absolute_position().y;
        (y, y + el.size().height)
    }
}

#[test]
fn help_dialog_opens_and_closes_with_enter_escape_or_ok() {
    let t = T::new(|_| Vec::new());
    for close in [Some(K::Return), Some(K::Escape), None] {
        t.open_help();
        assert_eq!(t.dlg().get_kind(), 6);
        assert_eq!(t.dlg().get_title(), "rviewer について");
        let lines = rviewer_core::help::lines();
        assert_eq!(t.dlg().get_help_lines().row_count(), lines.len());
        match close {
            Some(k) => t.press(k),
            None => {
                let ok = ElementHandle::find_by_element_id(&t.ui, "DialogLayer::help-ok")
                    .next()
                    .expect("OK が無い");
                t.click_el(&ok);
                t.settle();
            }
        }
        assert_eq!(t.dlg().get_kind(), 0);
    }
    assert!(t.answers().is_empty());
}

#[test]
fn help_dialog_scrolls_within_both_ends_in_the_smallest_window() {
    let t = T::new(|_| Vec::new());
    t.ui.window()
        .set_size(slint::LogicalSize::new(480.0, 240.0));
    t.settle();
    t.open_help();
    let lines = rviewer_core::help::lines();
    let last = &lines[lines.len() - 1].text;
    let view = t.help_view();
    assert_eq!(t.help_line(last), None, "最後の行が初めから見えている");

    // 上の端より先へは送らない
    for k in [K::UpArrow, K::PageUp, K::Home] {
        t.press(k);
        assert_eq!(t.dlg().get_help_y(), 0.0);
    }
    // 折り返しはフォントで変わるので、送る前後の両方で見えている行を比べる
    let tops = || -> Vec<Option<f32>> {
        lines
            .iter()
            .map(|l| t.help_line(&l.text).map(|(y, _)| y))
            .collect()
    };
    let before = tops();
    t.press(K::DownArrow);
    assert_eq!(t.dlg().get_help_y(), -60.0);
    let moved: Vec<f32> = before
        .iter()
        .zip(tops())
        .filter_map(|(a, b)| Some((*a)? - b?))
        .collect();
    assert!(!moved.is_empty());
    assert!(moved.iter().all(|d| (d - 60.0).abs() < 0.5), "{moved:?}");
    t.press(K::UpArrow);
    assert_eq!(t.dlg().get_help_y(), 0.0);
    // PageDown と Space は同じで、1 画面より短い
    t.press(K::PageDown);
    let page = -t.dlg().get_help_y();
    assert!(page > 0.0 && page < view.1 - view.0, "{page}");
    t.press(K::Space);
    assert_eq!(t.dlg().get_help_y(), -2.0 * page);
    t.press(K::PageUp);
    assert_eq!(t.dlg().get_help_y(), -page);

    // End で最後の行が範囲の下端に来て、その先へは送らない
    t.press(K::End);
    let end = t.dlg().get_help_y();
    let bottom = t.help_line(last).expect("最後の行が見えない").1;
    assert!((bottom - view.1).abs() < 1.0, "{bottom} {view:?}");
    for k in [K::DownArrow, K::PageDown, K::Space, K::End] {
        t.press(k);
        assert_eq!(t.dlg().get_help_y(), end);
    }
    t.press(K::Home);
    assert_eq!(t.dlg().get_help_y(), 0.0);

    // OK は窓の中にあって押せる
    let ok = ElementHandle::find_by_element_id(&t.ui, "DialogLayer::help-ok")
        .next()
        .expect("OK が無い");
    assert!(ok.absolute_position().y >= view.1);
    assert!(ok.absolute_position().y + ok.size().height <= 240.0);
    // 文の上をクリックしても、キーは効く
    t.click((240.0, (view.0 + view.1) / 2.0));
    t.press(K::End);
    assert_eq!(t.dlg().get_help_y(), end);
    t.click_el(&ok);
    t.settle();
    assert_eq!(t.dlg().get_kind(), 0);
}

#[test]
fn help_dialog_starts_from_the_top_each_time() {
    let t = T::new(|_| Vec::new());
    t.open_help();
    t.press(K::End);
    assert!(t.dlg().get_help_y() < 0.0);
    t.press(K::Escape);
    t.open_help();
    assert_eq!(t.dlg().get_help_y(), 0.0);
    // 閉じた後は、ほかのダイアログがふつうに出る
    t.press(K::Escape);
    t.open_add();
    assert_eq!(t.dlg().get_kind(), 1);
}

#[test]
fn wheel_scrolls_the_help_and_not_the_tree_behind() {
    let t = T::new(|root| {
        let dir = root.join("many");
        std::fs::create_dir(&dir).unwrap();
        for i in 0..80 {
            std::fs::write(dir.join(format!("f{i:02}.txt")), "").unwrap();
        }
        vec![local(&dir, "many")]
    });
    t.click(t.row_pos("res-tree", 0, 80.0));
    t.pump();
    let wheel = |x: f32, y: f32| {
        t.ui.window()
            .dispatch_event(slint::platform::WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(x, y),
                delta_x: 0.0,
                delta_y: -5000.0,
            });
        t.settle();
    };
    let size =
        t.ui.window()
            .size()
            .to_logical(t.ui.window().scale_factor());
    t.open_help();
    // 文の上では説明を送る。端に着いた後と、箱の外 (ツリーの上) では何も動かない
    let (top, bottom) = t.help_view();
    for _ in 0..2 {
        wheel(size.width / 2.0, (top + bottom) / 2.0);
    }
    assert!(t.dlg().get_help_y() < 0.0);
    let y = t.dlg().get_help_y();
    wheel(size.width - 20.0, size.height / 2.0);
    assert_eq!(t.dlg().get_help_y(), y);
    assert_eq!(t.ui.get_file_scroll_y(), 0.0);
    // 閉じれば、ツリーを送れる
    t.press(K::Escape);
    wheel(size.width - 20.0, size.height / 2.0);
    assert!(t.ui.get_file_scroll_y() < 0.0);
}

#[test]
fn tab_does_not_leave_dialogs_without_fields() {
    let t = T::new(|_| Vec::new());
    for key in [K::Tab, K::Backtab] {
        t.open_help();
        t.press(key);
        t.press(K::End);
        assert!(t.dlg().get_help_y() < 0.0);
        t.press(K::Escape);
        assert_eq!(t.dlg().get_kind(), 0);
        t.ui.invoke_menu_activated(crate::menu::id::ABOUT.into());
        t.settle();
        t.press(key);
        t.press(K::Escape);
        assert_eq!(t.dlg().get_kind(), 0);
    }
}

#[test]
fn version_dialog_keeps_about_slint() {
    let t = T::new(|_| Vec::new());
    let about_slint = || ElementHandle::find_by_element_type_name(&t.ui, "AboutSlint").count();
    assert_eq!(about_slint(), 0);
    t.ui.invoke_menu_activated(crate::menu::id::ABOUT.into());
    t.settle();
    assert_eq!(t.dlg().get_kind(), 5);
    assert_eq!(about_slint(), 1);
}

#[test]
fn requests_wait_while_a_dialog_is_open() {
    let t = T::new(|_| Vec::new());
    t.open_add();
    t.shell.borrow_mut().show_request(ask_password(false));
    t.settle();
    // 追加ダイアログのまま
    assert_eq!(t.dlg().get_kind(), 1);
    t.press(K::Escape);
    // 閉じると、待っていたパスワードのダイアログが出る
    assert_eq!(t.dlg().get_kind(), 3);
    t.press(K::Escape);
    assert_eq!(t.answers(), ["Password { ask: 7, password: None }"]);
    assert_eq!(t.dlg().get_kind(), 0);
}

#[test]
fn queued_dialogs_take_focus_each_time() {
    // 待たせた 2 つのエラー: 1 つ目を Enter で閉じたあと、2 つ目も Enter で閉じられる
    let t = T::new(|_| Vec::new());
    for m in ["1 つ目", "2 つ目"] {
        t.shell.borrow_mut().show_request(Request::Error {
            title: "rviewer".into(),
            message: m.into(),
        });
    }
    t.settle();
    assert_eq!(t.dlg().get_message(), "1 つ目");
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 2);
    assert_eq!(t.dlg().get_message(), "2 つ目");
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 0);
}

#[test]
fn queued_password_dialogs_take_focus_each_time() {
    // 待たせた 2 つのパスワード: 2 つ目の入力欄にフォーカスがあり、打った文字が入る
    let t = T::new(|_| Vec::new());
    let ask = |n| Request::AskPassword {
        ask: n,
        title: "SSH 認証".into(),
        prompt: "srv\nパスワード:".into(),
        retry: false,
    };
    t.shell.borrow_mut().show_request(ask(1));
    t.shell.borrow_mut().show_request(ask(2));
    t.settle();
    t.type_text("a");
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 3);
    t.type_text("b");
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 0);
    assert_eq!(
        t.answers(),
        [
            "Password { ask: 1, password: Some(\"a\") }",
            "Password { ask: 2, password: Some(\"b\") }"
        ]
    );
}

// ---------------------------------------------------------------- MCP のリソース

fn mcp_local(dir: &Path, name: &str) -> Resource {
    let mut r = Resource::new(ResourceType::Mcp);
    r.name = name.to_owned();
    r.path = dir.to_string_lossy().into_owned();
    r.mcp_place = Some(McpPlace::Local);
    r
}

fn mcp_ssh(name: &str) -> Resource {
    let mut r = Resource::new(ResourceType::Mcp);
    r.name = name.to_owned();
    r.host = "user@dev.example.invalid".to_owned();
    r.path = "~".to_owned();
    r.mcp_place = Some(McpPlace::Ssh);
    r
}

impl T {
    /// 起動の知らせを送る (`main.rs` が `focus_initial` の後に送る)。
    fn startup(&self) {
        self.shell.borrow_mut().dispatch(Input::Startup);
        self.settle();
    }

    fn log(&self) -> Vec<String> {
        self.backend_log.lock().unwrap().clone()
    }

    /// `res_id` の、最後に始めた待ち受けの通し番号。
    fn mcp_seq(&self, res_id: &str) -> u64 {
        let prefix = format!("start_mcp:{res_id}:");
        self.log()
            .iter()
            .rev()
            .find_map(|l| l.strip_prefix(&prefix))
            .expect("待ち受けを始めていない")
            .trim_end_matches(":setup")
            .parse()
            .unwrap()
    }

    /// 待ち受けのスレッドからの知らせを、`Deps::mcp_sink` を通して届ける。
    fn mcp_event(&self, res_id: &str, event: McpEvent) {
        let seq = self.mcp_seq(res_id);
        (self.mcp_sink)(McpMessage {
            res_id: res_id.to_owned(),
            seq,
            event,
        });
        self.pump_mcp();
    }

    fn mcp_state(&self, res_id: &str, state: McpState) {
        self.mcp_event(res_id, McpEvent::State(state));
    }

    fn pump_mcp(&self) {
        loop {
            let m = self.mcp_messages.lock().unwrap().pop_front();
            let Some(m) = m else { break };
            self.shell.borrow_mut().dispatch(Input::from(m));
        }
        self.settle();
    }

    fn res_secondary(&self, row: usize) -> String {
        let m = self.ui.get_res_rows();
        m.row_data(row).unwrap().secondary.to_string()
    }

    fn id_of(&self, row: usize) -> String {
        self.shell.borrow().app().config().resources[row].id.clone()
    }
}

impl T {
    /// 右側の MCP の状態を、下の端まで送る。
    fn scroll_panel_to_end(&self) {
        let size = self
            .ui
            .window()
            .size()
            .to_logical(self.ui.window().scale_factor());
        self.ui
            .window()
            .dispatch_event(slint::platform::WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(size.width - 60.0, size.height / 2.0),
                delta_x: 0.0,
                delta_y: -5000.0,
            });
        self.settle();
    }
}

fn listening() -> McpState {
    McpState::Listening { port: 8765 }
}

#[test]
fn mcp_starts_at_startup_and_stops_on_quit() {
    let t = T::new(|root| vec![mcp_local(root, "claude"), local(&sample_dir(root), "s")]);
    assert!(t.log().is_empty());
    assert_eq!(t.res_secondary(0), "MCP");
    t.startup();
    let id = t.id_of(0);
    assert_eq!(t.log(), [format!("start_mcp:{id}:1")]);
    assert_eq!(t.res_secondary(0), "MCP: 接続中");
    t.key_with_ctrl("q");
    assert_eq!(t.log().last().unwrap(), "close_all");
}

#[test]
fn mcp_panel_follows_state_and_leaving_brings_back_the_tree() {
    let t = T::new(|root| vec![local(&sample_dir(root), "s"), mcp_local(root, "claude")]);
    t.startup();
    let id = t.id_of(1);
    assert!(!t.ui.get_mcp_visible());
    t.click(t.row_pos("res-tree", 1, 80.0));
    t.pump();
    assert!(t.ui.get_mcp_visible());
    assert_eq!(t.ui.get_location(), "claude");
    assert_eq!(t.ui.get_mcp_info().state, "接続中");
    assert_eq!(t.ui.get_mcp_info().place, "ローカル");
    assert_eq!(t.ui.get_mcp_info().port, "");

    t.mcp_state(&id, listening());
    let info = t.ui.get_mcp_info();
    assert_eq!(info.state, "待ち受け中");
    assert_eq!(info.port, "8765");
    assert!(!info.bad);
    assert_eq!(t.res_secondary(1), "MCP: 待ち受け中");

    t.mcp_state(&id, McpState::Waiting { reason: "x".into() });
    assert!(t.ui.get_mcp_info().guide.contains("rv --init"));

    t.mcp_state(
        &id,
        McpState::Disconnected {
            reason: "ポートは使用中です".into(),
            port: Some(8765),
        },
    );
    let info = t.ui.get_mcp_info();
    assert!(info.bad);
    assert_eq!(info.reason, "ポートは使用中です");

    // ステータス バー
    t.mcp_event(&id, McpEvent::Refused("フォルダの外です".into()));
    assert_eq!(t.ui.get_status_text(), "フォルダの外です");

    // ほかのリソースを選ぶと、ツリーに戻る
    t.click(t.row_pos("res-tree", 0, 80.0));
    t.pump();
    assert!(!t.ui.get_mcp_visible());
    assert_eq!(t.file_texts(), ["docs", "b.txt"]);
}

/// 「再接続」のボタンと F5。キーの操作はパネルが出ても失われない。
#[test]
fn mcp_reconnect_by_button_and_keys() {
    let t = T::new(|root| vec![local(&sample_dir(root), "s"), mcp_local(root, "claude")]);
    t.startup();
    let id = t.id_of(1);
    // キーで MCP の行に移る
    t.press(K::DownArrow);
    t.pump();
    if !t.ui.get_mcp_visible() {
        t.press(K::DownArrow);
        t.pump();
    }
    assert!(t.ui.get_mcp_visible());
    assert!(t.ui.get_res_focused());
    let restarted = |n: usize| {
        t.pump();
        assert_eq!(
            t.log()
                .iter()
                .filter(|l| l.starts_with("start_mcp:"))
                .count(),
            n,
            "{:?}",
            t.log()
        );
    };
    restarted(1);
    t.press(K::F5);
    restarted(2);
    let button = ElementHandle::find_by_element_type_name(&t.ui, "Tb")
        .find(|e| {
            e.query_descendants()
                .match_type_name("Text")
                .find_all()
                .iter()
                .any(|t| t.accessible_label().as_deref() == Some("再接続 (F5)"))
        })
        .expect("再接続のボタンが無い");
    t.click_el(&button);
    restarted(3);
    assert!(t.ui.get_res_focused());
    // パネルをクリックしても、Tab を押しても、キーは届く (隠したツリーにフォーカスは行かない)
    let (w, h) = (t.ui.window().size().width, t.ui.window().size().height);
    t.click((w as f32 - 40.0, h as f32 / 2.0));
    t.press(K::F5);
    restarted(4);
    t.press(K::Tab);
    assert!(!t.ui.get_file_focused());
    t.press(K::F5);
    restarted(5);
    t.press(K::Return);
    t.press(K::UpArrow);
    t.pump();
    assert!(!t.ui.get_mcp_visible());
    let _ = id;
}

#[test]
fn mcp_add_dialog_local_and_edit_keeps_fields() {
    let t = T::new(|_| Vec::new());
    t.startup();
    t.open_add();
    t.click_el(&t.radio(3));
    t.settle();
    assert_eq!(t.dlg().get_f_type(), 3);
    assert!(!t.dlg().get_f_mcp_ssh());
    assert_eq!(t.dlg().get_f_mcp_path(), "~");
    // 初期値は全体が選ばれているので、打てば置き換わる
    let dir = t.open_dir("shared");
    t.type_text(&dir);
    assert_eq!(t.dlg().get_f_mcp_path(), dir);
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 0);
    t.pump();
    assert_eq!(t.res_texts(), ["MCP (ローカル)"]);
    assert!(t.ui.get_mcp_visible());
    let id = t.id_of(0);
    assert_eq!(t.log().last(), Some(&format!("start_mcp:{id}:1:setup")));

    t.ui.invoke_button("edit".into());
    t.settle();
    assert_eq!(t.dlg().get_f_type(), 3);
    assert_eq!(t.dlg().get_f_mcp_path(), dir);
    t.dlg().set_f_name("renamed".into());
    t.press(K::Return);
    t.pump();
    let json = t.config_json();
    assert!(json.contains("\"mcp_place\": \"local\""), "{json}");
    // JSON では、Windows のパスの `\` が `\\` になる
    assert!(json.contains(&dir.replace('\\', "\\\\")), "{json}");
    assert_eq!(t.res_texts(), ["renamed"]);
}

#[test]
fn mcp_add_dialog_ssh_fields_and_edit() {
    let t = T::new(|_| Vec::new());
    t.open_add();
    t.click_el(&t.radio(3));
    t.settle();
    // 場所のラジオ (種別の 4 つの後)
    t.click_el(&t.radio(5));
    t.settle();
    assert!(t.dlg().get_f_mcp_ssh());
    // 接続先にフォーカス
    t.type_text("user@srv");
    assert_eq!(t.dlg().get_f_host(), "user@srv");
    // SSH には「参照...」が無く、呼んでも何もしない
    t.dlg().invoke_browse();
    assert!(t.picker.calls.borrow().is_empty());
    t.dlg().set_f_port("2222".into());
    t.dlg().set_f_mcp_path("~/work".into());
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 0);
    let json = t.config_json();
    for s in [
        "\"type\": \"mcp\"",
        "\"mcp_place\": \"ssh\"",
        "\"host\": \"user@srv\"",
        "\"port\": \"2222\"",
        "~/work",
    ] {
        assert!(json.contains(s), "{s}: {json}");
    }
    t.ui.invoke_button("edit".into());
    t.settle();
    assert!(t.dlg().get_f_mcp_ssh());
    assert_eq!(t.dlg().get_f_host(), "user@srv");
    assert_eq!(t.dlg().get_f_port(), "2222");
    assert_eq!(t.dlg().get_f_mcp_path(), "~/work");
    // 場所を切り替えると欄が変わる
    t.click_el(&t.radio(4));
    t.settle();
    assert!(!t.dlg().get_f_mcp_ssh());
    t.type_text("/x");
    assert_eq!(t.dlg().get_f_mcp_path(), "/x");
    t.press(K::Escape);
    assert_eq!(t.config_json(), json);
}

impl T {
    /// 出ている補足の文のうち、置くものの説明。
    fn setup_hint(&self) -> Option<String> {
        ElementHandle::find_by_element_type_name(&self.ui, "Hint")
            .filter_map(|h| h.accessible_label())
            .map(|l| l.to_string())
            .find(|l| l.contains("rv.json"))
    }
}

#[test]
fn mcp_setup_hint_is_shown_only_for_mcp() {
    let t = T::new(|root| vec![mcp_ssh("s"), local(&sample_dir(root), "l")]);
    t.open_add();
    for i in 0..3 {
        t.click_el(&t.radio(i));
        t.settle();
        assert_eq!(t.setup_hint(), None, "種別 {i}");
    }
    t.click_el(&t.radio(3));
    t.settle();
    assert!(
        t.setup_hint()
            .unwrap()
            .starts_with("OK でこのコンピューターに ")
    );
    t.click_el(&t.radio(5));
    t.settle();
    assert!(t.setup_hint().unwrap().starts_with("OK で接続先に "));
    t.press(K::Escape);

    // MCP の編集は、接続先か場所を変えたときだけ置く
    t.click(t.row_pos("res-tree", 0, 80.0));
    t.pump();
    t.ui.invoke_button("edit".into());
    t.settle();
    assert!(t.setup_hint().unwrap().starts_with("接続先を変えると、"));
    t.click_el(&t.radio(4));
    t.settle();
    assert!(t.setup_hint().unwrap().starts_with("場所を変えると、"));
    t.press(K::Escape);

    // ほかの種別から MCP に変えるときは、追加と同じ
    t.click(t.row_pos("res-tree", 1, 80.0));
    t.pump();
    t.ui.invoke_button("edit".into());
    t.settle();
    t.click_el(&t.radio(3));
    t.settle();
    assert!(
        t.setup_hint()
            .unwrap()
            .starts_with("OK でこのコンピューターに ")
    );
}

/// 準備の失敗の理由 (複数行で 500 文字)。
fn long_setup_error() -> String {
    let head = "別の rv があります: /home/user/.local/bin/rv\n\
                /home/user/a-very-long-path-without-any-spaces/that-goes-on-and-on/and-on/rv.json\n";
    let rest = 500 - head.chars().count();
    let tail: String = "消すか名前を変えてから、再接続してください。"
        .chars()
        .cycle()
        .take(rest)
        .collect();
    format!("{head}{tail}")
}

#[test]
fn mcp_setup_failure_is_shown_and_reconnect_is_reachable() {
    let t = T::new(|root| vec![mcp_local(root, "claude")]);
    t.startup();
    t.click(t.row_pos("res-tree", 0, 80.0));
    t.pump();
    let id = t.id_of(0);
    t.mcp_state(&id, McpState::Preparing);
    assert_eq!(t.ui.get_mcp_info().state, "準備中");

    let why = long_setup_error();
    t.mcp_event(&id, McpEvent::Setup(Err(why.clone())));
    t.mcp_state(&id, listening());
    let info = t.ui.get_mcp_info();
    assert_eq!(info.state, "待ち受け中");
    assert!(info.reason.contains(&why), "{}", info.reason);

    // 最小の大きさの窓でも、下まで送れば「再接続」を押せる
    t.ui.window()
        .set_size(slint::LogicalSize::new(480.0, 240.0));
    t.settle();
    t.scroll_panel_to_end();
    let button = ElementHandle::find_by_element_type_name(&t.ui, "Tb")
        .last()
        .expect("ボタンが無い");
    let before = t.mcp_seq(&id);
    t.click_el(&button);
    t.settle();
    assert_eq!(t.mcp_seq(&id), before + 1);
    assert!(t.log().last().unwrap().ends_with(":setup"));
}

#[test]
fn mcp_browse_writes_to_the_mcp_folder() {
    let t = T::new(|_| Vec::new());
    t.open_add();
    t.click_el(&t.radio(3));
    t.settle();
    t.dlg().invoke_browse();
    let (initial, done) = t.picker.calls.borrow_mut().pop().unwrap();
    // `~` は、解決したフォルダにして渡す
    assert_eq!(initial, t.tmp.path().join("home").to_string_lossy());
    // 選んでいる間に種類を変えても、入れる先は変わらない
    t.click_el(&t.radio(0));
    t.settle();
    done(Some("/picked".into()));
    assert_eq!(t.dlg().get_f_mcp_path(), "/picked");
    assert_eq!(t.dlg().get_f_path(), "");
}

/// 捨てられた問い合わせ: 待っているダイアログは出さず、出ているものに答えても何も起きない。
#[test]
fn mcp_stale_questions_are_skipped_and_harmless() {
    let t = T::new(|_| {
        vec![mcp_ssh("a"), {
            let mut b = mcp_ssh("b");
            b.host = "other.example.invalid".into();
            b
        }]
    });
    t.startup();
    let (a, b) = (t.id_of(0), t.id_of(1));
    let need = McpState::NeedsAction(Interaction::NeedPassword { retry: false });
    t.mcp_state(&a, need.clone());
    t.mcp_state(&b, need);
    assert_eq!(t.dlg().get_kind(), 3);
    assert!(t.dlg().get_message().contains("「a」"));
    // 2 つとも始め直して、問い合わせを捨てる
    for row in [0, 1] {
        t.shell.borrow_mut().dispatch(Input::Click {
            pane: Pane::Resources,
            row,
            indicator: false,
        });
        t.shell
            .borrow_mut()
            .dispatch(Input::Command(Cmd::Reconnect));
    }
    t.pump();
    let starts = t.log().len();
    // 出ているほうに答えても何も起きない。待っていたほうは出ない
    t.type_text("pw");
    t.press(K::Return);
    assert_eq!(t.dlg().get_kind(), 0);
    assert_eq!(t.log().len(), starts, "{:?}", t.log());
    assert!(t.ui.get_res_focused());
}

/// 3 つ以上が重なっても、順にすべて出る。
#[test]
fn three_requests_are_all_shown_in_order() {
    let t = T::new(|_| Vec::new());
    for m in ["1", "2", "3"] {
        t.shell.borrow_mut().show_request(Request::Error {
            title: "rviewer".into(),
            message: m.into(),
        });
    }
    t.settle();
    for m in ["1", "2", "3"] {
        assert_eq!(t.dlg().get_message(), m);
        t.press(K::Return);
    }
    assert_eq!(t.dlg().get_kind(), 0);
}

// ---------------------------------------------------------------- スナップショット (見た目の確認用)

/// RGBA を PNG にする (圧縮なしの deflate。画像の依存を増やさないため)。
fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut c = 0xffff_ffffu32;
        for &b in data {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend(data);
        out.extend(&body);
        out.extend(crc32(&body).to_be_bytes());
    }
    let mut raw = Vec::with_capacity((w as usize * 4 + 1) * h as usize);
    for row in rgba.chunks(w as usize * 4) {
        raw.push(0);
        raw.extend(row);
    }
    let mut z = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    while let Some(c) = chunks.next() {
        z.push(u8::from(chunks.peek().is_none()));
        z.extend((c.len() as u16).to_le_bytes());
        z.extend((!(c.len() as u16)).to_le_bytes());
        z.extend(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + u32::from(x)) % 65521;
        b = (b + a) % 65521;
    }
    z.extend(((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

fn snap(t: &T, dir: &Path, name: &str) {
    let buf =
        t.ui.window()
            .take_snapshot()
            .expect("スナップショットを撮れない");
    let bytes: Vec<u8> = buf
        .as_slice()
        .iter()
        .flat_map(|p| [p.r, p.g, p.b, p.a])
        .collect();
    let png = encode_png(buf.width(), buf.height(), &bytes);
    std::fs::write(dir.join(format!("{name}.png")), png).unwrap();
}

fn git(cwd: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", cwd.join("no-such-gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `file://` で使う、ブランチ 3 つの一時リポジトリ。
fn sample_repo(root: &Path) -> String {
    let work = root.join("repo");
    std::fs::create_dir_all(work.join("src")).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    std::fs::write(work.join("README.md"), "# repo\n").unwrap();
    std::fs::write(work.join("src/main.rs"), "fn main() {}\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "first"]);
    git(&work, &["branch", "develop"]);
    git(&work, &["branch", "feature/ui"]);
    format!("file://{}", work.display())
}

/// 目で見る確認のための画像 (a)〜(i) を `RVIEWER_SHOTS` のディレクトリに保存する。
#[test]
#[ignore = "見た目の確認用。RVIEWER_SHOTS=<出力先> で撮る"]
fn snapshots() {
    let Some(dir) = std::env::var_os("RVIEWER_SHOTS").map(PathBuf::from) else {
        eprintln!("RVIEWER_SHOTS が無いので撮らない");
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let t = T::new(|root| {
        let mut ssh = Resource::new(ResourceType::Ssh);
        ssh.name = "開発サーバー".to_owned();
        ssh.host = "dev.example.invalid".to_owned();
        ssh.path = "/srv/www".to_owned();
        let mut git = Resource::new(ResourceType::Git);
        git.url = sample_repo(root);
        git.name = "rviewer (git)".to_owned();
        vec![local(&sample_dir(root), "サンプル (local)"), ssh, git]
    });
    // (a) 起動直後
    t.settle();
    snap(&t, &dir, "a-startup");
    // (b) local を選んで、フォルダを 1 つ開く
    t.click(t.row_pos("res-tree", 0, 80.0));
    t.pump();
    t.click(t.row_pos("file-tree", 0, 12.0));
    t.pump();
    t.click(t.row_pos("file-tree", 1, 80.0));
    t.settle();
    snap(&t, &dir, "b-local");
    // (d) ファイル行の右クリックのメニュー
    t.pointer(t.row_pos("file-tree", 2, 80.0), PointerEventButton::Right);
    t.settle();
    snap(&t, &dir, "d-context-menu");
    t.key(slint::platform::Key::Escape);
    t.settle();
    // (e) ダークの外観 (b と同じ状態)
    t.shell
        .borrow_mut()
        .dispatch(Input::Command(rviewer_core::model::Command::SetAppearance(
            "dark".into(),
        )));
    t.settle();
    snap(&t, &dir, "e-dark");
    t.shell
        .borrow_mut()
        .dispatch(Input::Command(rviewer_core::model::Command::SetAppearance(
            "light".into(),
        )));
    // (c) git リソースのブランチ一覧を開く
    t.click(t.row_pos("res-tree", 2, 80.0));
    t.pump();
    t.settle();
    snap(&t, &dir, "c-git-branches");
    // (f) 追加ダイアログ (git を選び、URL を入れた状態)
    t.open_add();
    t.click_el(&t.radio(2));
    t.settle();
    t.type_text("https://github.com/cbtks/rviewer.git");
    snap(&t, &dir, "f-add-dialog-git");
    // (f2) 入力エラー (URL を空にして OK)
    t.dlg().set_f_url("".into());
    t.press(K::Return);
    snap(&t, &dir, "f2-add-dialog-error");
    // (f3) ローカル (フォルダが無い) の確認
    t.click_el(&t.radio(0));
    t.settle();
    t.type_text("/no/such/folder");
    t.press(K::Return);
    snap(&t, &dir, "f3-missing-folder");
    t.press(K::Escape);
    t.press(K::Escape);
    // (g) パスワード
    t.shell.borrow_mut().show_request(ask_password(true));
    t.settle();
    t.type_text("secret");
    snap(&t, &dir, "g-password");
    t.press(K::Escape);
    // (h) ホスト鍵の確認
    t.shell.borrow_mut().show_request(Request::ConfirmHostKey {
        ask: 1,
        title: "ホスト鍵の確認".into(),
        message: "dev.example.invalid のホスト鍵は未登録です。\n\nssh-ed25519\nSHA256:Zk3nQe1Yb0vC9mJ2pXw7LrT5uHd8sAaGfNiB4oKyE6c\n\nこの鍵を信頼して接続しますか?\n(rviewer の known_hosts に記録します)".into(),
        host: "dev.example.invalid".into(),
        key_type: "ssh-ed25519".into(),
        fingerprint: "SHA256:Zk3nQe1Yb0vC9mJ2pXw7LrT5uHd8sAaGfNiB4oKyE6c".into(),
    });
    t.settle();
    snap(&t, &dir, "h-host-key");
    t.press(K::Escape);
    // (h2) rviewer について (説明) の先頭と末尾
    t.open_help();
    snap(&t, &dir, "h2-help-top");
    t.press(K::End);
    snap(&t, &dir, "h2-help-end");
    t.press(K::Escape);
    t.shell
        .borrow_mut()
        .dispatch(Input::Command(Cmd::SetAppearance("dark".into())));
    t.open_help();
    snap(&t, &dir, "h2-help-top-dark");
    t.press(K::End);
    snap(&t, &dir, "h2-help-end-dark");
    t.press(K::Escape);
    t.shell
        .borrow_mut()
        .dispatch(Input::Command(Cmd::SetAppearance("light".into())));
    // (h3) 最小の窓の説明
    t.ui.window()
        .set_size(slint::LogicalSize::new(480.0, 240.0));
    t.open_help();
    snap(&t, &dir, "h3-help-narrow-top");
    t.press(K::End);
    snap(&t, &dir, "h3-help-narrow-end");
    t.press(K::Escape);
    t.ui.window()
        .set_size(slint::LogicalSize::new(900.0, 600.0));
    // (i) バージョン情報
    t.ui.invoke_menu_activated(crate::menu::id::ABOUT.into());
    t.settle();
    snap(&t, &dir, "i-about");
    // (j) ダークのバージョン情報と追加ダイアログ
    t.shell
        .borrow_mut()
        .dispatch(Input::Command(rviewer_core::model::Command::SetAppearance(
            "dark".into(),
        )));
    t.settle();
    snap(&t, &dir, "j-about-dark");
    t.press(K::Escape);
    t.open_add();
    t.click_el(&t.radio(1));
    t.settle();
    t.type_text("dev.example.invalid");
    snap(&t, &dir, "j-add-ssh-dark");
    t.press(K::Escape);
    let _ = t.tmp.path();
    mcp_snapshots(&dir);
}

/// MCP のダイアログと右側の表示を、明暗で撮る。
fn mcp_snapshots(dir: &Path) {
    let t = T::new(|root| {
        vec![
            local(&sample_dir(root), "サンプル (local)"),
            mcp_local(root, "MCP (ローカル)"),
            mcp_ssh("MCP (user@dev.example.invalid)"),
        ]
    });
    t.startup();
    let ids = [t.id_of(1), t.id_of(2)];
    for (theme, suffix) in [("light", "light"), ("dark", "dark")] {
        t.shell
            .borrow_mut()
            .dispatch(Input::Command(Cmd::SetAppearance(theme.into())));
        let shot = |name: &str| {
            t.settle();
            snap(&t, dir, &format!("mcp-{name}-{suffix}"));
        };
        // 追加ダイアログ
        t.open_add();
        t.click_el(&t.radio(3));
        shot("add-local");
        t.click_el(&t.radio(5));
        t.settle();
        t.type_text("user@dev.example.invalid");
        shot("add-ssh");
        t.press(K::Return);
        shot("add-duplicate-error");
        t.press(K::Escape);
        t.click(t.row_pos("res-tree", 1, 80.0));
        t.pump();
        t.ui.invoke_button("edit".into());
        shot("edit-local");
        t.press(K::Escape);
        // 右側
        t.click(t.row_pos("res-tree", 2, 80.0));
        t.pump();
        t.ui.invoke_button("edit".into());
        shot("edit-ssh");
        t.press(K::Escape);
        t.mcp_state(&ids[1], listening());
        t.mcp_state(&ids[0], listening());
        shot("panel-listening");
        t.mcp_state(
            &ids[1],
            McpState::Waiting {
                reason: "rv の設定がありません: 接続先の ~/.config/rviewer/rv.json".into(),
            },
        );
        shot("panel-waiting");
        let long = McpState::Disconnected {
            reason: "SSH の接続に失敗しました: Connection refused (os error 111) \
                     /home/user/a-very-long-path-without-any-spaces/that-goes-on-and-on/rv.json"
                .into(),
            port: Some(8765),
        };
        t.mcp_state(&ids[1], long);
        shot("panel-disconnected");
        t.mcp_state(
            &ids[1],
            McpState::NeedsAction(Interaction::NeedPassword { retry: false }),
        );
        shot("panel-needs-action-dialog");
        t.press(K::Escape);
        shot("panel-needs-action");
        // 準備中と、準備の失敗 (待ち受け中、準備待ち)
        // 前の周の失敗の理由を消す (実際には、準備を始めるときに消える)
        t.mcp_event(&ids[1], McpEvent::Setup(Ok(())));
        t.mcp_state(&ids[1], McpState::Preparing);
        shot("panel-preparing");
        t.mcp_event(&ids[1], McpEvent::Setup(Err(long_setup_error())));
        t.mcp_state(&ids[1], listening());
        shot("panel-setup-failed-listening");
        t.mcp_state(
            &ids[1],
            McpState::Waiting {
                reason: "rv の設定がありません: 接続先の ~/.config/rviewer/rv.json".into(),
            },
        );
        shot("panel-setup-failed-waiting");
        t.scroll_panel_to_end();
        shot("panel-setup-failed-waiting-end");
        // 狭い窓と、狭いリソース一覧
        t.ui.window()
            .set_size(slint::LogicalSize::new(480.0, 240.0));
        shot("narrow-panel");
        t.scroll_panel_to_end();
        shot("narrow-panel-end");
        t.open_add();
        t.click_el(&t.radio(3));
        shot("narrow-add");
        t.press(K::Escape);
        t.ui.window()
            .set_size(slint::LogicalSize::new(900.0, 600.0));
    }
}
