//! 別スレッドで実行する仕事と、その実行に使うバックエンド。
//!
//! モデルは仕事を [`Job`] (値) として返すだけで、実行しない。呼び出し側 (UI 層は別スレッド、
//! テストは同期の実行器) が `job.run()` で実行し、結果の [`JobResult`] を `Input::JobDone` で
//! モデルに戻す。世代番号 (古い結果を捨てる) はモデルが持つので、実行する側は気にしなくてよい。

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use crate::backends::{self, Entry, SshLibView, View};
use crate::config::Resource;
use crate::gitrepo::Repo;
use crate::mcp::{McpService, McpSink};
use crate::opener::{self, Launcher, OpenOptions, OpenedWith, SystemLauncher};
use crate::osdep::{self, Env, Os};
use crate::proc::{BackendError, Failure};
use crate::remote::RemoteOptions;
use crate::remote::hub::{self, Hub};

/// 仕事の番号。結果を仕事に結び付ける。
pub type JobId = u64;

/// 仕事が返す値。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobOutput {
    /// フォルダの中身。
    Entries(Vec<Entry>),
    /// git のブランチ名の一覧。
    Branches(Vec<String>),
    /// 何を開いたか。
    Opened(OpenedWith),
    /// 値の無い仕事 (git の取り直し)。
    Done,
}

type Work = Arc<dyn Fn() -> Result<JobOutput, Failure> + Send + Sync>;

/// 別スレッドで実行する仕事。`Clone` できる (パスワードの入力のあと、同じ仕事をやり直すため)。
#[derive(Clone)]
pub struct Job {
    pub id: JobId,
    work: Work,
}

/// 仕事の結果。`Input::JobDone` でモデルに戻す。
#[derive(Debug, Clone)]
pub struct JobResult {
    pub id: JobId,
    pub outcome: Result<JobOutput, Failure>,
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Job({})", self.id)
    }
}

fn panic_text(p: Box<dyn Any + Send>) -> String {
    match p.downcast::<String>() {
        Ok(s) => *s,
        Err(p) => p
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .unwrap_or_else(|| "不明なエラー".to_owned()),
    }
}

impl Job {
    pub(crate) fn new(id: JobId, work: Work) -> Self {
        Job { id, work }
    }

    /// 仕事を実行して結果を返す。別スレッドで呼ぶ。panic は内部エラーの失敗にする。
    pub fn run(&self) -> JobResult {
        let outcome = catch_unwind(AssertUnwindSafe(|| (self.work)()))
            .unwrap_or_else(|p| Err(BackendError(format!("内部エラー: {}", panic_text(p))).into()));
        JobResult {
            id: self.id,
            outcome,
        }
    }
}

pub(crate) fn panic_message(p: Box<dyn Any + Send>) -> String {
    panic_text(p)
}

/// モデルが仕事の中で使う、外の世界 (View の作成、git、ファイルを開く、SSH のパスワードなど)。
/// テストでは差し替えて、偽の View や失敗を注入する。
pub trait Backend: Send + Sync {
    /// リソース (git ならブランチ) の View。作るだけで、接続や clone はしない。
    fn make_view(&self, res: &Resource, branch: &str) -> Result<Arc<dyn View>, BackendError>;
    /// git のブランチ名の一覧 (ls-remote)。
    fn branches(&self, url: &str) -> Result<Vec<String>, BackendError>;
    /// git の取得済みの印を捨てて、ブランチを取り直す (F5)。
    fn refresh_git(&self, url: &str, branch: &str) -> Result<(), BackendError>;
    /// ファイルをキャッシュに取り寄せ、種類に応じて開く。SSH のテキストは、xmemo が対応していれば、
    /// 取り寄せずに場所を渡す。`options.base_dir` は呼ばれる側で決める。
    fn open_file(
        &self,
        view: &dyn View,
        rel: &str,
        options: &OpenOptions,
    ) -> Result<OpenedWith, Failure>;
    /// `Interaction::NeedPassword` の答え。
    fn set_password(&self, res_id: &str, password: &str);
    /// `Interaction::UnknownHostKey` の答え (了承)。
    fn accept_host_key(&self, res_id: &str, fingerprint: &str);
    /// リソースの SSH の接続とパスワードを捨てる (編集・削除のとき)。
    fn drop_resource(&self, res_id: &str);
    /// MCP のリソースの待ち受けを始める (動いていれば始め直す)。待たない。状態と結果は `sink` に
    /// `seq` を付けて知らせる ([`McpSink`] は別のスレッドから呼ばれる)。`setup` なら、先に準備
    /// (`rv` の配置と `rv --init`) をする。
    fn start_mcp(
        &self,
        res: &Resource,
        seq: u64,
        setup: bool,
        options: &OpenOptions,
        sink: McpSink,
    );
    /// 待ち受けを止め、ポートが空くまで待つ (最大 3 秒)。戻った後は、そのリソースの知らせは来ない。
    fn stop_mcp(&self, res_id: &str);
    /// MCP から開くときの設定 (`memo_command` と Markdown)。全部のリソースで共通。
    fn set_mcp_options(&self, options: &OpenOptions);
    /// MCP の待ち受けを止め、すべての接続を閉じる (終了のとき)。
    fn close_all(&self);
}

/// テキストを開くコマンドが、引数の `/ssh:` に対応しているかの判定。調べるのは 1 回だけ。
struct SshProbe {
    /// 調べたコマンド (`memo_command`)。開くときのコマンドが違えば、対応していないとみなす。
    memo_command: String,
    probe: Box<dyn Fn() -> bool + Send + Sync>,
    result: OnceLock<bool>,
}

impl SshProbe {
    /// 判定の結果。まだ調べていなければ調べる。ほかのスレッドが調べている間は、終わるのを待つ。
    fn supported(&self) -> bool {
        *self.result.get_or_init(|| (self.probe)())
    }
}

/// ファイルを開くのに使う、外の世界。窓 (`SystemBackend`) と MCP (`mcp::open`) が同じものを使う。
/// 別スレッドに渡せるように、複製できる。
#[derive(Clone)]
pub struct OpenContext {
    pub(crate) os: Os,
    pub(crate) env: Env,
    pub(crate) launcher: Arc<dyn Launcher + Send + Sync>,
    /// 無ければ、SSH の場所は渡さない。
    ssh_probe: Option<Arc<SshProbe>>,
    /// MCP の SSH の接続に使うオプションと `Hub` (テストで差し替える)。
    remote: Option<(RemoteOptions, Arc<Hub>)>,
}

impl OpenContext {
    /// MCP の SSH の接続に使うオプションと `Hub` を指定する (テスト用)。
    pub fn with_remote(mut self, options: RemoteOptions, hub: Arc<Hub>) -> Self {
        self.remote = Some((options, hub));
        self
    }

    /// MCP のリソースの接続先を読む View。`RVIEWER_SSH` に関係なく、ライブラリ版を使う。
    pub(crate) fn mcp_view(&self, res: &Resource) -> SshLibView {
        match &self.remote {
            Some((opts, hub)) => SshLibView::with_hub(
                res,
                osdep::cache_dir(self.os, &self.env),
                opts.clone(),
                hub.clone(),
            ),
            None => SshLibView::new(res, self.os, &self.env),
        }
    }

    /// SSH のテキストを、取り寄せずに場所 (`/ssh:...`) で xmemo に渡す。
    /// 渡さないもの (写しを開くもの) は None。通信の要らない条件から先に確かめる。
    pub(crate) fn open_location(
        &self,
        view: &dyn View,
        rel: &str,
        options: &OpenOptions,
    ) -> Result<Option<OpenedWith>, Failure> {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let by_name = opener::text_by_name(name);
        if opener::is_markdown(name) || by_name == Some(false) {
            return Ok(None);
        }
        let supported = self
            .ssh_probe
            .as_ref()
            .is_some_and(|p| p.memo_command == options.memo_command && p.supported());
        if !supported {
            return Ok(None);
        }
        // コマンドが無いのに、通信しない。
        let cmd = opener::split_memo_command(self.os, &options.memo_command)?;
        if !self.launcher.command_exists(&cmd[0]) {
            return Ok(None);
        }
        let Some(location) = view.remote_location(rel)? else {
            return Ok(None);
        };
        if by_name.is_none() && !opener::looks_like_text(&view.read_head(rel, opener::SNIFF_LEN)?) {
            return Ok(None);
        }
        Ok(opener::send_location_to_memo(
            self.os,
            self.launcher.as_ref(),
            &location,
            &options.memo_command,
        )?)
    }
}

/// 実際の `Backend`。
pub struct SystemBackend {
    ctx: OpenContext,
    /// 最初に使うときに作る (`with_ssh_probe` の後の `ctx` を渡すため)。
    mcp: OnceLock<McpService>,
}

impl SystemBackend {
    /// 実行中のプロセスの OS と環境で、実際に起動する。
    pub fn new() -> Self {
        Self::with(
            Os::current(),
            Env::from_process(),
            Arc::new(SystemLauncher::new()),
        )
    }

    /// OS、環境、起動の部分を指定する (テスト用)。
    pub fn with(os: Os, env: Env, launcher: Arc<dyn Launcher + Send + Sync>) -> Self {
        SystemBackend {
            ctx: OpenContext {
                os,
                env,
                launcher,
                ssh_probe: None,
                remote: None,
            },
            mcp: OnceLock::new(),
        }
    }

    /// `memo_command` が `/ssh:` に対応しているかを調べる関数を設定する (`xmemo::supports_ssh`)。
    pub fn with_ssh_probe(
        mut self,
        memo_command: impl Into<String>,
        probe: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        self.ctx.ssh_probe = Some(Arc::new(SshProbe {
            memo_command: memo_command.into(),
            probe: Box::new(probe),
            result: OnceLock::new(),
        }));
        self
    }

    /// MCP の開く処理に渡すもの。xmemo の判定の結果は共有する。
    pub fn open_context(&self) -> OpenContext {
        self.ctx.clone()
    }

    /// 判定を別スレッドで始める (起動を待たせない)。
    pub fn start_ssh_probe(&self) {
        let Some(probe) = self.ctx.ssh_probe.clone() else {
            return;
        };
        // スレッドを作れなければ、最初に開くときに調べる。
        let _ = std::thread::Builder::new().spawn(move || {
            probe.supported();
        });
    }

    fn mcp(&self) -> &McpService {
        self.mcp.get_or_init(|| McpService::new(self.ctx.clone()))
    }

    fn repo(&self, url: &str) -> Repo {
        Repo::new(url, &osdep::cache_dir(self.ctx.os, &self.ctx.env))
    }
}

impl Default for SystemBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl Backend for SystemBackend {
    fn make_view(&self, res: &Resource, branch: &str) -> Result<Arc<dyn View>, BackendError> {
        Ok(Arc::from(backends::make_view(
            res,
            branch,
            self.ctx.os,
            &self.ctx.env,
        )?))
    }

    fn branches(&self, url: &str) -> Result<Vec<String>, BackendError> {
        self.repo(url).branches()
    }

    fn refresh_git(&self, url: &str, branch: &str) -> Result<(), BackendError> {
        let repo = self.repo(url);
        repo.invalidate();
        repo.ensure_branch(branch, true)
    }

    fn open_file(
        &self,
        view: &dyn View,
        rel: &str,
        options: &OpenOptions,
    ) -> Result<OpenedWith, Failure> {
        if let Some(how) = self.ctx.open_location(view, rel, options)? {
            return Ok(how);
        }
        let path: PathBuf = view.fetch(rel)?;
        let mut options = options.clone();
        options.base_dir = view.local_dir(crate::model::files::parent_dir(rel));
        Ok(opener::open_file_in(
            self.ctx.os,
            &self.ctx.env,
            self.ctx.launcher.as_ref(),
            &path,
            &options,
        )?)
    }

    fn set_password(&self, res_id: &str, password: &str) {
        hub::set_password(res_id, password);
    }

    fn accept_host_key(&self, res_id: &str, fingerprint: &str) {
        hub::accept_host_key(res_id, fingerprint);
    }

    fn drop_resource(&self, res_id: &str) {
        hub::drop_resource(res_id);
    }

    fn start_mcp(
        &self,
        res: &Resource,
        seq: u64,
        setup: bool,
        options: &OpenOptions,
        sink: McpSink,
    ) {
        let mcp = self.mcp();
        mcp.set_options(options.clone());
        mcp.start(res.clone(), seq, setup, sink);
    }

    fn stop_mcp(&self, res_id: &str) {
        if let Some(mcp) = self.mcp.get() {
            mcp.stop(res_id);
        }
    }

    fn set_mcp_options(&self, options: &OpenOptions) {
        self.mcp().set_options(options.clone());
    }

    fn close_all(&self) {
        // SSH を閉じる前に、転送を使う待ち受けを止める。
        if let Some(mcp) = self.mcp.get() {
            mcp.stop_all();
        }
        hub::close_all();
    }
}
