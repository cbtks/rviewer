//! ファイル ツリー (右のツリー) のモデル。
//!
//! 行の id は `d:<相対パス>` (フォルダ)、`f:<相対パス>` (ファイル)、`s:<相対パス>`
//! (git のサブモジュールなど、開けないもの)。フォルダは開くまで中身を読まないので、
//! 子に目印の行 (id は `d:<相対パス>` + [`DUMMY`]、文字は「...」) を 1 つ置く。読めなかったときは
//! その行の文字を「(読めません)」にする。相対パスはリソースのルートからで、`/` 区切り、ルートは `""`。

use crate::backends::{self, Entry};
use crate::opener;

use super::tree::{Icon, Node, Tree};

pub use super::resources::DUMMY;

pub const UNREADABLE: &str = "(読めません)";

pub fn dir_iid(rel: &str) -> String {
    format!("d:{rel}")
}

pub fn file_iid(rel: &str) -> String {
    format!("f:{rel}")
}

fn dummy_iid(rel: &str) -> String {
    format!("d:{rel}{DUMMY}")
}

/// 行の id の読み取り。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileId<'a> {
    Dir(&'a str),
    File(&'a str),
    Special(&'a str),
    Dummy,
}

pub fn parse_iid(iid: &str) -> Option<FileId<'_>> {
    if iid.ends_with(DUMMY) {
        return Some(FileId::Dummy);
    }
    match iid.split_at_checked(2)? {
        ("d:", rel) => Some(FileId::Dir(rel)),
        ("f:", rel) => Some(FileId::File(rel)),
        ("s:", rel) => Some(FileId::Special(rel)),
        _ => None,
    }
}

/// 相対パスの親のフォルダ。
pub fn parent_dir(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |(p, _)| p)
}

/// ファイル ツリー。
#[derive(Debug, Default)]
pub struct FileTree {
    pub tree: Tree,
}

impl FileTree {
    pub fn new() -> Self {
        FileTree::default()
    }

    pub fn clear(&mut self) {
        self.tree.clear();
    }

    /// `dir` (ルートは `""`) の中身を入れ替える。隠しファイル (`.` で始まる名前) は `show_hidden` が
    /// false なら出さない。フォルダには目印の行を付ける。`dir` の行が無ければ何もしない。
    pub fn fill(&mut self, dir: &str, entries: &[Entry], show_hidden: bool) -> bool {
        let nodes: Vec<Node> = entries
            .iter()
            .filter(|e| show_hidden || !e.name.starts_with('.'))
            .map(|e| {
                let path = backends::join(dir, &e.name);
                if e.is_dir {
                    Node::new(dir_iid(&path), e.name.clone(), Icon::Folder)
                        .with_children(vec![Node::dummy(dummy_iid(&path), "...")])
                } else if e.special {
                    Node::new(format!("s:{path}"), e.name.clone(), Icon::Special)
                } else if opener::is_markdown(&e.name) {
                    Node::new(file_iid(&path), e.name.clone(), Icon::Markdown)
                } else {
                    Node::new(file_iid(&path), e.name.clone(), Icon::File)
                }
            })
            .collect();
        if dir.is_empty() {
            self.tree.set_children(None, nodes)
        } else {
            self.tree.set_children(Some(&dir_iid(dir)), nodes)
        }
    }

    /// フォルダを読めなかったことを目印の行に出す。
    pub fn mark_unreadable(&mut self, dir: &str) {
        if let Some(n) = self.tree.node_mut(&dummy_iid(dir)) {
            n.text = UNREADABLE.to_owned();
        }
    }

    /// まだ読み込んでいない (目印の行がある) フォルダか。
    pub fn has_dummy(&self, dir: &str) -> bool {
        self.tree.contains(&dummy_iid(dir))
    }

    /// 選んでいる行のフォルダ (ファイルならその親、何も選んでいなければ `None`)。
    pub fn selected_folder(&self) -> Option<String> {
        match parse_iid(self.tree.selected()?)? {
            FileId::Dir(rel) => Some(rel.to_owned()),
            FileId::File(rel) | FileId::Special(rel) => Some(parent_dir(rel).to_owned()),
            FileId::Dummy => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<Entry> {
        vec![
            Entry::new("src", true),
            Entry::new(".git", true),
            Entry::new("README.md", false),
            Entry::new("a.txt", false),
            Entry {
                special: true,
                ..Entry::new("sub", false)
            },
            Entry::new(".hid", false),
        ]
    }

    #[test]
    fn fill_hides_dotfiles_and_adds_dummies() {
        let mut f = FileTree::new();
        f.fill("", &entries(), false);
        let ids = f.tree.children_ids(None);
        assert_eq!(ids, ["d:src", "f:README.md", "f:a.txt", "s:sub"]);
        assert!(f.has_dummy("src"));
        assert_eq!(f.tree.node("f:README.md").unwrap().icon, Icon::Markdown);
        assert_eq!(f.tree.node("s:sub").unwrap().icon, Icon::Special);
        f.fill("", &entries(), true);
        assert_eq!(f.tree.children_ids(None).len(), 6);
    }

    #[test]
    fn fill_nested_replaces_dummy() {
        let mut f = FileTree::new();
        f.fill("", &entries(), true);
        f.fill(
            "src",
            &[Entry::new("m.py", false), Entry::new("pkg", true)],
            true,
        );
        assert!(!f.has_dummy("src"));
        assert_eq!(
            f.tree.children_ids(Some("d:src")),
            ["f:src/m.py", "d:src/pkg"]
        );
        assert!(f.has_dummy("src/pkg"));
        // 無いフォルダには入れない
        assert!(!f.fill("nope", &[], true));
    }

    #[test]
    fn unreadable_text() {
        let mut f = FileTree::new();
        f.fill("", &entries(), true);
        f.mark_unreadable("src");
        assert_eq!(
            f.tree.node(&format!("d:src{DUMMY}")).unwrap().text,
            "(読めません)"
        );
    }

    #[test]
    fn ids_and_folder() {
        assert_eq!(parse_iid("d:a/b"), Some(FileId::Dir("a/b")));
        assert_eq!(parse_iid("f:a/x"), Some(FileId::File("a/x")));
        assert_eq!(parse_iid(&format!("d:a{DUMMY}")), Some(FileId::Dummy));
        assert_eq!(parent_dir("a/b/c"), "a/b");
        assert_eq!(parent_dir("c"), "");
        let mut f = FileTree::new();
        f.fill("", &entries(), true);
        assert_eq!(f.selected_folder(), None);
        f.tree.select("f:a.txt");
        assert_eq!(f.selected_folder().as_deref(), Some(""));
        f.tree.select("d:src");
        assert_eq!(f.selected_folder().as_deref(), Some("src"));
    }
}
