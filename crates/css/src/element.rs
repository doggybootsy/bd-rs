//! Phase B element model: what a real GPUI element contributes to its style
//! node. Shared by the runtime's style tree, the inspector and (later) BD's
//! own GPUI UI, so every consumer derives selectors the same way.
//!
//! | GPUI                                   | style node                                   |
//! |----------------------------------------|----------------------------------------------|
//! | element type (`Div`, `StyledText`, …)  | tag (`div`, `text`, `img`, `svg`, …)         |
//! | own `ElementId::Name("message")`       | `#message`                                   |
//! | `ElementId::NamedInteger("row", 42)`   | `#row[gpui-index="42"]`                      |
//! | `ElementId::Integer(42)`               | `[gpui-index="42"]` (no `#id`)               |
//! | global id path (named parts only)      | `[gpui-path="chat/message-list/message"]`    |
//! | `.group("friend-row")`                 | `.friend-row`                                |
//! | views whose root this element is       | view + module classes, `[view="…"]`          |
//!
//! Ids are local names, not unique (docs/css-engine.md §3.0); numbers never
//! become part of a name. All names are Phoenix's own; nothing is invented.

use crate::owned::NodeData;
use std::hash::{Hash, Hasher};

/// GPUI element kinds BetterDiscord can tell apart, named after the element
/// types in Phoenix's GPUI fork.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ElementKind {
    #[default]
    Div,
    /// `StyledText`, `InteractiveText`, `&str`/`SharedString` children
    Text,
    Img,
    Svg,
    Canvas,
    Anchored,
    Surface,
    Deferred,
    /// `uniform_list`, `list`
    List,
    Video,
    /// bd_ui's text input (Phoenix's inputs are custom elements)
    Input,
    /// a box that exists only in GPUI's layout engine, with no element of
    /// its own (Discord's `mana_html` lays out and draws it): selectable for
    /// structure, not styled through GPUI
    Box,
}

impl ElementKind {
    pub const ALL: [ElementKind; 12] = [
        Self::Div,
        Self::Text,
        Self::Img,
        Self::Svg,
        Self::Canvas,
        Self::Anchored,
        Self::Surface,
        Self::Deferred,
        Self::List,
        Self::Video,
        Self::Input,
        Self::Box,
    ];

    /// Tag name in selectors.
    pub fn tag(self) -> &'static str {
        match self {
            Self::Div => "div",
            Self::Text => "text",
            Self::Img => "img",
            Self::Svg => "svg",
            Self::Canvas => "canvas",
            Self::Anchored => "anchored",
            Self::Surface => "surface",
            Self::Deferred => "deferred",
            Self::List => "list",
            Self::Video => "video",
            Self::Input => "input",
            Self::Box => "box",
        }
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.tag() == tag)
    }

    /// Tag for an element type that isn't one of GPUI's basic kinds
    /// (Phoenix's own `impl Element`s, animations, …): GPUI's kind when it is
    /// one, else guessed from the name (`OneText` → text), else `div`.
    pub fn for_custom_type(path: &str) -> Self {
        if let Some(k) = Self::from_type_path(path) {
            return k;
        }
        let last = path.split('<').next().unwrap_or(path).rsplit("::").next().unwrap_or(path);
        if last.contains("Text") || last.ends_with("Para") {
            Self::Text
        } else if last.contains("Image") || last.ends_with("Img") {
            Self::Img
        } else if last.contains("Video") {
            Self::Video
        } else {
            Self::Div
        }
    }

    /// Kind for a GPUI element type path (`gpui::elements::div::Div`), or
    /// `None` for types that aren't one of GPUI's own elements.
    pub fn from_type_path(path: &str) -> Option<Self> {
        let p = path.strip_prefix("gpui::elements::")?;
        Some(match p.split('<').next()? {
            "div::Div" | "div::Stateful" => Self::Div,
            "text::StyledText" | "text::InteractiveText" => Self::Text,
            "img::Img" => Self::Img,
            "svg::Svg" => Self::Svg,
            "canvas::Canvas" => Self::Canvas,
            "anchored::Anchored" => Self::Anchored,
            "surface::Surface" => Self::Surface,
            "deferred::Deferred" => Self::Deferred,
            "uniform_list::UniformList" | "list::List" => Self::List,
            "video::Video" => Self::Video,
            _ => return None,
        })
    }
}

/// One part of a GPUI `ElementId` (the variants that carry names or
/// numbers; the rest only matter for uniqueness).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum IdPart {
    Name(String),
    Integer(u64),
    NamedInteger(String, u64),
    /// `View`, `FocusHandle`, `Uuid`, `Path`, `CodeLocation`, …: no stable
    /// name; the label is the variant for the inspector.
    Other(String),
}

impl IdPart {
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Name(n) | Self::NamedInteger(n, _) => Some(n),
            _ => None,
        }
    }
    pub fn index(&self) -> Option<u64> {
        match self {
            Self::Integer(i) | Self::NamedInteger(_, i) => Some(*i),
            _ => None,
        }
    }
}

impl std::fmt::Display for IdPart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Name(n) => f.write_str(n),
            Self::Integer(i) => write!(f, "{i}"),
            Self::NamedInteger(n, i) => write!(f, "{n}-{i}"),
            Self::Other(v) => write!(f, "<{v}>"),
        }
    }
}

/// Everything GPUI tells us about one element.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    pub kind: ElementKind,
    /// Global id path from the window root; empty when the element has no
    /// id of its own (GPUI only builds one for elements with an id). The last
    /// part is the element's own id.
    pub id_path: Vec<IdPart>,
    /// `.group(…)` names
    pub groups: Vec<String>,
    /// Rust type paths of the views this element is the root of, outermost
    /// first (a view can render another view directly). All add classes;
    /// `[view]` is the innermost.
    pub views: Vec<String>,
    /// Rust type paths of the components (`RenderOnce`) whose `render`
    /// returned this element, outermost first. All add classes;
    /// `[component]` is the innermost.
    pub components: Vec<String>,
    /// Rust type paths of Phoenix's own element types (`impl Element`) this
    /// node is, or that wrap it (wrappers fold into their only child),
    /// outermost first. All add classes; `[element]` is the innermost.
    pub elements: Vec<String>,
}

impl Identity {
    pub fn own_id(&self) -> Option<&IdPart> {
        self.id_path.last()
    }

    /// Named parts of the id path joined with `/` (`chat/message-list/row`).
    pub fn gpui_path(&self) -> Option<String> {
        let parts: Vec<&str> = self.id_path.iter().filter_map(IdPart::name).collect();
        (!parts.is_empty()).then(|| parts.join("/"))
    }

    /// A fresh style node for this element.
    pub fn to_node(&self) -> NodeData {
        let mut n = NodeData::new(self.kind.tag());
        self.apply(&mut n);
        n
    }

    /// Set tag, id, classes and the generated attributes on `n` (keeps any
    /// attributes already there, e.g. AccessKit ones).
    pub fn apply(&self, n: &mut NodeData) {
        n.tag = self.kind.tag().to_owned();
        n.id = self.own_id().and_then(IdPart::name).map(str::to_owned);
        if let Some(i) = self.own_id().and_then(IdPart::index) {
            set_attr(n, "gpui-index", i.to_string());
        }
        if let Some(p) = self.gpui_path() {
            set_attr(n, "gpui-path", p);
        }
        for v in self.views.iter().rev().filter_map(|v| crate::naming::view_names(v)) {
            for c in v.classes() {
                push_class(n, c);
            }
            if n.attr("view").is_none() {
                set_attr(n, "view", v.view);
            }
        }
        for c in self.components.iter().rev().filter_map(|c| crate::naming::view_names(c)) {
            for cl in c.classes() {
                push_class(n, cl);
            }
            if n.attr("component").is_none() {
                set_attr(n, "component", c.view);
            }
        }
        for e in self.elements.iter().rev().filter_map(|e| crate::naming::view_names(e)) {
            for cl in e.classes() {
                push_class(n, cl);
            }
            if n.attr("element").is_none() {
                set_attr(n, "element", e.view);
            }
        }
        for g in &self.groups {
            if !g.is_empty() {
                push_class(n, g.clone());
            }
        }
    }
}

fn set_attr(n: &mut NodeData, k: &str, v: String) {
    match n.attrs.iter_mut().find(|(a, _)| a == k) {
        Some(e) => e.1 = v,
        None => n.attrs.push((k.to_owned(), v)),
    }
}

fn push_class(n: &mut NodeData, c: String) {
    if !n.classes.contains(&c) {
        n.classes.push(c);
    }
}

/// AccessKit data merged into a GPUI element's node: attributes and states
/// only. The tag stays the real element kind.
pub fn apply_a11y(n: &mut NodeData, ax_role: &str, label: Option<&str>, title: Option<&str>, value: Option<&str>, states: &[String]) {
    let mut set = |k: &str, v: &str| {
        if !n.attrs.iter().any(|(a, _)| a == k) {
            n.attrs.push((k.to_owned(), v.to_owned()));
        }
    };
    set("role", &crate::a11y::role_name(ax_role));
    for (k, v) in [("aria-label", label), ("title", title), ("value", value)] {
        if let Some(v) = v.filter(|v| !v.is_empty()) {
            set(k, v);
        }
    }
    n.state |= crate::a11y::state_bits(states);
}

/// Key for an element that survives re-renders: derived from the parent's
/// key and the element's own names, never from addresses. Elements with an
/// id are keyed by it (so reordering siblings keeps their keys); others by
/// kind and position among their parent's id-less children of that kind.
pub fn child_key(parent: u64, kind: ElementKind, own_id: Option<&IdPart>, ordinal: u32) -> u64 {
    let mut h = Fnv(0xcbf2_9ce4_8422_2325);
    parent.hash(&mut h);
    kind.hash(&mut h);
    match own_id {
        Some(id) => {
            1u8.hash(&mut h);
            id.hash(&mut h);
        }
        None => {
            0u8.hash(&mut h);
            ordinal.hash(&mut h);
        }
    }
    h.finish().max(1)
}

/// FNV-1a: deterministic across runs and processes (runtime and inspector
/// compute the same keys).
struct Fnv(u64);

impl Hasher for Fnv {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ b as u64).wrapping_mul(0x0100_0000_01b3);
        }
    }
}

/// Key of a window's root element.
pub fn root_key(window: u64) -> u64 {
    child_key(window, ElementKind::Div, None, 0)
}
