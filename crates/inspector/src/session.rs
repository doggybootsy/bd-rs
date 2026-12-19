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
	Overview,
	Styles,
	Properties,
	Component,
	Layout,
}

pub const SIDES: [(Side, &str); 5] = [
	(Side::Overview, "Overview"),
	(Side::Styles, "Styles"),
	(Side::Properties, "Properties"),
	(Side::Component, "Component"),
	(Side::Layout, "Layout"),
];

/// One declaration as the Styles pane shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct StyleDecl {
	pub name: String,
	pub value: String,
	pub important: bool,
	/// a rule that wins sets it (struck through)
	pub overridden: bool,
	/// BetterDiscord draws it (else: matched, not painted yet)
	pub painted: bool,
	/// the CSS engine doesn't take it (why)
	pub unsupported: Option<String>,
}

/// A rule matching the element (or an ancestor, for what it inherits).
#[derive(Clone, Debug, PartialEq)]
pub struct StyleBlock {
	pub selector: String,
	/// where it comes from: `custom.css:12`, or what it's inherited from
	pub source: String,
	pub inherited: bool,
	pub decls: Vec<StyleDecl>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppliedStyles {
	/// highest priority first, then each ancestor's inherited ones
	pub blocks: Vec<StyleBlock>,
	/// the winning value of every property set: (property, value, painted)
	pub computed: Vec<(String, String, bool)>,
}

/// Margin, border and padding as the stylesheet sets them (top, right,
/// bottom, left; "–" where nothing sets it), for the box-model diagram.
#[derive(Clone, Debug, PartialEq)]
pub struct BoxEdges {
	pub margin: [String; 4],
	pub border: [String; 4],
	pub padding: [String; 4],
}

impl AppliedStyles {
	pub fn box_edges(&self) -> BoxEdges {
		// (a shorthand's longhands carry its whole text: pick this side's part)
		let side_of = |v: &str, k: usize, border: bool| -> String {
			let t: Vec<&str> = v.split_whitespace().collect();
			let t: Vec<&str> = if border {
				// `1px solid red`: the width
				t.into_iter()
					.filter(|x| x.chars().next().is_some_and(|c| c.is_ascii_digit() || c == '.'))
					.collect()
			} else {
				t
			};
			let pick = match t.len() {
				0 => return "–".into(),
				1 => t[0],
				2 => t[k % 2],
				3 => t[[0, 1, 2, 1][k]],
				_ => t[k],
			};
			pick.trim_end_matches("px").to_owned()
		};
		let get = |name: String, k: usize, border: bool| {
			self.computed
				.iter()
				.find(|(n, _, _)| *n == name)
				.map(|(_, v, _)| side_of(v, k, border))
				.unwrap_or_else(|| "–".into())
		};
		let sides = ["top", "right", "bottom", "left"];
		BoxEdges {
			margin: [0, 1, 2, 3].map(|k| get(format!("margin-{}", sides[k]), k, false)),
			border: [0, 1, 2, 3].map(|k| get(format!("border-{}-width", sides[k]), k, true)),
			padding: [0, 1, 2, 3].map(|k| get(format!("padding-{}", sides[k]), k, false)),
		}
	}
}

/// Properties BetterDiscord's paint tier draws (the rest match but aren't
/// painted yet).
fn painted_property(name: &str) -> bool {
	matches!(
		name,
		"background" | "background-color" | "color" | "opacity" | "border" | "border-color" | "border-width" | "border-radius"
	) || (name.starts_with("border-") && (name.ends_with("-color") || name.ends_with("-width") || name.ends_with("-radius")))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
	Elements,
	Views,
	Console,
	Css,
	Addons,
	Runtime,
}

pub const TABS: [(Tab, &str); 6] = [
	(Tab::Elements, "Elements"),
	(Tab::Views, "Native views"),
	(Tab::Console, "Console"),
	(Tab::Css, "CSS"),
	(Tab::Addons, "Addons"),
	(Tab::Runtime, "Runtime"),
];

/// Which BetterDiscord to inspect: each writes its own discovery file in
/// the same folder.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
	Desktop,
	Ios,
	Android,
}

pub const TARGETS: [(Target, &str); 3] = [(Target::Desktop, "Desktop"), (Target::Ios, "iOS"), (Target::Android, "Android")];

impl Target {
	pub fn file(self) -> &'static str {
		match self {
			Target::Desktop => "inspector.json",
			Target::Ios => "inspector-ios.json",
			Target::Android => "inspector-android.json",
		}
	}

	/// The target a discovery file belongs to (unknown names: desktop).
	pub fn of(path: &std::path::Path) -> Target {
		let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
		TARGETS.iter().map(|(t, _)| *t).find(|t| t.file() == name).unwrap_or(Target::Desktop)
	}
}

/// Whether a discovery file names a running process (Android's: whether
/// the adb bridge wrote it just now).
fn live(path: &std::path::Path) -> bool {
	if Target::of(path) == Target::Android {
		return crate::android::fresh(path);
	}
	let Some(d) = std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else {
		return false;
	};
	let Some(pid) = d["pid"].as_u64() else { return false };
	#[cfg(unix)]
	{
		std::process::Command::new("/bin/kill")
			.args(["-0", &pid.to_string()])
			.stderr(std::process::Stdio::null())
			.status()
			.is_ok_and(|s| s.success())
	}
	#[cfg(windows)]
	{
		use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
		use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
		let Ok(pid) = u32::try_from(pid) else { return false };
		let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
		if handle.is_null() {
			return false;
		}
		let result = unsafe { WaitForSingleObject(handle, 0) };
		unsafe { CloseHandle(handle) };
		result == WAIT_TIMEOUT
	}
	#[cfg(not(any(unix, windows)))]
	{
		let _ = pid;
		true
	}
}

pub const LEVELS: [&str; 5] = ["TRACE", "DEBUG", "INFO", "WARN", "ERROR"];

pub fn level_idx(l: &str) -> usize {
	LEVELS.iter().position(|x| *x == l).unwrap_or(2)
}

/// What the CSS engine makes of the stylesheet on the CSS tab.
#[derive(Clone, PartialEq, Default)]
pub struct SheetReport {
	/// (is an error, line, column, message)
	pub problems: Vec<(bool, u32, u32, String)>,
	/// (selector as written, line, elements it matches or why it doesn't parse)
	pub rules: Vec<(String, u32, Result<usize, String>)>,
}

/// Parse the stylesheet with the real parser and match every rule's
/// selector against the element tree.
pub fn sheet_report(style: &StyleTree, css: &str) -> SheetReport {
	use bd_css::stylesheet::{DeclValue, Rule, Stylesheet};
	let sheet = Stylesheet::parse(css, &Default::default());
	let mut r = SheetReport::default();
	r.problems
		.extend(sheet.errors.iter().map(|e| (true, e.line, e.column, e.message.clone())));
	r.problems
		.extend(sheet.warnings.iter().map(|e| (false, e.line, e.column, e.message.clone())));
	fn walk(rules: &[Rule], style: &StyleTree, r: &mut SheetReport) {
		for rule in rules {
			match rule {
				Rule::Style(st) => {
					r.rules
						.push((st.selector_text.clone(), st.line, style.query(&st.selector_text).map(|m| m.len())));
					for d in &st.decls {
						// (unless the parser already said so)
						if let DeclValue::Unsupported(why) = &d.parsed
							&& !r.problems.iter().any(|p| p.3.contains(&format!("`{}`", d.name)))
						{
							r.problems.push((false, st.line, 0, format!("{}: not applied ({why})", d.name)));
						}
					}
				}
				Rule::Media(_, inner) | Rule::Supports(_, inner) | Rule::Layer(_, inner) => walk(inner, style, r),
				_ => {}
			}
		}
	}
	walk(&sheet.rules, style, &mut r);
	r.problems.sort_by_key(|p| (p.1, p.2));
	r
}

/// Property names the CSS engine understands (longhands and shorthands),
/// one per line: the editor's completions.
pub fn css_property_names() -> String {
	use bd_css::properties::{PropertyId, longhands};
	let mut v: Vec<&str> = PropertyId::ALL.iter().map(|p| p.name()).collect();
	const SHORTHANDS: &[&str] = &[
		"margin",
		"padding",
		"inset",
		"border",
		"border-width",
		"border-color",
		"border-style",
		"border-radius",
		"border-top",
		"border-right",
		"border-bottom",
		"border-left",
		"background",
		"flex",
		"flex-flow",
		"gap",
		"font",
		"overflow",
		"outline",
		"text-decoration",
		"scrollbar-color",
	];
	v.extend(SHORTHANDS.iter().copied().filter(|n| longhands(n).is_some()));
	v.sort_unstable();
	v.dedup();
	v.join("\n")
}

/// Selectors the current element tree offers (tags, `#ids`, `.classes`),
/// one per line: the editor's completions.
pub fn selector_names(style: &StyleTree) -> String {
	let mut v: Vec<String> = vec![];
	for n in &style.tree.nodes {
		v.push(n.tag.clone());
		if let Some(i) = &n.id {
			v.push(format!("#{i}"));
		}
		v.extend(n.classes.iter().map(|c| format!(".{c}")));
	}
	v.sort_unstable();
	v.dedup();
	v.join("\n")
}

/// The inspector's own settings: `inspector-settings.json` beside the
/// discovery file.
pub struct Settings {
	pub stacked_boundaries: bool,
	pub hide_layout_boxes: bool,
	/// CSS tab: the stylesheet being written
	pub css_text: String,
	/// the tab open last time
	pub tab: Tab,
}

impl Settings {
	fn path(discovery: &std::path::Path) -> PathBuf {
		discovery.with_file_name("inspector-settings.json")
	}

	/// Saved settings; defaults for anything missing.
	pub fn load(discovery: &std::path::Path) -> Settings {
		let v: Value = std::fs::read(Self::path(discovery))
			.ok()
			.and_then(|b| serde_json::from_slice(&b).ok())
			.unwrap_or_default();
		Settings {
			stacked_boundaries: v["stacked_boundaries"].as_bool().unwrap_or(true),
			hide_layout_boxes: v["hide_layout_boxes"].as_bool().unwrap_or(false),
			tab: TABS
				.iter()
				.find(|(_, n)| Some(*n) == v["tab"].as_str())
				.map(|(t, _)| *t)
				.unwrap_or(Tab::Elements),
			css_text: v["css_text"].as_str().map(str::to_owned).unwrap_or_else(|| {
				// the earlier one-line rules, as a stylesheet
				v["css_rules"]
					.as_array()
					.map(|a| {
						a.iter()
							.filter_map(|r| {
								let (sel, decls) = (r[0].as_str()?, r[1].as_str()?);
								let body: Vec<String> = decls
									.split(';')
									.map(str::trim)
									.filter(|d| !d.is_empty())
									.map(|d| format!("\t{d};"))
									.collect();
								let rule = format!("{sel} {{\n{}\n}}\n", body.join("\n"));
								Some(if r[2].as_bool().unwrap_or(true) {
									rule
								} else {
									format!("/* {rule} */\n")
								})
							})
							.collect::<Vec<_>>()
							.join("\n")
					})
					.unwrap_or_default()
			}),
		}
	}

	pub fn save(&self, discovery: &std::path::Path) {
		let tab = TABS.iter().find(|(t, _)| *t == self.tab).map(|(_, n)| *n).unwrap_or("Elements");
		let v = json!({ "stacked_boundaries": self.stacked_boundaries, "hide_layout_boxes": self.hide_layout_boxes, "css_text": self.css_text, "tab": tab });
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
		let name = if base.len() < path.len() {
			format!("{name}<…>")
		} else {
			name.to_owned()
		};
		Boundary {
			kind,
			name,
			module: module.to_owned(),
		}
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
		if n.id.last().and_then(|id| id.other.as_deref()) == Some("anonymous") {
			css.attrs.push(("gpui-anonymous".into(), "true".into()));
		}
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
		let boundaries = n
			.views
			.iter()
			.map(|v| Boundary::new("view", v))
			.chain(n.components.iter().map(|c| Boundary::new("component", c)))
			.collect();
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
	Addons,
	Logs,
	/// Phoenix's own style of this element (its key)
	Style(u64),
	Ignore,
}

struct Inner {
	discovery: PathBuf,
	/// last check of which targets are running
	last_scan: Instant,
	client: Option<Client>,
	pending: HashMap<u64, Pending>,
	last_refresh: Instant,
	/// last connection attempt (it retries while BetterDiscord isn't there)
	last_connect: Instant,
	/// last message from BetterDiscord (a connection that stays silent is dead)
	last_rx: Instant,
	/// last element / view tree responses: an unchanged refresh changes nothing
	last_elements: Value,
	last_views: Value,
}

/// Everything the UI shows, as reactive state, plus the connection.
#[derive(Clone)]
pub struct Session {
	pub status: State<String>,
	pub connected: State<bool>,
	/// The connected runtime exposes Phoenix renderer methods. Older hosts provide them by default.
	pub renderer: State<bool>,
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
	/// Phoenix's own style of the selected element: (its key, (property,
	/// value)), as the runtime last read it
	pub native_style: State<Option<(u64, Vec<(String, String)>)>>,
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
	/// CSS tab: the stylesheet being written (saved in the settings file)
	pub css_text: State<String>,
	// console, addons
	pub logs: State<Vec<LogLine>>,
	pub log_filter: State<String>,
	pub min_level: State<usize>,
	/// Addons tab: themes and plugins, and whether each is on
	pub addons: State<AddonsList>,
	/// the BetterDiscord being inspected, and which ones are running
	/// (in `TARGETS` order)
	pub target: State<Target>,
	pub running: State<[bool; 3]>,
	inner: Rc<RefCell<Inner>>,
	notify: Arc<Notify>,
}

impl Session {
	/// Save the user's settings (next to the discovery file).
	pub fn save_settings(&self) {
		let discovery = self.inner.borrow().discovery.clone();
		Settings {
			stacked_boundaries: self.stacked_boundaries.get(),
			hide_layout_boxes: self.hide_layout_boxes.get(),
			css_text: self.css_text.get(),
			tab: self.tab.get(),
		}
		.save(&discovery);
	}

	/// Create the state (call from a component's `create`, which owns it).
	pub fn new(discovery: PathBuf) -> Session {
		Session {
			status: State::new("not connected".into()),
			connected: State::new(false),
			renderer: State::new(true),
			tab: State::new(Settings::load(&discovery).tab),
			target: State::new(Target::of(&discovery)),
			running: State::new([false; 3]),
			auto_refresh: State::new(true),
			info: State::new(None),
			views: State::new(Shared::new(vec![])),
			view_selected: State::new(None),
			view_open: State::new(HashMap::new()),
			elements: State::new(Shared::new(vec![])),
			style: State::new(Shared::new(StyleTree::default())),
			el_selected: State::new(None),
			native_style: State::new(None),
			el_open: State::new(HashMap::new()),
			el_filter: State::new(String::new()),
			el_query: State::new(String::new()),
			picking: State::new(false),
			picks: State::new(0),
			side: State::new(Side::Overview),
			side_w: State::new(360.0),
			hover: State::new(None),
			copied: State::new(false),
			stacked_boundaries: State::new(Settings::load(&discovery).stacked_boundaries),
			hide_layout_boxes: State::new(Settings::load(&discovery).hide_layout_boxes),
			css_text: State::new(Settings::load(&discovery).css_text),
			logs: State::new(vec![]),
			log_filter: State::new(String::new()),
			min_level: State::new(2),
			addons: State::new(AddonsList::default()),
			inner: Rc::new(RefCell::new(Inner {
				discovery,
				last_scan: Instant::now() - Duration::from_secs(60),
				client: None,
				pending: HashMap::new(),
				last_refresh: Instant::now(),
				last_connect: Instant::now(),
				last_rx: Instant::now(),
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
		{
			let mut i = self.inner.borrow_mut();
			i.last_connect = Instant::now();
			i.last_rx = Instant::now();
		}
		self.logs.set(vec![]);
		let notify = self.notify.clone();
		let path = self.inner.borrow().discovery.clone();
		let mut inner = self.inner.borrow_mut();
		inner.pending.clear();
		let res = Client::connect(&path, move || notify.notify());
		match res {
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
			Tab::Elements | Tab::Css => {
				self.call("gpui.tree", Value::Null, Pending::Elements);
				self.ask_native_style();
			}
			Tab::Addons => self.call("addons.list", Value::Null, Pending::Addons),
			_ => {}
		}
	}

	/// Inspect another BetterDiscord (its discovery file, beside this one).
	pub fn set_target(&self, t: Target) {
		if self.target.get() == t {
			return;
		}
		// the old one stops picking/highlighting before it's let go
		if self.picking.get() {
			self.call("pick.stop", Value::Null, Pending::Ignore);
		}
		self.target.set(t);
		{
			let mut i = self.inner.borrow_mut();
			i.discovery = i.discovery.with_file_name(t.file());
			i.client = None;
			i.last_elements = Value::Null;
			i.last_views = Value::Null;
		}
		self.info.set(None);
		self.views.set(Shared::new(vec![]));
		self.elements.set(Shared::new(vec![]));
		self.style.set(Shared::new(StyleTree::default()));
		self.el_selected.set(None);
		self.view_selected.set(None);
		self.native_style.set(None);
		self.hover.set(None);
		self.picking.set(false);
		self.connect();
	}

	/// Which targets are running (their discovery files name a live pid).
	fn scan(&self) {
		let dir = self.inner.borrow().discovery.clone();
		let mut r = [false; 3];
		for (n, (t, _)) in TARGETS.iter().enumerate() {
			r[n] = live(&dir.with_file_name(t.file()));
		}
		if r != self.running.get() {
			self.running.set(r);
		}
	}

	fn tick(&self) {
		if self.inner.borrow().last_scan.elapsed() > Duration::from_secs(3) {
			self.inner.borrow_mut().last_scan = Instant::now();
			self.scan();
		}
		// BetterDiscord restarted (or isn't up yet): reconnect on its own,
		// which also sends the stylesheet again
		// (a connection nothing has come back on for a while is gone too:
		// its auto-refresh is answered every 2 s)
		let silent = self.auto_refresh.get() && !self.picking.get() && self.inner.borrow().last_rx.elapsed() > Duration::from_secs(6);
		if (!self.connected.get() || silent) && self.inner.borrow().last_connect.elapsed() > Duration::from_secs(1) {
			self.connect();
			return;
		}
		let due = self.inner.borrow().last_refresh.elapsed() > Duration::from_secs(2);
		if due && self.connected.get() && self.auto_refresh.get() && !self.picking.get() {
			self.refresh();
		}
	}

	pub fn set_tab(&self, t: Tab) {
		if self.tab.get() != t {
			self.tab.set(t);
			self.save_settings();
			self.refresh();
		}
	}

	/// Handle every message that arrived.
	fn pump(&self) {
		let msgs: Vec<ServerMsg> = match &self.inner.borrow().client {
			Some(c) => c.inbox.try_iter().collect(),
			None => return,
		};
		if !msgs.is_empty() {
			self.inner.borrow_mut().last_rx = Instant::now();
		}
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
							let renderer = v["renderer"].as_bool().unwrap_or(true);
							self.renderer.set(renderer);
							if !renderer && matches!(self.tab.get(), Tab::Elements | Tab::Css) {
								self.tab.set(Tab::Views);
							}
							self.status.set(format!("connected · pid {}", v["pid"]));
							self.call("logs.recent", Value::Null, Pending::Logs);
							// the stylesheet being written applies from the start
							self.apply_css();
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
									title: w.title.clone().unwrap_or_else(|| format!("Window {}", w.ordinal + 1)),
									truncated: false,
									root: ENode::from(w.root),
								})
								.collect();
							self.style.set(Shared::new(StyleTree::build(&w)));
							self.elements.set(Shared::new(w));
						}
						Pending::Addons => self.addons.set(serde_json::from_value(v).unwrap_or_default()),
						Pending::Style(key) => {
							// (still the selected element; a pending reply keeps the last)
							if self.el_selected.get() == Some(key)
								&& let Some(list) = v.get("style").and_then(Value::as_array)
							{
								let decls: Vec<(String, String)> = list
									.iter()
									.filter_map(|p| Some((p.get(0)?.as_str()?.to_owned(), p.get(1)?.as_str()?.to_owned())))
									.collect();
								if self.native_style.get().as_ref() != Some(&(key, decls.clone())) {
									self.native_style.set(Some((key, decls)));
								}
							}
						}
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
							self.ask_native_style();
							self.picks.update(|n| *n += 1);
							self.el_open.update(|o| o.extend(ev.path.iter().map(|&id| (id, true))));
							self.tab.set(Tab::Elements);
							self.call("gpui.tree", json!({"key":ev.id}), Pending::Elements);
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

	pub fn refresh_addons(&self) {
		self.call("addons.list", Value::Null, Pending::Addons);
	}

	/// Switch an addon on or off: `kind` "plugin" (by id) or "theme" (by
	/// file). The answer is the new list.
	pub fn set_addon(&self, kind: &str, id: String, on: bool) {
		self.call("addons.set", json!({ "kind": kind, "id": id, "enabled": on }), Pending::Addons);
	}

	pub fn select_view(&self, id: Option<u64>) {
		self.view_selected.set(id);
		if self.renderer.get() {
			self.call("views.highlight", json!({ "id": id }), Pending::Ignore);
		}
	}

	pub fn select_element(&self, id: Option<u64>) {
		self.el_selected.set(id);
		self.call("gpui.highlight", json!({ "key": id }), Pending::Ignore);
		self.ask_native_style();
	}

	/// Ask the runtime for the selected element's own style (Phoenix's).
	fn ask_native_style(&self) {
		if let Some(key) = self.el_selected.get() {
			self.call("gpui.style", json!({ "key": key }), Pending::Style(key));
		}
	}

	/// Hovering a tree row highlights it in BetterDiscord; leaving the tree
	/// goes back to the selection.
	pub fn hover_element(&self, id: Option<u64>) {
		let id = id.or(self.el_selected.get());
		self.call("gpui.highlight", json!({ "key": id }), Pending::Ignore);
	}

	/// Root → selected element, as (id, `div.a#b`) for the breadcrumb bar.
	/// Arrow keys in the element tree, as in browser devtools: up/down move
	/// through the rows shown, left collapses (or goes to the parent), right
	/// expands (or goes to the first child). True if the key was used.
	pub fn tree_key(&self, key: &str, tree: &ElTree) -> bool {
		// (id, parent, has children, open) of every row shown, in order
		struct Row {
			id: u64,
			parent: Option<u64>,
			kids: bool,
			open: bool,
		}
		// (the same rows `ElementRow` draws: filtered ones only, layout boxes
		// left out when hidden, their contents in their place)
		struct Ctx<'a> {
			shown: &'a Option<HashSet<u64>>,
			hide_boxes: bool,
			open: State<HashMap<u64, bool>>,
		}
		fn walk(n: &Shared<ENode>, parent: Option<u64>, level: u32, cx: &Ctx, out: &mut Vec<Row>) {
			if cx.shown.as_ref().is_some_and(|s| !s.contains(&n.id)) {
				return;
			}
			if n.layout_box && cx.hide_boxes {
				for c in &n.children {
					walk(c, parent, level, cx, out);
				}
				return;
			}
			let kids = !n.children.is_empty();
			let is_open = kids && (cx.shown.is_some() || Session::is_open(cx.open, n.id, level < 4));
			out.push(Row {
				id: n.id,
				parent,
				kids,
				open: is_open,
			});
			if is_open {
				for c in &n.children {
					walk(c, Some(n.id), level + 1, cx, out);
				}
			}
		}
		let key = key.to_ascii_lowercase();
		if !matches!(key.as_str(), "up" | "down" | "left" | "right") {
			return false;
		}
		let shown = tree.shown.with(|s| s.clone());
		let cx = Ctx {
			shown: &shown,
			hide_boxes: self.hide_layout_boxes.get(),
			open: self.el_open,
		};
		let mut rows = vec![];
		for w in self.elements.get().iter() {
			walk(&w.root, None, 0, &cx, &mut rows);
		}
		if rows.is_empty() {
			return false;
		}
		let at = self.el_selected.get().and_then(|id| rows.iter().position(|r| r.id == id));
		let go = |i: usize| {
			self.select_element(Some(rows[i].id));
			// (the row scrolls into view like a picked one)
			self.picks.update(|p| *p += 1);
		};
		match (key.as_str(), at) {
			(_, None) => go(0),
			("up", Some(i)) => go(i.saturating_sub(1)),
			("down", Some(i)) => go((i + 1).min(rows.len() - 1)),
			("left", Some(i)) => {
				if rows[i].open {
					self.el_open.update(|o| {
						o.insert(rows[i].id, false);
					});
				} else if let Some(p) = rows[i].parent.and_then(|p| rows.iter().position(|r| r.id == p)) {
					go(p);
				}
			}
			("right", Some(i)) => {
				if rows[i].kids && !rows[i].open {
					self.el_open.update(|o| {
						o.insert(rows[i].id, true);
					});
				} else if rows[i].open && i + 1 < rows.len() {
					go(i + 1);
				}
			}
			_ => {}
		}
		true
	}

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

	/// Send the CSS tab's stylesheet to BetterDiscord, which paints it.
	pub fn apply_css(&self) {
		if self.connected.get() && self.renderer.get() {
			self.call("css.set", json!({ "css": self.css_text.get() }), Pending::Ignore);
		}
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
	if s.chars().count() <= MAX {
		s.to_owned()
	} else {
		s.chars().take(MAX - 1).collect::<String>() + "…"
	}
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
	pub frame: Option<[f64; 4]>,
}

fn find_el(n: &Shared<ENode>, id: u64) -> Option<Shared<ENode>> {
	if n.id == id {
		return Some(n.clone());
	}
	n.children.iter().find_map(|c| find_el(c, id))
}

impl Session {
	/// The stylesheet's rules for the selected element, like a browser's
	/// Styles pane: matching rules (highest priority first, overridden
	/// declarations marked), then what it inherits from its ancestors.
	pub fn applied_styles(&self) -> Option<AppliedStyles> {
		use bd_css::properties::PropertyId;
		use bd_css::stylesheet::{DeclValue, Rule, Stylesheet};
		let id = self.el_selected.get()?;
		let style = self.style.get();
		let &i = style.index.get(&id)?;
		let css = self.css_text.get();
		let mut engine = bd_css::StyleEngine::new();
		engine.add_sheet(bd_css::Origin::Custom, "custom.css", &css);
		// selector → line, from the sheet as written
		let mut lines: Vec<(String, u32)> = vec![];
		fn walk(rules: &[Rule], out: &mut Vec<(String, u32)>) {
			for r in rules {
				match r {
					Rule::Style(st) => out.push((st.selector_text.clone(), st.line)),
					Rule::Media(_, inner) | Rule::Supports(_, inner) | Rule::Layer(_, inner) => walk(inner, out),
					_ => {}
				}
			}
		}
		walk(&Stylesheet::parse(&css, &Default::default()).rules, &mut lines);
		let line_of = |sel: &str| lines.iter().find(|(s, _)| s == sel).map(|(_, l)| *l);
		// the longhands a declaration sets (its own name if it isn't parsed)
		let sets = |d: &bd_css::stylesheet::Declaration| -> Vec<String> {
			match &d.parsed {
				DeclValue::Parsed(v) => v.iter().map(|(p, _)| p.name().to_owned()).collect(),
				_ => vec![d.name.clone()],
			}
		};
		let label = |n: usize| {
			let nd = &style.tree.nodes[n];
			let mut l = nd.tag.clone();
			if let Some(id) = &nd.id {
				l.push_str(&format!("#{id}"));
			} else if let Some(c) = nd.classes.first() {
				l.push_str(&format!(".{c}"));
			}
			l
		};
		let mut out = AppliedStyles::default();
		// property → (value, painted): the winners (important first)
		let mut won: Vec<(String, String, bool)> = vec![];
		let mut chain = vec![i];
		let mut at = i;
		while let Some(p) = style.tree.nodes[at].parent() {
			chain.push(p);
			at = p;
		}
		for (depth, &n) in chain.iter().enumerate() {
			let inherited = depth > 0;
			let mut rules = engine.matched_rules(style.tree.node(n));
			rules.reverse();
			// important declarations win over normal ones: settle those first
			let mut blocks: Vec<StyleBlock> = vec![];
			for pass in [true, false] {
				for (k, r) in rules.iter().enumerate() {
					if blocks.len() <= k {
						blocks.push(StyleBlock {
							selector: r.selector.clone(),
							source: if inherited {
								format!("inherited from {}", label(n))
							} else {
								line_of(&r.selector)
									.map(|l| format!("custom.css:{l}"))
									.unwrap_or_else(|| "custom.css".into())
							},
							inherited,
							decls: vec![],
						});
					}
					for d in r.decls.iter().filter(|d| d.important == pass) {
						let props = sets(d);
						// from an ancestor only what is inherited counts
						if inherited && !props.iter().any(|p| PropertyId::from_name(p).is_some_and(|p| p.inherited())) {
							continue;
						}
						let overridden = props.iter().all(|p| won.iter().any(|w| &w.0 == p));
						let painted = painted_property(&d.name);
						for p in &props {
							if !won.iter().any(|w| &w.0 == p) {
								won.push((p.clone(), d.value.clone(), painted_property(p)));
							}
						}
						blocks[k].decls.push(StyleDecl {
							name: d.name.clone(),
							value: d.value.clone(),
							important: d.important,
							overridden,
							painted,
							unsupported: match &d.parsed {
								DeclValue::Unsupported(why) => Some((*why).to_owned()),
								_ => None,
							},
						});
					}
				}
			}
			out.blocks.extend(blocks.into_iter().filter(|b| !b.decls.is_empty()));
		}
		// Phoenix's own style of the element: under every rule, like a
		// browser's element styles (struck through where a rule sets it)
		if let Some((key, native)) = self.native_style.get()
			&& key == id
			&& !native.is_empty()
		{
			let decls: Vec<StyleDecl> = native
				.iter()
				.map(|(k, v)| StyleDecl {
					name: k.clone(),
					value: v.clone(),
					important: false,
					overridden: won.iter().any(|w| &w.0 == k),
					painted: true,
					unsupported: None,
				})
				.collect();
			for (k, v) in &native {
				if !won.iter().any(|w| &w.0 == k) {
					won.push((k.clone(), v.clone(), true));
				}
			}
			// (after this element's own rules, before what it inherits)
			let at = out.blocks.iter().position(|b| b.inherited).unwrap_or(out.blocks.len());
			out.blocks.insert(
				at,
				StyleBlock {
					selector: "element".into(),
					source: "Phoenix".into(),
					inherited: false,
					decls,
				},
			);
		}
		won.sort_by(|a, b| a.0.cmp(&b.0));
		out.computed = won;
		Some(out)
	}

	pub fn element_details(&self) -> Option<Details> {
		let id = self.el_selected.get()?;
		let els = self.elements.get();
		let n = els.iter().find_map(|w| find_el(&w.root, id))?;
		let style = self.style.get();
		let mut d = Details {
			selector: None,
			css: vec![],
			gpui: vec![],
			frame: n.data.bounds.map(|b| b.map(f64::from)),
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
		let id_path: Vec<String> =
			g.id.iter()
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
			("bounds".into(), n.data.bounds.map(|_| frame(&n.frame)).unwrap_or_else(|| "Unavailable".into())),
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
		("palette", include_str!("../assets/icons/palette.svg")),
		("pencil", include_str!("../assets/icons/pencil.svg")),
		("gear", include_str!("../assets/icons/gear.svg")),
		("store", include_str!("../assets/icons/store.svg")),
		("folder", include_str!("../assets/icons/folder.svg")),
		("grid", include_str!("../assets/icons/grid.svg")),
		("rows", include_str!("../assets/icons/rows.svg")),
		("search", include_str!("../assets/icons/search.svg")),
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
