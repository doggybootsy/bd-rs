//! BetterDiscord's desktop runtime core: everything that is the same on every
//! desktop, because Phoenix is the same GPUI app on all of them.
//!
//! - [`gpuitree`]: finds GPUI's functions by name, hooks them, and records
//!   each frame's element tree (the tree CSS selectors match).
//! - [`paint`] / [`generated`]: CSS applied where GPUI paints.
//! - [`viewtrack`]: which part of the screen belongs to which view.
//! - [`inspector`]: the devtools server.
//! - [`plugins`]: the plugin host.
//! - [`ui_host`] / [`settings_host`]: BD UI drawn inside Discord (BD's
//!   settings in Discord's).
//!
//! What differs per platform (windows, the main thread, reading Discord's
//! executable) is behind [`platform::Platform`] and [`platform::Binary`],
//! implemented by a platform crate (`runtime-macos`, …), which also owns the
//! entry point.

pub mod generated;
pub mod gpuitree;
pub mod inspector;
pub mod paint;
pub mod platform;
pub mod plugins;
pub mod settings_host;
pub mod ui_host;
pub mod viewtrack;

/// Frames rendered so far (0 if the frame probe isn't installed).
pub fn frames() -> u64 {
	platform::get().frames()
}
