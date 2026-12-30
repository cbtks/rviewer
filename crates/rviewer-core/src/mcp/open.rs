//! MCP の `open_file`: 頼まれたファイルを確かめて開く。
//!
//! 開いてよいフォルダと頼まれたパスを、リンクを解決した絶対パスにしてから判定し、
//! 開くのも解決した後のパス。種類の判定と起動には、同じ名前を使う。

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use super::policy::{self, PathStyle, Route};
use crate::backends::{SshLibView, View, windows_unsafe_part};
use crate::config::{McpPlace, Resource, ResourceType};
use crate::model::OpenContext;
use crate::opener::{self, OpenOptions, OpenedWith};
use crate::osdep::{Env, Os};
use crate::preview::HtmlMode;
use crate::proc::{BackendError, Failure, Interaction};

/// 開いた結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// 開いた。`name` は開いたファイルの名前 (解決した後のもの)。
    Opened { name: String, how: OpenedWith },
    /// 決まりにより開かない。理由 (どのファイルかを含む)。
    Refused(String),
    /// 利用者の操作 (パスワード、ホスト鍵の確認) が要る。答えた後に、同じ頼みをやり直せる。
    Interaction(Interaction),
    /// 開こうとして失敗した。理由 (どのファイルかを含む)。
    Failure(String),
}

/// 途中で終える理由。
enum Stop {
    Refused(String),
    Failed(Failure),
}

impl From<Failure> for Stop {
    fn from(f: Failure) -> Self {
        Stop::Failed(f)
    }
}

impl From<BackendError> for Stop {
    fn from(e: BackendError) -> Self {
        Stop::Failed(e.into())
    }
}

/// 確かめ終えたファイル。
enum Source {
    /// 手元の、解決した後のパス。
    Local(PathBuf),
    /// SSH の接続先。ルートを解決したフォルダにした View と、そこからの相対パス。
    Remote { view: Box<SshLibView>, rel: String },
}

impl Source {
    fn head(&self) -> Result<Vec<u8>, Failure> {
        match self {
            Source::Local(p) => read_head(p),
            Source::Remote { view, rel } => view.read_head(rel, opener::SNIFF_LEN),
        }
    }
}

fn read_head(p: &Path) -> Result<Vec<u8>, Failure> {
    let mut head = Vec::new();
    fs::File::open(p)
        .and_then(|f| f.take(opener::SNIFF_LEN as u64).read_to_end(&mut head))
        .map_err(|e| BackendError(format!("読めません: {}: {e}", p.display())))?;
    Ok(head)
}

/// MCP のリソース `res` で、`path` のファイルを開く。`extensions` は関連付けられたアプリで開いてよい
/// 種類 (None は [`policy::DEFAULT_EXTENSIONS`])。通信と読み書きをするので、別スレッドで呼ぶ。
pub fn open(
    ctx: &OpenContext,
    res: &Resource,
    path: &str,
    extensions: Option<&[String]>,
    options: &OpenOptions,
) -> Outcome {
    let extensions = policy::normalize_extensions(extensions);
    match try_open(ctx, res, path, &extensions, options) {
        Ok((name, how)) => Outcome::Opened { name, how },
        Err(Stop::Refused(why)) => Outcome::Refused(format!("{why}: {path}")),
        Err(Stop::Failed(Failure::Interaction(i))) => Outcome::Interaction(i),
        Err(Stop::Failed(Failure::Backend(e))) => {
            Outcome::Failure(format!("開けませんでした: {path}: {e}"))
        }
    }
}

fn refused<T>(why: impl Into<String>) -> Result<T, Stop> {
    Err(Stop::Refused(why.into()))
}

const NOT_ABSOLUTE: &str = "絶対パスで指定してください";
const NOT_REGULAR: &str = "ふつうのファイルでないので開きません";
const WRONG_KIND: &str = "開けない種類のファイルなので開きません";

fn outside(root: &str) -> Stop {
    Stop::Refused(format!(
        "開いてよいフォルダ ({root}) の下にないので開きません"
    ))
}

/// 手元のパスを、リンクを解決した絶対パスの文字列にする。
fn canonical(os: Os, path: &Path) -> io::Result<String> {
    let real = fs::canonicalize(path)?;
    let real = real
        .into_os_string()
        .into_string()
        .map_err(|_| io::Error::other("UTF-8 でない名前です"))?;
    Ok(match os {
        Os::Windows => policy::strip_verbatim(&real),
        Os::Linux => real,
    })
}

/// 手元の「開いてよいフォルダ」の欄の値が指すフォルダ。空と `~` はホーム、相対パスはホームから。
pub fn local_folder(path: &str, os: Os, env: &Env) -> PathBuf {
    let p = path.trim();
    let home = &env.home;
    if p.is_empty() || p == "~" {
        return home.clone();
    }
    let rest = p.strip_prefix("~/").or_else(|| match os {
        Os::Windows => p.strip_prefix("~\\"),
        Os::Linux => None,
    });
    // `join` は、絶対パスならそれをそのまま返す。
    home.join(rest.unwrap_or(p))
}

fn local_source(ctx: &OpenContext, res: &Resource, path: &str) -> Result<(Source, String), Stop> {
    let style = match ctx.os {
        Os::Windows => PathStyle::Windows,
        Os::Linux => PathStyle::Posix,
    };
    if !style.is_absolute(path) {
        return refused(NOT_ABSOLUTE);
    }
    let folder = local_folder(&res.path, ctx.os, &ctx.env);
    let root = canonical(ctx.os, &folder)
        .map_err(|e| BackendError(format!("開いてよいフォルダ {}: {e}", folder.display())))?;
    if ctx.os == Os::Windows && !policy::windows_request_allowed(&root, path) {
        return Err(outside(&root));
    }
    let real = match canonical(ctx.os, Path::new(path)) {
        Ok(p) => p,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return refused("ファイルがありません"),
        Err(e) => return Err(BackendError(e.to_string()).into()),
    };
    let Some(rel) = style.relative(&root, &real) else {
        return Err(outside(&root));
    };
    if ctx.os == Os::Windows && rel.split('/').any(windows_unsafe_part) {
        return refused("Windows で扱えない名前なので開きません");
    }
    let real = PathBuf::from(real);
    // 読む前に確かめる (FIFO などは、開くと止まる)。
    if !fs::metadata(&real).is_ok_and(|m| m.is_file()) {
        return refused(NOT_REGULAR);
    }
    let name = rel.rsplit('/').next().unwrap_or_default().to_owned();
    Ok((Source::Local(real), name))
}

fn remote_source(ctx: &OpenContext, res: &Resource, path: &str) -> Result<(Source, String), Stop> {
    let style = PathStyle::Posix;
    if !style.is_absolute(path) {
        return refused(NOT_ABSOLUTE);
    }
    let view = ctx.mcp_view(res);
    let folder = match res.path.trim() {
        "" => "~",
        p => p,
    };
    let root = view.realpath(folder)?;
    let real = view.realpath(path)?;
    let Some(rel) = style.relative(&root, &real) else {
        return Err(outside(&root));
    };
    if !view.stat(&real)?.is_regular() {
        return refused(NOT_REGULAR);
    }
    let name = rel.rsplit('/').next().unwrap_or_default().to_owned();
    let view = Box::new(view.rooted_at(root));
    Ok((Source::Remote { view, rel }, name))
}

fn try_open(
    ctx: &OpenContext,
    res: &Resource,
    path: &str,
    extensions: &[String],
    options: &OpenOptions,
) -> Result<(String, OpenedWith), Stop> {
    if path.contains('\0') {
        return refused("不正なパスです");
    }
    let (source, name) = match (res.kind, res.mcp_place) {
        (ResourceType::Mcp, Some(McpPlace::Local)) => local_source(ctx, res, path)?,
        (ResourceType::Mcp, Some(McpPlace::Ssh)) => remote_source(ctx, res, path)?,
        _ => return Err(BackendError::new("MCP のリソースではありません").into()),
    };
    let how = match policy::route(&name, extensions) {
        Route::Markdown => open_markdown(ctx, &source, options)?,
        Route::Text => open_text(ctx, &source, options)?,
        Route::Sniff => {
            if !opener::looks_like_text(&source.head()?) {
                return refused(WRONG_KIND);
            }
            open_text(ctx, &source, options)?
        }
        Route::Associated { verify_text } => open_associated(ctx, &source, verify_text, options)?,
        Route::Refuse => return refused(WRONG_KIND),
    };
    Ok((name, how))
}

fn open_markdown(
    ctx: &OpenContext,
    source: &Source,
    options: &OpenOptions,
) -> Result<OpenedWith, Stop> {
    let mut options = options.clone();
    // MCP から開くものは、設定が「危険」でも HTML をそのまま描かない。
    if HtmlMode::normalize(&options.markdown_html) == HtmlMode::Raw {
        options.markdown_html = HtmlMode::Safe.as_str().to_owned();
    }
    let path = match source {
        Source::Local(p) => {
            options.base_dir = p.parent().map(Path::to_path_buf);
            p.clone()
        }
        Source::Remote { view, rel } => {
            options.base_dir = None;
            // 接続先の文書なので、手元のファイルやネットワークの場所は参照させない。
            options.markdown_local_files = false;
            view.fetch(rel)?
        }
    };
    opener::open_markdown(ctx.os, &ctx.env, ctx.launcher.as_ref(), &path, &options)?;
    Ok(OpenedWith::Browser)
}

const NO_EDITOR: &str = "テキストを開くコマンドが見つからないので開きません";

/// テキストとして開く。関連付けられたアプリには回さない。
fn open_text(
    ctx: &OpenContext,
    source: &Source,
    options: &OpenOptions,
) -> Result<OpenedWith, Stop> {
    // 開けないと分かっているときは、取り寄せない。
    if ctx.os == Os::Linux {
        let cmd = opener::split_memo_command(ctx.os, &options.memo_command)?;
        if !ctx.launcher.command_exists(&cmd[0]) {
            return refused(NO_EDITOR);
        }
    }
    let path = match source {
        Source::Local(p) => p.clone(),
        Source::Remote { view, rel } => {
            if let Some(how) = ctx.open_location(view.as_ref(), rel, options)? {
                return Ok(how);
            }
            view.fetch(rel)?
        }
    };
    edit(ctx, &path, options)
}

fn edit(ctx: &OpenContext, path: &Path, options: &OpenOptions) -> Result<OpenedWith, Stop> {
    match opener::send_to_editor(ctx.os, ctx.launcher.as_ref(), path, &options.memo_command)? {
        Some(how) => Ok(how),
        None => refused(NO_EDITOR),
    }
}

fn open_associated(
    ctx: &OpenContext,
    source: &Source,
    verify_text: bool,
    options: &OpenOptions,
) -> Result<OpenedWith, Stop> {
    if verify_text && opener::looks_like_text(&source.head()?) {
        return open_text(ctx, source, options);
    }
    let path = match source {
        Source::Local(p) => p.clone(),
        Source::Remote { view, rel } => view.fetch_versioned(rel)?,
    };
    // 起動するファイルそのものを確かめる (接続先が、途中で中身を差し替えられるため)。
    let head = read_head(&path)?;
    if policy::is_program_head(&head) {
        return refused("中身がプログラムなので開きません");
    }
    if verify_text && opener::looks_like_text(&head) {
        return edit(ctx, &path, options);
    }
    if ctx.os == Os::Windows
        && matches!(source, Source::Remote { .. })
        && path
            .file_name()
            .is_some_and(|n| policy::is_macro_capable(&n.to_string_lossy()))
    {
        mark_from_internet(&path)
            .map_err(|e| BackendError(format!("複製に印を付けられません: {e}")))?;
    }
    ctx.launcher.open_associated(&path)?;
    Ok(OpenedWith::Associated)
}

/// Windows の「インターネットから」の印 (Mark of the Web)。
pub(super) const ZONE_INTERNET: &str = "[ZoneTransfer]\r\nZoneId=3\r\n";

/// 印を置く場所。Windows では、ファイル `path` に付く別のデータ (代替データ ストリーム) になる。
pub(super) fn zone_path(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(":Zone.Identifier");
    p.into()
}

fn mark_from_internet(path: &Path) -> io::Result<()> {
    let zone = zone_path(path);
    // 付いていれば書き直さない (同じ写しを、アプリが開いていることがある)。
    if fs::read(&zone).is_ok_and(|b| b == ZONE_INTERNET.as_bytes()) {
        return Ok(());
    }
    fs::write(&zone, ZONE_INTERNET)
}
