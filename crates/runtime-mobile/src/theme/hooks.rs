//! The UIKit methods BD listens on (by Objective-C name).
//!
//! - `-[UIView setBackgroundColor:]`: Phoenix setting a styled view's
//!   background gets the sheet's instead (kept as Phoenix's for later)
//! - `-[UIView layoutSublayersOfLayer:]`: after a view is laid out, BD's
//!   layers on it follow its new size; a host view BD hasn't styled yet
//!   asks for a pass before the frame is shown
//! - `-[TextBox drawTextInRect:]`: new text Phoenix put in a styled label is
//!   styled before it's drawn
//! - `-[UIApplication sendEvent:]`: touches, for `:active`
//! - `CALayer`'s setters of what a look styles (corner radius, border,
//!   shadow, opacity, hidden, z) and `PaddingClipLayer`'s background:
//!   Phoenix's write on a styled view's layer is kept, BD's goes on (see
//!   `apply::phoenix_write`)

use super::tree::{self, ACTIVE};
use super::{AT_WRITE, CACHE, STYLED, apply};
use betterdiscord::apple::objc::{self, Id, Imp, Sel};
use betterdiscord::msg;
use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};

static SET_BG: AtomicUsize = AtomicUsize::new(0);
static LAYOUT: AtomicUsize = AtomicUsize::new(0);
static DRAW_TEXT: AtomicUsize = AtomicUsize::new(0);
static SEND_EVENT: AtomicUsize = AtomicUsize::new(0);

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
	x: f64,
	y: f64,
	w: f64,
	h: f64,
}

pub unsafe fn install() {
	unsafe {
		let p = objc::swizzle(objc::class("UIView"), "setBackgroundColor:", set_background_color as Imp, "v24@0:8@16");
		SET_BG.store(p as usize, Ordering::Release);
		let p = objc::swizzle(objc::class("UIView"), "layoutSublayersOfLayer:", layout_sublayers as Imp, "v24@0:8@16");
		LAYOUT.store(p as usize, Ordering::Release);
		let text = objc::class(&format!("{}7TextBox", super::HOST));
		if !text.is_null() {
			let p = objc::swizzle(text, "drawTextInRect:", draw_text as Imp, "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16");
			DRAW_TEXT.store(p as usize, Ordering::Release);
		}
		let p = objc::swizzle(objc::class("UIApplication"), "sendEvent:", send_event as Imp, "v24@0:8@16");
		SEND_EVENT.store(p as usize, Ordering::Release);
		let ca = objc::class("CALayer");
		for (sel, imp, types, slot) in [
			("setCornerRadius:", corner_radius as Imp, "v24@0:8d16", &CORNER_RADIUS),
			("setMaskedCorners:", masked_corners as Imp, "v24@0:8Q16", &MASKED_CORNERS),
			("setMasksToBounds:", masks_to_bounds as Imp, "v20@0:8B16", &MASKS_TO_BOUNDS),
			("setBorderWidth:", border_width as Imp, "v24@0:8d16", &BORDER_WIDTH),
			("setBorderColor:", border_color as Imp, "v24@0:8^{CGColor=}16", &BORDER_COLOR),
			("setShadowOpacity:", shadow_opacity as Imp, "v20@0:8f16", &SHADOW_OPACITY),
			("setOpacity:", opacity as Imp, "v20@0:8f16", &OPACITY),
			("setHidden:", hidden as Imp, "v20@0:8B16", &HIDDEN),
			("setZPosition:", z_position as Imp, "v24@0:8d16", &Z_POSITION),
		] {
			let p = objc::swizzle(ca, sel, imp, types);
			slot.store(p as usize, Ordering::Release);
		}
		let pad = objc::class(&format!("{}16PaddingClipLayer", super::HOST));
		if !pad.is_null() {
			let p = objc::swizzle(pad, "setBackgroundColor:", pad_background as Imp, "v24@0:8^{CGColor=}16");
			PAD_BACKGROUND.store(p as usize, Ordering::Release);
		}
	}
}

/// A `CALayer` setter: Phoenix's value kept, BD's written instead.
macro_rules! layer_hook {
	($name:ident, $slot:ident, $t:ty, $variant:ident) => {
		static $slot: AtomicUsize = AtomicUsize::new(0);
		unsafe extern "C" fn $name(this: Id, sel: Sel, x: $t) {
			let x = if AT_WRITE.with(|w| w.get()) {
				x
			} else {
				match unsafe { apply::phoenix_write(this as usize, apply::Write::$variant(x)) } {
					Some(apply::Write::$variant(y)) => y,
					_ => x,
				}
			};
			let f: unsafe extern "C" fn(Id, Sel, $t) = unsafe { std::mem::transmute($slot.load(Ordering::Acquire)) };
			unsafe { f(this, sel, x) };
		}
	};
}

layer_hook!(corner_radius, CORNER_RADIUS, f64, CornerRadius);
layer_hook!(masked_corners, MASKED_CORNERS, usize, MaskedCorners);
layer_hook!(masks_to_bounds, MASKS_TO_BOUNDS, bool, MasksToBounds);
layer_hook!(border_width, BORDER_WIDTH, f64, BorderWidth);
layer_hook!(border_color, BORDER_COLOR, usize, BorderColor);
layer_hook!(shadow_opacity, SHADOW_OPACITY, f32, ShadowOpacity);
layer_hook!(opacity, OPACITY, f32, Opacity);
layer_hook!(hidden_write, HIDDEN, bool, Hidden);

/// `setHidden:`: as the other setters, and a view Phoenix shows or hides
/// (a swipe uncovering the panel under the chat) is styled before the next
/// frame: a hidden view isn't in the style tree, so showing one adds
/// unstyled views without any layout pass to notice them, and hiding one
/// can change what `:has()` matches around it.
unsafe extern "C" fn hidden(this: Id, sel: Sel, x: bool) {
	if !AT_WRITE.with(|w| w.get()) && super::has_sheet() && unsafe { msg!(this, "isHidden"; -> bool) } != x {
		super::dirty();
	}
	unsafe { hidden_write(this, sel, x) };
}
layer_hook!(z_position, Z_POSITION, f64, ZPosition);
layer_hook!(pad_background, PAD_BACKGROUND, usize, Background);

type SetObj = unsafe extern "C" fn(Id, Sel, Id);

unsafe extern "C" fn set_background_color(this: Id, sel: Sel, c: Id) {
	let c = if AT_WRITE.with(|w| w.get()) {
		c
	} else {
		unsafe { apply::phoenix_background(this as usize, c) }.unwrap_or(c)
	};
	let f: SetObj = unsafe { std::mem::transmute(SET_BG.load(Ordering::Acquire)) };
	unsafe { f(this, sel, c) };
}

unsafe extern "C" fn layout_sublayers(this: Id, sel: Sel, layer: Id) {
	let f: SetObj = unsafe { std::mem::transmute(LAYOUT.load(Ordering::Acquire)) };
	unsafe { f(this, sel, layer) };
	if apply::has_outsets() {
		unsafe { apply::follow(this) };
	}
	let key = this as usize;
	let styled = STYLED.with(|m| {
		m.try_borrow()
			.ok()
			.and_then(|m| m.get(&key).map(|s| (s.kind, s.look.styles_text().then(|| s.look.clone()))))
	});
	if let Some((kind, text)) = styled {
		unsafe { apply::layout(this) };
		if kind == tree::Kind::Text
			&& let Some(look) = text
		{
			unsafe { apply::fit_text(this, key, &look) };
		}
	} else if super::has_sheet()
		&& tree::host_class(unsafe { objc::object_getClass(this) }).is_some()
		&& !CACHE.with(|c| c.try_borrow().map(|c| c.contains_key(&key)).unwrap_or(true))
	{
		super::dirty();
	}
}

type DrawRect = unsafe extern "C" fn(Id, Sel, CGRect);

unsafe extern "C" fn draw_text(this: Id, sel: Sel, r: CGRect) {
	let key = this as usize;
	let look = STYLED.with(|m| {
		m.try_borrow()
			.ok()
			.and_then(|m| m.get(&key).filter(|s| s.look.styles_text()).map(|s| s.look.clone()))
	});
	if let Some(look) = look {
		unsafe { apply::text_box(this, key, &look, false) };
	}
	let f: DrawRect = unsafe { std::mem::transmute(DRAW_TEXT.load(Ordering::Acquire)) };
	unsafe { f(this, sel, r) };
}

/// Touches: the host views under a finger (and their ancestors) are
/// `:active` until it lifts.
unsafe extern "C" fn send_event(this: Id, sel: Sel, e: Id) {
	unsafe {
		// (the inspector's picker takes touches while it's on)
		if super::inspect::pick_touch(e) {
			return;
		}
		// (UIEventTypeTouches = 0)
		if !e.is_null() && super::has_sheet() && msg!(e, "type"; -> isize) == 0 {
			let touches: Id = msg!(e, "allTouches"; -> Id);
			let all: Id = if touches.is_null() {
				std::ptr::null_mut()
			} else {
				msg!(touches, "allObjects"; -> Id)
			};
			let n: usize = if all.is_null() { 0 } else { msg!(all, "count"; -> usize) };
			let mut now = HashSet::new();
			for i in 0..n {
				let t: Id = msg!(all, "objectAtIndex:", i => usize; -> Id);
				// (began 0, moved 1, stationary 2; ended 3, cancelled 4)
				if msg!(t, "phase"; -> isize) > 2 {
					continue;
				}
				let mut v: Id = msg!(t, "view"; -> Id);
				while !v.is_null() {
					if tree::host_class(objc::object_getClass(v)).is_some() {
						now.insert(v as usize);
					}
					v = msg!(v, "superview"; -> Id);
				}
			}
			let changed = ACTIVE.with(|a| {
				let mut a = a.borrow_mut();
				let c = *a != now;
				*a = now;
				c
			});
			if changed {
				super::dirty();
			}
		}
		let f: SetObj = std::mem::transmute(SEND_EVENT.load(Ordering::Acquire));
		f(this, sel, e);
	}
}
