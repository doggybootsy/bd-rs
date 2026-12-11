//! Putting a look on a view, and Phoenix's own values back when a rule stops
//! applying.
//!
//! What BD sets is a property of the view or its layer (or of Phoenix's
//! `PaddingClipLayer` in it, which paints a box's background), or a layer of
//! BD's own: the four sides of a border, a shape for different corner radii
//! (`backdrop`, with a `mask` when the view clips), and beside the view in
//! its parent, so the view's clipping doesn't cut them as CSS wouldn't, its
//! shadow (`under`) and `::before`/`::after` (`over`). Phoenix's views and
//! their order are never touched.
//!
//! Phoenix keeps writing its own values (as its props change, on layout):
//! each property BD styles is hooked (`hooks`), Phoenix's value kept as the
//! one to put back, and BD's written instead.

use super::look::{Generated, Look, Rgba4};
use super::text;
use super::tree::{CGRect, Kind};
use super::{AT_WRITE, STYLED, Styled, uicolor};
use betterdiscord::apple::objc::{self, Id};
use betterdiscord::msg;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize {
	w: f64,
	h: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
	fn CGColorRetain(c: *const c_void) -> *const c_void;
	fn CGColorRelease(c: *const c_void);
	fn CGColorEqualToColor(a: *const c_void, b: *const c_void) -> bool;
	fn CGPathCreateMutable() -> *mut c_void;
	fn CGPathMoveToPoint(p: *mut c_void, m: *const c_void, x: f64, y: f64);
	fn CGPathAddLineToPoint(p: *mut c_void, m: *const c_void, x: f64, y: f64);
	fn CGPathAddArcToPoint(p: *mut c_void, m: *const c_void, x1: f64, y1: f64, x2: f64, y2: f64, r: f64);
	fn CGPathCloseSubpath(p: *mut c_void);
	fn CGPathAddRect(p: *mut c_void, m: *const c_void, r: CGRect);
	fn CGPathAddPath(p: *mut c_void, m: *const c_void, p2: *const c_void);
	fn CGPathRelease(p: *mut c_void);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
	/// the view's own layer
	Own,
	/// Phoenix's `PaddingClipLayer` in it
	Pad,
}

thread_local! {
	/// Layers of styled views (main thread): layer → (view, role)
	static LAYERS: RefCell<HashMap<usize, (usize, Role)>> = RefCell::new(HashMap::new());
	/// Styled views with layers of BD's beside them
	static OUTSETS: RefCell<HashSet<usize>> = RefCell::new(HashSet::new());
}

/// What BD puts on the view's own properties (None: Phoenix's).
#[derive(Clone, Copy, Default, PartialEq)]
struct Wants {
	/// Some(None): clear (the backdrop paints it)
	background: Option<Option<Rgba4>>,
	corner_radius: Option<f64>,
	masked_corners: Option<usize>,
	masks: Option<bool>,
	border_width: Option<f64>,
	border_color: Option<Rgba4>,
	/// Phoenix's own shadow off (BD's is drawn beside the view)
	shadow_opacity: Option<f32>,
	opacity: Option<f32>,
	hidden: Option<bool>,
	z: Option<f64>,
}

/// Different radii on different corners (not one radius on some corners).
fn varied(r: &[f32; 4]) -> bool {
	let mut set = r.iter().filter(|x| **x > 0.0);
	let first = set.next();
	set.any(|x| Some(x) != first)
}

fn wants(look: &Look) -> Wants {
	let varied = look.radius.is_some_and(|r| varied(&r));
	let layer_border = look.border.filter(|b| b.uniform() && !varied);
	Wants {
		background: if varied { Some(None) } else { look.background.map(Some) },
		corner_radius: look
			.radius
			.map(|r| if varied { 0.0 } else { r.iter().copied().fold(0.0f32, f32::max) as f64 }),
		masked_corners: look.radius.map(|r| {
			// (CACornerMask: top-left 1, top-right 2, bottom-left 4,
			// bottom-right 8)
			let mut m = 0;
			for (k, bit) in [(0, 1), (1, 2), (2, 8), (3, 4)] {
				if r[k] > 0.0 {
					m |= bit;
				}
			}
			if varied || m == 0 { 15 } else { m }
		}),
		masks: look.clip,
		border_width: look.border.map(|b| layer_border.map(|_| b.width[0] as f64).unwrap_or(0.0)),
		border_color: layer_border.map(|b| b.color[0]),
		shadow_opacity: look.shadow.map(|_| 0.0),
		opacity: look.opacity,
		hidden: look.hidden.then_some(true),
		z: look.z.map(f64::from),
	}
}

/// Phoenix's own values of what BD styles (objects retained), and BD's
/// layers on and beside the view.
#[derive(Default)]
pub struct Orig {
	/// the view and its layer (the view retained while styled)
	view: usize,
	layer: usize,
	/// Phoenix's `PaddingClipLayer` (retained)
	pad: Option<Id>,
	background: Option<Id>,
	/// CGColor (retained; 0: none)
	pad_background: Option<usize>,
	corner_radius: Option<f64>,
	masked_corners: Option<usize>,
	masks: Option<bool>,
	border_width: Option<f64>,
	border_color: Option<usize>,
	shadow_opacity: Option<f32>,
	opacity: Option<f32>,
	hidden: Option<bool>,
	z: Option<f64>,
	/// Phoenix's `BorderLayer`s BD hid under a border of its own
	hidden_layers: Vec<Id>,
	/// Phoenix's mask, under BD's
	phoenix_mask: Option<Id>,
	/// a `TextBox`'s attributed text as Phoenix set it, and BD's copy on it
	pub text: Option<Id>,
	pub text_ours: Option<Id>,
	/// a text field's colour and font
	input: Option<(Id, Id)>,
	/// a label BD grew to fit its text: Phoenix's frame and BD's
	fit: Option<(CGRect, CGRect)>,
	sides: Vec<Id>,
	backdrop: Option<Id>,
	mask: Option<Id>,
	under: Option<Id>,
	over: Option<Id>,
	generated: Vec<Id>,
}

/// Keep `c` (retained) in `slot`, letting go of what was there.
pub unsafe fn keep(slot: &mut Option<Id>, c: Id) {
	unsafe {
		if !c.is_null() {
			let _: Id = msg!(c, "retain"; -> Id);
		}
		if let Some(old) = slot.take() {
			release(old);
		}
	}
	*slot = Some(c);
}

unsafe fn keep_cg(slot: &mut Option<usize>, c: usize) {
	unsafe {
		if c != 0 {
			CGColorRetain(c as *const c_void);
		}
		if let Some(old) = slot.take()
			&& old != 0
		{
			CGColorRelease(old as *const c_void);
		}
	}
	*slot = Some(c);
}

unsafe fn release(o: Id) {
	if !o.is_null() {
		unsafe {
			let _: () = msg!(o, "release"; -> ());
		}
	}
}

unsafe fn cgcolor(c: Rgba4) -> usize {
	unsafe { msg!(uicolor(c), "CGColor"; -> usize) }
}

fn with_styled<R>(key: usize, f: impl FnOnce(&mut Styled) -> R) -> Option<R> {
	STYLED.with(|m| m.try_borrow_mut().ok()?.get_mut(&key).map(f))
}

fn new_layer(class: &str, name: &str) -> Id {
	unsafe {
		let l: Id = msg!(msg!(objc::class(class), "alloc"; -> Id), "init"; -> Id);
		no_animations(l);
		let _: () = msg!(l, "setName:", objc::nsstring(name) => Id; -> ());
		l
	}
}

/// Layers BD adds shouldn't fade or slide in (CALayer animates property
/// changes of a bare layer by default).
unsafe fn no_animations(l: Id) {
	unsafe {
		let null: Id = msg!(objc::class("NSNull"), "null"; -> Id);
		let keys = [
			"position",
			"bounds",
			"frame",
			"contents",
			"backgroundColor",
			"hidden",
			"opacity",
			"path",
			"fillColor",
			"strokeColor",
			"lineWidth",
			"string",
			"cornerRadius",
			"shadowPath",
			"shadowColor",
			"shadowOpacity",
			"shadowOffset",
			"shadowRadius",
			"zPosition",
			"sublayers",
			"onOrderIn",
			"onOrderOut",
		];
		let ks: Vec<Id> = keys.iter().map(|k| objc::nsstring(k)).collect();
		let vs: Vec<Id> = keys.iter().map(|_| null).collect();
		let d: Id = msg!(objc::class("NSDictionary"), "dictionaryWithObjects:forKeys:count:",
			vs.as_ptr() => *const Id, ks.as_ptr() => *const Id, keys.len() => usize; -> Id);
		let _: () = msg!(l, "setActions:", d => Id; -> ());
	}
}

// ------------------------------------------------------------------ apply

/// Put `look` on `v` (main thread). The default look puts Phoenix's back
/// and forgets the view.
pub unsafe fn apply(v: Id, kind: Kind, look: &Look) {
	let key = v as usize;
	let prev = STYLED.with(|m| m.borrow().get(&key).map(|s| s.look.clone()));
	let Some(prev) = prev.or_else(|| (*look != Look::default()).then(Look::default)) else {
		return;
	};
	if prev == *look {
		// (Phoenix may have put new text in since)
		if look.styles_text() && kind == Kind::Text {
			unsafe { text_box(v, key, look, false) };
		}
		return;
	}
	unsafe {
		let layer: Id = msg!(v, "layer"; -> Id);
		let new = STYLED.with(|m| !m.borrow().contains_key(&key));
		if new {
			// (kept alive while styled: Phoenix's look goes back on before
			// BD lets go of it)
			let _: Id = msg!(v, "retain"; -> Id);
			let pad = padding_layer(layer);
			STYLED.with(|m| {
				let mut m = m.borrow_mut();
				let s = m.entry(key).or_default();
				s.orig.view = key;
				s.orig.layer = layer as usize;
				s.orig.pad = pad;
			});
			LAYERS.with(|l| {
				let mut l = l.borrow_mut();
				l.insert(layer as usize, (key, Role::Own));
				if let Some(p) = pad {
					l.insert(p as usize, (key, Role::Pad));
				}
			});
		}
		let (pw, nw) = (wants(&prev), wants(look));
		capture(v, layer, key, &pw, &nw);
		with_styled(key, |s| {
			s.look = look.clone();
			s.kind = kind;
		});
		let was = AT_WRITE.with(|w| w.replace(true));
		put_back(v, layer, key, &pw, &nw);
		if look.border != prev.border {
			border_layers(layer, key, look);
		}
		if look.radius != prev.radius || look.clip != prev.clip {
			shape_layers(layer, key, look);
		}
		if look.text != prev.text {
			match kind {
				Kind::Text => text_box(v, key, look, true),
				Kind::Input => input(v, key, look),
				_ => {}
			}
		}
		if look.shadow.is_some() != prev.shadow.is_some() || look.generated != prev.generated {
			outsets(v, key, look);
		}
		assert(v);
		layout(v);
		AT_WRITE.with(|w| w.set(was));
	}
	// (nothing styled any more: Phoenix's values are back, forget the view)
	if *look == Look::default() {
		let gone = STYLED.with(|m| m.borrow_mut().remove(&key));
		if let Some(mut s) = gone {
			unsafe { drop_orig(&mut s.orig) };
		}
	}
}

/// Phoenix's `PaddingClipLayer` in a view's layer (it paints the background).
unsafe fn padding_layer(layer: Id) -> Option<Id> {
	unsafe {
		let subs: Id = msg!(layer, "sublayers"; -> Id);
		let n: usize = if subs.is_null() { 0 } else { msg!(subs, "count"; -> usize) };
		for i in 0..n {
			let l: Id = msg!(subs, "objectAtIndex:", i => usize; -> Id);
			if objc::class_name(objc::object_getClass(l)).ends_with("PaddingClipLayer") {
				let _: Id = msg!(l, "retain"; -> Id);
				return Some(l);
			}
		}
		None
	}
}

/// Phoenix's values of what BD starts styling.
unsafe fn capture(v: Id, layer: Id, key: usize, pw: &Wants, nw: &Wants) {
	unsafe {
		let start = |p: bool, n: bool| !p && n;
		let pad = with_styled(key, |s| s.orig.pad).flatten();
		let bg: Id = msg!(v, "backgroundColor"; -> Id);
		let pad_bg: usize = pad.map(|p| msg!(p, "backgroundColor"; -> usize)).unwrap_or(0);
		let border_color: usize = msg!(layer, "borderColor"; -> usize);
		let mask: Id = msg!(layer, "mask"; -> Id);
		let vals = (
			msg!(layer, "cornerRadius"; -> f64),
			msg!(layer, "maskedCorners"; -> usize),
			msg!(layer, "masksToBounds"; -> bool),
			msg!(layer, "borderWidth"; -> f64),
			msg!(layer, "shadowOpacity"; -> f32),
			msg!(layer, "opacity"; -> f32),
			// (a collapsed row's cell was hidden by UIKit from BD's layout
			// answer, not by Phoenix)
			msg!(layer, "isHidden"; -> bool) && !super::collapse::is_collapsed_cell(v),
			msg!(layer, "zPosition"; -> f64),
		);
		with_styled(key, |s| {
			let o = &mut s.orig;
			if start(pw.background.is_some(), nw.background.is_some()) {
				keep(&mut o.background, bg);
				if pad.is_some() {
					keep_cg(&mut o.pad_background, pad_bg);
				}
			}
			if start(pw.corner_radius.is_some(), nw.corner_radius.is_some()) {
				o.corner_radius = Some(vals.0);
				o.masked_corners = Some(vals.1);
				keep(&mut o.phoenix_mask, mask);
			}
			if start(pw.masks.is_some(), nw.masks.is_some()) || o.masks.is_none() {
				// (always known: whether Phoenix clips decides BD's mask)
				o.masks = Some(vals.2);
			}
			if start(pw.border_width.is_some(), nw.border_width.is_some()) {
				o.border_width = Some(vals.3);
				keep_cg(&mut o.border_color, border_color);
			}
			if start(pw.shadow_opacity.is_some(), nw.shadow_opacity.is_some()) {
				o.shadow_opacity = Some(vals.4);
			}
			if start(pw.opacity.is_some(), nw.opacity.is_some()) {
				o.opacity = Some(vals.5);
			}
			if start(pw.hidden.is_some(), nw.hidden.is_some()) {
				o.hidden = Some(vals.6);
			}
			if start(pw.z.is_some(), nw.z.is_some()) {
				o.z = Some(vals.7);
			}
		});
	}
}

/// Phoenix's values back on what BD stops styling.
unsafe fn put_back(v: Id, layer: Id, key: usize, pw: &Wants, nw: &Wants) {
	unsafe {
		let stop = |p: bool, n: bool| p && !n;
		if stop(pw.background.is_some(), nw.background.is_some()) {
			let (bg, pad, pad_bg) =
				with_styled(key, |s| (s.orig.background.take(), s.orig.pad, s.orig.pad_background.take())).unwrap_or((None, None, None));
			let c = bg.unwrap_or(std::ptr::null_mut());
			let _: () = msg!(v, "setBackgroundColor:", c => Id; -> ());
			release(c);
			if let (Some(p), Some(c)) = (pad, pad_bg) {
				let _: () = msg!(p, "setBackgroundColor:", c => usize; -> ());
				if c != 0 {
					CGColorRelease(c as *const c_void);
				}
			}
		}
		if stop(pw.corner_radius.is_some(), nw.corner_radius.is_some()) {
			let (r, m) = with_styled(key, |s| (s.orig.corner_radius.take(), s.orig.masked_corners.take())).unwrap_or((None, None));
			let _: () = msg!(layer, "setCornerRadius:", r.unwrap_or(0.0) => f64; -> ());
			let _: () = msg!(layer, "setMaskedCorners:", m.unwrap_or(15) => usize; -> ());
		}
		if stop(pw.masks.is_some(), nw.masks.is_some())
			&& let Some(m) = with_styled(key, |s| s.orig.masks).flatten()
		{
			let _: () = msg!(layer, "setMasksToBounds:", m => bool; -> ());
		}
		if stop(pw.border_width.is_some(), nw.border_width.is_some()) {
			let (w, c) = with_styled(key, |s| (s.orig.border_width.take(), s.orig.border_color.take())).unwrap_or((None, None));
			let _: () = msg!(layer, "setBorderWidth:", w.unwrap_or(0.0) => f64; -> ());
			let c = c.unwrap_or(0);
			let _: () = msg!(layer, "setBorderColor:", c => usize; -> ());
			if c != 0 {
				CGColorRelease(c as *const c_void);
			}
		}
		if stop(pw.shadow_opacity.is_some(), nw.shadow_opacity.is_some()) {
			let o = with_styled(key, |s| s.orig.shadow_opacity.take()).flatten().unwrap_or(0.0);
			let _: () = msg!(layer, "setShadowOpacity:", o => f32; -> ());
		}
		if stop(pw.opacity.is_some(), nw.opacity.is_some()) {
			let o = with_styled(key, |s| s.orig.opacity.take()).flatten().unwrap_or(1.0);
			let _: () = msg!(layer, "setOpacity:", o => f32; -> ());
		}
		if stop(pw.hidden.is_some(), nw.hidden.is_some()) {
			let h = with_styled(key, |s| s.orig.hidden.take()).flatten().unwrap_or(false);
			let _: () = msg!(layer, "setHidden:", h => bool; -> ());
		}
		if stop(pw.z.is_some(), nw.z.is_some()) {
			let z = with_styled(key, |s| s.orig.z.take()).flatten().unwrap_or(0.0);
			let _: () = msg!(layer, "setZPosition:", z => f64; -> ());
		}
	}
}

/// BD's values on the view (where they aren't already).
unsafe fn assert(v: Id) {
	let key = v as usize;
	let Some((w, pad, backdrop, fill, stroke)) = with_styled(key, |s| {
		let w = wants(&s.look);
		// (the backdrop: the sheet's background, else Phoenix's)
		let fill = match s.look.background {
			Some(c) => Some(unsafe { cgcolor(c) }),
			None => match (s.orig.pad_background, s.orig.background) {
				(Some(c), _) if c != 0 => Some(c),
				(_, Some(c)) if !c.is_null() => Some(unsafe { msg!(c, "CGColor"; -> usize) }),
				_ => None,
			},
		};
		let stroke = s
			.look
			.border
			.filter(|b| b.uniform() && b.width[0] > 0.0)
			.map(|b| (b.width[0], b.color[0]));
		(w, s.orig.pad, s.orig.backdrop, fill, stroke)
	}) else {
		return;
	};
	unsafe {
		let layer: Id = msg!(v, "layer"; -> Id);
		let was = AT_WRITE.with(|w| w.replace(true));
		if let Some(bg) = w.background {
			let c: usize = bg.map(|c| cgcolor(c)).unwrap_or(0);
			let now: usize = msg!(layer, "backgroundColor"; -> usize);
			if !cg_same(now, c) {
				let ui: Id = match bg {
					Some(c) => uicolor(c),
					None => msg!(objc::class("UIColor"), "clearColor"; -> Id),
				};
				let _: () = msg!(v, "setBackgroundColor:", ui => Id; -> ());
			}
			if let Some(p) = pad {
				let now: usize = msg!(p, "backgroundColor"; -> usize);
				if !cg_same(now, c) {
					let _: () = msg!(p, "setBackgroundColor:", c => usize; -> ());
				}
			}
		}
		if let Some(r) = w.corner_radius
			&& msg!(layer, "cornerRadius"; -> f64) != r
		{
			let _: () = msg!(layer, "setCornerRadius:", r => f64; -> ());
		}
		if let Some(m) = w.masked_corners
			&& msg!(layer, "maskedCorners"; -> usize) != m
		{
			let _: () = msg!(layer, "setMaskedCorners:", m => usize; -> ());
		}
		if let Some(m) = w.masks
			&& msg!(layer, "masksToBounds"; -> bool) != m
		{
			let _: () = msg!(layer, "setMasksToBounds:", m => bool; -> ());
		}
		if let Some(bw) = w.border_width
			&& msg!(layer, "borderWidth"; -> f64) != bw
		{
			let _: () = msg!(layer, "setBorderWidth:", bw => f64; -> ());
		}
		if let Some(c) = w.border_color {
			let c = cgcolor(c);
			if !cg_same(msg!(layer, "borderColor"; -> usize), c) {
				let _: () = msg!(layer, "setBorderColor:", c => usize; -> ());
			}
		}
		if let Some(o) = w.shadow_opacity
			&& msg!(layer, "shadowOpacity"; -> f32) != o
		{
			let _: () = msg!(layer, "setShadowOpacity:", o => f32; -> ());
		}
		if let Some(o) = w.opacity
			&& msg!(layer, "opacity"; -> f32) != o
		{
			let _: () = msg!(layer, "setOpacity:", o => f32; -> ());
		}
		if let Some(h) = w.hidden
			&& msg!(layer, "isHidden"; -> bool) != h
		{
			let _: () = msg!(layer, "setHidden:", h => bool; -> ());
		}
		if let Some(z) = w.z
			&& msg!(layer, "zPosition"; -> f64) != z
		{
			let _: () = msg!(layer, "setZPosition:", z => f64; -> ());
		}
		if let Some(b) = backdrop {
			let _: () = msg!(b, "setFillColor:", fill.unwrap_or(0) => usize; -> ());
			match stroke {
				Some((lw, c)) => {
					let _: () = msg!(b, "setStrokeColor:", cgcolor(c) => usize; -> ());
					let _: () = msg!(b, "setLineWidth:", lw as f64 => f64; -> ());
				}
				None => {
					let _: () = msg!(b, "setStrokeColor:", 0usize => usize; -> ());
					let _: () = msg!(b, "setLineWidth:", 0.0f64 => f64; -> ());
				}
			}
		}
		AT_WRITE.with(|w| w.set(was));
	}
}

fn cg_same(a: usize, b: usize) -> bool {
	a == b || (a != 0 && b != 0 && unsafe { CGColorEqualToColor(a as *const c_void, b as *const c_void) })
}

/// Phoenix writing a property of a styled view's layer (the hooks): kept
/// as Phoenix's, and BD's goes on instead (None: Phoenix's goes on).
pub enum Write {
	CornerRadius(f64),
	MaskedCorners(usize),
	MasksToBounds(bool),
	BorderWidth(f64),
	BorderColor(usize),
	ShadowOpacity(f32),
	Opacity(f32),
	Hidden(bool),
	ZPosition(f64),
	/// a `PaddingClipLayer`'s
	Background(usize),
}

pub unsafe fn phoenix_write(layer: usize, w: Write) -> Option<Write> {
	let (key, role) = LAYERS.with(|l| l.try_borrow().ok()?.get(&layer).copied())?;
	let (out, refill) = with_styled(key, |s| {
		let want = wants(&s.look);
		let o = &mut s.orig;
		let out = match (role, w) {
			(Role::Own, Write::CornerRadius(x)) => want.corner_radius.map(|r| {
				o.corner_radius = Some(x);
				Write::CornerRadius(r)
			}),
			(Role::Own, Write::MaskedCorners(x)) => want.masked_corners.map(|m| {
				o.masked_corners = Some(x);
				Write::MaskedCorners(m)
			}),
			(Role::Own, Write::MasksToBounds(x)) => {
				o.masks = Some(x);
				want.masks.map(Write::MasksToBounds)
			}
			(Role::Own, Write::BorderWidth(x)) => want.border_width.map(|b| {
				o.border_width = Some(x);
				Write::BorderWidth(b)
			}),
			(Role::Own, Write::BorderColor(x)) => want.border_width.map(|_| {
				unsafe { keep_cg(&mut o.border_color, x) };
				Write::BorderColor(want.border_color.map(|c| unsafe { cgcolor(c) }).unwrap_or(0))
			}),
			(Role::Own, Write::ShadowOpacity(x)) => want.shadow_opacity.map(|v| {
				o.shadow_opacity = Some(x);
				Write::ShadowOpacity(v)
			}),
			(Role::Own, Write::Opacity(x)) => want.opacity.map(|v| {
				o.opacity = Some(x);
				Write::Opacity(v)
			}),
			(Role::Own, Write::Hidden(x)) => want.hidden.map(|v| {
				// (UIKit hiding the cell of a row BD collapsed is BD's doing:
				// kept as Phoenix's, the row stayed hidden once the rule went)
				if !(x && unsafe { super::collapse::is_collapsed_cell(key as Id) }) {
					o.hidden = Some(x);
				}
				Write::Hidden(v)
			}),
			(Role::Own, Write::ZPosition(x)) => want.z.map(|v| {
				o.z = Some(x);
				Write::ZPosition(v)
			}),
			(Role::Pad, Write::Background(x)) => want.background.map(|b| {
				unsafe { keep_cg(&mut o.pad_background, x) };
				Write::Background(b.map(|c| unsafe { cgcolor(c) }).unwrap_or(0))
			}),
			_ => None,
		};
		// (Phoenix's background changed under BD's backdrop)
		let refill = matches!(out, Some(Write::Background(_))) && o.backdrop.is_some() && s.look.background.is_none();
		(out, refill)
	})?;
	if refill {
		unsafe { assert(key as Id) };
	}
	out
}

/// Phoenix setting a styled view's background (the hook on
/// `setBackgroundColor:`): kept for later, and what goes on instead.
pub unsafe fn phoenix_background(key: usize, c: Id) -> Option<Id> {
	let (bg, refill) = with_styled(key, |s| {
		let bg = wants(&s.look).background?;
		unsafe { keep(&mut s.orig.background, c) };
		Some((bg, s.orig.backdrop.is_some() && s.look.background.is_none()))
	})??;
	unsafe {
		if refill {
			assert(key as Id);
		}
		Some(match bg {
			Some(c) => uicolor(c),
			None => msg!(objc::class("UIColor"), "clearColor"; -> Id),
		})
	}
}

// ------------------------------------------------------------------ BD's layers

/// Borders: one width and colour all round is the layer's own; different
/// sides are four layers of BD's. Phoenix's `BorderLayer`s hide under it.
unsafe fn border_layers(layer: Id, key: usize, look: &Look) {
	unsafe {
		let (sides, hidden) =
			with_styled(key, |s| (std::mem::take(&mut s.orig.sides), std::mem::take(&mut s.orig.hidden_layers))).unwrap_or_default();
		for l in sides {
			let _: () = msg!(l, "removeFromSuperlayer"; -> ());
			release(l);
		}
		for l in hidden {
			let _: () = msg!(l, "setHidden:", false => bool; -> ());
			release(l);
		}
		let Some(b) = look.border else { return };
		let subs: Id = msg!(layer, "sublayers"; -> Id);
		let n: usize = if subs.is_null() { 0 } else { msg!(subs, "count"; -> usize) };
		let mut hid = vec![];
		for i in 0..n {
			let l: Id = msg!(subs, "objectAtIndex:", i => usize; -> Id);
			if objc::class_name(objc::object_getClass(l)).ends_with("BorderLayer") && !msg!(l, "isHidden"; -> bool) {
				let _: Id = msg!(l, "retain"; -> Id);
				let _: () = msg!(l, "setHidden:", true => bool; -> ());
				hid.push(l);
			}
		}
		let varied_r = look.radius.is_some_and(|r| varied(&r));
		let mut made = vec![];
		if !b.uniform() || (varied_r && b.width[0] == 0.0) {
			for k in 0..4 {
				let l = new_layer("CALayer", "bd.border");
				let _: () = msg!(l, "setBackgroundColor:", cgcolor(b.color[k]) => usize; -> ());
				let _: () = msg!(l, "setZPosition:", 10_000.0f64 => f64; -> ());
				let _: () = msg!(layer, "addSublayer:", l => Id; -> ());
				made.push(l);
			}
		}
		with_styled(key, |s| {
			s.orig.hidden_layers = hid;
			s.orig.sides = made;
		});
	}
}

/// Different corner radii: the background as a shape under the content
/// (`backdrop`), and a mask of the same shape when the view clips (by the
/// sheet's `overflow`, else Phoenix's own clipping).
unsafe fn shape_layers(layer: Id, key: usize, look: &Look) {
	unsafe {
		let (b, m, phoenix_mask, phoenix_clips) = with_styled(key, |s| {
			(
				s.orig.backdrop.take(),
				s.orig.mask.take(),
				s.orig.phoenix_mask,
				s.orig.masks.unwrap_or(false),
			)
		})
		.unwrap_or_default();
		if let Some(b) = b {
			let _: () = msg!(b, "removeFromSuperlayer"; -> ());
			release(b);
		}
		if let Some(m) = m {
			let _: () = msg!(layer, "setMask:", phoenix_mask.unwrap_or(std::ptr::null_mut()) => Id; -> ());
			release(m);
		}
		if !look.radius.is_some_and(|r| varied(&r)) {
			return;
		}
		let b = new_layer("CAShapeLayer", "bd.backdrop");
		let _: () = msg!(layer, "insertSublayer:atIndex:", b => Id, 0u32 => u32; -> ());
		let m = look.clip.unwrap_or(phoenix_clips).then(|| {
			let m = new_layer("CAShapeLayer", "bd.mask");
			let _: () = msg!(layer, "setMask:", m => Id; -> ());
			m
		});
		with_styled(key, |s| {
			s.orig.backdrop = Some(b);
			s.orig.mask = m;
		});
	}
}

/// The layers beside the view: its shadow under it, `::before`/`::after`
/// over it.
unsafe fn outsets(v: Id, key: usize, look: &Look) {
	unsafe {
		let (under, over, gens) =
			with_styled(key, |s| (s.orig.under.take(), s.orig.over.take(), std::mem::take(&mut s.orig.generated))).unwrap_or_default();
		for l in [under, over].into_iter().flatten().chain(gens) {
			let _: () = msg!(l, "removeFromSuperlayer"; -> ());
			release(l);
		}
		let under = look.shadow.map(|_| new_layer("CALayer", "bd.shadow"));
		let over = (!look.generated.is_empty()).then(|| new_layer("CALayer", "bd.over"));
		let gens = match over {
			Some(o) => generated(v, o, &look.generated),
			None => vec![],
		};
		let any = under.is_some() || over.is_some();
		with_styled(key, |s| {
			s.orig.under = under;
			s.orig.over = over;
			s.orig.generated = gens;
		});
		OUTSETS.with(|o| {
			let mut o = o.borrow_mut();
			if any {
				o.insert(key);
			} else {
				o.remove(&key);
			}
		});
	}
}

/// `::before`/`::after` boxes as text layers in `parent` (sized here,
/// placed on layout).
unsafe fn generated(v: Id, parent: Id, g: &[Generated]) -> Vec<Id> {
	unsafe {
		let scale: f64 = {
			let w: Id = msg!(v, "window"; -> Id);
			let sc: Id = if w.is_null() { std::ptr::null_mut() } else { msg!(w, "screen"; -> Id) };
			if sc.is_null() { 3.0 } else { msg!(sc, "scale"; -> f64) }
		};
		let mut made = vec![];
		for b in g {
			let l = new_layer("CATextLayer", if b.after { "bd.after" } else { "bd.before" });
			let base: Id = msg!(objc::class("UIFont"), "systemFontOfSize:", 14.0f64 => f64; -> Id);
			let attrs: Id = msg!(objc::class("NSDictionary"), "dictionaryWithObject:forKey:", base => Id, objc::nsstring("NSFont") => Id; -> Id);
			let s: Id = msg!(msg!(objc::class("NSAttributedString"), "alloc"; -> Id), "initWithString:attributes:", objc::nsstring(&b.text) => Id, attrs => Id; -> Id);
			let mut tl = b.text_look.clone();
			if tl.color.is_none() {
				tl.color = Some([1.0, 1.0, 1.0, 1.0]);
			}
			let styled = text::restyled(s, &tl);
			release(s);
			let _: () = msg!(l, "setString:", styled => Id; -> ());
			let size: CGSize = msg!(styled, "size"; -> CGSize);
			release(styled);
			let _: () = msg!(l, "setContentsScale:", scale => f64; -> ());
			if let Some(bg) = b.background {
				let _: () = msg!(l, "setBackgroundColor:", cgcolor(bg) => usize; -> ());
			}
			let _: () = msg!(l, "setCornerRadius:", b.radius as f64 => f64; -> ());
			if let Some(o) = b.opacity {
				let _: () = msg!(l, "setOpacity:", o => f32; -> ());
			}
			let _: () = msg!(l, "setAlignmentMode:", objc::nsstring("center") => Id; -> ());
			// (the text sits in the padding: the layer's size includes it)
			let p = b.padding;
			let w = size.w.ceil() + (p[1] + p[3]) as f64;
			let h = size.h.ceil() + (p[0] + p[2]) as f64;
			let _: () = msg!(l, "setBounds:", CGRect { x: 0.0, y: 0.0, w, h } => CGRect; -> ());
			let _: () = msg!(parent, "addSublayer:", l => Id; -> ());
			made.push(l);
		}
		made
	}
}

/// A path round `r` (top-left, top-right, bottom-right, bottom-left) in
/// `b`, inset by `inset` (+1 retained).
unsafe fn rounded(b: CGRect, r: [f32; 4], inset: f64) -> *mut c_void {
	unsafe {
		let p = CGPathCreateMutable();
		let n = std::ptr::null();
		let (x0, y0, x1, y1) = (inset, inset, b.w - inset, b.h - inset);
		let (w, h) = ((x1 - x0).max(0.0), (y1 - y0).max(0.0));
		let [tl, tr, br, bl] = r.map(|x| ((x as f64) - inset).max(0.0).min(w / 2.0).min(h / 2.0));
		CGPathMoveToPoint(p, n, x0 + tl, y0);
		CGPathAddLineToPoint(p, n, x1 - tr, y0);
		CGPathAddArcToPoint(p, n, x1, y0, x1, y0 + tr, tr);
		CGPathAddLineToPoint(p, n, x1, y1 - br);
		CGPathAddArcToPoint(p, n, x1, y1, x1 - br, y1, br);
		CGPathAddLineToPoint(p, n, x0 + bl, y1);
		CGPathAddArcToPoint(p, n, x0, y1, x0, y1 - bl, bl);
		CGPathAddLineToPoint(p, n, x0, y0 + tl);
		CGPathAddArcToPoint(p, n, x0, y0, x0 + tl, y0, tl);
		CGPathCloseSubpath(p);
		p
	}
}

/// Place BD's layers on the view's box (after it's laid out or moved).
pub unsafe fn layout(v: Id) {
	let key = v as usize;
	struct L {
		sides: Vec<Id>,
		mask: Option<Id>,
		backdrop: Option<Id>,
		under: Option<Id>,
		over: Option<Id>,
		gens: Vec<Id>,
		look: Look,
		phoenix_radius: f64,
	}
	let Some(l) = with_styled(key, |s| {
		let o = &s.orig;
		if o.sides.is_empty() && o.mask.is_none() && o.backdrop.is_none() && o.under.is_none() && o.over.is_none() {
			return None;
		}
		Some(L {
			sides: o.sides.clone(),
			mask: o.mask,
			backdrop: o.backdrop,
			under: o.under,
			over: o.over,
			gens: o.generated.clone(),
			look: s.look.clone(),
			phoenix_radius: o.corner_radius.unwrap_or(-1.0),
		})
	})
	.flatten() else {
		return;
	};
	unsafe {
		let layer: Id = msg!(v, "layer"; -> Id);
		let b: CGRect = msg!(layer, "bounds"; -> CGRect);
		let b = CGRect { x: 0.0, y: 0.0, ..b };
		if let Some(bd) = l.look.border
			&& l.sides.len() == 4
		{
			let [t, r, bo, le] = bd.width.map(f64::from);
			let frames = [
				CGRect {
					x: 0.0,
					y: 0.0,
					w: b.w,
					h: t,
				},
				CGRect {
					x: b.w - r,
					y: 0.0,
					w: r,
					h: b.h,
				},
				CGRect {
					x: 0.0,
					y: b.h - bo,
					w: b.w,
					h: bo,
				},
				CGRect {
					x: 0.0,
					y: 0.0,
					w: le,
					h: b.h,
				},
			];
			for (s, f) in l.sides.iter().zip(frames) {
				let _: () = msg!(*s, "setFrame:", f => CGRect; -> ());
			}
		}
		// (the box's corners: the sheet's, else Phoenix's own radius)
		let radii = l.look.radius.unwrap_or_else(|| {
			let r = if l.phoenix_radius >= 0.0 {
				l.phoenix_radius
			} else {
				msg!(layer, "cornerRadius"; -> f64)
			};
			[r as f32; 4]
		});
		if let Some(m) = l.mask {
			let p = rounded(b, radii, 0.0);
			let _: () = msg!(m, "setFrame:", b => CGRect; -> ());
			let _: () = msg!(m, "setPath:", p => *mut c_void; -> ());
			CGPathRelease(p);
		}
		if let Some(d) = l.backdrop {
			// (a stroke is centred on the path: in by half its width)
			let lw = l.look.border.filter(|bd| bd.uniform()).map(|bd| bd.width[0] as f64).unwrap_or(0.0);
			let p = rounded(b, radii, lw / 2.0);
			let _: () = msg!(d, "setFrame:", b => CGRect; -> ());
			let _: () = msg!(d, "setPath:", p => *mut c_void; -> ());
			CGPathRelease(p);
		}
		if l.under.is_some() || l.over.is_some() {
			let sup: Id = msg!(layer, "superlayer"; -> Id);
			let frame: CGRect = msg!(layer, "frame"; -> CGRect);
			let hidden: bool = msg!(layer, "isHidden"; -> bool);
			let opacity: f32 = msg!(layer, "opacity"; -> f32);
			let z: f64 = msg!(layer, "zPosition"; -> f64);
			for (c, above) in [(l.under, false), (l.over, true)] {
				let Some(c) = c else { continue };
				beside(c, layer, sup, above);
				let _: () = msg!(c, "setFrame:", frame => CGRect; -> ());
				let _: () = msg!(c, "setHidden:", hidden => bool; -> ());
				let _: () = msg!(c, "setOpacity:", opacity => f32; -> ());
				let _: () = msg!(c, "setZPosition:", z => f64; -> ());
			}
			if let (Some(u), Some(sh)) = (l.under, l.look.shadow) {
				let p = rounded(b, radii, 0.0);
				let _: () = msg!(u, "setShadowPath:", p => *mut c_void; -> ());
				CGPathRelease(p);
				let _: () = msg!(u, "setShadowColor:", cgcolor([sh.color[0], sh.color[1], sh.color[2], 1.0]) => usize; -> ());
				let _: () = msg!(u, "setShadowOffset:", CGSize { w: sh.x as f64, h: sh.y as f64 } => CGSize; -> ());
				let _: () = msg!(u, "setShadowRadius:", (sh.blur / 2.0) as f64 => f64; -> ());
				let _: () = msg!(u, "setShadowOpacity:", sh.color[3] => f32; -> ());
				// (CSS draws a shadow only outside the box: not behind a
				// see-through background)
				let mut m: Id = msg!(u, "mask"; -> Id);
				if m.is_null() {
					m = new_layer("CAShapeLayer", "bd.shadow-mask");
					let _: () = msg!(m, "setFillRule:", objc::nsstring("even-odd") => Id; -> ());
					let _: () = msg!(u, "setMask:", m => Id; -> ());
					release(m);
				}
				let reach = (sh.blur as f64) * 2.0 + (sh.x.abs().max(sh.y.abs()) as f64) + 4.0;
				let p = CGPathCreateMutable();
				CGPathAddRect(
					p,
					std::ptr::null(),
					CGRect {
						x: -reach,
						y: -reach,
						w: b.w + reach * 2.0,
						h: b.h + reach * 2.0,
					},
				);
				let inner = rounded(b, radii, 0.0);
				CGPathAddPath(p, std::ptr::null(), inner);
				CGPathRelease(inner);
				let _: () = msg!(m, "setFrame:", b => CGRect; -> ());
				let _: () = msg!(m, "setPath:", p => *mut c_void; -> ());
				CGPathRelease(p);
			}
		}
		for (gl, g) in l.gens.iter().zip(&l.look.generated) {
			let lb: CGRect = msg!(*gl, "bounds"; -> CGRect);
			let [top, right, bottom, left] = g.at.map(|x| x.map(f64::from));
			let x = match (left, right) {
				(Some(le), _) => le,
				(None, Some(r)) => b.w - r - lb.w,
				_ => 0.0,
			};
			let y = match (top, bottom) {
				(Some(t), _) => t,
				(None, Some(bo)) => b.h - bo - lb.h,
				_ => 0.0,
			};
			let _: () = msg!(*gl, "setFrame:", CGRect { x, y, w: lb.w, h: lb.h } => CGRect; -> ());
		}
	}
}

/// `c` just under (or over) `layer` in its parent.
unsafe fn beside(c: Id, layer: Id, sup: Id, above: bool) {
	unsafe {
		let cur: Id = msg!(c, "superlayer"; -> Id);
		if sup.is_null() {
			if !cur.is_null() {
				let _: () = msg!(c, "removeFromSuperlayer"; -> ());
			}
			return;
		}
		if cur == sup {
			let subs: Id = msg!(sup, "sublayers"; -> Id);
			let at: usize = msg!(subs, "indexOfObjectIdenticalTo:", layer => Id; -> usize);
			let mine: usize = msg!(subs, "indexOfObjectIdenticalTo:", c => Id; -> usize);
			if (above && mine == at + 1) || (!above && mine + 1 == at) {
				return;
			}
		}
		let _: Id = msg!(c, "retain"; -> Id);
		let _: () = msg!(c, "removeFromSuperlayer"; -> ());
		if above {
			let _: () = msg!(sup, "insertSublayer:above:", c => Id, layer => Id; -> ());
		} else {
			let _: () = msg!(sup, "insertSublayer:below:", c => Id, layer => Id; -> ());
		}
		release(c);
	}
}

/// `parent` laid out its subviews: BD's layers beside them follow.
pub unsafe fn follow(parent: Id) {
	let kids: Vec<usize> = OUTSETS.with(|o| o.try_borrow().map(|o| o.iter().copied().collect()).unwrap_or_default());
	for k in kids {
		unsafe {
			if msg!(k as Id, "superview"; -> Id) == parent {
				layout(k as Id);
			}
		}
	}
}

/// Every view with layers beside it (before a frame is shown: Phoenix may
/// have moved one without laying it out).
pub unsafe fn follow_all() {
	let kids: Vec<usize> = OUTSETS.with(|o| o.try_borrow().map(|o| o.iter().copied().collect()).unwrap_or_default());
	for k in kids {
		unsafe { layout(k as Id) };
	}
}

pub fn has_outsets() -> bool {
	OUTSETS.with(|o| o.try_borrow().map(|o| !o.is_empty()).unwrap_or(false))
}

// ------------------------------------------------------------------ text

/// A `TextBox`'s text in the look (or Phoenix's back). Phoenix putting in
/// new text is noticed here (it isn't BD's copy any more) and styled too;
/// `force`: the look changed, restyle Phoenix's text even if BD's copy is on.
pub unsafe fn text_box(v: Id, key: usize, look: &Look, force: bool) {
	unsafe {
		let now: Id = msg!(v, "attributedText"; -> Id);
		let (ours, phoenix) = with_styled(key, |s| (s.orig.text_ours, s.orig.text)).unwrap_or((None, None));
		let is_ours = ours.is_some_and(|o| o == now || (!now.is_null() && msg!(now, "isEqualToAttributedString:", o => Id; -> bool)));
		let was = AT_WRITE.with(|w| w.replace(true));
		if look.styles_text() {
			let base = if is_ours { phoenix.unwrap_or(std::ptr::null_mut()) } else { now };
			if (!is_ours || force) && !base.is_null() {
				let _: Id = msg!(base, "retain"; -> Id);
				let copy = text::restyled(base, &look.text);
				let _: () = msg!(v, "setAttributedText:", copy => Id; -> ());
				with_styled(key, |s| {
					keep(&mut s.orig.text, base);
					keep(&mut s.orig.text_ours, copy);
				});
				release(copy);
				release(base);
			}
		} else {
			if is_ours
				&& let Some(p) = phoenix
				&& !p.is_null()
			{
				let _: () = msg!(v, "setAttributedText:", p => Id; -> ());
			}
			with_styled(key, |s| {
				release(s.orig.text.take().unwrap_or(std::ptr::null_mut()));
				release(s.orig.text_ours.take().unwrap_or(std::ptr::null_mut()));
			});
		}
		fit_text(v, key, look);
		AT_WRITE.with(|w| w.set(was));
	}
}

/// Phoenix sized the label for its own font: with a bigger font, letter
/// spacing or another face, the label grows to fit (one line: wider; more:
/// taller), from where Phoenix put it. Phoenix lays out in Rust and can't
/// be asked to make room, so what's next to it doesn't move. Phoenix's
/// frame is back when the style stops changing the text's size.
pub unsafe fn fit_text(v: Id, key: usize, look: &Look) {
	let t = &look.text;
	let sized =
		t.size.is_some() || t.weight.is_some() || t.family.is_some() || t.italic.is_some() || t.letter_spacing.is_some() || t.line_height.is_some();
	unsafe {
		let f: CGRect = msg!(v, "frame"; -> CGRect);
		let Some((fit, phoenix_text, ours)) = with_styled(key, |s| (s.orig.fit, s.orig.text, s.orig.text_ours)) else {
			return;
		};
		// (Phoenix's frame: the one it set, unless it's still the one BD set)
		let base = match fit {
			Some((p, mine)) if same(f, mine) => p,
			_ => f,
		};
		let target = match (sized, ours, phoenix_text) {
			(true, Some(o), Some(p)) if !o.is_null() && !p.is_null() => {
				let mine: CGSize = msg!(o, "size"; -> CGSize);
				let theirs: CGSize = msg!(p, "size"; -> CGSize);
				let mut r = base;
				if theirs.h >= base.h * 0.6 {
					// (one line)
					r.w = base.w.max(mine.w.ceil());
					r.h = base.h.max(mine.h.ceil());
				} else {
					let b: CGRect = msg!(o, "boundingRectWithSize:options:context:",
						CGSize { w: base.w, h: f64::MAX } => CGSize, 1usize => usize, std::ptr::null_mut::<c_void>() => *mut c_void; -> CGRect);
					r.h = base.h.max(b.h.ceil());
				}
				Some(r)
			}
			_ => None,
		};
		let was = AT_WRITE.with(|w| w.replace(true));
		match target {
			Some(r) if !same(r, base) => {
				with_styled(key, |s| s.orig.fit = Some((base, r)));
				if !same(r, f) {
					let _: () = msg!(v, "setFrame:", r => CGRect; -> ());
				}
			}
			_ => {
				if let Some((p, mine)) = with_styled(key, |s| s.orig.fit.take()).flatten()
					&& same(f, mine)
				{
					let _: () = msg!(v, "setFrame:", p => CGRect; -> ());
				}
			}
		}
		AT_WRITE.with(|w| w.set(was));
	}
}

fn same(a: CGRect, b: CGRect) -> bool {
	(a.x - b.x).abs() < 0.01 && (a.y - b.y).abs() < 0.01 && (a.w - b.w).abs() < 0.01 && (a.h - b.h).abs() < 0.01
}

/// A text field: `textColor` and `font`.
unsafe fn input(v: Id, key: usize, look: &Look) {
	unsafe {
		if !msg!(v, "respondsToSelector:", objc::sel("setTextColor:") => objc::Sel; -> bool) {
			return;
		}
		let t = &look.text;
		let styled = *t != Default::default();
		let (c0, f0) = with_styled(key, |s| {
			if s.orig.input.is_none() && styled {
				let c: Id = msg!(v, "textColor"; -> Id);
				let f: Id = msg!(v, "font"; -> Id);
				for o in [c, f] {
					if !o.is_null() {
						let _: Id = msg!(o, "retain"; -> Id);
					}
				}
				s.orig.input = Some((c, f));
			}
			s.orig.input
		})
		.flatten()
		.unwrap_or((std::ptr::null_mut(), std::ptr::null_mut()));
		let c = t.color.map(uicolor).unwrap_or(c0);
		if !c.is_null() {
			let _: () = msg!(v, "setTextColor:", c => Id; -> ());
		}
		let f = if t.size.is_some() || t.weight.is_some() || t.family.is_some() || t.italic.is_some() {
			text::font(f0, t)
		} else {
			f0
		};
		if !f.is_null() {
			let _: () = msg!(v, "setFont:", f => Id; -> ());
		}
	}
}

// ------------------------------------------------------------------ forgetting

/// Let go of everything kept for a view no longer styled (Phoenix's values
/// are already back).
pub unsafe fn drop_orig(o: &mut Orig) {
	unsafe {
		LAYERS.with(|l| {
			let mut l = l.borrow_mut();
			l.remove(&o.layer);
			if let Some(p) = o.pad {
				l.remove(&(p as usize));
			}
		});
		OUTSETS.with(|s| s.borrow_mut().remove(&o.view));
		for l in [o.under.take(), o.over.take(), o.backdrop.take(), o.mask.take()]
			.into_iter()
			.flatten()
			.chain(o.sides.drain(..))
			.chain(o.generated.drain(..))
		{
			let _: () = msg!(l, "removeFromSuperlayer"; -> ());
			release(l);
		}
		for c in [
			o.background.take(),
			o.text.take(),
			o.text_ours.take(),
			o.phoenix_mask.take(),
			o.pad.take(),
		]
		.into_iter()
		.flatten()
		.chain(o.hidden_layers.drain(..))
		{
			release(c);
		}
		for c in [o.pad_background.take(), o.border_color.take()].into_iter().flatten() {
			if c != 0 {
				CGColorRelease(c as *const c_void);
			}
		}
		if let Some((c, f)) = o.input.take() {
			release(c);
			release(f);
		}
		if o.view != 0 {
			release(o.view as Id);
			o.view = 0;
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::theme::look::Border;

	#[test]
	fn radii() {
		assert!(!varied(&[8.0; 4]));
		// (one radius on some corners: the layer's own, with masked corners)
		assert!(!varied(&[8.0, 0.0, 8.0, 0.0]));
		assert!(varied(&[20.0, 4.0, 20.0, 4.0]));
		let w = wants(&Look {
			radius: Some([8.0, 8.0, 0.0, 0.0]),
			..Default::default()
		});
		assert_eq!(w.corner_radius, Some(8.0));
		assert_eq!(w.masked_corners, Some(1 | 2));
		assert_eq!(w.background, None);
	}

	#[test]
	fn mixed_radii_paint_the_background_as_a_shape() {
		let look = Look {
			background: Some([0.0, 0.0, 1.0, 1.0]),
			radius: Some([20.0, 4.0, 20.0, 4.0]),
			border: Some(Border {
				width: [2.0; 4],
				color: [[1.0; 4]; 4],
			}),
			..Default::default()
		};
		let w = wants(&look);
		assert_eq!(w.background, Some(None), "the view's own background clear");
		assert_eq!(w.corner_radius, Some(0.0));
		assert_eq!(w.border_width, Some(0.0), "the backdrop strokes it");
	}

	#[test]
	fn nothing_styled_wants_nothing() {
		assert!(wants(&Look::default()) == Wants::default());
		let w = wants(&Look {
			hidden: true,
			opacity: Some(0.5),
			..Default::default()
		});
		assert_eq!(w.hidden, Some(true));
		assert_eq!(w.opacity, Some(0.5));
		assert_eq!(w.corner_radius, None);
	}
}
