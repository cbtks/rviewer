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
use rviewer_core::config::{Config, Resource, ResourceType};
use rviewer_core::model::{Input, Job, SystemBackend};
use rviewer_core::opener::Launcher;
use rviewer_core::osdep::{Env, Os};
use rviewer_core::proc::BackendError;
use slint::ComponentHandle;
use slint::Model;
use slint::platform::{PointerEventButton, WindowEvent};

use crate::MainWindow;
use crate::clipboard::Clip;
use crate::shell::{Deps, Handle, Shell};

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
}

impl T {
    /// `resources` を入れた設定で起動する。`prepare` はリソースを作るのに一時ディレクトリを使うため。
    fn new(prepare: impl FnOnce(&Path) -> Vec<Resource>) -> T {
        init_platform();
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let env = Env::new(&home).with("RVIEWER_DIR", tmp.path().join("rv").to_str().unwrap());
        let mut cfg = Config::at(Os::Linux, &env);
        for r in prepare(tmp.path()) {
            cfg.add(r);
        }
        let launcher = Arc::new(FakeLauncher::default());
        let backend = Arc::new(SystemBackend::with(Os::Linux, env, launcher.clone()));
        let ui = MainWindow::new().unwrap();
        let jobs: Rc<RefCell<VecDeque<Job>>> = Rc::default();
        let copied: Rc<RefCell<Vec<String>>> = Rc::default();
        let queue = jobs.clone();
        let shell = Shell::install(
            &ui,
            cfg,
            backend,
            Deps {
                clipboard: Box::new(MemClip(copied.clone())),
                runner: Box::new(move |job| queue.borrow_mut().push_back(job)),
                system_dark: Box::new(|| Some(false)),
            },
        );
        ui.window().set_size(slint::LogicalSize::new(900.0, 600.0));
        ui.show().unwrap();
        crate::shell::focus_initial(&ui);
        T {
            tmp,
            ui,
            shell,
            jobs,
            copied,
            launcher,
        }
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
    // Ctrl+N は追加ダイアログの要求 (S13 まではステータスで知らせる)
    t.key_with_ctrl("n");
    assert!(t.ui.get_status_error());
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
    // 追加ダイアログは S13。それまでは、ステータスで知らせる (要求がアプリまで届いたことの確認)
    assert!(t.ui.get_status_error(), "{}", t.ui.get_status_text());
    // 行の上のダブルクリックは何もしない
    t.ui.set_status_error(false);
    let row = t.row_pos("res-tree", 0, 80.0);
    t.click(row);
    t.click(row);
    t.settle();
    assert!(!t.ui.get_status_error());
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

/// 目で見る確認のための画像 (a)〜(e) を `RVIEWER_SHOTS` のディレクトリに保存する。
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
    let _ = t.tmp.path();
}
