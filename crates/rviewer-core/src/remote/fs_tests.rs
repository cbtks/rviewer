//! (コピー元: rmemo の crates/memo-core/src/remote/fs_tests.rs、コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07。
//! 読み取りの試験だけを残し、`special` の試験を足した。)
//!
//! 一覧と読み取りのテスト。試験用のサーバーは `remote::testkit`。本物の `~/.ssh` と `SSH_AUTH_SOCK` には触れない。

use std::fs as lfs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::fs as rfs;
use super::testkit::{FileAttributes, SftpEnv};
use super::*;
use crate::osdep::Os;

struct T {
    env: Arc<SftpEnv>,
    mgr: RemoteManager,
    #[allow(dead_code)]
    logs: Arc<Mutex<Vec<String>>>,
}

impl T {
    fn new() -> T {
        let env = SftpEnv::new();
        env.write_config(&env.default_config());
        env.trust();
        let logs = Arc::new(Mutex::new(Vec::new()));
        let l = logs.clone();
        let logger: Logger = Arc::new(move |s: &str| l.lock().unwrap().push(s.to_owned()));
        let mut o = RemoteOptions::new(Os::current(), env.env().with("USER", "user"));
        o.use_agent = false;
        o.connect_timeout = Duration::from_secs(5);
        T {
            env: Arc::new(env),
            mgr: RemoteManager::new(o, None, Some(logger)),
            logs,
        }
    }
    fn home(&self) -> PathBuf {
        self.env.local_path(&self.env.remote_home())
    }
    /// ローカルのパス (home の下) に当たる場所。
    fn loc(&self, p: &Path) -> RemoteLocation {
        let rel = p.strip_prefix(self.env.root()).unwrap();
        let v: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        RemoteLocation::new(None, "test", None, &format!("/{}", v.join("/"))).unwrap()
    }
    fn rpath(&self, p: &Path) -> String {
        self.loc(p).path
    }
}

#[tokio::test]
async fn read_bytes_roundtrip_and_binary() {
    let t = T::new();
    let p = t.home().join("a.bin");
    lfs::write(&p, [0u8, 1, 2, 0xff]).unwrap();
    assert_eq!(
        rfs::read_bytes(&t.mgr, &t.loc(&p)).await.unwrap(),
        [0, 1, 2, 0xff]
    );
}

#[tokio::test]
async fn read_too_large_by_stat() {
    let t = T::new();
    let p = t.home().join("big.txt");
    let limit = MAX_READ_BYTES as usize;
    lfs::write(&p, vec![b'x'; limit + 1]).unwrap();
    let e = rfs::read_bytes(&t.mgr, &t.loc(&p)).await.unwrap_err();
    assert_eq!(
        e,
        RemoteError::TooLarge {
            size: MAX_READ_BYTES + 1,
            limit: MAX_READ_BYTES
        }
    );
    assert_eq!(
        e.to_string(),
        "ファイルが大きすぎるため開けません (20.0 MB。上限は 20 MB)"
    );
    // ちょうど上限は読める
    lfs::write(&p, vec![b'x'; limit]).unwrap();
    let data = rfs::read_bytes(&t.mgr, &t.loc(&p)).await.unwrap();
    assert_eq!(data.len(), limit);
}

#[tokio::test]
async fn read_too_large_when_stat_lies() {
    let t = T::new();
    let p = t.home().join("big.txt");
    lfs::write(&p, vec![b'x'; MAX_READ_BYTES as usize + 5]).unwrap();
    t.env.knobs().lock().unwrap().stat_hook = Some(Arc::new(|_, a: &mut FileAttributes| {
        a.size = Some(10);
    }));
    let e = rfs::read_bytes(&t.mgr, &t.loc(&p)).await.unwrap_err();
    assert_eq!(
        e,
        RemoteError::TooLarge {
            size: MAX_READ_BYTES + 1,
            limit: MAX_READ_BYTES
        }
    );
}

#[tokio::test]
async fn read_missing_and_directory() {
    let t = T::new();
    let h = t.home();
    let e = rfs::read_bytes(&t.mgr, &t.loc(&h.join("nope")))
        .await
        .unwrap_err();
    assert_eq!(e, RemoteError::NotFound(t.rpath(&h.join("nope"))));
    let e = rfs::read_bytes(&t.mgr, &t.loc(&h)).await.unwrap_err();
    assert_eq!(
        e.to_string(),
        format!("ディレクトリは開けません: {}", t.rpath(&h))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn read_special_file_is_refused() {
    let t = T::new();
    let p = t.home().join("pipe");
    mkfifo(&p);
    let e = rfs::read_bytes(&t.mgr, &t.loc(&p)).await.unwrap_err();
    assert!(
        e.to_string().starts_with("開けない種類のファイルです"),
        "{e}"
    );
}

#[cfg(unix)]
fn mkfifo(p: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
}

#[cfg(unix)]
#[tokio::test]
async fn listdir_order_links_and_special() {
    let t = T::new();
    let h = t.home();
    lfs::write(h.join("b.txt"), "bb").unwrap();
    lfs::write(h.join("A.txt"), "a").unwrap();
    lfs::create_dir(h.join("zdir")).unwrap();
    lfs::create_dir(h.join("Adir")).unwrap();
    lfs::write(h.join(".hidden"), "").unwrap();
    std::os::unix::fs::symlink("zdir", h.join("linkdir")).unwrap();
    std::os::unix::fs::symlink("nowhere", h.join("broken")).unwrap();
    std::os::unix::fs::symlink("b.txt", h.join("linkfile")).unwrap();
    mkfifo(&h.join("fifo"));
    std::os::unix::fs::symlink("fifo", h.join("linkfifo")).unwrap();
    let es = rfs::listdir(&t.mgr, &t.loc(&h)).await.unwrap();
    let n: Vec<&str> = es.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        n,
        [
            "Adir", "linkdir", "zdir", ".hidden", "A.txt", "b.txt", "broken", "fifo", "linkfifo",
            "linkfile"
        ]
    );
    let get = |name: &str| es.iter().find(|e| e.name == name).unwrap();
    // リンク先がフォルダのリンクはフォルダ、壊れたリンクはフォルダでも special でもない
    assert!(get("linkdir").is_dir && !get("linkdir").special);
    assert!(!get("broken").is_dir && !get("broken").special);
    assert!(!get("linkfile").is_dir && !get("linkfile").special);
    // FIFO は special (リンクなら先の種類)
    assert!(get("fifo").special && !get("fifo").is_dir);
    assert!(get("linkfifo").special);
    assert!(!get("b.txt").special && !get("zdir").special);
    let b = get("b.txt");
    assert_eq!(b.size, 2);
    assert_eq!(b.mode & 0o170000, 0o100000);
    let e = rfs::listdir(&t.mgr, &t.loc(&h.join("none")))
        .await
        .unwrap_err();
    assert!(matches!(e, RemoteError::NotFound(_)));
    let st = rfs::stat(&t.mgr, &t.loc(&h.join("zdir"))).await.unwrap();
    assert!(st.is_dir);
}

#[tokio::test]
async fn home_is_the_users_home() {
    let t = T::new();
    let loc = t.loc(&t.home());
    assert_eq!(rfs::home(&t.mgr, &loc).await.unwrap(), t.env.remote_home());
}
