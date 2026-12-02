//! Class names generated from a GPUI view's Rust type path.
//!
//! ```text
//! discord_desktop_devtools::ui::devtools::panels::a11y::Panel
//!   → class="panel a11y panels devtools ui discord-desktop-devtools"
//!     view="discord_desktop_devtools::ui::devtools::panels::a11y::Panel"
//! ```
//!
//! - The type's last segment becomes the short class, CamelCase → kebab-case
//!   (`MessageView` → `message-view`, `HTTPClient` → `http-client`).
//! - Every module segment (crate included) becomes a class too, innermost
//!   first, snake_case → kebab-case. Short names collide (~115 `Panel`s in
//!   Phoenix), so `.a11y.panel` narrows `.panel` without invented names.
//! - Names depend only on the type's own path, never on what else exists in
//!   the build, so a new same-named type elsewhere never changes them.
//! - Generic arguments are dropped from classes (`Foo<Bar>` → `foo`); the
//!   `view` attribute keeps the full path for exact matching.
//!
//! These are Phoenix's own names, nothing invented (user decision
//! 2026-11-29: no `bd-` hash classes, no aliases; renames are handled by
//! `stylesheet::Renames`).

/// Generated names for one view type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewNames {
	/// Short class from the type's last segment (`panel`).
	pub short: String,
	/// Module classes, innermost first (`a11y`, `panels`, …, crate).
	pub modules: Vec<String>,
	/// Exact type path for `[view=…]` / `[view$="::a11y::Panel"]`.
	pub view: String,
}

impl ViewNames {
	/// All classes, short class first, deduplicated.
	pub fn classes(&self) -> Vec<String> {
		let mut out: Vec<String> = Vec::with_capacity(1 + self.modules.len());
		for c in std::iter::once(&self.short).chain(&self.modules) {
			if !c.is_empty() && !out.contains(c) {
				out.push(c.clone());
			}
		}
		out
	}

	/// `class="…"` attribute value.
	pub fn class_attr(&self) -> String {
		self.classes().join(" ")
	}
}

/// [`view_names`], remembered per type path (the same few hundred types are
/// named on every frame).
pub fn view_names_cached(type_path: &str) -> Option<std::sync::Arc<ViewNames>> {
	use std::collections::HashMap;
	use std::sync::{Arc, Mutex};
	static CACHE: Mutex<Option<HashMap<String, Option<Arc<ViewNames>>>>> = Mutex::new(None);
	let mut g = CACHE.lock().ok()?;
	let m = g.get_or_insert_with(HashMap::new);
	if let Some(v) = m.get(type_path) {
		return v.clone();
	}
	let v = view_names(type_path).map(Arc::new);
	if m.len() < 50_000 {
		m.insert(type_path.to_owned(), v.clone());
	}
	v
}

/// Names for a type path as produced by `std::any::type_name`.
/// Returns `None` for paths that aren't a plain nominal type (closures,
/// references, tuples, slices).
pub fn view_names(type_path: &str) -> Option<ViewNames> {
	let path = type_path.trim();
	if path.is_empty() || path.starts_with(['&', '(', '[', '*']) {
		return None;
	}
	// drop generic arguments for class purposes: `a::Foo<b::Bar>` → `a::Foo`
	let base = path.split('<').next().unwrap_or(path).trim_end_matches("::");
	let segs: Vec<&str> = base.split("::").map(|s| s.strip_prefix("r#").unwrap_or(s)).collect();
	let (last, mods) = segs.split_last()?;
	if !is_rust_ident(last) {
		return None;
	}
	let short = camel_to_kebab(last);
	let modules = mods
		.iter()
		.rev()
		.filter(|m| is_rust_ident(m))
		.map(|m| snake_to_kebab(m))
		.filter(|m| !m.is_empty())
		.collect();
	Some(ViewNames {
		short,
		modules,
		view: path.to_owned(),
	})
}

fn is_rust_ident(s: &str) -> bool {
	let mut c = s.chars();
	matches!(c.next(), Some(f) if f.is_alphabetic() || f == '_') && c.all(|x| x.is_alphanumeric() || x == '_')
}

/// `snake_case` → `snake-case` (leading/trailing underscores dropped).
pub fn snake_to_kebab(s: &str) -> String {
	s.trim_matches('_')
		.split('_')
		.filter(|p| !p.is_empty())
		.map(|p| p.to_ascii_lowercase())
		.collect::<Vec<_>>()
		.join("-")
}

/// `CamelCase` → `camel-case`; acronyms stay together (`HTTPClient` →
/// `http-client`), digits stick to the preceding word (`A11yPanel` →
/// `a11y-panel`, `Vec2D` → `vec2-d`). Underscores become hyphens.
pub fn camel_to_kebab(s: &str) -> String {
	let chars: Vec<char> = s.trim_matches('_').chars().collect();
	let mut out = String::with_capacity(chars.len() + 4);
	for (i, &c) in chars.iter().enumerate() {
		if c == '_' {
			if !out.ends_with('-') {
				out.push('-');
			}
			continue;
		}
		if c.is_uppercase() && i > 0 {
			let prev = chars[i - 1];
			let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
			let boundary = prev.is_lowercase() || prev.is_ascii_digit() || (prev.is_uppercase() && next_lower);
			if boundary && !out.ends_with('-') {
				out.push('-');
			}
		}
		out.extend(c.to_lowercase());
	}
	out
}

/// True if `s` can be written as a CSS class without escaping.
pub fn is_css_ident(s: &str) -> bool {
	let mut c = s.chars();
	let first_ok = match c.next() {
		Some('-') => matches!(s.chars().nth(1), Some(x) if x.is_alphabetic() || x == '-' || x == '_'),
		Some(f) => f.is_alphabetic() || f == '_',
		None => false,
	};
	first_ok && s.chars().all(|x| x.is_alphanumeric() || x == '-' || x == '_')
}
