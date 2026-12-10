//! `display: none` gives the space back in Phoenix's rows and columns.
//!
//! Phoenix's Rust side sizes every box; the Swift host's `FlexBox` places
//! its children one after another (`row`, `gapX`/`gapY`) in
//! `layoutSubviews`, and leaves a hidden child out (0×0, no gap). What Rust
//! sized around a child BD hid doesn't change, though: a box holding it
//! keeps its width, and nothing next to it grows.
//!
//! So after Phoenix lays a `FlexBox` out, BD does what Rust would have done
//! without the hidden boxes: a child that held one (as Phoenix sized it)
//! gets that much smaller, the ones after it move back, and the room goes to
//! the child holding a text input (the message box), all the way down to the
//! input. With no input among them the room stays at the end.

use super::tree::CGRect;
use betterdiscord::apple::objc::{self, Class, Id, Imp, Sel};
use betterdiscord::msg;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_char, c_void};
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};

unsafe extern "C" {
	fn class_getInstanceVariable(cls: Class, name: *const c_char) -> *mut c_void;
	fn ivar_getOffset(ivar: *mut c_void) -> isize;
}

static FLEX_LAYOUT: AtomicUsize = AtomicUsize::new(0);
static STACK_LAYOUT: AtomicUsize = AtomicUsize::new(0);
static FLEX: AtomicUsize = AtomicUsize::new(0);
static STACK: AtomicUsize = AtomicUsize::new(0);
/// `FlexBox`'s `row` (Bool), `gapX`, `gapY` (CGFloat): offsets (-1: unknown)
static ROW_AT: AtomicIsize = AtomicIsize::new(-1);
static GAP_X_AT: AtomicIsize = AtomicIsize::new(-1);
static GAP_Y_AT: AtomicIsize = AtomicIsize::new(-1);

thread_local! {
	/// Views BD hid: their size as Phoenix had it (Phoenix lays them out
	/// 0×0 from then on)
	static SIZE: RefCell<HashMap<usize, (f64, f64)>> = RefCell::new(HashMap::new());
	/// Views BD made bigger: by how much (w, h), for their own layout to
	/// pass on
	static GROWN: RefCell<HashMap<usize, (f64, f64)>> = RefCell::new(HashMap::new());
	/// Views hidden as of the last pass
	static HIDDEN: RefCell<HashSet<usize>> = RefCell::new(HashSet::new());
	/// Frames BD set: (BD's, Phoenix's from before), so a layout that
	/// keeps BD's size starts from Phoenix's again
	static SET: RefCell<HashMap<usize, (CGRect, CGRect)>> = RefCell::new(HashMap::new());
}

pub unsafe fn install() {
	let flex = objc::class(&format!("{}7FlexBox", super::HOST));
	let stack = objc::class(&format!("{}8StackBox", super::HOST));
	if flex.is_null() {
		betterdiscord::status::set("theme.reflow", false, "FlexBox not found: hidden boxes keep their space");
		return;
	}
	let at = |name: &str| {
		let n = CString::new(name).unwrap();
		let iv = unsafe { class_getInstanceVariable(flex, n.as_ptr()) };
		if iv.is_null() { -1 } else { unsafe { ivar_getOffset(iv) } }
	};
	let (row, gx, gy) = (at("row"), at("gapX"), at("gapY"));
	if row < 0 || gx < 0 || gy < 0 {
		betterdiscord::status::set(
			"theme.reflow",
			false,
			format!("FlexBox's row/gapX/gapY not found ({row}, {gx}, {gy}): hidden boxes keep their space"),
		);
		return;
	}
	ROW_AT.store(row, Ordering::Release);
	GAP_X_AT.store(gx, Ordering::Release);
	GAP_Y_AT.store(gy, Ordering::Release);
	FLEX.store(flex as usize, Ordering::Release);
	unsafe {
		let p = objc::swizzle(flex, "layoutSubviews", flex_layout as Imp, "v16@0:8");
		FLEX_LAYOUT.store(p as usize, Ordering::Release);
		if !stack.is_null() {
			STACK.store(stack as usize, Ordering::Release);
			let p = objc::swizzle(stack, "layoutSubviews", stack_layout as Imp, "v16@0:8");
			STACK_LAYOUT.store(p as usize, Ordering::Release);
		}
	}
	betterdiscord::status::set(
		"theme.reflow",
		true,
		format!("FlexBox hooked (row +{row}, gaps +{gx}/+{gy}): hidden boxes give their space back"),
	);
}

/// After a pass: the views hidden now. Those newly hidden keep their size
/// as Phoenix had it; the boxes around the ones that changed lay out again.
pub unsafe fn update(hidden: &[Id]) {
	let now: HashSet<usize> = hidden.iter().map(|&v| v as usize).collect();
	let changed: Vec<usize> = HIDDEN.with(|h| {
		let mut h = h.borrow_mut();
		let c = h.symmetric_difference(&now).copied().collect();
		*h = now.clone();
		c
	});
	SIZE.with(|s| {
		let mut s = s.borrow_mut();
		s.retain(|k, _| now.contains(k));
		for &v in hidden {
			let r: CGRect = unsafe { msg!(v, "frame"; -> CGRect) };
			if r.w > 0.0 || r.h > 0.0 {
				s.insert(v as usize, (r.w, r.h));
			}
		}
	});
	for v in changed {
		// (its boxes, up to the one that sizes the row it's in)
		let mut at: Id = unsafe { msg!(v as Id, "superview"; -> Id) };
		for _ in 0..12 {
			if at.is_null() {
				break;
			}
			unsafe {
				let _: () = msg!(at, "setNeedsLayout"; -> ());
				at = msg!(at, "superview"; -> Id);
			}
		}
	}
}

fn is(v: Id, cls: &AtomicUsize) -> bool {
	let c = cls.load(Ordering::Acquire);
	c != 0 && unsafe { msg!(v, "isKindOfClass:", c as Id => Id; -> bool) }
}

unsafe fn ivar<T: Copy>(v: Id, at: &AtomicIsize) -> T {
	unsafe { *((v as *const u8).offset(at.load(Ordering::Acquire)) as *const T) }
}

unsafe fn row(v: Id) -> bool {
	unsafe { ivar::<u8>(v, &ROW_AT) == 1 }
}

unsafe fn gap(v: Id, across: bool) -> f64 {
	unsafe { ivar::<f64>(v, if across { &GAP_X_AT } else { &GAP_Y_AT }) }
}

fn hidden(v: Id) -> bool {
	HIDDEN.with(|h| h.borrow().contains(&(v as usize)))
}

unsafe fn kids(v: Id) -> Vec<Id> {
	unsafe {
		let subs: Id = msg!(v, "subviews"; -> Id);
		let n: usize = msg!(subs, "count"; -> usize);
		(0..n).map(|i| msg!(subs, "objectAtIndex:", i => usize; -> Id)).collect()
	}
}

/// How much smaller `v` would be along x (`across`) or y without the
/// boxes BD hid in it.
unsafe fn freed(v: Id, across: bool, depth: u32) -> f64 {
	// (one holding the input keeps the room: the input takes it)
	if depth > 10 || hidden(v) || unsafe { has_input(v, 0) } {
		return 0.0;
	}
	unsafe {
		let ks = kids(v);
		if is(v, &FLEX) && row(v) == across {
			// (along its line: each hidden child and a gap, and what its
			// other children give back)
			let shown = ks.iter().filter(|&&k| !hidden(k)).count();
			let g = gap(v, across);
			ks.iter()
				.map(|&k| {
					if hidden(k) {
						let s = hidden_size(k);
						(if across { s.0 } else { s.1 }) + if shown > 0 { g } else { 0.0 }
					} else {
						freed(k, across, depth + 1)
					}
				})
				.sum()
		} else {
			// (across its line, or a stack: as big as its biggest child, so
			// only with one child shown)
			let shown: Vec<Id> = ks.into_iter().filter(|&k| !hidden(k)).collect();
			match shown[..] {
				[k] => freed(k, across, depth + 1),
				_ => 0.0,
			}
		}
	}
}

/// A hidden view's size as Phoenix had it: remembered from when BD hid it,
/// else what its children take up (Phoenix lays it out 0×0, but not them).
unsafe fn hidden_size(v: Id) -> (f64, f64) {
	if let Some(s) = SIZE.with(|s| s.borrow().get(&(v as usize)).copied()) {
		return s;
	}
	unsafe { kids(v) }.into_iter().fold((0.0, 0.0), |(w, h), k| {
		let r: CGRect = unsafe { msg!(k, "frame"; -> CGRect) };
		(w.max(r.x + r.w), h.max(r.y + r.h))
	})
}

/// `v` or a view in it takes text input.
unsafe fn has_input(v: Id, depth: u32) -> bool {
	if depth > 10 || hidden(v) {
		return false;
	}
	let name = objc::class_name(unsafe { objc::object_getClass(v) });
	if ["InputBox", "KeyTextField", "KeyTextView"].iter().any(|n| name.ends_with(n)) {
		return true;
	}
	unsafe { kids(v) }.into_iter().any(|k| unsafe { has_input(k, depth + 1) })
}

fn grown(v: Id) -> (f64, f64) {
	GROWN.with(|g| g.borrow().get(&(v as usize)).copied()).unwrap_or_default()
}

fn set_grown(v: Id, by: (f64, f64)) {
	GROWN.with(|g| {
		let mut g = g.borrow_mut();
		if by == (0.0, 0.0) {
			g.remove(&(v as usize));
		} else {
			g.insert(v as usize, by);
		}
	});
}

fn same(a: &CGRect, b: &CGRect) -> bool {
	(a.x - b.x).abs() < 0.01 && (a.y - b.y).abs() < 0.01 && (a.w - b.w).abs() < 0.01 && (a.h - b.h).abs() < 0.01
}

/// `v`'s frame as Phoenix laid it out: what it is, unless that's still
/// what BD set (then Phoenix's from before).
unsafe fn base(v: Id) -> CGRect {
	let cur: CGRect = unsafe { msg!(v, "frame"; -> CGRect) };
	SET.with(|s| {
		let mut s = s.borrow_mut();
		match s.get(&(v as usize)) {
			Some((ours, phoenix)) if same(ours, &cur) => *phoenix,
			_ => {
				s.remove(&(v as usize));
				cur
			}
		}
	})
}

/// Put `r` on `v` (laid out by Phoenix as `phoenix`).
unsafe fn set_frame(v: Id, r: CGRect, phoenix: CGRect) {
	unsafe {
		let old: CGRect = msg!(v, "frame"; -> CGRect);
		if same(&r, &phoenix) {
			SET.with(|s| s.borrow_mut().remove(&(v as usize)));
		} else {
			SET.with(|s| s.borrow_mut().insert(v as usize, (r, phoenix)));
		}
		if !same(&old, &r) {
			let _: () = msg!(v, "setFrame:", r => CGRect; -> ());
		}
	}
}

type Layout = unsafe extern "C" fn(Id, Sel);

unsafe extern "C" fn flex_layout(this: Id, sel: Sel) {
	let f: Layout = unsafe { std::mem::transmute(FLEX_LAYOUT.load(Ordering::Acquire)) };
	unsafe { f(this, sel) };
	if !super::has_sheet() || (HIDDEN.with(|h| h.borrow().is_empty()) && grown(this) == (0.0, 0.0)) {
		return;
	}
	unsafe { after_flex(this) };
}

unsafe extern "C" fn stack_layout(this: Id, sel: Sel) {
	let f: Layout = unsafe { std::mem::transmute(STACK_LAYOUT.load(Ordering::Acquire)) };
	unsafe { f(this, sel) };
	let by = grown(this);
	if by == (0.0, 0.0) {
		return;
	}
	// (a stack's children sit on top of each other: the one with the input
	// grows as it did)
	unsafe {
		// (no further than the stack: Phoenix fills a stack with its child,
		// which then has grown with it already)
		let bounds: CGRect = msg!(this, "bounds"; -> CGRect);
		for k in kids(this) {
			if has_input(k, 0) {
				let phoenix = base(k);
				let r = CGRect {
					w: (phoenix.w + by.0).min(bounds.w - phoenix.x).max(phoenix.w),
					h: (phoenix.h + by.1).min(bounds.h - phoenix.y).max(phoenix.h),
					..phoenix
				};
				set_frame(k, r, phoenix);
				set_grown(k, by);
			}
		}
	}
}

unsafe fn after_flex(this: Id) {
	unsafe {
		let across = row(this);
		let ks = kids(this);
		let main = |r: &CGRect| if across { r.w } else { r.h };
		let phoenix: Vec<CGRect> = ks.iter().map(|&k| base(k)).collect();
		let mut frames = phoenix.clone();
		let input = ks.iter().position(|&k| !hidden(k) && has_input(k, 0));
		let less: Vec<f64> = ks.iter().map(|&k| if hidden(k) { 0.0 } else { freed(k, across, 0) }).collect();
		let given = if across { grown(this).0 } else { grown(this).1 };
		// (with no input here the room stays at the end, and none was given)
		let room = if input.is_some() { less.iter().sum::<f64>() + given } else { 0.0 };
		let mut shift = 0.0;
		for (i, &k) in ks.iter().enumerate() {
			if hidden(k) {
				continue;
			}
			let r = &mut frames[i];
			let extra = if Some(i) == input { room } else { 0.0 };
			let size = main(r) - less[i] + extra;
			if across {
				r.x += shift;
				shift += size - r.w;
				r.w = size;
			} else {
				r.y += shift;
				shift += size - r.h;
				r.h = size;
			}
			set_frame(k, *r, phoenix[i]);
			set_grown(
				k,
				if extra != 0.0 {
					if across { (extra, 0.0) } else { (0.0, extra) }
				} else {
					(0.0, 0.0)
				},
			);
		}
	}
}
