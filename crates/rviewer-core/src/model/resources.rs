//! リソース一覧 (左のツリー) のモデル。
//!
//! 行の id は `r:<リソース id>` (リソース)、`b:<リソース id>:<ブランチ名>` (git のブランチ)、
//! 読み込み前の目印は `r:<リソース id>` + [`DUMMY`]。ブランチ名は `:` を含みうるので、
//! リソース id (16 進) の後の最初の `:` で分ける。
//!
//! 選択に対する動き (右の表示を切り替える、ブランチを読むなど) は `app` が行う。ここは
//! 行の組み立てと、ブランチの行の差分更新 (#16)、取得の通し番号 (古い結果を捨てる) を持つ。

use std::collections::{HashMap, HashSet};

use crate::config::{Config, Resource, ResourceType};
use crate::gitrepo;
use crate::osdep::{Env, Os};

use super::mcp::McpStatus;
use super::tree::{Icon, Node, Tree};

/// 読み込み前の目印の行の id の末尾。
pub const DUMMY: &str = "\u{1f}dummy";

/// リソースの行の id。
pub fn res_iid(rid: &str) -> String {
    format!("r:{rid}")
}

/// ブランチの行の id。
pub fn branch_iid(rid: &str, branch: &str) -> String {
    format!("b:{rid}:{branch}")
}

/// 行の id の読み取り。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResId<'a> {
    Resource(&'a str),
    Branch(&'a str, &'a str),
    Dummy(&'a str),
}

pub fn parse_iid(iid: &str) -> Option<ResId<'_>> {
    if let Some(rest) = iid.strip_prefix("r:") {
        return Some(match rest.strip_suffix(DUMMY) {
            Some(rid) => ResId::Dummy(rid),
            None => ResId::Resource(rest),
        });
    }
    let (rid, branch) = iid.strip_prefix("b:")?.split_once(':')?;
    Some(ResId::Branch(rid, branch))
}

impl ResId<'_> {
    /// どの行でも、その行が属するリソースの id。
    pub fn rid(&self) -> &str {
        match self {
            ResId::Resource(r) | ResId::Branch(r, _) | ResId::Dummy(r) => r,
        }
    }
}

fn kind_label(kind: ResourceType) -> &'static str {
    match kind {
        ResourceType::Local => "ローカル",
        ResourceType::Ssh => "SSH",
        ResourceType::Git => "",
        ResourceType::Mcp => "MCP",
    }
}

/// 追加・編集ダイアログの表示名の自動の決め方 (xviewer の `dialogs.default_name`)。
///
/// - local: `~` を展開して正規化したパスの最後の部分 (無ければパスそのもの)。
/// - ssh: `ホスト:最後のフォルダ名` (パスが空か `/` と `~` だけなら `~`)。
/// - git: URL の最後の部分 (`.git` を除く)。
/// - mcp: `MCP (ローカル)` か `MCP (接続先)`。
pub fn default_name(res: &Resource, os: Os, env: &Env) -> String {
    match res.kind {
        ResourceType::Local => {
            let p = normpath(&expand_user(&res.path, env), os);
            let base = basename(&p, os);
            if base.is_empty() { p } else { base }
        }
        ResourceType::Ssh => {
            let tail = if res.path.trim_matches(['/', '~']).is_empty() {
                "~"
            } else {
                res.path
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or("")
            };
            format!("{}:{}", res.host, tail)
        }
        ResourceType::Git => gitrepo::repo_name(&res.url),
        // 名前が空のときの表示と同じ
        ResourceType::Mcp => Resource {
            name: String::new(),
            ..res.clone()
        }
        .display_name(),
    }
}

pub(super) fn expand_user(p: &str, env: &Env) -> String {
    let home = env.home.to_string_lossy();
    if p == "~" {
        home.into_owned()
    } else if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        format!("{}/{rest}", home.trim_end_matches(['/', '\\']))
    } else {
        p.to_owned()
    }
}

fn is_sep(c: char, os: Os) -> bool {
    c == '/' || (os == Os::Windows && c == '\\')
}

/// Python の `os.path.normpath` 相当 (字面だけ。`..` は戻す)。
fn normpath(p: &str, os: Os) -> String {
    if p.is_empty() {
        return ".".to_owned();
    }
    let sep = if os == Os::Windows { '\\' } else { '/' };
    // ドライブ (`C:`) と先頭の区切り。
    let (drive, rest) = match p.as_bytes() {
        [d, b':', ..] if os == Os::Windows && d.is_ascii_alphabetic() => p.split_at(2),
        _ => ("", p),
    };
    let rooted = rest.starts_with(|c| is_sep(c, os));
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split(|c| is_sep(c, os)) {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|l| *l != "..") {
                    parts.pop();
                } else if !rooted {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let body = parts.join(&sep.to_string());
    let mut out = String::from(drive);
    if rooted {
        out.push(sep);
    }
    out.push_str(&body);
    if out.is_empty() { ".".to_owned() } else { out }
}

fn basename(p: &str, os: Os) -> String {
    p.rsplit(|c| is_sep(c, os)).next().unwrap_or("").to_owned()
}

/// リソース一覧。
#[derive(Debug, Default)]
pub struct ResourceList {
    pub tree: Tree,
    /// ブランチ一覧の取得を始めた (または終えた) git リソースの id。
    loaded: HashSet<String>,
    /// リソースごとの取得の通し番号。古い結果で上書きしないため。
    seq: HashMap<String, u64>,
    /// 直前に選んだ行のリソース id。同じ git リソースへ戻ったときに開き直さないため。
    pub sel_rid: Option<String>,
}

impl ResourceList {
    pub fn new() -> Self {
        ResourceList::default()
    }

    /// 設定のリソースから行を作り直す。取得済みの印と直前の選択も忘れる。
    pub fn populate(&mut self, cfg: &Config) {
        self.loaded.clear();
        self.sel_rid = None;
        let nodes =
            cfg.resources
                .iter()
                .map(|r| {
                    let iid = res_iid(&r.id);
                    match r.kind {
                        ResourceType::Git => Node::new(iid.clone(), r.display_name(), Icon::Repo)
                            .secondary(gitrepo::parse_url(&r.url).label())
                            .with_children(vec![Node::dummy(format!("{iid}{DUMMY}"), "...")]),
                        ResourceType::Local => Node::new(iid, r.display_name(), Icon::Folder)
                            .secondary(kind_label(r.kind)),
                        ResourceType::Ssh => Node::new(iid, r.display_name(), Icon::Remote)
                            .secondary(kind_label(r.kind)),
                        ResourceType::Mcp => Node::new(iid, r.display_name(), Icon::Mcp)
                            .secondary(kind_label(r.kind)),
                    }
                })
                .collect();
        self.tree.clear();
        self.tree.set_children(None, nodes);
    }

    /// MCP のリソースの行に、状態を出す。選択と開閉は変えない。
    pub fn set_mcp_status(&mut self, rid: &str, status: McpStatus) {
        if let Some(node) = self.tree.node_mut(&res_iid(rid)) {
            let kind = kind_label(ResourceType::Mcp);
            node.secondary = match status {
                McpStatus::Stopped => kind.to_owned(),
                s => format!("{kind}: {}", s.label()),
            };
        }
    }

    /// 選んでいる行のリソース (ブランチの行ならその親のリソース)。
    pub fn selected_resource<'a>(&self, cfg: &'a Config) -> Option<&'a Resource> {
        let id = parse_iid(self.tree.selected()?)?;
        cfg.get(id.rid())
    }

    pub fn is_loaded(&self, rid: &str) -> bool {
        self.loaded.contains(rid)
    }

    pub fn forget_loaded(&mut self, rid: &str) {
        self.loaded.remove(rid);
    }

    /// ブランチ一覧の取得を始める。通し番号を返す。
    pub fn begin_load(&mut self, rid: &str) -> u64 {
        self.loaded.insert(rid.to_owned());
        let s = self.seq.entry(rid.to_owned()).or_insert(0);
        *s += 1;
        *s
    }

    /// `seq` が今の (一番新しい) 取得か。
    pub fn is_current(&self, rid: &str, seq: u64) -> bool {
        self.seq.get(rid) == Some(&seq)
    }

    /// ブランチの行 (目印の行を除く) があるか。
    pub fn has_branches(&self, rid: &str) -> bool {
        self.tree
            .node(&res_iid(rid))
            .is_some_and(|n| n.children.iter().any(|c| !c.dummy))
    }

    /// git リソースのブランチの行を差分で更新する。
    ///
    /// 同じ名前の行は残して (選択も開閉も動かさない)、増えた行を入れ、消えた行だけ消し、
    /// 並びを `branches` の順に揃える。`keep` は表示中のブランチがリモートから消えていたときの名前で、
    /// 選択を外さないために行を「(リモートにありません)」を付けて末尾に残す。
    /// リソースの行が無ければ何もせず false。
    pub fn set_branches(&mut self, rid: &str, branches: &[String], keep: Option<&str>) -> bool {
        let iid = res_iid(rid);
        let Some(node) = self.tree.node_mut(&iid) else {
            return false;
        };
        let mut old: HashMap<String, Node> = std::mem::take(&mut node.children)
            .into_iter()
            .filter(|c| !c.dummy)
            .map(|c| (c.id.clone(), c))
            .collect();
        let mut children = Vec::with_capacity(branches.len() + 1);
        for b in branches {
            let id = branch_iid(rid, b);
            let mut n = old
                .remove(&id)
                .unwrap_or_else(|| Node::new(id, b.clone(), Icon::Branch));
            n.text = b.clone(); // 「リモートにありません」からの復活
            children.push(n);
        }
        if let Some(k) = keep {
            let id = branch_iid(rid, k);
            let mut n = old
                .remove(&id)
                .unwrap_or_else(|| Node::new(id, "", Icon::Branch));
            n.text = format!("{k} (リモートにありません)");
            children.push(n);
        }
        node.children = children;
        // 選んでいた行が消えたときは外す (Tk と同じ)。
        self.tree.drop_stale_selection();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(path: &str) -> Resource {
        let mut r = Resource::new(ResourceType::Local);
        r.path = path.into();
        r
    }

    #[test]
    fn iid_roundtrip() {
        assert_eq!(parse_iid("r:ab"), Some(ResId::Resource("ab")));
        assert_eq!(
            parse_iid(&branch_iid("ab", "fix:colon/x")),
            Some(ResId::Branch("ab", "fix:colon/x"))
        );
        assert_eq!(parse_iid(&format!("r:ab{DUMMY}")), Some(ResId::Dummy("ab")));
        assert_eq!(parse_iid("x:1"), None);
    }

    #[test]
    fn default_name_local() {
        let env = Env::new("/home/u");
        let n = |p: &str| default_name(&local(p), Os::Linux, &env);
        assert_eq!(n("/a/b/"), "b");
        assert_eq!(n("/a/b/../c"), "c");
        assert_eq!(n("/"), "/");
        assert_eq!(n("~"), "u");
        assert_eq!(n("~/proj/x"), "x");
        assert_eq!(
            default_name(&local("C:\\Users\\me\\docs\\"), Os::Windows, &env),
            "docs"
        );
        assert_eq!(default_name(&local("C:\\"), Os::Windows, &env), "C:\\");
    }

    #[test]
    fn default_name_ssh_and_git() {
        let env = Env::new("/h");
        let mut r = Resource::new(ResourceType::Ssh);
        r.host = "srv".into();
        assert_eq!(default_name(&r, Os::Linux, &env), "srv:~");
        r.path = "/".into();
        assert_eq!(default_name(&r, Os::Linux, &env), "srv:~");
        r.path = "~/".into();
        assert_eq!(default_name(&r, Os::Linux, &env), "srv:~");
        r.path = "/var/log/".into();
        assert_eq!(default_name(&r, Os::Linux, &env), "srv:log");
        r.path = "work".into();
        assert_eq!(default_name(&r, Os::Linux, &env), "srv:work");
        let mut g = Resource::new(ResourceType::Git);
        g.url = "git@github.com:owner/repo.git".into();
        assert_eq!(default_name(&g, Os::Linux, &env), "repo");
    }

    #[test]
    fn set_branches_keeps_rows_and_selection() {
        let mut cfg = Config::new("/nonexistent/config.json");
        let mut g = Resource::new(ResourceType::Git);
        g.url = "https://github.com/o/r.git".into();
        cfg.add(g.clone());
        let mut l = ResourceList::new();
        l.populate(&cfg);
        let rid = g.id.as_str();
        let names = |l: &ResourceList| {
            l.tree
                .children_ids(Some(&res_iid(rid)))
                .into_iter()
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&l), [format!("r:{rid}{DUMMY}")]);
        assert!(l.set_branches(rid, &["main".into(), "dev".into()], None));
        assert_eq!(names(&l), [branch_iid(rid, "main"), branch_iid(rid, "dev")]);
        l.tree.select(&branch_iid(rid, "dev"));
        // dev が消え、feat が増える。表示中の dev は残る
        l.set_branches(rid, &["main".into(), "feat".into()], Some("dev"));
        assert_eq!(
            names(&l),
            [
                branch_iid(rid, "main"),
                branch_iid(rid, "feat"),
                branch_iid(rid, "dev")
            ]
        );
        assert_eq!(l.tree.selected(), Some(branch_iid(rid, "dev").as_str()));
        assert_eq!(
            l.tree.node(&branch_iid(rid, "dev")).unwrap().text,
            "dev (リモートにありません)"
        );
        // 復活
        l.set_branches(rid, &["main".into(), "dev".into()], None);
        assert_eq!(l.tree.node(&branch_iid(rid, "dev")).unwrap().text, "dev");
        // 選択中の行が消えたら選択は外れる
        l.set_branches(rid, &["main".into()], None);
        assert_eq!(l.tree.selected(), None);
        assert!(!l.set_branches("nope", &[], None));
    }

    #[test]
    fn load_sequence_numbers() {
        let mut l = ResourceList::new();
        let a = l.begin_load("x");
        let b = l.begin_load("x");
        assert!(!l.is_current("x", a) && l.is_current("x", b));
        assert!(l.is_loaded("x"));
        l.forget_loaded("x");
        assert!(!l.is_loaded("x"));
    }
}
