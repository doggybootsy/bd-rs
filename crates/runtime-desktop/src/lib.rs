//! BetterDiscord desktop runtime entry point.

mod inspector;
#[cfg(target_os = "macos")]
mod macos;
mod plugins;

/// Frames rendered so far (0 if the frame probe isn't installed).
pub fn frames() -> u64 {
	#[cfg(target_os = "macos")]
	return macos::gpui::frames();
	#[cfg(not(target_os = "macos"))]
	0
}

#[ctor::ctor]
fn bd_init() {
	betterdiscord::log::init();
	tracing::info!(
		target: "bd",
		version = betterdiscord::VERSION,
		pid = std::process::id(),
		"BetterDiscord runtime loaded"
	);
	#[cfg(target_os = "macos")]
	if let Some(path) = std::env::var_os("BD_HOOK_PLAN") {
		macos::write_hook_plan(std::path::Path::new(&path));
	}
	#[cfg(target_os = "macos")]
	macos::init();
}
