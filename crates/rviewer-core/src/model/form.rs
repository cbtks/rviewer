//! リソースの追加・編集ダイアログの入力の検証 (xviewer の `ResourceDialog._ok`)。
//!
//! UI は入力欄の値を [`ResourceForm`] にして [`check`] に渡す。結果は次のどれか。
//!
//! - [`Check::Ok`]: 登録してよい `Resource` (表示名が空なら [`default_name`] で埋めてある)。
//! - [`Check::Invalid`]: 入力エラー (必須項目が空、ポートが数字でない)。メッセージを画面に出す。
//! - [`Check::ConfirmMissing`]: local のフォルダが無い。「このまま登録しますか?」と確かめ、はいなら
//!   `resource` を登録する。
//!
//! 画面なしでテストできるよう、OS とホームは引数で受ける。

use crate::config::{Resource, ResourceType};
use crate::gitrepo;
use crate::osdep::{Env, Os};

use super::resources::{default_name, expand_user};

/// ダイアログの入力欄の値 (前後の空白はここで除く前の生の値)。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResourceForm {
    pub kind: Option<ResourceType>,
    pub name: String,
    /// local のフォルダ。
    pub path: String,
    /// ssh の接続先。
    pub host: String,
    /// ssh のポート。
    pub port: String,
    /// ssh のフォルダ。
    pub rpath: String,
    /// git の URL。
    pub url: String,
}

impl ResourceForm {
    /// 編集のとき、ダイアログの初期値にする。
    pub fn from_resource(res: &Resource) -> Self {
        let local = res.kind == ResourceType::Local;
        let ssh = res.kind == ResourceType::Ssh;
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
pub fn check(form: &ResourceForm, orig_id: Option<&str>, os: Os, env: &Env) -> Check {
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
            if res.host.is_empty() {
                return Check::Invalid("接続先を指定してください。".to_owned());
            }
            // 数字は ASCII だけ (全角や他の文字体系の数字は、ライブラリ版で黙って既定のポートになる)。
            if !res.port.is_empty() {
                if !res.port.chars().all(|c| c.is_ascii_digit()) {
                    return Check::Invalid("ポートは数字で指定してください。".to_owned());
                }
                if !res.port.parse::<u16>().is_ok_and(|p| p >= 1) {
                    return Check::Invalid(
                        "ポートは 1 から 65535 の数字で指定してください。".to_owned(),
                    );
                }
            }
        }
        ResourceType::Git => {
            res.url = form.url.trim().to_owned();
            if res.url.is_empty() {
                return Check::Invalid("URL を指定してください。".to_owned());
            }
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
        let c = |f: &ResourceForm| check(f, None, Os::Linux, &e);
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
            invalid(check(&f, None, Os::Linux, &e)),
            "ポートは数字で指定してください。"
        );
        f.port = " 2222 ".into();
        let Check::Ok(r) = check(&f, None, Os::Linux, &e) else {
            panic!()
        };
        assert_eq!(r.port, "2222");
        f.port = String::new();
        assert!(matches!(check(&f, None, Os::Linux, &e), Check::Ok(_)));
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
                invalid(check(&f, None, Os::Linux, &e)),
                "ポートは数字で指定してください。",
                "{bad}"
            );
        }
        // 範囲外
        for bad in ["0", "00", "65536", "99999", "99999999999999999999"] {
            f.port = bad.into();
            assert_eq!(
                invalid(check(&f, None, Os::Linux, &e)),
                "ポートは 1 から 65535 の数字で指定してください。",
                "{bad}"
            );
        }
        for ok in ["1", "22", "065535", "65535"] {
            f.port = ok.into();
            assert!(
                matches!(check(&f, None, Os::Linux, &e), Check::Ok(_)),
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
        let Check::Ok(r) = check(&f, None, Os::Linux, &e) else {
            panic!()
        };
        assert_eq!(
            (r.name.as_str(), r.host.as_str(), r.path.as_str()),
            ("user@srv:log", "user@srv", "/var/log")
        );
        assert_eq!(r.kind, ResourceType::Ssh);
        // 表示名を入れれば、そのまま使う
        f.name = "  mine ".into();
        let Check::Ok(r) = check(&f, None, Os::Linux, &e) else {
            panic!()
        };
        assert_eq!(r.name, "mine");
        // git
        let mut g = form(ResourceType::Git);
        g.url = "https://github.com/o/repo.git".into();
        let Check::Ok(r) = check(&g, None, Os::Linux, &e) else {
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
        let Check::Ok(r) = check(&f, None, Os::current(), &e) else {
            panic!()
        };
        assert_eq!(r.name, "docs");
        // `~` はホームに展開して調べる (登録するのは書いたまま)
        f.path = "~/docs".into();
        let Check::Ok(r) = check(&f, None, Os::current(), &e) else {
            panic!()
        };
        assert_eq!((r.name.as_str(), r.path.as_str()), ("docs", "~/docs"));
        // フォルダが無ければ確認 (表示名は決めてある)
        f.path = "~/nothing".into();
        let Check::ConfirmMissing { resource, message } = check(&f, None, Os::current(), &e) else {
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
            check(&f, None, Os::current(), &e),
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
        let Check::Ok(r) = check(&f, Some(&orig.id), Os::Linux, &e) else {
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
}
