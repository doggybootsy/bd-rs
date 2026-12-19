//! Inspector methods available from outside the Windows Phoenix process.
use betterdiscord::{addons::AddonId, plugins::PluginHost};
use devtools_protocol::{AddonsList, HookStatus, LogLine, PluginEntry, RuntimeInfo, ServerMsg, server};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub fn start(profile: &Path, plugins: PathBuf, host: Arc<Mutex<PluginHost>>, pid: u32, image: PathBuf) -> anyhow::Result<()> {
	let path = profile.join("inspector.json");
	let port = server::start(&path, json!({"renderer": false}), move |req, writer, started| match req.method.as_str() {
		"runtime.info" => Ok(json!(RuntimeInfo {
			version: betterdiscord::VERSION.into(),
			pid,
			phoenix_build: None,
			exe: image.display().to_string(),
			uptime_ms: started.elapsed().as_millis() as u64,
			frames: 0,
			hooks: vec![HookStatus {
				name: "plugins.window".into(),
				ok: true,
				detail: "Visible Win32 windows".into()
			}],
		})),
		"views.tree" => {
			let mut views = super::process::tree(pid).map_err(|e| e.to_string())?;
			if !views.is_empty()
				&& let Ok(snapshot) = super::controls::layout_snapshot(pid)
				&& let Some(window) = views.iter_mut().find(|view| view.id == snapshot.window as u64)
			{
				window.root.children.push(snapshot.view());
			}
			Ok(json!(views))
		}
		"addons.list" | "plugins.list" | "addons.set" => {
			let mut host = host.lock().map_err(|_| "plugin host unavailable")?;
			if req.method == "addons.set" {
				if req.params["kind"].as_str() != Some("plugin") {
					return Err("this session supports WASM plugins".into());
				}
				let id = AddonId::from_stored(req.params["id"].as_str().unwrap_or_default()).ok_or("invalid addon id")?;
				let on = req.params["enabled"].as_bool().ok_or("expected enabled: bool")?;
				host.set_enabled(&plugins, &id, on)?;
			}
			let plugins: Vec<_> = host
				.list()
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
				.collect();
			Ok(if req.method == "plugins.list" {
				json!(plugins)
			} else {
				json!(AddonsList {
					plugins,
					..Default::default()
				})
			})
		}
		"logs.recent" => Ok(json!(betterdiscord::log::recent().into_iter().map(log_line).collect::<Vec<_>>())),
		"logs.subscribe" => {
			let writer = writer.clone();
			let rx = betterdiscord::log::subscribe();
			std::thread::spawn(move || {
				for log in rx {
					let event = ServerMsg::Event {
						event: "log".into(),
						data: json!(log_line(log)),
					};
					if server::send(&writer, &event).is_err() {
						break;
					}
				}
			});
			Ok(Value::Null)
		}
		m => Err(format!("{m} is unavailable in this Windows session")),
	})?;
	tracing::info!(port, discovery = %path.display(), "Windows inspector listening");
	Ok(())
}

fn log_line(c: betterdiscord::log::Captured) -> LogLine {
	LogLine {
		ts_ms: c.ts_ms,
		level: c.level,
		target: c.target,
		message: c.message,
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use devtools_protocol::Discovery;
	use std::io::{BufRead, BufReader, Write};
	use std::net::TcpStream;
	use std::time::Duration;

	#[test]
	fn authenticated_inspector_serves_runtime_views_and_addons() {
		let dir = tempfile::tempdir().unwrap();
		let host = PluginHost::new(dir.path().join("plugin-data"));
		let pid = std::process::id();
		start(
			dir.path(),
			dir.path().join("plugins"),
			Arc::new(Mutex::new(host)),
			pid,
			std::env::current_exe().unwrap(),
		)
		.unwrap();
		let disc: Discovery = serde_json::from_slice(&std::fs::read(dir.path().join("inspector.json")).unwrap()).unwrap();
		let connect = || {
			let s = TcpStream::connect(("127.0.0.1", disc.port)).unwrap();
			s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
			BufReader::new(s)
		};
		let mut wrong = connect();
		assert_eq!(call(&mut wrong, "hello", json!({"token":"wrong"}))["error"], "unauthorized");
		let mut client = connect();
		assert_eq!(call(&mut client, "hello", json!({"token":disc.token}))["result"]["renderer"], false);
		assert_eq!(call(&mut client, "runtime.info", Value::Null)["result"]["pid"], pid);
		assert!(call(&mut client, "views.tree", Value::Null)["result"].is_array());
		assert_eq!(call(&mut client, "addons.list", Value::Null)["result"]["plugins"], json!([]));
		assert!(call(&mut client, "css.set", json!({"css":"p {}"}))["error"].is_string());
	}

	fn call(client: &mut BufReader<TcpStream>, method: &str, params: Value) -> Value {
		writeln!(client.get_mut(), "{}", json!({"id":1, "method":method, "params":params})).unwrap();
		let mut line = String::new();
		client.read_line(&mut line).unwrap();
		serde_json::from_str(&line).unwrap()
	}
}
