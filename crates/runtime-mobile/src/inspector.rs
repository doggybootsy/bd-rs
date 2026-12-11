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
use mobile_core::inspector::{Host, json_of};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Once;

static START: Once = Once::new();

/// Send an event to every connected inspector.
pub fn broadcast(event: &str, data: Value) {
	mobile_core::inspector::broadcast(event, data);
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
		if let Err(e) = mobile_core::inspector::start(Ios) {
			tracing::warn!(target: "bd::inspector", "inspector server not started: {e}");
		}
	});
}

struct Ios;

impl Host for Ios {
	fn name(&self) -> &'static str {
		"iOS"
	}

	fn bd_dir(&self) -> Option<PathBuf> {
		theme::bd_dir()
	}

	/// The app's own; the Mac's too in the Simulator.
	fn discovery_paths(&self) -> Vec<PathBuf> {
		let mut v = vec![];
		if let Some(p) = devtools_protocol::default_discovery_path() {
			v.push(p);
		}
		if let Some(h) = std::env::var_os("SIMULATOR_HOST_HOME") {
			v.push(PathBuf::from(h).join("Library/Application Support/BetterDiscord Phoenix/inspector-ios.json"));
		}
		v
	}

	fn phoenix_build(&self) -> Option<String> {
		phoenix_build()
	}

	fn reload(&self) {
		theme::restyle();
	}

	fn all_gone(&self) {
		if theme::inspect::picking() {
			objc::on_main(|| theme::inspect::pick_stop(false));
		}
	}

	fn handle(&self, method: &str, params: &Value) -> Option<Result<Value, String>> {
		let key = |name: &str| params.get(name).and_then(Value::as_u64);
		Some(match method {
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
				let x = params.get("x").and_then(Value::as_f64).unwrap_or(0.0);
				let y = params.get("y").and_then(Value::as_f64).unwrap_or(0.0);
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
			_ => return None,
		})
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
