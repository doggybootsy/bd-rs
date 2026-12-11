//! BetterDiscord's settings inside Discord's own (every desktop).
//!
//! BD's built-in sheet ([`css`]) leaves room at the top of Discord's
//! settings sidebar (`#user-settings-sidebar-scroller`). There BD UI draws a
//! "BetterDiscord" section with a row per page; picking one covers
//! Discord's settings page (`#user-settings-content`) with that BD page,
//! until a Discord row is picked or the settings close. Both are one bd_ui
//! tree ([`bd_settings::InDiscord`]), drawn when Discord's settings page
//! finishes painting (see [`crate::ui_host`]), each part clipped to its
//! place.
//!
//! Input: the platform passes the window's pointer, wheel and key events
//! here first; what lands on BD's section or page (or keys while a BD field
//! has focus) is BD's, and Discord doesn't see it.

use bd_settings::{Backend, BackendRef, Blocked, InDiscord, Placement, SECTION_HEIGHT, standard_blocking};
pub use bd_ui::Modifiers;
use bd_ui::{El, State, Ui};
use betterdiscord::settings::General;
use devtools_protocol::AddonsList;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

/// Discord's settings sidebar around its scrolling list: BD's section
/// takes the room at its top
pub const SIDEBAR_ID: &str = "user-settings-sidebar";
/// the list in it
pub const LIST_ID: &str = "user-settings-sidebar-scroller";
pub const PAGE_ID: &str = "user-settings-content";

/// BD's rules for Discord's views (room for the section).
pub fn css() -> String {
	if !crate::generated::can_draw() {
		return String::new();
	}
	// (on the sidebar, not its list: a GPUI list works out its own style,
	// and lays its rows out again when its box moves, not its padding)
	format!("#{SIDEBAR_ID} {{ padding-top: {}px; }}\n", SECTION_HEIGHT + TOP)
}

/// Room above BD's section (Discord's list starts 12px into its box).
const TOP: f32 = 12.0;

// ------------------------------------------------------------------ backend

/// The settings' backend on desktop: this runtime's sheets and plugins.
struct Desktop;

impl Backend for Desktop {
	fn platform(&self) -> &'static str {
		crate::platform::get().os_name()
	}

	fn folder(&self) -> Option<PathBuf> {
		crate::paint::bd_dir()
	}

	fn addons(&self) -> AddonsList {
		crate::inspector::addons_list()
	}

	fn set_theme(&self, file: &str, on: bool) -> Result<(), String> {
		crate::inspector::set_theme_enabled(file, on)
	}

	fn set_plugin(&self, id: &str, on: bool) -> Result<(), String> {
		crate::plugins::set_enabled(id, on)
	}

	fn custom_css(&self) -> String {
		crate::paint::custom_css()
	}

	fn set_custom_css(&self, css: &str) -> Vec<String> {
		crate::paint::set_sheet(css)
	}

	fn general_changed(&self, _: &General) {
		// (Custom CSS on or off: the sheets again)
		crate::paint::reload_themes();
	}

	fn blocking(&self) -> Vec<Blocked> {
		standard_blocking()
	}
}

// ------------------------------------------------------------------ host

struct Host {
	ui: Ui,
	place: State<Placement>,
	open: State<bool>,
	/// as last drawn (window px)
	sidebar: Option<[f32; 4]>,
	section_top: f32,
	page: Option<[f32; 4]>,
	/// the section's rows as drawn: its box, clipped to the sidebar
	section: Option<[f32; 4]>,
	/// the GPUI window they're in
	window: usize,
	/// times the list was asked to measure its rows again (this opening)
	nudges: u32,
	last_nudge: Option<std::time::Instant>,
	/// the draw (window, App, count) BD's part was drawn in last
	drawn_in: (usize, usize, u64),
}

thread_local! {
	/// times Discord's sidebar / page were seen ending (status)
	static SEEN: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
	// (main thread: GPUI draws there and AppKit delivers events there)
	static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

fn with_host<R>(f: impl FnOnce(&mut Host) -> R) -> Option<R> {
	HOST.with(|h| {
		let mut h = h.try_borrow_mut().ok()?;
		if h.is_none() {
			let place = State::new(Placement::default());
			let open = State::new(false);
			let backend = BackendRef(Rc::new(Desktop));
			let root = El::component::<InDiscord>(InDiscord::props().backend(backend).place(place).open(open).build());
			let mut ui = Ui::new(root);
			ui.add_stylesheet(bd_css::Origin::Base, "settings.css", bd_settings::BASE_CSS);
			*h = Some(Host {
				ui,
				place,
				open,
				sidebar: None,
				section_top: 0.0,
				page: None,
				section: None,
				window: 0,
				nudges: 0,
				last_nudge: None,
				drawn_in: (0, 0, 0),
			});
		}
		h.as_mut().map(f)
	})
}

fn inside(r: Option<[f32; 4]>, x: f32, y: f32) -> bool {
	r.is_some_and(|r| x >= r[0] && y >= r[1] && x < r[0] + r[2] && y < r[1] + r[3])
}

/// Discord's settings are being drawn: its page in `page`, its sidebar in
/// `sidebar` and the list in it in `list` (window px), clipped by `clip`.
/// BD's section and page are drawn now, over them (once a frame).
pub fn draw_now(page: [f32; 4], sidebar: Option<[f32; 4]>, list: Option<[f32; 4]>, clip: Option<[f32; 4]>) {
	if !crate::generated::can_draw() {
		return;
	}
	let draw_id = crate::generated::frame();
	let _ = with_host(|h| {
		if h.drawn_in == draw_id {
			return;
		}
		h.drawn_in = draw_id;
		// (the section: the room above the list)
		h.sidebar = sidebar.map(|s| {
			let bottom = list.map(|l| l[1]).unwrap_or(s[1] + SECTION_HEIGHT + TOP);
			[s[0], s[1], s[2], (bottom - s[1]).max(0.0)]
		});
		h.section_top = TOP;
		// (the room isn't there yet (BD's rule wasn't known when Discord
		// laid the sidebar out): lay the window out again, a few times at
		// most)
		let room = match (sidebar, list) {
			(Some(s), Some(l)) => l[1] - s[1],
			_ => SECTION_HEIGHT,
		};
		if room < SECTION_HEIGHT && h.nudges < 5 && h.last_nudge.is_none_or(|t| t.elapsed().as_millis() >= 300) {
			h.nudges += 1;
			h.last_nudge = Some(std::time::Instant::now());
			crate::platform::get().nudge_window_sizes();
		}
		draw(h, page, clip);
	});
}

fn draw(h: &mut Host, page: [f32; 4], clip: Option<[f32; 4]>) {
	h.page = Some(page);
	h.window = crate::generated::frame().0;
	h.place.set_if_changed(Placement {
		sidebar: h.sidebar,
		section_top: h.section_top,
		page: Some(page),
	});
	let (w, hgt) = crate::platform::get().content_size().unwrap_or((page[0] + page[2], page[1] + page[3]));
	h.ui.set_viewport_if_changed(w, hgt);
	h.ui.update();
	let ops = h.ui.frame(&crate::ui_host::Measure).to_vec();
	// (the window, as GPUI clips this element's paint: the settings' frame)
	let clip = clip.unwrap_or([0.0, 0.0, w, hgt]);
	let (drawn, failed) = crate::ui_host::draw(&ops, clip);
	let (sides, pages) = SEEN.with(|c| {
		let (a, b) = c.get();
		c.set((a + h.sidebar.is_some() as u64, b + 1));
		c.get()
	});
	betterdiscord::status::set(
		"ui.settings",
		failed == 0,
		format!(
			"Discord's settings sidebar seen {sides}×, page {pages}×; last frame {} ops ({}), {drawn} divs drawn, {failed} not; sidebar {:?}, page {page:?}, clip {clip:?}, nudges {}, open {}",
			ops.len(),
			ops.iter()
				.take(12)
				.map(|o| match o {
					bd_ui::PaintOp::Quad { rect, background, .. } => format!("box {:.0},{:.0} {:.0}x{:.0} bg {}", rect.x, rect.y, rect.w, rect.h, background.is_some()),
					bd_ui::PaintOp::Text { rect, .. } => format!("text {:.0},{:.0} {:.0}x{:.0}", rect.x, rect.y, rect.w, rect.h),
					bd_ui::PaintOp::PushClip { rect, .. } => format!("clip {:.0},{:.0} {:.0}x{:.0}", rect.x, rect.y, rect.w, rect.h),
					bd_ui::PaintOp::PopClip => "unclip".into(),
					other => format!("{other:?}").chars().take(20).collect(),
				})
				.collect::<Vec<_>>()
				.join("; "),
			h.sidebar,
			h.nudges,
			h.open.get()
		),
	);
	h.section = h.sidebar.and_then(|s| {
		let top = s[1] + h.section_top;
		let r = [s[0], top.max(s[1]), s[2], (top + SECTION_HEIGHT).min(s[1] + s[3]) - top.max(s[1])];
		(r[3] > 0.0).then_some(r)
	});
	if h.ui.needs_frame() {
		crate::gpuitree::nudge_redraw();
	}
}

/// Whether BD's settings can be drawn here at all (cheap: asked for every
/// element that ends painting).
pub fn wanted() -> bool {
	crate::generated::can_draw()
}

/// A frame of GPUI window `window` built a new element tree: if it was
/// the one with Discord's settings and they're gone, a BD page shown in
/// them closes too.
pub fn after_frame(window: usize, has_settings: bool) {
	if has_settings {
		return;
	}
	HOST.with(|h| {
		if let Ok(mut h) = h.try_borrow_mut()
			&& let Some(h) = h.as_mut()
			&& h.window == window
			&& (h.sidebar.is_some() || h.open.get())
		{
			h.open.set(false);
			h.nudges = 0;
			h.sidebar = None;
			h.page = None;
			h.section = None;
		}
	});
}

/// Whether BD's settings are showing (worth asking [`after_frame`]).
pub fn showing() -> bool {
	HOST.with(|h| h.try_borrow().ok().is_some_and(|h| h.as_ref().is_some_and(|h| h.sidebar.is_some())))
}

// ------------------------------------------------------------------ input

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointer {
	Move,
	Down,
	Up,
}

/// A pointer event in a window (window px). True: BD's (Discord mustn't
/// see it).
pub fn pointer(x: f32, y: f32, kind: Pointer) -> bool {
	let mine = with_host(|h| {
		if h.sidebar.is_none() {
			return false;
		}
		let on_page = h.open.get() && inside(h.page, x, y);
		let on_section = inside(h.section, x, y);
		match kind {
			Pointer::Move => h.ui.pointer_move(x, y),
			Pointer::Down if on_page || on_section => h.ui.pointer_down(x, y),
			Pointer::Down => {
				// (a Discord row: its page takes over)
				if h.open.get() && inside(h.sidebar, x, y) {
					h.open.set(false);
				}
				h.ui.focus(None);
			}
			Pointer::Up => h.ui.pointer_up(x, y),
		}
		on_page || on_section
	})
	.unwrap_or(false);
	redraw_if_needed();
	mine
}

/// A wheel/trackpad scroll (bd_ui's sign: positive scrolls down). True: BD's.
pub fn wheel(x: f32, y: f32, dx: f32, dy: f32) -> bool {
	let mine = with_host(|h| {
		let on = h.open.get() && inside(h.page, x, y);
		if on {
			h.ui.wheel(x, y, dx, dy);
		}
		on
	})
	.unwrap_or(false);
	redraw_if_needed();
	mine
}

/// Whether a BD field has the keyboard (keys go to [`key`] first).
pub fn has_focus() -> bool {
	HOST.with(|h| {
		h.try_borrow()
			.ok()
			.is_some_and(|h| h.as_ref().is_some_and(|h| h.open.get() && h.ui.focused().is_some()))
	})
}

/// A key while a BD field has focus: bd_ui's key name (`"left"`, `"enter"`,
/// `"a"` …) and the text it types (None for keys that don't). True: BD's.
pub fn key(name: &str, mods: Modifiers, text: Option<&str>) -> bool {
	if !has_focus() {
		return false;
	}
	let _ = with_host(|h| {
		if name == "escape" {
			h.ui.focus(None);
			return;
		}
		h.ui.key_down(name, mods);
		let handled = matches!(name, "enter" | "tab" | "escape" | "backspace" | "delete");
		if !mods.platform
			&& !mods.ctrl
			&& !handled
			&& let Some(t) = text.filter(|t| !t.is_empty() && !t.chars().any(char::is_control))
		{
			h.ui.text_input(t);
		}
	});
	redraw_if_needed();
	true
}

/// Paste `text` into the focused BD field.
pub fn paste(text: &str) {
	let _ = with_host(|h| h.ui.text_input(text));
	redraw_if_needed();
}

/// The focused BD field's selection, for the clipboard (`cut`: removed).
pub fn copy(cut: bool) -> Option<String> {
	let t = with_host(|h| if cut { h.ui.cut_selection() } else { h.ui.selected_text() }).flatten();
	redraw_if_needed();
	t
}

/// After input: draw again if BD's part changed.
fn redraw_if_needed() {
	let dirty = with_host(|h| h.sidebar.is_some() && (h.ui.update() || h.ui.needs_frame())).unwrap_or(false);
	if dirty {
		crate::gpuitree::nudge_redraw();
	}
}
