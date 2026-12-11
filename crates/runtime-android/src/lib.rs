//! BetterDiscord's runtime for Phoenix on Android.
//!
//! Loaded into Discord's app as a dependency of one of its own libraries (see
//! `bd android`), so it runs before Phoenix draws anything. Phoenix on Android
//! is native Android views (its "leyline" layer) carrying the same element
//! ids as on iOS, so theming works the iOS way: walk the views, build the CSS
//! tree from them, style them.
//!
//! A crash at launch counts against Phoenix (Discord can fall back to its
//! old app), so nothing here may fail loudly: load does almost nothing, and
//! everything after runs later, with panics caught.

// (the whole crate is Android-only: on any other target it builds empty,
// so `cargo build --workspace` works anywhere)
#![cfg(target_os = "android")]

mod inspector;
mod java;
mod launch;
mod main_thread;
mod theme;

use std::ffi::CString;

const ANDROID_LOG_INFO: libc::c_int = 4;

#[link(name = "log")]
unsafe extern "C" {
	fn __android_log_write(prio: libc::c_int, tag: *const libc::c_char, text: *const libc::c_char) -> libc::c_int;
}

/// One line to logcat under the `BetterDiscord` tag (and the inspector's
/// console).
pub fn log(text: &str) {
	tracing::info!(target: "bd", "{text}");
	let tag = c"BetterDiscord";
	if let Ok(t) = CString::new(text.replace('\0', " ")) {
		unsafe { __android_log_write(ANDROID_LOG_INFO, tag.as_ptr(), t.as_ptr()) };
	}
}

#[ctor::ctor]
fn bd_init() {
	// (BD's log capture, for the inspector's console)
	betterdiscord::log::init();
	let pid = std::process::id();
	let tid = unsafe { libc::gettid() };
	log(&format!(
		"BetterDiscord {} loaded (pid {pid}, thread {tid}{})",
		env!("CARGO_PKG_VERSION"),
		if tid as u32 == pid { ", main thread" } else { "" }
	));
	if let Err(e) = main_thread::init() {
		log(&format!("no main-thread looper: {e}"));
		return;
	}
	theme::start();
	inspector::start();
	launch::start();
}
