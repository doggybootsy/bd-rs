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
    /// `.app` paths or directories containing Phoenix `.app`s. Highest
    /// `CFBundleVersion` wins. Env `BD_PHOENIX_APP` overrides.
    pub phoenix_search: Vec<PathBuf>,
    /// TEMPORARY plaintext keychain store (see betterdiscord::apple::keychain)
    pub keychain_shim: Option<PathBuf>,
    /// Add get-task-allow so lldb can attach
    #[serde(default)]
    pub debuggable: bool,
    /// Extra env passed to Phoenix
    #[serde(default)]
    pub env: BTreeMap<String, String>,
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
pub fn clones_dir() -> PathBuf {
    support_dir().join("app")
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

/// Find the Phoenix bundle to patch.
pub fn find_phoenix(cfg: &Config) -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("BD_PHOENIX_APP") {
        return Ok(PathBuf::from(p));
    }
    let mut found: Vec<(u64, PathBuf)> = Vec::new();
    let mut consider = |p: &Path| {
        #[cfg(target_os = "macos")]
        if crate::macos::bundle_id(p).as_deref() == Some(PHOENIX_BUNDLE_ID) {
            if let Ok(b) = crate::macos::bundle_build(p) {
                found.push((b.parse().unwrap_or(0), p.to_path_buf()));
            }
        }
    };
    for s in &cfg.phoenix_search {
        if s.extension().is_some_and(|e| e == "app") {
            consider(s);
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
        .with_context(|| format!("no Discord Phoenix ({PHOENIX_BUNDLE_ID}) found in {:?}", cfg.phoenix_search))
}
