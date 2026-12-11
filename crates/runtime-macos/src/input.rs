//! Synthetic input for testing (inspector `input.*`, `bd mcp`): AppKit
//! events made for a BD window and handed straight to its GPUI view, never
//! through the window server. The Mac's own pointer and keyboard are left
//! alone, and the window needn't be in front (or on screen: see
//! `BD_BACKGROUND=ghost`).
//!
//! Points are the window's, from its top-left corner (what screenshots of it
//! and `gpui.tree` bounds use).

use betterdiscord::apple::objc::{self, Class, Id, Imp, Sel};
use betterdiscord::msg;
use std::ffi::{CString, c_void};
use std::sync::Mutex;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGPoint {
	x: f64,
	y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGRect {
	x: f64,
	y: f64,
	w: f64,
	h: f64,
}

#[link(name = "objc")]
unsafe extern "C" {
	fn object_setClass(obj: Id, cls: Class) -> Class;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
	fn CGEventCreateScrollWheelEvent2(source: *const c_void, units: u32, count: u32, w1: i32, w2: i32, w3: i32) -> *mut c_void;
	fn CGEventSetIntegerValueField(ev: *mut c_void, field: u32, value: i64);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
	fn CFRelease(p: *const c_void);
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
	fn IOPMAssertionDeclareUserActivity(name: Id, kind: u32, id: *mut u32) -> i32;
}

/// Input and captures count as someone using the Mac: the displays wake if
/// they slept, and stay on while it goes on (then sleep as usual). Asleep,
/// nothing is composited: BD's display, `vdisplay`, sleeps with the others,
/// and its windows can't be captured.
pub fn wake() {
	static ID: Mutex<u32> = Mutex::new(0);
	let mut id = ID.lock().unwrap();
	// (kIOPMUserActiveLocal)
	unsafe { IOPMAssertionDeclareUserActivity(objc::nsstring("BetterDiscord test input"), 0, &mut *id) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
	Left,
	Right,
	Middle,
}

impl Button {
	pub fn parse(s: &str) -> Result<Button, String> {
		match s {
			"" | "left" => Ok(Button::Left),
			"right" => Ok(Button::Right),
			"middle" => Ok(Button::Middle),
			_ => Err(format!("unknown button {s:?} (left, right, middle)")),
		}
	}
	/// (down, up, dragged) event types; their view methods
	fn kinds(self) -> [(u64, &'static str); 3] {
		match self {
			Button::Left => [(1, "mouseDown:"), (2, "mouseUp:"), (6, "mouseDragged:")],
			Button::Right => [(3, "rightMouseDown:"), (4, "rightMouseUp:"), (7, "rightMouseDragged:")],
			Button::Middle => [(25, "otherMouseDown:"), (26, "otherMouseUp:"), (27, "otherMouseDragged:")],
		}
	}
}

/// Modifier names → `NSEventModifierFlags`.
pub fn modifier_flags(names: &[String]) -> Result<u64, String> {
	names.iter().try_fold(0u64, |f, n| {
		Ok(f | match n.to_ascii_lowercase().as_str() {
			"shift" => 1 << 17,
			"ctrl" | "control" => 1 << 18,
			"alt" | "option" | "opt" => 1 << 19,
			"cmd" | "command" | "meta" | "super" => 1 << 20,
			_ => return Err(format!("unknown modifier {n:?} (shift, ctrl, alt, cmd)")),
		})
	})
}

/// The button held down (by `down`, until `up`): moves are drags meanwhile.
static HELD: Mutex<Option<Button>> = Mutex::new(None);

/// The window input goes to: `index` into the GPUI windows (visible ones,
/// in AppKit's order), else the largest.
unsafe fn target(index: Option<usize>) -> Result<(Id, Id), String> {
	wake();
	unsafe {
		let wins: Vec<(Id, Id)> = super::elements::windows()
			.into_iter()
			.filter(|&w| msg!(w, "isVisible"; -> bool))
			.filter_map(|w| Some((w, super::elements::gpui_view(w)?)))
			.collect();
		match index {
			Some(i) => wins.get(i).copied().ok_or_else(|| format!("no window {i} ({} open)", wins.len())),
			None => wins
				.into_iter()
				.max_by(|a, b| {
					let (fa, fb): (CGRect, CGRect) = (msg!(a.0, "frame"; -> CGRect), msg!(b.0, "frame"; -> CGRect));
					(fa.w * fa.h).total_cmp(&(fb.w * fb.h))
				})
				.ok_or_else(|| "no window".to_owned()),
		}
		.inspect(|&(w, _)| activate(w))
	}
}

/// The windows input can go to (`window` in each call indexes this list):
/// their window number (for a capture), frame (points, top-left origin of
/// the main display), and which one input goes to by default.
pub fn windows_json() -> serde_json::Value {
	objc::on_main(|| unsafe {
		let wins: Vec<Id> = super::elements::windows()
			.into_iter()
			.filter(|&w| msg!(w, "isVisible"; -> bool) && super::elements::gpui_view(w).is_some())
			.collect();
		let default = target(None).ok().map(|(w, _)| w as usize);
		let main_h = {
			let screens: Id = msg!(objc::class("NSScreen"), "screens"; -> Id);
			let first: Id = msg!(screens, "firstObject"; -> Id);
			if first.is_null() { 0.0 } else { msg!(first, "frame"; -> CGRect).h }
		};
		let list: Vec<serde_json::Value> = wins
			.iter()
			.enumerate()
			.map(|(i, &w)| {
				let f: CGRect = msg!(w, "frame"; -> CGRect);
				let n: isize = msg!(w, "windowNumber"; -> isize);
				let occlusion: usize = msg!(w, "occlusionState"; -> usize);
				serde_json::json!({
					"index": i,
					"number": n,
					"x": f.x, "y": main_h - (f.y + f.h), "width": f.w, "height": f.h,
					// (NSWindowOcclusionStateVisible: drawn; not while the Mac is
					// locked or its displays sleep)
					"visible": occlusion & 2 != 0,
					"default": default == Some(w as usize),
				})
			})
			.collect();
		serde_json::Value::Array(list)
	})
}

/// Tell Phoenix its window became key (once each): GPUI marks a window
/// active then, and only an active one takes clicks and typing. For ghost
/// windows, which say they're key but never become it.
unsafe fn activate(win: Id) {
	static DONE: Mutex<Vec<usize>> = Mutex::new(vec![]);
	let mut done = DONE.lock().unwrap();
	if !super::gpui::ghost() || done.contains(&(win as usize)) {
		return;
	}
	done.push(win as usize);
	unsafe {
		let center: Id = msg!(objc::class("NSNotificationCenter"), "defaultCenter"; -> Id);
		let _: () = msg!(center, "postNotificationName:object:", objc::nsstring("NSWindowDidBecomeKeyNotification") => Id, win => Id; -> ());
	}
}

/// A point of the view (top-left origin) in its window's coordinates
/// (AppKit's: bottom-left origin).
unsafe fn to_window(view: Id, x: f64, y: f64) -> CGPoint {
	unsafe {
		let b: CGRect = msg!(view, "bounds"; -> CGRect);
		let flipped: bool = msg!(view, "isFlipped"; -> bool);
		let p = CGPoint {
			x,
			y: if flipped { y } else { b.h - y },
		};
		msg!(view, "convertPoint:toView:", p => CGPoint, std::ptr::null_mut::<c_void>() => Id; -> CGPoint)
	}
}

unsafe fn now() -> f64 {
	unsafe { msg!(msg!(objc::class("NSProcessInfo"), "processInfo"; -> Id), "systemUptime"; -> f64) }
}

unsafe fn mouse_event(win: Id, kind: u64, at: CGPoint, flags: u64, clicks: isize) -> Id {
	unsafe {
		let n: isize = msg!(win, "windowNumber"; -> isize);
		msg!(objc::class("NSEvent"),
			"mouseEventWithType:location:modifierFlags:timestamp:windowNumber:context:eventNumber:clickCount:pressure:",
			kind => u64, at => CGPoint, flags => u64, now() => f64, n => isize,
			std::ptr::null_mut::<c_void>() => Id, 0isize => isize, clicks => isize,
			if clicks > 0 { 1.0f32 } else { 0.0f32 } => f32; -> Id)
	}
}

unsafe fn send(view: Id, method: &str, ev: Id) -> Result<(), String> {
	unsafe {
		if ev.is_null() {
			return Err("AppKit made no event".into());
		}
		let f: unsafe extern "C" fn(Id, Sel, Id) = std::mem::transmute(objc::objc_msgSend as *const ());
		f(view, objc::sel(method), ev);
	}
	Ok(())
}

/// Pointer moved to (x, y) (a drag while a button is held).
pub fn pointer_move(window: Option<usize>, x: f64, y: f64, mods: u64) -> Result<(), String> {
	objc::on_main(|| unsafe {
		let (win, view) = target(window)?;
		let at = to_window(view, x, y);
		let held = *HELD.lock().unwrap();
		let (kind, method) = match held {
			Some(b) => b.kinds()[2],
			None => (5, "mouseMoved:"),
		};
		send(view, method, mouse_event(win, kind, at, mods, 0))
	})
}

/// Button pressed (`down`) or released at (x, y).
pub fn button(window: Option<usize>, x: f64, y: f64, b: Button, down: bool, clicks: isize, mods: u64) -> Result<(), String> {
	objc::on_main(|| unsafe {
		let (win, view) = target(window)?;
		let at = to_window(view, x, y);
		let (kind, method) = b.kinds()[if down { 0 } else { 1 }];
		send(view, method, mouse_event(win, kind, at, mods, clicks.max(1)))?;
		*HELD.lock().unwrap() = down.then_some(b);
		Ok(())
	})
}

/// A click: moved there, then each press and release (`count` 2: a double
/// click, as AppKit sends it).
pub fn click(window: Option<usize>, x: f64, y: f64, b: Button, count: isize, mods: u64) -> Result<(), String> {
	pointer_move(window, x, y, mods)?;
	for n in 1..=count.max(1) {
		button(window, x, y, b, true, n, mods)?;
		button(window, x, y, b, false, n, mods)?;
	}
	Ok(())
}

/// Where the scroll event being sent says it is (see `scroll_class`).
static SCROLL_AT: Mutex<CGPoint> = Mutex::new(CGPoint { x: 0.0, y: 0.0 });

extern "C" fn scroll_location(_: Id, _: Sel) -> CGPoint {
	*SCROLL_AT.lock().unwrap()
}

/// A subclass of the scroll event's class whose `locationInWindow` is
/// `SCROLL_AT`. (AppKit makes scroll events only from Quartz ones, whose
/// position it works out from the window server's idea of where the window
/// is: wrong for a window it isn't showing.)
unsafe fn scroll_class(base: Class) -> Class {
	static MADE: Mutex<Vec<(usize, usize)>> = Mutex::new(vec![]);
	let mut made = MADE.lock().unwrap();
	if let Some(&(_, c)) = made.iter().find(|(b, _)| *b == base as usize) {
		return c as Class;
	}
	let name = CString::new(format!("BDInputScroll_{}", made.len())).unwrap();
	let ty = CString::new("{CGPoint=dd}16@0:8").unwrap();
	unsafe {
		let cls = objc::objc_allocateClassPair(base, name.as_ptr(), 0);
		if cls.is_null() {
			return std::ptr::null_mut();
		}
		objc::class_addMethod(cls, objc::sel("locationInWindow"), scroll_location as Imp, ty.as_ptr());
		objc::objc_registerClassPair(cls);
		made.push((base as usize, cls as usize));
		cls
	}
}

/// A scroll of (dx, dy) points at (x, y), as a trackpad sends it (positive
/// dy: content moves down, i.e. scrolls up).
pub fn scroll(window: Option<usize>, x: f64, y: f64, dx: f64, dy: f64, mods: u64) -> Result<(), String> {
	objc::on_main(|| unsafe {
		let (win, view) = target(window)?;
		let at = to_window(view, x, y);
		// (pixel units: precise deltas)
		let cg = CGEventCreateScrollWheelEvent2(std::ptr::null(), 0, 2, dy.round() as i32, dx.round() as i32, 0);
		if cg.is_null() {
			return Err("Quartz made no scroll event".into());
		}
		// (its window: field 51, kCGMouseEventWindowUnderMousePointer's
		// sibling that AppKit reads)
		let n: isize = msg!(win, "windowNumber"; -> isize);
		CGEventSetIntegerValueField(cg, 51, n as i64);
		let _ = mods;
		let ev: Id = msg!(objc::class("NSEvent"), "eventWithCGEvent:", cg => *mut c_void; -> Id);
		CFRelease(cg);
		if ev.is_null() {
			return Err("AppKit made no scroll event".into());
		}
		let cls = scroll_class(objc::object_getClass(ev));
		if cls.is_null() {
			return Err("no scroll event class".into());
		}
		object_setClass(ev, cls);
		*SCROLL_AT.lock().unwrap() = at;
		send(view, "scrollWheel:", ev)
	})
}

/// Named keys → (virtual key code, the character AppKit gives it).
fn named_key(name: &str) -> Option<(u16, String)> {
	let c = |u: u32| char::from_u32(u).map(String::from).unwrap_or_default();
	Some(match name.to_ascii_lowercase().as_str() {
		"return" | "enter" => (36, "\r".into()),
		"tab" => (48, "\t".into()),
		"space" => (49, " ".into()),
		"backspace" | "delete" => (51, c(0x7f)),
		"escape" | "esc" => (53, c(0x1b)),
		"forwarddelete" => (117, c(0xf728)),
		"left" => (123, c(0xf702)),
		"right" => (124, c(0xf703)),
		"down" => (125, c(0xf701)),
		"up" => (126, c(0xf700)),
		"home" => (115, c(0xf729)),
		"end" => (119, c(0xf72b)),
		"pageup" => (116, c(0xf72c)),
		"pagedown" => (121, c(0xf72d)),
		_ => return None,
	})
}

/// ANSI key codes of the letters and digits (US layout), for shortcuts.
fn char_key_code(ch: char) -> u16 {
	const LETTERS: [u16; 26] = [
		0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16, 6,
	];
	const DIGITS: [u16; 10] = [29, 18, 19, 20, 21, 23, 22, 26, 28, 25];
	match ch.to_ascii_lowercase() {
		c @ 'a'..='z' => LETTERS[(c as u8 - b'a') as usize],
		c @ '0'..='9' => DIGITS[(c as u8 - b'0') as usize],
		_ => 0,
	}
}

unsafe fn key_event(win: Id, down: bool, flags: u64, chars: &str, plain: &str, code: u16) -> Id {
	unsafe {
		let n: isize = msg!(win, "windowNumber"; -> isize);
		msg!(objc::class("NSEvent"),
			"keyEventWithType:location:modifierFlags:timestamp:windowNumber:context:characters:charactersIgnoringModifiers:isARepeat:keyCode:",
			if down { 10u64 } else { 11u64 } => u64, CGPoint::default() => CGPoint, flags => u64, now() => f64, n => isize,
			std::ptr::null_mut::<c_void>() => Id, objc::nsstring(chars) => Id, objc::nsstring(plain) => Id,
			false => bool, code => u16; -> Id)
	}
}

/// Would this press send what's typed (Return with no modifier but Shift's)?
pub fn sends(key: &str, mods: u64) -> bool {
	matches!(key.to_ascii_lowercase().as_str(), "return" | "enter") && mods & !(1 << 17) == 0
}

/// One key pressed and released: a name (`Escape`, `Tab`, `Up`, …) or one
/// character, with modifiers.
pub fn key(window: Option<usize>, key: &str, mods: u64) -> Result<(), String> {
	let (code, plain) = match named_key(key) {
		Some(k) => k,
		None if key.chars().count() == 1 => (char_key_code(key.chars().next().unwrap()), key.to_owned()),
		None => return Err(format!("unknown key {key:?}")),
	};
	// (what the key types with the modifiers: Shift upper-cases a letter,
	// Cmd/Ctrl type nothing new)
	let chars = if mods & (1 << 17) != 0 { plain.to_uppercase() } else { plain.clone() };
	objc::on_main(|| unsafe {
		let (win, view) = target(window)?;
		send(view, "keyDown:", key_event(win, true, mods, &chars, &plain, code))?;
		send(view, "keyUp:", key_event(win, false, mods, &chars, &plain, code))
	})
}

/// Each character of `text` typed (no Return: `\n` is refused by the
/// caller).
pub fn text(window: Option<usize>, text: &str) -> Result<(), String> {
	for ch in text.chars() {
		let s = ch.to_string();
		let shift = ch.is_ascii_uppercase();
		let flags = if shift { 1 << 17 } else { 0 };
		objc::on_main(|| unsafe {
			let (win, view) = target(window)?;
			let code = char_key_code(ch);
			let plain = s.to_lowercase();
			send(view, "keyDown:", key_event(win, true, flags, &s, &plain, code))?;
			send(view, "keyUp:", key_event(win, false, flags, &s, &plain, code))
		})?;
	}
	Ok(())
}
