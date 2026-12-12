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
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

/// The look of one row: HSLA words for the quad, and its corner radius when the theme sets one.
#[derive(Clone)]
pub struct RowStyle {
	pub hsla: [f32; 4],
	pub radius: Option<f32>,
	/// false when the theme only sets a border or radius: the native fill stays
	pub has_fill: bool,
	/// `border-color` and `border-width` (top edge, used for all four)
	pub border: Option<([f32; 4], f32)>,
}

struct Loaded {
	path: PathBuf,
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
	let files = theme_files();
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
				changed = true;
			}
			None => {
				let (id, _) = styler.engine.add_sheet(Origin::Theme, &name, &css);
				styler.sheets.push(Loaded { path, stamp, id });
				changed = true;
			}
		}
	}
	let want_fallback = styler.sheets.is_empty();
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
		styler.cache.clear();
		crate::d3d::log_line(&format!("themes: {} file(s){}", styler.sheets.len(), if want_fallback { " + bundled Nocturne" } else { "" }));
	}
	changed
}

fn hsla(c: Rgba) -> [f32; 4] {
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

fn compute(engine: &StyleEngine, id: &str, state: u32) -> Option<RowStyle> {
	let mut tree = OwnedTree::default();
	let mut root_data = NodeData::new("div");
	// Web themes scope their settings to Discord's theme class.
	root_data.classes = vec!["theme-dark".into()];
	let root = tree.add(None, root_data);
	let mut data = NodeData::new("div");
	data.id = Some(id.into());
	data.state = state;
	let node = tree.add(Some(root), data);
	let parent = engine.compute(tree.node(root), None);
	let style = engine.compute(tree.node(node), Some(&parent));
	// text ids (`#text`, `#text-muted`) are coloured with `color`, everything else with `background-color`
	let prop = if id.starts_with("text") { P::Color } else { P::BackgroundColor };
	let fill = match style.get(prop) {
		Some(Value::Color(Color::Rgba(color))) => Some(*color),
		_ => None,
	};
	let ctx = engine.length_ctx(&style);
	let radius = match style.get(P::BorderTopLeftRadius) {
		Some(Value::Length(l)) => Some(l.resolve(&ctx).px),
		_ => None,
	};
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
	Some(RowStyle { hsla: fill.map(hsla).unwrap_or([0.0; 4]), radius, has_fill: fill.is_some(), border })
}
