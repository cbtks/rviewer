//! `SshLibView` と `Hub` のテスト。xviewer の `tests/test_sshconn.py` の 4 件に当たるもの
//! (一覧と取得、View の選択、ホスト鍵の承認、接続の後始末) と、`Interaction` の流れ。
//! 接続先は `remote::testkit` のループバックのサーバーだけ。`~/.ssh` (一時の home) の外と、
//! 本物の ssh-agent には触れない (`SSH_AUTH_SOCK` を持たせず、エージェントを使わない)。

use std::fs as lfs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use super::hub::Hub;
use super::testkit::{PASSWORD, SftpEnv};
use super::*;
use crate::backends::{self, SshImpl, SshLibView, View};
use crate::config::{Resource, ResourceType};
use crate::model::{Backend, SystemBackend};
use crate::opener::{Launcher, OpenOptions, OpenedWith};
use crate::osdep::Os;
use crate::proc::{BackendError, Failure, Interaction};

struct T {
    env: SftpEnv,
    hub: Arc<Hub>,
    cache: tempfile::TempDir,
    res: Resource,
}

impl T {
    /// 鍵で入れる (config と鍵あり、サーバーのホスト鍵は ~/.ssh/known_hosts に登録済み)。
    fn new() -> T {
        let env = SftpEnv::new();
        env.write_config(&env.default_config());
        env.trust();
        let mut res = Resource::new(ResourceType::Ssh);
        res.host = "test".into();
        res.path = "~/w".into();
        let t = T {
            env,
            hub: Hub::new(),
            cache: tempfile::tempdir().unwrap(),
            res,
        };
        lfs::create_dir_all(t.work()).unwrap();
        t
    }
    /// 鍵で入れない (パスワードだけ)。ホスト鍵は登録済み。
    fn password_only() -> T {
        let t = T::new();
        t.env.write_config(&format!(
            "Host test\n  HostName 127.0.0.1\n  Port {}\n  User user\n",
            t.env.port()
        ));
        lfs::remove_file(t.env.client_key_path()).unwrap();
        t
    }
    fn work(&self) -> std::path::PathBuf {
        self.env.local_path("/home/user/w")
    }
    fn opts(&self) -> RemoteOptions {
        let env = self.env.env().with("USER", "user");
        assert!(env.get("SSH_AUTH_SOCK").is_none());
        let mut o = RemoteOptions::new(Os::current(), env);
        o.use_agent = false;
        o.connect_timeout = Duration::from_secs(5);
        o
    }
    fn view(&self) -> SshLibView {
        self.view_of(&self.res)
    }
    fn view_of(&self, res: &Resource) -> SshLibView {
        SshLibView::with_hub(
            res,
            self.cache.path().to_path_buf(),
            self.opts(),
            self.hub.clone(),
        )
    }
    fn dedicated(&self) -> std::path::PathBuf {
        osdep::config_dir(Os::current(), &self.env.env()).join("known_hosts")
    }
    fn open_connections(&self) -> u32 {
        self.env.knobs().lock().unwrap().open_connections
    }
    /// サーバー側の接続が `n` になるのを待つ。
    fn wait_open(&self, n: u32) {
        let end = Instant::now() + Duration::from_secs(5);
        while self.open_connections() != n {
            assert!(
                Instant::now() < end,
                "open_connections={}",
                self.open_connections()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn names(v: &[backends::Entry]) -> Vec<(&str, bool, bool)> {
    v.iter()
        .map(|e| (e.name.as_str(), e.is_dir, e.special))
        .collect()
}

// ---- xviewer: test_list_and_fetch ----

#[cfg(unix)]
#[test]
fn list_and_fetch() {
    let t = T::new();
    let w = t.work();
    lfs::write(w.join("a.txt"), "hello").unwrap();
    lfs::create_dir(w.join("d")).unwrap();
    lfs::write(w.join("d/b.md"), "# b").unwrap();
    std::os::unix::fs::symlink("d", w.join("ln")).unwrap();
    std::os::unix::fs::symlink("nowhere", w.join("broken")).unwrap();
    let v = t.view();
    assert_eq!(v.key(), t.res.id);
    assert_eq!(
        names(&v.list_dir("").unwrap()),
        [
            ("d", true, false),
            ("ln", true, false),
            ("a.txt", false, false),
            ("broken", false, false)
        ]
    );
    // 子の一覧 (リンクの先も辿れる)
    assert_eq!(names(&v.list_dir("ln").unwrap()), [("b.md", false, false)]);
    let p = v.fetch("d/b.md").unwrap();
    assert_eq!(lfs::read(&p).unwrap(), b"# b");
    assert!(p.starts_with(backends::files_dir(t.cache.path(), &["ssh", &t.res.id])));
    assert_eq!(p.file_name().unwrap(), "b.md");
    // .part は残らない
    let left: Vec<_> = lfs::read_dir(p.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["b.md"]);
    let Err(Failure::Backend(e)) = v.list_dir("nope") else {
        panic!()
    };
    assert!(e.0.contains("見つかりません"), "{e}");
    // 接続は 1 本を使い回す
    assert_eq!(t.env.knobs().lock().unwrap().connections, 1);
}

#[cfg(unix)]
#[test]
fn special_entries_and_fetch_refused() {
    let t = T::new();
    let fifo = t.work().join("pipe");
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let v = t.view();
    assert_eq!(names(&v.list_dir("").unwrap()), [("pipe", false, true)]);
    assert!(matches!(v.fetch("pipe"), Err(Failure::Backend(_))));
}

/// 20 MB (`read_bytes` の上限) を超えるファイルも取り寄せられ、中身が正しい。一時ファイルは残らない。
#[test]
fn fetch_has_no_size_limit() {
    let t = T::new();
    let size = MAX_READ_BYTES as usize + 3 * 1024 * 1024 + 7;
    let data: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
    lfs::write(t.work().join("big.bin"), &data).unwrap();
    let v = t.view();
    let p = v.fetch("big.bin").unwrap();
    assert_eq!(lfs::metadata(&p).unwrap().len(), size as u64);
    assert!(lfs::read(&p).unwrap() == data);
    let left: Vec<_> = lfs::read_dir(p.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["big.bin"]);
}

/// 同じファイルを同時に取り寄せても、両方成功し、中身は壊れない。
#[test]
fn concurrent_fetch_of_the_same_file() {
    let t = Arc::new(T::new());
    let data: Vec<u8> = (0..300_000).map(|i| (i % 253) as u8).collect();
    lfs::write(t.work().join("same.bin"), &data).unwrap();
    let v = Arc::new(t.view());
    let hs: Vec<_> = (0..6)
        .map(|_| {
            let v = v.clone();
            std::thread::spawn(move || v.fetch("same.bin").unwrap())
        })
        .collect();
    let paths: Vec<_> = hs.into_iter().map(|h| h.join().unwrap()).collect();
    assert!(paths.iter().all(|p| *p == paths[0]));
    assert!(lfs::read(&paths[0]).unwrap() == data);
    assert_eq!(
        lfs::read_dir(paths[0].parent().unwrap()).unwrap().count(),
        1
    );
}

/// Windows では、`\` や `:` を含むリモートのファイル名は、接続する前に拒否する (キャッシュの外を指しうる)。
#[test]
fn windows_rejects_names_that_could_escape_the_cache() {
    let t = T::new();
    let mut opts = t.opts();
    opts.os = Os::Windows;
    let v = SshLibView::with_hub(&t.res, t.cache.path().to_path_buf(), opts, t.hub.clone());
    for bad in ["..\\..\\x", "C:\\x", "d/CON", "a:b"] {
        let Err(Failure::Backend(e)) = v.fetch(bad) else {
            panic!("{bad}");
        };
        assert!(e.0.starts_with("不正なパスです"), "{e}");
    }
    assert_eq!(t.env.knobs().lock().unwrap().connections, 0);
    assert!(!t.cache.path().join("files").exists());
}

#[test]
fn path_rules() {
    let t = T::new();
    let v = t.view();
    assert!(matches!(v.list_dir("a/../../x"), Err(Failure::Backend(_))));
    // ルートの指定: 絶対パス、`~`、`~/`、相対 (ホームから)
    lfs::write(t.work().join("f.txt"), "x").unwrap();
    for root in ["/home/user/w", "/home/user/w/", "~/w", "w", "~/w/"] {
        let mut r = t.res.clone();
        r.path = root.into();
        let names: Vec<String> = t
            .view_of(&r)
            .list_dir("")
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["f.txt"], "{root}");
    }
    let mut r = t.res.clone();
    r.path = "/".into();
    assert!(t.view_of(&r).list_dir("home").is_ok());
    r.path = "".into();
    lfs::write(t.env.local_path("/home/user/top.txt"), "x").unwrap();
    assert!(
        t.view_of(&r)
            .list_dir("")
            .unwrap()
            .iter()
            .any(|e| e.name == "top.txt")
    );
}

#[test]
fn remote_location_resolves_the_root() {
    let t = T::new();
    let want = "/ssh:test:/home/user/w/サブ/メモ 1.txt";
    for root in ["/home/user/w", "~/w", "~/w/", "w"] {
        let mut r = t.res.clone();
        r.path = root.into();
        let got = t.view_of(&r).remote_location("サブ/メモ 1.txt").unwrap();
        assert_eq!(got.as_deref(), Some(want), "{root}");
    }
    let mut r = t.res.clone();
    r.path = "/".into();
    let got = t
        .view_of(&r)
        .remote_location("home/user/w/サブ/メモ 1.txt")
        .unwrap();
    assert_eq!(got.as_deref(), Some(want));
    r.path = "".into();
    let got = t.view_of(&r).remote_location("w/サブ/メモ 1.txt").unwrap();
    assert_eq!(got.as_deref(), Some(want));
    // ルートに `..` があれば渡さない
    r.path = "/home/user/w/..".into();
    assert_eq!(t.view_of(&r).remote_location("a.txt").unwrap(), None);
    // 相対パスの `..` はエラー
    assert!(matches!(
        t.view().remote_location("a/../../x"),
        Err(Failure::Backend(_))
    ));
}

#[test]
fn remote_location_has_user_and_port_from_resource() {
    let t = T::new();
    let mut r = t.res.clone();
    r.host = "user@test".into();
    r.port = t.env.port().to_string();
    let got = t.view_of(&r).remote_location("a.txt").unwrap();
    assert_eq!(
        got,
        Some(format!(
            "/ssh:user@test#{}:/home/user/w/a.txt",
            t.env.port()
        ))
    );
    // 数字でないポートは付かない
    r.port = "x".into();
    let got = t.view_of(&r).remote_location("a.txt").unwrap();
    assert_eq!(got.as_deref(), Some("/ssh:user@test:/home/user/w/a.txt"));
}

#[test]
fn read_head_reads_only_the_beginning() {
    let t = T::new();
    let w = t.work();
    lfs::write(w.join("short"), "abc").unwrap();
    lfs::write(w.join("exact"), "abcde").unwrap();
    lfs::write(w.join("long"), "abcdefgh").unwrap();
    lfs::write(w.join("empty"), "").unwrap();
    let v = t.view();
    assert_eq!(v.read_head("short", 5).unwrap(), b"abc");
    assert_eq!(v.read_head("exact", 5).unwrap(), b"abcde");
    assert_eq!(v.read_head("long", 5).unwrap(), b"abcde");
    assert_eq!(v.read_head("empty", 5).unwrap(), b"");
    assert!(!t.cache.path().join("files").exists());
}

/// `read_bytes` の上限 (20 MB) を超えるファイルでも、先頭は読める。
#[test]
fn read_head_has_no_size_limit() {
    let t = T::new();
    let f = lfs::File::create(t.work().join("big.bin")).unwrap();
    f.set_len(MAX_READ_BYTES + 1).unwrap();
    drop(f);
    assert_eq!(t.view().read_head("big.bin", 8192).unwrap(), [0u8; 8192]);
    assert!(!t.cache.path().join("files").exists());
}

#[test]
fn read_head_refuses_folders_and_missing_files() {
    let t = T::new();
    lfs::create_dir(t.work().join("d")).unwrap();
    let v = t.view();
    for (rel, want) in [
        ("d", "ディレクトリは開けません"),
        ("nope", "見つかりません"),
    ] {
        let Err(Failure::Backend(e)) = v.read_head(rel, 16) else {
            panic!("{rel}");
        };
        assert!(e.0.contains(want), "{e}");
    }
    assert!(!t.cache.path().join("files").exists());
}

#[cfg(unix)]
#[test]
fn read_head_refuses_fifo() {
    let t = T::new();
    let fifo = t.work().join("pipe");
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let Err(Failure::Backend(e)) = t.view().read_head("pipe", 16) else {
        panic!()
    };
    assert!(e.0.contains("開けない種類のファイルです"), "{e}");
}

#[test]
fn user_and_port_from_resource() {
    let t = T::new();
    // `user@host` と port の指定は config に勝つ (config の Port は 1、User は wrong)
    t.env.write_config(&format!(
        "Host test\n  HostName 127.0.0.1\n  Port 1\n  User wrong\n  IdentityFile {}\n",
        t.env.client_key_path().display()
    ));
    let mut r = t.res.clone();
    r.host = "user@test".into();
    r.port = t.env.port().to_string();
    assert!(t.view_of(&r).list_dir("").is_ok());
    // 数字でないポートは無いものとして config に任せる (xviewer と同じ。Port 1 では繋がらない)
    r.port = "x".into();
    assert!(matches!(
        t.view_of(&r).list_dir(""),
        Err(Failure::Backend(_))
    ));
}

// ---- xviewer: test_make_view_prefers_paramiko (選び方) ----

#[test]
fn ssh_impl_selection() {
    let tmp = tempfile::tempdir().unwrap();
    let env = Env::new(tmp.path());
    let mk = |host: &str| {
        let mut r = Resource::new(ResourceType::Ssh);
        r.host = host.into();
        r
    };
    let pick = |env: &Env, host: &str| backends::ssh_impl(&mk(host), Os::current(), env);
    // config が無ければライブラリ版
    assert_eq!(pick(&env, "h"), SshImpl::Lib);
    std::fs::create_dir(tmp.path().join(".ssh")).unwrap();
    std::fs::write(
        tmp.path().join(".ssh/config"),
        "Host h\n  HostName real.example\n  User bob\n  Port 2200\n\
         Host j\n  ProxyJump bastion\n\
         Host pc\n  ProxyCommand nc %h %p\n\
         Host jp\n  ProxyJump pc\n",
    )
    .unwrap();
    assert_eq!(pick(&env, "h"), SshImpl::Lib);
    assert_eq!(pick(&env, "al@h"), SshImpl::Lib);
    // ProxyJump はライブラリ版で扱う。ProxyCommand (接続先、または踏み台) は ssh コマンド版
    assert_eq!(pick(&env, "j"), SshImpl::Lib);
    assert_eq!(pick(&env, "pc"), SshImpl::Cmd);
    assert_eq!(pick(&env, "bob@pc"), SshImpl::Cmd);
    assert_eq!(pick(&env, "jp"), SshImpl::Cmd);
    // RVIEWER_SSH=openssh は常に ssh コマンド版
    let env2 = env.clone().with("RVIEWER_SSH", "openssh");
    assert_eq!(pick(&env2, "h"), SshImpl::Cmd);
    assert_eq!(
        pick(&env.clone().with("RVIEWER_SSH", "lib"), "h"),
        SshImpl::Lib
    );
    // 解決の結果 (HostName、User、Port)
    let cfg = sshconfig::SshConfig::load(Os::current(), &env).unwrap();
    let t = sshconfig::resolve(&cfg, "h", None, None, &env).unwrap();
    assert_eq!(
        (t.host.as_str(), t.user.as_str(), t.port),
        ("real.example", "bob", 2200)
    );
    let t = sshconfig::resolve(&cfg, "h", Some("al"), None, &env).unwrap();
    assert_eq!(t.user, "al");
}

#[test]
fn make_view_uses_lib_unless_overridden() {
    // make_view の経路で、ライブラリ版が選ばれ、testkit に繋がる (config はこの環境の一時の home)
    let t = T::new();
    let env = t
        .env
        .env()
        .with("USER", "user")
        .with("RVIEWER_DIR", t.cache.path().to_str().unwrap());
    let v = backends::make_view(&t.res, "", Os::current(), &env).unwrap();
    // 実際の make_view は共有の Hub を使う。エージェントは SSH_AUTH_SOCK が無いので使われない
    assert!(v.list_dir("").is_ok());
    super::close_all();
}

// ---- xviewer: test_accept_host_key ----

#[test]
fn unknown_host_key_then_accept_writes_only_dedicated_known_hosts() {
    let t = T::new();
    t.env.clear_known_hosts();
    let v = t.view();
    let name = format!("[127.0.0.1]:{}", t.env.port());
    let fp = fingerprint_sha256(&t.env.host_public_key());
    let Err(Failure::Interaction(i)) = v.list_dir("") else {
        panic!("Interaction が返るはず")
    };
    assert_eq!(
        i,
        Interaction::UnknownHostKey {
            host: name.clone(),
            key_type: "ssh-ed25519".into(),
            fingerprint: fp.clone()
        }
    );
    assert!(fp.starts_with("SHA256:") && !fp.contains('='));
    // 尋ねただけでは何も書かない。接続も残さない
    assert!(!t.dedicated().exists());
    assert_eq!(
        std::fs::read_to_string(t.env.known_hosts_path()).unwrap(),
        ""
    );
    t.wait_open(0);
    // 同じ指紋の了承: 次の呼び出しで、専用の known_hosts に書いて続ける
    t.hub.accept_host_key(&t.res.id, &fp);
    assert!(v.list_dir("").is_ok());
    assert_eq!(
        std::fs::read_to_string(t.dedicated()).unwrap(),
        format!("{}\n", t.env.known_hosts_line(&t.env.host_public_key()))
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(t.dedicated())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(m, 0o600);
    }
    // ~/.ssh/known_hosts には書かない
    assert_eq!(
        std::fs::read_to_string(t.env.known_hosts_path()).unwrap(),
        ""
    );
    // 接続し直しても (捨ててから) もう尋ねない
    t.hub.drop_resource(&t.res.id);
    t.wait_open(0);
    assert!(t.view().list_dir("").is_ok());
}

#[test]
fn accepting_a_different_fingerprint_does_not_help() {
    let t = T::new();
    t.env.clear_known_hosts();
    t.hub.accept_host_key(&t.res.id, "SHA256:other");
    let Err(Failure::Interaction(Interaction::UnknownHostKey { .. })) = t.view().list_dir("")
    else {
        panic!()
    };
    assert!(!t.dedicated().exists());
}

#[test]
fn changed_host_key_is_an_error_not_an_interaction() {
    let t = T::new();
    t.env.clear_known_hosts();
    let other = SftpEnv::new();
    t.env.trust_key(&other.host_public_key());
    let Err(Failure::Backend(e)) = t.view().list_dir("") else {
        panic!()
    };
    assert!(e.0.contains("ホスト鍵が known_hosts と一致しません"), "{e}");
}

// ---- パスワード ----

#[test]
fn password_flow_retry_and_forget() {
    let t = T::password_only();
    let v = t.view();
    let id = t.res.id.clone();
    let Err(Failure::Interaction(i)) = v.list_dir("") else {
        panic!()
    };
    assert_eq!(i, Interaction::NeedPassword { retry: false });
    // 違うパスワード: 捨てて、retry で返す
    t.hub.set_password(&id, "wrong");
    assert!(t.hub.has_password(&id));
    let Err(Failure::Interaction(i)) = v.list_dir("") else {
        panic!()
    };
    assert_eq!(i, Interaction::NeedPassword { retry: true });
    assert!(!t.hub.has_password(&id));
    assert_eq!(t.env.knobs().lock().unwrap().password_attempts, 1);
    // 正しいパスワード
    t.hub.set_password(&id, PASSWORD);
    assert!(v.list_dir("").is_ok());
    assert!(t.hub.has_password(&id));
    // 接続は使い回す (再認証しない)
    assert!(v.list_dir("").is_ok());
    assert_eq!(t.env.knobs().lock().unwrap().connections, 3);
    assert_eq!(t.env.knobs().lock().unwrap().password_attempts, 2);
    // 切れたら、覚えたパスワードで張り直す
    t.env.drop_connections();
    assert!(v.list_dir("").is_ok());
    assert_eq!(t.env.knobs().lock().unwrap().password_attempts, 3);
    // パスワードをディスクに書いていない (一時の home とキャッシュ)
    for dir in [t.env.home(), t.cache.path()] {
        assert!(!contains_text(dir, PASSWORD), "{}", dir.display());
    }
    // 捨てる: 接続も、パスワードも
    t.hub.drop_resource(&id);
    assert_eq!(t.hub.entry_count(), 0);
    assert_eq!(t.hub.state_count(), 0);
    assert!(!t.hub.has_password(&id));
    t.wait_open(0);
    let Err(Failure::Interaction(i)) = t.view().list_dir("") else {
        panic!()
    };
    assert_eq!(i, Interaction::NeedPassword { retry: false });
}

/// 同じリソースへの操作が重なっても、パスワードの問い合わせは取り違えられず、全員に返る。
#[test]
fn concurrent_calls_each_get_the_password_interaction() {
    let t = Arc::new(T::password_only());
    let v = Arc::new(t.view());
    for _ in 0..3 {
        let hs: Vec<_> = (0..8)
            .map(|_| {
                let v = v.clone();
                std::thread::spawn(move || v.list_dir(""))
            })
            .collect();
        for h in hs {
            let Err(Failure::Interaction(i)) = h.join().unwrap() else {
                panic!("問い合わせが失われた");
            };
            assert_eq!(i, Interaction::NeedPassword { retry: false });
        }
    }
    // パスワードを渡せば、重なった操作がすべて成功する
    t.hub.set_password(&t.res.id, PASSWORD);
    let hs: Vec<_> = (0..8)
        .map(|_| {
            let v = v.clone();
            std::thread::spawn(move || v.list_dir("").is_ok())
        })
        .collect();
    for h in hs {
        assert!(h.join().unwrap());
    }
}

/// 決まった順序で重ねる: A が問い合わせを持ったまま実行中に、B の操作が始まって終わる。
/// A の問い合わせは B に消されず、B が A の問い合わせを取ることもない。
#[test]
fn overlapping_operations_do_not_swap_interactions() {
    let t = T::password_only();
    let entry = t.hub.entry("res", "sig", &t.opts(), None);
    let (h2, e2) = (t.hub.clone(), entry.clone());
    let a = std::thread::spawn(move || {
        h2.exec(&e2, |e| async move {
            let _ = e.state().ask_secret(SecretKind::Password, "", 0).await;
            tokio::time::sleep(Duration::from_millis(400)).await;
            Err::<(), _>(RemoteError::Other("a".into()))
        })
    });
    std::thread::sleep(Duration::from_millis(100));
    let b = t.hub.exec(&entry, |_| async {
        Err::<(), _>(RemoteError::Other("b".into()))
    });
    assert!(
        matches!(&b, Err(Failure::Backend(e)) if e.0 == "b"),
        "B は自分のエラーを受け取る: {b:?}"
    );
    let a = a.join().unwrap();
    assert!(
        matches!(
            &a,
            Err(Failure::Interaction(Interaction::NeedPassword {
                retry: false
            }))
        ),
        "A の問い合わせが失われた: {a:?}"
    );
}

fn contains_text(dir: &Path, needle: &str) -> bool {
    for e in lfs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            if contains_text(&p, needle) {
                return true;
            }
        } else if let Ok(b) = lfs::read(&p)
            && b.windows(needle.len()).any(|w| w == needle.as_bytes())
        {
            return true;
        }
    }
    false
}

#[test]
fn editing_the_destination_drops_connection_and_password() {
    let t = T::password_only();
    t.hub.set_password(&t.res.id, PASSWORD);
    assert!(t.view().list_dir("").is_ok());
    t.wait_open(1);
    // 同じ id で接続先の字面が変わった (リソースの編集): 前のパスワードは使わない
    let mut r = t.res.clone();
    r.host = "user@test".into();
    let Err(Failure::Interaction(i)) = t.view_of(&r).list_dir("") else {
        panic!()
    };
    assert_eq!(i, Interaction::NeedPassword { retry: false });
    t.wait_open(0);
}

#[test]
fn close_all_closes_every_connection() {
    let t = T::new();
    let mut r2 = t.res.clone();
    r2.id = "second".into();
    assert!(t.view().list_dir("").is_ok());
    assert!(t.view_of(&r2).list_dir("").is_ok());
    t.wait_open(2);
    t.hub.close_all();
    assert_eq!(t.hub.entry_count(), 0);
    t.wait_open(0);
    // 閉じた後も、また使える
    assert!(t.view().list_dir("").is_ok());
}

// ---- xviewer: test_connect_failure_after_auth_closes_everything ----

#[test]
fn failure_after_auth_leaves_no_connection() {
    let t = T::new();
    t.env.knobs().lock().unwrap().refuse_sftp = true;
    let Err(Failure::Backend(e)) = t.view().list_dir("") else {
        panic!()
    };
    // russh のクライアントは、サブシステムの拒否の返事を待ち続けることがあり、その場合は時間切れになる
    assert!(
        e.0.contains("SFTP を開けません") || e.0.contains("時間切れ"),
        "{e}"
    );
    t.wait_open(0);
    // 直れば、同じ View で続けられる
    t.env.knobs().lock().unwrap().refuse_sftp = false;
    assert!(t.view().list_dir("").is_ok());
}

#[test]
fn proxy_jump_through_the_library() {
    let t = T::new();
    let jump = SftpEnv::new();
    jump.knobs().lock().unwrap().allow_forward = true;
    jump.knobs()
        .lock()
        .unwrap()
        .authorized
        .push(t.env.client_key().public_key().clone());
    t.env.trust_server(&jump);
    t.env.write_config(&format!(
        "{}Host hop\n  HostName 127.0.0.1\n  Port {}\n  User user\n  IdentityFile {}\nHost target\n  HostName 127.0.0.1\n  Port {}\n  User user\n  IdentityFile {}\n  ProxyJump hop\n",
        "",
        jump.port(),
        t.env.client_key_path().display(),
        t.env.port(),
        t.env.client_key_path().display()
    ));
    let mut r = t.res.clone();
    r.host = "target".into();
    r.path = "/home/user/w".into();
    let mut env = t.env.env();
    env = env.with("USER", "user");
    assert_eq!(backends::ssh_impl(&r, Os::current(), &env), SshImpl::Lib);
    lfs::write(t.work().join("x.txt"), "x").unwrap();
    assert_eq!(
        names(&t.view_of(&r).list_dir("").unwrap()),
        [("x.txt", false, false)]
    );
    assert_eq!(jump.knobs().lock().unwrap().forwards, 1);
}

#[test]
fn concurrent_calls_share_the_connection() {
    let t = Arc::new(T::new());
    lfs::write(t.work().join("a.txt"), "a").unwrap();
    let v = Arc::new(t.view());
    let hs: Vec<_> = (0..6)
        .map(|_| {
            let v = v.clone();
            std::thread::spawn(move || v.list_dir("").unwrap().len())
        })
        .collect();
    for h in hs {
        assert_eq!(h.join().unwrap(), 1);
    }
    assert_eq!(t.env.knobs().lock().unwrap().connections, 1);
}

#[test]
fn bad_host_name_is_a_backend_error() {
    let t = T::new();
    let mut r = t.res.clone();
    r.host = "-oProxyCommand=x".into();
    let Err(Failure::Backend(e)) = t.view_of(&r).list_dir("") else {
        panic!()
    };
    assert!(e.0.contains("ホスト名が不正です"), "{e}");
}

// ---- xmemo への受け渡し (#37) ----

/// 何も起動せず、呼び出しを覚えるだけの Launcher。
#[derive(Default)]
struct Calls {
    existing: Vec<&'static str>,
    spawned: Mutex<Vec<Vec<String>>>,
    associated: Mutex<Vec<std::path::PathBuf>>,
    browser: Mutex<Vec<String>>,
}

impl Calls {
    fn new(existing: &[&'static str]) -> Arc<Calls> {
        Arc::new(Calls {
            existing: existing.to_vec(),
            ..Default::default()
        })
    }
    fn spawned(&self) -> Vec<Vec<String>> {
        std::mem::take(&mut self.spawned.lock().unwrap())
    }
    fn associated(&self) -> Vec<std::path::PathBuf> {
        std::mem::take(&mut self.associated.lock().unwrap())
    }
}

impl Launcher for Calls {
    fn command_exists(&self, cmd: &str) -> bool {
        self.existing.contains(&cmd)
    }
    fn spawn(&self, cmd: &[String]) -> Result<(), BackendError> {
        self.spawned.lock().unwrap().push(cmd.to_vec());
        Ok(())
    }
    fn open_associated(&self, path: &Path) -> Result<(), BackendError> {
        self.associated.lock().unwrap().push(path.to_path_buf());
        Ok(())
    }
    fn open_browser(&self, url: &str) -> Result<(), BackendError> {
        self.browser.lock().unwrap().push(url.to_owned());
        Ok(())
    }
}

impl T {
    /// 判定の設定が無い `SystemBackend`。キャッシュとデータは一時フォルダの下。
    fn backend(&self, calls: &Arc<Calls>) -> SystemBackend {
        let env = self
            .env
            .env()
            .with("RVIEWER_DIR", self.cache.path().to_str().unwrap());
        SystemBackend::with(Os::Linux, env, calls.clone())
    }
    /// `xmemo` を調べて、結果が `supported` の `SystemBackend` と、調べた回数。
    fn probed(&self, calls: &Arc<Calls>, supported: bool) -> (SystemBackend, Arc<AtomicUsize>) {
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        let backend = self.backend(calls).with_ssh_probe("xmemo", move || {
            c.fetch_add(1, Ordering::SeqCst);
            supported
        });
        (backend, count)
    }
    fn files(&self) -> std::path::PathBuf {
        backends::files_dir(self.cache.path(), &["ssh", &self.res.id])
    }
}

/// 写しを取り寄せて、そのパスを xmemo に渡したことを確かめる。
fn assert_copy_spawned(t: &T, calls: &Calls, command: &str, name: &str) {
    let spawned = calls.spawned();
    assert_eq!(spawned.len(), 1, "{spawned:?}");
    assert_eq!(spawned[0][0], command);
    let path = Path::new(&spawned[0][1]);
    assert!(path.starts_with(t.files()), "{}", path.display());
    assert_eq!(path.file_name().unwrap(), name);
    assert!(path.is_file());
}

fn location_of(name: &str) -> Vec<Vec<String>> {
    vec![vec![
        "xmemo".to_owned(),
        format!("/ssh:test:/home/user/w/{name}"),
    ]]
}

#[test]
fn open_text_passes_the_location_without_fetching() {
    let t = T::new();
    lfs::write(t.work().join("a.txt"), "a").unwrap();
    lfs::write(t.work().join("noext"), "テキスト\n").unwrap();
    let calls = Calls::new(&["xmemo"]);
    let (b, _) = t.probed(&calls, true);
    for name in ["a.txt", "noext"] {
        let how = b
            .open_file(&t.view(), name, &OpenOptions::default())
            .unwrap();
        assert_eq!(how, OpenedWith::MemoRemote("xmemo".to_owned()), "{name}");
        assert_eq!(calls.spawned(), location_of(name));
    }
    assert!(calls.associated().is_empty());
    assert!(!t.cache.path().join("files").exists());
}

#[test]
fn open_other_kinds_fetch_as_before() {
    let t = T::new();
    for (name, data) in [
        ("blob", &b"\x00\x01"[..]),
        ("a.png", b"png"),
        ("a.md", b"# a"),
    ] {
        lfs::write(t.work().join(name), data).unwrap();
    }
    let calls = Calls::new(&["xmemo"]);
    let (b, _) = t.probed(&calls, true);
    for name in ["blob", "a.png"] {
        let how = b
            .open_file(&t.view(), name, &OpenOptions::default())
            .unwrap();
        assert_eq!(how, OpenedWith::Associated, "{name}");
        let paths = calls.associated();
        assert_eq!(paths.len(), 1);
        assert!(paths[0].starts_with(t.files()));
        assert_eq!(paths[0].file_name().unwrap(), name);
    }
    let how = b
        .open_file(&t.view(), "a.md", &OpenOptions::default())
        .unwrap();
    assert_eq!(how, OpenedWith::Browser);
    assert_eq!(calls.browser.lock().unwrap().len(), 1);
    assert!(calls.spawned().is_empty());
}

#[test]
fn open_text_uses_the_copy_when_the_location_is_not_usable() {
    let t = T::new();
    lfs::write(t.work().join("a.txt"), "a").unwrap();
    let calls = Calls::new(&["xmemo"]);
    let open = |b: &SystemBackend, view: &SshLibView| {
        let how = b.open_file(view, "a.txt", &OpenOptions::default()).unwrap();
        assert_eq!(how, OpenedWith::Memo("xmemo".to_owned()));
        assert_copy_spawned(&t, &calls, "xmemo", "a.txt");
    };
    // 未対応
    open(&t.probed(&calls, false).0, &t.view());
    // 判定の設定が無い
    open(&t.backend(&calls), &t.view());
    // パスに `..` がある
    let mut r = t.res.clone();
    r.path = "/home/user/w/../w".into();
    open(&t.probed(&calls, true).0, &t.view_of(&r));
}

#[test]
fn open_text_without_xmemo_uses_the_associated_app() {
    let t = T::new();
    lfs::write(t.work().join("a.txt"), "a").unwrap();
    let calls = Calls::new(&[]);
    let (b, _) = t.probed(&calls, true);
    let how = b
        .open_file(&t.view(), "a.txt", &OpenOptions::default())
        .unwrap();
    assert_eq!(how, OpenedWith::Associated);
    let paths = calls.associated();
    assert_eq!(paths.len(), 1);
    assert!(paths[0].starts_with(t.files()) && paths[0].is_file());
    assert!(calls.spawned().is_empty());
}

#[test]
fn open_text_asks_for_the_password_and_retries() {
    let t = T::password_only();
    lfs::write(t.work().join("a.txt"), "a").unwrap();
    lfs::write(t.work().join("noext"), "a").unwrap();
    let calls = Calls::new(&["xmemo"]);
    let (b, _) = t.probed(&calls, true);
    for name in ["a.txt", "noext"] {
        t.hub.drop_resource(&t.res.id);
        let Err(Failure::Interaction(i)) = b.open_file(&t.view(), name, &OpenOptions::default())
        else {
            panic!("{name}")
        };
        assert_eq!(i, Interaction::NeedPassword { retry: false });
        assert!(calls.spawned().is_empty());
        t.hub.set_password(&t.res.id, PASSWORD);
        b.open_file(&t.view(), name, &OpenOptions::default())
            .unwrap();
        assert_eq!(calls.spawned(), location_of(name));
    }
    assert!(!t.cache.path().join("files").exists());
}

#[test]
fn ssh_probe_runs_only_once() {
    let t = Arc::new(T::new());
    let calls = Calls::new(&["xmemo"]);
    // 起動時の判定だけで呼ばれ、何度開いても呼び直さない
    let (tx, rx) = mpsc::channel();
    let b = t.backend(&calls).with_ssh_probe("xmemo", move || {
        tx.send(()).unwrap();
        true
    });
    b.start_ssh_probe();
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    for _ in 0..3 {
        b.open_file(&t.view(), "a.txt", &OpenOptions::default())
            .unwrap();
        assert_eq!(calls.spawned(), location_of("a.txt"));
    }
    assert!(rx.try_recv().is_err());
    // 判定と同時に開いても 1 回だけ。開く側は、判定が終わるのを待って場所を渡す
    let count = Arc::new(AtomicUsize::new(0));
    let c = count.clone();
    let b = Arc::new(t.backend(&calls).with_ssh_probe("xmemo", move || {
        c.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(100));
        true
    }));
    b.start_ssh_probe();
    let hs: Vec<_> = (0..8)
        .map(|_| {
            let (t, b) = (t.clone(), b.clone());
            std::thread::spawn(move || {
                b.open_file(&t.view(), "a.txt", &OpenOptions::default())
                    .unwrap();
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(calls.spawned(), vec![location_of("a.txt").remove(0); 8]);
}

#[test]
fn another_command_gets_the_copy_and_is_not_probed() {
    let t = T::new();
    lfs::write(t.work().join("a.txt"), "a").unwrap();
    let calls = Calls::new(&["xmemo", "gedit"]);
    let (b, count) = t.probed(&calls, true);
    let other = OpenOptions {
        memo_command: "gedit {file}".to_owned(),
        ..Default::default()
    };
    b.open_file(&t.view(), "a.txt", &other).unwrap();
    assert_copy_spawned(&t, &calls, "gedit", "a.txt");
    assert_eq!(count.load(Ordering::SeqCst), 0);
    // 調べたコマンドに戻せば、場所を渡す
    b.open_file(&t.view(), "a.txt", &OpenOptions::default())
        .unwrap();
    assert_eq!(calls.spawned(), location_of("a.txt"));
    b.open_file(&t.view(), "a.txt", &other).unwrap();
    assert_copy_spawned(&t, &calls, "gedit", "a.txt");
    assert_eq!(count.load(Ordering::SeqCst), 1);
}
