//! MCP から頼まれたファイルを開いてよいかの判定 (通信もファイルの読み書きもしない)。
//!
//! 判定は、リンクを解決した後のパスと名前で行う。`extensions` は頼む側が渡すので、
//! 信用しない。実行される種類は [`is_denied`] の表で、いつでも断る。

use std::path::Path;

use crate::backends::windows_unsafe_part;
use crate::opener;

/// `extensions` を省いたときに、関連付けられたアプリで開いてよい種類。`rv` の初期値と同じ。
/// 圧縮ファイルは入れない。
pub const DEFAULT_EXTENSIONS: &[&str] = &[
    // 文書
    ".pdf", ".xlsx", ".xls", ".docx", ".doc", ".pptx", ".ppt", ".odt", ".ods", ".odp",
    // 画像
    ".png", ".jpg", ".jpeg", ".gif", ".bmp", ".webp", ".tif", ".tiff", ".ico", ".heic", ".heif",
    ".avif", // 音声
    ".mp3", ".wav", ".flac", ".ogg", ".opus", ".m4a", ".aac", ".wma", // 動画
    ".mp4", ".m4v", ".mkv", ".webm", ".mov", ".avi", ".wmv", ".mpg", ".mpeg",
];

/// マクロを含められるのに、拡張子では見分けられない文書 (旧形式の Office と ODF)。
/// Windows で SSH 先から取り寄せた写しに「インターネットから」の印を付け、マクロを Office に止めさせる。
const MACRO_CAPABLE: &[&str] = &[
    ".xls", ".doc", ".ppt", // ODF
    ".odt", ".ods", ".odp", ".odg", ".odf", ".ott", ".ots", ".otp", ".otg", ".fodt", ".fods",
    ".fodp", ".fodg",
];

/// `extensions` の件数の上限。
const MAX_EXTENSIONS: usize = 256;
/// 拡張子 1 つの長さの上限 (`.` を含む)。
const MAX_EXTENSION_LEN: usize = 32;

/// 関連付けられたアプリでは決して開かない種類 (小文字)。テキストとして知っている種類
/// (`.bat`、`.ps1`、`.sh`、`.desktop` など) は、先に「テキストを開くコマンド」に回るので実行されない。
const DENIED: &[&str] = &[
    // Windows のプログラムと部品
    ".exe",
    ".com",
    ".scr",
    ".pif",
    ".cpl",
    ".dll",
    ".ocx",
    ".sys",
    ".drv",
    ".efi",
    ".mui",
    ".ax",
    ".xll",
    ".wll",
    ".winmd",
    ".vxd",
    // Windows の導入用
    ".msi",
    ".msp",
    ".mst",
    ".msu",
    ".msix",
    ".msixbundle",
    ".appx",
    ".appxbundle",
    ".appinstaller",
    ".application",
    ".appref-ms",
    ".gadget",
    ".cab",
    ".vsix",
    ".vsto",
    ".ppkg",
    ".diagcab",
    ".diagcfg",
    ".diagpkg",
    ".theme",
    ".themepack",
    ".deskthemepack",
    ".msstyles",
    // Windows のスクリプト
    ".bat",
    ".cmd",
    ".ps1",
    ".ps1xml",
    ".ps2",
    ".ps2xml",
    ".psc1",
    ".psc2",
    ".psd1",
    ".psm1",
    ".cdxml",
    ".msh",
    ".msh1",
    ".msh2",
    ".mshxml",
    ".msh1xml",
    ".msh2xml",
    ".vb",
    ".vbs",
    ".vbe",
    ".js",
    ".jse",
    ".ws",
    ".wsf",
    ".wsh",
    ".wsc",
    ".sct",
    ".hta",
    ".shb",
    ".shs",
    ".ahk",
    ".au3",
    ".jsxbin",
    ".jsx",
    ".wms",
    ".wmz",
    ".xsl",
    ".xslt",
    // そのほかの言語のスクリプトと、そのデータ
    ".tcl",
    ".tk",
    ".groovy",
    ".gvy",
    ".rb",
    ".pl",
    ".pm",
    ".lua",
    ".r",
    ".rdata",
    ".rds",
    ".jl",
    ".php",
    ".love",
    // 開発ツールのプロジェクトと設定 (開くとコマンドが動きうる)
    ".sln",
    ".csproj",
    ".vbproj",
    ".vcxproj",
    ".code-workspace",
    ".vsmacros",
    ".hpj",
    ".its",
    ".prg",
    ".fxp",
    // 拡張機能と部品
    ".oex",
    ".widget",
    ".plg",
    // 設定の取り込み、ショートカット、起動の指定
    ".reg",
    ".inf",
    ".ins",
    ".isp",
    ".job",
    ".scf",
    ".lnk",
    ".url",
    ".website",
    ".webloc",
    ".library-ms",
    ".search-ms",
    ".searchconnector-ms",
    ".settingcontent-ms",
    ".appcontent-ms",
    ".msc",
    ".grp",
    ".rdp",
    ".wsb",
    ".xbap",
    ".xaml",
    ".manifest",
    ".osd",
    ".pol",
    ".printerexport",
    ".msrcincident",
    ".prf",
    ".ops",
    ".xnk",
    ".pst",
    ".ost",
    ".mcf",
    // ヘルプと、開くとスクリプトが動きうる文書
    ".chm",
    ".hlp",
    ".cnt",
    ".mht",
    ".mhtml",
    ".swf",
    ".air",
    // 証明書の取り込み
    ".cer",
    ".crt",
    ".der",
    ".pfx",
    ".p12",
    ".p7b",
    ".spc",
    ".sst",
    ".stl",
    // Office: マクロ付き、アドイン、旧いひな形
    ".xlsm",
    ".xlsb",
    ".xltm",
    ".xlam",
    ".xla",
    ".xlm",
    ".xlw",
    ".xlt",
    ".docm",
    ".dotm",
    ".dot",
    ".wiz",
    ".pptm",
    ".potm",
    ".pot",
    ".ppsm",
    ".ppam",
    ".ppa",
    ".sldm",
    ".vsdm",
    ".vssm",
    ".vstm",
    ".pub",
    ".pps",
    ".ppz",
    ".wbk",
    ".xlk",
    ".asd",
    // Visio と Project (マクロを持てる)
    ".vsd",
    ".vss",
    ".vst",
    ".vdx",
    ".vsx",
    ".vtx",
    ".vsw",
    ".mpp",
    ".mpt",
    ".mpx",
    ".mpd",
    // Office: データの取り込みと接続、OneNote
    ".iqy",
    ".slk",
    ".oqy",
    ".rqy",
    ".dqy",
    ".odc",
    ".one",
    ".onetoc2",
    ".onepkg",
    ".oxt",
    // Access
    ".accdb",
    ".accde",
    ".accdr",
    ".accdt",
    ".accda",
    ".accdu",
    ".mdb",
    ".mde",
    ".mda",
    ".mad",
    ".mdt",
    ".mdw",
    ".mdz",
    ".ade",
    ".adp",
    ".adn",
    ".maf",
    ".mag",
    ".mam",
    ".maq",
    ".mar",
    ".mas",
    ".mat",
    ".mau",
    ".mav",
    ".maw",
    // ディスク イメージ
    ".iso",
    ".img",
    ".vhd",
    ".vhdx",
    ".vmdk",
    ".dmg",
    ".wim",
    // Java、Python などの実行形式
    ".jar",
    ".jnlp",
    ".class",
    ".pyc",
    ".pyo",
    ".pyz",
    ".pyzw",
    ".py",
    ".pyw",
    ".rbw",
    // Linux とモバイル
    ".appimage",
    ".deb",
    ".rpm",
    ".flatpak",
    ".flatpakref",
    ".flatpakrepo",
    ".snap",
    ".run",
    ".bin",
    ".out",
    ".elf",
    ".x86",
    ".x86_64",
    ".so",
    ".ko",
    ".o",
    ".a",
    ".desktop",
    ".sh",
    ".bash",
    ".zsh",
    ".csh",
    ".ksh",
    ".fish",
    ".apk",
    ".ipa",
    ".xpi",
    ".crx",
    // macOS
    ".app",
    ".command",
    ".tool",
    ".terminal",
    ".workflow",
    ".action",
    ".scpt",
    ".scptd",
    ".applescript",
    ".pkg",
    ".mpkg",
    ".fileloc",
    ".inetloc",
    ".ftploc",
    ".configprofile",
    ".mobileconfig",
    ".prefpane",
    ".kext",
    ".dylib",
    ".plist",
];

/// 解決した後の名前から決めた、開き方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// HTML にしてブラウザで開く。
    Markdown,
    /// テキストを開くコマンドで開く。
    Text,
    /// 関連付けられたアプリで開く。`verify_text` なら、中身がテキストのときはコマンドに回す。
    Associated { verify_text: bool },
    /// 中身の先頭を読み、テキストならコマンドで開く。違えば断る。
    Sniff,
    /// 開かない。
    Refuse,
}

/// 小文字にした拡張子 (`.` 付き)。関連付けの対象にできる形 (ASCII の英数字と `_-+~`) でなければ None。
/// ASCII でない文字は、OS の大文字と小文字の扱いが読めないので、対象にしない。
fn plain_extension(name: &str) -> Option<String> {
    // 小文字にすると ASCII になる文字 (ケルビン記号) があるので、元の拡張子を見る。
    let raw = Path::new(name).extension()?.to_str()?;
    let ext = opener::suffix_lower(name);
    (raw.is_ascii() && is_plain(&ext)).then_some(ext)
}

fn is_plain(ext: &str) -> bool {
    ext.len() > 1
        && ext.len() <= MAX_EXTENSION_LEN
        && ext.strip_prefix('.').is_some_and(|e| {
            e.chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-+~".contains(c))
        })
}

/// 頼む側の `extensions` を整える: 小文字にし、先頭の `.` を補う。形がおかしいものは捨て、
/// 件数を制限する。省いたとき (None) は [`DEFAULT_EXTENSIONS`]。空の一覧は、何も許さない。
pub fn normalize_extensions(raw: Option<&[String]>) -> Vec<String> {
    let Some(raw) = raw else {
        return DEFAULT_EXTENSIONS.iter().map(|s| (*s).to_owned()).collect();
    };
    raw.iter()
        .filter_map(|e| {
            let e = e.trim().to_ascii_lowercase();
            let e = if e.starts_with('.') {
                e
            } else {
                format!(".{e}")
            };
            is_plain(&e).then_some(e)
        })
        .take(MAX_EXTENSIONS)
        .collect()
}

/// [`MACRO_CAPABLE`] の文書か。
pub fn is_macro_capable(name: &str) -> bool {
    let name = name.to_lowercase();
    MACRO_CAPABLE.iter().any(|e| name.ends_with(e))
}

/// いつでも断る種類の名前か (テキストとして知っている名前は、[`route`] が先に扱う)。
pub fn is_denied(name: &str) -> bool {
    DENIED.contains(&opener::suffix_lower(name).as_str())
}

/// 名前と、整えた `extensions` ([`normalize_extensions`]) から開き方を決める。
pub fn route(name: &str, extensions: &[String]) -> Route {
    if opener::is_markdown(name) {
        return Route::Markdown;
    }
    let by_name = opener::text_by_name(name);
    if by_name == Some(true) {
        return Route::Text;
    }
    if is_denied(name) {
        return Route::Refuse;
    }
    match plain_extension(name) {
        Some(ext) if extensions.contains(&ext) => Route::Associated {
            // 名前で「テキストでない」と分からない種類は、中身も確かめる。
            verify_text: by_name.is_none(),
        },
        _ if by_name == Some(false) => Route::Refuse,
        _ => Route::Sniff,
    }
}

/// 先頭が、実行されるプログラムの形 (Windows の MZ、ELF、Mach-O) か。
/// 名前を偽ったプログラムを、関連付けに渡さないための確認。
pub fn is_program_head(head: &[u8]) -> bool {
    const MAGICS: &[&[u8]] = &[
        b"MZ",
        b"\x7fELF",
        &[0xfe, 0xed, 0xfa, 0xce],
        &[0xfe, 0xed, 0xfa, 0xcf],
        &[0xce, 0xfa, 0xed, 0xfe],
        &[0xcf, 0xfa, 0xed, 0xfe],
        &[0xca, 0xfe, 0xba, 0xbe],
    ];
    MAGICS.iter().any(|m| head.starts_with(m))
}

// ---------------------------------------------------------------- パス

/// パスの書き方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathStyle {
    /// `/` 区切りで、大文字と小文字を区別する (Linux と、SSH の接続先)。
    Posix,
    /// `\` か `/` 区切りで、大文字と小文字を区別しない (手元の Windows)。
    Windows,
}

impl PathStyle {
    fn is_sep(self, c: char) -> bool {
        c == '/' || (self == PathStyle::Windows && c == '\\')
    }

    fn parts(self, path: &str) -> impl Iterator<Item = &str> {
        path.split(move |c| self.is_sep(c))
            .filter(|p| !p.is_empty() && *p != ".")
    }

    /// `\\server\share` のような、区切り 2 つで始まるパスか (Windows の UNC とデバイス)。
    fn is_unc(self, path: &str) -> bool {
        self == PathStyle::Windows && path.chars().take(2).filter(|&c| self.is_sep(c)).count() == 2
    }

    /// 絶対パスか。Windows は `X:\...` か UNC。
    pub fn is_absolute(self, path: &str) -> bool {
        match self {
            PathStyle::Posix => path.starts_with('/'),
            PathStyle::Windows => {
                let b = path.as_bytes();
                self.is_unc(path)
                    || (b.len() >= 3
                        && b[0].is_ascii_alphabetic()
                        && b[1] == b':'
                        && self.is_sep(char::from(b[2])))
            }
        }
    }

    /// `path` が `root` の下にあれば、`root` からの相対パス (`/` 区切り)。要素ごとに比べる
    /// (`/a/b` は `/a/bc` を含まない)。`root` そのものと、`..` を含むものは None。
    pub fn relative(self, root: &str, path: &str) -> Option<String> {
        if self.is_unc(root) != self.is_unc(path)
            || !self.is_absolute(root)
            || !self.is_absolute(path)
        {
            return None;
        }
        let mut rest = self.parts(path);
        for r in self.parts(root) {
            let p = rest.next()?;
            let same = match self {
                PathStyle::Posix => r == p,
                PathStyle::Windows => r.eq_ignore_ascii_case(p),
            };
            if !same {
                return None;
            }
        }
        let rest: Vec<&str> = rest.collect();
        (!rest.is_empty() && !rest.contains(&"..")).then(|| rest.join("/"))
    }
}

/// 手元の Windows で、ファイルに触る前に、頼まれたパスを確かめる (`path` は絶対パス)。
/// - UNC は、開いてよいフォルダ `root` の下に書かれたものだけ (ほかのサーバーに接続すると、
///   それだけで認証の情報が送られる)。
/// - `:` (ストリーム)、末尾の `.` と空白、予約名 (`CON` など) を含むものは断る。
pub fn windows_request_allowed(root: &str, path: &str) -> bool {
    let style = PathStyle::Windows;
    let unc = style.is_unc(path);
    if unc && style.relative(root, path).is_none() {
        return false;
    }
    // ドライブ文字の要素は除く。
    style
        .parts(path)
        .skip(usize::from(!unc))
        .all(|p| p == ".." || !windows_unsafe_part(p))
}

/// Windows の `canonicalize` が付ける `\\?\` を外す。`\\?\UNC\` は `\\` に戻す。
/// ドライブでも UNC でもないもの (ボリュームの GUID など) は、そのまま。
pub fn strip_verbatim(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    match path.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_owned(),
        _ => path.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn denied_table_is_well_formed() {
        let mut seen = HashSet::new();
        for ext in DENIED {
            assert!(is_plain(ext), "{ext}");
            assert_eq!(*ext, ext.to_ascii_lowercase());
            assert!(seen.insert(ext), "重複: {ext}");
        }
        for ext in DEFAULT_EXTENSIONS {
            assert!(!seen.contains(ext), "{ext}");
        }
    }

    #[test]
    fn macro_and_script_types_are_refused_even_if_allowed() {
        for ext in [
            "mad", "vsd", "mpp", "pps", "wbk", "wmz", "rdata", "jsxbin", "pst", "widget",
        ] {
            let name = format!("a.{ext}");
            let allowed = normalize_extensions(Some(&[ext.to_owned()]));
            assert_eq!(route(&name, &allowed), Route::Refuse, "{name}");
        }
    }

    /// ソース コードなどのテキストは、許されていても関連付けではなくエディタで開く。
    #[test]
    fn source_text_types_go_to_the_editor_even_if_allowed() {
        for ext in ["tcl", "groovy", "sln", "csproj", "xslt", "py", "ps1", "bat"] {
            let name = format!("a.{ext}");
            let allowed = normalize_extensions(Some(&[ext.to_owned()]));
            assert_eq!(route(&name, &allowed), Route::Text, "{name}");
        }
    }

    /// `.hta` のような名前は拡張子が無いので、表に当たらない。関連付けには回らない。
    #[test]
    fn dot_only_name_never_reaches_the_associated_app() {
        let allowed = normalize_extensions(Some(&["hta".to_owned(), "exe".to_owned()]));
        for name in [".hta", ".exe"] {
            assert_eq!(route(name, &allowed), Route::Sniff, "{name}");
        }
    }
}
