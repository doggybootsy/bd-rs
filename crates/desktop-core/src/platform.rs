//! What the desktop core needs from the platform it runs on.
//!
//! The core (GPUI hooks, painting, the element tree, the inspector) is the
//! same on every desktop: Phoenix is one GPUI app. What differs is behind two
//! traits, implemented once per platform crate (`runtime-macos`, …) and
//! handed over at startup with [`set`]:
//!
//! - [`Platform`]: the windowing system (main thread, windows, scale) and the
//!   inspector methods that only make sense there (native views, input, …).
//! - [`Binary`]: Discord's own executable as loaded (code, constants,
//!   function starts, function names).

use serde_json::Value;
use std::ops::Range;
use std::sync::OnceLock;

/// The windowing side of a desktop platform.
pub trait Platform: Send + Sync + 'static {
	/// Whether this is the UI (main) thread.
	fn is_main_thread(&self) -> bool;
	/// Run `f` on the main thread and wait for it (called off the main thread).
	fn run_on_main(&self, f: &mut (dyn FnMut() + Send));
	/// Queue `f` on the main thread, after whatever it is doing now.
	fn later_on_main(&self, f: Box<dyn FnOnce() + Send>);

	/// The native view GPUI is drawing into right now (0 if none).
	fn drawing_view(&self) -> usize;
	/// The pixel scale of the window holding `view` (None if unknown).
	fn view_scale(&self, view: usize) -> Option<f64>;
	/// The main screen's pixel scale (main thread only; None if unknown).
	fn main_screen_scale(&self) -> Option<f64>;
	/// The native window a GPUI window draws into.
	fn native_window(&self, gpui_window: usize) -> Option<usize>;
	/// A native window's title.
	fn window_title(&self, native_window: usize) -> Option<String>;
	/// Each app window's visibility state, for diagnostics only.
	fn window_states(&self) -> Vec<usize>;
	/// The size of the frontmost (else largest visible) window's content, in
	/// points (main thread only).
	fn content_size(&self) -> Option<(f32, f32)>;
	/// Nudge every window's size so GPUI lays everything out again.
	fn nudge_window_sizes(&self);

	/// Frames rendered so far (0 if the frame probe isn't installed).
	fn frames(&self) -> u64;
	/// Phoenix's build number, from its bundle or package.
	fn phoenix_build(&self) -> Option<String>;
	/// The OS's name, for people ("macOS", "Windows", "Linux").
	fn os_name(&self) -> &'static str {
		"desktop"
	}

	/// An inspector method only the platform handles (native views, input,
	/// windows, the element picker). None: not one of its methods.
	fn inspector(&self, method: &str, params: &Value) -> Option<Result<Value, String>>;
}

/// Discord's executable, as loaded in this process.
pub trait Binary: Send + Sync {
	/// Where its code is (runtime addresses).
	fn code(&self) -> Range<usize>;
	/// Read-only data next to the code: string literals and constants.
	fn constants(&self) -> Vec<Range<usize>>;
	/// The address symbol offsets are relative to.
	fn base(&self) -> usize;
	/// Function names: an export trie, the binary's own or one `bd symbols`
	/// made for it (see `betterdiscord::symbols`).
	fn symbol_trie(&self) -> Result<&'static [u8], String>;
	/// Whether a function starts at `addr`.
	fn is_function_start(&self, addr: usize) -> bool;
	/// The start of the function holding `addr`.
	fn function_containing(&self, addr: usize) -> Option<usize>;
	/// The length of the function starting at `start`.
	fn function_len(&self, start: usize) -> Option<usize>;
	/// `addr` as it is in the file, for logs (never used to find anything).
	fn unslide(&self, addr: usize) -> usize;
}

/// The bytes of a loaded range of `Binary` (its code or constants).
pub fn bytes(r: Range<usize>) -> &'static [u8] {
	// SAFETY: ranges from a `Binary` are mapped and readable for the life of
	// the process
	unsafe { std::slice::from_raw_parts(r.start as *const u8, r.len()) }
}

static PLATFORM: OnceLock<&'static dyn Platform> = OnceLock::new();

/// Hand the core its platform (once, before anything else).
pub fn set(p: &'static dyn Platform) {
	let _ = PLATFORM.set(p);
}

/// The platform the core runs on.
///
/// # Panics
/// If the platform crate hasn't called [`set`] yet.
pub fn get() -> &'static dyn Platform {
	*PLATFORM.get().expect("desktop_core::platform::set wasn't called")
}

/// Run `f` on the main thread and return what it returns (directly, if this
/// is the main thread).
pub fn on_main<R: Send>(f: impl FnOnce() -> R + Send) -> R {
	let p = get();
	if p.is_main_thread() {
		return f();
	}
	let mut f = Some(f);
	let mut out = None;
	p.run_on_main(&mut || {
		if let Some(f) = f.take() {
			out = Some(f());
		}
	});
	out.expect("the main thread didn't run it")
}

/// Queue `f` on the main thread.
pub fn later_on_main(f: impl FnOnce() + Send + 'static) {
	get().later_on_main(Box::new(f));
}
