//! ファイルを開く処理 (xviewer の opener.py の、Markdown の HTML 化を除いた部分)。
//!
//! - Markdown         → HTML にしてブラウザで開く (開けなければ関連付けアプリ)
//! - その他のテキスト → テキストを開くコマンド (`memo_command`) へ渡す
//! - テキスト以外     → 拡張子に関連付けられたアプリで開く
//!
//! 起動の部分は `Launcher` に分けてあり、テストでは何も起動しない偽物に差し替える。

use std::borrow::Cow;
use std::io::Read;
use std::path::{Path, PathBuf};

use encoding_rs::{EUC_JP, SHIFT_JIS};

use crate::config;
use crate::osdep::{self, Env, Os};
use crate::preview::{self, HtmlMode, RenderOptions};
use crate::proc::{self, BackendError};

const MARKDOWN_EXTS: &[&str] = &[".md", ".markdown", ".mdown", ".mkd", ".mkdn"];

const TEXT_EXTS: &[&str] = &[
    ".txt",
    ".text",
    ".log",
    ".csv",
    ".tsv",
    ".ini",
    ".cfg",
    ".conf",
    ".config",
    ".toml",
    ".yaml",
    ".yml",
    ".json",
    ".jsonc",
    ".xml",
    ".xsd",
    ".xsl",
    ".xslt",
    ".sln",
    ".csproj",
    ".vbproj",
    ".vcxproj",
    ".code-workspace",
    ".html",
    ".htm",
    ".css",
    ".scss",
    ".less",
    ".svg",
    ".py",
    ".pyw",
    ".pyi",
    ".rb",
    ".pl",
    ".pm",
    ".php",
    ".js",
    ".mjs",
    ".cjs",
    ".ts",
    ".tsx",
    ".jsx",
    ".c",
    ".h",
    ".cc",
    ".cpp",
    ".cxx",
    ".hpp",
    ".hh",
    ".cs",
    ".java",
    ".kt",
    ".kts",
    ".go",
    ".rs",
    ".swift",
    ".m",
    ".mm",
    ".scala",
    ".lua",
    ".tcl",
    ".tk",
    ".groovy",
    ".gvy",
    ".r",
    ".jl",
    ".dart",
    ".vb",
    ".vbs",
    ".bas",
    ".f90",
    ".sh",
    ".bash",
    ".zsh",
    ".fish",
    ".ps1",
    ".psm1",
    ".bat",
    ".cmd",
    ".sql",
    ".rst",
    ".adoc",
    ".tex",
    ".org",
    ".diff",
    ".patch",
    ".properties",
    ".env",
    ".gitignore",
    ".gitattributes",
    ".editorconfig",
    ".dockerfile",
    ".mk",
    ".cmake",
    ".gradle",
    ".vue",
    ".svelte",
    ".el",
    ".vim",
    ".service",
    ".desktop",
];

const TEXT_NAMES: &[&str] = &[
    "makefile",
    "dockerfile",
    "license",
    "licence",
    "readme",
    "changelog",
    "authors",
    "copying",
    "todo",
    "news",
    "install",
    "gemfile",
    "rakefile",
    "procfile",
    "vagrantfile",
    "cmakelists.txt",
];

const BINARY_EXTS: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".gif", ".bmp", ".ico", ".webp", ".tif", ".tiff", ".pdf", ".zip",
    ".gz", ".tgz", ".bz2", ".xz", ".7z", ".rar", ".tar", ".exe", ".dll", ".so", ".dylib", ".o",
    ".a", ".lib", ".class", ".jar", ".pyc", ".doc", ".docx", ".xls", ".xlsx", ".xlsm", ".ppt",
    ".pptx", ".odt", ".ods", ".odp", ".mp3", ".mp4", ".wav", ".flac", ".ogg", ".avi", ".mkv",
    ".mov", ".wmv", ".ttf", ".otf", ".woff", ".woff2", ".msi", ".iso", ".db", ".sqlite",
];

/// 中身を見て判断するときに読む先頭のバイト数。
pub(crate) const SNIFF_LEN: usize = 8192;

/// 小文字にした拡張子 (`.` 付き)。無ければ空。
pub(crate) fn suffix_lower(name: &str) -> String {
    Path::new(name)
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
        .unwrap_or_default()
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Markdown の拡張子か (大文字小文字を区別しない)。
pub fn is_markdown(name: &str) -> bool {
    MARKDOWN_EXTS.contains(&suffix_lower(name).as_str())
}

/// 拡張子と名前だけで決めた、テキストかどうか。決まらなければ (中身を見る必要があれば) None。
pub fn text_by_name(name: &str) -> Option<bool> {
    let suffix = suffix_lower(name);
    if TEXT_EXTS.contains(&suffix.as_str())
        || MARKDOWN_EXTS.contains(&suffix.as_str())
        || TEXT_NAMES.contains(&name.to_lowercase().as_str())
    {
        return Some(true);
    }
    BINARY_EXTS.contains(&suffix.as_str()).then_some(false)
}

/// テキストか。拡張子と名前で判断し、分からなければ先頭を読んで判断する。読めなければ false。
pub fn is_text_file(path: &Path) -> bool {
    if let Some(text) = text_by_name(&file_name_of(path)) {
        return text;
    }
    let Ok(f) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = Vec::with_capacity(SNIFF_LEN);
    if f.take(SNIFF_LEN as u64).read_to_end(&mut head).is_err() {
        return false;
    }
    looks_like_text(&head)
}

/// utf-8、cp932、euc-jp の順に、エラー無しで読めた結果。
fn decode_known(data: &[u8]) -> Option<Cow<'_, str>> {
    if let Ok(s) = std::str::from_utf8(data) {
        return Some(Cow::Borrowed(s));
    }
    SHIFT_JIS
        .decode_without_bom_handling_and_without_replacement(data)
        .or_else(|| EUC_JP.decode_without_bom_handling_and_without_replacement(data))
}

/// 先頭の数 KB (最大 8192 バイト) がテキストに見えるか。
/// 空は text。BOM があれば text、NUL があれば text でない。
/// 8192 バイトに達しているときは、末尾で多バイト文字が切れていてもよいよう末尾の 4 バイトを落とす。
pub fn looks_like_text(data: &[u8]) -> bool {
    if data.is_empty() {
        return true;
    }
    if data.starts_with(&[0xef, 0xbb, 0xbf])
        || data.starts_with(&[0xff, 0xfe])
        || data.starts_with(&[0xfe, 0xff])
    {
        return true;
    }
    if data.contains(&0) {
        return false;
    }
    let body = if data.len() < SNIFF_LEN {
        data
    } else {
        &data[..data.len() - 4]
    };
    decode_known(body).is_some()
}

/// バイト列を文字列にする。UTF-8 の BOM は外す。utf-8、cp932、euc-jp の順に試し、
/// どれもだめなら UTF-8 として不正な部分を置き換える。
pub fn decode_text(data: &[u8]) -> String {
    if let Some(rest) = data.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    match decode_known(data) {
        Some(s) => s.into_owned(),
        None => String::from_utf8_lossy(data).into_owned(),
    }
}

// ---------------------------------------------------------------- memo コマンド

/// POSIX の shlex.split 相当。引用符が閉じていなければ None。
fn split_posix(s: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut have = false; // 空の引用符 ("") も 1 つの語になる
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if have {
                    out.push(std::mem::take(&mut cur));
                    have = false;
                }
            }
            '\\' => {
                cur.push(chars.next()?);
                have = true;
            }
            '\'' => {
                have = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        ch => cur.push(ch),
                    }
                }
            }
            '"' => {
                have = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => {
                            let n = chars.next()?;
                            if n != '"' && n != '\\' {
                                cur.push('\\');
                            }
                            cur.push(n);
                        }
                        ch => cur.push(ch),
                    }
                }
            }
            c => {
                cur.push(c);
                have = true;
            }
        }
    }
    if have {
        out.push(cur);
    }
    Some(out)
}

/// Python の `shlex.split(posix=False)` 相当 (Windows 用)。引用符は語の先頭にあるときだけ効き、
/// 引用符ごと 1 語にする。バックスラッシュは特別扱いしない。引用符が閉じていなければ None。
fn split_windows(s: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut chars = s.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        let Some(&first) = chars.peek() else { break };
        let mut tok = String::new();
        if first == '"' || first == '\'' {
            tok.push(chars.next()?);
            loop {
                let c = chars.next()?;
                tok.push(c);
                if c == first {
                    break;
                }
            }
        } else {
            while let Some(c) = chars.next_if(|c| !c.is_whitespace()) {
                tok.push(c);
            }
        }
        out.push(tok);
    }
    Some(out)
}

/// memo_command の文字列をコマンドと引数に分解する (`{file}` はそのまま)。
/// 分解は Linux が POSIX の shlex、Windows がクォートを外す形 (両方の OS の動きを `os` で選べる)。
/// 空なら `config::DEFAULT_MEMO_COMMAND` だけ。引用符が閉じていなければ `BackendError`。
pub(crate) fn split_memo_command(os: Os, template: &str) -> Result<Vec<String>, BackendError> {
    let parts = match os {
        Os::Linux => split_posix(template),
        Os::Windows => split_windows(template).map(|v| {
            v.into_iter()
                .map(|p| {
                    if p.len() >= 2 && p.starts_with('"') && p.ends_with('"') {
                        p[1..p.len() - 1].to_owned()
                    } else {
                        p
                    }
                })
                .collect()
        }),
    };
    let mut parts =
        parts.ok_or_else(|| BackendError::new("テキストを開くコマンドの引用符が閉じていません"))?;
    if parts.is_empty() {
        parts.push(config::DEFAULT_MEMO_COMMAND.to_owned());
    }
    Ok(parts)
}

/// memo_command の文字列からコマンドを組み立てる。`{file}` を含む要素はそこを置き換え、無ければ末尾に足す。
/// 分解は `split_memo_command`。
pub fn build_memo_command(
    os: Os,
    template: &str,
    path: &Path,
) -> Result<Vec<String>, BackendError> {
    let mut parts = split_memo_command(os, template)?;
    let file = path.to_string_lossy();
    if parts.iter().any(|p| p.contains("{file}")) {
        Ok(parts
            .into_iter()
            .map(|p| p.replace("{file}", &file))
            .collect())
    } else {
        parts.push(file.into_owned());
        Ok(parts)
    }
}

// ---------------------------------------------------------------- 起動

/// 外部のものを起動する部分。実装を差し替えると、テストで何も起動せずに振り分けを確かめられる。
pub trait Launcher {
    /// コマンドが PATH 上かファイルとして存在するか。
    fn command_exists(&self, cmd: &str) -> bool;
    /// コマンドを rviewer から切り離して起動する (待たない)。
    fn spawn(&self, cmd: &[String]) -> Result<(), BackendError>;
    /// 拡張子に関連付けられたアプリで開く (待たない)。
    fn open_associated(&self, path: &Path) -> Result<(), BackendError>;
    /// 既定のブラウザで URL を開く。Markdown の HTML を開くのに使う。
    fn open_browser(&self, url: &str) -> Result<(), BackendError>;
}

/// 実際に起動する `Launcher`。
pub struct SystemLauncher {
    pub os: Os,
}

impl SystemLauncher {
    pub fn new() -> Self {
        SystemLauncher { os: Os::current() }
    }
}

impl Default for SystemLauncher {
    fn default() -> Self {
        Self::new()
    }
}

fn is_executable_file(p: &Path) -> bool {
    let Ok(md) = std::fs::metadata(p) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        md.is_file() && md.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        md.is_file()
    }
}

/// PATH からコマンドを探し、見つけたパスを返す (shutil.which 相当)。区切りを含むコマンドは PATH を見ない。
/// Windows は PATHEXT も試し、拡張子を付けて見つかったときは、付けた後のパスを返す。
pub(crate) fn find_command(os: Os, cmd: &str) -> Option<PathBuf> {
    let exts: Vec<String> = if os == Os::Windows {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned())
            .split(';')
            .map(str::to_owned)
            .collect()
    } else {
        Vec::new()
    };
    let candidates = |base: PathBuf| -> Option<PathBuf> {
        if is_executable_file(&base) {
            return Some(base);
        }
        exts.iter()
            .map(|e| PathBuf::from(format!("{}{}", base.display(), e)))
            .find(|p| is_executable_file(p))
    };
    if cmd.contains('/') || (os == Os::Windows && cmd.contains('\\')) {
        return candidates(PathBuf::from(cmd));
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|d| candidates(d.join(cmd)))
}

impl Launcher for SystemLauncher {
    fn command_exists(&self, cmd: &str) -> bool {
        find_command(self.os, cmd).is_some() || Path::new(cmd).is_file()
    }

    fn spawn(&self, cmd: &[String]) -> Result<(), BackendError> {
        proc::spawn_detached(cmd, None)
    }

    fn open_associated(&self, path: &Path) -> Result<(), BackendError> {
        match self.os {
            Os::Windows => osdep::open_path(path).map_err(|e| {
                BackendError(format!(
                    "関連付けられたアプリで開けません: {}: {e}",
                    path.display()
                ))
            }),
            Os::Linux => proc::spawn_detached(
                &["xdg-open".to_owned(), path.to_string_lossy().into_owned()],
                None,
            ),
        }
    }

    fn open_browser(&self, url: &str) -> Result<(), BackendError> {
        osdep::open_url(url).map_err(|e| BackendError(format!("ブラウザで開けません: {url}: {e}")))
    }
}

// ---------------------------------------------------------------- 開く

/// 何で開いたか。ステータス バーの文言 (`status_text`) の元になる。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenedWith {
    /// memo コマンド (コマンド名)。
    Memo(String),
    /// memo コマンドに、写しではなくサーバーのファイルの場所を渡した (コマンド名)。
    MemoRemote(String),
    /// メモ帳 (Windows でテキストを開くコマンドが無いとき)。
    Notepad,
    /// 拡張子に関連付けられたアプリ。
    Associated,
    /// ブラウザ (Markdown の HTML を開いたとき)。
    Browser,
}

impl OpenedWith {
    /// 「<name> を <ここ> で開きました」の `<ここ>`。xviewer と同じ文言。
    pub fn label(&self) -> &str {
        match self {
            OpenedWith::Memo(cmd) | OpenedWith::MemoRemote(cmd) => cmd,
            OpenedWith::Notepad => "notepad",
            OpenedWith::Associated => "関連付けられたアプリ",
            OpenedWith::Browser => "ブラウザ",
        }
    }

    /// ステータス バーに出す文言。
    pub fn status_text(&self, name: &str) -> String {
        let text = format!("{name} を {} で開きました", self.label());
        match self {
            // 保存するとサーバーのファイルが変わるので、写しと見分けられるようにする。
            OpenedWith::MemoRemote(_) => format!("{text} (サーバーのファイル)"),
            _ => text,
        }
    }
}

/// `open_file` の設定。`config::Config` の値から作る。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenOptions {
    /// memo コマンドの文字列 (`memo_command`)。
    pub memo_command: String,
    /// Markdown に行番号を付けるか。
    pub markdown_line_numbers: bool,
    /// Markdown の HTML の扱い (`safe` / `text` / `raw`。不明な値は `safe`)。
    pub markdown_html: String,
    /// Markdown の `<base>` にするフォルダ。ローカルのファイルのときだけ渡す (None なら `<base>` を置かない)。
    pub base_dir: Option<PathBuf>,
    /// Markdown の HTML から手元のファイルを参照してよいか ([`RenderOptions::local_files`])。
    pub markdown_local_files: bool,
}

impl Default for OpenOptions {
    fn default() -> Self {
        OpenOptions {
            memo_command: config::DEFAULT_MEMO_COMMAND.to_owned(),
            markdown_line_numbers: true,
            markdown_html: "safe".to_owned(),
            base_dir: None,
            markdown_local_files: true,
        }
    }
}

/// テキストを `memo_command` のコマンドで開く。コマンドが無ければ、Windows はメモ帳、Linux は関連付けられたアプリで開く。
pub fn send_to_memo(
    os: Os,
    launcher: &dyn Launcher,
    path: &Path,
    template: &str,
) -> Result<OpenedWith, BackendError> {
    if let Some(how) = send_to_editor(os, launcher, path, template)? {
        return Ok(how);
    }
    launcher.open_associated(path)?;
    Ok(OpenedWith::Associated)
}

/// テキストを、`memo_command` のコマンドか、メモ帳 (Windows) で開く。関連付けられたアプリには回さない
/// (スクリプトが実行されうる)。Linux でコマンドが無ければ、何も起動せずに None。
pub fn send_to_editor(
    os: Os,
    launcher: &dyn Launcher,
    path: &Path,
    template: &str,
) -> Result<Option<OpenedWith>, BackendError> {
    let cmd = build_memo_command(os, template, path)?;
    if launcher.command_exists(&cmd[0]) {
        launcher.spawn(&cmd)?;
        return Ok(Some(OpenedWith::Memo(cmd[0].clone())));
    }
    if os == Os::Windows {
        launcher.spawn(&[
            "notepad.exe".to_owned(),
            path.to_string_lossy().into_owned(),
        ])?;
        return Ok(Some(OpenedWith::Notepad));
    }
    Ok(None)
}

/// サーバー上の場所 (`/ssh:...`) を `memo_command` のコマンドに渡す。コマンドは xmemo であること
/// (呼び出し側が確かめる)。コマンドが無ければ、何も起動せずに None (写しを開く流れに進む)。
pub fn send_location_to_memo(
    os: Os,
    launcher: &dyn Launcher,
    location: &str,
    template: &str,
) -> Result<Option<OpenedWith>, BackendError> {
    let cmd = build_memo_command(os, template, Path::new(location))?;
    if !launcher.command_exists(&cmd[0]) {
        return Ok(None);
    }
    launcher.spawn(&cmd)?;
    Ok(Some(OpenedWith::MemoRemote(cmd[0].clone())))
}

/// Markdown を HTML にしてキャッシュに書き、ブラウザで開く (xviewer の `open_markdown`)。
/// 書き先は `cache_dir/html/<sha1(path)[:16]>/<stem>.html`。ブラウザで開けなければ関連付けアプリで開く。
/// 書いた HTML のパスを返す。
pub fn open_markdown(
    os: Os,
    env: &Env,
    launcher: &dyn Launcher,
    path: &Path,
    options: &OpenOptions,
) -> Result<PathBuf, BackendError> {
    let data = std::fs::read(path)
        .map_err(|e| BackendError(format!("読めません: {}: {e}", path.display())))?;
    let mermaid = preview::mermaid_src(os, env);
    let render = RenderOptions {
        mermaid_src: &mermaid,
        line_numbers: options.markdown_line_numbers,
        html_mode: HtmlMode::normalize(&options.markdown_html),
        nonce: None,
        local_files: options.markdown_local_files,
    };
    let doc = preview::render_html(
        &decode_text(&data),
        &file_name_of(path),
        options.base_dir.as_deref(),
        &render,
    )
    .map_err(|e| BackendError(e.to_string()))?;
    let out = preview::preview_file(&osdep::cache_dir(os, env), path);
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| BackendError(format!("作れません: {}: {e}", dir.display())))?;
    }
    std::fs::write(&out, doc)
        .map_err(|e| BackendError(format!("書けません: {}: {e}", out.display())))?;
    if launcher
        .open_browser(&preview::path_to_file_uri(&out))
        .is_err()
    {
        launcher.open_associated(&out)?;
    }
    Ok(out)
}

/// 種類に応じて開く。起動の部分、OS、環境 (キャッシュとデータの場所) を指定できる版 (テスト用)。
pub fn open_file_in(
    os: Os,
    env: &Env,
    launcher: &dyn Launcher,
    path: &Path,
    options: &OpenOptions,
) -> Result<OpenedWith, BackendError> {
    if is_markdown(&file_name_of(path)) {
        open_markdown(os, env, launcher, path, options)?;
        return Ok(OpenedWith::Browser);
    }
    if is_text_file(path) {
        return send_to_memo(os, launcher, path, &options.memo_command);
    }
    launcher.open_associated(path)?;
    Ok(OpenedWith::Associated)
}

/// 種類に応じて開く。起動の部分と OS を指定できる版。環境は実際のプロセスのもの。
/// テストで Markdown を開くときは `open_file_in` を使う (実際のキャッシュに書かないため)。
pub fn open_file_with(
    os: Os,
    launcher: &dyn Launcher,
    path: &Path,
    options: &OpenOptions,
) -> Result<OpenedWith, BackendError> {
    open_file_in(os, &Env::from_process(), launcher, path, options)
}

/// 種類に応じて開く (Markdown → ブラウザ、テキスト → `memo_command` のコマンド、それ以外 → 関連付けアプリ)。
/// 何で開いたかを返す。
pub fn open_file(path: &Path, options: &OpenOptions) -> Result<OpenedWith, BackendError> {
    let launcher = SystemLauncher::new();
    open_file_with(launcher.os, &launcher, path, options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::fs;

    const LIN: Os = Os::Linux;
    const WIN: Os = Os::Windows;

    /// 何も起動せず、呼び出しを記録するだけの Launcher。
    #[derive(Default)]
    struct Fake {
        existing: Vec<String>,
        spawned: RefCell<Vec<Vec<String>>>,
        associated: RefCell<Vec<PathBuf>>,
        browser: RefCell<Vec<String>>,
        /// true なら `open_browser` が失敗する。
        browser_fails: bool,
    }

    impl Fake {
        fn with_cmd(cmd: &str) -> Self {
            Fake {
                existing: vec![cmd.to_owned()],
                ..Default::default()
            }
        }
    }

    impl Launcher for Fake {
        fn command_exists(&self, cmd: &str) -> bool {
            self.existing.iter().any(|c| c == cmd)
        }
        fn spawn(&self, cmd: &[String]) -> Result<(), BackendError> {
            self.spawned.borrow_mut().push(cmd.to_vec());
            Ok(())
        }
        fn open_associated(&self, path: &Path) -> Result<(), BackendError> {
            self.associated.borrow_mut().push(path.to_path_buf());
            Ok(())
        }
        fn open_browser(&self, url: &str) -> Result<(), BackendError> {
            self.browser.borrow_mut().push(url.to_owned());
            if self.browser_fails {
                return Err(BackendError::new("ブラウザを開けない"));
            }
            Ok(())
        }
    }

    fn mk(dir: &Path, name: &str, data: &[u8]) -> PathBuf {
        let p = dir.join(name);
        fs::write(&p, data).unwrap();
        p
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    // test_is_text
    #[test]
    fn is_text() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        assert!(is_text_file(&mk(d, "a.py", b"\0"))); // 拡張子優先
        assert!(!is_text_file(&mk(d, "a.png", b"abc")));
        assert!(is_text_file(&mk(d, "Makefile", b"all:\n")));
        let (sjis, _, _) = SHIFT_JIS.encode("日本語");
        assert!(is_text_file(&mk(d, "noext", &sjis)));
        assert!(!is_text_file(&mk(d, "blob", b"\x00\x01\x02")));
        assert!(is_text_file(&mk(d, "empty", b"")));
    }

    #[test]
    fn is_text_missing_file_is_false() {
        let t = tempfile::tempdir().unwrap();
        assert!(!is_text_file(&t.path().join("nothing")));
    }

    #[test]
    fn looks_like_text_cases() {
        assert!(looks_like_text(b""));
        assert!(looks_like_text(b"\xef\xbb\xbfabc\0"));
        assert!(looks_like_text(b"\xff\xfea\0"));
        assert!(!looks_like_text(b"ab\0c"));
        assert!(!looks_like_text(b"\xff\xff\xff"));
        let (eucjp, _, _) = EUC_JP.encode("日本語のテキスト");
        assert!(looks_like_text(&eucjp));
    }

    // 8192 バイトに達していれば、末尾の 4 バイトは見ない。8192 未満なら全体を見る
    #[test]
    fn looks_like_text_truncated_tail() {
        let mut data = vec![b'a'; SNIFF_LEN - 4];
        data.extend_from_slice(b"\xff\xff\xff\xff"); // どの文字コードでも不正
        assert_eq!(data.len(), SNIFF_LEN);
        assert!(looks_like_text(&data));
        let mut short = vec![b'a'; 10];
        short.extend_from_slice(b"\xff\xff\xff\xff");
        assert!(!looks_like_text(&short));
        // 末尾の 4 バイトより前が不正なら、8192 バイトでも false
        let mut bad = vec![b'a'; SNIFF_LEN];
        bad[100] = 0xff;
        bad[101] = 0xff;
        assert!(!looks_like_text(&bad));
    }

    #[test]
    fn is_text_sniffs_only_head() {
        let t = tempfile::tempdir().unwrap();
        let mut data = vec![b'a'; SNIFF_LEN];
        data.push(0); // 8192 バイトより後の NUL は見ない
        assert!(is_text_file(&mk(t.path(), "big", &data)));
    }

    #[test]
    fn decode_text_cases() {
        assert_eq!(decode_text(b"\xef\xbb\xbfabc"), "abc");
        assert_eq!(decode_text("日本語".as_bytes()), "日本語");
        let (sjis, _, _) = SHIFT_JIS.encode("日本語");
        assert_eq!(decode_text(&sjis), "日本語");
        let (eucjp, _, _) = EUC_JP.encode("ｱ日本語のテキスト");
        assert_eq!(decode_text(&eucjp), "ｱ日本語のテキスト");
        assert_eq!(decode_text(b"\xff\xffa"), "\u{fffd}\u{fffd}a");
    }

    #[test]
    fn text_by_name_cases() {
        assert_eq!(text_by_name("a.txt"), Some(true));
        assert_eq!(text_by_name("Makefile"), Some(true));
        assert_eq!(text_by_name("a.png"), Some(false));
        assert_eq!(text_by_name("data"), None);
        assert_eq!(text_by_name("a.xyz"), None);
    }

    #[test]
    fn send_location_to_memo_builds_the_command() {
        let loc = "/ssh:user@test#22:/home/user/メモ 1.txt";
        for os in [LIN, WIN] {
            let f = Fake::with_cmd("xmemo");
            let how = send_location_to_memo(os, &f, loc, "xmemo").unwrap();
            let how = how.unwrap();
            assert_eq!(how, OpenedWith::MemoRemote("xmemo".to_owned()));
            assert_eq!(
                how.status_text("a.txt"),
                "a.txt を xmemo で開きました (サーバーのファイル)"
            );
            send_location_to_memo(os, &f, loc, "xmemo {file} -x").unwrap();
            assert_eq!(
                *f.spawned.borrow(),
                vec![s(&["xmemo", loc]), s(&["xmemo", loc, "-x"])]
            );
            // コマンドが無ければ、何も起動しない
            let f = Fake::default();
            assert_eq!(send_location_to_memo(os, &f, loc, "xmemo").unwrap(), None);
            assert!(f.spawned.borrow().is_empty());
            assert!(f.associated.borrow().is_empty());
        }
    }

    // test_is_markdown
    #[test]
    fn is_markdown_cases() {
        assert!(is_markdown("README.MD"));
        assert!(!is_markdown("a.txt"));
        assert!(is_markdown("a.markdown"));
        assert!(!is_markdown("md"));
    }

    // test_memo_command の build_memo_command の部分
    #[test]
    fn memo_command_build() {
        let p = Path::new("/t/a.txt");
        assert_eq!(
            build_memo_command(LIN, "xmemo", p).unwrap(),
            s(&["xmemo", "/t/a.txt"])
        );
        assert_eq!(
            build_memo_command(LIN, "ed -x {file} -y", p).unwrap(),
            s(&["ed", "-x", "/t/a.txt", "-y"])
        );
        assert_eq!(
            build_memo_command(LIN, "  ", p).unwrap(),
            s(&["xmemo", "/t/a.txt"])
        );
        assert_eq!(
            build_memo_command(LIN, "ed --f={file}", p).unwrap(),
            s(&["ed", "--f=/t/a.txt"])
        );
    }

    #[test]
    fn memo_command_posix_quotes() {
        let p = Path::new("/t/a.txt");
        assert_eq!(
            build_memo_command(LIN, "'my ed' \"a b\" c\\ d \"\"", p).unwrap(),
            s(&["my ed", "a b", "c d", "", "/t/a.txt"])
        );
        assert!(build_memo_command(LIN, "ed 'x", p).is_err());
        assert!(build_memo_command(LIN, "ed \"x", p).is_err());
    }

    #[test]
    fn memo_command_windows_strips_quotes() {
        let p = Path::new("C:\\t\\a.txt");
        assert_eq!(
            build_memo_command(WIN, "\"C:\\Program Files\\ed\\ed.exe\" -x", p).unwrap(),
            s(&["C:\\Program Files\\ed\\ed.exe", "-x", "C:\\t\\a.txt"])
        );
        // バックスラッシュは特別扱いしない
        assert_eq!(
            build_memo_command(WIN, "C:\\ed\\ed.exe {file}", p).unwrap(),
            s(&["C:\\ed\\ed.exe", "C:\\t\\a.txt"])
        );
        assert_eq!(
            build_memo_command(WIN, "", p).unwrap(),
            s(&["xmemo", "C:\\t\\a.txt"])
        );
        // 単引用符の語は引用符が残る (Python の posix=False と同じ)
        assert_eq!(
            build_memo_command(WIN, "'a b' x", p).unwrap(),
            s(&["'a b'", "x", "C:\\t\\a.txt"])
        );
        assert!(build_memo_command(WIN, "\"ed", p).is_err());
    }

    // test_memo_command の open_file の部分
    #[test]
    fn open_text_goes_to_memo() {
        let t = tempfile::tempdir().unwrap();
        let p = mk(t.path(), "a.txt", b"x");
        let f = Fake::with_cmd("xmemo");
        let how = open_file_with(LIN, &f, &p, &OpenOptions::default()).unwrap();
        assert_eq!(how, OpenedWith::Memo("xmemo".to_owned()));
        assert_eq!(how.label(), "xmemo");
        assert_eq!(how.status_text("a.txt"), "a.txt を xmemo で開きました");
        assert_eq!(
            *f.spawned.borrow(),
            vec![vec!["xmemo".to_owned(), p.to_string_lossy().into_owned()]]
        );
        assert!(f.associated.borrow().is_empty());
    }

    #[test]
    fn open_text_path_with_space_and_japanese() {
        let t = tempfile::tempdir().unwrap();
        let p = mk(t.path(), "メモ 1.txt", b"x");
        for os in [LIN, WIN] {
            let f = Fake::with_cmd("xmemo");
            assert_eq!(
                open_file_with(os, &f, &p, &OpenOptions::default()).unwrap(),
                OpenedWith::Memo("xmemo".to_owned())
            );
            assert_eq!(
                *f.spawned.borrow(),
                vec![vec!["xmemo".to_owned(), p.to_string_lossy().into_owned()]]
            );
            assert!(f.associated.borrow().is_empty());
        }
    }

    #[test]
    fn memo_command_template_is_used() {
        let t = tempfile::tempdir().unwrap();
        let p = mk(t.path(), "a.txt", b"x");
        let f = Fake::with_cmd("ed");
        let o = OpenOptions {
            memo_command: "ed -x {file}".to_owned(),
            ..Default::default()
        };
        assert_eq!(
            open_file_with(LIN, &f, &p, &o).unwrap(),
            OpenedWith::Memo("ed".to_owned())
        );
        assert_eq!(
            f.spawned.borrow()[0],
            vec![
                "ed".to_owned(),
                "-x".to_owned(),
                p.to_string_lossy().into_owned()
            ]
        );
    }

    #[test]
    fn missing_memo_falls_back() {
        let t = tempfile::tempdir().unwrap();
        let p = mk(t.path(), "a.txt", b"x");
        let path = p.to_string_lossy().into_owned();
        // Linux: 関連付けアプリ
        let f = Fake::default();
        let how = open_file_with(LIN, &f, &p, &OpenOptions::default()).unwrap();
        assert_eq!(how, OpenedWith::Associated);
        assert_eq!(
            how.status_text("a.txt"),
            "a.txt を 関連付けられたアプリ で開きました"
        );
        assert!(f.spawned.borrow().is_empty());
        assert_eq!(*f.associated.borrow(), vec![p.clone()]);
        // Windows: メモ帳
        let f = Fake::default();
        let how = open_file_with(WIN, &f, &p, &OpenOptions::default()).unwrap();
        assert_eq!(how, OpenedWith::Notepad);
        assert_eq!(how.label(), "notepad");
        assert_eq!(
            *f.spawned.borrow(),
            vec![vec!["notepad.exe".to_owned(), path]]
        );
        assert!(f.associated.borrow().is_empty());
    }

    // memo が実在するファイルならそれで開く (PATH に無くても)
    #[test]
    fn system_launcher_command_exists_by_file() {
        let t = tempfile::tempdir().unwrap();
        let p = mk(t.path(), "myedit", b"");
        let l = SystemLauncher::new();
        assert!(l.command_exists(&p.to_string_lossy()));
        assert!(!l.command_exists(&t.path().join("nope").to_string_lossy()));
        assert!(!l.command_exists("rviewer-no-such-command-xyz"));
    }

    // test_binary_goes_to_associated_app
    #[test]
    fn binary_goes_to_associated_app() {
        let t = tempfile::tempdir().unwrap();
        let p = mk(t.path(), "x.pdf", b"%PDF");
        let f = Fake::with_cmd("xmemo");
        let how = open_file_with(LIN, &f, &p, &OpenOptions::default()).unwrap();
        assert_eq!(how, OpenedWith::Associated);
        assert_eq!(*f.associated.borrow(), vec![p]);
        assert!(f.spawned.borrow().is_empty());
    }

    #[test]
    fn unknown_binary_content_goes_to_associated_app() {
        let t = tempfile::tempdir().unwrap();
        let p = mk(t.path(), "blob", b"\x00\x01\x02");
        let f = Fake::with_cmd("xmemo");
        assert_eq!(
            open_file_with(LIN, &f, &p, &OpenOptions::default()).unwrap(),
            OpenedWith::Associated
        );
    }

    /// RVIEWER_DIR を一時ディレクトリに向けた環境 (キャッシュは `<dir>/cache`、データは `<dir>/data`)。
    fn iso_env(dir: &Path) -> Env {
        Env::new(dir).with("RVIEWER_DIR", dir.to_str().unwrap())
    }

    /// ブラウザに渡した URL (`file://...`) の HTML を読む (Unix の file URL の形)。
    #[cfg(unix)]
    fn browsed_html(f: &Fake, i: usize) -> String {
        let url = f.browser.borrow()[i].clone();
        let p = url.strip_prefix("file://").unwrap();
        fs::read_to_string(p).unwrap()
    }

    // test_open_markdown (S8 の markdown_goes_to_memo_until_s9 をこの動きに直したもの)
    #[cfg(unix)]
    #[test]
    fn markdown_opens_in_browser() {
        let t = tempfile::tempdir().unwrap();
        let env = iso_env(t.path());
        let p = mk(t.path(), "r.md", b"hi *there*");
        let f = Fake::with_cmd("xmemo");
        let how = open_file_in(LIN, &env, &f, &p, &OpenOptions::default()).unwrap();
        assert_eq!(how, OpenedWith::Browser);
        assert_eq!(how.status_text("r.md"), "r.md を ブラウザ で開きました");
        // memo にも関連付けアプリにも渡さない
        assert!(f.spawned.borrow().is_empty());
        assert!(f.associated.borrow().is_empty());
        assert_eq!(f.browser.borrow().len(), 1);
        let url = f.browser.borrow()[0].clone();
        assert!(
            url.starts_with("file://") && url.ends_with("/r.html"),
            "{url}"
        );
        // 出力先は cache/html/<16 桁>/<stem>.html
        let out = PathBuf::from(url.strip_prefix("file://").unwrap());
        assert!(out.starts_with(t.path().join("cache").join("html")));
        assert_eq!(out.parent().unwrap().file_name().unwrap().len(), 16);
        let doc = fs::read_to_string(&out).unwrap();
        assert!(doc.contains("<em>there</em>"));
        assert!(doc.contains("<title>r.md</title>"));
        // base_dir が None なので <base> は無い
        assert!(!doc.contains("<base"));
        // 同じファイルを開き直すと同じ場所に上書きする
        open_file_in(LIN, &env, &f, &p, &OpenOptions::default()).unwrap();
        assert_eq!(f.browser.borrow()[0], f.browser.borrow()[1]);
    }

    #[test]
    fn markdown_extensions_all_go_to_browser() {
        let t = tempfile::tempdir().unwrap();
        let env = iso_env(t.path());
        for name in ["a.md", "b.MARKDOWN", "c.mdown", "d.mkd", "e.mkdn"] {
            let p = mk(t.path(), name, b"x");
            let f = Fake::default();
            assert_eq!(
                open_file_in(LIN, &env, &f, &p, &OpenOptions::default()).unwrap(),
                OpenedWith::Browser,
                "{name}"
            );
        }
    }

    // ブラウザで開けなければ関連付けアプリで開く (開くのは書いた HTML)
    #[test]
    fn markdown_falls_back_to_associated_app() {
        let t = tempfile::tempdir().unwrap();
        let env = iso_env(t.path());
        let p = mk(t.path(), "r.md", b"hi");
        let f = Fake {
            browser_fails: true,
            ..Default::default()
        };
        let how = open_file_in(LIN, &env, &f, &p, &OpenOptions::default()).unwrap();
        assert_eq!(how, OpenedWith::Browser);
        assert_eq!(f.browser.borrow().len(), 1);
        let assoc = f.associated.borrow().clone();
        assert_eq!(assoc.len(), 1);
        assert!(assoc[0].starts_with(t.path().join("cache").join("html")));
        assert!(assoc[0].is_file());
        assert!(f.spawned.borrow().is_empty());
    }

    #[test]
    fn markdown_missing_file_is_error() {
        let t = tempfile::tempdir().unwrap();
        let env = iso_env(t.path());
        let f = Fake::default();
        let r = open_file_in(
            LIN,
            &env,
            &f,
            &t.path().join("nope.md"),
            &OpenOptions::default(),
        );
        assert!(r.is_err());
        assert!(f.browser.borrow().is_empty());
    }

    // test_open_file_passes_md_html_raw
    #[cfg(unix)]
    #[test]
    fn open_file_passes_md_html_raw() {
        let t = tempfile::tempdir().unwrap();
        let env = iso_env(t.path());
        let p = mk(t.path(), "r.md", b"<b>hi</b>\n");
        let f = Fake::default();
        let raw = OpenOptions {
            markdown_html: "raw".to_owned(),
            ..Default::default()
        };
        assert_eq!(
            open_file_in(LIN, &env, &f, &p, &raw).unwrap(),
            OpenedWith::Browser
        );
        let doc = browsed_html(&f, 0);
        assert!(doc.contains("<b>hi</b>") && !doc.contains("Content-Security-Policy"));
        // 既定 (safe) では CSP が付く
        open_file_in(LIN, &env, &f, &p, &OpenOptions::default()).unwrap();
        assert!(browsed_html(&f, 1).contains("Content-Security-Policy"));
        // text でも CSP が付き、タグは文字になる
        let text = OpenOptions {
            markdown_html: "text".to_owned(),
            ..Default::default()
        };
        open_file_in(LIN, &env, &f, &p, &text).unwrap();
        let doc = browsed_html(&f, 2);
        assert!(doc.contains("Content-Security-Policy") && doc.contains("&lt;b&gt;hi"));
        // 不明な値は safe
        let bad = OpenOptions {
            markdown_html: "bogus".to_owned(),
            ..Default::default()
        };
        open_file_in(LIN, &env, &f, &p, &bad).unwrap();
        assert!(browsed_html(&f, 3).contains("Content-Security-Policy"));
    }

    // 行番号、base_dir、ローカルの mermaid.min.js が HTML に届く
    #[cfg(unix)]
    #[test]
    fn markdown_options_reach_html() {
        let t = tempfile::tempdir().unwrap();
        let env = iso_env(t.path());
        let p = mk(
            t.path(),
            "r.md",
            "# 見出し\n\n```mermaid\nA\n```\n".as_bytes(),
        );
        let f = Fake::default();
        let o = OpenOptions {
            markdown_line_numbers: true,
            base_dir: Some(PathBuf::from("/tmp/x")),
            ..Default::default()
        };
        open_file_in(LIN, &env, &f, &p, &o).unwrap();
        let doc = browsed_html(&f, 0);
        assert!(doc.contains("<span class=\"xv-ln\">1 </span>"));
        assert!(doc.contains("<base href=\"file:///tmp/x/\">"));
        assert!(doc.contains(preview::MERMAID_CDN));
        // data/mermaid.min.js があればそれを使う
        let m = t.path().join("data").join("mermaid.min.js");
        fs::create_dir_all(m.parent().unwrap()).unwrap();
        fs::write(&m, "//").unwrap();
        let o = OpenOptions {
            markdown_line_numbers: false,
            ..Default::default()
        };
        open_file_in(LIN, &env, &f, &p, &o).unwrap();
        let doc = browsed_html(&f, 1);
        assert!(doc.contains(&format!("src=\"{}\"", preview::path_to_file_uri(&m))));
        assert!(!doc.contains(preview::MERMAID_CDN));
        // 図の CSS は行番号のクラス名を含むので、body を見る
        assert!(doc.contains("<body>\n") && !doc.contains("<span class=\"xv-ln\">"));
    }

    // Shift_JIS の Markdown も読める
    #[cfg(unix)]
    #[test]
    fn markdown_decodes_non_utf8() {
        let t = tempfile::tempdir().unwrap();
        let env = iso_env(t.path());
        let (sjis, _, _) = SHIFT_JIS.encode("# 日本語\n");
        let p = mk(t.path(), "j.md", &sjis);
        let f = Fake::default();
        open_file_in(LIN, &env, &f, &p, &OpenOptions::default()).unwrap();
        assert!(browsed_html(&f, 0).contains("日本語</h1>"));
    }

    #[test]
    fn bad_memo_template_is_error() {
        let t = tempfile::tempdir().unwrap();
        let p = mk(t.path(), "a.txt", b"x");
        let f = Fake::default();
        let o = OpenOptions {
            memo_command: "ed 'x".to_owned(),
            ..Default::default()
        };
        assert!(open_file_with(LIN, &f, &p, &o).is_err());
        assert!(f.spawned.borrow().is_empty());
    }
}
