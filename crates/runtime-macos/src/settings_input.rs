//! AppKit events for BD UI drawn inside Discord (BD's settings, see
//! `desktop_core::settings_host`): each goes to BD first, and what's BD's
//! (on its section or page, keys while a BD field has focus) Discord never
//! sees.

use betterdiscord::apple::objc::{self, Id};
use betterdiscord::msg;
use desktop_core::settings_host::{self as host, Pointer};
use std::sync::atomic::{AtomicBool, Ordering};

/// The button went down on BD's part: the rest of that click (drags, the
/// release) is BD's too.
static PRESSED: AtomicBool = AtomicBool::new(false);

/// A mouse event on a GPUI view (`view`): true if it was BD's.
pub fn pointer(view: Id, event: Id, kind: Pointer) -> bool {
	std::panic::catch_unwind(|| unsafe {
		let window: Id = msg!(view, "window"; -> Id);
		if window.is_null() {
			return false;
		}
		let (x, y) = super::elements::content_point(window, event);
		let mine = host::pointer(x, y, kind);
		match kind {
			Pointer::Down => {
				PRESSED.store(mine, Ordering::Relaxed);
				mine
			}
			Pointer::Up => PRESSED.swap(false, Ordering::Relaxed) || mine,
			Pointer::Move => PRESSED.load(Ordering::Relaxed) || mine,
		}
	})
	.unwrap_or(false)
}

/// A scroll-wheel/trackpad event: true if it scrolled BD's page.
pub fn scroll(view: Id, event: Id) -> bool {
	std::panic::catch_unwind(|| unsafe {
		let window: Id = msg!(view, "window"; -> Id);
		if window.is_null() {
			return false;
		}
		let (x, y) = super::elements::content_point(window, event);
		let mut dx: f64 = msg!(event, "scrollingDeltaX"; -> f64);
		let mut dy: f64 = msg!(event, "scrollingDeltaY"; -> f64);
		if !msg!(event, "hasPreciseScrollingDeltas"; -> bool) {
			// (a mouse wheel: lines)
			dx *= 20.0;
			dy *= 20.0;
		}
		// (AppKit: positive moves the content down; bd_ui: scrolls down)
		host::wheel(x, y, -dx as f32, -dy as f32)
	})
	.unwrap_or(false)
}

const SHIFT: u64 = 1 << 17;
const CONTROL: u64 = 1 << 18;
const OPTION: u64 = 1 << 19;
const COMMAND: u64 = 1 << 20;

/// bd_ui's name for a key (by its virtual key code), else its character.
fn key_name(code: u16, plain: &str) -> String {
	match code {
		36 | 76 => "enter".into(),
		48 => "tab".into(),
		51 => "backspace".into(),
		117 => "delete".into(),
		53 => "escape".into(),
		123 => "left".into(),
		124 => "right".into(),
		125 => "down".into(),
		126 => "up".into(),
		115 => "home".into(),
		119 => "end".into(),
		116 => "pageup".into(),
		121 => "pagedown".into(),
		49 => " ".into(),
		_ => plain.to_lowercase(),
	}
}

/// A key-down event (from `sendEvent:`, before Discord's shortcuts): true
/// if a BD field had focus and took it.
pub fn key(event: Id) -> bool {
	if !host::has_focus() {
		return false;
	}
	std::panic::catch_unwind(|| unsafe {
		let code: u16 = msg!(event, "keyCode"; -> u16);
		let flags: u64 = msg!(event, "modifierFlags"; -> u64);
		let text = objc::nsstring_to_string(msg!(event, "characters"; -> Id));
		let plain = objc::nsstring_to_string(msg!(event, "charactersIgnoringModifiers"; -> Id)).unwrap_or_default();
		let mods = host::Modifiers {
			shift: flags & SHIFT != 0,
			ctrl: flags & CONTROL != 0,
			alt: flags & OPTION != 0,
			platform: flags & COMMAND != 0,
		};
		let name = key_name(code, &plain);
		if mods.platform && !mods.ctrl && !mods.alt {
			match name.as_str() {
				"v" => {
					if let Some(t) = pasteboard() {
						host::paste(&t);
					}
					return true;
				}
				"c" | "x" => {
					if let Some(t) = host::copy(name == "x") {
						set_pasteboard(&t);
					}
					return true;
				}
				// (the app's own: quit, close, hide, settings)
				"q" | "w" | "h" | "," => return false,
				_ => {}
			}
		}
		host::key(&name, mods, text.as_deref())
	})
	.unwrap_or(false)
}

fn pasteboard() -> Option<String> {
	unsafe {
		let pb: Id = msg!(objc::class("NSPasteboard") as Id, "generalPasteboard"; -> Id);
		let s: Id = msg!(pb, "stringForType:", objc::nsstring("public.utf8-plain-text") => Id; -> Id);
		objc::nsstring_to_string(s)
	}
}

fn set_pasteboard(t: &str) {
	unsafe {
		let pb: Id = msg!(objc::class("NSPasteboard") as Id, "generalPasteboard"; -> Id);
		let _: isize = msg!(pb, "clearContents"; -> isize);
		let _: bool = msg!(pb, "setString:forType:", objc::nsstring(t) => Id, objc::nsstring("public.utf8-plain-text") => Id; -> bool);
	}
}
