//! The inspector's state and its connection to BetterDiscord, as reactive
//! values the `.svelte` components read (`get_context::<Session>()`).
//!
//! Network messages arrive on a reader thread, which wakes a bd_ui task
//! ([`Session::run`]); everything else happens on the UI thread.

use crate::client::Client;
use crate::wake::{Notify, sleep};
use bd_css::owned::OwnedTree;
use bd_ui::State;
use devtools_protocol::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Shared data passed as a prop: compares by identity (cheap), not content.
pub struct Shared<T>(pub Rc<T>);

impl<T> Shared<T> {
	pub fn new(v: T) -> Self {
		Shared(Rc::new(v))
	}
}
impl<T> Clone for Shared<T> {
	fn clone(&self) -> Self {
		Shared(self.0.clone())
	}
}
impl<T> PartialEq for Shared<T> {
	fn eq(&self, o: &Self) -> bool {
		Rc::ptr_eq(&self.0, &o.0)
	}
}
impl<T> std::ops::Deref for Shared<T> {
	type Target = T;
	fn deref(&self) -> &T {
		&self.0
	}
}

/// The Elements sidebar's panes (Chrome's Styles/Computed/… row).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
	Properties,
	Component,
	Layout,
}

pub const SIDES: [(Side, &str); 3] = [
	(Side::Properties, "Properties"),
	(Side::Component, "Component"),
	(Side::Layout, "Layout"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
	Elements,
	Views,
	Console,
	Css,
	Plugins,
	Runtime,
}

pub const TABS: [(Tab, &str); 6] = [
	(Tab::Elements, "Elements"),
	(Tab::Views, "Native views"),
	(Tab::Console, "Console"),
	(Tab::Css, "CSS"),
	(Tab::Plugins, "Plugins"),
	(Tab::Runtime, "Runtime"),
];

pub const LEVELS: [&str; 5] = ["TRACE", "DEBUG", "INFO", "WARN", "ERROR"];

pub fn level_idx(l: &str) -> usize {
	LEVELS.iter().position(|x| *x == l).unwrap_or(2)
}

/// One rule on the CSS tab: `selector { declarations }`.
#[derive(Clone, Copy, PartialEq)]
pub struct CssRule {
	pub selector: State<String>,
	pub decls: State<String>,
	pub on: State<bool>,
}

impl CssRule {
	pub fn new(selector: &str, decls: &str, on: bool) -> CssRule {
		CssRule { selector: State::new(selector.into()), decls: State::new(decls.into()), on: State::new(on) }
	}
}

/// What the CSS engine makes of a rule, against the current element tree.
#[derive(Clone, PartialEq)]
pub struct CssReport {
	/// elements the selector matches, or why it doesn't parse
	pub matches: Result<usize, String>,
	/// (is an error, message): parse errors, then per-declaration notes
	pub notes: Vec<(bool, String)>,
	/// declarations the engine understood
	pub ok_decls: usize,
}

/// Check one rule: parse `selector { decls }` with the real parser and match
/// the selector against the style tree.
pub fn css_report(style: &StyleTree, selector: &str, decls: &str) -> CssReport {
	let selector = selector.trim();
	let matches = if selector.is_empty() { Ok(0) } else { style.query(selector).map(|m| m.len()) };
	let mut notes = vec![];
	let mut ok_decls = 0;
	if !selector.is_empty() || !decls.trim().is_empty() {
		let sheet = bd_css::stylesheet::Stylesheet::parse(&format!("{} {{ {} }}", if selector.is_empty() { "*" } else { selector }, decls), &Default::default());
		notes.extend(sheet.errors.iter().map(|e| (true, e.message.clone())));
		notes.extend(sheet.warnings.iter().map(|e| (false, e.message.clone())));
		for r in &sheet.rules {
			if let bd_css::stylesheet::Rule::Style(st) = r {
				for d in &st.decls {
					match &d.parsed {
						bd_css::stylesheet::DeclValue::Unsupported(why) => notes.push((false, format!("{}: not applied ({why})", d.name))),
						_ => ok_decls += 1,
					}
				}
			}
		}
	}
	CssReport { matches, notes, ok_decls }
}

/// The inspector's own settings: `inspector-settings.json` beside the
/// discovery file.
pub struct Settings {
	pub stacked_boundaries: bool,
	pub hide_layout_boxes: bool,
	/// CSS tab: (selector, declarations, enabled)
	pub css_rules: Vec<(String, String, bool)>,
}

impl Settings {
	fn path(discovery: &std::path::Path) -> PathBuf {
		discovery.with_file_name("inspector-settings.json")
	}

	/// Saved settings; defaults for anything missing.
	pub fn load(discovery: &std::path::Path) -> Settings {
		let v: Value = std::fs::read(Self::path(discovery)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
		Settings {
			stacked_boundaries: v["stacked_boundaries"].as_bool().unwrap_or(true),
			hide_layout_boxes: v["hide_layout_boxes"].as_bool().unwrap_or(false),
			css_rules: v["css_rules"]
				.as_array()
				.map(|a| {
					a.iter()
						.filter_map(|r| Some((r[0].as_str()?.to_owned(), r[1].as_str()?.to_owned(), r[2].as_bool().unwrap_or(true))))
						.collect()
				})
				.unwrap_or_default(),
		}
	}

	pub fn save(&self, discovery: &std::path::Path) {
		let v = json!({ "stacked_boundaries": self.stacked_boundaries, "hide_layout_boxes": self.hide_layout_boxes, "css_rules": self.css_rules });
		if let Ok(b) = serde_json::to_vec_pretty(&v) {
			let _ = std::fs::write(Self::path(discovery), b);
		}
	}
}

/// Where a view or component starts (shown like Chrome's `#document` in an
/// iframe): the element below it is what its `render` returned.
#[derive(Clone, PartialEq)]
pub struct Boundary {
	/// `view` or `component`
	pub kind: &'static str,
	/// type name (`DmRowView`)
	pub name: String,
	/// its module (`discord_desktop::ui::sidebar::dm_row_view`)
	pub module: String,
}

impl Boundary {
	fn new(kind: &'static str, path: &str) -> Boundary {
		let base = path.split('<').next().unwrap_or(path);
		let (module, name) = base.rsplit_once("::").unwrap_or(("", base));
		// generic arguments stay on the name (`List<Row>` → `List<…>`)
		let name = if base.len() < path.len() { format!("{name}<…>") } else { name.to_owned() };
		Boundary { kind, name, module: module.to_owned() }
	}
}

/// An element of Phoenix's GPUI tree (`gpui.tree`), children shared.
pub struct ENode {
	/// the element's GPUI key (stable across frames)
	pub id: u64,
	pub data: GpuiNode,
	/// window points (content view, top-left origin)
	pub frame: [f64; 4],
	pub children: Vec<Shared<ENode>>,
	/// what Find searches: tag, id path, classes, view/component paths
	pub text: String,
	/// the element as CSS sees it (tag, #id, classes, attributes)
	pub css: bd_css::owned::NodeData,
	/// text content (GPUI's text isn't captured yet)
	pub content: Option<String>,
	/// views, then components, starting at this element (outermost first)
	pub boundaries: Vec<Boundary>,
	/// a `box`: only a node in GPUI's layout engine, no element of its own
	pub layout_box: bool,
}

impl ENode {
	fn from(mut n: GpuiNode) -> Shared<ENode> {
		let kids = std::mem::take(&mut n.children);
		let mut css = n.identity().to_node();
		css.external = n.key;
		let mut text = format!("{} {}", css.tag, css.classes.join(" "));
		if let Some(t) = &n.text {
			text += &format!(" {t}");
		}
		if let Some(i) = &css.id {
			text += &format!(" #{i}");
		}
		for p in n.views.iter().chain(&n.components).chain(&n.elements) {
			text += &format!(" {p}");
		}
		let boundaries = n.views.iter().map(|v| Boundary::new("view", v)).chain(n.components.iter().map(|c| Boundary::new("component", c))).collect();
		let content = n.text.clone();
		let layout_box = css.tag == "box";
		Shared::new(ENode {
			layout_box,
			boundaries,
			id: n.key,
			frame: n.bounds.map(|b| b.map(f64::from)).unwrap_or_default(),
			children: kids.into_iter().map(ENode::from).collect(),
			data: n,
			text,
			content,
			css,
		})
	}

	/// `div.a.b#id`, for breadcrumbs.
	pub fn crumb(&self) -> String {
		let mut s = self.css.tag.clone();
		if let Some(i) = &self.css.id {
			s += &format!("#{i}");
		}
		for c in self.css.classes.iter().take(2) {
			s += &format!(".{c}");
		}
		s
	}

	/// Attributes as the tree shows them: `id`, `class`, then the rest
	/// (minus the long Rust paths in `view`/`component`/`element`, shown in the sidebar).
	pub fn attrs(&self) -> Vec<(String, String)> {
		let mut out = vec![];
		if let Some(i) = &self.css.id {
			out.push(("id".into(), i.clone()));
		}
		if !self.css.classes.is_empty() {
			out.push(("class".into(), self.css.classes.join(" ")));
		}
		for (k, v) in &self.css.attrs {
			if !matches!(k.as_str(), "view" | "component" | "element") {
				out.push((k.clone(), v.clone()));
			}
		}
		out
	}
}

pub struct EWindow {
	pub title: String,
	pub truncated: bool,
	pub root: Shared<ENode>,
}

/// A native (AppKit) view, children shared.
pub struct VNode {
	pub data: ViewNode,
	pub children: Vec<Shared<VNode>>,
}

impl VNode {
	fn from(mut n: ViewNode) -> Shared<VNode> {
		let kids = std::mem::take(&mut n.children);
		Shared::new(VNode {
			children: kids.into_iter().map(VNode::from).collect(),
			data: n,
		})
	}
}

pub struct VWindow {
	pub title: String,
	pub key: bool,
	pub root: Shared<VNode>,
}

/// The element tree as the CSS engine sees it (selectors, queries).
#[derive(Default)]
pub struct StyleTree {
	pub tree: OwnedTree,
	/// element id → node index
	pub index: HashMap<u64, usize>,
}

impl StyleTree {
	fn build(windows: &[EWindow]) -> StyleTree {
		fn add(t: &mut OwnedTree, idx: &mut HashMap<u64, usize>, parent: Option<usize>, n: &ENode) {
			let i = t.add(parent, n.css.clone());
			idx.insert(n.id, i);
			for c in &n.children {
				add(t, idx, Some(i), c);
			}
		}
		let mut s = StyleTree::default();
		for w in windows {
			add(&mut s.tree, &mut s.index, None, &w.root);
		}
		s
	}

	/// Element ids matching a selector (`Err`: the parse error).
	pub fn query(&self, q: &str) -> Result<HashSet<u64>, String> {
		let sel = bd_css::query::parse(q)?;
		Ok(bd_css::query::query_all(&self.tree, &sel)
			.into_iter()
			.map(|i| self.tree.nodes[i].external)
			.collect())
	}
}

#[derive(Clone, Copy)]
enum Pending {
	Hello,
	Info,
	Tree,
	Elements,
	Plugins,
	Logs,
	Ignore,
}

struct Inner {
	discovery: PathBuf,
	client: Option<Client>,
	pending: HashMap<u64, Pending>,
	last_refresh: Instant,
	/// last element / view tree responses: an unchanged refresh changes nothing
	last_elements: Value,
	last_views: Value,
}

/// Everything the UI shows, as reactive state, plus the connection.
#[derive(Clone)]
pub struct Session {
	pub status: State<String>,
	pub connected: State<bool>,
	pub tab: State<Tab>,
	pub auto_refresh: State<bool>,
	pub info: State<Option<RuntimeInfo>>,
	// native views
	pub views: State<Shared<Vec<VWindow>>>,
	pub view_selected: State<Option<u64>>,
	/// expanded (true) / collapsed (false) overrides; default: expanded
	pub view_open: State<HashMap<u64, bool>>,
	// elements
	pub elements: State<Shared<Vec<EWindow>>>,
	pub style: State<Shared<StyleTree>>,
	pub el_selected: State<Option<u64>>,
	/// expanded/collapsed overrides; default: the first 4 levels expanded
	pub el_open: State<HashMap<u64, bool>>,
	pub el_filter: State<String>,
	pub el_query: State<String>,
	pub picking: State<bool>,
	/// bumped on each pick: the picked row scrolls into view (`reveal`)
	pub picks: State<u64>,
	/// Elements sidebar: which pane, and its width
	pub side: State<Side>,
	pub side_w: State<f32>,
	pub hover: State<Option<PickEvent>>,
	pub copied: State<bool>,
	/// Elements tree: one row per view/component where it starts (true), or
	/// one line with all of them (false). Saved in the settings file.
	pub stacked_boundaries: State<bool>,
	/// Elements tree: show layout boxes (`box`: no GPUI element) or only
	/// their contents. Saved in the settings file.
	pub hide_layout_boxes: State<bool>,
	/// CSS tab: the rules being written (saved in the settings file)
	pub css_rules: State<Vec<CssRule>>,
	// console, plugins
	pub logs: State<Vec<LogLine>>,
	pub log_filter: State<String>,
	pub min_level: State<usize>,
	pub plugins: State<Vec<PluginEntry>>,
	inner: Rc<RefCell<Inner>>,
	notify: Arc<Notify>,
}

impl Session {
	/// Save the user's settings (next to the discovery file).
	pub fn save_settings(&self) {
		let discovery = self.inner.borrow().discovery.clone();
		let css_rules = self.css_rules.get().iter().map(|r| (r.selector.get(), r.decls.get(), r.on.get())).collect();
		Settings { stacked_boundaries: self.stacked_boundaries.get(), hide_layout_boxes: self.hide_layout_boxes.get(), css_rules }.save(&discovery);
	}

	/// Create the state (call from a component's `create`, which owns it).
	pub fn new(discovery: PathBuf) -> Session {
		Session {
			status: State::new("not connected".into()),
			connected: State::new(false),
			tab: State::new(Tab::Elements),
			auto_refresh: State::new(true),
			info: State::new(None),
			views: State::new(Shared::new(vec![])),
			view_selected: State::new(None),
			view_open: State::new(HashMap::new()),
			elements: State::new(Shared::new(vec![])),
			style: State::new(Shared::new(StyleTree::default())),
			el_selected: State::new(None),
			el_open: State::new(HashMap::new()),
			el_filter: State::new(String::new()),
			el_query: State::new(String::new()),
			picking: State::new(false),
			picks: State::new(0),
			side: State::new(Side::Properties),
			side_w: State::new(360.0),
			hover: State::new(None),
			copied: State::new(false),
			stacked_boundaries: State::new(Settings::load(&discovery).stacked_boundaries),
			hide_layout_boxes: State::new(Settings::load(&discovery).hide_layout_boxes),
			css_rules: State::new(Settings::load(&discovery).css_rules.into_iter().map(|(s, d, on)| CssRule::new(&s, &d, on)).collect()),
			logs: State::new(vec![]),
			log_filter: State::new(String::new()),
			min_level: State::new(2),
			plugins: State::new(vec![]),
			inner: Rc::new(RefCell::new(Inner {
				discovery,
				client: None,
				pending: HashMap::new(),
				last_refresh: Instant::now(),
				last_elements: Value::Null,
				last_views: Value::Null,
			})),
			notify: Arc::new(Notify::default()),
		}
	}

	/// Background work (spawn once, from the owning component): handle
	/// messages as they arrive, and auto-refresh.
	pub fn run(&self) {
		let me = self.clone();
		bd_ui::spawn(async move {
			loop {
				me.notify.wait().await;
				me.pump();
			}
		});
		let me = self.clone();
		bd_ui::spawn(async move {
			loop {
				sleep(Duration::from_millis(500)).await;
				me.tick();
			}
		});
	}

	// ---------------------------------------------------------- connection

	pub fn connect(&self) {
		self.logs.set(vec![]);
		let notify = self.notify.clone();
		let path = self.inner.borrow().discovery.clone();
		let mut inner = self.inner.borrow_mut();
		inner.pending.clear();
		match Client::connect(&path, move || notify.notify()) {
			Ok(c) => {
				self.status.set(format!("connecting to pid {}…", c.discovery.pid));
				inner.client = Some(c);
				inner.pending.insert(1, Pending::Hello); // hello is always id 1
				self.connected.set(true);
			}
			Err(e) => {
				inner.client = None;
				self.status.set(short_status(&format!("{e:#}")));
				self.connected.set(false);
			}
		}
	}

	fn call(&self, method: &str, params: Value, kind: Pending) {
		let mut inner = self.inner.borrow_mut();
		let Some(c) = inner.client.as_mut() else { return };
		match c.send(method, params) {
			Ok(id) => {
				inner.pending.insert(id, kind);
			}
			Err(e) => {
				inner.client = None;
				drop(inner);
				self.status.set(short_status(&format!("send failed: {e}")));
				self.connected.set(false);
			}
		}
	}

	pub fn refresh(&self) {
		self.inner.borrow_mut().last_refresh = Instant::now();
		self.call("runtime.info", Value::Null, Pending::Info);
		match self.tab.get() {
			Tab::Views => self.call("views.tree", Value::Null, Pending::Tree),
			// the CSS tab matches its rules against the same tree
			Tab::Elements | Tab::Css => self.call("gpui.tree", Value::Null, Pending::Elements),
			Tab::Plugins => self.call("plugins.list", Value::Null, Pending::Plugins),
			_ => {}
		}
	}

	fn tick(&self) {
		let due = self.inner.borrow().last_refresh.elapsed() > Duration::from_secs(2);
		if due && self.connected.get() && self.auto_refresh.get() && !self.picking.get() {
			self.refresh();
		}
	}

	pub fn set_tab(&self, t: Tab) {
		if self.tab.get() != t {
			self.tab.set(t);
			self.refresh();
		}
	}

	/// Handle every message that arrived.
	fn pump(&self) {
		let msgs: Vec<ServerMsg> = match &self.inner.borrow().client {
			Some(c) => c.inbox.try_iter().collect(),
			None => return,
		};
		for m in msgs {
			match m {
				ServerMsg::Response { id, result, error } => {
					let kind = self.inner.borrow_mut().pending.remove(&id).unwrap_or(Pending::Ignore);
					if let Some(e) = error {
						// highlights and other fire-and-forget calls don't take over the status bar
						if matches!(kind, Pending::Ignore) {
							eprintln!("inspector: {e}");
							continue;
						}
						self.status.set(short_status(&format!("error: {e}")));
						if matches!(kind, Pending::Hello) {
							self.inner.borrow_mut().client = None;
							self.connected.set(false);
						}
						continue;
					}
					let v = result.unwrap_or(Value::Null);
					match kind {
						Pending::Hello => {
							self.status.set(format!("connected · pid {}", v["pid"]));
							self.call("logs.recent", Value::Null, Pending::Logs);
							self.call("logs.subscribe", Value::Null, Pending::Ignore);
							self.refresh();
						}
						Pending::Info => self.info.set(serde_json::from_value(v).ok()),
						Pending::Tree => {
							// auto-refresh: an identical tree would only re-render everything
							if std::mem::replace(&mut self.inner.borrow_mut().last_views, v.clone()) == v {
								continue;
							}
							let w: Vec<WindowNode> = serde_json::from_value(v).unwrap_or_default();
							self.views.set(Shared::new(
								w.into_iter()
									.map(|w| VWindow {
										title: w.title,
										key: w.key,
										root: VNode::from(w.root),
									})
									.collect(),
							));
						}
						Pending::Elements => {
							if std::mem::replace(&mut self.inner.borrow_mut().last_elements, v.clone()) == v {
								continue;
							}
							let w: Vec<GpuiWindow> = serde_json::from_value(v).unwrap_or_default();
							let w: Vec<EWindow> = w
								.into_iter()
								.map(|w| EWindow {
									title: format!("Window {}", w.ordinal + 1),
									truncated: false,
									root: ENode::from(w.root),
								})
								.collect();
							self.style.set(Shared::new(StyleTree::build(&w)));
							self.elements.set(Shared::new(w));
						}
						Pending::Plugins => self.plugins.set(serde_json::from_value(v).unwrap_or_default()),
						Pending::Logs => {
							let mut l: Vec<LogLine> = serde_json::from_value(v).unwrap_or_default();
							self.logs.update(|logs| {
								l.append(logs);
								*logs = l;
							});
						}
						Pending::Ignore => {}
					}
				}
				ServerMsg::Event { event, data } => match event.as_str() {
					"log" => {
						if let Ok(l) = serde_json::from_value(data) {
							self.logs.update(|logs| {
								logs.push(l);
								if logs.len() > 5000 {
									logs.drain(..1000);
								}
							});
						}
					}
					"pick.hover" => self.hover.set(serde_json::from_value(data).ok()),
					"pick.done" => {
						self.picking.set(false);
						self.hover.set(None);
						if let Ok(ev) = serde_json::from_value::<PickEvent>(data) {
							self.el_selected.set(Some(ev.id));
							self.picks.update(|n| *n += 1);
							self.el_open.update(|o| o.extend(ev.path.iter().map(|&id| (id, true))));
							self.tab.set(Tab::Elements);
							self.call("gpui.tree", Value::Null, Pending::Elements);
						}
					}
					"pick.cancelled" => {
						self.picking.set(false);
						self.hover.set(None);
					}
					"disconnected" => {
						self.status.set("disconnected (BetterDiscord quit?)".into());
						self.inner.borrow_mut().client = None;
						self.connected.set(false);
					}
					_ => {}
				},
			}
		}
	}

	// ---------------------------------------------------------- actions

	pub fn refresh_views(&self) {
		self.call("views.tree", Value::Null, Pending::Tree);
	}

	pub fn refresh_elements(&self) {
		self.call("gpui.tree", Value::Null, Pending::Elements);
	}

	pub fn refresh_plugins(&self) {
		self.call("plugins.list", Value::Null, Pending::Plugins);
	}

	pub fn select_view(&self, id: Option<u64>) {
		self.view_selected.set(id);
		self.call("views.highlight", json!({ "id": id }), Pending::Ignore);
	}

	pub fn select_element(&self, id: Option<u64>) {
		self.el_selected.set(id);
		self.call("gpui.highlight", json!({ "key": id }), Pending::Ignore);
	}

	/// Hovering a tree row highlights it in BetterDiscord; leaving the tree
	/// goes back to the selection.
	pub fn hover_element(&self, id: Option<u64>) {
		let id = id.or(self.el_selected.get());
		self.call("gpui.highlight", json!({ "key": id }), Pending::Ignore);
	}

	/// Root → selected element, as (id, `div.a#b`) for the breadcrumb bar.
	pub fn element_path(&self) -> Vec<(u64, String)> {
		fn walk(n: &Shared<ENode>, id: u64, path: &mut Vec<(u64, String)>) -> bool {
			path.push((n.id, n.crumb()));
			if n.id == id || n.children.iter().any(|c| walk(c, id, path)) {
				return true;
			}
			path.pop();
			false
		}
		let Some(id) = self.el_selected.get() else { return vec![] };
		let mut path = vec![];
		for w in self.elements.get().iter() {
			if walk(&w.root, id, &mut path) {
				break;
			}
		}
		path
	}

	pub fn toggle_pick(&self) {
		let on = !self.picking.get();
		self.picking.set(on);
		self.hover.set(None);
		self.call(if on { "pick.start" } else { "pick.stop" }, Value::Null, Pending::Ignore);
	}

	pub fn add_css_rule(&self) {
		self.css_rules.update(|v| v.push(CssRule::new("", "", true)));
	}

	pub fn remove_css_rule(&self, rule: CssRule) {
		self.css_rules.update(|v| v.retain(|r| *r != rule));
	}

	/// Show what a selector matches in the Elements tab.
	pub fn show_matches(&self, selector: String) {
		self.el_query.set(selector);
		self.set_tab(Tab::Elements);
	}

	/// Expanded/collapsed state of a tree row (`default` unless toggled).
	pub fn is_open(open: State<HashMap<u64, bool>>, id: u64, default: bool) -> bool {
		open.with(|o| o.get(&id).copied().unwrap_or(default))
	}

	pub fn toggle(open: State<HashMap<u64, bool>>, id: u64, default: bool) {
		open.update(|o| {
			let now = o.get(&id).copied().unwrap_or(default);
			o.insert(id, !now);
		});
	}

	/// Put `text` on the clipboard; `copied` is true for two seconds.
	pub fn copy(&self, text: String) {
		if copy_to_clipboard(&text) {
			self.copied.set(true);
			let copied = self.copied;
			bd_ui::spawn(async move {
				sleep(Duration::from_secs(2)).await;
				copied.set(false);
			});
		}
	}
}

/// Status text short enough for the title bar (it has no ellipsis of its own yet).
fn short_status(s: &str) -> String {
	const MAX: usize = 80;
	if s.chars().count() <= MAX { s.to_owned() } else { s.chars().take(MAX - 1).collect::<String>() + "…" }
}

/// The system clipboard (the standalone backend has none yet).
fn copy_to_clipboard(text: &str) -> bool {
	use std::io::Write;
	let cmd = if cfg!(target_os = "macos") {
		("pbcopy", vec![])
	} else if cfg!(windows) {
		("clip", vec![])
	} else {
		("xclip", vec!["-selection", "clipboard"])
	};
	let Ok(mut child) = std::process::Command::new(cmd.0).args(&cmd.1).stdin(std::process::Stdio::piped()).spawn() else {
		return false;
	};
	let ok = child.stdin.take().is_some_and(|mut s| s.write_all(text.as_bytes()).is_ok());
	ok && child.wait().is_ok_and(|s| s.success())
}

/// `HH:MM:SS` (UTC) of a log timestamp.
pub fn clock(ts_ms: u64) -> String {
	let s = (ts_ms / 1000) % 86400;
	format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

pub fn frame(f: &[f64; 4]) -> String {
	format!("x {:.0}  y {:.0}  w {:.0}  h {:.0}", f[0], f[1], f[2], f[3])
}

// ------------------------------------------------------------------ elements view

/// What the element tree shows, given the Find text and Selector query.
/// Context for every `ElementRow`.
#[derive(Clone, Copy)]
pub struct ElTree {
	/// ids to show (`None`: everything): the subtree matches Find, and has a selector match
	pub shown: bd_ui::Derived<Option<HashSet<u64>>>,
	/// selector matches (`None`: no valid selector)
	pub hits: bd_ui::Derived<Option<HashSet<u64>>>,
	/// lowercased Find text
	pub find: bd_ui::Derived<String>,
	/// the selector query: matches or its parse error
	pub query: bd_ui::Derived<Option<Result<HashSet<u64>, String>>>,
}

impl ElTree {
	pub fn new(s: &Session) -> ElTree {
		let ss = s.clone();
		let query = bd_ui::Derived::new(move || {
			let q = ss.el_query.get();
			let q = q.trim();
			if q.is_empty() { None } else { Some(ss.style.get().query(q)) }
		});
		let hits = bd_ui::Derived::new(move || query.with(|q| q.as_ref().and_then(|r| r.as_ref().ok().cloned())));
		let ss = s.clone();
		let find = bd_ui::Derived::new(move || ss.el_filter.get().to_lowercase());
		let ss = s.clone();
		let shown = bd_ui::Derived::new(move || {
			let f = find.get();
			let h = hits.get();
			if f.is_empty() && h.is_none() {
				return None;
			}
			let mut out = HashSet::new();
			for w in ss.elements.get().iter() {
				visible(&w.root, &f, h.as_ref(), &mut out);
			}
			Some(out)
		});
		ElTree { shown, hits, find, query }
	}
}

pub fn text_matches(n: &ENode, find: &str) -> bool {
	find.is_empty() || n.text.to_lowercase().contains(find)
}

/// Mark `n` visible if its subtree matches Find and contains a selector hit;
/// returns (subtree matches Find, subtree has a hit).
fn visible(n: &ENode, find: &str, hits: Option<&HashSet<u64>>, out: &mut HashSet<u64>) -> (bool, bool) {
	let mut f = text_matches(n, find);
	let mut h = hits.is_none_or(|h| h.contains(&n.id));
	for c in &n.children {
		let (cf, ch) = visible(c, find, hits, out);
		f |= cf;
		h |= ch;
	}
	if f && h {
		out.insert(n.id);
	}
	(f, h)
}

/// The Details panel for the selected element.
#[derive(Clone, PartialEq)]
pub struct Details {
	/// unique selector and how many elements it matches
	pub selector: Option<(String, usize)>,
	/// CSS view: tag, classes, #id, attributes, states
	pub css: Vec<(String, String)>,
	/// GPUI: views, components, id path, groups, key
	pub gpui: Vec<(String, String)>,
	/// x, y, width, height in window points
	pub frame: [f64; 4],
}

fn find_el(n: &Shared<ENode>, id: u64) -> Option<Shared<ENode>> {
	if n.id == id {
		return Some(n.clone());
	}
	n.children.iter().find_map(|c| find_el(c, id))
}

impl Session {
	pub fn element_details(&self) -> Option<Details> {
		let id = self.el_selected.get()?;
		let els = self.elements.get();
		let n = els.iter().find_map(|w| find_el(&w.root, id))?;
		let style = self.style.get();
		let mut d = Details {
			selector: None,
			css: vec![],
			gpui: vec![],
			frame: n.frame,
		};
		if let Some(&i) = style.index.get(&id) {
			d.selector = Some(bd_css::query::unique_selector(&style.tree, i));
			let node = &style.tree.nodes[i];
			d.css.push(("tag".into(), node.tag.clone()));
			if !node.classes.is_empty() {
				d.css.push((
					"classes".into(),
					node.classes.iter().map(|c| format!(".{c}")).collect::<Vec<_>>().join(" "),
				));
			}
			if let Some(i) = &node.id {
				d.css.push(("#id".into(), i.clone()));
			}
			for (k, v) in &node.attrs {
				d.css.push((format!("[{k}]"), v.clone()));
			}
			let st = bd_css::ElementState(node.state);
			let states: Vec<&str> = [
				(bd_css::ElementState::SELECTED, ":selected"),
				(bd_css::ElementState::EXPANDED, ":expanded"),
				(bd_css::ElementState::CHECKED, ":checked"),
				(bd_css::ElementState::DISABLED, ":disabled"),
				(bd_css::ElementState::FOCUS, ":focus"),
			]
			.into_iter()
			.filter(|(b, _)| st.has(*b))
			.map(|(_, n)| n)
			.collect();
			d.css
				.push(("states".into(), if states.is_empty() { "—".into() } else { states.join(" ") }));
		}
		let g = &n.data;
		let list = |v: &[String]| if v.is_empty() { "—".to_owned() } else { v.join("\n") };
		let id_path: Vec<String> = g
			.id
			.iter()
			.map(|p| match (&p.name, p.index, &p.other) {
				(Some(n), Some(i), _) => format!("{n}[{i}]"),
				(Some(n), None, _) => n.clone(),
				(None, Some(i), _) => i.to_string(),
				(None, None, o) => format!("({})", o.as_deref().unwrap_or("?")),
			})
			.collect();
		d.gpui = vec![
			(
				"kind".into(),
				if n.layout_box {
					"layout box: a node in GPUI's layout engine with no element of its own (Discord's mana_html lays it out and draws it)".into()
				} else {
					"GPUI element".into()
				},
			),
			("components".into(), list(&g.components)),
			("views".into(), list(&g.views)),
			("element types".into(), list(&g.elements)),
			("id path".into(), if id_path.is_empty() { "—".into() } else { id_path.join(" / ") }),
			("groups".into(), list(&g.groups)),
			("bounds".into(), frame(&n.frame)),
			("reused".into(), if g.reused { "yes (cached view)".into() } else { "no".into() }),
			("children".into(), n.children.len().to_string()),
			("key".into(), format!("{:#x}", g.key)),
		];
		Some(d)
	}

	/// Fields of the selected native view.
	pub fn view_details(&self) -> Option<Vec<(String, String)>> {
		fn find(n: &Shared<VNode>, id: u64) -> Option<Shared<VNode>> {
			if n.data.id == id {
				return Some(n.clone());
			}
			n.children.iter().find_map(|c| find(c, id))
		}
		let id = self.view_selected.get()?;
		let views = self.views.get();
		let n = views.iter().find_map(|w| find(&w.root, id))?;
		let v = &n.data;
		Some(vec![
			("class".into(), v.class.clone()),
			("id".into(), format!("{:#x}", v.id)),
			("frame".into(), frame(&v.frame)),
			("hidden".into(), v.hidden.to_string()),
			("flipped".into(), v.flipped.to_string()),
			("layer".into(), v.layer_class.clone().unwrap_or_else(|| "—".into())),
			("identifier".into(), v.identifier.clone().unwrap_or_else(|| "—".into())),
			("children".into(), n.children.len().to_string()),
		])
	}
}

// ------------------------------------------------------------------ icons

/// SVG icons, written once to a temp folder (the backend loads SVGs by path).
pub fn icon(name: &str) -> String {
	const ICONS: &[(&str, &str)] = &[
		("pick", include_str!("../assets/icons/pick.svg")),
		("refresh", include_str!("../assets/icons/refresh.svg")),
		("clear", include_str!("../assets/icons/clear.svg")),
		("copy", include_str!("../assets/icons/copy.svg")),
		("warn", include_str!("../assets/icons/warn.svg")),
		("error", include_str!("../assets/icons/error.svg")),
		("add", include_str!("../assets/icons/add.svg")),
		("delete", include_str!("../assets/icons/delete.svg")),
		("target", include_str!("../assets/icons/target.svg")),
	];
	static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
	let dir = DIR.get_or_init(|| {
		let d = std::env::temp_dir().join(format!("bd-inspector-icons-{}", std::process::id()));
		let _ = std::fs::create_dir_all(&d);
		for (n, svg) in ICONS {
			let _ = std::fs::write(d.join(format!("{n}.svg")), svg);
		}
		d
	});
	dir.join(format!("{name}.svg")).display().to_string()
}
