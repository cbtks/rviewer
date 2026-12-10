//! UI 層の本体。`rviewer-core::model::App` の状態を Slint に映し、Slint の入力を `App` に渡す。
//!
//! ロジックは `model` にあり、ここには持たない。やることは次のとおり。
//!
//! - Slint のコールバック (クリック、キー、メニュー、ボタン) を `Input` にして `App::handle` に渡す。
//! - 返ってきた `Update` を画面に映す (行の差分、ステータス、待ちカーソル、場所、外観、右クリックのメニュー)。
//! - `Update.jobs` を別スレッドで実行し、結果を `slint::invoke_from_event_loop` で `Input::JobDone` として戻す。
//! - `App::next_deadline()` の時刻にタイマーを置き、`App::advance` に時計を渡す (保存の予約)。
//! - `Update.requests` のうち、クリップボードへのコピーと終了をつなぐ。ダイアログ系は S13 (`TODO(S13)`)。
//!
//! # 行の差分と、クリックの中の `set_vec`
//!
//! `RowsChange::Patch` は `set_row_data`、`Replace` は `set_vec`。ただし、クリックの処理の中で `set_vec` すると
//! ダブルクリックが取れなくなる (S2) ので、クリック / ダブルクリック / 右クリックから出た `Replace` は
//! イベント ループに後回しにする (`flush`)。後回しの間の `Patch` は、写しの行 (`PaneRows::rows`) に
//! 取り込むので、行の内容は食い違わない。

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rviewer_core::appearance::resolve_dark;
use rviewer_core::config::Config;
use rviewer_core::model::{
    App, Backend, Command, ContextItem, ContextMenu, Icon, Input, Job, Pane, Request, Row,
    RowsChange, Update,
};
use slint::{ComponentHandle, LogicalSize, Model, ModelRc, Timer, TimerMode, VecModel};

use crate::clipboard::Clip;
use crate::keys::to_key;
use crate::menu::{self, MenuState};
use crate::session::{DEFAULT_SIZE, format_geometry, parse_geometry};
use crate::{MainWindow, RowData, theme};

/// 仕事を実行する部品。実際は別スレッドで実行して、結果を UI スレッドに戻す。テストは同期の実行器を使う。
pub type Runner = Box<dyn Fn(Job)>;

/// 外の世界との結び目。テストでは差し替える。
pub struct Deps {
    pub clipboard: Box<dyn Clip>,
    pub runner: Runner,
    /// OS の明暗 (判定できなければ `None`)。
    pub system_dark: Box<dyn Fn() -> Option<bool>>,
}

thread_local! {
    /// 別スレッドの仕事の結果の戻り先 (UI スレッドの `Shell`)。
    static CURRENT: RefCell<Weak<RefCell<Shell>>> = const { RefCell::new(Weak::new()) };
}

/// 実際の実行器。別スレッドで `job.run()` し、結果は `invoke_from_event_loop` で UI スレッドに戻す。
pub fn thread_runner() -> Runner {
    Box::new(|job: Job| {
        std::thread::spawn(move || {
            let result = job.run();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(shell) = CURRENT.with(|c| c.borrow().upgrade()) {
                    shell.borrow_mut().dispatch(Input::JobDone(result));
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
    epoch: Instant,
    timer: Timer,
    flush_timer: Timer,
    me: Weak<RefCell<Shell>>,
    /// 右クリックのメニューの項目 (選ばれた番号から引く)。
    ctx: Option<ContextMenu>,
    menu: Option<MenuState>,
}

pub type Handle = Rc<RefCell<Shell>>;

impl Shell {
    /// `App` を作り、画面の初期状態を入れ、コールバックを結ぶ。
    pub fn install(ui: &MainWindow, cfg: Config, backend: Arc<dyn Backend>, deps: Deps) -> Handle {
        let size = parse_geometry(&cfg.geometry).unwrap_or(DEFAULT_SIZE);
        let sash = cfg.sash;
        let dark = resolve_dark(&cfg.appearance, (deps.system_dark)());
        let app = App::new(cfg, backend);
        let shell = Rc::new(RefCell::new(Shell {
            res: PaneRows::new(app.resource_rows()),
            files: PaneRows::new(app.file_rows()),
            app,
            ui: ui.as_weak(),
            deps,
            epoch: Instant::now(),
            timer: Timer::default(),
            flush_timer: Timer::default(),
            me: Weak::new(),
            ctx: None,
            menu: None,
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
        self.epoch.elapsed().as_millis() as u64
    }

    // ================================================================ 入力
    /// 入力を `App` に渡して、結果を画面に映す。時計も先に進める。
    pub fn dispatch(&mut self, input: Input) {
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
        if let Some(a) = &upd.appearance {
            theme::apply(&ui, resolve_dark(a, (self.deps.system_dark)()));
        }
        if let Some(cm) = upd.context_menu {
            self.ctx = Some(cm);
        }
        if (self.res.stale || self.files.stale) && defer {
            self.schedule_flush();
        } else {
            self.flush(&ui);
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
            // エラーは、モデルがステータスにも出している。ダイアログは S13。
            Request::Error { .. } => {}
            // TODO(S13): 以降はダイアログを出す。答えを待つ問い合わせは、S12 では取り消しの答えを返して、
            // モデルの待ち状態を残さない。
            Request::AskPassword { ask, .. } => {
                self.dispatch(Input::Password {
                    ask,
                    password: None,
                });
            }
            Request::ConfirmHostKey { ask, .. } => {
                self.dispatch(Input::HostKey { ask, accept: false });
            }
            Request::AddResource
            | Request::EditResource(_)
            | Request::ConfirmRemove { .. }
            | Request::AskMemoCommand { .. }
            | Request::About { .. } => {
                ui.set_status_text("この操作のダイアログは、まだありません".into());
                ui.set_status_error(true);
            }
        }
    }

    /// ウィンドウの大きさと分割の位置を `Input::Quit` で返して終了する。
    pub fn quit(&mut self, ui: &MainWindow) {
        let scale = ui.window().scale_factor();
        let size = ui.window().size().to_logical(scale);
        self.dispatch(Input::Quit {
            geometry: format_geometry(size.width, size.height),
            sash: ui.get_split_pos().round() as i64,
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
                ui.on_res_blank_double_clicked(on_blank);
                ui.on_res_right_clicked(on_right);
                ui.on_res_ctx_activated(on_ctx);
            }
            Pane::Files => {
                ui.on_file_clicked(on_click);
                ui.on_file_double_clicked(on_double);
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
            if let (Some(s), Some(c)) = (s.upgrade(), menu::command_for(&id)) {
                s.borrow_mut().dispatch(Input::Command(c));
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
    // ウィンドウを閉じるボタンも、終了の扱い (大きさと分割の位置を保存してから、イベント ループを止める)。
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
