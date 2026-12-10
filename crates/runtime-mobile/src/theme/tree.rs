//! The style tree: Phoenix's host views, in window order.
//!
//! - tag: `div`, `text`, `img`, `list`, `canvas`, `input` (from the host
//!   class), and `native="FlexBox"` (the class itself)
//! - id: the element's `.id()` (the view's `accessibilityIdentifier`);
//!   `navigation.server:8642…` → id `navigation.server`, `gpui-index="8642…"`
//! - `gpui-path`: the ids of it and its ancestors joined with `/`
//! - state: `:active` under a finger, `:focus` for the first responder
//!
//! Other views (UIKit's own, wrappers) fold into their nearest host parent.

use bd_css::ElementState;
use bd_css::owned::{NodeData, OwnedTree};
use betterdiscord::apple::objc::{self, Id};
use betterdiscord::msg;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct CGRect {
	pub x: f64,
	pub y: f64,
	pub w: f64,
	pub h: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
	#[default]
	Box,
	/// `TextBox` (a `UILabel` that draws its attributed text itself)
	Text,
	Image,
	/// a text field / view the user types in
	Input,
	Other,
}

pub struct Node {
	/// (null for a placeholder: a list's row that isn't on screen)
	pub view: Id,
	pub kind: Kind,
	/// what its style is kept by: the view's address, or a placeholder's
	/// own (odd: no object's address)
	pub key: usize,
	/// a list's row: (the list's collection view, its row, on screen)
	pub row: Option<(Id, super::collapse::Row, bool)>,
}

thread_local! {
	/// class → (kind, tag, native name) for host classes; None for others
	static CLASSES: RefCell<HashMap<usize, Option<(Kind, &'static str, &'static str)>>> = RefCell::new(HashMap::new());
	/// views under a finger now (main thread)
	pub static ACTIVE: RefCell<HashSet<usize>> = RefCell::new(HashSet::new());
}

/// A host class's kind, tag and name (cached per class).
pub fn host_class(cls: objc::Class) -> Option<(Kind, &'static str, &'static str)> {
	if let Some(k) = CLASSES.with(|c| c.borrow().get(&(cls as usize)).copied()) {
		return k;
	}
	let name = objc::class_name(cls);
	// (the runtime names Swift classes `LibdiscordHost.FlexBox`; their
	// mangled name is `_TtC14LibdiscordHost7FlexBox`)
	let native = name
		.strip_prefix("LibdiscordHost.")
		.or_else(|| name.strip_prefix(super::HOST).map(|k| k.trim_start_matches(|c: char| c.is_ascii_digit())));
	let k = native.map(|n| {
		let (kind, tag) = match n {
			"TextBox" => (Kind::Text, "text"),
			"ImageBox" | "RustSticker" => (Kind::Image, "img"),
			"ListBox" | "HeldCollectionView" => (Kind::Other, "list"),
			"CanvasBox" => (Kind::Other, "canvas"),
			"KeyTextField" | "KeyTextView" => (Kind::Input, "input"),
			_ if n.ends_with("Box") || n.ends_with("View") || n.ends_with("Cell") => (Kind::Box, "div"),
			_ => (Kind::Other, "div"),
		};
		(kind, tag, &*Box::leak(n.to_owned().into_boxed_str()))
	});
	CLASSES.with(|c| c.borrow_mut().insert(cls as usize, k));
	k
}

#[derive(Default)]
pub struct Built {
	pub tree: OwnedTree,
	pub nodes: Vec<Node>,
	/// per node: its identity and place, for reusing last pass's style
	pub sigs: Vec<u64>,
	pub size: (f64, f64),
	pub scale: f64,
}

/// Walk every window (main thread).
pub unsafe fn build() -> Built {
	let mut b = Built {
		scale: 3.0,
		..Default::default()
	};
	unsafe {
		let app: Id = msg!(objc::class("UIApplication"), "sharedApplication"; -> Id);
		let windows: Id = msg!(app, "windows"; -> Id);
		let n: usize = msg!(windows, "count"; -> usize);
		for i in 0..n {
			let w: Id = msg!(windows, "objectAtIndex:", i => usize; -> Id);
			if i == 0 {
				let r: CGRect = msg!(w, "bounds"; -> CGRect);
				b.size = (r.w, r.h);
				let screen: Id = msg!(w, "screen"; -> Id);
				if !screen.is_null() {
					b.scale = msg!(screen, "scale"; -> f64);
				}
			}
			walk(w, None, &mut b, &mut vec![]);
		}
	}
	signatures(&mut b);
	b
}

unsafe fn walk(v: Id, parent: Option<usize>, b: &mut Built, path: &mut Vec<String>) {
	unsafe {
		if msg!(v, "isHidden"; -> bool) && !super::is_styled_hidden(v) {
			// (hidden by Phoenix: nothing in it shows; BD's own hiding is
			// kept, so its rule keeps matching)
			return;
		}
		let mut here = parent;
		let pushed;
		if let Some((kind, tag, native)) = host_class(objc::object_getClass(v)) {
			let mut d = NodeData::new(tag);
			d.attrs.push(("native".into(), native.into()));
			let mut own = None;
			if let Some(id) = objc::nsstring_to_string(msg!(v, "accessibilityIdentifier"; -> Id))
				&& !id.is_empty()
			{
				match id.rsplit_once(':') {
					Some((name, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
						own = Some(name.to_owned());
						d.attrs.push(("gpui-index".into(), n.to_owned()));
					}
					_ => own = Some(id),
				}
			}
			pushed = own.is_some();
			if let Some(o) = own {
				path.push(o.clone());
				d.id = Some(o);
			}
			if !path.is_empty() {
				d.attrs.push(("gpui-path".into(), path.join("/")));
			}
			let mut state = 0;
			if super::tree::ACTIVE.with(|a| a.borrow().contains(&(v as usize))) {
				state |= ElementState::ACTIVE;
			}
			if msg!(v, "isFirstResponder"; -> bool) {
				state |= ElementState::FOCUS | ElementState::FOCUS_VISIBLE;
			}
			d.state = state;
			here = Some(b.tree.add(parent, d));
			b.nodes.push(Node {
				view: v,
				kind,
				key: v as usize,
				row: ROW.with(|r| r.take()),
			});
		} else {
			pushed = false;
		}
		ROW.with(|r| r.set(None));
		let subs: Id = msg!(v, "subviews"; -> Id);
		let n: usize = msg!(subs, "count"; -> usize);
		if msg!(v, "isKindOfClass:", objc::class("UICollectionView") => Id; -> bool) {
			rows(v, subs, n, here, b, path);
		} else {
			for i in 0..n {
				walk(msg!(subs, "objectAtIndex:", i => usize; -> Id), here, b, path);
			}
		}
		if pushed {
			path.pop();
		}
	}
}

thread_local! {
	/// the row the view being walked is (set just before walking a cell)
	static ROW: std::cell::Cell<Option<(Id, super::collapse::Row, bool)>> = const { std::cell::Cell::new(None) };
}

/// Lists with more rows than this get no placeholders (only the rows on
/// screen, in order)
const MAX_PLACEHOLDERS: isize = 2000;

/// A collection view's subviews: its rows in the list's order, not the order
/// UIKit keeps its cells in (it reuses them as the list scrolls). Rows off
/// screen are placeholders (`native="RowCell"`, no view), so
/// `:nth-child()` counts rows, and a hidden row stays hidden while it's
/// away (see `collapse`).
unsafe fn rows(cv: Id, subs: Id, n: usize, parent: Option<usize>, b: &mut Built, path: &mut Vec<String>) {
	unsafe {
		let mut cells: Vec<((isize, isize), Id)> = vec![];
		let mut others = vec![];
		for i in 0..n {
			let s: Id = msg!(subs, "objectAtIndex:", i => usize; -> Id);
			let p: Id = if msg!(s, "isKindOfClass:", objc::class("UICollectionViewCell") => Id; -> bool) {
				msg!(cv, "indexPathForCell:", s => Id; -> Id)
			} else {
				std::ptr::null_mut()
			};
			if p.is_null() {
				// (a cell waiting to be reused is no row)
				if !msg!(s, "isKindOfClass:", objc::class("UICollectionViewCell") => Id; -> bool) {
					others.push(s);
				}
				continue;
			}
			cells.push(((msg!(p, "section"; -> isize), msg!(p, "item"; -> isize)), s));
		}
		cells.sort_by_key(|c| c.0);
		let sections: isize = msg!(cv, "numberOfSections"; -> isize);
		let counts: Vec<isize> = (0..sections).map(|s| msg!(cv, "numberOfItemsInSection:", s => isize; -> isize)).collect();
		if counts.iter().sum::<isize>() > MAX_PLACEHOLDERS || parent.is_none() {
			for (row, c) in cells {
				ROW.with(|r| r.set(Some((cv, row, true))));
				walk(c, parent, b, path);
			}
		} else {
			let mut at = cells.into_iter().peekable();
			for (sec, &count) in counts.iter().enumerate() {
				for item in 0..count {
					let row = (sec as isize, item);
					if at.peek().is_some_and(|c| c.0 == row) {
						let (_, c) = at.next().unwrap();
						ROW.with(|r| r.set(Some((cv, row, true))));
						walk(c, parent, b, path);
						continue;
					}
					let mut d = NodeData::new("div");
					d.attrs.push(("native".into(), "RowCell".into()));
					if !path.is_empty() {
						d.attrs.push(("gpui-path".into(), path.join("/")));
					}
					b.tree.add(parent, d);
					let mut h = std::collections::hash_map::DefaultHasher::new();
					(cv as usize, row).hash(&mut h);
					b.nodes.push(Node {
						view: std::ptr::null_mut(),
						kind: Kind::Box,
						key: (h.finish() as usize) | 1,
						row: Some((cv, row, false)),
					});
				}
			}
		}
		ROW.with(|r| r.set(None));
		for s in others {
			walk(s, parent, b, path);
		}
	}
}

/// Each node's signature: what it is (tag, id, attributes, state), where
/// (its parent's signature, its place among its siblings and theirs), how
/// many children it has, and which ids are anywhere below it. The same
/// signature as last pass, and the same sheet: the same style.
///
/// (The ids below are for `:has()` that looks deeper than the children,
/// e.g. `:has(> * > * > #chat-body)`: kept as a set, so more rows with an id
/// already there, like another message, change nothing, but new content
/// does)
fn signatures(b: &mut Built) {
	let t = &b.tree;
	let below = ids_below(t);
	let mut sigs = vec![0u64; t.len()];
	for i in 0..t.len() {
		let d = &t.nodes[i];
		let mut h = std::collections::hash_map::DefaultHasher::new();
		d.tag.hash(&mut h);
		d.id.hash(&mut h);
		d.attrs.hash(&mut h);
		d.state.hash(&mut h);
		d.children().len().hash(&mut h);
		if let Some(p) = d.parent() {
			sigs[p].hash(&mut h);
			let sib = t.nodes[p].children();
			sib.len().hash(&mut h);
			let at = sib.iter().position(|&c| c == i).unwrap_or(0);
			at.hash(&mut h);
			// (the siblings before it, for `+` and `~`)
			for &s in &sib[..at] {
				t.nodes[s].id.hash(&mut h);
				t.nodes[s].tag.hash(&mut h);
			}
		}
		// (its children's ids, for `:has(> …)`)
		for &c in d.children() {
			t.nodes[c].id.hash(&mut h);
		}
		below[i].hash(&mut h);
		sigs[i] = h.finish();
	}
	b.sigs = sigs;
}

/// Per node, the ids anywhere below it as a 256-bit set (two bits per id;
/// a collision only misses a change until the next full pass).
fn ids_below(t: &OwnedTree) -> Vec<[u64; 4]> {
	let mut below = vec![[0u64; 4]; t.len()];
	// (children come after their parent: from the end, each node is done
	// before its parent takes it in)
	for i in (0..t.len()).rev() {
		let mut m = below[i];
		for &c in t.nodes[i].children() {
			if let Some(id) = &t.nodes[c].id {
				let mut h = std::collections::hash_map::DefaultHasher::new();
				id.hash(&mut h);
				let x = h.finish();
				for bit in [x & 255, (x >> 8) & 255] {
					m[(bit / 64) as usize] |= 1 << (bit % 64);
				}
			}
			for k in 0..4 {
				m[k] |= below[c][k];
			}
		}
		below[i] = m;
	}
	below
}
