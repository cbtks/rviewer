//! モデル層のテスト。xviewer の `tests/test_gui.py` のうち、状態遷移に関わるものを移した。
//!
//! 画面もスレッドも使わない。仕事 (`Job`) は同期の実行器 (`H::pump`) が順に実行して結果を戻す。
//! 設定は `RVIEWER_DIR` 相当の一時ディレクトリ、git は一時ディレクトリの `file://`、ssh は偽の View。
//! 実際の `~/.config` や `~/.ssh` には触れない。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command as Proc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::backends::{Entry, View};
use crate::config::{Config, McpPlace, Resource, ResourceType};
use crate::opener::{Launcher, OpenOptions, OpenedWith};
use crate::osdep::{Env, Os};
use crate::placement::{Display, WindowPosition};
use crate::proc::{BackendError, Failure, Interaction};

use super::app::*;
use super::files::DUMMY;
use super::job::{Backend, Job, SystemBackend};
use super::keys::{Key, KeyCode};
use super::mcp::{McpPanel, McpStatus};
use super::resources::{branch_iid, res_iid};
use super::tree::{Row, RowsChange};
use crate::mcp::{McpEvent, McpMessage, McpSink, McpState};

// ---------------------------------------------------------------- 道具

struct NullLauncher;

impl Launcher for NullLauncher {
    fn command_exists(&self, _: &str) -> bool {
        false
    }
    fn spawn(&self, _: &[String]) -> Result<(), BackendError> {
        Ok(())
    }
    fn open_associated(&self, _: &Path) -> Result<(), BackendError> {
        Ok(())
    }
    fn open_browser(&self, _: &str) -> Result<(), BackendError> {
        Ok(())
    }
}

/// 偽の View。フォルダごとの一覧、読めないフォルダ、先に返す問い合わせを持つ。
#[derive(Default)]
struct FakeView {
    dirs: HashMap<String, Vec<Entry>>,
    bad: HashSet<String>,
    interactions: Mutex<VecDeque<Interaction>>,
}

impl FakeView {
    fn new(dirs: &[(&str, Vec<Entry>)]) -> Self {
        FakeView {
            dirs: dirs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect(),
            ..Default::default()
        }
    }
}

impl View for FakeView {
    fn list_dir(&self, rel: &str) -> Result<Vec<Entry>, Failure> {
        if let Some(i) = self.interactions.lock().unwrap().pop_front() {
            return Err(Failure::Interaction(i));
        }
        if self.bad.contains(rel) {
            return Err(BackendError(format!("{rel} を読めません (権限)")).into());
        }
        Ok(self.dirs.get(rel).cloned().unwrap_or_default())
    }
    fn fetch(&self, rel: &str) -> Result<PathBuf, Failure> {
        if let Some(i) = self.interactions.lock().unwrap().pop_front() {
            return Err(Failure::Interaction(i));
        }
        Ok(PathBuf::from(format!("/fake/{rel}")))
    }
    fn local_dir(&self, _: &str) -> Option<PathBuf> {
        None
    }
    fn key(&self) -> String {
        "fake".to_owned()
    }
}

type BranchesHook = Box<dyn Fn(usize) -> Option<Result<Vec<String>, BackendError>> + Send + Sync>;

/// 実際の `SystemBackend` を土台に、偽の View と失敗を差し込めるようにしたもの。
/// パスワード、ホスト鍵、ファイルを開く操作は実行せず、記録するだけ。
struct TestBackend {
    inner: SystemBackend,
    views: Mutex<HashMap<String, Arc<dyn View>>>,
    calls: AtomicUsize,
    hook: Mutex<Option<BranchesHook>>,
    refreshed: Mutex<Vec<String>>,
    log: Mutex<Vec<String>>,
    /// 最後の `start_mcp` に渡された受け手。
    sink: Mutex<Option<McpSink>>,
}

impl TestBackend {
    fn new(env: &Env) -> Arc<Self> {
        Arc::new(TestBackend {
            inner: SystemBackend::with(Os::Linux, env.clone(), Arc::new(NullLauncher)),
            views: Mutex::new(HashMap::new()),
            calls: AtomicUsize::new(0),
            hook: Mutex::new(None),
            refreshed: Mutex::new(Vec::new()),
            log: Mutex::new(Vec::new()),
            sink: Mutex::new(None),
        })
    }

    fn set_view(&self, rid: &str, v: FakeView) {
        self.views
            .lock()
            .unwrap()
            .insert(rid.to_owned(), Arc::new(v));
    }

    fn set_hook(
        &self,
        f: impl Fn(usize) -> Option<Result<Vec<String>, BackendError>> + Send + Sync + 'static,
    ) {
        self.calls.store(0, Ordering::SeqCst);
        *self.hook.lock().unwrap() = Some(Box::new(f));
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

impl Backend for TestBackend {
    fn make_view(&self, res: &Resource, branch: &str) -> Result<Arc<dyn View>, BackendError> {
        if let Some(v) = self.views.lock().unwrap().get(&res.id) {
            return Ok(v.clone());
        }
        self.inner.make_view(res, branch)
    }
    fn branches(&self, url: &str) -> Result<Vec<String>, BackendError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(h) = self.hook.lock().unwrap().as_ref()
            && let Some(r) = h(n)
        {
            return r;
        }
        self.inner.branches(url)
    }
    fn refresh_git(&self, url: &str, branch: &str) -> Result<(), BackendError> {
        self.refreshed
            .lock()
            .unwrap()
            .push(format!("{url} {branch}"));
        if self.views.lock().unwrap().is_empty() {
            return self.inner.refresh_git(url, branch);
        }
        Ok(())
    }
    fn open_file(
        &self,
        view: &dyn View,
        rel: &str,
        _: &OpenOptions,
    ) -> Result<OpenedWith, Failure> {
        view.fetch(rel)?;
        self.log.lock().unwrap().push(format!("open:{rel}"));
        Ok(OpenedWith::Memo("xmemo".to_owned()))
    }
    fn set_password(&self, res_id: &str, password: &str) {
        self.log
            .lock()
            .unwrap()
            .push(format!("password:{res_id}:{password}"));
    }
    fn accept_host_key(&self, res_id: &str, fingerprint: &str) {
        self.log
            .lock()
            .unwrap()
            .push(format!("hostkey:{res_id}:{fingerprint}"));
    }
    fn drop_resource(&self, res_id: &str) {
        self.log.lock().unwrap().push(format!("drop:{res_id}"));
    }
    fn start_mcp(&self, res: &Resource, seq: u64, setup: bool, _: &OpenOptions, sink: McpSink) {
        *self.sink.lock().unwrap() = Some(sink);
        self.log.lock().unwrap().push(format!(
            "start_mcp:{}:{seq}{}",
            res.id,
            if setup { ":setup" } else { "" }
        ));
    }
    fn stop_mcp(&self, res_id: &str) {
        self.log.lock().unwrap().push(format!("stop_mcp:{res_id}"));
    }
    fn set_mcp_options(&self, options: &OpenOptions) {
        self.log
            .lock()
            .unwrap()
            .push(format!("mcp_options:{}", options.memo_command));
    }
    fn close_all(&self) {
        self.log.lock().unwrap().push("close_all".to_owned());
    }
}

/// モデルと、同期の実行器と、画面の代わりに行を覚える鏡。
struct H {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    env: Env,
    backend: Arc<TestBackend>,
    app: App,
    jobs: VecDeque<Job>,
    requests: Vec<Request>,
    statuses: Vec<Status>,
    busy: Vec<bool>,
    res_mirror: Vec<Row>,
    file_mirror: Vec<Row>,
}

fn key(code: KeyCode) -> Input {
    Input::Key(Key::plain(code))
}

impl H {
    fn new(resources: Vec<Resource>) -> H {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let env = Env::new(&root).with("RVIEWER_DIR", root.join("rv").to_str().unwrap());
        let mut cfg = Config::at(Os::Linux, &env);
        for r in resources {
            cfg.add(r);
        }
        let backend = TestBackend::new(&env);
        let app = App::new(cfg, backend.clone());
        let res_mirror = app.resource_rows();
        H {
            _tmp: tmp,
            root,
            env,
            backend,
            app,
            jobs: VecDeque::new(),
            requests: Vec::new(),
            statuses: Vec::new(),
            busy: Vec::new(),
            res_mirror,
            file_mirror: Vec::new(),
        }
    }

    /// 設定を差し替えて、モデルを作り直す (行の鏡も取り直す)。
    fn reset(&mut self, cfg: Config) {
        self.app = App::new(cfg, self.backend.clone());
        self.res_mirror = self.app.resource_rows();
        self.file_mirror = self.app.file_rows();
        self.jobs.clear();
    }

    /// 出力を鏡に映し、行の差分が正しいことを確かめる。
    fn absorb(&mut self, u: Update) -> Update {
        apply(&mut self.res_mirror, u.resources.as_ref());
        apply(&mut self.file_mirror, u.files.as_ref());
        assert_eq!(
            self.res_mirror,
            self.app.resource_rows(),
            "リソース一覧の差分"
        );
        assert_eq!(
            self.file_mirror,
            self.app.file_rows(),
            "ファイル ツリーの差分"
        );
        self.jobs.extend(u.jobs.iter().cloned());
        self.requests.extend(u.requests.iter().cloned());
        if let Some(s) = &u.status {
            self.statuses.push(s.clone());
        }
        if let Some(b) = u.busy {
            self.busy.push(b);
        }
        u
    }

    fn input(&mut self, i: Input) -> Update {
        let u = self.app.handle(i);
        self.absorb(u)
    }

    fn advance(&mut self, now: u64) -> Update {
        let u = self.app.advance(now);
        self.absorb(u)
    }

    /// 仕事を順に実行して結果を戻す。新しい仕事が出れば、それも実行する。
    fn pump(&mut self) {
        while let Some(job) = self.jobs.pop_front() {
            self.run(job);
        }
    }

    fn run(&mut self, job: Job) -> Update {
        let r = job.run();
        self.input(Input::JobDone(r))
    }

    fn take_jobs(&mut self) -> Vec<Job> {
        self.jobs.drain(..).collect()
    }

    fn row_of(&self, pane: Pane, id: &str) -> usize {
        let rows = match pane {
            Pane::Resources => self.app.resource_rows(),
            Pane::Files => self.app.file_rows(),
        };
        rows.iter()
            .position(|r| r.id == id)
            .unwrap_or_else(|| panic!("行が無い: {id}"))
    }

    fn click(&mut self, pane: Pane, id: &str) -> Update {
        let row = self.row_of(pane, id);
        self.input(Input::Click {
            pane,
            row,
            indicator: false,
        })
    }

    fn click_indicator(&mut self, pane: Pane, id: &str) -> Update {
        let row = self.row_of(pane, id);
        self.input(Input::Click {
            pane,
            row,
            indicator: true,
        })
    }

    fn rclick(&mut self, pane: Pane, id: Option<&str>) -> Update {
        let row = id.map(|i| self.row_of(pane, i));
        self.input(Input::RightClick { pane, row })
    }

    fn key(&mut self, code: KeyCode) -> Update {
        self.input(key(code))
    }

    fn res_row(&self, id: &str) -> Option<Row> {
        self.app.resource_rows().into_iter().find(|r| r.id == id)
    }

    fn file_row(&self, id: &str) -> Option<Row> {
        self.app.file_rows().into_iter().find(|r| r.id == id)
    }

    fn res_sel(&self) -> Option<String> {
        self.app
            .resource_rows()
            .into_iter()
            .find(|r| r.selected)
            .map(|r| r.id)
    }

    fn file_sel(&self) -> Option<String> {
        self.app
            .file_rows()
            .into_iter()
            .find(|r| r.selected)
            .map(|r| r.id)
    }

    fn errors(&self) -> usize {
        self.requests
            .iter()
            .filter(|r| matches!(r, Request::Error { .. }))
            .count()
    }

    fn reload_config(&self) -> Config {
        Config::at(Os::Linux, &self.env).load()
    }
}

fn apply(mirror: &mut Vec<Row>, change: Option<&RowsChange>) {
    match change {
        None => {}
        Some(RowsChange::Replace(rows)) => *mirror = rows.clone(),
        Some(RowsChange::Patch(p)) => {
            for (i, r) in p {
                mirror[*i] = r.clone();
            }
        }
    }
}

fn local(path: &str) -> Resource {
    let mut r = Resource::new(ResourceType::Local);
    r.name = "t".into();
    r.path = path.into();
    r
}

fn git_res(url: &str) -> Resource {
    let mut r = Resource::new(ResourceType::Git);
    r.url = url.into();
    r
}

fn ssh_res() -> Resource {
    let mut r = Resource::new(ResourceType::Ssh);
    r.name = "srv".into();
    r.host = "me@host".into();
    r
}

fn have_git() -> bool {
    Proc::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// 利用者の git の設定に依存しない・変えないように、-c と環境変数で与える。
fn git(cwd: &Path, args: &[&str]) {
    let out = Proc::new("git")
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

/// 一時ディレクトリに main に 1 コミットある git リポジトリを作る。`sub` なら sub/a.txt も含める。
fn make_repo(root: &Path, sub: bool) -> Option<PathBuf> {
    if !have_git() {
        return None;
    }
    let w = root.join("repo");
    std::fs::create_dir_all(&w).unwrap();
    git(&w, &["init", "-q", "-b", "main"]);
    std::fs::write(w.join("m.py"), "print(1)\n").unwrap();
    if sub {
        std::fs::create_dir_all(w.join("sub")).unwrap();
        std::fs::write(w.join("sub/a.txt"), "a\n").unwrap();
    }
    git(&w, &["add", "."]);
    git(&w, &["commit", "-q", "-m", "i"]);
    Some(w)
}

fn file_url(p: &Path) -> String {
    format!("file://{}", p.display())
}

/// git リソースを足した状態を作り、記憶したブランチ `branch` を表示するところまで進める。
fn git_on_branch(
    branch: &str,
    path: &str,
    sub: bool,
    with_dev: bool,
) -> Option<(H, PathBuf, Resource)> {
    let mut h = H::new(vec![]);
    let w = make_repo(&h.root, sub)?;
    if with_dev {
        git(&w, &["branch", "dev"]);
    }
    let res = git_res(&file_url(&w));
    let mut cfg = Config::at(Os::Linux, &h.env);
    cfg.add(res.clone());
    cfg.location(&res.id).branch = branch.into();
    if !path.is_empty() {
        cfg.location(&res.id).path = path.into();
    }
    h.reset(cfg);
    h.click(Pane::Resources, &res_iid(&res.id));
    h.pump();
    let b = branch_iid(&res.id, branch);
    assert_eq!(h.res_sel().as_deref(), Some(b.as_str()));
    assert!(!h.app.file_rows().is_empty());
    Some((h, w, res))
}

// ---------------------------------------------------------------- ローカルの閲覧と場所の戻し

#[test]
fn browse_local_and_restore() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("data");
    std::fs::create_dir_all(dir.join("a/b")).unwrap();
    std::fs::write(dir.join("a/b/x.txt"), "x").unwrap();
    std::fs::write(dir.join(".hid"), "").unwrap();
    let mut h = H::new(vec![]);
    let res = local(dir.to_str().unwrap());
    let mut cfg = Config::at(Os::Linux, &h.env);
    cfg.add(res.clone());
    cfg.location(&res.id).path = "a/b".into();
    h.reset(cfg);

    h.click(Pane::Resources, &res_iid(&res.id));
    h.pump();
    // 記憶していた a/b まで開いて選択される
    assert_eq!(h.file_sel().as_deref(), Some("d:a/b"));
    assert!(h.file_row("f:a/b/x.txt").is_some());
    assert!(h.file_row("f:.hid").is_none());
    assert!(h.file_row("d:a").unwrap().open);
    assert_eq!(h.app.location(), "t  /a/b");
    assert!(!h.app.is_busy());

    h.click(Pane::Files, "d:a");
    assert_eq!(h.app.config().locations[&res.id].path, "a");
    h.advance(10_000);
    h.input(Input::Quit {
        geometry: "800x600".into(),
        sash: 250,
        position: None,
    });
    let saved = h.reload_config();
    assert_eq!(saved.locations[&res.id].path, "a");
    assert_eq!((saved.geometry.as_str(), saved.sash), ("800x600", 250));
    assert!(h.backend.log().contains(&"close_all".to_owned()));
}

#[test]
fn git_branches_then_tree() {
    let mut h = H::new(vec![]);
    let Some(w) = make_repo(&h.root, false) else {
        return;
    };
    std::fs::create_dir_all(w.join("src")).unwrap();
    std::fs::write(w.join("src/m.py"), "print(1)\n").unwrap();
    git(&w, &["add", "."]);
    git(&w, &["commit", "-q", "-m", "s"]);
    let res = git_res(&file_url(&w));
    let mut cfg = Config::at(Os::Linux, &h.env);
    cfg.add(res.clone());
    cfg.location(&res.id).path = "src".into();
    h.reset(cfg);
    let (r, b) = (res_iid(&res.id), branch_iid(&res.id, "main"));

    h.click(Pane::Resources, &r);
    h.pump();
    assert!(h.res_row(&b).is_some());
    assert!(h.app.file_rows().is_empty()); // ブランチを選ぶまでは空
    assert_eq!(
        h.app.location(),
        format!("{}  —  ブランチを選んでください", res.display_name())
    );
    h.click(Pane::Resources, &b);
    h.pump();
    assert_eq!(h.file_sel().as_deref(), Some("d:src"));
    assert!(h.file_row("f:src/m.py").is_some());
    assert_eq!(h.app.config().locations[&res.id].branch, "main");

    // 次回はリポジトリを選ぶだけで、記憶したブランチと位置まで開く
    h.input(Input::Quit {
        geometry: String::new(),
        sash: -1,
        position: None,
    });
    let cfg2 = h.reload_config();
    let backend = TestBackend::new(&h.env);
    let mut app2 = App::new(cfg2, backend);
    let mut jobs: VecDeque<Job> = VecDeque::new();
    let mut u = app2.handle(Input::Click {
        pane: Pane::Resources,
        row: 0,
        indicator: false,
    });
    jobs.extend(u.jobs.drain(..));
    while let Some(j) = jobs.pop_front() {
        let mut u = app2.handle(Input::JobDone(j.run()));
        jobs.extend(u.jobs.drain(..));
    }
    let sel = app2
        .file_rows()
        .into_iter()
        .find(|r| r.selected)
        .map(|r| r.id);
    assert_eq!(sel.as_deref(), Some("d:src"));
}

// ---------------------------------------------------------------- #14: ブランチ一覧の開閉

#[test]
fn branch_list_close_with_left() {
    let Some((mut h, _w, res)) = git_on_branch("main", "", false, false) else {
        return;
    };
    let (r, b) = (res_iid(&res.id), branch_iid(&res.id, "main"));
    h.input(Input::Focus(Pane::Resources));
    // ブランチの行で ← を押すと、リソースの行が選ばれ、一覧も右の表示もそのまま
    h.key(KeyCode::Left);
    assert_eq!(h.res_sel().as_deref(), Some(r.as_str()));
    assert!(h.res_row(&r).unwrap().open);
    assert!(h.res_row(&b).is_some());
    assert!(!h.app.file_rows().is_empty());
    assert_eq!(h.app.current_branch(), "main");
    // もう一度押すと閉じ、閉じたままになる
    h.key(KeyCode::Left);
    assert!(!h.res_row(&r).unwrap().open);
    assert!(h.res_row(&b).is_none());
    assert_eq!(h.res_sel().as_deref(), Some(r.as_str()));
    assert!(!h.app.file_rows().is_empty());
    assert!(h.take_jobs().is_empty());
    // → で開く。開き直しても取り直さない
    h.key(KeyCode::Right);
    assert!(h.res_row(&r).unwrap().open);
    assert!(h.take_jobs().is_empty());
}

#[test]
fn branch_list_toggle_by_indicator_and_enter() {
    let Some((mut h, _w, res)) = git_on_branch("main", "", false, false) else {
        return;
    };
    let r = res_iid(&res.id);
    // 開閉の印のクリック (選んでから開閉)
    h.click_indicator(Pane::Resources, &r);
    assert!(!h.res_row(&r).unwrap().open);
    h.click_indicator(Pane::Resources, &r);
    assert!(h.res_row(&r).unwrap().open);
    assert!(h.take_jobs().is_empty());
    assert_eq!(h.app.current_branch(), "main");
    // Enter は開いている一覧を閉じ、閉じたままにする。Space も同じ
    h.key(KeyCode::Enter);
    assert!(!h.res_row(&r).unwrap().open);
    h.key(KeyCode::Space);
    assert!(h.res_row(&r).unwrap().open);
    h.key(KeyCode::Enter);
    assert!(!h.res_row(&r).unwrap().open);
    assert_eq!(h.res_sel().as_deref(), Some(r.as_str()));
}

#[test]
fn indicator_click_on_unselected_git_row_opens_it() {
    // 選ばれていない git リソースの開閉の印のクリックは、開いた状態になる
    // (xviewer では、選択の処理が印の開閉のあとに走り、一覧を開く)。
    let mut h = H::new(vec![]);
    let Some(w) = make_repo(&h.root, false) else {
        return;
    };
    let res = git_res(&file_url(&w));
    let loc = local("/nonexistent/x");
    let mut cfg = Config::at(Os::Linux, &h.env);
    cfg.add(res.clone());
    cfg.add(loc.clone());
    h.reset(cfg);
    let (r, b) = (res_iid(&res.id), branch_iid(&res.id, "main"));
    // 一覧を読み込んでから閉じ、別のリソースを選ぶ
    h.click(Pane::Resources, &r);
    h.pump();
    h.key(KeyCode::Left);
    assert!(!h.res_row(&r).unwrap().open);
    h.click(Pane::Resources, &res_iid(&loc.id));
    h.pump();
    // 印のクリックで、開く (開いた直後に閉じない)
    h.click_indicator(Pane::Resources, &r);
    h.pump();
    assert!(h.res_row(&r).unwrap().open);
    assert!(h.res_row(&b).is_some());
    assert_eq!(h.res_sel().as_deref(), Some(r.as_str()));
    // 選ばれている行の印のクリックは、閉じる (反転)
    h.click_indicator(Pane::Resources, &r);
    assert!(!h.res_row(&r).unwrap().open);
}

#[test]
fn branch_list_close_before_branch_chosen() {
    let mut h = H::new(vec![]);
    let Some(w) = make_repo(&h.root, false) else {
        return;
    };
    let res = git_res(&file_url(&w));
    let mut cfg = Config::at(Os::Linux, &h.env);
    cfg.add(res.clone());
    h.reset(cfg);
    let (r, b) = (res_iid(&res.id), branch_iid(&res.id, "main"));
    h.click(Pane::Resources, &r);
    h.pump();
    assert!(h.res_row(&b).is_some());
    assert!(h.res_row(&r).unwrap().open);
    h.key(KeyCode::Left);
    assert!(!h.res_row(&r).unwrap().open);
    assert_eq!(h.res_sel().as_deref(), Some(r.as_str()));
}

#[test]
fn git_reopens_when_switching_from_other_resource() {
    let mut h = H::new(vec![]);
    let Some(w) = make_repo(&h.root, false) else {
        return;
    };
    let l = local(h.root.to_str().unwrap());
    let res = git_res(&file_url(&w));
    let mut cfg = Config::at(Os::Linux, &h.env);
    cfg.add(l.clone());
    cfg.add(res.clone());
    cfg.location(&res.id).branch = "main".into();
    h.reset(cfg);
    let (r, b) = (res_iid(&res.id), branch_iid(&res.id, "main"));
    h.click(Pane::Resources, &r);
    h.pump();
    assert_eq!(h.res_sel().as_deref(), Some(b.as_str()));
    h.key(KeyCode::Left);
    h.key(KeyCode::Left);
    assert!(!h.res_row(&r).unwrap().open);

    h.click(Pane::Resources, &res_iid(&l.id));
    h.pump();
    h.click(Pane::Resources, &r);
    h.pump();
    assert!(h.res_row(&r).unwrap().open);
    assert_eq!(h.res_sel().as_deref(), Some(b.as_str()));
    assert!(!h.app.file_rows().is_empty());
}

#[test]
fn branch_list_retried_after_failure() {
    let mut h = H::new(vec![]);
    let Some(w) = make_repo(&h.root, false) else {
        return;
    };
    let res = git_res(&file_url(&w));
    let mut cfg = Config::at(Os::Linux, &h.env);
    cfg.add(res.clone());
    h.reset(cfg);
    h.backend
        .set_hook(|n| (n == 0).then(|| Err(BackendError("取得できません".into()))));
    let (r, b) = (res_iid(&res.id), branch_iid(&res.id, "main"));

    h.click(Pane::Resources, &r);
    h.pump();
    assert_eq!(h.errors(), 1);
    assert!(h.res_row(&b).is_none());
    // 同じ行を選び直すと取り直す
    h.click(Pane::Resources, &r);
    h.pump();
    assert!(h.res_row(&b).is_some());
    assert_eq!(h.backend.calls.load(Ordering::SeqCst), 2);
}

// ---------------------------------------------------------------- #16: ブランチ一覧の取り直し

fn refresh_branches(h: &mut H, res: &Resource) {
    h.input(Input::ContextItem(ContextItem::RefreshBranches(
        res.id.clone(),
    )));
}

#[test]
fn refresh_branches_adds_and_keeps_view() {
    let Some((mut h, w, res)) = git_on_branch("main", "sub", true, false) else {
        return;
    };
    assert_eq!(h.file_sel().as_deref(), Some("d:sub"));
    let gen_ = h.app.generation();
    git(&w, &["branch", "dev"]);
    refresh_branches(&mut h, &res);
    h.pump();
    assert!(h.res_row(&branch_iid(&res.id, "dev")).is_some());
    assert_eq!(h.res_sel(), Some(branch_iid(&res.id, "main")));
    assert_eq!(h.file_sel().as_deref(), Some("d:sub"));
    assert_eq!(h.app.generation(), gen_);
}

#[test]
fn refresh_branches_removes_deleted() {
    let Some((mut h, w, res)) = git_on_branch("main", "", false, true) else {
        return;
    };
    let dev = branch_iid(&res.id, "dev");
    assert!(h.res_row(&dev).is_some());
    git(&w, &["branch", "-D", "dev"]);
    refresh_branches(&mut h, &res);
    h.pump();
    assert!(h.res_row(&dev).is_none());
    assert_eq!(h.res_sel(), Some(branch_iid(&res.id, "main")));
    assert_eq!(h.app.current_branch(), "main");
    assert!(!h.app.file_rows().is_empty());
}

#[test]
fn refresh_branches_keeps_shown_deleted_branch() {
    let Some((mut h, w, res)) = git_on_branch("dev", "", false, true) else {
        return;
    };
    let dev = branch_iid(&res.id, "dev");
    git(&w, &["branch", "-D", "dev"]);
    refresh_branches(&mut h, &res);
    h.pump();
    assert_eq!(h.res_row(&dev).unwrap().text, "dev (リモートにありません)");
    let last = h.app.resource_rows().last().unwrap().id.clone();
    assert_eq!(last, dev);
    assert_eq!(h.res_sel().as_deref(), Some(dev.as_str()));
    assert_eq!(h.app.current_branch(), "dev");
    assert!(!h.app.file_rows().is_empty());
    assert_eq!(h.errors(), 0); // ダイアログは出さず、ステータスで知らせる
    let st = h.app.status();
    assert!(st.error && st.text.contains("ブランチ dev はリモートにありません"));
    assert_eq!(h.app.config().locations[&res.id].branch, "dev");

    // 作り直すと元に戻る
    git(&w, &["branch", "dev"]);
    refresh_branches(&mut h, &res);
    h.pump();
    assert_eq!(h.res_row(&dev).unwrap().text, "dev");
    assert_eq!(h.errors(), 0);
}

#[test]
fn refresh_branches_after_switch() {
    let mut h = H::new(vec![]);
    let Some(w) = make_repo(&h.root, false) else {
        return;
    };
    let dir = h.root.join("loc");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("here.txt"), "x").unwrap();
    let l = local(dir.to_str().unwrap());
    let res = git_res(&file_url(&w));
    let mut cfg = Config::at(Os::Linux, &h.env);
    cfg.add(l.clone());
    cfg.add(res.clone());
    cfg.location(&res.id).branch = "main".into();
    h.reset(cfg);
    h.click(Pane::Resources, &res_iid(&res.id));
    h.pump();

    git(&w, &["branch", "dev"]);
    refresh_branches(&mut h, &res);
    h.click(Pane::Resources, &res_iid(&l.id)); // 取り直している間にローカルへ移る
    h.pump();
    assert!(h.res_row(&branch_iid(&res.id, "dev")).is_some());
    assert_eq!(h.app.current_resource().map(|r| r.id.clone()), Some(l.id));
    assert!(h.file_row("f:here.txt").is_some());
}

#[test]
fn refresh_branches_failure_keeps_view() {
    let Some((mut h, _w, res)) = git_on_branch("main", "", false, false) else {
        return;
    };
    let (r, b) = (res_iid(&res.id), branch_iid(&res.id, "main"));
    h.backend
        .set_hook(|_| Some(Err(BackendError("取得できません".into()))));
    refresh_branches(&mut h, &res);
    h.pump();
    assert_eq!(h.errors(), 1);
    assert!(h.res_row(&b).is_some());
    // 同じ行を選び直しても表示を消さず、取り直しもしない
    let gen_ = h.app.generation();
    h.click(Pane::Resources, &r);
    assert!(h.take_jobs().is_empty());
    assert_eq!(h.app.generation(), gen_);
    assert_eq!(h.app.current_branch(), "main");
    assert!(!h.app.file_rows().is_empty());
}

#[test]
fn refresh_branches_ignores_stale_result() {
    let Some((mut h, _w, res)) = git_on_branch("main", "", false, false) else {
        return;
    };
    // 取得の順に、1 回目は新しい一覧 (dev あり)、2 回目は古い一覧 (main だけ) を返す
    h.backend.set_hook(|n| {
        Some(Ok(if n == 0 {
            vec!["main".to_owned(), "dev".to_owned()]
        } else {
            vec!["main".to_owned()]
        }))
    });
    refresh_branches(&mut h, &res);
    refresh_branches(&mut h, &res);
    let jobs = h.take_jobs();
    assert_eq!(jobs.len(), 2);
    // 後から始めた方 (jobs[1]) が先に終わる。先に始めた方 (jobs[0]) は後から終わる
    let (first, second) = (jobs[0].clone(), jobs[1].clone());
    h.run(second); // 呼び出し 0 回目 = dev ありの一覧
    assert!(h.res_row(&branch_iid(&res.id, "dev")).is_some());
    h.run(first); // 呼び出し 1 回目 = 古い一覧。捨てられる
    assert!(h.res_row(&branch_iid(&res.id, "dev")).is_some());
    assert!(!h.app.is_busy());
}

#[test]
fn context_menu_only_on_git_row() {
    let Some((mut h, _w, res)) = git_on_branch("main", "", false, false) else {
        return;
    };
    let l = local(h.root.to_str().unwrap());
    // ローカルのリソースを後から足して、並びの先頭にした一覧を作る
    let mut cfg = h.app.config().clone();
    cfg.add(l.clone());
    h.reset(cfg);
    let (r, lr) = (res_iid(&res.id), res_iid(&l.id));
    h.click(Pane::Resources, &r);
    h.pump();
    let b = branch_iid(&res.id, "main");
    assert_eq!(h.res_sel().as_deref(), Some(b.as_str()));

    assert!(h.rclick(Pane::Resources, Some(&lr)).context_menu.is_none());
    assert!(h.rclick(Pane::Resources, Some(&b)).context_menu.is_none());
    assert!(h.rclick(Pane::Resources, None).context_menu.is_none());
    let m = h.rclick(Pane::Resources, Some(&r)).context_menu.unwrap();
    assert_eq!(m.pane, Pane::Resources);
    assert_eq!(m.items, vec![ContextItem::RefreshBranches(res.id.clone())]);
    assert_eq!(m.items[0].label(), "ブランチ一覧を更新");
    // 選択は動かない
    assert_eq!(h.res_sel().as_deref(), Some(b.as_str()));
    h.input(Input::ContextItem(m.items[0].clone()));
    assert_eq!(h.take_jobs().len(), 1);
}

#[test]
fn f5_without_view_refreshes_branches() {
    let mut h = H::new(vec![]);
    let Some(w) = make_repo(&h.root, false) else {
        return;
    };
    let res = git_res(&file_url(&w));
    let mut cfg = Config::at(Os::Linux, &h.env);
    cfg.add(res.clone());
    h.reset(cfg);
    h.click(Pane::Resources, &res_iid(&res.id));
    h.pump();
    assert!(h.res_row(&branch_iid(&res.id, "main")).is_some());
    assert!(h.app.current_resource().is_none());

    git(&w, &["branch", "dev"]);
    let u = h.key(KeyCode::F5);
    assert!(u.key_handled);
    h.pump();
    assert!(h.res_row(&branch_iid(&res.id, "dev")).is_some());
}

#[test]
fn f5_git_refetches_and_reopens_same_place() {
    let Some((mut h, w, res)) = git_on_branch("main", "sub", true, false) else {
        return;
    };
    assert_eq!(h.file_sel().as_deref(), Some("d:sub"));
    // リモートに新しいファイルが入る
    std::fs::write(w.join("sub/new.txt"), "n").unwrap();
    git(&w, &["add", "."]);
    git(&w, &["commit", "-q", "-m", "n"]);
    assert!(h.file_row("f:sub/new.txt").is_none());
    h.key(KeyCode::F5);
    h.pump();
    assert!(h.file_row("f:sub/new.txt").is_some());
    assert_eq!(h.file_sel().as_deref(), Some("d:sub")); // 同じフォルダを選び直す
    assert_eq!(h.res_sel(), Some(branch_iid(&res.id, "main")));
}

#[test]
fn git_refresh_result_dropped_after_switch() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("here.txt"), "x").unwrap();
    let mut g = git_res("file:///nonexistent");
    g.name = "g".into();
    let l = local(dir.path().to_str().unwrap());
    let mut h = H::new(vec![g.clone(), l.clone()]);
    // git のブランチは偽の View で表示する
    h.backend.set_view(
        &g.id,
        FakeView::new(&[("", vec![Entry::new("m.py", false)])]),
    );
    h.backend.set_hook(|_| Some(Ok(vec!["main".to_owned()])));
    let mut cfg = h.app.config().clone();
    cfg.location(&g.id).branch = "main".into();
    h.reset(cfg);
    h.click(Pane::Resources, &res_iid(&g.id));
    h.pump();
    assert_eq!(h.app.current_branch(), "main");

    // F5 で git を取り直している間に別のリソースへ移る
    h.key(KeyCode::F5);
    h.click(Pane::Resources, &res_iid(&l.id));
    h.pump();
    assert_eq!(h.backend.refreshed.lock().unwrap().len(), 1); // 取り直しの仕事は走った
    assert_eq!(
        h.app.current_resource().map(|r| r.id.clone()),
        Some(l.id.clone())
    );
    assert!(h.file_row("f:here.txt").is_some());
    assert!(!h.app.is_busy());
    assert_eq!(h.errors(), 0);
}

// ---------------------------------------------------------------- 仕事と通し番号

#[test]
fn failing_callback_does_not_stop_the_rest() {
    let mut h = H::new(vec![]);
    h.app.submit_probe();
    h.advance(0);
    h.pump();
    assert_eq!(h.errors(), 1);
    let Some(Request::Error { message, .. }) = h.requests.first() else {
        panic!()
    };
    assert!(
        message.starts_with("内部エラー: callback failed"),
        "{message}"
    );
    assert!(!h.app.is_busy());
    // そのあとの結果も受け取れる
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("z.txt"), "z").unwrap();
    let l = local(dir.path().to_str().unwrap());
    let mut cfg = h.app.config().clone();
    cfg.add(l.clone());
    h.reset(cfg);
    h.click(Pane::Resources, &res_iid(&l.id));
    h.pump();
    assert!(h.file_row("f:z.txt").is_some());
    assert!(!h.app.is_busy());
}

#[test]
fn busy_flag_and_status_follow_jobs() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("z.txt"), "z").unwrap();
    let l = local(dir.path().to_str().unwrap());
    let mut h = H::new(vec![l.clone()]);
    h.click(Pane::Resources, &res_iid(&l.id));
    assert_eq!(h.busy, [true]);
    assert_eq!(
        h.app.status(),
        &Status {
            text: "読み込み中...".into(),
            error: false
        }
    );
    h.pump();
    assert_eq!(h.busy, [true, false]);
    assert_eq!(h.app.status().text, "t  (1 件)");
    assert!(!h.app.status().error);
}

#[test]
fn status_is_neutral_after_a_discarded_result() {
    let dir = tempfile::tempdir().unwrap();
    let l = local(dir.path().to_str().unwrap());
    let mut h = H::new(vec![l.clone()]);
    h.click(Pane::Resources, &res_iid(&l.id));
    assert_eq!(h.app.status().text, "読み込み中...");
    // 読み込み中にリソースを消す。結果は捨てられ、busy は 0 に戻る
    h.input(Input::RemoveConfirmed(l.id.clone()));
    h.pump();
    assert!(!h.app.is_busy());
    assert_eq!(
        h.app.status(),
        &Status {
            text: "準備完了".into(),
            error: false
        }
    );
}

#[test]
fn specific_progress_text_is_not_overwritten() {
    let (mut h, _l) = tree_h();
    h.click(Pane::Files, "f:a.txt");
    h.key(KeyCode::Enter);
    assert!(h.app.is_busy());
    assert_eq!(h.app.status().text, "a.txt を開いています...");
    h.pump();
    assert_eq!(h.app.status().text, "a.txt を xmemo で開きました");
}

#[test]
fn stale_listing_is_dropped_after_switch() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    std::fs::write(a.path().join("a.txt"), "").unwrap();
    std::fs::write(b.path().join("b.txt"), "").unwrap();
    let (ra, rb) = (
        local(a.path().to_str().unwrap()),
        local(b.path().to_str().unwrap()),
    );
    let mut h = H::new(vec![ra.clone(), rb.clone()]);
    h.click(Pane::Resources, &res_iid(&ra.id));
    let first = h.take_jobs().remove(0);
    h.click(Pane::Resources, &res_iid(&rb.id));
    h.pump(); // b が表示される
    h.run(first); // 遅れて a の結果が戻る。捨てる
    assert!(h.file_row("f:b.txt").is_some() && h.file_row("f:a.txt").is_none());
    assert!(!h.app.is_busy());
}

#[test]
fn selecting_another_row_patches_instead_of_replacing() {
    let (a, b) = (local("/nonexistent/a"), local("/nonexistent/b"));
    let mut h = H::new(vec![a.clone(), b.clone()]);
    let u = h.click(Pane::Resources, &res_iid(&a.id));
    assert!(matches!(u.resources, Some(RowsChange::Patch(ref p)) if p.len() == 1));
    let u = h.click(Pane::Resources, &res_iid(&b.id));
    assert!(matches!(u.resources, Some(RowsChange::Patch(ref p)) if p.len() == 2));
    assert_eq!(u.reveal_resources, Some(1));
}

// ---------------------------------------------------------------- ファイル ツリー

fn tree_view() -> FakeView {
    FakeView::new(&[
        (
            "",
            vec![
                Entry::new("src", true),
                Entry::new("a.txt", false),
                Entry::new("README.md", false),
                Entry {
                    special: true,
                    ..Entry::new("sub", false)
                },
                Entry::new(".hid", false),
            ],
        ),
        (
            "src",
            vec![Entry::new("m.py", false), Entry::new("pkg", true)],
        ),
    ])
}

fn tree_h() -> (H, Resource) {
    let l = local("/fake");
    let mut h = H::new(vec![l.clone()]);
    h.backend.set_view(&l.id, tree_view());
    h.click(Pane::Resources, &res_iid(&l.id));
    h.pump();
    (h, l)
}

#[test]
fn lazy_loading_and_keys_in_file_tree() {
    let (mut h, _l) = tree_h();
    assert!(h.file_row(".hid").is_none());
    assert!(h.file_row("f:.hid").is_none());
    assert!(h.file_row(&format!("d:src{DUMMY}")).is_none()); // 閉じているので見えない
    assert!(h.file_row("d:src").unwrap().has_children);
    h.input(Input::Focus(Pane::Files));
    h.key(KeyCode::Down);
    assert_eq!(h.file_sel().as_deref(), Some("d:src"));
    assert_eq!(h.app.location(), "t  /src");
    // → で開き、読み込む。読み込み中は目印の行が見える
    h.key(KeyCode::Right);
    assert!(h.file_row("d:src").unwrap().open);
    assert_eq!(h.file_row(&format!("d:src{DUMMY}")).unwrap().text, "...");
    h.pump();
    assert!(h.file_row("f:src/m.py").is_some() && h.file_row("d:src/pkg").is_some());
    assert!(h.file_row(&format!("d:src{DUMMY}")).is_none());
    // ↓ で中へ、← で親へ。← をもう一度で閉じる
    h.key(KeyCode::Down);
    assert_eq!(h.file_sel().as_deref(), Some("f:src/m.py"));
    assert_eq!(h.app.location(), "t  /src/m.py");
    h.key(KeyCode::Left);
    assert_eq!(h.file_sel().as_deref(), Some("d:src"));
    h.key(KeyCode::Left);
    assert!(!h.file_row("d:src").unwrap().open);
    // 開き直しは読み直さない
    h.key(KeyCode::Right);
    assert!(h.take_jobs().is_empty());
    // Space と Enter (フォルダ) で開閉
    h.key(KeyCode::Space);
    assert!(!h.file_row("d:src").unwrap().open);
    h.key(KeyCode::Enter);
    assert!(h.file_row("d:src").unwrap().open);
    // 末尾へ
    h.key(KeyCode::End);
    assert_eq!(h.file_sel().as_deref(), Some("s:sub"));
}

#[test]
fn hidden_files_toggle_reloads_same_folder() {
    let (mut h, _l) = tree_h();
    h.click(Pane::Files, "d:src");
    assert!(h.file_row("f:.hid").is_none());
    h.input(Input::Command(Command::ToggleHidden));
    assert!(h.app.config().show_hidden);
    h.pump();
    assert!(h.file_row("f:.hid").is_some());
    assert_eq!(h.file_sel().as_deref(), Some("d:src")); // 同じ場所を選び直す
    assert!(h.file_row("f:src/m.py").is_some());
    assert!(h.app.next_deadline().is_some());
}

#[test]
fn unreadable_folder_while_restoring_is_quiet() {
    let l = local("/fake");
    let mut h = H::new(vec![l.clone()]);
    let mut v = FakeView::new(&[
        ("", vec![Entry::new("a", true)]),
        ("a", vec![Entry::new("b", true)]),
    ]);
    v.bad.insert("a/b".to_owned());
    h.backend.set_view(&l.id, v);
    let mut cfg = h.app.config().clone();
    cfg.location(&l.id).path = "a/b".into();
    h.reset(cfg);
    h.click(Pane::Resources, &res_iid(&l.id));
    h.pump();
    // 記憶した場所の途中で読めなくても、ダイアログは出さずステータスだけ
    assert_eq!(h.errors(), 0);
    assert_eq!(
        h.file_row(&format!("d:a/b{DUMMY}")).unwrap().text,
        "(読めません)"
    );
    let st = h.app.status();
    assert!(
        st.error && st.text.starts_with("/a/b: a/b を読めません"),
        "{st:?}"
    );
    // 自分で開いたときはダイアログを出す
    h.click_indicator(Pane::Files, "d:a/b"); // 開いていたので閉じる
    h.click_indicator(Pane::Files, "d:a/b");
    h.pump();
    assert_eq!(h.errors(), 1);
    assert_eq!(
        h.file_row(&format!("d:a/b{DUMMY}")).unwrap().text,
        "(読めません)"
    );
}

#[test]
fn restore_stops_at_missing_folder() {
    let l = local("/fake");
    let mut h = H::new(vec![l.clone()]);
    h.backend.set_view(
        &l.id,
        FakeView::new(&[
            ("", vec![Entry::new("a", true)]),
            ("a", vec![Entry::new("x", false)]),
        ]),
    );
    let mut cfg = h.app.config().clone();
    cfg.location(&l.id).path = "a/gone/deep".into();
    h.reset(cfg);
    h.click(Pane::Resources, &res_iid(&l.id));
    h.pump();
    assert_eq!(h.file_sel().as_deref(), Some("d:a")); // 開けたところまで
    assert_eq!(h.errors(), 0);
}

#[test]
fn open_file_by_enter_double_click_and_menu() {
    let (mut h, _l) = tree_h();
    h.click(Pane::Files, "f:a.txt");
    h.key(KeyCode::Enter);
    assert!(h.app.is_busy());
    h.pump();
    assert_eq!(h.app.status().text, "a.txt を xmemo で開きました");
    assert!(!h.app.status().error);
    assert_eq!(h.backend.log(), ["open:a.txt"]);

    let row = h.row_of(Pane::Files, "f:README.md");
    h.input(Input::DoubleClick {
        pane: Pane::Files,
        row: Some(row),
    });
    h.pump();
    assert_eq!(h.backend.log(), ["open:a.txt", "open:README.md"]);

    // サブモジュールは開けない
    h.click(Pane::Files, "s:sub");
    h.key(KeyCode::Enter);
    assert!(h.take_jobs().is_empty());
    assert_eq!(
        h.app.status(),
        &Status {
            text: "サブモジュールは開けません".into(),
            error: true
        }
    );

    // 右クリック: 選び直して、開く / パスをコピー
    let m = h.rclick(Pane::Files, Some("f:a.txt")).context_menu.unwrap();
    assert_eq!(
        m.items.iter().map(ContextItem::label).collect::<Vec<_>>(),
        ["開く", "パスをコピー"]
    );
    assert_eq!(h.file_sel().as_deref(), Some("f:a.txt"));
    h.input(Input::ContextItem(ContextItem::CopyPath));
    assert_eq!(
        h.requests.last(),
        Some(&Request::CopyToClipboard("a.txt".into()))
    );
    h.input(Input::ContextItem(ContextItem::Open));
    h.pump();
    assert_eq!(h.backend.log().len(), 3);
    // 空き領域では出ない
    assert!(h.rclick(Pane::Files, None).context_menu.is_none());
    // フォルダのダブルクリックは開閉
    let row = h.row_of(Pane::Files, "d:src");
    h.input(Input::DoubleClick {
        pane: Pane::Files,
        row: Some(row),
    });
    assert!(h.file_row("d:src").unwrap().open);
    h.pump();
    assert!(h.file_row("f:src/m.py").is_some());
}

#[test]
fn open_failure_shows_error() {
    let (mut h, l) = tree_h();
    h.backend.set_view(&l.id, FakeView::default());
    // 開く操作が失敗する View (fetch が Interaction 以外で失敗)
    struct Bad;
    impl View for Bad {
        fn list_dir(&self, _: &str) -> Result<Vec<Entry>, Failure> {
            Ok(vec![Entry::new("x.txt", false)])
        }
        fn fetch(&self, _: &str) -> Result<PathBuf, Failure> {
            Err(BackendError("取り寄せられません".into()).into())
        }
        fn local_dir(&self, _: &str) -> Option<PathBuf> {
            None
        }
        fn key(&self) -> String {
            "bad".into()
        }
    }
    h.backend
        .views
        .lock()
        .unwrap()
        .insert(l.id.clone(), Arc::new(Bad));
    h.click(Pane::Resources, &res_iid(&l.id));
    h.pump();
    h.click(Pane::Files, "f:x.txt");
    h.key(KeyCode::Enter);
    h.pump();
    assert_eq!(h.errors(), 1);
    assert_eq!(h.app.status().text, "x.txt を開けません");
    assert!(h.app.status().error);
}

// ---------------------------------------------------------------- SSH の問い合わせ

fn ssh_h(interactions: Vec<Interaction>) -> (H, Resource) {
    let s = ssh_res();
    let h = H::new(vec![s.clone()]);
    let v = FakeView::new(&[("", vec![Entry::new("r.txt", false)])]);
    v.interactions.lock().unwrap().extend(interactions);
    h.backend.set_view(&s.id, v);
    (h, s)
}

fn ask_id(req: &Request) -> AskId {
    match req {
        Request::AskPassword { ask, .. } | Request::ConfirmHostKey { ask, .. } => *ask,
        other => panic!("{other:?}"),
    }
}

#[test]
fn password_is_asked_then_job_retried() {
    let (mut h, s) = ssh_h(vec![
        Interaction::NeedPassword { retry: false },
        Interaction::NeedPassword { retry: true },
    ]);
    h.click(Pane::Resources, &res_iid(&s.id));
    h.pump();
    let Some(Request::AskPassword {
        ask,
        title,
        prompt,
        retry,
    }) = h.requests.last().cloned()
    else {
        panic!("{:?}", h.requests)
    };
    assert_eq!((title.as_str(), retry), ("SSH 認証", false));
    assert_eq!(prompt, "me@host\n鍵で認証できませんでした。パスワード:");
    assert!(!h.app.is_busy());
    h.input(Input::Password {
        ask,
        password: Some("bad".into()),
    });
    h.pump();
    // 通らなかったので、文言を変えて尋ね直す
    let Some(Request::AskPassword {
        ask, prompt, retry, ..
    }) = h.requests.last().cloned()
    else {
        panic!()
    };
    assert!(retry && prompt.contains("パスワードが違います"));
    h.input(Input::Password {
        ask,
        password: Some("good".into()),
    });
    h.pump();
    assert_eq!(
        h.backend.log(),
        [
            format!("password:{}:bad", s.id),
            format!("password:{}:good", s.id)
        ]
    );
    assert!(h.file_row("f:r.txt").is_some());
    assert_eq!(h.errors(), 0);
    assert!(!h.app.is_busy());
}

#[test]
fn password_cancel_gives_up() {
    let (mut h, s) = ssh_h(vec![Interaction::NeedPassword { retry: false }]);
    h.click(Pane::Resources, &res_iid(&s.id));
    h.pump();
    let ask = ask_id(h.requests.last().unwrap());
    h.input(Input::Password {
        ask,
        password: None,
    });
    assert!(h.take_jobs().is_empty());
    assert_eq!(
        h.app.status(),
        &Status {
            text: "接続を取りやめました".into(),
            error: true
        }
    );
    assert!(h.backend.log().is_empty());
    // 同じ答えをもう一度送っても何も起きない
    h.input(Input::Password {
        ask,
        password: Some("x".into()),
    });
    assert!(h.take_jobs().is_empty());
}

#[test]
fn host_key_accept_and_reject() {
    let fp = "SHA256:abcdef";
    let i = || Interaction::UnknownHostKey {
        host: "host".into(),
        key_type: "ssh-ed25519".into(),
        fingerprint: fp.into(),
    };
    let (mut h, s) = ssh_h(vec![i()]);
    h.click(Pane::Resources, &res_iid(&s.id));
    h.pump();
    let Some(Request::ConfirmHostKey {
        ask,
        title,
        message,
        ..
    }) = h.requests.last().cloned()
    else {
        panic!()
    };
    assert_eq!(title, "ホスト鍵の確認");
    assert!(message.starts_with("host のホスト鍵は未登録です。\n\nssh-ed25519\nSHA256:abcdef\n"));
    assert!(message.ends_with("(rviewer の known_hosts に記録します)"));
    h.input(Input::HostKey { ask, accept: true });
    h.pump();
    assert_eq!(h.backend.log(), [format!("hostkey:{}:{fp}", s.id)]);
    assert!(h.file_row("f:r.txt").is_some());

    let (mut h, s) = ssh_h(vec![i()]);
    h.click(Pane::Resources, &res_iid(&s.id));
    h.pump();
    let ask = ask_id(h.requests.last().unwrap());
    h.input(Input::HostKey { ask, accept: false });
    assert_eq!(h.app.status().text, "接続を取りやめました");
    assert!(h.backend.log().is_empty() && h.take_jobs().is_empty());
}

#[test]
fn answer_after_switch_does_not_retry() {
    let dir = tempfile::tempdir().unwrap();
    let l = local(dir.path().to_str().unwrap());
    let s = ssh_res();
    let mut h = H::new(vec![s.clone(), l.clone()]);
    let v = FakeView::new(&[("", vec![])]);
    v.interactions
        .lock()
        .unwrap()
        .push_back(Interaction::NeedPassword { retry: false });
    h.backend.set_view(&s.id, v);
    h.click(Pane::Resources, &res_iid(&s.id));
    h.pump();
    let ask = ask_id(h.requests.last().unwrap());
    h.click(Pane::Resources, &res_iid(&l.id)); // 尋ねている間に別のリソースへ
    h.pump();
    h.input(Input::Password {
        ask,
        password: Some("pw".into()),
    });
    assert!(h.take_jobs().is_empty()); // やり直さない
    assert_eq!(h.app.current_resource().map(|r| r.id.clone()), Some(l.id));
}

// ---------------------------------------------------------------- 保存の予約

#[test]
fn location_changes_are_saved_after_one_second() {
    let (mut h, l) = tree_h();
    let saved_path = |h: &H| {
        h.reload_config()
            .locations
            .get(&l.id)
            .map(|x| x.path.clone())
    };
    h.advance(5_000);
    assert_eq!(h.app.next_deadline(), None);
    h.click(Pane::Files, "d:src");
    assert_eq!(h.app.next_deadline(), Some(6_000));
    assert!(!h.advance(5_999).saved);
    assert_eq!(saved_path(&h), None);
    // 続けて変えると、最後の変更から 1 秒後
    h.click(Pane::Files, "f:a.txt");
    assert_eq!(h.app.next_deadline(), Some(6_999));
    h.advance(6_500);
    h.click(Pane::Files, "d:src");
    assert_eq!(h.app.next_deadline(), Some(7_500));
    let u = h.advance(7_500);
    assert!(u.saved);
    assert_eq!(h.app.next_deadline(), None);
    assert_eq!(saved_path(&h).as_deref(), Some("src"));
    assert!(!h.advance(9_000).saved); // 予約が無ければ保存しない
}

#[test]
fn menu_toggles_are_scheduled_and_resource_changes_are_immediate() {
    let mut h = H::new(vec![]);
    h.advance(100);
    // 外観 (set_appearance_light の設定の部分)
    let u = h.input(Input::Command(Command::SetAppearance("light".into())));
    assert_eq!(u.appearance.as_deref(), Some("light"));
    assert_eq!(h.app.config().appearance, "light");
    assert_eq!(h.app.next_deadline(), Some(1_100));
    let u = h.input(Input::Command(Command::SetAppearance("bogus".into())));
    assert_eq!(u.appearance.as_deref(), Some("system"));
    // Markdown の行番号
    assert!(h.app.config().markdown_line_numbers);
    h.input(Input::Command(Command::ToggleMarkdownLineNumbers));
    assert!(!h.app.config().markdown_line_numbers);
    h.input(Input::Command(Command::ToggleMarkdownLineNumbers));
    assert!(h.app.config().markdown_line_numbers);
    // Markdown の HTML
    assert_eq!(h.app.config().markdown_html, "safe");
    for (v, want) in [
        ("raw", "raw"),
        ("text", "text"),
        ("safe", "safe"),
        ("zzz", "safe"),
    ] {
        h.input(Input::Command(Command::SetMarkdownHtml(v.into())));
        assert_eq!(h.app.config().markdown_html, want);
    }
    assert!(h.advance(1_100).saved);
    let c = h.reload_config();
    assert_eq!(
        (c.appearance.as_str(), c.markdown_html.as_str()),
        ("system", "safe")
    );

    // 「テキストを開くコマンド」: 空は無視、入力はすぐ保存
    let u = h.input(Input::Command(Command::AskMemoCommand));
    assert!(
        matches!(&u.requests[0], Request::AskMemoCommand { initial, .. } if initial == "xmemo")
    );
    assert!(!h.input(Input::MemoCommand("  ".into())).saved);
    let u = h.input(Input::MemoCommand(" gedit {file} ".into()));
    assert!(u.saved);
    assert_eq!(h.reload_config().memo_command, "gedit {file}");
}

#[test]
fn quit_keys_and_menu() {
    let mut h = H::new(vec![]);
    let u = h.input(Input::Key(Key::ctrl('n')));
    assert!(u.key_handled);
    assert_eq!(u.requests, [Request::AddResource]);
    let u = h.input(Input::Key(Key::ctrl('N')));
    assert_eq!(u.requests, [Request::AddResource]);
    let u = h.input(Input::Key(Key::ctrl('q')));
    assert_eq!(u.requests, [Request::Quit]);
    assert_eq!(
        h.input(Input::Command(Command::Quit)).requests,
        [Request::Quit]
    );
    // 他の文字キーや Ctrl+他 は処理しない
    assert!(
        !h.input(Input::Key(Key::plain(KeyCode::Char('a'))))
            .key_handled
    );
    assert!(!h.input(Input::Key(Key::ctrl('x'))).key_handled);
    let u = h.input(Input::Quit {
        geometry: "1000x650+10+10".into(),
        sash: 300,
        position: None,
    });
    assert!(u.exit && u.saved);
    let c = h.reload_config();
    assert_eq!((c.geometry.as_str(), c.sash), ("1000x650", 300));
    assert_eq!(h.backend.log(), ["close_all"]);
}

#[test]
fn quit_saves_window_position_or_keeps_previous() {
    let mut h = H::new(vec![]);
    let display = Display {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };
    let pos = WindowPosition::new(120, 80, vec![display]);
    for position in [Some(pos.clone()), None] {
        h.input(Input::Quit {
            geometry: String::new(),
            sash: -1,
            position,
        });
        assert_eq!(h.reload_config().window_position.as_ref(), Some(&pos));
    }
}

// ---------------------------------------------------------------- リソースの追加・編集・削除・並べ替え

#[test]
fn add_edit_remove_move_resources() {
    let d = tempfile::tempdir().unwrap();
    let a = local(d.path().to_str().unwrap());
    let mut h = H::new(vec![]);
    // 追加: すぐ保存し、選んで表示する
    let u = h.input(Input::ResourceAdded(a.clone()));
    assert!(u.saved);
    assert_eq!(h.reload_config().resources.len(), 1);
    assert_eq!(h.res_sel(), Some(res_iid(&a.id)));
    assert_eq!(
        h.app.current_resource().map(|r| r.id.clone()),
        Some(a.id.clone())
    );
    h.pump();

    // 編集: 名前だけなら場所を残す。フォルダが変われば場所を捨てる
    h.input(Input::Command(Command::Edit));
    assert!(matches!(h.requests.last(), Some(Request::EditResource(r)) if r.id == a.id));
    let mut cfg = h.app.config().clone();
    cfg.location(&a.id).path = "x".into();
    h.reset(cfg);
    h.click(Pane::Resources, &res_iid(&a.id));
    h.pump();
    let mut renamed = a.clone();
    renamed.name = "新しい名前".into();
    h.input(Input::ResourceEdited(renamed.clone()));
    assert_eq!(h.app.config().locations[&a.id].path, "x");
    assert!(h.backend.log().is_empty());
    assert_eq!(h.res_row(&res_iid(&a.id)).unwrap().text, "新しい名前");
    let mut moved = renamed.clone();
    moved.path = d.path().join("other").to_str().unwrap().into();
    h.input(Input::ResourceEdited(moved));
    assert!(!h.app.config().locations.contains_key(&a.id));
    // local は接続を持たないので、フォルダが変わっても接続は捨てない (場所だけ捨てる)
    assert!(h.backend.log().is_empty());
    h.pump();

    // 並べ替え
    let b = local("/nonexistent/b");
    h.input(Input::ResourceAdded(b.clone()));
    h.pump();
    let order = |h: &H| {
        h.app
            .resource_rows()
            .into_iter()
            .map(|r| r.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(order(&h), [res_iid(&a.id), res_iid(&b.id)]);
    let u = h.input(Input::Command(Command::MoveUp));
    assert!(u.saved);
    assert_eq!(order(&h), [res_iid(&b.id), res_iid(&a.id)]);
    assert_eq!(h.res_sel(), Some(res_iid(&b.id))); // 選択は動かない
    h.input(Input::Command(Command::MoveUp)); // 先頭では動かない
    assert_eq!(order(&h), [res_iid(&b.id), res_iid(&a.id)]);
    h.input(Input::Command(Command::MoveDown));
    assert_eq!(order(&h), [res_iid(&a.id), res_iid(&b.id)]);
    let ids: Vec<String> = h
        .reload_config()
        .resources
        .iter()
        .map(|r| r.id.clone())
        .collect();
    assert_eq!(ids, [a.id.clone(), b.id.clone()]);

    // 削除: 確認を出し、はいなら消す
    h.input(Input::Command(Command::Remove));
    let Some(Request::ConfirmRemove { id, message, .. }) = h.requests.last().cloned() else {
        panic!()
    };
    assert_eq!(id, b.id);
    assert_eq!(
        message,
        "「t」を一覧から削除しますか?\n(ファイルそのものは削除しません)"
    );
    h.input(Input::RemoveConfirmed(id));
    assert_eq!(order(&h), [res_iid(&a.id)]);
    assert!(h.app.current_resource().is_none() && h.app.file_rows().is_empty());
    assert!(h.backend.log().contains(&format!("drop:{}", b.id)));
    assert_eq!(h.reload_config().resources.len(), 1);
    // 何も選んでいなければ、編集・削除・移動は何もしない
    let n = h.requests.len();
    h.input(Input::Command(Command::Edit));
    h.input(Input::Command(Command::Remove));
    h.input(Input::Command(Command::MoveUp));
    assert_eq!(h.requests.len(), n);
}

#[test]
fn editing_only_the_folder_keeps_the_connection() {
    let mut h = H::new(vec![]);
    let mut a = ssh_res();
    a.path = "/old".into();
    h.input(Input::ResourceAdded(a.clone()));
    h.backend.log.lock().unwrap().clear();
    // フォルダだけ: 保存した場所は捨てるが、接続は捨てない
    let mut cfg = h.app.config().clone();
    cfg.location(&a.id).path = "x".into();
    h.reset(cfg);
    let mut e = a.clone();
    e.path = "/new".into();
    h.input(Input::ResourceEdited(e.clone()));
    assert!(!h.app.config().locations.contains_key(&a.id));
    assert!(h.backend.log().is_empty(), "{:?}", h.backend.log());
    // 名前だけ: 場所も接続も残す
    let mut cfg = h.app.config().clone();
    cfg.location(&a.id).path = "x".into();
    h.reset(cfg);
    let mut e2 = e.clone();
    e2.name = "別名".into();
    h.input(Input::ResourceEdited(e2.clone()));
    assert_eq!(h.app.config().locations[&a.id].path, "x");
    assert!(h.backend.log().is_empty());
    // 接続先が変われば、接続も捨てる
    let mut e3 = e2.clone();
    e3.host = "other@host".into();
    h.input(Input::ResourceEdited(e3.clone()));
    assert_eq!(h.backend.log(), [format!("drop:{}", a.id)]);
    let mut e4 = e3.clone();
    e4.port = "2222".into();
    h.input(Input::ResourceEdited(e4));
    assert_eq!(h.backend.log().len(), 2);
}

#[test]
fn double_click_on_empty_area_adds_resource() {
    let (mut h, _l) = tree_h();
    let u = h.input(Input::DoubleClick {
        pane: Pane::Resources,
        row: None,
    });
    assert_eq!(u.requests, [Request::AddResource]);
    // 行の上では何もしない
    let u = h.input(Input::DoubleClick {
        pane: Pane::Resources,
        row: Some(0),
    });
    assert!(u.requests.is_empty());
    let u = h.input(Input::Command(Command::About));
    assert!(matches!(
        &u.requests[0],
        Request::About { title, message }
            if title == "バージョン情報" && message.starts_with("rviewer ")
    ));
}

#[test]
fn help_command_requests_the_help_dialog() {
    let (mut h, _l) = tree_h();
    let u = h.input(Input::Command(Command::Help));
    assert_eq!(
        u.requests,
        [Request::Help {
            title: "rviewer について".to_owned(),
            lines: crate::help::lines(),
        }]
    );
}

#[test]
fn keys_start_from_the_ends_and_move_through_resources() {
    let (a, b) = (local("/nonexistent/a"), local("/nonexistent/b"));
    let mut h = H::new(vec![a.clone(), b.clone()]);
    h.input(Input::Focus(Pane::Resources));
    assert!(h.key(KeyCode::Down).key_handled);
    assert_eq!(h.res_sel(), Some(res_iid(&a.id)));
    h.key(KeyCode::Down);
    assert_eq!(h.res_sel(), Some(res_iid(&b.id)));
    h.key(KeyCode::Down);
    assert_eq!(h.res_sel(), Some(res_iid(&b.id)));
    h.key(KeyCode::Home);
    assert_eq!(h.res_sel(), Some(res_iid(&a.id)));
    h.input(Input::PageSize(5));
    h.key(KeyCode::PageDown);
    assert_eq!(h.res_sel(), Some(res_iid(&b.id)));
    h.key(KeyCode::Up);
    assert_eq!(h.res_sel(), Some(res_iid(&a.id)));
    // 選ぶたびに右の表示が切り替わる (存在しないフォルダなのでエラー)
    assert!(h.app.is_busy());
}

// ---------------------------------------------------------------- MCP のリソース

fn mcp_res() -> Resource {
    let mut r = Resource::new(ResourceType::Mcp);
    r.name = "m".into();
    r.mcp_place = Some(McpPlace::Ssh);
    r.host = "me@host".into();
    r.path = "~/work".into();
    r
}

impl H {
    /// MCP のリソース 1 つを起動した状態。開始の通し番号は 1。
    fn mcp() -> (H, Resource) {
        let res = mcp_res();
        let mut h = H::new(vec![res.clone()]);
        h.input(Input::Startup);
        (h, res)
    }

    fn event(&mut self, res: &Resource, seq: u64, event: McpEvent) -> Update {
        self.input(Input::Mcp {
            res_id: res.id.clone(),
            seq,
            event,
        })
    }

    fn mcp_state(&mut self, res: &Resource, seq: u64, state: McpState) -> Update {
        self.event(res, seq, McpEvent::State(state))
    }

    fn select_res(&mut self, res: &Resource) -> Update {
        self.click(Pane::Resources, &res_iid(&res.id))
    }

    fn edit(&mut self, res: &Resource) -> Update {
        self.input(Input::ResourceEdited(res.clone()))
    }

    fn secondary(&self, res: &Resource) -> String {
        self.res_row(&res_iid(&res.id)).unwrap().secondary
    }

    fn panel(&self) -> McpPanel {
        self.app.mcp_panel().expect("MCP の表示が無い")
    }

    /// 記録を取り出す (取り出した分は消す)。
    fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut *self.backend.log.lock().unwrap())
    }

    fn take_asks(&mut self) -> Vec<AskId> {
        std::mem::take(&mut self.requests)
            .iter()
            .filter(|r| {
                matches!(
                    r,
                    Request::AskPassword { .. } | Request::ConfirmHostKey { .. }
                )
            })
            .map(ask_id)
            .collect()
    }
}

fn start_log(res: &Resource, seq: u64) -> String {
    format!("start_mcp:{}:{seq}", res.id)
}

/// 準備を頼んだ開始。
fn setup_log(res: &Resource, seq: u64) -> String {
    format!("{}:setup", start_log(res, seq))
}

fn stop_log(res: &Resource) -> String {
    format!("stop_mcp:{}", res.id)
}

fn drop_log(res: &Resource) -> String {
    format!("drop:{}", res.id)
}

fn need_password() -> McpState {
    McpState::NeedsAction(Interaction::NeedPassword { retry: false })
}

#[test]
fn startup_starts_only_mcp_resources() {
    let (a, b) = (mcp_res(), mcp_res());
    let mut h = H::new(vec![local("/x"), a.clone(), b.clone()]);
    assert_eq!(h.secondary(&a), "MCP");
    assert!(h.take_log().is_empty());
    let u = h.input(Input::Startup);
    assert_eq!(h.take_log(), [start_log(&a, 1), start_log(&b, 2)]);
    assert_eq!(h.secondary(&a), "MCP: 接続中");
    // 起動しただけでは、仕事もステータスもダイアログも出さない。
    assert!(u.jobs.is_empty() && u.status.is_none() && u.requests.is_empty());
}

#[test]
fn sink_given_by_the_ui_is_passed_to_the_backend() {
    let res = mcp_res();
    let mut h = H::new(vec![res.clone()]);
    let got = Arc::new(Mutex::new(Vec::new()));
    let g = got.clone();
    h.app
        .set_mcp_sink(Arc::new(move |m| g.lock().unwrap().push(m)));
    h.input(Input::Startup);
    let message = McpMessage {
        res_id: res.id.clone(),
        seq: 1,
        event: McpEvent::State(McpState::Listening { port: 8765 }),
    };
    (h.backend.sink.lock().unwrap().as_ref().unwrap())(message);
    let message = got.lock().unwrap().remove(0);
    h.input(Input::from(message));
    assert_eq!(h.secondary(&res), "MCP: 待ち受け中");
}

#[test]
fn state_changes_update_row_and_panel_but_not_status() {
    let (mut h, res) = H::mcp();
    let u = h.select_res(&res);
    assert!(u.jobs.is_empty() && u.requests.is_empty());
    assert!(h.app.file_rows().is_empty());
    assert_eq!(h.app.location(), "m");
    let p = u.mcp_panel.unwrap().unwrap();
    assert_eq!(
        (
            p.status,
            p.state.as_str(),
            p.place.as_str(),
            p.folder.as_str()
        ),
        (McpStatus::Connecting, "接続中", "SSH: me@host", "~/work")
    );
    let status = h.app.status().clone();

    let cases = [
        (
            McpState::Waiting {
                reason: "rv の設定がありません: /d/rv.json".into(),
            },
            "準備待ち",
            "/d/rv.json",
            None,
            "rv --init",
        ),
        (
            McpState::Listening { port: 8765 },
            "待ち受け中",
            "",
            Some(8765),
            "",
        ),
        (
            McpState::Disconnected {
                reason: "ポートが使用中".into(),
                port: Some(9),
            },
            "切断",
            "ポートが使用中",
            Some(9),
            "自動で",
        ),
        (
            McpState::Error {
                reason: "認証に失敗".into(),
            },
            "エラー",
            "認証に失敗",
            None,
            "再接続",
        ),
    ];
    for (state, label, reason, port, guide) in cases {
        let u = h.mcp_state(&res, 1, state);
        assert!(u.status.is_none() && u.requests.is_empty(), "{label}");
        let p = u.mcp_panel.unwrap().unwrap();
        assert_eq!(p.state, label);
        assert_eq!(p.reason.is_empty(), reason.is_empty(), "{label}");
        assert!(
            p.reason.contains(reason) && p.guide.contains(guide),
            "{p:?}"
        );
        assert_eq!(p.port, port);
        assert_eq!(h.secondary(&res), format!("MCP: {label}"));
        assert_eq!(h.res_sel(), Some(res_iid(&res.id)));
    }
    assert_eq!(h.app.status(), &status);
}

#[test]
fn panel_is_cleared_when_another_row_is_selected() {
    let (res, other) = (mcp_res(), local("/x"));
    let mut h = H::new(vec![res.clone(), other.clone()]);
    h.backend.set_view(&other.id, tree_view());
    assert!(h.app.mcp_panel().is_none());
    h.select_res(&res);
    // 同じ内容は送り直さない。
    assert!(h.advance(1).mcp_panel.is_none());
    let u = h.select_res(&other);
    assert_eq!(u.mcp_panel, Some(None));
    h.pump();
    assert!(!h.app.file_rows().is_empty());
    // 前のリソースの中身は、MCP を選ぶと消える。
    h.select_res(&res);
    assert!(h.app.file_rows().is_empty());
    assert!(h.app.current_resource().is_none());
}

#[test]
fn view_operations_do_nothing_for_mcp() {
    let (mut h, res) = H::mcp();
    h.select_res(&res);
    h.take_log();
    h.input(Input::Command(Command::ToggleHidden));
    h.input(Input::ContextItem(ContextItem::Open));
    h.input(Input::ContextItem(ContextItem::CopyPath));
    h.input(Input::Focus(Pane::Files));
    h.key(KeyCode::Enter);
    let u = h.rclick(Pane::Resources, Some(&res_iid(&res.id)));
    assert!(u.context_menu.is_none());
    h.advance(10_000);
    assert!(h.jobs.is_empty() && h.requests.is_empty() && h.take_log().is_empty());
    assert!(!h.reload_config().locations.contains_key(&res.id));
}

#[test]
fn reconnect_by_command_and_f5() {
    let (mut h, res) = H::mcp();
    h.take_log();
    h.input(Input::Command(Command::Reconnect));
    assert!(h.take_log().is_empty(), "何も選んでいない");
    h.select_res(&res);
    h.mcp_state(&res, 1, McpState::Listening { port: 1 });
    h.input(Input::Command(Command::Reconnect));
    assert_eq!(h.take_log(), [start_log(&res, 2)]);
    assert_eq!(h.panel().status, McpStatus::Connecting);
    h.key(KeyCode::F5);
    h.input(Input::Command(Command::Refresh));
    assert_eq!(h.take_log(), [start_log(&res, 3), start_log(&res, 4)]);
    assert!(h.jobs.is_empty());
}

#[test]
fn reconnect_ignores_other_kinds() {
    let other = local("/x");
    let mut h = H::new(vec![other.clone()]);
    h.backend.set_view(&other.id, tree_view());
    h.select_res(&other);
    h.pump();
    h.input(Input::Command(Command::Reconnect));
    assert!(h.jobs.is_empty() && h.take_log().is_empty());
}

#[test]
fn stale_events_are_dropped() {
    let (mut h, res) = H::mcp();
    h.select_res(&res);
    h.input(Input::Command(Command::Reconnect));
    let status = h.app.status().clone();
    for event in [
        McpEvent::State(need_password()),
        McpEvent::Refused("だめ".into()),
        McpEvent::Interaction(Interaction::NeedPassword { retry: false }),
    ] {
        let u = h.event(&res, 1, event);
        assert!(u.status.is_none() && u.requests.is_empty() && u.mcp_panel.is_none());
    }
    assert_eq!(h.secondary(&res), "MCP: 接続中");
    assert_eq!(h.app.status(), &status);
    // 削除したリソースの知らせ
    h.input(Input::RemoveConfirmed(res.id.clone()));
    let u = h.event(&res, 2, McpEvent::Failed("x".into()));
    assert!(u.status.is_none());
}

#[test]
fn add_starts_and_delete_stops_then_drops_connection() {
    let mut h = H::new(vec![]);
    let res = mcp_res();
    let u = h.input(Input::ResourceAdded(res.clone()));
    assert_eq!(h.take_log(), [setup_log(&res, 1)]);
    assert_eq!(u.mcp_panel.unwrap().unwrap().res_id, res.id);
    assert_eq!(h.secondary(&res), "MCP: 接続中");

    let u = h.input(Input::RemoveConfirmed(res.id.clone()));
    assert_eq!(u.mcp_panel, Some(None));
    // 停止は仕事にする。待ちの表示は出さない。
    assert_eq!(u.jobs.len(), 1);
    assert!(u.busy.is_none() && u.status.is_none() && !h.app.is_busy());
    assert!(h.take_log().is_empty());
    h.pump();
    assert_eq!(h.take_log(), [stop_log(&res), drop_log(&res)]);
    assert!(h.reload_config().resources.is_empty());
}

#[test]
fn delete_before_startup_only_drops_connection() {
    let res = mcp_res();
    let mut h = H::new(vec![res.clone()]);
    h.input(Input::RemoveConfirmed(res.id.clone()));
    assert!(h.jobs.is_empty());
    assert_eq!(h.take_log(), [drop_log(&res)]);
}

#[test]
fn editing_only_the_name_keeps_listening() {
    let (mut h, mut res) = H::mcp();
    h.mcp_state(&res, 1, McpState::Listening { port: 1 });
    h.take_log();
    res.name = "new".into();
    h.edit(&res);
    assert!(h.jobs.is_empty() && h.take_log().is_empty());
    assert_eq!(h.secondary(&res), "MCP: 待ち受け中");
    assert_eq!(h.panel().title, "new");
    // 通し番号は変わらない
    h.mcp_state(&res, 1, McpState::Connecting);
    assert_eq!(h.secondary(&res), "MCP: 接続中");
}

#[test]
fn editing_the_folder_restarts_and_keeps_connection() {
    let (mut h, mut res) = H::mcp();
    h.take_log();
    res.path = "/srv".into();
    h.edit(&res);
    assert!(h.jobs.is_empty());
    assert_eq!(h.take_log(), [start_log(&res, 2)]);
}

#[test]
fn editing_the_target_stops_drops_then_starts() {
    let changes: [fn(&mut Resource); 3] = [
        |r| r.host = "me@other".into(),
        |r| r.port = "2222".into(),
        |r| {
            r.mcp_place = Some(McpPlace::Local);
            r.host.clear();
        },
    ];
    for change in changes {
        let (mut h, mut res) = H::mcp();
        h.take_log();
        change(&mut res);
        h.edit(&res);
        assert!(h.take_log().is_empty(), "停止が終わるまで始めない");
        assert_eq!(h.secondary(&res), "MCP: 接続中");
        h.pump();
        assert_eq!(
            h.take_log(),
            [stop_log(&res), drop_log(&res), setup_log(&res, 2)]
        );
    }
}

/// 停止の仕事を待っている間の操作で、新しい待ち受けが後から止められることはない。
#[test]
fn late_stop_never_kills_a_newer_start() {
    let (mut h, mut res) = H::mcp();
    h.take_log();
    res.host = "me@b".into();
    h.edit(&res);
    let mut jobs = h.take_jobs();
    assert_eq!(jobs.len(), 1);
    // 待っている間の再接続と編集は、始めも止めもしない。
    h.input(Input::Command(Command::Reconnect));
    res.host = "me@c".into();
    h.edit(&res);
    res.path = "/srv".into();
    h.edit(&res);
    assert!(h.jobs.is_empty() && h.take_log().is_empty());
    // 待っている間の知らせ (止める前の待ち受け) は捨てる。
    h.mcp_state(&res, 1, McpState::Listening { port: 1 });
    assert_eq!(h.secondary(&res), "MCP: 接続中");
    h.run(jobs.remove(0));
    assert_eq!(
        h.take_log(),
        [stop_log(&res), drop_log(&res), setup_log(&res, 2)]
    );
    assert!(h.jobs.is_empty());
}

#[test]
fn delete_while_stopping_does_not_start_again() {
    let (mut h, mut res) = H::mcp();
    h.take_log();
    res.host = "me@b".into();
    h.edit(&res);
    h.input(Input::RemoveConfirmed(res.id.clone()));
    h.pump();
    assert_eq!(h.take_log(), [stop_log(&res), drop_log(&res)]);
}

#[test]
fn changing_the_kind_stops_and_coming_back_waits_for_the_stop() {
    let (mut h, res) = H::mcp();
    h.take_log();
    let mut other = local("/x");
    other.id = res.id.clone();
    h.backend.set_view(&res.id, tree_view());
    let u = h.edit(&other);
    assert_eq!(u.mcp_panel, None, "まだ何も出していない");
    assert!(h.app.mcp_panel().is_none());
    assert_eq!(h.take_log(), [drop_log(&res)]);
    // 停止の前に MCP に戻す。
    h.edit(&res);
    assert_eq!(h.take_log(), [drop_log(&res)]);
    h.pump();
    assert_eq!(h.take_log(), [stop_log(&res), setup_log(&res, 2)]);
}

#[test]
fn quit_does_not_restart_after_a_pending_stop() {
    let (mut h, mut res) = H::mcp();
    res.host = "me@b".into();
    h.edit(&res);
    h.take_log();
    h.input(Input::Quit {
        geometry: String::new(),
        sash: -1,
        position: None,
    });
    h.pump();
    assert!(!h.take_log().iter().any(|l| l.starts_with("start_mcp")));
}

#[test]
fn settings_for_opening_are_passed_to_mcp() {
    let mut h = H::new(vec![]);
    h.input(Input::MemoCommand("ed".into()));
    h.input(Input::Command(Command::ToggleMarkdownLineNumbers));
    h.input(Input::Command(Command::SetMarkdownHtml("text".into())));
    assert_eq!(h.take_log(), ["mcp_options:ed"; 3]);
}

#[test]
fn needs_action_asks_then_restarts() {
    let (mut h, res) = H::mcp();
    h.take_log();
    h.mcp_state(&res, 1, need_password());
    assert_eq!(h.secondary(&res), "MCP: 操作待ち");
    let Some(Request::AskPassword { prompt, .. }) = h.requests.last() else {
        panic!("パスワードを尋ねていない");
    };
    assert!(prompt.contains("MCP のリソース「m」") && prompt.contains("me@host"));
    let ask = h.take_asks()[0];
    assert!(h.app.is_ask_pending(ask));
    h.input(Input::Password {
        ask,
        password: Some("pw".into()),
    });
    assert_eq!(
        h.take_log(),
        [format!("password:{}:pw", res.id), start_log(&res, 2)]
    );
    assert!(!h.app.is_ask_pending(ask));

    let key = Interaction::UnknownHostKey {
        host: "host".into(),
        key_type: "ssh-ed25519".into(),
        fingerprint: "SHA256:x".into(),
    };
    h.mcp_state(&res, 2, McpState::NeedsAction(key));
    let ask = h.take_asks()[0];
    h.input(Input::HostKey { ask, accept: true });
    assert_eq!(
        h.take_log(),
        [format!("hostkey:{}:SHA256:x", res.id), start_log(&res, 3)]
    );
}

#[test]
fn cancelled_dialog_leaves_it_waiting_until_reconnect() {
    let (mut h, res) = H::mcp();
    h.select_res(&res);
    h.mcp_state(&res, 1, need_password());
    let ask = h.take_asks()[0];
    h.take_log();
    h.input(Input::Password {
        ask,
        password: None,
    });
    assert!(h.take_log().is_empty());
    assert_eq!(h.panel().status, McpStatus::NeedsAction);
    h.input(Input::Command(Command::Reconnect));
    h.mcp_state(&res, 2, need_password());
    assert_eq!(h.take_asks().len(), 1);
}

#[test]
fn answers_after_edit_or_delete_are_discarded() {
    for delete in [false, true] {
        let (mut h, mut res) = H::mcp();
        h.mcp_state(&res, 1, need_password());
        let ask = h.take_asks()[0];
        if delete {
            h.input(Input::RemoveConfirmed(res.id.clone()));
        } else {
            res.path = "/srv".into();
            h.edit(&res);
        }
        assert!(!h.app.is_ask_pending(ask));
        h.take_log();
        h.input(Input::Password {
            ask,
            password: Some("pw".into()),
        });
        assert!(h.take_log().is_empty());
    }
}

#[test]
fn dialogs_are_not_stacked_for_one_resource() {
    let (mut h, res) = H::mcp();
    h.take_log();
    let interaction = McpEvent::Interaction(Interaction::NeedPassword { retry: false });
    h.event(&res, 1, interaction.clone());
    h.event(&res, 1, interaction);
    // 答えを覚えるだけの問い合わせの間に、待ち受けにも要ると分かった。
    h.mcp_state(&res, 1, need_password());
    let asks = h.take_asks();
    assert_eq!(asks.len(), 1);
    h.input(Input::Password {
        ask: asks[0],
        password: Some("pw".into()),
    });
    assert_eq!(
        h.take_log(),
        [format!("password:{}:pw", res.id), start_log(&res, 2)]
    );
}

#[test]
fn interaction_while_opening_stores_the_answer_without_restart() {
    let (mut h, res) = H::mcp();
    h.mcp_state(&res, 1, McpState::Listening { port: 1 });
    h.take_log();
    h.event(
        &res,
        1,
        McpEvent::Interaction(Interaction::NeedPassword { retry: false }),
    );
    let ask = h.take_asks()[0];
    h.input(Input::Password {
        ask,
        password: Some("pw".into()),
    });
    assert_eq!(h.take_log(), [format!("password:{}:pw", res.id)]);
    assert_eq!(h.secondary(&res), "MCP: 待ち受け中");
    assert!(h.app.status().text.contains("もう一度頼んで"));
}

#[test]
fn open_results_go_to_the_status_bar_without_dialogs() {
    let (mut h, res) = H::mcp();
    h.event(
        &res,
        1,
        McpEvent::Opened {
            name: "a.md".into(),
            how: OpenedWith::Browser,
        },
    );
    assert_eq!(h.app.status().text, OpenedWith::Browser.status_text("a.md"));
    assert!(!h.app.status().error);
    for event in [
        McpEvent::Refused("開けない種類です: /a.exe".into()),
        McpEvent::Failed("開けませんでした: /b\n詳細".into()),
    ] {
        h.event(&res, 1, event);
        assert!(h.app.status().error && !h.app.status().text.contains('\n'));
    }
    assert!(h.requests.is_empty() && h.jobs.is_empty());
}

/// 準備の結果を届ける。
fn setup_failed(why: &str) -> McpEvent {
    McpEvent::Setup(Err(why.to_owned()))
}

#[test]
fn setup_is_requested_until_its_result_arrives() {
    let mut h = H::new(vec![]);
    let res = mcp_res();
    h.input(Input::ResourceAdded(res.clone()));
    h.take_log();
    h.mcp_state(&res, 1, McpState::Preparing);
    assert_eq!(h.secondary(&res), "MCP: 準備中");
    assert!(h.panel().guide.contains("置いています"));
    // 操作待ち、切断、エラーの後の始め直しでも、準備する。
    h.mcp_state(&res, 1, need_password());
    let ask = h.take_asks()[0];
    h.input(Input::Password {
        ask,
        password: Some("pw".into()),
    });
    assert_eq!(h.take_log()[1..], [setup_log(&res, 2)]);
    for (seq, state) in [
        McpState::Disconnected {
            reason: "x".into(),
            port: None,
        },
        McpState::Error { reason: "x".into() },
    ]
    .into_iter()
    .enumerate()
    {
        let seq = seq as u64 + 2;
        h.mcp_state(&res, seq, state);
        h.input(Input::Command(Command::Reconnect));
        assert_eq!(h.take_log(), [setup_log(&res, seq + 1)]);
    }
    // 古い知らせは捨てる。
    let u = h.event(&res, 3, McpEvent::Setup(Ok(())));
    assert!(u.status.is_none());
    h.input(Input::Command(Command::Reconnect));
    assert_eq!(h.take_log(), [setup_log(&res, 5)]);

    let u = h.event(&res, 5, McpEvent::Setup(Ok(())));
    assert!(u.requests.is_empty() && u.jobs.is_empty());
    assert_eq!(h.app.status().text, "m: rv を置きました");
    assert!(!h.app.status().error);
    h.mcp_state(&res, 5, McpState::Listening { port: 1 });
    h.input(Input::Command(Command::Reconnect));
    assert_eq!(h.take_log(), [start_log(&res, 6)]);
}

#[test]
fn setup_failure_is_shown_and_reconnect_tries_again() {
    let (mut h, res) = H::mcp();
    h.take_log();
    h.select_res(&res);
    // 準備を頼んでいなくても、準備待ちの「再接続」は準備する。
    h.mcp_state(
        &res,
        1,
        McpState::Waiting {
            reason: "rv の設定がありません: /d".into(),
        },
    );
    h.input(Input::Command(Command::Reconnect));
    assert_eq!(h.take_log(), [setup_log(&res, 2)]);

    let u = h.event(&res, 2, setup_failed("別の rv があります\n詳細"));
    assert!(u.requests.is_empty() && u.jobs.is_empty());
    assert_eq!(h.app.status().text, "m: 別の rv があります");
    assert!(h.app.status().error);
    let failed = "準備に失敗しました: 別の rv があります\n詳細";
    assert_eq!(u.mcp_panel.unwrap().unwrap().reason, failed);

    h.mcp_state(&res, 2, McpState::Listening { port: 1 });
    assert_eq!(h.panel().reason, failed);
    assert!(h.panel().guide.contains("もう一度置きます"));
    h.mcp_state(
        &res,
        2,
        McpState::Waiting {
            reason: "場所".into(),
        },
    );
    assert_eq!(h.panel().reason, format!("{failed}\n場所"));

    // 名前とフォルダの変更では、理由を保ち、準備しない。
    let mut edited = res.clone();
    edited.name = "n".into();
    h.edit(&edited);
    edited.path = "/srv".into();
    h.edit(&edited);
    assert_eq!(h.take_log(), [start_log(&res, 3)]);
    assert_eq!(h.panel().reason, failed);

    // 待ち受け中でも、失敗の後の F5 は準備する。始めたら理由を消す。
    h.mcp_state(&res, 3, McpState::Listening { port: 1 });
    h.key(KeyCode::F5);
    assert_eq!(h.take_log(), [setup_log(&res, 4)]);
    assert!(h.panel().reason.is_empty());
}

#[test]
fn folder_edit_and_startup_keep_the_setup_mark_as_it_is() {
    let (mut h, mut res) = H::mcp();
    assert_eq!(h.take_log(), [start_log(&res, 1)]);
    res.path = "/srv".into();
    h.edit(&res);
    assert_eq!(h.take_log(), [start_log(&res, 2)]);

    let mut h = H::new(vec![]);
    h.input(Input::ResourceAdded(res.clone()));
    h.take_log();
    res.name = "n".into();
    h.edit(&res);
    res.path = "~".into();
    h.edit(&res);
    assert_eq!(h.take_log(), [setup_log(&res, 2)]);
}

#[test]
fn delete_or_kind_change_during_setup_forgets_it() {
    for delete in [false, true] {
        let mut h = H::new(vec![]);
        let res = mcp_res();
        h.input(Input::ResourceAdded(res.clone()));
        h.mcp_state(&res, 1, McpState::Preparing);
        if delete {
            h.input(Input::RemoveConfirmed(res.id.clone()));
        } else {
            let mut other = local("/x");
            other.id = res.id.clone();
            h.backend.set_view(&res.id, tree_view());
            h.edit(&other);
        }
        h.pump();
        let status = h.app.status().clone();
        let u = h.event(&res, 1, setup_failed("x"));
        assert!(u.status.is_none() && u.mcp_panel.is_none());
        assert_eq!(h.app.status(), &status);
    }
}
