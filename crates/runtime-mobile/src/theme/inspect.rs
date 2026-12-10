//! What the inspector sees of Phoenix's views (main thread): the host views
//! as an element tree (`gpui.tree`), one view's properties and the rules
//! that matched it (`gpui.style`), a highlight over one (`gpui.highlight`).
//! The UIKit tree as it is (`views.tree`) too.
//!
//! The picker (`pick.start`): while it's on, touches don't reach Phoenix;
//! the host view under the finger is outlined (`pick.hover`), and the one
//! under it when it lifts is picked (`pick.done`).
//!
//! An element's key is its view's address: only ever looked up among the
//! views in the windows now, never messaged on trust.

use super::tree::{self, CGRect, Kind};
use super::{CACHE, ENGINE, MEDIA, STYLED};
use bd_css::{MediaContext, Platform};
use betterdiscord::apple::objc::{self, Id};
use betterdiscord::msg;
use devtools_protocol::{GpuiIdPart, GpuiNode, GpuiWindow, PickEvent, ViewNode, WindowNode};
use serde_json::{Value, json};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

thread_local! {
	/// The highlight layer on screen (retained), if any
	static HIGHLIGHT: Cell<usize> = const { Cell::new(0) };
}

unsafe fn windows() -> Vec<Id> {
	unsafe {
		let app: Id = msg!(objc::class("UIApplication"), "sharedApplication"; -> Id);
		let ws: Id = msg!(app, "windows"; -> Id);
		let n: usize = msg!(ws, "count"; -> usize);
		(0..n).map(|i| msg!(ws, "objectAtIndex:", i => usize; -> Id)).collect()
	}
}

unsafe fn subviews(v: Id) -> Vec<Id> {
	unsafe {
		let s: Id = msg!(v, "subviews"; -> Id);
		let n: usize = msg!(s, "count"; -> usize);
		(0..n).map(|i| msg!(s, "objectAtIndex:", i => usize; -> Id)).collect()
	}
}

/// `navigation.server:8642` → name and index.
fn id_part(id: &str) -> GpuiIdPart {
	match id.rsplit_once(':') {
		Some((name, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => GpuiIdPart {
			name: Some(name.into()),
			index: n.parse().ok(),
			other: None,
		},
		_ => GpuiIdPart {
			name: Some(id.into()),
			..Default::default()
		},
	}
}

unsafe fn ident(v: Id) -> Option<String> {
	unsafe { objc::nsstring_to_string(msg!(v, "accessibilityIdentifier"; -> Id)).filter(|s| !s.is_empty()) }
}

unsafe fn in_window(v: Id) -> [f32; 4] {
	unsafe {
		let b: CGRect = msg!(v, "bounds"; -> CGRect);
		let r: CGRect = msg!(v, "convertRect:toView:", b => CGRect, std::ptr::null_mut::<std::ffi::c_void>() => Id; -> CGRect);
		[r.x as f32, r.y as f32, r.w as f32, r.h as f32]
	}
}

/// Every window's host views, as elements.
pub unsafe fn wire() -> Vec<GpuiWindow> {
	unsafe fn walk(v: Id, path: &mut Vec<GpuiIdPart>, out: &mut Vec<GpuiNode>, count: &mut usize) {
		unsafe {
			if msg!(v, "isHidden"; -> bool) && !super::is_styled_hidden(v) {
				return;
			}
			let Some((kind, tag, native)) = tree::host_class(objc::object_getClass(v)) else {
				for s in subviews(v) {
					walk(s, path, out, count);
				}
				return;
			};
			*count += 1;
			let own = ident(v).map(|i| id_part(&i));
			if let Some(p) = &own {
				path.push(p.clone());
			}
			let mut children = vec![];
			for s in subviews(v) {
				walk(s, path, &mut children, count);
			}
			let text = (kind == Kind::Text)
				.then(|| {
					let a: Id = msg!(v, "attributedText"; -> Id);
					if a.is_null() {
						None
					} else {
						objc::nsstring_to_string(msg!(a, "string"; -> Id))
					}
				})
				.flatten();
			out.push(GpuiNode {
				key: v as u64,
				tag: tag.into(),
				id: if own.is_some() { path.clone() } else { vec![] },
				groups: vec![],
				views: vec![],
				components: vec![],
				elements: vec![native.into()],
				bounds: Some(in_window(v)),
				text,
				reused: false,
				children,
			});
			if own.is_some() {
				path.pop();
			}
		}
	}
	unsafe {
		windows()
			.into_iter()
			.enumerate()
			.map(|(i, w)| {
				let t0 = Instant::now();
				let mut children = vec![];
				let mut count = 0;
				walk(w, &mut vec![], &mut children, &mut count);
				let r: CGRect = msg!(w, "frame"; -> CGRect);
				GpuiWindow {
					ns_window: Some(w as u64),
					title: Some(objc::class_name(objc::object_getClass(w))),
					ordinal: i as u32,
					frame: 0,
					elements: count,
					build_us: t0.elapsed().as_micros() as u64,
					stats: String::new(),
					root: GpuiNode {
						key: w as u64,
						tag: "window".into(),
						id: vec![],
						groups: vec![],
						views: vec![],
						components: vec![],
						elements: vec![],
						bounds: Some([r.x as f32, r.y as f32, r.w as f32, r.h as f32]),
						text: None,
						reused: false,
						children,
					},
				}
			})
			.collect()
	}
}

/// The UIKit tree as it is.
pub unsafe fn views() -> Vec<WindowNode> {
	unsafe fn node(v: Id) -> ViewNode {
		unsafe {
			let f: CGRect = msg!(v, "frame"; -> CGRect);
			let layer: Id = msg!(v, "layer"; -> Id);
			ViewNode {
				id: v as u64,
				class: objc::class_name(objc::object_getClass(v)),
				frame: [f.x, f.y, f.w, f.h],
				hidden: msg!(v, "isHidden"; -> bool),
				flipped: true,
				layer_class: (!layer.is_null()).then(|| objc::class_name(objc::object_getClass(layer))),
				identifier: ident(v),
				children: subviews(v).into_iter().map(|s| node(s)).collect(),
			}
		}
	}
	unsafe {
		windows()
			.into_iter()
			.map(|w| {
				let f: CGRect = msg!(w, "frame"; -> CGRect);
				WindowNode {
					id: w as u64,
					title: objc::class_name(objc::object_getClass(w)),
					frame: [f.x, f.y, f.w, f.h],
					key: msg!(w, "isKeyWindow"; -> bool),
					root: node(w),
				}
			})
			.collect()
	}
}

/// A view in the windows now, by address (any view; `host`: host views only).
unsafe fn find(key: u64, host: bool) -> Option<Id> {
	unsafe fn walk(v: Id, key: u64, host: bool) -> Option<Id> {
		unsafe {
			if v as u64 == key && (!host || tree::host_class(objc::object_getClass(v)).is_some()) {
				return Some(v);
			}
			subviews(v).into_iter().find_map(|s| walk(s, key, host))
		}
	}
	unsafe { windows().into_iter().find_map(|w| walk(w, key, host)) }
}

unsafe fn desc(o: Id) -> String {
	unsafe {
		if o.is_null() {
			return "none".into();
		}
		objc::nsstring_to_string(msg!(o, "description"; -> Id)).unwrap_or_default()
	}
}

unsafe fn cg_desc(c: usize) -> String {
	unsafe {
		if c == 0 {
			return "none".into();
		}
		desc(msg!(objc::class("UIColor"), "colorWithCGColor:", c => usize; -> Id))
	}
}

/// One view: its UIKit properties, BD's look on it, the rules that matched.
pub unsafe fn style(key: u64) -> Value {
	unsafe {
		let Some(v) = find(key, true) else {
			return json!({ "error": "no such element" });
		};
		let layer: Id = msg!(v, "layer"; -> Id);
		let f: CGRect = msg!(v, "frame"; -> CGRect);
		let mut s: Vec<(String, String)> = vec![
			("class".into(), objc::class_name(objc::object_getClass(v))),
			("frame".into(), format!("{:.1} {:.1} {:.1}×{:.1}", f.x, f.y, f.w, f.h)),
			("backgroundColor".into(), desc(msg!(v, "backgroundColor"; -> Id))),
			("cornerRadius".into(), format!("{}", msg!(layer, "cornerRadius"; -> f64))),
			("maskedCorners".into(), format!("{}", msg!(layer, "maskedCorners"; -> usize))),
			("masksToBounds".into(), format!("{}", msg!(layer, "masksToBounds"; -> bool))),
			("borderWidth".into(), format!("{}", msg!(layer, "borderWidth"; -> f64))),
			("borderColor".into(), cg_desc(msg!(layer, "borderColor"; -> usize))),
			("opacity".into(), format!("{}", msg!(layer, "opacity"; -> f32))),
			("hidden".into(), format!("{}", msg!(v, "isHidden"; -> bool))),
		];
		let subs: Id = msg!(layer, "sublayers"; -> Id);
		let n: usize = if subs.is_null() { 0 } else { msg!(subs, "count"; -> usize) };
		for i in 0..n {
			let l: Id = msg!(subs, "objectAtIndex:", i => usize; -> Id);
			let name = objc::class_name(objc::object_getClass(l));
			if name.ends_with("PaddingClipLayer") || name.ends_with("BorderLayer") {
				s.push((
					format!("{} background", name.trim_start_matches("LibdiscordHost.")),
					cg_desc(msg!(l, "backgroundColor"; -> usize)),
				));
			}
		}
		if tree::host_class(objc::object_getClass(v)).is_some_and(|k| k.0 == Kind::Text) {
			let a: Id = msg!(v, "attributedText"; -> Id);
			if !a.is_null() && msg!(a, "length"; -> usize) > 0 {
				let font: Id = msg!(a, "attribute:atIndex:effectiveRange:", objc::nsstring("NSFont") => Id, 0usize => usize, std::ptr::null_mut::<std::ffi::c_void>() => *mut std::ffi::c_void; -> Id);
				s.push(("font".into(), desc(font)));
				s.push(("text".into(), objc::nsstring_to_string(msg!(a, "string"; -> Id)).unwrap_or_default()));
			}
		}
		let k = v as usize;
		if let Some(l) = STYLED.with(|m| m.borrow().get(&k).map(|s| format!("{:?}", s.look))) {
			s.push(("bd look".into(), l));
		}
		// (the rules that matched, from the sheets on now)
		let b = tree::build();
		let rules: Vec<Value> = match (b.nodes.iter().position(|n| n.view as usize == k), ENGINE.lock()) {
			(Some(i), Ok(g)) => match g.as_ref() {
				Some(e) => {
					let (w, h, sc) = MEDIA.with(|m| m.get());
					let media = MediaContext {
						platform: Platform::Ios,
						coarse_pointer: true,
						can_hover: false,
						width: w as f32,
						height: h as f32,
						resolution: sc as f32,
						..Default::default()
					};
					e.matched_rules_in(b.tree.node(i), &media)
						.into_iter()
						.map(|r| {
							json!({
								"selector": r.selector,
								"sheet": r.sheet,
								"specificity": [r.specificity.0, r.specificity.1, r.specificity.2],
								"decls": r.decls.iter().map(|d| format!("{}: {}{}", d.name, d.value, if d.important { " !important" } else { "" })).collect::<Vec<_>>(),
							})
						})
						.collect()
				}
				None => vec![],
			},
			_ => vec![],
		};
		for r in &rules {
			s.push((
				format!("rule {}", r["selector"].as_str().unwrap_or_default()),
				r["decls"]
					.as_array()
					.map(|d| d.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; "))
					.unwrap_or_default(),
			));
		}
		let attrs: Vec<String> = b
			.nodes
			.iter()
			.position(|n| n.view as usize == k)
			.map(|i| b.tree.nodes[i].attrs.iter().map(|(a, v)| format!("{a}=\"{v}\"")).collect())
			.unwrap_or_default();
		s.push(("attributes".into(), attrs.join(" ")));
		s.push(("styled by bd".into(), format!("{}", STYLED.with(|m| m.borrow().contains_key(&k)))));
		s.push(("style cached".into(), format!("{}", CACHE.with(|c| c.borrow().contains_key(&k)))));
		json!({ "style": s.into_iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(), "rules": rules })
	}
}

/// Outline a view (None: take the outline off).
pub unsafe fn highlight(key: Option<u64>, host: bool) -> Result<(), String> {
	unsafe {
		let old = HIGHLIGHT.with(|h| h.replace(0));
		if old != 0 {
			let l = old as Id;
			let _: () = msg!(l, "removeFromSuperlayer"; -> ());
			let _: () = msg!(l, "release"; -> ());
		}
		let Some(key) = key else { return Ok(()) };
		let v = find(key, host).ok_or("no such element")?;
		let w: Id = msg!(v, "window"; -> Id);
		if w.is_null() {
			return Err("not in a window".into());
		}
		let r = in_window(v);
		let l: Id = msg!(msg!(objc::class("CALayer"), "alloc"; -> Id), "init"; -> Id);
		let fill: usize = msg!(msg!(objc::class("UIColor"), "colorWithRed:green:blue:alpha:", 0.35f64 => f64, 0.55f64 => f64, 1.0f64 => f64, 0.25f64 => f64; -> Id), "CGColor"; -> usize);
		let line: usize = msg!(msg!(objc::class("UIColor"), "colorWithRed:green:blue:alpha:", 0.35f64 => f64, 0.55f64 => f64, 1.0f64 => f64, 1.0f64 => f64; -> Id), "CGColor"; -> usize);
		let _: () = msg!(l, "setBackgroundColor:", fill => usize; -> ());
		let _: () = msg!(l, "setBorderColor:", line => usize; -> ());
		let _: () = msg!(l, "setBorderWidth:", 1.5f64 => f64; -> ());
		let _: () = msg!(l, "setZPosition:", 1.0e9f64 => f64; -> ());
		let _: () = msg!(l, "setFrame:", CGRect { x: r[0] as f64, y: r[1] as f64, w: r[2] as f64, h: r[3] as f64 } => CGRect; -> ());
		let wl: Id = msg!(w, "layer"; -> Id);
		let _: () = msg!(wl, "addSublayer:", l => Id; -> ());
		HIGHLIGHT.with(|h| h.set(l as usize));
		Ok(())
	}
}

// ------------------------------------------------------------------ picking

static PICKING: AtomicBool = AtomicBool::new(false);
static LAST_HOVER: AtomicU64 = AtomicU64::new(0);

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
	x: f64,
	y: f64,
}

pub fn picking() -> bool {
	PICKING.load(Ordering::Acquire)
}

pub fn pick_start() {
	LAST_HOVER.store(0, Ordering::Relaxed);
	PICKING.store(true, Ordering::Release);
	tracing::info!(target: "bd::inspector", "picking: touch a view");
}

/// Picking off (`cancelled`: the inspector asked, it hears back).
pub fn pick_stop(cancelled: bool) {
	if PICKING.swap(false, Ordering::AcqRel) && cancelled {
		crate::inspector::broadcast("pick.cancelled", Value::Null);
	}
	let _ = unsafe { highlight(None, true) };
}

/// The host view at `p` (window coordinates) in window `w`: the view UIKit
/// would give the touch to (so see-through overlays let it through), up to
/// its nearest host view, then down to the deepest one under the point
/// (labels and images don't take touches themselves).
unsafe fn hit(w: Id, p: CGPoint) -> Option<Id> {
	unsafe fn inside(v: Id, p: CGPoint) -> bool {
		unsafe {
			if msg!(v, "isHidden"; -> bool) || msg!(v, "alpha"; -> f64) < 0.01 {
				return false;
			}
			let r = in_window(v);
			p.x >= r[0] as f64 && p.y >= r[1] as f64 && p.x < (r[0] + r[2]) as f64 && p.y < (r[1] + r[3]) as f64
		}
	}
	/// The deepest host view under `p` in `v` (front-most first), else `v`.
	unsafe fn down(v: Id, p: CGPoint) -> Option<Id> {
		unsafe {
			for s in subviews(v).into_iter().rev() {
				if !msg!(s, "isHidden"; -> bool) && msg!(s, "alpha"; -> f64) >= 0.01 {
					let deeper = down(s, p);
					if deeper.is_some() {
						return deeper;
					}
				}
			}
			(tree::host_class(objc::object_getClass(v)).is_some() && inside(v, p)).then_some(v)
		}
	}
	unsafe {
		let local: CGPoint = msg!(w, "convertPoint:fromView:", p => CGPoint, std::ptr::null_mut::<std::ffi::c_void>() => Id; -> CGPoint);
		let mut v: Id = msg!(w, "hitTest:withEvent:", local => CGPoint, std::ptr::null_mut::<std::ffi::c_void>() => Id; -> Id);
		while !v.is_null() && v != w && tree::host_class(objc::object_getClass(v)).is_none() {
			v = msg!(v, "superview"; -> Id);
		}
		if v.is_null() || v == w {
			return None;
		}
		down(v, p).or(Some(v))
	}
}

/// What the inspector shows of a picked view: its key, tag, `tag#id`, box
/// and (`with_path`) the keys from its window down to it.
unsafe fn pick_event(v: Id, w: Id, with_path: bool) -> PickEvent {
	unsafe {
		let (tag, id) = match tree::host_class(objc::object_getClass(v)) {
			Some((_, tag, _)) => (tag, ident(v)),
			None => ("view", None),
		};
		let mut path = vec![];
		if with_path {
			let mut a = v;
			while !a.is_null() && a != w {
				if tree::host_class(objc::object_getClass(a)).is_some() {
					path.push(a as u64);
				}
				a = msg!(a, "superview"; -> Id);
			}
			path.push(w as u64);
			path.reverse();
		}
		let r = in_window(v);
		PickEvent {
			id: v as u64,
			role: tag.into(),
			label: Some(match id {
				Some(i) => format!("{tag}#{i}"),
				None => tag.into(),
			}),
			frame: r.map(f64::from),
			path,
		}
	}
}

/// A touch while picking (the hook on `-[UIApplication sendEvent:]`).
/// True: it was the picker's, Phoenix doesn't get it.
pub unsafe fn pick_touch(e: Id) -> bool {
	if !picking() {
		return false;
	}
	unsafe {
		// (UIEventTypeTouches = 0)
		if e.is_null() || msg!(e, "type"; -> isize) != 0 {
			return false;
		}
		let touches: Id = msg!(e, "allTouches"; -> Id);
		let t: Id = if touches.is_null() {
			std::ptr::null_mut()
		} else {
			msg!(touches, "anyObject"; -> Id)
		};
		if t.is_null() {
			return true;
		}
		let w: Id = msg!(t, "window"; -> Id);
		if w.is_null() {
			return true;
		}
		let p: CGPoint = msg!(t, "locationInView:", std::ptr::null_mut::<std::ffi::c_void>() => Id; -> CGPoint);
		let phase: isize = msg!(t, "phase"; -> isize);
		let Some(v) = hit(w, p) else { return true };
		match phase {
			// (began, moved, stationary)
			0..=2 => {
				let key = v as u64;
				if LAST_HOVER.swap(key, Ordering::Relaxed) != key {
					let _ = highlight(Some(key), true);
					crate::inspector::broadcast("pick.hover", serde_json::to_value(pick_event(v, w, false)).unwrap_or_default());
				}
			}
			// (ended)
			3 => {
				PICKING.store(false, Ordering::Release);
				let _ = highlight(Some(v as u64), true);
				let ev = pick_event(v, w, true);
				tracing::info!(target: "bd::inspector", label = ?ev.label, "picked");
				crate::inspector::broadcast("pick.done", serde_json::to_value(ev).unwrap_or_default());
			}
			_ => {}
		}
		true
	}
}

/// The host view at a point (window coordinates) in each window, front
/// window first (`gpui.hit`).
pub unsafe fn hit_json(x: f64, y: f64) -> Value {
	unsafe {
		let p = CGPoint { x, y };
		Value::Array(
			windows()
				.into_iter()
				.rev()
				.filter_map(|w| {
					let v = hit(w, p)?;
					let ev = pick_event(v, w, true);
					Some(json!({ "key": ev.id, "label": ev.label, "bounds": ev.frame, "depth": ev.path.len(), "path": ev.path }))
				})
				.collect(),
		)
	}
}
