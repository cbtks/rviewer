//! UI 層の本体。`rviewer-core::model::App` の状態を Slint に映し、Slint の入力を `App` に渡す。
//!
//! ロジックは `model` にあり、ここには持たない。やることは次のとおり。
//!
//! - Slint のコールバック (クリック、キー、メニュー、ボタン) を `Input` にして `App::handle` に渡す。
//! - 返ってきた `Update` を画面に映す (行の差分、ステータス、待ちカーソル、場所、外観、右クリックのメニュー)。
//! - `Update.jobs` を別スレッドで実行し、結果を `slint::invoke_from_event_loop` で `Input::JobDone` として戻す。
//! - MCP の待ち受けの知らせ (`Deps::mcp_sink`) も、同じく UI スレッドに移して `Input::Mcp` にする。
//! - `Update.mcp_panel` は、ファイル ツリーの場所に出す (`show_mcp_panel`)。
//! - `App::next_deadline()` の時刻にタイマーを置き、`App::advance` に時計を渡す (保存の予約)。
//! - `Update.requests` のうち、クリップボードへのコピーと終了をつなぐ。ダイアログ系は窓の中の膜で出し、
//!   答えを `Input` にして返す (`open_dialog` 以降)。
//!
//! # 行の差分と、クリックの中の `set_vec`
//!
//! `RowsChange::Patch` は `set_row_data`、`Replace` は `set_vec`。ただし、クリックの処理の中で `set_vec` すると
//! ダブルクリックが取れなくなる (S2) ので、クリック / ダブルクリック / 右クリックから出た `Replace` は
//! イベント ループに後回しにする (`flush`)。後回しの間の `Patch` は、写しの行 (`PaneRows::rows`) に
//! 取り込むので、行の内容は食い違わない。

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rviewer_core::appearance::resolve_dark;
use rviewer_core::config::{Config, ResourceType};
use rviewer_core::mcp::McpSink;
use rviewer_core::mcp::open::local_folder;
use rviewer_core::model::{
    App, AskId, Backend, Check, Command, ContextItem, ContextMenu, Icon, Input, Job, McpPanel,
    McpStatus, Pane, Request, Row, RowsChange, Update, check_form, url_judgement,
};
use rviewer_core::osdep::{Env, Os};
use slint::{ComponentHandle, LogicalSize, Model, ModelRc, Timer, TimerMode, VecModel};

use crate::clipboard::Clip;
use crate::dialogs::{self, Active, FolderPicker};
use crate::keys::to_key;
use crate::menu::{self, MenuState};
use crate::placement::{EndState, EndStateProbe};
use crate::session::{DEFAULT_SIZE, format_geometry, parse_geometry};
use crate::{Dlg, MainWindow, McpInfo, RowData, theme, winos};

/// 仕事を実行する部品。実際は別スレッドで実行して、結果を UI スレッドに戻す。テストは同期の実行器を使う。
pub type Runner = Box<dyn Fn(Job)>;

/// 外の世界との結び目。テストでは差し替える。
pub struct Deps {
    pub clipboard: Box<dyn Clip>,
    pub runner: Runner,
    /// MCP の待ち受けの知らせの受け手 (待ち受けのスレッドから呼ばれる)。本物は `thread_mcp_sink`。
    pub mcp_sink: McpSink,
    /// OS の明暗 (判定できなければ `None`)。遅れうるので、起動時の 1 回のほかは UI スレッドで呼ばない。
    pub system_dark: SystemDark,
    /// `system_dark` を別スレッドで 1 回呼び、結果を UI スレッドの `Shell::system_dark_probed` に戻す部品。
    /// テストは呼ぶのを覚えておくだけにして、好きなときに答える。
    pub probe_runner: ProbeRunner,
    /// 「参照...」のフォルダの選択。
    pub picker: Rc<dyn FolderPicker>,
    /// 時計 (ミリ秒)。保存の予約の時刻に使う。テストは進める時間を自分で決める。
    pub clock: Clock,
    /// 入力の検証 (表示名の自動、フォルダの有無) に使う OS とホーム。
    pub os: Os,
    pub env: Env,
    /// 終了するときの窓の状態 (位置、最大化、最小化)。
    pub end_state: EndStateProbe,
}

/// OS の明暗の判定 (判定できなければ `None`)。
pub type SystemDark = Arc<dyn Fn() -> Option<bool> + Send + Sync>;

/// 時計 (起動からのミリ秒)。
pub type Clock = Box<dyn Fn() -> u64>;

/// 実際の時計。
pub fn real_clock() -> Clock {
    let epoch = Instant::now();
    Box::new(move || epoch.elapsed().as_millis() as u64)
}

/// 明暗の判定を別スレッドで行う部品。
pub type ProbeRunner = Box<dyn Fn(SystemDark)>;

/// 「システムに合わせる」のときに、OS の明暗を見直す間隔。
pub const APPEARANCE_POLL: Duration = Duration::from_secs(2);

thread_local! {
    /// 別スレッドの仕事の結果の戻り先 (UI スレッドの `Shell`)。
    static CURRENT: RefCell<Weak<RefCell<Shell>>> = const { RefCell::new(Weak::new()) };
}

/// 実際の実行器。別スレッドで `job.run()` し、結果は `invoke_from_event_loop` で UI スレッドに戻す。
pub fn thread_runner() -> Runner {
    Box::new(|job: Job| {
        crate::errlog::debug(|| format!("仕事の開始: {job:?}"));
        std::thread::spawn(move || {
            let result = job.run();
            crate::errlog::debug(|| {
                format!(
                    "仕事の終わり: id={} 成功={}",
                    result.id,
                    result.outcome.is_ok()
                )
            });
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(shell) = CURRENT.with(|c| c.borrow().upgrade()) {
                    shell.borrow_mut().dispatch(Input::JobDone(result));
                }
            });
        });
    })
}

/// 実際の MCP の知らせの受け手。`invoke_from_event_loop` で UI スレッドに移して渡す。
/// 待たないので、イベント ループが終わった後は、知らせを捨てる。
pub fn thread_mcp_sink() -> McpSink {
    Arc::new(|message| {
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(shell) = CURRENT.with(|c| c.borrow().upgrade()) {
                shell.borrow_mut().dispatch(Input::from(message));
            }
        });
    })
}

/// 実際の判定の実行器。別スレッドで判定し、結果は `invoke_from_event_loop` で UI スレッドに戻す。
pub fn thread_probe_runner() -> ProbeRunner {
    Box::new(|f: SystemDark| {
        std::thread::spawn(move || {
            let dark = f();
            crate::errlog::debug(|| format!("外観の判定の結果: {dark:?}"));
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(shell) = CURRENT.with(|c| c.borrow().upgrade()) {
                    shell.borrow_mut().system_dark_probed(dark);
                }
            });
        });
    })
}

fn icon_kind(i: Icon) -> i32 {
    match i {
        Icon::None => 0,
        Icon::Folder => 1,
        Icon::File => 2,
        Icon::Markdown => 3,
        Icon::Branch => 4,
        Icon::Repo => 5,
        Icon::Remote => 6,
        Icon::Special => 7,
        Icon::Mcp => 8,
    }
}

fn mcp_info(p: &McpPanel) -> McpInfo {
    McpInfo {
        place: p.place.as_str().into(),
        state: p.state.as_str().into(),
        bad: matches!(p.status, McpStatus::Disconnected | McpStatus::Error),
        reason: p.reason.as_str().into(),
        port: p.port.map(|n| n.to_string()).unwrap_or_default().into(),
        folder: p.folder.as_str().into(),
        guide: p.guide.as_str().into(),
    }
}

fn row_data(r: &Row) -> RowData {
    RowData {
        depth: r.depth as i32,
        text: r.text.as_str().into(),
        secondary: r.secondary.as_str().into(),
        icon: icon_kind(r.icon),
        has_children: r.has_children,
        open: r.open,
        selected: r.selected,
        dummy: r.dummy,
    }
}

/// 片方のツリーの行。モデルが返す差分を `VecModel` に当てる。
struct PaneRows {
    model: Rc<VecModel<RowData>>,
    /// 画面に渡すべき最新の行 (後回しの `Replace` の間も追う)。
    rows: Vec<Row>,
    /// `Replace` を後回しにしている (`flush` で `set_vec` する)。
    stale: bool,
    /// スクロールして見せる行 (行を映したあとで行う)。
    reveal: Option<usize>,
}

impl PaneRows {
    fn new(rows: Vec<Row>) -> Self {
        PaneRows {
            model: Rc::new(VecModel::from(
                rows.iter().map(row_data).collect::<Vec<_>>(),
            )),
            rows,
            stale: false,
            reveal: None,
        }
    }

    fn apply(&mut self, change: RowsChange, defer: bool) {
        match change {
            RowsChange::Patch(list) => {
                for (i, row) in list {
                    if i >= self.rows.len() {
                        continue;
                    }
                    if !self.stale {
                        self.model.set_row_data(i, row_data(&row));
                    }
                    self.rows[i] = row;
                }
            }
            RowsChange::Replace(rows) => {
                self.rows = rows;
                if defer {
                    self.stale = true;
                } else {
                    self.set_all();
                }
            }
        }
    }

    fn set_all(&mut self) {
        self.stale = false;
        self.model
            .set_vec(self.rows.iter().map(row_data).collect::<Vec<_>>());
    }
}

/// UI の状態。`Rc<RefCell<Shell>>` で持ち、Slint のコールバックから使う。
pub struct Shell {
    app: App,
    ui: slint::Weak<MainWindow>,
    res: PaneRows,
    files: PaneRows,
    deps: Deps,
    timer: Timer,
    flush_timer: Timer,
    /// 外観の追従 (2 秒ごと)。
    appearance_timer: Timer,
    /// 外観の選択 (system / light / dark)。
    appearance: String,
    /// 最後に取れた OS の明暗。まだ分からない、取れなかったときは `None`。
    system_dark: Option<bool>,
    /// 判定の途中か (重ねて始めない)。
    probing: bool,
    /// いま当てている配色が暗いか。
    dark: bool,
    me: Weak<RefCell<Shell>>,
    /// 右クリックのメニューの項目 (選ばれた番号から引く)。
    ctx: Option<ContextMenu>,
    menu: Option<MenuState>,
    /// いま出しているダイアログ。
    dialog: Option<Active>,
    /// ダイアログを出している間に届いた要求 (閉じたら順に出す)。
    /// 2 つ目は、待たせたときに `App` が答えを待っていた問い合わせの番号 (`open_queued`)。
    queued: VecDeque<(Request, Option<AskId>)>,
    /// 閉じた直後か (次のダイアログはイベント ループの次の回に出す。`close_dialog` と `schedule_queued`)。
    just_closed: bool,
    /// 待たせた要求を次の回に出すタイマー。
    queue_timer: Timer,
    /// 「参照...」の通し番号。古い答え (ダイアログを閉じた後など) は捨てる。
    pick_serial: u64,
    /// ダイアログの答えとして `App` に渡した入力の記録 (テスト用。`Debug` の文字列)。
    #[cfg(test)]
    pub answers: Vec<String>,
}

pub type Handle = Rc<RefCell<Shell>>;

impl Shell {
    /// `App` を作り、画面の初期状態を入れ、コールバックを結ぶ。
    pub fn install(ui: &MainWindow, cfg: Config, backend: Arc<dyn Backend>, deps: Deps) -> Handle {
        let size = parse_geometry(&cfg.geometry).unwrap_or(DEFAULT_SIZE);
        let sash = cfg.sash;
        let appearance = cfg.appearance.clone();
        // 起動時の判定だけは UI スレッドで 1 回待つ (gsettings で数 ms。最初の画面を最初から正しい配色で
        // 出すため)。以後は別スレッドで調べる。外観が固定のときは判定しない。
        let system_dark = (appearance == "system")
            .then(|| (deps.system_dark)())
            .flatten();
        crate::errlog::debug(|| format!("起動時の外観の判定: {appearance} -> {system_dark:?}"));
        let dark = resolve_dark(&appearance, system_dark);
        let mut app = App::new(cfg, backend);
        app.set_mcp_sink(deps.mcp_sink.clone());
        let shell = Rc::new(RefCell::new(Shell {
            res: PaneRows::new(app.resource_rows()),
            files: PaneRows::new(app.file_rows()),
            app,
            ui: ui.as_weak(),
            deps,
            timer: Timer::default(),
            flush_timer: Timer::default(),
            appearance_timer: Timer::default(),
            appearance,
            system_dark,
            probing: false,
            dark,
            me: Weak::new(),
            ctx: None,
            menu: None,
            dialog: None,
            queued: VecDeque::new(),
            just_closed: false,
            queue_timer: Timer::default(),
            pick_serial: 0,
            #[cfg(test)]
            answers: Vec::new(),
        }));
        {
            let mut s = shell.borrow_mut();
            s.me = Rc::downgrade(&shell);
            ui.set_res_rows(ModelRc::from(s.res.model.clone()));
            ui.set_file_rows(ModelRc::from(s.files.model.clone()));
            ui.set_status_text(s.app.status().text.as_str().into());
            ui.set_status_error(s.app.status().error);
            ui.window().set_size(LogicalSize::new(size.0, size.1));
            if sash > 0 {
                ui.set_split_pos(sash as f32);
            }
            theme::apply(ui, dark);
            s.apply_chrome();
            s.start_following();
            s.refresh_menu();
        }
        CURRENT.with(|c| *c.borrow_mut() = Rc::downgrade(&shell));
        wire(ui, &shell);
        shell
    }

    /// App (テストが状態を見るため)。
    #[cfg(test)]
    pub fn app(&self) -> &App {
        &self.app
    }

    fn now(&self) -> u64 {
        (self.deps.clock)()
    }

    // ================================================================ 入力
    /// 入力を `App` に渡して、結果を画面に映す。時計も先に進める。
    pub fn dispatch(&mut self, input: Input) {
        crate::errlog::debug(|| {
            format!(
                "dispatch: {}",
                crate::errlog::variant_name(&format!("{input:?}"))
            )
        });
        // クリック系から出た `Replace` は後回しにする (ダブルクリックを取りこぼさないため)。
        let defer = matches!(
            input,
            Input::Click { .. } | Input::DoubleClick { .. } | Input::RightClick { .. }
        );
        let now = self.now();
        let upd = self.app.advance(now);
        self.apply(upd, defer);
        let upd = self.app.handle(input);
        self.apply(upd, defer);
        self.rearm();
    }

    /// 時計だけ進める (保存の予約の時刻)。
    fn tick(&mut self) {
        let now = self.now();
        let upd = self.app.advance(now);
        self.apply(upd, false);
        self.rearm();
    }

    /// `next_deadline()` にタイマーを置く。
    fn rearm(&mut self) {
        match self.app.next_deadline() {
            Some(d) => {
                let wait = d.saturating_sub(self.now()).max(1);
                let me = self.me.clone();
                self.timer.start(
                    TimerMode::SingleShot,
                    Duration::from_millis(wait),
                    move || {
                        if let Some(shell) = me.upgrade() {
                            shell.borrow_mut().tick();
                        }
                    },
                );
            }
            None => self.timer.stop(),
        }
    }

    // ================================================================ 外観
    /// 選択と、最後に取れた OS の明暗から、いま当てる明暗を決めて当てる。
    /// 「システムに合わせる」で OS の明暗がまだ分からないときは、今の配色を保つ。
    fn apply_resolved(&mut self, ui: &MainWindow) {
        let dark = match (self.appearance.as_str(), self.system_dark) {
            ("system", None) => self.dark,
            (a, sys) => resolve_dark(a, sys),
        };
        theme::apply(ui, dark);
        self.dark = dark;
        self.apply_chrome();
    }

    /// 窓の枠 (Windows のタイトルバーなど) に外観を当てる。窓が出る前は何もしないので、出した後にも呼ぶ。
    /// Windows 以外では何もせず `false`。
    pub fn apply_chrome(&self) -> bool {
        let Some(ui) = self.ui.upgrade() else {
            return false;
        };
        let pref = match self.appearance.as_str() {
            "dark" => Some(true),
            "light" => Some(false),
            _ => None,
        };
        winos::apply_chrome(ui.window(), pref, self.dark)
    }

    /// 2 秒ごとの追従を始める。
    fn start_following(&mut self) {
        let me = self.me.clone();
        self.appearance_timer
            .start(TimerMode::Repeated, APPEARANCE_POLL, move || {
                if let Some(shell) = me.upgrade() {
                    let mut s = shell.borrow_mut();
                    if s.appearance == "system" {
                        s.probe();
                    }
                }
            });
    }

    /// OS の明暗の判定を別スレッドで始める (前の判定が終わっていなければ始めない)。
    fn probe(&mut self) {
        if self.probing {
            return;
        }
        self.probing = true;
        (self.deps.probe_runner)(self.deps.system_dark.clone());
    }

    /// 別スレッドの判定の結果 (UI スレッドで呼ぶ)。判定できなければ今の外観を保つ。
    pub fn system_dark_probed(&mut self, dark: Option<bool>) {
        self.probing = false;
        let Some(dark) = dark else { return };
        self.system_dark = Some(dark);
        if self.appearance == "system"
            && self.dark != dark
            && let Some(ui) = self.ui.upgrade()
        {
            self.apply_resolved(&ui);
        }
    }

    // ================================================================ 出力
    fn apply(&mut self, upd: Update, defer: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        if let Some(c) = upd.resources {
            self.res.apply(c, defer);
        }
        if let Some(c) = upd.files {
            self.files.apply(c, defer);
        }
        if upd.reveal_resources.is_some() {
            self.res.reveal = upd.reveal_resources;
        }
        if upd.reveal_files.is_some() {
            self.files.reveal = upd.reveal_files;
        }
        if let Some(s) = &upd.status {
            ui.set_status_text(s.text.as_str().into());
            ui.set_status_error(s.error);
        }
        if let Some(b) = upd.busy {
            ui.set_busy(b);
        }
        if let Some(l) = &upd.location {
            ui.set_location(l.as_str().into());
        }
        if let Some(a) = upd.appearance {
            self.appearance = a;
            self.apply_resolved(&ui);
            if self.appearance == "system" {
                // 最後に取れた値で先に切り替え、すぐに別スレッドで調べ直す (UI スレッドでは待たない)
                self.probe();
            }
        }
        if let Some(cm) = upd.context_menu {
            self.ctx = Some(cm);
        }
        if (self.res.stale || self.files.stale) && defer {
            self.schedule_flush();
        } else {
            self.flush(&ui);
        }
        if let Some(panel) = &upd.mcp_panel {
            self.show_mcp_panel(&ui, panel.as_ref());
        }
        self.refresh_menu();
        for job in upd.jobs {
            (self.deps.runner)(job);
        }
        for req in upd.requests {
            self.request(&ui, req);
        }
        if upd.exit {
            let _ = slint::quit_event_loop();
        }
    }

    /// MCP のリソースの状態を出す (`None` ならファイル ツリーに戻す)。
    fn show_mcp_panel(&mut self, ui: &MainWindow, panel: Option<&McpPanel>) {
        ui.set_mcp_visible(panel.is_some());
        let Some(panel) = panel else { return };
        ui.set_mcp_info(mcp_info(panel));
        self.leave_hidden_tree(ui);
    }

    /// ファイル ツリーを隠している間は、フォーカスをリソース一覧に置く。
    fn leave_hidden_tree(&mut self, ui: &MainWindow) {
        if ui.get_mcp_visible() && self.app.focus() == Pane::Files {
            // `Shell` を借りている間は `focus-gained` が届かないので、`App` にも伝える。
            let _ = self.app.handle(Input::Focus(Pane::Resources));
            ui.invoke_focus_res();
        }
    }

    /// 後回しにした `set_vec` と、選択行へのスクロールを行う。
    fn flush(&mut self, ui: &MainWindow) {
        if self.res.stale {
            self.res.set_all();
        }
        if self.files.stale {
            self.files.set_all();
        }
        if let Some(i) = self.res.reveal.take() {
            ui.invoke_reveal_res(i as i32);
        }
        if let Some(i) = self.files.reveal.take() {
            ui.invoke_reveal_file(i as i32);
        }
    }

    fn schedule_flush(&mut self) {
        let me = self.me.clone();
        self.flush_timer
            .start(TimerMode::SingleShot, Duration::ZERO, move || {
                if let Some(shell) = me.upgrade() {
                    let mut s = shell.borrow_mut();
                    if let Some(ui) = s.ui.upgrade() {
                        s.flush(&ui);
                    }
                }
            });
    }

    fn refresh_menu(&mut self) {
        let st = MenuState::of(self.app.config());
        if self.menu.as_ref() == Some(&st) {
            return;
        }
        if let Some(ui) = self.ui.upgrade() {
            menu::set_menu(&ui, &menu::build(&st));
        }
        self.menu = Some(st);
    }

    // ================================================================ 要求
    fn request(&mut self, ui: &MainWindow, req: Request) {
        match req {
            Request::CopyToClipboard(text) => {
                if let Err(e) = self.deps.clipboard.set_text(&text) {
                    ui.set_status_text(format!("クリップボードにコピーできません: {e}").into());
                    ui.set_status_error(true);
                }
            }
            Request::Quit => self.quit(ui),
            // ダイアログを出す要求。エラーは、モデルがステータスにも出している。
            other => self.open_dialog(ui, other),
        }
    }

    // ================================================================ ダイアログ
    /// ダイアログを出す。すでに出していれば、閉じるまで待たせる。
    fn open_dialog(&mut self, ui: &MainWindow, req: Request) {
        // 閉じた直後に同じ回で次を出すと、`Dlg.kind` が同じ値に戻るだけで `if` の中身が作り直されず、
        // 入力欄の `take-focus` が走らない。そのため、閉じた直後の要求は次の回に回す。
        if self.dialog.is_some() || self.just_closed || !self.queued.is_empty() {
            let ask = match &req {
                Request::AskPassword { ask, .. } | Request::ConfirmHostKey { ask, .. } => {
                    Some(*ask).filter(|a| self.app.is_ask_pending(*a))
                }
                _ => None,
            };
            self.queued.push_back((req, ask));
            return;
        }
        self.dialog = dialogs::present(ui, &req);
    }

    /// 閉じて、待っている要求があれば次を出す。入力した文字 (パスワード) は消す。
    fn close_dialog(&mut self, ui: &MainWindow) {
        self.dialog = None;
        self.pick_serial += 1;
        dialogs::clear(ui);
        self.just_closed = true;
        self.schedule_queued();
        self.leave_hidden_tree(ui);
        match self.app.focus() {
            Pane::Resources => ui.invoke_focus_res(),
            Pane::Files => ui.invoke_focus_file(),
        }
    }

    /// 閉じたあと、待たせていた要求を出す (答えの処理で新しい要求が出ていれば、その後に)。
    /// イベント ループの次の回に出す (`open_dialog` の注を参照)。
    fn schedule_queued(&mut self) {
        let me = self.me.clone();
        self.queue_timer
            .start(TimerMode::SingleShot, Duration::ZERO, move || {
                if let Some(shell) = me.upgrade() {
                    let mut s = shell.borrow_mut();
                    s.just_closed = false;
                    if let Some(ui) = s.ui.upgrade() {
                        s.open_queued(&ui);
                    }
                }
            });
    }

    /// 待たせていた要求のうち、次の 1 つを出す。待っている間に捨てられた問い合わせは飛ばす。
    fn open_queued(&mut self, ui: &MainWindow) {
        while self.dialog.is_none()
            && let Some((req, ask)) = self.queued.pop_front()
        {
            if ask.is_none_or(|a| self.app.is_ask_pending(a)) {
                self.dialog = dialogs::present(ui, &req);
            }
        }
    }

    /// OK / はい / Enter。
    fn dialog_accept(&mut self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let Some(active) = self.dialog.clone() else {
            return;
        };
        let d = ui.global::<Dlg>();
        let answer = match active {
            Active::Resource { orig, confirm } => {
                let res = if let Some(res) = confirm {
                    // 「このまま登録しますか?」に はい
                    res
                } else {
                    match check_form(
                        &dialogs::read_form(&ui),
                        orig.as_ref().map(|r| r.id.as_str()),
                        &self.app.config().resources,
                        self.deps.os,
                        &self.deps.env,
                    ) {
                        Check::Ok(res) => res,
                        Check::Invalid(msg) => {
                            d.set_f_error(msg.into());
                            return;
                        }
                        Check::ConfirmMissing { resource, message } => {
                            d.set_sub_message(message.into());
                            d.set_title("確認".into());
                            self.dialog = Some(Active::Resource {
                                orig,
                                confirm: Some(resource),
                            });
                            return;
                        }
                    }
                };
                Some(if orig.is_some() {
                    Input::ResourceEdited(res)
                } else {
                    Input::ResourceAdded(res)
                })
            }
            Active::Remove(id) => Some(Input::RemoveConfirmed(id)),
            Active::MemoCommand => Some(Input::MemoCommand(d.get_text().into())),
            Active::Password(ask) => Some(Input::Password {
                ask,
                password: Some(d.get_text().into()),
            }),
            Active::HostKey(ask) => Some(Input::HostKey { ask, accept: true }),
            Active::Help | Active::About | Active::Error => None,
        };
        self.close_dialog(&ui);
        if let Some(input) = answer {
            #[cfg(test)]
            self.answers.push(format!("{input:?}"));
            self.dispatch(input);
        }
    }

    /// キャンセル / いいえ / Esc。
    fn dialog_cancel(&mut self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let Some(active) = self.dialog.clone() else {
            return;
        };
        let answer = match active {
            // 「このまま登録しますか?」に いいえ: 入力に戻る
            Active::Resource {
                orig,
                confirm: Some(_),
            } => {
                let d = ui.global::<Dlg>();
                d.set_sub_message("".into());
                d.set_title(
                    if orig.is_some() {
                        "リソースの編集"
                    } else {
                        "リソースの追加"
                    }
                    .into(),
                );
                self.dialog = Some(Active::Resource {
                    orig,
                    confirm: None,
                });
                return;
            }
            Active::Password(ask) => Some(Input::Password {
                ask,
                password: None,
            }),
            Active::HostKey(ask) => Some(Input::HostKey { ask, accept: false }),
            _ => None,
        };
        self.close_dialog(&ui);
        if let Some(input) = answer {
            #[cfg(test)]
            self.answers.push(format!("{input:?}"));
            self.dispatch(input);
        }
    }

    /// 「参照...」。選び終わるまで、ほかの操作はできない (膜が止める)。
    fn dialog_browse(&mut self) {
        let Some(ui) = self.ui.upgrade() else { return };
        if !matches!(self.dialog, Some(Active::Resource { confirm: None, .. })) {
            return;
        }
        // 選んでいる種類の欄を覚える (選んでいる間に種類を変えても、入れる先は変えない)。
        let d = ui.global::<Dlg>();
        let kind = dialogs::index_kind(d.get_f_type());
        let initial = match kind {
            ResourceType::Local => d.get_f_path(),
            ResourceType::Mcp if !d.get_f_mcp_ssh() => d.get_f_mcp_path(),
            // ほかの欄には「参照...」が無い
            _ => return,
        };
        let mut initial = initial.trim().to_owned();
        if kind == ResourceType::Mcp {
            // `~` や相対パスは、開くときと同じフォルダにして渡す。
            initial = local_folder(&initial, self.deps.os, &self.deps.env)
                .to_string_lossy()
                .into_owned();
        }
        self.pick_serial += 1;
        let serial = self.pick_serial;
        let me = self.me.clone();
        self.deps.picker.pick(
            initial,
            Box::new(move |picked| {
                if let Some(shell) = me.upgrade() {
                    shell.borrow_mut().folder_picked(serial, kind, picked);
                }
            }),
        );
    }

    /// 「参照...」の答え。ダイアログがまだ同じ入力のままなら、フォルダの欄に入れる。
    fn folder_picked(&mut self, serial: u64, kind: ResourceType, picked: Option<String>) {
        let Some(ui) = self.ui.upgrade() else { return };
        if serial != self.pick_serial
            || !matches!(self.dialog, Some(Active::Resource { confirm: None, .. }))
        {
            return;
        }
        if let Some(p) = picked {
            let d = ui.global::<Dlg>();
            if kind == ResourceType::Mcp {
                d.set_f_mcp_path(p.into());
            } else {
                d.set_f_path(p.into());
            }
        }
    }

    fn url_edited(&mut self, url: &str) {
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Dlg>().set_f_info(url_judgement(url).into());
        }
    }

    /// 要求を直接出す (テスト用。パスワードなど、SSH の接続を使わずに試すため)。
    #[cfg(test)]
    pub fn show_request(&mut self, req: Request) {
        if let Some(ui) = self.ui.upgrade() {
            self.request(&ui, req);
        }
    }

    /// ウィンドウの大きさと位置、分割の位置を `Input::Quit` で返して終了する。
    /// 最大化、最小化、全画面のときは、大きさと位置を渡さない (前に保存した値が残る)。
    pub fn quit(&mut self, ui: &MainWindow) {
        let (geometry, position) = match (self.deps.end_state)(ui.window()) {
            EndState::Normal(position) => {
                let scale = ui.window().scale_factor();
                let size = ui.window().size().to_logical(scale);
                (format_geometry(size.width, size.height), position)
            }
            EndState::NotNormal => (String::new(), None),
        };
        self.dispatch(Input::Quit {
            geometry,
            sash: ui.get_split_pos().round() as i64,
            position,
        });
    }

    // ================================================================ 右クリックのメニュー
    fn right_click(&mut self, pane: Pane, row: i32, x: f32, y: f32) {
        self.ctx = None;
        self.dispatch(Input::RightClick {
            pane,
            row: usize::try_from(row).ok(),
        });
        let Some(ui) = self.ui.upgrade() else { return };
        let Some(cm) = self.ctx.clone() else { return };
        let labels: Vec<slint::SharedString> = cm.items.iter().map(|i| i.label().into()).collect();
        let items = ModelRc::new(VecModel::from(labels));
        match cm.pane {
            Pane::Resources => {
                ui.set_res_ctx_items(items);
                ui.invoke_show_res_context(x, y);
            }
            Pane::Files => {
                ui.set_file_ctx_items(items);
                ui.invoke_show_file_context(x, y);
            }
        }
    }

    fn ctx_activated(&mut self, index: i32) {
        let item: Option<ContextItem> = self
            .ctx
            .as_ref()
            .and_then(|c| c.items.get(usize::try_from(index).ok()?).cloned());
        if let Some(item) = item {
            self.dispatch(Input::ContextItem(item));
        }
    }

    fn key(&mut self, ui: &MainWindow, text: &str, ctrl: bool, alt: bool, shift: bool) -> bool {
        // ダイアログを開いている間は、ツリーにキーを渡さない。
        if self.dialog.is_some() {
            return false;
        }
        let Some(key) = to_key(text, ctrl, alt, shift) else {
            return false;
        };
        let rows = match self.app.focus() {
            Pane::Resources => ui.get_res_page_rows(),
            Pane::Files => ui.get_file_page_rows(),
        };
        // 1 度に動く行数 (PageUp / PageDown) は、いま見えている行数。
        let advance_page = usize::try_from(rows).unwrap_or(1).max(1);
        let upd = self.app.handle(Input::PageSize(advance_page));
        self.apply(upd, false);
        let now = self.now();
        let upd = self.app.advance(now);
        self.apply(upd, false);
        let upd = self.app.handle(Input::Key(key));
        let handled = upd.key_handled;
        self.apply(upd, false);
        self.rearm();
        handled
    }
}

fn button_command(name: &str) -> Option<Command> {
    Some(match name {
        "add" => Command::Add,
        "edit" => Command::Edit,
        "remove" => Command::Remove,
        "up" => Command::MoveUp,
        "down" => Command::MoveDown,
        "reconnect" => Command::Reconnect,
        _ => return None,
    })
}

/// Slint のコールバックを `Shell` に結ぶ。
fn wire(ui: &MainWindow, shell: &Handle) {
    macro_rules! with {
        ($shell:ident, $body:expr) => {{
            let $shell = Rc::downgrade(shell);
            $body
        }};
    }
    // 右クリック以外の、ツリーの操作
    for pane in [Pane::Resources, Pane::Files] {
        let on_click = with!(s, move |row: i32, indicator: bool| {
            if let (Some(s), Ok(row)) = (s.upgrade(), usize::try_from(row)) {
                s.borrow_mut().dispatch(Input::Click {
                    pane,
                    row,
                    indicator,
                });
            }
        });
        let on_double = with!(s, move |row: i32| {
            if let (Some(s), Ok(row)) = (s.upgrade(), usize::try_from(row)) {
                s.borrow_mut().dispatch(Input::DoubleClick {
                    pane,
                    row: Some(row),
                });
            }
        });
        // `Shell` の中から焦点を動かした (`close_dialog` など) ときは、すでに `App` の焦点に合っているので、
        // 借りられなければ何もしない。
        let on_focus = with!(s, move || {
            if let Some(s) = s.upgrade()
                && let Ok(mut s) = s.try_borrow_mut()
            {
                s.dispatch(Input::Focus(pane));
            }
        });
        let on_blank = with!(s, move || {
            if let Some(s) = s.upgrade() {
                s.borrow_mut()
                    .dispatch(Input::DoubleClick { pane, row: None });
            }
        });
        let on_right = with!(s, move |row: i32, x: f32, y: f32| {
            if let Some(s) = s.upgrade() {
                s.borrow_mut().right_click(pane, row, x, y);
            }
        });
        let on_ctx = with!(s, move |i: i32| {
            if let Some(s) = s.upgrade() {
                s.borrow_mut().ctx_activated(i);
            }
        });
        match pane {
            Pane::Resources => {
                ui.on_res_clicked(on_click);
                ui.on_res_double_clicked(on_double);
                ui.on_res_focus_gained(on_focus);
                ui.on_res_blank_double_clicked(on_blank);
                ui.on_res_right_clicked(on_right);
                ui.on_res_ctx_activated(on_ctx);
            }
            Pane::Files => {
                ui.on_file_clicked(on_click);
                ui.on_file_double_clicked(on_double);
                ui.on_file_focus_gained(on_focus);
                ui.on_file_blank_double_clicked(on_blank);
                ui.on_file_right_clicked(on_right);
                ui.on_file_ctx_activated(on_ctx);
            }
        }
    }
    {
        let s = Rc::downgrade(shell);
        let w = ui.as_weak();
        ui.on_key_event(move |text, ctrl, alt, shift| {
            let (Some(s), Some(ui)) = (s.upgrade(), w.upgrade()) else {
                return false;
            };
            s.borrow_mut().key(&ui, &text, ctrl, alt, shift)
        });
    }
    {
        let s = Rc::downgrade(shell);
        ui.on_menu_activated(move |id| {
            // ダイアログを開いている間は、メニューも使えない (メニュー バーは膜の外にある)
            if let (Some(s), Some(c)) = (s.upgrade(), menu::command_for(&id)) {
                let mut s = s.borrow_mut();
                if s.dialog.is_none() {
                    s.dispatch(Input::Command(c));
                }
            }
        });
    }
    {
        let s = Rc::downgrade(shell);
        ui.on_button(move |name| {
            if let (Some(s), Some(c)) = (s.upgrade(), button_command(&name)) {
                s.borrow_mut().dispatch(Input::Command(c));
            }
        });
    }
    // ダイアログの答え
    {
        let d = ui.global::<Dlg>();
        let s = Rc::downgrade(shell);
        d.on_accept(move || {
            if let Some(s) = s.upgrade() {
                s.borrow_mut().dialog_accept();
            }
        });
        let s = Rc::downgrade(shell);
        d.on_cancel(move || {
            if let Some(s) = s.upgrade() {
                s.borrow_mut().dialog_cancel();
            }
        });
        let s = Rc::downgrade(shell);
        d.on_browse(move || {
            if let Some(s) = s.upgrade() {
                s.borrow_mut().dialog_browse();
            }
        });
        let s = Rc::downgrade(shell);
        d.on_url_edited(move |url| {
            if let Some(s) = s.upgrade() {
                s.borrow_mut().url_edited(&url);
            }
        });
    }
    // ウィンドウを閉じるボタンも、終了の扱い (大きさと位置、分割の位置を保存してから、イベント ループを止める)。
    {
        let s = Rc::downgrade(shell);
        let w = ui.as_weak();
        ui.window().on_close_requested(move || {
            if let (Some(s), Some(ui)) = (s.upgrade(), w.upgrade()) {
                s.borrow_mut().quit(&ui);
            }
            slint::CloseRequestResponse::KeepWindowShown
        });
    }
}

/// 最初のフォーカスをリソース一覧に置く (ウィンドウを出したあとで呼ぶ)。
pub fn focus_initial(ui: &MainWindow) {
    ui.invoke_focus_res();
}
