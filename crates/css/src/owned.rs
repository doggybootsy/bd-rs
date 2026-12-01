//! An owned, arena-backed style tree implementing [`StyleNode`]. Used by the
//! inspector (to show and verify selectors) and by tests.

use crate::tree::{ElementState, StyleNode};

#[derive(Clone, Debug, Default)]
pub struct NodeData {
    pub tag: String,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub attrs: Vec<(String, String)>,
    pub state: u32,
    /// Caller's own id for this node (e.g. the runtime's element id).
    pub external: u64,
    parent: Option<usize>,
    children: Vec<usize>,
}

impl NodeData {
    pub fn new(tag: impl Into<String>) -> Self {
        NodeData { tag: tag.into(), ..Default::default() }
    }
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
    pub fn parent(&self) -> Option<usize> {
        self.parent
    }
    pub fn children(&self) -> &[usize] {
        &self.children
    }
}

#[derive(Clone, Debug, Default)]
pub struct OwnedTree {
    pub nodes: Vec<NodeData>,
}

impl OwnedTree {
    pub fn add(&mut self, parent: Option<usize>, mut data: NodeData) -> usize {
        data.parent = parent;
        data.children.clear();
        self.nodes.push(data);
        let i = self.nodes.len() - 1;
        if let Some(p) = parent {
            self.nodes[p].children.push(i);
        }
        i
    }
    pub fn node(&self, i: usize) -> Node<'_> {
        Node { tree: self, i }
    }
    pub fn len(&self) -> usize {
        self.nodes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

#[derive(Clone, Copy)]
pub struct Node<'a> {
    pub tree: &'a OwnedTree,
    pub i: usize,
}

impl std::fmt::Debug for Node<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Node({}:{})", self.i, self.d().tag)
    }
}

impl<'a> Node<'a> {
    pub fn d(&self) -> &'a NodeData {
        &self.tree.nodes[self.i]
    }
    fn sib(&self, delta: isize) -> Option<Self> {
        let p = self.d().parent?;
        let sibs = &self.tree.nodes[p].children;
        let pos = sibs.iter().position(|&c| c == self.i)? as isize + delta;
        sibs.get(usize::try_from(pos).ok()?).map(|&i| Node { tree: self.tree, i })
    }
}

impl StyleNode for Node<'_> {
    fn key(&self) -> usize {
        self.i + 1
    }
    fn parent(&self) -> Option<Self> {
        self.d().parent.map(|i| Node { tree: self.tree, i })
    }
    fn prev_sibling(&self) -> Option<Self> {
        self.sib(-1)
    }
    fn next_sibling(&self) -> Option<Self> {
        self.sib(1)
    }
    fn first_child(&self) -> Option<Self> {
        self.d().children.first().map(|&i| Node { tree: self.tree, i })
    }
    fn tag(&self) -> &str {
        &self.d().tag
    }
    fn id(&self) -> Option<&str> {
        self.d().id.as_deref()
    }
    fn has_class(&self, class: &str) -> bool {
        self.d().classes.iter().any(|c| c == class)
    }
    fn attr(&self, name: &str) -> Option<&str> {
        self.d().attr(name)
    }
    fn state(&self) -> ElementState {
        ElementState(self.d().state)
    }
}
