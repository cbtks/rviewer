// コピー元: /home/chiba/git/rmemo/crates/memo-core/src/osdep.rs
// (rmemo のコミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07)
// rviewer の都合で変えた点: フォントと改行 (DocPath / Newline に依存) の部分を削り、
// 名前と環境変数を RVIEWER に変え、二重起動用の runtime_dir を削った。
// 設定の場所は Linux では `~/.config/rviewer` (xviewer と同じ作り)。

//! OS ごとの違い (設定・キャッシュ・データの場所、URL を開く)。
//!
//! OS と環境変数は引数で受け取れるので、どの OS でも両方の分岐をテストできる。
//! 実環境を使う薄い関数は `*_here` / `Env::from_process` / `Os::current`。

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;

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
    /// ホームディレクトリ。
    pub home: PathBuf,
}

impl Env {
    /// 空の環境変数と、指定のホーム。
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Env {
            vars: HashMap::new(),
            home: home.into(),
        }
    }

    /// 環境変数を 1 つ設定する。
    pub fn with(mut self, key: &str, value: impl Into<String>) -> Self {
        self.vars.insert(key.to_owned(), value.into());
        self
    }

    /// 実行中のプロセスの環境変数とホーム (取れなければ `.`)。UTF-8 でない値は無いものとして扱う。
    pub fn from_process() -> Self {
        Env {
            vars: std::env::vars().collect(),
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
}

/// 設定の保存先 (config.json など)。`RVIEWER_DIR` が最優先。作成はしない。
/// 次に Windows は `%APPDATA%\rviewer` (無ければ `~/AppData/Roaming/rviewer`)、
/// それ以外は `${XDG_CONFIG_HOME:-~/.config}/rviewer`。
pub fn config_dir(os: Os, env: &Env) -> PathBuf {
    if let Some(d) = env.get("RVIEWER_DIR") {
        return PathBuf::from(d);
    }
    match os {
        Os::Windows => {
            let base = match env.get("APPDATA") {
                Some(a) => PathBuf::from(a),
                None => env.home.join("AppData").join("Roaming"),
            };
            base.join("rviewer")
        }
        Os::Linux => {
            let base = match env.get("XDG_CONFIG_HOME") {
                Some(d) => PathBuf::from(d),
                None => env.home.join(".config"),
            };
            base.join("rviewer")
        }
    }
}

/// キャッシュ (git の clone、取り寄せたファイル) の置き場所。作成はしない。
/// `RVIEWER_DIR` があるときはその下の `cache` (テストや手動の確認を隔離するため)。
/// 無ければ Windows は `%LOCALAPPDATA%\rviewer\cache`、それ以外は `${XDG_CACHE_HOME:-~/.cache}/rviewer`。
pub fn cache_dir(os: Os, env: &Env) -> PathBuf {
    if let Some(d) = env.get("RVIEWER_DIR") {
        return PathBuf::from(d).join("cache");
    }
    match os {
        Os::Windows => {
            let base = match env.get("LOCALAPPDATA") {
                Some(l) => PathBuf::from(l),
                None => env.home.join("AppData").join("Local"),
            };
            base.join("rviewer").join("cache")
        }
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
pub fn data_dir(os: Os, env: &Env) -> PathBuf {
    if let Some(d) = env.get("RVIEWER_DIR") {
        return PathBuf::from(d).join("data");
    }
    match os {
        Os::Windows => {
            let base = match env.get("LOCALAPPDATA") {
                Some(l) => PathBuf::from(l),
                None => env.home.join("AppData").join("Local"),
            };
            base.join("rviewer")
        }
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
    use std::path::Path;

    const WIN: Os = Os::Windows;
    const LIN: Os = Os::Linux;

    fn home(p: &Path) -> Env {
        Env::new(p)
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
}
