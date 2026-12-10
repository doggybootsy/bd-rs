//! Where things live for a BetterDiscord install, and how to find Phoenix.
//!
//! Shared by the `launcher` (inside BetterDiscord.app) and the dev `cli`, so
//! both produce byte-identical patched copies.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const PHOENIX_BUNDLE_ID: &str = "com.discord.DesktopGpui";
pub const BD_BUNDLE_ID: &str = "app.betterdiscord.phoenix";
pub const BD_LAUNCHER_BUNDLE_ID: &str = "app.betterdiscord.launcher";
pub const BD_NAME: &str = "BetterDiscord";
pub const ICON_NAME: &str = "BetterDiscord";

/// `Contents/Resources/bd-config.json` inside BetterDiscord.app.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Config {
	/// `.app` paths, directories containing Phoenix `.app`s, or Discord
	/// install folders (`…/discordcanary`: the Phoenix its launcher installed).
	/// Highest `CFBundleVersion` wins. Env `BD_PHOENIX_APP` overrides.
	pub phoenix_search: Vec<PathBuf>,
	/// TEMPORARY plaintext keychain store (see betterdiscord::apple::keychain)
	pub keychain_shim: Option<PathBuf>,
	/// Add get-task-allow so lldb can attach
	#[serde(default)]
	pub debuggable: bool,
	/// Extra env passed to Phoenix
	#[serde(default)]
	pub env: BTreeMap<String, String>,
	/// Builds with function names to name a stripped Phoenix from (see
	/// `PatchOptions::references`)
	#[serde(default)]
	pub references: Vec<PathBuf>,
}

pub fn home() -> PathBuf {
	std::env::home_dir().expect("HOME not set")
}

/// `~/Library/Application Support/BetterDiscord Phoenix` (the plain
/// `BetterDiscord` folder belongs to classic, Electron BetterDiscord).
pub fn support_dir() -> PathBuf {
	let config = cfg_select! {
		target_os = "macos" => home().join("Library/Application Support"),
		_ => panic!("test")
	};

	config.join("BetterDiscord Phoenix")
}
/// Where patched clones go (`BD_CLONES_DIR` overrides it, for patching a
/// second copy while an instance runs from the usual one).
pub fn clones_dir() -> PathBuf {
	std::env::var_os("BD_CLONES_DIR")
		.map(PathBuf::from)
		.unwrap_or_else(|| support_dir().join("app"))
}
pub fn data_dir() -> PathBuf {
	support_dir().join("data")
}
pub fn plugins_dir() -> PathBuf {
	support_dir().join("plugins")
}
pub fn plugin_data_dir() -> PathBuf {
	support_dir().join("plugin-data")
}
/// Where Discord Canary's launcher keeps the Phoenix builds it downloads.
pub fn canary_dir() -> PathBuf {
	home().join("Library/Application Support/discordcanary")
}
pub fn log_dir() -> PathBuf {
	home().join("Library/Logs/BetterDiscord")
}

/// Env Phoenix runs with (also written into the clone's `LSEnvironment`).
pub fn phoenix_env(cfg: &Config) -> BTreeMap<String, String> {
	let mut env = BTreeMap::new();

	// libdiscord honours this for *all* of its state (verified on 2208/2233)
	env.insert("LIBDISCORD_DATA_DIR".into(), data_dir().display().to_string());
	env.insert("BD_PLUGINS_DIR".into(), plugins_dir().display().to_string());
	env.insert("BD_PLUGIN_DATA_DIR".into(), plugin_data_dir().display().to_string());
	env.insert("BD_LOG_FILE".into(), log_dir().join("runtime.log").display().to_string());

	if let Some(k) = &cfg.keychain_shim {
		env.insert("BD_KEYCHAIN_SHIM".into(), k.display().to_string());
	}

	env.extend(cfg.env.clone());

	env
}

/// Sort key for a Phoenix build: `2498` → `[2498]`, `2.0.101368` → `[2, 0, 101368]`.
pub fn version_key(build: &str) -> Vec<u64> {
	build.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

/// Whether `app` is a Phoenix bundle: the standalone app's bundle id, or the
/// `discord-packaging.json` a Discord launcher writes next to each Phoenix it
/// downloads (Canary's is `com.hnc.DiscordCanary`).
#[cfg(target_os = "macos")]
pub fn is_phoenix(app: &Path) -> bool {
	crate::macos::bundle_id(app).as_deref() == Some(PHOENIX_BUNDLE_ID) || app.parent().is_some_and(|d| d.join("discord-packaging.json").is_file())
}

/// The Phoenix a Discord install folder (`~/Library/Application Support/discordcanary`)
/// runs: `phoenix-<version>/*.app`, the version from `install-state/phoenix.toml`
/// (the launcher's record of what's installed; a `phoenix-*` folder can be a
/// half-finished download).
pub fn installed_phoenix(dir: &Path) -> Option<PathBuf> {
	let state = std::fs::read_to_string(dir.join("install-state/phoenix.toml")).ok()?;
	let version = state.lines().find_map(|l| {
		let (k, v) = l.split_once('=')?;
		(k.trim() == "next").then(|| v.trim().trim_matches('"').to_owned())
	})?;
	let rd = std::fs::read_dir(dir.join(format!("phoenix-{version}"))).ok()?;
	rd.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "app"))
}

/// Find the Phoenix bundle to patch: the newest in `cfg.phoenix_search`.
pub fn find_phoenix(cfg: &Config) -> Result<PathBuf> {
	if let Some(p) = std::env::var_os("BD_PHOENIX_APP") {
		return Ok(PathBuf::from(p));
	}
	let mut found: Vec<(Vec<u64>, PathBuf)> = Vec::new();
	let mut consider = |p: &Path| {
		#[cfg(target_os = "macos")]
		if is_phoenix(p) {
			if let Ok(b) = crate::macos::bundle_build(p) {
				found.push((version_key(&b), p.to_path_buf()));
			}
		}
	};
	for s in &cfg.phoenix_search {
		if s.extension().is_some_and(|e| e == "app") {
			consider(s);
		} else if let Some(app) = installed_phoenix(s) {
			consider(&app);
		} else if let Ok(rd) = std::fs::read_dir(s) {
			for e in rd.flatten() {
				if e.path().extension().is_some_and(|x| x == "app") {
					consider(&e.path());
				}
			}
		}
	}
	found.sort();
	found
		.pop()
		.map(|(_, p)| p)
		.with_context(|| format!("no Discord Phoenix found in {:?}", cfg.phoenix_search))
}
