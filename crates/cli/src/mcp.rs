//! `bd mcp`: an MCP server (stdio, JSON-RPC 2.0, one message per line) that
//! drives a running BetterDiscord through its inspector: screenshots of its
//! window, synthetic input, the GPUI tree, styles, stylesheets and addons.
//!
//! Input goes to BD's window directly (the runtime's `input.*`), never
//! through the Mac's own pointer or keyboard. Launched with
//! `BD_BACKGROUND=ghost`, BD's windows sit on a display of their own, so
//! an agent can work it while someone else uses the Mac.
//!
//! Input is off unless `--allow-input` is given: the account BD runs is a
//! real one. Even then, Return (what sends a message) is refused unless
//! `--allow-send` is given too.

use anyhow::{Context, Result, bail};
use base64::Engine;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::time::Duration;

pub struct Options {
	pub allow_input: bool,
	pub allow_send: bool,
}

/// The connection to the runtime's inspector (made again when BD restarts).
struct Inspector {
	conn: Option<(BufReader<TcpStream>, TcpStream)>,
	next: u64,
}

impl Inspector {
	fn connect() -> Result<(BufReader<TcpStream>, TcpStream)> {
		let path = devtools_protocol::default_discovery_path().context("no discovery path")?;
		let d: devtools_protocol::Discovery =
			serde_json::from_slice(&std::fs::read(&path).with_context(|| format!("BetterDiscord isn't running ({} missing)", path.display()))?)?;
		let s = TcpStream::connect(("127.0.0.1", d.port)).context("BetterDiscord isn't running (its inspector refused the connection)")?;
		s.set_read_timeout(Some(Duration::from_secs(60)))?;
		let mut c = (BufReader::new(s.try_clone()?), s);
		Self::request_on(&mut c, 0, "hello", json!({ "token": d.token }))?;
		Ok(c)
	}

	fn request_on(c: &mut (BufReader<TcpStream>, TcpStream), id: u64, method: &str, params: Value) -> Result<Value> {
		writeln!(c.1, "{}", json!({ "id": id, "method": method, "params": params }))?;
		loop {
			let mut line = String::new();
			if c.0.read_line(&mut line)? == 0 {
				bail!("BetterDiscord closed the connection");
			}
			let msg: Value = serde_json::from_str(&line)?;
			if msg.get("id").and_then(Value::as_u64) != Some(id) {
				continue; // (events)
			}
			if let Some(e) = msg.get("error") {
				bail!("{}", e.as_str().map(str::to_owned).unwrap_or_else(|| e.to_string()));
			}
			return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
		}
	}

	fn call(&mut self, method: &str, params: Value) -> Result<Value> {
		for attempt in 0..2 {
			if self.conn.is_none() {
				self.conn = Some(Self::connect()?);
			}
			self.next += 1;
			let id = self.next;
			match Self::request_on(self.conn.as_mut().unwrap(), id, method, params.clone()) {
				Ok(v) => return Ok(v),
				// (a broken connection: BD restarted; once more on a new one)
				Err(e) if attempt == 0 && e.downcast_ref::<std::io::Error>().is_some() => self.conn = None,
				Err(e) if attempt == 0 && e.to_string().contains("closed the connection") => self.conn = None,
				Err(e) => return Err(e),
			}
		}
		unreachable!()
	}
}

fn tool(name: &str, description: &str, schema: Value) -> Value {
	json!({ "name": name, "description": description, "inputSchema": schema })
}

fn obj(props: Value, required: &[&str]) -> Value {
	json!({ "type": "object", "properties": props, "required": required })
}

fn tools(o: &Options) -> Vec<Value> {
	let window = json!({ "type": "integer", "description": "Window index from bd_windows (default: the main window)" });
	let num = |d: &str| json!({ "type": "number", "description": d });
	let mods = json!({ "type": "array", "items": { "type": "string", "enum": ["shift", "ctrl", "alt", "cmd"] } });
	let mut t = vec![
		tool(
			"bd_status",
			"BetterDiscord's runtime: version, Phoenix build, uptime, and any hooks that failed.",
			obj(json!({}), &[]),
		),
		tool(
			"bd_windows",
			"BetterDiscord's windows: index, size, whether they're drawn (not while the Mac is locked), and which one input and screenshots go to by default.",
			obj(json!({}), &[]),
		),
		tool(
			"bd_screenshot",
			"A PNG of a BetterDiscord window (or part of it). Coordinates are window points from its top-left corner, the same ones input and the GPUI tree use.",
			obj(
				json!({
					"window": window,
					"x": num("Left of the region to capture (points)"),
					"y": num("Top of the region (points)"),
					"width": num("Region width (points)"),
					"height": num("Region height (points)"),
					"max_size": { "type": "integer", "description": "Scale down so neither side is over this many pixels (default 1600)" },
				}),
				&[],
			),
		),
		tool(
			"bd_hit",
			"What's under a window point: the GPUI elements there, innermost first (ids, views, keys).",
			obj(json!({ "x": num("Window x (points)"), "y": num("Window y (points)") }), &["x", "y"]),
		),
		tool(
			"bd_tree",
			"Phoenix's GPUI element tree as BD's CSS engine sees it (ids, classes, bounds, keys). Large: prefer bd_hit for one spot.",
			obj(
				json!({ "full": { "type": "boolean", "description": "Rebuild from a full frame first (no cached views)" }, "max_chars": { "type": "integer", "description": "Truncate the JSON (default 200000)" } }),
				&[],
			),
		),
		tool(
			"bd_style",
			"Phoenix's own style of the element with this key (from bd_tree / bd_hit), before BD's CSS.",
			obj(json!({ "key": { "type": "integer" } }), &["key"]),
		),
		tool(
			"bd_css_set",
			"Replace the live custom stylesheet (not saved; themes are separate). Returns parse errors.",
			obj(json!({ "css": { "type": "string" } }), &["css"]),
		),
		tool("bd_addons", "Installed themes and plugins, and whether each is on.", obj(json!({}), &[])),
		tool(
			"bd_addon_set",
			"Switch a theme (by file name) or plugin (by id) on or off. Applies now and is kept.",
			obj(
				json!({ "kind": { "type": "string", "enum": ["theme", "plugin"] }, "id": { "type": "string" }, "enabled": { "type": "boolean" } }),
				&["kind", "id", "enabled"],
			),
		),
		tool(
			"bd_logs",
			"Recent runtime log lines.",
			obj(
				json!({ "max": { "type": "integer", "description": "At most this many, newest last (default 100)" } }),
				&[],
			),
		),
	];
	if o.allow_input {
		let settle = json!({ "type": "integer", "description": "Wait this long after (ms, default 150) so a screenshot shows the result" });
		t.extend([
			tool(
				"bd_move",
				"Move the pointer over a window point (hover). The Mac's own pointer doesn't move.",
				obj(json!({ "x": num("Window x (points)"), "y": num("Window y (points)"), "window": window, "modifiers": mods, "settle_ms": settle }), &["x", "y"]),
			),
			tool(
				"bd_click",
				"Click at a window point. Real account: clicks act for real (messages, calls, purchases) — look first.",
				obj(
					json!({
						"x": num("Window x (points)"), "y": num("Window y (points)"), "window": window,
						"button": { "type": "string", "enum": ["left", "right", "middle"] },
						"count": { "type": "integer", "description": "2 for a double click" },
						"modifiers": mods, "settle_ms": settle,
					}),
					&["x", "y"],
				),
			),
			tool(
				"bd_drag",
				"Press at one point, move to another, release.",
				obj(json!({ "x": num("Start x"), "y": num("Start y"), "to_x": num("End x"), "to_y": num("End y"), "window": window, "settle_ms": settle }), &["x", "y", "to_x", "to_y"]),
			),
			tool(
				"bd_scroll",
				"Scroll at a window point, in points (negative dy scrolls down).",
				obj(json!({ "x": num("Window x"), "y": num("Window y"), "dx": num("Horizontal"), "dy": num("Vertical (negative: down)"), "window": window, "settle_ms": settle }), &["x", "y"]),
			),
			tool(
				"bd_key",
				"Press a key: a name (Escape, Tab, Backspace, Up, Down, Left, Right, Home, End, PageUp, PageDown, Space, Return) or one character, with modifiers.",
				obj(json!({ "key": { "type": "string" }, "modifiers": mods, "window": window, "settle_ms": settle }), &["key"]),
			),
			tool(
				"bd_type",
				"Type text into whatever has focus. No newlines (they would send).",
				obj(json!({ "text": { "type": "string" }, "window": window, "settle_ms": settle }), &["text"]),
			),
		]);
	}
	t
}

fn text(s: impl Into<String>) -> Value {
	json!({ "type": "text", "text": s.into() })
}

fn pretty(v: &Value) -> Value {
	text(serde_json::to_string_pretty(v).unwrap_or_default())
}

/// The window number to capture: `window` from `window.list`, else the
/// default one.
fn window_of(list: &Value, index: Option<u64>) -> Result<Value> {
	let ws = list.as_array().context("window.list: not a list")?;
	let w = match index {
		Some(i) => ws.iter().find(|w| w["index"].as_u64() == Some(i)),
		None => ws.iter().find(|w| w["default"].as_bool() == Some(true)),
	};
	w.cloned().context("no such window")
}

fn screenshot(ins: &mut Inspector, a: &Value) -> Result<Vec<Value>> {
	ins.call("display.wake", json!({}))?;
	let w = window_of(&ins.call("window.list", json!({}))?, a["window"].as_u64())?;
	if w["visible"].as_bool() == Some(false) {
		bail!("BetterDiscord's window isn't drawn right now: the Mac is locked or its displays are asleep");
	}
	let n = w["number"].as_i64().context("no window number")?;
	let dir = std::env::temp_dir().join(format!("bd-mcp-{}", std::process::id()));
	std::fs::create_dir_all(&dir)?;
	let png = dir.join("shot.png");
	let _ = std::fs::remove_file(&png);
	let out = std::process::Command::new("/usr/sbin/screencapture")
		.args(["-x", "-o", "-t", "png", &format!("-l{n}")])
		.arg(&png)
		.output()?;
	if !png.exists() {
		bail!("screencapture failed: {}", String::from_utf8_lossy(&out.stderr).trim());
	}
	let dims = |p: &std::path::Path| -> Result<(f64, f64)> {
		let o = std::process::Command::new("/usr/bin/sips")
			.args(["-g", "pixelWidth", "-g", "pixelHeight"])
			.arg(p)
			.output()?;
		let s = String::from_utf8_lossy(&o.stdout);
		let get = |k: &str| s.lines().find_map(|l| l.trim().strip_prefix(k)?.trim().parse::<f64>().ok());
		Ok((get("pixelWidth:").context("no width")?, get("pixelHeight:").context("no height")?))
	};
	let (pw, ph) = dims(&png)?;
	let scale = pw / w["width"].as_f64().unwrap_or(pw).max(1.0);
	let mut desc = format!("window {} ({}x{} points)", w["index"], w["width"], w["height"]);
	// (a region: cropped in pixels)
	if let (Some(x), Some(y)) = (a["x"].as_f64(), a["y"].as_f64()) {
		let rw = a["width"].as_f64().unwrap_or(pw / scale - x);
		let rh = a["height"].as_f64().unwrap_or(ph / scale - y);
		let (cx, cy, cw, ch) = ((x * scale).max(0.0), (y * scale).max(0.0), (rw * scale).min(pw), (rh * scale).min(ph));
		std::process::Command::new("/usr/bin/sips")
			.args([
				"-c",
				&format!("{}", ch.round()),
				&format!("{}", cw.round()),
				"--cropOffset",
				&format!("{}", cy.round()),
				&format!("{}", cx.round()),
			])
			.arg(&png)
			.output()?;
		desc += &format!(", region x {x} y {y} {rw}x{rh}");
	}
	let max = a["max_size"].as_u64().unwrap_or(1600).max(64);
	let (w2, h2) = dims(&png)?;
	if w2.max(h2) > max as f64 {
		std::process::Command::new("/usr/bin/sips")
			.args(["-Z", &max.to_string()])
			.arg(&png)
			.output()?;
	}
	let (w3, _) = dims(&png)?;
	let per_point = w3 / (w2 / scale);
	desc += &format!("; 1 point = {per_point:.2} image pixels");
	let data = base64::engine::general_purpose::STANDARD.encode(std::fs::read(&png)?);
	Ok(vec![json!({ "type": "image", "data": data, "mimeType": "image/png" }), text(desc)])
}

fn settle(a: &Value) {
	std::thread::sleep(Duration::from_millis(a["settle_ms"].as_u64().unwrap_or(150).min(10_000)));
}

/// The input params for the runtime: the call's own, `allow_send` only if
/// sending is allowed.
fn input_params(o: &Options, a: &Value) -> Value {
	let mut p = a.clone();
	if let Some(m) = p.as_object_mut() {
		m.remove("settle_ms");
		m.insert("allow_send".into(), Value::Bool(o.allow_send));
	}
	p
}

fn call_tool(ins: &mut Inspector, o: &Options, name: &str, a: &Value) -> Result<Vec<Value>> {
	let input = |ins: &mut Inspector, method: &str, p: Value| -> Result<Vec<Value>> {
		if !o.allow_input {
			bail!("input is off: start `bd mcp --allow-input`");
		}
		ins.call(method, p)?;
		settle(a);
		Ok(vec![text("done")])
	};
	Ok(match name {
		"bd_status" => {
			let mut r = ins.call("runtime.info", json!({}))?;
			// (only the hooks that failed: the rest is noise here)
			if let Some(h) = r.get_mut("hooks").and_then(Value::as_array_mut) {
				h.retain(|h| h["ok"].as_bool() == Some(false));
			}
			vec![pretty(&r)]
		}
		"bd_windows" => vec![pretty(&ins.call("window.list", json!({}))?)],
		"bd_screenshot" => screenshot(ins, a)?,
		"bd_hit" => vec![pretty(&ins.call("gpui.hit", json!({ "x": a["x"], "y": a["y"] }))?)],
		"bd_tree" => {
			let r = ins.call("gpui.tree", json!({ "full": a["full"].as_bool().unwrap_or(false) }))?;
			let s = r.to_string();
			let max = a["max_chars"].as_u64().unwrap_or(200_000) as usize;
			if s.len() > max {
				let cut = (0..=max).rev().find(|&i| s.is_char_boundary(i)).unwrap_or(0);
				vec![text(format!("{}\n… truncated ({} of {} chars)", &s[..cut], cut, s.len()))]
			} else {
				vec![text(s)]
			}
		}
		"bd_style" => vec![pretty(&ins.call("gpui.style", json!({ "key": a["key"] }))?)],
		"bd_css_set" => vec![pretty(&ins.call("css.set", json!({ "css": a["css"] }))?)],
		"bd_addons" => vec![pretty(&ins.call("addons.list", json!({}))?)],
		"bd_addon_set" => vec![pretty(
			&ins.call("addons.set", json!({ "kind": a["kind"], "id": a["id"], "enabled": a["enabled"] }))?,
		)],
		"bd_logs" => {
			let r = ins.call("logs.recent", json!({}))?;
			let max = a["max"].as_u64().unwrap_or(100) as usize;
			let lines = r.as_array().cloned().unwrap_or_default();
			let start = lines.len().saturating_sub(max);
			vec![pretty(&Value::Array(lines[start..].to_vec()))]
		}
		"bd_move" => input(ins, "input.move", input_params(o, a))?,
		"bd_click" => input(ins, "input.click", input_params(o, a))?,
		"bd_scroll" => input(ins, "input.scroll", input_params(o, a))?,
		"bd_key" => input(ins, "input.key", input_params(o, a))?,
		"bd_type" => input(ins, "input.text", input_params(o, a))?,
		"bd_drag" => {
			if !o.allow_input {
				bail!("input is off: start `bd mcp --allow-input`");
			}
			let w = a.get("window").cloned().unwrap_or(Value::Null);
			let (x, y, tx, ty) = (
				a["x"].as_f64().unwrap_or(0.0),
				a["y"].as_f64().unwrap_or(0.0),
				a["to_x"].as_f64().unwrap_or(0.0),
				a["to_y"].as_f64().unwrap_or(0.0),
			);
			ins.call("input.move", json!({ "x": x, "y": y, "window": w }))?;
			ins.call("input.down", json!({ "x": x, "y": y, "window": w }))?;
			// (in steps, as a hand would: drags start after some movement)
			for i in 1..=10 {
				let f = i as f64 / 10.0;
				ins.call("input.move", json!({ "x": x + (tx - x) * f, "y": y + (ty - y) * f, "window": w }))?;
				std::thread::sleep(Duration::from_millis(16));
			}
			ins.call("input.up", json!({ "x": tx, "y": ty, "window": w }))?;
			settle(a);
			vec![text("done")]
		}
		_ => bail!("unknown tool {name}"),
	})
}

const INSTRUCTIONS: &str = "Drives a running BetterDiscord (Discord's Rust client, Phoenix, with BD's CSS and plugin runtime). \
Coordinates everywhere are points in the window from its top-left corner. Take a screenshot before acting and after. \
The account is real: don't open DMs or channels you weren't asked to, and never send messages unless asked.";

pub fn run(o: Options) -> Result<()> {
	let mut ins = Inspector { conn: None, next: 0 };
	let stdin = std::io::stdin();
	let mut out = std::io::stdout().lock();
	for line in stdin.lock().lines() {
		let line = line?;
		if line.trim().is_empty() {
			continue;
		}
		let Ok(msg) = serde_json::from_str::<Value>(&line) else {
			writeln!(
				out,
				"{}",
				json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "parse error" } })
			)?;
			out.flush()?;
			continue;
		};
		let Some(id) = msg.get("id").cloned() else { continue }; // (notifications)
		let method = msg["method"].as_str().unwrap_or_default();
		let params = msg.get("params").cloned().unwrap_or(Value::Null);
		let result: Result<Value, (i64, String)> = match method {
			"initialize" => Ok(json!({
				"protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
				"capabilities": { "tools": {} },
				"serverInfo": { "name": "betterdiscord", "version": env!("CARGO_PKG_VERSION") },
				"instructions": INSTRUCTIONS,
			})),
			"ping" => Ok(json!({})),
			"tools/list" => Ok(json!({ "tools": tools(&o) })),
			"tools/call" => {
				let name = params["name"].as_str().unwrap_or_default();
				let args = params.get("arguments").cloned().unwrap_or(json!({}));
				Ok(match call_tool(&mut ins, &o, name, &args) {
					Ok(content) => json!({ "content": content }),
					Err(e) => json!({ "content": [text(format!("{e:#}"))], "isError": true }),
				})
			}
			_ => Err((-32601, format!("method not found: {method}"))),
		};
		let reply = match result {
			Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
			Err((code, message)) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
		};
		writeln!(out, "{reply}")?;
		out.flush()?;
	}
	Ok(())
}
