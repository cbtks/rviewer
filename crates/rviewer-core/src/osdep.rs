// コピー元: /home/chiba/git/rmemo/crates/memo-core/src/osdep.rs
// (rmemo のコミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07)
// rviewer の都合で変えた点: フォントと改行 (DocPath / Newline に依存) の部分を削り、
// 名前と環境変数を RVIEWER に変え、二重起動用の runtime_dir を削った。
// 設定の場所は Linux では `~/.config/rviewer` (xviewer と同じ作り)。
// Windows のパッケージ (MSIX) として動いているときの場所 (`package_family`) を足した。
// 一時ファイルでの置き換え (`replace_file`) を足した。

//! OS ごとの違い (設定・キャッシュ・データの場所、URL を開く)。
//!
//! OS と環境変数は引数で受け取れるので、どの OS でも両方の分岐をテストできる。
//! 実環境を使う薄い関数は `*_here` / `Env::from_process` / `Os::current`。

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// OS の種類。Windows 以外は Linux と同じ扱い (XDG の規約)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Linux,
    Windows,
}

impl Os {
    /// 実行中の OS。
    pub const fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else {
            Os::Linux
        }
    }
}

/// 環境変数とホームディレクトリ。テストで差し替えるための入れ物。
#[derive(Debug, Clone, Default)]
pub struct Env {
    vars: HashMap<String, String>,
    /// パッケージ (MSIX) のファミリ名。パッケージとして動いていなければ None。
    package_family: Option<String>,
    /// ホームディレクトリ。
    pub home: PathBuf,
}

impl Env {
    /// 空の環境変数と、指定のホーム。
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Env {
            vars: HashMap::new(),
            package_family: None,
            home: home.into(),
        }
    }

    /// 環境変数を 1 つ設定する。
    pub fn with(mut self, key: &str, value: impl Into<String>) -> Self {
        self.vars.insert(key.to_owned(), value.into());
        self
    }

    /// パッケージ (MSIX) のファミリ名を設定する。空文字は「無い」として扱う。
    pub fn with_package_family(mut self, name: impl Into<String>) -> Self {
        self.package_family = Some(name.into()).filter(|n| !n.is_empty());
        self
    }

    /// 実行中のプロセスの環境変数とホーム (取れなければ `.`)。UTF-8 でない値は無いものとして扱う。
    /// Windows のパッケージとして動いているときは、そのファミリ名も入れる。
    pub fn from_process() -> Self {
        Env {
            vars: std::env::vars().collect(),
            package_family: current_package_family(),
            home: std::env::home_dir().unwrap_or_else(|| PathBuf::from(".")),
        }
    }

    /// 環境変数の値。空文字は「無い」として扱う。
    pub fn get(&self, key: &str) -> Option<&str> {
        self.vars
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }

    /// パッケージ (MSIX) のファミリ名。パッケージとして動いていなければ None。
    pub fn package_family(&self) -> Option<&str> {
        self.package_family.as_deref()
    }
}

/// rviewer のパッケージのファミリ名の、発行元のハッシュより前の部分 (マニフェストの Identity の Name と `_`)。
#[cfg(any(windows, test))]
const OWN_FAMILY_PREFIX: &str = "cbtks.rviewer_";

/// rviewer 自身のパッケージのファミリ名か。別のパッケージのアプリから起動されると、そのアプリの
/// ファミリ名を引き継ぐことがある。そのときは使わない (設定が別のアプリの場所に入ってしまう)。
#[cfg(any(windows, test))]
fn is_own_family(name: &str) -> bool {
    name.starts_with(OWN_FAMILY_PREFIX)
}

/// 実行中のプロセスのパッケージのファミリ名。プロセスの間は変わらないので、1 回だけ調べる。
#[cfg(windows)]
fn current_package_family() -> Option<String> {
    static FAMILY: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    FAMILY.get_or_init(query_package_family).clone()
}

/// パッケージは Windows だけにある。
#[cfg(not(windows))]
fn current_package_family() -> Option<String> {
    None
}

/// Windows API にファミリ名を尋ねる。パッケージでない (`APPMODEL_ERROR_NO_PACKAGE`) ときと、
/// ほかの失敗は None (パッケージなしと同じ場所を使う)。
#[cfg(windows)]
fn query_package_family() -> Option<String> {
    use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
    use windows_sys::Win32::Storage::Packaging::Appx::GetCurrentPackageFamilyName;

    let mut len = 0u32;
    // SAFETY: len は有効な変数。長さ 0 なので、API はバッファー (null) に書かず、要る長さだけを len に入れる。
    let rc = unsafe { GetCurrentPackageFamilyName(&mut len, std::ptr::null_mut()) };
    if rc != ERROR_INSUFFICIENT_BUFFER {
        return None;
    }
    let mut buf = vec![0u16; len as usize];
    // SAFETY: buf は len 文字分 (終端の NUL を含む) の書き込める領域で、呼び出しの間は生きている。
    let rc = unsafe { GetCurrentPackageFamilyName(&mut len, buf.as_mut_ptr()) };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16(&buf[..end])
        .ok()
        .filter(|n| is_own_family(n))
}

/// `%LOCALAPPDATA%` (無ければ `~/AppData/Local`)。
fn local_app_data(env: &Env) -> PathBuf {
    match env.get("LOCALAPPDATA") {
        Some(l) => PathBuf::from(l),
        None => env.home.join("AppData").join("Local"),
    }
}

/// パッケージ (MSIX) の AppData の実の場所: `%LOCALAPPDATA%\Packages\<ファミリ名>\LocalCache`。
/// パッケージとして動いていなければ None。
///
/// パッケージのアプリが AppData に書いたファイルは、Windows がこの下の `Roaming` と `Local` に振り替える。
/// パッケージの外のアプリ (memo、ブラウザなど) からは元のパスで見えないので、
/// 渡したパスをそのまま開けるように、rviewer は初めから振り替え先のパスを使う。
fn package_local_cache(env: &Env) -> Option<PathBuf> {
    let family = env.package_family()?;
    Some(
        local_app_data(env)
            .join("Packages")
            .join(family)
            .join("LocalCache"),
    )
}

/// Windows の、ローミングする AppData の下の rviewer のフォルダ。
fn windows_roaming(env: &Env) -> PathBuf {
    let base = match (package_local_cache(env), env.get("APPDATA")) {
        (Some(p), _) => p.join("Roaming"),
        (None, Some(a)) => PathBuf::from(a),
        (None, None) => env.home.join("AppData").join("Roaming"),
    };
    base.join("rviewer")
}

/// Windows の、ローミングしない AppData の下の rviewer のフォルダ。
fn windows_local(env: &Env) -> PathBuf {
    let base = match package_local_cache(env) {
        Some(p) => p.join("Local"),
        None => local_app_data(env),
    };
    base.join("rviewer")
}

/// 設定の保存先 (config.json など)。`RVIEWER_DIR` が最優先。作成はしない。
/// 次に Windows は `%APPDATA%\rviewer` (無ければ `~/AppData/Roaming/rviewer`)、
/// それ以外は `${XDG_CONFIG_HOME:-~/.config}/rviewer`。
/// パッケージ (MSIX) として動いているときは `%LOCALAPPDATA%\Packages\<ファミリ名>\LocalCache\Roaming\rviewer`
/// (理由は `package_local_cache`)。
pub fn config_dir(os: Os, env: &Env) -> PathBuf {
    if let Some(d) = env.get("RVIEWER_DIR") {
        return PathBuf::from(d);
    }
    match os {
        Os::Windows => windows_roaming(env),
        Os::Linux => {
            let base = match env.get("XDG_CONFIG_HOME") {
                Some(d) => PathBuf::from(d),
                None => env.home.join(".config"),
            };
            base.join("rviewer")
        }
    }
}

/// `rv` コマンドの設定 (`rv.json`。MCP の待ち受けのポートとトークン) の場所。`rv` が書く場所と同じ。
/// `RVIEWER_DIR` があればその直下。無ければ Windows は実際の `%APPDATA%\rviewer` (パッケージとして
/// 動いていても、振り替え先ではない。`rv` はパッケージの外で動くため)、それ以外は `~/.config/rviewer`
/// (`XDG_CONFIG_HOME` は見ない。SSH の接続先では環境変数が分からないので、そろえる)。
pub fn rv_config_path(os: Os, env: &Env) -> PathBuf {
    let dir = match env.get("RVIEWER_DIR") {
        Some(d) => PathBuf::from(d),
        None => match os {
            Os::Windows => match env.get("APPDATA") {
                Some(a) => PathBuf::from(a),
                None => env.home.join("AppData").join("Roaming"),
            }
            .join("rviewer"),
            Os::Linux => env.home.join(".config").join("rviewer"),
        },
    };
    dir.join("rv.json")
}

/// キャッシュ (git の clone、取り寄せたファイル) の置き場所。作成はしない。
/// `RVIEWER_DIR` があるときはその下の `cache` (テストや手動の確認を隔離するため)。
/// 無ければ Windows は `%LOCALAPPDATA%\rviewer\cache`、それ以外は `${XDG_CACHE_HOME:-~/.cache}/rviewer`。
/// パッケージ (MSIX) として動いているときは `%LOCALAPPDATA%\Packages\<ファミリ名>\LocalCache\Local\rviewer\cache`
/// (理由は `package_local_cache`)。
pub fn cache_dir(os: Os, env: &Env) -> PathBuf {
    if let Some(d) = env.get("RVIEWER_DIR") {
        return PathBuf::from(d).join("cache");
    }
    match os {
        Os::Windows => windows_local(env).join("cache"),
        Os::Linux => {
            let base = match env.get("XDG_CACHE_HOME") {
                Some(d) => PathBuf::from(d),
                None => env.home.join(".cache"),
            };
            base.join("rviewer")
        }
    }
}

/// 利用者が置くデータ (mermaid.min.js など) の場所。作成はしない。キャッシュと違い、消えてよいものではない。
/// `RVIEWER_DIR` があるときはその下の `data`。
/// 無ければ Windows は `%LOCALAPPDATA%\rviewer`、それ以外は `${XDG_DATA_HOME:-~/.local/share}/rviewer`。
/// パッケージ (MSIX) として動いているときは `%LOCALAPPDATA%\Packages\<ファミリ名>\LocalCache\Local\rviewer`
/// (理由は `package_local_cache`)。
pub fn data_dir(os: Os, env: &Env) -> PathBuf {
    if let Some(d) = env.get("RVIEWER_DIR") {
        return PathBuf::from(d).join("data");
    }
    match os {
        Os::Windows => windows_local(env),
        Os::Linux => {
            let base = match env.get("XDG_DATA_HOME") {
                Some(d) => PathBuf::from(d),
                None => env.home.join(".local").join("share"),
            };
            base.join("rviewer")
        }
    }
}

/// OpenSSH の設定の置き場所 (`~/.ssh`)。Windows は `%USERPROFILE%\.ssh` (= `Env.home/.ssh`)。作成はしない。
pub fn ssh_dir(_os: Os, env: &Env) -> PathBuf {
    env.home.join(".ssh")
}

/// ローカルのユーザー名。LOGNAME、USER、LNAME、USERNAME の順に見る。
/// どれも無い (空を含む) と None。
pub fn local_user(env: &Env) -> Option<String> {
    ["LOGNAME", "USER", "LNAME", "USERNAME"]
        .iter()
        .find_map(|k| env.get(k).map(str::to_owned))
}

/// ssh-agent のソケット (`SSH_AUTH_SOCK`)。Unix のときだけ意味を持つ。
/// Windows の名前付きパイプは別の経路で扱うので、ここでは使わない。無ければ (空も) None。
pub fn ssh_auth_sock(env: &Env) -> Option<PathBuf> {
    env.get("SSH_AUTH_SOCK").map(PathBuf::from)
}

/// 実環境の設定の保存先。
pub fn config_dir_here() -> PathBuf {
    config_dir(Os::current(), &Env::from_process())
}

/// 実環境のデータの置き場所。
pub fn data_dir_here() -> PathBuf {
    data_dir(Os::current(), &Env::from_process())
}

/// 実環境のキャッシュの置き場所。
pub fn cache_dir_here() -> PathBuf {
    cache_dir(Os::current(), &Env::from_process())
}

/// 書き終えた一時ファイルを `dest` に置き換える (両方の OS で同じ動き)。失敗したら一時ファイルは消え、
/// `dest` は元のまま。一時ファイルは `dest` と同じフォルダに作っておく。
pub fn replace_file(tmp: tempfile::NamedTempFile, dest: &Path) -> io::Result<()> {
    // `persist` は使わない。Windows では、置き換え先をほかが開いていると (同じファイルへの置き換えが
    // 重なったときも) アクセス拒否になる。`fs::rename` は、開いている側が削除の共有を許していれば通る。
    // Windows で付く「一時ファイル」の属性は `keep` で外れるので、必ず置き換えの前に行う。
    let path = tmp.into_temp_path().keep().map_err(|e| e.error)?;
    if let Err(e) = fs::rename(&path, dest) {
        let _ = fs::remove_file(&path);
        return Err(e);
    }
    Ok(())
}

/// 既定のブラウザで `url` を開く (両方の OS で同じ動き)。
/// Linux は `xdg-open`、Windows は ShellExecute 相当 (`opener` クレート)。
/// 起動だけして待たない。単体テストはしない (環境のブラウザを起動してしまうため)。
pub fn open_url(url: &str) -> io::Result<()> {
    opener::open_browser(url).map_err(|e| io::Error::other(e.to_string()))
}

/// 既定のアプリで `path` を開く (ファイルの関連付け。Windows は ShellExecute 相当、Linux は `xdg-open`)。
/// 単体テストはしない (環境のアプリを起動してしまうため)。
pub fn open_path(path: &std::path::Path) -> io::Result<()> {
    opener::open(path).map_err(|e| io::Error::other(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: Os = Os::Windows;
    const LIN: Os = Os::Linux;

    fn home(p: &Path) -> Env {
        Env::new(p)
    }

    #[test]
    fn rv_config_path_ignores_xdg_and_package() {
        let env = home(Path::new("/h"))
            .with("XDG_CONFIG_HOME", "/x")
            .with("APPDATA", "/roaming")
            .with_package_family("cbtks.rviewer_abc");
        assert_eq!(
            rv_config_path(LIN, &env),
            Path::new("/h/.config/rviewer/rv.json")
        );
        assert_eq!(
            rv_config_path(WIN, &env),
            Path::new("/roaming").join("rviewer").join("rv.json")
        );
        assert_eq!(
            rv_config_path(WIN, &home(Path::new("/h"))),
            Path::new("/h/AppData/Roaming/rviewer/rv.json")
        );
        let env = env.with("RVIEWER_DIR", "/d");
        for os in [LIN, WIN] {
            assert_eq!(rv_config_path(os, &env), Path::new("/d/rv.json"));
        }
    }

    #[test]
    fn ssh_dir_and_auth_sock() {
        let env = home(Path::new("/h")).with("SSH_AUTH_SOCK", "/run/agent");
        assert_eq!(ssh_dir(LIN, &env), Path::new("/h/.ssh"));
        assert_eq!(ssh_dir(WIN, &env), Path::new("/h/.ssh"));
        assert_eq!(ssh_auth_sock(&env), Some(PathBuf::from("/run/agent")));
        assert_eq!(ssh_auth_sock(&home(Path::new("/h"))), None);
        assert_eq!(
            ssh_auth_sock(&home(Path::new("/h")).with("SSH_AUTH_SOCK", "")),
            None
        );
    }

    #[test]
    fn config_dir_rviewer_dir_wins() {
        let env = home(Path::new("/t"))
            .with("RVIEWER_DIR", "/t/m")
            .with("APPDATA", "/t/ap");
        assert_eq!(config_dir(WIN, &env), Path::new("/t/m"));
        assert_eq!(config_dir(LIN, &env), Path::new("/t/m"));
        assert_eq!(cache_dir(WIN, &env), Path::new("/t/m/cache"));
        assert_eq!(cache_dir(LIN, &env), Path::new("/t/m/cache"));
    }

    #[test]
    fn config_dir_windows() {
        let env = home(Path::new("/h")).with("APPDATA", "/t");
        assert_eq!(config_dir(WIN, &env), Path::new("/t/rviewer"));
        assert_eq!(
            config_dir(WIN, &home(Path::new("/h"))),
            Path::new("/h/AppData/Roaming/rviewer")
        );
    }

    #[test]
    fn config_dir_linux() {
        let env = home(Path::new("/h")).with("APPDATA", "ignored");
        assert_eq!(config_dir(LIN, &env), Path::new("/h/.config/rviewer"));
        let env = home(Path::new("/h")).with("XDG_CONFIG_HOME", "/x");
        assert_eq!(config_dir(LIN, &env), Path::new("/x/rviewer"));
    }

    #[test]
    fn config_dir_does_not_create() {
        let t = tempfile::tempdir().unwrap();
        let d = config_dir(LIN, &home(t.path()));
        assert!(!d.exists());
    }

    #[test]
    fn cache_dir_per_os() {
        let env = home(Path::new("/h")).with("LOCALAPPDATA", "/t");
        assert_eq!(cache_dir(WIN, &env), Path::new("/t/rviewer/cache"));
        assert_eq!(
            cache_dir(WIN, &home(Path::new("/h"))),
            Path::new("/h/AppData/Local/rviewer/cache")
        );
        assert_eq!(
            cache_dir(LIN, &home(Path::new("/h"))),
            Path::new("/h/.cache/rviewer")
        );
        let env = home(Path::new("/h")).with("XDG_CACHE_HOME", "/c");
        assert_eq!(cache_dir(LIN, &env), Path::new("/c/rviewer"));
    }

    #[test]
    fn data_dir_per_os() {
        let env = home(Path::new("/t")).with("RVIEWER_DIR", "/t/m");
        assert_eq!(data_dir(LIN, &env), Path::new("/t/m/data"));
        assert_eq!(data_dir(WIN, &env), Path::new("/t/m/data"));
        let env = home(Path::new("/h")).with("LOCALAPPDATA", "/t");
        assert_eq!(data_dir(WIN, &env), Path::new("/t/rviewer"));
        assert_eq!(
            data_dir(LIN, &home(Path::new("/h"))),
            Path::new("/h/.local/share/rviewer")
        );
        let env = home(Path::new("/h")).with("XDG_DATA_HOME", "/x");
        assert_eq!(data_dir(LIN, &env), Path::new("/x/rviewer"));
    }

    #[test]
    fn local_user_order() {
        let env = Env::new("/h").with("USERNAME", "c").with("USER", "b");
        assert_eq!(local_user(&env), Some("b".to_owned()));
        assert_eq!(local_user(&Env::new("/h")), None);
    }

    #[test]
    fn here_wrappers_match_current_os() {
        assert_eq!(Os::current() == Os::Windows, cfg!(windows));
    }

    // 空の環境変数は「無い」として扱う
    #[test]
    fn empty_env_values_are_ignored() {
        let env = Env::new("/h").with("RVIEWER_DIR", "").with("APPDATA", "");
        assert_eq!(
            config_dir(WIN, &env),
            Path::new("/h/AppData/Roaming/rviewer")
        );
    }

    const FAMILY: &str = "cbtks.rviewer_0123456789abc";

    /// 3 つの場所 (設定、キャッシュ、データ)。
    fn dirs(os: Os, env: &Env) -> [PathBuf; 3] {
        [config_dir(os, env), cache_dir(os, env), data_dir(os, env)]
    }

    fn paths(p: [&str; 3]) -> [PathBuf; 3] {
        p.map(PathBuf::from)
    }

    #[test]
    fn package_family_dirs() {
        let plain = home(Path::new("/h"))
            .with("APPDATA", "/r")
            .with("LOCALAPPDATA", "/l");
        let packaged = plain.clone().with_package_family(FAMILY);
        assert_eq!(plain.package_family(), None);
        assert_eq!(packaged.package_family(), Some(FAMILY));

        assert_eq!(
            dirs(WIN, &plain),
            paths(["/r/rviewer", "/l/rviewer/cache", "/l/rviewer"])
        );
        assert_eq!(
            dirs(WIN, &packaged),
            paths([
                "/l/Packages/cbtks.rviewer_0123456789abc/LocalCache/Roaming/rviewer",
                "/l/Packages/cbtks.rviewer_0123456789abc/LocalCache/Local/rviewer/cache",
                "/l/Packages/cbtks.rviewer_0123456789abc/LocalCache/Local/rviewer",
            ])
        );
        // Linux ではファミリ名を無視する
        let linux = paths([
            "/h/.config/rviewer",
            "/h/.cache/rviewer",
            "/h/.local/share/rviewer",
        ]);
        assert_eq!(dirs(LIN, &plain), linux);
        assert_eq!(dirs(LIN, &packaged), linux);

        // RVIEWER_DIR が最優先
        for env in [plain, packaged] {
            let env = env.with("RVIEWER_DIR", "/m");
            for os in [WIN, LIN] {
                assert_eq!(dirs(os, &env), paths(["/m", "/m/cache", "/m/data"]));
            }
        }
    }

    // LOCALAPPDATA が無ければホームから組む。APPDATA はパッケージの場所に関わらない
    #[test]
    fn package_family_without_localappdata() {
        let env = home(Path::new("/h"))
            .with("APPDATA", "/r")
            .with_package_family(FAMILY);
        let base = Path::new("/h/AppData/Local/Packages")
            .join(FAMILY)
            .join("LocalCache");
        assert_eq!(
            dirs(WIN, &env),
            [
                base.join("Roaming/rviewer"),
                base.join("Local/rviewer/cache"),
                base.join("Local/rviewer"),
            ]
        );
    }

    // 空のファミリ名は「無い」として扱う
    #[test]
    fn empty_package_family_is_ignored() {
        let plain = home(Path::new("/h")).with("LOCALAPPDATA", "/l");
        let env = plain.clone().with_package_family("");
        assert_eq!(env.package_family(), None);
        assert_eq!(dirs(WIN, &env), dirs(WIN, &plain));
    }

    // 別のパッケージから引き継いだファミリ名は使わない
    #[test]
    fn only_own_package_family_is_used() {
        assert!(is_own_family(FAMILY));
        assert!(!is_own_family("Microsoft.WindowsTerminal_8wekyb3d8bbwe"));
        assert!(!is_own_family("cbtks.rviewerx_0123456789abc"));
        assert!(!is_own_family(""));
    }

    #[test]
    fn replace_file_keeps_dest_on_failure() {
        let t = tempfile::tempdir().unwrap();
        // 空でないフォルダには置き換えられない
        let dest = t.path().join("d");
        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("keep.txt"), "x").unwrap();
        let tmp = tempfile::NamedTempFile::new_in(t.path()).unwrap();
        assert!(replace_file(tmp, &dest).is_err());
        assert_eq!(fs::read(dest.join("keep.txt")).unwrap(), b"x");
        let left: Vec<_> = fs::read_dir(t.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, ["d"]);
    }

    // テストのプロセスはパッケージではない
    #[test]
    fn test_process_has_no_package_family() {
        assert_eq!(Env::from_process().package_family(), None);
    }
}
