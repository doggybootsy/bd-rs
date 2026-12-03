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
				phoenix_build: phoenix_build(),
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
		"views.tree" => {
			#[cfg(target_os = "macos")]
			return Ok(json_of(&crate::macos::views::tree()));
			#[cfg(not(target_os = "macos"))]
			Err("views.tree not implemented on this platform".into())
		}
		"views.highlight" => {
			let id = req.params.get("id").and_then(Value::as_u64);
			#[cfg(target_os = "macos")]
			return crate::macos::views::highlight(id).map(|_| Value::Null);
			#[cfg(not(target_os = "macos"))]
			{
				let _ = id;
				Err("views.highlight not implemented on this platform".into())
			}
		}
		"plugins.list" => Ok(json_of(
			&crate::plugins::list()
				.into_iter()
				.map(|p| PluginEntry {
					id: p.id.to_string(),
					name: p.manifest.name,
					version: p.manifest.version,
					author: p.manifest.author,
					description: p.manifest.description,
					failed: p.failed,
				})
				.collect::<Vec<_>>(),
		)),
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
		"elements.tree" => {
			#[cfg(target_os = "macos")]
			return Ok(json_of(&crate::macos::elements::tree()));
			#[cfg(not(target_os = "macos"))]
			Err("elements.tree not implemented on this platform".into())
		}
		"gpui.tree" => {
			// (`full`: the next answer comes from a complete frame, no cached
			// views. Not on every refresh: a full frame redraws the whole
			// window, which stutters)
			#[cfg(target_os = "macos")]
			if req.params.get("full").and_then(Value::as_bool) == Some(true) {
				crate::macos::gpuitree::request_full_frame();
			}
			#[cfg(target_os = "macos")]
			return Ok(json_of(&crate::macos::gpuitree::wire()));
			#[cfg(not(target_os = "macos"))]
			Err("gpui.tree not implemented on this platform".into())
		}
		"elements.highlight" => {
			let id = req.params.get("id").and_then(Value::as_u64);
			#[cfg(target_os = "macos")]
			return crate::macos::elements::highlight(id).map(|_| Value::Null);
			#[cfg(not(target_os = "macos"))]
			{
				let _ = id;
				Err("elements.highlight not implemented on this platform".into())
			}
		}
		"css.set" => {
			let css = req.params.get("css").and_then(Value::as_str).unwrap_or_default();
			tracing::info!(target: "bd::inspector", bytes = css.len(), "css.set");
			#[cfg(target_os = "macos")]
			return Ok(serde_json::json!({ "errors": crate::macos::paint::set_sheet(css) }));
			#[cfg(not(target_os = "macos"))]
			{
				let _ = css;
				Err("css.set not implemented on this platform".into())
			}
		}
		"gpui.hit" => {
			let x = req.params.get("x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
			let y = req.params.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
			#[cfg(target_os = "macos")]
			return Ok(crate::macos::gpuitree::hit_json(x, y));
			#[cfg(not(target_os = "macos"))]
			{
				let _ = (x, y);
				Err("gpui.hit not implemented on this platform".into())
			}
		}
		"gpui.style" => {
			let key = req.params.get("key").and_then(Value::as_u64).unwrap_or(0);
			#[cfg(target_os = "macos")]
			return Ok(crate::macos::gpuitree::style_json(key));
			#[cfg(not(target_os = "macos"))]
			{
				let _ = key;
				Err("gpui.style not implemented on this platform".into())
			}
		}
		"gpui.records" => {
			#[cfg(target_os = "macos")]
			return Ok(crate::macos::gpuitree::records_json());
			#[cfg(not(target_os = "macos"))]
			Err("gpui.records not implemented on this platform".into())
		}
		"gpui.highlight" => {
			let key = req.params.get("key").and_then(Value::as_u64);
			#[cfg(target_os = "macos")]
			return crate::macos::elements::gpui_highlight(key).map(|_| Value::Null);
			#[cfg(not(target_os = "macos"))]
			{
				let _ = key;
				Err("gpui.highlight not implemented on this platform".into())
			}
		}
		"pick.start" => {
			#[cfg(target_os = "macos")]
			crate::macos::elements::pick_start();
			Ok(Value::Null)
		}
		"pick.stop" => {
			#[cfg(target_os = "macos")]
			crate::macos::elements::pick_stop(true);
			Ok(Value::Null)
		}
		m => Err(format!("unknown method {m:?}")),
	}
}

fn phoenix_build() -> Option<String> {
	// <App>.app/Contents/MacOS/<exe> -> Contents/Info.plist "BDPhoenixBuild"/"CFBundleVersion"
	let exe = std::env::current_exe().ok()?;
	let plist = std::fs::read_to_string(exe.parent()?.parent()?.join("Info.plist")).ok()?;
	let i = plist.find("<key>CFBundleVersion</key>")?;
	let rest = &plist[i..];
	let s = rest.find("<string>")? + 8;
	let e = rest[s..].find("</string>")?;
	Some(rest[s..s + e].to_owned())
}
