//! git リポジトリ (https / ssh、GitHub / GitLab ほか) を `git` コマンドで読む。
//!
//! 作業ツリーは作らない。キャッシュに blob を遅延取得する bare clone
//! (`git clone --bare --filter=blob:none`) を置き、フォルダの一覧は `git ls-tree`、
//! ファイルの中身は `git cat-file` で取り出す。中身は開いたファイルの分だけ取り寄せられる。
//!
//! 認証は git に任せる (ssh は鍵 / ssh-agent、https は credential helper)。
//! GUI から呼ぶので、端末でのパスワード入力は禁止しておく (`GIT_TERMINAL_PROMPT=0` など)。
//! 移植元は xviewer の `xviewer/gitrepo.py`。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use sha1::{Digest, Sha1};

use crate::proc::{self, BackendError};

/// clone に許す時間。
const CLONE_TIMEOUT: Duration = Duration::from_secs(600);

/// URL の読み取り結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlInfo {
    /// `https` / `http` / `ssh` / `git` / `file` / `local` など。
    pub protocol: String,
    /// 例 `github.com`。ローカルなら空。
    pub host: String,
    /// `GitHub` / `GitLab` / `git`。
    pub service: String,
    /// 例 `owner/repo`。
    pub path: String,
}

impl UrlInfo {
    /// 一覧に出す表示。例 `GitHub/https`。
    pub fn label(&self) -> String {
        format!("{}/{}", self.service, self.protocol)
    }
}

/// `scheme://` で始まるなら、その位置までの長さ (`://` を含む)。
fn scheme_len(url: &str) -> Option<usize> {
    let mut chars = url.char_indices();
    let (_, first) = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    for (i, c) in chars {
        if c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-') {
            continue;
        }
        return url[i..].starts_with("://").then_some(i + 3);
    }
    None
}

/// `u@host:path` / `host:path` の scp 形式を (host, path) に分ける。
fn parse_scp(url: &str) -> Option<(&str, &str)> {
    fn host_path(s: &str) -> Option<(&str, &str)> {
        let colon = s.find(':')?;
        let host = &s[..colon];
        (!host.is_empty() && !host.contains('/')).then(|| (host, &s[colon + 1..]))
    }
    if let Some(at) = url.find('@')
        && let user = &url[..at]
        && !user.is_empty()
        && !user.contains('/')
        && let Some(r) = host_path(&url[at + 1..])
    {
        return Some(r);
    }
    host_path(url)
}

/// `[A-Za-z]:\` / `[A-Za-z]:/` で始まる (Windows のドライブ)。
fn is_drive_path(url: &str) -> bool {
    let b = url.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

/// git の URL / パスを読む。
pub fn parse_url(url: &str) -> UrlInfo {
    let url = url.trim();
    let (protocol, host, path): (String, String, String) = if let Some(n) = scheme_len(url) {
        let scheme = url[..n - 3].to_ascii_lowercase();
        let rest = &url[n..];
        let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..auth_end];
        let after = &rest[auth_end..];
        let path = &after[..after.find(['?', '#']).unwrap_or(after.len())];
        let hostport = authority.rsplit('@').next().unwrap_or("");
        let host = if let Some(inner) = hostport.strip_prefix('[') {
            inner.split(']').next().unwrap_or("")
        } else {
            hostport.split(':').next().unwrap_or("")
        };
        let protocol = if scheme == "git+ssh" || scheme == "ssh+git" {
            "ssh".to_owned()
        } else {
            scheme
        };
        (protocol, host.to_ascii_lowercase(), path.to_owned())
    } else if let Some((h, p)) = parse_scp(url).filter(|_| !is_drive_path(url)) {
        ("ssh".to_owned(), h.to_owned(), p.to_owned())
    } else {
        ("local".to_owned(), String::new(), url.to_owned())
    };
    let mut path = path.trim_matches('/');
    if let Some(p) = path.strip_suffix(".git") {
        path = p;
    }
    let h = host.to_lowercase();
    let service = if h.contains("github") {
        "GitHub"
    } else if h.contains("gitlab") {
        "GitLab"
    } else {
        "git"
    };
    UrlInfo {
        protocol,
        host,
        service: service.to_owned(),
        path: path.to_owned(),
    }
}

/// URL の最後の名前 (キャッシュのフォルダ名と表示名に使う)。
pub fn repo_name(url: &str) -> String {
    let info = parse_url(url);
    let p = info.path.replace('\\', "/");
    let last = p.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    if last.is_empty() { url } else { last }.to_owned()
}

/// キャッシュのフォルダ名に使う、リポジトリの名前の長さの上限 (UTF-16)。
///
/// Windows の git は 259 文字を超えるパスを扱えない。clone は `<フォルダ名>.part` の下に
/// `objects/pack/pack-<40 桁>.promisor` (区切りを含めて 68 文字) を作るので、フォルダは 191 文字まで。
/// パッケージ版 (MSIX) では `git\` までが 116 文字ほど (利用者のフォルダ名が 20 文字のとき) で、
/// ハッシュの 17 文字と `.part` の 5 文字を引いた残りの 53 文字に、余裕を見た値。
const MAX_CACHE_NAME: usize = 48;

/// `repo_name` の値を、キャッシュのフォルダ名に使える形にする。制御文字と、Windows のファイル名に
/// 使えない文字 (パスの区切りを含む) を `_` に置き換え、
/// 先頭から `MAX_CACHE_NAME` までに切る。どちらの OS でも同じ。
fn cache_name(name: &str) -> String {
    let mut len = 0;
    name.chars()
        .take_while(|c| {
            len += c.len_utf16();
            len <= MAX_CACHE_NAME
        })
        .map(|c| match c {
            '\\' | '/' | ':' | '<' | '>' | '"' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect()
}

/// `base` (親の環境) に、端末で入力させないための設定を足した環境変数。
/// `GIT_SSH_COMMAND` が設定済みならそれを尊重する (空文字も設定済みとして扱う)。
pub fn git_env_from(base: impl IntoIterator<Item = (String, String)>) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = base.into_iter().collect();
    env.insert("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned());
    env.insert("GCM_INTERACTIVE".to_owned(), "never".to_owned());
    env.insert("LC_ALL".to_owned(), "C".to_owned());
    // ssh もパスワードを聞かずに失敗させる。
    env.entry("GIT_SSH_COMMAND".to_owned())
        .or_insert_with(|| "ssh -o BatchMode=yes -o ConnectTimeout=15".to_owned());
    env
}

/// 親プロセスの環境を引き継いだ `git_env_from`。
pub fn git_env() -> HashMap<String, String> {
    git_env_from(std::env::vars())
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// リポジトリのディレクトリごとのロック。
fn lock_for(dir: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let locks = LOCKS.get_or_init(Default::default);
    lock(locks).entry(dir.to_path_buf()).or_default().clone()
}

/// このプロセスで取得 (fetch) 済みの (キャッシュの場所, ブランチ名)。
fn fetched() -> &'static Mutex<HashSet<(PathBuf, String)>> {
    static FETCHED: OnceLock<Mutex<HashSet<(PathBuf, String)>>> = OnceLock::new();
    FETCHED.get_or_init(Default::default)
}

/// 1 つの git リポジトリのキャッシュ (bare clone)。
#[derive(Debug, Clone)]
pub struct Repo {
    pub url: String,
    /// `<cache>/git/<repo名>-<sha1(url) の先頭 16 桁>`。repo 名の中の、フォルダ名に使えない文字は
    /// `_` に置き換え、長さは `MAX_CACHE_NAME` までに切る。
    /// それで同じ名前になっても、元の URL のハッシュで別のフォルダになる。
    pub dir: PathBuf,
}

impl Repo {
    /// `cache` は `osdep::cache_dir` の値。
    pub fn new(url: &str, cache: &Path) -> Self {
        let url = url.trim().to_owned();
        let digest = Sha1::digest(url.as_bytes());
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let name = cache_name(&repo_name(&url));
        let dir = cache.join("git").join(format!("{name}-{}", &hex[..16]));
        Repo { url, dir }
    }

    fn git(
        &self,
        args: &[&str],
        with_dir: bool,
        timeout: Duration,
    ) -> Result<Vec<u8>, BackendError> {
        let mut cmd: Vec<String> = vec!["git".to_owned()];
        if with_dir {
            cmd.push("--git-dir".to_owned());
            cmd.push(self.dir.to_string_lossy().into_owned());
        }
        cmd.extend(args.iter().map(|s| (*s).to_owned()));
        proc::run(&cmd, Some(&git_env()), timeout)
    }

    // ---- ブランチ一覧 (clone 不要) ----

    /// ブランチ名の一覧。main と master が先頭、残りは小文字の辞書順。
    pub fn branches(&self) -> Result<Vec<String>, BackendError> {
        let out = self.git(
            &["ls-remote", "--heads", "--", &self.url],
            false,
            proc::TIMEOUT,
        )?;
        let text = String::from_utf8_lossy(&out);
        let mut names: Vec<String> = text
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .filter_map(|(_, r)| r.strip_prefix("refs/heads/"))
            .map(str::to_owned)
            .collect();
        names.sort_by_key(|s| (s != "main" && s != "master", s.to_lowercase()));
        Ok(names)
    }

    /// リモートの既定のブランチ。取れなければ空。
    pub fn default_branch(&self) -> String {
        let Ok(out) = self.git(
            &["ls-remote", "--symref", "--", &self.url, "HEAD"],
            false,
            proc::TIMEOUT,
        ) else {
            return String::new();
        };
        let text = String::from_utf8_lossy(&out);
        text.lines()
            .find_map(|l| l.strip_prefix("ref: refs/heads/"))
            .map(|r| r.split('\t').next().unwrap_or("").to_owned())
            .unwrap_or_default()
    }

    // ---- clone / fetch ----

    fn ensure_clone(&self) -> Result<(), BackendError> {
        if self.dir.join("HEAD").exists() {
            return Ok(());
        }
        let err = |e: std::io::Error| BackendError(format!("{}: {e}", self.dir.display()));
        if self.dir.exists() {
            // 前回の clone が途中で失敗した残り。
            let _ = fs::remove_dir_all(&self.dir);
        }
        if let Some(parent) = self.dir.parent() {
            fs::create_dir_all(parent).map_err(err)?;
        }
        let mut name = self.dir.file_name().unwrap_or_default().to_os_string();
        name.push(".part");
        let tmp = self.dir.with_file_name(name);
        let _ = fs::remove_dir_all(&tmp);
        let cmd = [
            "git",
            "clone",
            "--bare",
            "--filter=blob:none",
            "--no-tags",
            "--",
            &self.url,
            &tmp.to_string_lossy(),
        ];
        if let Err(e) = proc::run(&cmd, Some(&git_env()), CLONE_TIMEOUT) {
            let _ = fs::remove_dir_all(&tmp);
            return Err(e);
        }
        fs::rename(&tmp, &self.dir).map_err(|e| {
            let _ = fs::remove_dir_all(&tmp);
            err(e)
        })
    }

    /// ブランチのツリーを読めるようにする。プロセスで (dir, branch) ごとに 1 度だけ fetch する。
    /// `refresh` なら取り直す。
    pub fn ensure_branch(&self, branch: &str, refresh: bool) -> Result<(), BackendError> {
        let key = (self.dir.clone(), branch.to_owned());
        let dir_lock = lock_for(&self.dir);
        let _guard = lock(&dir_lock);
        if !refresh && lock(fetched()).contains(&key) && self.dir.join("HEAD").exists() {
            return Ok(());
        }
        self.ensure_clone()?;
        let spec = format!("+refs/heads/{branch}:refs/heads/{branch}");
        self.git(
            &[
                "fetch",
                "--filter=blob:none",
                "--no-tags",
                "--prune",
                "origin",
                &spec,
            ],
            true,
            proc::TIMEOUT,
        )?;
        lock(fetched()).insert(key);
        Ok(())
    }

    /// 取得済みの印を消す。次の `ensure_branch` で fetch し直す。
    pub fn invalidate(&self) {
        let dir_lock = lock_for(&self.dir);
        let _guard = lock(&dir_lock);
        lock(fetched()).retain(|(d, _)| d != &self.dir);
    }

    // ---- 読み出し ----

    /// (種類, 名前) の一覧。種類は `tree` / `blob` / `commit`。
    pub fn ls_tree(&self, branch: &str, rel: &str) -> Result<Vec<(String, String)>, BackendError> {
        self.ensure_branch(branch, false)?;
        let refname = format!("refs/heads/{branch}");
        let dir_arg = format!("{rel}/");
        let mut args = vec!["ls-tree", "-z", refname.as_str()];
        if !rel.is_empty() {
            args.push("--");
            args.push(&dir_arg);
        }
        let out = self.git(&args, true, proc::TIMEOUT)?;
        let mut result = Vec::new();
        for rec in out.split(|b| *b == 0).filter(|r| !r.is_empty()) {
            let Some(tab) = rec.iter().position(|b| *b == b'\t') else {
                continue;
            };
            let meta = String::from_utf8_lossy(&rec[..tab]);
            let fields: Vec<&str> = meta.split_whitespace().collect();
            if fields.len() < 3 {
                continue;
            }
            let path = String::from_utf8_lossy(&rec[tab + 1..]);
            let name = path.rsplit('/').next().unwrap_or("").to_owned();
            result.push((fields[1].to_owned(), name));
        }
        Ok(result)
    }

    /// ファイルの中身。
    pub fn cat_file(&self, branch: &str, rel: &str) -> Result<Vec<u8>, BackendError> {
        self.ensure_branch(branch, false)?;
        let spec = format!("refs/heads/{branch}:{rel}");
        self.git(&["cat-file", "blob", &spec], true, proc::TIMEOUT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backends::make_view;
    use crate::config::{Resource, ResourceType};
    use crate::osdep::{Env, Os};
    use std::process::Command;

    #[test]
    fn test_parse_url() {
        let cases = [
            (
                "https://github.com/owner/repo.git",
                ("https", "github.com", "GitHub", "owner/repo"),
            ),
            (
                "git@github.com:owner/repo.git",
                ("ssh", "github.com", "GitHub", "owner/repo"),
            ),
            (
                "ssh://git@gitlab.example.com:2222/group/sub/repo.git",
                ("ssh", "gitlab.example.com", "GitLab", "group/sub/repo"),
            ),
            (
                "https://gitlab.com/group/repo",
                ("https", "gitlab.com", "GitLab", "group/repo"),
            ),
            (
                "https://git.example.org/x/y.git",
                ("https", "git.example.org", "git", "x/y"),
            ),
            ("/srv/git/repo.git", ("local", "", "git", "srv/git/repo")),
            ("C:\\repos\\proj", ("local", "", "git", "C:\\repos\\proj")),
            ("git+ssh://h/a/b", ("ssh", "h", "git", "a/b")),
            ("file:///tmp/x/y.git", ("file", "", "git", "tmp/x/y")),
        ];
        for (url, e) in cases {
            let i = parse_url(url);
            assert_eq!(
                (
                    i.protocol.as_str(),
                    i.host.as_str(),
                    i.service.as_str(),
                    i.path.as_str()
                ),
                e,
                "{url}"
            );
        }
        assert_eq!(parse_url("https://github.com/o/r").label(), "GitHub/https");
    }

    #[test]
    fn test_repo_name() {
        assert_eq!(repo_name("git@github.com:owner/repo.git"), "repo");
        assert_eq!(repo_name("C:\\repos\\proj"), "proj");
    }

    #[test]
    fn test_git_env() {
        let base = [("PATH".to_owned(), "/bin".to_owned())];
        let e = git_env_from(base.clone());
        assert_eq!(e["PATH"], "/bin");
        assert_eq!(e["GIT_TERMINAL_PROMPT"], "0");
        assert_eq!(e["GCM_INTERACTIVE"], "never");
        assert_eq!(e["LC_ALL"], "C");
        assert_eq!(
            e["GIT_SSH_COMMAND"],
            "ssh -o BatchMode=yes -o ConnectTimeout=15"
        );
        let mut with = base.to_vec();
        with.push(("GIT_SSH_COMMAND".to_owned(), "my-ssh".to_owned()));
        assert_eq!(git_env_from(with)["GIT_SSH_COMMAND"], "my-ssh");
    }

    #[test]
    fn test_repo_dir() {
        let r = Repo::new(" git@github.com:owner/repo.git ", Path::new("/c"));
        assert_eq!(r.url, "git@github.com:owner/repo.git");
        let h: String = Sha1::digest(r.url.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            r.dir,
            Path::new("/c/git").join(format!("repo-{}", &h[..16]))
        );
    }

    // パスの部分が無い URL は、名前が URL 全体になる。フォルダ名に使えない文字は置き換える。
    #[test]
    fn test_repo_dir_replaces_unsafe_chars() {
        let cache = Path::new("/c");
        for url in [
            "file://C:\\Users\\me\\work",
            "https://example.com",
            "https://example.com/a:b",
        ] {
            let r = Repo::new(url, cache);
            assert_eq!(r.url, url);
            assert_eq!(r.dir.parent().unwrap(), cache.join("git"), "{url}");
            let name = r.dir.file_name().unwrap().to_str().unwrap();
            assert!(
                !name.contains(|c: char| c.is_control() || "\\/:<>\"|?*".contains(c)),
                "{name}"
            );
        }
        assert_eq!(cache_name("a\u{1}b\\/:<>\"|?*c"), "a_b_________c");
        // 置き換えで名前が重なっても、別のフォルダになる。
        assert_ne!(
            Repo::new("https://example.com/a:b", cache).dir,
            Repo::new("https://example.com/a_b", cache).dir
        );
    }

    /// フォルダ名からハッシュ (`-` と 16 桁) を除いた、名前の部分。
    fn name_part(r: &Repo) -> String {
        let name = r.dir.file_name().unwrap().to_str().unwrap();
        name[..name.len() - 17].to_owned()
    }

    // 長い URL でも、フォルダ名は一定の長さに収まる。短い名前は変わらない。
    #[test]
    fn test_repo_dir_limits_length() {
        let cache = Path::new("/c");
        let deep = format!("file://C:\\{}", "work\\".repeat(60));
        for url in [
            deep.clone(),
            format!("https://example.com/o/{}", "あ".repeat(100)),
            format!("https://example.com/o/a{}", "😀".repeat(100)),
        ] {
            let name = name_part(&Repo::new(&url, cache));
            let len = name.encode_utf16().count();
            // 絵文字は UTF-16 で 2 文字分なので、途中で切らずに 47 で止まることがある。
            assert!((47..=48).contains(&len), "{len}: {name}");
        }
        // 切って同じ名前になっても、別のフォルダになる。
        let (a, b) = (
            Repo::new(&format!("{deep}a"), cache),
            Repo::new(&format!("{deep}b"), cache),
        );
        assert_eq!(name_part(&a), name_part(&b));
        assert_ne!(a.dir, b.dir);

        let url = |n: usize| format!("https://example.com/o/{}", "r".repeat(n));
        assert_eq!(name_part(&Repo::new(&url(48), cache)), "r".repeat(48));
        assert_eq!(name_part(&Repo::new(&url(49), cache)), "r".repeat(48));
    }

    // ---- git を使うテスト (一時ディレクトリの file:// リポジトリ) ----

    fn have_git() -> bool {
        Command::new("git")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    /// 利用者の git の設定に依存しない・変えないように、-c と環境変数で与える。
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

    struct Fixture {
        _tmp: tempfile::TempDir,
        work: PathBuf,
        url: String,
        env: Env,
    }

    fn origin() -> Option<Fixture> {
        origin_in("work")
    }

    /// 一時ディレクトリの下の `dir` (1 つの名前) にリポジトリを作る。
    fn origin_in(dir: &str) -> Option<Fixture> {
        if !have_git() {
            return None;
        }
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join(dir);
        fs::create_dir_all(work.join("docs/sub")).unwrap();
        git(&work, &["init", "-q", "-b", "main"]);
        fs::write(work.join("README.md"), "# hello\n").unwrap();
        fs::write(work.join("docs/a.txt"), "あいう\n").unwrap();
        fs::write(work.join("docs/sub/b.bin"), [0u8, 1, 2]).unwrap();
        git(&work, &["add", "."]);
        git(&work, &["commit", "-q", "-m", "init"]);
        git(&work, &["checkout", "-q", "-b", "feature/x"]);
        fs::write(work.join("new.txt"), "new\n").unwrap();
        git(&work, &["add", "."]);
        git(&work, &["commit", "-q", "-m", "feat"]);
        git(&work, &["checkout", "-q", "main"]);
        let url = format!("file://{}", work.display());
        let env = Env::new(tmp.path().join("home"))
            .with("RVIEWER_DIR", tmp.path().join("rv").to_string_lossy());
        Some(Fixture {
            _tmp: tmp,
            work,
            url,
            env,
        })
    }

    fn git_res(url: &str) -> Resource {
        Resource {
            kind: ResourceType::Git,
            name: String::new(),
            path: String::new(),
            host: String::new(),
            port: String::new(),
            url: url.to_owned(),
            mcp_place: None,
            id: "g".to_owned(),
        }
    }

    fn names(v: &dyn crate::backends::View, rel: &str) -> Vec<(String, bool)> {
        v.list_dir(rel)
            .unwrap()
            .into_iter()
            .map(|e| (e.name, e.is_dir))
            .collect()
    }

    #[test]
    fn test_branches_and_tree() {
        let Some(f) = origin() else { return };
        let cache = crate::osdep::cache_dir(Os::Linux, &f.env);
        let repo = Repo::new(&f.url, &cache);
        assert_eq!(repo.branches().unwrap(), ["main", "feature/x"]);
        assert_eq!(repo.default_branch(), "main");

        let res = git_res(&f.url);
        let v = make_view(&res, "main", Os::Linux, &f.env).unwrap();
        assert_eq!(
            names(&*v, ""),
            [("docs".to_owned(), true), ("README.md".to_owned(), false)]
        );
        assert_eq!(
            names(&*v, "docs"),
            [("sub".to_owned(), true), ("a.txt".to_owned(), false)]
        );
        let p = v.fetch("docs/a.txt").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "あいう\n");
        assert_eq!(p.file_name().unwrap(), "a.txt");
        // 取り寄せ先のキーは xviewer と同じ (git, url, branch)。
        assert!(p.starts_with(crate::backends::files_dir(&cache, &["git", &f.url, "main"])));

        let fv = make_view(&res, "feature/x", Os::Linux, &f.env).unwrap();
        assert!(names(&*fv, "").iter().any(|(n, _)| n == "new.txt"));
        assert!(!names(&*v, "").iter().any(|(n, _)| n == "new.txt"));
        assert_ne!(v.key(), fv.key());
        assert!(v.local_dir("").is_none());
        assert!(v.fetch("../x").is_err());
    }

    // Windows では URL 全体が名前になる。切らないと、git が `Filename too long` で clone に失敗する。
    #[test]
    fn test_clone_with_long_url() {
        let Some(f) = origin_in(&"d".repeat(80)) else {
            return;
        };
        let repo = Repo::new(&f.url, &crate::osdep::cache_dir(Os::Linux, &f.env));
        let top = repo.ls_tree("main", "").unwrap();
        assert!(top.contains(&("blob".to_owned(), "README.md".to_owned())));
        assert_eq!(repo.cat_file("main", "README.md").unwrap(), b"# hello\n");
    }

    #[test]
    fn test_refresh_sees_new_commit() {
        let Some(f) = origin() else { return };
        let cache = crate::osdep::cache_dir(Os::Linux, &f.env);
        let repo = Repo::new(&f.url, &cache);
        let v = make_view(&git_res(&f.url), "main", Os::Linux, &f.env).unwrap();
        let has_later =
            |v: &dyn crate::backends::View| names(v, "").iter().any(|(n, _)| n == "later.txt");
        assert!(!has_later(&*v));
        fs::write(f.work.join("later.txt"), "x").unwrap();
        git(&f.work, &["add", "."]);
        git(&f.work, &["commit", "-q", "-m", "later"]);
        // refresh しないかぎり、プロセスで 1 回しか fetch しない。
        assert!(!has_later(&*v));
        repo.invalidate();
        assert!(has_later(&*v));
        fs::write(f.work.join("later2.txt"), "x").unwrap();
        git(&f.work, &["add", "."]);
        git(&f.work, &["commit", "-q", "-m", "later2"]);
        repo.ensure_branch("main", true).unwrap();
        assert!(names(&*v, "").iter().any(|(n, _)| n == "later2.txt"));
    }

    #[test]
    fn test_ls_tree_commit_is_special() {
        let Some(f) = origin() else { return };
        // サブモジュール (gitlink) を index に直接足す。
        let sha = {
            let o = Command::new("git")
                .arg("-C")
                .arg(&f.work)
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap();
            String::from_utf8(o.stdout).unwrap().trim().to_owned()
        };
        git(
            &f.work,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{sha},sub"),
            ],
        );
        git(&f.work, &["commit", "-q", "-m", "gitlink"]);
        let repo = Repo::new(&f.url, &crate::osdep::cache_dir(Os::Linux, &f.env));
        let tree = repo.ls_tree("main", "").unwrap();
        assert!(tree.contains(&("commit".to_owned(), "sub".to_owned())));
        let v = make_view(&git_res(&f.url), "main", Os::Linux, &f.env).unwrap();
        let sub = v
            .list_dir("")
            .unwrap()
            .into_iter()
            .find(|e| e.name == "sub")
            .unwrap();
        assert!(sub.special && !sub.is_dir);
    }

    #[test]
    fn test_missing_repo() {
        if !have_git() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let repo = Repo::new(&tmp.path().join("nope").to_string_lossy(), tmp.path());
        assert!(repo.branches().is_err());
    }

    #[test]
    fn test_failed_clone_leaves_no_residue() {
        if !have_git() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let repo = Repo::new(&tmp.path().join("nope").to_string_lossy(), tmp.path());
        assert!(repo.ensure_branch("main", false).is_err());
        let left: Vec<_> = fs::read_dir(tmp.path().join("git")).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
    }
}
