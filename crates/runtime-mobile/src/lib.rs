//! BetterDiscord mobile runtime entry point (skeleton).
//!
//! Loaded as a launch-time dependency of the (patched) iOS app. For now it
//! only carries the TEMPORARY dev keychain shim: the ad-hoc re-signed app has
//! no keychain access group, so every `SecItem*` call fails with `-34018` and
//! the session is lost on each launch. See `skills/keychain-shim.md`.

#[cfg(target_vendor = "apple")]
mod dump;
#[cfg(target_vendor = "apple")]
mod inspector;
#[cfg(target_vendor = "apple")]
mod interpose;
#[cfg(target_vendor = "apple")]
mod theme;

#[ctor::ctor]
fn bd_init() {
	// the shim reads its path from the environment on first use (in the
	// simulator only when its store exists already: the simulator's keychain
	// takes ad-hoc signed apps, but a session kept in the store stays there)
	#[cfg(target_vendor = "apple")]
	if std::env::var_os("BD_KEYCHAIN_SHIM").is_none()
		&& let Some(home) = std::env::var_os("HOME")
	{
		let path = std::path::Path::new(&home).join("Documents/bd-keychain.json");
		if cfg!(not(target_abi = "sim")) || path.exists() {
			// SAFETY: runs at load, before the app starts other threads
			unsafe { std::env::set_var("BD_KEYCHAIN_SHIM", path) };
		}
	}
	betterdiscord::log::init();
	#[cfg(all(target_vendor = "apple", target_abi = "sim"))]
	clear_launch_strikes();
	tracing::info!(target: "bd", version = betterdiscord::VERSION, "BetterDiscord mobile runtime loaded");
	#[cfg(target_vendor = "apple")]
	dump::start();
	#[cfg(target_vendor = "apple")]
	theme::start();
	#[cfg(target_vendor = "apple")]
	inspector::start();
	// TODO(ios): GPUI class hooks via betterdiscord::apple::objc (no inline hooks on iOS).
}

/// Simulator builds only: forget the app's count of Phoenix launches that
/// "didn't stay up" (runs before the app reads it). Test runs are killed and
/// relaunched all the time, and after 3 the app falls back to React Native
/// for good. Which client runs (`launch_client`) is left alone.
#[cfg(all(target_vendor = "apple", target_abi = "sim"))]
fn clear_launch_strikes() {
	use betterdiscord::apple::objc::{self, Id};
	use betterdiscord::msg;
	unsafe {
		let d: Id = msg!(objc::class("NSUserDefaults"), "alloc"; -> Id);
		let d: Id = msg!(d, "initWithSuiteName:", objc::nsstring("discord_fat_client") => Id; -> Id);
		if d.is_null() {
			return;
		}
		let key = objc::nsstring("unhealthy_phoenix_launches");
		let n: isize = msg!(d, "integerForKey:", key => Id; -> isize);
		if n != 0 {
			let _: () = msg!(d, "removeObjectForKey:", key => Id; -> ());
			tracing::info!(target: "bd", strikes = n, "cleared Phoenix's launch strikes (simulator)");
		}
		let _: () = msg!(d, "release"; -> ());
	}
}
