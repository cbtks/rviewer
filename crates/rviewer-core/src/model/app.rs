//! UI 全体の状態機械。
//!
//! 入力 ([`Input`]: キー、クリック、メニュー、別スレッドの結果、問い合わせの答えなど) を受けて
//! 状態を変え、出力 ([`Update`]: 行の差分、ステータス、待ちカーソル、場所の表示、ダイアログを開く要求、
//! 別スレッドで実行する仕事) を返す。UI の部品にもスレッドにも時計にも依存しないので、同期のテストで
//! 駆動できる。
//!
//! # つなぎ方 (UI 層)
//!
//! 1. `App::new(cfg, backend)` で作り、`resource_rows()` / `file_rows()` / `status()` で最初の画面を作る。
//! 2. イベントのたびに `app.advance(now_ms)` で時計を進めてから `app.handle(input)` を呼ぶ
//!    (時計だけ進めたいときは `advance` だけ。`next_deadline()` の時刻に呼ぶタイマーを置く)。
//! 3. 返ってきた [`Update`] を画面に映す。`jobs` は別スレッドで `job.run()` し、`JobResult` を
//!    UI スレッドの `invoke_from_event_loop` で `Input::JobDone` として戻す。`requests` はダイアログを
//!    開く要求で、答えは `Input::Password` / `Input::ResourceAdded` などで戻す。
//!
//! # 世代と通し番号
//!
//! 右の表示を切り替える (`clear_view`) たびに世代が進み、その前に始めた仕事の結果は捨てる。
//! ブランチ一覧の取得はリソースごとの通し番号で、古い結果で新しい一覧を上書きしない。
//!
//! # 保存
//!
//! 場所・メニューの切り替えは、最後の変更の 1 秒後にまとめて保存する。リソースの変更と
//! 「テキストを開くコマンド」はすぐ保存する。時刻は `advance` で知らせる。

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use serde_json::Value;

use crate::appearance::normalize_appearance;
use crate::backends::View;
use crate::config::{Config, Resource, ResourceType, normalize_markdown_html};
use crate::opener::OpenOptions;
use crate::placement::WindowPosition;
use crate::proc::{Failure, Interaction};

use super::files::{self, FileId, FileTree, dir_iid, parent_dir};
use super::job::{Backend, Job, JobId, JobOutput, JobResult, panic_message};
use super::keys::{Key, KeyCode};
use super::resources::{self, ResId, ResourceList, branch_iid, res_iid};
use super::tree::{Nav, Row, RowsChange, Step};

/// 変更を保存するまでの遅れ (ミリ秒)。
pub const SAVE_DELAY_MS: u64 = 1000;

/// 仕事の実行中のステータス。
const IDLE_STATUS_BUSY: &str = "読み込み中...";
/// 何もしていないときのステータス (xviewer の起動時と同じ)。
const IDLE_STATUS: &str = "準備完了";

/// どちらのツリーか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Resources,
    Files,
}

/// ステータス バーの文言。`error` ならエラー色で出す。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub text: String,
    pub error: bool,
}

/// 右クリックのメニューの項目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextItem {
    /// git リソース (リソース id) のブランチ一覧を取り直す。
    RefreshBranches(String),
    /// ファイルを開く (フォルダなら開閉)。
    Open,
    /// 選んでいる行のパスをコピーする。
    CopyPath,
}

impl ContextItem {
    pub fn label(&self) -> &'static str {
        match self {
            ContextItem::RefreshBranches(_) => "ブランチ一覧を更新",
            ContextItem::Open => "開く",
            ContextItem::CopyPath => "パスをコピー",
        }
    }
}

/// 出すべき右クリックのメニュー。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextMenu {
    pub pane: Pane,
    /// 右クリックした行。
    pub row: usize,
    pub items: Vec<ContextItem>,
}

/// メニューとボタンの操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// ファイル → リソースを追加 (Ctrl+N)。
    Add,
    /// ファイル → リソースを編集。
    Edit,
    /// ファイル → リソースを削除。
    Remove,
    MoveUp,
    MoveDown,
    /// ファイル → 終了 (Ctrl+Q)。
    Quit,
    /// 表示 → 再読み込み (F5)。
    Refresh,
    ToggleHidden,
    ToggleMarkdownLineNumbers,
    /// `text` / `safe` / `raw`。
    SetMarkdownHtml(String),
    /// `system` / `light` / `dark`。
    SetAppearance(String),
    /// 設定 → テキストを開くコマンド...
    AskMemoCommand,
    /// ヘルプ → rviewer について。
    About,
}

/// 問い合わせの番号。答えを問い合わせに結び付ける。
pub type AskId = u64;

/// UI にダイアログなどを出してもらう要求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// リソースの追加ダイアログ。答えは `Input::ResourceAdded` (取り消しなら何も返さない)。
    AddResource,
    /// リソースの編集ダイアログ。答えは `Input::ResourceEdited`。
    EditResource(Resource),
    /// 削除の確認。はいなら `Input::RemoveConfirmed(id)`。
    ConfirmRemove {
        id: String,
        title: String,
        message: String,
    },
    /// 「テキストを開くコマンド」の入力。答えは `Input::MemoCommand`。
    AskMemoCommand {
        title: String,
        message: String,
        initial: String,
    },
    /// 「rviewer について」。
    About { title: String, message: String },
    /// エラーのダイアログ。ステータスにも出している。
    Error { title: String, message: String },
    /// パスワードの入力 (伏せ字)。答えは `Input::Password` (取り消しは `None`)。
    AskPassword {
        ask: AskId,
        title: String,
        /// 本文 (接続先と、「パスワードが違います...」などの案内)。
        prompt: String,
        /// 前のパスワードが通らなかったとき true。
        retry: bool,
    },
    /// 未知のホスト鍵の確認。答えは `Input::HostKey`。
    ConfirmHostKey {
        ask: AskId,
        title: String,
        message: String,
        host: String,
        key_type: String,
        fingerprint: String,
    },
    /// クリップボードへコピーする。
    CopyToClipboard(String),
    /// 終了する。UI は大きさと分割の位置を `Input::Quit` で返す。
    Quit,
}

/// モデルへの入力。
#[derive(Debug, Clone)]
pub enum Input {
    Key(Key),
    /// 行のクリック。`indicator` は開閉の印のクリック。
    Click {
        pane: Pane,
        row: usize,
        indicator: bool,
    },
    /// ダブルクリック (1 回目のクリックは `Click` で別に渡す)。`row` が `None` なら空き領域。
    DoubleClick {
        pane: Pane,
        row: Option<usize>,
    },
    /// 右クリック。`row` が `None` なら空き領域。
    RightClick {
        pane: Pane,
        row: Option<usize>,
    },
    /// ツリーにフォーカスが移った (キーの宛先)。
    Focus(Pane),
    /// 右クリックのメニューの項目。
    ContextItem(ContextItem),
    Command(Command),
    /// 別スレッドの仕事の結果。
    JobDone(JobResult),
    /// パスワードの答え。`None` は取り消し。
    Password {
        ask: AskId,
        password: Option<String>,
    },
    /// ホスト鍵の答え。
    HostKey {
        ask: AskId,
        accept: bool,
    },
    ResourceAdded(Resource),
    ResourceEdited(Resource),
    RemoveConfirmed(String),
    /// 「テキストを開くコマンド」の入力 (取り消しは何も返さない)。
    MemoCommand(String),
    /// PageUp / PageDown で動く行数 (見えている行数)。
    PageSize(usize),
    /// 終了する。`geometry` は `WxH` (空なら保存しない)、`sash` は分割の位置 (負なら保存しない)、
    /// `position` は窓の位置 (`None` なら前に保存した値を残す)。
    Quit {
        geometry: String,
        sash: i64,
        position: Option<WindowPosition>,
    },
}

/// モデルの出力。変わらなかった項目は `None` / 空。
#[derive(Debug, Default, Clone)]
pub struct Update {
    /// リソース一覧の行の変化。
    pub resources: Option<RowsChange>,
    /// ファイル ツリーの行の変化。
    pub files: Option<RowsChange>,
    /// 選択が変わった行の番号 (見える位置までスクロールする)。
    pub reveal_resources: Option<usize>,
    pub reveal_files: Option<usize>,
    pub status: Option<Status>,
    /// 処理中か (待ちカーソル)。変わったときだけ。
    pub busy: Option<bool>,
    /// 右上の場所の表示。
    pub location: Option<String>,
    pub requests: Vec<Request>,
    /// 別スレッドで実行する仕事。
    pub jobs: Vec<Job>,
    pub context_menu: Option<ContextMenu>,
    /// 外観を選んだ (`system` / `light` / `dark`)。
    pub appearance: Option<String>,
    /// 設定を保存した。
    pub saved: bool,
    /// キーをモデルが処理した (処理しなかった文字キーは UI が使ってよい)。
    pub key_handled: bool,
    /// 終了してよい (`Input::Quit` のあと)。
    pub exit: bool,
}

#[derive(Debug, Clone)]
struct Expand {
    parts: Vec<String>,
    next: usize,
}

#[derive(Clone)]
enum JobKind {
    ListRoot {
        target: String,
    },
    ListDir {
        rel: String,
        expand: Option<Expand>,
    },
    Branches {
        res: Resource,
        seq: u64,
        restore: bool,
    },
    GitRefresh {
        res: Resource,
        branch: String,
        folder: String,
    },
    OpenFile {
        name: String,
    },
    #[cfg(test)]
    Probe,
}

type Work = Arc<dyn Fn() -> Result<JobOutput, Failure> + Send + Sync>;

#[derive(Clone)]
struct Pending {
    kind: JobKind,
    /// 表示を切り替えたら捨てる仕事の世代。
    gen_: Option<u64>,
    work: Work,
    /// SSH の問い合わせの宛先にするリソース。
    res: Option<Resource>,
}

struct Ask {
    pending: Pending,
    res_id: String,
    fingerprint: String,
}

/// UI 全体の状態。
pub struct App {
    cfg: Config,
    backend: Arc<dyn Backend>,
    res: ResourceList,
    files: FileTree,
    focus: Pane,
    gen_: u64,
    view: Option<Arc<dyn View>>,
    cur_res: Option<Resource>,
    cur_branch: String,
    busy: usize,
    cursor_busy: bool,
    /// いまのステータスは、仕事の内容を具体的に示す文言 (「<名前> を開いています...」など)。
    /// 「読み込み中...」で上書きしない。
    progress_status: bool,
    next_job: JobId,
    pending: HashMap<JobId, Pending>,
    next_ask: AskId,
    asks: HashMap<AskId, Ask>,
    status: Status,
    location: String,
    now: u64,
    save_due: Option<u64>,
    page: usize,
    revealed_res: Option<String>,
    revealed_files: Option<String>,
    out: Update,
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("")
}

impl App {
    pub fn new(cfg: Config, backend: Arc<dyn Backend>) -> App {
        let mut app = App {
            cfg,
            backend,
            res: ResourceList::new(),
            files: FileTree::new(),
            focus: Pane::Resources,
            gen_: 0,
            view: None,
            cur_res: None,
            cur_branch: String::new(),
            busy: 0,
            cursor_busy: false,
            progress_status: false,
            next_job: 1,
            pending: HashMap::new(),
            next_ask: 1,
            asks: HashMap::new(),
            status: Status {
                text: IDLE_STATUS.to_owned(),
                error: false,
            },
            location: String::new(),
            now: 0,
            save_due: None,
            page: 10,
            revealed_res: None,
            revealed_files: None,
            out: Update::default(),
        };
        app.res.populate(&app.cfg);
        // 最初の行は `resource_rows()` で渡すので、差分としては出さない。
        app.res.tree.take_change();
        app
    }

    // ================================================================ 参照
    pub fn config(&self) -> &Config {
        &self.cfg
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    pub fn location(&self) -> &str {
        &self.location
    }

    pub fn resource_rows(&self) -> Vec<Row> {
        self.res.tree.rows()
    }

    pub fn file_rows(&self) -> Vec<Row> {
        self.files.tree.rows()
    }

    pub fn is_busy(&self) -> bool {
        self.busy > 0
    }

    pub fn focus(&self) -> Pane {
        self.focus
    }

    /// 右に表示しているリソース。
    pub fn current_resource(&self) -> Option<&Resource> {
        self.cur_res.as_ref()
    }

    /// 右に表示しているブランチ (git 以外は空)。
    pub fn current_branch(&self) -> &str {
        &self.cur_branch
    }

    /// 右の表示を切り替えるたびに進む世代 (古い仕事の結果を捨てるための番号)。
    pub fn generation(&self) -> u64 {
        self.gen_
    }

    /// 次に `advance` を呼ぶ時刻 (保存の予約)。無ければ `None`。
    pub fn next_deadline(&self) -> Option<u64> {
        self.save_due
    }

    // ================================================================ 入口
    /// 時計を進める (ミリ秒。単調に増える任意の起点)。保存の予約の時刻が来ていれば保存する。
    pub fn advance(&mut self, now: u64) -> Update {
        self.now = self.now.max(now);
        if self.save_due.is_some_and(|d| d <= self.now) {
            self.save_now();
        }
        self.finish()
    }

    pub fn handle(&mut self, input: Input) -> Update {
        match input {
            Input::Key(k) => self.key(k),
            Input::Click {
                pane,
                row,
                indicator,
            } => self.click(pane, row, indicator),
            Input::DoubleClick { pane, row } => self.double_click(pane, row),
            Input::RightClick { pane, row } => self.right_click(pane, row),
            Input::Focus(p) => self.focus = p,
            Input::ContextItem(item) => self.context_item(item),
            Input::Command(c) => self.command(c),
            Input::JobDone(r) => self.job_done(r),
            Input::Password { ask, password } => self.answer_password(ask, password),
            Input::HostKey { ask, accept } => self.answer_host_key(ask, accept),
            Input::ResourceAdded(r) => self.resource_added(r),
            Input::ResourceEdited(r) => self.resource_edited(r),
            Input::RemoveConfirmed(id) => self.resource_removed(&id),
            Input::MemoCommand(v) => {
                let v = v.trim();
                if !v.is_empty() {
                    self.cfg.memo_command = v.to_owned();
                    self.save_now();
                }
            }
            Input::PageSize(n) => self.page = n.max(1),
            Input::Quit {
                geometry,
                sash,
                position,
            } => self.quit(geometry, sash, position),
        }
        self.finish()
    }

    fn finish(&mut self) -> Update {
        self.out.resources = self.res.tree.take_change();
        self.out.files = self.files.tree.take_change();
        let sel = self.res.tree.selected().map(str::to_owned);
        if sel != self.revealed_res {
            self.out.reveal_resources = sel.as_deref().and_then(|s| self.res.tree.row_index(s));
            self.revealed_res = sel;
        }
        let sel = self.files.tree.selected().map(str::to_owned);
        if sel != self.revealed_files {
            self.out.reveal_files = sel.as_deref().and_then(|s| self.files.tree.row_index(s));
            self.revealed_files = sel;
        }
        std::mem::take(&mut self.out)
    }

    // ================================================================ ステータスと保存
    fn set_status(&mut self, text: impl Into<String>, error: bool) {
        self.progress_status = false;
        self.status = Status {
            text: text.into(),
            error,
        };
        self.out.status = Some(self.status.clone());
    }

    /// これから仕事を出す、と具体的に伝える文言。続く `submit` の「読み込み中...」で上書きしない。
    fn set_progress(&mut self, text: impl Into<String>) {
        self.set_status(text, false);
        self.progress_status = true;
    }

    fn show_error(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        let line = if msg.is_empty() {
            "エラー"
        } else {
            first_line(&msg)
        }
        .to_owned();
        self.set_status(line, true);
        self.out.requests.push(Request::Error {
            title: "rviewer".to_owned(),
            message: msg,
        });
    }

    fn update_busy(&mut self) {
        let busy = self.busy > 0;
        if busy != self.cursor_busy {
            self.cursor_busy = busy;
            self.out.busy = Some(busy);
        }
        if busy && !self.progress_status {
            self.set_status(IDLE_STATUS_BUSY, false);
        }
    }

    fn set_location(&mut self, label: String) {
        self.location.clone_from(&label);
        self.out.location = Some(label);
    }

    fn schedule_save(&mut self) {
        self.save_due = Some(self.now + SAVE_DELAY_MS);
    }

    fn save_now(&mut self) {
        self.save_due = None;
        match self.cfg.save() {
            Ok(()) => self.out.saved = true,
            Err(e) => self.set_status(format!("設定を保存できません: {e}"), true),
        }
    }

    fn quit(&mut self, geometry: String, sash: i64, position: Option<WindowPosition>) {
        if !geometry.is_empty() {
            self.cfg.geometry = crate::config::normalize_geometry(&geometry);
        }
        if sash >= 0 {
            self.cfg.sash = sash;
        }
        if position.is_some() {
            self.cfg.window_position = position;
        }
        self.save_now();
        self.backend.close_all();
        self.out.exit = true;
    }

    // ================================================================ 仕事
    fn submit(&mut self, p: Pending) {
        let id = self.next_job;
        self.next_job += 1;
        self.out.jobs.push(Job::new(id, p.work.clone()));
        self.pending.insert(id, p);
        self.busy += 1;
        self.update_busy();
    }

    fn submit_new(&mut self, kind: JobKind, gen_: Option<u64>, work: Work, res: Option<Resource>) {
        self.submit(Pending {
            kind,
            gen_,
            work,
            res,
        });
    }

    fn job_done(&mut self, r: JobResult) {
        let had = self.pending.contains_key(&r.id);
        self.job_done_inner(r);
        // 結果を捨てた (世代が古い、リソースが消えた) などで、仕事が全部終わったのに
        // 「読み込み中...」や進行中の文言が残ったら、中立の文言に戻す。
        if had
            && self.busy == 0
            && self.asks.is_empty()
            && (self.progress_status || self.status.text == IDLE_STATUS_BUSY)
        {
            self.set_status(IDLE_STATUS, false);
        }
    }

    fn job_done_inner(&mut self, r: JobResult) {
        let Some(p) = self.pending.remove(&r.id) else {
            return;
        };
        self.busy = self.busy.saturating_sub(1);
        self.update_busy();
        if p.gen_.is_some_and(|g| g != self.gen_) {
            return;
        }
        match r.outcome {
            Err(Failure::Interaction(i)) => self.interact(i, p),
            outcome => {
                // 1 つの結果の処理の失敗で、以降の結果の受け取りを止めない。
                let kind = p.kind.clone();
                let run = catch_unwind(AssertUnwindSafe(|| match outcome {
                    Ok(out) => self.on_ok(kind, out),
                    Err(f) => self.on_err(kind, f.to_string()),
                }));
                if let Err(e) = run {
                    self.show_error(format!("内部エラー: {}", panic_message(e)));
                }
            }
        }
    }

    fn on_ok(&mut self, kind: JobKind, out: JobOutput) {
        match (kind, out) {
            (JobKind::ListRoot { target }, JobOutput::Entries(entries)) => {
                self.files.fill("", &entries, self.cfg.show_hidden);
                let text = format!("{}  ({} 件)", self.title(), entries.len());
                self.set_status(text, false);
                let parts: Vec<String> = target
                    .split('/')
                    .filter(|p| !p.is_empty())
                    .map(str::to_owned)
                    .collect();
                if !parts.is_empty() {
                    self.expand_step(parts, 0);
                }
            }
            (JobKind::ListDir { rel, expand }, JobOutput::Entries(entries)) => {
                if self.files.fill(&rel, &entries, self.cfg.show_hidden)
                    && let Some(ex) = expand
                {
                    self.expand_step(ex.parts, ex.next);
                }
            }
            (JobKind::Branches { res, seq, restore }, JobOutput::Branches(branches)) => {
                if !self.res.is_current(&res.id, seq) || !self.res.tree.contains(&res_iid(&res.id))
                {
                    return; // あとから始めた取得がある (古い一覧で上書きしない)
                }
                let keep = match &self.cur_res {
                    Some(c)
                        if c.id == res.id
                            && !self.cur_branch.is_empty()
                            && !branches.contains(&self.cur_branch) =>
                    {
                        Some(self.cur_branch.clone())
                    }
                    _ => None,
                };
                self.res.set_branches(&res.id, &branches, keep.as_deref());
                self.res.tree.set_open(&res_iid(&res.id), true);
                self.set_status(
                    format!("{}: ブランチ {} 件", res.display_name(), branches.len()),
                    false,
                );
                if let Some(k) = keep {
                    self.set_status(
                        format!("ブランチ {k} はリモートにありません (表示は前回の内容です)"),
                        true,
                    );
                }
                if restore {
                    self.select_remembered_branch(&res);
                }
            }
            (
                JobKind::GitRefresh {
                    res,
                    branch,
                    folder,
                },
                JobOutput::Done,
            ) => self.show_view(&res, &branch, Some(folder)),
            (JobKind::OpenFile { name }, JobOutput::Opened(how)) => {
                self.set_status(how.status_text(&name), false);
            }
            #[cfg(test)]
            (JobKind::Probe, _) => panic!("callback failed"),
            (_, other) => debug_assert!(false, "仕事と結果が合いません: {other:?}"),
        }
    }

    fn on_err(&mut self, kind: JobKind, msg: String) {
        match kind {
            JobKind::ListRoot { .. } => {
                let m = format!("{} を読めません\n\n{msg}", self.title());
                self.show_error(m);
            }
            JobKind::ListDir { rel, expand } => {
                self.files.mark_unreadable(&rel);
                if expand.is_some() {
                    self.set_status(format!("/{rel}: {}", first_line(&msg)), true);
                } else {
                    self.show_error(format!("/{rel} を読めません\n\n{msg}"));
                }
            }
            JobKind::Branches { res, seq, .. } => {
                if !self.res.is_current(&res.id, seq) {
                    return;
                }
                // 一覧がまだ無いときだけ未読み込みに戻す (選び直しで取り直す)。
                // 取り直しに失敗しただけなら前の一覧を残し、選び直しで表示を消さない。
                if !self.res.has_branches(&res.id) {
                    self.res.forget_loaded(&res.id);
                }
                self.show_error(format!(
                    "ブランチ一覧を取得できません: {}\n\n{msg}",
                    res.url
                ));
            }
            JobKind::GitRefresh { .. } => self.show_error(msg),
            JobKind::OpenFile { name } => {
                self.show_error(format!("{name} を開けません\n\n{msg}"));
            }
            #[cfg(test)]
            JobKind::Probe => {}
        }
    }

    // ================================================================ 利用者への問い合わせ
    /// パスワードの入力やホスト鍵の確認を尋ねる。答えを受けたら同じ仕事をやり直す。
    fn interact(&mut self, i: Interaction, p: Pending) {
        let Some(res) = p.res.clone() else {
            self.show_error(i.to_string());
            return;
        };
        let ask = self.next_ask;
        self.next_ask += 1;
        let mut fingerprint = String::new();
        match &i {
            Interaction::UnknownHostKey {
                host,
                key_type,
                fingerprint: fp,
            } => {
                fingerprint.clone_from(fp);
                self.out.requests.push(Request::ConfirmHostKey {
                    ask,
                    title: "ホスト鍵の確認".to_owned(),
                    message: format!(
                        "{host} のホスト鍵は未登録です。\n\n{key_type}\n{fp}\n\n\
                         この鍵を信頼して接続しますか?\n(rviewer の known_hosts に記録します)"
                    ),
                    host: host.clone(),
                    key_type: key_type.clone(),
                    fingerprint: fp.clone(),
                });
            }
            Interaction::NeedPassword { retry } => {
                let guide = if *retry {
                    "パスワードが違います。もう一度入力してください:"
                } else {
                    "鍵で認証できませんでした。パスワード:"
                };
                self.out.requests.push(Request::AskPassword {
                    ask,
                    title: "SSH 認証".to_owned(),
                    prompt: format!("{}\n{guide}", res.host),
                    retry: *retry,
                });
            }
        }
        self.asks.insert(
            ask,
            Ask {
                pending: p,
                res_id: res.id,
                fingerprint,
            },
        );
    }

    fn resume(&mut self, a: Ask) {
        // 尋ねている間に表示が切り替わっていたら、やり直さない。
        if a.pending.gen_.is_some_and(|g| g != self.gen_) {
            return;
        }
        self.submit(a.pending);
    }

    fn answer_password(&mut self, ask: AskId, password: Option<String>) {
        let Some(a) = self.asks.remove(&ask) else {
            return;
        };
        match password {
            None => self.set_status("接続を取りやめました", true),
            Some(pw) => {
                self.backend.set_password(&a.res_id, &pw);
                self.resume(a);
            }
        }
    }

    fn answer_host_key(&mut self, ask: AskId, accept: bool) {
        let Some(a) = self.asks.remove(&ask) else {
            return;
        };
        if !accept {
            self.set_status("接続を取りやめました", true);
            return;
        }
        self.backend.accept_host_key(&a.res_id, &a.fingerprint);
        self.resume(a);
    }

    // ================================================================ キー
    fn key(&mut self, key: Key) {
        self.out.key_handled = true;
        if key.ctrl && !key.alt {
            if key.is_char('n') {
                return self.out.requests.push(Request::AddResource);
            }
            if key.is_char('q') {
                return self.out.requests.push(Request::Quit);
            }
        }
        if key.ctrl || key.alt {
            self.out.key_handled = false;
            return;
        }
        if key.code == KeyCode::F5 {
            return self.refresh();
        }
        let nav = match key.code {
            KeyCode::Up => Some(Nav::Up),
            KeyCode::Down => Some(Nav::Down),
            KeyCode::Left => Some(Nav::Left),
            KeyCode::Right => Some(Nav::Right),
            KeyCode::Home => Some(Nav::Home),
            KeyCode::End => Some(Nav::End),
            KeyCode::PageUp => Some(Nav::PageUp),
            KeyCode::PageDown => Some(Nav::PageDown),
            KeyCode::Space => Some(Nav::Toggle),
            KeyCode::Enter if self.focus == Pane::Resources => Some(Nav::Toggle),
            _ => None,
        };
        match (self.focus, key.code, nav) {
            (Pane::Files, KeyCode::Enter, _) => self.open_selected(),
            (_, _, Some(nav)) => self.navigate(nav),
            _ => self.out.key_handled = false,
        }
    }

    fn navigate(&mut self, nav: Nav) {
        let pane = self.focus;
        let tree = match pane {
            Pane::Resources => &self.res.tree,
            Pane::Files => &self.files.tree,
        };
        let Some(step) = tree.navigate(nav, self.page) else {
            return;
        };
        match step {
            Step::Select(id) => self.select_row(pane, &id),
            Step::Open(id) => {
                self.set_open(pane, &id, true);
                self.select_row(pane, &id);
            }
            Step::Close(id) => {
                self.set_open(pane, &id, false);
                self.select_row(pane, &id);
            }
            Step::Toggle(id) => self.toggle_node(pane, &id),
        }
    }

    // ================================================================ マウス
    fn row_id(&self, pane: Pane, row: usize) -> Option<String> {
        match pane {
            Pane::Resources => self.res.tree.id_at(row),
            Pane::Files => self.files.tree.id_at(row),
        }
    }

    fn click(&mut self, pane: Pane, row: usize, indicator: bool) {
        self.focus = pane;
        let Some(id) = self.row_id(pane, row) else {
            return;
        };
        // Tk と同じ順 (選んでから開閉)。ただし xviewer では、選択の処理 (`<<TreeviewSelect>>`) が印の開閉のあとに
        // 走って一覧を開くので、選択で一覧を開く行の印のクリックは、結果として開いた状態になる。
        let opens_on_select = pane == Pane::Resources && self.res_select_opens(&id);
        self.select_row(pane, &id);
        let tree = match pane {
            Pane::Resources => &self.res.tree,
            Pane::Files => &self.files.tree,
        };
        if indicator && tree.has_children(&id) && !opens_on_select {
            self.toggle_node(pane, &id);
        }
    }

    fn double_click(&mut self, pane: Pane, row: Option<usize>) {
        self.focus = pane;
        let id = row.and_then(|r| self.row_id(pane, r));
        match pane {
            // 空き領域のダブルクリックでリソースを追加する。行の上は何もしない
            // (開閉は 1 回目のクリックの選択と食い違うので、印のクリック / ← → Enter で行う)。
            Pane::Resources => {
                if row.is_none() || id.is_none() {
                    self.out.requests.push(Request::AddResource);
                }
            }
            Pane::Files => {
                let Some(id) = id else { return };
                match files::parse_iid(&id) {
                    Some(FileId::File(_) | FileId::Special(_)) => self.open_item(&id),
                    Some(FileId::Dir(_)) => self.toggle_node(Pane::Files, &id),
                    _ => {}
                }
            }
        }
    }

    fn right_click(&mut self, pane: Pane, row: Option<usize>) {
        let Some(row) = row else { return };
        let Some(id) = self.row_id(pane, row) else {
            return;
        };
        match pane {
            Pane::Resources => {
                // git リソースの行だけ。選択は移さない (右の表示を切り替えないため)。
                if let Some(ResId::Resource(rid)) = resources::parse_iid(&id)
                    && self
                        .cfg
                        .get(rid)
                        .is_some_and(|r| r.kind == ResourceType::Git)
                {
                    self.out.context_menu = Some(ContextMenu {
                        pane,
                        row,
                        items: vec![ContextItem::RefreshBranches(rid.to_owned())],
                    });
                }
            }
            Pane::Files => {
                if self.files.tree.node(&id).is_some_and(|n| !n.dummy) {
                    self.focus = pane;
                    self.select_row(pane, &id);
                    self.out.context_menu = Some(ContextMenu {
                        pane,
                        row,
                        items: vec![ContextItem::Open, ContextItem::CopyPath],
                    });
                }
            }
        }
    }

    fn context_item(&mut self, item: ContextItem) {
        match item {
            ContextItem::RefreshBranches(rid) => {
                if let Some(res) = self.cfg.get(&rid).cloned() {
                    self.refresh_branches(&res);
                }
            }
            ContextItem::Open => self.open_selected(),
            ContextItem::CopyPath => {
                if let Some(sel) = self.files.tree.selected() {
                    self.out
                        .requests
                        .push(Request::CopyToClipboard(sel[2..].to_owned()));
                }
            }
        }
    }

    // ================================================================ 選択と開閉
    fn select_row(&mut self, pane: Pane, id: &str) {
        match pane {
            Pane::Resources => {
                if self.res.tree.select(id) {
                    self.on_res_select(id);
                }
            }
            Pane::Files => {
                if self.files.tree.select(id) {
                    self.on_file_select(id);
                }
            }
        }
    }

    fn set_open(&mut self, pane: Pane, id: &str, open: bool) {
        match pane {
            Pane::Resources => {
                self.res.tree.set_open(id, open);
                if open {
                    self.on_res_open(id);
                }
            }
            Pane::Files => {
                self.files.tree.set_open(id, open);
                if open {
                    self.on_file_open_node(id);
                }
            }
        }
    }

    fn toggle_node(&mut self, pane: Pane, id: &str) {
        let tree = match pane {
            Pane::Resources => &self.res.tree,
            Pane::Files => &self.files.tree,
        };
        if !tree.has_children(id) {
            return;
        }
        let open = tree.is_open(id);
        self.set_open(pane, id, !open);
    }

    // ================================================================ リソース一覧
    /// この行を選ぶと、`on_res_select` が git リソースの一覧を開くか (同じリソースの中の選び直しは開閉に触れない)。
    fn res_select_opens(&self, iid: &str) -> bool {
        let Some(ResId::Resource(rid)) = resources::parse_iid(iid) else {
            return false;
        };
        self.cfg
            .get(rid)
            .is_some_and(|r| r.kind == ResourceType::Git)
            && !(self.res.sel_rid.as_deref() == Some(rid) && self.res.is_loaded(rid))
    }

    /// リソース一覧の行を選んだとき (キー、クリック、プログラムからの選択のどれでも)。
    fn on_res_select(&mut self, iid: &str) {
        let Some(id) = resources::parse_iid(iid) else {
            return;
        };
        let rid = id.rid().to_owned();
        let prev = self.res.sel_rid.replace(rid.clone());
        let Some(res) = self.cfg.get(&rid).cloned() else {
            return;
        };
        match id {
            ResId::Resource(_) if res.kind == ResourceType::Git => {
                // 条件は `res_select_opens` と同じ
                if prev.as_deref() == Some(rid.as_str()) && self.res.is_loaded(&rid) {
                    // 同じリソースの中での選び直し (← でブランチからリソースへ戻る、クリックし直す)。
                    // 開閉も右の表示も触らない。ブランチ一覧の取得に失敗していたときは、選び直しで取り直す。
                    return;
                }
                self.clear_view(format!(
                    "{}  —  ブランチを選んでください",
                    res.display_name()
                ));
                self.res.tree.set_open(iid, true);
                if self.res.is_loaded(&rid) {
                    self.select_remembered_branch(&res);
                } else {
                    self.load_branches(&res, true);
                }
            }
            ResId::Resource(_) => self.show_view(&res, "", None),
            ResId::Branch(_, branch) => {
                let branch = branch.to_owned();
                self.show_view(&res, &branch, None);
            }
            ResId::Dummy(_) => {}
        }
    }

    /// リソース一覧の行を開いたとき。git でブランチを読んでいなければ読む (右の表示は触らない)。
    fn on_res_open(&mut self, iid: &str) {
        if let Some(ResId::Resource(rid)) = resources::parse_iid(iid)
            && let Some(res) = self.cfg.get(rid).cloned()
            && res.kind == ResourceType::Git
            && !self.res.is_loaded(rid)
        {
            self.load_branches(&res, false);
        }
    }

    fn load_branches(&mut self, res: &Resource, restore: bool) {
        let seq = self.res.begin_load(&res.id);
        let backend = self.backend.clone();
        let url = res.url.clone();
        let work: Work = Arc::new(move || {
            backend
                .branches(&url)
                .map(JobOutput::Branches)
                .map_err(Failure::from)
        });
        self.submit_new(
            JobKind::Branches {
                res: res.clone(),
                seq,
                restore,
            },
            None,
            work,
            None,
        );
    }

    /// ブランチ一覧だけを取り直す (右クリックのメニュー)。右の表示には触れない。
    fn refresh_branches(&mut self, res: &Resource) {
        if res.kind != ResourceType::Git {
            return;
        }
        self.set_progress(format!(
            "{}: ブランチ一覧を取得しています...",
            res.display_name()
        ));
        self.load_branches(res, false);
    }

    fn select_remembered_branch(&mut self, res: &Resource) {
        let b = self
            .cfg
            .locations
            .get(&res.id)
            .map(|l| l.branch.clone())
            .unwrap_or_default();
        let iid = branch_iid(&res.id, &b);
        if !b.is_empty() && self.res.tree.contains(&iid) {
            self.select_row(Pane::Resources, &iid);
        }
    }

    fn selected_resource(&self) -> Option<Resource> {
        self.res.selected_resource(&self.cfg).cloned()
    }

    fn resource_added(&mut self, res: Resource) {
        let id = res.id.clone();
        self.cfg.add(res);
        self.save_now();
        self.repopulate(Some(&id));
    }

    fn resource_edited(&mut self, new: Resource) {
        let Some(old) = self.cfg.get(&new.id).cloned() else {
            return self.resource_added(new);
        };
        // 接続を捨てるのは接続先が変わったときだけ (フォルダだけの編集では、接続と記憶したパスワードを残す)。
        // 保存した場所は、フォルダが変わったときも捨てる。
        let connection_changed = (new.kind, &new.host, &new.port, &new.url)
            != (old.kind, &old.host, &old.port, &old.url);
        let changed = connection_changed || new.path != old.path;
        let id = new.id.clone();
        self.cfg.replace(new);
        if changed {
            self.cfg.locations.remove(&id);
        }
        if connection_changed {
            self.backend.drop_resource(&id);
        }
        self.save_now();
        self.clear_view(String::new());
        self.repopulate(Some(&id));
    }

    fn resource_removed(&mut self, id: &str) {
        if self.cfg.get(id).is_none() {
            return;
        }
        self.cfg.remove(id);
        self.backend.drop_resource(id);
        self.save_now();
        self.clear_view(String::new());
        self.repopulate(None);
    }

    /// リソースの行を作り直し、`select` の行を選ぶ。
    fn repopulate(&mut self, select: Option<&str>) {
        self.res.populate(&self.cfg);
        if let Some(rid) = select {
            let iid = res_iid(rid);
            self.select_row(Pane::Resources, &iid);
        }
    }

    fn move_resource(&mut self, delta: isize) {
        let Some(res) = self.selected_resource() else {
            return;
        };
        self.cfg.move_resource(&res.id, delta);
        self.save_now();
        let order: Vec<String> = self.cfg.resources.iter().map(|r| res_iid(&r.id)).collect();
        self.res.tree.reorder_roots(&order);
    }

    // ================================================================ ファイル ツリー
    fn clear_view(&mut self, label: String) {
        self.gen_ += 1;
        self.view = None;
        self.cur_res = None;
        self.cur_branch.clear();
        self.files.clear();
        self.set_location(label);
    }

    fn title(&self) -> String {
        match &self.cur_res {
            None => String::new(),
            Some(r) if self.cur_branch.is_empty() => r.display_name(),
            Some(r) => format!("{} [{}]", r.display_name(), self.cur_branch),
        }
    }

    /// リソース (git ならブランチ) の中身を右に表示し、記憶していた位置まで開く。
    fn show_view(&mut self, res: &Resource, branch: &str, restore_path: Option<String>) {
        self.clear_view(String::new());
        let gen_ = self.gen_;
        match self.backend.make_view(res, branch) {
            Ok(v) => self.view = Some(v),
            Err(e) => return self.show_error(e.0),
        }
        self.cur_res = Some(res.clone());
        self.cur_branch = branch.to_owned();
        if res.kind == ResourceType::Git {
            self.cfg.location(&res.id).branch = branch.to_owned();
            self.schedule_save();
        }
        let target = restore_path.unwrap_or_else(|| {
            self.cfg
                .locations
                .get(&res.id)
                .map(|l| l.path.clone())
                .unwrap_or_default()
        });
        let label = format!("{}  /", self.title());
        self.set_location(label);
        let Some(view) = self.view.clone() else {
            return;
        };
        let work: Work = Arc::new(move || view.list_dir("").map(JobOutput::Entries));
        self.submit_new(
            JobKind::ListRoot { target },
            Some(gen_),
            work,
            Some(res.clone()),
        );
    }

    fn load_dir(&mut self, rel: &str, expand: Option<Expand>) {
        let Some(view) = self.view.clone() else {
            return;
        };
        let gen_ = self.gen_;
        let r = rel.to_owned();
        let work: Work = Arc::new(move || view.list_dir(&r).map(JobOutput::Entries));
        let res = self.cur_res.clone();
        self.submit_new(
            JobKind::ListDir {
                rel: rel.to_owned(),
                expand,
            },
            Some(gen_),
            work,
            res,
        );
    }

    /// 記憶していたフォルダまで順に開いて選ぶ。途中で無くなっていたら、そこまで開けた所を選んで止める。
    /// 読み込みが要るフォルダは、結果が戻ってから続きを行う。
    fn expand_step(&mut self, parts: Vec<String>, mut i: usize) {
        loop {
            if i >= parts.len() {
                let iid = dir_iid(&parts.join("/"));
                self.select_row(Pane::Files, &iid);
                return;
            }
            let sub = parts[..=i].join("/");
            let iid = dir_iid(&sub);
            if !self.files.tree.contains(&iid) {
                if i > 0 {
                    // 途中までは開けた。そこを選んでおく
                    let back = dir_iid(&parts[..i].join("/"));
                    self.select_row(Pane::Files, &back);
                }
                return;
            }
            self.files.tree.set_open(&iid, true);
            if self.files.has_dummy(&sub) {
                self.load_dir(&sub, Some(Expand { parts, next: i + 1 }));
                return;
            }
            i += 1;
        }
    }

    fn on_file_open_node(&mut self, iid: &str) {
        if let Some(FileId::Dir(rel)) = files::parse_iid(iid)
            && self.files.has_dummy(rel)
        {
            let rel = rel.to_owned();
            self.load_dir(&rel, None);
        }
    }

    fn on_file_select(&mut self, iid: &str) {
        let Some(res) = self.cur_res.clone() else {
            return;
        };
        let (rel, folder) = match files::parse_iid(iid) {
            Some(FileId::Dir(rel)) => (rel, rel),
            Some(FileId::File(rel) | FileId::Special(rel)) => (rel, parent_dir(rel)),
            _ => return,
        };
        let label = format!("{}  /{rel}", self.title());
        let folder = folder.to_owned();
        self.set_location(label);
        let loc = self.cfg.location(&res.id);
        if loc.path != folder {
            loc.path = folder;
            self.schedule_save();
        }
    }

    /// Enter / 右クリックの「開く」。フォルダは開閉、ファイルは開く。
    fn open_selected(&mut self) {
        let Some(id) = self.files.tree.selected().map(str::to_owned) else {
            return;
        };
        match files::parse_iid(&id) {
            Some(FileId::Dir(_)) => self.toggle_node(Pane::Files, &id),
            _ => self.open_item(&id),
        }
    }

    fn open_item(&mut self, iid: &str) {
        let rel = match files::parse_iid(iid) {
            Some(FileId::Special(_)) => {
                return self.set_status("サブモジュールは開けません", true);
            }
            Some(FileId::File(rel)) => rel.to_owned(),
            _ => return,
        };
        let Some(view) = self.view.clone() else {
            return;
        };
        let options = OpenOptions {
            memo_command: self.cfg.memo_command.clone(),
            markdown_line_numbers: self.cfg.markdown_line_numbers,
            markdown_html: self.cfg.markdown_html.clone(),
            base_dir: None,
        };
        let name = rel.rsplit('/').next().unwrap_or("").to_owned();
        let backend = self.backend.clone();
        let r = rel.clone();
        let work: Work = Arc::new(move || {
            backend
                .open_file(view.as_ref(), &r, &options)
                .map(JobOutput::Opened)
        });
        self.set_progress(format!("{name} を開いています..."));
        let res = self.cur_res.clone();
        self.submit_new(JobKind::OpenFile { name }, None, work, res);
    }

    fn current_folder(&self) -> String {
        match self.files.selected_folder() {
            Some(f) => f,
            None => self
                .cur_res
                .as_ref()
                .and_then(|r| self.cfg.locations.get(&r.id))
                .map(|l| l.path.clone())
                .unwrap_or_default(),
        }
    }

    /// 再読み込み (F5)。git は表示中のブランチを fetch し直す。ブランチ一覧は右クリックで取り直す。
    fn refresh(&mut self) {
        let sel = self.selected_resource();
        let Some(res) = self.cur_res.clone() else {
            // 表示が無いときだけ、選んでいる git リソースのブランチ一覧を取り直す。
            if let Some(s) = sel
                && s.kind == ResourceType::Git
            {
                self.load_branches(&s, false);
            }
            return;
        };
        let branch = self.cur_branch.clone();
        let folder = self.current_folder();
        if res.kind == ResourceType::Git {
            let backend = self.backend.clone();
            let (url, b) = (res.url.clone(), branch.clone());
            let work: Work = Arc::new(move || {
                backend
                    .refresh_git(&url, &b)
                    .map(|()| JobOutput::Done)
                    .map_err(Failure::from)
            });
            // 取得中に別のリソースへ切り替えたら、結果を捨てて表示を戻さない。
            let gen_ = self.gen_;
            self.submit_new(
                JobKind::GitRefresh {
                    res,
                    branch,
                    folder,
                },
                Some(gen_),
                work,
                None,
            );
        } else {
            self.show_view(&res, &branch, Some(folder));
        }
    }

    // ================================================================ メニュー
    fn command(&mut self, c: Command) {
        match c {
            Command::Add => self.out.requests.push(Request::AddResource),
            Command::Edit => {
                if let Some(r) = self.selected_resource() {
                    self.out.requests.push(Request::EditResource(r));
                }
            }
            Command::Remove => {
                if let Some(r) = self.selected_resource() {
                    self.out.requests.push(Request::ConfirmRemove {
                        id: r.id.clone(),
                        title: "確認".to_owned(),
                        message: format!(
                            "「{}」を一覧から削除しますか?\n(ファイルそのものは削除しません)",
                            r.display_name()
                        ),
                    });
                }
            }
            Command::MoveUp => self.move_resource(-1),
            Command::MoveDown => self.move_resource(1),
            Command::Quit => self.out.requests.push(Request::Quit),
            Command::Refresh => self.refresh(),
            Command::ToggleHidden => {
                self.cfg.show_hidden = !self.cfg.show_hidden;
                self.schedule_save();
                if let Some(res) = self.cur_res.clone() {
                    let folder = self.current_folder();
                    let branch = self.cur_branch.clone();
                    self.show_view(&res, &branch, Some(folder));
                }
            }
            Command::ToggleMarkdownLineNumbers => {
                self.cfg.markdown_line_numbers = !self.cfg.markdown_line_numbers;
                self.schedule_save();
            }
            Command::SetMarkdownHtml(v) => {
                self.cfg.markdown_html =
                    normalize_markdown_html(Some(&Value::String(v))).to_owned();
                self.schedule_save();
            }
            Command::SetAppearance(v) => {
                let a = normalize_appearance(Some(&v));
                self.cfg.appearance = a.to_owned();
                self.out.appearance = Some(a.to_owned());
                self.schedule_save();
            }
            Command::AskMemoCommand => self.out.requests.push(Request::AskMemoCommand {
                title: "テキストを開くコマンド".to_owned(),
                message: "テキストファイルを渡すコマンド ({file} がファイルに置き換わります。無ければ末尾に付けます)"
                    .to_owned(),
                initial: self.cfg.memo_command.clone(),
            }),
            Command::About => self.out.requests.push(Request::About {
                title: "rviewer".to_owned(),
                message: format!(
                    "rviewer {}\nローカル / SSH / git リポジトリのファイルビューア",
                    env!("CARGO_PKG_VERSION")
                ),
            }),
        }
    }

    /// 仕事を出さずに試すための、必ず失敗する結果の処理 (テスト用)。
    #[cfg(test)]
    pub(crate) fn submit_probe(&mut self) {
        let work: Work = Arc::new(|| Ok(JobOutput::Done));
        self.submit_new(JobKind::Probe, None, work, None);
    }
}
