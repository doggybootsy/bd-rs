//! A display of BD's own for test launches (`BD_BACKGROUND=ghost`):
//! CoreGraphics' `CGVirtualDisplay` (private API, what DeskPad and
//! BetterDisplay use), with no monitor behind it. BD's windows live on it, so
//! they never cover the screens someone is using; macOS counts them as
//! visible, so Phoenix keeps drawing them, and a window capture gets them
//! whole. Input goes to them through `macos::input`. The display goes away
//! with the process.
//!
//! It is placed off a corner of the real screens (touching only there), so
//! the pointer doesn't wander onto it.

use betterdiscord::apple::objc::{self, Id};
use betterdiscord::msg;
use std::ffi::c_void;
use std::sync::OnceLock;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct CGRect {
	pub x: f64,
	pub y: f64,
	pub w: f64,
	pub h: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGSize {
	w: f64,
	h: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
	fn CGDisplayBounds(id: u32) -> CGRect;
	fn CGMainDisplayID() -> u32;
	fn CGGetActiveDisplayList(max: u32, ids: *mut u32, count: *mut u32) -> i32;
	fn CGBeginDisplayConfiguration(config: *mut *mut c_void) -> i32;
	fn CGConfigureDisplayOrigin(config: *mut c_void, id: u32, x: i32, y: i32) -> i32;
	fn CGCompleteDisplayConfiguration(config: *mut c_void, option: u32) -> i32;
}

#[link(name = "System")]
unsafe extern "C" {
	static _dispatch_main_q: c_void;
}

/// Its size in points (and pixels: not HiDPI, captures stay small).
const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1200;

/// (display id, the `CGVirtualDisplay`: kept for the process's life)
static DISPLAY: OnceLock<Option<(u32, usize)>> = OnceLock::new();

/// The display's id, made on first call (main thread).
pub fn id() -> Option<u32> {
	DISPLAY
		.get_or_init(|| objc::on_main(|| unsafe { create() }.map_err(|e| tracing::warn!(target: "bd::vdisplay", "{e}")).ok()))
		.map(|(id, _)| id)
}

unsafe fn create() -> Result<(u32, usize), String> {
	unsafe {
		let class = |n: &str| {
			let c = objc::class(n);
			if c.is_null() {
				Err(format!("{n} missing (macOS without CGVirtualDisplay)"))
			} else {
				Ok(c)
			}
		};
		let new = |c| -> Id { msg!(msg!(c, "alloc"; -> Id), "init"; -> Id) };
		let desc = new(class("CGVirtualDisplayDescriptor")?);
		let _: () = msg!(desc, "setQueue:", &_dispatch_main_q as *const c_void => *const c_void; -> ());
		let _: () = msg!(desc, "setName:", objc::nsstring("BetterDiscord test display") => Id; -> ());
		let _: () = msg!(desc, "setMaxPixelsWide:", WIDTH => u32; -> ());
		let _: () = msg!(desc, "setMaxPixelsHigh:", HEIGHT => u32; -> ());
		let _: () = msg!(desc, "setSizeInMillimeters:", CGSize { w: 520.0, h: 325.0 } => CGSize; -> ());
		let _: () = msg!(desc, "setVendorID:", 0xBD00u32 => u32; -> ());
		let _: () = msg!(desc, "setProductID:", 0xBD01u32 => u32; -> ());
		let _: () = msg!(desc, "setSerialNum:", std::process::id() => u32; -> ());
		let display: Id = msg!(msg!(class("CGVirtualDisplay")?, "alloc"; -> Id), "initWithDescriptor:", desc => Id; -> Id);
		if display.is_null() {
			return Err("CGVirtualDisplay refused the descriptor".into());
		}
		let mode: Id = msg!(msg!(class("CGVirtualDisplayMode")?, "alloc"; -> Id),
			"initWithWidth:height:refreshRate:", WIDTH as usize => usize, HEIGHT as usize => usize, 60.0f64 => f64; -> Id);
		let settings = new(class("CGVirtualDisplaySettings")?);
		let _: () = msg!(settings, "setHiDPI:", 0u32 => u32; -> ());
		let modes: Id = msg!(objc::class("NSArray"), "arrayWithObject:", mode => Id; -> Id);
		let _: () = msg!(settings, "setModes:", modes => Id; -> ());
		if !msg!(display, "applySettings:", settings => Id; -> bool) {
			return Err("CGVirtualDisplay refused its mode".into());
		}
		let id: u32 = msg!(display, "displayID"; -> u32);
		place_off_corner(id);
		betterdiscord::status::set(
			"gpui.vdisplay",
			true,
			format!("display {id}, {WIDTH}x{HEIGHT}, at {:?}", CGDisplayBounds(id)),
		);
		Ok((id, display as usize))
	}
}

/// Put the display off the bottom-right corner of the others, touching them
/// only at that corner.
unsafe fn place_off_corner(id: u32) {
	unsafe {
		let mut ids = [0u32; 16];
		let mut n = 0u32;
		CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut n);
		let (mut right, mut bottom) = (0f64, 0f64);
		for &d in ids.iter().take(n as usize).filter(|&&d| d != id) {
			let b = CGDisplayBounds(d);
			right = right.max(b.x + b.w);
			bottom = bottom.max(b.y + b.h);
		}
		let mut config = std::ptr::null_mut();
		if CGBeginDisplayConfiguration(&mut config) == 0 {
			CGConfigureDisplayOrigin(config, id, right as i32, bottom as i32);
			// (for this app only: undone when it quits, with the display)
			CGCompleteDisplayConfiguration(config, 0);
		}
	}
}

/// The display's bounds in AppKit's coordinates (bottom-left origin, from
/// the main display's bottom).
unsafe fn cocoa_bounds(id: u32) -> CGRect {
	unsafe {
		let b = CGDisplayBounds(id);
		let main = CGDisplayBounds(CGMainDisplayID());
		CGRect {
			x: b.x,
			y: main.h - (b.y + b.h),
			w: b.w,
			h: b.h,
		}
	}
}

/// Move `window` onto the display if it isn't wholly on it (main thread).
/// False when there's no display.
pub unsafe fn keep_on(window: Id) -> bool {
	let Some(id) = id() else { return false };
	unsafe {
		let d = cocoa_bounds(id);
		let mut f: CGRect = msg!(window, "frame"; -> CGRect);
		let inside = f.x >= d.x && f.y >= d.y && f.x + f.w <= d.x + d.w && f.y + f.h <= d.y + d.h;
		if !inside {
			f.w = f.w.min(d.w);
			f.h = f.h.min(d.h);
			f.x = d.x;
			f.y = d.y + d.h - f.h;
			let _: () = msg!(window, "setFrame:display:", f => CGRect, true => bool; -> ());
		}
	}
	true
}

/// Every half second, any of the app's visible windows that is off the
/// display goes back onto it (Phoenix restores its saved frame after
/// opening the window; popups open where their owner thinks it is).
pub fn watch() {
	std::thread::spawn(|| {
		loop {
			std::thread::sleep(std::time::Duration::from_millis(500));
			objc::later_on_main(|| unsafe {
				for w in super::elements::windows() {
					if msg!(w, "isVisible"; -> bool) {
						keep_on(w);
					}
				}
			});
		}
	});
}
