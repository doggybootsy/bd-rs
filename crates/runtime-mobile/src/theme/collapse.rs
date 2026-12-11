//! `display: none` on a list's row takes its space away too.
//!
//! Phoenix's lists are `UICollectionView`s laid out by its `RowLayout`
//! (rows one under another, sized by Phoenix). Hiding a row's cell leaves
//! its slot empty, so BD hooks the layout's answers: rows BD hid get
//! (almost) no height, everything after them moves up by theirs, and the
//! content is that much shorter. Phoenix's own layout is left as it is.
//!
//! Which rows: each pass, the rows (cells, and the placeholders `tree`
//! puts in for rows off screen) whose look hides them. A row on screen
//! counts as it is; one off screen stays as it was last seen unless a rule
//! hides its placeholder (a rule that looks inside a row can't see into
//! one that isn't there).

use super::tree::CGRect;
use betterdiscord::apple::objc::{self, Id, Imp, Sel};
use betterdiscord::msg;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGSize {
	w: f64,
	h: f64,
}

/// A row: (section, item)
pub type Row = (isize, isize);

thread_local! {
	/// Per collection view (address): the rows BD collapsed
	static COLLAPSED: RefCell<HashMap<usize, BTreeSet<Row>>> = RefCell::new(HashMap::new());
}

static IN_RECT: AtomicUsize = AtomicUsize::new(0);
static AT_PATH: AtomicUsize = AtomicUsize::new(0);
static CONTENT_SIZE: AtomicUsize = AtomicUsize::new(0);

/// Hook Phoenix's row layout (once its class is loaded).
pub unsafe fn install() {
	let cls = objc::class(&format!("{}9RowLayout", super::HOST));
	if cls.is_null() {
		betterdiscord::status::set("theme.collapse", false, "RowLayout not found: hidden list rows keep their space");
		return;
	}
	unsafe {
		let p = objc::swizzle(
			cls,
			"layoutAttributesForElementsInRect:",
			in_rect as Imp,
			"@48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16",
		);
		IN_RECT.store(p as usize, Ordering::Release);
		let p = objc::swizzle(cls, "layoutAttributesForItemAtIndexPath:", at_path as Imp, "@24@0:8@16");
		AT_PATH.store(p as usize, Ordering::Release);
		let p = objc::swizzle(cls, "collectionViewContentSize", content_size as Imp, "{CGSize=dd}16@0:8");
		CONTENT_SIZE.store(p as usize, Ordering::Release);
	}
	betterdiscord::status::set("theme.collapse", true, "RowLayout hooked: hidden list rows take no space");
}

/// One list's rows as this pass found them: (row, on screen, hidden).
pub struct Seen {
	pub cv: Id,
	pub rows: Vec<(Row, bool, bool)>,
}

/// After a pass: the rows hidden now, per list; lists whose set changed
/// lay out again. Lists not in the tree any more are forgotten.
pub unsafe fn update(seen: &[Seen]) {
	let mut relayout = vec![];
	COLLAPSED.with(|c| {
		let mut c = c.borrow_mut();
		let mut next: HashMap<usize, BTreeSet<Row>> = HashMap::new();
		for s in seen {
			let key = s.cv as usize;
			let old = c.remove(&key).unwrap_or_default();
			let mut set = old.clone();
			for &(row, on_screen, hidden) in &s.rows {
				if hidden {
					set.insert(row);
				} else if on_screen {
					set.remove(&row);
				}
			}
			// (rows that aren't there any more)
			set.retain(|&(sec, item)| unsafe { row_exists(s.cv, sec, item) });
			if set != old {
				relayout.push(s.cv);
			}
			if !set.is_empty() {
				next.insert(key, set);
			}
		}
		// (lists gone from the tree: their rows laid out as Phoenix has them
		// when they show again, until a pass finds them)
		for (k, _) in c.drain() {
			relayout.push(k as Id);
		}
		*c = next;
	});
	for cv in relayout {
		unsafe {
			let layout: Id = msg!(cv, "collectionViewLayout"; -> Id);
			if !layout.is_null() {
				let _: () = msg!(layout, "invalidateLayout"; -> ());
			}
		}
	}
}

/// Whether `v` is the cell of a row BD collapsed.
pub unsafe fn is_collapsed_cell(v: Id) -> bool {
	unsafe {
		if v.is_null() || !msg!(v, "isKindOfClass:", objc::class("UICollectionViewCell") => Id; -> bool) {
			return false;
		}
		let cv: Id = msg!(v, "superview"; -> Id);
		if cv.is_null() || !msg!(cv, "isKindOfClass:", objc::class("UICollectionView") => Id; -> bool) {
			return false;
		}
		let p: Id = msg!(cv, "indexPathForCell:", v => Id; -> Id);
		if p.is_null() {
			return false;
		}
		let row = (msg!(p, "section"; -> isize), msg!(p, "item"; -> isize));
		COLLAPSED.with(|c| {
			c.try_borrow()
				.ok()
				.and_then(|c| c.get(&(cv as usize)).map(|s| s.contains(&row)))
				.unwrap_or(false)
		})
	}
}

unsafe fn row_exists(cv: Id, sec: isize, item: isize) -> bool {
	unsafe { sec < msg!(cv, "numberOfSections"; -> isize) && item < msg!(cv, "numberOfItemsInSection:", sec => isize; -> isize) }
}

/// The rows collapsed in `layout`'s list, with their frames as Phoenix lays
/// them out (top first).
unsafe fn collapsed_of(layout: Id) -> Option<Vec<(Row, CGRect)>> {
	let cv: Id = unsafe { msg!(layout, "collectionView"; -> Id) };
	if cv.is_null() {
		return None;
	}
	let rows: Vec<Row> = COLLAPSED.with(|c| c.try_borrow().ok()?.get(&(cv as usize)).map(|s| s.iter().copied().collect()))?;
	let f: AtPath = unsafe { std::mem::transmute(AT_PATH.load(Ordering::Acquire)) };
	let mut out = Vec::with_capacity(rows.len());
	for (sec, item) in rows {
		let path: Id = unsafe { msg!(objc::class("NSIndexPath"), "indexPathForItem:inSection:", item => isize, sec => isize; -> Id) };
		let a = unsafe { f(layout, objc::sel("layoutAttributesForItemAtIndexPath:"), path) };
		if a.is_null() {
			continue;
		}
		out.push(((sec, item), unsafe { msg!(a, "frame"; -> CGRect) }));
	}
	out.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
	(!out.is_empty()).then_some(out)
}

/// How far up something laid out at `y` moves: the heights of the
/// collapsed rows above it.
fn shift_at(collapsed: &[(Row, CGRect)], y: f64) -> f64 {
	collapsed.iter().filter(|(_, r)| r.y + r.h <= y + 0.5).map(|(_, r)| r.h - LEFT).sum()
}

unsafe fn row_of(a: Id) -> Option<Row> {
	unsafe {
		// (UICollectionElementCategoryCell = 0)
		if msg!(a, "representedElementCategory"; -> usize) != 0 {
			return None;
		}
		let p: Id = msg!(a, "indexPath"; -> Id);
		if p.is_null() {
			return None;
		}
		Some((msg!(p, "section"; -> isize), msg!(p, "item"; -> isize)))
	}
}

/// A copy of `a` moved up by `dy` (the layout keeps its own; changing
/// those would move them again next time).
unsafe fn moved(a: Id, dy: f64) -> Id {
	unsafe {
		let c: Id = msg!(a, "copy"; -> Id);
		let c: Id = msg!(c, "autorelease"; -> Id);
		let mut r: CGRect = msg!(c, "frame"; -> CGRect);
		r.y -= dy;
		let _: () = msg!(c, "setFrame:", r => CGRect; -> ());
		c
	}
}

/// How tall a collapsed row stays: not quite nothing, so UIKit still counts
/// its cell as on screen (a row with no height meets no rect: UIKit put its
/// cell aside, Phoenix's list kept it showing, and BD, finding no row for
/// it, gave it its look back). BD's `display: none` hides the cell.
const LEFT: f64 = 0.01;

/// A collapsed row's attributes: (almost) no height, where the rows after
/// it now start (`dy`: the collapsed rows above it).
unsafe fn collapsed_attributes(a: Id, dy: f64) -> Id {
	unsafe {
		let c = moved(a, dy);
		let mut r: CGRect = msg!(c, "frame"; -> CGRect);
		r.h = LEFT;
		let _: () = msg!(c, "setFrame:", r => CGRect; -> ());
		c
	}
}

type InRect = unsafe extern "C" fn(Id, Sel, CGRect) -> Id;
type AtPath = unsafe extern "C" fn(Id, Sel, Id) -> Id;
type Size = unsafe extern "C" fn(Id, Sel) -> CGSize;

unsafe extern "C" fn in_rect(this: Id, sel: Sel, rect: CGRect) -> Id {
	let f: InRect = unsafe { std::mem::transmute(IN_RECT.load(Ordering::Acquire)) };
	let Some(collapsed) = (unsafe { collapsed_of(this) }) else {
		return unsafe { f(this, sel, rect) };
	};
	let total: f64 = collapsed.iter().map(|(_, r)| r.h).sum();
	unsafe {
		// (what moves up into the rect was below it)
		let wider = CGRect { h: rect.h + total, ..rect };
		let all = f(this, sel, wider);
		if all.is_null() {
			return all;
		}
		let out: Id = msg!(objc::class("NSMutableArray"), "array"; -> Id);
		let n: usize = msg!(all, "count"; -> usize);
		for i in 0..n {
			let a: Id = msg!(all, "objectAtIndex:", i => usize; -> Id);
			let r: CGRect = msg!(a, "frame"; -> CGRect);
			let dy = shift_at(&collapsed, r.y);
			let y = r.y - dy;
			// (a collapsed row stays in, with no height and hidden, where the
			// rows after it now start: left out, UIKit counted its cell as
			// off screen but left it showing, with no index path, so the
			// next pass found no row there and gave the cell its look back)
			if row_of(a).is_some_and(|r| collapsed.iter().any(|(c, _)| *c == r)) {
				if y < rect.y || y > rect.y + rect.h {
					continue;
				}
				let _: () = msg!(out, "addObject:", collapsed_attributes(a, dy) => Id; -> ());
				continue;
			}
			if y + r.h < rect.y || y > rect.y + rect.h {
				continue;
			}
			let a = if dy != 0.0 { moved(a, dy) } else { a };
			let _: () = msg!(out, "addObject:", a => Id; -> ());
		}
		out
	}
}

unsafe extern "C" fn at_path(this: Id, sel: Sel, path: Id) -> Id {
	let f: AtPath = unsafe { std::mem::transmute(AT_PATH.load(Ordering::Acquire)) };
	let a = unsafe { f(this, sel, path) };
	if a.is_null() {
		return a;
	}
	let Some(collapsed) = (unsafe { collapsed_of(this) }) else { return a };
	unsafe {
		let r: CGRect = msg!(a, "frame"; -> CGRect);
		let dy = shift_at(&collapsed, r.y);
		if row_of(a).is_some_and(|row| collapsed.iter().any(|(c, _)| *c == row)) {
			return collapsed_attributes(a, dy);
		}
		if dy != 0.0 { moved(a, dy) } else { a }
	}
}

unsafe extern "C" fn content_size(this: Id, sel: Sel) -> CGSize {
	let f: Size = unsafe { std::mem::transmute(CONTENT_SIZE.load(Ordering::Acquire)) };
	let mut s = unsafe { f(this, sel) };
	if let Some(collapsed) = unsafe { collapsed_of(this) } {
		s.h = (s.h - collapsed.iter().map(|(_, r)| r.h - LEFT).sum::<f64>()).max(0.0);
	}
	s
}
