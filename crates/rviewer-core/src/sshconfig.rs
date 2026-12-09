//! (コピー元: rmemo の crates/memo-core/src/sshconfig.rs、コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07。rviewer 用に削ったり直したりしてある)
//!
//! `~/.ssh/config` の解析 (HostName、User、Port、IdentityFile、ProxyJump、ProxyCommand)。
//!
//! 元の memo (`remote.py` の `_load_config` / `config_hosts` / `_resolve_target` / `_parse_hop`) と、
//! それが使っていた paramiko の `SSHConfig` に合わせた自前の実装。
//!
//! paramiko との対応と、意図した違い:
//! - キーは大文字小文字を区別しない。`key value` と `key=value` の両方。値が `"` で囲まれていれば外す。
//! - `Host` の値は shlex 風に分け、パターンは `*` `?` `[seq]` `[!seq]` と、先頭の `!` の否定。
//!   最初に得られた値を使う。`IdentityFile` は積み上げる (重複は除く)。
//! - `ProxyCommand none` は「設定なし」として、後の値も隠す (paramiko と同じ)。
//! - `Match` は `all` `host` `originalhost` `user` `localuser` `final` `canonical` に対応する。
//!   `exec` と、知らない条件のブロックは、無視する (paramiko は exec を実行する。ここでは実行しない)。
//! - `Include` は paramiko も解釈しない (読み飛ばされる) ので、同じく何もしない。
//! - `CanonicalizeHostname` は対応しない。
//! - トークンの展開: HostName は `%h`。IdentityFile は `~ %d %h %u %r`。ProxyJump は `%h %p %r`。
//!   `%C %l %L %n` は展開しない (元の paramiko は展開するが、使われる見込みがない)。
//!   `~` は先頭 (直後が `/`、`\`、終わり) だけをホームにする。paramiko は文字列中のすべての `~` を置き換えるが、
//!   Windows の短いパス名 (`C:\Users\RUNNER~1\...`) が壊れるので変えた。置換した結果は再展開しない。
//!   HostName は他のキーより先に展開する (paramiko はキーの現れる順)。
//! - Host パターンの大文字小文字は、Windows のときだけ区別しない (`fnmatch` が OS 依存のため)。
//! - 読めないときの `{e}` は、Python の例外の文言ではなく Rust の `io::Error` の文言になる。
//! - Port は 0 から 65535 の整数だけ受け付ける (Python は任意の整数を通し、接続時に失敗する)。

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;

use crate::osdep::{self, Env, Os};

/// 既定のポート。
pub const DEFAULT_PORT: u16 = 22;

/// エラー。`Display` が元の版と同じ文言になる。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SshConfigError {
    /// `~/.ssh/config を読めません: {詳細}`
    Read(String),
    /// `ProxyCommand には対応していません (ProxyJump を使ってください): {host}`
    ProxyCommandUnsupported(String),
    /// `~/.ssh/config の Port が不正です: {host}`
    BadPort(String),
    /// `ProxyJump の指定が不正です: {spec}`
    BadHop(String),
}

impl fmt::Display for SshConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SshConfigError::Read(e) => write!(f, "~/.ssh/config を読めません: {e}"),
            SshConfigError::ProxyCommandUnsupported(h) => write!(
                f,
                "ProxyCommand には対応していません (ProxyJump を使ってください): {h}"
            ),
            SshConfigError::BadPort(h) => write!(f, "~/.ssh/config の Port が不正です: {h}"),
            SshConfigError::BadHop(s) => write!(f, "ProxyJump の指定が不正です: {s}"),
        }
    }
}

impl std::error::Error for SshConfigError {}

fn read_err(msg: impl Into<String>) -> SshConfigError {
    SshConfigError::Read(msg.into())
}

// ---- パーサー ----

#[derive(Debug, Clone, PartialEq, Eq)]
struct MatchCond {
    kind: String,
    param: Option<String>,
    negate: bool,
}

#[derive(Debug, Clone, Default)]
struct Block {
    /// `Host` のパターン (Match のブロックは空)。
    hosts: Vec<String>,
    /// `Match` の条件 (Host のブロックは空)。
    matches: Vec<MatchCond>,
    /// キー (小文字) と値。ProxyCommand none は None。IdentityFile は別。
    values: Vec<(String, Option<String>)>,
    identity_files: Vec<String>,
}

/// 解析済みの `~/.ssh/config`。
#[derive(Debug, Clone, Default)]
pub struct SshConfig {
    blocks: Vec<Block>,
    case_insensitive: bool,
}

/// `lookup` の結果。キーは小文字。値はトークン展開済み。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostSettings {
    values: HashMap<String, Option<String>>,
    identity_files: Option<Vec<String>>,
}

impl HostSettings {
    /// キー (小文字) の値。無い、または `ProxyCommand none` のときは None。
    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).and_then(|v| v.as_deref())
    }

    /// `IdentityFile` を書かれた順に (展開済み、`~` もホームに置換済み)。
    pub fn identity_files(&self) -> &[String] {
        self.identity_files.as_deref().unwrap_or(&[])
    }
}

/// 設定の 1 行を (小文字のキー, 値) に分ける。paramiko の `(\w+)(?:\s*=\s*|\s+)(.+)`。
fn split_setting(line: &str) -> Option<(String, &str)> {
    let key_end = line
        .char_indices()
        .find(|(_, c)| !(c.is_alphanumeric() || *c == '_'))
        .map_or(line.len(), |(i, _)| i);
    if key_end == 0 {
        return None;
    }
    let key = line[..key_end].to_lowercase();
    let rest = &line[key_end..];
    // `\s*=\s*` を先に試す
    let t = rest.trim_start();
    if let Some(after) = t.strip_prefix('=') {
        let v = after.trim_start();
        if !v.is_empty() {
            return Some((key, v));
        }
    }
    // `\s+`
    let v = rest.trim_start();
    if v.len() < rest.len() && !v.is_empty() {
        return Some((key, v));
    }
    None
}

/// Python の `shlex.split` (posix) 相当。閉じていない引用符は None。
fn shlex_split(s: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            c if c.is_whitespace() => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            '\\' => {
                cur.push(it.next()?);
                in_word = true;
            }
            '\'' => {
                in_word = true;
                loop {
                    match it.next()? {
                        '\'' => break,
                        ch => cur.push(ch),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match it.next()? {
                        '"' => break,
                        '\\' => {
                            let n = it.next()?;
                            if n != '"' && n != '\\' {
                                cur.push('\\');
                            }
                            cur.push(n);
                        }
                        ch => cur.push(ch),
                    }
                }
            }
            c => {
                cur.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        out.push(cur);
    }
    Some(out)
}

fn parse_match(value: &str) -> Result<Vec<MatchCond>, SshConfigError> {
    let mut tokens =
        shlex_split(value).ok_or_else(|| read_err(format!("Unparsable host {value}")))?;
    tokens.reverse();
    let mut conds = Vec::new();
    while let Some(t) = tokens.pop() {
        let (negate, kind) = match t.strip_prefix('!') {
            Some(k) => (true, k.to_owned()),
            None => (false, t),
        };
        if matches!(kind.as_str(), "all" | "canonical" | "final") {
            conds.push(MatchCond {
                kind,
                param: None,
                negate,
            });
            continue;
        }
        let param = tokens
            .pop()
            .ok_or_else(|| read_err(format!("Missing parameter to Match '{kind}' keyword")))?;
        conds.push(MatchCond {
            kind,
            param: Some(param),
            negate,
        });
    }
    if conds.iter().any(|c| c.kind == "all") {
        let ok: Vec<&str> = conds
            .iter()
            .map(|c| c.kind.as_str())
            .filter(|k| matches!(*k, "all" | "canonical"))
            .collect();
        if ok.len() != conds.len() {
            return Err(read_err(
                "Match does not allow 'all' mixed with anything but 'canonical'",
            ));
        }
        let all = ok.iter().position(|k| *k == "all");
        let canon = ok.iter().position(|k| *k == "canonical");
        if let (Some(a), Some(c)) = (all, canon)
            && c > a
        {
            return Err(read_err("Match does not allow 'all' before 'canonical'"));
        }
    }
    Ok(conds)
}

impl SshConfig {
    /// 設定の文章を解析する (Linux と同じ、大文字小文字を区別する照合)。
    pub fn parse(text: &str) -> Result<SshConfig, SshConfigError> {
        let mut blocks = Vec::new();
        // 最初の、どの Host にも入らない部分は `Host *` と同じ。
        let mut cur = Block {
            hosts: vec!["*".to_owned()],
            ..Block::default()
        };
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = split_setting(line) else {
                return Err(read_err(format!("Unparsable line {line}")));
            };
            if key == "host" || key == "match" {
                blocks.push(std::mem::take(&mut cur));
                if key == "host" {
                    cur.hosts = shlex_split(value)
                        .ok_or_else(|| read_err(format!("Unparsable host {value}")))?;
                } else {
                    cur.matches = parse_match(value)?;
                }
            } else if key == "proxycommand" && value.to_lowercase() == "none" {
                cur.values.push((key, None));
            } else {
                let mut v = value;
                if v.starts_with('"') && v.ends_with('"') {
                    // 長さ 1 の `"` は空になる (Python の `value[1:-1]`)
                    v = if v.len() >= 2 { &v[1..v.len() - 1] } else { "" };
                }
                match key.as_str() {
                    "identityfile" => cur.identity_files.push(v.to_owned()),
                    "localforward" | "remoteforward" => {}
                    _ => {
                        if !cur.values.iter().any(|(k, _)| *k == key) {
                            cur.values.push((key, Some(v.to_owned())));
                        }
                    }
                }
            }
        }
        blocks.push(cur);
        Ok(SshConfig {
            blocks,
            case_insensitive: false,
        })
    }

    /// `parse` に、OS ごとの照合 (Windows は大文字小文字を区別しない) を足したもの。
    pub fn parse_for(text: &str, os: Os) -> Result<SshConfig, SshConfigError> {
        let mut c = SshConfig::parse(text)?;
        c.case_insensitive = os == Os::Windows;
        Ok(c)
    }

    /// `~/.ssh/config` を読む。無ければ空の設定。
    /// 読めない、または解析できないときは `Read` (`~/.ssh/config を読めません: ...`)。
    pub fn load(os: Os, env: &Env) -> Result<SshConfig, SshConfigError> {
        let path = osdep::ssh_dir(os, env).join("config");
        if !path.exists() {
            return Ok(SshConfig {
                case_insensitive: os == Os::Windows,
                ..SshConfig::default()
            });
        }
        let bytes = std::fs::read(&path).map_err(|e| read_err(e.to_string()))?;
        let text = String::from_utf8(bytes)
            .map_err(|e| read_err(format!("invalid UTF-8: {}", e.utf8_error())))?;
        SshConfig::parse_for(&text, os)
    }

    fn pattern_matches(&self, patterns: &[String], target: &str) -> bool {
        let mut matched = false;
        for p in patterns {
            if let Some(neg) = p.strip_prefix('!') {
                if fnmatch(target, neg, self.case_insensitive) {
                    return false;
                }
            } else if fnmatch(target, p, self.case_insensitive) {
                matched = true;
            }
        }
        matched
    }

    fn does_match(
        &self,
        conds: &[MatchCond],
        target: &str,
        final_pass: bool,
        opts: &HostSettings,
        local_user: &str,
    ) -> bool {
        if conds.is_empty() {
            return false;
        }
        for c in conds {
            let param = c.param.as_deref().unwrap_or("");
            let list: Vec<String> = param.split(',').map(str::to_owned).collect();
            let passed = match c.kind.as_str() {
                // 名前解決をしないので、canonical の再検索は起きない。
                "canonical" => {
                    if c.negate {
                        continue;
                    }
                    return false;
                }
                "final" => final_pass,
                "all" => return true,
                "host" => {
                    let h = opts
                        .get("hostname")
                        .filter(|s| !s.is_empty())
                        .unwrap_or(target);
                    self.pattern_matches(&list, h)
                }
                "originalhost" => self.pattern_matches(&list, target),
                "user" => {
                    let u = opts
                        .get("user")
                        .filter(|s| !s.is_empty())
                        .unwrap_or(local_user);
                    self.pattern_matches(&list, u)
                }
                "localuser" => self.pattern_matches(&list, local_user),
                // exec と、知らない条件は、実行も推測もせずに外す。
                _ => return false,
            };
            if passed == c.negate {
                return false;
            }
        }
        true
    }

    fn apply(&self, alias: &str, final_pass: bool, opts: &mut HostSettings, local_user: &str) {
        for b in &self.blocks {
            let hit = self.pattern_matches(&b.hosts, alias)
                || self.does_match(&b.matches, alias, final_pass, opts, local_user);
            if !hit {
                continue;
            }
            for (k, v) in &b.values {
                opts.values.entry(k.clone()).or_insert_with(|| v.clone());
            }
            if !b.identity_files.is_empty() {
                match &mut opts.identity_files {
                    None => opts.identity_files = Some(b.identity_files.clone()),
                    Some(cur) => {
                        for x in &b.identity_files {
                            if !cur.contains(x) {
                                cur.push(x.clone());
                            }
                        }
                    }
                }
            }
        }
    }

    /// 別名 (接続先に書かれたホスト名) の設定を、paramiko の `lookup` と同じ規則で求める。
    /// `HostName` が無ければ別名になる。トークンを展開する。
    pub fn lookup(&self, alias: &str, env: &Env) -> HostSettings {
        let local_user = osdep::local_user(env).unwrap_or_default();
        let mut opts = HostSettings::default();
        self.apply(alias, false, &mut opts, &local_user);
        opts.values
            .entry("hostname".to_owned())
            .or_insert_with(|| Some(alias.to_owned()));
        self.apply(alias, true, &mut opts, &local_user);
        expand_tokens(&mut opts, alias, env, &local_user);
        opts
    }

    /// `Host` の別名 (ワイルドカードと否定を含むものを除く、定義順)。
    /// paramiko の解析とは別に、元の版 `config_hosts` の行ごとの走査と同じ。
    pub fn hosts(text: &str) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for line in text.lines() {
            let l = line.trim_start();
            let Some(head) = l.get(..4) else { continue };
            if !head.eq_ignore_ascii_case("host") {
                continue;
            }
            let rest = &l[4..];
            // `\s*=\s*` または `\s+` のあと 1 文字以上
            let t = rest.trim_start();
            let body = match t.strip_prefix('=') {
                Some(a) if !a.trim_start().is_empty() => a.trim_start(),
                _ if t.len() < rest.len() && !t.is_empty() => t,
                _ => continue,
            };
            let body = body.split('#').next().unwrap_or("");
            for n in body.split_whitespace() {
                let n = n.trim_matches('"');
                if !n.is_empty() && !n.contains(['*', '?', '!']) && !names.iter().any(|x| x == n) {
                    names.push(n.to_owned());
                }
            }
        }
        names
    }

    /// `~/.ssh/config` の `Host` の別名 (`hosts` をファイルから)。無ければ空。
    pub fn config_hosts(os: Os, env: &Env) -> Result<Vec<String>, SshConfigError> {
        let path = osdep::ssh_dir(os, env).join("config");
        match std::fs::read(&path) {
            Ok(b) => Ok(SshConfig::hosts(&String::from_utf8_lossy(&b))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(read_err(e.to_string())),
        }
    }
}

fn expand_tokens(opts: &mut HostSettings, alias: &str, env: &Env, local_user: &str) {
    let home = env.home.to_string_lossy().into_owned();
    // HostName は %h だけ (%h は別名)。
    if let Some(Some(h)) = opts.values.get_mut("hostname") {
        *h = h.replace("%h", alias);
    }
    let hostname = opts.get("hostname").unwrap_or(alias).to_owned();
    let port = opts
        .values
        .get("port")
        .and_then(|v| v.clone())
        .unwrap_or_else(|| DEFAULT_PORT.to_string());
    let remote_user = opts
        .values
        .get("user")
        .and_then(|v| v.clone())
        .unwrap_or_else(|| local_user.to_owned());
    let sub = |s: &str, tokens: &[(&str, &str)]| {
        let mut out = s.to_owned();
        for (k, v) in tokens {
            out = out.replace(k, v);
        }
        out
    };
    if let Some(ids) = &mut opts.identity_files {
        let t = [
            ("%d", home.as_str()),
            ("%h", hostname.as_str()),
            ("%u", local_user),
            ("%r", remote_user.as_str()),
        ];
        for x in ids.iter_mut() {
            *x = expand_identity(x, &t, &home);
        }
    }
    if let Some(Some(pj)) = opts.values.get_mut("proxyjump") {
        let t = [
            ("%h", hostname.as_str()),
            ("%p", port.as_str()),
            ("%r", remote_user.as_str()),
        ];
        *pj = sub(pj, &t);
    }
}

/// IdentityFile のトークンを 1 回の走査で展開する。置換した結果の中は、もう一度は展開しない
/// (Windows の短い名前 `C:\Users\RUNNER~1\...` のように、home の中に `~` や `%` があっても壊れない)。
/// `~` は先頭で、直後が `/`、`\`、または文字列の終わりのときだけホームにする。
fn expand_identity(s: &str, tokens: &[(&str, &str)], home: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    if let Some(after) = rest.strip_prefix('~')
        && (after.is_empty() || after.starts_with(['/', '\\']))
    {
        out.push_str(home);
        rest = after;
    }
    'outer: while !rest.is_empty() {
        for (k, v) in tokens {
            if let Some(after) = rest.strip_prefix(k) {
                out.push_str(v);
                rest = after;
                continue 'outer;
            }
        }
        let c = rest.chars().next().unwrap_or_default();
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

// ---- fnmatch ----

fn fnmatch(name: &str, pat: &str, case_insensitive: bool) -> bool {
    let (n, p): (Vec<char>, Vec<char>) = if case_insensitive {
        (
            name.to_lowercase().chars().collect(),
            pat.to_lowercase().chars().collect(),
        )
    } else {
        (name.chars().collect(), pat.chars().collect())
    };
    fn go(n: &[char], p: &[char]) -> bool {
        let Some(&pc) = p.first() else {
            return n.is_empty();
        };
        match pc {
            '*' => {
                let mut rest = p;
                while rest.first() == Some(&'*') {
                    rest = &rest[1..];
                }
                (0..=n.len()).any(|i| go(&n[i..], rest))
            }
            '?' => !n.is_empty() && go(&n[1..], &p[1..]),
            '[' => {
                // Python の fnmatch.translate と同じ読み方。閉じが無ければ `[` そのもの。
                let mut j = 1;
                if p.get(j) == Some(&'!') {
                    j += 1;
                }
                if p.get(j) == Some(&']') {
                    j += 1;
                }
                while j < p.len() && p[j] != ']' {
                    j += 1;
                }
                if j >= p.len() {
                    return n.first() == Some(&'[') && go(&n[1..], &p[1..]);
                }
                let mut set = &p[1..j];
                let neg = set.first() == Some(&'!');
                if neg {
                    set = &set[1..];
                }
                let Some(&c) = n.first() else { return false };
                let mut hit = false;
                let mut i = 0;
                while i < set.len() {
                    if i + 2 < set.len() && set[i + 1] == '-' {
                        if set[i] <= c && c <= set[i + 2] {
                            hit = true;
                        }
                        i += 3;
                    } else {
                        if set[i] == c {
                            hit = true;
                        }
                        i += 1;
                    }
                }
                hit != neg && go(&n[1..], &p[j + 1..])
            }
            c => n.first() == Some(&c) && go(&n[1..], &p[1..]),
        }
    }
    go(&n, &p)
}

// ---- ProxyJump の 1 段 ----

/// ProxyJump の 1 つ分 `[ssh://][user@]host[:port]`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hop {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
}

/// Python の `int()` が受ける形 (前後の空白と符号) の一部。範囲外は None。
fn parse_port(s: &str) -> Option<u16> {
    let t = s.trim();
    let t = t.strip_prefix('+').unwrap_or(t);
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse().ok()
}

/// `[ssh://][user@]host[:port]` を解く。IPv6 は `[::1]:22`。
/// 不正なら `ProxyJump の指定が不正です: {spec}`。
pub fn parse_hop(spec: &str) -> Result<Hop, SshConfigError> {
    let bad = || SshConfigError::BadHop(spec.to_owned());
    let mut s = spec.trim();
    if let Some(r) = s.strip_prefix("ssh://") {
        s = r;
    }
    let mut user = None;
    if let Some(i) = s.rfind('@') {
        user = Some(s[..i].to_owned());
        s = &s[i + 1..];
    }
    let mut port = None;
    let host;
    if let Some(inner) = s.strip_prefix('[') {
        let end = inner.find(']').ok_or_else(bad)?;
        host = &inner[..end];
        let rest = &inner[end + 1..];
        if let Some(p) = rest.strip_prefix(':') {
            port = Some(parse_port(p).ok_or_else(bad)?);
        } else if !rest.is_empty() {
            return Err(bad());
        }
    } else if s.matches(':').count() == 1 {
        let (h, p) = s.split_once(':').unwrap();
        host = h;
        port = Some(parse_port(p).ok_or_else(bad)?);
    } else {
        host = s;
    }
    if host.is_empty() {
        return Err(bad());
    }
    Ok(Hop {
        user,
        host: host.to_owned(),
        port,
    })
}

// ---- 接続先の解決 ----

/// 接続先を config で解いた結果 (元の `_Target`)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTarget {
    /// 指定されたホスト名 (config の別名)。
    pub alias: String,
    /// 実際に接続するホスト (HostName。無ければ別名)。
    pub host: String,
    pub user: String,
    pub port: u16,
    /// `IdentityFile` (`~` 展開済み)。
    pub identity_files: Vec<PathBuf>,
    /// `ProxyJump` の各段の、解く前の文字列 (`none` と空は除く)。`parse_hop` で解く。
    /// 元の版と同じ順序のエラーにするため、解くのは呼び出し側が段ごとに行う。
    pub proxy_jump: Vec<String>,
}

impl ResolvedTarget {
    /// `proxy_jump` をすべて `parse_hop` で解く。
    pub fn hops(&self) -> Result<Vec<Hop>, SshConfigError> {
        self.proxy_jump.iter().map(|s| parse_hop(s)).collect()
    }
}

/// 元の `_resolve_target`。ユーザーは `user` > config の User > ローカルのユーザー名、
/// ポートは `port` > config の Port > 22 (0 と空は指定なし扱い)。
/// ProxyCommand (`none` 以外) は `ProxyCommandUnsupported`、Port が整数でなければ `BadPort`。
pub fn resolve(
    cfg: &SshConfig,
    host: &str,
    user: Option<&str>,
    port: Option<u16>,
    env: &Env,
) -> Result<ResolvedTarget, SshConfigError> {
    let c = cfg.lookup(host, env);
    if let Some(pc) = c.get("proxycommand")
        && pc.trim().to_lowercase() != "none"
    {
        return Err(SshConfigError::ProxyCommandUnsupported(host.to_owned()));
    }
    let cfg_port = match c.get("port").filter(|s| !s.is_empty()) {
        Some(p) => parse_port(p).ok_or_else(|| SshConfigError::BadPort(host.to_owned()))?,
        None => DEFAULT_PORT,
    };
    let pj = c.get("proxyjump").filter(|s| !s.is_empty());
    let proxy_jump = match pj {
        Some(pj) if pj.trim().to_lowercase() != "none" => pj
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    };
    let user = user
        .filter(|u| !u.is_empty())
        .map(str::to_owned)
        .or_else(|| c.get("user").filter(|u| !u.is_empty()).map(str::to_owned))
        .or_else(|| osdep::local_user(env))
        .unwrap_or_default();
    Ok(ResolvedTarget {
        alias: host.to_owned(),
        host: c.get("hostname").unwrap_or(host).to_owned(),
        user,
        port: port.filter(|p| *p != 0).unwrap_or(cfg_port),
        identity_files: c.identity_files().iter().map(PathBuf::from).collect(),
        proxy_jump,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> Env {
        Env::new("/home/me")
            .with("USER", "localuser")
            .with("LOGNAME", "")
    }

    fn cfg(text: &str) -> SshConfig {
        SshConfig::parse(text).unwrap()
    }

    // ---- config (test_remote.py の config) ----
    #[test]
    fn config_hosts_order_and_wildcards() {
        let t = "Host *\n  ServerAliveInterval 5\nHost alias1 alias2\n  HostName 127.0.0.1\n  Port 1\n  User wrong\nHost other\n  HostName example.invalid\n";
        assert_eq!(SshConfig::hosts(t), ["alias1", "alias2", "other"]);
    }

    #[test]
    fn config_hosts_filters_comments_quotes_dups_and_patterns() {
        let t = "host = a \"b\" # c d\nHOST  a x*y !z ?q\n  Hostname foo\nHost\n\tHost=w\n";
        assert_eq!(SshConfig::hosts(t), ["a", "b", "w"]);
        assert!(SshConfig::hosts("").is_empty());
    }

    #[test]
    fn lookup_user_port_and_first_value_wins() {
        let c = cfg(
            "Host alias1 alias2\n  HostName 127.0.0.1\n  Port 1\n  User wrong\nHost *\n  Port 9\n  ServerAliveInterval 5\n",
        );
        let s = c.lookup("alias1", &env());
        assert_eq!(s.get("hostname"), Some("127.0.0.1"));
        assert_eq!(s.get("port"), Some("1"));
        assert_eq!(s.get("serveraliveinterval"), Some("5"));
        let o = c.lookup("other", &env());
        assert_eq!(o.get("hostname"), Some("other"));
        assert_eq!(o.get("port"), Some("9"));
    }

    #[test]
    fn explicit_user_and_port_win_over_config() {
        let c = cfg("Host alias1\n  HostName 127.0.0.1\n  Port 1\n  User wrong\n");
        let t = resolve(&c, "alias1", Some("tester"), Some(2222), &env()).unwrap();
        assert_eq!(
            (t.user.as_str(), t.port, t.host.as_str()),
            ("tester", 2222, "127.0.0.1")
        );
        let t = resolve(&c, "alias1", None, None, &env()).unwrap();
        assert_eq!((t.user.as_str(), t.port), ("wrong", 1));
    }

    #[test]
    fn missing_config_uses_host_directly() {
        let t = resolve(&SshConfig::default(), "h.example", None, None, &env()).unwrap();
        assert_eq!(t.host, "h.example");
        assert_eq!(t.user, "localuser");
        assert_eq!(t.port, 22);
        assert!(t.identity_files.is_empty() && t.proxy_jump.is_empty());
    }

    #[test]
    fn load_missing_and_present_and_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        let e = Env::new(dir.path());
        let c = SshConfig::load(Os::Linux, &e).unwrap();
        assert_eq!(c.lookup("x", &e).get("hostname"), Some("x"));
        assert!(SshConfig::config_hosts(Os::Linux, &e).unwrap().is_empty());
        std::fs::create_dir(dir.path().join(".ssh")).unwrap();
        std::fs::write(dir.path().join(".ssh/config"), "Host a\n  User u\n").unwrap();
        let c = SshConfig::load(Os::Linux, &e).unwrap();
        assert_eq!(c.lookup("a", &e).get("user"), Some("u"));
        assert_eq!(SshConfig::config_hosts(Os::Linux, &e).unwrap(), ["a"]);
        std::fs::write(dir.path().join(".ssh/config"), "Host a\n  User\n").unwrap();
        let err = SshConfig::load(Os::Linux, &e).unwrap_err();
        assert_eq!(
            err.to_string(),
            "~/.ssh/config を読めません: Unparsable line User"
        );
        std::fs::write(dir.path().join(".ssh/config"), [0xff, 0xfe]).unwrap();
        let err = SshConfig::load(Os::Linux, &e).unwrap_err();
        assert!(err.to_string().starts_with("~/.ssh/config を読めません: "));
        // ディレクトリは読めない
        std::fs::remove_file(dir.path().join(".ssh/config")).unwrap();
        std::fs::create_dir(dir.path().join(".ssh/config")).unwrap();
        assert!(matches!(
            SshConfig::load(Os::Linux, &e),
            Err(SshConfigError::Read(_))
        ));
        assert!(matches!(
            SshConfig::config_hosts(Os::Linux, &e),
            Err(SshConfigError::Read(_))
        ));
    }

    #[test]
    fn syntax_variants() {
        let c = cfg(
            "# c\n\nHOST=a\n  port=2200\n\tUser   \"quoted\"\nIdentityFile\t~/k1\nidentityfile \"~/k 2\"\nIdentityFile ~/k1\n",
        );
        let s = c.lookup("a", &env());
        assert_eq!(s.get("port"), Some("2200"));
        assert_eq!(s.get("user"), Some("quoted"));
        assert_eq!(
            s.identity_files(),
            ["/home/me/k1", "/home/me/k 2", "/home/me/k1"]
        );
        // Host 以前の行は全ホストに効く
        let c = cfg("User g\nHost a\n  User x\n");
        assert_eq!(c.lookup("a", &env()).get("user"), Some("g"));
    }

    #[test]
    fn identity_files_accumulate_across_blocks_without_duplicates() {
        let c = cfg("Host a\n IdentityFile k1\nHost *\n IdentityFile k2\n IdentityFile k1\n");
        assert_eq!(c.lookup("a", &env()).identity_files(), ["k1", "k2"]);
        assert_eq!(c.lookup("b", &env()).identity_files(), ["k2", "k1"]);
    }

    #[test]
    fn host_patterns_and_negation() {
        let c = cfg(
            "Host *.example.com !secret.example.com\n User p\nHost web?\n User w\nHost [ab]x [!a]y\n User c\n",
        );
        let u = |h| c.lookup(h, &env()).get("user").map(str::to_owned);
        assert_eq!(u("a.example.com").as_deref(), Some("p"));
        assert_eq!(u("secret.example.com"), None);
        assert_eq!(u("web1").as_deref(), Some("w"));
        assert_eq!(u("web12"), None);
        assert_eq!(u("bx").as_deref(), Some("c"));
        assert_eq!(u("by").as_deref(), Some("c"));
        assert_eq!(u("ay"), None);
        assert_eq!(u("cx"), None);
    }

    #[test]
    fn quoted_host_patterns() {
        let c = cfg("Host \"a b\" c\n User q\n");
        assert_eq!(c.lookup("a b", &env()).get("user"), Some("q"));
        assert_eq!(c.lookup("c", &env()).get("user"), Some("q"));
        assert!(SshConfig::parse("Host \"a\n").is_err());
    }

    #[test]
    fn tokens_are_expanded() {
        let c = cfg(
            "Host web\n HostName %h.example.com\n User u\n Port 2200\n IdentityFile ~/.ssh/%h_%r_%u\n IdentityFile %d/x\n ProxyJump j@%h:%p,%r@b\n",
        );
        let s = c.lookup("web", &env());
        assert_eq!(s.get("hostname"), Some("web.example.com"));
        assert_eq!(
            s.identity_files(),
            ["/home/me/.ssh/web.example.com_u_localuser", "/home/me/x"]
        );
        assert_eq!(s.get("proxyjump"), Some("j@web.example.com:2200,u@b"));
    }

    #[test]
    fn identity_tilde_only_leading_and_no_reexpansion() {
        let c = cfg(
            "Host a\n IdentityFile C:\\Users\\RUNNER~1\\k\n IdentityFile ~\n IdentityFile ~/a~b\n IdentityFile ~x/k\n",
        );
        let s = c.lookup("a", &env());
        assert_eq!(
            s.identity_files(),
            ["C:\\Users\\RUNNER~1\\k", "/home/me", "/home/me/a~b", "~x/k"]
        );
        let mut e = env();
        e.home = PathBuf::from("/h/R~1/%h");
        let c = cfg("Host a\n IdentityFile %d/k\n IdentityFile ~/k\n");
        assert_eq!(
            c.lookup("a", &e).identity_files(),
            ["/h/R~1/%h/k", "/h/R~1/%h/k"]
        );
    }

    #[test]
    fn identity_files_in_target() {
        let c = cfg("Host a\n IdentityFile ~/.ssh/id_x\n");
        let t = resolve(&c, "a", None, None, &env()).unwrap();
        assert_eq!(t.identity_files, [PathBuf::from("/home/me/.ssh/id_x")]);
    }

    #[test]
    fn invalid_port_is_an_error() {
        for p in ["abc", "-1", "70000", "1.5"] {
            let c = cfg(&format!("Host h\n Port {p}\n"));
            let e = resolve(&c, "h", None, None, &env()).unwrap_err();
            assert_eq!(e.to_string(), "~/.ssh/config の Port が不正です: h");
        }
        // 明示のポートがあっても config の Port の誤りは検出する (元の版と同じ)
        let c = cfg("Host h\n Port x\n");
        assert!(resolve(&c, "h", None, Some(22), &env()).is_err());
    }

    // ---- ProxyCommand ----
    #[test]
    fn proxy_command_unsupported_and_none() {
        let c = cfg("Host test\n  HostName 127.0.0.1\n  ProxyCommand ssh -W %h:%p bastion\n");
        let e = resolve(&c, "test", None, None, &env()).unwrap_err();
        assert_eq!(e, SshConfigError::ProxyCommandUnsupported("test".into()));
        assert_eq!(
            e.to_string(),
            "ProxyCommand には対応していません (ProxyJump を使ってください): test"
        );
        // none は無いのと同じ (後ろの値も隠す)
        let c =
            cfg("Host test\n  HostName 127.0.0.1\n  ProxyCommand NONE\nHost *\n  ProxyCommand x\n");
        let t = resolve(&c, "test", None, None, &env()).unwrap();
        assert_eq!(t.host, "127.0.0.1");
        // ProxyJump の段の ProxyCommand は、その段を解くときに分かる
        let c = cfg("Host test\n  ProxyJump hop\nHost hop\n  ProxyCommand x\n");
        let t = resolve(&c, "test", None, None, &env()).unwrap();
        assert_eq!(t.proxy_jump, ["hop"]);
        let hop = parse_hop(&t.proxy_jump[0]).unwrap();
        assert_eq!(
            resolve(&c, &hop.host, hop.user.as_deref(), hop.port, &env()).unwrap_err(),
            SshConfigError::ProxyCommandUnsupported("hop".into())
        );
    }

    // ---- ProxyJump ----
    #[test]
    fn proxy_jump_values() {
        let c = cfg(
            "Host a\n ProxyJump u@h1:22, h2 ,,[::1]:2200\nHost b\n ProxyJump none\nHost c\n ProxyJump NONE\n",
        );
        let t = resolve(&c, "a", None, None, &env()).unwrap();
        assert_eq!(t.proxy_jump, ["u@h1:22", "h2", "[::1]:2200"]);
        let hops = t.hops().unwrap();
        assert_eq!(hops[2].host, "::1");
        assert!(
            resolve(&c, "b", None, None, &env())
                .unwrap()
                .proxy_jump
                .is_empty()
        );
        assert!(
            resolve(&c, "c", None, None, &env())
                .unwrap()
                .proxy_jump
                .is_empty()
        );
        let c = cfg("Host a\n ProxyJump [bad\n");
        let t = resolve(&c, "a", None, None, &env()).unwrap();
        assert_eq!(
            t.hops().unwrap_err().to_string(),
            "ProxyJump の指定が不正です: [bad"
        );
    }

    // ---- Match ----
    #[test]
    fn match_blocks() {
        let c = cfg(
            "Match host web*\n User m\nMatch originalhost x !user zed\n Port 7\nMatch exec \"true\"\n User e\nMatch all\n IdentityFile k\nHost *\n User star\n",
        );
        let s = c.lookup("web1", &env());
        assert_eq!(s.get("user"), Some("m"));
        assert_eq!(s.identity_files(), ["k"]);
        // 条件に合わない Match は飛ばす。exec のブロックは効かない
        let s = c.lookup("x", &env());
        assert_eq!(s.get("port"), Some("7"));
        assert_eq!(s.get("user"), Some("star"));
        assert!(SshConfig::parse("Match host\n").is_err());
        assert!(SshConfig::parse("Match all host a\n").is_err());
        assert!(SshConfig::parse("Match all canonical\n").is_err());
        assert!(SshConfig::parse("Match canonical all\n").is_ok());
    }

    #[test]
    fn match_final_and_local_user() {
        let c = cfg("Match final\n Port 99\nMatch localuser localuser\n User lu\n");
        let s = c.lookup("h", &env());
        assert_eq!(s.get("port"), Some("99"));
        assert_eq!(s.get("user"), Some("lu"));
    }

    #[test]
    fn include_is_ignored() {
        let c = cfg("Include other\nHost a\n User u\n");
        assert_eq!(c.lookup("a", &env()).get("user"), Some("u"));
    }

    #[test]
    fn windows_matching_is_case_insensitive() {
        let t = "Host Foo\n User u\n";
        let w = SshConfig::parse_for(t, Os::Windows).unwrap();
        let l = SshConfig::parse_for(t, Os::Linux).unwrap();
        assert_eq!(w.lookup("foo", &env()).get("user"), Some("u"));
        assert_eq!(l.lookup("foo", &env()).get("user"), None);
    }

    #[test]
    fn local_user_order() {
        let e = Env::new("/h").with("USERNAME", "w").with("USER", "u");
        assert_eq!(osdep::local_user(&e).as_deref(), Some("u"));
        let e = Env::new("/h").with("LOGNAME", "l").with("USER", "u");
        assert_eq!(osdep::local_user(&e).as_deref(), Some("l"));
        assert_eq!(osdep::local_user(&Env::new("/h")), None);
    }

    // ---- _parse_hop ----
    #[test]
    fn parse_hop_invalid() {
        for spec in [
            "[fe80::1",
            "[fe80::1:22",
            "u@[::1",
            "[]",
            "[]:22",
            "[::1]x",
            "u@",
            "",
        ] {
            let e = parse_hop(spec).unwrap_err();
            assert_eq!(e.to_string(), format!("ProxyJump の指定が不正です: {spec}"));
        }
        for spec in ["h:", "h:x", "h:99999", "h:-1"] {
            assert!(parse_hop(spec).is_err(), "{spec}");
        }
    }

    #[test]
    fn parse_hop_valid() {
        let h = |u: Option<&str>, host: &str, p: Option<u16>| Hop {
            user: u.map(str::to_owned),
            host: host.to_owned(),
            port: p,
        };
        assert_eq!(parse_hop("[fe80::1]").unwrap(), h(None, "fe80::1", None));
        assert_eq!(
            parse_hop("ssh://u@[::1]:2200").unwrap(),
            h(Some("u"), "::1", Some(2200))
        );
        assert_eq!(
            parse_hop("u@host:22").unwrap(),
            h(Some("u"), "host", Some(22))
        );
        assert_eq!(parse_hop("host").unwrap(), h(None, "host", None));
        assert_eq!(
            parse_hop(" a@b@host ").unwrap(),
            h(Some("a@b"), "host", None)
        );
        // コロンが 2 つ以上でかっこが無いときは、全体がホスト (Python と同じ)
        assert_eq!(parse_hop("fe80::1").unwrap(), h(None, "fe80::1", None));
    }
}
