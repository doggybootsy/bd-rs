//! Paint tier: CSS drawn into Phoenix's quads.
//!
//! GPUI records every background/border as a `scene::Quad` (`#[repr(C)]`,
//! shared with the Metal shaders; Phoenix ships the shader header, which
//! gives the layout: bounds +8, background +40 (tag, color space, solid
//! Hsla +48), border colour +112, corner radii +128, border widths +144;
//! 160 bytes). `Scene::insert_primitive::<Quad>` (found by name) receives it
//! by pointer in x1: the pre-hook rewrites it for the element being painted
//! (the tracker's paint stack) from the cascade over the live element tree.

use bd_css::properties::{PropertyId as P, Value};
use bd_css::values::{Color, Rgba};
use bd_css::{Origin, StyleEngine};
use betterdiscord::hook;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// What a matched rule changes about an element's quad.
#[derive(Clone, Copy, Debug, Default)]
pub struct Overrides {
	pub background: Option<[f32; 4]>,
	pub border_color: Option<[f32; 4]>,
	/// CSS px
	pub border_width: Option<[f32; 4]>,
	pub radius: Option<[f32; 4]>,
	pub opacity: Option<f32>,
	/// text colour (a rule set it here or on an ancestor)
	pub color: Option<[f32; 4]>,
}

/// One GPUI window's styles: its element tree (as built when the frame
/// began painting), each element's cascade worked out when it paints.
#[derive(Default)]
struct WinStyles {
	/// the sheet generation these were computed for
	generation: u64,
	/// [`shape_of`] the tree the styles were worked out for
	shape: u64,
	/// the tree revision indexed
	revision: u64,
	/// the draw they were indexed in (slots are only valid there)
	draw: u64,
	owned: bd_css::owned::OwnedTree,
	/// arena slot of an element laid out this frame → node index
	slot_idx: HashMap<usize, usize>,
	/// per node: kept from an earlier frame (not laid out in the latest)
	reused: Vec<bool>,
	/// node bounds (logical px)
	bounds: Vec<Option<[f32; 4]>>,
	styles: Vec<Option<bd_css::ComputedStyle>>,
	over: Vec<Option<Overrides>>,
	/// text colour a rule set (here or inherited from where it did)
	color_set: Vec<Option<[f32; 4]>>,
	/// `box` nodes with a background (no element paints them), outermost
	/// first; worked out on first need each tree
	styled_boxes: Option<Vec<(usize, Overrides, [f32; 4])>>,
	/// nodes with a text colour CSS set (here or above), smallest first
	colored: Option<Vec<(usize, [f32; 4], [f32; 4])>>,
	/// node bounds (rounded to ¼ px) → nodes, in tree order
	by_bounds: HashMap<[i32; 4], Vec<usize>>,
	/// (x, width) → nodes, in tree order
	by_column: HashMap<[i32; 2], Vec<usize>>,
}

/// GPUI window → its styles
static STYLES: Mutex<Option<HashMap<usize, WinStyles>>> = Mutex::new(None);
/// device px per logical px
static SCALE: Mutex<f32> = Mutex::new(0.0);
/// `Window`'s content-mask stack: (length field, pointer field)
static CLIP_FIELDS: std::sync::OnceLock<(usize, usize)> = std::sync::OnceLock::new();

pub fn set_content_mask_fields(f: (usize, usize)) {
	let _ = CLIP_FIELDS.set(f);
}

/// An element painting now (innermost last).
#[derive(Clone, Copy)]
struct Painting {
	slot: usize,
	idx: Option<usize>,
	/// its style is worked out (on its first primitive / child / end: after
	/// its `.group()` name was pushed)
	resolved: bool,
	o: Overrides,
	bounds: Option<[f32; 4]>,
	/// a background it hasn't drawn yet (BD inserts it before what it paints)
	bg_pending: bool,
	/// its own quad (same box) was restyled
	own_done: bool,
	child_started: bool,
	/// GPUI's clip when it started painting (logical px)
	clip: Option<[f32; 4]>,
	/// a `box` (a layout node without an element, nothing paints it): its
	/// background goes in before the first thing painted inside it
	virtual_box: bool,
	/// GPUI's clip when its first child started painting (what its children,
	/// and boxes among them, paint under)
	child_clip: Option<[f32; 4]>,
	/// the bounds its paint got (to find it when its address isn't one the
	/// tree knows: elements painted again without being laid out)
	painted_at: Option<[f32; 4]>,
	/// something was painted while it was painting (a quad of its box after
	/// that is an overlay, not its background)
	painted_any: bool,
	/// its tag or type class (which of several nodes of the same box it is)
	hint: Option<&'static str>,
	/// the element (address) its background went to (itself, or the first
	/// div inside with its box)
	bg_to: usize,
	/// a view's element (the element its `render` returned has its style)
	view: bool,
}

thread_local! {
	/// the GPUI window being drawn on this thread
	static DRAWING: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
	/// this frame's (elements painting, found in the tree)
	static FRAME_COUNTS: std::cell::Cell<(u32, u32)> = const { std::cell::Cell::new((0, 0)) };
	/// draws started on this thread
	static DRAWS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
	/// the scene primitives went into this frame
	static SCENE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
	static STACK: std::cell::RefCell<Vec<Painting>> = const { std::cell::RefCell::new(Vec::new()) };
	/// (element painting, primitive) that triggered the last box background
	static TRIGGER: std::cell::Cell<(usize, [f32; 4])> = const { std::cell::Cell::new((0, [0.0; 4])) };
	/// styled boxes something was painted in this frame before their
	/// background could go in
	static BOX_SEEN: std::cell::RefCell<std::collections::HashSet<usize>> = std::cell::RefCell::new(Default::default());
	/// boxes whose background went in this frame
	static BOX_DONE: std::cell::RefCell<std::collections::HashSet<usize>> = std::cell::RefCell::new(Default::default());
}

/// The draw ended: hooks outside a tracked draw do nothing.
pub fn frame_end() {
	let (n, f) = FRAME_COUNTS.with(|c| c.replace((0, 0)));
	if trace()
		&& let Ok(mut l) = LAST_FRAMES.try_lock()
	{
		l.push(format!("{f}/{n}"));
		if l.len() > 10 {
			l.remove(0);
		}
		betterdiscord::status::set("css.frames", true, format!("found/painting per frame: {}", l.join(" ")));
	}
	if DRAWING.with(|d| d.get()) != 0
		&& let Ok(mut t) = REPORTED.try_lock()
		&& t.is_none_or(|t| t.elapsed() > std::time::Duration::from_millis(250))
	{
		*t = Some(std::time::Instant::now());
		report();
	}
	DRAWING.with(|d| d.set(0));
	STACK.with(|s| s.borrow_mut().clear());
}

/// `window` starts drawing.
pub fn frame_start(window: usize) {
	DRAWING.with(|d| d.set(window));
	DRAWS.with(|d| d.set(d.get() + 1));
	SCENE.with(|s| s.set(0));
	STACK.with(|s| s.borrow_mut().clear());
	BOX_DONE.with(|d| d.borrow_mut().clear());
	BOX_SEEN.with(|d| d.borrow_mut().clear());
}

static ENGINE: Mutex<Option<StyleEngine>> = Mutex::new(None);

/// bumped on each new sheet: every window recomputes
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
/// quads seen / restyled, backgrounds added, text recoloured (Runtime tab)
static SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static CHANGED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ADDED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static GLYPHS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static UNTRACKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// elements seen starting to paint / found in the tree by slot / styled
static STARTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FOUND: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static STYLED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static INDEXED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static REPORTED: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// Where the stylesheet is kept between launches (next to the inspector's
/// discovery file): it applies from the first frame, inspector or not.
fn saved_css_path() -> Option<std::path::PathBuf> {
	Some(devtools_protocol::default_discovery_path()?.with_file_name("custom.css"))
}

/// The stylesheet saved by the last run, applied at startup.
pub fn load_saved_sheet() {
	let Some(p) = saved_css_path() else { return };
	match std::fs::read_to_string(&p) {
		Ok(css) if !css.trim().is_empty() => {
			let errs = apply_sheet(&css);
			tracing::info!(target: "bd::css", path = %p.display(), bytes = css.len(), errors = errs.len(), "custom.css applied");
		}
		_ => {}
	}
}

/// Use `css` as the stylesheet (empty: none) and keep it for the next
/// launch. Returns parse errors as text.
pub fn set_sheet(css: &str) -> Vec<String> {
	if let Some(p) = saved_css_path() {
		let _ = std::fs::write(&p, css);
	}
	apply_sheet(css)
}

fn apply_sheet(css: &str) -> Vec<String> {
	let mut errs = vec![];
	let engine = (!css.trim().is_empty()).then(|| {
		let mut e = StyleEngine::new();
		let (_, es) = e.add_sheet(Origin::Custom, "inspector.css", css);
		errs = es.iter().map(|e| format!("{}:{}: {}", e.line, e.column, e.message)).collect();
		e
	});
	if engine.is_some() {
		// styles need the element tree
		super::gpuitree::set_active(true);
	}
	if let Ok(mut g) = ENGINE.lock() {
		*g = engine;
	}
	if let Ok(mut g) = STYLES.lock() {
		*g = None;
	}
	if let Ok(mut g) = FULLEST.lock() {
		*g = None;
	}
	if let Ok(mut g) = BY_SLOT.lock() {
		*g = None;
	}
	GENERATION.fetch_add(1, Ordering::Relaxed);
	// repaint everything now with the new rules: a full frame, and a size
	// change so views GPUI would replay from cache lay out and draw again
	super::gpuitree::nudge_redraw();
	super::elements::nudge_window_sizes();
	errs
}

static SHAPE_KEPT: AtomicU64 = AtomicU64::new(0);

/// What styles depend on, hashed: every node's place in the tree and names
/// (not its bounds or arena address).
fn shape_of(root: &bd_css::live::Node) -> u64 {
	use std::hash::{Hash, Hasher};
	fn walk(n: &bd_css::live::Node, h: &mut std::collections::hash_map::DefaultHasher) {
		n.key.hash(h);
		n.children.len().hash(h);
		n.identity.views.hash(h);
		n.identity.components.hash(h);
		n.identity.elements.hash(h);
		n.identity.groups.hash(h);
		n.identity.id_path.hash(h);
		n.text.hash(h);
		for c in &n.children {
			walk(c, h);
		}
	}
	let mut h = std::collections::hash_map::DefaultHasher::new();
	walk(root, &mut h);
	h.finish()
}

/// The window's tree was (re)built: index it for this frame's painting.
/// Styles are worked out per element as it paints (`resolve`).
pub fn after_frame(window: usize, tree: &bd_css::live::LiveTree) {
	let Ok(engine) = ENGINE.lock() else { return };
	if engine.is_none() {
		return;
	}
	drop(engine);
	// (every time: arena slots are this frame's, and a tree started over has
	// no running frame count to tell revisions apart)
	let generation = GENERATION.load(Ordering::Relaxed);
	let Ok(mut g) = STYLES.lock() else { return };
	let w = g.get_or_insert_with(HashMap::new).entry(window).or_default();
	w.draw = DRAWS.with(|d| d.get());
	if w.generation != generation {
		// this frame works out the new styles as it paints; draw one more
		// so cached views (not painted this frame) repaint with them
		super::gpuitree::nudge_redraw();
	}
	// (the same tree as indexed: the index and the styles worked out stay)
	if w.generation == generation && w.revision == tree.revision && !w.owned.nodes.is_empty() {
		return;
	}
	w.revision = tree.revision;
	// (the same elements with the same names, only laid out again at new
	// addresses or places: the styles worked out stay, the index is redone)
	let shape = shape_of(tree.root());
	let same_shape = w.generation == generation && w.shape == shape && !w.owned.nodes.is_empty();
	w.shape = shape;
	w.generation = generation;
	if !same_shape {
		w.owned = tree.to_owned_tree();
	}
	let n = w.owned.len();
	w.slot_idx.clear();
	w.by_bounds.clear();
	w.by_column.clear();
	w.bounds = Vec::with_capacity(n);
	w.reused = Vec::with_capacity(n);
	// same pre-order walk as `to_owned_tree`
	fn walk(nd: &bd_css::live::Node, w: &mut WinStyles) {
		let i = w.bounds.len();
		w.bounds.push(nd.bounds.filter(|b| b[2] > 0.0 && b[3] > 0.0));
		w.reused.push(nd.reused);
		if nd.slot != 0 {
			// elements laid out this frame win an address; kept ones (cached
			// views, lists that keep their items) still paint from theirs
			if !nd.reused {
				w.slot_idx.insert(nd.slot, i);
			} else {
				w.slot_idx.entry(nd.slot).or_insert(i);
			}
		}
		for c in &nd.children {
			walk(c, w);
		}
	}
	walk(tree.root(), w);
	for (i, b) in w.bounds.iter().enumerate() {
		if let Some(b) = b {
			w.by_bounds.entry(b.map(|v| (v * 4.0).round() as i32)).or_default().push(i);
			w.by_column
				.entry([(b[0] * 4.0).round() as i32, (b[2] * 4.0).round() as i32])
				.or_default()
				.push(i);
		}
	}
	INDEXED.store(w.slot_idx.len() as u64, Ordering::Relaxed);
	if same_shape {
		SHAPE_KEPT.fetch_add(1, Ordering::Relaxed);
		return;
	}
	w.styles = vec![None; n];
	w.over = vec![None; n];
	w.color_set = vec![None; n];
	w.styled_boxes = None;
	w.colored = None;
}

impl WinStyles {
	fn styled_boxes(&mut self, engine: &StyleEngine) -> Vec<(usize, Overrides, [f32; 4])> {
		if self.styled_boxes.is_none() {
			let mut v = vec![];
			// (any node: one whose element paints marks it done first; the
			// rest are boxes and elements that paint nothing of their own)
			for i in 0..self.owned.len() {
				let o = self.resolve(engine, i);
				if o.background.is_some()
					&& let Some(b) = self.bounds[i]
				{
					v.push((i, o, b));
				}
			}
			v.sort_by(|a, b| (b.2[2] * b.2[3]).total_cmp(&(a.2[2] * a.2[3])));
			self.styled_boxes = Some(v);
		}
		self.styled_boxes.clone().unwrap_or_default()
	}

	fn colored(&mut self, engine: &StyleEngine) -> &[(usize, [f32; 4], [f32; 4])] {
		if self.colored.is_none() {
			let mut v = vec![];
			for i in 0..self.owned.len() {
				let Some(b) = self.bounds[i] else { continue };
				if let Some(c) = self.resolve(engine, i).color {
					v.push((i, c, b));
				}
			}
			v.sort_by(|a, b| (a.2[2] * a.2[3]).total_cmp(&(b.2[2] * b.2[3])));
			self.colored = Some(v);
		}
		self.colored.as_deref().unwrap_or_default()
	}

	/// Node `i`'s overrides (its ancestors' cascade first, memoised).
	fn resolve(&mut self, engine: &StyleEngine, i: usize) -> Overrides {
		if let Some(o) = self.over.get(i).copied().flatten() {
			return o;
		}
		// uncomputed ancestors, outermost first
		let mut chain = vec![i];
		let mut at = i;
		while let Some(p) = self.owned.nodes[at].parent() {
			if self.styles[p].is_some() {
				break;
			}
			chain.push(p);
			at = p;
		}
		for &j in chain.iter().rev() {
			self.compute(engine, j);
		}
		self.over[i].unwrap_or_default()
	}

	fn compute(&mut self, engine: &StyleEngine, i: usize) {
		let pi = self.owned.nodes[i].parent();
		let parent = pi.and_then(|p| self.styles[p].as_ref());
		let s = engine.compute(self.owned.node(i), parent);
		let ctx = engine.length_ctx(&s);
		let color = |p: P| match s.get(p) {
			Some(Value::Color(Color::Rgba(c))) => Some(hsla(c.to_owned())),
			_ => None,
		};
		let len = |p: P| match s.get(p) {
			Some(Value::Length(l)) => Some(l.resolve(&ctx).px),
			_ => None,
		};
		let four = |ps: [P; 4], f: &dyn Fn(P) -> Option<f32>| {
			let v: Vec<Option<f32>> = ps.iter().map(|p| f(*p)).collect();
			v.iter()
				.any(Option::is_some)
				.then(|| [v[0].unwrap_or(0.0), v[1].unwrap_or(0.0), v[2].unwrap_or(0.0), v[3].unwrap_or(0.0)])
		};
		let parent_color = parent.and_then(|p| match p.get(P::Color) {
			Some(Value::Color(Color::Rgba(c))) => Some(hsla(c.to_owned())),
			_ => None,
		});
		let mine = color(P::Color);
		let inherited = pi.and_then(|p| self.color_set[p]);
		// set here (differs from the parent's) or inherited from a set one
		let text = if mine.is_some() && mine != parent_color {
			mine
		} else {
			inherited.and(mine)
		};
		let o = Overrides {
			background: color(P::BackgroundColor),
			border_color: color(P::BorderTopColor),
			border_width: four([P::BorderTopWidth, P::BorderRightWidth, P::BorderBottomWidth, P::BorderLeftWidth], &len),
			radius: four(
				[
					P::BorderTopLeftRadius,
					P::BorderTopRightRadius,
					P::BorderBottomRightRadius,
					P::BorderBottomLeftRadius,
				],
				&len,
			),
			opacity: match s.get(P::Opacity) {
				Some(Value::Number(n)) => Some(*n),
				_ => None,
			},
			color: text,
		};
		self.color_set[i] = text;
		self.over[i] = Some(o);
		self.styles[i] = Some(s);
	}
}

fn intersect(a: [f32; 4], b: [f32; 4]) -> Option<[f32; 4]> {
	let (x0, y0) = (a[0].max(b[0]), a[1].max(b[1]));
	let (x1, y1) = ((a[0] + a[2]).min(b[0] + b[2]), (a[1] + a[3]).min(b[1] + b[3]));
	(x1 > x0 && y1 > y0).then_some([x0, y0, x1 - x0, y1 - y0])
}

/// Node `i` belongs with the painting element `t`: below it, above it, or
/// below one of its nearest ancestors (folded wrappers put what paints
/// beside what it paints for). Not something elsewhere in the window.
fn kin(tree: &bd_css::owned::OwnedTree, i: usize, t: usize) -> bool {
	if i == t || inside(tree, i, t) || inside(tree, t, i) {
		return true;
	}
	let mut a = t;
	for _ in 0..3 {
		let Some(p) = tree.nodes[a].parent() else { return false };
		if inside(tree, i, p) {
			return true;
		}
		a = p;
	}
	false
}

/// Node `i` is below `ancestor`.
fn inside(t: &bd_css::owned::OwnedTree, mut i: usize, ancestor: usize) -> bool {
	while let Some(p) = t.nodes[i].parent() {
		if p == ancestor {
			return true;
		}
		i = p;
	}
	false
}

/// The styles of the window being drawn (`try_lock`: hooks never wait).
fn with_styles<R>(f: impl FnOnce(&mut WinStyles, &StyleEngine) -> R) -> Option<R> {
	let w = DRAWING.with(|d| d.get());
	let engine = ENGINE.try_lock().ok()?;
	let engine = engine.as_ref()?;
	// (the latest tree: a frame that lays nothing out keeps the last one,
	// and its kept elements their addresses)
	let mut g = STYLES.try_lock().ok()?;
	g.as_mut()?.get_mut(&w).map(|s| f(s, engine))
}

/// GPUI's current clip (logical px), from the window's content-mask stack.
fn current_clip() -> Option<[f32; 4]> {
	let &(len_f, ptr_f) = CLIP_FIELDS.get()?;
	let w = DRAWING.with(|d| d.get());
	if w == 0 {
		return None;
	}
	let word = |a: usize| {
		let mut b = [0u8; 8];
		hook::safe_read(a, &mut b).then(|| usize::from_le_bytes(b))
	};
	let len = word(w + len_f)?;
	if len == 0 || len > 4096 {
		return None;
	}
	let ptr = word(w + ptr_f)?;
	let mut b = [0u8; 16];
	if !hook::safe_read(ptr + (len - 1) * 16, &mut b) {
		return None;
	}
	let f: Vec<f32> = b.chunks(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
	Some([f[0], f[1], f[2], f[3]])
}

/// The tracker saw an element start painting (`this`: its arena slot).
pub fn element_paint_start(slot: usize, painted_at: Option<[f32; 4]>, hint: Option<&'static str>, view: bool) {
	if DRAWING.with(|d| d.get()) == 0 {
		return;
	}
	// the parent's style is settled once a child starts (its group was pushed)
	resolve_top();
	if trace() {
		let d = STACK.with(|s| s.try_borrow().map(|v| v.len()).unwrap_or(0));
		trace_event(
			&format!("p: start d{d} @{:x} {hint:?}", slot & 0xffffff),
			painted_at.map(|b| b.map(|v| v * SCALE.lock().map(|s| *s).unwrap_or(2.0))),
		);
	}
	let clip = current_clip();
	STACK.with(|s| {
		let Ok(mut s) = s.try_borrow_mut() else { return };
		if let Some(top) = s.iter_mut().rev().find(|p| !p.virtual_box) {
			if !top.child_started {
				top.child_clip = clip;
			}
			top.child_started = true;
		}
		s.push(Painting {
			slot,
			idx: None,
			resolved: false,
			o: Overrides::default(),
			bounds: None,
			bg_pending: false,
			own_done: false,
			child_started: false,
			clip,
			virtual_box: false,
			child_clip: None,
			painted_at,
			painted_any: false,
			hint,
			bg_to: 0,
			view,
		});
	});
}

/// An element pushed its `.group()` name while painting (a CSS class): it
/// counts for its style, worked out after this.
pub fn element_group(name: &str) {
	STACK.with(|s| {
		let Ok(mut s) = s.try_borrow_mut() else { return };
		let Some(top) = s.iter_mut().rev().find(|t| !t.virtual_box).filter(|t| !t.child_started && !t.resolved) else {
			return;
		};
		let slot = top.slot;
		let _ = with_styles(|w, _| {
			if let Some(&i) = w.slot_idx.get(&slot)
				&& !w.owned.nodes[i].classes.iter().any(|c| c == name)
			{
				w.owned.nodes[i].classes.push(name.to_owned());
				w.styles[i] = None;
				w.over[i] = None;
			}
		});
	});
}

/// An element finished painting: a background it never drew goes in now.
pub fn element_paint_end(slot: usize) {
	resolve_top();
	if trace() {
		let d = STACK.with(|s| s.try_borrow().ok().map(|v| (v.len(), v.iter().rposition(|p| p.slot == slot))));
		trace_event(&format!("p: end @{:x} {d:?}", slot & 0xffffff), None);
	}
	let done = STACK.with(|s| {
		let Ok(mut s) = s.try_borrow_mut() else { return None };
		let at = s.iter().rposition(|p| p.slot == slot)?;
		let mut gone: Vec<Painting> = s.drain(at..).collect();
		Some(gone.remove(0))
	});
	if let Some(p) = done
		&& p.bg_pending
	{
		let scene = SCENE.with(|s| s.get());
		if scene != 0 {
			insert_background(scene, &p);
		}
	}
}

/// Settle the styles of `s[..upto]`, outermost first (each one's element is
/// looked up below those before it).
fn resolve_stack(s: &mut [Painting], upto: usize) {
	for k in 0..upto.min(s.len()) {
		if s[k].resolved {
			continue;
		}
		let taken: Vec<usize> = s[..k].iter().filter_map(|q| q.idx).collect();
		resolve_painting(&mut s[k], &taken);
	}
}

fn resolve_painting(p: &mut Painting, taken: &[usize]) {
	if p.resolved {
		return;
	}

	let t0 = std::time::Instant::now();
	resolve_painting_inner(p, taken);
	time_add(2, t0.elapsed());
}

fn resolve_painting_inner(p: &mut Painting, taken: &[usize]) {
	p.resolved = true;
	let slot = p.slot;
	let at = p.painted_at;
	let hint = p.hint;
	// an element kept from an earlier frame (same object, same address) that
	// was found then: its style, wherever it moved (scrolling)
	// (a view's element: only what it is found as now; remembered styles of
	// its box belong to what it wraps)
	let view = p.view;
	let kept = recall_slot(slot, at, hint).filter(|_| !view);
	let mut direct = false;
	let r = with_styles(|w, e| {
		let fits_hint = |i: usize| hint.is_none_or(|h| w.owned.nodes[i].tag == h || w.owned.nodes[i].classes.iter().any(|c| c == h));
		// (an address is only this frame's: GPUI reuses its arena, so another
		// pass of the frame may have put a different element there. The node
		// must be the box painting, or a kept node of this kind)
		let agrees = |i: usize| {
			if w.reused[i] {
				// (kept: its address is from an earlier frame; it may have moved)
				fits_hint(i)
			} else {
				match (w.bounds[i], at) {
					(Some(nb), Some(b)) => (0..4).all(|k| (nb[k] - b[k]).abs() < 1.0),
					_ => fits_hint(i),
				}
			}
		};
		let i = match w.slot_idx.get(&slot).filter(|&&i| agrees(i)) {
			Some(&i) => {
				direct = true;
				i
			}
			None if kept.is_some() => return None,
			// painted without being laid out at this address (a list's kept
			// items): the first node of its bounds below the element around it
			// (a frame that starts at a view inside the window has no element
			// around it painting: anywhere in the tree then)
			None => {
				// (the innermost painting element it is below in the tree: folded
				// wrappers can put what paints inside one beside or above it)
				let b = at?;
				let exact: Vec<usize> = w.by_bounds.get(&b.map(|v| (v * 4.0).round() as i32)).cloned().unwrap_or_default();
				// (then nodes as wide at the same place whose box takes in a
				// little more above/below: margins it was laid out with, or
				// the same element laid out another way, e.g. hovered)
				let near = w
					.by_column
					.get(&[(b[0] * 4.0).round() as i32, (b[2] * 4.0).round() as i32])
					.into_iter()
					.flatten()
					.copied()
					.filter(|i| !exact.contains(i))
					.filter(|&i| w.bounds[i].is_some_and(|nb| nb[1] <= b[1] + 0.5 && nb[1] + nb[3] >= b[1] + b[3] - 0.5 && nb[3] - b[3] <= 24.0))
					.collect::<Vec<_>>();
				let n_exact = exact.len();
				let mut list = exact;
				list.extend(near);
				if list.is_empty() {
					return None;
				}
				let list = &list;
				let free = |i: &&usize| !taken.contains(i);
				// (of those, one that is this kind of element if there is one)
				let fits = |i: usize| hint.is_some_and(|h| w.owned.nodes[i].tag == h || w.owned.nodes[i].classes.iter().any(|c| c == h));
				// (one of this kind, else the first exact one)
				// (one of this kind, else an exact one laid out lately rather
				// than one kept from long ago, else the first exact one)
				let exact = |i: usize| list.iter().position(|&x| x == i).is_some_and(|p| p < n_exact);
				// (of exact ones, the outermost: an element's own node, not one
				// drawn inside it filling its box, like a nameplate image)
				let outermost = |c: &[usize], keep: &dyn Fn(usize) -> bool| {
					c.iter()
						.copied()
						.filter(|&i| exact(i) && keep(i))
						.find(|&i| !c.iter().any(|&j| j != i && exact(j) && keep(j) && inside(&w.owned, i, j)))
				};
				let pick = |c: Vec<usize>| {
					c.iter()
						.copied()
						.find(|&i| fits(i))
						.or_else(|| outermost(&c, &|i| !w.reused[i]))
						.or_else(|| outermost(&c, &|_| true))
				};
				if taken.is_empty() {
					// (painting on its own, the root of what is drawn: of nodes
					// of its box that aren't its kind, the outermost)
					let c: Vec<usize> = list.iter().filter(free).copied().collect();
					c.iter()
						.copied()
						.find(|&i| fits(i))
						.or_else(|| {
							c.iter()
								.copied()
								.filter(|&i| exact(i))
								.find(|&i| !c.iter().any(|&j| j != i && exact(j) && inside(&w.owned, i, j)))
						})
						.or_else(|| pick(c.clone()))?
				} else {
					taken
						.iter()
						.rev()
						.find_map(|&a| pick(list.iter().filter(free).copied().filter(|&i| inside(&w.owned, i, a)).collect()))
						// (the tree can hold a copy of the subtree elsewhere: a list
						// measures its items apart) one of this kind anywhere
						.or_else(|| hint.and_then(|_| list.iter().filter(free).copied().find(|&i| fits(i))))?
				}
			}
		};
		// (the same element again with fewer of its views naming it (they
		// were cached when it was laid out): the node of its box that has
		// all its classes and more)
		let i = w.bounds[i]
			.and_then(|b| w.by_bounds.get(&b.map(|v| (v * 4.0).round() as i32)))
			.and_then(|same| {
				let mine = &w.owned.nodes[i].classes;
				same.iter()
					.copied()
					.filter(|&j| j != i && !taken.contains(&j))
					.filter(|&j| {
						let theirs = &w.owned.nodes[j].classes;
						!mine.is_empty() && theirs.len() > mine.len() && mine.iter().all(|c| theirs.contains(c))
					})
					.max_by_key(|&j| w.owned.nodes[j].classes.len())
			})
			.unwrap_or(i);
		let o = w.resolve(e, i);
		// (and when this frame's tree has only a poorer node for it: the
		// style the fullest node of its box had when last seen)
		let o = match at.filter(|_| !view) {
			Some(b) => {
				let n = &w.owned.nodes[i];
				fullest_of_box(b, hint, Some((&n.classes, w.reused[i], o))).unwrap_or(o)
			}
			None => o,
		};
		Some((i, o, w.bounds[i]))
	})
	.flatten();
	if trace() && at.is_some_and(|b| in_trace_rect(b) && b[2] != 190.0) {
		let d = with_styles(|w, _| {
			r.as_ref().map(|&(i, _, _)| i).or_else(|| w.slot_idx.get(&slot).copied()).map(|i| {
				let n = &w.owned.nodes[i];
				format!("{}.{} {:?}", n.tag, n.classes.join("."), w.bounds[i].map(|b| b.map(|v| v as i32)))
			})
		})
		.flatten()
		.unwrap_or_else(|| "-".into());
		if (r.is_some() || kept.is_some()) && std::env::var_os("BD_CSS_TRACE_MISSES").is_some() {
			// (only misses)
		} else if let Ok(mut l) = PAINTS.try_lock() {
			l.push(format!(
				"{slot:#x} {hint:?} at {:?} -> {} {d}",
				at.map(|b| b.map(|v| v as i32)),
				if r.is_some() { "FOUND" } else { "missing" }
			));
			if l.len() > 40 {
				l.remove(0);
			}
			betterdiscord::status::set("css.paints", true, l.join(" | "));
		}
	}
	STARTS.fetch_add(1, Ordering::Relaxed);
	FRAME_COUNTS.with(|c| c.set((c.get().0 + 1, c.get().1 + r.is_some() as u32)));
	// (not in this frame's tree: what an element of its kind at its box was)
	if r.is_none()
		&& !view
		&& let Some(b) = at
		&& let Some(o) = fullest_of_box(b, hint, None)
	{
		FOUND.fetch_add(1, Ordering::Relaxed);
		p.o = o;
		p.bounds = at;
		p.bg_pending = false;
		return;
	}
	if r.is_none()
		&& let Some(o) = kept
	{
		FOUND.fetch_add(1, Ordering::Relaxed);
		p.o = o;
		p.bounds = at;
		// (its background goes in by containment, before the first thing
		// painted inside it)
		p.bg_pending = false;
		return;
	}
	if direct && let Some((_, o, _)) = r {
		remember_slot(slot, o, at, hint);
	}
	if let Some((i, o, b)) = r {
		FOUND.fetch_add(1, Ordering::Relaxed);
		if styled(&o) {
			STYLED.fetch_add(1, Ordering::Relaxed);
		}
		p.idx = Some(i);
		p.o = o;
		p.bounds = b;
		// (its background goes in by containment, before the first thing
		// painted inside it)
		p.bg_pending = false;
	}
}

/// `BD_CSS_TRACE_RECT=x,y,w,h` (logical px): where traces look
fn in_trace_rect(b: [f32; 4]) -> bool {
	static R: std::sync::OnceLock<[f32; 4]> = std::sync::OnceLock::new();
	let r = R.get_or_init(|| {
		std::env::var("BD_CSS_TRACE_RECT")
			.ok()
			.and_then(|v| {
				let p: Vec<f32> = v.split(',').filter_map(|x| x.parse().ok()).collect();
				(p.len() == 4).then(|| [p[0], p[1], p[2], p[3]])
			})
			.unwrap_or([0.0, 340.0, 380.0, 140.0])
	});
	b[0] >= r[0] && b[1] >= r[1] && b[0] < r[0] + r[2] && b[1] < r[1] + r[3]
}

/// (trace) an event inside the trace rect, in order, by frame
fn trace_event(kind: &str, dev: Option<[f32; 4]>) {
	if !trace() {
		return;
	}
	if let Some(k) = std::env::var_os("BD_CSS_TRACE_KIND")
		&& !kind.contains(&*k.to_string_lossy())
	{
		return;
	}
	if let Some(k) = std::env::var_os("BD_CSS_TRACE_SKIP")
		&& kind.contains(&*k.to_string_lossy())
	{
		return;
	}
	let scale = SCALE.lock().map(|s| *s).unwrap_or(2.0).max(1.0);
	let q = dev.map(|d| d.map(|v| v / scale));
	if let Some(q) = q
		&& !in_trace_rect(q)
	{
		return;
	}
	let f = DRAWS.with(|d| d.get());
	if let Ok(mut l) = EVENTS.try_lock() {
		l.push(format!("f{f} {kind} {:?}", q.map(|b| b.map(|v| v as i32))));
		if l.len() > 400 {
			l.remove(0);
		}
		betterdiscord::status::set("css.events", true, l.join(" | "));
	}
}
static EVENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// `BD_CSS_TRACE`: per-frame diagnostics in the Runtime tab
fn trace() -> bool {
	static T: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
	*T.get_or_init(|| std::env::var_os("BD_CSS_TRACE").is_some())
}

/// A primitive went in: every element painting now has painted something.
fn mark_painted() {
	STACK.with(|s| {
		if let Ok(mut s) = s.try_borrow_mut() {
			s.iter_mut().for_each(|p| p.painted_any = true);
		}
	});
}

fn styled(o: &Overrides) -> bool {
	o.background.is_some() || o.color.is_some() || o.border_color.is_some() || o.border_width.is_some() || o.radius.is_some() || o.opacity.is_some()
}

/// (window, box, element kind) → the node with the most classes an element
/// of that kind there was found as, and its style
type Fullest = HashMap<(usize, [i32; 4], Option<&'static str>), (Vec<String>, Overrides)>;
static FULLEST: Mutex<Option<Fullest>> = Mutex::new(None);

/// The style for an element of kind `hint` painting at `b`, found as
/// `found` (`None`: not found). A node of the same element with fewer of
/// its names (some views were cached when it was laid out), another node of
/// its box, or none at all: the fullest one seen there instead.
fn fullest_of_box(b: [f32; 4], hint: Option<&'static str>, found: Option<(&[String], bool, Overrides)>) -> Option<Overrides> {
	let w = DRAWING.with(|d| d.get());
	let key = (w, b.map(|v| (v * 4.0).round() as i32), hint);
	let Ok(mut g) = FULLEST.try_lock() else { return found.map(|f| f.2) };
	let m = g.get_or_insert_with(HashMap::new);
	let known = m.get(&key);
	match (found, known) {
		(None, Some((_, ko))) => Some(*ko),
		(None, None) => None,
		(Some((classes, stale, o)), known) => {
			if let Some((kc, ko)) = known
				&& ((kc.len() > classes.len() && classes.iter().all(|c| kc.contains(c)))
					// (a node kept from an earlier frame, while this element was
					// found as another lately: that one)
					|| (stale && kc.as_slice() != classes))
			{
				return Some(*ko);
			}
			if stale {
				return Some(o);
			}
			// (the latest one found, unless it is a poorer copy of the one known)
			if !classes.is_empty() {
				if m.len() > 50_000 {
					m.clear();
				}
				m.insert(key, (classes.to_vec(), o));
			}
			Some(o)
		}
	}
}

/// (window, element address) → its style, as found when it was laid out,
/// with the element's size and kind then (GPUI reuses its arena: the same
/// address can be another element in a later frame)
static BY_SLOT: Mutex<Option<HashMap<(usize, usize), (Overrides, Option<[f32; 2]>, Option<&'static str>)>>> = Mutex::new(None);

fn remember_slot(slot: usize, o: Overrides, at: Option<[f32; 4]>, hint: Option<&'static str>) {
	let w = DRAWING.with(|d| d.get());
	if let Ok(mut g) = BY_SLOT.try_lock() {
		let m = g.get_or_insert_with(HashMap::new);
		if m.len() > 200_000 {
			m.clear();
		}
		m.insert((w, slot), (o, at.map(|b| [b[2], b[3]]), hint));
	}
}

fn recall_slot(slot: usize, at: Option<[f32; 4]>, hint: Option<&'static str>) -> Option<Overrides> {
	let w = DRAWING.with(|d| d.get());
	let (o, size, h) = *BY_SLOT.try_lock().ok()?.as_ref()?.get(&(w, slot))?;
	let same_size = match (size, at) {
		(Some(s), Some(b)) => (s[0] - b[2]).abs() < 1.0 && (s[1] - b[3]).abs() < 1.0,
		_ => true,
	};
	(h == hint && same_size).then_some(o)
}

fn resolve_top() {
	STACK.with(|s| {
		if let Ok(mut s) = s.try_borrow_mut()
			&& let Some(top) = s.iter().rposition(|p| !p.virtual_box)
		{
			resolve_stack(&mut s, top + 1);
		}
	});
}

/// Before a primitive: every painting element's style is settled, and
/// backgrounds they still owe go in first (outermost first), except
/// `skip`'s (its own quad is this primitive).
fn flush(scene: usize, upto: usize, at: Option<[f32; 4]>, opaque: bool) -> Option<Overrides> {
	let owed: Vec<Painting> = STACK.with(|s| {
		let Ok(mut s) = s.try_borrow_mut() else { return vec![] };
		let mut owed = vec![];
		resolve_stack(&mut s, upto);
		for p in s.iter_mut().take(upto) {
			if p.bg_pending {
				p.bg_pending = false;
				owed.push(Painting { child_started: true, ..*p });
			}
		}
		owed
	});
	for p in owed {
		insert_background(scene, &p);
	}
	at.and_then(|dev| insert_box_backgrounds(scene, dev, opaque))
}

/// Before a primitive (device px): styled boxes below the innermost painting
/// element that contain it and have no background yet get one, under the
/// clip that element's children paint under. A quad of exactly a box's
/// bounds (a row's hover/selected background, drawn by something inside it)
/// is that box's background: its overrides are returned for it instead.
fn insert_box_backgrounds(scene: usize, dev: [f32; 4], opaque: bool) -> Option<Overrides> {
	// Off: a background drawn in by BD lands in the wrong place or order
	// while a list scrolls (over other rows and content). Only quads
	// Phoenix draws itself are restyled until styles go onto the elements.
	if !inserting() {
		let _ = (scene, dev, opaque);
		return None;
	}
	let Ok(scale) = SCALE.lock().map(|s| *s) else { return None };
	if scale <= 0.0 {
		return None;
	}
	// the primitive (logical px) must lie within the box (½ px slack): a
	// container's own background around it only overlaps
	let q = dev.map(|v| v / scale);
	let within = |b: &[f32; 4]| q[0] >= b[0] - 0.5 && q[1] >= b[1] - 0.5 && q[0] + q[2] <= b[0] + b[2] + 0.5 && q[1] + q[3] <= b[1] + b[3] + 0.5;
	// the innermost painting element found: its children's clip is the one
	// for boxes below it; else GPUI's clip now
	let (t, t_clip, t_box) = STACK
		.with(|s| {
			let s = s.try_borrow().ok()?;
			let p = s.iter().rev().find(|p| !p.virtual_box && p.idx.is_some())?;
			// (else the innermost clip known on the stack)
			let known = s.iter().rev().find_map(|q| q.child_clip.or(q.clip));
			Some((p.idx, p.child_clip.or_else(current_clip).or(p.clip).or(known), p.painted_at.or(p.bounds)))
		})
		.unwrap_or((None, None, None));
	// it belongs with the element painting: kin in the tree, or that element
	// sits in it on screen
	let belongs = |w: &WinStyles, i: usize, b: &[f32; 4]| {
		t.is_some_and(|t| kin(&w.owned, i, t))
			|| t_box.is_some_and(|tb| {
				tb[0] >= b[0] - 0.5 && tb[1] >= b[1] - 0.5 && tb[0] + tb[2] <= b[0] + b[2] + 0.5 && tb[1] + tb[3] <= b[1] + b[3] + 0.5
			})
	};
	if let Some(t) = t {
		TRIGGER.with(|c| c.set((t, dev)));
	}
	// (a translucent one is an overlay: the box's background goes under it)
	let same = |b: &[f32; 4]| opaque && (0..4).all(|k| (b[k] - q[k]).abs() < 0.5);
	// (exact matches are kept for later quads too: hover comes and goes)
	let exact: Option<Overrides> = with_styles(|w, e| {
		w.styled_boxes(e)
			.into_iter()
			.filter(|(i, _, b)| same(b) && belongs(w, *i, b))
			.map(|(_, o, _)| o)
			.last()
	})
	.flatten();
	let todo: Vec<(usize, Overrides, [f32; 4], Option<[f32; 4]>)> = with_styles(|w, e| {
		let all = w.styled_boxes(e);
		// boxes this lands in that it doesn't belong with: something is
		// painted in them already (a background now would cover it)
		for (i, _, b) in &all {
			if within(b) && !same(b) && !belongs(w, *i, b) {
				BOX_SEEN.with(|d| d.borrow_mut().insert(*i));
			}
		}
		all.into_iter()
			.filter(|(i, _, _)| BOX_SEEN.with(|d| !d.borrow().contains(i)))
			// (only below the element painting: a box elsewhere whose old
			// position overlaps this isn't being painted)
			.filter(|(i, _, b)| within(b) && !same(b) && belongs(w, *i, b) && BOX_DONE.with(|d| !d.borrow().contains(i)))
			// clipped to what of it can be seen (its ancestors' boxes: a
			// list's viewport) and to GPUI's clip there
			.filter_map(|(i, o, b)| {
				let mut v = Some(b);
				let mut at = i;
				while let Some(p) = w.owned.nodes[at].parent() {
					if let (Some(cur), Some(pb)) = (v, w.bounds[p]) {
						v = intersect(cur, pb);
					}
					at = p;
				}
				if let (Some(cur), Some(c)) = (v, t_clip) {
					v = intersect(cur, c);
				}
				v.map(|v| (i, o, b, Some(v)))
			})
			.collect()
	})
	.unwrap_or_default();
	if trace() {
		let info = with_styles(|w, e| {
			let all = w.styled_boxes(e);
			let inb: Vec<String> = all
				.iter()
				.filter(|(_, _, b)| within(b))
				.map(|(i, _, b)| {
					format!(
						"{i}{:?}{}",
						b.map(|v| v as i32),
						if BOX_DONE.with(|d| d.borrow().contains(i)) { "done" } else { "" }
					)
				})
				.collect();
			format!("check {} boxes, around it: {}", all.len(), inb.join(","))
		})
		.unwrap_or_else(|| "no styles".into());
		trace_event(&info, Some(dev));
	}
	for (i, o, b, clip) in todo {
		// (with no clip known it could spill outside its scroll area: a
		// later primitive does it)
		if clip.is_none() {
			continue;
		}
		BOX_DONE.with(|d| d.borrow_mut().insert(i));
		insert_background(
			scene,
			&Painting {
				slot: 0,
				idx: Some(i),
				resolved: true,
				o,
				bounds: Some(b),
				bg_pending: false,
				own_done: false,
				child_started: true,
				clip,
				virtual_box: true,
				child_clip: None,
				painted_at: None,
				painted_any: false,
				hint: None,
				bg_to: 0,
				view: false,
			},
		);
	}
	if exact.is_some() {
		// that box has its background now (this quad)
		let _ = with_styles(|w, e| {
			for (i, _, b) in w.styled_boxes(e) {
				if same(&b) && belongs(w, i, &b) {
					BOX_DONE.with(|d| d.borrow_mut().insert(i));
				}
			}
		});
	}
	exact
}

/// sRGB → GPUI's Hsla (all components 0..1).
fn hsla(c: Rgba) -> [f32; 4] {
	let (r, g, b) = (c.r, c.g, c.b);
	let max = r.max(g).max(b);
	let min = r.min(g).min(b);
	let l = (max + min) / 2.0;
	let d = max - min;
	if d == 0.0 {
		return [0.0, 0.0, l, c.a];
	}
	let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
	let h = if max == r {
		(g - b) / d + if g < b { 6.0 } else { 0.0 }
	} else if max == g {
		(b - r) / d + 2.0
	} else {
		(r - g) / d + 4.0
	};
	[h / 6.0, s, l, c.a]
}

/// Where a `Style` keeps its background (a `Fill`, laid out like the
/// quad's background: tag, colour space, solid colour, gradient), learned
/// from a div that paints its own: its quad's background is found in the
/// style it was painted from.
static STYLE_BG_OFF: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);
/// a solid background as GPUI lays it out (72 bytes, from a real one)
static BG_TEMPLATE: Mutex<Option<[u8; 72]>> = Mutex::new(None);
const STYLE_SCAN: usize = 2048;

thread_local! {
	/// the style the element painting now was computed into (and how deep
	/// the paint stack was then: its own quads come before any child's)
	static LAST_STYLE: std::cell::Cell<(usize, usize, usize)> = const { std::cell::Cell::new((0, 0, 0)) };
}

/// A div's style was just computed (`out`: GPUI's `Style`), right before
/// it lays out or paints: CSS goes in here, so GPUI draws the element with
/// it as its own (under its children, clipped and cached like the rest).
pub fn style_computed(out: usize, inter: usize, hitbox: usize) {
	let t0 = std::time::Instant::now();
	style_computed_inner(out, inter, hitbox);
	time_add(3, t0.elapsed());
}

fn style_computed_inner(out: usize, inter: usize, hitbox: usize) {
	if out == 0 || DRAWING.with(|d| d.get()) == 0 {
		return;
	}
	let depth = STACK.with(|s| s.try_borrow().map(|v| v.len()).unwrap_or(0));
	LAST_STYLE.with(|c| c.set((out, depth, inter)));
	let off = STYLE_BG_OFF.load(Ordering::Relaxed);
	if off == usize::MAX {
		return;
	}
	// the element painting (the div whose style this is)
	let o = STACK.with(|s| {
		let mut s = s.try_borrow_mut().ok()?;
		// (only its own style: its `Interactivity` is inside it. Painting
		// computes other elements' styles too, children's and groups')
		let own = s
			.last()
			.is_some_and(|t| inter.wrapping_sub(t.slot) < 0x100 || hitbox_is(hitbox, t.painted_at));
		if !own {
			return None;
		}
		let n = s.len();
		resolve_stack(&mut s, n);
		// the div itself, or the wrapper around it with exactly its box
		// (Phoenix's components wrap a div: the class is on the wrapper)
		let top = s.len().checked_sub(1)?;
		let tb = s[top].painted_at.or(s[top].bounds);
		// (its box, or one as wide that the div fills nearly all of: a
		// wrapper laid out a little taller, e.g. a hovered row making room
		// for its toolbar)
		let same = |b: Option<[f32; 4]>| match (b, tb) {
			(Some(a), Some(b)) => {
				(a[0] - b[0]).abs() < 0.5 && (a[2] - b[2]).abs() < 0.5 && b[1] >= a[1] - 0.5 && b[1] + b[3] <= a[1] + a[3] + 0.5 && b[3] >= a[3] * 0.9
			}
			_ => false,
		};
		let mut at = top;
		let mut k = top;
		while s[k].o.background.is_none() && k > 0 && same(s[k - 1].painted_at.or(s[k - 1].bounds)) {
			k -= 1;
			if s[k].o.background.is_some() {
				at = k;
			}
		}
		// (once per wrapper: a later div of the same box is an overlay drawn
		// over the content)
		if at != top && s[at].own_done && s[at].bg_to != s[top].slot {
			return Some(Overrides {
				background: None,
				..s[top].o
			});
		}
		let o = Overrides {
			background: s[at].o.background,
			opacity: s[at].o.opacity,
			..s[top].o
		};
		if o.background.is_some() {
			s[at].bg_to = s[top].slot;
			for p in [at, top] {
				s[p].own_done = true;
				if let Some(i) = s[p].idx {
					BOX_DONE.with(|d| d.borrow_mut().insert(i));
				}
			}
		}
		Some(o)
	});
	if trace() {
		let mut b = [0u8; 96];
		if hook::safe_read(out + off - 16, &mut b)
			&& let Ok(mut l) = STYLE_DUMPS.try_lock()
			&& l.len() < 12
		{
			let w: Vec<String> = b
				.chunks(4)
				.map(|c| format!("{:08x}", u32::from_le_bytes(c.try_into().unwrap())))
				.collect();
			l.push(format!("styled {} | {}", o.is_some_and(|o| o.background.is_some()), w.join(" ")));
			betterdiscord::status::set("css.style_dump", true, l.join(" || "));
		}
	}
	if trace() {
		let info = STACK.with(|st| {
			st.try_borrow().ok().map(|v| {
				v.iter()
					.rev()
					.take(7)
					.map(|p| {
						let name = p
							.idx
							.and_then(|i| {
								with_styles(|w, _| {
									w.owned.nodes.get(i).map(|n| {
										format!(
											"{}.{}{} @{:x}",
											n.tag,
											n.classes.iter().take(2).cloned().collect::<Vec<_>>().join("."),
											if w.reused[i] { " R" } else { "" },
											p.slot & 0xffffff
										)
									})
								})
								.flatten()
							})
							.unwrap_or_default();
						format!(
							"{:?}{}{}{name}",
							p.bounds.or(p.painted_at).map(|b| b.map(|x| x as i32)),
							if p.idx.is_some() { "" } else { "?" },
							if p.o.background.is_some() { "*" } else { "" }
						)
					})
					.collect::<Vec<_>>()
					.join(" < ")
			})
		});
		let top = STACK.with(|st| st.try_borrow().ok().and_then(|v| v.last().and_then(|p| p.bounds.or(p.painted_at))));
		if let Some(tb) = top {
			let mut f = [0u8; 24];
			let had = if off != usize::MAX && hook::safe_read(out + off, &mut f) {
				let w: Vec<f32> = f[8..24].chunks(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
				format!(
					"{:x}/{:x} hsla{:.2?}",
					u32::from_le_bytes(f[0..4].try_into().unwrap()),
					u32::from_le_bytes(f[4..8].try_into().unwrap()),
					w
				)
			} else {
				String::new()
			};
			let top_slot = STACK.with(|st| st.try_borrow().ok().and_then(|v| v.last().map(|p| p.slot))).unwrap_or(0);
			let top_at = STACK.with(|st| st.try_borrow().ok().and_then(|v| v.last().and_then(|p| p.painted_at)));
			let depth_now = STACK.with(|st| st.try_borrow().map(|v| v.len()).unwrap_or(0));
			let had = format!(
				"{had} d={:#x} hb={} depth{depth_now}",
				inter.wrapping_sub(top_slot) as isize,
				hitbox_is(hitbox, top_at)
			);
			trace_event(
				&format!(
					"style had {had} bg={} {:?} stack {}",
					o.is_some_and(|o| o.background.is_some()),
					o.and_then(|o| o.background),
					info.unwrap_or_default()
				),
				Some(tb.map(|v| v * SCALE.lock().map(|s| *s).unwrap_or(2.0))),
			);
		}
	}
	let Some(o) = o else { return };
	let Some(bg) = o.background else { return };
	let Some(mut fill) = BG_TEMPLATE.try_lock().ok().and_then(|t| *t) else {
		return;
	};
	let mut bg = bg;
	if let Some(op) = o.opacity {
		bg[3] *= op;
	}
	// solid (tag 0), sRGB, the colour at +8
	fill[0..4].copy_from_slice(&0u32.to_le_bytes());
	fill[4..8].copy_from_slice(&0u32.to_le_bytes());
	for k in 0..4 {
		fill[8 + k * 4..12 + k * 4].copy_from_slice(&bg[k].to_le_bytes());
	}
	unsafe { std::ptr::copy_nonoverlapping(fill.as_ptr(), (out + off) as *mut u8, fill.len()) };
	// (only this computed style: the element's own base style lives in
	// GPUI's per-frame arena, which other elements reuse the next frame)
	let _ = inter;
	STYLED_NODES.fetch_add(1, Ordering::Relaxed);
}

static STYLE_DUMPS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static STYLED_NODES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The hitbox a style is computed with has the element's bounds (window
/// points, somewhere in its first words).
fn hitbox_is(hitbox: usize, at: Option<[f32; 4]>) -> bool {
	let Some(b) = at else { return false };
	if hitbox < 0x1_0000_0000 {
		return false;
	}
	let mut w = [0u8; 64];
	if !hook::safe_read(hitbox, &mut w) {
		return false;
	}
	let f: Vec<f32> = w.chunks(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
	(0..f.len() - 3).any(|i| (0..4).all(|k| (f[i + k] - b[k]).abs() < 0.5))
}

/// Learn where a `Style` keeps its background: this quad (device px at
/// `q`) is the background of the element painting now, drawn from the style
/// it was just computed into.
unsafe fn learn_style_background(q: *const u8) {
	if STYLE_BG_OFF.load(Ordering::Relaxed) != usize::MAX {
		return;
	}
	let (style, depth, _) = LAST_STYLE.with(|c| c.get());
	let now = STACK.with(|s| s.try_borrow().map(|v| v.len()).unwrap_or(0));
	if style == 0 || depth != now {
		return;
	}
	let mut quad = [0u8; 72];
	let mut buf = vec![0u8; STYLE_SCAN];
	unsafe { std::ptr::copy_nonoverlapping(q.add(40), quad.as_mut_ptr(), 72) };
	// a solid, visible colour only (else too many zeros to be sure)
	let tag = u32::from_le_bytes(quad[0..4].try_into().unwrap());
	let alpha = f32::from_le_bytes(quad[20..24].try_into().unwrap());
	if tag != 0 || alpha <= 0.0 || !hook::safe_read(style, &mut buf) {
		return;
	}
	if let Some(off) = (0..STYLE_SCAN - 72).step_by(4).find(|&o| buf[o..o + 24] == quad[..24]) {
		if let Ok(mut t) = BG_TEMPLATE.lock() {
			*t = Some(quad);
		}
		STYLE_BG_OFF.store(off, Ordering::Relaxed);
		betterdiscord::status::set("css.style", true, format!("backgrounds go onto elements (Style background at +{off:#x})"));
	}
}

/// `Scene::insert_primitive::<Quad>` pre-hook: x1 points at the quad.
pub fn quad_pre(regs: &mut hook::Regs, u: usize) {
	quad_pre_inner(regs, u);
}

fn quad_pre_inner(regs: &mut hook::Regs, _: usize) {
	SEEN.fetch_add(1, Ordering::Relaxed);
	let q = regs.x[1] as *mut f32;
	if q.is_null() {
		return;
	}
	if DRAWING.with(|d| d.get()) == 0 {
		UNTRACKED.fetch_add(1, Ordering::Relaxed);
		return;
	}
	let scene = regs.x[0] as usize;
	SCENE.with(|s| s.set(scene));
	unsafe {
		let u = q as *const u32;
		// sanity: background tag 0..=3, colour space 0..=1, real bounds
		let (tag, space) = (*u.add(10), *u.add(11));
		let dev = [*q.add(2), *q.add(3), *q.add(4), *q.add(5)];
		if tag > 3 || space > 1 || !(dev[2] > 0.0 && dev[3] > 0.0 && dev[2] < 1e5 && dev[3] < 1e5) {
			return;
		}
		learn_scale(dev);
		learn_style_background(q as *const u8);
		trace_event(
			&format!(
				"quad h{:.2} s{:.2} l{:.2} a{:.2} depth{}",
				*q.add(12),
				*q.add(13),
				*q.add(14),
				*q.add(15),
				STACK.with(|s| s.try_borrow().map(|v| v.len()).unwrap_or(0))
			),
			Some(dev),
		);
		let Ok(scale) = SCALE.lock().map(|s| *s) else { return };
		// settle every painting element's style
		let n = STACK.with(|s| {
			let Ok(mut s) = s.try_borrow_mut() else { return 0 };
			let n = s.len();
			resolve_stack(&mut s, n);
			s.len()
		});
		// a mostly opaque fill (a translucent one over the element is an
		// overlay: hover/pressed tints, drawn over its content)
		// (solid only: other fills are effects, gradients over the content)
		let opaque = tag == 0 && *q.add(15) >= 0.6;
		// whose own quad is this: the innermost painting element with this box
		let owner = STACK.with(|s| {
			let s = s.try_borrow().ok()?;
			// (its first quad of exactly its box, and opaque ones after it:
			// Phoenix often draws an element's background with a child of the
			// same size, on top of its own)
			s.iter().rposition(|p| {
				!p.virtual_box
					// (a translucent fill is a tint over it: selected/hover
					// highlights; the CSS background goes in under it)
					&& opaque
					&& p.bounds.is_some_and(|b| (0..4).all(|k| (b[k] * scale - dev[k]).abs() < 1.0))
					&& (p.o.background.is_some()
						|| p.o.border_color.is_some()
						|| p.o.border_width.is_some()
						|| p.o.radius.is_some()
						|| p.o.opacity.is_some())
			})
		});
		if trace() {
			let q_alpha = &*q.add(15);
			let q = dev.map(|v| v / scale);
			let rect: [f32; 4] = std::env::var("BD_CSS_TRACE_RECT")
				.ok()
				.and_then(|v| {
					let p: Vec<f32> = v.split(',').filter_map(|x| x.parse().ok()).collect();
					(p.len() == 4).then(|| [p[0], p[1], p[2], p[3]])
				})
				.unwrap_or([0.0, 340.0, 380.0, 140.0]);
			if q[0] >= rect[0] && q[1] >= rect[1] && q[0] < rect[0] + rect[2] && q[1] < rect[1] + rect[3] {
				let top = STACK.with(|s| {
					s.try_borrow().ok().map(|v| {
						(
							v.len(),
							v.iter()
								.rev()
								.find(|p| p.idx.is_some())
								.and_then(|p| p.bounds)
								.map(|b| b.map(|x| x as i32)),
						)
					})
				});
				if let Ok(mut l) = ROWQ.try_lock() {
					l.push(format!(
						"{:?} tag {tag} alpha {:.2} owner {owner:?} stack {top:?}",
						q.map(|v| v as i32),
						*q_alpha
					));
					if l.len() > 12 {
						l.remove(0);
					}
					betterdiscord::status::set("css.rowquads", true, l.join(" | "));
				}
			}
			STACK.with(|s| {
				if let Ok(s) = s.try_borrow()
					&& let Some(p) = s.iter().rev().find(|p| {
						p.o.background.is_some()
							&& p.bounds.is_some_and(|b| {
								q[0] >= b[0] - 1.0 && q[1] >= b[1] - 1.0 && q[0] + q[2] <= b[0] + b[2] + 1.0 && q[1] + q[3] <= b[1] + b[3] + 1.0
							})
					})
					&& let Ok(mut l) = TRACE.try_lock()
				{
					l.push(format!(
						"quad {:?} in styled {:?} owner {:?}",
						q.map(|v| v as i32),
						p.bounds.map(|b| b.map(|v| v as i32)),
						owner.map(|o| s[o].bounds.map(|b| b.map(|v| v as i32)))
					));
					if l.len() > 12 {
						l.remove(0);
					}
					betterdiscord::status::set("css.trace", true, l.join(" | "));
				}
			});
		}
		// backgrounds owed by the elements around it go in first
		let boxed = flush(scene, owner.unwrap_or(n), owner.is_none().then_some(dev), opaque);
		mark_painted();
		let o = match owner {
			Some(at) => STACK.with(|s| {
				let mut s = s.borrow_mut();
				let p = &mut s[at];
				p.own_done = true;
				p.bg_pending = false;
				// (its own quad is its background this frame)
				if let Some(i) = p.idx {
					BOX_DONE.with(|d| d.borrow_mut().insert(i));
				}
				p.o
			}),
			None => match boxed {
				Some(o) => o,
				None => return,
			},
		};
		CHANGED.fetch_add(1, Ordering::Relaxed);
		let set4 = |at: usize, v: [f32; 4]| {
			for k in 0..4 {
				*q.add(at + k) = v[k];
			}
		};
		if let Some(bg) = o.background {
			*u.cast_mut().add(10) = 0; // solid
			*u.cast_mut().add(11) = 0; // sRGB
			set4(12, bg);
		}
		if let Some(bc) = o.border_color {
			set4(28, bc);
		}
		if let Some(r) = o.radius {
			set4(32, r.map(|v| v * scale));
		}
		if let Some(bw) = o.border_width {
			set4(36, bw.map(|v| v * scale));
		}
		if let Some(op) = o.opacity {
			*q.add(15) *= op; // background alpha
			*q.add(31) *= op; // border alpha
		}
	}
}

/// The screen's backing scale (device px per logical px), once; the hooks
/// run on the main thread, where AppKit may be asked.
fn learn_scale(_: [f32; 4]) {
	let Ok(mut s) = SCALE.lock() else { return };
	if *s > 0.0 {
		return;
	}
	use betterdiscord::apple::objc::{self, Id};
	use betterdiscord::msg;
	if !objc::is_main_thread() {
		return;
	}
	let f: f64 = unsafe {
		let screen: Id = msg!(objc::class("NSScreen"), "mainScreen"; -> Id);
		if screen.is_null() {
			0.0
		} else {
			msg!(screen, "backingScaleFactor"; -> f64)
		}
	};
	if (1.0..=4.0).contains(&f) {
		*s = f as f32;
	}
}

static QUAD_FN: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

/// Where `Scene::insert_primitive::<Quad>` is (to add backgrounds through it).
pub fn set_quad_fn(f: usize) {
	let _ = QUAD_FN.set(f);
}

/// A background the element doesn't draw itself: a quad of its box, under
/// GPUI's clip at the time it started painting.
fn insert_background(scene: usize, p: &Painting) {
	let (Some(b), Some(mut bg)) = (p.bounds, p.o.background) else { return };
	let Ok(scale) = SCALE.lock().map(|s| *s) else { return };
	if scale <= 0.0 {
		return;
	}
	let Some(orig) = QUAD_FN.get().and_then(|&f| hook::original(f)) else {
		return;
	};
	let mask = match p.clip {
		Some(c) => {
			let (x0, y0) = (b[0].max(c[0]), b[1].max(c[1]));
			let (x1, y1) = ((b[0] + b[2]).min(c[0] + c[2]), (b[1] + b[3]).min(c[1] + c[3]));
			if x1 <= x0 || y1 <= y0 {
				return;
			}
			[x0, y0, x1 - x0, y1 - y0]
		}
		None => b,
	};
	let mut quad = [0u32; 40];
	let f = quad.as_mut_ptr() as *mut f32;
	unsafe {
		for k in 0..4 {
			*f.add(2 + k) = b[k] * scale;
			*f.add(6 + k) = mask[k] * scale;
		}
		if let Some(op) = p.o.opacity {
			bg[3] *= op;
		}
		for k in 0..4 {
			*f.add(12 + k) = bg[k];
		}
		if let Some(r) = p.o.radius {
			for k in 0..4 {
				*f.add(32 + k) = r[k] * scale;
			}
		}
		if let (Some(bw), Some(bc)) = (p.o.border_width, p.o.border_color) {
			for k in 0..4 {
				*f.add(36 + k) = bw[k] * scale;
				*f.add(28 + k) = bc[k];
			}
		}
		let insert: extern "C" fn(usize, *const u32) = std::mem::transmute(orig);
		insert(scene, quad.as_ptr());
		trace_event("INSERT", Some(b.map(|v| v * scale)));
	}
	ADDED.fetch_add(1, Ordering::Relaxed);
	if trace()
		&& let Ok(mut l) = ADDED_LOG.try_lock()
	{
		let what = p
			.idx
			.and_then(|i| with_styles(|w, _| format!("{} .{}", w.owned.nodes[i].tag, w.owned.nodes[i].classes.join("."))))
			.unwrap_or_default();
		let (t, dev) = TRIGGER.with(|c| c.get());
		let tw = with_styles(|w, _| format!("{} {:?}", w.owned.nodes[t].tag, w.bounds[t].map(|b| b.map(|v| v as i32)))).unwrap_or_default();
		l.push(format!(
			"{} box {:?} mask {:?} under {tw} by prim {:?}",
			what.split(' ').next().unwrap_or(""),
			b.map(|v| v as i32),
			mask.map(|v| v as i32),
			dev.map(|v| (v / 2.0) as i32)
		));
		if l.len() > 8 {
			l.remove(0);
		}
		betterdiscord::status::set("css.added", true, l.join(" | "));
	}
}

static ADDED_LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
static LAST_FRAMES: Mutex<Vec<String>> = Mutex::new(Vec::new());
static TRACE: Mutex<Vec<String>> = Mutex::new(Vec::new());
static PAINTS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static ROWQ: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// `insert_primitive::<MonochromeSprite>` (text glyphs): colour +72 (shader
/// header). Text colour from the innermost painting element with one.
pub fn glyph_pre(regs: &mut hook::Regs, u: usize) {
	glyph_pre_inner(regs, u);
}

fn glyph_pre_inner(regs: &mut hook::Regs, _: usize) {
	let s = regs.x[1] as *mut f32;
	if s.is_null() || DRAWING.with(|d| d.get()) == 0 {
		return;
	}
	let scene = regs.x[0] as usize;
	SCENE.with(|c| c.set(scene));
	let dev = unsafe { [*s.add(10), *s.add(11), *s.add(12), *s.add(13)] };
	trace_event("glyph", Some(dev));
	let n = STACK.with(|st| st.try_borrow().map(|v| v.len()).unwrap_or(0));
	flush(scene, n, Some(dev), false);
	mark_painted();
	// the innermost painting element in the tree, and the smallest node in
	// it around the glyph with a colour (text without a paint of its own is
	// drawn by an element further up)
	let Some((t, own)) = STACK.with(|st| {
		let v = st.try_borrow().ok()?;
		let p = v.iter().rev().find(|p| !p.virtual_box && p.idx.is_some())?;
		Some((p.idx?, p.o.color))
	}) else {
		return;
	};
	let scale = SCALE.lock().map(|s| *s).unwrap_or(0.0);
	let c = if scale > 0.0 {
		let (cx, cy) = ((dev[0] + dev[2] / 2.0) / scale, (dev[1] + dev[3] / 2.0) / scale);
		with_styles(|w, e| {
			w.colored(e);
			let (list, owned) = (w.colored.as_deref().unwrap_or_default(), &w.owned);
			list.iter()
				.find(|&&(i, _, b)| cx >= b[0] && cy >= b[1] && cx < b[0] + b[2] && cy < b[1] + b[3] && (i == t || inside(owned, i, t)))
				.map(|&(_, c, _)| c)
		})
		.flatten()
		.or(own)
	} else {
		own
	};
	// (an element only known by its box: the innermost colour painting)
	let c = c.or_else(|| STACK.with(|st| st.try_borrow().ok().and_then(|v| v.iter().rev().find_map(|p| p.o.color))));
	if let Some(c) = c {
		unsafe {
			for k in 0..4 {
				*s.add(18 + k) = c[k];
			}
		}
		GLYPHS.fetch_add(1, Ordering::Relaxed);
	}
}

/// `insert_primitive::<PolychromeSprite>` (images): backgrounds owed by the
/// elements around it go in first.
pub fn image_pre(regs: &mut hook::Regs, u: usize) {
	image_pre_inner(regs, u);
}

fn image_pre_inner(regs: &mut hook::Regs, _: usize) {
	if regs.x[1] == 0 || DRAWING.with(|d| d.get()) == 0 {
		return;
	}
	let scene = regs.x[0] as usize;
	SCENE.with(|c| c.set(scene));
	let s = regs.x[1] as *const f32;
	let dev = unsafe { [*s.add(12), *s.add(13), *s.add(14), *s.add(15)] };
	trace_event("image", Some(dev));
	let n = STACK.with(|st| st.try_borrow().map(|v| v.len()).unwrap_or(0));
	flush(scene, n, Some(dev), false);
	mark_painted();
}

/// where a `Quad` sits inside a `Primitive` (learned from a replayed
/// background of ours)
static PRIM_QUAD_OFF: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);
static REPLAYED_OURS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `insert_primitive::<Primitive>`: GPUI replays a cached view's primitives
/// (as painted before, CSS included). A background BD put in for a styled
/// box among them means that box has its background this frame: none goes
/// in again (it would cover what was replayed after it).
pub fn replay_pre(regs: &mut hook::Regs, u: usize) {
	replay_pre_inner(regs, u);
}

fn replay_pre_inner(regs: &mut hook::Regs, _: usize) {
	if DRAWING.with(|d| d.get()) == 0 {
		return;
	}
	let scene = regs.x[0] as usize;
	SCENE.with(|c| c.set(scene));
	// (only for backgrounds BD draws in itself: none replayed otherwise)
	if !inserting() && !trace() {
		return;
	}
	let Ok(scale) = SCALE.lock().map(|s| *s) else { return };
	if scale <= 0.0 {
		return;
	}
	let mut b = [0u8; 256];
	if !hook::safe_read(regs.x[1] as usize, &mut b) {
		return;
	}
	let f = |o: usize| f32::from_le_bytes(b[o..o + 4].try_into().unwrap());
	let Some(boxes) = with_styles(|w, e| w.styled_boxes(e)) else { return };
	if boxes.is_empty() {
		return;
	}
	let matches = |o: usize| -> Option<usize> {
		// bounds at +8, solid colour at +48 (the quad layout)
		if o + 64 > b.len() {
			return None;
		}
		let q = [f(o + 8), f(o + 12), f(o + 16), f(o + 20)];
		let c = [f(o + 48), f(o + 52), f(o + 56), f(o + 60)];
		boxes.iter().find_map(|(i, ov, bx)| {
			let bg = ov.background?;
			((0..4).all(|k| (bx[k] * scale - q[k]).abs() < 0.5) && (0..4).all(|k| (bg[k] - c[k]).abs() < 1e-4)).then_some(*i)
		})
	};
	let learned = PRIM_QUAD_OFF.load(Ordering::Relaxed);
	if trace() && learned != usize::MAX {
		let is_quad = u32::from_le_bytes(b[0..4].try_into().unwrap()) == QUAD_TAG.load(Ordering::Relaxed);
		let dev = [f(learned + 8), f(learned + 12), f(learned + 16), f(learned + 20)];
		if is_quad {
			trace_event(
				&format!(
					"replay-quad hsla[{:.2}, {:.2}, {:.2}, {:.2}]",
					f(learned + 48),
					f(learned + 52),
					f(learned + 56),
					f(learned + 60)
				),
				Some(dev),
			);
		}
	}
	let hit = if learned != usize::MAX {
		matches(learned)
	} else {
		(0..=64).step_by(4).find_map(|o| {
			let i = matches(o)?;
			PRIM_QUAD_OFF.store(o, Ordering::Relaxed);
			Some(i)
		})
	};
	if let Some(i) = hit {
		REPLAYED_OURS.fetch_add(1, Ordering::Relaxed);
		BOX_DONE.with(|d| d.borrow_mut().insert(i));
		if QUAD_TAG.load(Ordering::Relaxed) == u32::MAX {
			QUAD_TAG.store(u32::from_le_bytes(b[0..4].try_into().unwrap()), Ordering::Relaxed);
		}
	}
	mark_painted();
}

/// the `Primitive` variant tag of a quad (learned with its offset)
static QUAD_TAG: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

/// (diagnostics) time spent: tree apply, index, resolving, style writes (ns)
static TIMES: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

static TIME_MAX: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];
/// calls over 4 ms
static TIME_SLOW: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

pub fn time_add(k: usize, d: std::time::Duration) {
	let n = d.as_nanos() as u64;
	TIMES[k].fetch_add(n, Ordering::Relaxed);
	TIME_MAX[k].fetch_max(n, Ordering::Relaxed);
	if n > 4_000_000 {
		TIME_SLOW[k].fetch_add(1, Ordering::Relaxed);
	}
}

/// `BD_CSS_INSERT`: BD draws backgrounds in itself where an element has
/// none (off: they landed in the wrong order while lists scroll; styles go
/// onto the elements instead)
fn inserting() -> bool {
	static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
	*ON.get_or_init(|| std::env::var_os("BD_CSS_INSERT").is_some())
}

/// Runtime tab: how long GPUI's draws take (BD's work in them included).
pub fn report_draws() {
	static N: AtomicU64 = AtomicU64::new(0);
	let n = N.fetch_add(1, Ordering::Relaxed) + 1;
	if n % 30 != 0 {
		return;
	}
	let a = |c: &AtomicU64| c.load(Ordering::Relaxed) as f64 / 1e6;
	betterdiscord::status::set(
		"gpui.draws",
		true,
		format!(
			"{n} draws, {:.2} ms each on average, slowest {:.1} ms, {} over 4 ms; per draw: tree {:.2} ms, index {:.2} ms (styles kept {} times)",
			a(&TIMES[4]) / n as f64,
			a(&TIME_MAX[4]),
			TIME_SLOW[4].load(Ordering::Relaxed),
			a(&TIMES[0]) / n as f64,
			a(&TIMES[1]) / n as f64,
			SHAPE_KEPT.load(Ordering::Relaxed),
		),
	);
}

/// Runtime tab: what CSS did so far.
pub fn report() {
	let a = |c: &std::sync::atomic::AtomicU64| c.load(Ordering::Relaxed);
	let windows = STYLES
		.try_lock()
		.ok()
		.and_then(|g| {
			g.as_ref().map(|m| {
				m.iter()
					.map(|(w, s)| format!("{w:#x}:{}", s.slot_idx.len()))
					.collect::<Vec<_>>()
					.join(" ")
			})
		})
		.unwrap_or_else(|| "none".into());
	let engine = ENGINE.try_lock().map(|e| e.is_some()).unwrap_or(false);
	let drawing = DRAWING.with(|d| d.get());
	betterdiscord::status::set(
		"css.applied",
		true,
		format!(
			"sheet {engine}, windows [{windows}], drawing {drawing:#x}; ms total: apply {:.0}, index {:.0}, resolve {:.0}, style {:.0} over {} frames (max ms {:.1}/{:.1}, over 4ms {}/{}); whole draws: {:.0} ms, max {:.1}, over 4ms {}; styles written {}, laid out while painting {}; elements painted {} (in the tree {}, styled {}); quads restyled {}, backgrounds added {}, glyphs recoloured {}; replayed backgrounds seen {}",
			a(&TIMES[0]) as f64 / 1e6,
			a(&TIMES[1]) as f64 / 1e6,
			a(&TIMES[2]) as f64 / 1e6,
			a(&TIMES[3]) as f64 / 1e6,
			DRAWS.with(|d| d.get()),
			a(&TIME_MAX[0]) as f64 / 1e6,
			a(&TIME_MAX[1]) as f64 / 1e6,
			a(&TIME_SLOW[0]),
			a(&TIME_SLOW[1]),
			a(&TIMES[4]) as f64 / 1e6,
			a(&TIME_MAX[4]) as f64 / 1e6,
			a(&TIME_SLOW[4]),
			a(&STYLED_NODES),
			super::gpuitree::late_publishes(),
			a(&STARTS),
			a(&FOUND),
			a(&STYLED),
			a(&CHANGED),
			a(&ADDED),
			a(&GLYPHS),
			a(&REPLAYED_OURS),
		),
	);
}
