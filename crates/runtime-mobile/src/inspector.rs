//! Inspector server on iOS: the same newline-delimited JSON over 127.0.0.1
//! as desktop's (see `crates/devtools-protocol`). On in the Simulator
//! (`BD_INSPECTOR=0` turns it off), elsewhere with `BD_INSPECTOR=1`.
//! Phoenix's host views stand in for GPUI's elements (`gpui.tree`,
//! `gpui.style`, `gpui.highlight`).
//!
//! Where the inspector finds it: the discovery file in the app's own
//! `Library/Application Support/BetterDiscord Phoenix/inspector.json`, and
//! in the Simulator (which shares the Mac's network) also in the Mac's:
//! `~/Library/Application Support/BetterDiscord Phoenix/inspector-ios.json`
//! (`bd inspect` picks it when that app is the one running).

use crate::theme;
use betterdiscord::apple::objc;
use devtools_protocol::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Once};
use std::time::Instant;

static START: Once = Once::new();
/// Authenticated clients, for events the runtime starts (picking)
static CLIENTS: Mutex<Vec<Arc<Mutex<TcpStream>>>> = Mutex::new(Vec::new());

/// Send an event to every connected inspector.
pub fn broadcast(event: &str, data: Value) {
	let msg = ServerMsg::Event { event: event.into(), data };
	if let Ok(mut c) = CLIENTS.lock() {
		c.retain(|w| send(w, &msg).is_ok());
	}
}

pub fn start() {
	START.call_once(|| {
		// (on in the Simulator: its server is on this Mac's 127.0.0.1, behind
		// a token, like a dev build's on desktop)
		let on = match std::env::var("BD_INSPECTOR").ok().as_deref() {
			Some("1") => true,
			Some(_) => false,
			None => cfg!(target_abi = "sim"),
		};
		if !on {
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

/// Where the discovery file goes (the app's own; the Mac's in the Simulator).
fn discovery_paths() -> Vec<PathBuf> {
	let mut v = vec![];
	if let Some(p) = default_discovery_path() {
		v.push(p);
	}
	if let Some(h) = std::env::var_os("SIMULATOR_HOST_HOME") {
		v.push(PathBuf::from(h).join("Library/Application Support/BetterDiscord Phoenix/inspector-ios.json"));
	}
	v
}

fn start_inner() -> Result<(), String> {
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
	for path in discovery_paths() {
		use std::os::unix::fs::OpenOptionsExt;
		if let Some(d) = path.parent() {
			let _ = std::fs::create_dir_all(d);
		}
		let ok = std::fs::OpenOptions::new()
			.write(true)
			.create(true)
			.truncate(true)
			.mode(0o600)
			.open(&path)
			.and_then(|mut f| f.write_all(&body))
			.is_ok();
		if ok {
			wrote.push(path.display().to_string());
		}
	}
	if wrote.is_empty() {
		return Err("couldn't write a discovery file".into());
	}
	betterdiscord::status::set("inspector", true, format!("127.0.0.1:{port}"));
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
	Ok(())
}

fn send(w: &Arc<Mutex<TcpStream>>, msg: &ServerMsg) -> std::io::Result<()> {
	let mut line = serde_json::to_vec(msg).unwrap_or_default();
	line.push(b'\n');
	w.lock().map_err(|_| std::io::Error::other("poisoned"))?.write_all(&line)
}

/// When an inspector goes away (quit, or switched to another app): it no
/// longer gets events, and with none left, picking ends (it would go on
/// swallowing touches).
struct Gone(Arc<Mutex<TcpStream>>);

impl Drop for Gone {
	fn drop(&mut self) {
		let none_left = CLIENTS.lock().map(|mut c| {
			c.retain(|w| !Arc::ptr_eq(w, &self.0));
			c.is_empty()
		});
		if none_left.unwrap_or(false) && theme::inspect::picking() {
			objc::on_main(|| theme::inspect::pick_stop(false));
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

fn json_of<T: serde::Serialize>(v: &T) -> Value {
	serde_json::to_value(v).unwrap_or_default()
}

fn addons_list() -> AddonsList {
	let dir = theme::bd_dir().map(|d| d.join("themes"));
	let themes = dir
		.as_deref()
		.map(betterdiscord::themes::scan)
		.unwrap_or_default()
		.into_iter()
		.map(|t| ThemeEntry {
			errors: if t.enabled { theme::sheet_errors(&t.file) } else { vec![] },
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

/// Phoenix's build: the framework's bundle version.
fn phoenix_build() -> Option<String> {
	let exe = std::env::current_exe().ok()?;
	let plist = exe.parent()?.join("Frameworks/PhoenixFatClient.framework/Info.plist");
	let b = std::fs::read(plist).ok()?;
	// (a binary plist: the version string follows its key; good enough to
	// show, not to parse)
	let s = String::from_utf8_lossy(&b);
	let at = s.find("CFBundleVersion")?;
	let rest = &s[at + "CFBundleVersion".len()..];
	let v: String = rest
		.chars()
		.skip_while(|c| !c.is_ascii_digit())
		.take_while(|c| c.is_ascii_digit() || *c == '.')
		.collect();
	(!v.is_empty()).then_some(v)
}

fn handle(req: &Request, writer: &Arc<Mutex<TcpStream>>, started: Instant) -> Result<Value, String> {
	let key = |name: &str| req.params.get(name).and_then(Value::as_u64);
	match req.method.as_str() {
		"runtime.info" => Ok(json_of(&RuntimeInfo {
			version: betterdiscord::VERSION.into(),
			pid: std::process::id(),
			phoenix_build: phoenix_build(),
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
		"views.tree" => Ok(json_of(&objc::on_main(|| unsafe { theme::inspect::views() }))),
		"views.highlight" => {
			let id = key("id");
			objc::on_main(move || unsafe { theme::inspect::highlight(id, false) }).map(|_| Value::Null)
		}
		"gpui.tree" => Ok(json_of(&objc::on_main(|| unsafe { theme::inspect::wire() }))),
		"gpui.style" => {
			let k = key("key").unwrap_or(0);
			Ok(objc::on_main(move || unsafe { theme::inspect::style(k) }))
		}
		"gpui.highlight" => {
			let k = key("key");
			objc::on_main(move || unsafe { theme::inspect::highlight(k, true) }).map(|_| Value::Null)
		}
		"gpui.hit" => {
			let x = req.params.get("x").and_then(Value::as_f64).unwrap_or(0.0);
			let y = req.params.get("y").and_then(Value::as_f64).unwrap_or(0.0);
			Ok(objc::on_main(move || unsafe { theme::inspect::hit_json(x, y) }))
		}
		// (the node picker: touches pick a view instead of reaching Phoenix)
		"pick.start" => {
			objc::on_main(|| theme::inspect::pick_start());
			Ok(Value::Null)
		}
		"pick.stop" => {
			objc::on_main(|| theme::inspect::pick_stop(true));
			Ok(Value::Null)
		}
		"css.set" => {
			let css = req.params.get("css").and_then(Value::as_str).unwrap_or_default();
			tracing::info!(target: "bd::inspector", bytes = css.len(), "css.set");
			Ok(json!({ "errors": theme::set_custom(css) }))
		}
		"plugins.list" => Ok(json!([])),
		"addons.list" => Ok(json_of(&addons_list())),
		"addons.set" => {
			let kind = req.params.get("kind").and_then(Value::as_str).unwrap_or_default();
			let id = req.params.get("id").and_then(Value::as_str).unwrap_or_default();
			let on = req.params.get("enabled").and_then(Value::as_bool).ok_or("enabled: bool required")?;
			match kind {
				"theme" => {
					let dir = theme::bd_dir().ok_or("no themes folder")?.join("themes");
					betterdiscord::themes::set_enabled(&dir, id, on)?;
					theme::reload_now();
				}
				"plugin" => return Err("no plugins on iOS yet".into()),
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
		m => Err(format!("{m:?} isn't available on iOS")),
	}
}
