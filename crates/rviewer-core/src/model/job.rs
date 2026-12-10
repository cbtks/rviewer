//! 別スレッドで実行する仕事と、その実行に使うバックエンド。
//!
//! モデルは仕事を [`Job`] (値) として返すだけで、実行しない。呼び出し側 (UI 層は別スレッド、
//! テストは同期の実行器) が `job.run()` で実行し、結果の [`JobResult`] を `Input::JobDone` で
//! モデルに戻す。世代番号 (古い結果を捨てる) はモデルが持つので、実行する側は気にしなくてよい。

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;

use crate::backends::{self, Entry, View};
use crate::config::Resource;
use crate::gitrepo::Repo;
use crate::opener::{self, Launcher, OpenOptions, OpenedWith, SystemLauncher};
use crate::osdep::{self, Env, Os};
use crate::proc::{BackendError, Failure};
use crate::remote::hub;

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
    /// ファイルをキャッシュに取り寄せ、種類に応じて開く。`options.base_dir` は呼ばれる側で決める。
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
    /// すべての接続を閉じる (終了のとき)。
    fn close_all(&self);
}

/// 実際の `Backend`。
pub struct SystemBackend {
    os: Os,
    env: Env,
    launcher: Arc<dyn Launcher + Send + Sync>,
}

impl SystemBackend {
    /// 実行中のプロセスの OS と環境で、実際に起動する。
    pub fn new() -> Self {
        SystemBackend {
            os: Os::current(),
            env: Env::from_process(),
            launcher: Arc::new(SystemLauncher::new()),
        }
    }

    /// OS、環境、起動の部分を指定する (テスト用)。
    pub fn with(os: Os, env: Env, launcher: Arc<dyn Launcher + Send + Sync>) -> Self {
        SystemBackend { os, env, launcher }
    }

    fn repo(&self, url: &str) -> Repo {
        Repo::new(url, &osdep::cache_dir(self.os, &self.env))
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
            res, branch, self.os, &self.env,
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
        let path: PathBuf = view.fetch(rel)?;
        let mut options = options.clone();
        options.base_dir = view.local_dir(crate::model::files::parent_dir(rel));
        Ok(opener::open_file_in(
            self.os,
            &self.env,
            self.launcher.as_ref(),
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

    fn close_all(&self) {
        hub::close_all();
    }
}
