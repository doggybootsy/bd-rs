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
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
/// FxHash: keys here are addresses and hashes, nothing a caller controls.
type HashMap<K, V> = std::collections::HashMap<K, V, rustc_hash::FxBuildHasher>;
type HashSet<K> = std::collections::HashSet<K, rustc_hash::FxBuildHasher>;

/// What a matched rule changes about an element's quad.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Overrides {
	pub background: Option<[f32; 4]>,
	pub border_color: Option<[f32; 4]>,
	/// CSS px
	pub border_width: Option<[f32; 4]>,
	pub radius: Option<[f32; 4]>,
	pub opacity: Option<f32>,
	/// text colour (a rule set it here or on an ancestor)
	pub color: Option<[f32; 4]>,
	/// not drawn: `display: none` here or on an ancestor, or `visibility:
	/// hidden`
	pub hidden: bool,
	/// `display: none` here or on an ancestor (everything inside goes too)
	pub gone: bool,
	/// sizes, margins, padding, gaps a rule set (they go into the layout)
	pub layout: Option<LayoutBox>,
	/// font size (px) and weight a rule set here or on an ancestor
	pub font: Option<FontSet>,
}

/// A text's font and colour from the stylesheet (None: Phoenix's own); they
/// go into the text style it's laid out with.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FontSet {
	pub size: Option<f32>,
	pub weight: Option<f32>,
	/// the first named family (not a generic one), up to 23 bytes
	pub family: Option<([u8; 23], u8)>,
	/// its colour (HSLA), a rule set here or above
	pub color: Option<[f32; 4]>,
}

impl FontSet {
	/// What of it takes room (all but the colour).
	fn shape(self) -> FontSet {
		FontSet { color: None, ..self }
	}

	/// Each field from whichever of the two sets it; None if both set one
	/// that takes room differently (two colours: the first, a font for
	/// the text either way, see `shape`).
	fn merge(self, o: FontSet) -> Option<FontSet> {
		fn one<T: PartialEq>(a: Option<T>, b: Option<T>) -> Result<Option<T>, ()> {
			match (a, b) {
				(Some(a), Some(b)) if a != b => Err(()),
				(a, b) => Ok(a.or(b)),
			}
		}
		Some(FontSet {
			size: one(self.size, o.size).ok()?,
			weight: one(self.weight, o.weight).ok()?,
			family: one(self.family, o.family).ok()?,
			color: self.color.or(o.color),
		})
	}
}

/// A length for GPUI's layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Len {
	Px(f32),
	/// a percentage, 0..1
	Frac(f32),
	Auto,
}

/// The lengths a rule set on an element (None: not set, GPUI's own stays).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LayoutBox {
	pub size: [Option<Len>; 2],
	pub min: [Option<Len>; 2],
	pub max: [Option<Len>; 2],
	/// top, right, bottom, left
	pub margin: [Option<Len>; 4],
	pub padding: [Option<Len>; 4],
	/// column, row
	pub gap: [Option<Len>; 2],
	/// GPUI's `Display`: Block 0, Flex 1, Grid 2 (`none` goes out of flow
	/// instead, see `take_out_of_flow`)
	pub display: Option<u8>,
	/// Taffy's variant: Row 0, Column 1, RowReverse 2, ColumnReverse 3
	pub direction: Option<u8>,
	/// align-items, align-self, align-content, justify-content: Taffy's
	/// variant, 0xff none (`normal`, `auto`)
	pub align: [Option<u8>; 4],
	pub grow: Option<f32>,
	pub shrink: Option<f32>,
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
	/// keys of the nodes in [`Self::owned`] that have a box
	keys: rustc_hash::FxHashSet<u64>,
	/// keys of every node with a box seen under this sheet (a node back in
	/// the tree was styled before: no redraw for it)
	seen_keys: rustc_hash::FxHashSet<u64>,
	/// the draw they were indexed in (slots are only valid there)
	draw: u64,
	/// nodes the pointer is over (`:hover`, and `:active` while pressed), with
	/// the state bits set on them
	pointed: Vec<(usize, u32)>,
	owned: bd_css::owned::OwnedTree,
	/// arena slot of an element laid out this frame → node index
	slot_idx: HashMap<usize, usize>,
	/// per node: kept from an earlier frame (not laid out in the latest)
	reused: Vec<bool>,
	/// per node: its layout node's signature (0: none)
	sigs: Vec<u64>,
	/// per node: its text and where it is (`gpuitree::text_key`)
	texts: Vec<Option<u64>>,
	/// text keys of nodes laid out in earlier frames, by node key
	text_keys: HashMap<u64, u64>,
	/// per node: the entity of the view it's in (see `gpuitree::view_entity_of`)
	entities: Vec<Option<u64>>,
	/// per node: the anchor texts laid out under it take (`gpuitree::text_anchor`;
	/// 0: none)
	anchors: Vec<u64>,
	/// the same for nodes laid out in earlier frames, by node key
	entity_keys: HashMap<u64, u64>,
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
	/// node → its `::before`/`::after` boxes (worked out with its style)
	generated: HashMap<usize, std::sync::Arc<[crate::generated::Generated]>>,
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
	/// its `Style::paint` came (others of its box after it are other
	/// elements', ones BD doesn't see start)
	style_painted: bool,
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
	static BOX_SEEN: std::cell::RefCell<HashSet<usize>> = std::cell::RefCell::new(Default::default());
	/// boxes whose background went in this frame
	static BOX_DONE: std::cell::RefCell<HashSet<usize>> = std::cell::RefCell::new(Default::default());
	/// boxes whose look went into the style a div paints with this frame
	/// (`Style::paint`: what prepaint wrote may not be what's painted)
	static PAINT_DONE: std::cell::RefCell<HashSet<usize>> = std::cell::RefCell::new(Default::default());
	/// nodes an element painted as this frame
	static NODES_PAINTED: std::cell::RefCell<HashSet<usize>> = std::cell::RefCell::new(Default::default());
	/// prepaint's own `BOX_SEEN`, `BOX_DONE`, `PAINT_DONE` and
	/// `NODES_PAINTED` this frame (see `style_at_prepaint`)
	static PREPAINT_SETS: std::cell::RefCell<[HashSet<usize>; 4]> = std::cell::RefCell::new(Default::default());
	/// where primitives went into the scene this frame, painted or replayed
	/// (logical px)
	static PAINTED_RECTS: std::cell::RefCell<Vec<([f32; 4], &'static str)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A primitive went into the scene at `dev` (device px).
fn note_rect(dev: [f32; 4], from: &'static str) {
	let Ok(scale) = SCALE.try_lock().map(|s| *s) else { return };
	if scale <= 0.0 {
		return;
	}
	PAINTED_RECTS.with(|r| {
		if let Ok(mut r) = r.try_borrow_mut() {
			r.push((dev.map(|v| v / scale), from));
		}
	});
}

/// Swap the per-frame "painted" sets with prepaint's own.
fn swap_prepaint_sets() {
	PREPAINT_SETS.with(|p| {
		let Ok(mut p) = p.try_borrow_mut() else { return };
		BOX_SEEN.with(|d| std::mem::swap(&mut *d.borrow_mut(), &mut p[0]));
		BOX_DONE.with(|d| std::mem::swap(&mut *d.borrow_mut(), &mut p[1]));
		PAINT_DONE.with(|d| std::mem::swap(&mut *d.borrow_mut(), &mut p[2]));
		NODES_PAINTED.with(|d| std::mem::swap(&mut *d.borrow_mut(), &mut p[3]));
	});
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
	GENERATED_WAITING.with(|q| q.borrow_mut().clear());
}

thread_local! {
	static AT_PREPAINT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
	/// in `Style::paint` of the div painting now (its style, for certain)
	static AT_STYLE_PAINT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `Style::paint` of a div (x0: the `Style` it draws its background and
/// border with; x1: its bounds): CSS goes into that style. Only when
/// the bounds are those of the element painting now (else it's another
/// element's style, or the arguments aren't what they're expected to be).
pub fn style_paint_pre(regs: &mut hook::Regs, _: usize) {
	let style = regs.x[0] as usize;
	if style == 0 || DRAWING.with(|d| d.get()) == 0 {
		return;
	}
	let mut raw = [0u8; 16];
	if !hook::safe_read(regs.x[1] as usize, &mut raw) {
		return;
	}
	let b: [f32; 4] = std::array::from_fn(|k| f32::from_le_bytes(raw[k * 4..k * 4 + 4].try_into().unwrap()));
	// (only its first: a div BD doesn't see start, inside it and as big,
	// painted later (with a popout open, the layer over the window that
	// holds it), took the window's background and covered all under it)
	let mine = STACK.with(|s| {
		let mut s = s.try_borrow_mut().ok()?;
		let top = s.last_mut()?;
		let tb = top.painted_at.or(top.bounds)?;
		let same = (0..4).all(|k| (tb[k] - b[k]).abs() < 0.5) && !top.style_painted;
		if same {
			top.style_painted = true;
		}
		Some(same)
	});
	if mine != Some(true) {
		// (2498 doesn't track every div as it paints: a styled element of
		// exactly this box whose background hasn't gone in this frame is it,
		// the outermost of a wrapper chain first. Not one whose insides have
		// painted already: a later div as big as the window (the layer a
		// popout opens over it) then got #root's background, over everything)
		let by_box = with_styles(|w, e| {
			let found = w
				.styled_boxes_ref(e)
				.iter()
				.find(|(i, _, bb)| (0..4).all(|k| (bb[k] - b[k]).abs() < 0.5) && PAINT_DONE.with(|d| !d.borrow().contains(i)))
				.cloned()?;
			// (an element's Style paints before anything in it: with some of
			// its insides already painted, this is a later element as big)
			let inside_painted = NODES_PAINTED.with(|d| {
				d.borrow().iter().any(|&n| {
					let mut at = Some(n);
					while let Some(a) = at {
						if a == found.0 {
							return true;
						}
						at = w.owned.nodes.get(a).and_then(|d| d.parent());
					}
					false
				})
			});
			// (the same by what's gone into the scene: content replayed from a
			// cached view isn't any node painting, but is inside the box. In
			// a partial frame the window-sized layer a popout or tooltip opens
			// took #root's background over the replayed app; an empty overlay
			// as big as a list took the list's over its rows)
			let content_in = PAINTED_RECTS.with(|r| {
				r.borrow()
					.iter()
					.find(|(p, _)| (0..2).all(|k| p[k] >= b[k] - 0.5 && p[k] + p[k + 2] <= b[k] + b[k + 2] + 0.5) && p[2] * p[3] < b[2] * b[3] - 1.0)
					.copied()
			});
			if trace()
				&& let Some(p) = content_in
				&& let Ok(mut l) = REFUSED.try_lock()
			{
				let s = format!("{} {:?} under {:?} from {}", found.0, b.map(|v| v as i32), p.0.map(|v| v as i32), p.1);
				l.retain(|x| *x != s);
				l.push(s);
				if l.len() > 40 {
					l.remove(0);
				}
				betterdiscord::status::set("css.by_box_refused", true, l.join(" | "));
			}
			if inside_painted || content_in.is_some() {
				return None;
			}
			// (the look on top: styled boxes of these bounds inside it are
			// drawn over it, so the innermost one's is what shows. `.region`
			// holds `#channel-header` at its exact size; one div paints them,
			// and took the region's background instead of the header's. The
			// boxes are still used up outermost first: if each paints, both
			// get the innermost look, which shows the same)
			let depth = |mut n: usize| {
				let mut d = 0usize;
				while let Some(p) = w.owned.nodes.get(n).and_then(|x| x.parent()) {
					if p == found.0 {
						return Some(d + 1);
					}
					d += 1;
					n = p;
				}
				None
			};
			let inner = w
				.styled_boxes
				.as_deref()
				.unwrap_or_default()
				.iter()
				.filter(|(j, _, bb)| (0..4).all(|k| (bb[k] - b[k]).abs() < 0.5) && depth(*j).is_some())
				.max_by_key(|(j, _, _)| depth(*j))
				.map(|(_, o, _)| o.clone());
			Some(match inner {
				Some(o) => (found.0, o, found.2),
				None => found,
			})
		})
		.flatten();
		if let Some((i, o, _)) = by_box {
			PAINT_DONE.with(|d| d.borrow_mut().insert(i));
			// (and this div painted as that node: an element inside it of the
			// same box is the next one in, not it again. `.region` was found
			// for the div around `#channel-header` here, then again for the
			// header's own div, which painted the region's background over it)
			NODES_PAINTED.with(|d| d.borrow_mut().insert(i));
			STYLE_PAINT_BOXES.fetch_add(1, Ordering::Relaxed);
			if trace() {
				let mut cur = [0u8; 24];
				let off = STYLE_BG_OFF.load(Ordering::Relaxed);
				let had = hook::safe_read(style + off, &mut cur).then(|| {
					cur.chunks(4)
						.map(|c| format!("{:08x}", u32::from_le_bytes(c.try_into().unwrap())))
						.collect::<Vec<_>>()
						.join(" ")
				});
				if let Ok(mut l) = BOXLOG.try_lock() {
					l.push(format!("{i} {:?} bg {:?} had {had:?}", b.map(|v| v as i32), o.background));
					if l.len() > 12 {
						l.remove(0);
					}
					betterdiscord::status::set("css.style_paint_boxes", true, l.join(" | "));
				}
			}
			if !o.hidden {
				write_look(style, &o);
			}
			return;
		}
		let n = STYLE_PAINT_SKIPPED.fetch_add(1, Ordering::Relaxed);
		if n % 997 == 0 {
			let top = STACK.with(|s| s.try_borrow().ok().and_then(|s| s.last().map(|t| (t.painted_at, t.bounds, s.len()))));
			let w: Vec<String> = regs.x[..4].iter().map(|v| format!("{v:#x}")).collect();
			betterdiscord::status::set("css.style_paint", true, format!("skipped: bounds {b:?} x0-3 {w:?} top {top:?}"));
		}
		return;
	}
	STYLE_PAINTS.fetch_add(1, Ordering::Relaxed);
	AT_STYLE_PAINT.with(|c| c.set(true));
	style_computed(style, 0, 0);
	AT_STYLE_PAINT.with(|c| c.set(false));
	// (the boxes of the wrapper chain it was styled for: done)
	STACK.with(|s| {
		if let Ok(s) = s.try_borrow() {
			let tb = s.last().and_then(|t| t.painted_at.or(t.bounds));
			for p in s.iter().rev().take_while(|p| p.painted_at.or(p.bounds) == tb) {
				if let Some(i) = p.idx {
					PAINT_DONE.with(|d| d.borrow_mut().insert(i));
				}
			}
		}
	});
}

/// Whether node `i` was seen starting to paint this frame.
fn painted_before(i: usize) -> bool {
	NODES_PAINTED.with(|d| d.borrow().contains(&i))
}

/// `Style::paint` calls styled / not the element painting's (Runtime tab)
static STYLE_PAINTS: AtomicU64 = AtomicU64::new(0);
static STYLE_PAINT_SKIPPED: AtomicU64 = AtomicU64::new(0);
/// `Style::paint` calls styled by their box
static STYLE_PAINT_BOXES: AtomicU64 = AtomicU64::new(0);
static BOXLOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// (trace) by-box guesses refused for content already inside the box
static REFUSED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Nothing is painting (styles computed now are layout's or prepaint's).
pub fn painting_none() -> bool {
	STACK.with(|s| s.try_borrow().map(|v| v.is_empty()).unwrap_or(false))
}

/// A div's style was computed while it prepaints (`slot`, at `at`): CSS goes
/// into it as it would at paint, nothing is painted.
pub fn style_at_prepaint(out: usize, inter: usize, hitbox: usize, slot: usize, at: Option<[f32; 4]>, hint: Option<&'static str>) {
	if DRAWING.with(|d| d.get()) == 0 {
		return;
	}
	AT_PREPAINT.with(|c| c.set(true));
	// (prepaint finds its node too, but paints nothing: what it finds must
	// not count as painted when the element paints later this frame. In a
	// partial frame (a hovered row's view drawn again) prepaint found the
	// friends list's nodes, and painting then took them for some other
	// element's, "painted already": the list painted Phoenix's colours)
	swap_prepaint_sets();
	element_paint_start(slot, at, hint, false);
	style_computed(out, inter, hitbox);
	STACK.with(|s| {
		if let Ok(mut s) = s.try_borrow_mut()
			&& let Some(i) = s.iter().rposition(|p| p.slot == slot)
		{
			s.truncate(i);
		}
	});
	swap_prepaint_sets();
	AT_PREPAINT.with(|c| c.set(false));
}

/// `window` starts drawing.
pub fn frame_start(window: usize) {
	DRAWING.with(|d| d.set(window));
	DRAWS.with(|d| d.set(d.get() + 1));
	SCENE.with(|s| s.set(0));
	STACK.with(|s| s.borrow_mut().clear());
	BOX_DONE.with(|d| d.borrow_mut().clear());
	PAINT_DONE.with(|d| d.borrow_mut().clear());
	NODES_PAINTED.with(|d| d.borrow_mut().clear());
	BOX_SEEN.with(|d| d.borrow_mut().clear());
	PREPAINT_SETS.with(|p| p.borrow_mut().iter_mut().for_each(|s| s.clear()));
	PAINTED_RECTS.with(|r| r.borrow_mut().clear());
	window_scale();
}

/// The scale of the window drawing now (its screen's, not the main
/// screen's: a window on a 1x display beside a 2x one, or BD's own 1x
/// virtual display, otherwise had every device size halved)
fn window_scale() {
	let p = crate::platform::get();
	let view = p.drawing_view();
	if view == 0 {
		return;
	}
	let f = p.view_scale(view).unwrap_or(0.0);
	if (1.0..=4.0).contains(&f)
		&& let Ok(mut s) = SCALE.try_lock()
	{
		*s = f as f32;
	}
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

/// The BetterDiscord folder (custom.css, settings.json, themes/).
pub fn bd_dir() -> Option<std::path::PathBuf> {
	Some(saved_css_path()?.parent()?.to_path_buf())
}

/// The themes folder (`BD_THEMES_DIR`, else `themes` next to custom.css).
pub fn themes_dir() -> Option<std::path::PathBuf> {
	std::env::var_os("BD_THEMES_DIR")
		.map(std::path::PathBuf::from)
		.or_else(|| Some(saved_css_path()?.with_file_name("themes")))
}

/// The stylesheet saved by the last run, and the themes switched on,
/// applied at startup.
pub fn load_saved_sheet() {
	let Some(p) = saved_css_path() else { return };
	if let Some(d) = themes_dir() {
		let _ = std::fs::create_dir_all(d);
	}
	let css = std::fs::read_to_string(&p).unwrap_or_default();
	let errs = apply_sheet(&css);
	if let Ok(mut l) = LAST_SHEET.lock() {
		*l = Some((css.clone(), errs.clone()));
	}
	tracing::info!(target: "bd::css", path = %p.display(), bytes = css.len(), errors = errs.len(), "custom.css applied");
}

/// The themes folder changed (one switched on or off): style with what's
/// switched on now.
pub fn reload_themes() {
	let css = LAST_SHEET
		.lock()
		.ok()
		.and_then(|l| l.as_ref().map(|(t, _)| t.clone()))
		.unwrap_or_default();
	let errs = apply_sheet(&css);
	if let Ok(mut l) = LAST_SHEET.lock() {
		*l = Some((css, errs));
	}
}

/// Per theme file: its parse errors, as of when it was last applied
pub fn theme_errors(file: &str) -> Vec<String> {
	THEME_ERRORS.lock().ok().and_then(|m| m.as_ref()?.get(file).cloned()).unwrap_or_default()
}
static THEME_ERRORS: Mutex<Option<HashMap<String, Vec<String>>>> = Mutex::new(None);

/// Use `css` as the stylesheet (empty: none) and keep it for the next
/// launch. Returns parse errors as text.
pub fn set_sheet(css: &str) -> Vec<String> {
	// (the same sheet again, e.g. the inspector reconnecting: nothing to
	// redo; starting styles over redraws the whole window)
	if let Ok(l) = LAST_SHEET.lock()
		&& let Some((text, errs)) = l.as_ref()
		&& text == css
	{
		return errs.clone();
	}
	if let Some(p) = saved_css_path() {
		let _ = std::fs::write(&p, css);
	}
	let errs = apply_sheet(css);
	if let Ok(mut l) = LAST_SHEET.lock() {
		*l = Some((css.to_owned(), errs.clone()));
	}
	errs
}

/// The custom sheet in use (what Custom CSS holds).
pub fn custom_css() -> String {
	LAST_SHEET
		.lock()
		.ok()
		.and_then(|l| l.as_ref().map(|(t, _)| t.clone()))
		.or_else(|| std::fs::read_to_string(saved_css_path()?).ok())
		.unwrap_or_default()
}

/// The custom sheet applied now, and its errors
static LAST_SHEET: Mutex<Option<(String, Vec<String>)>> = Mutex::new(None);
/// Every sheet styles came from last: (origin, name, text)
type Sources = Vec<(Origin, String, String)>;
static LAST_SOURCES: Mutex<Option<Sources>> = Mutex::new(None);

/// The sheets to style with: the themes switched on (by file name), then
/// the custom sheet `css` over them.
fn sources(css: &str) -> Sources {
	// (BD's own: room for BD UI in Discord's views)
	let mut v: Sources = vec![(Origin::Compat, "betterdiscord.css".into(), crate::settings_host::css())];
	v.extend(
		themes_dir()
		.map(|d| betterdiscord::themes::scan(&d))
		.unwrap_or_default()
		.into_iter()
		.filter(|t| t.enabled)
		.map(|t| (Origin::Theme, t.file, t.css)),
	);
	// (switched off in the general settings: kept, not applied)
	let on = saved_css_path()
		.and_then(|p| Some(betterdiscord::settings::load(p.parent()?).custom_css))
		.unwrap_or(true);
	v.push((Origin::Custom, "custom.css".into(), if on { css.to_owned() } else { String::new() }));
	v
}

fn engine_of(sources: &Sources) -> Option<(StyleEngine, Vec<Vec<String>>)> {
	if sources.iter().all(|(_, _, css)| css.trim().is_empty()) {
		return None;
	}
	let mut e = StyleEngine::new();
	let errs = sources
		.iter()
		.map(|(origin, name, css)| {
			let (_, es) = e.add_sheet(*origin, name, css);
			es.iter().map(|e| format!("{}:{}: {}", e.line, e.column, e.message)).collect()
		})
		.collect();
	Some((e, errs))
}

/// Style with the themes switched on and the custom sheet `css`; the
/// custom sheet's errors.
fn apply_sheet(css: &str) -> Vec<String> {
	let sources = sources(css);
	let mut errs = vec![];
	let engine = engine_of(&sources).map(|(e, mut per)| {
		errs = per.pop().unwrap_or_default();
		let themes: HashMap<String, Vec<String>> = sources.iter().zip(per).map(|((_, name, _), es)| (name.clone(), es)).collect();
		for (name, es) in themes.iter().filter(|(_, es)| !es.is_empty()) {
			tracing::warn!(target: "bd::css", theme = %name, errors = ?es, "theme has CSS errors");
		}
		if let Ok(mut m) = THEME_ERRORS.lock() {
			*m = Some(themes);
		}
		e
	});
	if engine.is_some() {
		// styles need the element tree
		crate::gpuitree::set_active(true);
	}
	// (pointer states only matter to a sheet that uses them)
	SHEET_POINTER.store(
		sources
			.iter()
			.any(|(_, _, css)| [":hover", ":active", ":focus"].iter().any(|p| css.contains(p))),
		Ordering::Relaxed,
	);
	// (a sheet that styles every element as before, e.g. while a rule is
	// being typed or a comment written: nothing to redraw)
	// (worked out on copies of the trees: painting finds the locks free)
	let trees: Vec<bd_css::owned::OwnedTree> = STYLES
		.lock()
		.ok()
		.and_then(|g| {
			g.as_ref()
				.map(|ws| ws.values().filter(|w| w.owned.len() > 0).map(|w| w.owned.clone()).collect())
		})
		.unwrap_or_default();
	let old_sources = LAST_SOURCES.lock().ok().and_then(|mut l| l.replace(sources.clone()));
	let unchanged = match (old_sources.as_ref().and_then(engine_of), engine.as_ref()) {
		(Some((old, _)), Some(new)) if !trees.is_empty() => trees.into_iter().all(|t| {
			let mut w = WinStyles {
				owned: t,
				..Default::default()
			};
			w.all_under(&old) == w.all_under(new)
		}),
		_ => false,
	};
	if let Ok(mut g) = ENGINE.lock() {
		*g = engine;
	}
	if unchanged {
		SHEETS_UNCHANGED.fetch_add(1, Ordering::Relaxed);
		return errs;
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
	// repaint everything now with the new rules: a full frame (GPUI's
	// refresh: views it would replay from cache draw again). (Not a window
	// resize: that lays the whole window out twice, on every keystroke in
	// the CSS tab)
	crate::gpuitree::nudge_redraw();
	errs
}

static SHAPE_KEPT: AtomicU64 = AtomicU64::new(0);
/// new sheets that styled every element as the one before (no redraw)
static SHEETS_UNCHANGED: AtomicU64 = AtomicU64::new(0);

/// What styles depend on, hashed: every node's place in the tree and names
/// (not its bounds or arena address).
fn shape_of(root: &bd_css::live::Node) -> u64 {
	use std::hash::{Hash, Hasher};
	fn walk(n: &bd_css::live::Node, h: &mut rustc_hash::FxHasher) {
		n.key.hash(h);
		n.children.len().hash(h);
		n.identity.views.hash(h);
		n.identity.components.hash(h);
		n.identity.elements.hash(h);
		n.identity.groups.hash(h);
		n.identity.id_path.hash(h);
		// (not the text: no selector matches on it, and the index, which
		// does use it, is redone either way. A clock or counter on screen
		// changes text every frame; hashing it restyled the whole tree each
		// time)
		for c in &n.children {
			walk(c, h);
		}
	}
	let mut h = rustc_hash::FxHasher::default();
	walk(root, &mut h);
	h.finish()
}

/// A stylesheet uses `:hover`, `:active` or `:focus`.
static SHEET_POINTER: AtomicBool = AtomicBool::new(false);
/// Where the pointer is: (NSWindow, content point (top-left origin), a
/// button held)
static POINTER: Mutex<Option<(usize, f32, f32, bool)>> = Mutex::new(None);

/// The pointer moved, or a button went down or up, in an NSWindow: nodes it
/// is over take `:hover` (and `:active` while pressed); the windows whose
/// styles that changes draw again.
pub fn pointer_event(ns_window: usize, x: f32, y: f32, pressed: bool) {
	if !SHEET_POINTER.load(Ordering::Relaxed) {
		return;
	}
	if let Ok(mut p) = POINTER.lock() {
		*p = Some((ns_window, x, y, pressed));
	}
	pointer_event_again();
}

/// The pointer left an NSWindow: nothing there is hovered any more.
pub fn pointer_left(ns_window: usize) {
	let left = POINTER.lock().is_ok_and(|mut p| {
		let here = p.is_some_and(|(ns, ..)| ns == ns_window);
		if here {
			*p = None;
		}
		here
	});
	if left {
		pointer_event_again();
	}
}

/// The views to render again for nodes `nodes` of `w` to repaint (see
/// `gpuitree::invalidate_views`). False if a node's view isn't known.
fn views_to_redraw(w: &WinStyles, nodes: impl Iterator<Item = usize>) -> (Vec<u64>, bool) {
	let mut ents: Vec<u64> = vec![];
	let mut known = w.entities.len() == w.owned.len();
	for i in nodes {
		match w.entities.get(i).copied().flatten() {
			Some(e) => ents.push(e),
			None => known = false,
		}
	}
	ents.sort_unstable();
	ents.dedup();
	(ents, known)
}

/// Restyle every window whose pointed nodes changed (the pointer as it is).
fn pointer_event_again() {
	let Ok(engine) = ENGINE.lock() else { return };
	let Some(engine) = engine.as_ref() else { return };
	let Ok(mut g) = STYLES.lock() else { return };
	let mut full = false;
	for (&window, w) in g.get_or_insert_default().iter_mut() {
		let flipped = point(window, w);
		if flipped.is_empty() {
			continue;
		}
		restyle(window, w, engine, &flipped);
		// only the views the changed nodes are in draw again (the rest
		// replay from cache); a full frame when one isn't known
		let (ents, known) = views_to_redraw(w, flipped.iter().copied());
		if !known || !crate::gpuitree::invalidate_views(window, &ents) {
			full = true;
			let unknown = flipped.iter().filter(|&&i| w.entities.get(i).copied().flatten().is_none()).count();
			betterdiscord::status::set(
				"css.pointer_redraw",
				true,
				format!(
					"full frame: {} of {} changed nodes in a view of unknown entity ({} known views)",
					unknown,
					flipped.len(),
					ents.len()
				),
			);
		}
	}
	if full {
		crate::gpuitree::nudge_redraw();
	}
}

/// Put `:hover`/`:active` on the nodes of `window` the pointer is over (all
/// of them, ancestors included, as in a browser). The nodes whose state
/// changed (empty: none).
fn point(window: usize, w: &mut WinStyles) -> Vec<usize> {
	use bd_css::ElementState as S;
	if !SHEET_POINTER.load(Ordering::Relaxed) && w.pointed.is_empty() {
		return vec![];
	}
	let p = POINTER.lock().ok().and_then(|p| *p);
	let here = p.filter(|&(ns, ..)| crate::platform::get().native_window(window) == Some(ns));
	let mut now: Vec<(usize, u32)> = vec![];
	if let Some((_, x, y, pressed)) = here.filter(|_| SHEET_POINTER.load(Ordering::Relaxed)) {
		let bits = S::HOVER | if pressed { S::ACTIVE } else { 0 };
		for (i, b) in w.bounds.iter().enumerate() {
			if let Some(b) = b
				&& x >= b[0]
				&& y >= b[1]
				&& x < b[0] + b[2]
				&& y < b[1] + b[3]
				&& i < w.owned.len()
			{
				now.push((i, bits));
			}
		}
	}
	if now == w.pointed {
		return vec![];
	}
	// (entered, left, or pressed/released over)
	let old: HashMap<usize, u32> = w.pointed.iter().copied().collect();
	let new: HashMap<usize, u32> = now.iter().copied().collect();
	let flipped: Vec<usize> = old
		.keys()
		.chain(new.keys())
		.copied()
		.filter(|i| old.get(i) != new.get(i))
		.collect::<std::collections::BTreeSet<_>>()
		.into_iter()
		.collect();
	for &(i, bits) in &w.pointed {
		if let Some(n) = w.owned.nodes.get_mut(i) {
			n.state &= !bits;
		}
	}
	for &(i, bits) in &now {
		if let Some(n) = w.owned.nodes.get_mut(i) {
			n.state |= bits;
		}
	}
	w.pointed = now;
	flipped
}

/// nodes restyled for the pointer (diagnostics)
static RESTYLED: AtomicU64 = AtomicU64::new(0);

/// A restyle for the pointer is under way (see `index_gone`).
static POINTER_RESTYLE: AtomicBool = AtomicBool::new(false);

/// Styles worked out again for `w` after the state of `flipped` changed:
/// those nodes and what's inside them (a `:hover` rule reaches only them and
/// their descendants), or everything when a rule uses `+`/`~`.
fn restyle(window: usize, w: &mut WinStyles, engine: &StyleEngine, flipped: &[usize]) {
	POINTER_RESTYLE.store(true, Ordering::Relaxed);
	let n = w.owned.len();
	if engine.has_sibling_selectors() || w.styles.len() != n {
		w.generated.clear();
		w.styles = vec![None; n];
		w.over = vec![None; n];
		w.color_set = vec![None; n];
	} else {
		let mut stack: Vec<usize> = flipped.to_vec();
		while let Some(i) = stack.pop() {
			if i >= n {
				continue;
			}
			w.styles[i] = None;
			w.over[i] = None;
			w.color_set[i] = None;
			stack.extend(w.owned.nodes[i].children());
		}
		RESTYLED.fetch_add(flipped.len() as u64, Ordering::Relaxed);
	}
	w.styled_boxes = None;
	w.colored = None;
	index_gone(window, w, engine);
	POINTER_RESTYLE.store(false, Ordering::Relaxed);
}

/// The window's tree was (re)built: index it for this frame's painting.
/// Styles are worked out per element as it paints (`resolve`).
/// When the last reshape happened (ms since `SETTLE_EPOCH`; 0: none pending)
static RESHAPED_AT: AtomicU64 = AtomicU64::new(0);
static SETTLE_EPOCH: std::sync::LazyLock<std::time::Instant> = std::sync::LazyLock::new(std::time::Instant::now);

/// What the next settled redraw draws: per window, the views (entities) to
/// render again; `None`: the whole window
#[allow(clippy::type_complexity)]
static SETTLE_VIEWS: Mutex<Option<HashMap<usize, Option<rustc_hash::FxHashSet<u64>>>>> = Mutex::new(None);

/// Once no frame has reshaped the tree for 50 ms, draw `views` of `window`
/// again (None: a full frame). A background thread watches; it queues the
/// redraw on the main thread.
fn redraw_when_settled(window: usize, views: Option<Vec<u64>>) {
	if let Ok(mut g) = SETTLE_VIEWS.lock() {
		let e = g.get_or_insert_default().entry(window).or_insert_with(|| Some(Default::default()));
		match (e.as_mut(), views) {
			(Some(set), Some(v)) => set.extend(v),
			_ => *e = None,
		}
	}
	const SETTLE_MS: u64 = 50;
	// (BD_NO_SETTLE: off, to see what a reshaped frame paints on its own)
	static OFF: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("BD_NO_SETTLE").is_some());
	if *OFF {
		return;
	}
	let now = SETTLE_EPOCH.elapsed().as_millis() as u64 + 1;
	RESHAPED_AT.store(now, Ordering::Relaxed);
	static WATCHER: std::sync::Once = std::sync::Once::new();
	WATCHER.call_once(|| {
		let _ = std::thread::Builder::new().name("bd-settle".into()).spawn(|| {
			loop {
				std::thread::sleep(std::time::Duration::from_millis(SETTLE_MS / 2));
				let at = RESHAPED_AT.load(Ordering::Relaxed);
				if at == 0 {
					continue;
				}
				let now = SETTLE_EPOCH.elapsed().as_millis() as u64 + 1;
				if now.saturating_sub(at) >= SETTLE_MS && RESHAPED_AT.compare_exchange(at, 0, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
					crate::platform::later_on_main(|| {
						let pending = SETTLE_VIEWS.lock().ok().and_then(|mut g| g.take()).unwrap_or_default();
						let mut full = false;
						for (window, views) in pending {
							let views: Vec<u64> = views.map(|v| v.into_iter().collect()).unwrap_or_default();
							if !crate::gpuitree::invalidate_views(window, &views) {
								full = true;
							}
						}
						if full {
							static N: AtomicU64 = AtomicU64::new(0);
							let n = N.fetch_add(1, Ordering::Relaxed) + 1;
							betterdiscord::status::set("css.settle_redraws", true, format!("{n} full frames for nodes new in a frame"));
							crate::gpuitree::nudge_redraw();
						}
					});
				}
			}
		});
	});
}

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
	let w = g.get_or_insert_default().entry(window).or_default();
	w.draw = DRAWS.with(|d| d.get());
	if w.generation != generation {
		// this frame works out the new styles as it paints; draw one more
		// so cached views (not painted this frame) repaint with them
		crate::gpuitree::nudge_redraw();
	}
	// (the same tree as indexed: the index and the styles worked out stay)
	if w.generation == generation && w.revision == tree.revision && !w.owned.nodes.is_empty() {
		return;
	}
	w.revision = tree.revision;
	// (the same elements with the same names, only laid out again at new
	// addresses or places: the styles worked out stay, the index is redone)
	let shape = shape_of(tree.root());
	let new_sheet = w.generation != generation;
	let same_shape = !new_sheet && w.shape == shape && !w.owned.nodes.is_empty();
	w.shape = shape;
	w.generation = generation;
	// (a new shape: this frame painted with the index of the one before;
	// nodes new in it were painted unstyled. Draw once more, now that the
	// index fits, or a window that then stays idle keeps them that way. A
	// full frame (only those nodes' views, where `invalidate_views` is on):
	// only once the tree has settled. While it keeps changing (scrolling)
	// the next frame comes anyway, and a full frame every other frame
	// doubled Phoenix's own frame time.
	// Not when no node is new: the same nodes recorded a little differently
	// (a group or a view seen in one frame and not the next, an overlay
	// moved) were styled from the index before. Redrawing for those made
	// each full frame reshape again, 50 ms later, for good: 15+ idle frames
	// a second, where Phoenix draws 3)
	let mut added_keys: rustc_hash::FxHashSet<u64> = Default::default();
	if !same_shape {
		w.owned = tree.to_owned_tree();
		w.pointed.clear();
		if crate::settings_host::showing() {
			let has = w.owned.nodes.iter().any(|n| n.id.as_deref() == Some(crate::settings_host::PAGE_ID));
			crate::settings_host::after_frame(window, has);
		}
		// (only nodes with a box: ones with none paint nothing to restyle,
		// e.g. Phoenix's empty screen-reader announcers, in and out of the
		// tree from one frame to the next)
		fn boxed(n: &bd_css::live::Node, out: &mut rustc_hash::FxHashSet<u64>) {
			if n.bounds.is_some_and(|b| b[2] > 0.0 && b[3] > 0.0) {
				out.insert(n.key);
			}
			for c in &n.children {
				boxed(c, out);
			}
		}
		let mut keys = rustc_hash::FxHashSet::default();
		boxed(tree.root(), &mut keys);
		// (new: never seen under this sheet. Not just since the last frame:
		// what comes and goes (a popout's content as it animates, a node
		// in one kind of frame and not the other) made each full frame ask
		// for another, and the app flashed)
		if new_sheet || w.seen_keys.len() > 100_000 {
			w.seen_keys.clear();
		}
		added_keys = keys.iter().filter(|k| !w.seen_keys.contains(k)).copied().collect();
		let added = !added_keys.is_empty();
		w.seen_keys.extend(keys.iter().copied());
		w.keys = keys;
		if new_sheet {
			redraw_when_settled(window, None);
		}
		if !added {
			added_keys.clear();
		}
	}
	let n = w.owned.len();
	w.slot_idx.clear();
	w.by_bounds.clear();
	w.by_column.clear();
	w.bounds = Vec::with_capacity(n);
	w.reused = Vec::with_capacity(n);
	w.sigs = Vec::with_capacity(n);
	w.texts = Vec::with_capacity(n);
	w.entities = Vec::with_capacity(n);
	w.anchors = Vec::with_capacity(n);
	// same pre-order walk as `to_owned_tree`
	type Lookup<'a> = &'a dyn Fn(usize) -> Option<u64>;
	fn walk(nd: &bd_css::live::Node, w: &mut WinStyles, text_of: Lookup, entity_of: Lookup) {
		let i = w.bounds.len();
		w.bounds.push(nd.bounds.filter(|b| b[2] > 0.0 && b[3] > 0.0));
		w.reused.push(nd.reused);
		w.sigs.push(nd.layout_sig);
		// (its key as laid out: this frame's, or remembered from the frame
		// that laid it out)
		let key = nd.text.as_ref().and_then(|_| {
			let k = (nd.slot != 0 && !nd.reused)
				.then(|| text_of(nd.slot))
				.flatten()
				.or_else(|| w.text_keys.get(&nd.key).copied())?;
			if w.text_keys.len() > 20_000 {
				w.text_keys.clear();
			}
			w.text_keys.insert(nd.key, k);
			Some(k)
		});
		w.texts.push(key);
		let ent = (nd.slot != 0 && !nd.reused)
			.then(|| entity_of(nd.slot))
			.flatten()
			.or_else(|| w.entity_keys.get(&nd.key).copied());
		if let Some(e) = ent {
			if w.entity_keys.len() > 50_000 {
				w.entity_keys.clear();
			}
			w.entity_keys.insert(nd.key, e);
		}
		// (a view's entity anchors its own element only)
		let own = ent.filter(|_| !nd.identity.views.is_empty());
		w.anchors.push(crate::gpuitree::anchor_of(&nd.identity.id_path, own));
		w.entities.push(ent);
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
			walk(c, w, text_of, entity_of);
		}
	}
	crate::gpuitree::with_slot_maps(|t, e| walk(tree.root(), w, t, e));
	// (layout boxes aren't elements: a node with no view of its own takes
	// its children's, else its parent's)
	if w.entities.len() == w.owned.len() {
		for i in (0..w.entities.len()).rev() {
			if w.entities[i].is_none() {
				w.entities[i] = w.owned.nodes[i].children().iter().find_map(|&c| w.entities.get(c).copied().flatten());
			}
		}
		for i in 0..w.entities.len() {
			if w.entities[i].is_none()
				&& let Some(p) = w.owned.nodes[i].parent()
			{
				w.entities[i] = w.entities[p];
			}
		}
	}
	for (i, b) in w.bounds.iter().enumerate() {
		if let Some(b) = b {
			w.by_bounds.entry(b.map(|v| (v * 4.0).round() as i32)).or_default().push(i);
			w.by_column
				.entry([(b[0] * 4.0).round() as i32, (b[2] * 4.0).round() as i32])
				.or_default()
				.push(i);
		}
	}
	// (nodes new this frame: their views draw again once things settle;
	// the whole window if one's view isn't known)
	if !added_keys.is_empty() && !new_sheet {
		let new = w
			.owned
			.nodes
			.iter()
			.enumerate()
			.filter(|(_, n)| added_keys.contains(&n.external))
			.map(|(i, _)| i)
			.collect::<Vec<_>>();
		let (views, known) = views_to_redraw(w, new.into_iter());
		redraw_when_settled(window, known.then_some(views));
	}
	INDEXED.store(w.slot_idx.len() as u64, Ordering::Relaxed);
	// (the pointer over other nodes now: their styles change)
	let pointed = !point(window, w).is_empty();
	if same_shape && !pointed {
		SHAPE_KEPT.fetch_add(1, Ordering::Relaxed);
		return;
	}
	w.styles = vec![None; n];
	w.over = vec![None; n];
	w.color_set = vec![None; n];
	w.generated.clear();
	w.styled_boxes = None;
	if let Ok(engine) = ENGINE.try_lock()
		&& let Some(engine) = engine.as_ref()
	{
		index_gone(window, w, engine);
	}
	w.colored = None;
}

impl WinStyles {
	fn styled_boxes(&mut self, engine: &StyleEngine) -> Vec<(usize, Overrides, [f32; 4])> {
		self.styled_boxes_ref(engine).to_vec()
	}

	fn styled_boxes_ref(&mut self, engine: &StyleEngine) -> &[(usize, Overrides, [f32; 4])] {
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
		self.styled_boxes.as_deref().unwrap_or_default()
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
	/// Every node's style under `engine`, worked out apart from what is
	/// remembered for the current one (which stays as it was).
	fn all_under(&mut self, engine: &StyleEngine) -> Vec<Overrides> {
		let n = self.owned.len();
		let keep = (
			std::mem::replace(&mut self.styles, vec![None; n]),
			std::mem::replace(&mut self.over, vec![None; n]),
			std::mem::replace(&mut self.color_set, vec![None; n]),
			std::mem::take(&mut self.generated),
		);
		let all = (0..n).map(|i| self.resolve(engine, i)).collect();
		(self.styles, self.over, self.color_set, self.generated) = keep;
		all
	}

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
		let o = look_of(&s, &ctx, text);
		// (`display: none` takes everything inside with it, boxes that draw
		// nothing themselves included; `visibility` is inherited already)
		let gone = matches!(s.get(P::Display), Some(Value::Keyword("none"))) || pi.and_then(|p| self.over[p]).is_some_and(|p| p.gone);
		let invisible = matches!(s.get(P::Visibility), Some(Value::Keyword("hidden" | "collapse")));
		let o = Overrides {
			hidden: gone || invisible,
			gone,
			..o
		};
		self.color_set[i] = text;
		self.over[i] = Some(o);
		// its `::before` and `::after`, from its style (theirs inherit it)
		if engine.has_pseudo_rules() {
			let g: Vec<_> = [
				(bd_css::selector::PseudoElement::Before, false),
				(bd_css::selector::PseudoElement::After, true),
			]
			.into_iter()
			.filter_map(|(pe, after)| generated_of(engine, &engine.compute_pseudo(self.owned.node(i), pe, &s)?, after))
			.collect();
			if g.is_empty() {
				self.generated.remove(&i);
			} else {
				self.generated.insert(i, g.into());
			}
		}
		self.styles[i] = Some(s);
	}
}

/// A `::before`/`::after` box from its computed style (it has `content`).
fn generated_of(engine: &StyleEngine, s: &bd_css::ComputedStyle, after: bool) -> Option<crate::generated::Generated> {
	let Some(Value::Text(t)) = s.get(P::Content) else { return None };
	if matches!(s.get(P::Display), Some(Value::Keyword("none"))) {
		return None;
	}
	let ctx = engine.length_ctx(s);
	let len = |p: P| match s.get(p) {
		Some(Value::Length(l)) => Some(l.resolve(&ctx).px),
		_ => None,
	};
	// (its colour as CSS gives it, inherited from its element's too)
	let color = match s.get(P::Color) {
		Some(Value::Color(Color::Rgba(c))) => Some(hsla(c.to_owned())),
		_ => None,
	};
	Some(crate::generated::Generated {
		after,
		text: crate::generated::intern(t),
		look: look_of(s, &ctx, color),
		at: [len(P::Top), len(P::Right), len(P::Bottom), len(P::Left)],
		hidden: matches!(s.get(P::Visibility), Some(Value::Keyword("hidden" | "collapse"))),
	})
}

/// What a computed style changes about an element (`text`: the text colour
/// it takes, worked out by the caller).
fn look_of(s: &bd_css::ComputedStyle, ctx: &bd_css::values::LengthCtx, text: Option<[f32; 4]>) -> Overrides {
	let color = |p: P| match s.get(p) {
		Some(Value::Color(Color::Rgba(c))) => Some(hsla(c.to_owned())),
		_ => None,
	};
	let len = |p: P| match s.get(p) {
		Some(Value::Length(l)) => Some(l.resolve(ctx).px),
		_ => None,
	};
	let four = |ps: [P; 4], f: &dyn Fn(P) -> Option<f32>| {
		let v: Vec<Option<f32>> = ps.iter().map(|p| f(*p)).collect();
		v.iter()
			.any(Option::is_some)
			.then(|| [v[0].unwrap_or(0.0), v[1].unwrap_or(0.0), v[2].unwrap_or(0.0), v[3].unwrap_or(0.0)])
	};
	Overrides {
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
		hidden: false,
		gone: false,
		layout: lengths_set(&s, &ctx),
		font: {
			let f = FontSet {
				size: match s.get(P::FontSize) {
					Some(Value::Length(l)) => Some(l.resolve(&ctx).px).filter(|v| *v > 0.0 && *v < 400.0),
					_ => None,
				},
				weight: match s.get(P::FontWeight) {
					Some(Value::Number(n)) if (1.0..=1000.0).contains(n) => Some(*n),
					_ => None,
				},
				family: match s.get(P::FontFamily) {
					Some(Value::FontFamily(fams)) => fams
						.iter()
						.find(|f| {
							!matches!(
								f.to_ascii_lowercase().as_str(),
								"serif"
									| "sans-serif"
									| "monospace"
									| "cursive"
									| "fantasy"
									| "system-ui"
									| "ui-sans-serif"
									| "ui-serif"
									| "ui-monospace"
									| "inherit"
							) && !f.is_empty()
								&& f.len() <= 23
						})
						.map(|f| {
							let mut b = [0u8; 23];
							b[..f.len()].copy_from_slice(f.as_bytes());
							(b, f.len() as u8)
						}),
					_ => None,
				},
				color: text,
			};
			(f != FontSet::default()).then_some(f)
		},
	}
}

/// Taffy's `AlignItems` (Start, End, FlexStart, FlexEnd, Center, Baseline,
/// Stretch); 0xff: none (`normal`, `auto`).
fn align_items(v: Option<&Value>) -> Option<u8> {
	match v? {
		Value::Auto => Some(0xff),
		Value::Keyword(k) => Some(match *k {
			"normal" => 0xff,
			"start" => 0,
			"end" => 1,
			"flex-start" => 2,
			"flex-end" => 3,
			"center" => 4,
			"baseline" => 5,
			"stretch" => 6,
			_ => return None,
		}),
		_ => None,
	}
}

/// Taffy's `AlignContent`/`JustifyContent` (Start, End, FlexStart, FlexEnd,
/// Center, Stretch, SpaceBetween, SpaceEvenly, SpaceAround); 0xff: none.
fn align_content(v: Option<&Value>) -> Option<u8> {
	match v? {
		Value::Keyword(k) => Some(match *k {
			"normal" => 0xff,
			"start" | "left" => 0,
			"end" | "right" => 1,
			"flex-start" => 2,
			"flex-end" => 3,
			"center" => 4,
			"stretch" => 5,
			"space-between" => 6,
			"space-evenly" => 7,
			"space-around" => 8,
			_ => return None,
		}),
		_ => None,
	}
}

fn number(v: Option<&Value>) -> Option<f32> {
	match v? {
		Value::Number(n) if n.is_finite() && *n >= 0.0 => Some(*n),
		_ => None,
	}
}

/// The lengths `s` sets, for the layout (percentages of the parent; a mix of
/// both, e.g. a `calc`, is left out).
fn lengths_set(s: &bd_css::ComputedStyle, ctx: &bd_css::values::LengthCtx) -> Option<LayoutBox> {
	let len = |p: P| -> Option<Len> {
		match s.get(p)? {
			Value::Length(l) => {
				let r = l.resolve(ctx);
				match (r.px != 0.0, r.percent != 0.0) {
					(_, false) => Some(Len::Px(r.px)),
					(false, true) => Some(Len::Frac(r.percent / 100.0)),
					(true, true) => None,
				}
			}
			Value::Auto | Value::None => Some(Len::Auto),
			_ => None,
		}
	};
	// (padding and gaps have no `auto`)
	let definite = |p: P| len(p).filter(|l| *l != Len::Auto);
	let b = LayoutBox {
		size: [len(P::Width), len(P::Height)],
		min: [len(P::MinWidth), len(P::MinHeight)],
		max: [len(P::MaxWidth), len(P::MaxHeight)],
		margin: [len(P::MarginTop), len(P::MarginRight), len(P::MarginBottom), len(P::MarginLeft)],
		padding: [
			definite(P::PaddingTop),
			definite(P::PaddingRight),
			definite(P::PaddingBottom),
			definite(P::PaddingLeft),
		],
		gap: [definite(P::ColumnGap), definite(P::RowGap)],
		display: match s.get(P::Display) {
			Some(Value::Keyword(k)) => match *k {
				"block" => Some(0),
				"flex" => Some(1),
				"grid" => Some(2),
				_ => None,
			},
			_ => None,
		},
		direction: match s.get(P::FlexDirection) {
			Some(Value::Keyword(k)) => match *k {
				"row" => Some(0),
				"column" => Some(1),
				"row-reverse" => Some(2),
				"column-reverse" => Some(3),
				_ => None,
			},
			_ => None,
		},
		align: [
			align_items(s.get(P::AlignItems)),
			align_items(s.get(P::AlignSelf)),
			align_content(s.get(P::AlignContent)),
			align_content(s.get(P::JustifyContent)),
		],
		grow: number(s.get(P::FlexGrow)),
		shrink: number(s.get(P::FlexShrink)),
	};
	(b != LayoutBox::default()).then_some(b)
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

/// Run `f` with GPUI's current clip (the top of the window's content mask
/// stack) set to `clip`, put back after.
pub fn with_clip(clip: Option<[f32; 4]>, f: impl FnOnce()) {
	let top = (|| {
		let clip = clip?;
		let &(len_f, ptr_f) = CLIP_FIELDS.get()?;
		let w = DRAWING.with(|d| d.get());
		let word = |a: usize| {
			let mut b = [0u8; 8];
			hook::safe_read(a, &mut b).then(|| usize::from_le_bytes(b))
		};
		let len = word(w + len_f)?;
		if w == 0 || len == 0 || len > 4096 {
			return None;
		}
		let at = word(w + ptr_f)? + (len - 1) * 16;
		let mut old = [0u8; 16];
		if !hook::safe_read(at, &mut old) {
			return None;
		}
		let mut new = [0u8; 16];
		for k in 0..4 {
			new[k * 4..k * 4 + 4].copy_from_slice(&clip[k].to_le_bytes());
		}
		unsafe { std::ptr::copy_nonoverlapping(new.as_ptr(), at as *mut u8, 16) };
		Some((at, old))
	})();
	f();
	if let Some((at, old)) = top {
		unsafe { std::ptr::copy_nonoverlapping(old.as_ptr(), at as *mut u8, 16) };
	}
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
			style_painted: false,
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
		let at = top.painted_at;
		let _ = with_styles(|w, _| {
			// (the node at its address, if that is still this element: its box)
			let same = |i: usize| match (w.bounds[i], at) {
				(Some(nb), Some(b)) => (0..4).all(|k| (nb[k] - b[k]).abs() < 1.0),
				_ => !w.reused[i],
			};
			if let Some(&i) = w.slot_idx.get(&slot).filter(|&&i| same(i))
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
		s.drain(at..).next()
	});
	if let Some(p) = done {
		if p.bg_pending {
			let scene = SCENE.with(|s| s.get());
			if scene != 0 {
				insert_background(scene, &p);
			}
		}
		// its `::before`/`::after`: laid out and painted now, over it, within
		// its paint (a view GPUI keeps cached draws them again with the rest)
		if let (Some(i), false) = (p.idx, p.o.hidden) {
			generated_at_end(i, p.painted_at.or(p.bounds), p.clip);
		}
		// (BD's settings, in Discord's)
		if let Some(b) = p.painted_at.or(p.bounds) {
			settings_at_end(b, p.clip);
		}
	}
}

thread_local! {
	/// Discord's settings in the window's tree, worked out once per tree:
	/// (window, revision, nodes) → (page node, its ancestors, sidebar, its list)
	static SETTINGS_NODES: std::cell::RefCell<((usize, u64, usize), Option<(usize, Vec<usize>, Option<usize>, Option<usize>)>)> =
		const { std::cell::RefCell::new(((0, 0, 0), None)) };
}

/// An element painted in `b` ended: if it's Discord's settings page or the
/// innermost painting element around it, BD's settings go in now, over
/// both the page and the sidebar (their boxes from this frame's tree).
/// (By box, and around the page: the page's and the list's own elements
/// may not be seen painting, e.g. stateful divs on builds whose paint isn't
/// hooked; what's around them is.)
fn settings_at_end(b: [f32; 4], clip: Option<[f32; 4]>) {
	use crate::settings_host::{LIST_ID, PAGE_ID, SIDEBAR_ID};
	if !crate::settings_host::wanted() {
		return;
	}
	let window = DRAWING.with(|d| d.get());
	let found = with_styles(|w, _| {
		let key = (window, w.revision, w.owned.len());
		let nodes = SETTINGS_NODES.with(|c| {
			let mut c = c.borrow_mut();
			if c.0 != key {
				let find = |id: &str| w.owned.nodes.iter().position(|n| n.id.as_deref() == Some(id));
				c.1 = find(PAGE_ID).map(|page| {
					// (not window-sized ones: other elements of the window
					// that size end too, before the settings paint)
					let whole = w.bounds.first().copied().flatten();
					let mut up = vec![page];
					let mut k = w.owned.nodes[page].parent();
					while let Some(p) = k {
						let b = w.bounds.get(p).copied().flatten();
						if b.is_none() || b == whole || b.is_some_and(|b| b[0] <= 0.0 && b[1] <= 0.0) {
							break;
						}
						up.push(p);
						k = w.owned.nodes[p].parent();
					}
					// (of the nodes with each id, the live one: the tree can keep a
					// stale copy beside it, with no box)
					let live = |id: &str| {
						w.owned
							.nodes
							.iter()
							.enumerate()
							.filter(|(i, n)| n.id.as_deref() == Some(id) && w.bounds.get(*i).copied().flatten().is_some())
							.map(|(i, _)| i)
							.next_back()
					};
					(page, up, live(SIDEBAR_ID), live(LIST_ID))
				});
				c.0 = key;
			}
			c.1.clone()
		})?;
		let (page, around, side, list) = nodes;
		let at = w.by_bounds.get(&b.map(|v| (v * 4.0).round() as i32))?;
		if !at.iter().any(|i| around.contains(i)) {
			return None;
		}
		let page_box = w.bounds.get(page).copied().flatten()?;
		let side_box = side.and_then(|s| w.bounds.get(s).copied().flatten());
		let list_box = list.and_then(|l| w.bounds.get(l).copied().flatten());
		Some((page_box, side_box, list_box))
	})
	.flatten();
	if let Some((page, side, list)) = found {
		crate::settings_host::draw_now(page, side, list, clip);
	}
}

thread_local! {
	/// nodes with `::before`/`::after` around an element that painted: drawn
	/// when an element holding them ends (a node no element paints has its
	/// boxes drawn then)
	static GENERATED_WAITING: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Node `i`'s element ended (painted in `b`): its `::before`/`::after`, and
/// those of nodes inside it that were waiting, go in now.
/// (They're clipped as the element was when it started: by what's around
/// it, as an absolutely placed box is, not by its own content's clip.)
fn generated_at_end(i: usize, b: Option<[f32; 4]>, clip: Option<[f32; 4]>) {
	let todo = with_styles(|w, _| {
		if w.generated.is_empty() || i >= w.owned.len() {
			return vec![];
		}
		GENERATED_WAITING.with(|q| {
			let mut q = q.borrow_mut();
			// (a node above with boxes: they go in once its own element, or
			// one around it, ends)
			let mut up = w.owned.nodes[i].parent();
			while let Some(k) = up {
				if w.generated.contains_key(&k) && !q.contains(&k) {
					q.push(k);
				}
				up = w.owned.nodes[k].parent();
			}
			let mut todo: Vec<(usize, [f32; 4], std::sync::Arc<[crate::generated::Generated]>)> = vec![];
			q.retain(|&k| {
				if k == i {
					return false;
				}
				if !inside(&w.owned, k, i) {
					return true;
				}
				if let (Some(g), Some(kb)) = (w.generated.get(&k), w.bounds.get(k).copied().flatten()) {
					todo.push((k, kb, std::sync::Arc::clone(g)));
				}
				false
			});
			// (its own last: over those inside it)
			if let (Some(g), Some(b)) = (w.generated.get(&i), b.or(w.bounds[i])) {
				todo.push((i, b, std::sync::Arc::clone(g)));
			}
			todo
		})
	})
	.unwrap_or_default();
	for (k, b, g) in todo {
		let p = crate::generated::prepare(k, b, &g);
		if !p.is_empty() {
			with_clip(clip, || crate::generated::paint(p));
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
		// (a node another element already painted as this frame is not this
		// one: an address and a box can both repeat, a popout's overlay
		// drawn at the end in the window root's old slot, as big as it)
		let i = match w.slot_idx.get(&slot).filter(|&&i| agrees(i) && !painted_before(i)) {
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
				// (nor one an element painted as earlier this frame: something
				// drawn on its own at the end (a popout's overlay, as big as
				// the window) isn't the window's root, which painted first; as
				// that, it took the window's background and covered it all)
				let painted = NODES_PAINTED.with(|d| d.borrow().clone());
				let free = |i: &&usize| !taken.contains(i) && !painted.contains(i);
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
				// (and of those, one not hidden: a row moved up into a hidden
				// row's old place is that row, not the hidden one)
				let shown = |i: usize| !w.over.get(i).copied().flatten().is_some_and(|o| o.gone);
				let pick = |c: Vec<usize>| {
					let c: Vec<usize> = if c.iter().any(|&i| shown(i)) {
						c.into_iter().filter(|&i| shown(i)).collect()
					} else {
						c
					};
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
					let c: Vec<usize> = if c.iter().any(|&i| shown(i)) {
						c.into_iter().filter(|&i| shown(i)).collect()
					} else {
						c
					};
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
				let mut chain = vec![];
				let mut at = i;
				for _ in 0..4 {
					let Some(pi) = w.owned.nodes[at].parent() else { break };
					let pn = &w.owned.nodes[pi];
					chain.push(format!(
						"{}#{}{:?}",
						pn.tag,
						pn.id.clone().unwrap_or_default(),
						w.bounds[pi].map(|b| [b[0] as i32, b[1] as i32])
					));
					at = pi;
				}
				let kids: Vec<String> = w.owned.nodes[i]
					.children()
					.iter()
					.map(|&c| format!("{}#{}", w.owned.nodes[c].tag, w.owned.nodes[c].id.clone().unwrap_or_default()))
					.collect();
				let own_display = w.styles[i].as_ref().and_then(|st| st.get(P::Display).cloned());
				let pg = n.parent().and_then(|p| w.over[p]).map(|o| o.gone);
				format!(
					"{}.{} {:?} kids[{}] < {} display={own_display:?} parent_gone={pg:?} idx={i}",
					n.tag,
					n.classes.join("."),
					w.bounds[i].map(|b| b.map(|v| v as i32)),
					kids.join(","),
					chain.join(" < ")
				)
			})
		})
		.flatten()
		.unwrap_or_else(|| "-".into());
		if (r.is_some() || kept.is_some()) && std::env::var_os("BD_CSS_TRACE_MISSES").is_some() {
			// (only misses)
		} else if let Ok(mut l) = PAINTS.try_lock() {
			l.push(format!(
				"{slot:#x} {hint:?} at {:?} -> {} {d}{}{}",
				at.map(|b| b.map(|v| v as i32)),
				if r.is_some() { "FOUND" } else { "missing" },
				if r.as_ref().is_some_and(|x| x.1.hidden) { " HIDDEN" } else { "" },
				if kept.is_some_and(|k| k.hidden) { " kept-hidden" } else { "" }
			));
			if l.len() > 40 {
				l.remove(0);
			}
			betterdiscord::status::set("css.paints", true, l.join(" | "));
		}
	}
	STARTS.fetch_add(1, Ordering::Relaxed);
	FRAME_COUNTS.with(|c| c.set((c.get().0 + 1, c.get().1 + r.is_some() as u32)));
	// (not in this frame's tree: what an element of its kind at its box was.
	// Not for a box several elements here share: the box doesn't say which
	// one this is. A popout's overlay, as big as the window, took the
	// window's background that way and covered everything under it)
	// (nor when the element of this box here already painted this frame:
	// this one, painted after it, is something else, drawn over it)
	let box_taken = at.is_some_and(|b| {
		with_styles(|w, _| {
			w.by_bounds
				.get(&b.map(|v| (v * 4.0).round() as i32))
				.is_some_and(|v| v.len() > 1 || v.iter().any(|i| NODES_PAINTED.with(|d| d.borrow().contains(i))))
		})
		.unwrap_or(false)
	});
	if r.is_none()
		&& !view
		&& let Some(b) = at
		&& !box_taken
		&& let Some(o) = fullest_of_box(b, hint, None)
	{
		FOUND.fetch_add(1, Ordering::Relaxed);
		p.o = o;
		p.bounds = at;
		p.bg_pending = false;
		return;
	}
	if r.is_none()
		&& !box_taken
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
		NODES_PAINTED.with(|d| d.borrow_mut().insert(i));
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
	let set = TRACE_RECT.try_lock().ok().and_then(|r| *r);
	let r = set.as_ref().unwrap_or_else(|| {
		R.get_or_init(|| {
			std::env::var("BD_CSS_TRACE_RECT")
				.ok()
				.and_then(|v| {
					let p: Vec<f32> = v.split(',').filter_map(|x| x.parse().ok()).collect();
					(p.len() == 4).then(|| [p[0], p[1], p[2], p[3]])
				})
				.unwrap_or([0.0, 340.0, 380.0, 140.0])
		})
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

/// `BD_CSS_TRACE` (or the inspector's `css.trace`): per-frame diagnostics
/// in the Runtime tab
fn trace() -> bool {
	static ENV: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
	TRACE_ON.load(Ordering::Relaxed) || *ENV.get_or_init(|| std::env::var_os("BD_CSS_TRACE").is_some())
}
static TRACE_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// the trace rect set at runtime (`css.trace`), over `BD_CSS_TRACE_RECT`
static TRACE_RECT: Mutex<Option<[f32; 4]>> = Mutex::new(None);

/// Turn tracing on/off while running, optionally limited to `rect`
/// (logical px). The trace logs are cleared.
pub fn set_trace(on: bool, rect: Option<[f32; 4]>) {
	if let Ok(mut r) = TRACE_RECT.lock() {
		*r = rect;
	}
	for l in [&EVENTS, &REFUSED, &BOXLOG] {
		if let Ok(mut l) = l.lock() {
			l.clear();
		}
	}
	TRACE_ON.store(on, Ordering::Relaxed);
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
	let m = g.get_or_insert_default();
	let known = m.get(&key);
	match (found, known) {
		// (what it looks like only: whether it is hidden comes from what it is
		// found as, never from memory)
		(None, Some((_, ko))) => Some(Overrides {
			hidden: false,
			gone: false,
			..*ko
		}),
		(None, None) => None,
		(Some((classes, stale, o)), known) => {
			if let Some((kc, ko)) = known
				&& !classes.is_empty()
				&& ((kc.len() > classes.len() && classes.iter().all(|c| kc.contains(c)))
					// (a node kept from an earlier frame, while this element was
					// found as another lately: that one)
					|| (stale && kc.as_slice() != classes))
			{
				return Some(Overrides {
					hidden: o.hidden,
					gone: o.gone,
					..*ko
				});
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
		let m = g.get_or_insert_default();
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
				style_painted: false,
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
pub fn hsla(c: Rgba) -> [f32; 4] {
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
		// (at prepaint the caller knows whose it is)
		let own = AT_PREPAINT.with(|c| c.get())
			|| AT_STYLE_PAINT.with(|c| c.get())
			|| s.last()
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
		// (the box's look comes with its background: its corners too)
		let o = Overrides {
			background: s[at].o.background,
			opacity: s[at].o.opacity,
			radius: s[at].o.radius.or(s[top].o.radius),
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
	// hidden: GPUI's `visibility` = Hidden (it then draws neither the element
	// nor anything inside it)
	if o.hidden {
		// (not at prepaint: GPUI would skip prepainting what's inside; it
		// goes in when the element paints)
		if AT_PREPAINT.with(|c| c.get()) {
			return;
		}
		let voff = STYLE_VISIBILITY_OFF.load(Ordering::Relaxed);
		let mut cur = [0u8; 1];
		if voff != usize::MAX && hook::safe_read(out + voff, &mut cur) && cur[0] <= 1 {
			unsafe { *((out + voff) as *mut u8) = 1 };
			HIDDEN_WRITES.fetch_add(1, Ordering::Relaxed);
		}
		return;
	}
	write_look(out, &o);
}

/// A `::before`/`::after` box's CSS into the `Style` its div computed.
pub fn write_generated(out: usize, o: &Overrides) {
	write_look(out, o);
	if let Some(l) = &o.layout {
		write_lengths(out, l);
	}
}

/// Corners and background from `o` into the GPUI `Style` at `out`.
fn write_look(out: usize, o: &Overrides) {
	// corners: GPUI's `Corners<AbsoluteLength>`, each (Pixels tag 0, px)
	if let Some(r) = o.radius {
		let roff = STYLE_RADIUS_OFF.load(Ordering::Relaxed);
		if roff != usize::MAX {
			let mut c = [0u8; 32];
			for k in 0..4 {
				c[k * 8..k * 8 + 4].copy_from_slice(&0u32.to_le_bytes());
				c[k * 8 + 4..k * 8 + 8].copy_from_slice(&r[k].to_le_bytes());
			}
			unsafe { std::ptr::copy_nonoverlapping(c.as_ptr(), (out + roff) as *mut u8, 32) };
			let n = RADIUS_WRITES.fetch_add(1, Ordering::Relaxed);
			if n % 5 == 0 {
				betterdiscord::status::set("css.radius_writes", true, format!("{} writes, last {r:?} at +{roff:#x}", n + 1));
			}
		}
	}
	// borders: widths as `Edges<AbsoluteLength>` (each Pixels tag 0, px),
	// the colour as `Option<Hsla>` (tag 1); each only over what GPUI keeps
	// there (a tag it uses)
	let (bw_off, bc_off) = (STYLE_BORDER_W_OFF.load(Ordering::Relaxed), STYLE_BORDER_C_OFF.load(Ordering::Relaxed));
	if let Some(w) = o.border_width
		&& bw_off != usize::MAX
	{
		let mut cur = [0u8; 32];
		if hook::safe_read(out + bw_off, &mut cur) && (0..4).all(|k| u32::from_le_bytes(cur[k * 8..k * 8 + 4].try_into().unwrap()) <= 1) {
			let mut v = [0u8; 32];
			for k in 0..4 {
				v[k * 8 + 4..k * 8 + 8].copy_from_slice(&w[k].to_le_bytes());
			}
			unsafe { std::ptr::copy_nonoverlapping(v.as_ptr(), (out + bw_off) as *mut u8, 32) };
		}
	}
	if let Some(c) = o.border_color
		&& bc_off != usize::MAX
	{
		let mut cur = [0u8; 4];
		if hook::safe_read(out + bc_off, &mut cur) && u32::from_le_bytes(cur) <= 1 {
			let mut v = [0u8; 20];
			v[0..4].copy_from_slice(&1u32.to_le_bytes());
			for k in 0..4 {
				v[4 + k * 4..8 + k * 4].copy_from_slice(&c[k].to_le_bytes());
			}
			unsafe { std::ptr::copy_nonoverlapping(v.as_ptr(), (out + bc_off) as *mut u8, 20) };
		}
	}
	let off = STYLE_BG_OFF.load(Ordering::Relaxed);
	if off == usize::MAX {
		return;
	}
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

/// Where a `Style` keeps `visibility` (Visible 0, Hidden 1), `display`
/// (Block 0, Flex 1, Grid 2, None 3) and `position` (Relative 0, Absolute 1)
/// (`usize::MAX`: not known)
static STYLE_VISIBILITY_OFF: AtomicUsize = AtomicUsize::new(usize::MAX);
static STYLE_DISPLAY_OFF: AtomicUsize = AtomicUsize::new(usize::MAX);
static STYLE_POSITION_OFF: AtomicUsize = AtomicUsize::new(usize::MAX);

/// Where `Style` keeps `display` and `position`, read off its code (see
/// `gpuitree::display_field`, `gpuitree::position_field`).
pub fn set_layout_offsets(display: usize, position: usize) {
	STYLE_DISPLAY_OFF.store(display, Ordering::Relaxed);
	STYLE_POSITION_OFF.store(position, Ordering::Relaxed);
	betterdiscord::status::set(
		"css.layout_fields",
		true,
		format!("display: none leaves layout as position: absolute (Style display at +{display:#x}, position at +{position:#x})"),
	);
}

/// From the code testing them after a style is computed (see
/// `gpuitree::style_flag_offsets`): the offset most call sites compare with
/// 1 / with 3.
pub fn set_style_flag_offsets(found: Vec<((usize, u32), u32)>) {
	let best = |k: u32| {
		found
			.iter()
			.filter(|((_, c), _)| *c == k)
			.max_by_key(|(_, n)| *n)
			.map(|((o, _), n)| (*o, *n))
	};
	let summary: Vec<String> = found.iter().take(12).map(|((o, c), n)| format!("+{o:#x}=={c} ×{n}")).collect();
	betterdiscord::status::set("css.style_flags", true, format!("byte tests after compute_style: {}", summary.join(", ")));
	if let Some((o, n)) = best(1)
		&& n >= 2
	{
		STYLE_VISIBILITY_OFF.store(o, Ordering::Relaxed);
		betterdiscord::status::set(
			"css.hide",
			true,
			format!("display: none / visibility: hidden go onto elements (Style visibility at +{o:#x})"),
		);
	}
}

/// Something on the paint stack is hidden (`display: none`, `visibility:
/// hidden`): the primitive being inserted, whose content mask is at `mask`,
/// is clipped to nothing (text and images have no style of their own to say
/// so). True if it was.
fn clip_away_if_hidden(mask: usize) -> bool {
	let hidden = STACK.with(|s| {
		let Ok(mut s) = s.try_borrow_mut() else { return false };
		let n = s.len();
		resolve_stack(&mut s, n);
		s.iter().any(|p| p.o.hidden)
	});
	if hidden {
		unsafe { std::ptr::write_bytes(mask as *mut u8, 0, 16) };
		CLIPPED_AWAY.fetch_add(1, Ordering::Relaxed);
	}
	hidden
}
static CLIPPED_AWAY: AtomicU64 = AtomicU64::new(0);

/// Per window: the layout signatures of what `display: none` takes out of
/// layout (the outermost node of each hidden subtree; see
/// `gpuitree::layout_sig`)
/// (with the sheet generation they were found under: kept, and added to,
/// while that sheet stays, so what scrolls out of a list and back in is
/// known before it is indexed again)
static GONE: Mutex<Option<HashMap<usize, (HashSet<u64>, HashSet<u64>, u64)>>> = Mutex::new(None);
static LAYOUT_HIDDEN: AtomicU64 = AtomicU64::new(0);

/// A stylesheet is in use (layout nodes get signatures).
pub fn has_sheet() -> bool {
	ENGINE.try_lock().map(|e| e.is_some()).unwrap_or(true)
}

/// The layout node being created, with signature `sig`, is one `display:
/// none` hides.
/// `own`: the id of the element laying it out (in `desc`; for a bare layout
/// box, an element around it, hidden or not).
pub fn layout_hidden(window: usize, sig: u64, desc: &[u64], own: Option<u64>) -> bool {
	static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
	if *OFF.get_or_init(|| std::env::var_os("BD_NO_LAYOUT_HIDE").is_some()) || STYLE_POSITION_OFF.load(Ordering::Relaxed) == usize::MAX {
		return false;
	}
	let Ok(g) = GONE.try_lock() else { return false };
	// (and everything id'd in it is hidden too: a signature the tree tied to
	// the wrong layout node can't take visible things with it. The element
	// laying it out may be one around a bare box: then what's in the box)
	g.as_ref().and_then(|m| m.get(&window)).is_some_and(|(sigs, gone_ids, _)| {
		// (texts tell nodes apart; only ids say what's hidden)
		let inside: Vec<&u64> = desc.iter().filter(|&&d| Some(d) != own && d & crate::gpuitree::TEXT_MARK == 0).collect();
		sigs.contains(&sig) && inside.iter().all(|d| gone_ids.contains(d)) && (!inside.is_empty() || own.is_some_and(|o| gone_ids.contains(&o)))
	})
}

/// Take the node about to be laid out from the `Style` at `style` out of
/// flow: `position: absolute` (it keeps no room, no gap, and is still laid
/// out, so text in it is measured; GPUI prepaints it whatever its display,
/// and a `display: none` Taffy skips leaves text unmeasured, which panics).
/// Checked: the bytes there are a `Position`, a `Display` and a
/// `Visibility`.
pub fn take_out_of_flow(style: usize) {
	let (poff, doff, voff) = (
		STYLE_POSITION_OFF.load(Ordering::Relaxed),
		STYLE_DISPLAY_OFF.load(Ordering::Relaxed),
		STYLE_VISIBILITY_OFF.load(Ordering::Relaxed),
	);
	if poff == usize::MAX || doff == usize::MAX || voff == usize::MAX || style < 0x1_0000_0000 {
		return;
	}
	let (mut p, mut d, mut v) = ([0u8; 1], [0u8; 1], [0u8; 1]);
	if hook::safe_read(style + poff, &mut p)
		&& hook::safe_read(style + doff, &mut d)
		&& hook::safe_read(style + voff, &mut v)
		&& p[0] <= 1
		&& d[0] <= 3
		&& v[0] <= 1
	{
		unsafe { *((style + poff) as *mut u8) = 1 };
		LAYOUT_HIDDEN.fetch_add(1, Ordering::Relaxed);
	}
}

/// Every window lays everything out again: now, or (asked again within half
/// a second) once that half second is over.
///
/// `sheet`: the stylesheet changed. Only then is each window resized by a
/// point and back (Phoenix keeps rendered components and list rows until
/// their size changes); that moves everything on screen for a moment, so
/// what changes while the app is used (texts and boxes seen for the first
/// time) gets a full frame instead (GPUI's refresh).
fn relayout_soon(sheet: bool) {
	static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
	static WAITING: AtomicBool = AtomicBool::new(false);
	static SHEET: AtomicBool = AtomicBool::new(false);
	const GAP: std::time::Duration = std::time::Duration::from_millis(500);
	if sheet {
		SHEET.store(true, Ordering::Relaxed);
	}
	let Ok(mut l) = LAST.lock() else { return };
	let wait = l.map(|t| GAP.saturating_sub(t.elapsed())).unwrap_or_default();
	if wait.is_zero() {
		*l = Some(std::time::Instant::now());
		if SHEET.swap(false, Ordering::Relaxed) {
			crate::platform::get().nudge_window_sizes();
		} else {
			crate::gpuitree::nudge_redraw();
		}
	} else if !WAITING.swap(true, Ordering::Relaxed) {
		std::thread::spawn(move || {
			std::thread::sleep(wait);
			WAITING.store(false, Ordering::Relaxed);
			relayout_soon(false);
		});
	}
}

/// After indexing: the layout signatures of what `display: none` takes out
/// of layout (the outermost node of each hidden subtree).
fn index_gone(window: usize, w: &mut WinStyles, engine: &StyleEngine) {
	let n = w.owned.len();
	let mut set = HashSet::default();
	let mut gone_ids = HashSet::default();
	let mut unsigned = 0;
	let mut boxes: HashMap<u64, LayoutBox> = HashMap::default();
	let mut by_own: HashMap<u64, LayoutBox> = HashMap::default();
	let mut own_dup: HashSet<u64> = HashSet::default();
	let mut own_seen: HashSet<u64> = HashSet::default();
	let (mut styled, mut unsigned_styled) = (0, 0);
	// text → its font; every text counts, styled or not, and a text drawn
	// with different fonts (or styled in one place, not in another) gets
	// none: texts are told apart only by what they say
	let mut seen: HashMap<u64, Option<Option<FontSet>>> = HashMap::default();
	let mut element_fonts: HashMap<u64, Option<FontSet>> = HashMap::default();
	for i in 0..n {
		let o = w.resolve(engine, i);
		if let Some(&a) = w.anchors.get(i)
			&& a != 0
		{
			element_fonts.insert(a, o.font);
		}
		if let Some(Some(h)) = w.texts.get(i) {
			// (copies merge: what one sets and the other doesn't, the other
			// takes. Phoenix lays some texts out twice (to measure them, or a
			// list row kept outside its list), the copies aren't always both
			// in the tree, and the one outside misses rules set on the list:
			// telling those apart switched the text's font on and off, each
			// time relaying the window out)
			let e = seen.entry(*h).or_insert(Some(o.font));
			match (*e, o.font) {
				(Some(None), Some(_)) => *e = Some(o.font),
				(Some(Some(_)), None) | (None, _) => {}
				(Some(a), b) if a != b => *e = a.zip(b).and_then(|(a, b)| a.merge(b)).map(Some),
				_ => {}
			}
		}
		if let Some(b) = o.layout {
			styled += 1;
			match w.sigs.get(i).copied().unwrap_or(0) {
				0 => unsigned_styled += 1,
				sig => {
					boxes.insert(sig, b);
				}
			}
		}
		// (and by its own id: a signature changes with what's in the node,
		// a panel whose texts change (a voice panel's, as people speak) or
		// that shows buttons on hover; each new one laid it out once without
		// its box, and it jumped. Only an id no other element here has)
		if w.owned.nodes[i].id.is_some()
			&& let Some(p) = w.owned.nodes[i].attr("gpui-path")
		{
			let k = own_key(crate::gpuitree::hash_str(p));
			if !own_seen.insert(k) {
				own_dup.insert(k);
			}
			if let Some(b) = o.layout {
				by_own.insert(k, b);
			}
		}
		if !o.gone {
			continue;
		}
		if let Some(p) = w.owned.nodes[i].attr("gpui-path") {
			gone_ids.insert(crate::gpuitree::hash_str(p));
		}
		let parent_gone = w.owned.nodes[i].parent().is_some_and(|p| w.over[p].is_some_and(|po| po.gone));
		if parent_gone {
			continue;
		}
		match w.sigs.get(i).copied().unwrap_or(0) {
			0 => unsigned += 1,
			s => {
				set.insert(s);
			}
		}
	}
	own_seen.retain(|k| !own_dup.contains(k));
	boxes.extend(by_own.into_iter().filter(|(k, _)| own_seen.contains(k)));
	betterdiscord::status::set(
		"css.layout_hide",
		true,
		format!(
			"out of layout: {} subtrees ({} hidden ones have no id'd element to know their layout by); layout nodes hidden so far {}; lengths set on {} elements ({} layout nodes, {} unknown), written {}",
			set.len(),
			unsigned,
			LAYOUT_HIDDEN.load(Ordering::Relaxed),
			styled,
			boxes.len(),
			unsigned_styled,
			LENGTH_WRITES.load(Ordering::Relaxed)
		),
	);
	if let Ok(mut g) = GONE.lock() {
		// (others than were laid out without their room: lay everything out
		// again, components Phoenix keeps too (they keep their layout, and
		// their look, until their size changes); at most twice a second)
		// (kept while the sheet stays, for what isn't in this tree now: rows
		// scrolled out of a list; what is here is replaced by what it is now,
		// so a node no longer hidden (a :hover rule ended) comes back)
		let present: HashSet<u64> = w.sigs.iter().copied().filter(|&s| s != 0).collect();
		let texts: HashSet<u64> = w.texts.iter().flatten().copied().collect();
		let m = g.get_or_insert_default();
		let changed = match m.get_mut(&window) {
			Some((s, ids, sheet)) if *sheet == w.generation && s.len() < 4096 => {
				let before = s.len();
				s.retain(|x| !present.contains(x) || set.contains(x));
				let removed = s.len() != before;
				let added = set.iter().any(|x| !s.contains(x));
				s.extend(set);
				ids.extend(gone_ids);
				added || removed
			}
			old => {
				let changed = old.is_none_or(|(s, _, _)| *s != set);
				m.insert(window, (set, gone_ids, w.generation));
				changed
			}
		};
		// (per anchor too, for texts new next frame)
		let mut anchors: HashMap<u64, Option<Option<FontSet>>> = HashMap::default();
		for (&h, &v) in &seen {
			if let Some(a) = crate::gpuitree::text_anchor_of(h) {
				let e = anchors.entry(a).or_insert(v);
				if *e != v {
					*e = None;
				}
			}
		}
		// (under 0, the font most texts here have: for a text with nothing
		// known around it, a popup just shown)
		{
			let mut count: Vec<(Option<FontSet>, usize)> = vec![];
			for v in seen.values().flatten() {
				let f = v.map(FontSet::shape);
				match count.iter_mut().find(|(g, _)| *g == f) {
					Some((_, n)) => *n += 1,
					None => count.push((f, 1)),
				}
			}
			if let Some((f, _)) = count.into_iter().max_by_key(|(_, n)| *n) {
				element_fonts.insert(0, f);
			}
		}
		let fonts: HashMap<u64, Option<FontSet>> = seen
			.into_iter()
			.filter_map(|(h, v)| match v {
				Some(None) => None,
				Some(Some(f)) => Some((h, Some(f))),
				None => Some((h, None)),
			})
			.collect();
		let fonts_changed = FONTS.lock().is_ok_and(|mut l| {
			let m = l.get_or_insert_default();
			// (a text new here was laid out in its anchor's font: a change
			// only if that isn't its own. Only what takes room counts: a
			// colour (a :hover rule's) is drawn by the next frame as it is,
			// and relaying the window out for it made the app jump)
			let shape = |f: &Option<FontSet>| f.map(FontSet::shape);
			let changed = m.get(&window).is_none_or(|(f, sheet)| {
				*sheet != w.generation
					|| fonts.iter().any(|(k, v)| match f.get(k) {
						Some(old) => shape(old) != shape(v),
						None => shape(&crate::gpuitree::laid_out_font(*k)) != shape(v),
					})
			});
			match m.get_mut(&window) {
				Some((f, sheet)) if *sheet == w.generation && f.len() < 8192 => {
					f.retain(|k, _| !texts.contains(k) || fonts.contains_key(k));
					f.extend(fonts)
				}
				_ => {
					m.insert(window, (fonts, w.generation));
				}
			}
			changed
		});
		if let Ok(mut l) = ELEMENT_FONTS.lock() {
			let m = l.get_or_insert_default();
			match m.get_mut(&window) {
				Some((a, sheet)) if *sheet == w.generation && a.len() < 8192 => a.extend(element_fonts),
				_ => {
					m.insert(window, (element_fonts, w.generation));
				}
			}
		}
		if let Ok(mut l) = ANCHOR_FONTS.lock() {
			let m = l.get_or_insert_default();
			match m.get_mut(&window) {
				Some((a, sheet)) if *sheet == w.generation && a.len() < 8192 => a.extend(anchors),
				_ => {
					m.insert(window, (anchors, w.generation));
				}
			}
		}
		// (by place too, for an element laid out with a signature not seen
		// before)
		let applied = PLACE_APPLIED.lock().map(|a| a.clone()).unwrap_or_default();
		if let Ok(mut l) = BOX_PLACES.lock() {
			let m = l.get_or_insert_default();
			let e = m.entry(window).or_insert_with(|| (HashMap::default(), HashSet::default(), w.generation));
			if e.2 != w.generation || e.0.len() > 4096 {
				*e = (HashMap::default(), HashSet::default(), w.generation);
			}
			for &sig in &present {
				if let Some(p) = crate::gpuitree::place_of_sig(sig) {
					match boxes.get(&sig) {
						Some(b) => e.0.insert(p, *b),
						None => e.0.remove(&p),
					};
				}
			}
			e.1 = present.clone();
		}
		let boxes_changed = LAYOUT_BOXES.lock().is_ok_and(|mut l| {
			let m = l.get_or_insert_default();
			match m.get_mut(&window) {
				Some((b, sheet)) if *sheet == w.generation && b.len() < 4096 => {
					let before = b.len();
					b.retain(|k, _| !(present.contains(k) || own_seen.contains(k)) || boxes.contains_key(k));
					let removed = b.len() != before;
					let added = boxes.iter().any(|(k, v)| b.get(k) != Some(v) && applied.get(k) != Some(v));
					b.extend(boxes);
					added || removed
				}
				old => {
					let changed = old.is_none_or(|(b, _)| *b != boxes);
					m.insert(window, (boxes, w.generation));
					changed
				}
			}
		});
		// (not for the pointer: its changes redraw, see `pointer_event`; a
		// window resize at every hover would make the app jitter)
		if (changed || boxes_changed || fonts_changed) && !POINTER_RESTYLE.load(Ordering::Relaxed) {
			// (the first indexing under a new sheet: a resize, once)
			static RESIZED_FOR: AtomicU64 = AtomicU64::new(0);
			let sheet = RESIZED_FOR.swap(w.generation, Ordering::Relaxed) != w.generation;
			// (what asked for it, counted: a relayout every few frames is
			// what makes the app flash)
			static WHY: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
			for (k, on) in [changed, boxes_changed, fonts_changed, sheet].into_iter().enumerate() {
				if on {
					WHY[k].fetch_add(1, Ordering::Relaxed);
				}
			}
			let n = |k: usize| WHY[k].load(Ordering::Relaxed);
			betterdiscord::status::set(
				"css.relayout",
				true,
				format!(
					"relayouts asked for: out of layout {}, boxes {}, fonts {} (sheet changes {})",
					n(0),
					n(1),
					n(2),
					n(3)
				),
			);
			relayout_soon(sheet);
		}
	}
}

/// Per window: text (hashed) → its CSS font (kept while the sheet stays)
#[allow(clippy::type_complexity)]
static FONTS: Mutex<Option<HashMap<usize, (HashMap<u64, Option<FontSet>>, u64)>>> = Mutex::new(None);

/// Per window: text anchor (`gpuitree::text_anchor`) → the font of every
/// text seen under it (None: they differ), for texts not seen before
#[allow(clippy::type_complexity)]
static ANCHOR_FONTS: Mutex<Option<HashMap<usize, (HashMap<u64, Option<Option<FontSet>>>, u64)>>> = Mutex::new(None);

/// The CSS font of a text about to be laid out in `window`, its anchors
/// (`gpuitree::text_anchors`) nearest first. A text not seen before (a
/// clock ticking, a tooltip just shown) takes the font of the nearest
/// anchor known: laid out right the first time, no relayout for it.
pub fn text_font(window: usize, text: u64, anchors: &[u64]) -> Option<FontSet> {
	{
		let g = FONTS.try_lock().ok()?;
		if let Some(f) = g.as_ref()?.get(&window)?.0.get(&text) {
			return *f;
		}
	}
	anchors.iter().find_map(|&a| anchor_font(window, a)).unwrap_or_else(|| {
		let g = ELEMENT_FONTS.try_lock().ok()?;
		g.as_ref()?.get(&window)?.0.get(&0).copied().flatten()
	})
}

/// Per window: anchor → the font of the element that is it (inherited
/// included): what a text new under it gets when its texts don't agree
#[allow(clippy::type_complexity)]
static ELEMENT_FONTS: Mutex<Option<HashMap<usize, (HashMap<u64, Option<FontSet>>, u64)>>> = Mutex::new(None);

/// The font for a text not seen before under `anchor`: the one every text
/// seen there has, else the anchor element's own (inherited included: a
/// page just opened, its texts all new). None: nothing known there (an
/// element new this frame too: a tooltip, a popup).
fn anchor_font(window: usize, anchor: u64) -> Option<Option<FontSet>> {
	if anchor == 0 {
		return None;
	}
	let agreed = {
		let g = ANCHOR_FONTS.try_lock().ok()?;
		g.as_ref().and_then(|m| m.get(&window)).and_then(|(m, _)| m.get(&anchor).copied())
	};
	if let Some(Some(f)) = agreed {
		return Some(f);
	}
	let own = {
		let g = ELEMENT_FONTS.try_lock().ok()?;
		g.as_ref().and_then(|m| m.get(&window)).and_then(|(m, _)| m.get(&anchor).copied())
	};
	// (texts there that differ, and no element: none)
	own.or(agreed.map(|_| None))
}

/// Per window: layout signature → the lengths rules set on that node (kept
/// while the sheet stays, as [`GONE`])
#[allow(clippy::type_complexity)]
static LAYOUT_BOXES: Mutex<Option<HashMap<usize, (HashMap<u64, LayoutBox>, u64)>>> = Mutex::new(None);
static LENGTH_FIELDS: std::sync::OnceLock<crate::gpuitree::LayoutFields> = std::sync::OnceLock::new();
static LENGTH_WRITES: AtomicU64 = AtomicU64::new(0);

static FLEX_FIELDS: std::sync::OnceLock<crate::gpuitree::FlexFields> = std::sync::OnceLock::new();

/// Where `Style` keeps its flex settings (see `gpuitree::flex_fields`).
pub fn set_flex_fields(f: crate::gpuitree::FlexFields) {
	let _ = FLEX_FIELDS.set(f);
	betterdiscord::status::set(
		"css.flex",
		true,
		format!(
			"flex-direction, align-*, justify-content, flex-grow/shrink go into layout (Style direction at +{:#x}, alignments +{:#x}..+{:#x}, grow +{:#x}, shrink +{:#x})",
			f.direction, f.align[0], f.align[3], f.grow, f.shrink
		),
	);
}

/// Where `Style` keeps its lengths (see `gpuitree::layout_fields`).
pub fn set_length_fields(f: crate::gpuitree::LayoutFields) {
	let _ = LENGTH_FIELDS.set(f);
	betterdiscord::status::set(
		"css.lengths",
		true,
		format!(
			"sizes, margins, padding, gaps go into layout (Style size at +{:#x}, margin +{:#x}, padding +{:#x}, gap +{:#x})",
			f.size[0], f.margin[0], f.padding[0], f.gap[0]
		),
	);
}

/// Per window: element place (`gpuitree::place_key`) → the lengths rules
/// set on the node there; the signatures last laid out (kept while the
/// sheet stays)
#[allow(clippy::type_complexity)]
static BOX_PLACES: Mutex<Option<HashMap<usize, (HashMap<u64, LayoutBox>, HashSet<u64>, u64)>>> = Mutex::new(None);

/// For a node whose signature `sig` wasn't laid out last frame: the lengths
/// rules set on the node in its place then. (A box's signature counts what
/// is inside it: the column around a list changed it each time a row showed
/// a button on hover, and laid out without its padding for a frame, jumped.)
pub fn layout_box_at(window: usize, sig: u64, place: u64) -> Option<LayoutBox> {
	LENGTH_FIELDS.get()?;
	let g = BOX_PLACES.try_lock().ok()?;
	let (m, seen, _) = g.as_ref()?.get(&window)?;
	if seen.contains(&sig) {
		return None;
	}
	let b = m.get(&place).copied()?;
	if let Ok(mut a) = PLACE_APPLIED.try_lock() {
		if a.len() > 4096 {
			a.clear();
		}
		a.insert(sig, b);
	}
	Some(b)
}

/// Signature → the box `layout_box_at` laid its node out with: what it
/// has, so no relayout for it (only for those: a node laid out before its
/// box was known, in a view Phoenix keeps, has none until relaid out)
static PLACE_APPLIED: std::sync::LazyLock<Mutex<HashMap<u64, LayoutBox>>> = std::sync::LazyLock::new(|| Mutex::new(HashMap::default()));

/// The key [`layout_box`] knows an element's box by through its own id
/// (`own`: its id path hashed), apart from signatures.
pub fn own_key(own: u64) -> u64 {
	own ^ 0x6f77_6e5f_6964_0001
}

/// The lengths rules set on the layout node with signature `sig` (or with
/// [`own_key`] `sig`).
pub fn layout_box(window: usize, sig: u64) -> Option<LayoutBox> {
	LENGTH_FIELDS.get()?;
	let g = LAYOUT_BOXES.try_lock().ok()?;
	g.as_ref()?.get(&window)?.0.get(&sig).copied()
}

/// Write `b` into the `Style` at `style` (each length checked: its tag is
/// one GPUI uses there).
pub fn write_lengths(style: usize, b: &LayoutBox) {
	let Some(f) = LENGTH_FIELDS.get() else { return };
	if style < 0x1_0000_0000 {
		return;
	}
	let put = |off: usize, l: Option<Len>, auto_ok: bool| {
		let Some(l) = l else { return };
		let mut tag = [0u8; 4];
		if !hook::safe_read(style + off, &mut tag) {
			return;
		}
		let t = u32::from_le_bytes(tag);
		if !(t <= 2 || (auto_ok && t == u32::MAX)) {
			return;
		}
		let (nt, v) = match l {
			Len::Px(v) => (0u32, v),
			Len::Frac(v) => (2, v),
			Len::Auto if auto_ok => (u32::MAX, 0.0),
			Len::Auto => return,
		};
		unsafe {
			*((style + off) as *mut u32) = nt;
			*((style + off + 4) as *mut f32) = v;
		}
	};
	for k in 0..2 {
		put(f.size[k], b.size[k], true);
		put(f.min[k], b.min[k], true);
		put(f.max[k], b.max[k], true);
		put(f.gap[k], b.gap[k], false);
	}
	for k in 0..4 {
		put(f.margin[k], b.margin[k], true);
		put(f.padding[k], b.padding[k], false);
	}
	if let Some(fl) = FLEX_FIELDS.get() {
		// (each byte checked: one of the values GPUI keeps there)
		let byte = |off: usize, v: Option<u8>, max: u8, none_ok: bool| {
			let Some(v) = v else { return };
			let mut cur = [0u8; 1];
			if hook::safe_read(style + off, &mut cur) && (cur[0] <= max || (none_ok && cur[0] == 0xff)) && (v <= max || (none_ok && v == 0xff)) {
				unsafe { *((style + off) as *mut u8) = v };
			}
		};
		byte(fl.direction, b.direction, 3, false);
		let doff = STYLE_DISPLAY_OFF.load(Ordering::Relaxed);
		if doff != usize::MAX {
			byte(doff, b.display, 2, false);
		}
		byte(fl.align[0], b.align[0], 6, true);
		byte(fl.align[1], b.align[1], 6, true);
		byte(fl.align[2], b.align[2], 8, true);
		byte(fl.align[3], b.align[3], 8, true);
		let float = |off: usize, v: Option<f32>| {
			let Some(v) = v else { return };
			let mut cur = [0u8; 4];
			if hook::safe_read(style + off, &mut cur) && f32::from_le_bytes(cur).is_finite() {
				unsafe { *((style + off) as *mut f32) = v };
			}
		};
		float(fl.grow, b.grow);
		float(fl.shrink, b.shrink);
	}
	LENGTH_WRITES.fetch_add(1, Ordering::Relaxed);
}

/// Phoenix's own style in the `Style` at `style`, as CSS (property, value),
/// for the inspector: what the fields BD knows hold (read only).
pub fn describe_style(style: usize) -> Vec<(String, String)> {
	let mut b = vec![0u8; 0x300];
	if style < 0x1_0000_0000 || !hook::safe_read(style, &mut b) {
		return vec![];
	}
	let u8_at = |o: usize| b.get(o).copied();
	let u32_at = |o: usize| b.get(o..o + 4).map(|x| u32::from_le_bytes(x.try_into().unwrap()));
	let f32_at = |o: usize| b.get(o..o + 4).map(|x| f32::from_le_bytes(x.try_into().unwrap()));
	let num = |v: f32| {
		let s = format!("{v:.2}");
		s.trim_end_matches('0').trim_end_matches('.').to_owned()
	};
	// a length: tag Pixels 0, Rems 1, Fraction 2, Auto -1
	let len = |o: usize| -> Option<String> {
		let (t, v) = (u32_at(o)?, f32_at(o + 4)?);
		Some(match t {
			0 => format!("{}px", num(v)),
			1 => format!("{}rem", num(v)),
			2 => format!("{}%", num(v * 100.0)),
			u32::MAX => "auto".into(),
			_ => return None,
		})
	};
	let mut out: Vec<(String, String)> = vec![];
	let mut put = |k: &str, v: Option<String>| {
		if let Some(v) = v {
			out.push((k.to_owned(), v));
		}
	};
	let off = |a: &AtomicUsize| Some(a.load(Ordering::Relaxed)).filter(|&o| o != usize::MAX);
	if let Some(o) = off(&STYLE_DISPLAY_OFF) {
		put(
			"display",
			u8_at(o).and_then(|v| ["block", "flex", "grid", "none"].get(v as usize).map(|s| s.to_string())),
		);
	}
	// (only what differs from GPUI's defaults, as a browser shows what was set)
	if let Some(o) = off(&STYLE_POSITION_OFF) {
		put("position", u8_at(o).filter(|&v| v == 1).map(|_| "absolute".to_string()));
	}
	if let Some(o) = off(&STYLE_VISIBILITY_OFF) {
		put("visibility", u8_at(o).filter(|&v| v == 1).map(|_| "hidden".to_string()));
	}
	if let Some(f) = FLEX_FIELDS.get() {
		put(
			"flex-direction",
			u8_at(f.direction).and_then(|v| ["row", "column", "row-reverse", "column-reverse"].get(v as usize).map(|s| s.to_string())),
		);
		const ITEMS: [&str; 7] = ["start", "end", "flex-start", "flex-end", "center", "baseline", "stretch"];
		const CONTENT: [&str; 9] = [
			"start",
			"end",
			"flex-start",
			"flex-end",
			"center",
			"stretch",
			"space-between",
			"space-evenly",
			"space-around",
		];
		for (k, (name, list)) in [
			("align-items", &ITEMS[..]),
			("align-self", &ITEMS[..]),
			("align-content", &CONTENT[..]),
			("justify-content", &CONTENT[..]),
		]
		.into_iter()
		.enumerate()
		{
			put(name, u8_at(f.align[k]).and_then(|v| list.get(v as usize).map(|s| s.to_string())));
		}
		put("flex-grow", f32_at(f.grow).filter(|v| *v != 0.0 && v.is_finite()).map(num));
		put("flex-shrink", f32_at(f.shrink).filter(|v| *v != 1.0 && v.is_finite()).map(num));
	}
	if let Some(f) = LENGTH_FIELDS.get() {
		let skip_auto = |v: Option<String>| v.filter(|v| v != "auto");
		put("width", skip_auto(len(f.size[0])));
		put("height", skip_auto(len(f.size[1])));
		put("min-width", skip_auto(len(f.min[0])).filter(|v| v != "0px"));
		put("min-height", skip_auto(len(f.min[1])).filter(|v| v != "0px"));
		put("max-width", skip_auto(len(f.max[0])));
		put("max-height", skip_auto(len(f.max[1])));
		let sides = ["top", "right", "bottom", "left"];
		for k in 0..4 {
			put(&format!("margin-{}", sides[k]), len(f.margin[k]).filter(|v| v != "0px"));
			put(&format!("padding-{}", sides[k]), len(f.padding[k]).filter(|v| v != "0px"));
		}
		put("column-gap", len(f.gap[0]).filter(|v| v != "0px"));
		put("row-gap", len(f.gap[1]).filter(|v| v != "0px"));
	}
	if let Some(o) = off(&STYLE_BG_OFF)
		&& u32_at(o) == Some(0)
		&& let (Some(h), Some(sat), Some(l), Some(a)) = (f32_at(o + 8), f32_at(o + 12), f32_at(o + 16), f32_at(o + 20))
		&& a >= 0.01
		&& a <= 1.0
		&& [h, sat, l].iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
	{
		put(
			"background-color",
			Some(if a >= 0.999 {
				format!("hsl({}, {}%, {}%)", num(h * 360.0), num(sat * 100.0), num(l * 100.0))
			} else {
				format!("hsla({}, {}%, {}%, {})", num(h * 360.0), num(sat * 100.0), num(l * 100.0), num(a))
			}),
		);
	}
	if let Some(o) = off(&STYLE_RADIUS_OFF) {
		let r: Vec<Option<String>> = (0..4).map(|k| len(o + k * 8)).collect();
		if r.iter().all(Option::is_some) && r.iter().any(|v| v.as_deref() != Some("0px")) {
			let r: Vec<String> = r.into_iter().flatten().collect();
			put(
				"border-radius",
				Some(if r.iter().all(|v| *v == r[0]) { r[0].clone() } else { r.join(" ") }),
			);
		}
	}
	out
}

/// Where a `Style` keeps its `corner_radii` (`usize::MAX`: not yet known)
static STYLE_RADIUS_OFF: AtomicUsize = AtomicUsize::new(usize::MAX);
static RADIUS_WRITES: AtomicU64 = AtomicU64::new(0);
static HIDDEN_WRITES: AtomicU64 = AtomicU64::new(0);
/// candidate offset and how many quads agreed on it
static RADIUS_SEEN: Mutex<(usize, u32)> = Mutex::new((usize::MAX, 0));

/// Learn where a `Style` keeps its corner radii: this quad (`Quad`, repr(C):
/// corner radii at +128, device px) was drawn from the style just computed;
/// its radii, in points, as four `AbsoluteLength::Pixels` there. Locked once
/// three rounded quads agree.
unsafe fn learn_style_radius(q: *const u8) {
	if STYLE_RADIUS_OFF.load(Ordering::Relaxed) != usize::MAX {
		return;
	}
	let (style, depth, _) = LAST_STYLE.with(|c| c.get());
	let now = STACK.with(|s| s.try_borrow().map(|v| v.len()).unwrap_or(0));
	let scale = SCALE.lock().map(|s| *s).unwrap_or(0.0);
	if style == 0 || depth != now || scale <= 0.0 {
		return;
	}
	let mut r = [0f32; 4];
	unsafe { std::ptr::copy_nonoverlapping(q.add(128) as *const f32, r.as_mut_ptr(), 4) };
	if !r.iter().all(|v| *v > 0.5 && *v < 200.0) {
		return;
	}
	let mut want = [0u8; 32];
	for k in 0..4 {
		want[k * 8..k * 8 + 4].copy_from_slice(&0u32.to_le_bytes());
		want[k * 8 + 4..k * 8 + 8].copy_from_slice(&(r[k] / scale).to_le_bytes());
	}
	let mut buf = vec![0u8; STYLE_SCAN];
	if !hook::safe_read(style, &mut buf) {
		return;
	}
	let Some(off) = (0..STYLE_SCAN - 32).step_by(4).find(|&o| buf[o..o + 32] == want) else {
		return;
	};
	let Ok(mut seen) = RADIUS_SEEN.lock() else { return };
	if seen.0 == off {
		seen.1 += 1;
	} else {
		*seen = (off, 1);
	}
	if seen.1 >= 3 {
		STYLE_RADIUS_OFF.store(off, Ordering::Relaxed);
		betterdiscord::status::set(
			"css.radius",
			true,
			format!("border-radius goes onto elements (Style corner_radii at +{off:#x})"),
		);
	}
}

static STYLE_BORDER_W_OFF: AtomicUsize = AtomicUsize::new(usize::MAX);
static STYLE_BORDER_C_OFF: AtomicUsize = AtomicUsize::new(usize::MAX);
/// (widths offset, colour offset, times seen in a row)
static BORDER_SEEN: Mutex<(usize, usize, u32)> = Mutex::new((usize::MAX, usize::MAX, 0));

/// Learn where a `Style` keeps its border widths (`Edges<AbsoluteLength>`:
/// four (Pixels tag 0, px)) and colour (`Option<Hsla>`: tag 1, then h, s, l,
/// a): this quad (device px at `q`; colour at +112, widths at +144) has a
/// border, drawn from the style the element painting now just computed.
/// The same pair three times in a row counts.
unsafe fn learn_style_border(q: *const u8) {
	if STYLE_BORDER_W_OFF.load(Ordering::Relaxed) != usize::MAX {
		return;
	}
	let (style, depth, _) = LAST_STYLE.with(|c| c.get());
	let now = STACK.with(|s| s.try_borrow().map(|v| v.len()).unwrap_or(0));
	let scale = SCALE.lock().map(|s| *s).unwrap_or(0.0);
	if style == 0 || depth != now || scale <= 0.0 {
		return;
	}
	let (mut w, mut c) = ([0f32; 4], [0f32; 4]);
	unsafe {
		std::ptr::copy_nonoverlapping(q.add(144) as *const f32, w.as_mut_ptr(), 4);
		std::ptr::copy_nonoverlapping(q.add(112) as *const f32, c.as_mut_ptr(), 4);
	}
	if !w.iter().all(|v| *v > 0.4 && *v < 40.0) || !(c[3] > 0.0 && c[3] <= 1.0) {
		return;
	}
	let mut want_w = [0u8; 32];
	for k in 0..4 {
		want_w[k * 8 + 4..k * 8 + 8].copy_from_slice(&(w[k] / scale).to_le_bytes());
	}
	let mut want_c = [0u8; 20];
	want_c[0..4].copy_from_slice(&1u32.to_le_bytes());
	for k in 0..4 {
		want_c[4 + k * 4..8 + k * 4].copy_from_slice(&c[k].to_le_bytes());
	}
	let mut buf = vec![0u8; STYLE_SCAN];
	if !hook::safe_read(style, &mut buf) {
		return;
	}
	let find = |want: &[u8]| (0..STYLE_SCAN - want.len()).step_by(4).find(|&o| buf[o..o + want.len()] == *want);
	let (Some(ow), Some(oc)) = (find(&want_w), find(&want_c)) else {
		return;
	};
	let Ok(mut seen) = BORDER_SEEN.lock() else { return };
	if (seen.0, seen.1) == (ow, oc) {
		seen.2 += 1;
	} else {
		*seen = (ow, oc, 1);
	}
	if seen.2 >= 3 {
		STYLE_BORDER_C_OFF.store(oc, Ordering::Relaxed);
		STYLE_BORDER_W_OFF.store(ow, Ordering::Relaxed);
		betterdiscord::status::set(
			"css.border",
			true,
			format!("borders go onto elements (Style border_widths at +{ow:#x}, border_color at +{oc:#x})"),
		);
	}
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
	// (`Quad`: content mask at +24)
	if clip_away_if_hidden(q as usize + 24) {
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
		learn_style_radius(q as *const u8);
		learn_style_border(q as *const u8);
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
		note_rect(dev, "quad");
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
				None => {
					// a fill no element owns (translucent: a folder's, a hover
					// tint; or one an element of Phoenix's draws itself) keeps
					// its colour, but takes the corners of the element whose
					// box it fills, else of the element drawing it
					let r = STACK.with(|s| {
						let s = s.try_borrow().ok()?;
						let exact = |b: [f32; 4]| (0..4).all(|k| (b[k] * scale - dev[k]).abs() < 1.0);
						let inside = |b: [f32; 4]| {
							let b = b.map(|v| v * scale);
							dev[0] >= b[0] - 1.0
								&& dev[1] >= b[1] - 1.0
								&& dev[0] + dev[2] <= b[0] + b[2] + 1.0
								&& dev[1] + dev[3] <= b[1] + b[3] + 1.0
						};
						s.iter()
							.rev()
							.find(|p| !p.virtual_box && p.o.radius.is_some() && p.bounds.is_some_and(exact))
							.or_else(|| {
								s.iter()
									.rev()
									.find(|p| !p.virtual_box && p.bounds.is_some())
									.filter(|p| p.bounds.is_some_and(inside))
							})
							.and_then(|p| p.o.radius)
					});
					if let Some(r) = r {
						for k in 0..4 {
							*q.add(32 + k) = r[k] * scale;
						}
					}
					return;
				}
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
	let p = crate::platform::get();
	if !p.is_main_thread() {
		return;
	}
	let f = p.main_screen_scale().unwrap_or(0.0);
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
	// (heard while BD's hooks are muted for BD's own text alone: its colour)
	if hook::is_muted() {
		if let (false, Some(c)) = (s.is_null(), crate::generated::glyph_color()) {
			unsafe {
				for k in 0..4 {
					*s.add(18 + k) = c[k];
				}
			}
		}
		return;
	}
	if s.is_null() || DRAWING.with(|d| d.get()) == 0 {
		return;
	}
	// (`MonochromeSprite`: bounds at +40, content mask at +56)
	if clip_away_if_hidden(s as usize + 56) {
		return;
	}
	let scene = regs.x[0] as usize;
	SCENE.with(|c| c.set(scene));
	let dev = unsafe { [*s.add(10), *s.add(11), *s.add(12), *s.add(13)] };
	trace_event("glyph", Some(dev));
	let n = STACK.with(|st| st.try_borrow().map(|v| v.len()).unwrap_or(0));
	flush(scene, n, Some(dev), false);
	mark_painted();
	note_rect(dev, "glyph");
	// (text colour went into the text's own style when it was laid out:
	// Phoenix draws it in that colour, nothing to change here)
	if crate::gpuitree::text_color_at_layout() {
		return;
	}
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
	// (`PolychromeSprite`: bounds at +48, content mask at +64)
	if clip_away_if_hidden(regs.x[1] as usize + 64) {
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
	note_rect(dev, "image");
	// its corners: the `border-radius` of the element it's drawn for (the
	// innermost painting element with its box, else the one painting it)
	let Ok(scale) = SCALE.lock().map(|s| *s) else { return };
	if scale <= 0.0 {
		return;
	}
	let r = STACK.with(|st| {
		let mut st = st.try_borrow_mut().ok()?;
		let n = st.len();
		resolve_stack(&mut st, n);
		let exact = |b: [f32; 4]| (0..4).all(|k| (b[k] * scale - dev[k]).abs() < 1.0);
		let inside = |b: [f32; 4]| {
			let b = b.map(|v| v * scale);
			dev[0] >= b[0] - 1.0 && dev[1] >= b[1] - 1.0 && dev[0] + dev[2] <= b[0] + b[2] + 1.0 && dev[1] + dev[3] <= b[1] + b[3] + 1.0
		};
		st.iter()
			.rev()
			.find(|p| p.o.radius.is_some() && p.bounds.is_some_and(exact))
			.or_else(|| st.iter().rev().find(|p| p.bounds.is_some()).filter(|p| p.bounds.is_some_and(inside)))
			.and_then(|p| p.o.radius)
	});
	let Some(r) = r else { return };
	// (`PolychromeSprite`: corner radii at +80, after the content mask in
	// the shader header's order; device px. Written only over what reads as
	// radii: none negative or larger than the sprite)
	let c = regs.x[1] as *mut f32;
	unsafe {
		let cur = [*c.add(20), *c.add(21), *c.add(22), *c.add(23)];
		let lim = dev[2].max(dev[3]);
		if cur.iter().all(|v| v.is_finite() && *v >= 0.0 && *v <= lim) {
			for (k, v) in r.iter().enumerate() {
				*c.add(20 + k) = v * scale;
			}
		}
	}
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
	// (a styled element's background replayed from a cached view: its
	// Style was painted in an earlier frame and isn't again in this one, so
	// no later Style of its box is it)
	let Ok(scale) = SCALE.lock().map(|s| *s) else { return };
	if scale <= 0.0 {
		return;
	}
	let mut b = [0u8; 256];
	if !hook::safe_read(regs.x[1] as usize, &mut b) {
		return;
	}
	let f = |o: usize| f32::from_le_bytes(b[o..o + 4].try_into().unwrap());
	let Ok(engine) = ENGINE.try_lock() else { return };
	let Some(engine) = engine.as_ref() else { return };
	let Ok(mut g) = STYLES.try_lock() else { return };
	let Some(w) = g.as_mut().and_then(|g| g.get_mut(&DRAWING.with(|d| d.get()))) else {
		return;
	};
	let boxes = w.styled_boxes_ref(engine);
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
	if learned != usize::MAX && learned + 24 <= b.len() && u32::from_le_bytes(b[0..4].try_into().unwrap()) == QUAD_TAG.load(Ordering::Relaxed) {
		let dev = [f(learned + 8), f(learned + 12), f(learned + 16), f(learned + 20)];
		if dev[2] > 0.0 && dev[3] > 0.0 && dev[2] < 1e5 && dev[3] < 1e5 {
			note_rect(dev, "replay");
		}
	}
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
		PAINT_DONE.with(|d| d.borrow_mut().insert(i));
		// (every styled box of that bounds and background: the replayed quad
		// is any of them. `#rail-nav` and `#rail` are one box in one colour:
		// with only the first marked, the empty overlay `#rail-nav` paints
		// after the replayed servers was taken for `#rail` by its box and
		// given its background, over the servers)
		if let Some((_, ov, bx)) = boxes.iter().find(|x| x.0 == i) {
			for (j, o2, b2) in boxes {
				if *j != i && o2.background == ov.background && (0..4).all(|k| (b2[k] - bx[k]).abs() < 0.5) {
					BOX_DONE.with(|d| d.borrow_mut().insert(*j));
					PAINT_DONE.with(|d| d.borrow_mut().insert(*j));
				}
			}
		}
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
			"sheet {engine}, windows [{windows}], drawing {drawing:#x}; hidden {}; ms total: apply {:.0}, index {:.0}, resolve {:.0}, style {:.0} over {} frames (max ms {:.1}/{:.1}, over 4ms {}/{}); whole draws: {:.0} ms, max {:.1}, over 4ms {}; styles written {}, laid out while painting {}; elements painted {} (in the tree {}, styled {}); quads restyled {}, backgrounds added {}, glyphs recoloured {}; replayed backgrounds seen {}; div style paints {} (+{} by box, {} neither)",
			a(&HIDDEN_WRITES),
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
			crate::gpuitree::late_publishes(),
			a(&STARTS),
			a(&FOUND),
			a(&STYLED),
			a(&CHANGED),
			a(&ADDED),
			a(&GLYPHS),
			a(&REPLAYED_OURS),
			a(&STYLE_PAINTS),
			a(&STYLE_PAINT_BOXES),
			a(&STYLE_PAINT_SKIPPED),
		),
	);
}
