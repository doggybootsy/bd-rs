//! BetterDiscord's settings: General, Plugins, Themes and Custom CSS, as
//! bd_ui components (`ui/`) that look and work the same on every platform.
//!
//! A platform gives them a [`Backend`] (where the files are, and what to do
//! when something changes: load the sheets again, start a plugin) and shows
//! [`Settings`] where it can: inside Discord's settings, or on its own.
//! `cargo run -p settings --example preview` shows them in a window of their
//! own, on the desktop BetterDiscord folder ([`FileBackend`]).

mod store;

#[allow(clippy::all)]
mod ui {
	bd_ui::include_ui!();
}

pub use store::{Backend, BackendRef, Blocked, FileBackend, Page, Store, standard_blocking};
pub use ui::{InDiscord, Settings};

/// Where [`InDiscord`] goes in Discord's settings (window px), from what
/// Discord drew this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Placement {
	/// Discord's settings sidebar (its scrolling list): BetterDiscord's
	/// section is drawn in it, clipped to it
	pub sidebar: Option<[f32; 4]>,
	/// the section's top, from the sidebar's (moves as the list scrolls)
	pub section_top: f32,
	/// Discord's settings page: a BetterDiscord page covers it while open
	pub page: Option<[f32; 4]>,
}

/// Room BetterDiscord's section takes at the top of Discord's settings
/// sidebar (px): its heading, four rows and the divider.
pub const SECTION_HEIGHT: f32 = 214.0;

/// The settings' own look, as CSS variables on `.bd-settings` (lowest
/// origin: themes and Custom CSS override it). Discord-like dark colours.
pub const BASE_CSS: &str = r#"
.bd-settings, .bd-vars {
	--bd-bg: #313338;
	--bd-sidebar: #2b2d31;
	--bd-card: #2b2d31;
	--bd-card-hover: #2e3035;
	--bd-field: #1e1f22;
	--bd-border: #3f4147;
	--bd-text: #dbdee1;
	--bd-heading: #f2f3f5;
	--bd-muted: #949ba4;
	--bd-accent: #5865f2;
	--bd-accent-hover: #4752c4;
	--bd-selected: #404249;
	--bd-hover: #35373c;
	--bd-ok: #23a55a;
	--bd-off: #80848e;
	--bd-err: #f23f43;
	--bd-warn: #f0b232;
}
.bd-settings {
	background-color: var(--bd-bg);
	color: var(--bd-text);
	font-family: system-ui;
	font-size: 14px;
}
"#;
