//! Glue between the runtime and the WASM plugin host.
//!
//! Env (set by `patcher::profile::phoenix_env`):
//! - `BD_PLUGINS_DIR`      where `*.wasm` + `plugins.json` live
//! - `BD_PLUGIN_DATA_DIR`  per-plugin storage

use betterdiscord::plugins::PluginHost;
use std::sync::{Mutex, Once};

static HOST: Mutex<Option<PluginHost>> = Mutex::new(None);
static START: Once = Once::new();

/// Load and start plugins (once). Call when the first window appears, not
/// earlier: Phoenix re-execs itself during startup (after GPUI registers its
/// ObjC classes) and plugins would run twice.
pub fn start() {
	START.call_once(|| {
		let Some(dir) = std::env::var_os("BD_PLUGINS_DIR").map(std::path::PathBuf::from) else {
			tracing::info!(target: "bd::plugins", "BD_PLUGINS_DIR not set; plugins disabled");
			return;
		};
		let data = std::env::var_os("BD_PLUGIN_DATA_DIR")
			.map(std::path::PathBuf::from)
			.unwrap_or_else(|| dir.join("data"));
		let _ = std::fs::create_dir_all(&dir);
		let t = std::time::Instant::now();
		let mut host = PluginHost::new(data);
		let n = host.load_dir(&dir);
		host.start_all();
		betterdiscord::status::set("plugins", true, format!("{n} loaded from {}", dir.display()));
		tracing::info!(target: "bd::plugins", loaded = n, dir = %dir.display(), ms = t.elapsed().as_millis() as u64, "plugins started");
		*HOST.lock().unwrap() = Some(host);
		unsafe { libc::atexit(stop_at_exit) };
	});
}

extern "C" fn stop_at_exit() {
	// (on a thread of its own: by now this one's thread-locals are being torn
	// down, and a plugin logging while it stops would abort the process,
	// "quit unexpectedly")
	let t = std::thread::Builder::new().name("bd-plugins-stop".into()).spawn(|| {
		if let Ok(mut g) = HOST.try_lock() {
			if let Some(h) = g.as_mut() {
				h.stop_all();
			}
		}
	});
	if let Ok(t) = t {
		let _ = t.join();
	}
}

/// Deliver an event. Never blocks: if the host is busy on another thread the
/// event is dropped (fine for hot-path events like `frame`).
pub fn emit(kind: &str, payload: impl FnOnce() -> String) {
	let Ok(mut g) = HOST.try_lock() else { return };
	let Some(h) = g.as_mut() else { return };
	if h.wants(kind) {
		h.emit(kind, &payload());
	}
}

/// Snapshot of loaded plugins (empty if the host is busy or not started).
pub fn list() -> Vec<betterdiscord::plugins::PluginInfo> {
	HOST.try_lock().ok().and_then(|g| g.as_ref().map(|h| h.list())).unwrap_or_default()
}

/// Switch a plugin (by its BD id) on or off, kept for the next launch.
pub fn set_enabled(id: &str, on: bool) -> Result<(), String> {
	let id = betterdiscord::addons::AddonId::from_stored(id).ok_or("bad plugin id")?;
	let dir = std::env::var_os("BD_PLUGINS_DIR")
		.map(std::path::PathBuf::from)
		.ok_or("BD_PLUGINS_DIR not set")?;
	let mut g = HOST.lock().map_err(|_| "plugin host poisoned")?;
	g.as_mut().ok_or("plugins not started")?.set_enabled(&dir, &id, on)
}
