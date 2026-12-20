//! CSS-driven restyling of Phoenix's quads: channel rows and the big surfaces.
//!
//! Phoenix draws a row's hover and selection background as one solid quad, and only
//! while the row is hovered or selected. Each such quad becomes a tiny `#ch-wrap` node
//! (`:hover` when the pointer is inside it) that the theme's CSS is computed against.
//! A computed `background-color` (and radius) replaces the quad's; no rule, no change.

use bd_css::cascade::{Origin, SheetId, StyleEngine};
use bd_css::media::{MediaContext, Platform};
use bd_css::owned::{NodeData, OwnedTree};
use bd_css::properties::{PropertyId as P, Value};
use bd_css::tree::ElementState;
use bd_css::values::{Color, Rgba};
#[cfg(feature = "native-gpui")]
use bd_ui_gpui::gpui::{ElementId, GlobalElementId, Style, Window};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

/// The look of one row: HSLA words for the quad, and its corner radius when the theme sets one.
#[derive(Clone)]
pub struct RowStyle {
	pub corners: [f32; 4],
	pub margins: [u32; 4],
	pub padding: [u32; 4],
	pub rgb: [u8; 3],
	pub hsla: [f32; 4],
	pub radius: Option<f32>,
	/// false when the theme only sets a border or radius: the native fill stays
	pub has_fill: bool,
	/// `border-color` and `border-width` (top edge, used for all four)
	pub border: Option<([f32; 4], f32)>,
}

struct Loaded {
	path: PathBuf,
	css: String,
	stamp: SystemTime,
	id: SheetId,
}

struct Styler {
	engine: StyleEngine,
	sheets: Vec<Loaded>,
	fallback: Option<SheetId>,
	cache: HashMap<(&'static str, u32), Option<RowStyle>>,
}

static STYLER: Mutex<Option<Styler>> = Mutex::new(None);

/// The shipped Nocturne, used when the themes folder has none.
const BUNDLED: &str = include_str!("../../../themes/nocturne-native.theme.css");

/// Maps well-known web themes' settings (ClearVision, Discord+) onto the painted palette.
const BRIDGE: &str = include_str!("../../../themes/native-bridge.css");

fn themes_dir() -> Option<PathBuf> {
	#[cfg(all(target_arch = "x86_64", feature = "phoenix-layout"))]
	if let Some(dir) = crate::phoenix_layout::THEMES.get() { return Some(dir.clone()); }
	std::env::var_os("BD_THEMES_DIR")
		.map(PathBuf::from)
		.or_else(|| Some(PathBuf::from(std::env::var_os("APPDATA")?).join("BetterDiscord Phoenix").join("themes")))
}

fn theme_files() -> Vec<(PathBuf, SystemTime)> {
	let Some(dir) = themes_dir() else { return Vec::new() };
	let mut files: Vec<_> = std::fs::read_dir(dir)
		.into_iter()
		.flatten()
		.flatten()
		.filter(|e| e.file_name().to_string_lossy().ends_with(".theme.css"))
		.filter_map(|e| Some((e.path(), e.metadata().ok()?.modified().ok()?)))
		.collect();
	files.sort();
	files
}

fn new_engine() -> StyleEngine {
	let mut engine = StyleEngine::new();
	engine.set_media(MediaContext {
		platform: Platform::Windows,
		resolution: 1.0,
		..Default::default()
	});
	engine.add_sheet(Origin::Theme, "native-bridge (bundled)", BRIDGE);
	engine
}

/// Picks up themes added, edited or removed in the themes folder.
/// Returns whether the set of loaded themes changed.
pub fn refresh() -> bool {
	#[cfg(all(target_arch = "x86_64", feature = "phoenix-layout"))]
	let selection = crate::phoenix_layout::settings::selection();
	#[cfg(not(all(target_arch = "x86_64", feature = "phoenix-layout")))]
	let selection: Option<(Vec<(PathBuf, SystemTime)>, bool)> = None;
	let (files, want_fallback) = selection.unwrap_or_else(|| {
		let files = theme_files();
		let fallback = files.is_empty();
		(files, fallback)
	});
	let mut guard = STYLER.lock().unwrap();
	let styler = guard.get_or_insert_with(|| Styler {
		engine: new_engine(),
		sheets: Vec::new(),
		fallback: None,
		cache: HashMap::new(),
	});
	let mut changed = false;
	styler.sheets.retain(|s| {
		let keep = files.iter().any(|(p, _)| *p == s.path);
		if !keep {
			styler.engine.remove_sheet(s.id);
			changed = true;
		}
		keep
	});
	for (path, stamp) in files {
		let Ok(css) = std::fs::read_to_string(&path) else { continue };
		let name = path.file_name().unwrap().to_string_lossy().into_owned();
		match styler.sheets.iter_mut().find(|s| s.path == path) {
			Some(s) if s.stamp == stamp => {}
			Some(s) => {
				s.stamp = stamp;
				styler.engine.replace_sheet(s.id, &css);
				s.css = css;
				changed = true;
			}
			None => {
				let origin = if name == "custom.css" { Origin::Custom } else { Origin::Theme };
				let (id, _) = styler.engine.add_sheet(origin, &name, &css);
				styler.sheets.push(Loaded { path, stamp, id, css });
				changed = true;
			}
		}
	}
	match (want_fallback, styler.fallback) {
		(true, None) => {
			styler.fallback = Some(styler.engine.add_sheet(Origin::Theme, "nocturne-native (bundled)", BUNDLED).0);
			changed = true;
		}
		(false, Some(id)) => {
			styler.engine.remove_sheet(id);
			styler.fallback = None;
			changed = true;
		}
		_ => {}
	}
	if changed {
		#[cfg(all(target_arch = "x86_64", feature = "phoenix-layout"))]
		crate::phoenix_layout::invalidate();
		styler.cache.clear();
		#[cfg(windows)]
		let selected: Vec<_> = styler.sheets.iter().map(|s| s.path.clone()).collect();
		let count = styler.sheets.len();
		drop(guard);
		#[cfg(windows)]
		crate::background::select_wallpaper(selected.iter().map(PathBuf::as_path));
		crate::layout::invalidate();
		crate::d3d::log_line(&format!("themes: {} file(s){}", count, if want_fallback { " + bundled Nocturne" } else { "" }));
	}
	changed
}

pub fn layout_sheets() -> Vec<String> {
	let guard = STYLER.lock().unwrap();
	let Some(styler) = guard.as_ref() else { return Vec::new() };
	let mut sheets = vec![BRIDGE.to_owned()];
	if styler.fallback.is_some() { sheets.push(BUNDLED.to_owned()); }
	sheets.extend(styler.sheets.iter().map(|sheet| sheet.css.clone()));
	sheets
}

pub(super) fn hsla(c: Rgba) -> [f32; 4] {
	let max = c.r.max(c.g).max(c.b);
	let min = c.r.min(c.g).min(c.b);
	let l = (max + min) / 2.0;
	let d = max - min;
	if d == 0.0 {
		return [0.0, 0.0, l, c.a];
	}
	let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
	let h = if max == c.r {
		(c.g - c.b) / d + if c.g < c.b { 6.0 } else { 0.0 }
	} else if max == c.g {
		(c.b - c.r) / d + 2.0
	} else {
		(c.r - c.g) / d + 4.0
	};
	[h / 6.0, s, l, c.a]
}

/// What the theme says a sidebar row looks like. A selected row with no `:selected` rule
/// of its own keeps the hover look, so it does not flip when Phoenix skips a redraw.
pub fn row_style(hovered: bool, selected: bool) -> Option<RowStyle> {
	let hover = if hovered { ElementState::HOVER } else { 0 };
	if selected {
		return node_style("ch-wrap", ElementState::SELECTED | hover).or_else(|| node_style("ch-wrap", ElementState::SELECTED | ElementState::HOVER));
	}
	node_style("ch-wrap", hover)
}

/// The theme's look for a node with this id, cached until a theme changes.
pub fn node_style(id: &'static str, state: u32) -> Option<RowStyle> {
	surface_style(id, state).filter(|s| s.has_fill)
}

/// Like `node_style`, but also returns styles that set only a border or radius.
pub fn surface_style(id: &'static str, state: u32) -> Option<RowStyle> {
	let mut guard = STYLER.lock().ok()?;
	let styler = guard.as_mut()?;
	if let Some(hit) = styler.cache.get(&(id, state)) {
		return hit.clone();
	}
	let style = compute(&styler.engine, id, state);
	styler.cache.insert((id, state), style.clone());
	style
}

#[cfg(all(test, feature = "native-gpui-tests"))]
#[gpui::test]
fn native_layout_moves_hit_targets(cx: &mut gpui::TestAppContext) {
	use gpui::{InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, div, point, px};
	use std::{cell::Cell, rc::Rc};
	struct View(Rc<Cell<usize>>);
	impl gpui::Render for View {
		fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
			let clicks = self.0.clone();
			let sidebar = div().id(ElementId::NamedInteger("side".into(), 42)).accessibility_id("automation-side")
				.flex_none().w(px(100.)).h(px(100.))
				.on_click(move |_, _, _| clicks.set(clicks.get() + 1));
			div().id("workspace").flex().size_full().child(crate::themed_element(sidebar, 0))
		}
	}
	let mut engine = new_engine();
	engine.add_sheet(Origin::Theme, "layout", r#"
		.theme-dark { --side: 160px; }
		#workspace #side { width: var(--side); margin-left: 20px; }
		#workspace #automation-side { width: 1px; }
		#sidebar-panel { width: 1px; }
		#navigation { --inset: 10px; }
		#navigation #row { width: 50%; padding: 0 var(--inset); }
	"#);
	let previous = STYLER.lock().unwrap().replace(Styler { engine, sheets: Vec::new(), fallback: None, cache: HashMap::new() });
	let clicks = Rc::new(Cell::new(0));
	let (_, window) = cx.add_window_view(|_, _| View(clicks.clone()));
	for horizontal in [10., 150., 190.] {
		window.simulate_click(point(px(horizontal), px(50.)), Default::default());
		assert_eq!(clicks.get(), usize::from(horizontal >= 150.), "click at {horizontal}");
	}
	check_resolved_requests(window);
	check_scoped_reflow(window);
	check_panel_reflow(window);
	*STYLER.lock().unwrap() = previous;
}

#[cfg(all(test, feature = "native-gpui-tests"))]
fn check_scoped_reflow(context: &mut gpui::VisualTestContext) {
	use gpui::{InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, div, point, px, size};
	use std::{cell::RefCell, rc::Rc};
	let sheet = {
		let mut guard = STYLER.lock().unwrap();
		let engine = &mut guard.as_mut().unwrap().engine;
		engine.add_sheet(Origin::Theme, "scope test", "#left #panel { padding-left: 12px; }").0
	};
	let mut verify = |order: [&'static str; 2], insets: [f32; 2]| {
		let output = Rc::new(RefCell::new(Vec::new()));
		context.draw(point(px(0.), px(0.)), size(px(400.), px(100.)), |_, _| {
			let mut root = div().flex().size_full();
			for scope in order {
				let children = output.clone();
				let panel = div().flex().size_full()
					.child(div().flex_grow(1.))
					.on_children_prepainted(move |bounds, _, _| children.borrow_mut().extend(bounds))
					.id("panel")
					.accessibility_id("same-author-id");
				root = root.child(div().id(scope).w(px(200.)).h_full().child(crate::themed_element(panel, 0)));
			}
			root
		});
		let mut bounds = output.take();
		assert_eq!(bounds.len(), 2);
		bounds.sort_by_key(|item| item.origin.x);
		for (index, inset) in insets.into_iter().enumerate() {
			assert_eq!(bounds[index].origin.x, px(200. * index as f32 + inset), "{}", order[index]);
			assert_eq!(bounds[index].size.width, px(200. - inset), "{}", order[index]);
		}
	};
	verify(["left", "right"], [12., 0.]);
	verify(["right", "left"], [0., 12.]);
	{
		let mut guard = STYLER.lock().unwrap();
		let engine = &mut guard.as_mut().unwrap().engine;
		assert!(engine.replace_sheet(sheet, "#right #panel { padding-left: 18px; }").unwrap().is_empty());
	}
	verify(["left", "right"], [0., 18.]);
	assert!(STYLER.lock().unwrap().as_mut().unwrap().engine.remove_sheet(sheet));
	verify(["right", "left"], [0., 0.]);
}

#[cfg(all(test, feature = "native-gpui-tests"))]
fn check_panel_reflow(context: &mut gpui::VisualTestContext) {
	use gpui::{InteractiveElement, ParentElement, Styled, div, point, px, size};
	use std::{cell::RefCell, rc::Rc};
	let mut engine = new_engine();
	engine.add_sheet(Origin::Theme, "Midnight", include_str!("../../../themes/midnight.native.theme.css"));
	STYLER.lock().unwrap().as_mut().unwrap().engine = engine;
	for width in [400., 600.] {
		let output = Rc::new(RefCell::new(Vec::new()));
		let children = output.clone();
		let siblings = output.clone();
		context.draw(point(px(0.), px(0.)), size(px(width), px(100.)), |_, _| {
			let sidebar = div().flex().flex_none().w(px(100.))
				.child(crate::themed_element(div().size_full(), 0))
				.on_children_prepainted(move |bounds, _, _| children.borrow_mut().extend(bounds))
				.id("sidebar-panel");
			div().flex().size_full()
				.child(crate::themed_element(sidebar, 0))
				.child(crate::themed_element(div().id("chat-panel").flex_grow(1.), 0))
				.on_children_prepainted(move |bounds, _, _| siblings.borrow_mut().extend(bounds))
		});
		let mut bounds = output.take();
		assert_eq!(bounds.len(), 3);
		bounds.sort_by_key(|item| item.origin.x);
		assert_eq!(bounds[0].origin, point(px(6.), px(6.)));
		assert_eq!(bounds[0].size, size(px(100.), px(88.)));
		assert_eq!(bounds[1].origin.x, px(10.));
		assert_eq!(bounds[1].size.width, px(92.));
		assert_eq!(bounds[2].origin, point(px(118.), px(0.)));
		assert_eq!(bounds[2].size, size(px(width - 124.), px(94.)));
	}
}

#[cfg(all(test, feature = "native-gpui-tests"))]
fn check_resolved_requests(context: &mut gpui::VisualTestContext) {
	use gpui::{div, point, px, size};
	for width in [400., 600.] {
		let space = size(px(width), px(100.));
		context.draw(point(px(0.), px(0.)), space, |window, app| {
			let mut native = Style::default();
			native.size.width = px(80.).into();
			native.size.height = px(30.).into();
			let named = ElementId::NamedInteger("row".into(), 5);
			let mut unrelated = native.clone();
			window.with_global_id(named.clone(), |path, window| {
				refine_native_layout(&mut unrelated, Some(path), 0, window);
			});
			assert_eq!(unrelated.size, native.size);
			window.with_id("sidebar-panel", |window| {
				window.with_global_id(ElementId::Integer(7), |path, window| {
					refine_native_layout(&mut unrelated, Some(path), 0, window);
				});
				assert_eq!(unrelated.size, native.size);
			});
			let (row, child) = window.with_id("navigation", |window| {
				window.with_global_id(named, |path, window| {
					let mut content = Style::default();
					content.flex_grow = 1.;
					let child = window.request_layout(content, [], app);
					refine_native_layout(&mut native, Some(path), 0, window);
					(window.request_layout(native, [child], app), child)
				})
			});
			let mut container = Style::default();
			container.size = space.map(Into::into);
			let root = window.request_layout(container, [row], app);
			window.compute_layout(root, space.into(), app);
			assert_eq!(window.layout_bounds(root).size, space);
			assert_eq!(window.layout_bounds(row).size, size(px(width / 2.), px(30.)));
			let bounds = window.layout_bounds(child);
			assert_eq!(bounds.origin.x, px(10.));
			assert_eq!(bounds.size.width, px(width / 2. - 20.));
			div()
		});
	}
}

#[test]
fn clearvision_only_dims_wallpaper_surfaces() {
	let mut engine = new_engine();
	engine.add_sheet(Origin::Theme, "ClearVision", include_str!("../../../themes/clearvision-background.native.theme.css"));
	for id in ["composer-edge", "composer-field", "user-panels", "bg-menu", "bg-floating", "bg-primary", "bg-secondary", "bg-tertiary", "bg-profile", "bg-profile-card", "profile-backdrop"] {
		let style = compute(&engine, id, 0).unwrap();
		assert!(style.has_fill && style.hsla[3] == 1.0, "{id}");
	}
	for (id, alpha) in [("root", 0.4), ("sidebar-nav", 0.5), ("chat-messages-section", 0.4), ("members-list", 0.3)] {
		assert_eq!(compute(&engine, id, 0).unwrap().hsla[3], alpha, "{id}");
	}
}

#[test]
fn converted_panel_settings_survive_the_native_cascade() {
	let source = ":root { --background-primary: rgba(15, 20, 32, 0.6); --panel-gap: 9px; --app-padding: 13px; --panel-padding: 2px; --panel-radius: 7px; }";
	let converted = bd_css::convert::convert_theme(source, "sample", None, true);
	let mut engine = new_engine();
	engine.add_sheet(Origin::Theme, "sample", &converted.css);
	let rail = compute(&engine, "server-rail", 0).unwrap();
	let sidebar = compute(&engine, "sidebar-panel", 0).unwrap();
	assert_eq!(rail.margins[3], 13);
	assert_eq!(rail.margins[1] + sidebar.margins[3], 9);
	assert_eq!(sidebar.padding, [2; 4]);
	assert_eq!(sidebar.radius, Some(7.0));
	assert_eq!(sidebar.hsla[3], 0.6);
	assert!(!bd_css::convert::convert(source, "sample").css.contains("#server-rail"));
}

#[test]
fn midnight_uses_solid_panels_without_message_cards() {
	let mut engine = new_engine();
	engine.add_sheet(Origin::Theme, "Midnight", include_str!("../../../themes/midnight.native.theme.css"));
	let root = compute(&engine, "root", 0).unwrap();
	assert_eq!((root.rgb, root.hsla[3]), ([28, 32, 38], 1.0));
	for id in ["sidebar-nav", "chat-messages-section"] {
		let surface = compute(&engine, id, 0).unwrap();
		assert_eq!((surface.rgb, surface.hsla[3]), ([22, 24, 29], 1.0));
	}
	assert_eq!(compute(&engine, "chat-panel", 0).unwrap().margins, [0, 6, 6, 6]);
	assert!(compute(&engine, "message-card", 0).is_none());
}

#[test]
fn clearvision_shields_caption_controls() {
	let mut engine = new_engine();
	engine.add_sheet(Origin::Theme, "ClearVision", include_str!("../../../themes/clearvision-background.native.theme.css"));
	assert_eq!(compute(&engine, "window-controls", 0).unwrap().hsla[3], 1.0);
}

#[test]
fn discordplus_separates_panels_from_wallpaper() {
	let mut engine = new_engine();
	engine.add_sheet(Origin::Theme, "Discord+", include_str!("../../../themes/discordplus-background.native.theme.css"));
	let root = compute(&engine, "root", 0).unwrap();
	assert_eq!(root.hsla[3], 0.0);
	let friends = compute(&engine, "friends-main", 0).unwrap();
	assert_eq!(friends.margins, [0, 10, 0, 5]);
	assert_eq!(friends.padding, [5, 0, 10, 0]);
	assert_eq!(friends.hsla[3], 0.0);
	let body = element_style(&engine, ["app-body"], 0, None);
	for prop in [P::PaddingTop, P::PaddingBottom] {
		assert!(body.get(prop).is_none());
	}
	for id in ["friends-tab-panel", "friends-active-now"] {
		assert_eq!(compute(&engine, id, 0).unwrap().hsla[3], 0.0);
	}
	let sidebar = compute(&engine, "sidebar-panel", 0).unwrap();
	assert_eq!(sidebar.hsla[3], 0.8);
	assert_eq!(compute(&engine, "chat-panel", 0).unwrap().hsla[3], 0.);
	assert!(compute(&engine, "message-card", 0).is_none());
	let row = element_style(&engine, ["chat-item"], 0, None);
	assert!(row.get(P::BackgroundColor).is_none());
	assert!(matches!(row.get(P::PaddingLeft), Some(Value::Length(bd_css::values::Length::Px(v))) if *v == 5.));
	let message = element_style(&engine, ["chat-item", "msg"], 0, None);
	assert!(message.get(P::MarginTop).is_none());
	assert!(message.get(P::PaddingTop).is_none());
	let Some(Value::Color(Color::Rgba(fill))) = message.get(P::BackgroundColor) else { panic!("missing message tint") };
	assert_eq!(hsla(*fill), sidebar.hsla);
	let welcome = compute(&engine, "welcome-section", 0).unwrap();
	assert_eq!(welcome.hsla, sidebar.hsla);
	assert_eq!(welcome.corners, [0., 0., 10., 10.]);
	assert!(compute(&engine, "empty-message-header", 0).is_none());
	assert_eq!(compute(&engine, "members-list", 0).unwrap().hsla[3], 0.);
	let group = compute(&engine, "message-group", 0).unwrap();
	assert_eq!(group.hsla, sidebar.hsla);
	assert_eq!(group.corners, sidebar.corners);
	assert_eq!(compute(&engine, "composer-backing", 0).unwrap().hsla[3], 0.);
	let composer = element_style(&engine, ["composer-area"], 0, None);
	let chat = element_style(&engine, ["chat-panel"], 0, None);
	let document = element_style(&engine, ["chat-messages-document"], 0, None);
	assert!(matches!(document.get(P::PaddingBottom), Some(Value::Length(bd_css::values::Length::Px(v))) if *v == 0.));
	assert_eq!(composer.get(P::PaddingTop), chat.get(P::MarginBottom));
	assert!(matches!(composer.get(P::PaddingTop), Some(Value::Length(bd_css::values::Length::Px(v))) if *v == 5.));
	assert!(matches!(composer.get(P::PaddingBottom), Some(Value::Length(bd_css::values::Length::Px(v))) if *v == 10.));
	assert!(matches!(composer.get(P::MarginRight), Some(Value::Length(bd_css::values::Length::Px(v))) if *v == 16.));
	assert_eq!(composer.get(P::PaddingLeft), row.get(P::PaddingLeft));
	assert_eq!(composer.get(P::PaddingRight), row.get(P::PaddingRight));
	for id in ["friends-body", "user-panels", "server-rail"] {
		assert_eq!(compute(&engine, id, 0).unwrap().hsla, sidebar.hsla);
	}
	assert_eq!(sidebar.radius, Some(10.0));
	assert_eq!(sidebar.margins, [5, 5, 10, 5]);
	assert_eq!(sidebar.padding, [0, 4, 0, 4]);
	let members = compute(&engine, "members-panel", 0).unwrap();
	assert_eq!(members.hsla, sidebar.hsla);
	assert_eq!((members.margins[0], members.padding[0]), (0, 0));
	assert_eq!(members.corners, [0.0, 0.0, 10.0, 10.0]);
	assert_eq!(compute(&engine, "titlebar", 0).unwrap().padding, [4, 10, 4, 10]);
	assert_eq!(compute(&engine, "mention", 0).unwrap().margins, [24, 16, 0, 72]);
	assert_eq!(compute(&engine, "composer-field", 0).unwrap().hsla[3], 1.0);
	for id in ["sidebar-nav", "chat-messages-section"] {
		assert_eq!(compute(&engine, id, 0).unwrap().hsla[3], 0.0);
	}
}

#[cfg(all(target_arch = "x86_64", feature = "phoenix-layout"))]
static LIVE_CSS: Mutex<String> = Mutex::new(String::new());

#[cfg(all(target_arch = "x86_64", feature = "phoenix-layout"))]
fn settings_palette(engine: &StyleEngine, native: crate::phoenix_layout::settings::Appearance) -> String {
	use std::fmt::Write;
	// Same background roles as Discord's own settings surfaces. Leave
	// explicit sheet and custom CSS declarations at their higher origins.
	let mut vars = String::from(".theme-dark, .theme-light {");
	if let Some([h, s, l, _]) = native.page {
		let bg = crate::d3d::hsl_hex(h, s, l);
		let _ = write!(vars, "--bd-bg:{bg};--bd-selected:{bg};--bd-hover:{bg};");
		if l > 0.5 {
			vars.push_str(
				"--bd-heading:#202225;--bd-text:#313338;--bd-muted:#53565c;--bd-border:rgba(0,0,0,0.12);--bd-off:#777b84;",
			);
		} else {
			vars.push_str("--bd-border:rgba(255,255,255,0.09);");
		}
		let [ch, cs, cl, _] =
			native
				.card
				.filter(|c| (c[2] > 0.5) == (l > 0.5))
				.unwrap_or([h, s, (l - 0.035).max(0.), 1.]);
		let card = crate::d3d::hsl_hex(ch, cs, cl);
		let _ = write!(vars, "--bd-card:{card};--bd-field:{card};");
	}
	let mut tree = OwnedTree::default();
	let mut root = NodeData::new("div");
	root.classes.push(
		if native.page.is_some_and(|p| p[2] > 0.5) {
			"theme-light"
		} else {
			"theme-dark"
		}
		.into(),
	);
	let root = tree.add(None, root);
	let parent = engine.compute(tree.node(root), None);
	for (name, token) in [
		("bg", "bg-secondary"),
		("selected", "bg-secondary"),
		("hover", "bg-secondary"),
		("field", "bg-primary"),
		("card", "bg-primary"),
		("accent", "accent"),
		("ok", "accent"),
	] {
		let mut node = NodeData::new("div");
		node.id = Some(token.into());
		let child = tree.add(Some(root), node);
		let css = engine.compute(tree.node(child), Some(&parent));
		if let Some(Value::Color(Color::Rgba(c))) = css.get(P::BackgroundColor) {
			let [r, g, b] = [c.r, c.g, c.b].map(|v| (v * 255.).round() as u8);
			let _ = write!(vars, "--bd-{name}:rgba({r},{g},{b},{});", c.a);
		}
	}
	vars.push('}');
	vars
}

#[cfg(all(target_arch = "x86_64", feature = "phoenix-layout"))]
pub(super) fn settings_sheets(native: crate::phoenix_layout::settings::Appearance) -> Option<[String; 4]> {
	let guard = STYLER.lock().ok()?;
	let styler = guard.as_ref()?;
	let mut theme = String::from(BRIDGE);
	let mut custom = String::new();
	for sheet in &styler.sheets {
		let dest = if sheet.path.file_name()?.to_str()? == "custom.css" {
			&mut custom
		} else {
			&mut theme
		};
		dest.push('\n');
		dest.push_str(&sheet.css);
	}
	if styler.fallback.is_some() {
		theme.push('\n');
		theme.push_str(BUNDLED);
	}
	Some([
		settings_palette(&styler.engine,native),
		theme,
		custom,
		LIVE_CSS.lock().ok()?.clone(),
	])
}

#[cfg(all(target_arch = "x86_64", feature = "phoenix-layout"))]
pub(super) fn inspector_css(css: &str) -> Result<(), String> {
	static SHEET: Mutex<Option<SheetId>> = Mutex::new(None);
	if css.len() > 256 * 1024 { return Err("Inspector CSS exceeds 256 KiB".into()); }
	let mut guard = STYLER.lock().map_err(|_| "style engine unavailable")?;
	let styler = guard.as_mut().ok_or("style engine unavailable")?;
	let mut sheet = SHEET.lock().map_err(|_| "inspector unavailable")?;
	if let Some(id) = sheet.take() { styler.engine.remove_sheet(id); }
	if !css.is_empty() { *sheet = Some(styler.engine.add_sheet(Origin::Inspector, "Inspector", css).0); }
	*LIVE_CSS.lock().map_err(|_| "inspector unavailable")? = css.to_owned();
	styler.cache.clear();
	crate::phoenix_layout::invalidate();
	Ok(())
}

#[cfg(all(target_arch = "x86_64", feature = "phoenix-layout"))]
pub(super) fn layout_css(path: &[Scope]) -> Option<bd_css::ComputedStyle> {
	let guard = STYLER.try_lock().ok()?;
	Some(scoped_style(&guard.as_ref()?.engine, path.iter().cloned(), 0, None))
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Scope {
	pub name: Option<String>,
	pub index: Option<u64>,
	pub parent_id: Option<String>,
	/// Private identity for unnamed scopes. Never serialized as a selector.
	pub private_id: Option<u64>,
	pub anonymous: bool,
}

impl Scope {
	pub fn named(name: &str) -> Self {
		Self { name: Some(name.into()), ..Default::default() }
	}

	pub fn key(&self) -> Option<String> {
		match (&self.name, self.index, &self.parent_id) {
			(Some(name), Some(i), _) => Some(format!("{name}-{i}")),
			(Some(name), _, Some(parent)) => Some(format!("{parent}-{name}")),
			(Some(name), _, _) => Some(name.clone()),
			(None, Some(i), _) => Some(i.to_string()),
			_ => None,
		}
	}
}

#[test]
fn scoped_dynamic_selectors() {
	let mut engine = new_engine();
	engine.add_sheet(Origin::Theme, "scope", "#left > #item[data-index='9'][gpui-index='9'] [data-id='3-badge'][gpui-path='left/item/badge'] { padding-left: 17px; }");
	let mut path = vec![Scope::named("left"), Scope { index: Some(9), ..Scope::named("item") }, Scope::default(),
		Scope { parent_id: Some("3".into()), ..Scope::named("badge") }];
	let matches = |p: &[Scope]| scoped_style(&engine, p.iter().cloned(), 0, None).get(P::PaddingLeft).is_some();
	assert!(matches(&path));
	path[1].index = Some(8);
	assert!(!matches(&path));
	path[1].index = Some(9);
	path.insert(1, Scope::default());
	assert!(!matches(&path));
}

fn element_style<'name>(engine: &StyleEngine, path: impl IntoIterator<Item = &'name str>, state: u32, media: Option<&MediaContext>) -> bd_css::ComputedStyle {
	scoped_style(engine, path.into_iter().map(Scope::named), state, media)
}

fn scoped_style(engine: &StyleEngine, path: impl IntoIterator<Item = Scope>, state: u32, media: Option<&MediaContext>) -> bd_css::ComputedStyle {
	let mut tree = OwnedTree::default();
	let mut root_data = NodeData::new("div");
	// Web themes scope their settings to Discord's theme class.
	root_data.classes = vec!["theme-dark".into()];
	let root = tree.add(None, root_data);
	let mut leaf = root;
	let mut names = Vec::new();
	for scope in path {
		let mut data = NodeData::new("div");
		if scope.anonymous { data.attrs.push(("gpui-anonymous".into(), "true".into())); }
		if let Some(key) = scope.key() { data.attrs.push(("data-id".into(), key)); }
		if let Some(i) = scope.index {
			data.attrs.push(("data-index".into(), i.to_string()));
			data.attrs.push(("gpui-index".into(), i.to_string()));
		}
		if let Some(name) = &scope.name && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':')) {
			names.push(name.clone());
		}
		if !names.is_empty() { data.attrs.push(("gpui-path".into(), names.join("/"))); }
		if let Some(parent) = scope.parent_id { data.attrs.push(("data-parent-id".into(), parent)); }
		data.id = scope.name;
		leaf = tree.add(Some(leaf), data);
	}
	tree.nodes[leaf].state = state;
	let compute = |index, parent: Option<&bd_css::ComputedStyle>| match media {
		Some(media) => engine.compute_in(tree.node(index), parent, media),
		None => engine.compute(tree.node(index), parent),
	};
	(root + 1..=leaf).fold(compute(root, None), |parent, index| compute(index, Some(&parent)))
}

#[cfg(feature = "native-gpui")]
pub fn apply_native_layout<Element: bd_ui_gpui::gpui::Styled>(
	element: Element, id: &str, state: u32, window: &bd_ui_gpui::gpui::Window,
) -> Element {
	let Some(style) = native_style([Scope::named(id)], state, window) else { return element };
	bd_ui_gpui::apply_layout(element, &style, window)
}

#[cfg(feature = "native-gpui")]
fn native_scope(id: &ElementId) -> Scope {
	match id {
		ElementId::Name(name) => Scope::named(name),
		ElementId::NamedInteger(name, i) => Scope { index: Some(*i), ..Scope::named(name) },
		ElementId::Integer(i) => Scope { index: Some(*i), ..Default::default() },
		ElementId::NamedChild(parent, name) => Scope { parent_id: native_scope(parent).key(), ..Scope::named(name) },
		_ => Scope::default(),
	}
}

#[cfg(feature = "native-gpui")]
pub fn refine_native_layout(style: &mut Style, global_id: Option<&GlobalElementId>, state: u32, window: &Window) {
	if let Some(css) = request_style(global_id, state, window) {
		bd_ui_gpui::refine_layout(style, &css, window);
	}
}

#[cfg(feature = "native-gpui")]
pub(super) fn request_style(global_id: Option<&GlobalElementId>, state: u32, window: &Window) -> Option<bd_css::ComputedStyle> {
	let path = global_id?;
	native_scope(path.last()?).key()?;
	native_style(path.iter().map(native_scope), state, window)
}

#[cfg(feature = "native-gpui")]
fn native_style(path: impl IntoIterator<Item = Scope>, state: u32, window: &Window) -> Option<bd_css::ComputedStyle> {
	let viewport = window.viewport_size();
	let media = MediaContext {
		width: viewport.width.into(), height: viewport.height.into(), resolution: window.scale_factor(),
		platform: Platform::Windows, ..Default::default()
	};
	let guard = STYLER.lock().ok()?;
	Some(scoped_style(&guard.as_ref()?.engine, path, state, Some(&media)))
}

fn compute(engine: &StyleEngine, id: &str, state: u32) -> Option<RowStyle> {
	let style = element_style(engine, [id], state, None);
	// text ids (`#text`, `#text-muted`) are coloured with `color`, everything else with `background-color`
	let prop = if id.starts_with("text") { P::Color } else { P::BackgroundColor };
	let fill = match style.get(prop) {
		Some(Value::Color(Color::Rgba(color))) => Some(*color),
		_ => None,
	};
	let ctx = engine.length_ctx(&style);
	let radii = [P::BorderTopLeftRadius, P::BorderTopRightRadius, P::BorderBottomRightRadius, P::BorderBottomLeftRadius].map(|property| match style.get(property) {
		Some(Value::Length(length)) => Some(length.resolve(&ctx).px),
		_ => None,
	});
	let radius = radii[0];
	let corners = radii.map(Option::unwrap_or_default);
	let border = match (style.get(P::BorderTopColor), style.get(P::BorderTopWidth)) {
		(Some(Value::Color(Color::Rgba(c))), Some(Value::Length(l))) => {
			let w = l.resolve(&ctx).px;
			(w > 0.0).then(|| (hsla(*c), w))
		}
		_ => None,
	};
	if fill.is_none() && radius.is_none() && border.is_none() {
		return None;
	}
	let rgb = fill.map_or([0; 3], |color| [color.r, color.g, color.b].map(|value| (value * 255.0).round() as u8));
	let edges = |properties: [P; 4]| properties.map(|property| match style.get(property) {
		Some(Value::Length(length)) => length.resolve(&ctx).px.round() as u32,
		_ => 0,
	});
	let margins = edges([P::MarginTop, P::MarginRight, P::MarginBottom, P::MarginLeft]);
	let padding = edges([P::PaddingTop, P::PaddingRight, P::PaddingBottom, P::PaddingLeft]);
	Some(RowStyle { rgb, margins, padding, corners, hsla: fill.map(hsla).unwrap_or([0.0; 4]), radius, has_fill: fill.is_some(), border })
}

#[test]
fn scoped_anonymous_foregrounds() {
	let mut engine = new_engine();
	engine.add_sheet(Origin::Theme, "test", "#button { color: red } #button [gpui-anonymous] { color: blue }");
	let child = |name, anonymous| scoped_style(&engine, [Scope::named(name), Scope { anonymous, ..Default::default() }], 0, None);
	assert_ne!(child("button", false).get(P::Color), child("button", true).get(P::Color));
	assert!(child("neighbor", true).get(P::Color).is_none());
}

#[cfg(all(test,target_arch="x86_64",feature="phoenix-layout"))]
#[test]
fn settings_use_clearvision_roles() {
	let mut engine = new_engine();
	engine.add_sheet(
		Origin::Theme,
		"clearvision",
		include_str!("../../../themes/clearvision-background.native.theme.css"),
	);
	let css = settings_palette(&engine, Default::default());
	for value in [
		"--bd-bg:rgba(18,33,57,1)",
		"--bd-card:rgba(11,22,42,1)",
		"--bd-accent:rgba(39,128,230,1)",
	] {
		assert!(css.contains(value), "{css}");
	}
}

#[cfg(all(test, target_arch = "x86_64", feature = "phoenix-layout"))]
#[test]
fn appearance_changes_without_a_theme() {
	use crate::phoenix_layout::settings::Appearance;
	let engine = StyleEngine::new();
	for (lightness, expected) in [(0.0, "#000000"), (0.2, "#333333"), (1.0, "#ffffff")] {
		let css = settings_palette(
			&engine,
			Appearance {
				page: Some([0., 0., lightness, 1.]),
				card: None,
			},
		);
		assert!(css.contains(&format!("--bd-bg:{expected};")));
		assert_eq!(css.contains("--bd-heading:#202225"), lightness > 0.5);
	}
}
