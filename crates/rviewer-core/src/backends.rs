//! リソースの中身 (フォルダ・ファイル) を取り出す処理。
//!
//! どの種別も「ルートからの相対パス (`/` 区切り、ルートは `""`)」で扱う。
//! - `list_dir(rel)`: フォルダの中身
//! - `fetch(rel)`: ファイルを読めるローカルのパス (リモートならキャッシュへ取り寄せる)
//! - `local_dir(rel)`: 実体がローカルにあるならそのフォルダ (Markdown の相対リンク解決用)
//!
//! GUI からは別スレッドで呼ばれる。時間のかかる処理 (ssh / git) はここで同期的に実行する。

use std::fs;
use std::future::Future;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use sha1::{Digest, Sha1};

use crate::config::{Resource, ResourceType};
use crate::gitrepo::Repo;
use crate::osdep::{self, Env, Os};
use crate::proc::{self, BackendError, Failure};
use crate::remote::hub::{self, Hub};
use crate::remote::{self, RemoteError, RemoteLocation, RemoteOptions};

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
    /// xmemo の remote-ssh で開ける場所 (`/ssh:...`)。表せないものは `None`。
    fn remote_location(&self, _rel: &str) -> Result<Option<String>, Failure> {
        Ok(None)
    }
    /// ファイルの先頭の `len` バイトまで。既定は `fetch` したファイルの先頭。
    fn read_head(&self, rel: &str, len: usize) -> Result<Vec<u8>, Failure> {
        let p = self.fetch(rel)?;
        let mut data = Vec::new();
        fs::File::open(&p)
            .and_then(|f| f.take(len as u64).read_to_end(&mut data))
            .map_err(|e| BackendError(format!("{}: {e}", p.display())))?;
        Ok(data)
    }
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

/// `dest` と同じフォルダに、一意な名前の一時ファイルを作る (同じファイルを同時に取り寄せても衝突しない)。
/// フォルダが無ければ作る。
pub fn temp_for(dest: &Path) -> Result<tempfile::NamedTempFile, BackendError> {
    let err = |e: std::io::Error| BackendError(format!("{}: {e}", dest.display()));
    let parent = match dest.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent).map_err(err)?;
    tempfile::Builder::new()
        .prefix(".rviewer-")
        .suffix(".part")
        .tempfile_in(parent)
        .map_err(err)
}

/// 書き終えた一時ファイルを `dest` に置き換える。失敗したら一時ファイルは消える。
pub fn persist_to(tmp: tempfile::NamedTempFile, dest: &Path) -> Result<PathBuf, BackendError> {
    osdep::replace_file(tmp, dest).map_err(|e| BackendError(format!("{}: {e}", dest.display())))?;
    Ok(dest.to_path_buf())
}

/// `data` を `dest` に書く。同じフォルダの一意な一時ファイルに書いてから置き換える。
pub fn store(dest: &Path, data: &[u8]) -> Result<PathBuf, BackendError> {
    let mut tmp = temp_for(dest)?;
    tmp.write_all(data)
        .and_then(|()| tmp.flush())
        .map_err(|e| BackendError(format!("{}: {e}", dest.display())))?;
    persist_to(tmp, dest)
}

/// 取り寄せたファイルを置くフォルダ。`cache` は `osdep::cache_dir` の値で、
/// 下の `files/<sha1 の先頭 16 桁>` (キーを NUL でつないだもの。xviewer と同じ) を返す。
pub fn files_dir(cache: &Path, keys: &[&str]) -> PathBuf {
    let digest = Sha1::digest(keys.join("\0").as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    cache.join("files").join(&hex[..16])
}

/// Windows で、取り寄せ先のパスをこの長さ (UTF-16) までにする。上限の 259 文字から、
/// 同じフォルダに作る一時ファイルの名前 (`temp_for`) の分を引いた値。
const WINDOWS_MAX_CACHE_PATH: usize = 238;

/// Windows の長すぎる `dest` を、フォルダの部分をハッシュにした短いパスに変える。ファイル名は変えない。
/// 259 文字を超えるパスは、一時ファイルからの置き換えも、外部のアプリで開くこともできないため。
fn shorten_for_windows(base: &Path, rel: &str, dest: PathBuf) -> PathBuf {
    if dest.to_string_lossy().encode_utf16().count() <= WINDOWS_MAX_CACHE_PATH {
        return dest;
    }
    let (dir, name) = rel.rsplit_once('/').unwrap_or(("", rel));
    let digest = Sha1::digest(dir.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    base.join(".rviewer-long").join(&hex[..16]).join(name)
}

fn rel_parts(rel: &str) -> impl Iterator<Item = &str> {
    rel.split('/').filter(|p| !p.is_empty())
}

/// Windows のファイル名として使えない、または別の意味を持つ要素か。
/// `\` と `:` は区切りやドライブ、`<>"|?*` と制御文字は使えない文字、末尾の `.` と空白は Windows が
/// 黙って削る (別の名前と同じになる)、`CON` `NUL` などは予約名 (拡張子が付いても同じ)。
pub(crate) fn windows_unsafe_part(p: &str) -> bool {
    if p.chars()
        .any(|c| c.is_control() || matches!(c, '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return true;
    }
    if p.ends_with(['.', ' ']) {
        return true;
    }
    let stem = p.split('.').next().unwrap_or("").trim_end().to_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|pre| {
        stem.strip_prefix(pre).is_some_and(|n| {
            matches!(
                n,
                "1" | "2"
                    | "3"
                    | "4"
                    | "5"
                    | "6"
                    | "7"
                    | "8"
                    | "9"
                    | "\u{B9}"
                    | "\u{B2}"
                    | "\u{B3}"
            )
        })
    })
}

/// リモートのファイルの取り寄せ先 (`base` の下の `rel`) を作る。3 つの View (ssh コマンド、SFTP、git) が使う。
/// `rel` はリモートのパスなので、Linux では正当な `\` や `:` を含みうる。`os` が Windows のときは、
/// そのままでは `base` の外を指しうる (`..\..\x`、`C:\...`) 要素と、予約名などを拒否する。
/// 最後に、作ったパスが `base` の下の通常の要素だけでできていることを確かめる。
/// Windows で長すぎるときは、フォルダの部分を短くする (`shorten_for_windows`)。
pub fn cache_path(base: &Path, os: Os, rel: &str) -> Result<PathBuf, BackendError> {
    let rel = check_rel(rel)?;
    let bad = || BackendError(format!("不正なパスです: {rel}"));
    if os == Os::Windows && rel_parts(&rel).any(windows_unsafe_part) {
        return Err(bad());
    }
    let mut dest = base.to_path_buf();
    dest.extend(rel_parts(&rel));
    let inside = dest.strip_prefix(base).is_ok_and(|r| {
        r.components().next().is_some() && r.components().all(|c| matches!(c, Component::Normal(_)))
    });
    if !inside {
        return Err(bad());
    }
    if os == Os::Windows {
        return Ok(shorten_for_windows(base, &rel, dest));
    }
    Ok(dest)
}

// ---------------------------------------------------------------- 版ごとの写し

/// 版ごとの写しを残しておく期間。
const VERSION_KEEP: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// ファイル名の長さの上限 (Linux はバイト、Windows は UTF-16)。
const MAX_NAME_LEN: usize = 255;

/// `name` の `n` 番目の写しの名前 (`name.ext`、`name (2).ext`、...)。`dir` に置いて長すぎるときは、
/// 拡張子を残して前の部分を削る。
fn version_name(os: Os, dir: &Path, name: &str, n: u32) -> Result<String, BackendError> {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    let number = if n == 1 {
        String::new()
    } else {
        format!(" ({n})")
    };
    let mut stem = stem.to_owned();
    loop {
        let out = format!("{stem}{number}{ext}");
        let fits = match os {
            Os::Linux => out.len() <= MAX_NAME_LEN,
            Os::Windows => {
                out.encode_utf16().count() <= MAX_NAME_LEN
                    && dir.join(&out).to_string_lossy().encode_utf16().count()
                        <= WINDOWS_MAX_CACHE_PATH
            }
        };
        if fits && !(os == Os::Windows && windows_unsafe_part(&out)) {
            return Ok(out);
        }
        if stem.pop().is_none() || stem.is_empty() {
            return Err(BackendError(format!(
                "取り寄せ先のパスが長すぎます: {name}"
            )));
        }
    }
}

/// 2 つのファイルの中身が同じか (全部をメモリに読まない)。
fn same_content(a: &Path, b: &Path) -> std::io::Result<bool> {
    let (mut a, mut b) = (fs::File::open(a)?, fs::File::open(b)?);
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut x, mut y) = (vec![0u8; 64 * 1024], vec![0u8; 64 * 1024]);
    loop {
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(true);
        }
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
    }
}

/// 写し 1 つ分のフォルダ `dir` に、取り寄せた `tmp` を置き、開くパスを返す。
/// 中身が同じ写しがあればそれを使い、無ければ使っていない名前で置く (前の写しは置き換えない)。
/// `now` から見て古い写しは消す (消せなければ残す)。
fn place_version(
    mut tmp: tempfile::NamedTempFile,
    os: Os,
    dir: &Path,
    name: &str,
    now: SystemTime,
) -> Result<PathBuf, BackendError> {
    // 同じファイルを同時に取り寄せても、同じ中身の写しを 2 つ作らない。
    static PLACING: Mutex<()> = Mutex::new(());
    let _placing = PLACING.lock().unwrap_or_else(|e| e.into_inner());

    let err = |e: std::io::Error| BackendError(format!("{}: {e}", dir.display()));
    let mut copies = Vec::new();
    for de in fs::read_dir(dir).map_err(err)? {
        let de = de.map_err(err)?;
        let file_name = de.file_name().to_string_lossy().into_owned();
        let part = file_name.starts_with(".rviewer-") && file_name.ends_with(".part");
        if !part && de.file_type().is_ok_and(|t| t.is_file()) {
            copies.push(de.path());
        }
    }
    copies.sort();
    let same = copies
        .iter()
        .find(|p| same_content(p, tmp.path()).unwrap_or(false))
        .cloned();
    let dest = match same {
        Some(p) => p,
        None => {
            let mut n = 1;
            loop {
                let dest = dir.join(version_name(os, dir, name, n)?);
                n += 1;
                if fs::symlink_metadata(&dest).is_ok() {
                    continue;
                }
                match tmp.persist_noclobber(&dest) {
                    Ok(_) => break dest,
                    Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => tmp = e.file,
                    Err(e) => return Err(err(e.error)),
                }
            }
        }
    };
    for p in copies.iter().filter(|p| **p != dest) {
        let old = fs::metadata(p)
            .and_then(|m| m.modified())
            .is_ok_and(|t| now.duration_since(t).is_ok_and(|d| d > VERSION_KEEP));
        if old {
            let _ = fs::remove_file(p);
        }
    }
    Ok(dest)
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
    os: Os,
    cache: PathBuf,
    runner: Runner,
}

impl SshCmdView {
    /// `cache` は `osdep::cache_dir` の値。
    pub fn new(res: &Resource, os: Os, cache: PathBuf) -> Self {
        Self::with_runner(res, os, cache, default_runner())
    }

    pub fn with_runner(res: &Resource, os: Os, cache: PathBuf, runner: Runner) -> Self {
        let root = res.path.trim();
        SshCmdView {
            id: res.id.clone(),
            host: res.host.trim().to_owned(),
            port: res.port.trim().to_owned(),
            root: if root.is_empty() { "~" } else { root }.to_owned(),
            os,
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
        // cd と ls の失敗 (終了コードと stderr) はそのまま返し、読めないフォルダを空として見せない。
        let remote = format!("cd -- {q} || exit 1; LC_ALL=C ls -1ApL");
        let out = (self.runner)(&self.ssh_cmd(&remote))?;
        Ok(parse_listing(&out))
    }

    // `remote_location` は上書きしない。`~` はリモートのシェルが解くので、ここでは絶対パスが分からない。
    // また、ProxyCommand のホスト (この View を使う) には、xmemo が接続できない。

    fn fetch(&self, rel: &str) -> Result<PathBuf, Failure> {
        let rel = check_rel(rel)?;
        let dest = cache_path(&files_dir(&self.cache, &["ssh", &self.id]), self.os, &rel)?;
        let remote = format!("cat -- {}", remote_quote(&self.remote(&rel)?));
        let data = (self.runner)(&self.ssh_cmd(&remote))?;
        Ok(store(&dest, &data)?)
    }

    fn local_dir(&self, _rel: &str) -> Option<PathBuf> {
        None
    }
}

// ---------------------------------------------------------------- ssh (ライブラリ)

/// SSH / SFTP (russh) でリモートを読む。接続はリソースごとに使い回し、切れたら 1 回だけ張り直す。
/// 認証は ssh-agent、鍵、パスワードの順。パスワードと未知のホスト鍵は `Interaction` で返す
/// (答え方は `remote::hub` を参照)。ProxyJump は扱える。ProxyCommand は扱えない (`ssh_view` が `SshCmdView` を選ぶ)。
/// リモートの `~` はサーバーのホームに解く。
pub struct SshLibView {
    id: String,
    host: String,
    user: Option<String>,
    port: Option<u16>,
    root: String,
    cache: PathBuf,
    opts: RemoteOptions,
    hub: Arc<Hub>,
}

impl SshLibView {
    /// プロセスで共有する `Hub` を使う。
    pub fn new(res: &Resource, os: Os, env: &Env) -> Self {
        Self::with_hub(
            res,
            osdep::cache_dir(os, env),
            RemoteOptions::new(os, env.clone()),
            hub::global().clone(),
        )
    }

    /// `Hub` とオプションを指定する (テスト用)。`cache` は `osdep::cache_dir` の値。
    pub fn with_hub(res: &Resource, cache: PathBuf, opts: RemoteOptions, hub: Arc<Hub>) -> Self {
        let dest = res.host.trim();
        let (user, host) = match dest.rsplit_once('@') {
            Some((u, h)) => (Some(u.to_owned()), h.to_owned()),
            None => (None, dest.to_owned()),
        };
        let root = res.path.trim();
        SshLibView {
            id: res.id.clone(),
            host,
            user: user.filter(|u| !u.is_empty()),
            // xviewer と同じく、数字でないポートは無いものとして config に任せる
            port: res.port.trim().parse::<u16>().ok().filter(|p| *p != 0),
            root: if root.is_empty() { "~" } else { root }.to_owned(),
            cache,
            opts,
            hub,
        }
    }

    fn entry(&self) -> Arc<hub::Entry> {
        let sig = hub::signature(&self.host, self.user.as_deref(), self.port);
        self.hub.entry(&self.id, &sig, &self.opts, None)
    }

    /// ルートからの相対パスを、サーバー上のパスにする。`~` と、相対のルートは、ホームから。
    async fn remote_path(
        entry: &hub::Entry,
        loc: &RemoteLocation,
        root: &str,
        rel: &str,
    ) -> Result<String, RemoteError> {
        let base = if root == "~" {
            entry.home(loc).await?
        } else if let Some(rest) = root.strip_prefix("~/") {
            join_remote(&entry.home(loc).await?, rest)
        } else if root.starts_with('/') {
            root.to_owned()
        } else {
            join_remote(&entry.home(loc).await?, root)
        };
        Ok(if rel.is_empty() {
            base
        } else {
            join_remote(&base, rel)
        })
    }

    /// ルートを `root` (サーバー上のパス) にする。前後の空白も名前の一部として扱う。
    pub fn rooted_at(mut self, root: impl Into<String>) -> Self {
        self.root = root.into();
        self
    }

    /// サーバー上のパス `path` (`~` と相対パスはホームから) を、リンクを解決した絶対パスにする。
    pub fn realpath(&self, path: &str) -> Result<String, Failure> {
        self.with_server_path(path, |e, loc| async move {
            remote::fs::realpath(e.manager(), &loc).await
        })
    }

    /// サーバー上のパス `path` の情報 (リンクは先をたどる)。
    pub fn stat(&self, path: &str) -> Result<remote::fs::RemoteStat, Failure> {
        self.with_server_path(path, |e, loc| async move {
            remote::fs::stat(e.manager(), &loc).await
        })
    }

    /// ファイルを、中身の版ごとの写しとして取り寄せる (`売上.xlsx`、`売上 (2).xlsx`、...)。
    /// 中身が同じなら同じパスを返す。前の写しは置き換えないので、アプリが開いていても失敗しない。
    pub fn fetch_versioned(&self, rel: &str) -> Result<PathBuf, Failure> {
        let rel = check_rel(rel)?;
        let name = rel.rsplit('/').next().unwrap_or_default().to_owned();
        let os = self.opts.os;
        // 手元で使えない名前を断る。
        cache_path(Path::new("files"), os, &name)?;
        let dir = files_dir(&self.cache, &["versioned", &self.id, &self.root, &rel]);
        let tmp = temp_for(&dir.join(&name))?;
        let tmp_path = tmp.path().to_path_buf();
        self.with_path(&rel, move |e, loc| async move {
            remote::fs::download(e.manager(), &loc, &tmp_path).await
        })?;
        Ok(place_version(tmp, os, &dir, &name, SystemTime::now())?)
    }

    /// 使う `Hub`、このリソースの入れ物、接続先 (パスは空)。閲覧と同じ入れ物で、別の使い方をする
    /// MCP の待ち受けが使う (入れ物の作り方が違うと、覚えたパスワードが捨てられる)。
    pub(crate) fn connection(
        &self,
    ) -> Result<(Arc<Hub>, Arc<hub::Entry>, RemoteLocation), BackendError> {
        Ok((self.hub.clone(), self.entry(), self.location()?))
    }

    fn location(&self) -> Result<RemoteLocation, BackendError> {
        RemoteLocation::new(self.user.clone(), self.host.clone(), self.port, "")
    }

    /// サーバー上のパス `path` の場所について `f(entry, 場所)` を実行する。`..` はサーバーが解く。
    fn with_server_path<T, F, Fut>(&self, path: &str, f: F) -> Result<T, Failure>
    where
        T: Send + 'static,
        F: FnOnce(Arc<hub::Entry>, RemoteLocation) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, RemoteError>> + Send + 'static,
    {
        let loc = self.location()?;
        let path = path.to_owned();
        let entry = self.entry();
        self.hub.exec(&entry, move |e| async move {
            let path = Self::remote_path(&e, &loc, &path, "").await?;
            f(e, RemoteLocation { path, ..loc }).await
        })
    }

    /// 相対パス `rel` の場所について `f(entry, 場所)` を実行する。
    fn with_path<T, F, Fut>(&self, rel: &str, f: F) -> Result<T, Failure>
    where
        T: Send + 'static,
        F: FnOnce(Arc<hub::Entry>, RemoteLocation) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, RemoteError>> + Send + 'static,
    {
        let rel = check_rel(rel)?;
        let loc = self.location()?;
        let root = self.root.clone();
        let entry = self.entry();
        self.hub.exec(&entry, move |e| {
            let loc2 = loc.clone();
            async move {
                let path = Self::remote_path(&e, &loc2, &root, &rel).await?;
                f(e, RemoteLocation { path, ..loc2 }).await
            }
        })
    }
}

/// `a` と `b` を `/` でつなぐ (`a` の末尾の `/` は重ねない)。
fn join_remote(a: &str, b: &str) -> String {
    if a.ends_with('/') {
        format!("{a}{b}")
    } else {
        format!("{a}/{b}")
    }
}

impl View for SshLibView {
    fn key(&self) -> String {
        self.id.clone()
    }

    fn list_dir(&self, rel: &str) -> Result<Vec<Entry>, Failure> {
        let list = self.with_path(rel, |e, loc| async move {
            remote::fs::listdir(e.manager(), &loc).await
        })?;
        Ok(sort_entries(
            list.into_iter()
                .map(|r| Entry {
                    name: r.name,
                    is_dir: r.is_dir,
                    special: r.special,
                })
                .collect(),
        ))
    }

    fn fetch(&self, rel: &str) -> Result<PathBuf, Failure> {
        let rel = check_rel(rel)?;
        let dest = cache_path(
            &files_dir(&self.cache, &["ssh", &self.id]),
            self.opts.os,
            &rel,
        )?;
        // 上限なしで、SFTP から一時ファイルへ順に書き、終わったら置き換える (全部をメモリに読まない)。
        let tmp = temp_for(&dest)?;
        let tmp_path = tmp.path().to_path_buf();
        self.with_path(&rel, move |e, loc| async move {
            remote::fs::download(e.manager(), &loc, &tmp_path).await
        })?;
        Ok(persist_to(tmp, &dest)?)
    }

    fn local_dir(&self, _rel: &str) -> Option<PathBuf> {
        None
    }

    fn remote_location(&self, rel: &str) -> Result<Option<String>, Failure> {
        self.with_path(rel, |_, loc| async move { Ok(loc.to_xmemo()) })
    }

    /// SFTP で先頭だけを読む。キャッシュには書かない。
    fn read_head(&self, rel: &str, len: usize) -> Result<Vec<u8>, Failure> {
        self.with_path(rel, move |e, loc| async move {
            remote::fs::read_head(e.manager(), &loc, len).await
        })
    }
}

// ---------------------------------------------------------------- git

/// git リポジトリの 1 ブランチ。
pub struct GitView {
    repo: Repo,
    branch: String,
    os: Os,
    cache: PathBuf,
}

impl GitView {
    /// `cache` は `osdep::cache_dir` の値。
    pub fn new(url: &str, branch: &str, os: Os, cache: PathBuf) -> Self {
        GitView {
            repo: Repo::new(url, &cache),
            branch: branch.to_owned(),
            os,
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
        let base = files_dir(&self.cache, &["git", &self.repo.url, &self.branch]);
        let dest = cache_path(&base, self.os, &rel)?;
        let data = self.repo.cat_file(&self.branch, &rel)?;
        Ok(store(&dest, &data)?)
    }

    fn local_dir(&self, _rel: &str) -> Option<PathBuf> {
        None
    }
}

// ---------------------------------------------------------------- 入口

/// ssh のリソースに使う実装。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SshImpl {
    /// ライブラリ (`SshLibView`)。
    Lib,
    /// `ssh` コマンド (`SshCmdView`)。
    Cmd,
}

/// ssh のリソースの実装を選ぶ。
/// `RVIEWER_SSH=openssh` のとき、または `~/.ssh/config` の解決結果に (接続先か ProxyJump の途中に)
/// ProxyCommand があるときは `Cmd`、それ以外は `Lib` (ProxyJump はライブラリ版で扱う)。
pub fn ssh_impl(res: &Resource, os: Os, env: &Env) -> SshImpl {
    if env.get("RVIEWER_SSH").map(str::trim) == Some("openssh") || uses_proxy_command(res, os, env)
    {
        SshImpl::Cmd
    } else {
        SshImpl::Lib
    }
}

/// ssh のリソースの View を選ぶ (`ssh_impl` の選択どおり)。
pub fn ssh_view(res: &Resource, os: Os, env: &Env) -> Box<dyn View> {
    match ssh_impl(res, os, env) {
        SshImpl::Cmd => Box::new(SshCmdView::new(res, os, osdep::cache_dir(os, env))),
        SshImpl::Lib => Box::new(SshLibView::new(res, os, env)),
    }
}

/// 接続先の設定に ProxyCommand があるか。
fn uses_proxy_command(res: &Resource, os: Os, env: &Env) -> bool {
    let dest = res.host.trim();
    let (user, host) = match dest.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, dest),
    };
    let port = res.port.trim().parse::<u16>().ok().filter(|p| *p != 0);
    remote::needs_proxy_command(os, env, host, user, port)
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
            os,
            osdep::cache_dir(os, env),
        ))),
        ResourceType::Mcp => Err(BackendError(
            "MCP のリソースには、ファイルの一覧がありません。".to_owned(),
        )),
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
        SshCmdView::with_runner(r, Os::Linux, cache.to_path_buf(), runner)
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
        let v = SshCmdView::new(
            &ssh_res("me@host", "2222", "~/work dir"),
            Os::Linux,
            tmp.path().into(),
        );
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
        let v = SshCmdView::new(&ssh_res("h", "", ""), Os::Linux, tmp.path().into());
        assert!(!v.ssh_cmd("true").contains(&"-p".to_owned()));
        assert_eq!(remote_quote(&v.remote("").unwrap()), "\"$HOME\"");
        let v = SshCmdView::new(&ssh_res("h", "", "/"), Os::Linux, tmp.path().into());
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
        assert_eq!(last, "cd -- '/x/a b' || exit 1; LC_ALL=C ls -1ApL");
    }

    #[test]
    fn test_ssh_list_failure_is_an_error() {
        // ls (や cd) の失敗は、空のフォルダではなくエラーになる。
        let tmp = tempfile::tempdir().unwrap();
        let runner: Runner =
            Arc::new(|_| Err(BackendError("ls: cannot open: Permission denied".into())));
        let v = ssh_view_with(&ssh_res("h", "", "/x"), tmp.path(), runner);
        let Err(Failure::Backend(e)) = v.list_dir("") else {
            panic!("エラーでなければならない");
        };
        assert!(e.0.contains("Permission denied"), "{e}");
    }

    /// 組み立てたリモートのコマンドを、ローカルの sh で実行する。
    #[cfg(unix)]
    fn local_sh_runner() -> Runner {
        Arc::new(|args| {
            let cmd = args.last().unwrap().clone();
            proc::run(&["sh", "-c", &cmd], None, proc::TIMEOUT)
        })
    }

    #[cfg(unix)]
    #[test]
    fn test_ssh_list_with_real_sh() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("r");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("a.txt"), "x").unwrap();
        std::os::unix::fs::symlink("nowhere", root.join("broken")).unwrap();
        let res = ssh_res("h", "", &root.to_string_lossy());
        let v = ssh_view_with(&res, tmp.path(), local_sh_runner());
        assert_eq!(
            names(&v.list_dir("").unwrap()),
            [("sub", true), ("a.txt", false), ("broken", false)]
        );
        // 無いフォルダ
        assert!(matches!(v.list_dir("nope"), Err(Failure::Backend(_))));
        // 入れるが読めないフォルダ (root は読めてしまうので確かめない)
        let locked = root.join("locked");
        fs::create_dir(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o100)).unwrap();
        let readable = fs::read_dir(&locked).is_ok();
        let r = v.list_dir("locked");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
        if !readable {
            let Err(Failure::Backend(e)) = r else {
                panic!("読めないフォルダは空でなくエラー: {r:?}");
            };
            assert!(!e.0.is_empty());
        }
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

    // `SshLibView` 以外は、xmemo に渡せる場所を返さない (通信もしない)
    #[test]
    fn test_remote_location_default() {
        let tmp = tempfile::tempdir().unwrap();
        let seen = Arc::default();
        let v = ssh_view_with(
            &ssh_res("h", "", "/x"),
            tmp.path(),
            fake(b"", Arc::clone(&seen)),
        );
        assert_eq!(v.remote_location("a.txt").unwrap(), None);
        assert!(seen.lock().unwrap().is_empty());
        let mut r = res(ResourceType::Local);
        r.path = tmp.path().to_string_lossy().into_owned();
        let v = LocalView::new(&r, Os::Linux, &Env::new(tmp.path()));
        assert_eq!(v.remote_location("a.txt").unwrap(), None);
        let v = GitView::new(
            "https://example.com/o/r.git",
            "main",
            Os::Linux,
            tmp.path().to_path_buf(),
        );
        assert_eq!(v.remote_location("a.txt").unwrap(), None);
    }

    #[test]
    fn test_read_head_default() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("a.txt"), "abcdefgh").unwrap();
        fs::write(tmp.path().join("empty"), "").unwrap();
        let mut r = res(ResourceType::Local);
        r.path = tmp.path().to_string_lossy().into_owned();
        let v = LocalView::new(&r, Os::Linux, &Env::new(tmp.path()));
        assert_eq!(v.read_head("a.txt", 5).unwrap(), b"abcde");
        assert_eq!(v.read_head("a.txt", 100).unwrap(), b"abcdefgh");
        assert_eq!(v.read_head("empty", 5).unwrap(), b"");
        assert!(matches!(v.read_head("nope", 5), Err(Failure::Backend(_))));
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
    fn test_cache_path_windows_rejections() {
        let base = Path::new("/c/files/0123456789abcdef");
        for bad in [
            "..\\..\\x",
            "d/..\\x",
            "C:\\x",
            "C:x",
            "a:b",
            "a\\b",
            "a<b",
            "a|b",
            "a?b",
            "a*b",
            "a\"b",
            "x.",
            "x ",
            "d/x./y",
            "CON",
            "con.txt",
            "d/NUL",
            "nul .txt",
            "COM1",
            "lpt9.log",
            "COM\u{B9}",
            "CONIN$",
            "a\u{1}b",
            "...",
        ] {
            assert!(cache_path(base, Os::Windows, bad).is_err(), "{bad:?}");
        }
        // Linux では `\` や `:` や予約名はただの文字 (ファイル名として正当)
        for ok in ["a\\b", "C:x", "CON", "d/NUL", "x."] {
            // Windows の `PathBuf` に足すとドライブの指定になるので、`C:x` だけは Windows では確かめられない
            if cfg!(windows) && ok == "C:x" {
                continue;
            }
            let p = cache_path(base, Os::Linux, ok).unwrap();
            assert!(p.starts_with(base), "{ok}");
        }
        // Windows でも普通の名前は通り、`..` と空は拒否
        assert_eq!(
            cache_path(base, Os::Windows, "/d//f.txt").unwrap(),
            base.join("d").join("f.txt")
        );
        assert!(cache_path(base, Os::Windows, "CONSOLE.txt").is_ok());
        assert!(cache_path(base, Os::Windows, "COM10").is_ok());
        for bad in ["../x", "a/../../x", ""] {
            assert!(cache_path(base, Os::Linux, bad).is_err(), "{bad:?}");
        }
        let e = cache_path(base, Os::Windows, "a\\b").unwrap_err();
        assert_eq!(e.0, "不正なパスです: a\\b");
    }

    #[test]
    fn test_ssh_cmd_and_git_views_reject_windows_names() {
        let tmp = tempfile::tempdir().unwrap();
        let seen = Arc::default();
        let v = SshCmdView::with_runner(
            &ssh_res("h", "", "/x"),
            Os::Windows,
            tmp.path().to_path_buf(),
            fake(b"x", Arc::clone(&seen)),
        );
        for bad in ["..\\..\\x", "C:\\x", "d/CON"] {
            let Err(Failure::Backend(e)) = v.fetch(bad) else {
                panic!("{bad}");
            };
            assert!(e.0.starts_with("不正なパスです"), "{e}");
        }
        // リモートへ取りに行かず、キャッシュにも何も作らない
        assert!(seen.lock().unwrap().is_empty());
        assert!(!tmp.path().join("files").exists());
        let g = GitView::new(
            "https://example.com/o/r.git",
            "main",
            Os::Windows,
            tmp.path().to_path_buf(),
        );
        for bad in ["..\\..\\x", "C:\\x", "d/NUL"] {
            let Err(Failure::Backend(e)) = g.fetch(bad) else {
                panic!("{bad}");
            };
            assert!(e.0.starts_with("不正なパスです"), "{e}");
        }
        assert!(!tmp.path().join("files").exists());
    }

    // Windows の長すぎるパスは、フォルダの部分だけを短くする
    #[test]
    fn test_cache_path_windows_long() {
        let base = Path::new("/cache/files/0123456789abcdef");
        let dir = "long-folder-name/".repeat(20);
        let rel = format!("{dir}Main.java");
        let p = cache_path(base, Os::Windows, &rel).unwrap();
        assert!(p.starts_with(base.join(".rviewer-long")), "{}", p.display());
        assert_eq!(p.file_name().unwrap(), "Main.java");
        assert!(p.to_string_lossy().len() <= WINDOWS_MAX_CACHE_PATH);
        // 同じパスはいつも同じ場所、別のフォルダは別の場所
        assert_eq!(p, cache_path(base, Os::Windows, &rel).unwrap());
        let other = cache_path(base, Os::Windows, &format!("x/{rel}")).unwrap();
        assert_ne!(p, other);
        // 境界: ちょうど上限なら変えない
        let room = WINDOWS_MAX_CACHE_PATH - base.to_string_lossy().len() - 1;
        for (len, kept) in [(room, true), (room + 1, false)] {
            let rel = format!("d/{}", "a".repeat(len - 2));
            let p = cache_path(base, Os::Windows, &rel).unwrap();
            assert_eq!(p == base.join("d").join(&rel[2..]), kept, "{len}");
        }
        // Linux では変えない
        assert_eq!(cache_path(base, Os::Linux, &rel).unwrap(), base.join(&rel));
    }

    #[test]
    fn test_store_concurrent_same_destination() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("d").join("same.bin");
        let hs: Vec<_> = (0..8u8)
            .map(|i| {
                let dest = dest.clone();
                std::thread::spawn(move || {
                    let data = vec![i; 256 * 1024];
                    for _ in 0..20 {
                        store(&dest, &data).unwrap();
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        // どれか 1 つの全体で、混ざっていない。一時ファイルは残らない。
        let got = fs::read(&dest).unwrap();
        assert_eq!(got.len(), 256 * 1024);
        assert!(got.iter().all(|b| *b == got[0]));
        let left: Vec<_> = fs::read_dir(dest.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, ["same.bin"]);
    }

    // 外部のアプリなどが読んでいる間でも置き換えられる
    #[test]
    fn test_store_while_reader_has_file_open() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("a.txt");
        store(&dest, b"old").unwrap();
        let mut reader = fs::File::open(&dest).unwrap();
        store(&dest, b"new").unwrap();
        // 開いていたハンドルからは古い中身、パスからは新しい中身が読める
        let mut got = String::new();
        std::io::Read::read_to_string(&mut reader, &mut got).unwrap();
        assert_eq!(got, "old");
        assert_eq!(fs::read(&dest).unwrap(), b"new");
    }

    #[test]
    fn test_store_failure_leaves_no_temp() {
        let tmp = tempfile::tempdir().unwrap();
        // 空でないフォルダには置き換えられない
        let dest = tmp.path().join("d");
        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("keep.txt"), "x").unwrap();
        let e = store(&dest, b"data").unwrap_err();
        assert!(e.0.starts_with(&format!("{}: ", dest.display())), "{e}");
        let left: Vec<_> = fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, ["d"]);
        assert!(dest.join("keep.txt").exists());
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
    fn make_view_rejects_mcp() {
        let tmp = tempfile::tempdir().unwrap();
        let r = res(ResourceType::Mcp);
        let got = make_view(&r, "", Os::Linux, &Env::new(tmp.path()));
        assert_eq!(
            got.err().map(|e| e.0).as_deref(),
            Some("MCP のリソースには、ファイルの一覧がありません。")
        );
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

    #[test]
    fn versioned_copies_are_reused_numbered_and_pruned() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let put = |data: &str, now: SystemTime| {
            let mut t = temp_for(&dir.join("a.xlsx")).unwrap();
            t.write_all(data.as_bytes()).unwrap();
            place_version(t, Os::Linux, dir, "a.xlsx", now).unwrap()
        };
        let now = SystemTime::now();
        let first = put("one", now);
        assert_eq!(first, dir.join("a.xlsx"));
        assert_eq!(put("one", now), first);
        let second = put("two", now);
        assert_eq!(second, dir.join("a (2).xlsx"));
        assert_eq!(put("one", now), first);
        assert_eq!(fs::read_to_string(&first).unwrap(), "one");
        // 8 日後: 開くもの以外の古い写しは消える
        let later = now + Duration::from_secs(8 * 24 * 60 * 60);
        assert_eq!(put("two", later), second);
        assert!(!first.exists() && second.exists());
        assert_eq!(put("three", later), first);
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
    }

    #[test]
    fn versioned_copies_made_concurrently_share_one_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::thread::scope(|s| {
            for i in 0..8 {
                s.spawn(move || {
                    let mut t = temp_for(&dir.join("a.pdf")).unwrap();
                    t.write_all(format!("{}", i % 2).as_bytes()).unwrap();
                    place_version(t, Os::Linux, dir, "a.pdf", SystemTime::now()).unwrap();
                });
            }
        });
        assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
    }

    #[test]
    fn version_names_fit_the_length_limits() {
        let dir = Path::new("c");
        let name = |os, n: &str, i| version_name(os, dir, n, i).unwrap();
        assert_eq!(name(Os::Linux, "a.tar.pdf", 3), "a.tar (3).pdf");
        assert_eq!(name(Os::Linux, ".pdf", 2), ".pdf (2)");
        let long = format!("{}.xlsx", "x".repeat(250));
        let v = name(Os::Linux, &long, 2);
        assert!(v.len() == 255 && v.ends_with(" (2).xlsx"));
        let v = name(Os::Windows, &long, 2);
        assert!(dir.join(&v).to_string_lossy().len() <= WINDOWS_MAX_CACHE_PATH);
        assert!(v.ends_with(" (2).xlsx"));
        assert!(version_name(Os::Windows, Path::new(&"d".repeat(240)), "a.pdf", 1).is_err());
    }
}
