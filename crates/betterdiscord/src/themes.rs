//! Themes: `.css` files in the themes folder (`*.theme.css` by
//! convention), each with BetterDiscord's meta header:
//!
//! ```css
//! /**
//!  * @name My theme
//!  * @author someone
//!  * @version 1.0
//!  * @description What it does
//!  */
//! ```
//!
//! `themes.json` there lists the files switched on (`{"enabled": [...]}`);
//! a theme added to the folder starts off. The name is display only: themes
//! are told apart by file name.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// `<themes dir>/themes.json`
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ThemesConfig {
	#[serde(default)]
	pub enabled: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThemeMeta {
	pub name: String,
	pub author: String,
	pub version: String,
	pub description: String,
}

#[derive(Debug, Clone)]
pub struct Theme {
	/// file name in the themes folder (what tells themes apart)
	pub file: String,
	pub path: PathBuf,
	pub meta: ThemeMeta,
	pub enabled: bool,
	pub css: String,
}

/// The `@name`, `@author`, `@version` and `@description` of the first
/// `/** … */` comment. A theme with no `@name` is called by its file name.
pub fn meta(css: &str) -> ThemeMeta {
	let mut m = ThemeMeta::default();
	let Some(start) = css.find("/**") else { return m };
	let Some(len) = css[start..].find("*/") else { return m };
	for line in css[start + 3..start + len].lines() {
		let line = line.trim().trim_start_matches('*').trim();
		let Some(rest) = line.strip_prefix('@') else { continue };
		let (key, value) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
		let value = value.trim().to_owned();
		match key {
			"name" => m.name = value,
			"author" => m.author = value,
			"version" => m.version = value,
			"description" => m.description = value,
			_ => {}
		}
	}
	m
}

fn config(dir: &Path) -> ThemesConfig {
	std::fs::read(dir.join("themes.json"))
		.ok()
		.and_then(|b| serde_json::from_slice(&b).ok())
		.unwrap_or_default()
}

/// A plain file name in the folder (no path in it).
fn valid_file(file: &str) -> bool {
	!file.is_empty() && !file.contains(['/', '\\']) && file != "." && file != ".." && file.ends_with(".css")
}

/// Every theme in `dir`, by file name.
pub fn scan(dir: &Path) -> Vec<Theme> {
	let cfg = config(dir);
	let mut out: Vec<Theme> = std::fs::read_dir(dir)
		.map(|rd| {
			rd.flatten()
				.filter_map(|e| {
					let path = e.path();
					let file = path.file_name()?.to_str()?.to_owned();
					if !valid_file(&file) || !path.is_file() {
						return None;
					}
					let css = std::fs::read_to_string(&path).ok()?;
					let mut meta = meta(&css);
					if meta.name.is_empty() {
						meta.name = file.trim_end_matches(".css").trim_end_matches(".theme").to_owned();
					}
					Some(Theme {
						enabled: cfg.enabled.contains(&file),
						file,
						path,
						meta,
						css,
					})
				})
				.collect()
		})
		.unwrap_or_default();
	out.sort_by(|a, b| a.file.cmp(&b.file));
	out
}

/// Switch the theme in file `file` on or off (kept in `themes.json`).
pub fn set_enabled(dir: &Path, file: &str, on: bool) -> Result<(), String> {
	if !valid_file(file) || !dir.join(file).is_file() {
		return Err(format!("no theme {file:?}"));
	}
	let mut cfg = config(dir);
	cfg.enabled.retain(|f| f != file);
	if on {
		cfg.enabled.push(file.to_owned());
	}
	std::fs::write(dir.join("themes.json"), serde_json::to_vec_pretty(&cfg).map_err(|e| e.to_string())?).map_err(|e| format!("themes.json: {e}"))
}
