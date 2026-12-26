//! リソースの追加・編集ダイアログの入力の検証 (xviewer の `ResourceDialog._ok`)。
//!
//! UI は入力欄の値を [`ResourceForm`] にして [`check`] に渡す。結果は次のどれか。
//!
//! - [`Check::Ok`]: 登録してよい `Resource` (表示名が空なら [`default_name`] で埋めてある)。
//! - [`Check::Invalid`]: 入力エラー (必須項目が空、ポートが数字でない、同じ場所の MCP のリソースがある)。
//!   メッセージを画面に出す。
//! - [`Check::ConfirmMissing`]: local (MCP のローカルを含む) のフォルダが無い。「このまま登録しますか?」と確かめ、はいなら
//!   `resource` を登録する。
//!
//! 画面なしでテストできるよう、OS とホームは引数で受ける。

use crate::config::{McpPlace, Resource, ResourceType};
use crate::gitrepo;
use crate::mcp::open::local_folder;
use crate::osdep::{Env, Os};

use super::resources::{default_name, expand_user};

/// ダイアログの入力欄の値 (前後の空白はここで除く前の生の値)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceForm {
    pub kind: Option<ResourceType>,
    pub name: String,
    /// local のフォルダ。
    pub path: String,
    /// ssh と、MCP の ssh の接続先。
    pub host: String,
    /// ssh と、MCP の ssh のポート。
    pub port: String,
    /// ssh のフォルダ。
    pub rpath: String,
    /// git の URL。
    pub url: String,
    /// MCP の待ち受ける場所。
    pub mcp_place: McpPlace,
    /// MCP の開いてよいフォルダ (場所によらず 1 つの欄)。初期値は `~`。
    /// `path` と分けるのは、local の欄を空のままにして、MCP だけに初期値を持たせるため。
    pub mcp_path: String,
}

/// MCP の開いてよいフォルダの初期値。
const DEFAULT_MCP_PATH: &str = "~";

impl Default for ResourceForm {
    fn default() -> Self {
        ResourceForm {
            kind: None,
            name: String::new(),
            path: String::new(),
            host: String::new(),
            port: String::new(),
            rpath: String::new(),
            url: String::new(),
            mcp_place: McpPlace::Local,
            mcp_path: DEFAULT_MCP_PATH.to_owned(),
        }
    }
}

impl ResourceForm {
    /// 編集のとき、ダイアログの初期値にする。
    pub fn from_resource(res: &Resource) -> Self {
        let local = res.kind == ResourceType::Local;
        let ssh = res.kind == ResourceType::Ssh;
        let mcp = res.kind == ResourceType::Mcp;
        ResourceForm {
            kind: Some(res.kind),
            name: res.name.clone(),
            path: if local {
                res.path.clone()
            } else {
                String::new()
            },
            host: res.host.clone(),
            port: res.port.clone(),
            rpath: if ssh { res.path.clone() } else { String::new() },
            url: res.url.clone(),
            mcp_place: res.mcp_place.unwrap_or_default(),
            mcp_path: if mcp {
                res.path.clone()
            } else {
                DEFAULT_MCP_PATH.to_owned()
            },
        }
    }
}

/// 検証の結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    Ok(Resource),
    Invalid(String),
    ConfirmMissing { resource: Resource, message: String },
}

/// 入力欄の値から `Resource` を作る。`orig_id` は編集のとき元のリソースの id (引き継ぐ)。
/// `resources` は今のリソースの一覧 (MCP の重なりを調べる)。
pub fn check(
    form: &ResourceForm,
    orig_id: Option<&str>,
    resources: &[Resource],
    os: Os,
    env: &Env,
) -> Check {
    let kind = form.kind.unwrap_or(ResourceType::Local);
    let mut res = Resource::new(kind);
    res.name = form.name.trim().to_owned();
    if let Some(id) = orig_id {
        id.clone_into(&mut res.id);
    }
    let mut missing = false;
    match kind {
        ResourceType::Local => {
            res.path = form.path.trim().to_owned();
            if res.path.is_empty() {
                return Check::Invalid("フォルダを指定してください。".to_owned());
            }
            missing = !std::path::Path::new(&expand_user(&res.path, env)).is_dir();
        }
        ResourceType::Ssh => {
            res.host = form.host.trim().to_owned();
            res.port = form.port.trim().to_owned();
            res.path = form.rpath.trim().to_owned();
            if let Err(m) = check_ssh(&res) {
                return Check::Invalid(m.to_owned());
            }
        }
        ResourceType::Git => {
            res.url = form.url.trim().to_owned();
            if res.url.is_empty() {
                return Check::Invalid("URL を指定してください。".to_owned());
            }
        }
        ResourceType::Mcp => {
            let place = form.mcp_place;
            res.mcp_place = Some(place);
            res.path = form.mcp_path.trim().to_owned();
            if place == McpPlace::Ssh {
                res.host = form.host.trim().to_owned();
                res.port = form.port.trim().to_owned();
                if let Err(m) = check_ssh(&res) {
                    return Check::Invalid(m.to_owned());
                }
            }
            if res.path.is_empty() {
                return Check::Invalid("開いてよいフォルダを指定してください。".to_owned());
            }
            if let Some(other) = resources
                .iter()
                .find(|r| r.id != res.id && same_mcp_place(r, &res))
            {
                let place = match place {
                    McpPlace::Local => "ローカル".to_owned(),
                    McpPlace::Ssh => format!("接続先「{}」", res.host),
                };
                return Check::Invalid(format!(
                    "{place}の MCP のリソースは、すでにあります ({})。",
                    other.display_name()
                ));
            }
            // 相対パスは、開くときと同じくホームから。
            missing = place == McpPlace::Local && !local_folder(&res.path, os, env).is_dir();
        }
    }
    if res.name.is_empty() {
        res.name = default_name(&res, os, env);
    }
    if missing {
        let message = format!(
            "フォルダが見つかりません:\n{}\n\nこのまま登録しますか?",
            res.path
        );
        return Check::ConfirmMissing {
            resource: res,
            message,
        };
    }
    Check::Ok(res)
}

/// SSH の接続先とポート (前後の空白は除いた後) を調べる。
fn check_ssh(res: &Resource) -> Result<(), &'static str> {
    if res.host.is_empty() {
        return Err("接続先を指定してください。");
    }
    // 数字は ASCII だけ (全角や他の文字体系の数字は、ライブラリ版で黙って既定のポートになる)。
    if !res.port.is_empty() {
        if !res.port.chars().all(|c| c.is_ascii_digit()) {
            return Err("ポートは数字で指定してください。");
        }
        if !res.port.parse::<u16>().is_ok_and(|p| p >= 1) {
            return Err("ポートは 1 から 65535 の数字で指定してください。");
        }
    }
    Ok(())
}

/// 2 つの MCP のリソースが、同じ場所 (同じ `rv.json` を使う) で待ち受けるか。
///
/// ローカルどうしは同じ。SSH は接続先とポートを書かれた字面で比べる。前後の空白は除き、
/// ホスト名は大文字と小文字を区別せず (ユーザー名は区別する)、ポートは数値で比べる。
/// ポートの空欄と 22 は同じにしない (`~/.ssh/config` の `Port` で変わりうる)。
/// ユーザー名の省略や `~/.ssh/config` の別名で同じ相手になる場合は、見分けない。
fn same_mcp_place(a: &Resource, b: &Resource) -> bool {
    if a.kind != ResourceType::Mcp || b.kind != ResourceType::Mcp || a.mcp_place != b.mcp_place {
        return false;
    }
    if a.mcp_place != Some(McpPlace::Ssh) {
        return true;
    }
    let key = |r: &Resource| {
        let dest = r.host.trim();
        let (user, host) = match dest.rsplit_once('@') {
            Some((u, h)) => (Some(u.to_owned()), h),
            None => (None, dest),
        };
        let port = r.port.trim();
        let port = port.parse::<u16>().map_err(|_| port.to_owned());
        (user, host.to_ascii_lowercase(), port)
    };
    key(a) == key(b)
}

/// git の URL の判定の表示 (空なら空)。例 `判定: GitHub / https / github.com`。
pub fn url_judgement(url: &str) -> String {
    let url = url.trim();
    if url.is_empty() {
        return String::new();
    }
    let info = gitrepo::parse_url(url);
    let mut s = format!("判定: {} / {}", info.service, info.protocol);
    if !info.host.is_empty() {
        s.push_str(" / ");
        s.push_str(&info.host);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(home: &std::path::Path) -> Env {
        Env::new(home)
    }

    fn form(kind: ResourceType) -> ResourceForm {
        ResourceForm {
            kind: Some(kind),
            ..ResourceForm::default()
        }
    }

    fn invalid(c: Check) -> String {
        match c {
            Check::Invalid(m) => m,
            other => panic!("入力エラーのはず: {other:?}"),
        }
    }

    #[test]
    fn required_fields() {
        let tmp = tempfile::tempdir().unwrap();
        let e = env(tmp.path());
        let c = |f: &ResourceForm| check(f, None, &[], Os::Linux, &e);
        assert_eq!(
            invalid(c(&form(ResourceType::Local))),
            "フォルダを指定してください。"
        );
        let mut f = form(ResourceType::Local);
        f.path = "   ".into();
        assert_eq!(invalid(c(&f)), "フォルダを指定してください。");
        assert_eq!(
            invalid(c(&form(ResourceType::Ssh))),
            "接続先を指定してください。"
        );
        assert_eq!(
            invalid(c(&form(ResourceType::Git))),
            "URL を指定してください。"
        );
    }

    #[test]
    fn port_must_be_digits() {
        let tmp = tempfile::tempdir().unwrap();
        let e = env(tmp.path());
        let mut f = form(ResourceType::Ssh);
        f.host = "srv".into();
        f.port = "22a".into();
        assert_eq!(
            invalid(check(&f, None, &[], Os::Linux, &e)),
            "ポートは数字で指定してください。"
        );
        f.port = " 2222 ".into();
        let Check::Ok(r) = check(&f, None, &[], Os::Linux, &e) else {
            panic!()
        };
        assert_eq!(r.port, "2222");
        f.port = String::new();
        assert!(matches!(check(&f, None, &[], Os::Linux, &e), Check::Ok(_)));
    }

    #[test]
    fn port_must_be_ascii_digits_in_range() {
        let tmp = tempfile::tempdir().unwrap();
        let e = env(tmp.path());
        let mut f = form(ResourceType::Ssh);
        f.host = "srv".into();
        // 全角、他の文字体系の数字は受け付けない
        for bad in ["２２", "٢٢", "²"] {
            f.port = bad.into();
            assert_eq!(
                invalid(check(&f, None, &[], Os::Linux, &e)),
                "ポートは数字で指定してください。",
                "{bad}"
            );
        }
        // 範囲外
        for bad in ["0", "00", "65536", "99999", "99999999999999999999"] {
            f.port = bad.into();
            assert_eq!(
                invalid(check(&f, None, &[], Os::Linux, &e)),
                "ポートは 1 から 65535 の数字で指定してください。",
                "{bad}"
            );
        }
        for ok in ["1", "22", "065535", "65535"] {
            f.port = ok.into();
            assert!(
                matches!(check(&f, None, &[], Os::Linux, &e), Check::Ok(_)),
                "{ok}"
            );
        }
    }

    #[test]
    fn default_names_and_trim() {
        let tmp = tempfile::tempdir().unwrap();
        let e = env(tmp.path());
        let mut f = form(ResourceType::Ssh);
        f.host = " user@srv ".into();
        f.rpath = " /var/log ".into();
        let Check::Ok(r) = check(&f, None, &[], Os::Linux, &e) else {
            panic!()
        };
        assert_eq!(
            (r.name.as_str(), r.host.as_str(), r.path.as_str()),
            ("user@srv:log", "user@srv", "/var/log")
        );
        assert_eq!(r.kind, ResourceType::Ssh);
        // 表示名を入れれば、そのまま使う
        f.name = "  mine ".into();
        let Check::Ok(r) = check(&f, None, &[], Os::Linux, &e) else {
            panic!()
        };
        assert_eq!(r.name, "mine");
        // git
        let mut g = form(ResourceType::Git);
        g.url = "https://github.com/o/repo.git".into();
        let Check::Ok(r) = check(&g, None, &[], Os::Linux, &e) else {
            panic!()
        };
        assert_eq!(
            (r.name.as_str(), r.url.as_str()),
            ("repo", "https://github.com/o/repo.git")
        );
    }

    #[test]
    fn local_existing_and_missing_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir_all(home.join("docs")).unwrap();
        let e = env(&home);
        let mut f = form(ResourceType::Local);
        f.path = home.join("docs").to_string_lossy().into_owned();
        let Check::Ok(r) = check(&f, None, &[], Os::current(), &e) else {
            panic!()
        };
        assert_eq!(r.name, "docs");
        // `~` はホームに展開して調べる (登録するのは書いたまま)
        f.path = "~/docs".into();
        let Check::Ok(r) = check(&f, None, &[], Os::current(), &e) else {
            panic!()
        };
        assert_eq!((r.name.as_str(), r.path.as_str()), ("docs", "~/docs"));
        // フォルダが無ければ確認 (表示名は決めてある)
        f.path = "~/nothing".into();
        let Check::ConfirmMissing { resource, message } = check(&f, None, &[], Os::current(), &e)
        else {
            panic!()
        };
        assert_eq!(resource.name, "nothing");
        assert_eq!(
            message,
            "フォルダが見つかりません:\n~/nothing\n\nこのまま登録しますか?"
        );
        // ファイルはフォルダではない
        std::fs::write(home.join("file"), "x").unwrap();
        f.path = "~/file".into();
        assert!(matches!(
            check(&f, None, &[], Os::current(), &e),
            Check::ConfirmMissing { .. }
        ));
    }

    #[test]
    fn edit_keeps_id_and_round_trips() {
        let tmp = tempfile::tempdir().unwrap();
        let e = env(tmp.path());
        let mut orig = Resource::new(ResourceType::Ssh);
        orig.host = "srv".into();
        orig.path = "/srv".into();
        orig.port = "22".into();
        orig.name = "x".into();
        let f = ResourceForm::from_resource(&orig);
        assert_eq!(f.rpath, "/srv");
        assert_eq!(f.path, "");
        let Check::Ok(r) = check(&f, Some(&orig.id), &[], Os::Linux, &e) else {
            panic!()
        };
        assert_eq!(r, orig);
    }

    #[test]
    fn url_judgement_text() {
        assert_eq!(url_judgement(""), "");
        assert_eq!(url_judgement("  "), "");
        assert_eq!(
            url_judgement("https://github.com/o/r.git"),
            "判定: GitHub / https / github.com"
        );
        assert_eq!(
            url_judgement("git@gitlab.com:g/r.git"),
            "判定: GitLab / ssh / gitlab.com"
        );
        assert!(url_judgement("/tmp/repo").starts_with("判定: git / local"));
    }

    fn mcp_form(place: McpPlace, host: &str, port: &str) -> ResourceForm {
        ResourceForm {
            mcp_place: place,
            host: host.to_owned(),
            port: port.to_owned(),
            ..form(ResourceType::Mcp)
        }
    }

    #[test]
    fn mcp_new_form_defaults_to_home() {
        let f = ResourceForm::default();
        assert_eq!((f.mcp_place, f.mcp_path.as_str()), (McpPlace::Local, "~"));
        assert_eq!((f.path.as_str(), f.rpath.as_str()), ("", ""));
        let f = ResourceForm::from_resource(&Resource::new(ResourceType::Local));
        assert_eq!(f.mcp_path, "~");
    }

    #[test]
    fn mcp_required_fields_and_port() {
        let tmp = tempfile::tempdir().unwrap();
        let e = env(tmp.path());
        let c = |f: &ResourceForm| check(f, None, &[], Os::Linux, &e);
        for place in [McpPlace::Local, McpPlace::Ssh] {
            let mut f = mcp_form(place, "srv", "");
            f.mcp_path = "  ".into();
            assert_eq!(invalid(c(&f)), "開いてよいフォルダを指定してください。");
        }
        assert_eq!(
            invalid(c(&mcp_form(McpPlace::Ssh, " ", ""))),
            "接続先を指定してください。"
        );
        assert_eq!(
            invalid(c(&mcp_form(McpPlace::Ssh, "srv", "２２"))),
            "ポートは数字で指定してください。"
        );
        assert_eq!(
            invalid(c(&mcp_form(McpPlace::Ssh, "srv", "65536"))),
            "ポートは 1 から 65535 の数字で指定してください。"
        );
    }

    #[test]
    fn mcp_local_folder_and_default_name() {
        let tmp = tempfile::tempdir().unwrap();
        let e = env(tmp.path());
        // ローカルは、接続先とポートの欄を使わない
        let mut f = mcp_form(McpPlace::Local, "srv", "abc");
        let Check::Ok(r) = check(&f, None, &[], Os::current(), &e) else {
            panic!()
        };
        assert_eq!(r.kind, ResourceType::Mcp);
        assert_eq!(r.mcp_place, Some(McpPlace::Local));
        assert_eq!(
            (
                r.name.as_str(),
                r.path.as_str(),
                r.host.as_str(),
                r.port.as_str()
            ),
            ("MCP (ローカル)", "~", "", "")
        );
        f.mcp_path = "~/nothing".into();
        let Check::ConfirmMissing { resource, message } = check(&f, None, &[], Os::current(), &e)
        else {
            panic!()
        };
        assert_eq!(resource.path, "~/nothing");
        assert!(message.contains("~/nothing"));
    }

    #[test]
    fn mcp_relative_folder_is_looked_up_from_home() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("in-home")).unwrap();
        let e = env(tmp.path());
        let mut f = mcp_form(McpPlace::Local, "", "");
        f.mcp_path = "in-home".into();
        assert!(matches!(
            check(&f, None, &[], Os::current(), &e),
            Check::Ok(_)
        ));
        // テストの作業フォルダにはあるが、ホームには無い。
        f.mcp_path = "src".into();
        assert!(matches!(
            check(&f, None, &[], Os::current(), &e),
            Check::ConfirmMissing { .. }
        ));
    }

    #[test]
    fn mcp_remote_folder_is_not_checked_and_round_trips() {
        let tmp = tempfile::tempdir().unwrap();
        let e = env(tmp.path());
        let mut f = mcp_form(McpPlace::Ssh, " user@srv ", " 2222 ");
        f.mcp_path = " /no/such/dir ".into();
        let Check::Ok(r) = check(&f, None, &[], Os::Linux, &e) else {
            panic!()
        };
        assert_eq!(
            (
                r.name.as_str(),
                r.host.as_str(),
                r.port.as_str(),
                r.path.as_str()
            ),
            ("MCP (user@srv)", "user@srv", "2222", "/no/such/dir")
        );
        let f = ResourceForm::from_resource(&r);
        assert_eq!((f.path.as_str(), f.rpath.as_str()), ("", ""));
        // 自分自身とは重ならない
        let list = [r.clone()];
        assert_eq!(check(&f, Some(&r.id), &list, Os::Linux, &e), Check::Ok(r));
    }

    #[test]
    fn mcp_duplicate_place_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let e = env(tmp.path());
        let add = |f: &ResourceForm| {
            let Check::Ok(r) = check(f, None, &[], Os::Linux, &e) else {
                panic!()
            };
            r
        };
        let mut ssh = Resource::new(ResourceType::Ssh);
        ssh.host = "other".into();
        let list = [
            add(&mcp_form(McpPlace::Local, "", "")),
            add(&mcp_form(McpPlace::Ssh, "me@Srv", "22")),
            ssh,
        ];
        let c = |f: &ResourceForm| check(f, None, &list, Os::Linux, &e);
        assert_eq!(
            invalid(c(&mcp_form(McpPlace::Local, "", ""))),
            "ローカルの MCP のリソースは、すでにあります (MCP (ローカル))。"
        );
        for (host, port) in [("me@Srv", "22"), (" me@SRV ", "022")] {
            assert_eq!(
                invalid(c(&mcp_form(McpPlace::Ssh, host, port))),
                format!(
                    "接続先「{}」の MCP のリソースは、すでにあります (MCP (me@Srv))。",
                    host.trim()
                )
            );
        }
        // ユーザー、ホスト、ポートのどれかが違えば別の場所。空のポートと 22 も別
        for (host, port) in [
            ("Me@srv", "22"),
            ("srv", "22"),
            ("me@srv2", "22"),
            ("me@srv", "2222"),
            ("me@srv", ""),
            ("other", ""),
        ] {
            assert!(
                matches!(c(&mcp_form(McpPlace::Ssh, host, port)), Check::Ok(_)),
                "{host} {port}"
            );
        }
        // ローカルの MCP の編集で、ほかの MCP と同じ接続先に変える
        let mut f = ResourceForm::from_resource(&list[0]);
        f.mcp_place = McpPlace::Ssh;
        f.host = "me@srv".into();
        f.port = "22".into();
        assert!(matches!(
            check(&f, Some(&list[0].id), &list, Os::Linux, &e),
            Check::Invalid(_)
        ));
    }
}
