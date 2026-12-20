//! bd_ui: BetterDiscord's portable UI runtime (docs/ui-framework.md).
//!
//! Components (compiled from `.svelte`, or hand-written against [`El`]) are
//! rendered into a retained tree, styled with `bd_css` (the engine used for
//! Phoenix), laid out with taffy, and turned into a list of [`PaintOp`]s. A
//! backend (standalone `gpui-pre`, or Phoenix's own GPUI inside Discord) only
//! measures text and images, draws the paint list and feeds input back in.
//! Nothing here depends on GPUI, so the same UI behaves the same in and out
//! of Discord.
//!
//! Work per frame is only what changed: restyle + relayout after the tree,
//! element states, stylesheets or viewport changed; re-position + repaint
//! after scrolling or caret moves; nothing when idle (cached paint list).

pub mod awaiting;
pub mod el;
pub mod events;
pub mod highlight;
#[doc(hidden)]
pub mod ide;
pub mod props;
pub mod reactive;
pub mod render;
pub mod task;
pub mod tree;

pub use awaiting::{Await, AwaitProps, FutureOnce};
pub use bd_css::element::ElementKind;
pub use el::{Component, El, Key, get_context, set_context, tags};
pub use events::{Event, EventKind, Modifiers};
pub use props::{Callback, IntoProp, Snippet};
pub use reactive::{Access, Derived, State, effect, effect_with, on_cleanup, untracked};
pub use render::{BoxShadow, Font, PaintOp, Rect, TextAlign, TextMeasure};
pub use task::spawn;
pub use tree::NodeId;

/// Names every compiled component module sees (a glob import, so the
/// component's own `use` items win).
pub mod prelude {
	pub use crate::{Callback, El, Event, Snippet, get_context, set_context, spawn};
}

/// Position marker the `.svelte` compiler wraps around user code:
/// `__at!("File.svelte", line, col, expr)` is `expr`. `bd build` uses it to
/// report rustc errors at the `.svelte` position; with plain `cargo build`,
/// the marker next to an error in the generated file shows where it came from.
#[doc(hidden)]
#[macro_export]
macro_rules! __at {
	// generated code for a tag (component construction): no column offsets
	($file:literal, $line:literal, $col:literal, @tag, $e:expr) => {
		$e
	};
	($file:literal, $line:literal, $col:literal, $e:expr) => {
		$e
	};
}

/// `mod ui { bd_ui::include_ui!(); }`: the components `bd_ui_build::compile`
/// generated in `build.rs`.
#[macro_export]
macro_rules! include_ui {
	() => {
		include!(concat!(env!("OUT_DIR"), "/bd_ui.rs"));
	};
}

/// `BD_UI_PROFILE=1`: print where each frame's time goes.
fn profiling() -> bool {
	static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
	*ON.get_or_init(|| std::env::var_os("BD_UI_PROFILE").is_some())
}

/// A `$bindable` prop: the parent passes its own state; writes go back to it.
pub type Bindable<T> = State<T>;

use bd_css::{ComputedStyle, ElementState, MediaContext, Origin, StyleEngine};
use render::Layout;
use tree::{Flat, NodeKind, Tree};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Dirty {
	/// cascade + layout
	style: bool,
	/// only element states (`:hover`, `:active`, `:focus`) changed: restyle,
	/// and lay out again only if a layout property changed
	states: bool,
	/// absolute positions (scroll) + paint
	paint: bool,
}

/// One mounted UI (one window, or one host element inside Discord).
pub struct Ui {
	tree: Tree,
	engine: StyleEngine,
	media: MediaContext,
	flat: Option<Flat>,
	styles: Vec<ComputedStyle>,
	layout: Layout,
	rects: Vec<Rect>,
	clips: Vec<Option<Rect>>,
	order: Vec<usize>,
	ops: Vec<PaintOp>,
	dirty: Dirty,
	hovered: Vec<NodeId>,
	pressed: Option<NodeId>,
	focused: Option<NodeId>,
	/// frames that did a full restyle/relayout (tests, profiling)
	pub style_passes: u64,
	/// component stylesheets already added (see `el::component_css_since`)
	css_added: usize,
	/// scrollbars from the last paint; the one under the pointer; a drag
	bars: Vec<render::Bar>,
	hot_bar: Option<(NodeId, bool)>,
	bar_drag: Option<BarDrag>,
	/// last `reveal` value seen per element
	revealed: std::collections::HashMap<NodeId, String>,
	/// elements whose `:hover`/`:active`/`:focus` changed since the last frame
	state_changed: Vec<NodeId>,
	/// stylesheets set by name (`set_stylesheet`), to replace them later
	named_sheets: std::collections::HashMap<(Origin, String), bd_css::SheetId>,
}

/// Dragging a scrollbar thumb: which bar, and where in the thumb it was grabbed.
#[derive(Clone, Copy, Debug)]
struct BarDrag {
	node: NodeId,
	vertical: bool,
	grab: f32,
}

impl Ui {
	/// Mount `root` (usually `El::component::<App>(props)`).
	pub fn new(root: El) -> Self {
		let mut tree = Tree::default();
		tree.mount(root);
		let media = MediaContext::default();
		let mut engine = StyleEngine::new();
		engine.set_media(media.clone());
		let mut ui = Ui {
			tree,
			engine,
			media,
			flat: None,
			styles: vec![],
			layout: Layout::default(),
			rects: vec![],
			clips: vec![],
			order: vec![],
			ops: vec![],
			dirty: Dirty {
				style: true,
				states: false,
				paint: true,
			},
			hovered: vec![],
			pressed: None,
			focused: None,
			style_passes: 0,
			css_added: 0,
			bars: vec![],
			hot_bar: None,
			bar_drag: None,
			revealed: Default::default(),
			named_sheets: Default::default(),
			state_changed: vec![],
		};
		ui.update();
		ui
	}

	/// The stylesheet engine (component styles, themes, live edits).
	pub fn engine_mut(&mut self) -> &mut StyleEngine {
		self.dirty.style = true;
		&mut self.engine
	}

	/// Add a stylesheet; returns its parse errors (file:line:col in the name).
	pub fn add_stylesheet(&mut self, origin: Origin, name: &str, css: &str) -> Vec<bd_css::CssError> {
		self.dirty.style = true;
		self.engine.add_sheet(origin, name, css).1
	}

	/// Add or replace the stylesheet called `name` (e.g. values a backend
	/// keeps up to date, like `--titlebar-inset-left`). Lowest origin.
	pub fn set_stylesheet(&mut self, name: &str, css: &str) -> Vec<bd_css::CssError> {
		self.set_stylesheet_at(Origin::Base, name, css)
	}

	/// Replace a live sheet while preserving its cascade origin and order.
	pub fn set_stylesheet_at(&mut self, origin: Origin, name: &str, css: &str) -> Vec<bd_css::CssError> {
		let key = (origin, name.to_owned());
		self.dirty.style = true;
		if let Some(&id) = self.named_sheets.get(&key)
			&& let Some(errs) = self.engine.replace_sheet(id, css)
		{
			return errs;
		}
		let (id, errs) = self.engine.add_sheet(origin, name, css);
		self.named_sheets.insert(key, id);
		errs
	}

	// -------------------------------------------------------------- window controls

	/// What a press at a point does to the window, from the
	/// `window-control="drag|close|min|max"` attribute on the element under
	/// it or an ancestor. Something interactive in between (a tab, a button:
	/// any click/mousedown handler) wins, so it stays clickable.
	pub fn window_control_at(&self, x: f32, y: f32) -> Option<String> {
		let t = self.hit(x, y)?;
		for id in self.chain(t) {
			if let Some(kind) = self.tree.attr(id, "window-control") {
				return Some(kind.to_owned());
			}
			if self.interactive(id) {
				return None;
			}
		}
		None
	}

	fn interactive(&self, id: NodeId) -> bool {
		!self.tree.handlers(id, EventKind::Click).is_empty() || !self.tree.handlers(id, EventKind::MouseDown).is_empty()
	}

	/// Elements with `window-control`, and the interactive elements inside
	/// a drag area (for platforms that hit-test natively, e.g. Windows).
	pub fn window_control_rects(&self) -> (Vec<(Rect, String)>, Vec<Rect>) {
		let Some(f) = &self.flat else { return (vec![], vec![]) };
		let mut areas = vec![];
		let mut blockers = vec![];
		for (i, &id) in f.ids.iter().enumerate() {
			if let Some(kind) = self.tree.attr(id, "window-control") {
				areas.push((self.rects[i], kind.to_owned()));
			} else if self.interactive(id) {
				blockers.push(self.rects[i]);
			}
		}
		blockers.retain(|b| areas.iter().any(|(a, k)| k == "drag" && a.contains(b.x + b.w / 2.0, b.y + b.h / 2.0)));
		(areas, blockers)
	}

	pub fn set_viewport(&mut self, width: f32, height: f32) {
		self.media.width = width;
		self.media.height = height;
		self.engine.set_media(self.media.clone());
		self.dirty.style = true;
	}

	/// [`Self::set_viewport`] only if the size differs (backends call this
	/// every frame).
	pub fn set_viewport_if_changed(&mut self, width: f32, height: f32) {
		if (self.media.width, self.media.height) != (width, height) {
			self.set_viewport(width, height);
		}
	}

	pub fn set_media(&mut self, media: MediaContext) {
		self.media = media.clone();
		self.engine.set_media(media);
		self.dirty.style = true;
	}

	/// Run tasks and effects and re-render stale components/blocks until
	/// nothing changes. Returns true if anything re-rendered.
	pub fn update(&mut self) -> bool {
		let mut any = false;
		for _ in 0..100 {
			task::poll();
			reactive::flush();
			let stale = reactive::take_for_tree(|scope| self.tree.owns_scope(scope));
			if stale.is_empty() && !task::has_woken() {
				break;
			}
			for s in stale {
				any |= self.tree.rerender(s);
			}
		}
		if self.tree.take_changed() {
			self.dirty.style = true;
		}
		self.add_component_css();
		any
	}

	/// Stylesheets of component types used since the last call.
	fn add_component_css(&mut self) {
		let new = el::component_css_since(self.css_added);
		for (path, css) in new {
			self.css_added += 1;
			for e in self.engine.add_sheet(Origin::Base, path, css).1 {
				eprintln!("bd_ui: {path}:{}:{}: {}", e.line, e.column, e.message);
			}
			self.dirty.style = true;
		}
	}

	/// True if a frame would differ from the last one (the backend should
	/// redraw).
	pub fn needs_frame(&self) -> bool {
		self.dirty != Dirty::default() || reactive::pending_for_tree(|scope| self.tree.owns_scope(scope)) || task::has_woken()
	}

	/// Update, then (only as needed) style, lay out, position and paint.
	pub fn frame(&mut self, text: &dyn TextMeasure) -> &[PaintOp] {
		let prof = profiling();
		let t0 = std::time::Instant::now();
		self.update();
		let t_update = t0.elapsed();
		if self.dirty.style || self.flat.is_none() {
			let flat = self.tree.flatten();
			self.styles = render::compute_styles(&flat, &self.tree, &self.engine, &self.media);
			self.layout = render::layout(&flat, &self.tree, &self.styles, &self.engine, (self.media.width, self.media.height), text);
			self.order = render::paint_order(&flat, &self.styles);
			self.flat = Some(flat);
			self.clamp_scroll();
			self.style_passes += 1;
			self.dirty.paint = true;
		} else if self.dirty.states {
			// the cascade reads states from the flattened tree: copy the new bits
			let flat = self.flat.as_mut().unwrap();
			let mut changed = vec![];
			for id in &self.state_changed {
				if let Some(&i) = flat.index.get(id)
					&& self.tree.is_live(*id)
				{
					flat.tree.nodes[i].state = self.tree.get(*id).state;
					changed.push(i);
				}
			}
			let flat = self.flat.as_ref().unwrap();
			let relayout = render::restyle(flat, &self.tree, &self.engine, &self.media, &mut self.styles, &changed);
			if relayout {
				self.layout = render::layout(flat, &self.tree, &self.styles, &self.engine, (self.media.width, self.media.height), text);
				self.order = render::paint_order(flat, &self.styles);
				self.clamp_scroll();
				self.style_passes += 1;
			}
			self.dirty.paint = true;
		}
		let t_style = t0.elapsed();
		if self.dirty.paint {
			let flat = self.flat.as_ref().unwrap();
			(self.rects, self.clips) = render::position(flat, &self.tree, &self.styles, &self.layout);
			if self.reveal() {
				let flat = self.flat.as_ref().unwrap();
				(self.rects, self.clips) = render::position(flat, &self.tree, &self.styles, &self.layout);
			}
			let flat = self.flat.as_ref().unwrap();
			let (ops, bounds, bars, lines) = render::paint(
				flat,
				&self.tree,
				&self.styles,
				&self.rects,
				&self.clips,
				&self.layout.content,
				&self.engine,
				self.focused,
				self.hot_bar,
				text,
			);
			self.ops = ops;
			self.bars = bars;
			for (id, l, scroll_y, lh) in lines {
				if let Some(st) = self.tree.is_live(id).then(|| self.tree.get_mut(id).input.as_mut()).flatten() {
					st.lines = l;
					st.scroll_y = scroll_y;
					st.line_height = lh;
					st.reveal = false;
				}
			}
			for (id, b, offset) in bounds {
				if let Some(st) = self.tree.is_live(id).then(|| self.tree.get_mut(id).input.as_mut()).flatten() {
					st.boundaries = b;
					st.offset = offset;
				}
			}
		}
		if prof {
			eprintln!(
				"bd_ui frame: update {:?}, style+layout {:?}, position+paint {:?}, {} ops",
				t_update,
				t_style - t_update,
				t0.elapsed() - t_style,
				self.ops.len()
			);
		}
		self.dirty = Dirty::default();
		self.state_changed.clear();
		&self.ops
	}

	pub fn paint_list(&self) -> &[PaintOp] {
		&self.ops
	}

	// -------------------------------------------------------------- queries

	/// Elements matching a CSS selector in the last frame's tree.
	pub fn query(&self, selector: &str) -> Result<Vec<NodeId>, String> {
		let Some(f) = &self.flat else { return Ok(vec![]) };
		let sel = bd_css::query::parse(selector)?;
		Ok(bd_css::query::query_all(&f.tree, &sel).into_iter().map(|i| f.ids[i]).collect())
	}

	/// The single element matching `selector` (tests, inspector).
	pub fn find(&self, selector: &str) -> Option<NodeId> {
		match self.query(selector).ok()?.as_slice() {
			[one] => Some(*one),
			_ => None,
		}
	}

	fn flat_index(&self, id: NodeId) -> Option<usize> {
		self.flat.as_ref()?.index.get(&id).copied()
	}

	pub fn rect(&self, id: NodeId) -> Option<Rect> {
		self.flat_index(id).and_then(|i| self.rects.get(i)).copied()
	}

	pub fn computed(&self, id: NodeId) -> Option<&ComputedStyle> {
		self.flat_index(id).and_then(|i| self.styles.get(i))
	}

	/// The element tree as the CSS engine sees it (inspector).
	pub fn style_tree(&self) -> Option<&bd_css::owned::OwnedTree> {
		self.flat.as_ref().map(|f| &f.tree)
	}

	/// Concatenated text under an element (input: its value).
	pub fn text(&self, id: NodeId) -> String {
		let mut s = String::new();
		self.collect_text(id, &mut s);
		s
	}

	fn collect_text(&self, id: NodeId, out: &mut String) {
		let Some(n) = self.tree.try_get(id) else { return };
		if let Some(t) = self.tree.text_of(id) {
			out.push_str(t);
		}
		if let Some(i) = &n.input {
			out.push_str(&i.value);
		}
		for &c in &n.children {
			self.collect_text(c, out);
		}
	}

	pub fn focused(&self) -> Option<NodeId> {
		self.focused
	}

	pub fn scroll_offset(&self, id: NodeId) -> (f32, f32) {
		self.tree.try_get(id).map(|n| n.scroll).unwrap_or_default()
	}

	/// Input caret and selection anchor (char indices).
	pub fn input_caret(&self, id: NodeId) -> Option<(usize, usize)> {
		self.tree.try_get(id)?.input.as_ref().map(|i| (i.caret, i.anchor))
	}

	// -------------------------------------------------------------- input

	/// Topmost element under a point (last frame), respecting clipping.
	pub fn hit(&self, x: f32, y: f32) -> Option<NodeId> {
		let f = self.flat.as_ref()?;
		self.order
			.iter()
			.rev()
			.copied()
			.find(|&i| {
				self.rects[i].contains(x, y)
					&& self.clips[i].is_none_or(|c| c.contains(x, y))
					&& !matches!(self.styles[i].get(bd_css::PropertyId::Display), Some(bd_css::Value::Keyword("none")))
					&& !matches!(self.styles[i].get(bd_css::PropertyId::Visibility), Some(bd_css::Value::Keyword("hidden")))
			})
			.map(|i| f.ids[i])
	}

	/// Element and its ancestors (through components, fragments, blocks).
	fn chain(&self, id: NodeId) -> Vec<NodeId> {
		let mut v = vec![id];
		let mut c = id;
		while let Some(p) = self.tree.parent(c) {
			v.push(p);
			c = p;
		}
		v
	}

	fn set_state(&mut self, ids: &[NodeId], bit: u32, on: bool) {
		for &id in ids {
			if self.tree.is_live(id) {
				let n = self.tree.get_mut(id);
				let before = n.state;
				if on {
					n.state |= bit
				} else {
					n.state &= !bit
				}
				if n.state != before {
					self.dirty.states = true;
					self.state_changed.push(id);
				}
			}
		}
	}

	pub fn pointer_move(&mut self, x: f32, y: f32) {
		// dragging a scrollbar thumb takes the pointer
		if let Some(d) = self.bar_drag {
			self.drag_bar(d, x, y);
			return;
		}
		let hot = self.bar_at(x, y).map(|b| (b.node, b.vertical));
		if hot != self.hot_bar {
			self.hot_bar = hot;
			self.dirty.paint = true;
		}
		let new = self.hit(x, y).map(|t| self.chain(t)).unwrap_or_default();
		let old = std::mem::take(&mut self.hovered);
		// only what was entered or left (shared ancestors stay hovered, so
		// their subtrees aren't restyled)
		let left: Vec<NodeId> = old.iter().copied().filter(|id| !new.contains(id)).collect();
		let entered: Vec<NodeId> = new.iter().copied().filter(|id| !old.contains(id)).collect();
		self.set_state(&left, ElementState::HOVER, false);
		self.set_state(&entered, ElementState::HOVER, true);
		// `onmouseleave` / `onmouseenter` (not bubbling), innermost first
		for &id in old.iter().filter(|id| !new.contains(id)) {
			self.dispatch_one(EventKind::MouseLeave, id, x, y);
		}
		for &id in new.iter().filter(|id| !old.contains(id)) {
			self.dispatch_one(EventKind::MouseEnter, id, x, y);
		}
		// `onmousemove`: to the pressed element while a button is down
		// (dragging, e.g. a splitter), else to what's under the pointer
		let pressed = self.pressed.is_some();
		if let Some(t) = self.pressed.or_else(|| new.first().copied()) {
			self.dispatch(EventKind::MouseMove, t, |e| {
				e.x = x;
				e.y = y;
				e.pressed = pressed;
			});
		}
		self.hovered = new;
		// drag-select in the pressed input
		if let Some(p) = self.pressed.filter(|&p| self.is_input(p)) {
			if let Some(ch) = self.char_at(p, x, y) {
				let st = self.tree.get_mut(p).input.as_mut().unwrap();
				st.caret = ch;
				st.reveal = true;
				self.dirty.paint = true;
			}
		}
	}

	pub fn pointer_down(&mut self, x: f32, y: f32) {
		if let Some(b) = self.bar_at(x, y) {
			self.press_bar(b, x, y);
			return;
		}
		let Some(t) = self.hit(x, y) else {
			self.focus(None);
			return;
		};
		let chain = self.chain(t);
		self.set_state(&chain, ElementState::ACTIVE, true);
		self.pressed = Some(t);
		let focus = chain.iter().copied().find(|&id| self.focusable(id));
		self.focus(focus);
		if self.is_input(t) {
			if let Some(ch) = self.char_at(t, x, y) {
				let st = self.tree.get_mut(t).input.as_mut().unwrap();
				st.caret = ch;
				st.anchor = ch;
				st.goal_x = None;
				st.reveal = true;
				st.completion = None;
				self.dirty.paint = true;
			}
		}
		self.dispatch(EventKind::MouseDown, t, |e| {
			e.x = x;
			e.y = y;
		});
	}

	pub fn pointer_up(&mut self, x: f32, y: f32) {
		if self.bar_drag.take().is_some() {
			self.hot_bar = self.bar_at(x, y).map(|b| (b.node, b.vertical));
			self.dirty.paint = true;
			return;
		}
		let pressed = self.pressed.take();
		if let Some(p) = pressed {
			let chain = self.chain(p);
			self.set_state(&chain, ElementState::ACTIVE, false);
		}
		let Some(t) = self.hit(x, y) else { return };
		self.dispatch(EventKind::MouseUp, t, |e| {
			e.x = x;
			e.y = y;
		});
		// a click: released on the pressed element or inside it
		if let Some(p) = pressed {
			if self.chain(t).contains(&p) {
				self.dispatch(EventKind::Click, t, |e| {
					e.x = x;
					e.y = y;
				});
			}
		}
	}

	/// Wheel: `onwheel` handlers, then (unless stopped) scroll the innermost
	/// scrollable element under the pointer that can move that way.
	pub fn wheel(&mut self, x: f32, y: f32, dx: f32, dy: f32) {
		let Some(t) = self.hit(x, y) else { return };
		if self.dispatch(EventKind::Wheel, t, |e| {
			e.x = x;
			e.y = y;
			e.delta = (dx, dy);
		}) {
			return;
		}
		// a multi-line input scrolls its own text (clamped when painted)
		if self.is_multiline(t)
			&& let Some(st) = self.tree.get_mut(t).input.as_mut()
		{
			st.scroll_y = (st.scroll_y + dy).max(0.0);
			st.offset = (st.offset + dx).max(0.0);
			self.dirty.paint = true;
			return;
		}
		for id in self.chain(t) {
			let Some(i) = self.flat_index(id) else { continue };
			let (sx, sy) = render::scrolls(&self.styles[i]);
			let (max_x, max_y) = self.max_scroll(i);
			let cur = self.tree.get(id).scroll;
			let nx = if sx { (cur.0 + dx).clamp(0.0, max_x) } else { cur.0 };
			let ny = if sy { (cur.1 + dy).clamp(0.0, max_y) } else { cur.1 };
			if (nx, ny) != cur {
				self.set_scroll(i, id, (nx, ny));
				return;
			}
		}
	}

	fn max_scroll(&self, i: usize) -> (f32, f32) {
		let r = self.layout.rel[i];
		let (cw, ch) = self.layout.content[i];
		((cw - r.w).max(0.0), (ch - r.h).max(0.0))
	}

	/// Content shrank: keep scroll offsets in range.
	fn clamp_scroll(&mut self) {
		let Some(f) = &self.flat else { return };
		let ids: Vec<(usize, NodeId)> = f.ids.iter().copied().enumerate().collect();
		for (i, id) in ids {
			let (mx, my) = self.max_scroll(i);
			let stick = self.tree.attr(id, "stick-to-bottom").is_some();
			let n = self.tree.get_mut(id);
			n.scroll = (n.scroll.0.min(mx), n.scroll.1.min(my));
			// `stick-to-bottom`: follow new content unless the user scrolled up
			if stick && !n.unpinned {
				n.scroll.1 = my;
			}
		}
	}

	/// Set a scroll offset (wheel, scrollbar), noting whether a
	/// `stick-to-bottom` element is still at its end.
	fn set_scroll(&mut self, i: usize, id: NodeId, to: (f32, f32)) {
		let (_, my) = self.max_scroll(i);
		let n = self.tree.get_mut(id);
		n.scroll = to;
		n.unpinned = to.1 < my - 1.0;
		self.dirty.paint = true;
	}

	/// `reveal="<token>"`: when the token changes, scroll the element's
	/// scrollable ancestors so it's visible (e.g. a newly selected row).
	/// Returns true if any scroll offset changed.
	fn reveal(&mut self) -> bool {
		let Some(f) = &self.flat else { return false };
		let mut todo = vec![];
		for (i, &id) in f.ids.iter().enumerate() {
			if let Some(tok) = self.tree.attr(id, "reveal")
				&& self.revealed.get(&id).map(String::as_str) != Some(tok)
			{
				todo.push((i, id, tok.to_owned()));
			}
		}
		// an empty token only records the state (rows that aren't the target)
		let todo: Vec<_> = todo
			.into_iter()
			.filter(|(_, id, tok)| {
				if tok.is_empty() {
					self.revealed.insert(*id, String::new());
					return false;
				}
				true
			})
			.collect();
		if todo.is_empty() {
			return false;
		}
		let mut moved = false;
		for (i, id, tok) in todo {
			self.revealed.insert(id, tok);
			let target = self.rects[i];
			let f = self.flat.as_ref().unwrap();
			let mut p = f.tree.nodes[i].parent();
			while let Some(a) = p {
				p = f.tree.nodes[a].parent();
				let (_, sy) = render::scrolls(&self.styles[a]);
				if !sy {
					continue;
				}
				let view = self.rects[a];
				let aid = f.ids[a];
				let cur = self.tree.get(aid).scroll;
				let (_, my) = self.max_scroll(a);
				let mut y = cur.1;
				if target.y < view.y {
					y -= view.y - target.y + 8.0;
				} else if target.y + target.h > view.y + view.h {
					y += target.y + target.h - (view.y + view.h) + 8.0;
				}
				let y = y.clamp(0.0, my.max(0.0));
				if y != cur.1 {
					self.tree.get_mut(aid).scroll.1 = y;
					moved = true;
				}
				break;
			}
		}
		moved
	}

	/// A key press: handlers on the focused element (bubbling), then the
	/// default action unless a handler stopped it (Tab moves focus; inputs
	/// edit).
	pub fn key_down(&mut self, key: &str, modifiers: Modifiers) {
		let Some(t) = self.focused.or(self.tree.root) else { return };
		if self.dispatch(EventKind::KeyDown, t, |e| {
			e.key = Some(key.to_owned());
			e.modifiers = modifiers;
		}) {
			return;
		}
		let k = key.to_ascii_lowercase();
		if let Some(f) = self.focused.filter(|&f| self.is_multiline(f)) {
			if self.completion_key(f, &k) {
				return;
			}
			// anything else that isn't typing closes it
			if let Some(st) = self.tree.get_mut(f).input.as_mut()
				&& k != "backspace"
			{
				st.completion = None;
			}
		}
		if k == "tab" {
			// a code editor takes Tab (Shift-Tab still leaves it)
			if let Some(f) = self.focused.filter(|&f| self.is_multiline(f))
				&& !modifiers.shift
			{
				self.insert(f, "\t");
				return;
			}
			self.focus_next(modifiers.shift);
			return;
		}
		if let Some(f) = self.focused.filter(|&f| self.is_input(f)) {
			self.edit_key(f, &k, modifiers);
			if k == "backspace" && self.is_multiline(f) {
				self.update_completion(f);
			}
		}
	}

	/// Committed text (typing, paste, IME commit) into the focused input.
	pub fn text_input(&mut self, s: &str) {
		let Some(f) = self.focused.filter(|&f| self.is_input(f)) else { return };
		// a multi-line input keeps newlines and tabs (paste)
		let multi = self.is_multiline(f);
		let s: String = s
			.replace("\r\n", "\n")
			.chars()
			.filter(|c| !c.is_control() || (multi && (*c == '\n' || *c == '\t')))
			.collect();
		if multi && s.chars().count() == 1 && self.auto_pair(f, s.chars().next().unwrap()) {
			self.update_completion(f);
			return;
		}
		self.insert(f, &s);
		if multi {
			self.update_completion(f);
		}
	}

	/// Code editors (`lang="css"` with `complete-properties` /
	/// `complete-selectors`, newline-separated): candidates for the word
	/// before the caret, by what the highlighter says is being typed.
	fn update_completion(&mut self, f: NodeId) {
		let lists = (
			self.tree.attr(f, "complete-properties").map(str::to_owned),
			self.tree.attr(f, "complete-selectors").map(str::to_owned),
		);
		let css = self.tree.attr(f, "lang") == Some("css");
		let Some(st) = self.tree.get_mut(f).input.as_mut() else { return };
		st.completion = None;
		if !css || st.caret != st.anchor {
			return;
		}
		let chars: Vec<char> = st.value.chars().collect();
		let caret = st.caret.min(chars.len());
		let word_char = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '#');
		let mut start = caret;
		while start > 0 && word_char(chars[start - 1]) {
			start -= 1;
		}
		// a selector word starts at its last `.`/`#` (`div.ro` completes `.row`)
		if let Some(p) = chars[start..caret].iter().rposition(|c| *c == '.' || *c == '#') {
			start += p;
		}
		if caret - start < 1 || (caret - start == 1 && matches!(chars[start], '.' | '#')) {
			return;
		}
		let word: String = chars[start..caret].iter().collect();
		let byte = st.byte(caret - 1);
		let tok = crate::highlight::css(&st.value)
			.into_iter()
			.find(|(a, b, _)| *a <= byte && byte < *b)
			.map(|t| t.2);
		let property = match tok {
			Some(crate::highlight::Tok::Property) => true,
			Some(crate::highlight::Tok::Selector) => false,
			_ => return,
		};
		let list = if property { lists.0 } else { lists.1 };
		let Some(list) = list else { return };
		let lw = word.to_lowercase();
		let items: Vec<String> = list
			.lines()
			.filter(|c| c.to_lowercase().starts_with(&lw) && *c != word)
			.take(8)
			.map(str::to_owned)
			.collect();
		if !items.is_empty() {
			st.completion = Some(tree::Completion {
				items,
				selected: 0,
				start,
				property,
			});
		}
		self.dirty.paint = true;
	}

	/// Keys while the completion popup is open; true if it took the key.
	fn completion_key(&mut self, f: NodeId, k: &str) -> bool {
		let Some(st) = self.tree.get_mut(f).input.as_mut() else { return false };
		let Some(c) = st.completion.as_mut() else { return false };
		match k {
			"up" | "arrowup" => c.selected = (c.selected + c.items.len() - 1) % c.items.len(),
			"down" | "arrowdown" => c.selected = (c.selected + 1) % c.items.len(),
			"escape" => st.completion = None,
			"enter" | "return" | "tab" => {
				let c = st.completion.take().unwrap();
				let item = c.items[c.selected].clone();
				let next = st.value.chars().nth(st.caret);
				let ins = if c.property && next != Some(':') { format!("{item}: ") } else { item };
				let (start, caret) = (c.start, st.caret);
				self.edit(f, |st| {
					let (ba, bb) = (st.byte(start), st.byte(caret));
					st.value.replace_range(ba..bb, &ins);
					st.caret = start + ins.chars().count();
					st.anchor = st.caret;
				});
			}
			_ => return false,
		}
		self.dirty.paint = true;
		true
	}

	/// Code editors: typing an opener inserts its closer after the caret;
	/// typing a closer that's already next steps over it.
	fn auto_pair(&mut self, f: NodeId, c: char) -> bool {
		let Some(st) = self.tree.get(f).input.as_ref() else { return false };
		let (a, b) = st.selection();
		let next = st.value.chars().nth(b);
		let close = match c {
			'{' => Some('}'),
			'(' => Some(')'),
			'[' => Some(']'),
			'"' | '\'' => Some(c),
			_ => None,
		};
		if matches!(c, '}' | ')' | ']' | '"' | '\'') && a == b && next == Some(c) {
			let st = self.tree.get_mut(f).input.as_mut().unwrap();
			st.caret += 1;
			st.anchor = st.caret;
			st.reveal = true;
			self.dirty.paint = true;
			return true;
		}
		// `}` on a line of only indentation: one level less
		if c == '}' && a == b {
			let (start, _) = st.line_of(a);
			let before: String = st.value.chars().skip(start).take(a - start).collect();
			if !before.is_empty() && before.chars().all(|ch| ch == '\t' || ch == ' ') {
				let drop = if before.ends_with('\t') {
					1
				} else {
					before.chars().rev().take_while(|ch| *ch == ' ').count().min(4)
				};
				self.edit(f, |st| {
					let (ba, bb) = (st.byte(a - drop), st.byte(a));
					st.value.replace_range(ba..bb, "}");
					st.caret = a - drop + 1;
					st.anchor = st.caret;
				});
				return true;
			}
		}
		let Some(close) = close else { return false };
		// quotes pair only where a word doesn't continue
		if (c == '"' || c == '\'') && next.is_some_and(|n| n.is_alphanumeric()) {
			return false;
		}
		self.edit(f, |st| {
			let (a, b) = st.selection();
			let (ba, bb) = (st.byte(a), st.byte(b));
			let inner = st.value[ba..bb].to_owned();
			st.value.replace_range(ba..bb, &format!("{c}{inner}{close}"));
			st.caret = a + 1 + inner.chars().count();
			st.anchor = if a == b { st.caret } else { a + 1 };
		});
		true
	}

	/// Enter in a code editor: keep the line's indentation; between `{` and
	/// `}` open an indented line with the brace below it.
	fn newline(&mut self, f: NodeId) {
		let Some(st) = self.tree.get(f).input.as_ref() else { return };
		let (start, _) = st.line_of(st.caret);
		let chars: Vec<char> = st.value.chars().collect();
		let indent: String = chars[start..].iter().take_while(|c| **c == ' ' || **c == '\t').collect();
		let (a, b) = st.selection();
		let before = a.checked_sub(1).and_then(|i| chars.get(i)).copied();
		let after = chars.get(b).copied();
		if before == Some('{') && after == Some('}') {
			let ins = format!("\n{indent}\t\n{indent}");
			let caret = a + 2 + indent.chars().count();
			self.edit(f, |st| {
				let (ba, bb) = (st.byte(a), st.byte(b));
				st.value.replace_range(ba..bb, &ins);
				st.caret = caret;
				st.anchor = caret;
			});
		} else {
			self.insert(f, &format!("\n{indent}"));
		}
	}

	pub fn undo(&mut self, redo: bool) {
		let Some(f) = self.focused.filter(|&f| self.is_input(f)) else { return };
		let st = self.tree.get_mut(f).input.as_mut().unwrap();
		let from = if redo { st.redo.pop() } else { st.undo.pop() };
		let Some((v, c, a)) = from else { return };
		let cur = (std::mem::replace(&mut st.value, v), st.caret, st.anchor);
		if redo {
			st.undo.push(cur)
		} else {
			st.redo.push(cur)
		}
		st.caret = c;
		st.anchor = a;
		st.typing_at = None;
		st.reveal = true;
		let value = st.value.clone();
		st.edited_since_change = true;
		if let Some(b) = self.tree.get(f).bind_value {
			reactive::untracked(|| b.set(value.clone()));
		}
		self.tree.mark_changed();
		self.dirty.style = true;
		self.dispatch(EventKind::Input, f, |e| e.value = Some(value));
	}

	/// Replace the selection with `s`.
	fn insert(&mut self, f: NodeId, s: &str) {
		self.edit(f, |st| {
			let (a, b) = st.selection();
			let (ba, bb) = (st.byte(a), st.byte(b));
			st.value.replace_range(ba..bb, s);
			st.caret = a + s.chars().count();
			st.anchor = st.caret;
			st.goal_x = None;
		});
	}

	fn edit_key(&mut self, f: NodeId, k: &str, m: Modifiers) {
		let shortcut = m.platform || m.ctrl;
		match k {
			"backspace" | "delete" if !(m.alt && k == "backspace") => {
				let multi = self.is_multiline(f);
				self.edit(f, |st| {
					let (mut a, mut b) = st.selection();
					if multi && k == "backspace" && a == b && a > 0 {
						let (p, n) = (st.value.chars().nth(a - 1), st.value.chars().nth(a));
						// between an empty pair: both go
						if matches!(
							(p, n),
							(Some('{'), Some('}'))
								| (Some('('), Some(')'))
								| (Some('['), Some(']'))
								| (Some('"'), Some('"'))
								| (Some('\''), Some('\''))
						) {
							a -= 1;
							b += 1;
						}
					}
					if a == b {
						if k == "backspace" && a > 0 {
							a -= 1;
						} else if k == "delete" && b < st.len() {
							b += 1;
						}
					}
					let (ba, bb) = (st.byte(a), st.byte(b));
					st.value.replace_range(ba..bb, "");
					st.caret = a;
					st.anchor = a;
				})
			}
			"left" | "arrowleft" | "right" | "arrowright" | "home" | "end" | "up" | "arrowup" | "down" | "arrowdown" => {
				let multi = self.is_multiline(f);
				let st = self.tree.get_mut(f).input.as_mut().unwrap();
				let len = st.len();
				let (a, b) = st.selection();
				let left = matches!(k, "left" | "arrowleft");
				let right = matches!(k, "right" | "arrowright");
				let up = matches!(k, "up" | "arrowup");
				let down = matches!(k, "down" | "arrowdown");
				let (line_start, line_end) = st.line_of(st.caret);
				let vertical = (up || down) && !m.platform;
				st.caret = match () {
					// whole document (cmd+up/down), line ends (home/end, cmd+left/right)
					_ if (up && m.platform) || (k == "home" && !multi) => 0,
					_ if (down && m.platform) || (k == "end" && !multi) => len,
					_ if k == "home" || (left && m.platform) => line_start,
					_ if k == "end" || (right && m.platform) => line_end,
					// words (option/alt)
					_ if left && m.alt => st.word_left(st.caret),
					_ if right && m.alt => st.word_right(st.caret),
					_ if left && !m.shift && a != b => a,
					_ if right && !m.shift && a != b => b,
					_ if left => st.caret.saturating_sub(1),
					_ if right => (st.caret + 1).min(len),
					// lines: the same x on the next/previous line (single-line: ends)
					_ if vertical && !multi => {
						if up {
							0
						} else {
							len
						}
					}
					_ => {
						let li = st.lines.iter().rposition(|(c, _)| *c <= st.caret).unwrap_or(0);
						let x = st
							.goal_x
							.unwrap_or_else(|| st.lines.get(li).and_then(|(c, b)| b.get(st.caret - c)).copied().unwrap_or(0.0));
						st.goal_x = Some(x);
						let target = if up {
							li.checked_sub(1)
						} else {
							Some(li + 1).filter(|&t| t < st.lines.len())
						};
						match target.and_then(|t| st.lines.get(t)) {
							Some((c, b)) if !b.is_empty() => {
								c + (0..b.len()).min_by(|&p, &q| (b[p] - x).abs().total_cmp(&(b[q] - x).abs())).unwrap_or(0)
							}
							Some((c, _)) => *c,
							None if up => 0,
							None => len,
						}
					}
				};
				if !vertical {
					st.goal_x = None;
				}
				if !m.shift {
					st.anchor = st.caret;
				}
				st.reveal = true;
				self.dirty.paint = true;
			}
			// word delete (option/alt + backspace)
			"backspace" if m.alt => self.edit(f, |st| {
				let to = st.word_left(st.caret);
				let (ba, bb) = (st.byte(to), st.byte(st.caret));
				st.value.replace_range(ba..bb, "");
				st.caret = to;
				st.anchor = to;
			}),
			"a" if shortcut => {
				let st = self.tree.get_mut(f).input.as_mut().unwrap();
				st.anchor = 0;
				st.caret = st.len();
				self.dirty.paint = true;
			}
			"enter" | "return" if self.is_multiline(f) => self.newline(f),
			"z" if shortcut => self.undo(m.shift),
			"y" if shortcut && !cfg!(target_os = "macos") => self.undo(true),
			"enter" | "return" => self.commit(f),
			_ => {}
		}
	}

	/// Apply an edit: value, `bind:value`, `oninput`.
	fn edit(&mut self, f: NodeId, op: impl FnOnce(&mut tree::InputState)) {
		let st = self.tree.get_mut(f).input.as_mut().unwrap();
		let before = st.value.clone();
		let (caret0, anchor0) = (st.caret, st.anchor);
		op(st);
		st.reveal = true;
		if st.value == before {
			self.dirty.paint = true;
			return;
		}
		// undo: one step per change; typing a run of characters is one step
		let typed = st.value.chars().count() == before.chars().count() + 1 && st.caret == caret0 + 1 && caret0 == anchor0;
		let typed_char = typed.then(|| st.value.chars().nth(caret0)).flatten().filter(|c| !c.is_whitespace());
		if !(typed_char.is_some() && st.typing_at == Some(caret0)) {
			st.undo.push((before, caret0, anchor0));
			if st.undo.len() > 500 {
				st.undo.remove(0);
			}
		}
		st.typing_at = typed_char.map(|_| st.caret);
		st.redo.clear();
		st.edited_since_change = true;
		let value = st.value.clone();
		if let Some(b) = self.tree.get(f).bind_value {
			reactive::untracked(|| b.set(value.clone()));
		}
		self.tree.mark_changed();
		self.dirty.style = true;
		self.dispatch(EventKind::Input, f, |e| e.value = Some(value));
	}

	fn commit(&mut self, f: NodeId) {
		let Some(st) = self.tree.get_mut(f).input.as_mut() else { return };
		if !std::mem::take(&mut st.edited_since_change) {
			return;
		}
		let value = st.value.clone();
		self.dispatch(EventKind::Change, f, |e| e.value = Some(value));
	}

	fn is_input(&self, id: NodeId) -> bool {
		self.tree.try_get(id).is_some_and(|n| n.input.is_some())
	}

	/// Char boundary nearest to window x in an input (last paint).
	fn char_at(&self, id: NodeId, x: f32, y: f32) -> Option<usize> {
		let i = self.flat_index(id)?;
		let st = self.tree.get(id).input.as_ref()?;
		let s = &self.styles[i];
		let ctx = self.engine.length_ctx(s);
		let pad = |p| match s.get(p) {
			Some(bd_css::Value::Length(l)) => l.resolve(&ctx).px,
			_ => 0.0,
		};
		let (pad_l, pad_t) = (pad(bd_css::PropertyId::PaddingLeft), pad(bd_css::PropertyId::PaddingTop));
		if !st.lines.is_empty() {
			// multi-line: the line from y, then the column from x (after the gutter)
			let lh = st.line_height.max(1.0);
			let li = (((y - self.rects[i].y - pad_t + st.scroll_y) / lh).floor().max(0.0) as usize).min(st.lines.len() - 1);
			let (c0, b) = &st.lines[li];
			let gutter = self.gutter_width(id);
			let local = x - self.rects[i].x - pad_l - gutter + st.offset;
			if b.is_empty() {
				return Some(*c0);
			}
			return Some(
				c0 + (0..b.len())
					.min_by(|&p, &q| (b[p] - local).abs().total_cmp(&(b[q] - local).abs()))
					.unwrap_or(0),
			);
		}
		let local = x - self.rects[i].x - pad_l + st.offset;
		let b = &st.boundaries;
		if b.is_empty() {
			return Some(0);
		}
		Some(
			(0..b.len())
				.min_by(|&p, &q| (b[p] - local).abs().total_cmp(&(b[q] - local).abs()))
				.unwrap_or(0),
		)
	}

	/// Width of a multi-line input's line-number gutter (same rule as paint).
	fn gutter_width(&self, id: NodeId) -> f32 {
		if self.tree.attr(id, "line-numbers").is_none() {
			return 0.0;
		}
		let Some(st) = self.tree.get(id).input.as_ref() else { return 0.0 };
		// digits of the line count, at the measured char width of line 1
		let digits = st.lines.len().to_string().len() as f32;
		let w1 = st.lines.first().and_then(|(_, b)| b.get(1).copied()).unwrap_or(7.0);
		digits * w1 + 14.0
	}

	fn is_multiline(&self, id: NodeId) -> bool {
		self.tree.try_get(id).is_some() && self.tree.attr(id, "multiline").is_some()
	}

	/// The focused input's selected text (the backend copies it).
	pub fn selected_text(&self) -> Option<String> {
		let f = self.focused.filter(|&f| self.is_input(f))?;
		let st = self.tree.get(f).input.as_ref()?;
		let t = st.selected();
		(!t.is_empty()).then(|| t.to_owned())
	}

	/// Cut: the selected text, removed from the focused input.
	pub fn cut_selection(&mut self) -> Option<String> {
		let t = self.selected_text()?;
		let f = self.focused?;
		self.edit(f, |st| {
			let (a, b) = st.selection();
			let (ba, bb) = (st.byte(a), st.byte(b));
			st.value.replace_range(ba..bb, "");
			st.caret = a;
			st.anchor = a;
		});
		Some(t)
	}

	fn focusable(&self, id: NodeId) -> bool {
		let Some(n) = self.tree.try_get(id) else { return false };
		match n.kind {
			NodeKind::Element(ElementKind::Input) => n.attrs.iter().all(|(k, _)| k != "disabled"),
			NodeKind::Element(_) => {
				n.attrs.iter().any(|(k, v)| k == "tabindex" && v.parse::<i32>().is_ok_and(|t| t >= 0))
					|| n.handlers.iter().any(|(k, _)| *k == EventKind::KeyDown)
			}
			_ => false,
		}
	}

	/// Tab order: focusable elements in tree order (tabindex > 0 first, by value).
	fn focus_next(&mut self, back: bool) {
		let Some(f) = &self.flat else { return };
		let mut order: Vec<(i32, usize, NodeId)> = f
			.ids
			.iter()
			.enumerate()
			.filter(|&(_, &id)| self.focusable(id))
			.map(|(pos, &id)| {
				let t = self.tree.attr(id, "tabindex").and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
				(if t > 0 { t } else { i32::MAX }, pos, id)
			})
			.collect();
		order.sort();
		if order.is_empty() {
			return;
		}
		let cur = self.focused.and_then(|c| order.iter().position(|o| o.2 == c));
		let next = match (cur, back) {
			(None, false) => 0,
			(None, true) => order.len() - 1,
			(Some(i), false) => (i + 1) % order.len(),
			(Some(i), true) => (i + order.len() - 1) % order.len(),
		};
		self.focus(Some(order[next].2));
	}

	/// Move focus (`:focus` state, focus/blur events; blur commits inputs).
	pub fn focus(&mut self, id: Option<NodeId>) {
		if self.focused == id {
			return;
		}
		if let Some(old) = self.focused.take() {
			self.set_state(&[old], ElementState::FOCUS, false);
			if self.is_input(old) {
				self.commit(old);
			}
			self.dispatch(EventKind::Blur, old, |_| {});
		}
		if let Some(new) = id {
			self.set_state(&[new], ElementState::FOCUS, true);
			self.focused = Some(new);
			self.dispatch(EventKind::Focus, new, |_| {});
		}
		self.dirty.paint = true;
	}

	// -------------------------------------------------------------- scrollbars

	/// The scrollbar at a point (last paint), with a little slack.
	fn bar_at(&self, x: f32, y: f32) -> Option<render::Bar> {
		self.bars.iter().rev().copied().find(|b| {
			let t = b.track;
			x >= t.x - 2.0 && x < t.x + t.w + 2.0 && y >= t.y - 2.0 && y < t.y + t.h + 2.0
		})
	}

	/// Press on a scrollbar: grab the thumb, or page towards the click.
	fn press_bar(&mut self, b: render::Bar, x: f32, y: f32) {
		let (pos, start, len) = if b.vertical {
			(y, b.thumb.y, b.thumb.h)
		} else {
			(x, b.thumb.x, b.thumb.w)
		};
		if pos >= start && pos < start + len {
			self.bar_drag = Some(BarDrag {
				node: b.node,
				vertical: b.vertical,
				grab: pos - start,
			});
			self.hot_bar = Some((b.node, b.vertical));
			self.dirty.paint = true;
			return;
		}
		let Some(i) = self.flat_index(b.node) else { return };
		let page = if b.vertical { self.rects[i].h } else { self.rects[i].w } * 0.9;
		let cur = self.tree.get(b.node).scroll;
		let step = if pos < start { -page } else { page };
		let to = if b.vertical {
			(cur.0, (cur.1 + step).clamp(0.0, b.max))
		} else {
			((cur.0 + step).clamp(0.0, b.max), cur.1)
		};
		self.set_scroll(i, b.node, to);
	}

	fn drag_bar(&mut self, d: BarDrag, x: f32, y: f32) {
		let Some(b) = self.bars.iter().copied().find(|b| b.node == d.node && b.vertical == d.vertical) else {
			return;
		};
		let Some(i) = self.flat_index(b.node) else { return };
		let (pos, track_start, track_len, thumb_len) = if b.vertical {
			(y, b.track.y, b.track.h, b.thumb.h)
		} else {
			(x, b.track.x, b.track.w, b.thumb.w)
		};
		let room = (track_len - thumb_len).max(1.0);
		let off = ((pos - d.grab - track_start) / room).clamp(0.0, 1.0) * b.max;
		let cur = self.tree.get(b.node).scroll;
		let to = if b.vertical { (cur.0, off) } else { (off, cur.1) };
		if to != cur {
			self.set_scroll(i, b.node, to);
		}
	}

	/// Handlers on one element only (enter/leave don't bubble).
	fn dispatch_one(&mut self, kind: EventKind, id: NodeId, x: f32, y: f32) {
		if !self.tree.is_live(id) {
			return;
		}
		let mut e = Event::new(kind, id);
		e.x = x;
		e.y = y;
		for h in self.tree.handlers(id, kind) {
			reactive::untracked(|| h(&e));
		}
	}

	/// Call handlers from `target` up to the root until one stops it.
	/// Returns true if stopped (the default action is skipped).
	fn dispatch(&mut self, kind: EventKind, target: NodeId, fill: impl FnOnce(&mut Event)) -> bool {
		let mut e = Event::new(kind, target);
		fill(&mut e);
		for id in self.chain(target) {
			for h in self.tree.handlers(id, kind) {
				reactive::untracked(|| h(&e));
			}
			if e.stopped.get() {
				return true;
			}
		}
		false
	}
}

impl Drop for Ui {
	fn drop(&mut self) {
		self.tree.clear();
	}
}
