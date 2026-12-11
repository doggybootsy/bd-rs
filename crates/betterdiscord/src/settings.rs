//! BetterDiscord's general settings, the same on every platform:
//! `settings.json` in the BetterDiscord folder (beside `custom.css` and
//! `themes/`). A missing or unreadable file means the defaults; unknown
//! keys are kept when it's written back.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
	/// `custom.css` applies (off: kept, not applied)
	pub custom_css: bool,
	/// show what's only for people working on BD or addons
	pub developer_mode: bool,
}

impl Default for General {
	fn default() -> Self {
		General {
			custom_css: true,
			developer_mode: false,
		}
	}
}

pub fn path(dir: &Path) -> PathBuf {
	dir.join("settings.json")
}

/// The settings in `dir` (defaults where unset).
pub fn load(dir: &Path) -> General {
	std::fs::read(path(dir))
		.ok()
		.and_then(|b| serde_json::from_slice(&b).ok())
		.unwrap_or_default()
}

/// Save `g` in `dir`, keeping keys this version doesn't know.
pub fn save(dir: &Path, g: &General) -> Result<(), String> {
	let p = path(dir);
	let mut v: serde_json::Map<String, serde_json::Value> = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
	if let serde_json::Value::Object(m) = serde_json::to_value(g).map_err(|e| e.to_string())? {
		v.extend(m);
	}
	let body = serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())?;
	std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
	// (written whole, then renamed: a reader never sees half of it)
	let tmp = p.with_extension("json.tmp");
	std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
	std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
	use super::*;

	fn dir() -> PathBuf {
		let d = std::env::temp_dir().join(format!("bd-settings-test-{}-{:?}", std::process::id(), std::thread::current().id()));
		let _ = std::fs::remove_dir_all(&d);
		std::fs::create_dir_all(&d).unwrap();
		d
	}

	#[test]
	fn defaults_when_missing() {
		assert_eq!(load(&dir()), General::default());
	}

	#[test]
	fn saves_and_keeps_unknown_keys() {
		let d = dir();
		std::fs::write(path(&d), r#"{"future": 1, "developer_mode": false}"#).unwrap();
		save(
			&d,
			&General {
				custom_css: false,
				developer_mode: true,
			},
		)
		.unwrap();
		let g = load(&d);
		assert!(!g.custom_css && g.developer_mode);
		let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(path(&d)).unwrap()).unwrap();
		assert_eq!(raw["future"], 1);
	}
}
