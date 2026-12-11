//! `::before` and `::after`, drawn by GPUI itself.
//!
//! For each box BD builds `div().child(text)` with Phoenix's own functions,
//! lays it out as a root of its own (the way GPUI places tooltips), then
//! prepaints and paints it where CSS puts it in its element, right after the
//! element painted. Its CSS goes into the div's style where every div's does
//! (`compute_style`, the one hook still heard), and its font and colour into
//! the text style it's laid out under. BD's other hooks are muted meanwhile:
//! the box isn't part of the tree, and nothing it paints is restyled.
//!
//! Placement: `top`/`left` (or `right`/`bottom`) from the element's box, as
//! `position: absolute` would; without them, its top-left corner. The box
//! takes no room in the element's layout.

use crate::paint::Overrides;
use betterdiscord::hook;
use std::cell::{Cell, RefCell};
use std::sync::{Mutex, OnceLock};

const DIV_NEW: &str = "gpui::elements::div::div";
const DIV_CHILD: &str = "<gpui::elements::div::Div as gpui::element::ParentElement>::child::<gpui::element::AnyElement>";
const DIV_INTO_ANY: &str = "<gpui::element::AnyElement>::new_please_call_into_any_to_avoid_double_box::<gpui::elements::div::Div>";
const TEXT_INTO_ANY: &str = "<gpui_shared_string::SharedString as gpui::element::IntoElement>::into_any_element";
const LAYOUT_AS_ROOT: &str = "<gpui::element::AnyElement>::layout_as_root";
const PREPAINT_AT: &str = "<gpui::element::AnyElement>::prepaint_at";
const PAINT: &str = "<gpui::element::AnyElement>::paint";

/// The functions this needs (resolved with the rest of GPUI's).
pub const NAMES: &[&str] = &[DIV_NEW, DIV_CHILD, DIV_INTO_ANY, TEXT_INTO_ANY, LAYOUT_AS_ROOT, PREPAINT_AT, PAINT];

/// One `::before`/`::after` box of an element.
#[derive(Clone, Debug)]
pub struct Generated {
	pub after: bool,
	pub text: &'static str,
	/// its CSS (background, padding, corners, font, colour …)
	pub look: Overrides,
	/// top, right, bottom, left (CSS px from the element's box)
	pub at: [Option<f32>; 4],
	/// `visibility: hidden`
	pub hidden: bool,
}

/// Room for a value GPUI returns or takes by address (a `Div`, an
/// `AnyElement`, an `Option<FocusHandle>`): larger than any of them, so
/// no size is assumed; each function writes and reads only its own.
#[repr(C, align(16))]
struct Room([u8; 0x400]);

impl Room {
	fn new() -> Self {
		Room([0; 0x400])
	}
	fn ptr(&mut self) -> *mut u8 {
		self.0.as_mut_ptr()
	}
}

/// GPUI's `Point<Pixels>` / `Size<Pixels>`: two f32 (in s0, s1).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Pair(f32, f32);

struct Fns {
	/// `div() -> Div`
	div: extern "C" fn() -> Room,
	/// `Div::child(self, AnyElement) -> Div` (both by address)
	child: extern "C" fn(*mut u8, *mut u8) -> Room,
	/// `AnyElement::new(Div)`
	div_any: extern "C" fn(*mut u8) -> Room,
	/// `SharedString::into_any_element(self)`
	text_any: extern "C" fn(*mut u8) -> Room,
	/// `layout_as_root(&mut self, &Size<AvailableSpace>, window, cx) -> Size<Pixels>`
	layout: extern "C" fn(*mut u8, *const [u32; 4], usize, usize) -> Pair,
	/// `prepaint_at(&mut self, Point<Pixels>, window, cx) -> Option<FocusHandle>`
	prepaint: extern "C" fn(*mut u8, Pair, usize, usize) -> Room,
	/// `paint(&mut self, window, cx)`
	paint: extern "C" fn(*mut u8, usize, usize),
}

static FNS: OnceLock<Fns> = OnceLock::new();

pub fn init(resolve: &dyn Fn(&str) -> Result<usize, String>, colors: bool) {
	let found = (|| -> Result<Fns, String> {
		let f = |n: &str| resolve(n);
		// (each a function start of the build, named: transmuted to the
		// signature its code was read to have)
		unsafe {
			Ok(Fns {
				div: std::mem::transmute::<usize, _>(f(DIV_NEW)?),
				child: std::mem::transmute::<usize, _>(f(DIV_CHILD)?),
				div_any: std::mem::transmute::<usize, _>(f(DIV_INTO_ANY)?),
				text_any: std::mem::transmute::<usize, _>(f(TEXT_INTO_ANY)?),
				layout: std::mem::transmute::<usize, _>(f(LAYOUT_AS_ROOT)?),
				prepaint: std::mem::transmute::<usize, _>(f(PREPAINT_AT)?),
				paint: std::mem::transmute::<usize, _>(f(PAINT)?),
			})
		}
	})();
	match found {
		Ok(fns) if crate::gpuitree::static_str_abi().is_some() => {
			let _ = FNS.set(fns);
			betterdiscord::status::set(
				"css.generated",
				true,
				format!(
					"::before/::after drawn as GPUI divs{}",
					if colors {
						""
					} else {
						" (their text colour isn't set: TextStyleRefinement's not recognised)"
					}
				),
			);
		}
		Ok(_) => betterdiscord::status::set("css.generated", false, "::before/::after off: SharedString's layout unknown"),
		Err(e) => betterdiscord::status::set("css.generated", false, format!("::before/::after off: {e}")),
	}
}

thread_local! {
	/// the window being drawn on this thread, and its `App`
	static FRAME: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
	/// draws started on this thread
	static DRAW_COUNT: Cell<u64> = const { Cell::new(0) };
	/// the colour of the BD text being painted now (HSLA): onto its glyphs
	static GLYPH_COLOR: Cell<Option<[f32; 4]>> = const { Cell::new(None) };
	/// nodes whose boxes were drawn this frame
	static DRAWN: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
	/// the look of the box being drawn now (its div's style takes it)
	static CURRENT: Cell<Option<Overrides>> = const { Cell::new(None) };
}

/// `Window::draw(window, cx)` began.
pub fn frame_start(window: usize, cx: usize) {
	FRAME.with(|f| f.set((window, cx)));
	DRAW_COUNT.with(|c| c.set(c.get() + 1));
	DRAWN.with(|d| d.borrow_mut().clear());
}

/// A div computed its style (at `out`): if it's a box being drawn here, its
/// CSS goes in, and nothing else is done with it.
pub fn style(out: usize) -> bool {
	match CURRENT.with(|c| c.get()) {
		Some(o) => {
			crate::paint::write_generated(out, &o);
			true
		}
		None => false,
	}
}

/// `content` text, kept for good (GPUI's `SharedString` borrows it as
/// `&'static str`); one copy per distinct text.
pub fn intern(t: &str) -> &'static str {
	static TEXTS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
	let Ok(mut v) = TEXTS.lock() else {
		return "";
	};
	if let Some(s) = v.iter().find(|s| **s == t) {
		return s;
	}
	let s: &'static str = Box::leak(t.to_owned().into_boxed_str());
	v.push(s);
	s
}

/// A box laid out and prepainted, ready to paint (its element lives in
/// GPUI's frame arena until the frame ends).
pub struct Prepared {
	el: Box<Room>,
	look: Overrides,
}

/// Node `node`'s element finished painting in `host` (logical px): lay out
/// and prepaint its boxes, `::before` first, under the text style in effect
/// here (their text takes its font and colour now). [`paint`] draws them,
/// still within the element's paint.
pub fn prepare(node: usize, host: [f32; 4], boxes: &[Generated]) -> Vec<Prepared> {
	let Some(f) = FNS.get() else { return vec![] };
	let (window, cx) = FRAME.with(|c| c.get());
	if window == 0 || cx == 0 {
		return vec![];
	}
	// (once per node a frame: an element painted again, or two elements of
	// one node)
	let first = DRAWN.with(|d| {
		let mut d = d.borrow_mut();
		let new = !d.contains(&node);
		if new {
			d.push(node);
		}
		new
	});
	if !first {
		return vec![];
	}
	boxes
		.iter()
		.filter(|g| !g.after)
		.chain(boxes.iter().filter(|g| g.after))
		.filter(|g| !g.hidden && !g.text.is_empty())
		.filter_map(|g| hook::muted(|| prepare_one(f, window, cx, host, g)))
		.collect()
}

/// Paint boxes [`prepare`]d in this frame.
pub fn paint(boxes: Vec<Prepared>) {
	let Some(f) = FNS.get() else { return };
	let (window, cx) = FRAME.with(|c| c.get());
	if window == 0 || cx == 0 {
		return;
	}
	for mut b in boxes {
		CURRENT.with(|c| c.set(Some(b.look)));
		// (its text colour onto its glyphs, unless it went into its text
		// style)
		if !crate::gpuitree::text_color_at_layout() {
			GLYPH_COLOR.with(|c| c.set(b.look.color));
		}
		hook::muted(|| (f.paint)(b.el.ptr(), window, cx));
		GLYPH_COLOR.with(|c| c.set(None));
		CURRENT.with(|c| c.set(None));
	}
}

fn prepare_one(f: &Fns, window: usize, cx: usize, host: [f32; 4], g: &Generated) -> Option<Prepared> {
	let (tag, ptr_off) = crate::gpuitree::static_str_abi()?;
	// the text, a `SharedString` borrowing it
	let mut text = Room::new();
	text.0[0] = tag;
	text.0[ptr_off..ptr_off + 8].copy_from_slice(&(g.text.as_ptr() as usize).to_le_bytes());
	text.0[ptr_off + 8..ptr_off + 16].copy_from_slice(&g.text.len().to_le_bytes());
	// div().child(text).into_any_element()
	let mut text_el = (f.text_any)(text.ptr());
	let mut div = (f.div)();
	let mut div = (f.child)(div.ptr(), text_el.ptr());
	let mut el = Box::new((f.div_any)(div.ptr()));
	// (as wide and tall as its content: `Size<AvailableSpace>`, both
	// MaxContent (tag 2))
	let avail = [2u32, 0, 2, 0];
	let mut ok = false;
	CURRENT.with(|c| c.set(Some(g.look)));
	crate::gpuitree::with_text_look(window, g.look.font, g.look.color, || {
		let size = (f.layout)(el.ptr(), &avail, window, cx);
		if !(size.0.is_finite() && size.1.is_finite()) {
			return;
		}
		let [top, right, bottom, left] = g.at;
		let x = match (left, right) {
			(Some(l), _) => host[0] + l,
			(None, Some(r)) => host[0] + host[2] - r - size.0,
			_ => host[0],
		};
		let y = match (top, bottom) {
			(Some(t), _) => host[1] + t,
			(None, Some(b)) => host[1] + host[3] - b - size.1,
			_ => host[1],
		};
		let _focus = (f.prepaint)(el.ptr(), Pair(x, y), window, cx);
		ok = true;
	});
	CURRENT.with(|c| c.set(None));
	// (a box laid out but not painted is freed with the frame's arena too)
	ok.then_some(Prepared { el, look: g.look })
}

// ------------------------------------------------------------------ BD UI

/// The window being drawn on this thread, its `App` (zeros outside a
/// draw), and which draw this is.
pub fn frame() -> (usize, usize, u64) {
	let (w, cx) = FRAME.with(|f| f.get());
	(w, cx, DRAW_COUNT.with(|c| c.get()))
}

/// GPUI's `Size<AvailableSpace>` for a width: Definite (tag 0) or
/// MaxContent (2); height always MaxContent.
fn avail(width: Option<f32>) -> [u32; 4] {
	match width {
		Some(w) => [0, w.to_bits(), 2, 0],
		None => [2, 0, 2, 0],
	}
}

/// `div()`, with `text` as its child if given, as an `AnyElement`.
fn element(f: &Fns, text: Option<&'static str>) -> Option<Box<Room>> {
	let mut div = (f.div)();
	if let Some(t) = text {
		let (tag, ptr_off) = crate::gpuitree::static_str_abi()?;
		let mut s = Room::new();
		s.0[0] = tag;
		s.0[ptr_off..ptr_off + 8].copy_from_slice(&(t.as_ptr() as usize).to_le_bytes());
		s.0[ptr_off + 8..ptr_off + 16].copy_from_slice(&t.len().to_le_bytes());
		let mut text_el = (f.text_any)(s.ptr());
		div = (f.child)(div.ptr(), text_el.ptr());
	}
	Some(Box::new((f.div_any)(div.ptr())))
}

/// The colour for the glyphs being inserted now, while BD paints text of
/// its own (where the colour couldn't go into its text style).
pub fn glyph_color() -> Option<[f32; 4]> {
	GLYPH_COLOR.with(|c| c.get())
}

/// Whether BD can draw divs of its own (BD UI) in this build.
pub fn can_draw() -> bool {
	FNS.get().is_some()
}

/// Size of `text` laid out by GPUI in `font` (Phoenix's own text style
/// under it), wrapped at `max_width` if given. Within a draw only.
pub fn measure_text(text: &'static str, font: Option<crate::paint::FontSet>, max_width: Option<f32>) -> Option<(f32, f32)> {
	let f = FNS.get()?;
	let (window, cx, _) = frame();
	if window == 0 || cx == 0 {
		return None;
	}
	let mut el = element(f, Some(text))?;
	let space = avail(max_width);
	let mut size = None;
	CURRENT.with(|c| c.set(Some(Overrides::default())));
	hook::muted(|| {
		crate::gpuitree::with_text_look(window, font, None, || {
			let s = (f.layout)(el.ptr(), &space, window, cx);
			if s.0.is_finite() && s.1.is_finite() {
				size = Some((s.0, s.1));
			}
		})
	});
	CURRENT.with(|c| c.set(None));
	size
}

/// Draw a div of BD's own now, at `at` (window px): `look` is its CSS (a
/// background box: give it a size in `look.layout`); with `text`, the text
/// in it, wrapped at `width`. Within a draw only. Its laid out size.
pub fn draw_div(text: Option<&'static str>, look: Overrides, at: [f32; 2], width: Option<f32>) -> Option<(f32, f32)> {
	let f = FNS.get()?;
	let (window, cx, _) = frame();
	if window == 0 || cx == 0 {
		return None;
	}
	let mut el = element(f, text)?;
	let space = avail(width);
	let mut size = None;
	CURRENT.with(|c| c.set(Some(look)));
	hook::muted(|| {
		crate::gpuitree::with_text_look(window, look.font, look.color, || {
			let s = (f.layout)(el.ptr(), &space, window, cx);
			if !(s.0.is_finite() && s.1.is_finite()) {
				return;
			}
			let _focus = (f.prepaint)(el.ptr(), Pair(at[0], at[1]), window, cx);
			size = Some((s.0, s.1));
		});
		if size.is_some() {
			// (its colour onto its glyphs, unless it went into its text
			// style)
			if !crate::gpuitree::text_color_at_layout() {
				GLYPH_COLOR.with(|c| c.set(look.color));
			}
			(f.paint)(el.ptr(), window, cx);
			GLYPH_COLOR.with(|c| c.set(None));
		}
	});
	CURRENT.with(|c| c.set(None));
	size
}
