//! Phoenix's GPUI element tree, read through AccessKit's NSAccessibility
//! bridge (public API, no addresses), plus highlight + picker.
//!
//! All AppKit / accessibility calls happen on the main thread.

use betterdiscord::apple::objc::{self, Id, Imp, Sel};
use betterdiscord::msg;
use desktop_core::settings_host::Pointer;
use crate::settings_input as bd_ui_input;
use devtools_protocol::{ElementNode, ElementWindow, PickEvent};
use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct CGRect {
	x: f64,
	y: f64,
	w: f64,
	h: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CGPoint {
	x: f64,
	y: f64,
}

const MAX_DEPTH: usize = 128;
const MAX_NODES: usize = 30_000;
const HIGHLIGHT_ID: &str = "app.betterdiscord.inspector-highlight";

unsafe fn responds(obj: Id, s: &str) -> bool {
	unsafe { !obj.is_null() && msg!(obj, "respondsToSelector:", objc::sel(s) => Sel; -> bool) }
}

unsafe fn str_attr(obj: Id, s: &str) -> Option<String> {
	unsafe {
		if !responds(obj, s) {
			return None;
		}
		let send: unsafe extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc::objc_msgSend as *const ());
		let v: Id = send(obj, objc::sel(s));
		if v.is_null() {
			return None;
		}
		// values can be NSString/NSNumber/NSAttributedString: use -description
		let is_str: bool = msg!(v, "isKindOfClass:", objc::class("NSString") => Id; -> bool);
		let s = if is_str { v } else { msg!(v, "description"; -> Id) };
		objc::nsstring_to_string(s).filter(|s| !s.is_empty())
	}
}

unsafe fn bool_attr(obj: Id, s: &str) -> bool {
	unsafe {
		if !responds(obj, s) {
			return false;
		}
		let send: unsafe extern "C" fn(Id, Sel) -> bool = std::mem::transmute(objc::objc_msgSend as *const ());
		send(obj, objc::sel(s))
	}
}

/// AccessKit state flags → the names the style tree uses.
unsafe fn states(el: Id) -> Vec<String> {
	unsafe {
		let mut out = vec![];
		if bool_attr(el, "isAccessibilitySelected") {
			out.push("selected".into());
		}
		if bool_attr(el, "isAccessibilityExpanded") {
			out.push("expanded".into());
		}
		if responds(el, "isAccessibilityEnabled") && !bool_attr(el, "isAccessibilityEnabled") {
			out.push("disabled".into());
		}
		if bool_attr(el, "isAccessibilityFocused") {
			out.push("focused".into());
		}
		// checkboxes / switches report their state as a value of 1
		let role = str_attr(el, "accessibilityRole").unwrap_or_default();
		if matches!(role.as_str(), "AXCheckBox" | "AXSwitch" | "AXRadioButton" | "AXToggle")
			&& str_attr(el, "accessibilityValue").as_deref() == Some("1")
		{
			out.push("checked".into());
		}
		out
	}
}

unsafe fn children(obj: Id) -> Vec<Id> {
	unsafe {
		if !responds(obj, "accessibilityChildren") {
			return vec![];
		}
		let arr: Id = msg!(obj, "accessibilityChildren"; -> Id);
		if arr.is_null() {
			return vec![];
		}
		let n: usize = msg!(arr, "count"; -> usize);
		(0..n).map(|i| msg!(arr, "objectAtIndex:", i => usize; -> Id)).collect()
	}
}

unsafe fn screen_frame(obj: Id) -> CGRect {
	unsafe {
		if responds(obj, "accessibilityFrame") {
			msg!(obj, "accessibilityFrame"; -> CGRect)
		} else {
			CGRect::default()
		}
	}
}

pub(crate) unsafe fn windows() -> Vec<Id> {
	unsafe {
		let app: Id = msg!(objc::class("NSApplication"), "sharedApplication"; -> Id);
		let arr: Id = msg!(app, "windows"; -> Id);
		let n: usize = msg!(arr, "count"; -> usize);
		(0..n).map(|i| msg!(arr, "objectAtIndex:", i => usize; -> Id)).collect()
	}
}

/// The GPUI view of a window (found by class name, incl. AccessKit's isa-swizzled subclass).
pub(crate) unsafe fn gpui_view(window: Id) -> Option<Id> {
	unsafe fn search(v: Id, depth: usize) -> Option<Id> {
		unsafe {
			if objc::class_name(objc::object_getClass(v)).contains("GPUIView") {
				return Some(v);
			}
			if depth > 8 {
				return None;
			}
			let arr: Id = msg!(v, "subviews"; -> Id);
			let n: usize = msg!(arr, "count"; -> usize);
			(0..n).find_map(|i| search(msg!(arr, "objectAtIndex:", i => usize; -> Id), depth + 1))
		}
	}
	unsafe {
		let content: Id = msg!(window, "contentView"; -> Id);
		if content.is_null() { None } else { search(content, 0) }
	}
}

/// Screen rect (bottom-left origin) -> window coords with top-left origin.
unsafe fn to_window_tl(window: Id, r: CGRect) -> [f64; 4] {
	unsafe {
		let wr: CGRect = msg!(window, "convertRectFromScreen:", r => CGRect; -> CGRect);
		let content: Id = msg!(window, "contentView"; -> Id);
		let cb: CGRect = msg!(content, "frame"; -> CGRect);
		let frame: CGRect = msg!(window, "frame"; -> CGRect);
		// window coords are bottom-left within the full window frame
		let h = if cb.h > 0.0 { frame.h.max(cb.h) } else { frame.h };
		[wr.x, h - (wr.y + wr.h), wr.w, wr.h]
	}
}

/// Screen rect → GPUI window coordinates (content view, top-left origin).
unsafe fn to_content_tl(window: Id, r: CGRect) -> [f32; 4] {
	unsafe {
		let wr: CGRect = msg!(window, "convertRectFromScreen:", r => CGRect; -> CGRect);
		let content: Id = msg!(window, "contentView"; -> Id);
		let cr: CGRect = msg!(content, "convertRect:fromView:", wr => CGRect, std::ptr::null_mut::<c_void>() => Id; -> CGRect);
		let flipped: bool = msg!(content, "isFlipped"; -> bool);
		let cb: CGRect = msg!(content, "bounds"; -> CGRect);
		let y = if flipped { cr.y } else { cb.h - (cr.y + cr.h) };
		[cr.x as f32, y as f32, cr.w as f32, cr.h as f32]
	}
}

/// GPUI window coordinates (content view, top-left origin) → screen rect.
unsafe fn content_tl_to_screen(window: Id, c: [f32; 4]) -> CGRect {
	unsafe {
		let content: Id = msg!(window, "contentView"; -> Id);
		let flipped: bool = msg!(content, "isFlipped"; -> bool);
		let cb: CGRect = msg!(content, "bounds"; -> CGRect);
		let (x, w, h) = (c[0] as f64, c[2] as f64, c[3] as f64);
		let y = if flipped { c[1] as f64 } else { cb.h - (c[1] as f64 + h) };
		let in_window: CGRect =
			msg!(content, "convertRect:toView:", CGRect { x, y, w, h } => CGRect, std::ptr::null_mut::<c_void>() => Id; -> CGRect);
		msg!(window, "convertRectToScreen:", in_window => CGRect; -> CGRect)
	}
}

/// A point of `event` in GPUI window coordinates (content view, top-left origin).
pub(crate) unsafe fn content_point(window: Id, event: Id) -> (f32, f32) {
	unsafe {
		let p: CGPoint = msg!(event, "locationInWindow"; -> CGPoint);
		let content: Id = msg!(window, "contentView"; -> Id);
		let cp: CGPoint = msg!(content, "convertPoint:fromView:", p => CGPoint, std::ptr::null_mut::<c_void>() => Id; -> CGPoint);
		let flipped: bool = msg!(content, "isFlipped"; -> bool);
		let cb: CGRect = msg!(content, "bounds"; -> CGRect);
		(cp.x as f32, if flipped { cp.y as f32 } else { (cb.h - cp.y) as f32 })
	}
}

/// Highlight a GPUI element (key from `gpui.tree`) in its window.
pub fn gpui_highlight(key: Option<u64>) -> Result<(), String> {
	let Some(key) = key else {
		objc::on_main(|| unsafe { clear_highlights() });
		return Ok(());
	};
	// no bounds (text GPUI lays out inside a wrapper), or redrawn away since
	// the tree was read: nothing to outline, which isn't an error
	let Some(found) = desktop_core::gpuitree::locate(key) else {
		objc::on_main(|| unsafe { clear_highlights() });
		return Ok(());
	};
	let Some(ns) = super::gpui::ns_window_for(found.window) else {
		objc::on_main(|| unsafe { clear_highlights() });
		return Ok(());
	};
	objc::on_main(move || unsafe { draw_highlight(ns as Id, content_tl_to_screen(ns as Id, found.bounds)) });
	Ok(())
}

unsafe fn node(window: Id, el: Id, depth: usize, budget: &mut usize) -> ElementNode {
	VIEWS.with(|v| {
		if v.borrow().is_none() {
			*v.borrow_mut() = Some(desktop_core::viewtrack::snapshot());
		}
	});
	unsafe {
		*budget = budget.saturating_sub(1);
		let kids = if depth < MAX_DEPTH && *budget > 0 {
			children(el).into_iter().map(|c| node(window, c, depth + 1, budget)).collect()
		} else {
			vec![]
		};
		ElementNode {
			id: el as u64,
			role: str_attr(el, "accessibilityRole").unwrap_or_else(|| "?".into()),
			subrole: str_attr(el, "accessibilitySubrole"),
			label: str_attr(el, "accessibilityLabel"),
			title: str_attr(el, "accessibilityTitle"),
			value: str_attr(el, "accessibilityValue").map(|v| v.chars().take(200).collect()),
			identifier: str_attr(el, "accessibilityIdentifier"),
			frame: to_window_tl(window, screen_frame(el)),
			states: states(el),
			view: {
				let c = to_content_tl(window, screen_frame(el));
				let (cx, cy) = (c[0] + c[2] / 2.0, c[1] + c[3] / 2.0);
				VIEWS.with(|v| {
					v.borrow()
						.as_ref()
						.and_then(|s| desktop_core::viewtrack::view_at(s, cx, cy))
						.map(str::to_owned)
				})
			},
			gpui: gpui_match(to_content_tl(window, screen_frame(el))),
			children: kids,
		}
	}
}

/// GPUI element whose bounds equal `c` (content coords) within 1.5 px; the
/// deepest wins (a container and its only child can share bounds).
fn gpui_match(c: [f32; 4]) -> Option<devtools_protocol::GpuiMatch> {
	GPUI.with(|g| {
		let g = g.borrow();
		g.iter()
			.filter(|(b, _, _)| (0..4).all(|k| (b[k] - c[k]).abs() <= 1.5))
			.max_by_key(|(_, d, _)| *d)
			.map(|(_, _, m)| m.clone())
	})
}

thread_local! {
	/// GPUI elements of the window being walked
	static GPUI: std::cell::RefCell<Vec<([f32; 4], usize, devtools_protocol::GpuiMatch)>> = const { std::cell::RefCell::new(Vec::new()) };
	/// view snapshot for the tree walk in progress
	static VIEWS: std::cell::RefCell<Option<std::sync::Arc<Vec<desktop_core::viewtrack::ViewRect>>>> = const { std::cell::RefCell::new(None) };
}

pub fn tree() -> Vec<ElementWindow> {
	VIEWS.with(|v| *v.borrow_mut() = None);
	objc::on_main(|| unsafe {
		let mut budget = MAX_NODES;
		windows()
			.into_iter()
			.filter_map(|w| {
				let v = gpui_view(w)?;
				let flat = desktop_core::gpuitree::flat_for_ns_window(w as usize);
				GPUI.with(|g| *g.borrow_mut() = flat);
				let root = node(w, v, 0, &mut budget);
				Some(ElementWindow {
					window_id: w as u64,
					title: objc::nsstring_to_string(msg!(w, "title"; -> Id)).unwrap_or_default(),
					root,
					truncated: budget == 0,
				})
			})
			.collect()
	})
}

/// Find a live element by id (validated by walking; ids from the wire are
/// never dereferenced directly). Returns (window, element, path).
unsafe fn find(id: u64) -> Option<(Id, Id, Vec<u64>)> {
	unsafe fn walk(el: Id, id: u64, depth: usize, path: &mut Vec<u64>, budget: &mut usize) -> bool {
		unsafe {
			*budget = budget.saturating_sub(1);
			path.push(el as u64);
			if el as u64 == id {
				return true;
			}
			if depth < MAX_DEPTH && *budget > 0 {
				for c in children(el) {
					if walk(c, id, depth + 1, path, budget) {
						return true;
					}
				}
			}
			path.pop();
			false
		}
	}
	unsafe {
		let mut budget = MAX_NODES;
		for w in windows() {
			let Some(v) = gpui_view(w) else { continue };
			let mut path = vec![];
			if walk(v, id, 0, &mut path, &mut budget) {
				return Some((w, id as Id, path));
			}
		}
	}
	None
}

// ------------------------------------------------------------------ highlight

extern "C" fn hit_test_none(_this: Id, _cmd: Sel, _p: CGPoint) -> Id {
	std::ptr::null_mut()
}

unsafe fn theme_frame(window: Id) -> Id {
	unsafe {
		let content: Id = msg!(window, "contentView"; -> Id);
		let sup: Id = msg!(content, "superview"; -> Id);
		if sup.is_null() { content } else { sup }
	}
}

/// Remove highlight overlays from all windows.
pub unsafe fn clear_highlights() {
	unsafe {
		for w in windows() {
			let root = theme_frame(w);
			if root.is_null() {
				continue;
			}
			let arr: Id = msg!(root, "subviews"; -> Id);
			let n: usize = msg!(arr, "count"; -> usize);
			let subs: Vec<Id> = (0..n).map(|i| msg!(arr, "objectAtIndex:", i => usize; -> Id)).collect();
			for sv in subs {
				if objc::nsstring_to_string(msg!(sv, "identifier"; -> Id)).as_deref() == Some(HIGHLIGHT_ID) {
					msg!(sv, "removeFromSuperview"; -> ());
				}
			}
		}
	}
}

/// Draw a click-through overlay at screen rect `r` in `window`.
pub unsafe fn draw_highlight(window: Id, r: CGRect) {
	unsafe {
		clear_highlights();
		let root = theme_frame(window);
		let in_window: CGRect = msg!(window, "convertRectFromScreen:", r => CGRect; -> CGRect);
		let in_root: CGRect = msg!(root, "convertRect:fromView:", in_window => CGRect, std::ptr::null_mut::<c_void>() => Id; -> CGRect);
		let cls = objc::subclass(
			"BDInspectorHighlightView",
			"NSView",
			&[("hitTest:", hit_test_none as Imp, "@32@0:8{CGPoint=dd}16")],
		);
		let ov: Id = msg!(cls, "alloc"; -> Id);
		let ov: Id = msg!(ov, "initWithFrame:", in_root => CGRect; -> Id);
		msg!(ov, "setWantsLayer:", true => bool; -> ());
		let layer: Id = msg!(ov, "layer"; -> Id);
		let blue: Id = msg!(objc::class("NSColor"), "colorWithSRGBRed:green:blue:alpha:",
            0.227f64 => f64, 0.443f64 => f64, 0.757f64 => f64, 1.0f64 => f64; -> Id);
		let fill: Id = msg!(blue, "colorWithAlphaComponent:", 0.18f64 => f64; -> Id);
		msg!(layer, "setBorderWidth:", 2.0f64 => f64; -> ());
		msg!(layer, "setBorderColor:", msg!(blue, "CGColor"; -> *const c_void) => *const c_void; -> ());
		msg!(layer, "setBackgroundColor:", msg!(fill, "CGColor"; -> *const c_void) => *const c_void; -> ());
		msg!(ov, "setIdentifier:", objc::nsstring(HIGHLIGHT_ID) => Id; -> ());
		msg!(root, "addSubview:", ov => Id; -> ());
		msg!(ov, "release"; -> ());
	}
}

pub fn highlight(id: Option<u64>) -> Result<(), String> {
	objc::on_main(|| unsafe {
		match id {
			None => {
				clear_highlights();
				Ok(())
			}
			Some(id) => {
				let (w, el, _) = find(id).ok_or("element not found (UI changed?)")?;
				draw_highlight(w, screen_frame(el));
				Ok(())
			}
		}
	})
}

// ------------------------------------------------------------------ picker

static PICKING: AtomicBool = AtomicBool::new(false);
static SWALLOW_UP: AtomicBool = AtomicBool::new(false);
static LAST_HOVER: AtomicU64 = AtomicU64::new(0);
static SEEN_MOVE: AtomicBool = AtomicBool::new(false);
static ORIG: OnceLock<[usize; 4]> = OnceLock::new(); // mouseMoved, mouseDown, mouseUp, keyDown
static ORIG_SEND_EVENT: OnceLock<usize> = OnceLock::new();

pub fn pick_start() {
	// pick against a tree rebuilt from a complete frame
	desktop_core::gpuitree::request_full_frame();
	LAST_HOVER.store(0, Ordering::Relaxed);
	SEEN_MOVE.store(false, Ordering::Relaxed);
	PICKING.store(true, Ordering::Relaxed);
	tracing::info!(target: "bd::inspector", "picker: hover over Phoenix, click to select, Esc to cancel");
}

pub fn pick_stop(cancelled: bool) {
	if PICKING.swap(false, Ordering::Relaxed) && cancelled {
		desktop_core::inspector::broadcast("pick.cancelled", serde_json::Value::Null);
	}
	objc::on_main(|| unsafe { clear_highlights() });
}

/// GPUI element under the mouse for `event` in GPUI view `view` (from the
/// live element tree, not AccessKit).
unsafe fn hit(view: Id, event: Id) -> Option<(Id, desktop_core::gpuitree::Located)> {
	unsafe {
		let window: Id = msg!(view, "window"; -> Id);
		if window.is_null() {
			return None;
		}
		let (x, y) = content_point(window, event);
		desktop_core::gpuitree::hit(window as usize, x, y).map(|l| (window, l))
	}
}

/// `id` is the element's GPUI key; `role` its tag; `label` its `div#id.class`.
fn pick_event(l: &desktop_core::gpuitree::Located, with_path: bool) -> PickEvent {
	PickEvent {
		id: l.path.last().copied().unwrap_or_default(),
		role: l.label.split(['#', '.']).next().unwrap_or_default().to_owned(),
		label: Some(l.label.clone()),
		frame: l.bounds.map(f64::from),
		path: if with_path { l.path.clone() } else { vec![] },
	}
}

fn orig(i: usize) -> Option<extern "C" fn(Id, Sel, Id)> {
	ORIG.get().map(|o| o[i]).filter(|&p| p != 0).map(|p| unsafe { std::mem::transmute(p) })
}

/// The pointer's place and button for CSS `:hover`/`:active` (see
/// `paint::pointer_event`).
fn report_pointer(view: Id, event: Id, pressed: Option<bool>) {
	static DOWN: AtomicBool = AtomicBool::new(false);
	if let Some(p) = pressed {
		DOWN.store(p, Ordering::Relaxed);
	}
	let _ = std::panic::catch_unwind(|| unsafe {
		let window: Id = msg!(view, "window"; -> Id);
		if window.is_null() {
			return;
		}
		let (x, y) = content_point(window, event);
		desktop_core::paint::pointer_event(window as usize, x, y, DOWN.load(Ordering::Relaxed));
	});
}

extern "C" fn mouse_moved(this: Id, cmd: Sel, event: Id) {
	report_pointer(this, event, None);
	if bd_ui_input::pointer(this, event, Pointer::Move) {
		return;
	}
	if PICKING.load(Ordering::Relaxed) {
		let _ = std::panic::catch_unwind(|| unsafe {
			let h = hit(this, event);
			if !SEEN_MOVE.swap(true, Ordering::Relaxed) {
				tracing::debug!(target: "bd::inspector", hit = h.is_some(),
                    class = %objc::class_name(objc::object_getClass(this)), "picker: first mouse move");
			}
			if let Some((w, l)) = h {
				let key = l.path.last().copied().unwrap_or_default();
				if LAST_HOVER.swap(key, Ordering::Relaxed) != key {
					draw_highlight(w, content_tl_to_screen(w, l.bounds));
					let ev = pick_event(&l, false);
					desktop_core::inspector::broadcast("pick.hover", serde_json::to_value(ev).unwrap());
				}
			}
		});
	}
	if let Some(f) = orig(0) {
		f(this, cmd, event);
	}
}

static ORIG_EXTRA: OnceLock<[usize; 3]> = OnceLock::new(); // mouseExited, mouseDragged, scrollWheel

extern "C" fn mouse_exited(this: Id, cmd: Sel, event: Id) {
	let _ = std::panic::catch_unwind(|| unsafe {
		let window: Id = msg!(this, "window"; -> Id);
		if !window.is_null() {
			desktop_core::paint::pointer_left(window as usize);
		}
	});
	if let Some(&p) = ORIG_EXTRA.get().map(|o| &o[0])
		&& p != 0
	{
		let f: extern "C" fn(Id, Sel, Id) = unsafe { std::mem::transmute(p) };
		f(this, cmd, event);
	}
}

extern "C" fn mouse_dragged(this: Id, cmd: Sel, event: Id) {
	report_pointer(this, event, None);
	if bd_ui_input::pointer(this, event, Pointer::Move) {
		return;
	}
	if let Some(&p) = ORIG_EXTRA.get().map(|o| &o[1])
		&& p != 0
	{
		let f: extern "C" fn(Id, Sel, Id) = unsafe { std::mem::transmute(p) };
		f(this, cmd, event);
	}
}

extern "C" fn scroll_wheel(this: Id, cmd: Sel, event: Id) {
	if bd_ui_input::scroll(this, event) {
		return;
	}
	if let Some(&p) = ORIG_EXTRA.get().map(|o| &o[2])
		&& p != 0
	{
		let f: extern "C" fn(Id, Sel, Id) = unsafe { std::mem::transmute(p) };
		f(this, cmd, event);
	}
}

extern "C" fn mouse_down(this: Id, cmd: Sel, event: Id) {
	report_pointer(this, event, Some(true));
	if PICKING.load(Ordering::Relaxed) {
		let _ = std::panic::catch_unwind(|| unsafe {
			if let Some((w, l)) = hit(this, event) {
				PICKING.store(false, Ordering::Relaxed);
				SWALLOW_UP.store(true, Ordering::Relaxed);
				draw_highlight(w, content_tl_to_screen(w, l.bounds));
				let ev = pick_event(&l, true);
				desktop_core::inspector::broadcast("pick.done", serde_json::to_value(ev).unwrap());
			}
		});
		return; // swallow the click
	}
	if bd_ui_input::pointer(this, event, Pointer::Down) {
		return;
	}
	if let Some(f) = orig(1) {
		f(this, cmd, event);
	}
}

extern "C" fn mouse_up(this: Id, cmd: Sel, event: Id) {
	report_pointer(this, event, Some(false));
	if SWALLOW_UP.swap(false, Ordering::Relaxed) {
		return;
	}
	if bd_ui_input::pointer(this, event, Pointer::Up) {
		return;
	}
	if let Some(f) = orig(2) {
		f(this, cmd, event);
	}
}

extern "C" fn key_down(this: Id, cmd: Sel, event: Id) {
	if PICKING.load(Ordering::Relaxed) {
		let code: u16 = unsafe { msg!(event, "keyCode"; -> u16) };
		if code == 53 {
			// Esc
			pick_stop(true);
			return;
		}
	}
	// (keys sent to the view itself, not through the app: synthetic input)
	if bd_ui_input::key(event) {
		return;
	}
	if let Some(f) = orig(3) {
		f(this, cmd, event);
	}
}

const NS_EVENT_KEY_DOWN: u64 = 10;
const KEY_ESCAPE: u16 = 53;

/// `-[GPUIApplication sendEvent:]`: every event passes here before Phoenix's
/// own routing (local monitors, performKeyEquivalent, first responder), so
/// Esc is caught reliably while picking.
extern "C" fn app_send_event(this: Id, cmd: Sel, event: Id) {
	if PICKING.load(Ordering::Relaxed) && !event.is_null() {
		let ty: u64 = unsafe { msg!(event, "type"; -> u64) };
		if ty == NS_EVENT_KEY_DOWN && unsafe { msg!(event, "keyCode"; -> u16) } == KEY_ESCAPE {
			pick_stop(true);
			return;
		}
	}
	// (keys for a BD field with focus, before Discord's shortcuts)
	if !event.is_null() && unsafe { msg!(event, "type"; -> u64) } == NS_EVENT_KEY_DOWN && bd_ui_input::key(event) {
		return;
	}
	if let Some(&orig) = ORIG_SEND_EVENT.get() {
		let f: extern "C" fn(Id, Sel, Id) = unsafe { std::mem::transmute(orig) };
		f(this, cmd, event);
	}
}

/// Hook the application class's `sendEvent:` (call when `GPUIApplication` exists).
pub fn install_app_hook(cls: objc::Class) {
	let prev = unsafe { objc::swizzle(cls, "sendEvent:", app_send_event as Imp, "v24@0:8@16") };
	let _ = ORIG_SEND_EVENT.set(prev as usize);
	betterdiscord::status::set(
		"inspector.picker.app",
		true,
		format!("{} sendEvent: swizzled (Esc)", objc::class_name(cls)),
	);
}

/// Install the picker hooks on GPUIView (call from the class-registered callback).
pub fn install_picker(cls: objc::Class) {
	unsafe {
		let a = objc::swizzle(cls, "mouseMoved:", mouse_moved as Imp, "v24@0:8@16") as usize;
		let b = objc::swizzle(cls, "mouseDown:", mouse_down as Imp, "v24@0:8@16") as usize;
		let c = objc::swizzle(cls, "mouseUp:", mouse_up as Imp, "v24@0:8@16") as usize;
		let d = objc::swizzle(cls, "keyDown:", key_down as Imp, "v24@0:8@16") as usize;
		let _ = ORIG.set([a, b, c, d]);
		// (CSS :hover ends when the pointer leaves; follows it while dragging)
		let e = objc::swizzle(cls, "mouseExited:", mouse_exited as Imp, "v24@0:8@16") as usize;
		let f = objc::swizzle(cls, "mouseDragged:", mouse_dragged as Imp, "v24@0:8@16") as usize;
		// (BD UI's pages scroll)
		let g = objc::swizzle(cls, "scrollWheel:", scroll_wheel as Imp, "v24@0:8@16") as usize;
		let _ = ORIG_EXTRA.set([e, f, g]);
	}
	betterdiscord::status::set("inspector.picker", true, "GPUIView mouseMoved:/mouseDown:/mouseUp:/keyDown: swizzled");
}

/// Make every GPUI window lay everything out again: widen (and heighten)
/// each by a point and put it back. Phoenix keeps components it rendered (and lists their
/// rows) until their size changes, through GPUI's full frames too; used when
/// what a stylesheet takes out of layout changes (rarely: at startup, on an
/// edit of the sheet).
pub fn nudge_window_sizes() {
	objc::later_on_main(|| unsafe {
		let mut nudged: Vec<(usize, CGRect)> = vec![];
		for w in windows() {
			if gpui_view(w).is_none() || !msg!(w, "isVisible"; -> bool) {
				continue;
			}
			let f: CGRect = msg!(w, "frame"; -> CGRect);
			// (taller too: a list as wide as before, e.g. a fixed-width
			// sidebar's, lays its rows out again only when its box changes)
			let wider = CGRect {
				w: f.w + 1.0,
				h: f.h + 1.0,
				..f
			};
			msg!(w, "setFrame:display:", wider => CGRect, true => bool; -> ());
			nudged.push((w as usize, f));
		}
		betterdiscord::status::set("gpui.nudge_sizes", !nudged.is_empty(), format!("{} windows widened by a point and put back", nudged.len()));
		if nudged.is_empty() {
			return;
		}
		std::thread::spawn(move || {
			std::thread::sleep(std::time::Duration::from_millis(120));
			objc::later_on_main(move || {
				for (w, f) in nudged {
					msg!(w as Id, "setFrame:display:", f => CGRect, true => bool; -> ());
				}
			});
		});
	});
}
