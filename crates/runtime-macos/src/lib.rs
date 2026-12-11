//! BetterDiscord's desktop runtime for macOS: the dylib loaded into a
//! patched Phoenix (`libbetterdiscord_desktop.dylib`).
//!
//! Everything GPUI-level is `desktop-core`'s; this crate is the macOS side:
//! the entry point, AppKit (windows, the badge, native views, the
//! accessibility tree, synthetic input, the background display), the dyld
//! interpose table, and the loaded Mach-O image ([`platform`]).

mod elements;
mod gpui;
mod input;
mod interpose;
mod platform;
mod settings_input;
mod vdisplay;
mod views;

#[ctor::ctor]
fn bd_init() {
	desktop_core::platform::set(&platform::MAC);
	betterdiscord::log::init();
	tracing::info!(
		target: "bd",
		version = betterdiscord::VERSION,
		pid = std::process::id(),
		"BetterDiscord runtime loaded"
	);
	if let Some(path) = std::env::var_os("BD_HOOK_PLAN") {
		write_hook_plan(std::path::Path::new(&path));
	}
	init();
}

fn init() {
	let t = std::time::Instant::now();
	gpui::init();
	let (baked, runtime) = betterdiscord::hook::hook_counts();
	tracing::info!(target: "bd::hook", baked, runtime, "hooks installed");
	betterdiscord::status::set(
		"hook.install",
		runtime == 0,
		format!("{baked} hooks on baked sites, {runtime} patched at runtime"),
	);

	tracing::info!(target: "bd", ms = t.elapsed().as_millis() as u64, "macOS runtime initialised");
}

/// A plan run (`bd patch`, `BD_HOOK_PLAN=<file>`): find every function the
/// runtime hooks at startup without hooking any, write them to `path` as
/// `{"build": …, "targets": [vmaddr, …]}` and exit before Phoenix starts.
/// The patcher bakes a site for each (see `betterdiscord::hook`).
fn write_hook_plan(path: &std::path::Path) -> ! {
	use betterdiscord::apple::image::Image;
	betterdiscord::hook::plan_begin();
	gpui::init();
	let targets = betterdiscord::hook::plan_end();
	let (code, out) = match Image::main() {
		Some(img) => {
			let text = img.text().range();
			let mut v: Vec<u64> = targets.iter().filter(|a| text.contains(a)).map(|&a| img.unslide(a) as u64).collect();
			v.sort_unstable();
			tracing::info!(target: "bd", targets = v.len(), outside = targets.len() - v.len(), "hook plan");
			(0, serde_json::json!({ "version": 1, "targets": v }))
		}
		None => (1, serde_json::json!({ "error": "no main image" })),
	};
	let code = match std::fs::write(path, out.to_string()) {
		Ok(()) => code,
		Err(e) => {
			tracing::error!(target: "bd", "writing the hook plan: {e}");
			1
		}
	};
	unsafe { libc::_exit(code) }
}
