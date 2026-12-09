//! (コピー元: rmemo の crates/memo-core/src/remote/hostkey.rs、コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07。rviewer 用に削ったり直したりしてある)
//!
//! known_hosts の照合と追記 (元の `_check_host_key` / `_append_known_host` / `_restrict_key_types`)。
//!
//! - 照合に使う名前は、port 22 なら HostName、それ以外なら `[HostName]:port`。
//! - ハッシュ化した行 (`|1|salt|hash`) も読む。追記は平文。
//! - 読めない行は飛ばし、ほかの行は使う (paramiko と同じ)。ファイル全体を読めないときは接続しない。
//! - 同じホストの行が 1 つでもあれば、その鍵の種類だけを受け入れる (OpenSSH と同じ)。

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use base64::Engine as _;
use russh::keys::{Algorithm, HashAlg, PublicKey, parse_public_key_base64};
use sha1::{Digest, Sha1};

/// 照合と表示に使う名前。
pub(crate) fn host_key_name(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_owned()
    } else {
        format!("[{host}]:{port}")
    }
}

/// OpenSSH と同じ表記の指紋 (`SHA256:` と、末尾の `=` なしの base64)。
pub fn fingerprint_sha256(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// そのホストの known_hosts の鍵 (行の順)。
///
/// paramiko と同じく、行ごとに読み、読めない行 (未対応の鍵の種類 (`sk-ssh-ed25519@openssh.com`、
/// `ssh-dss`)、壊れた base64、UTF-8 でない行、`@cert-authority` などの印の付いた行) だけを飛ばす。
/// 1 行が読めないからといって、ほかの行を捨てない (捨てると、鍵の不一致を見逃す)。
/// ファイルが無ければ空。ファイル全体を読めなければ (NotFound 以外の I/O エラー) その理由
/// (元の `known_hosts を読めない: {e}`)。
pub(crate) fn lookup_all(
    paths: &[PathBuf],
    host: &str,
    port: u16,
) -> Result<Vec<PublicKey>, String> {
    let mut out = Vec::new();
    for p in paths {
        out.extend(lookup(p, host, port)?);
    }
    Ok(out)
}

/// 1 つのファイルの [`lookup_all`]。
pub(crate) fn lookup(path: &Path, host: &str, port: u16) -> Result<Vec<PublicKey>, String> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    let name = host_key_name(host, port);
    let mut out = Vec::new();
    for raw in bytes.split(|b| *b == b'\n') {
        let Ok(line) = std::str::from_utf8(raw) else {
            continue;
        };
        let mut f = line.split_ascii_whitespace();
        let (Some(hosts), Some(_kind), Some(b64)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        if hosts.starts_with('#') || hosts.starts_with('@') || !host_matches(&name, hosts) {
            continue;
        }
        if let Ok(k) = parse_public_key_base64(b64) {
            out.push(k);
        }
    }
    Ok(out)
}

/// known_hosts の 1 行目の欄 (カンマ区切り。`|1|salt|hash` はハッシュ化した名前) が `name` に当たるか。
fn host_matches(name: &str, field: &str) -> bool {
    let b64 = base64::engine::general_purpose::STANDARD;
    field.split(',').any(|e| {
        if let Some(rest) = e.strip_prefix("|1|") {
            let mut p = rest.split('|');
            let (Some(Ok(salt)), Some(Ok(hash))) = (
                p.next().map(|s| b64.decode(s)),
                p.next().map(|s| b64.decode(s)),
            ) else {
                return false;
            };
            hmac_sha1(&salt, name.as_bytes()) == hash
        } else {
            e == name
        }
    })
}

fn hmac_sha1(key: &[u8], msg: &[u8]) -> Vec<u8> {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..20].copy_from_slice(&Sha1::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha1::new();
    inner.update(k.map(|b| b ^ 0x36));
    inner.update(msg);
    let mut outer = Sha1::new();
    outer.update(k.map(|b| b ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().to_vec()
}

/// サーバーの鍵と known_hosts の照合の結果。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Check {
    /// 一致した。
    Known,
    /// そのホストの行が無い。
    Unknown,
    /// 一致しない。`known` は、同じ種類の行 (無ければ最初の行) の指紋。
    Mismatch { known: String },
}

pub(crate) fn check(entries: &[PublicKey], key: &PublicKey) -> Check {
    if entries.is_empty() {
        return Check::Unknown;
    }
    let same: Vec<&PublicKey> = entries
        .iter()
        .filter(|e| e.algorithm() == key.algorithm())
        .collect();
    if same.iter().any(|e| e.key_data() == key.key_data()) {
        return Check::Known;
    }
    let expected = same.first().copied().unwrap_or(&entries[0]);
    Check::Mismatch {
        known: fingerprint_sha256(expected),
    }
}

/// known_hosts にある種類の鍵だけを受け付けるための、ホスト鍵のアルゴリズムの一覧。
/// RSA は sha2 の署名も含める。`defaults` にあるものだけを、その順で残す。
/// 残るものが無ければ None (制限しない)。
pub(crate) fn restrict_algorithms(
    entries: &[PublicKey],
    defaults: &[Algorithm],
) -> Option<Vec<Algorithm>> {
    if entries.is_empty() {
        return None;
    }
    let mut wanted: Vec<Algorithm> = Vec::new();
    for e in entries {
        match e.algorithm() {
            Algorithm::Rsa { .. } => wanted.extend([
                Algorithm::Rsa {
                    hash: Some(HashAlg::Sha512),
                },
                Algorithm::Rsa {
                    hash: Some(HashAlg::Sha256),
                },
                Algorithm::Rsa { hash: None },
            ]),
            other => wanted.push(other),
        }
    }
    let usable: Vec<Algorithm> = defaults
        .iter()
        .filter(|a| wanted.contains(a))
        .cloned()
        .collect();
    if usable.is_empty() {
        None
    } else {
        Some(usable)
    }
}

/// known_hosts に 1 行足す (平文)。ディレクトリは 0700、ファイルは 0600 で作る (Unix)。
/// 末尾に改行が無い既存の行があっても、行が連結しない。
pub(crate) fn append_known_host(path: &Path, name: &str, key: &PublicKey) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(dir)?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true).append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    let mut need_nl = false;
    if f.metadata()?.len() > 0 {
        f.seek(SeekFrom::End(-1))?;
        let mut last = [0u8; 1];
        f.read_exact(&mut last)?;
        need_nl = last[0] != b'\n';
    }
    let line = key
        .to_openssh()
        .map_err(|e| io::Error::other(e.to_string()))?;
    let text = format!(
        "{}{name} {}\n",
        if need_nl { "\n" } else { "" },
        line.trim()
    );
    f.write_all(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::PrivateKey;

    fn key(alg: Algorithm) -> PublicKey {
        PrivateKey::random(&mut rand::rng(), alg)
            .unwrap()
            .public_key()
            .clone()
    }

    #[test]
    fn names_and_fingerprint() {
        assert_eq!(host_key_name("h", 22), "h");
        assert_eq!(host_key_name("h", 2222), "[h]:2222");
        let fp = fingerprint_sha256(&key(Algorithm::Ed25519));
        assert!(fp.starts_with("SHA256:") && !fp.contains('='));
    }

    #[test]
    fn check_cases() {
        let a = key(Algorithm::Ed25519);
        let b = key(Algorithm::Ed25519);
        assert_eq!(check(&[], &a), Check::Unknown);
        assert_eq!(check(std::slice::from_ref(&a), &a), Check::Known);
        assert_eq!(
            check(std::slice::from_ref(&b), &a),
            Check::Mismatch {
                known: fingerprint_sha256(&b)
            }
        );
    }

    #[test]
    fn append_keeps_lines_and_perms() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("fresh").join(".ssh").join("known_hosts");
        let k = key(Algorithm::Ed25519);
        append_known_host(&path, "x", &k).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, format!("x {}\n", k.to_openssh().unwrap().trim()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(m(&path), 0o600);
            assert_eq!(m(path.parent().unwrap()), 0o700);
        }
        std::fs::write(&path, "other.example ssh-ed25519 AAAA").unwrap();
        append_known_host(&path, "y", &k).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "other.example ssh-ed25519 AAAA");
        assert!(lines[1].starts_with("y ssh-ed25519 "));
    }

    fn kh_dir(text: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("known_hosts");
        std::fs::write(&p, text).unwrap();
        (d, p)
    }

    #[test]
    fn lookup_skips_only_unreadable_lines() {
        let k = key(Algorithm::Ed25519);
        let line = k.to_openssh().unwrap();
        let mut text: Vec<u8> = Vec::new();
        text.extend(b"h sk-ssh-ed25519@openssh.com AAAAGnNrLXNzaC1lZDI1NTE5QG9wZW5zc2guY29t\n");
        text.extend(b"h ssh-dss AAAA!!!notbase64\n");
        text.extend(b"h ssh-ed25519\n");
        text.extend(b"h \xff\xfe ssh-ed25519 AAAA\n"); // UTF-8 でない行
        text.extend(b"@cert-authority h ssh-ed25519 AAAA\n");
        text.extend(format!("other {line}\n").as_bytes());
        text.extend(format!("h {line}\r\n").as_bytes());
        let (_d, p) = kh_dir(&text);
        let got = lookup(&p, "h", 22).unwrap();
        assert_eq!(got, vec![k.clone()]);
        // port 22 以外は [host]:port
        assert!(lookup(&p, "h", 2222).unwrap().is_empty());
    }

    #[test]
    fn lookup_keeps_valid_lines_around_bad_one_so_mismatch_is_detected() {
        let known = key(Algorithm::Ed25519);
        let presented = key(Algorithm::Ed25519);
        let text = format!(
            "h sk-ssh-ed25519@openssh.com AAAAGnNrLXNzaC1lZDI1NTE5QG9wZW5zc2guY29t\nh {}\n",
            known.to_openssh().unwrap()
        );
        let (_d, p) = kh_dir(text.as_bytes());
        let entries = lookup(&p, "h", 22).unwrap();
        assert_eq!(
            check(&entries, &presented),
            Check::Mismatch {
                known: fingerprint_sha256(&known)
            }
        );
        assert_eq!(check(&entries, &known), Check::Known);
    }

    #[test]
    fn lookup_reads_hashed_names_and_ignores_non_utf8_elsewhere() {
        let k = key(Algorithm::Ed25519);
        let salt = [7u8; 20];
        let b64 = base64::engine::general_purpose::STANDARD;
        let mut text: Vec<u8> = b"\xff\xff\n".to_vec();
        text.extend(
            format!(
                "|1|{}|{} {}\n",
                b64.encode(salt),
                b64.encode(hmac_sha1(&salt, b"[h]:2222")),
                k.to_openssh().unwrap()
            )
            .as_bytes(),
        );
        let (_d, p) = kh_dir(&text);
        assert_eq!(lookup(&p, "h", 2222).unwrap(), vec![k]);
        assert!(lookup(&p, "h", 22).unwrap().is_empty());
    }

    #[test]
    fn lookup_missing_file_is_empty_but_unreadable_is_error() {
        let d = tempfile::tempdir().unwrap();
        assert!(lookup(&d.path().join("none"), "h", 22).unwrap().is_empty());
        // ディレクトリは読めない
        assert!(lookup(d.path(), "h", 22).is_err());
    }

    #[test]
    fn restrict() {
        let defaults = [
            Algorithm::Ed25519,
            Algorithm::Rsa {
                hash: Some(HashAlg::Sha256),
            },
            Algorithm::Rsa { hash: None },
        ];
        assert_eq!(restrict_algorithms(&[], &defaults), None);
        let ed = key(Algorithm::Ed25519);
        assert_eq!(
            restrict_algorithms(&[ed], &defaults),
            Some(vec![Algorithm::Ed25519])
        );
    }
}
