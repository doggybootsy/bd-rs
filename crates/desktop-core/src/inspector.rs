//! Inspector server: newline-delimited JSON over 127.0.0.1 (see
//! `crates/devtools-protocol`). Enabled with `BD_INSPECTOR=1`.

use devtools_protocol::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, Once};
use std::time::Instant;

static START: Once = Once::new();
/// Authenticated client writers, for server-initiated events.
static CLIENTS: Mutex<Vec<Arc<Mutex<TcpStream>>>> = Mutex::new(Vec::new());

/// Send an event to every connected (authenticated) inspector.
pub fn broadcast(event: &str, data: Value) {
	let msg = ServerMsg::Event { event: event.into(), data };
	let mut clients = CLIENTS.lock().unwrap();
	clients.retain(|w| send(w, &msg).is_ok());
}

pub fn start() {
	START.call_once(|| {
		if std::env::var("BD_INSPECTOR").ok().as_deref() != Some("1") {
			return;
		}
		if let Err(e) = start_inner() {
			betterdiscord::status::set("inspector", false, e.clone());
			tracing::warn!(target: "bd::inspector", "inspector server not started: {e}");
		}
	});
}

fn token() -> String {
	use std::io::Read;
	let mut b = [0u8; 16];
	let _ = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b));
	b.iter().map(|x| format!("{x:02x}")).collect()
}

fn start_inner() -> Result<(), String> {
	let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
	let port = listener.local_addr().map_err(|e| e.to_string())?.port();
	let token = token();
	let path = default_discovery_path().ok_or("no discovery path")?;
	let disc = Discovery {
		port,
		token: token.clone(),
		pid: std::process::id(),
		protocol: PROTOCOL_VERSION,
	};
	{
		use std::os::unix::fs::OpenOptionsExt;
		if let Some(d) = path.parent() {
			let _ = std::fs::create_dir_all(d);
		}
		let mut f = std::fs::OpenOptions::new()
			.write(true)
			.create(true)
			.truncate(true)
			.mode(0o600)
			.open(&path)
			.map_err(|e| e.to_string())?;
		f.write_all(&serde_json::to_vec_pretty(&disc).unwrap()).map_err(|e| e.to_string())?;
	}
	betterdiscord::status::set("inspector", true, format!("127.0.0.1:{port}"));
	tracing::info!(target: "bd::inspector", port, discovery = %path.display(), "inspector server listening");
	let started = Instant::now();
	std::thread::Builder::new()
		.name("bd-inspector".into())
		.spawn(move || {
			for conn in listener.incoming().flatten() {
				let token = token.clone();
				let _ = std::thread::Builder::new().name("bd-inspector-conn".into()).spawn(move || {
					let peer = conn.peer_addr().ok();
					if let Err(e) = serve(conn, &token, started) {
						tracing::debug!(target: "bd::inspector", ?peer, "connection closed: {e}");
					}
				});
			}
		})
		.map_err(|e| e.to_string())?;
	Ok(())
}

fn send(w: &Arc<Mutex<TcpStream>>, msg: &ServerMsg) -> std::io::Result<()> {
	let mut line = serde_json::to_vec(msg).unwrap();
	line.push(b'\n');
	w.lock().unwrap().write_all(&line)
}

fn serve(conn: TcpStream, token: &str, started: Instant) -> std::io::Result<()> {
	let writer = Arc::new(Mutex::new(conn.try_clone()?));
	let reader = BufReader::new(conn);
	let mut authed = false;
	for line in reader.lines() {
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
				CLIENTS.lock().unwrap().push(writer.clone());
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

/// Serialize to a JSON value (protocol types always serialize).
fn plugin_entries() -> Vec<PluginEntry> {
	crate::plugins::list()
		.into_iter()
		.map(|p| PluginEntry {
			id: p.id.to_string(),
			name: p.manifest.name,
			version: p.manifest.version,
			author: p.manifest.author,
			description: p.manifest.description,
			failed: p.failed,
			enabled: p.enabled,
		})
		.collect()
}

fn themes_dir() -> Option<std::path::PathBuf> {
	crate::paint::themes_dir()
}

pub(crate) fn addons_list() -> AddonsList {
	let dir = themes_dir();
	let themes = dir
		.as_deref()
		.map(betterdiscord::themes::scan)
		.unwrap_or_default()
		.into_iter()
		.map(|t| ThemeEntry {
			errors: if t.enabled { crate::paint::theme_errors(&t.file) } else { vec![] },
			file: t.file,
			name: t.meta.name,
			version: t.meta.version,
			author: t.meta.author,
			description: t.meta.description,
			enabled: t.enabled,
		})
		.collect();
	AddonsList {
		plugins: plugin_entries(),
		themes,
		themes_dir: dir.map(|d| d.display().to_string()).unwrap_or_default(),
	}
}

/// Switch a theme on or off and restyle with it.
pub(crate) fn set_theme_enabled(file: &str, on: bool) -> Result<(), String> {
	let dir = themes_dir().ok_or("no themes folder")?;
	betterdiscord::themes::set_enabled(&dir, file, on)?;
	crate::paint::reload_themes();
	Ok(())
}

fn json_of<T: serde::Serialize>(v: &T) -> Value {
	serde_json::to_value(v).unwrap_or_default()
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
	match req.method.as_str() {
		"runtime.info" => {
			let info = RuntimeInfo {
				version: betterdiscord::VERSION.into(),
				pid: std::process::id(),
				phoenix_build: crate::platform::get().phoenix_build(),
				exe: std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default(),
				uptime_ms: started.elapsed().as_millis() as u64,
				frames: crate::frames(),
				hooks: betterdiscord::status::all()
					.into_iter()
					.map(|(name, s)| HookStatus {
						name,
						ok: s.ok,
						detail: s.detail,
					})
					.collect(),
			};
			Ok(json_of(&info))
		}
		"plugins.list" => Ok(json_of(&plugin_entries())),
		"addons.list" => Ok(json_of(&addons_list())),
		"addons.set" => {
			let kind = req.params.get("kind").and_then(Value::as_str).unwrap_or_default();
			let id = req.params.get("id").and_then(Value::as_str).unwrap_or_default();
			let on = req.params.get("enabled").and_then(Value::as_bool).ok_or("enabled: bool required")?;
			match kind {
				"plugin" => crate::plugins::set_enabled(id, on)?,
				"theme" => set_theme_enabled(id, on)?,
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
						data: serde_json::to_value(log_line(c)).unwrap(),
					};
					if send(&w, &ev).is_err() {
						break; // client gone; dropping rx unsubscribes
					}
				}
			});
			Ok(Value::Null)
		}
		"gpui.tree" => {
			// (`full`: the next answer comes from a complete frame, no cached
			// views. Not on every refresh: a full frame redraws the whole
			// window, which stutters)
			if req.params.get("full").and_then(Value::as_bool) == Some(true) {
				crate::gpuitree::request_full_frame();
			}
			Ok(json_of(&crate::gpuitree::wire()))
		}
		"css.set" => {
			let css = req.params.get("css").and_then(Value::as_str).unwrap_or_default();
			tracing::info!(target: "bd::inspector", bytes = css.len(), "css.set");
			Ok(serde_json::json!({ "errors": crate::paint::set_sheet(css) }))
		}
		// (paint diagnostics while running: `{"on": true, "rect": [x, y, w, h]}`,
		// read back in runtime.info's css.* entries)
		"css.trace" => {
			let on = req.params.get("on").and_then(Value::as_bool).unwrap_or(true);
			let rect = req.params.get("rect").and_then(Value::as_array).and_then(|a| {
				let v: Vec<f32> = a.iter().filter_map(Value::as_f64).map(|x| x as f32).collect();
				(v.len() == 4).then(|| [v[0], v[1], v[2], v[3]])
			});
			crate::paint::set_trace(on, rect);
			Ok(Value::Null)
		}
		"gpui.hit" => {
			let x = req.params.get("x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
			let y = req.params.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
			Ok(crate::gpuitree::hit_json(x, y))
		}
		"gpui.style" => {
			let key = req.params.get("key").and_then(Value::as_u64).unwrap_or(0);
			Ok(crate::gpuitree::style_json(key))
		}
		"gpui.records" => Ok(crate::gpuitree::records_json()),
		// (synthetic input: a newline typed would send what's typed. Every
		// platform's `input.*` refuses that too; this holds even if one forgot)
		"input.text"
			if req.params.get("text").and_then(Value::as_str).is_some_and(|t| t.contains(['\n', '\r']))
				&& req.params.get("allow_send").and_then(Value::as_bool) != Some(true) =>
		{
			Err("a newline would send what's typed: pass allow_send: true".into())
		}
		// (the rest is the platform's: native views, the accessibility tree,
		// input, windows, the element picker)
		m => crate::platform::get()
			.inspector(m, &req.params)
			.unwrap_or_else(|| Err(format!("unknown method {m:?}"))),
	}
}
