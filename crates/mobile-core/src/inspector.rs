//! The inspector server on mobile: newline-delimited JSON over 127.0.0.1,
//! the same protocol as desktop's (see `crates/devtools-protocol`), behind a
//! token from the discovery file.
//!
//! Everything but the views is the same on iOS and Android (runtime info,
//! the console, addons, `css.set`); a platform gives the rest through
//! [`Host`]: where files go, and the view methods (`views.*`, `gpui.*`,
//! `pick.*`).

use devtools_protocol::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

/// What a platform gives the server.
pub trait Host: Send + Sync + 'static {
	/// "iOS", "Android" (in errors)
	fn name(&self) -> &'static str;
	/// The BetterDiscord folder (`custom.css`, `themes/`).
	fn bd_dir(&self) -> Option<PathBuf>;
	/// Where the discovery file goes (each written; at least one must work).
	fn discovery_paths(&self) -> Vec<PathBuf>;
	/// The discovery file's mode (it holds the token: the owner's alone,
	/// unless something else has to read it).
	fn discovery_mode(&self) -> u32 {
		0o600
	}
	/// Phoenix's build, for the Runtime tab.
	fn phoenix_build(&self) -> Option<String> {
		None
	}
	/// The sheets changed on disk (a theme switched on or off): load them
	/// and style again.
	fn reload(&self);
	/// A platform method (`views.tree`, `gpui.tree`, …). None: not one.
	fn handle(&self, method: &str, params: &Value) -> Option<Result<Value, String>>;
	/// The last inspector went away (picking must end: it swallows touches).
	fn all_gone(&self) {}
}

static HOST: OnceLock<Box<dyn Host>> = OnceLock::new();
/// Authenticated clients, for events the runtime starts (picking)
static CLIENTS: Mutex<Vec<Arc<Mutex<TcpStream>>>> = Mutex::new(Vec::new());

/// Send an event to every connected inspector.
pub fn broadcast(event: &str, data: Value) {
	let msg = ServerMsg::Event { event: event.into(), data };
	if let Ok(mut c) = CLIENTS.lock() {
		c.retain(|w| send(w, &msg).is_ok());
	}
}

/// Start the server (once). Returns where it listens.
pub fn start(host: impl Host) -> Result<String, String> {
	if HOST.set(Box::new(host)).is_err() {
		return Err("already started".into());
	}
	let r = start_inner();
	match &r {
		Ok(at) => betterdiscord::status::set("inspector", true, at.clone()),
		Err(e) => betterdiscord::status::set("inspector", false, e.clone()),
	}
	r
}

fn host() -> &'static dyn Host {
	HOST.get().map(|h| &**h).expect("inspector host")
}

fn token() -> String {
	use std::io::Read;
	let mut b = [0u8; 16];
	let _ = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b));
	b.iter().map(|x| format!("{x:02x}")).collect()
}

fn start_inner() -> Result<String, String> {
	let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
	let port = listener.local_addr().map_err(|e| e.to_string())?.port();
	let token = token();
	let disc = Discovery {
		port,
		token: token.clone(),
		pid: std::process::id(),
		protocol: PROTOCOL_VERSION,
	};
	let body = serde_json::to_vec_pretty(&disc).map_err(|e| e.to_string())?;
	let mut wrote = vec![];
	for path in host().discovery_paths() {
		use std::os::unix::fs::OpenOptionsExt;
		if let Some(d) = path.parent() {
			let _ = std::fs::create_dir_all(d);
		}
		let ok = std::fs::OpenOptions::new()
			.write(true)
			.create(true)
			.truncate(true)
			.mode(host().discovery_mode())
			.open(&path)
			.and_then(|mut f| f.write_all(&body))
			// (the mode is only taken when the file is made: one left from
			// before keeps its own)
			.and_then(|_| {
				use std::os::unix::fs::PermissionsExt;
				std::fs::set_permissions(&path, std::fs::Permissions::from_mode(host().discovery_mode()))
			})
			.is_ok();
		if ok {
			wrote.push(path.display().to_string());
		}
	}
	if wrote.is_empty() {
		return Err("couldn't write a discovery file".into());
	}
	tracing::info!(target: "bd::inspector", port, discovery = ?wrote, "inspector server listening");
	let started = Instant::now();
	std::thread::Builder::new()
		.name("bd-inspector".into())
		.spawn(move || {
			for conn in listener.incoming().flatten() {
				let token = token.clone();
				let _ = std::thread::Builder::new().name("bd-inspector-conn".into()).spawn(move || {
					if let Err(e) = serve(conn, &token, started) {
						tracing::debug!(target: "bd::inspector", "connection closed: {e}");
					}
				});
			}
		})
		.map_err(|e| e.to_string())?;
	Ok(format!("127.0.0.1:{port}"))
}

fn send(w: &Arc<Mutex<TcpStream>>, msg: &ServerMsg) -> std::io::Result<()> {
	let mut line = serde_json::to_vec(msg).unwrap_or_default();
	line.push(b'\n');
	w.lock().map_err(|_| std::io::Error::other("poisoned"))?.write_all(&line)
}

/// When an inspector goes away (quit, or switched to another app): it no
/// longer gets events; with none left, the host hears of it.
struct Gone(Arc<Mutex<TcpStream>>);

impl Drop for Gone {
	fn drop(&mut self) {
		let none_left = CLIENTS.lock().map(|mut c| {
			c.retain(|w| !Arc::ptr_eq(w, &self.0));
			c.is_empty()
		});
		if none_left.unwrap_or(false) {
			host().all_gone();
		}
	}
}

fn serve(conn: TcpStream, token: &str, started: Instant) -> std::io::Result<()> {
	let writer = Arc::new(Mutex::new(conn.try_clone()?));
	let _gone = Gone(writer.clone());
	let mut authed = false;
	for line in BufReader::new(conn).lines() {
		let line = line?;
		let req: Request = match serde_json::from_str(&line) {
			Ok(r) => r,
			Err(e) => {
				send(
					&writer,
					&ServerMsg::Response {
						id: 0,
						result: None,
						error: Some(format!("bad request: {e}")),
					},
				)?;
				continue;
			}
		};
		let result = if !authed {
			if req.method == "hello" && req.params.get("token").and_then(Value::as_str) == Some(token) {
				authed = true;
				if let Ok(mut c) = CLIENTS.lock() {
					c.push(writer.clone());
				}
				tracing::info!(target: "bd::inspector", "inspector connected");
				Ok(json!({ "protocol": PROTOCOL_VERSION, "pid": std::process::id() }))
			} else {
				send(
					&writer,
					&ServerMsg::Response {
						id: req.id,
						result: None,
						error: Some("unauthorized".into()),
					},
				)?;
				return Ok(());
			}
		} else {
			handle(&req, &writer, started)
		};
		let msg = match result {
			Ok(v) => ServerMsg::Response {
				id: req.id,
				result: Some(v),
				error: None,
			},
			Err(e) => ServerMsg::Response {
				id: req.id,
				result: None,
				error: Some(e),
			},
		};
		send(&writer, &msg)?;
	}
	Ok(())
}

pub fn json_of<T: serde::Serialize>(v: &T) -> Value {
	serde_json::to_value(v).unwrap_or_default()
}

fn addons_list() -> AddonsList {
	let dir = host().bd_dir().map(|d| d.join("themes"));
	let themes = dir
		.as_deref()
		.map(betterdiscord::themes::scan)
		.unwrap_or_default()
		.into_iter()
		.map(|t| ThemeEntry {
			errors: if t.enabled { crate::sheets::sheet_errors(&t.file) } else { vec![] },
			file: t.file,
			name: t.meta.name,
			version: t.meta.version,
			author: t.meta.author,
			description: t.meta.description,
			enabled: t.enabled,
		})
		.collect();
	AddonsList {
		plugins: vec![],
		themes,
		themes_dir: dir.map(|d| d.display().to_string()).unwrap_or_default(),
	}
}

fn log_line(c: betterdiscord::log::Captured) -> LogLine {
	LogLine {
		ts_ms: c.ts_ms,
		level: c.level,
		target: c.target,
		message: c.message,
	}
}

fn handle(req: &Request, writer: &Arc<Mutex<TcpStream>>, started: Instant) -> Result<Value, String> {
	let h = host();
	if let Some(r) = h.handle(&req.method, &req.params) {
		return r;
	}
	match req.method.as_str() {
		"runtime.info" => Ok(json_of(&RuntimeInfo {
			version: betterdiscord::VERSION.into(),
			pid: std::process::id(),
			phoenix_build: h.phoenix_build(),
			exe: std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default(),
			uptime_ms: started.elapsed().as_millis() as u64,
			frames: 0,
			hooks: betterdiscord::status::all()
				.into_iter()
				.map(|(name, s)| HookStatus {
					name,
					ok: s.ok,
					detail: s.detail,
				})
				.collect(),
		})),
		"css.set" => {
			let css = req.params.get("css").and_then(Value::as_str).unwrap_or_default();
			tracing::info!(target: "bd::inspector", bytes = css.len(), "css.set");
			let errors = crate::sheets::set_custom(h.bd_dir().as_deref(), css);
			h.reload();
			Ok(json!({ "errors": errors }))
		}
		"plugins.list" => Ok(json!([])),
		"addons.list" => Ok(json_of(&addons_list())),
		"addons.set" => {
			let kind = req.params.get("kind").and_then(Value::as_str).unwrap_or_default();
			let id = req.params.get("id").and_then(Value::as_str).unwrap_or_default();
			let on = req.params.get("enabled").and_then(Value::as_bool).ok_or("enabled: bool required")?;
			match kind {
				"theme" => {
					let dir = h.bd_dir().ok_or("no themes folder")?;
					betterdiscord::themes::set_enabled(&dir.join("themes"), id, on)?;
					crate::sheets::reload_now(&dir);
					h.reload();
				}
				"plugin" => return Err(format!("no plugins on {} yet", h.name())),
				_ => return Err(format!("unknown addon kind {kind:?}")),
			}
			Ok(json_of(&addons_list()))
		}
		"logs.recent" => Ok(json_of(&betterdiscord::log::recent().into_iter().map(log_line).collect::<Vec<_>>())),
		"logs.subscribe" => {
			let rx = betterdiscord::log::subscribe();
			let w = writer.clone();
			std::thread::spawn(move || {
				for c in rx {
					let ev = ServerMsg::Event {
						event: "log".into(),
						data: serde_json::to_value(log_line(c)).unwrap_or_default(),
					};
					if send(&w, &ev).is_err() {
						break;
					}
				}
			});
			Ok(Value::Null)
		}
		m => Err(format!("{m:?} isn't available on {}", h.name())),
	}
}

/// The rules that matched a node, as the inspector shows them.
pub fn matched_rules<N: bd_css::StyleNode>(e: &bd_css::StyleEngine, node: N, media: &bd_css::MediaContext) -> Vec<Value> {
	e.matched_rules_in(node, media)
		.into_iter()
		.map(|r| {
			json!({
				"selector": r.selector,
				"sheet": r.sheet,
				"specificity": [r.specificity.0, r.specificity.1, r.specificity.2],
				"decls": r.decls.iter().map(|d| format!("{}: {}{}", d.name, d.value, if d.important { " !important" } else { "" })).collect::<Vec<_>>(),
			})
		})
		.collect()
}

/// `navigation.server:8642` → name and index.
pub fn id_part(id: &str) -> GpuiIdPart {
	match id.rsplit_once(':') {
		Some((name, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => GpuiIdPart {
			name: Some(name.into()),
			index: n.parse().ok(),
			other: None,
		},
		_ => GpuiIdPart {
			name: Some(id.into()),
			..Default::default()
		},
	}
}
