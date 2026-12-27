//! `policy` と `open` のテスト。接続先は `remote::testkit` だけで、何も起動しない。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::open::{Outcome, ZONE_INTERNET, open, zone_path};
use super::policy::{self, PathStyle, Route};
use crate::config::{McpPlace, Resource, ResourceType};
use crate::model::{OpenContext, SystemBackend};
use crate::opener::{Launcher, OpenOptions, OpenedWith};
use crate::osdep::{Env, Os};
use crate::proc::{BackendError, Interaction};
use crate::remote::RemoteOptions;
use crate::remote::hub::Hub;
use crate::remote::testkit::SftpEnv;

const BOTH: [Os; 2] = [Os::Linux, Os::Windows];

/// 起動の呼び出し。
#[derive(Debug, Clone, PartialEq)]
enum Call {
    Spawn(Vec<String>),
    Associated(PathBuf),
    Browser(String),
}

/// 何も起動せず、呼び出しを覚える。
#[derive(Default)]
struct Recorder {
    calls: Mutex<Vec<Call>>,
    no_command: bool,
}

impl Recorder {
    fn take(&self) -> Vec<Call> {
        std::mem::take(&mut self.calls.lock().unwrap())
    }
    fn push(&self, c: Call) -> Result<(), BackendError> {
        self.calls.lock().unwrap().push(c);
        Ok(())
    }
}

impl Launcher for Recorder {
    fn command_exists(&self, _cmd: &str) -> bool {
        !self.no_command
    }
    fn spawn(&self, cmd: &[String]) -> Result<(), BackendError> {
        self.push(Call::Spawn(cmd.to_vec()))
    }
    fn open_associated(&self, path: &Path) -> Result<(), BackendError> {
        self.push(Call::Associated(path.to_path_buf()))
    }
    fn open_browser(&self, url: &str) -> Result<(), BackendError> {
        self.push(Call::Browser(url.to_owned()))
    }
}

fn options() -> OpenOptions {
    OpenOptions {
        memo_command: "memo".to_owned(),
        ..OpenOptions::default()
    }
}

struct Fixture {
    res: Resource,
    rec: Arc<Recorder>,
    ctx: OpenContext,
    /// 開いてよいフォルダ (手元の実体)。
    work: PathBuf,
    /// 頼むときのパスの、フォルダの部分。
    base: String,
    cache: PathBuf,
    env: Option<SftpEnv>,
    _tmp: tempfile::TempDir,
}

impl Fixture {
    fn local(no_command: bool) -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        // テストのパスは、解決した後の形にそろえる。
        let top = PathBuf::from(policy::strip_verbatim(
            fs::canonicalize(tmp.path()).unwrap().to_str().unwrap(),
        ));
        let work = top.join("w");
        fs::create_dir(&work).unwrap();
        let env = Env::new(&top).with("RVIEWER_DIR", top.join("rv").to_str().unwrap());
        let rec = Arc::new(Recorder {
            no_command,
            ..Default::default()
        });
        let ctx = SystemBackend::with(Os::current(), env, rec.clone()).open_context();
        let mut res = Resource::new(ResourceType::Mcp);
        res.mcp_place = Some(McpPlace::Local);
        res.path = "~/w".to_owned();
        Fixture {
            res,
            rec,
            ctx,
            base: work.to_str().unwrap().to_owned(),
            work,
            cache: top.join("rv").join("cache"),
            env: None,
            _tmp: tmp,
        }
    }

    fn remote(os: Os, no_command: bool, xmemo: bool) -> Fixture {
        let sftp = SftpEnv::new();
        sftp.write_config(&sftp.default_config());
        sftp.trust();
        let work = sftp.local_path("/home/user/w");
        fs::create_dir_all(&work).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let env = Env::new(tmp.path()).with("RVIEWER_DIR", tmp.path().to_str().unwrap());
        let mut opts = RemoteOptions::new(Os::current(), sftp.env().with("USER", "user"));
        opts.os = os;
        opts.use_agent = false;
        opts.connect_timeout = Duration::from_secs(5);
        let rec = Arc::new(Recorder {
            no_command,
            ..Default::default()
        });
        let mut backend = SystemBackend::with(os, env, rec.clone());
        if xmemo {
            backend = backend.with_ssh_probe("memo", || true);
        }
        let ctx = backend.open_context().with_remote(opts, Hub::new());
        let mut res = Resource::new(ResourceType::Mcp);
        res.mcp_place = Some(McpPlace::Ssh);
        res.host = "test".to_owned();
        res.path = "~/w".to_owned();
        Fixture {
            res,
            rec,
            ctx,
            work,
            base: "/home/user/w".to_owned(),
            cache: tmp.path().join("cache"),
            env: Some(sftp),
            _tmp: tmp,
        }
    }

    fn write(&self, name: &str, data: &[u8]) {
        let p = self.work.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, data).unwrap();
    }

    fn path(&self, name: &str) -> String {
        let sep = if self.env.is_none() {
            std::path::MAIN_SEPARATOR
        } else {
            '/'
        };
        format!("{}{sep}{name}", self.base)
    }

    fn open_path(&self, path: &str, ext: Option<&[&str]>, options: &OpenOptions) -> Outcome {
        let ext: Option<Vec<String>> = ext.map(|e| e.iter().map(|s| (*s).to_owned()).collect());
        open(&self.ctx, &self.res, path, ext.as_deref(), options)
    }

    fn open(&self, name: &str) -> Outcome {
        self.open_path(&self.path(name), None, &options())
    }

    fn assert_refused(&self, outcome: Outcome, what: &str) {
        assert!(
            matches!(outcome, Outcome::Refused(_) | Outcome::Failure(_)),
            "{what}: {outcome:?}"
        );
        assert_eq!(self.rec.take(), [], "{what}");
    }

    /// 1 回だけの呼び出しを取り出す。
    fn one(&self) -> Call {
        let mut c = self.rec.take();
        assert_eq!(c.len(), 1, "{c:?}");
        c.remove(0)
    }
}

/// 開いて、ブラウザ、コマンド、関連付けに渡ることを確かめる。
fn check_routes(f: &Fixture) {
    f.write("a.md", b"# title");
    f.write("b.txt", b"text");
    f.write("c.xlsx", b"PK\x03\x04\0\0");
    f.write("noext", b"plain text");

    let how = f.open("a.md");
    assert!(
        matches!(how, Outcome::Opened { ref name, how: OpenedWith::Browser } if name == "a.md"),
        "{how:?}"
    );
    assert!(matches!(f.one(), Call::Browser(_)));

    for name in ["b.txt", "noext"] {
        assert_eq!(
            f.open(name),
            Outcome::Opened {
                name: name.to_owned(),
                how: OpenedWith::Memo("memo".to_owned())
            }
        );
        let Call::Spawn(cmd) = f.one() else {
            panic!("{name}")
        };
        assert!(cmd[1].ends_with(name), "{cmd:?}");
    }

    assert_eq!(
        f.open("c.xlsx"),
        Outcome::Opened {
            name: "c.xlsx".to_owned(),
            how: OpenedWith::Associated
        }
    );
    let Call::Associated(p) = f.one() else {
        panic!("c.xlsx")
    };
    assert_eq!(p.file_name().unwrap(), "c.xlsx");
}

fn check_refusals(f: &Fixture) {
    f.write("d/x.txt", b"x");
    f.write("a.zip", b"PK\x03\x04\0\0");
    f.write("p.exe", b"MZ\0\0");
    f.write("p.lnk", b"L\0\0\0");
    f.write("s.reg", b"Windows Registry Editor");
    f.write("m.xlsm", b"PK\x03\x04\0\0");
    f.write("noext", b"\x7fELF\0\0");
    f.write("fake.pdf", b"MZ\x90\0\0");
    f.write("fake.dat", b"\x7fELF\0\0");

    for path in ["a.zip", "w/a.zip", "./a.zip", ""] {
        f.assert_refused(f.open_path(path, None, &options()), "relative");
    }
    let outside = f.work.parent().unwrap().join("o.txt");
    fs::write(&outside, "o").unwrap();
    f.assert_refused(f.open("../o.txt"), "dot dot");
    f.assert_refused(f.open("d"), "folder");
    f.assert_refused(f.open_path(&f.base, None, &options()), "root");
    f.assert_refused(f.open("nothing.txt"), "missing");
    f.assert_refused(f.open("a.zip"), "not in the list");
    f.assert_refused(f.open("noext"), "binary without extension");
    f.assert_refused(f.open("fake.pdf"), "program named as pdf");
    let all = [".exe", ".lnk", ".reg", ".xlsm", ".dat"];
    for name in ["p.exe", "p.lnk", "s.reg", "m.xlsm", "fake.dat"] {
        let out = f.open_path(&f.path(name), Some(&all), &options());
        f.assert_refused(out, name);
    }
    // 利用者が足した種類は開ける
    let out = f.open_path(&f.path("a.zip"), Some(&["ZIP"]), &options());
    assert!(matches!(out, Outcome::Opened { .. }), "{out:?}");
    assert!(matches!(f.one(), Call::Associated(_)));
}

fn check_user_added_text(f: &Fixture) {
    // 表に足した、初期値に無い種類でも、中身がテキストならコマンドで開く
    f.write("t.nim", b"puts hi");
    let out = f.open_path(&f.path("t.nim"), Some(&[".nim"]), &options());
    assert!(matches!(out, Outcome::Opened { .. }), "{out:?}");
    assert!(matches!(f.one(), Call::Spawn(_)));
}

#[test]
fn local_files_open_by_kind() {
    let f = Fixture::local(false);
    check_routes(&f);
    check_refusals(&f);
    check_user_added_text(&f);
    // 手元のファイルは、写さずに開く
    f.write("z.pdf", b"%PDF");
    f.open("z.pdf");
    assert_eq!(f.one(), Call::Associated(f.work.join("z.pdf")));
}

#[test]
fn remote_files_open_by_kind_on_both_os() {
    for os in BOTH {
        let f = Fixture::remote(os, false, false);
        check_routes(&f);
        check_refusals(&f);
        check_user_added_text(&f);
    }
}

#[cfg(unix)]
#[test]
fn links_are_judged_by_their_target() {
    use std::os::unix::fs::symlink;
    let remote = |os| Fixture::remote(os, false, false);
    for f in [
        Fixture::local(false),
        remote(Os::Linux),
        remote(Os::Windows),
    ] {
        let outer = f.work.parent().unwrap().join("outer");
        fs::create_dir(&outer).unwrap();
        fs::write(outer.join("s.txt"), "secret").unwrap();
        symlink(outer.join("s.txt"), f.work.join("out.txt")).unwrap();
        symlink(&outer, f.work.join("outdir")).unwrap();
        f.write("p.exe", b"MZ\0\0");
        symlink("p.exe", f.work.join("p.txt")).unwrap();
        f.write("real.pdf", b"%PDF");
        symlink("real.pdf", f.work.join("alias.exe")).unwrap();
        f.assert_refused(f.open("out.txt"), "link out");
        f.assert_refused(f.open("outdir/s.txt"), "folder link out");
        f.assert_refused(f.open("p.txt"), "txt pointing to exe");
        // 中を指すリンクは、指す先の名前で開く
        let out = f.open("alias.exe");
        assert!(
            matches!(out, Outcome::Opened { ref name, .. } if name == "real.pdf"),
            "{out:?}"
        );
        let Call::Associated(p) = f.one() else {
            panic!()
        };
        assert_eq!(p.file_name().unwrap(), "real.pdf");
    }
}

#[cfg(unix)]
#[test]
fn special_files_are_refused_without_reading() {
    let f = Fixture::local(false);
    let fifo = f.work.join("f.txt");
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    // SAFETY: c は NUL で終わる有効な文字列。
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    f.assert_refused(f.open("f.txt"), "fifo");
}

#[test]
fn text_is_never_given_to_the_associated_app() {
    let f = Fixture::remote(Os::Linux, true, true);
    for name in ["a.desktop", "a.sh", "a.bat", "noext", "a.nim"] {
        f.write(name, b"echo");
        let out = f.open_path(&f.path(name), Some(&[".nim"]), &options());
        assert!(matches!(out, Outcome::Refused(_)), "{name}: {out:?}");
        assert_eq!(f.rec.take(), []);
    }
    let f = Fixture::remote(Os::Windows, true, true);
    f.write("a.bat", b"echo");
    let out = f.open("a.bat");
    assert!(
        matches!(
            out,
            Outcome::Opened {
                how: OpenedWith::Notepad,
                ..
            }
        ),
        "{out:?}"
    );
    let Call::Spawn(cmd) = f.one() else { panic!() };
    assert_eq!(cmd[0], "notepad.exe");
}

#[test]
fn xmemo_gets_the_location_of_the_resolved_file() {
    for os in BOTH {
        let f = Fixture::remote(os, false, true);
        f.write("d/a.txt", b"x");
        f.write("noext", b"x");
        for (asked, real) in [("d/../d/a.txt", "d/a.txt"), ("noext", "noext")] {
            let out = f.open(asked);
            assert!(
                matches!(
                    out,
                    Outcome::Opened {
                        how: OpenedWith::MemoRemote(_),
                        ..
                    }
                ),
                "{out:?}"
            );
            let Call::Spawn(cmd) = f.one() else { panic!() };
            assert!(cmd[1].starts_with("/ssh:"), "{cmd:?}");
            assert!(
                cmd[1].ends_with(&format!(":/home/user/w/{real}")),
                "{cmd:?}"
            );
        }
        assert!(!f.cache.join("files").exists());
    }
}

#[cfg(unix)]
#[test]
fn names_unusable_on_windows_are_not_launched() {
    let f = Fixture::remote(Os::Windows, false, false);
    for name in ["a.exe.", "a.pdf:x.exe", "a.pdf ", "CON.pdf"] {
        f.write(name, b"%PDF");
        f.assert_refused(f.open(name), name);
    }
}

#[test]
fn office_copies_are_versioned() {
    for os in BOTH {
        let f = Fixture::remote(os, false, false);
        let open = |data: &[u8]| {
            f.write("売上.xlsx", data);
            f.open("売上.xlsx");
            let Call::Associated(p) = f.one() else {
                panic!()
            };
            assert_eq!(fs::read(&p).unwrap(), data);
            p
        };
        let first = open(b"PK\x03\x041");
        assert_eq!(open(b"PK\x03\x041"), first);
        let second = open(b"PK\x03\x042");
        assert_eq!(second.file_name().unwrap(), "売上 (2).xlsx");
        assert_eq!(second.parent(), first.parent());
        assert!(first.starts_with(&f.cache));
    }
}

// Windows の実機では、代替データ ストリームに書けることも確かめる
#[test]
fn macro_capable_copies_are_marked_on_windows() {
    for os in BOTH {
        let f = Fixture::remote(os, false, false);
        for (name, macros) in [
            ("a.xls", true),
            ("B.DOC", true),
            ("c.ods", true),
            ("d.xlsx", false),
            ("e.pdf", false),
        ] {
            f.write(name, b"\xd0\xcf\x11\xe0\0\0");
            // 2 回目は、印の付いた同じ写しを開く
            let mut opened = Vec::new();
            for _ in 0..2 {
                f.open(name);
                let Call::Associated(p) = f.one() else {
                    panic!("{name}")
                };
                let zone = fs::read_to_string(zone_path(&p)).ok();
                let want = (macros && os == Os::Windows).then_some(ZONE_INTERNET);
                assert_eq!(zone.as_deref(), want, "{os:?} {name}");
                assert_eq!(fs::read(&p).unwrap(), b"\xd0\xcf\x11\xe0\0\0");
                opened.push(p);
            }
            assert_eq!(opened[0], opened[1]);
        }
    }
}

#[test]
fn local_files_are_never_marked() {
    let f = Fixture::local(false);
    f.write("a.xls", b"\xd0\xcf\x11\xe0\0\0");
    f.open("a.xls");
    let Call::Associated(p) = f.one() else {
        panic!()
    };
    assert!(fs::read(zone_path(&p)).is_err());
}

#[test]
fn raw_markdown_setting_is_rendered_safe() {
    let remote = Fixture::remote(Os::Linux, false, false);
    for f in [Fixture::local(false), remote] {
        f.write("a.md", b"<script>alert(1)</script>");
        let raw = OpenOptions {
            markdown_html: "raw".to_owned(),
            ..options()
        };
        f.open_path(&f.path("a.md"), None, &raw);
        let Call::Browser(_) = f.one() else { panic!() };
        let html = walk(&f.cache.join("html"));
        let html = fs::read_to_string(&html[0]).unwrap();
        assert!(html.contains("Content-Security-Policy"), "{html}");
    }
}

#[test]
fn remote_markdown_may_not_load_local_files() {
    let remote = Fixture::remote(Os::Linux, false, false);
    for (f, local) in [(Fixture::local(false), true), (remote, false)] {
        f.write("a.md", b"![x](//host/x.png)");
        f.open("a.md");
        let Call::Browser(_) = f.one() else { panic!() };
        let html = walk(&f.cache.join("html"));
        let html = fs::read_to_string(&html[0]).unwrap();
        assert_eq!(html.contains("img-src * data: file:;"), local, "{html}");
        assert_eq!(
            html.contains("img-src http: https: data:;"),
            !local,
            "{html}"
        );
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

#[test]
fn unknown_host_key_and_password_are_returned_as_interaction() {
    let f = Fixture::remote(Os::Linux, false, false);
    f.write("a.txt", b"x");
    f.env.as_ref().unwrap().clear_known_hosts();
    let out = f.open("a.txt");
    assert!(
        matches!(
            out,
            Outcome::Interaction(Interaction::UnknownHostKey { .. })
        ),
        "{out:?}"
    );
    assert_eq!(f.rec.take(), []);
}

// ---------------------------------------------------------------- policy

#[test]
fn containment_compares_whole_components() {
    let p = PathStyle::Posix;
    assert_eq!(p.relative("/a/b", "/a/b/c/d").unwrap(), "c/d");
    assert_eq!(p.relative("/", "/a").unwrap(), "a");
    for (root, path) in [
        ("/a/b", "/a/bc"),
        ("/a/b", "/a/b"),
        ("/a/b", "/a/B/c"),
        ("/a/b", "/a/b/../c"),
        ("/a/b", "a/b/c"),
        ("/a", "/a\\b"),
    ] {
        assert_eq!(p.relative(root, path), None, "{path}");
    }
    let w = PathStyle::Windows;
    assert_eq!(
        w.relative(r"C:\Users\me", r"c:\users\ME\x.txt").unwrap(),
        "x.txt"
    );
    assert_eq!(w.relative(r"C:\", r"C:\x").unwrap(), "x");
    assert_eq!(w.relative(r"\\s\h", r"\\S\H\x").unwrap(), "x");
    for (root, path) in [
        (r"C:\a", r"C:\ab\x"),
        (r"C:\a", r"D:\a\x"),
        (r"\\s\h", r"C:\s\h\x"),
        (r"C:\a", r"C:a\x"),
        (r"C:\a", r"\a\x"),
    ] {
        assert_eq!(w.relative(root, path), None, "{path}");
    }
}

#[test]
fn windows_requests_are_checked_before_touching_files() {
    let ok = |root, path| policy::windows_request_allowed(root, path);
    assert!(ok(r"C:\a", r"C:\a\x.txt"));
    assert!(ok(r"C:\a", r"C:\a\..\a\x.txt"));
    assert!(ok(r"\\s\h\a", r"\\s\h\a\x.txt"));
    for path in [
        r"\\evil\share\x",
        r"//evil/share/x",
        r"\\?\C:\a\x",
        r"\\.\pipe\x",
        r"C:\a\x.txt:stream",
        r"C:\a\x.exe.",
        r"C:\a\x ",
        r"C:\a\NUL",
    ] {
        assert!(!ok(r"C:\a", path), "{path}");
    }
    assert!(!ok(r"\\s\h\a", r"\\s\h\a\..\b"));
}

#[test]
fn verbatim_prefix_is_stripped() {
    let s = policy::strip_verbatim;
    assert_eq!(s(r"\\?\C:\a\b"), r"C:\a\b");
    assert_eq!(s(r"\\?\UNC\server\share\x"), r"\\server\share\x");
    assert_eq!(s(r"\\?\Volume{1}\x"), r"\\?\Volume{1}\x");
    assert_eq!(s("/home/x"), "/home/x");
}

#[test]
fn extensions_are_normalized() {
    let raw: Vec<String> = [" PDF", ".Zip", "", ".", "a.b", "x/y", "*", "ｅｘｅ"]
        .map(String::from)
        .to_vec();
    assert_eq!(policy::normalize_extensions(Some(&raw)), [".pdf", ".zip"]);
    let many: Vec<String> = (0..1000).map(|i| format!("e{i}")).collect();
    assert_eq!(policy::normalize_extensions(Some(&many)).len(), 256);
    assert_eq!(
        policy::normalize_extensions(None),
        policy::DEFAULT_EXTENSIONS
    );
}

#[test]
fn routes_by_resolved_name() {
    let all: Vec<String> = [".exe", ".lnk", ".docm", ".pdf", ".zip", ".xyz"]
        .map(String::from)
        .to_vec();
    let r = |n| policy::route(n, &all);
    for n in [
        "a.EXE",
        "a.lnk",
        "a.pdf.exe",
        "a.DocM",
        "x.settingcontent-ms",
    ] {
        assert_eq!(r(n), Route::Refuse, "{n}");
    }
    for n in ["a.bat", "a.ps1", "a.vbs", "a.sh", "a.desktop", "a.HTML"] {
        assert_eq!(r(n), Route::Text, "{n}");
    }
    assert_eq!(r("a.MD"), Route::Markdown);
    assert_eq!(r("a.PDF"), Route::Associated { verify_text: false });
    assert_eq!(r("a.zip"), Route::Associated { verify_text: false });
    assert_eq!(r("a.xyz"), Route::Associated { verify_text: true });
    assert_eq!(r("a.7z"), Route::Refuse);
    for n in ["a", "a.unknown", "a.exe.", ".pdf"] {
        assert_eq!(r(n), Route::Sniff, "{n}");
    }
    // 既定の表に、必ず断る種類は入っていない
    for e in policy::DEFAULT_EXTENSIONS {
        assert!(!policy::is_denied(&format!("a{e}")), "{e}");
    }
}
