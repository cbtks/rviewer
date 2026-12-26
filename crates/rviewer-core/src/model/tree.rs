//! 汎用の平らなツリー。リソース一覧とファイル ツリーの両方で使う。
//!
//! 持つのは入れ子の `Node` と選択 (1 つ、id で持つ)。UI に渡すのは、見えている行を平らにした
//! [`Row`] の列で、前回渡した列との違いを [`RowsChange`] として返す (`take_change`)。
//! 同じ行数なら変わった行の番号だけ (`Patch`、UI は行ごとに書き換える)、行数が違えば
//! 差し替え (`Replace`)。S2 で分かったとおり、Slint ではクリックの処理の中で `set_vec` すると
//! ダブルクリックが取れなくなるので、この区別を UI が使い分ける。
//!
//! 開閉の副作用 (遅延読み込みなど) はここでは持たない。キーの意味 (↑↓←→ Enter Space Home End
//! PageUp PageDown) は Tk の Treeview と同じ結果になるように [`Tree::navigate`] が
//! 「次に何をするか」([`Step`]) として返し、副作用は呼び出し側 (`files` / `resources` を使う `app`) が行う。

/// 行のアイコン。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    None,
    Folder,
    File,
    Markdown,
    Branch,
    Repo,
    Remote,
    Special,
    /// MCP のリソース。
    Mcp,
}

/// ツリーの 1 ノード。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub id: String,
    pub text: String,
    /// 右の列に出す文字 (リソースの種類など)。
    pub secondary: String,
    pub icon: Icon,
    pub open: bool,
    /// 読み込み前の目印の行 (「...」や「(読めません)」)。選べない。
    pub dummy: bool,
    pub children: Vec<Node>,
}

impl Node {
    pub fn new(id: impl Into<String>, text: impl Into<String>, icon: Icon) -> Self {
        Node {
            id: id.into(),
            text: text.into(),
            secondary: String::new(),
            icon,
            open: false,
            dummy: false,
            children: Vec::new(),
        }
    }

    pub fn secondary(mut self, s: impl Into<String>) -> Self {
        self.secondary = s.into();
        self
    }

    pub fn with_children(mut self, children: Vec<Node>) -> Self {
        self.children = children;
        self
    }

    /// 読み込み前の目印の行。
    pub fn dummy(id: impl Into<String>, text: impl Into<String>) -> Self {
        Node {
            dummy: true,
            ..Node::new(id, text, Icon::None)
        }
    }
}

/// UI に渡す、見えている 1 行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub depth: usize,
    pub text: String,
    pub secondary: String,
    pub icon: Icon,
    /// 開閉の印を出すか (子、または読み込み前の目印がある)。
    pub has_children: bool,
    pub open: bool,
    pub selected: bool,
    pub dummy: bool,
}

/// 前回渡した行の列からの変化。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowsChange {
    /// 行数は同じ。変わった行の (番号, 新しい内容)。
    Patch(Vec<(usize, Row)>),
    /// 行数が変わった。全部の行。
    Replace(Vec<Row>),
}

/// キーによる移動 (Tk の Treeview と同じ意味)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    /// Enter / Space。選んでいる行の開閉を切り替える (選び直さない)。
    Toggle,
}

/// [`Tree::navigate`] の結果。呼び出し側が行う操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// その行を選ぶ。
    Select(String),
    /// その行を開き (読み込みなどの副作用を行い)、そのあとその行を選び直す。
    Open(String),
    /// その行を閉じ、そのあとその行を選び直す。
    Close(String),
    /// その行の開閉を切り替える (選び直さない)。
    Toggle(String),
}

/// 平らなツリー。
#[derive(Debug, Default)]
pub struct Tree {
    roots: Vec<Node>,
    selected: Option<String>,
    shown: Vec<Row>,
}

fn find<'a>(nodes: &'a [Node], id: &str) -> Option<&'a Node> {
    for n in nodes {
        if n.id == id {
            return Some(n);
        }
        if let Some(f) = find(&n.children, id) {
            return Some(f);
        }
    }
    None
}

fn find_mut<'a>(nodes: &'a mut [Node], id: &str) -> Option<&'a mut Node> {
    for n in nodes {
        if n.id == id {
            return Some(n);
        }
        if let Some(f) = find_mut(&mut n.children, id) {
            return Some(f);
        }
    }
    None
}

fn parent_of(nodes: &[Node], id: &str) -> Option<String> {
    for n in nodes {
        if n.children.iter().any(|c| c.id == id) {
            return Some(n.id.clone());
        }
        if let Some(p) = parent_of(&n.children, id) {
            return Some(p);
        }
    }
    None
}

fn remove_node(nodes: &mut Vec<Node>, id: &str) -> Option<Node> {
    if let Some(i) = nodes.iter().position(|n| n.id == id) {
        return Some(nodes.remove(i));
    }
    nodes
        .iter_mut()
        .find_map(|n| remove_node(&mut n.children, id))
}

fn flatten(nodes: &[Node], depth: usize, selected: Option<&str>, out: &mut Vec<Row>) {
    for n in nodes {
        out.push(Row {
            id: n.id.clone(),
            depth,
            text: n.text.clone(),
            secondary: n.secondary.clone(),
            icon: n.icon,
            has_children: !n.children.is_empty(),
            open: n.open,
            selected: selected == Some(n.id.as_str()),
            dummy: n.dummy,
        });
        if n.open {
            flatten(&n.children, depth + 1, selected, out);
        }
    }
}

impl Tree {
    pub fn new() -> Self {
        Tree::default()
    }

    /// 全部消す (選択も外れる)。
    pub fn clear(&mut self) {
        self.roots.clear();
        self.selected = None;
    }

    pub fn contains(&self, id: &str) -> bool {
        find(&self.roots, id).is_some()
    }

    pub fn node(&self, id: &str) -> Option<&Node> {
        find(&self.roots, id)
    }

    pub fn node_mut(&mut self, id: &str) -> Option<&mut Node> {
        find_mut(&mut self.roots, id)
    }

    pub fn parent_id(&self, id: &str) -> Option<String> {
        parent_of(&self.roots, id)
    }

    /// 子の id の列 (`None` はルート)。
    pub fn children_ids(&self, parent: Option<&str>) -> Vec<String> {
        let nodes = match parent {
            None => Some(&self.roots),
            Some(p) => self.node(p).map(|n| &n.children),
        };
        nodes
            .map(|v| v.iter().map(|n| n.id.clone()).collect())
            .unwrap_or_default()
    }

    /// 子を丸ごと置き換える (`None` はルート)。親が無ければ何もしない。選んでいた行が消えたら選択は外れる。
    pub fn set_children(&mut self, parent: Option<&str>, children: Vec<Node>) -> bool {
        match parent {
            None => self.roots = children,
            Some(p) => match self.node_mut(p) {
                Some(n) => n.children = children,
                None => return false,
            },
        }
        self.drop_stale_selection();
        true
    }

    /// 末尾に足す。
    pub fn push(&mut self, parent: Option<&str>, node: Node) -> bool {
        match parent {
            None => self.roots.push(node),
            Some(p) => match self.node_mut(p) {
                Some(n) => n.children.push(node),
                None => return false,
            },
        }
        true
    }

    pub fn remove(&mut self, id: &str) -> Option<Node> {
        let n = remove_node(&mut self.roots, id);
        self.drop_stale_selection();
        n
    }

    /// ルートの並びを `order` (id の列) の順に並べ替える。`order` に無いものは末尾のまま。
    pub fn reorder_roots(&mut self, order: &[String]) {
        self.roots
            .sort_by_key(|n| order.iter().position(|o| *o == n.id).unwrap_or(usize::MAX));
    }

    /// 選んでいた行が無くなっていたら選択を外す。
    pub fn drop_stale_selection(&mut self) {
        if let Some(s) = &self.selected
            && !self.contains(s)
        {
            self.selected = None;
        }
    }

    // ---- 選択と開閉 ----

    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// 行を選ぶ。無い id、選べない目印の行なら何もせず false。
    pub fn select(&mut self, id: &str) -> bool {
        match self.node(id) {
            Some(n) if !n.dummy => {
                self.selected = Some(id.to_owned());
                true
            }
            _ => false,
        }
    }

    pub fn deselect(&mut self) {
        self.selected = None;
    }

    pub fn is_open(&self, id: &str) -> bool {
        self.node(id).is_some_and(|n| n.open)
    }

    /// 子が (目印の行も含めて) あるか。
    pub fn has_children(&self, id: &str) -> bool {
        self.node(id).is_some_and(|n| !n.children.is_empty())
    }

    pub fn set_open(&mut self, id: &str, open: bool) {
        if let Some(n) = self.node_mut(id) {
            n.open = open;
        }
    }

    // ---- 行 ----

    /// 見えている行。
    pub fn rows(&self) -> Vec<Row> {
        let mut out = Vec::new();
        flatten(&self.roots, 0, self.selected.as_deref(), &mut out);
        out
    }

    pub fn row_index(&self, id: &str) -> Option<usize> {
        self.rows().iter().position(|r| r.id == id)
    }

    pub fn id_at(&self, row: usize) -> Option<String> {
        self.rows().into_iter().nth(row).map(|r| r.id)
    }

    /// 前回渡した列からの変化。無ければ `None`。渡した列を覚える。
    pub fn take_change(&mut self) -> Option<RowsChange> {
        let now = self.rows();
        if now == self.shown {
            return None;
        }
        let change = if now.len() == self.shown.len() {
            RowsChange::Patch(
                now.iter()
                    .enumerate()
                    .filter(|(i, r)| self.shown[*i] != **r)
                    .map(|(i, r)| (i, r.clone()))
                    .collect(),
            )
        } else {
            RowsChange::Replace(now.clone())
        };
        self.shown = now;
        Some(change)
    }

    // ---- キー ----

    /// キーの意味 (Tk の Treeview と同じ)。`page` は PageUp / PageDown で動く行数。
    ///
    /// - ↑ ↓: 見えている前 / 次の行を選ぶ。先頭より上、末尾より下は動かない。
    /// - ←: 開いていれば閉じる。そうでなければ親を選ぶ (親が無ければ何もしない)。
    /// - →: 閉じていて子があれば開く。それ以外は何もしない。
    /// - Enter / Space: 子があれば開閉を切り替える (選び直さない)。
    /// - 何も選んでいないとき、↓ Home PageDown は先頭を、↑ End PageUp は末尾を選ぶ
    ///   (Tk では何も起きないが、キーで始められるようにした)。
    ///
    /// 目印の行 (`dummy`) は飛ばす。
    pub fn navigate(&self, nav: Nav, page: usize) -> Option<Step> {
        let rows = self.rows();
        let selectable: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter(|(_, r)| !r.dummy)
            .map(|(i, _)| i)
            .collect();
        let pick = |i: usize| rows[selectable[i]].id.clone();
        if selectable.is_empty() {
            return None;
        }
        let cur = self
            .selected
            .as_deref()
            .and_then(|s| selectable.iter().position(|&i| rows[i].id == s));
        let Some(cur) = cur else {
            return match nav {
                Nav::Down | Nav::Home | Nav::PageDown => Some(Step::Select(pick(0))),
                Nav::Up | Nav::End | Nav::PageUp => Some(Step::Select(pick(selectable.len() - 1))),
                _ => None,
            };
        };
        let id = rows[selectable[cur]].id.clone();
        let row = &rows[selectable[cur]];
        let last = selectable.len() - 1;
        match nav {
            Nav::Up => (cur > 0).then(|| Step::Select(pick(cur - 1))),
            Nav::Down => (cur < last).then(|| Step::Select(pick(cur + 1))),
            Nav::Home => Some(Step::Select(pick(0))),
            Nav::End => Some(Step::Select(pick(last))),
            Nav::PageUp => Some(Step::Select(pick(cur.saturating_sub(page.max(1))))),
            Nav::PageDown => Some(Step::Select(pick((cur + page.max(1)).min(last)))),
            Nav::Left => {
                if row.has_children && row.open {
                    Some(Step::Close(id))
                } else {
                    self.parent_id(&id).map(Step::Select)
                }
            }
            Nav::Right => (row.has_children && !row.open).then_some(Step::Open(id)),
            Nav::Toggle => row.has_children.then_some(Step::Toggle(id)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Tree {
        let mut t = Tree::new();
        t.set_children(
            None,
            vec![
                Node::new("a", "a", Icon::Folder).with_children(vec![
                    Node::new("a1", "a1", Icon::File),
                    Node::new("a2", "a2", Icon::File),
                ]),
                Node::new("b", "b", Icon::Folder).with_children(vec![Node::dummy("b.d", "...")]),
                Node::new("c", "c", Icon::File),
            ],
        );
        t
    }

    fn ids(t: &Tree) -> Vec<String> {
        t.rows().into_iter().map(|r| r.id).collect()
    }

    #[test]
    fn rows_follow_open_state_and_depth() {
        let mut t = sample();
        assert_eq!(ids(&t), ["a", "b", "c"]);
        t.set_open("a", true);
        assert_eq!(ids(&t), ["a", "a1", "a2", "b", "c"]);
        assert_eq!(t.rows()[1].depth, 1);
        assert!(t.rows()[0].has_children && !t.rows()[4].has_children);
        // 目印の行だけを持つ行も開閉の印が出る
        assert!(t.rows()[3].has_children);
    }

    #[test]
    fn change_is_patch_for_same_len_and_replace_otherwise() {
        let mut t = sample();
        assert!(matches!(t.take_change(), Some(RowsChange::Replace(r)) if r.len() == 3));
        assert_eq!(t.take_change(), None);
        t.select("c");
        match t.take_change() {
            Some(RowsChange::Patch(p)) => {
                assert_eq!(p.len(), 1);
                assert_eq!(p[0].0, 2);
                assert!(p[0].1.selected);
            }
            other => panic!("{other:?}"),
        }
        // 選択を移すと 2 行だけ変わる
        t.select("a");
        match t.take_change() {
            Some(RowsChange::Patch(p)) => {
                assert_eq!(p.iter().map(|x| x.0).collect::<Vec<_>>(), [0, 2])
            }
            other => panic!("{other:?}"),
        }
        t.set_open("a", true);
        assert!(matches!(t.take_change(), Some(RowsChange::Replace(r)) if r.len() == 5));
    }

    #[test]
    fn up_down_home_end_and_page() {
        let mut t = sample();
        t.set_open("a", true);
        t.select("a");
        assert_eq!(t.navigate(Nav::Up, 3), None);
        assert_eq!(t.navigate(Nav::Down, 3), Some(Step::Select("a1".into())));
        t.select("a2");
        // 目印の行 (b の中) は閉じているので見えない
        assert_eq!(t.navigate(Nav::Down, 3), Some(Step::Select("b".into())));
        assert_eq!(t.navigate(Nav::Up, 3), Some(Step::Select("a1".into())));
        assert_eq!(t.navigate(Nav::End, 3), Some(Step::Select("c".into())));
        assert_eq!(t.navigate(Nav::Home, 3), Some(Step::Select("a".into())));
        t.select("a");
        assert_eq!(t.navigate(Nav::PageDown, 3), Some(Step::Select("b".into())));
        assert_eq!(
            t.navigate(Nav::PageDown, 100),
            Some(Step::Select("c".into()))
        );
        t.select("c");
        assert_eq!(t.navigate(Nav::Down, 3), None);
    }

    #[test]
    fn dummy_rows_are_skipped_and_not_selectable() {
        let mut t = sample();
        t.set_open("b", true);
        assert!(!t.select("b.d"));
        t.select("b");
        assert_eq!(t.navigate(Nav::Down, 3), Some(Step::Select("c".into())));
        t.select("c");
        assert_eq!(t.navigate(Nav::Up, 3), Some(Step::Select("b".into())));
    }

    #[test]
    fn left_right_toggle() {
        let mut t = sample();
        t.select("a");
        assert_eq!(t.navigate(Nav::Right, 3), Some(Step::Open("a".into())));
        assert_eq!(t.navigate(Nav::Toggle, 3), Some(Step::Toggle("a".into())));
        assert_eq!(t.navigate(Nav::Left, 3), None); // 閉じていて親が無い
        t.set_open("a", true);
        assert_eq!(t.navigate(Nav::Right, 3), None); // 開いていれば何もしない
        assert_eq!(t.navigate(Nav::Left, 3), Some(Step::Close("a".into())));
        t.select("a1");
        assert_eq!(t.navigate(Nav::Left, 3), Some(Step::Select("a".into())));
        assert_eq!(t.navigate(Nav::Right, 3), None);
        assert_eq!(t.navigate(Nav::Toggle, 3), None); // 葉
    }

    #[test]
    fn nothing_selected_starts_from_the_ends() {
        let t = sample();
        assert_eq!(t.navigate(Nav::Down, 3), Some(Step::Select("a".into())));
        assert_eq!(t.navigate(Nav::Up, 3), Some(Step::Select("c".into())));
        assert_eq!(t.navigate(Nav::Left, 3), None);
        assert_eq!(Tree::new().navigate(Nav::Down, 3), None);
    }

    #[test]
    fn removing_the_selected_row_clears_selection() {
        let mut t = sample();
        t.select("a1");
        t.set_children(Some("a"), vec![Node::new("a2", "a2", Icon::File)]);
        assert_eq!(t.selected(), None);
        t.select("a2");
        t.set_children(Some("a"), vec![Node::new("a2", "a2", Icon::File)]);
        assert_eq!(t.selected(), Some("a2"));
        t.reorder_roots(&["c".into(), "a".into(), "b".into()]);
        assert_eq!(ids(&t), ["c", "a", "b"]);
    }
}
