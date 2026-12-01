//! The retained UI tree: render output ([`El`]) reconciled into long-lived
//! nodes, so element state (hover, focus, scroll, input text) and component
//! instances survive re-renders.
//!
//! Matching a new element to an old node: same key if it has one, else the
//! next unused old node of the same kind (Svelte-like). Components,
//! fragments and blocks are nodes here but transparent to CSS and layout:
//! [`Tree::flatten`] gives the element-only tree, where a component's classes
//! sit on its root element(s), like Phoenix's views.
//!
//! Components and blocks each have a render scope: only the ones whose
//! inputs changed re-run (Svelte-like granularity).

use crate::el::{AnyInstance, Contexts, CREATING, El, ElKind, Handler, Key};
use crate::events::EventKind;
use crate::reactive::{Owner, RenderScope, State, untracked};
use bd_css::element::ElementKind;
use bd_css::owned::{NodeData, OwnedTree};
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub(crate) u32);

pub(crate) struct Instance {
    type_id: TypeId,
    pub(crate) path: &'static str,
    instance: Box<dyn AnyInstance>,
    props: Box<dyn Any>,
    owner: Owner,
    scope: RenderScope,
    /// inherited + own contexts, for descendants
    contexts: Rc<Contexts>,
}

pub(crate) struct Block {
    render: Rc<dyn Fn() -> El>,
    owner: Owner,
    scope: RenderScope,
}

/// Text input editing state (char indices).
#[derive(Clone, Debug, Default)]
pub(crate) struct InputState {
    pub value: String,
    pub caret: usize,
    pub anchor: usize,
    /// x of each char boundary relative to the text start (from the last paint)
    pub boundaries: Vec<f32>,
    /// horizontal text scroll so the caret stays visible
    pub offset: f32,
    pub edited_since_change: bool,
}

impl InputState {
    pub fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }
    pub fn byte(&self, ch: usize) -> usize {
        self.value.char_indices().nth(ch).map(|(b, _)| b).unwrap_or(self.value.len())
    }
    pub fn len(&self) -> usize {
        self.value.chars().count()
    }
}

pub(crate) enum NodeKind {
    Element(ElementKind),
    Text(String),
    Component(Instance),
    Fragment,
    Block(Block),
}

impl NodeKind {
    fn same(&self, e: &ElKind) -> bool {
        match (self, e) {
            (NodeKind::Element(a), ElKind::Element(b)) => a == b,
            (NodeKind::Text(_), ElKind::Text(_)) | (NodeKind::Fragment, ElKind::Fragment) | (NodeKind::Block(_), ElKind::Block(_)) => true,
            (NodeKind::Component(i), ElKind::Component(s)) => i.type_id == s.component_type(),
            _ => false,
        }
    }
}

pub(crate) struct Node {
    pub(crate) kind: NodeKind,
    pub(crate) key: Option<Key>,
    pub(crate) id: Option<String>,
    pub(crate) classes: Vec<String>,
    pub(crate) attrs: Vec<(String, String)>,
    pub(crate) handlers: Vec<(EventKind, Handler)>,
    pub(crate) parent: Option<NodeId>,
    pub(crate) children: Vec<NodeId>,
    /// `bd_css::ElementState` bits (hover, active, focus)
    pub(crate) state: u32,
    /// scroll offset of an `overflow: scroll|auto` element
    pub(crate) scroll: (f32, f32),
    /// `stick-to-bottom`: the user scrolled away from the end (stop following)
    pub(crate) unpinned: bool,
    pub(crate) input: Option<InputState>,
    pub(crate) bind_value: Option<State<String>>,
    bind_this: Option<State<Option<NodeId>>>,
}

#[derive(Default)]
pub struct Tree {
    nodes: Vec<Option<Node>>,
    free: Vec<u32>,
    pub(crate) root: Option<NodeId>,
    by_scope: HashMap<RenderScope, NodeId>,
    /// structure or element data changed since the flag was last taken
    changed: bool,
}

/// The element-only view used by CSS, layout, paint and hit-testing.
pub struct Flat {
    /// `external` of each node = `NodeId`
    pub tree: OwnedTree,
    /// flat index → node
    pub ids: Vec<NodeId>,
    pub index: HashMap<NodeId, usize>,
}

impl Tree {
    pub(crate) fn get(&self, id: NodeId) -> &Node {
        self.nodes[id.0 as usize].as_ref().expect("live node")
    }

    pub(crate) fn get_mut(&mut self, id: NodeId) -> &mut Node {
        self.nodes[id.0 as usize].as_mut().expect("live node")
    }

    pub(crate) fn try_get(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id.0 as usize).and_then(Option::as_ref)
    }

    pub fn len(&self) -> usize {
        self.nodes.len() - self.free.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Structure or element data changed (restyle needed); clears the flag.
    pub(crate) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    pub(crate) fn mark_changed(&mut self) {
        self.changed = true;
    }

    fn alloc(&mut self, n: Node) -> NodeId {
        self.changed = true;
        match self.free.pop() {
            Some(i) => {
                self.nodes[i as usize] = Some(n);
                NodeId(i)
            }
            None => {
                self.nodes.push(Some(n));
                NodeId(self.nodes.len() as u32 - 1)
            }
        }
    }

    pub(crate) fn mount(&mut self, root: El) {
        let id = self.create(root, None);
        self.root = Some(id);
    }

    /// Contexts visible to a new component under `parent`.
    fn inherited_contexts(&self, mut parent: Option<NodeId>) -> Rc<Contexts> {
        while let Some(p) = parent {
            let n = self.get(p);
            if let NodeKind::Component(i) = &n.kind {
                return i.contexts.clone();
            }
            parent = n.parent;
        }
        Rc::new(Contexts::new())
    }

    fn create(&mut self, el: El, parent: Option<NodeId>) -> NodeId {
        let El { kind, key, id, classes, attrs, handlers, binds, children } = el;
        let (kind, scope) = match kind {
            ElKind::Element(k) => (NodeKind::Element(k), None),
            ElKind::Text(t) => (NodeKind::Text(t), None),
            ElKind::Fragment => (NodeKind::Fragment, None),
            ElKind::Component(spec) => {
                let owner = Owner::new();
                let inherited = self.inherited_contexts(parent);
                let saved = CREATING.with(|c| c.borrow_mut().replace((inherited.clone(), Contexts::new())));
                let ((instance, props), scope) = owner.scope(|| (spec.create(), RenderScope::new()));
                let own = CREATING.with(|c| std::mem::replace(&mut *c.borrow_mut(), saved)).map(|(_, own)| own).unwrap_or_default();
                let contexts = if own.is_empty() {
                    inherited
                } else {
                    let mut all = (*inherited).clone();
                    all.extend(own);
                    Rc::new(all)
                };
                (NodeKind::Component(Instance { type_id: spec.component_type(), path: spec.path(), instance, props, owner, scope, contexts }), Some(scope))
            }
            ElKind::Block(render) => {
                let owner = Owner::new();
                let scope = owner.scope(RenderScope::new);
                (NodeKind::Block(Block { render, owner, scope }), Some(scope))
            }
        };
        let input = matches!(kind, NodeKind::Element(ElementKind::Input)).then(InputState::default);
        let node = Node {
            kind,
            key,
            id,
            classes,
            attrs,
            handlers,
            parent,
            children: vec![],
            state: 0,
            scroll: (0.0, 0.0),
            unpinned: false,
            input,
            bind_value: binds.value,
            bind_this: binds.this,
        };
        let me = self.alloc(node);
        self.sync_input(me);
        if let Some(b) = self.get(me).bind_this {
            untracked(|| b.set(Some(me)));
        }
        match scope {
            Some(scope) => {
                self.by_scope.insert(scope, me);
                self.render(me);
            }
            None => self.reconcile(me, children),
        }
        me
    }

    /// Input value from `bind:value` or the `value` attribute.
    fn sync_input(&mut self, id: NodeId) {
        let n = self.get(id);
        let Some(input) = &n.input else { return };
        let want = match n.bind_value {
            Some(s) => Some(untracked(|| s.get())),
            None => n.attrs.iter().find(|(k, _)| k == "value").map(|(_, v)| v.clone()),
        };
        if let Some(v) = want.filter(|v| *v != input.value) {
            let input = self.get_mut(id).input.as_mut().unwrap();
            input.value = v;
            let len = input.len();
            input.caret = input.caret.min(len);
            input.anchor = input.anchor.min(len);
            self.changed = true;
        }
    }

    /// (Re-)run a component's or block's render and reconcile its output.
    fn render(&mut self, id: NodeId) {
        let out = match &self.get(id).kind {
            // render with the instance as owner (effects made in render belong
            // to it); user code can't reach the tree, so the borrow is safe
            NodeKind::Component(i) => i.owner.scope(|| i.scope.run(|| i.instance.render())),
            NodeKind::Block(b) => {
                let render = b.render.clone();
                b.owner.scope(|| b.scope.run(|| render()))
            }
            _ => return,
        };
        self.reconcile(id, vec![out]);
    }

    /// Re-render the component or block owning a stale render scope.
    pub(crate) fn rerender(&mut self, scope: RenderScope) -> bool {
        match self.by_scope.get(&scope).copied() {
            Some(id) if self.try_get(id).is_some() => {
                self.render(id);
                true
            }
            _ => false,
        }
    }

    /// Make `parent`'s children match `new`.
    fn reconcile(&mut self, parent: NodeId, new: Vec<El>) {
        let old = std::mem::take(&mut self.get_mut(parent).children);
        let mut used = vec![false; old.len()];
        let mut out = Vec::with_capacity(new.len());
        for el in new {
            let pick = old.iter().enumerate().position(|(i, &o)| {
                if used[i] {
                    return false;
                }
                let n = self.get(o);
                n.kind.same(&el.kind) && n.key == el.key
            });
            match pick {
                Some(i) => {
                    used[i] = true;
                    self.update(old[i], el);
                    out.push(old[i]);
                }
                None => out.push(self.create(el, Some(parent))),
            }
        }
        for (i, o) in old.iter().enumerate() {
            if !used[i] {
                self.destroy(*o);
                self.changed = true;
            }
        }
        if old != out {
            self.changed = true;
        }
        self.get_mut(parent).children = out;
    }

    fn update(&mut self, id: NodeId, el: El) {
        let El { kind, id: eid, classes, attrs, handlers, binds, children, .. } = el;
        let n = self.get_mut(id);
        if n.id != eid || n.classes != classes || n.attrs != attrs {
            n.id = eid;
            n.classes = classes;
            n.attrs = attrs;
            self.changed = true;
        }
        let n = self.get_mut(id);
        n.handlers = handlers;
        n.bind_value = binds.value;
        n.bind_this = binds.this;
        let mut rerender = false;
        let mut text_changed = false;
        let mut element = false;
        match (&mut n.kind, kind) {
            (NodeKind::Text(t), ElKind::Text(s)) => {
                if *t != s {
                    *t = s;
                    text_changed = true;
                }
            }
            (NodeKind::Component(i), ElKind::Component(spec)) => {
                // new props: the instance re-renders if they changed (its
                // render reads the props state)
                spec.update(&*i.props);
            }
            (NodeKind::Block(b), ElKind::Block(render)) => {
                // the enclosing render re-ran: the block's closure may capture
                // new values
                b.render = render;
                rerender = true;
            }
            _ => element = true,
        }
        self.changed |= text_changed;
        if rerender {
            self.render(id);
        }
        if element {
            self.sync_input(id);
            self.reconcile(id, children);
        }
    }

    fn destroy(&mut self, id: NodeId) {
        let Some(n) = self.nodes[id.0 as usize].take() else { return };
        self.free.push(id.0);
        for c in n.children {
            self.destroy(c);
        }
        if let Some(b) = n.bind_this {
            untracked(|| {
                if b.with(|v| *v == Some(id)) {
                    b.set(None);
                }
            });
        }
        match n.kind {
            NodeKind::Component(i) => {
                self.by_scope.remove(&i.scope);
                drop(i.instance);
                i.owner.dispose();
            }
            NodeKind::Block(b) => {
                self.by_scope.remove(&b.scope);
                b.owner.dispose();
            }
            _ => {}
        }
    }

    /// Dispose everything (unmount).
    pub(crate) fn clear(&mut self) {
        if let Some(r) = self.root.take() {
            self.destroy(r);
        }
    }

    /// Element-only tree for CSS/layout/paint. Components, fragments and
    /// blocks are folded away; a component's path becomes classes on its
    /// root elements.
    pub fn flatten(&self) -> Flat {
        let mut f = Flat { tree: OwnedTree::default(), ids: vec![], index: HashMap::new() };
        if let Some(r) = self.root {
            self.flatten_into(r, None, &[], &mut f);
        }
        f
    }

    fn flatten_into(&self, id: NodeId, parent: Option<usize>, views: &[&'static str], f: &mut Flat) {
        let n = self.get(id);
        match &n.kind {
            NodeKind::Component(i) => {
                let mut v = views.to_vec();
                v.push(i.path);
                // every root element of the component gets its classes
                for &c in &n.children {
                    self.flatten_into(c, parent, &v, f);
                }
            }
            NodeKind::Fragment | NodeKind::Block(_) => {
                for &c in &n.children {
                    self.flatten_into(c, parent, views, f);
                }
            }
            NodeKind::Element(_) | NodeKind::Text(_) => {
                let tag = match &n.kind {
                    NodeKind::Element(k) => k.tag(),
                    _ => ElementKind::Text.tag(),
                };
                let mut d = NodeData::new(tag);
                d.id = n.id.clone();
                d.classes = n.classes.clone();
                d.attrs = n.attrs.iter().filter(|(k, _)| k != "style").cloned().collect();
                // innermost component first (as views: `[view]` = innermost)
                for path in views.iter().rev() {
                    if let Some(v) = bd_css::naming::view_names(path) {
                        for c in v.classes() {
                            if !d.classes.contains(&c) {
                                d.classes.push(c);
                            }
                        }
                        if d.attr("view").is_none() {
                            d.attrs.push(("view".into(), v.view));
                        }
                    }
                }
                d.state = n.state;
                d.external = id.0 as u64;
                let i = f.tree.add(parent, d);
                f.ids.push(id);
                f.index.insert(id, i);
                for &c in &n.children {
                    self.flatten_into(c, Some(i), &[], f);
                }
            }
        }
    }

    pub(crate) fn text_of(&self, id: NodeId) -> Option<&str> {
        match &self.get(id).kind {
            NodeKind::Text(t) => Some(t),
            _ => None,
        }
    }

    pub(crate) fn inline_style(&self, id: NodeId) -> Option<&str> {
        self.attr(id, "style")
    }

    pub(crate) fn attr(&self, id: NodeId, name: &str) -> Option<&str> {
        self.get(id).attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    pub(crate) fn handlers(&self, id: NodeId, kind: EventKind) -> Vec<Handler> {
        self.try_get(id).map(|n| n.handlers.iter().filter(|(k, _)| *k == kind).map(|(_, h)| h.clone()).collect()).unwrap_or_default()
    }

    pub(crate) fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.try_get(id).and_then(|n| n.parent)
    }

    pub(crate) fn is_live(&self, id: NodeId) -> bool {
        self.try_get(id).is_some()
    }

    pub(crate) fn kind_of(&self, id: NodeId) -> Option<ElementKind> {
        match self.try_get(id)?.kind {
            NodeKind::Element(k) => Some(k),
            NodeKind::Text(_) => Some(ElementKind::Text),
            _ => None,
        }
    }
}
