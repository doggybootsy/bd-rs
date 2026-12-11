//! The stylesheets: the themes switched on in `<dir>/themes` (see
//! `betterdiscord::themes`) and `<dir>/custom.css`, in one style engine.
//!
//! Each platform has its own BetterDiscord folder (iOS: the app's
//! `Documents/BetterDiscord`; Android: the app's external files folder) and
//! passes it in.

use bd_css::{Origin, StyleEngine};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::SystemTime;

/// The sheets' engine (None: no sheet has anything in it).
pub static ENGINE: Mutex<Option<StyleEngine>> = Mutex::new(None);
/// Bumped when the sheets change (cached styles are stale)
static GENERATION: AtomicU64 = AtomicU64::new(1);
/// (file, modified) of every sheet styles came from
static SOURCES: Mutex<Vec<(PathBuf, Option<SystemTime>)>> = Mutex::new(Vec::new());
static HAS_SHEET: AtomicBool = AtomicBool::new(false);
/// Each sheet's errors from its last load (by file name)
static ERRORS: Mutex<Vec<(String, Vec<String>)>> = Mutex::new(Vec::new());

/// Which load of the sheets styles were worked out with.
pub fn generation() -> u64 {
	GENERATION.load(Ordering::Acquire)
}

/// Some sheet has something in it.
pub fn has_sheet() -> bool {
	HAS_SHEET.load(Ordering::Acquire)
}

fn sheet_files(dir: &Path) -> Vec<(Origin, String, PathBuf)> {
	let mut v: Vec<(Origin, String, PathBuf)> = betterdiscord::themes::scan(&dir.join("themes"))
		.into_iter()
		.filter(|t| t.enabled)
		.map(|t| {
			let p = dir.join("themes").join(&t.file);
			(Origin::Theme, t.file, p)
		})
		.collect();
	// (switched off in the general settings: kept, not applied)
	if betterdiscord::settings::load(dir).custom_css {
		v.push((Origin::Custom, "custom.css".into(), dir.join("custom.css")));
	}
	v
}

/// The errors of a sheet (`custom.css` or a theme's file).
pub fn sheet_errors(name: &str) -> Vec<String> {
	ERRORS
		.lock()
		.ok()
		.and_then(|e| e.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone()))
		.unwrap_or_default()
}

/// Every sheet's errors (file name, errors), from the last load.
pub fn all_errors() -> Vec<(String, Vec<String>)> {
	ERRORS.lock().map(|e| e.clone()).unwrap_or_default()
}

/// Load the sheets again now (a theme switched on or off).
pub fn reload_now(dir: &Path) -> bool {
	if let Ok(mut s) = SOURCES.lock() {
		s.clear();
	}
	reload_if_changed(dir)
}

/// The inspector's live edit: saved as `custom.css` and loaded now.
/// Returns the sheet's errors.
pub fn set_custom(dir: Option<&Path>, css: &str) -> Vec<String> {
	let Some(dir) = dir else {
		return vec!["no BetterDiscord folder".into()];
	};
	let p = dir.join("custom.css");
	if std::fs::read_to_string(&p).ok().as_deref() != Some(css) {
		let _ = std::fs::write(&p, css);
	}
	reload_now(dir);
	sheet_errors("custom.css")
}

/// Load the sheets if a file was added, removed or changed since the last
/// load. Returns whether they were loaded (styles want working out again).
pub fn reload_if_changed(dir: &Path) -> bool {
	let files = sheet_files(dir);
	// (the general settings too: switching custom.css off reloads)
	let settings = betterdiscord::settings::path(dir);
	let stamps: Vec<(PathBuf, Option<SystemTime>)> = files
		.iter()
		.map(|(_, _, p)| p)
		.chain([&settings])
		.map(|p| (p.clone(), std::fs::metadata(p).and_then(|m| m.modified()).ok()))
		.collect();
	{
		let Ok(mut s) = SOURCES.lock() else { return false };
		if *s == stamps {
			return false;
		}
		*s = stamps;
	}
	let mut e = StyleEngine::new();
	let mut any = false;
	let mut errors = vec![];
	for (origin, name, p) in &files {
		let Ok(css) = std::fs::read_to_string(p) else { continue };
		if css.trim().is_empty() {
			errors.push((name.clone(), vec![]));
			continue;
		}
		any = true;
		let (_, errs) = e.add_sheet(*origin, name, &css);
		for er in &errs {
			tracing::warn!(target: "bd::theme", sheet = %name, "{}:{}: {}", er.line, er.column, er.message);
		}
		errors.push((
			name.clone(),
			errs.iter().map(|er| format!("{}:{}: {}", er.line, er.column, er.message)).collect(),
		));
	}
	if let Ok(mut g) = ERRORS.lock() {
		*g = errors;
	}
	tracing::info!(target: "bd::theme", sheets = files.len(), any, "stylesheets loaded");
	if let Ok(mut g) = ENGINE.lock() {
		*g = any.then_some(e);
	}
	GENERATION.fetch_add(1, Ordering::AcqRel);
	HAS_SHEET.store(any, Ordering::Release);
	true
}
