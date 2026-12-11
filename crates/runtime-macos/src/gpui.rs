//! GPUI hooks for macOS.
//!
//! 1. ObjC level (stable by name): when GPUI registers `GPUIView`, swizzle
//!    `viewDidMoveToWindow` and attach a native BetterDiscord badge to every
//!    Phoenix window.
//! 2. Rust level (located by anchor): find GPUI's Metal frame function via the
//!    string it logs when no drawable is available, and install a probe that
//!    counts frames. This exercises the scanner + inline hook path that later
//!    GPUI element injection will use.

use betterdiscord::apple::image::Image;
use betterdiscord::apple::objc::{self, Id, Imp, Sel};
use betterdiscord::{arm64, hook, msg, scan};
use std::ffi::CString;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// Ghost windows (`BD_BACKGROUND=ghost`): they say they're key.
pub fn ghost() -> bool {
	std::env::var("BD_BACKGROUND").is_ok_and(|v| v == "ghost")
}

pub fn init() {
	match std::env::var("BD_BACKGROUND").ok().as_deref() {
		Some("1") => keep_in_background(false),
		Some("ghost") => keep_in_background(true),
		_ => {}
	}
	objc::on_class_registered("GPUIApplication", super::elements::install_app_hook);
	objc::on_class_registered("GPUIView", |cls| {
		let methods = objc::methods(cls);
		tracing::info!(target: "bd::gpui", n = methods.len(),
            selectors = ?methods.iter().map(|m| m.0.as_str()).collect::<Vec<_>>(),
            "GPUIView registered");
		let prev = unsafe { objc::swizzle(cls, "viewDidMoveToWindow", view_did_move_to_window as Imp, "v16@0:8") };
		let _ = ORIG_VIEW_DID_MOVE.set(prev as usize);
		super::elements::install_picker(cls);
		let prev = unsafe { objc::swizzle(cls, "displayLayer:", display_layer as Imp, "v24@0:8@16") };
		let _ = ORIG_DISPLAY_LAYER.set(prev as usize);
		betterdiscord::status::set(
			"gpui.GPUIView",
			true,
			format!("viewDidMoveToWindow swizzled ({} selectors)", methods.len()),
		);
	});

	if let Some(img) = Image::main() {
		let img = crate::platform::MacBinary(img);
		desktop_core::viewtrack::init(&img);
		// dev builds (inspector on) track elements from the start; otherwise
		// the first consumer (inspector request, stylesheet) switches it on.
		// (only ever on here: a stylesheet can arrive before this runs)
		if std::env::var("BD_INSPECTOR").ok().as_deref() == Some("1") && std::env::var_os("BD_TREE_OFF").is_none() {
			desktop_core::gpuitree::set_active(true);
		}
		desktop_core::gpuitree::init(&img);
		// the stylesheet from the last run applies from the first frame
		// (`BD_TREE_OFF`: not, for measuring Phoenix without it)
		if std::env::var_os("BD_TREE_OFF").is_none() {
			desktop_core::paint::load_saved_sheet();
		}
	}
	if let Err(e) = install_frame_probe() {
		betterdiscord::status::set("gpui.frame_probe", false, e.clone());
		tracing::warn!(target: "bd::gpui", "frame probe not installed: {e}");
	}
}

// ------------------------------------------------------------------ which view draws

static ORIG_DISPLAY_LAYER: OnceLock<usize> = OnceLock::new();

thread_local! {
	static DRAWING_VIEW: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

extern "C" fn display_layer(this: Id, cmd: Sel, layer: Id) {
	let prev = DRAWING_VIEW.replace(this as usize);
	if let Some(&orig) = ORIG_DISPLAY_LAYER.get().filter(|&&o| o != 0) {
		let f: extern "C" fn(Id, Sel, Id) = unsafe { std::mem::transmute(orig) };
		f(this, cmd, layer);
	}
	DRAWING_VIEW.set(prev);
}

/// The `GPUIView` whose `displayLayer:` is running on this thread (0 if none).
pub fn drawing_view() -> usize {
	DRAWING_VIEW.get()
}

/// `NSWindow` of a GPUI window, if its draw was seen inside `displayLayer:`.
/// An `NSWindow`'s title.
pub fn window_title(ns_window: usize) -> Option<String> {
	objc::on_main(move || unsafe { objc::nsstring_to_string(msg!(ns_window as Id, "title"; -> Id)) })
}

pub fn ns_window_for(gpui_window: usize) -> Option<usize> {
	let view = desktop_core::gpuitree::view_of(gpui_window)?;
	let w = objc::on_main(move || unsafe { msg!(view as Id, "window"; -> Id) as usize });
	(w != 0).then_some(w)
}

// ------------------------------------------------------------------ badge

static ORIG_VIEW_DID_MOVE: OnceLock<usize> = OnceLock::new();

extern "C" fn view_did_move_to_window(this: Id, cmd: Sel) {
	if let Some(&orig) = ORIG_VIEW_DID_MOVE.get() {
		if orig != 0 {
			let f: extern "C" fn(Id, Sel) = unsafe { std::mem::transmute(orig) };
			f(this, cmd);
		}
	}
	let _ = std::panic::catch_unwind(|| unsafe { attach_badge(this) });
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CGRect {
	x: f64,
	y: f64,
	w: f64,
	h: f64,
}

unsafe fn nsstring(s: &str) -> Id {
	let c = CString::new(s).unwrap();
	unsafe { msg!(objc::class("NSString"), "stringWithUTF8String:", c.as_ptr() => *const i8; -> Id) }
}

/// The BD logo (blue "b" + white "d", from assets/BetterDiscord.icon) as a
/// 20 pt NSImageView. Falls back to the old text label if the SVG won't load.
unsafe fn logo_view() -> Id {
	const SVG: &[u8] = include_bytes!("../assets/badge.svg");
	const SIZE: f64 = 20.0;
	unsafe {
		let data: Id = msg!(objc::class("NSData"), "dataWithBytes:length:",
			SVG.as_ptr() => *const u8, SVG.len() => usize; -> Id);
		let alloc: Id = msg!(objc::class("NSImage"), "alloc"; -> Id);
		let image: Id = msg!(alloc, "initWithData:", data => Id; -> Id);
		if image.is_null() {
			let label: Id = msg!(objc::class("NSTextField"), "labelWithString:", nsstring(" BetterDiscord ") => Id; -> Id);
			let font: Id = msg!(objc::class("NSFont"), "boldSystemFontOfSize:", 11.0f64 => f64; -> Id);
			msg!(label, "setFont:", font => Id; -> ());
			msg!(label, "sizeToFit"; -> ());
			return label;
		}
		let view: Id = msg!(objc::class("NSImageView"), "imageViewWithImage:", image => Id; -> Id);
		msg!(image, "release"; -> ());
		// NSImageScaleProportionallyUpOrDown
		msg!(view, "setImageScaling:", 3usize => usize; -> ());
		let f = CGRect {
			x: 0.0,
			y: 0.0,
			w: SIZE,
			h: SIZE,
		};
		msg!(view, "setFrame:", f => CGRect; -> ());
		view
	}
}

unsafe fn attach_badge(view: Id) {
	unsafe {
		let window: Id = msg!(view, "window"; -> Id);
		if window.is_null() {
			return;
		}
		let content: Id = msg!(window, "contentView"; -> Id);
		let frame_view: Id = if content.is_null() {
			std::ptr::null_mut()
		} else {
			msg!(content, "superview"; -> Id)
		};
		let host = if frame_view.is_null() { content } else { frame_view };
		if host.is_null() {
			return;
		}
		let ident = nsstring("app.betterdiscord.badge");
		let subviews: Id = msg!(host, "subviews"; -> Id);
		let n: usize = msg!(subviews, "count"; -> usize);
		for i in 0..n {
			let sv: Id = msg!(subviews, "objectAtIndex:", i => usize; -> Id);
			let id: Id = msg!(sv, "identifier"; -> Id);
			if !id.is_null() && msg!(id, "isEqualToString:", ident => Id; -> bool) {
				return; // already attached
			}
		}

		let label = logo_view();
		msg!(label, "setIdentifier:", ident => Id; -> ());

		let lf: CGRect = msg!(label, "frame"; -> CGRect);
		let hb: CGRect = msg!(host, "bounds"; -> CGRect);
		let flipped: bool = msg!(host, "isFlipped"; -> bool);
		let margin = 8.0;
		// bottom-right corner
		let y = if flipped { hb.h - lf.h - margin } else { margin };
		let f = CGRect {
			x: hb.w - lf.w - margin,
			y,
			w: lf.w,
			h: lf.h,
		};
		msg!(label, "setFrame:", f => CGRect; -> ());
		// pin right + bottom: the left and top margins stretch
		// NSViewMinXMargin | (flipped ? NSViewMinYMargin : NSViewMaxYMargin)
		let mask: u64 = 1 | if flipped { 8 } else { 32 };
		msg!(label, "setAutoresizingMask:", mask => u64; -> ());
		msg!(host, "addSubview:", label => Id; -> ());
		// first window = final (post re-exec) process; GPUI classes are
		// registered before Phoenix re-execs, so don't start earlier
		desktop_core::plugins::start();
		desktop_core::inspector::start();
		desktop_core::plugins::emit("window", || format!(r#"{{"id":{}}}"#, window as usize));
		betterdiscord::status::set("gpui.badge", true, "native badge attached to theme frame");
		tracing::info!(target: "bd::gpui", window = ?window, host = %objc::class_name(objc::object_getClass(host)),
            "attached BetterDiscord badge");
	}
}

// ------------------------------------------------------------------ frame probe

/// Logged by gpui's MetalRenderer::draw when CAMetalLayer has no drawable.
const FRAME_ANCHOR: &[u8] = b"failed to retrieve next drawable, drawable size: ";

static FRAMES: AtomicU64 = AtomicU64::new(0);

pub fn frames() -> u64 {
	FRAMES.load(Ordering::Relaxed)
}

fn on_frame(_regs: &mut hook::Regs, _user: usize) {
	let n = FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
	desktop_core::viewtrack::end_frame();
	desktop_core::plugins::emit("frame", || format!(r#"{{"n":{n}}}"#));
	if n.is_power_of_two() || n % 3600 == 0 {
		tracing::info!(target: "bd::gpui", frames = n, "metal frame probe");
	}
}

/// Locate the function(s) that reference `anchor`. Handles:
/// - direct references (`adrp/add` to the literal)
/// - old-style `fmt::Arguments` pieces tables (`&[&str]` in `__DATA*`)
/// - new-style (rustc >= 1.9x) inline fmt templates, where the literal is
///   preceded by a short header/length prefix and code points just before it
pub fn functions_referencing(img: &Image, anchor: &[u8]) -> Vec<usize> {
	const TEMPLATE_SLACK: usize = 16;
	let text = img.text();
	let code = unsafe { text.bytes() };
	let mut strings = Vec::new();
	for s in img
		.sections
		.iter()
		.filter(|s| s.segment == "__TEXT" && s.name != "__text" && s.name != "__stubs")
	{
		strings.extend(scan::find_bytes(unsafe { s.bytes() }, s.addr, anchor));
	}
	let mut ranges: Vec<std::ops::Range<usize>> = strings.iter().map(|&s| s.saturating_sub(TEMPLATE_SLACK)..s + 1).collect();
	for s in img.sections.iter().filter(|s| s.segment.starts_with("__DATA")) {
		for &str_addr in &strings {
			for p in scan::find_pointers(unsafe { s.bytes() }, s.addr, str_addr) {
				ranges.push(p..p + 1);
			}
		}
	}
	let mut funcs: Vec<usize> = ranges
		.iter()
		.flat_map(|r| arm64::find_code_refs_in(code, text.addr, r.clone()))
		.filter_map(|(at, _)| img.function_containing(at))
		.collect();
	funcs.sort_unstable();
	funcs.dedup();
	tracing::debug!(target: "bd::scan", strings = strings.len(), ranges = ranges.len(), funcs = funcs.len(),
        anchor = %String::from_utf8_lossy(anchor), "anchor resolved");
	funcs
}

fn install_frame_probe() -> Result<(), String> {
	let img = Image::main().ok_or("no main image")?;
	tracing::info!(target: "bd::scan", path = %img.path, functions = img.function_starts.len(), "main image");
	let t = std::time::Instant::now();
	let funcs = functions_referencing(&img, FRAME_ANCHOR);
	tracing::info!(target: "bd::scan", ms = t.elapsed().as_millis() as u64,
        candidates = ?funcs.iter().map(|f| format!("{:#x}", img.unslide(*f))).collect::<Vec<_>>(),
        "frame anchor candidates (unslid)");
	let &[target] = funcs.as_slice() else {
		return Err(format!("expected exactly 1 candidate, found {}", funcs.len()));
	};
	unsafe { hook::probe(target, on_frame, 0) }.map_err(|e| e.to_string())?;
	betterdiscord::status::set(
		"gpui.frame_probe",
		true,
		format!("MetalRenderer::draw @ {:#x} (unslid)", img.unslide(target)),
	);
	tracing::info!(target: "bd::gpui", at = format!("{:#x}", img.unslide(target)), "frame probe installed");
	Ok(())
}

/// Bring this app's windows to the front (un-minimised) and activate it;
/// returns how many windows there were. For testing: GPUI draws little for
/// a window nobody can see.
pub fn bring_to_front() -> usize {
	objc::on_main(|| unsafe {
		let app: Id = msg!(objc::class("NSApplication"), "sharedApplication"; -> Id);
		let windows: Id = msg!(app, "windows"; -> Id);
		let n: usize = msg!(windows, "count"; -> usize);
		for i in 0..n {
			let w: Id = msg!(windows, "objectAtIndex:", i => usize; -> Id);
			let visible: bool = msg!(w, "isVisible"; -> bool);
			let mini: bool = msg!(w, "isMiniaturized"; -> bool);
			if mini {
				let _: () = msg!(w, "deminiaturize:", std::ptr::null_mut::<std::ffi::c_void>() => *mut std::ffi::c_void; -> ());
			}
			if visible || mini {
				// (on every Space, full-screen ones included: the Space it's on
				// may not be the one shown)
				let _: () = msg!(w, "setCollectionBehavior:", (1usize << 0) | (1 << 8) => usize; -> ());
				let _: () = msg!(w, "makeKeyAndOrderFront:", std::ptr::null_mut::<std::ffi::c_void>() => *mut std::ffi::c_void; -> ());
			}
		}
		let _: () = msg!(app, "activateIgnoringOtherApps:", true => bool; -> ());
		n
	})
}

// ------------------------------------------------------------------ background test launches

/// `BD_BACKGROUND=1` (test launches while someone uses the Mac): the app
/// never activates itself and its windows open behind every other window
/// without becoming key, so it never takes keyboard focus or covers anything.
/// macOS then hardly asks it for frames. `BD_BACKGROUND=ghost` instead puts
/// its windows on a display of BD's own (`vdisplay`, off a corner of the
/// real ones), click-through: never focused and never covering anything, but
/// drawn (a window capture gets all of it), and they say they're key, so
/// input made for them (`input`) is taken.
fn keep_in_background(ghost: bool) {
	extern "C" fn no_activate(_: Id, _: Sel, _: bool) {}
	extern "C" fn no_op(_: Id, _: Sel) {}
	extern "C" fn to_back(this: Id, _: Sel, _: Id) {
		unsafe {
			// (ghost: onto BD's own display, `vdisplay`, where it's shown
			// (so drawn) without covering anything; never above other windows,
			// and if there's no such display, behind them)
			if GHOST.load(Ordering::Relaxed) && super::vdisplay::keep_on(this) {
				let _: () = msg!(this, "setIgnoresMouseEvents:", true => bool; -> ());
				let _: () = msg!(this, "orderWindow:relativeTo:", 1isize => isize, 0isize => isize; -> ());
			} else {
				let _: () = msg!(this, "orderBack:", std::ptr::null_mut::<std::ffi::c_void>() => *mut std::ffi::c_void; -> ());
			}
		}
	}
	static GHOST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
	GHOST.store(ghost, Ordering::Relaxed);
	unsafe {
		let app = objc::class("NSApplication");
		objc::swizzle(app, "activateIgnoringOtherApps:", no_activate as Imp, "v20@0:8B16");
		objc::swizzle(app, "activate", no_op as Imp, "v16@0:8");
		let win = objc::class("NSWindow");
		objc::swizzle(win, "makeKeyAndOrderFront:", to_back as Imp, "v24@0:8@16");
		objc::swizzle(win, "orderFront:", to_back as Imp, "v24@0:8@16");
		objc::swizzle(win, "orderFrontRegardless", no_op as Imp, "v16@0:8");
		objc::swizzle(win, "makeKeyWindow", no_op as Imp, "v16@0:8");
		// (ghost: its windows say they're the key one, so Phoenix takes input
		// made for them, `macos::input`: clicks and typing are only for the
		// active window. The Mac's keyboard still goes to the real key window,
		// another app's)
		if ghost {
			super::vdisplay::watch();
			extern "C" fn is_key(_: Id, _: Sel) -> bool {
				true
			}
			objc::swizzle(win, "isKeyWindow", is_key as Imp, "B16@0:8");
		}
	}
	betterdiscord::status::set(
		"gpui.background",
		true,
		if ghost {
			"BD_BACKGROUND=ghost: windows on BD's own display, never focused, click-through"
		} else {
			"BD_BACKGROUND: never activates or takes focus"
		},
	);
}
