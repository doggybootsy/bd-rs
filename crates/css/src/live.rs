//! The live style tree of one window, kept up to date from GPUI frames.
//!
//! Phoenix's GPUI fork draws incrementally: a frame lays out only what was
//! invalidated. Cached views draw nothing, and animation frames re-lay-out a
//! few leaves with no ancestors. So the tree persists across frames:
//!
//! Every frame is a walk from the window's root view, but only through what
//! changed: typed views (`ViewElement<Entity<T>>`) aren't hooked, so dirty
//! leaves appear right under the root view.
//!
//! - **Rebuild** (first frame, or the window's root element was laid out
//!   anew: an unknown top-level element filling the window from (0,0)).
//!   Cached views that drew nothing keep their subtree, matched by view
//!   scope.
//! - **Patch**: each top-level subtree replaces the node with the
//!   same global id path (elements with an id), else the same arena slot,
//!   if kind and own id agree (else it is counted as unmatched and
//!   ignored: the slot was reused by another element). Subtrees that
//!   aren't in the tree yet go under their id-path parent (exact), or, for
//!   id-less ones with bounds, under the deepest div containing them.
//! - **Moved**: prepaint-only elements update the bounds of their node.
//!
//! Arena slots are session-local pointers used only to find nodes between
//! frames; keys come from names ([`crate::element::child_key`]).

use crate::element::{ElementKind, IdPart, Identity, child_key};
use crate::owned::{NodeData, OwnedTree};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordKind {
    Element(ElementKind),
    /// `ViewElement<AnyView>` with its view type (if read)
    View(Option<String>),
    /// any other `impl Element` (Phoenix's own, animations, …), by type
    /// path: folded into its child when it wraps exactly one, else a node
    Custom(String),
}

/// What one element's hooks saw in one frame.
#[derive(Clone, Debug)]
pub struct Record {
    pub kind: RecordKind,
    /// arena address of the element (session-local; pairs phases and frames)
    pub slot: usize,
    /// index of the parent record in this frame
    pub parent: Option<u32>,
    pub id_path: Vec<IdPart>,
    pub groups: Vec<String>,
    pub bounds: Option<[f32; 4]>,
    /// Components (`RenderOnce` types) whose `render` returned this element,
    /// outermost first
    pub components: Vec<String>,
    /// Views whose `render` returned this element without a hooked view
    /// element around it (typed `ViewElement<Entity<T>>`), outermost first
    pub views: Vec<String>,
    /// the string a text element draws (`&str`, `SharedString`, `StyledText`)
    pub text: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub records: Vec<Record>,
    /// prepaint-only elements: (slot, bounds)
    pub moved: Vec<(usize, [f32; 4])>,
    /// `.group()` names of elements painted but not laid out this frame
    pub groups: Vec<(usize, String)>,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub key: u64,
    pub identity: Identity,
    pub bounds: Option<[f32; 4]>,
    /// subtree kept from an earlier frame (cached view)
    pub reused: bool,
    pub slot: usize,
    /// key of the innermost view this element is the root of
    pub view_scope: Option<u64>,
    /// scopes of the views around that one whose root this also is
    /// (`Frame → DiscordApp → Workspace`): any of them may be cached later
    pub outer_scopes: Vec<u64>,
    /// what a text element draws (inspector display)
    pub text: Option<String>,
    pub children: Vec<Node>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub frames: u64,
    pub full: u64,
    pub partial: u64,
    /// partial-frame subtrees put in place
    pub patched: u64,
    /// partial-frame subtrees with no (matching) node
    pub unmatched: u64,
    /// new id'd subtrees placed under their id-path parent
    pub attached: u64,
    /// new id-less subtrees placed under the deepest div containing them
    pub contained: u64,
    pub moved: u64,
    /// groups applied to persisted nodes
    pub grouped: u64,
}

pub struct LiveTree {
    root: Node,
    /// slot → child-index path from the root
    index: HashMap<usize, Vec<u32>>,
    /// global id path → child-index path (elements with an id)
    by_id: HashMap<Vec<IdPart>, Vec<u32>>,
    pub stats: Stats,
}

impl LiveTree {
    pub fn new(root_key: u64) -> Self {
        LiveTree { root: empty(root_key), index: HashMap::new(), by_id: HashMap::new(), stats: Stats::default() }
    }

    pub fn root(&self) -> &Node {
        &self.root
    }

    pub fn len(&self) -> usize {
        count(&self.root)
    }

    pub fn is_empty(&self) -> bool {
        self.root.children.is_empty()
    }

    pub fn apply(&mut self, frame: &Frame) {
        self.stats.frames += 1;
        let tops = forest(&frame.records, self.root.key);
        let mut scopes = HashMap::new();
        index_scopes(&self.root, &mut scopes);
        let scopes: HashMap<u64, Node> = scopes.into_iter().map(|(k, v)| (k, v.clone())).collect();
        let refs: HashMap<u64, &Node> = scopes.iter().map(|(k, v)| (*k, v)).collect();
        // the window's root element was laid out anew (or this is the first
        // frame): the frame holds the whole tree, except cached views
        let rebuild = !tops.is_empty() && (self.root.children.is_empty() || tops.iter().any(|t| self.locate(t).is_none() && is_window_root(t)));
        if rebuild {
            self.stats.full += 1;
            let mut root = empty(self.root.key);
            root.children = tops;
            reparent_by_id_prefix(&mut root);
            graft(&mut root, &refs);
            rekey_children(&mut root);
            self.root = root;
            self.reindex();
        } else if !tops.is_empty() {
            self.stats.partial += 1;
            let mut patched = false;
            for mut t in tops {
                let Some(path) = self.locate(&t) else {
                    // new id'd subtree: its id path says where it belongs
                    if let Some(parent) = self.id_parent(&t.identity.id_path) {
                        if let Some(p) = at_path_mut(&mut self.root, &parent) {
                            graft(&mut t, &refs);
                            p.children.push(t);
                            rekey_children(p);
                            self.reindex();
                            self.stats.attached += 1;
                            continue;
                        }
                    }
                    // id-less subtree with bounds: under the deepest div that
                    // contains it, replacing a same-kind child with the same
                    // bounds (id-less elements get new arena slots each time)
                    if t.identity.id_path.is_empty() {
                        if let Some(b) = t.bounds.filter(|b| b[2] > 0.0 && b[3] > 0.0) {
                            if let Some(parent) = deepest_containing(&self.root, b, vec![]) {
                                if let Some(p) = at_path_mut(&mut self.root, &parent) {
                                    graft(&mut t, &refs);
                                    match p.children.iter().position(|c| c.identity.kind == t.identity.kind && c.bounds == t.bounds) {
                                        Some(i) => p.children[i] = t,
                                        None => p.children.push(t),
                                    }
                                    rekey_children(p);
                                    self.reindex();
                                    self.stats.contained += 1;
                                    continue;
                                }
                            }
                        }
                    }
                    self.stats.unmatched += 1;
                    continue;
                };
                let Some((_, old)) = at_mut(&mut self.root, &path) else {
                    self.stats.unmatched += 1;
                    continue;
                };
                if old.identity.kind != t.identity.kind || old.identity.own_id() != t.identity.own_id() {
                    self.stats.unmatched += 1;
                    continue;
                }
                // the subtree takes the old node's place: its key and the views
                // it is the root of (a partial frame's view records are those
                // of whatever view started the walk, usually the window root)
                t.key = old.key;
                t.identity.views = old.identity.views.clone();
                t.view_scope = old.view_scope;
                t.outer_scopes = old.outer_scopes.clone();
                graft(&mut t, &refs);
                rekey_children(&mut t);
                *old = t;
                patched = true;
                self.stats.patched += 1;
            }
            if patched {
                self.reindex();
            }
        }
        for (slot, g) in &frame.groups {
            if let Some(path) = self.index.get(slot).cloned() {
                if let Some((_, n)) = at_mut(&mut self.root, &path) {
                    if !n.identity.groups.contains(g) {
                        n.identity.groups.push(g.clone());
                        self.stats.grouped += 1;
                    }
                }
            }
        }
        for &(slot, b) in &frame.moved {
            if let Some(path) = self.index.get(&slot).cloned() {
                if let Some((_, n)) = at_mut(&mut self.root, &path) {
                    n.bounds = Some(b);
                    self.stats.moved += 1;
                }
            }
        }
    }

    /// Where a frame's top-level subtree belongs: by global id path
    /// (unique within the window), else by arena slot.
    fn locate(&self, t: &Node) -> Option<Vec<u32>> {
        (!t.identity.id_path.is_empty()).then(|| self.by_id.get(&t.identity.id_path)).flatten().or_else(|| self.index.get(&t.slot)).cloned()
    }

    /// Path of the deepest node whose id path is a proper prefix of `ids`.
    fn id_parent(&self, ids: &[IdPart]) -> Option<Vec<u32>> {
        (1..ids.len()).rev().find_map(|k| self.by_id.get(&ids[..k]).cloned())
    }

    fn reindex(&mut self) {
        let mut v = vec![];
        index_into(&self.root, vec![], &mut v);
        self.index.clear();
        self.by_id.clear();
        for (n_slot, ids, path) in v {
            if n_slot != 0 {
                self.index.insert(n_slot, path.clone());
            }
            if !ids.is_empty() {
                self.by_id.insert(ids, path);
            }
        }
    }

    /// The tree as an [`OwnedTree`] for selector matching, with each node's
    /// key in `NodeData::external`.
    pub fn to_owned_tree(&self) -> OwnedTree {
        let mut t = OwnedTree::default();
        fn add(t: &mut OwnedTree, parent: Option<usize>, n: &Node) {
            let mut d: NodeData = n.identity.to_node();
            d.external = n.key;
            let i = t.add(parent, d);
            for c in &n.children {
                add(t, Some(i), c);
            }
        }
        add(&mut t, None, &self.root);
        t
    }
}

fn empty(key: u64) -> Node {
    Node { key, identity: Identity::default(), bounds: None, reused: false, slot: 0, view_scope: None, outer_scopes: vec![], text: None, children: vec![] }
}

/// Looks like the window's root element: a div filling the window from
/// (0,0) (deferred/anchored overlays can be window-sized too; they are not).
fn is_window_root(t: &Node) -> bool {
    t.identity.kind == ElementKind::Div && t.bounds.is_some_and(|b| b[0] == 0.0 && b[1] == 0.0 && b[2] >= 100.0 && b[3] >= 100.0)
}

fn count(n: &Node) -> usize {
    1 + n.children.iter().map(count).sum::<usize>()
}

fn index_into(n: &Node, path: Vec<u32>, out: &mut Vec<(usize, Vec<IdPart>, Vec<u32>)>) {
    if !path.is_empty() {
        out.push((n.slot, n.identity.id_path.clone(), path.clone()));
    }
    for (i, c) in n.children.iter().enumerate() {
        let mut p = path.clone();
        p.push(i as u32);
        index_into(c, p, out);
    }
}

/// Path of the deepest div whose bounds strictly contain `b` (not equal:
/// an element with the same bounds is more likely a sibling or itself).
fn deepest_containing(n: &Node, b: [f32; 4], path: Vec<u32>) -> Option<Vec<u32>> {
    for (i, c) in n.children.iter().enumerate() {
        if c.identity.kind == ElementKind::Div && c.bounds.is_some_and(|cb| contains(cb, b) && cb != b) {
            let mut p = path.clone();
            p.push(i as u32);
            return deepest_containing(c, b, p.clone()).or(Some(p));
        }
    }
    None
}

fn contains(o: [f32; 4], i: [f32; 4]) -> bool {
    i[0] >= o[0] - 0.5 && i[1] >= o[1] - 0.5 && i[0] + i[2] <= o[0] + o[2] + 0.5 && i[1] + i[3] <= o[1] + o[3] + 0.5
}

fn at_path_mut<'a>(n: &'a mut Node, path: &[u32]) -> Option<&'a mut Node> {
    path.iter().try_fold(n, |n, &i| n.children.get_mut(i as usize))
}

/// Move top-level id'd subtrees under the deepest node whose id path is a
/// proper prefix of theirs (GPUI's id paths are exact ancestry; the frame
/// nesting misses elements BD doesn't hook).
fn reparent_by_id_prefix(root: &mut Node) {
    loop {
        // (top index, path of new parent)
        let mut by_id: HashMap<Vec<IdPart>, Vec<u32>> = HashMap::new();
        let mut v = vec![];
        index_into(root, vec![], &mut v);
        for (_, ids, path) in v {
            if !ids.is_empty() {
                by_id.entry(ids).or_insert(path);
            }
        }
        let mv = root.children.iter().enumerate().find_map(|(i, t)| {
            let ids = &t.identity.id_path;
            (1..ids.len()).rev().find_map(|k| by_id.get(&ids[..k])).filter(|p| p.first() != Some(&(i as u32))).map(|p| (i, p.clone()))
        });
        let Some((i, mut parent)) = mv else { break };
        let t = root.children.remove(i);
        if parent[0] > i as u32 {
            parent[0] -= 1;
        }
        match at_path_mut(root, &parent) {
            Some(p) => p.children.push(t),
            None => {
                root.children.insert(i, t);
                break;
            }
        }
    }
}

/// (parent key, node) at `path`.
fn at_mut<'a>(n: &'a mut Node, path: &[u32]) -> Option<(u64, &'a mut Node)> {
    let (&last, init) = path.split_last()?;
    let parent = init.iter().try_fold(n, |n, &i| n.children.get_mut(i as usize))?;
    let key = parent.key;
    parent.children.get_mut(last as usize).map(|c| (key, c))
}

fn index_scopes<'a>(n: &'a Node, m: &mut HashMap<u64, &'a Node>) {
    for s in n.view_scope.iter().chain(&n.outer_scopes) {
        m.insert(*s, n);
    }
    n.children.iter().for_each(|c| index_scopes(c, m));
}

/// Cached views draw no elements; reuse the node they had before (keys are
/// recomputed by the caller).
fn graft(n: &mut Node, prev: &HashMap<u64, &Node>) {
    for c in &mut n.children {
        if c.reused && c.children.is_empty() {
            if let Some(p) = c.view_scope.and_then(|s| prev.get(&s)) {
                let bounds = c.bounds;
                *c = (*p).clone();
                c.reused = true;
                if bounds.is_some() {
                    c.bounds = bounds;
                }
            }
        } else {
            graft(c, prev);
        }
    }
}

/// Recompute children's keys under `n.key` (same rule as [`forest`]).
fn rekey_children(n: &mut Node) {
    let mut ord: HashMap<ElementKind, u32> = HashMap::new();
    for c in &mut n.children {
        let own = c.identity.own_id().filter(|p| !matches!(p, IdPart::Other(_))).cloned();
        let o = if own.is_some() { 0 } else { next(&mut ord, c.identity.kind) };
        c.key = child_key(n.key, c.identity.kind, own.as_ref(), o);
        rekey_children(c);
    }
}

fn next<K: std::hash::Hash + Eq>(m: &mut HashMap<K, u32>, k: K) -> u32 {
    let e = m.entry(k).or_insert(0);
    *e += 1;
    *e - 1
}

/// One layout node GPUI's layout engine (taffy) created this frame: its id
/// and its children's ids, as passed to `TaffyLayoutEngine::request_layout`.
#[derive(Clone, Debug)]
pub struct LayoutNode {
    pub id: u64,
    pub children: Vec<u64>,
}

/// Slot of a box that only exists as a layout node (no element of its own).
pub const LAYOUT_BOX_SLOT: usize = 1 << 62;

/// Nest records the way the layout engine nests their boxes. Elements hang
/// off whatever element was laying them out, but frameworks on top of GPUI
/// (Discord's `mana_html`) create layout boxes for containers without any
/// element: a list row's icon and label are elements, the row is only a
/// layout node. Every such box becomes a `box` record between the elements
/// it contains and the element (or the record's old parent) above it.
/// `el_node[i]` is the layout node record `i` created, if known. Records
/// come back in tree order (parents before children).
pub fn regroup(recs: Vec<Record>, nodes: &[LayoutNode], el_node: &[Option<u64>]) -> Vec<Record> {
    if nodes.is_empty() {
        return recs;
    }
    let mut parent_of: HashMap<u64, u64> = HashMap::new();
    for n in nodes {
        for &c in &n.children {
            parent_of.insert(c, n.id);
        }
    }
    // records sharing a layout node are a chain of wrappers around one
    // element (view → DocScope → div): the outermost is what moves, the
    // innermost is what the node's children go into
    let mut node_rec: HashMap<u64, u32> = HashMap::new();
    let mut node_inner: HashMap<u64, u32> = HashMap::new();
    for (i, n) in el_node.iter().enumerate() {
        if let Some(n) = n {
            node_rec.entry(*n).or_insert(i as u32);
            node_inner.insert(*n, i as u32);
        }
    }
    let mut recs = recs;
    let mut boxes: HashMap<u64, u32> = HashMap::new();
    let n_el = recs.len();
    for i in 0..n_el {
        let Some(Some(mut node)) = el_node.get(i).copied() else { continue };
        if node_rec.get(&node) != Some(&(i as u32)) {
            continue; // a wrapper's child: stays under the wrapper
        }
        let old_parent = recs[i].parent;
        // the top of a (partial) frame stays the top: boxes above it would
        // carry this frame's layout ids and never match the persisted tree
        if old_parent.is_none() {
            continue;
        }
        let mut child = i as u32;
        loop {
            let Some(&p) = parent_of.get(&node) else {
                // a layout root (laid out on its own): keep the old parent
                if child as usize != i {
                    recs[child as usize].parent = old_parent;
                }
                break;
            };
            if let Some(&e) = node_inner.get(&p) {
                // the next box up is an element's: nest under it
                if child as usize != i || recs[i].parent != Some(e) {
                    recs[child as usize].parent = Some(e);
                }
                break;
            }
            match boxes.get(&p) {
                Some(&b) => {
                    recs[child as usize].parent = Some(b);
                    break;
                }
                None => {
                    let b = recs.len() as u32;
                    recs.push(Record {
                        kind: RecordKind::Element(ElementKind::Box),
                        slot: LAYOUT_BOX_SLOT | (p as usize & (LAYOUT_BOX_SLOT - 1)),
                        parent: None,
                        id_path: vec![],
                        groups: vec![],
                        bounds: None,
                        components: vec![],
                        views: vec![],
                        text: None,
                    });
                    boxes.insert(p, b);
                    recs[child as usize].parent = Some(b);
                    child = b;
                    node = p;
                }
            }
        }
    }
    reorder(recs)
}

/// Parents before children, siblings in the order their first record came
/// (layout boxes sit where their first content was).
fn reorder(recs: Vec<Record>) -> Vec<Record> {
    let n = recs.len();
    // earliest original index in each subtree: sibling order
    let mut first: Vec<usize> = (0..n).collect();
    let mut kids: Vec<Vec<usize>> = vec![vec![]; n];
    let mut tops = vec![];
    for (i, r) in recs.iter().enumerate() {
        match r.parent {
            Some(p) if (p as usize) < n && p as usize != i => kids[p as usize].push(i),
            _ => tops.push(i),
        }
    }
    fn first_of(i: usize, kids: &[Vec<usize>], first: &mut [usize], seen: &mut [bool]) -> usize {
        if seen[i] {
            return first[i];
        }
        seen[i] = true;
        let mut m = first[i];
        for &k in &kids[i] {
            m = m.min(first_of(k, kids, first, seen));
        }
        first[i] = m;
        m
    }
    let mut seen = vec![false; n];
    for i in 0..n {
        first_of(i, &kids, &mut first, &mut seen);
    }
    for k in &mut kids {
        k.sort_by_key(|&c| first[c]);
    }
    tops.sort_by_key(|&t| first[t]);
    let mut order = Vec::with_capacity(n);
    let mut stack: Vec<usize> = tops.into_iter().rev().collect();
    let mut placed = vec![false; n];
    while let Some(i) = stack.pop() {
        if std::mem::replace(&mut placed[i], true) {
            continue;
        }
        order.push(i);
        stack.extend(kids[i].iter().rev());
    }
    let mut new_index = vec![0u32; n];
    for (ni, &oi) in order.iter().enumerate() {
        new_index[oi] = ni as u32;
    }
    let mut old: Vec<Option<Record>> = recs.into_iter().map(Some).collect();
    order
        .iter()
        .map(|&oi| {
            let mut r = old[oi].take().unwrap();
            r.parent = r.parent.filter(|&p| (p as usize) < n && placed[p as usize]).map(|p| new_index[p as usize]);
            r
        })
        .collect()
}

/// One frame's records → top-level nodes. View records fold into their
/// first element (the view's root element); keys are relative to
/// `root_key` (fixed up for partial frames by the caller).
pub fn forest(recs: &[Record], root_key: u64) -> Vec<Node> {
    let mut kids: Vec<Vec<u32>> = vec![vec![]; recs.len()];
    let mut tops = vec![];
    for (i, r) in recs.iter().enumerate() {
        match r.parent {
            Some(p) if (p as usize) < i => kids[p as usize].push(i as u32),
            _ => tops.push(i as u32),
        }
    }
    let mut out = vec![];
    let mut cx = Level { parent_key: root_key, ordinals: HashMap::new(), view_ordinals: HashMap::new() };
    collect(recs, &kids, &tops, &mut cx, &mut Carry::default(), None, &mut out);
    out
}

/// Text whose bounds don't even overlap its container's got them from some
/// other element (arena slots are reused); without bounds it can't be picked
/// where it isn't.
fn drop_stray_text(children: &mut [Node], parent: Option<[f32; 4]>) {
    let Some(p) = parent else { return };
    for c in children.iter_mut().filter(|c| c.identity.kind == ElementKind::Text) {
        if let Some(b) = c.bounds
            && (b[0] >= p[0] + p[2] || b[0] + b[2] <= p[0] || b[1] >= p[1] + p[3] || b[1] + b[3] <= p[1])
        {
            c.bounds = None;
        }
    }
}

fn union(mut it: impl Iterator<Item = [f32; 4]>) -> Option<[f32; 4]> {
    let first = it.next()?;
    let (mut x0, mut y0, mut x1, mut y1) = (first[0], first[1], first[0] + first[2], first[1] + first[3]);
    for b in it {
        x0 = x0.min(b[0]);
        y0 = y0.min(b[1]);
        x1 = x1.max(b[0] + b[2]);
        y1 = y1.max(b[1] + b[3]);
    }
    Some([x0, y0, x1 - x0, y1 - y0])
}

/// Key of the next view under this parent, by position among its views
/// only: a cached view's name often can't be read (it doesn't render), and
/// its scope must be the same as when it last drew, to graft that back.
fn view_scope(cx: &mut Level<'_>) -> u64 {
    let n = next(&mut cx.view_ordinals, "view");
    child_key(child_key(cx.parent_key, ElementKind::Div, Some(&IdPart::Name("view".into())), 0), ElementKind::Div, None, n)
}

/// Names passed down to the next element node: views and wrapper elements
/// fold into their content.
#[derive(Default)]
struct Carry {
    /// scopes of enclosing views whose root is the next element
    scopes: Vec<u64>,
    views: Vec<String>,
    components: Vec<String>,
    elements: Vec<String>,
}

/// Sibling numbering for one parent (views are folded, so their elements
/// count as the parent's children).
struct Level<'a> {
    parent_key: u64,
    ordinals: HashMap<ElementKind, u32>,
    view_ordinals: HashMap<&'a str, u32>,
}

fn collect<'a>(recs: &'a [Record], kids: &[Vec<u32>], list: &[u32], cx: &mut Level<'a>, carry: &mut Carry, scope: Option<u64>, out: &mut Vec<Node>) {
    let mut scope = scope;
    for &i in list {
        let r = &recs[i as usize];
        match &r.kind {
            // an anonymous layout box around one thing: nothing to show or style
            RecordKind::Element(ElementKind::Box) if kids[i as usize].len() == 1 => {
                collect(recs, kids, &kids[i as usize], cx, carry, scope.take(), out);
            }
            RecordKind::Custom(ty) if kids[i as usize].len() == 1 => {
                // a wrapper: its names go to what it wraps
                let mut c = std::mem::take(carry);
                c.views.extend(r.views.iter().cloned());
                c.components.extend(r.components.iter().cloned());
                c.elements.push(ty.clone());
                collect(recs, kids, &kids[i as usize], cx, &mut c, scope.take(), out);
            }
            // a view whose render returned several things (Phoenix wraps some
            // components in an AnyView, and their root may be a layout box with
            // no element): the view's record is that container
            // (named or not: a cached view's record has no name, and it must
            // come out the same in every frame to patch onto the same node)
            RecordKind::View(v) if kids[i as usize].len() > 1 => {
                // its scope, as a cached frame of this view will name it (graft)
                let own_scope = Some(view_scope(cx));
                let outer = scope.take();
                let kind = ElementKind::Div;
                let ord = next(&mut cx.ordinals, kind);
                let key = child_key(cx.parent_key, kind, None, ord);
                let c = std::mem::take(carry);
                let mut views = c.views;
                views.extend(v.iter().cloned());
                views.extend(r.views.iter().cloned());
                let mut components = c.components;
                components.extend(r.components.iter().cloned());
                views.retain(|x| !components.contains(x));
                let identity = Identity { kind, id_path: vec![], groups: r.groups.clone(), views, components, elements: c.elements };
                let mut sub = vec![];
                let mut level = Level { parent_key: key, ordinals: HashMap::new(), view_ordinals: HashMap::new() };
                collect(recs, kids, &kids[i as usize], &mut level, &mut Carry::default(), None, &mut sub);
                drop_stray_text(&mut sub, r.bounds);
                let bounds = r.bounds.or_else(|| union(sub.iter().filter_map(|c| c.bounds)));
                let mut outer_scopes = c.scopes;
                outer_scopes.extend(outer);
                out.push(Node { key, identity, bounds, reused: false, slot: r.slot, view_scope: own_scope, outer_scopes, text: None, children: sub });
            }
            RecordKind::View(v) => {
                let mut vs = Carry { scopes: std::mem::take(&mut carry.scopes), views: std::mem::take(&mut carry.views), components: std::mem::take(&mut carry.components), elements: std::mem::take(&mut carry.elements) };
                // an enclosing view's scope: this view's root is its root too
                vs.scopes.extend(scope.take());
                if let Some(v) = v {
                    vs.views.push(v.clone());
                }
                let sc = Some(view_scope(cx));
                let before = out.len();
                collect(recs, kids, &kids[i as usize], cx, &mut vs, sc, out);
                if out.len() == before {
                    if let Some(sc) = sc {
                        // nothing drawn: GPUI reused the cached view; graft later
                        out.push(Node { key: sc, identity: Identity { views: vs.views, components: vs.components, elements: vs.elements, ..Default::default() }, bounds: r.bounds, reused: true, slot: 0, view_scope: Some(sc), outer_scopes: vs.scopes, text: None, children: vec![] });
                    }
                }
            }
            RecordKind::Element(_) | RecordKind::Custom(_) => {
                let (kind, own_type) = match &r.kind {
                    RecordKind::Element(k) => (*k, None),
                    RecordKind::Custom(ty) => (ElementKind::for_custom_type(ty), Some(ty.clone())),
                    RecordKind::View(_) => unreachable!(),
                };
                let own = r.id_path.last().filter(|p| !matches!(p, IdPart::Other(_)));
                let ord = if own.is_some() { 0 } else { next(&mut cx.ordinals, kind) };
                let key = child_key(cx.parent_key, kind, own, ord);
                let c = std::mem::take(carry);
                let scopes = c.scopes;
                let mut views = c.views;
                views.extend(r.views.iter().cloned());
                let mut components = c.components;
                components.extend(r.components.iter().cloned());
                // Phoenix wraps some components in an `AnyView` (cached): its
                // type is the component's, which is no view
                views.retain(|v| !components.contains(v));
                let mut elements = c.elements;
                elements.extend(own_type);
                let identity = Identity { kind, id_path: r.id_path.clone(), groups: r.groups.clone(), views, components, elements };
                let mut sub = vec![];
                let mut level = Level { parent_key: key, ordinals: HashMap::new(), view_ordinals: HashMap::new() };
                collect(recs, kids, &kids[i as usize], &mut level, &mut Carry::default(), None, &mut sub);
                // containers whose prepaint BD doesn't see (inlined into
                // GPUI's `Drawable`): the union of what they contain
                drop_stray_text(&mut sub, r.bounds);
                let bounds = r.bounds.or_else(|| union(sub.iter().filter_map(|c| c.bounds)));
                out.push(Node { key, identity, bounds, reused: false, slot: r.slot, view_scope: scope.take(), outer_scopes: scopes, text: r.text.clone(), children: sub });
            }
        }
    }
}
