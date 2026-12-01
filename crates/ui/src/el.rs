//! What a render returns: a description of elements and child components.
//! The runtime reconciles it into its retained tree (`tree`). This is the API
//! compiled `.svelte` code targets (docs/ui-framework.md §10).

use crate::events::{Event, EventKind};
use crate::reactive::State;
use crate::tree::NodeId;
use bd_css::element::ElementKind;
use std::any::{Any, TypeId};
use std::rc::Rc;

pub type Handler = Rc<dyn Fn(&Event)>;

/// Identifies an element among its siblings across renders.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Str(String),
    Int(u64),
}

impl From<&str> for Key {
    fn from(s: &str) -> Self {
        Key::Str(s.into())
    }
}
impl From<String> for Key {
    fn from(s: String) -> Self {
        Key::Str(s)
    }
}
impl From<u64> for Key {
    fn from(v: u64) -> Self {
        Key::Int(v)
    }
}
impl From<usize> for Key {
    fn from(v: usize) -> Self {
        Key::Int(v as u64)
    }
}
impl From<u32> for Key {
    fn from(v: u32) -> Self {
        Key::Int(v as u64)
    }
}
impl From<i32> for Key {
    fn from(v: i32) -> Self {
        Key::Int(v as u64)
    }
}

/// A component (compiled from a `.svelte` file, or written by hand).
pub trait Component: 'static {
    type Props: PartialEq + Clone + 'static;
    /// Rust type path; gives the component's classes like a Phoenix view
    /// (`inspector::ui::ElementRow` → `.element-row.ui.inspector`).
    const PATH: &'static str;
    /// The component's scoped `<style>`, already rewritten by the compiler
    /// (empty for hand-written components). Added once per `Ui`, at the
    /// lowest origin.
    const CSS: &'static str = "";
    /// Runs once per instance: create `$state`/`$derived`/`$effect` here
    /// (they belong to the instance). `props` is reactive.
    fn create(props: State<Self::Props>) -> Self;
    /// Runs on mount and whenever something it read changes.
    fn render(&self) -> El;
}

/// A child component in a description (type-erased).
pub(crate) trait AnyComponentSpec {
    fn component_type(&self) -> TypeId;
    fn path(&self) -> &'static str;
    /// Create the instance under the current owner: (instance, props state).
    fn create(&self) -> (Box<dyn AnyInstance>, Box<dyn Any>);
    /// Push new props into an existing instance's props state.
    fn update(&self, props_state: &dyn Any);
}

pub(crate) trait AnyInstance {
    fn render(&self) -> El;
}

struct Spec<C: Component> {
    props: C::Props,
}

impl<C: Component> AnyComponentSpec for Spec<C> {
    fn component_type(&self) -> TypeId {
        TypeId::of::<C>()
    }
    fn path(&self) -> &'static str {
        C::PATH
    }
    fn create(&self) -> (Box<dyn AnyInstance>, Box<dyn Any>) {
        let props = State::new(self.props.clone());
        (Box::new(Instance::<C>(C::create(props))), Box::new(props))
    }
    fn update(&self, props_state: &dyn Any) {
        if let Some(s) = props_state.downcast_ref::<State<C::Props>>() {
            s.set_if_changed(self.props.clone());
        }
    }
}

struct Instance<C>(C);

impl<C: Component> AnyInstance for Instance<C> {
    fn render(&self) -> El {
        self.0.render()
    }
}

pub(crate) enum ElKind {
    Element(ElementKind),
    /// bare text: a `text` node with content
    Text(String),
    Component(Box<dyn AnyComponentSpec>),
    /// several elements without a node of their own (a component returning
    /// more than one root, `{#each}` output)
    Fragment,
    /// a separately updated part of a render (`{#each}` row, `{#if}` body):
    /// re-runs alone when what it reads changes
    Block(Rc<dyn Fn() -> El>),
}

/// Two-way bindings on an element.
#[derive(Default)]
pub(crate) struct Binds {
    /// `bind:value` (inputs)
    pub value: Option<State<String>>,
    /// `bind:this`: the element's node id while mounted
    pub this: Option<State<Option<NodeId>>>,
}

/// One element, text run, component or fragment in a render's output.
pub struct El {
    pub(crate) kind: ElKind,
    pub(crate) key: Option<Key>,
    pub(crate) id: Option<String>,
    pub(crate) classes: Vec<String>,
    pub(crate) attrs: Vec<(String, String)>,
    pub(crate) handlers: Vec<(EventKind, Handler)>,
    pub(crate) binds: Binds,
    pub(crate) children: Vec<El>,
}

impl El {
    fn of(kind: ElKind) -> Self {
        El { kind, key: None, id: None, classes: vec![], attrs: vec![], handlers: vec![], binds: Binds::default(), children: vec![] }
    }

    /// A part of the render that updates on its own: only it re-runs when
    /// something it reads changes (compiled from `{#each}` rows and
    /// `{#if}` bodies). Re-runs too when the enclosing render re-runs.
    pub fn block(f: impl Fn() -> El + 'static) -> Self {
        Self::of(ElKind::Block(Rc::new(f)))
    }

    /// `bind:value={s}` on an `<input>`.
    pub fn bind_value(mut self, s: State<String>) -> Self {
        self.binds.value = Some(s);
        self
    }

    /// `bind:this={s}`: `s` holds the element's node id while it's mounted.
    pub fn bind_this(mut self, s: State<Option<NodeId>>) -> Self {
        self.binds.this = Some(s);
        self
    }

    pub fn new(kind: ElementKind) -> Self {
        Self::of(ElKind::Element(kind))
    }

    pub fn text(s: impl Into<String>) -> Self {
        Self::of(ElKind::Text(s.into()))
    }

    pub fn fragment(children: impl IntoIterator<Item = El>) -> Self {
        let mut e = Self::of(ElKind::Fragment);
        e.children = children.into_iter().collect();
        e
    }

    pub fn component<C: Component>(props: C::Props) -> Self {
        if !C::CSS.is_empty() {
            register_css(TypeId::of::<C>(), C::PATH, C::CSS);
        }
        Self::of(ElKind::Component(Box::new(Spec::<C> { props })))
    }

    pub fn key(mut self, k: impl Into<Key>) -> Self {
        self.key = Some(k.into());
        self
    }

    /// `id="…"` → `#id` in CSS.
    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn class(mut self, c: impl Into<String>) -> Self {
        for c in c.into().split_whitespace() {
            if !self.classes.iter().any(|x| x == c) {
                self.classes.push(c.to_owned());
            }
        }
        self
    }

    /// `class:name={cond}`
    pub fn class_if(self, c: &str, cond: bool) -> Self {
        if cond { self.class(c) } else { self }
    }

    pub fn attr(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        let k = k.into();
        let v = v.into();
        match self.attrs.iter_mut().find(|(a, _)| *a == k) {
            Some(e) => e.1 = v,
            None => self.attrs.push((k, v)),
        }
        self
    }

    /// Inline `style="…"` (declarations; `style:prop={v}` appends one).
    pub fn style(self, decls: impl Into<String>) -> Self {
        let mut s = self.attrs.iter().find(|(k, _)| k == "style").map(|(_, v)| v.clone()).unwrap_or_default();
        if !s.is_empty() && !s.trim_end().ends_with(';') {
            s.push(';');
        }
        s.push_str(&decls.into());
        self.attr("style", s)
    }

    /// `{...rest}`: apply a component's undeclared attributes here.
    pub fn spread(mut self, r: &crate::props::Rest) -> Self {
        if let Some(id) = &r.id {
            self.id = Some(id.clone());
        }
        for c in &r.classes {
            self = self.class(c.as_str());
        }
        for (k, v) in &r.attrs {
            self = if k == "style" { self.style(v.as_str()) } else { self.attr(k.as_str(), v.as_str()) };
        }
        for (kind, cb) in &r.handlers {
            let cb = cb.clone();
            self = self.on(*kind, move |e| cb.call(e.clone()));
        }
        self
    }

    pub fn on(mut self, kind: EventKind, f: impl Fn(&Event) + 'static) -> Self {
        self.handlers.push((kind, Rc::new(f)));
        self
    }

    pub fn onmousemove(self, f: impl Fn(&Event) + 'static) -> Self {
        self.on(EventKind::MouseMove, f)
    }

    pub fn onmouseenter(self, f: impl Fn(&Event) + 'static) -> Self {
        self.on(EventKind::MouseEnter, f)
    }

    pub fn onmouseleave(self, f: impl Fn(&Event) + 'static) -> Self {
        self.on(EventKind::MouseLeave, f)
    }

    pub fn onclick(self, f: impl Fn(&Event) + 'static) -> Self {
        self.on(EventKind::Click, f)
    }

    pub fn onkeydown(self, f: impl Fn(&Event) + 'static) -> Self {
        self.on(EventKind::KeyDown, f)
    }

    /// Inputs: after every edit (`e.value` is the new value).
    pub fn oninput(self, f: impl Fn(&Event) + 'static) -> Self {
        self.on(EventKind::Input, f)
    }

    /// Inputs: Enter, or focus leaving after an edit.
    pub fn onchange(self, f: impl Fn(&Event) + 'static) -> Self {
        self.on(EventKind::Change, f)
    }

    pub fn onwheel(self, f: impl Fn(&Event) + 'static) -> Self {
        self.on(EventKind::Wheel, f)
    }

    pub fn onfocus(self, f: impl Fn(&Event) + 'static) -> Self {
        self.on(EventKind::Focus, f)
    }

    pub fn onblur(self, f: impl Fn(&Event) + 'static) -> Self {
        self.on(EventKind::Blur, f)
    }

    pub fn child(mut self, c: El) -> Self {
        self.children.push(c);
        self
    }

    pub fn children(mut self, cs: impl IntoIterator<Item = El>) -> Self {
        self.children.extend(cs);
        self
    }
}

/// `div()`, `text()`… for hand-written components and tests.
pub mod tags {
    use super::El;
    use bd_css::element::ElementKind as K;
    pub fn div() -> El {
        El::new(K::Div)
    }
    pub fn text(s: impl Into<String>) -> El {
        El::new(K::Text).child(El::text(s))
    }
    pub fn svg(src: impl Into<String>) -> El {
        El::new(K::Svg).attr("src", src)
    }
    pub fn image(src: impl Into<String>) -> El {
        El::new(K::Img).attr("src", src)
    }
    pub fn input() -> El {
        El::new(K::Input)
    }
}

// ------------------------------------------------------------------ context

use std::cell::RefCell;
use std::collections::HashMap;

pub(crate) type Contexts = HashMap<TypeId, Rc<dyn Any>>;

thread_local! {
    /// (inherited from ancestors, set by the component being created)
    pub(crate) static CREATING: RefCell<Option<(Rc<Contexts>, Contexts)>> = const { RefCell::new(None) };
}

/// `setContext`: make `v` available to this component's descendants
/// (call while the component is being created, like Svelte).
pub fn set_context<T: 'static>(v: T) {
    CREATING.with(|c| match c.borrow_mut().as_mut() {
        Some((_, own)) => {
            own.insert(TypeId::of::<T>(), Rc::new(v));
        }
        None => panic!("set_context outside component creation"),
    });
}

/// `getContext`: the nearest ancestor's value of type `T`.
pub fn get_context<T: Clone + 'static>() -> Option<T> {
    CREATING.with(|c| {
        let c = c.borrow();
        let (inherited, own) = c.as_ref()?;
        own.get(&TypeId::of::<T>()).or_else(|| inherited.get(&TypeId::of::<T>())).and_then(|v| v.downcast_ref::<T>()).cloned()
    })
}

// ------------------------------------------------------------------ component CSS

/// (registered component types, (path, css) in first-use order)
type CssRegistry = (std::collections::HashSet<TypeId>, Vec<(&'static str, &'static str)>);

thread_local! {
    /// Component stylesheets in first-use order (append-only), and which
    /// component types are in it.
    static CSS: std::cell::RefCell<CssRegistry> = Default::default();
}

fn register_css(t: TypeId, path: &'static str, css: &'static str) {
    CSS.with(|c| {
        let mut c = c.borrow_mut();
        if c.0.insert(t) {
            c.1.push((path, css));
        }
    });
}

/// Component stylesheets registered after the first `from` (a `Ui` keeps
/// how many it has added).
pub(crate) fn component_css_since(from: usize) -> Vec<(&'static str, &'static str)> {
    CSS.with(|c| c.borrow().1.get(from..).map(<[_]>::to_vec).unwrap_or_default())
}
