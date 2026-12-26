// コピー元: /home/chiba/git/rmemo/crates/memo-core/src/preview.rs
// (rmemo のコミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07)
// rviewer の都合で変えた点:
// - memo-core の `DocPath` / `storage::HtmlMode` に依存する部分を外し、`HtmlMode` をここに置いた。
// - xviewer の出力に合わせた (クラス名 `xv-ln`、text にも CSP と `<meta` / `<base` の無効化、
//   mermaid の初期化の `if (window.mermaid)`、head の並びと viewport、`<base>` は `Option`、
//   mermaid の場所は `data_dir()/mermaid.min.js`、CSS は xviewer の値)。
// - 本文の幅より大きい Mermaid の図を、窓の幅まで広げる。図をクリック (か Enter、Space) すると
//   拡大表示にする (`MERMAID_CSS`、`MERMAID_JS`)。これを rmemo に写したときの `MERMAID_JS` の修正 3 点を、
//   rmemo のコミット 27a7b62 から取り込んだ。入れ子の図の除外と、クリックの揺れの無視は rviewer で足した。
// - 出力先は `cache_dir/html/<sha1 の先頭 16 桁>/<stem>.html` (`preview_file`)。

//! Markdown から HTML を作る。
//!
//! xviewer の `opener.py` の Markdown 部分 (markdown-it-py) と同じ HTML を、comrak で作る。
//! comrak の AST (sourcepos 付き) を加工してから描くことで、行番号の規則を xviewer と同じにしている。
//!
//! - HTML タグの扱いは `HtmlMode` (text / safe / raw)。text では生の HTML を文字として出す
//!   (comrak に任せず、AST 上で HTML ノードを文字に変える)。
//! - CSP と body の `<meta` / `<base` の無効化は text と safe に当てる。raw は当てない。
//! - `javascript:` などの危険な URL のリンクとイメージは、リンク (画像) をやめて中身の文字だけにする。
//!   xviewer は文字として残すが、`href` が出ない点は同じ。
//! - 手元のファイルを参照させない指定 (`RenderOptions::local_files` が false) では、CSP で `file:` を
//!   許さない。Windows のブラウザは `\\host\x.png` や `//host/x.png` を SMB で読み、認証の情報を送る。
//! - ブラウザで開く処理は呼び出し側 (`opener`)。ここは HTML の文字列とファイル名だけを作る。

use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt;
use std::path::{Component, Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use comrak::nodes::{Ast, AstNode, NodeHtmlBlock, NodeValue, Sourcepos};
use comrak::{Arena, Options, format_html, parse_document};
use sha1::{Digest, Sha1};

use crate::osdep::{self, Env, Os};

pub const MERMAID_CDN: &str = "https://cdn.jsdelivr.net/npm/mermaid@11.4.1/dist/mermaid.min.js";
pub const MERMAID_CDN_INTEGRITY: &str =
    "sha384-rbtjAdnIQE/aQJGEgXrVUlMibdfTSa4PQju4HDhN3sR2PmaKFzhEafuePsl9H/9I";

/// 本文の CSS (xviewer の `CSS` と同じ値)。
pub const CSS: &str = r#"
body { max-width: 980px; margin: 2em auto; padding: 0 1.5em; line-height: 1.65;
       font-family: -apple-system, "Segoe UI", "Noto Sans JP", "Hiragino Sans", Meiryo, sans-serif;
       color: #1f2328; background: #fff; }
h1, h2 { border-bottom: 1px solid #d1d9e0; padding-bottom: .3em; }
code, pre { font-family: ui-monospace, "Cascadia Code", Consolas, "Noto Sans Mono", monospace; font-size: 90%; }
code { background: #eff1f3; padding: .15em .35em; border-radius: 4px; }
pre { background: #f6f8fa; padding: 1em; overflow: auto; border-radius: 6px; line-height: 1.45; }
pre code { background: none; padding: 0; }
table { border-collapse: collapse; } th, td { border: 1px solid #d1d9e0; padding: .35em .8em; }
th { background: #f6f8fa; }
blockquote { margin: 0; padding: 0 1em; color: #59636e; border-left: .25em solid #d1d9e0; }
img { max-width: 100%; }
a { color: #0969da; }
@media (prefers-color-scheme: dark) {
  body { color: #e6edf3; background: #0d1117; }
  code { background: #262c36; } pre, th { background: #161b22; }
  h1, h2, th, td { border-color: #3d444d; } blockquote { color: #9198a1; border-color: #3d444d; }
  a { color: #4493f8; }
}
"#;

/// 行番号を付けるときに `CSS` の後に足す (xviewer の `LN_CSS` と同じ値)。
pub const LN_CSS: &str = r#"
body.xv-ln-on { padding-left: 4.5em; }
.xv-ln-block { position: relative; }
/* 番号の行の高さを、置き場所 (親) の行の高さに揃える。lh が使えなければ 1.65 行 */
.xv-ln { position: absolute; right: 100%; margin-right: 0.9rem;
         font-family: monospace, monospace; font-size: 0.75rem; font-weight: normal;
         font-style: normal; line-height: 2.2; line-height: 1lh; color: #888;
         white-space: pre; text-align: right; }
/* 区切り線は高さがほぼ無いので、番号の中ほどを線に合わせる */
.xv-ln-block:has(> hr) > .xv-ln { top: -0.8rem; }
@media (prefers-color-scheme: dark) {
  .xv-ln { color: #999; }
}
@media print {
  .xv-ln { color: #666; }
}
"#;

/// Mermaid の図があるときに、`CSS` (と `LN_CSS`) の後に足す。`MERMAID_JS` が `xv-mm` を付けた要素を、
/// 本文の幅を超えて、図の本来の幅 (`--xv-nat`) か窓の幅の小さい方まで広げる。印刷では広げない。
/// `xv-zoom` は拡大表示を開ける図、`xv-view` は拡大表示の `<dialog>` の見た目。
pub const MERMAID_CSS: &str = r#"
/* --xv-gap は窓の左右に残す余白、1em はスクロールバーの分。左の margin で本文の中央に揃える */
.xv-mm { --xv-gap: 1.5em; --xv-w: max(100%, min(100vw - 2 * var(--xv-gap) - 1em, var(--xv-nat)));
         box-sizing: border-box; width: var(--xv-w); margin-left: calc((100% - var(--xv-w)) / 2); }
/* 行番号の分の余白を空ける */
body.xv-ln-on .xv-mm { --xv-gap: 4.5em; }
@media print {
  .xv-mm { width: 100%; margin-left: 0; }
}
.xv-zoom { cursor: zoom-in; }
/* 拡大表示は窓全体。移動と拡大は script がするので、ブラウザのスクロール、ピンチ、文字の選択は止める */
dialog.xv-view { width: 100%; height: 100%; max-width: none; max-height: none; margin: 0; padding: 0;
                 border: 0; overflow: hidden; background: #fff; cursor: grab; touch-action: none;
                 user-select: none; -webkit-user-select: none; }
dialog.xv-view:active { cursor: grabbing; }
dialog.xv-view > svg { position: absolute; }
.xv-view-close { position: absolute; top: .75em; right: .75em; padding: .25em .8em; font: inherit; cursor: pointer; }
@media screen {
  /* 開いている間は、後ろのページをスクロールさせない */
  html:has(dialog.xv-view[open]) { overflow: hidden; }
}
@media print {
  dialog.xv-view { display: none; }
}
@media (prefers-color-scheme: dark) {
  dialog.xv-view { background: #0d1117; }
}
"#;

/// Mermaid の図があるときに、mermaid.js の後の `<script>` に入れる。図を描き、描けた図のうち
/// 本文の直下 (行番号ありでは、直下の `xv-ln-block` の中) のものを `MERMAID_CSS` で広げる。
/// 描けた図はどれも、クリックか Enter、Space で拡大表示にできる (ホイール、ピンチ、+、- で拡大縮小、
/// ドラッグで移動、0 で元に戻す、Esc と「閉じる」で閉じる)。
/// 図の配色はブラウザの明暗 (prefers-color-scheme) に合わせる。本文の CSS と同じく、アプリの
/// 「外観」とは連動しない。mermaid.js を読めない (オフラインなど) ときは何もせず、原文のまま表示する。
pub const MERMAID_JS: &str = r#"if (window.mermaid) {
  // mermaid.run のある版 (10 以降) では自分で呼んで描き終わりを待つ。無い版は描くのを任せ、広げず、拡大表示も付けない。
  const run = typeof mermaid.run === "function";
  mermaid.initialize({startOnLoad: !run, theme: matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "default"});

  // 行番号ありでは、番号が図に付いて動くように、包んでいる div ごと広げる。
  // リスト、引用、details などの中の図は広げない。
  const widen = (svg) => {
    const pre = svg.parentElement;
    const parent = pre.parentElement;
    let target = null;
    if (parent.tagName === "BODY") {
      target = pre;
    } else if (parent.classList.contains("xv-ln-block") && parent.parentElement.tagName === "BODY") {
      target = parent;
    }
    const width = svg.viewBox.baseVal?.width;
    if (!target || !width) return;
    const style = getComputedStyle(pre);
    const natural = width + parseFloat(style.paddingLeft) + parseFloat(style.paddingRight);
    target.style.setProperty("--xv-nat", natural + "px");
    target.classList.add("xv-mm");
  };

  // 拡大表示。図の SVG の複製を、窓全体の <dialog> に出す。閉じたら dialog ごと捨てる。
  const view = (pre, svg) => {
    const box = svg.viewBox.baseVal;
    const dialog = document.createElement("dialog");
    dialog.className = "xv-view";
    dialog.setAttribute("aria-label", "図の拡大表示");

    const copy = svg.cloneNode(true);
    // ドラッグ中に開かないように、複製の中のリンクは無効にする (Tab でも止まらない)。
    for (const link of copy.querySelectorAll("a")) {
      link.removeAttribute("href");
      link.removeAttributeNS("http://www.w3.org/1999/xlink", "href");
      link.removeAttribute("tabindex");
    }
    // 図の中の文字の大きさや折り返しを、元の場所と同じにする。Mermaid が svg に付ける書体と大きさを
    // 打ち消さないように、pre ではなく svg の値を使う。
    const inherited = getComputedStyle(svg);
    for (const name of ["color", "font-family", "font-size", "line-height", "text-align", "white-space"]) {
      copy.style.setProperty(name, inherited.getPropertyValue(name));
    }
    // Mermaid が付ける max-width を外す。
    copy.style.maxWidth = "none";

    const close = document.createElement("button");
    close.type = "button";
    close.className = "xv-view-close";
    close.textContent = "閉じる";
    close.addEventListener("click", () => dialog.close());
    dialog.append(copy, close);

    // 倍率と左上の位置。拡大は transform ではなく幅と高さで行う (文字がぼやけない)。
    let scale = 1;
    let min = 0.05;
    let x = 0;
    let y = 0;
    // 開いた (0 で戻した) 後に、利用者が拡大や移動をしたか。
    let moved = false;
    let width = 0;
    let height = 0;
    const draw = () => {
      copy.style.width = box.width * scale + "px";
      copy.style.height = box.height * scale + "px";
      copy.style.left = x + "px";
      copy.style.top = y + "px";
    };
    // 全体が収まる大きさで中央に置く。本来の大きさより大きくはしない。
    const reset = () => {
      moved = false;
      width = dialog.clientWidth;
      height = dialog.clientHeight;
      scale = Math.min(width / box.width, height / box.height, 1);
      // 全体を収める倍率が 5% より小さい大きな図では、そこまで縮められる。
      min = Math.min(0.05, scale);
      x = (width - box.width * scale) / 2;
      y = (height - box.height * scale) / 2;
      draw();
    };
    // (cx, cy) の下にある点を動かさずに拡大縮小する。
    const zoom = (factor, cx, cy) => {
      const next = Math.min(8, Math.max(min, scale * factor));
      // 横向きのスワイプや、上限と下限での操作では、倍率は変わらない。
      if (next !== scale) moved = true;
      x = cx - (cx - x) * next / scale;
      y = cy - (cy - y) * next / scale;
      scale = next;
      draw();
    };

    // 窓の大きさが変わったら、操作の前なら合わせ直し、後なら中央に見えていた所を中央に保つ。
    const resize = () => {
      if (!moved) return reset();
      x += (dialog.clientWidth - width) / 2;
      y += (dialog.clientHeight - height) / 2;
      width = dialog.clientWidth;
      height = dialog.clientHeight;
      draw();
    };

    // タッチパッドのピンチは、値の小さい Ctrl+ホイールとして届く。指の動きに合うよう係数を大きくし、
    // マウスの Ctrl+ホイールで跳ばないよう、1 回の量を抑える。
    dialog.addEventListener("wheel", (e) => {
      e.preventDefault();
      // deltaMode は 0 が px、1 が行、2 がページ。
      const unit = [1, 16, dialog.clientHeight][e.deltaMode];
      const delta = e.deltaY * unit;
      const amount = e.ctrlKey ? Math.max(-0.18, Math.min(0.18, delta * 0.01)) : delta * 0.0015;
      zoom(Math.exp(-amount), e.clientX, e.clientY);
    }, {passive: false});

    dialog.addEventListener("keydown", (e) => {
      // 図を開いた Enter や Space の押し続けで、「閉じる」が押されるのを止める。
      if (e.repeat && (e.key === "Enter" || e.key === " ")) return e.preventDefault();
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      const center = [dialog.clientWidth / 2, dialog.clientHeight / 2];
      if (e.key === "+" || e.key === "=") zoom(1.25, ...center);
      else if (e.key === "-") zoom(0.8, ...center);
      else if (e.key === "0") reset();
      else return;
      e.preventDefault();
    });

    // 押しているポインター。1 つなら移動、2 つ (2 本の指) なら間隔で拡大縮小もする。
    const points = new Map();
    // 押した位置と、そこから動かし始めたか。クリックのときの数 px の揺れは、移動とみなさない。
    let start = null;
    let dragging = false;
    const middle = () => {
      const [a, b = a] = points.values();
      return {x: (a.x + b.x) / 2, y: (a.y + b.y) / 2, gap: Math.hypot(a.x - b.x, a.y - b.y)};
    };
    dialog.addEventListener("pointerdown", (e) => {
      if (points.size === 2 || e.button !== 0 || e.target === close) return;
      e.preventDefault();
      // 窓の外で離しても終わりが分かるようにする。
      dialog.setPointerCapture(e.pointerId);
      if (points.size === 0) {
        start = {x: e.clientX, y: e.clientY};
        dragging = false;
      }
      points.set(e.pointerId, {x: e.clientX, y: e.clientY});
    });
    dialog.addEventListener("pointermove", (e) => {
      if (!points.has(e.pointerId)) return;
      if (!dragging && points.size === 1 && Math.hypot(e.clientX - start.x, e.clientY - start.y) < 4) return;
      dragging = true;
      const from = middle();
      points.set(e.pointerId, {x: e.clientX, y: e.clientY});
      const to = middle();
      moved = true;
      x += to.x - from.x;
      y += to.y - from.y;
      if (from.gap > 0 && to.gap > 0) zoom(to.gap / from.gap, to.x, to.y);
      else draw();
    });
    for (const type of ["pointerup", "pointercancel", "lostpointercapture"]) {
      dialog.addEventListener(type, (e) => points.delete(e.pointerId));
    }

    addEventListener("resize", resize);
    dialog.addEventListener("close", () => {
      removeEventListener("resize", resize);
      dialog.remove();
      pre.focus({preventScroll: true});
    });
    document.body.append(dialog);
    dialog.showModal();
    reset();
  };

  // 図を、クリックと Enter、Space で拡大表示を開けるようにする。role は button にしない
  // (読み上げで、図の中の文字とリンクが読めなくなる)。
  const zoomable = (svg) => {
    const pre = svg.parentElement;
    const box = svg.viewBox.baseVal;
    if (!box?.width || !box.height) return;
    pre.classList.add("xv-zoom");
    pre.setAttribute("tabindex", "0");
    pre.setAttribute("role", "group");
    pre.setAttribute("aria-label", "図 (Enter で拡大表示)");
    pre.addEventListener("click", (e) => {
      // 図の中のリンクと、文字の選択を邪魔しない。
      if (e.button !== 0 || e.target.closest("a") || String(getSelection()) !== "") return;
      view(pre, svg);
    });
    pre.addEventListener("keydown", (e) => {
      // 図の中のリンクにフォーカスがあるときは、リンクに任せる。
      if (e.target !== pre || (e.key !== "Enter" && e.key !== " ")) return;
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      // Space のスクロールと、開いた直後の「閉じる」が Enter で押されるのを止める。
      e.preventDefault();
      if (!e.repeat) view(pre, svg);
    });
  };

  if (run) {
    addEventListener("load", async () => {
      try {
        // 生の HTML で書いた図 (<div class="mermaid"> など) も描く。中に別の図を含む要素は、
        // 中の図ごと原文とみなされて構文エラーになるので外す。
        const nodes = [...document.querySelectorAll(".mermaid")].filter((e) => !e.querySelector(".mermaid"));
        await mermaid.run({nodes});
      } catch (e) {
        // 構文エラーの図があると reject する。ほかの図は描けているので、続ける。
        console.error(e);
      }
      for (const svg of document.querySelectorAll("pre.mermaid > svg")) {
        try {
          widen(svg);
          zoomable(svg);
        } catch (e) {
          console.error(e);
        }
      }
    });
  }
}"#;

/// text と safe の head に置く CSP (xviewer の `CSP_TEMPLATE`)。`nonce` は base64url の文字だけ
/// (`render_html` で検証する)。raw では置かない。
///
/// - script-src は rviewer が head に置く mermaid の 2 つの `<script>` だけを nonce で許す。文書の
///   `<script>`、on* 属性、`javascript:` の URL、iframe / object、外部への送信はここで止まる。
/// - `<meta http-equiv="refresh">` は CSP では止められないので、body の `<meta` と `<base` の `<` を
///   `&lt;` にして文字にする (`neutralize_active_tags`)。
/// - 画像は外部のものも表示する (img-src * data: file:)。font-src は mermaid の図のため。
/// - `local_files` が false なら http(s) と data: だけにする。`*` は、file: のページでは file: も許すので使わない。
/// - rviewer 自身の `<base>` を CSP より前に置くので、base-uri 'none' に邪魔されない。
/// - rviewer の `<script>` は文書の HTML より前の head に置く (閉じていないタグに nonce を取られない)。
/// - frame-ancestors は `<meta>` の CSP では無視されるので入れない。
pub fn csp(nonce: &str, local_files: bool) -> String {
    let (img, font) = if local_files {
        ("* data: file:", "data: file:")
    } else {
        ("http: https: data:", "data:")
    };
    format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; img-src {img}; \
         style-src 'unsafe-inline'; font-src {font}; base-uri 'none'; form-action 'none'"
    )
}

/// プレビューを作れない。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewError {
    /// nonce が base64url の文字 (`[A-Za-z0-9_-]+`) だけではない。
    InvalidNonce(String),
    /// nonce 用の乱数が取れない。
    Random(String),
    /// HTML の組み立てに失敗した。
    Format,
}

impl fmt::Display for PreviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PreviewError::InvalidNonce(n) => {
                write!(f, "nonce は base64url の文字だけにする: {n:?}")
            }
            PreviewError::Random(e) => write!(f, "乱数を取れない: {e}"),
            PreviewError::Format => write!(f, "HTML を組み立てられない"),
        }
    }
}

impl std::error::Error for PreviewError {}

/// Markdown 内の HTML の扱い (`config` の `markdown_html`)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HtmlMode {
    /// タグを文字で表示する (CSP あり)。
    Text,
    /// CSP で守って描画する。
    #[default]
    Safe,
    /// CSP も置き換えも無しでそのまま描画する。
    Raw,
}

impl HtmlMode {
    pub fn as_str(self) -> &'static str {
        match self {
            HtmlMode::Text => "text",
            HtmlMode::Safe => "safe",
            HtmlMode::Raw => "raw",
        }
    }

    /// 正しい名前ならそれ、それ以外 (空、大文字、不明) は `Safe`。
    pub fn normalize(value: &str) -> HtmlMode {
        match value {
            "text" => HtmlMode::Text,
            "raw" => HtmlMode::Raw,
            _ => HtmlMode::Safe,
        }
    }
}

/// `render_html` の設定。
#[derive(Debug, Clone)]
pub struct RenderOptions<'a> {
    /// mermaid.min.js の URL。`MERMAID_CDN` のときだけ SRI を付ける。
    pub mermaid_src: &'a str,
    pub line_numbers: bool,
    pub html_mode: HtmlMode,
    /// None なら text / safe のとき乱数で作る。指定するなら `[A-Za-z0-9_-]+` (どのモードでも検査する)。
    pub nonce: Option<&'a str>,
    /// false なら、CSP で手元のファイル (ネットワークの場所を含む) を参照させない。raw には効かない。
    pub local_files: bool,
}

impl Default for RenderOptions<'_> {
    fn default() -> Self {
        RenderOptions {
            mermaid_src: MERMAID_CDN,
            line_numbers: false,
            html_mode: HtmlMode::Safe,
            nonce: None,
            local_files: true,
        }
    }
}

/// ローカルの mermaid.min.js の場所 (`osdep::data_dir` の下)。
pub fn mermaid_local_path(os: Os, env: &Env) -> PathBuf {
    osdep::data_dir(os, env).join("mermaid.min.js")
}

/// ローカルの mermaid.min.js があれば `file://` の URI、無ければ CDN の URL。
pub fn mermaid_src(os: Os, env: &Env) -> String {
    let p = mermaid_local_path(os, env);
    if p.is_file() {
        path_to_file_uri(&p)
    } else {
        MERMAID_CDN.to_owned()
    }
}

/// プレビューの HTML を書く場所: `{cache_dir}/html/{sha1(path を正規化したもの)[:16]}/{stem}.html`
/// (`cache_dir` は `osdep::cache_dir`)。正規化はシンボリックリンクを解く (できなければ字面で畳む)。
/// 別のフォルダの同名のファイルは hash で分かれる。
pub fn preview_file(cache_dir: &Path, source: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(source).unwrap_or_else(|_| abspath(source));
    let stem = resolved
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let digest = Sha1::digest(resolved.to_string_lossy().as_bytes());
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    cache_dir
        .join("html")
        .join(hex)
        .join(format!("{stem}.html"))
}

/// `secrets.token_urlsafe(16)` 相当 (16 バイトの乱数の base64url、パディング無し)。
pub fn generate_nonce() -> Result<String, PreviewError> {
    let mut buf = [0u8; 16];
    getrandom::fill(&mut buf).map_err(|e| PreviewError::Random(e.to_string()))?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

/// 絶対パスにして `.` と `..` を字面で畳む (Python の `os.path.abspath` 相当。シンボリックリンクは辿らない)。
pub fn abspath(path: &Path) -> PathBuf {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    normpath(&abs)
}

/// `.` と `..` を字面で畳む (Python の `os.path.normpath` 相当)。
pub fn normpath(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Prefix(_) | Component::RootDir => out.push(c.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                let rooted = out.has_root();
                let can_pop = out
                    .components()
                    .next_back()
                    .is_some_and(|l| matches!(l, Component::Normal(_)));
                if can_pop {
                    out.pop();
                } else if !rooted {
                    out.push("..");
                }
            }
            Component::Normal(s) => out.push(s),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// 絶対パスを `file://` の URI にする (Python の `Path.as_uri` 相当)。
pub fn path_to_file_uri(path: &Path) -> String {
    #[cfg(unix)]
    let bytes = {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    };
    #[cfg(not(unix))]
    let bytes = path.to_string_lossy().into_owned().into_bytes();
    let mut s = bytes;
    if cfg!(windows) {
        for b in s.iter_mut() {
            if *b == b'\\' {
                *b = b'/';
            }
        }
    }
    if cfg!(windows) {
        if s.starts_with(b"//") {
            return format!("file:{}", quote_path(&s));
        }
        if s.len() >= 2 && s[1] == b':' {
            let drive = String::from_utf8_lossy(&s[..2]).into_owned();
            return format!("file:///{drive}{}", quote_path(&s[2..]));
        }
    }
    format!("file://{}", quote_path(&s))
}

/// `urllib.parse.quote_from_bytes(b, safe="/")` 相当。
fn quote_path(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Python の `html.escape(s, quote=True)`。
fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(c),
        }
    }
    out
}

/// markdown-it の `escapeHtml` (& < > " だけ)。コードブロックの本文用。
fn escape_code(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

fn py_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// text と safe で body の `<meta` と `<base` の開始を文字にする (meta refresh と、相対リンクの基準を
/// 変える base を止める)。タグごと取り除くと前後がつながって新しいタグができるので、`<` だけを置き換える。
/// タグ名は空白、`/`、`>` か文書の終わりで切れる (`<metadata>` などは別のタグなので残す)。
/// 生テキストの要素の中でも、場所によらずすべて置き換える。
fn neutralize_active_tags(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let is_active = after
            .get(..4)
            .is_some_and(|h| h.eq_ignore_ascii_case("meta") || h.eq_ignore_ascii_case("base"))
            && after[4..]
                .chars()
                .next()
                .is_none_or(|c| py_space(c) || c == '/' || c == '>');
        out.push_str(if is_active { "&lt;" } else { "<" });
        rest = after;
    }
    out.push_str(rest);
    out
}

fn ln_span(n: usize) -> String {
    // 区切りの空白は span の中に入れる (外に置くと、番号が absolute のため空白が畳まれる)
    format!("<span class=\"xv-ln\">{n} </span>")
}

/// 何も表示しない生の HTML (コメントだけ、閉じタグだけ) か。
/// 元の版の `\A\s*(?:<!--.*?-->\s*|</[A-Za-z][^>]*>\s*)+\Z`。
fn is_silent_html(s: &str) -> bool {
    let mut rest = s.trim_start_matches(py_space);
    if rest.is_empty() {
        return false;
    }
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("<!--") {
            match r.find("-->") {
                Some(j) => rest = &r[j + 3..],
                None => return false,
            }
        } else if let Some(r) = rest.strip_prefix("</") {
            if !r.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
                return false;
            }
            match r.find('>') {
                Some(j) => rest = &r[j + 1..],
                None => return false,
            }
        } else {
            return false;
        }
        rest = rest.trim_start_matches(py_space);
    }
    true
}

/// markdown-it の `validateLink`。危険なスキームは false。
fn is_safe_url(url: &str) -> bool {
    let s = url.trim().to_lowercase();
    let bad = ["vbscript:", "javascript:", "file:", "data:"]
        .iter()
        .any(|p| s.starts_with(p));
    if !bad {
        return true;
    }
    ["gif", "png", "jpeg", "webp"]
        .iter()
        .any(|t| s.starts_with(&format!("data:image/{t};")))
}

fn is_mermaid_info(info: &str) -> bool {
    info.split_whitespace()
        .next()
        .is_some_and(|w| w.eq_ignore_ascii_case("mermaid"))
}

fn line_of(n: &AstNode<'_>) -> usize {
    n.data.borrow().sourcepos.start.line
}

fn new_node<'a>(arena: &'a Arena<'a>, value: NodeValue) -> &'a AstNode<'a> {
    arena.alloc(AstNode::new(RefCell::new(Ast::new_with_sourcepos(
        value,
        Sourcepos::default(),
    ))))
}

fn html_block(literal: String) -> NodeValue {
    let mut b = NodeHtmlBlock::default();
    b.literal = literal;
    NodeValue::HtmlBlock(b)
}

fn is_container(v: &NodeValue) -> bool {
    matches!(
        v,
        NodeValue::BlockQuote | NodeValue::List(_) | NodeValue::Item(_)
    )
}

/// text では生の HTML を文字に変える。危険な URL のリンクは中身の文字だけにする。
fn sanitize_tree<'a>(arena: &'a Arena<'a>, doc: &'a AstNode<'a>, html_mode: HtmlMode) {
    for node in doc.descendants().collect::<Vec<_>>() {
        enum Act {
            Block(String),
            Inline(String),
            Unwrap,
            None,
        }
        let act = match &node.data.borrow().value {
            NodeValue::HtmlBlock(b) if html_mode == HtmlMode::Text => {
                Act::Block(b.literal.trim_end_matches('\n').to_owned())
            }
            NodeValue::HtmlInline(s) if html_mode == HtmlMode::Text => Act::Inline(s.clone()),
            NodeValue::Link(l) | NodeValue::Image(l) if !is_safe_url(&l.url) => Act::Unwrap,
            _ => Act::None,
        };
        match act {
            Act::Block(lit) => {
                node.data.borrow_mut().value = NodeValue::Paragraph;
                node.append(new_node(arena, NodeValue::Text(lit.into())));
            }
            Act::Inline(lit) => node.data.borrow_mut().value = NodeValue::Text(lit.into()),
            Act::Unwrap => {
                for c in node.children().collect::<Vec<_>>() {
                    node.insert_before(c);
                }
                node.detach();
            }
            Act::None => {}
        }
    }
}

/// コードの各行の先頭に、`first` から始まる番号を入れた `<pre><code>` (既定の描画と同じ形)。
fn numbered_code(info: &str, content: &str, first: Option<usize>) -> String {
    let escaped = escape_code(content);
    let mut out = String::from("<pre><code");
    if let Some(lang) = info.split_whitespace().next() {
        out.push_str(&format!(" class=\"language-{}\"", escape_code(lang)));
    }
    out.push('>');
    match first {
        None => out.push_str(&escaped),
        Some(first) => {
            let lines: Vec<&str> = escaped.split('\n').collect();
            let last = if lines.last() == Some(&"") {
                lines.len() - 1
            } else {
                lines.len()
            };
            let parts: Vec<String> = lines
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    if i < last {
                        format!("{}{l}", ln_span(first + i))
                    } else {
                        (*l).to_owned()
                    }
                })
                .collect();
            out.push_str(&parts.join("\n"));
        }
    }
    out.push_str("</code></pre>\n");
    out
}

/// コードブロックを描き換える。mermaid は `<pre class="mermaid">`。行番号ありのときは、
/// ほかのコードも行ごとに番号を付けた HTML にする (使った番号は `used` に入れる)。
fn rewrite_code<'a>(
    node: &'a AstNode<'a>,
    line_numbers: bool,
    used: &mut HashSet<usize>,
    found_mermaid: &mut bool,
) {
    for n in node.descendants().collect::<Vec<_>>() {
        let (info, literal, fenced) = match &n.data.borrow().value {
            NodeValue::CodeBlock(cb) => (cb.info.clone(), cb.literal.clone(), cb.fenced),
            _ => continue,
        };
        let html = if is_mermaid_info(&info) {
            *found_mermaid = true;
            format!("<pre class=\"mermaid\">{}</pre>\n", html_escape(&literal))
        } else if line_numbers {
            // ``` の次の行からコードの行を数える
            let first = if fenced { line_of(n) + 1 } else { line_of(n) };
            if literal.is_empty() {
                numbered_code(&info, &literal, None)
            } else {
                used.insert(first);
                numbered_code(&info, &literal, Some(first))
            }
        } else {
            continue;
        };
        n.data.borrow_mut().value = html_block(html);
    }
}

/// 番号を要素の中に入れる (見出しと段落の先頭)。
fn put_inline_ln<'a>(arena: &'a Arena<'a>, target: &'a AstNode<'a>, n: usize) {
    target.prepend(new_node(arena, NodeValue::HtmlInline(ln_span(n))));
}

/// 番号を入れ物 (項目) の先頭に、ブロックとして入れる。
fn put_block_ln<'a>(arena: &'a Arena<'a>, target: &'a AstNode<'a>, n: usize) {
    target.prepend(new_node(arena, html_block(ln_span(n))));
}

/// ブロックの中で、番号を入れる場所を決めて入れる (元の版の `_mark_line_numbers`)。
fn mark_line_numbers<'a>(arena: &'a Arena<'a>, block: &'a AstNode<'a>, used: &mut HashSet<usize>) {
    for node in block.descendants().collect::<Vec<_>>() {
        enum Kind {
            Item,
            Para,
            Other,
        }
        let kind = match node.data.borrow().value {
            NodeValue::Item(_) => Kind::Item,
            NodeValue::Paragraph | NodeValue::Heading(_) => Kind::Para,
            _ => Kind::Other,
        };
        match kind {
            Kind::Item => {
                let mut start = line_of(node);
                let first = node.first_child();
                if let Some(c) = first
                    && line_of(c) > start
                {
                    // 1 行目が空の項目 ("-" だけの行) は、中身の始まる行にする
                    start = line_of(c);
                }
                let first = first.filter(|c| line_of(c) == start);
                match first {
                    None => {
                        put_block_ln(arena, node, start);
                        used.insert(start);
                    }
                    Some(c) => {
                        enum Where {
                            Inside,
                            Skip,
                            Before,
                        }
                        let w = match &c.data.borrow().value {
                            NodeValue::Paragraph | NodeValue::Heading(_) => Where::Inside,
                            v if is_container(v) => Where::Skip,
                            // 入れ子のリスト・引用は中で番号を付ける。コードは ``` の行に付けない
                            NodeValue::CodeBlock(cb) if !is_mermaid_info(&cb.info) => Where::Skip,
                            _ => Where::Before,
                        };
                        match w {
                            Where::Inside => {
                                put_inline_ln(arena, c, start);
                                used.insert(start);
                            }
                            Where::Before => {
                                put_block_ln(arena, node, start);
                                used.insert(start);
                            }
                            Where::Skip => {}
                        }
                    }
                }
            }
            Kind::Para => {
                let parent_ok = node.parent().is_some_and(|p| {
                    matches!(
                        p.data.borrow().value,
                        NodeValue::BlockQuote | NodeValue::Document
                    )
                });
                if parent_ok {
                    // div の直下に置くと、コピーで番号の後が改行になるため要素の中に入れる
                    let n = line_of(node);
                    put_inline_ln(arena, node, n);
                    used.insert(n);
                }
            }
            Kind::Other => {}
        }
    }
}

/// ブロックで最初に中身を表示するノード (入れ子の入れ物と、何も表示しない生の HTML を飛ばす)。
/// (行, 番号の付かない ``` のコードか) を返す。
fn lead_of<'a>(block: &'a AstNode<'a>) -> Option<(usize, bool)> {
    for d in block.descendants() {
        let data = d.data.borrow();
        if is_container(&data.value) {
            continue;
        }
        if let NodeValue::HtmlBlock(b) = &data.value
            && is_silent_html(&b.literal)
        {
            continue;
        }
        let plain_fence = matches!(&data.value,
            NodeValue::CodeBlock(cb) if cb.fenced && !is_mermaid_info(&cb.info));
        return Some((data.sourcepos.start.line, plain_fence));
    }
    None
}

fn render_node<'a>(node: &'a AstNode<'a>, opts: &Options) -> Result<String, PreviewError> {
    let mut s = String::new();
    format_html(node, opts, &mut s).map_err(|_| PreviewError::Format)?;
    Ok(s)
}

/// トップレベルのブロックごとに描いて `<div class="xv-ln-block">` で包む。
fn render_numbered<'a>(
    arena: &'a Arena<'a>,
    doc: &'a AstNode<'a>,
    opts: &Options,
    found_mermaid: &mut bool,
) -> Result<String, PreviewError> {
    let mut parts = String::new();
    for node in doc.children().collect::<Vec<_>>() {
        let raw_html = match &node.data.borrow().value {
            NodeValue::HtmlBlock(b) => Some(is_silent_html(&b.literal)),
            _ => None,
        };
        if let Some(silent) = raw_html {
            // 生の HTML は div で包まない (<details> などの開きタグだけのブロックが
            // div の終わりで閉じられてしまう)。番号は高さの無い div に入れて前に置く
            if !silent {
                parts.push_str(&format!(
                    "<div class=\"xv-ln-block\">{}</div>\n",
                    ln_span(line_of(node))
                ));
            }
            parts.push_str(&render_node(node, opts)?);
            continue;
        }
        let lead = lead_of(node);
        let mut used = HashSet::new();
        mark_line_numbers(arena, node, &mut used);
        rewrite_code(node, true, &mut used, found_mermaid);
        let inner = render_node(node, opts)?;
        // div の直下の番号は、最初に中身を表示する要素の行にする
        // ("-" だけの行や、コメントだけの行には付けない)
        let n = lead.map_or_else(|| line_of(node), |(l, _)| l);
        let plain_fence = lead.is_some_and(|(_, f)| f);
        if used.contains(&n) || plain_fence {
            // 中の要素が同じ番号を持つなら、div の直下には出さない。
            // コードブロックの ``` の行には番号を付けない (引用の先頭のコードも)
            parts.push_str(&format!("<div class=\"xv-ln-block\">{inner}</div>\n"));
        } else {
            parts.push_str(&format!(
                "<div class=\"xv-ln-block\">{}{inner}</div>\n",
                ln_span(n)
            ));
        }
    }
    Ok(parts)
}

fn valid_nonce(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Markdown から HTML の本文だけを作る (xviewer の `markdown_to_html_parts`)。
/// 戻り値は (本文, mermaid のブロックがあるか)。CSP や `<meta` の置き換えは `render_html` が行う。
pub fn render_body(
    text: &str,
    line_numbers: bool,
    html_mode: HtmlMode,
) -> Result<(String, bool), PreviewError> {
    let mut copts = Options::default();
    copts.extension.table = true;
    copts.extension.strikethrough = true;
    // 生の HTML は text のときだけ AST 上で文字に変えてあるので、描くときは常に通す
    copts.render.r#unsafe = true;

    let arena = Arena::new();
    let doc = parse_document(&arena, text, &copts);
    sanitize_tree(&arena, doc, html_mode);
    let mut found_mermaid = false;
    let body = if line_numbers {
        render_numbered(&arena, doc, &copts, &mut found_mermaid)?
    } else {
        rewrite_code(doc, false, &mut HashSet::new(), &mut found_mermaid);
        render_node(doc, &copts)?
    };
    Ok((body, found_mermaid))
}

/// Markdown を、ブラウザで開く 1 つの HTML 文書にする (xviewer の `markdown_to_html`)。
/// `title` は `<title>` に入れる (ファイル名)。`base_dir` は `<base>` にするフォルダで、ローカルのファイルのときだけ渡す
/// (None なら `<base>` を置かない)。
///
/// head は charset → base → CSP → script → viewport → title → style の順。text と safe は CSP と nonce を置き、
/// body の `<meta` / `<base` を文字にする。raw はどれもしない。
pub fn render_html(
    text: &str,
    title: &str,
    base_dir: Option<&Path>,
    options: &RenderOptions<'_>,
) -> Result<String, PreviewError> {
    let html_mode = options.html_mode;
    let guarded = html_mode != HtmlMode::Raw;
    if let Some(n) = options.nonce
        && !valid_nonce(n)
    {
        return Err(PreviewError::InvalidNonce(n.to_owned()));
    }
    let nonce: Option<String> = match options.nonce {
        Some(n) => Some(n.to_owned()),
        None if guarded => Some(generate_nonce()?),
        None => None,
    };

    let (mut body, found_mermaid) = render_body(text, options.line_numbers, html_mode)?;
    if guarded {
        body = neutralize_active_tags(&body);
    }

    let base_tag = base_dir.map_or_else(String::new, |d| {
        let mut base = path_to_file_uri(&abspath(d));
        if !base.ends_with('/') {
            base.push('/');
        }
        format!("<base href=\"{}\">", html_escape(&base))
    });
    let csp_tag = match (&nonce, guarded) {
        (Some(n), true) => format!(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"{}\">",
            csp(n, options.local_files)
        ),
        _ => String::new(),
    };
    let mut script = String::new();
    if found_mermaid {
        let src = options.mermaid_src;
        // integrity と crossorigin は CDN のときだけ付ける (ローカルの file:// には付けない)
        let sri = if src == MERMAID_CDN {
            format!(" integrity=\"{MERMAID_CDN_INTEGRITY}\" crossorigin=\"anonymous\"")
        } else {
            String::new()
        };
        let attr = match (&nonce, guarded) {
            (Some(n), true) => format!(" nonce=\"{}\"", html_escape(n)),
            _ => String::new(),
        };
        // 1 つ目で mermaid.js を読み、2 つ目で図を描く。
        script = format!(
            "<script{attr} src=\"{}\"{sri}></script><script{attr}>{MERMAID_JS}</script>",
            html_escape(src)
        );
    }
    let mut css = CSS.to_owned();
    if options.line_numbers {
        css.push_str(LN_CSS);
    }
    if found_mermaid {
        css.push_str(MERMAID_CSS);
    }
    let body_attr = if options.line_numbers {
        " class=\"xv-ln-on\""
    } else {
        ""
    };
    // charset、rviewer 自身の <base>、CSP、script の順に置く。<base> を CSP より前に置くので、
    // base-uri 'none' に拒否されない。文書の中の <base> は 2 つ目以降になり、仕様で無視される。
    // script は body の後ではなく head に置く。body の後に置くと、本文の閉じていないタグ
    // (<script a= など) に属性として取り込まれ、nonce を取られる。
    Ok(format!(
        "<!doctype html>\n<html><head><meta charset=\"utf-8\">{base_tag}{csp_tag}{script}\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{}</title><style>{css}</style></head>\n<body{body_attr}>\n{body}\n</body></html>\n",
        html_escape(title)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TITLE: &str = "a.md";

    fn opts(mode: HtmlMode) -> RenderOptions<'static> {
        RenderOptions {
            html_mode: mode,
            nonce: Some("N"),
            ..Default::default()
        }
    }

    fn rh(text: &str, o: &RenderOptions<'_>) -> String {
        render_html(text, TITLE, Some(Path::new("/tmp")), o).unwrap()
    }

    fn safe(text: &str) -> String {
        rh(text, &opts(HtmlMode::Safe))
    }

    fn raw(text: &str) -> String {
        rh(text, &opts(HtmlMode::Raw))
    }

    fn text_mode(text: &str) -> String {
        rh(text, &opts(HtmlMode::Text))
    }

    fn lnum(text: &str, mode: HtmlMode) -> String {
        rh(
            text,
            &RenderOptions {
                line_numbers: true,
                ..opts(mode)
            },
        )
    }

    fn ln(n: usize) -> String {
        format!("<span class=\"xv-ln\">{n} </span>")
    }

    fn body_of(out: &str) -> &str {
        &out[out.find("<body").unwrap()..out.find("</body>").unwrap()]
    }

    fn head_of(out: &str) -> &str {
        &out[out.find("<head>").unwrap()..out.find("</head>").unwrap()]
    }

    fn numbers(out: &str) -> Vec<usize> {
        let pat = "<span class=\"xv-ln\">";
        let mut v = Vec::new();
        let mut rest = out;
        while let Some(i) = rest.find(pat) {
            rest = &rest[i + pat.len()..];
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if rest[digits.len()..].starts_with(" </span>") {
                v.push(digits.parse().unwrap());
            }
        }
        v
    }

    /// 行番号つきの body の番号。
    fn nums(text: &str) -> Vec<usize> {
        numbers(body_of(&lnum(text, HtmlMode::Safe)))
    }

    fn nums_mode(text: &str, mode: HtmlMode) -> Vec<usize> {
        numbers(body_of(&lnum(text, mode)))
    }

    fn csp_of(out: &str) -> String {
        let key = "<meta http-equiv=\"Content-Security-Policy\" content=\"";
        let i = out.find(key).expect("CSP が無い") + key.len();
        out[i..i + out[i..].find('"').unwrap()].to_owned()
    }

    fn count(hay: &str, needle: &str) -> usize {
        hay.matches(needle).count()
    }

    const MM: &str = "```mermaid\nA --> B\n```\n";

    // test_markdown_to_html (取り消し線は markdown-it の <s> が comrak では <del>)
    #[test]
    fn basic_elements() {
        let out = render_html(
            "# 見出し\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n~~x~~\n",
            "t.md",
            Some(Path::new("/tmp/x")),
            &opts(HtmlMode::Safe),
        )
        .unwrap();
        assert!(out.contains("<h1>見出し</h1>"));
        assert!(out.contains("<table>"));
        assert!(out.contains("<del>x</del>"));
        assert!(out.contains("<base href=\"file:///tmp/x/\">") || cfg!(windows));
        assert!(out.contains("<title>t.md</title>"));
        assert!(out.starts_with("<!doctype html>\n<html><head><meta charset=\"utf-8\">"));
        assert!(out.ends_with("</body></html>\n"));
    }

    #[test]
    fn title_escaped() {
        let out = render_html("x", "a<b>&c.md", None, &opts(HtmlMode::Safe)).unwrap();
        assert!(out.contains("<title>a&lt;b&gt;&amp;c.md</title>"));
    }

    #[test]
    fn base_href() {
        let d = abspath(Path::new("/tmp/dir"));
        let out = render_html(
            "x",
            "a.md",
            Some(Path::new("/tmp/dir")),
            &opts(HtmlMode::Safe),
        )
        .unwrap();
        assert!(out.contains(&format!("<base href=\"{}/\">", path_to_file_uri(&d))));
        let out = render_html(
            "x",
            "a.md",
            Some(Path::new("/tmp/日本 語")),
            &opts(HtmlMode::Safe),
        )
        .unwrap();
        let d = abspath(Path::new("/tmp/日本 語"));
        let uri = path_to_file_uri(&d);
        assert!(out.contains(&format!("<base href=\"{uri}/\">")));
        assert!(format!("{uri}/").contains("%E6%97%A5%E6%9C%AC%20%E8%AA%9E/"));
    }

    #[cfg(unix)]
    #[test]
    fn base_href_literal_unix() {
        let out = render_html(
            "x",
            "a.md",
            Some(Path::new("/tmp/dir")),
            &opts(HtmlMode::Safe),
        )
        .unwrap();
        assert!(out.contains("<base href=\"file:///tmp/dir/\">"));
        let out = render_html(
            "x",
            "a.md",
            Some(Path::new("/tmp/日本 語")),
            &opts(HtmlMode::Safe),
        )
        .unwrap();
        assert!(out.contains("<base href=\"file:///tmp/%E6%97%A5%E6%9C%AC%20%E8%AA%9E/\">"));
    }

    #[test]
    fn raw_mode_keeps_tags() {
        let out = raw("a <b>x</b><br>y\n");
        assert!(out.contains("<b>x</b>"));
        assert!(out.contains("<br>"));
    }

    #[test]
    fn text_mode_escapes_html() {
        let out = text_mode("a <b>x</b>\n\n<script>alert(1)</script>\n");
        assert!(out.contains("&lt;b&gt;"));
        assert!(!out.contains("<b>"));
        assert!(out.contains("&lt;script&gt;"));
        assert!(!out.contains("<script>alert"));
    }

    #[test]
    fn text_mode_keeps_mermaid_script() {
        let o = RenderOptions {
            mermaid_src: "file:///m.js",
            ..opts(HtmlMode::Text)
        };
        let out = rh(MM, &o);
        assert!(out.contains("<script nonce=\"N\" src=\"file:///m.js\"></script>"));
    }

    // open_markdown の出力先: cache/html/<sha1(path)[:16]>/<stem>.html
    #[test]
    fn preview_file_name() {
        let c = Path::new("/tmp/x/cache");
        // 存在しないパスは abspath のまま hash する
        let p = Path::new("/nonexistent-rviewer/x/a.md");
        let a = preview_file(c, p);
        assert_eq!(a, preview_file(c, p));
        assert_ne!(a, preview_file(c, Path::new("/nonexistent-rviewer/y/a.md")));
        assert_eq!(a.parent().unwrap().parent().unwrap(), c.join("html"));
        assert_eq!(a.file_name().unwrap(), "a.html");
        let dir = a.parent().unwrap().file_name().unwrap().to_str().unwrap();
        assert_eq!(dir.len(), 16);
        assert!(dir.bytes().all(|b| b.is_ascii_hexdigit()));
        let digest = Sha1::digest(abspath(p).to_string_lossy().as_bytes());
        let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
        assert_eq!(dir, hex);
    }

    // `..` が入っていても、同じファイルは同じ場所になる
    #[test]
    fn preview_file_normalizes_path() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("a.md");
        std::fs::write(&f, "x").unwrap();
        std::fs::create_dir(t.path().join("sub")).unwrap();
        let c = Path::new("/tmp/x/cache");
        let dotted = t.path().join("sub").join("..").join("a.md");
        assert_eq!(preview_file(c, &f), preview_file(c, &dotted));
    }

    // xviewer は path.resolve() の hash。リンクは実体と同じ場所になる
    #[cfg(unix)]
    #[test]
    fn preview_file_resolves_symlink() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("a.md");
        std::fs::write(&f, "x").unwrap();
        let l = t.path().join("link.md");
        std::os::unix::fs::symlink(&f, &l).unwrap();
        let c = Path::new("/tmp/x/cache");
        assert_eq!(preview_file(c, &l), preview_file(c, &f));
    }

    #[test]
    fn mermaid_block() {
        let out = safe(MM);
        assert!(out.contains("<pre class=\"mermaid\">A --&gt; B\n</pre>"));
        let out = safe(&MM.replace("mermaid", "Mermaid"));
        assert!(out.contains("<pre class=\"mermaid\">"));
    }

    #[test]
    fn other_fence_unchanged() {
        let out = safe("```python\nx = 1\n```\n");
        assert!(out.contains("<code class=\"language-python\">"));
        assert!(!out.contains("class=\"mermaid\""));
    }

    #[test]
    fn mermaid_script_once() {
        let o = RenderOptions {
            mermaid_src: "https://example.com/m.js",
            ..opts(HtmlMode::Raw)
        };
        let out = rh(&format!("{MM}\n{MM}"), &o);
        assert_eq!(
            count(&out, "<script src=\"https://example.com/m.js\"></script>"),
            1
        );
        assert_eq!(count(&out, "mermaid.initialize"), 1);
        assert!(out.find("<script").unwrap() < out.find("</body>").unwrap());
    }

    #[test]
    fn mermaid_cdn_has_integrity() {
        let out = raw(MM);
        assert!(out.contains(&format!("integrity=\"{MERMAID_CDN_INTEGRITY}\"")));
        assert!(out.contains("crossorigin=\"anonymous\""));
    }

    #[test]
    fn mermaid_file_uri_has_no_integrity() {
        let o = RenderOptions {
            mermaid_src: "file:///tmp/m.js",
            ..opts(HtmlMode::Raw)
        };
        let out = rh(MM, &o);
        assert!(!out.contains("integrity"));
        assert!(!out.contains("crossorigin"));
    }

    #[test]
    fn no_mermaid_no_script() {
        assert!(!safe("# hi\n\n```python\nx\n```\n").contains("<script"));
    }

    // test_mermaid_local_path
    #[test]
    fn mermaid_local_path_by_os() {
        let env = Env::new("/h").with("RVIEWER_DIR", "/iso");
        for os in [Os::Linux, Os::Windows] {
            assert_eq!(
                mermaid_local_path(os, &env),
                Path::new("/iso/data/mermaid.min.js")
            );
        }
        let env = Env::new("/h").with("XDG_DATA_HOME", "/xdg");
        assert_eq!(
            mermaid_local_path(Os::Linux, &env),
            Path::new("/xdg/rviewer/mermaid.min.js")
        );
        let env = Env::new("/home/u");
        assert_eq!(
            mermaid_local_path(Os::Linux, &env),
            Path::new("/home/u/.local/share/rviewer/mermaid.min.js")
        );
        let env = Env::new("/h")
            .with("LOCALAPPDATA", "/local")
            .with("XDG_DATA_HOME", "/ignored");
        assert_eq!(
            mermaid_local_path(Os::Windows, &env),
            Path::new("/local/rviewer/mermaid.min.js")
        );
    }

    // test_mermaid_src / test_mermaid_src_default_in_document
    #[test]
    fn mermaid_src_prefers_local_file() {
        for os in [Os::Linux, Os::Windows] {
            let d = tempfile::tempdir().unwrap();
            let env = Env::new(d.path()).with("RVIEWER_DIR", d.path().to_str().unwrap());
            assert_eq!(mermaid_src(os, &env), MERMAID_CDN);
            let f = d.path().join("data").join("mermaid.min.js");
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, "//").unwrap();
            let got = mermaid_src(os, &env);
            assert_eq!(got, path_to_file_uri(&f));
            assert!(got.starts_with("file://"));
            // 文書の中でも、渡した場所が script の src になる (CDN は出ない)
            let o = RenderOptions {
                mermaid_src: &got,
                ..opts(HtmlMode::Safe)
            };
            let out = rh(MM, &o);
            assert!(out.contains(&format!("src=\"{got}\"")));
            assert!(!out.contains(MERMAID_CDN));
        }
    }

    #[test]
    fn css_follows_browser_color_scheme() {
        let out = safe("x");
        assert!(out.contains("prefers-color-scheme: dark"));
    }

    // ---- 行番号 (#47) ----
    const LN_SAMPLE: &str = concat!(
        "\n",                           // 1
        "# 見出し\n",                   // 2
        "\n",                           // 3
        "段落 1 行目\n",                // 4
        "段落 2 行目\n",                // 5
        "\n",                           // 6
        "\n",                           // 7
        "\n",                           // 8
        "後の段落\n",                   // 9
        "\n",                           // 10
        "- 項目 A\n",                   // 11
        "  - 入れ子 A-1\n",             // 12
        "    - 3 段目\n",               // 13
        "- 項目 B\n",                   // 14
        "\n",                           // 15
        "> 引用 1\n",                   // 16
        ">\n",                          // 17
        "> > 入れ子の引用\n",           // 18
        "\n",                           // 19
        "| a | b |\n",                  // 20
        "|---|---|\n",                  // 21
        "| 1 | 2 |\n",                  // 22
        "\n",                           // 23
        "---\n",                        // 24
        "\n",                           // 25
        "<div class=\"raw\">x</div>\n", // 26
        "\n",                           // 27
        "```mermaid\n",                 // 28
        "A --> B\n",                    // 29
        "```\n",                        // 30
        "\n",                           // 31
        "最後\n",                       // 32
    );

    #[test]
    fn line_numbers_off_is_unchanged() {
        let texts = [
            "# T\n\n|a|b|\n|-|-|\n|1|2|\n\n~~x~~\n",
            MM,
            LN_SAMPLE,
            "```python\nx = '<a>'\n```\n\n    y\n",
        ];
        for t in texts {
            for mode in [HtmlMode::Raw, HtmlMode::Text, HtmlMode::Safe] {
                let a = rh(t, &opts(mode));
                let b = rh(
                    t,
                    &RenderOptions {
                        line_numbers: false,
                        ..opts(mode)
                    },
                );
                assert_eq!(a, b);
                // 図の CSS と script は行番号のクラス名を含むので、本文と LN_CSS を見る
                assert!(!body_of(&a).contains("xv-ln"));
                assert!(!a.contains(LN_CSS));
                assert!(a.contains("<body>\n"));
            }
        }
    }

    #[test]
    fn line_numbers_positions() {
        let out = lnum(LN_SAMPLE, HtmlMode::Safe);
        let out = body_of(&out);
        assert!(out.contains(&format!("<h1>{}見出し</h1>", ln(2))));
        assert!(out.contains(&format!("<p>{}段落 1 行目\n段落 2 行目</p>", ln(4))));
        assert!(out.contains(&format!("<p>{}後の段落</p>", ln(9))));
        assert!(out.contains(&format!("<li>{}項目 A", ln(11))));
        assert!(out.contains(&format!("<li>{}入れ子 A-1", ln(12))));
        assert!(out.contains(&format!("<li>{}3 段目", ln(13))));
        assert!(out.contains(&format!("<li>{}項目 B", ln(14))));
        assert!(out.contains(&format!("<p>{}引用 1</p>", ln(16))));
        assert!(out.contains(&format!("<p>{}入れ子の引用</p>", ln(18))));
        assert!(out.contains(&format!("<div class=\"xv-ln-block\">{}<table>", ln(20))));
        assert!(out.contains(&format!("<div class=\"xv-ln-block\">{}<hr />", ln(24))));
        assert!(out.contains(&format!(
            "<div class=\"xv-ln-block\">{}</div>\n<div class=\"raw\">x</div>",
            ln(26)
        )));
        assert!(out.contains(&format!(
            "<div class=\"xv-ln-block\">{}<pre class=\"mermaid\">",
            ln(28)
        )));
        assert!(out.contains(&format!("<p>{}最後</p>", ln(32))));
        assert_eq!(
            numbers(out),
            vec![2, 4, 9, 11, 12, 13, 14, 16, 18, 20, 24, 26, 28, 32]
        );
    }

    #[test]
    fn line_numbers_body_class_and_blocks() {
        let out = lnum("# a\n\nb\n", HtmlMode::Safe);
        assert!(out.contains("<body class=\"xv-ln-on\">"));
        assert_eq!(count(&out, "<div class=\"xv-ln-block\">"), 2);
    }

    #[test]
    fn line_numbers_no_duplicate() {
        let out = lnum(LN_SAMPLE, HtmlMode::Safe);
        let n = numbers(body_of(&out));
        let set: HashSet<_> = n.iter().collect();
        assert_eq!(n.len(), set.len());
        assert!(out.contains("<div class=\"xv-ln-block\"><ul>"));
        assert!(out.contains("<div class=\"xv-ln-block\"><blockquote>"));
    }

    #[test]
    fn line_numbers_loose_list() {
        let out = lnum("1. 一\n2. 二\n\n   二の段落\n3. 三\n", HtmlMode::Safe);
        let out = body_of(&out);
        assert!(out.contains(&format!("<li>\n<p>{}一</p>", ln(1))));
        assert!(out.contains(&format!("<li>\n<p>{}二</p>", ln(2))));
        assert!(out.contains("<p>二の段落</p>"));
        assert!(out.contains(&format!("<li>\n<p>{}三</p>", ln(5))));
        assert_eq!(numbers(out), vec![1, 2, 5]);
    }

    #[test]
    fn line_numbers_fence_code() {
        let text = "前\n\n```python\nif a < b:\n    s = \"x\" + 'y' & z\n\n    return\n```\n";
        let out = lnum(text, HtmlMode::Safe);
        let out = body_of(&out);
        let want = format!(
            "<div class=\"xv-ln-block\"><pre><code class=\"language-python\">{}if a &lt; b:\n{}    s = &quot;x&quot; + 'y' &amp; z\n{}\n{}    return\n</code></pre>\n</div>",
            ln(4),
            ln(5),
            ln(6),
            ln(7)
        );
        assert!(out.contains(&want), "{out}");
        // ``` の行 (3 行目と 8 行目) には番号を付けず、空の行も出さない
        assert_eq!(numbers(out), vec![1, 4, 5, 6, 7]);
        assert!(!out.contains("<code class=\"language-python\">\n"));
    }

    fn pre_code(s: &str) -> &str {
        let i = s.find("<pre><code").unwrap();
        let j = s[i..].find("</pre>").unwrap() + i + "</pre>".len();
        &s[i..j]
    }

    fn strip_ln(s: &str) -> String {
        let mut out = String::new();
        let mut rest = s;
        let pat = "<span class=\"xv-ln\">";
        while let Some(i) = rest.find(pat) {
            out.push_str(&rest[..i]);
            let r = &rest[i..];
            let end = r.find("</span>").unwrap() + "</span>".len();
            rest = &r[end..];
        }
        out.push_str(rest);
        out
    }

    #[test]
    fn line_numbers_fence_matches_default_escaping() {
        let text = "```js extra\nx = '<&>\"'\ny\n```\n";
        let plain = safe(text);
        let numbered = lnum(text, HtmlMode::Safe);
        let code = pre_code(&plain);
        assert!(code.starts_with("<pre><code class=\"language-js\">"));
        let got = pre_code(&numbered);
        assert_eq!(strip_ln(got), code);
        assert_eq!(numbers(got), vec![2, 3]);
    }

    #[test]
    fn line_numbers_fence_without_lang_and_empty() {
        let out = lnum("```\na\n```\n\n```\n```\n", HtmlMode::Safe);
        let out = body_of(&out);
        assert!(out.contains(&format!("<pre><code>{}a\n</code></pre>", ln(2))));
        assert!(out.contains("<pre><code></code></pre>"));
        assert_eq!(numbers(out), vec![2]);
    }

    #[test]
    fn line_numbers_indented_code() {
        let out = lnum("段落\n\n    x = 1\n    y = 2\n\n    z <\n", HtmlMode::Safe);
        let out = body_of(&out);
        let want = format!(
            "<div class=\"xv-ln-block\"><pre><code>{}x = 1\n{}y = 2\n{}\n{}z &lt;\n</code></pre>\n</div>",
            ln(3),
            ln(4),
            ln(5),
            ln(6)
        );
        assert!(out.contains(&want), "{out}");
        assert_eq!(numbers(out), vec![1, 3, 4, 5, 6]);
    }

    #[test]
    fn line_numbers_code_in_list() {
        let out = lnum("- 項目\n\n  ```\n  a\n  ```\n", HtmlMode::Safe);
        let out = body_of(&out);
        assert!(out.contains(&format!("<pre><code>{}a\n</code></pre>", ln(4))));
        assert_eq!(numbers(out), vec![1, 4]);
    }

    #[test]
    fn line_numbers_mermaid_unchanged() {
        let text = format!("x\n\n{MM}");
        let plain = safe(&text);
        let out = lnum(&text, HtmlMode::Safe);
        let pre = "<pre class=\"mermaid\">A --&gt; B\n</pre>";
        assert!(plain.contains(pre));
        assert!(out.contains(&format!(
            "<div class=\"xv-ln-block\">{}{pre}\n</div>",
            ln(3)
        )));
        assert_eq!(numbers(body_of(&out)), vec![1, 3]);
        assert_eq!(count(&out, "mermaid.initialize"), 1);
    }

    #[test]
    fn line_numbers_text_and_raw() {
        let text = "a\n\n<div>x</div>\n\n<b>y</b> z\n";
        let out = lnum(text, HtmlMode::Text);
        let out = body_of(&out);
        assert!(!out.contains("<div>x</div>"));
        assert!(out.contains(&format!("<p>{}&lt;div&gt;x&lt;/div&gt;</p>", ln(3))));
        assert!(out.contains(&format!("<p>{}&lt;b&gt;y&lt;/b&gt; z</p>", ln(5))));
        let out = lnum(text, HtmlMode::Raw);
        let out = body_of(&out);
        assert!(out.contains(&format!(
            "<div class=\"xv-ln-block\">{}</div>\n<div>x</div>",
            ln(3)
        )));
        assert!(out.contains(&format!("<p>{}<b>y</b> z</p>", ln(5))));
    }

    #[test]
    fn line_numbers_safe_equals_raw() {
        let text = "a\n\n<div>x</div>\n\n<b>y</b> z\n";
        let s = lnum(text, HtmlMode::Safe);
        let r = lnum(text, HtmlMode::Raw);
        assert_eq!(body_of(&s), body_of(&r));
        assert!(!numbers(body_of(&s)).is_empty());
        assert!(s.contains(&format!("<p>{}<b>y</b> z</p>", ln(5))));
        for t in [MM, LN_SAMPLE] {
            assert_eq!(
                numbers(body_of(&lnum(t, HtmlMode::Safe))),
                numbers(body_of(&lnum(t, HtmlMode::Raw)))
            );
        }
    }

    #[test]
    fn line_numbers_css() {
        let out = lnum("x", HtmlMode::Safe);
        let css = &out[out.find("<style>").unwrap()..out.find("</style>").unwrap()];
        for k in [
            ".xv-ln {",
            ".xv-ln-block",
            "body.xv-ln-on",
            "@media print",
            "white-space: pre",
        ] {
            assert!(css.contains(k), "{k}");
        }
        assert!(!css.contains("::before"));
        assert!(!safe("x").contains("@media print"));
    }

    #[test]
    fn line_numbers_html_block_not_wrapped() {
        let text = "<details>\n<summary>S</summary>\n\nhello\n\n</details>\n";
        let out = lnum(text, HtmlMode::Safe);
        let out = body_of(&out);
        let want = format!(
            "<div class=\"xv-ln-block\">{}</div>\n<details>\n<summary>S</summary>\n<div class=\"xv-ln-block\"><p>{}hello</p>\n</div>\n</details>\n",
            ln(1),
            ln(4)
        );
        assert!(out.contains(&want), "{out}");
        assert_eq!(numbers(out), vec![1, 4]);
    }

    #[test]
    fn line_numbers_html_comment_has_no_number() {
        let out = lnum("<!-- note -->\n\ntext\n", HtmlMode::Safe);
        let out = body_of(&out);
        assert!(out.contains("<!-- note -->"));
        assert_eq!(numbers(out), vec![3]);
    }

    #[test]
    fn line_numbers_list_item_with_empty_first_line() {
        let out = lnum("-\n  foo\n- bar\n", HtmlMode::Safe);
        let out = body_of(&out);
        assert!(out.contains(&format!("<li>{}foo</li>", ln(2))));
        assert!(out.contains(&format!("<li>{}bar</li>", ln(3))));
    }

    #[test]
    fn line_numbers_heading_in_blockquote() {
        let out = lnum("> para\n>\n> # H\n", HtmlMode::Safe);
        let out = body_of(&out);
        assert!(out.contains(&format!("<p>{}para</p>", ln(1))));
        assert!(out.contains(&format!("<h1>{}H</h1>", ln(3))));
        assert_eq!(nums("> # H\n"), vec![1]);
    }

    #[test]
    fn line_numbers_fence_at_blockquote_start() {
        assert_eq!(nums("> ```\n> a\n> ```\n"), vec![2]);
    }

    #[test]
    fn line_numbers_ignores_user_span() {
        let text = "a\n\n<p><span class=\"xv-ln\">3 </span>x</p>\n";
        let out = lnum(text, HtmlMode::Safe);
        let out = body_of(&out);
        assert!(out.contains(&format!(
            "<div class=\"xv-ln-block\">{}</div>\n<p><span class=\"xv-ln\">3 </span>x</p>",
            ln(3)
        )));
    }

    #[test]
    fn line_numbers_fence_at_list_item_start() {
        assert_eq!(nums("- ```\n  x\n  ```\n"), vec![2]);
    }

    #[test]
    fn line_numbers_nested_container_in_list_item_no_duplicate() {
        for text in ["- - a\n  - b\n", "1. - a\n", "- > a\n"] {
            let n = nums(text);
            let set: HashSet<_> = n.iter().collect();
            assert!(n[0] == 1 && n.len() == set.len(), "{text:?} {n:?}");
        }
    }

    #[test]
    fn line_numbers_list_with_empty_first_line_has_one_number() {
        assert_eq!(nums("-\n  foo\n"), vec![2]);
    }

    #[test]
    fn line_numbers_blockquote_starting_with_comment() {
        assert_eq!(nums_mode("> <!-- c -->\n> a\n", HtmlMode::Raw), vec![2]);
    }

    #[test]
    fn line_numbers_heading_in_list_item_inside_element() {
        let out = lnum("- # h\n", HtmlMode::Safe);
        let out = body_of(&out);
        assert!(out.contains(&format!("<h1>{}h</h1>", ln(1))));
        assert_eq!(numbers(out), vec![1]);
    }

    #[test]
    fn line_numbers_blockquote_starting_with_table_or_mermaid() {
        assert_eq!(nums("> | a |\n> |---|\n> | b |\n"), vec![1]);
        assert_eq!(nums("\n> ```mermaid\n> A\n> ```\n"), vec![2]);
    }

    // ---- html_mode ----
    #[test]
    fn html_mode_values() {
        for (m, s) in [
            (HtmlMode::Text, "text"),
            (HtmlMode::Safe, "safe"),
            (HtmlMode::Raw, "raw"),
        ] {
            assert_eq!(m.as_str(), s);
            assert_eq!(HtmlMode::normalize(s), m);
        }
        assert_eq!(HtmlMode::default(), HtmlMode::Safe);
        for v in ["", "unknown", "SAFE"] {
            assert_eq!(HtmlMode::normalize(v), HtmlMode::Safe);
        }
        assert_eq!(RenderOptions::default().html_mode, HtmlMode::Safe);
    }

    // test_invalid_html_mode_falls_back_to_safe / test_default_is_safe
    #[test]
    fn invalid_html_mode_falls_back_to_safe() {
        let src = format!("<b>x</b>\n\n<script>alert(1)</script>\n\n{MM}");
        let safe_out = safe(&src);
        for bad in ["", "bogus", "TEXT", "true"] {
            let o = RenderOptions {
                html_mode: HtmlMode::normalize(bad),
                ..opts(HtmlMode::Safe)
            };
            assert_eq!(rh(&src, &o), safe_out, "{bad:?}");
        }
        // config の正規化とも食い違わない
        for v in ["text", "safe", "raw", "bogus", ""] {
            let n = crate::config::normalize_markdown_html(Some(&serde_json::json!(v)));
            assert_eq!(HtmlMode::normalize(v).as_str(), n);
        }
    }

    // test_parts_normalizes_html_mode: 不明な値は safe (HTML を解釈する)
    #[test]
    fn parts_normalizes_html_mode() {
        let safe_body = render_body("<b>x</b>\n", false, HtmlMode::Safe).unwrap().0;
        for m in ["", "TEXT", "bogus"] {
            let got = render_body("<b>x</b>\n", false, HtmlMode::normalize(m))
                .unwrap()
                .0;
            assert_eq!(got, safe_body, "{m:?}");
        }
        assert!(safe_body.contains("<b>x</b>"));
        let text_body = render_body("<b>x</b>\n", false, HtmlMode::Text).unwrap().0;
        assert!(text_body.contains("&lt;b&gt;x&lt;/b&gt;"));
    }

    // test_line_numbers_body_only
    #[test]
    fn render_body_only() {
        let (out, has_mermaid) = render_body("# a\n\nb\n", true, HtmlMode::Safe).unwrap();
        assert!(out.contains(&format!("<h1>{}a</h1>", ln(1))));
        assert_eq!(numbers(&out), vec![1, 3]);
        assert!(!has_mermaid);
        assert!(render_body(MM, false, HtmlMode::Safe).unwrap().1);
        // 本文だけなので、CSP も head も無い
        assert!(!out.contains("<head>") && !out.contains("Content-Security-Policy"));
    }

    // CSS は xviewer の値 (違えば xviewer を正とする)
    #[test]
    fn css_matches_xviewer() {
        assert!(CSS.contains("max-width: 980px"));
        assert!(CSS.contains("color: #1f2328; background: #fff;"));
        assert!(CSS.contains("a { color: #4493f8; }"));
        assert!(LN_CSS.contains("line-height: 2.2; line-height: 1lh;"));
        assert!(LN_CSS.contains("body.xv-ln-on { padding-left: 4.5em; }"));
        let out = lnum("x", HtmlMode::Safe);
        assert!(out.contains(&format!("<style>{CSS}{LN_CSS}</style>")));
        assert!(safe("x").contains(&format!("<style>{CSS}</style>")));
    }

    #[test]
    fn safe_keeps_tags() {
        let text =
            "<details><summary>s</summary>d</details>\n\na<br>b <img src=\"x.png\" width=\"40\">\n";
        let out = safe(text);
        let out = body_of(&out);
        assert!(out.contains("<details><summary>s</summary>d</details>"));
        assert!(out.contains("<br>"));
        assert!(out.contains("<img src=\"x.png\" width=\"40\">"));
    }

    #[test]
    fn csp_directives() {
        let o = RenderOptions {
            nonce: Some("abc123"),
            ..Default::default()
        };
        let out = rh("x", &o);
        let policy = csp_of(&out);
        assert!(policy.contains("script-src 'nonce-abc123'"));
        let script_src: Vec<_> = policy
            .split(';')
            .filter(|d| d.trim().starts_with("script-src"))
            .collect();
        assert_eq!(script_src.len(), 1);
        assert!(!script_src[0].contains("'unsafe-inline'"));
        assert!(!script_src[0].contains("'unsafe-eval'"));
        assert!(policy.contains("default-src 'none'"));
        assert!(policy.contains("base-uri 'none'"));
        assert!(!policy.contains("frame-ancestors"));
        // xviewer の CSP_TEMPLATE と同じ文字列
        assert_eq!(
            csp("abc123", true),
            "default-src 'none'; script-src 'nonce-abc123'; img-src * data: file:; \
             style-src 'unsafe-inline'; font-src data: file:; base-uri 'none'; form-action 'none'"
        );
    }

    #[test]
    fn without_local_files_csp_allows_no_file_or_network_path() {
        let text = "![a](//host/a.png) ![b](file://host/b.png)\n\n\
                    <img src=\"\\\\host\\s\\c.png\"> <video poster=\"//host/p.png\"></video>\n\n\
                    <style>body { background: url(//host/d.png) }</style>";
        for mode in [HtmlMode::Safe, HtmlMode::Text] {
            let o = RenderOptions {
                local_files: false,
                ..opts(mode)
            };
            let out = render_html(text, TITLE, None, &o).unwrap();
            let policy = csp_of(&out);
            assert_eq!(
                policy,
                "default-src 'none'; script-src 'nonce-N'; img-src http: https: data:; \
                 style-src 'unsafe-inline'; font-src data:; base-uri 'none'; form-action 'none'"
            );
            // CSP は、本文より前にある
            assert!(out.find("Content-Security-Policy").unwrap() < out.find("<body").unwrap());
            assert!(!out.contains("<base "), "{out}");
        }
    }

    #[test]
    fn safe_head_order() {
        let out = safe("x");
        let head = head_of(&out);
        let keys = [
            "<meta charset=\"utf-8\">",
            "<base ",
            "Content-Security-Policy",
            "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">",
            "<title>",
            "<style>",
        ];
        let pos: Vec<usize> = keys.iter().map(|k| head.find(k).unwrap()).collect();
        let mut sorted = pos.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(pos, sorted);
        let base = path_to_file_uri(&abspath(Path::new("/tmp")));
        assert!(head.contains(&format!("<base href=\"{}/\">", base.trim_end_matches('/'))));
    }

    #[test]
    fn safe_neutralizes_meta_refresh() {
        let tags = [
            "<meta http-equiv=\"refresh\" content=\"0;url=http://e.example/\">",
            "<META HTTP-EQUIV=\"REFRESH\" CONTENT=\"0;url=http://e.example/\">",
            "<meta\nhttp-equiv=\"refresh\"\ncontent=\"0;url=http://e.example/\">",
            "<meta   http-equiv = \"refresh\" content=\"0\" />",
            "<div>\n<me<meta>ta http-equiv=\"refresh\" content=\"0;url=http://e.example/\">",
            "<div>\n<meta http-equiv=\"refresh\" content=\"0;url=http://e.example/\"",
            "<meta/http-equiv=\"refresh\" content=\"0;url=http://e.example/\">",
            "<base href=\"https://example.com/\">",
            "<BASE/href=\"https://example.com/\">",
        ];
        // text と safe のどちらも置き換える (text の本文の HTML は元から文字だが、同じ検査を通す)
        for tag in tags {
            let text = format!("a\n\n{tag}\n\nb\n");
            for mode in [HtmlMode::Safe, HtmlMode::Text] {
                let out = rh(&text, &opts(mode));
                let body = body_of(&out).to_lowercase();
                assert!(!body.contains("<meta") && !body.contains("<base"), "{tag}");
                assert!(
                    body.contains("&lt;meta") || body.contains("&lt;base"),
                    "{tag}"
                );
                assert!(head_of(&out).contains("<meta charset=\"utf-8\">"));
                assert!(head_of(&out).contains("Content-Security-Policy"));
            }
            // raw は置き換えない (本文はそのまま。タグとして解釈されない形は comrak が文字にする)
            let r = body_of(&raw(&text)).to_lowercase();
            assert!(r.contains("refresh") || r.contains("href"), "{tag}");
        }
    }

    #[test]
    fn safe_mermaid_nonce_cdn() {
        let o = RenderOptions {
            nonce: Some("N1"),
            ..Default::default()
        };
        let out = rh(MM, &o);
        assert!(out.contains(&format!(
            "<script nonce=\"N1\" src=\"{MERMAID_CDN}\" integrity=\"{MERMAID_CDN_INTEGRITY}\" crossorigin=\"anonymous\"></script>"
        )));
        assert!(out.contains(&format!("<script nonce=\"N1\">{MERMAID_JS}</script>")));
        assert!(MERMAID_JS.starts_with("if (window.mermaid) {"));
        assert!(MERMAID_JS.contains(
            "mermaid.initialize({startOnLoad: !run, theme: matchMedia(\"(prefers-color-scheme: dark)\").matches ? \"dark\" : \"default\"});"
        ));
        assert!(MERMAID_JS.contains("await mermaid.run({nodes});"));
        assert!(csp_of(&out).contains("script-src 'nonce-N1'"));
    }

    #[test]
    fn mermaid_raw_html_div_kept() {
        const DIV: &str = "<div class=\"mermaid\">\nC --> D\n</div>";
        let text = format!("{MM}\n{DIV}\n");
        for mode in [HtmlMode::Safe, HtmlMode::Raw] {
            let out = rh(&text, &opts(mode));
            assert!(body_of(&out).contains(DIV), "{mode:?}");
            assert_eq!(count(&out, "<script"), 2, "{mode:?}");
        }
        let out = rh(&text, &opts(HtmlMode::Text));
        assert!(body_of(&out).contains("&lt;div"));
        assert!(!body_of(&out).contains("<div class=\"mermaid\">"));
        assert_eq!(count(&out, "<script"), 2);
    }

    #[test]
    fn mermaid_css_only_with_mermaid() {
        for line_numbers in [false, true] {
            let o = RenderOptions {
                line_numbers,
                ..opts(HtmlMode::Safe)
            };
            let ln_css = if line_numbers { LN_CSS } else { "" };
            let out = rh(MM, &o);
            assert!(out.contains(&format!("<style>{CSS}{ln_css}{MERMAID_CSS}</style>")));
            let out = rh("x", &o);
            assert!(out.contains(&format!("<style>{CSS}{ln_css}</style>")));
        }
    }

    #[test]
    fn mermaid_script_has_no_closing_tag() {
        let js = MERMAID_JS.to_ascii_lowercase();
        assert!(!js.contains("</script"));
        assert!(!js.contains("<!--"));
    }

    #[test]
    fn mermaid_viewer_in_all_modes() {
        for mode in [HtmlMode::Safe, HtmlMode::Text, HtmlMode::Raw] {
            let out = rh(MM, &opts(mode));
            assert!(head_of(&out).contains("dialog.showModal();"));
            assert!(out.contains("dialog.xv-view {"));
            assert_eq!(count(&out, "<script"), 2);
            let nonces = if mode == HtmlMode::Raw { 0 } else { 2 };
            assert_eq!(count(&out, "<script nonce=\"N\""), nonces);
        }
    }

    #[test]
    fn mermaid_theme_follows_browser() {
        for mode in [HtmlMode::Safe, HtmlMode::Raw, HtmlMode::Text] {
            let out = rh(MM, &opts(mode));
            let start = out.find("mermaid.initialize(").unwrap();
            let init = &out[start..start + out[start..].find("</script>").unwrap()];
            assert!(init.contains(
                "theme: matchMedia(\"(prefers-color-scheme: dark)\").matches ? \"dark\" : \"default\""
            ));
        }
    }

    #[test]
    fn mermaid_theme_does_not_change_csp() {
        let out = safe(MM);
        assert_eq!(csp_of(&out), csp("N", true));
        assert_eq!(count(&out, "<script"), 2);
    }

    #[test]
    fn safe_mermaid_nonce_local() {
        let o = RenderOptions {
            mermaid_src: "file:///m.js",
            nonce: Some("N2"),
            ..Default::default()
        };
        let out = rh(MM, &o);
        assert!(out.contains("<script nonce=\"N2\" src=\"file:///m.js\"></script>"));
        assert!(out.contains("<script nonce=\"N2\">if (window.mermaid) {"));
        assert!(!out.contains("integrity"));
    }

    fn script_tags(out: &str) -> Vec<&str> {
        let mut v = Vec::new();
        let mut rest = out;
        while let Some(i) = rest.find("<script") {
            let r = &rest[i..];
            let e = r.find('>').unwrap();
            v.push(&r[..=e]);
            rest = &r[e..];
        }
        v
    }

    #[test]
    fn safe_document_script_has_no_nonce() {
        let o = RenderOptions {
            mermaid_src: "file:///m.js",
            nonce: Some("N3"),
            ..Default::default()
        };
        let out = rh("```mermaid\nA\n```\n\n<script>alert(1)</script>\n", &o);
        assert!(out.contains("<script>alert(1)</script>"));
        let scripts = script_tags(&out);
        assert_eq!(
            scripts
                .iter()
                .filter(|s| **s == "<script nonce=\"N3\">")
                .count(),
            1
        );
        let plain: Vec<_> = scripts.iter().filter(|s| !s.contains("nonce")).collect();
        assert_eq!(plain, vec![&"<script>"]);
    }

    #[test]
    fn safe_head_order_mermaid() {
        let out = safe(MM);
        let head = head_of(&out);
        let keys = [
            "<meta charset=\"utf-8\">",
            "<base ",
            "Content-Security-Policy",
            "<script nonce=\"N\" src=",
            "<script nonce=\"N\">if (window.mermaid) {",
            "<meta name=\"viewport\"",
            "<title>",
            "<style>",
        ];
        let pos: Vec<usize> = keys.iter().map(|k| head.find(k).unwrap()).collect();
        assert!(pos.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn safe_mermaid_script_before_document() {
        let tails = [
            "<script src=\"https://evil.example/x.js\" a=",
            "<script",
            "<script a=",
            "<img a=\"",
            "<!--",
            "<textarea>",
        ];
        for tail in tails {
            let out = safe(&format!("{MM}\n{tail}"));
            assert_eq!(count(&out, "nonce=\"N\""), 2, "{tail}");
            let body_start = out.find("<body").unwrap();
            assert!(
                out.match_indices("nonce=\"N\"")
                    .all(|(i, _)| i < body_start)
            );
            assert!(!body_of(&out).contains("nonce"));
        }
    }

    // test_mermaid_script_in_head_in_every_mode
    #[test]
    fn mermaid_script_in_head() {
        for mode in [HtmlMode::Raw, HtmlMode::Text, HtmlMode::Safe] {
            let out = rh(MM, &opts(mode));
            assert!(out.find("<base ").unwrap() < out.find("<script").unwrap());
            assert!(out.find("<script").unwrap() < out.find("</head>").unwrap());
            assert!(head_of(&out).contains("mermaid.initialize"));
            assert_eq!(count(&out, "mermaid.initialize"), 1);
            assert!(!out[out.find("<body").unwrap()..].contains("<script src="));
        }
    }

    #[test]
    fn no_script_after_body_content() {
        for mode in [HtmlMode::Text, HtmlMode::Safe, HtmlMode::Raw] {
            let out = rh(&format!("{MM}\n<script"), &opts(mode));
            assert!(out.ends_with("</body></html>\n"));
            let after_head = out.split("</head>").nth(1).unwrap();
            assert!(!after_head.contains("mermaid.initialize"));
            assert!(!after_head.contains("mermaid.min.js"));
            assert!(!after_head.contains("<script src="));
        }
    }

    #[test]
    fn safe_nonce_random_when_omitted() {
        let o = RenderOptions::default();
        let a = rh(MM, &o);
        let b = rh(MM, &o);
        let pick = |s: &str| {
            let k = "script-src 'nonce-";
            let i = s.find(k).unwrap() + k.len();
            s[i..i + s[i..].find('\'').unwrap()].to_owned()
        };
        let (na, nb) = (pick(&a), pick(&b));
        assert!(!na.is_empty() && !nb.is_empty() && na != nb);
        assert!(valid_nonce(&na));
        assert!(a.contains(&format!("nonce=\"{na}\"")));
        assert_ne!(a, b);
    }

    #[test]
    fn generated_nonce_is_urlsafe_22_chars() {
        let n = generate_nonce().unwrap();
        assert_eq!(n.len(), 22);
        assert!(valid_nonce(&n));
    }

    #[test]
    fn default_is_safe() {
        let texts = [
            "a <b>x</b>\n\n<script>alert(1)</script>\n",
            MM,
            "<meta http-equiv=\"refresh\" content=\"0\">\n",
        ];
        for t in texts {
            for ln_on in [false, true] {
                let a = rh(
                    t,
                    &RenderOptions {
                        nonce: Some("N"),
                        line_numbers: ln_on,
                        ..Default::default()
                    },
                );
                let b = rh(
                    t,
                    &RenderOptions {
                        html_mode: HtmlMode::Safe,
                        nonce: Some("N"),
                        line_numbers: ln_on,
                        ..Default::default()
                    },
                );
                assert_eq!(a, b);
            }
        }
        let out = rh(texts[2], &RenderOptions::default());
        assert!(out.contains("Content-Security-Policy"));
        assert!(out.contains("script-src 'nonce-"));
        assert!(!body_of(&out).contains("<meta"));
    }

    // test_raw_has_no_csp_but_safe_and_text_have / test_raw_mermaid_script_has_no_nonce
    #[test]
    fn raw_has_no_csp_but_safe_and_text_have() {
        let texts = [
            "a <b>x</b>\n\n<script>alert(1)</script>\n",
            MM,
            "<meta http-equiv=\"refresh\" content=\"0\">\n",
        ];
        for t in texts {
            for ln_on in [false, true] {
                let with = |mode| {
                    rh(
                        t,
                        &RenderOptions {
                            line_numbers: ln_on,
                            ..opts(mode)
                        },
                    )
                };
                let r = with(HtmlMode::Raw);
                assert!(!r.contains("Content-Security-Policy"));
                assert!(!r.contains("nonce"));
                for mode in [HtmlMode::Safe, HtmlMode::Text] {
                    let out = with(mode);
                    assert!(out.contains("Content-Security-Policy"));
                    assert!(csp_of(&out).contains("script-src 'nonce-N'"));
                    if t == MM {
                        assert_eq!(count(&out, "nonce=\"N\""), 2);
                    }
                }
            }
        }
    }

    // test_text_mode_has_csp_and_neutralizes_meta
    #[test]
    fn text_mode_has_csp_and_neutralizes_meta() {
        let src = format!("{MM}\n<meta http-equiv=\"refresh\" content=\"0;url=http://evil\">\n");
        let out = text_mode(&src);
        assert!(csp_of(&out).contains("script-src 'nonce-N'"));
        let body = body_of(&out).to_lowercase();
        assert!(!body.contains("<meta") && !body.contains("<base"));
        assert!(body.contains("&lt;meta"));
    }

    // test_raw_mermaid_script_has_no_nonce
    #[test]
    fn raw_mermaid_script_has_no_nonce() {
        let o = RenderOptions {
            mermaid_src: "file:///m.js",
            ..opts(HtmlMode::Raw)
        };
        let out = rh(MM, &o);
        assert!(out.contains("<script src=\"file:///m.js\"></script>"));
        assert!(out.contains("<script>if (window.mermaid) {"));
        assert!(!out.contains("nonce"));
    }

    // test_raw_head_order_without_csp: head の並びは CSP を除いて同じ
    #[test]
    fn raw_head_order_without_csp() {
        let out = raw(MM);
        let head = head_of(&out);
        let keys = [
            "<meta charset=\"utf-8\">",
            "<base ",
            "<script src=",
            "<script>if (window.mermaid) {",
            "<meta name=\"viewport\"",
            "<title>",
            "<style>",
        ];
        let pos: Vec<usize> = keys.iter().map(|k| head.find(k).unwrap()).collect();
        assert!(pos.windows(2).all(|w| w[0] < w[1]), "{pos:?}");
    }

    // test_mermaid_initialize_guarded
    #[test]
    fn mermaid_initialize_guarded() {
        for mode in [HtmlMode::Safe, HtmlMode::Text, HtmlMode::Raw] {
            let out = rh(MM, &opts(mode));
            assert_eq!(count(&out, ">if (window.mermaid) {"), 1);
            // 守りの無い初期化が残っていない
            assert_eq!(count(&out, "mermaid.initialize("), 1);
        }
    }

    // test_markdown_no_base_without_base_dir
    #[test]
    fn no_base_without_base_dir() {
        for mode in [HtmlMode::Safe, HtmlMode::Text, HtmlMode::Raw] {
            let out = render_html("x", TITLE, None, &opts(mode)).unwrap();
            assert!(!head_of(&out).contains("<base"));
        }
    }

    // test_markdown_keeps_similar_tags
    #[test]
    fn keeps_similar_tags() {
        let out = safe("<metadata>x</metadata>\n\n<basefont>\n");
        let body = body_of(&out);
        assert!(body.contains("<metadata>") && body.contains("<basefont>"));
        assert!(!body.contains("&lt;metadata") && !body.contains("&lt;basefont"));
    }

    // raw は nonce を渡されなければ作らない (text と safe は作る)
    #[test]
    fn raw_without_nonce_has_none() {
        let out = rh(
            MM,
            &RenderOptions {
                nonce: None,
                ..opts(HtmlMode::Raw)
            },
        );
        assert!(!out.contains("nonce"));
    }

    #[test]
    fn nonce_valid() {
        let generated = generate_nonce().unwrap();
        for n in ["N", "abc123", "A-_z9", generated.as_str()] {
            let o = RenderOptions {
                nonce: Some(n),
                ..Default::default()
            };
            assert!(csp_of(&rh("x", &o)).contains(&format!("'nonce-{n}'")));
        }
    }

    #[test]
    fn nonce_invalid() {
        let bad = [
            "a\"b",
            "a;b",
            "a b",
            "a\tb",
            "",
            "a+b",
            "a/b",
            "ab=",
            "ノンス",
            "a'b",
        ];
        for mode in [HtmlMode::Safe, HtmlMode::Raw, HtmlMode::Text] {
            for n in bad {
                let o = RenderOptions {
                    html_mode: mode,
                    nonce: Some(n),
                    ..Default::default()
                };
                assert!(
                    matches!(
                        render_html("x", TITLE, None, &o),
                        Err(PreviewError::InvalidNonce(_))
                    ),
                    "{n:?}"
                );
            }
        }
    }

    #[test]
    fn meta_inside_raw_text_elements_is_escaped_in_safe() {
        // 仕様 (#83 決定 A): body の <meta は場所によらず文字にする
        for t in [
            "<style>/* <meta */</style>\n",
            "<textarea><meta x></textarea>\n",
        ] {
            let s = safe(t);
            assert!(body_of(&s).contains("&lt;meta") && !body_of(&s).contains("<meta"));
            let r = raw(t);
            assert!(body_of(&r).contains("<meta") && !body_of(&r).contains("&lt;meta"));
        }
    }

    #[test]
    fn safe_keeps_tags_starting_with_meta() {
        let out = safe("<svg><metadata>x</metadata></svg>\n");
        assert!(body_of(&out).contains("<metadata>x</metadata>"));
    }

    // ---- 新規 (comrak への移植で足したもの) ----
    #[test]
    fn dangerous_link_urls_are_neutralized() {
        for mode in [HtmlMode::Safe, HtmlMode::Raw, HtmlMode::Text] {
            let out = rh(
                "[a](javascript:alert(1)) [b](JavaScript:x) ![c](vbscript:x) [d](data:text/html;base64,AA) <javascript:alert(1)>\n",
                &opts(mode),
            );
            let body = body_of(&out).to_lowercase();
            assert!(!body.contains("href=\"javascript"), "{body}");
            assert!(!body.contains("href=\"vbscript"));
            assert!(!body.contains("src=\"vbscript"));
            assert!(!body.contains("href=\"data:text"));
        }
        let out = safe("[ok](https://example.com/) ![i](data:image/png;base64,AA)\n");
        assert!(out.contains("href=\"https://example.com/\""));
        assert!(out.contains("src=\"data:image/png;base64,AA\""));
    }

    #[test]
    fn normpath_and_file_uri() {
        assert_eq!(normpath(Path::new("/a/b/../c/./d")), Path::new("/a/c/d"));
        assert_eq!(normpath(Path::new("/../a")), Path::new("/a"));
        assert_eq!(normpath(Path::new("a/../..")), Path::new(".."));
        #[cfg(unix)]
        assert_eq!(
            path_to_file_uri(Path::new("/a b/日")),
            "file:///a%20b/%E6%97%A5"
        );
    }

    #[test]
    fn silent_html_detection() {
        for s in ["<!-- x -->\n", "</div>\n", "  <!--a--> </p>\n<!--b-->"] {
            assert!(is_silent_html(s), "{s:?}");
        }
        for s in ["", "<div>", "<!-- x --> text", "<!-- open", "</>", "<br>"] {
            assert!(!is_silent_html(s), "{s:?}");
        }
    }
}
