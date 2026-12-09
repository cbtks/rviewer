//! リソースの中身 (フォルダ・ファイル) を取り出す処理。
//!
//! どの種別も「ルートからの相対パス (`/` 区切り、ルートは `""`)」で扱う。
//! - `list_dir(rel)`: フォルダの中身
//! - `fetch(rel)`: ファイルを読めるローカルのパス (リモートならキャッシュへ取り寄せる)
//! - `local_dir(rel)`: 実体がローカルにあるならそのフォルダ (Markdown の相対リンク解決用)
//!
//! GUI からは別スレッドで呼ばれる。時間のかかる処理 (ssh / git) はここで同期的に実行する。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha1::{Digest, Sha1};

use crate::config::{Resource, ResourceType};
use crate::gitrepo::Repo;
use crate::osdep::{self, Env, Os};
use crate::proc::{self, BackendError, Failure};

/// フォルダの 1 項目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    /// git のサブモジュールなど、開けない項目。
    pub special: bool,
}

impl Entry {
    pub fn new(name: impl Into<String>, is_dir: bool) -> Self {
        Entry {
            name: name.into(),
            is_dir,
            special: false,
        }
    }
}

/// リソースの中身を読む口。GUI からは別スレッドで呼ばれる。
pub trait View: Send + Sync {
    fn list_dir(&self, rel: &str) -> Result<Vec<Entry>, Failure>;
    /// ファイルを読めるローカルのパス。リモートならキャッシュに元の名前で取り寄せる。
    fn fetch(&self, rel: &str) -> Result<PathBuf, Failure>;
    /// 実体がローカルにあるならそのフォルダ。
    fn local_dir(&self, rel: &str) -> Option<PathBuf>;
    /// 表示の取り違えや、取り寄せ先の決定に使う、この View を一意に決める文字列。
    fn key(&self) -> String;
}

/// フォルダが先、次に小文字にした名前、次にそのままの名前の順に並べる。
pub fn sort_entries(mut entries: Vec<Entry>) -> Vec<Entry> {
    entries.sort_by_cached_key(|e| (!e.is_dir, e.name.to_lowercase(), e.name.clone()));
    entries
}

pub fn join(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        name.to_owned()
    } else {
        format!("{rel}/{name}")
    }
}

/// 相対パスを検査して正規化する。ルートの外を指すものは拒否する。
/// 区切りは `/` だけ。`\` は Linux / SSH / git ではファイル名に使える文字なので変換しない。
pub fn check_rel(rel: &str) -> Result<String, BackendError> {
    let rel = rel.trim_matches('/');
    let parts: Vec<&str> = rel
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    if parts.contains(&"..") {
        return Err(BackendError(format!("不正なパスです: {rel}")));
    }
    Ok(parts.join("/"))
}

/// `data` を `dest` に書く。`.part` に書いてから置き換える。
pub fn store(dest: &Path, data: &[u8]) -> Result<PathBuf, BackendError> {
    let err = |e: std::io::Error| BackendError(format!("{}: {e}", dest.display()));
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(err)?;
    }
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    let tmp = dest.with_file_name(name);
    fs::write(&tmp, data).map_err(err)?;
    fs::rename(&tmp, dest).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        err(e)
    })?;
    Ok(dest.to_path_buf())
}

/// 取り寄せたファイルを置くフォルダ。`cache` は `osdep::cache_dir` の値で、
/// 下の `files/<sha1 の先頭 16 桁>` (キーを NUL でつないだもの。xviewer と同じ) を返す。
pub fn files_dir(cache: &Path, keys: &[&str]) -> PathBuf {
    let digest = Sha1::digest(keys.join("\0").as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    cache.join("files").join(&hex[..16])
}

fn rel_parts(rel: &str) -> impl Iterator<Item = &str> {
    rel.split('/').filter(|p| !p.is_empty())
}

// ---------------------------------------------------------------- ローカル

pub struct LocalView {
    id: String,
    root: PathBuf,
    os: Os,
}

impl LocalView {
    /// `~` で始まる `path` は `env.home` で展開する。
    pub fn new(res: &Resource, os: Os, env: &Env) -> Self {
        let p = res.path.as_str();
        let root = if p == "~" {
            env.home.clone()
        } else if let Some(rest) = p.strip_prefix("~/") {
            env.home.join(rest)
        } else {
            PathBuf::from(p)
        };
        LocalView {
            id: res.id.clone(),
            root,
            os,
        }
    }

    fn abs(&self, rel: &str) -> Result<PathBuf, BackendError> {
        let rel = check_rel(rel)?;
        if self.os == Os::Windows && rel.contains(['\\', ':']) {
            // Windows では `\` や `C:` が区切りやドライブとして解釈され、ルートの外を指しうる。
            return Err(BackendError(format!("不正なパスです: {rel}")));
        }
        let mut p = self.root.clone();
        p.extend(rel_parts(&rel));
        Ok(p)
    }
}

impl View for LocalView {
    fn key(&self) -> String {
        self.id.clone()
    }

    fn list_dir(&self, rel: &str) -> Result<Vec<Entry>, Failure> {
        let p = self.abs(rel)?;
        let err = |e: std::io::Error| BackendError(format!("{}: {e}", p.display()));
        let mut out = Vec::new();
        for de in fs::read_dir(&p).map_err(err)? {
            let de = de.map_err(err)?;
            // シンボリックリンク先がフォルダならフォルダ扱い。壊れたリンクはフォルダでない。
            let is_dir = fs::metadata(de.path()).map(|m| m.is_dir()).unwrap_or(false);
            // UTF-8 でない名前は置き換え文字で表示する (開くときにエラーにする)。
            out.push(Entry::new(de.file_name().to_string_lossy(), is_dir));
        }
        Ok(sort_entries(out))
    }

    fn fetch(&self, rel: &str) -> Result<PathBuf, Failure> {
        let p = self.abs(rel)?;
        if !p.is_file() {
            if rel.contains('\u{FFFD}') {
                return Err(
                    BackendError(format!("UTF-8 でない名前のファイルは開けません: {rel}")).into(),
                );
            }
            return Err(BackendError(format!("ファイルがありません: {}", p.display())).into());
        }
        Ok(p)
    }

    fn local_dir(&self, rel: &str) -> Option<PathBuf> {
        self.abs(rel).ok()
    }
}

// ---------------------------------------------------------------- SSH (ssh コマンド)

/// Python の `shlex.quote` と同じ引用 (安全な文字だけなら、そのまま)。
fn shell_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_owned();
    }
    let safe = |c: char| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c);
    if s.chars().all(safe) {
        return s.to_owned();
    }
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

/// リモートの sh へ渡すためにパスを引用する。先頭の `~` は `$HOME` に展開させる。
pub fn remote_quote(path: &str) -> String {
    if path == "~" || path.is_empty() {
        return "\"$HOME\"".to_owned();
    }
    if let Some(rest) = path.strip_prefix("~/") {
        return if rest.is_empty() {
            "\"$HOME\"".to_owned()
        } else {
            format!("\"$HOME\"/{}", shell_quote(rest))
        };
    }
    shell_quote(path)
}

/// 外部コマンドを実行して標準出力を返す関数。テストで差し替える。
pub type Runner = Arc<dyn Fn(&[String]) -> Result<Vec<u8>, BackendError> + Send + Sync>;

/// `proc::run` を使う既定の実行関数 (親の環境を引き継ぎ、既定のタイムアウト)。
pub fn default_runner() -> Runner {
    Arc::new(|args| proc::run(args, None, proc::TIMEOUT))
}

/// OpenSSH の `ssh` コマンドでリモートを読む。対話的なパスワード入力はできないので、
/// 鍵認証 (ssh-agent や `~/.ssh/config`) で接続できる必要がある。リモートは POSIX の sh を想定する。
pub struct SshCmdView {
    id: String,
    host: String,
    port: String,
    root: String,
    cache: PathBuf,
    runner: Runner,
}

impl SshCmdView {
    /// `cache` は `osdep::cache_dir` の値。
    pub fn new(res: &Resource, cache: PathBuf) -> Self {
        Self::with_runner(res, cache, default_runner())
    }

    pub fn with_runner(res: &Resource, cache: PathBuf, runner: Runner) -> Self {
        let root = res.path.trim();
        SshCmdView {
            id: res.id.clone(),
            host: res.host.trim().to_owned(),
            port: res.port.trim().to_owned(),
            root: if root.is_empty() { "~" } else { root }.to_owned(),
            cache,
            runner,
        }
    }

    fn remote(&self, rel: &str) -> Result<String, BackendError> {
        let rel = check_rel(rel)?;
        Ok(if rel.is_empty() {
            self.root.clone()
        } else if self.root == "/" {
            format!("/{rel}")
        } else if self.root.ends_with('/') {
            format!("{}{rel}", self.root)
        } else {
            format!("{}/{rel}", self.root)
        })
    }

    /// `ssh -o BatchMode=yes -o ConnectTimeout=15 [-p port] -- host <remote_cmd>`
    pub fn ssh_cmd(&self, remote_cmd: &str) -> Vec<String> {
        let mut cmd: Vec<String> = ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15"]
            .map(String::from)
            .to_vec();
        if !self.port.is_empty() {
            cmd.push("-p".to_owned());
            cmd.push(self.port.clone());
        }
        cmd.push("--".to_owned());
        cmd.push(self.host.clone());
        cmd.push(remote_cmd.to_owned());
        cmd
    }
}

/// `ls -1ApL` の出力を解釈する。末尾が `/` の行はフォルダ。
fn parse_listing(out: &[u8]) -> Vec<Entry> {
    let text = String::from_utf8_lossy(out);
    let mut entries = Vec::new();
    for line in text.lines() {
        if line.is_empty() || line == "./" || line == "../" {
            continue;
        }
        match line.strip_suffix('/') {
            Some(name) => entries.push(Entry::new(name, true)),
            None => entries.push(Entry::new(line, false)),
        }
    }
    sort_entries(entries)
}

impl View for SshCmdView {
    fn key(&self) -> String {
        self.id.clone()
    }

    fn list_dir(&self, rel: &str) -> Result<Vec<Entry>, Failure> {
        let q = remote_quote(&self.remote(rel)?);
        // -p: フォルダに / を付ける。-L: シンボリックリンクは指す先で判断する。
        let remote = format!("cd -- {q} || exit 1; LC_ALL=C ls -1ApL 2>/dev/null; exit 0");
        let out = (self.runner)(&self.ssh_cmd(&remote))?;
        Ok(parse_listing(&out))
    }

    fn fetch(&self, rel: &str) -> Result<PathBuf, Failure> {
        let rel = check_rel(rel)?;
        let remote = format!("cat -- {}", remote_quote(&self.remote(&rel)?));
        let data = (self.runner)(&self.ssh_cmd(&remote))?;
        let mut dest = files_dir(&self.cache, &["ssh", &self.id]);
        dest.extend(rel_parts(&rel));
        Ok(store(&dest, &data)?)
    }

    fn local_dir(&self, _rel: &str) -> Option<PathBuf> {
        None
    }
}

// ---------------------------------------------------------------- git

/// git リポジトリの 1 ブランチ。
pub struct GitView {
    repo: Repo,
    branch: String,
    cache: PathBuf,
}

impl GitView {
    /// `cache` は `osdep::cache_dir` の値。
    pub fn new(url: &str, branch: &str, cache: PathBuf) -> Self {
        GitView {
            repo: Repo::new(url, &cache),
            branch: branch.to_owned(),
            cache,
        }
    }

    pub fn repo(&self) -> &Repo {
        &self.repo
    }
}

impl View for GitView {
    fn key(&self) -> String {
        format!("{}\0{}", self.repo.url, self.branch)
    }

    fn list_dir(&self, rel: &str) -> Result<Vec<Entry>, Failure> {
        let rel = check_rel(rel)?;
        let entries = self
            .repo
            .ls_tree(&self.branch, &rel)?
            .into_iter()
            .map(|(kind, name)| match kind.as_str() {
                "tree" => Entry::new(name, true),
                "commit" => Entry {
                    special: true,
                    ..Entry::new(name, false)
                },
                _ => Entry::new(name, false),
            })
            .collect();
        Ok(sort_entries(entries))
    }

    fn fetch(&self, rel: &str) -> Result<PathBuf, Failure> {
        let rel = check_rel(rel)?;
        let data = self.repo.cat_file(&self.branch, &rel)?;
        let mut dest = files_dir(&self.cache, &["git", &self.repo.url, &self.branch]);
        dest.extend(rel_parts(&rel));
        Ok(store(&dest, &data)?)
    }

    fn local_dir(&self, _rel: &str) -> Option<PathBuf> {
        None
    }
}

// ---------------------------------------------------------------- 入口

/// ssh のリソースの View を選ぶ。
/// TODO(S10): `RVIEWER_SSH=openssh` または ProxyCommand 以外では `SshLibView` を返す。
pub fn ssh_view(res: &Resource, os: Os, env: &Env) -> Box<dyn View> {
    Box::new(SshCmdView::new(res, osdep::cache_dir(os, env)))
}

/// リソースの種別に合った View を作る。`branch` は git のときだけ使う。
pub fn make_view(
    res: &Resource,
    branch: &str,
    os: Os,
    env: &Env,
) -> Result<Box<dyn View>, BackendError> {
    match res.kind {
        ResourceType::Local => Ok(Box::new(LocalView::new(res, os, env))),
        ResourceType::Ssh => Ok(ssh_view(res, os, env)),
        ResourceType::Git => Ok(Box::new(GitView::new(
            &res.url,
            branch,
            osdep::cache_dir(os, env),
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn res(kind: ResourceType) -> Resource {
        Resource::new(kind)
    }

    fn ssh_res(host: &str, port: &str, path: &str) -> Resource {
        let mut r = res(ResourceType::Ssh);
        r.host = host.into();
        r.port = port.into();
        r.path = path.into();
        r
    }

    fn fake(out: &'static [u8], seen: Arc<Mutex<Vec<Vec<String>>>>) -> Runner {
        Arc::new(move |args| {
            seen.lock().unwrap().push(args.to_vec());
            Ok(out.to_vec())
        })
    }

    fn ssh_view_with(r: &Resource, cache: &Path, runner: Runner) -> SshCmdView {
        SshCmdView::with_runner(r, cache.to_path_buf(), runner)
    }

    fn names(v: &[Entry]) -> Vec<(&str, bool)> {
        v.iter().map(|e| (e.name.as_str(), e.is_dir)).collect()
    }

    #[test]
    fn test_check_rel() {
        assert_eq!(check_rel("/a//b/./c/").unwrap(), "a/b/c");
        // `\` はファイル名に使える文字なので区切りとして扱わない
        assert_eq!(check_rel("a\\b.txt").unwrap(), "a\\b.txt");
        assert!(check_rel("a/../../etc").is_err());
    }

    #[test]
    fn test_local() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        fs::create_dir(t.join("B")).unwrap();
        fs::write(t.join("a.txt"), "x").unwrap();
        fs::write(t.join("B").join("c.md"), "# c").unwrap();
        fs::write(t.join(".hidden"), "").unwrap();
        let mut r = res(ResourceType::Local);
        r.path = t.to_string_lossy().into_owned();
        let v = make_view(&r, "", Os::Linux, &Env::new(t)).unwrap();
        assert_eq!(
            names(&v.list_dir("").unwrap()),
            [("B", true), (".hidden", false), ("a.txt", false)]
        );
        assert_eq!(v.fetch("B/c.md").unwrap(), t.join("B").join("c.md"));
        assert_eq!(v.local_dir("B"), Some(t.join("B")));
        assert!(v.list_dir("nope").is_err());
        assert!(v.fetch("B").is_err());
    }

    #[test]
    fn test_ssh_command() {
        let tmp = tempfile::tempdir().unwrap();
        let v = SshCmdView::new(&ssh_res("me@host", "2222", "~/work dir"), tmp.path().into());
        let cmd = v.ssh_cmd("true");
        assert_eq!(
            cmd,
            [
                "ssh",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=15",
                "-p",
                "2222",
                "--",
                "me@host",
                "true"
            ]
        );
        assert_eq!(
            remote_quote(&v.remote("x/y z").unwrap()),
            "\"$HOME\"/'work dir/x/y z'"
        );
        let v = SshCmdView::new(&ssh_res("h", "", ""), tmp.path().into());
        assert!(!v.ssh_cmd("true").contains(&"-p".to_owned()));
        assert_eq!(remote_quote(&v.remote("").unwrap()), "\"$HOME\"");
        let v = SshCmdView::new(&ssh_res("h", "", "/"), tmp.path().into());
        assert_eq!(remote_quote(&v.remote("etc").unwrap()), "/etc");
    }

    #[test]
    fn test_ssh_parse_listing() {
        let tmp = tempfile::tempdir().unwrap();
        let seen = Arc::default();
        let out = b"./\n../\nsrc/\nREADME.md\n.git/\nlink\n";
        let v = ssh_view_with(&ssh_res("h", "", "/x"), tmp.path(), fake(out, seen));
        assert_eq!(
            names(&v.list_dir("").unwrap()),
            [
                (".git", true),
                ("src", true),
                ("link", false),
                ("README.md", false)
            ]
        );
    }

    #[test]
    fn test_ssh_list_command() {
        let tmp = tempfile::tempdir().unwrap();
        let seen = Arc::default();
        let v = ssh_view_with(
            &ssh_res("h", "", "/x"),
            tmp.path(),
            fake(b"", Arc::clone(&seen)),
        );
        v.list_dir("a b").unwrap();
        let last = seen.lock().unwrap()[0].last().unwrap().clone();
        assert_eq!(
            last,
            "cd -- '/x/a b' || exit 1; LC_ALL=C ls -1ApL 2>/dev/null; exit 0"
        );
    }

    #[test]
    fn test_ssh_fetch() {
        let tmp = tempfile::tempdir().unwrap();
        let v = ssh_view_with(
            &ssh_res("h", "", "/x"),
            tmp.path(),
            fake(b"data", Arc::default()),
        );
        let p = v.fetch("d/f.txt").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"data");
        assert_eq!(p.file_name().unwrap(), "f.txt");
        assert_eq!(p.parent().unwrap().file_name().unwrap(), "d");
        assert!(p.starts_with(tmp.path().join("files")));
        assert!(!p.with_file_name("f.txt.part").exists());
    }

    #[test]
    fn test_git_style_backslash_name_roundtrip() {
        // 名前に `\` を含むファイルを、そのままの名前で取り寄せる。
        let tmp = tempfile::tempdir().unwrap();
        let seen = Arc::default();
        let v = ssh_view_with(
            &ssh_res("h", "", "/x"),
            tmp.path(),
            fake(b"x", Arc::clone(&seen)),
        );
        v.fetch("d/a\\b.txt").unwrap();
        assert_eq!(
            seen.lock().unwrap()[0].last().unwrap(),
            "cat -- '/x/d/a\\b.txt'"
        );
    }

    #[test]
    fn test_local_rejects_windows_separators() {
        let tmp = tempfile::tempdir().unwrap();
        let mut r = res(ResourceType::Local);
        r.path = tmp.path().to_string_lossy().into_owned();
        let v = LocalView::new(&r, Os::Windows, &Env::new(tmp.path()));
        for bad in ["..\\..\\x", "C:x", "a\\b"] {
            assert!(v.list_dir(bad).is_err(), "{bad}");
        }
        // Linux では `\` と `:` はただの文字。
        let v = LocalView::new(&r, Os::Linux, &Env::new(tmp.path()));
        assert!(v.local_dir("a\\b:c").is_some());
    }

    #[test]
    fn test_helpers() {
        let es = vec![
            Entry::new("b", false),
            Entry::new("A", false),
            Entry::new("a", false),
            Entry::new("z", true),
        ];
        let names: Vec<_> = sort_entries(es).into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["z", "A", "a", "b"]);
        assert_eq!(join("", "a"), "a");
        assert_eq!(join("a", "b"), "a/b");
        // xviewer と同じ作り方: sha1("ssh\0id") の先頭 16 桁。
        let d = files_dir(Path::new("/c"), &["ssh", "id"]);
        assert_eq!(d.parent().unwrap(), Path::new("/c/files"));
        assert_eq!(d.file_name().unwrap().len(), 16);
        let h: String = Sha1::digest(b"ssh\0id")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(d.file_name().unwrap().to_str().unwrap(), &h[..16]);
        assert_eq!(shell_quote("it's"), "'it'\"'\"'s'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn test_make_view_git_and_cache_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let env = Env::new(tmp.path()).with("RVIEWER_DIR", tmp.path().to_string_lossy());
        let mut r = res(ResourceType::Git);
        r.url = "https://example.com/o/r.git".to_owned();
        let v = make_view(&r, "main", Os::Linux, &env).unwrap();
        assert_eq!(v.key(), "https://example.com/o/r.git\0main");
        assert!(v.local_dir("").is_none());
        assert!(v.list_dir("../x").is_err());
        assert_eq!(osdep::cache_dir(Os::Linux, &env), tmp.path().join("cache"));
    }

    #[cfg(unix)]
    #[test]
    fn test_local_non_utf8_name() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(OsStr::from_bytes(b"bad\xff.txt")), "x").unwrap();
        let mut r = res(ResourceType::Local);
        r.path = tmp.path().to_string_lossy().into_owned();
        let v = LocalView::new(&r, Os::Linux, &Env::new(tmp.path()));
        let es = v.list_dir("").unwrap();
        assert_eq!(es.len(), 1);
        assert_eq!(es[0].name, "bad\u{FFFD}.txt");
        let Err(Failure::Backend(e)) = v.fetch(&es[0].name) else {
            panic!("開けてはいけない");
        };
        assert!(e.0.contains("UTF-8"));
    }
}
