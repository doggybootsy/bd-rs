//! Prop types used by compiled components (docs/ui-framework.md §4).

use crate::el::El;
use std::rc::Rc;

/// A callback prop (`onselect: Callback<u64>`). Compares by identity, so a
/// parent passing a new closure re-renders the child with it.
pub struct Callback<A = ()>(Rc<dyn Fn(A)>);

impl<A> Callback<A> {
    pub fn new(f: impl Fn(A) + 'static) -> Self {
        Callback(Rc::new(f))
    }
    pub fn call(&self, a: A) {
        (self.0)(a)
    }
}
impl<A> Clone for Callback<A> {
    fn clone(&self) -> Self {
        Callback(self.0.clone())
    }
}
impl<A> PartialEq for Callback<A> {
    fn eq(&self, o: &Self) -> bool {
        Rc::ptr_eq(&self.0, &o.0)
    }
}
impl<A> std::fmt::Debug for Callback<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Callback")
    }
}

/// A snippet prop: markup passed to a component (`children: Snippet`, or
/// `row: Snippet<Node>` rendered with `{@render row(node)}`).
pub struct Snippet<A = ()>(Rc<dyn Fn(A) -> El>);

impl<A> Snippet<A> {
    pub fn new(f: impl Fn(A) -> El + 'static) -> Self {
        Snippet(Rc::new(f))
    }
    pub fn render_with(&self, a: A) -> El {
        (self.0)(a)
    }
}
impl Snippet<()> {
    pub fn render(&self) -> El {
        (self.0)(())
    }
}
impl<A> Clone for Snippet<A> {
    fn clone(&self) -> Self {
        Snippet(self.0.clone())
    }
}
impl<A> PartialEq for Snippet<A> {
    fn eq(&self, o: &Self) -> bool {
        Rc::ptr_eq(&self.0, &o.0)
    }
}
impl<A> std::fmt::Debug for Snippet<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Snippet")
    }
}

/// Conversions a parent's attribute value goes through on its way into a
/// child's prop: the value itself, `"text"` for `String`/`Option<String>`,
/// `v` for `Option<T>`, and a closure for a `Callback`.
pub trait IntoProp<T> {
    fn into_prop(self) -> T;
}
impl<T> IntoProp<T> for T {
    fn into_prop(self) -> T {
        self
    }
}
impl IntoProp<String> for &str {
    fn into_prop(self) -> String {
        self.to_owned()
    }
}
impl IntoProp<Option<String>> for &str {
    fn into_prop(self) -> Option<String> {
        Some(self.to_owned())
    }
}
impl<T> IntoProp<Option<T>> for T {
    fn into_prop(self) -> Option<T> {
        Some(self)
    }
}
impl<A, F: Fn(A) + 'static> IntoProp<Callback<A>> for F {
    fn into_prop(self) -> Callback<A> {
        Callback::new(self)
    }
}
impl<A, F: Fn(A) + 'static> IntoProp<Option<Callback<A>>> for F {
    fn into_prop(self) -> Option<Callback<A>> {
        Some(Callback::new(self))
    }
}

/// Marker for the typed props builders the compiler generates: a required
/// prop's type parameter is `<name>_is_missing` (a per-component type) until
/// its setter ran, then `Set`.
pub struct Set;

/// Implemented by a props builder once every required prop is set.
#[diagnostic::on_unimplemented(message = "missing required prop(s): see the `…_is_missing` types in `{Self}`", label = "set every required prop on this component")]
pub trait Complete {}

// ------------------------------------------------------------------ $bindable

/// A `$bindable` prop's handle: the parent's state if it used
/// `bind:prop={x}`, else the child's own fallback (created once per instance).
pub fn bound<T>(from_parent: Option<crate::State<T>>, own: crate::State<T>) -> crate::State<T> {
    from_parent.unwrap_or(own)
}

// ------------------------------------------------------------------ {#key}

/// `{#key v}`: content is recreated when this changes.
pub fn key_of<T: std::hash::Hash + ?Sized>(v: &T) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

// ------------------------------------------------------------------ ..rest

/// Attributes a parent set on a component that aren't its declared props
/// (`class`, `id`, `style`, other attributes, DOM events). Available to the
/// component as `..rest` (spread with `{...rest}`); applied to its root
/// element when it doesn't take `..rest`.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Rest {
    pub id: Option<String>,
    pub classes: Vec<String>,
    /// includes `style` (declarations, appended in order)
    pub attrs: Vec<(String, String)>,
    pub handlers: Vec<(crate::EventKind, Callback<crate::Event>)>,
}

impl Rest {
    pub fn is_empty(&self) -> bool {
        self.id.is_none() && self.classes.is_empty() && self.attrs.is_empty() && self.handlers.is_empty()
    }
    pub fn class(&mut self, c: impl Into<String>) {
        self.classes.extend(c.into().split_whitespace().map(str::to_owned));
    }
    pub fn style(&mut self, decls: impl Into<String>) {
        self.attrs.push(("style".into(), decls.into()));
    }
    pub fn attr(&mut self, k: impl Into<String>, v: impl Into<String>) {
        self.attrs.push((k.into(), v.into()));
    }
    pub fn on(&mut self, kind: crate::EventKind, h: Callback<crate::Event>) {
        self.handlers.push((kind, h));
    }
    /// Another component's rest forwarded (`<Child {...rest}>`).
    pub fn extend(&mut self, o: Rest) {
        if o.id.is_some() {
            self.id = o.id;
        }
        self.classes.extend(o.classes);
        self.attrs.extend(o.attrs);
        self.handlers.extend(o.handlers);
    }
}
