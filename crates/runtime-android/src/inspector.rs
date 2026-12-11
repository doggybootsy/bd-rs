//! The inspector server on Android (`mobile_core::inspector`), with
//! Phoenix's views from `theme::inspect`.
//!
//! It listens on the device's 127.0.0.1 and writes its discovery file to the
//! BetterDiscord folder (`…/files/BetterDiscord/inspector.json`), which only
//! the app and adb can read. The inspector on the computer reaches it with
//! `adb forward` (see `crates/inspector/src/android.rs`).

use crate::main_thread;
use crate::theme::{self, inspect, pick};
use mobile_core::inspector::{Host, json_of};
use serde_json::Value;
use std::path::PathBuf;

pub fn start() {
	match mobile_core::inspector::start(Android) {
		Ok(at) => crate::log(&format!("inspector: listening on {at}")),
		Err(e) => crate::log(&format!("inspector: not started: {e}")),
	}
}

struct Android;

/// `f` on the main thread (where the views are), as the protocol's result.
fn on_main<T: serde::Serialize>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<Value, String>
where
	T: Send + 'static,
{
	main_thread::call(f).ok_or("the main thread didn't answer")?.map(|v| json_of(&v))
}

impl Host for Android {
	fn name(&self) -> &'static str {
		"Android"
	}

	fn bd_dir(&self) -> Option<PathBuf> {
		theme::bd_dir()
	}

	fn discovery_paths(&self) -> Vec<PathBuf> {
		theme::bd_dir().map(|d| d.join("inspector.json")).into_iter().collect()
	}

	/// adb reads it as the `ext_data_rw` group (other apps can't see into
	/// another app's `Android/data`).
	fn discovery_mode(&self) -> u32 {
		0o660
	}

	fn phoenix_build(&self) -> Option<String> {
		// (`versionName` from the package: read by the inspector over adb
		// instead; here, what the process knows)
		None
	}

	fn reload(&self) {
		theme::restyle();
	}

	fn all_gone(&self) {
		if pick::picking() {
			main_thread::run(|| pick::stop(false, false));
		}
	}

	fn handle(&self, method: &str, params: &Value) -> Option<Result<Value, String>> {
		let key = |name: &str| params.get(name).and_then(Value::as_u64);
		Some(match method {
			"views.tree" => on_main(inspect::views),
			"views.highlight" => {
				let id = key("id");
				on_main(move || inspect::highlight(id, false))
			}
			"gpui.tree" => on_main(inspect::wire),
			"gpui.style" => {
				let k = key("key").unwrap_or(0);
				main_thread::call(move || inspect::style(k))
					.ok_or_else(|| "the main thread didn't answer".to_string())
					.and_then(|r| r)
			}
			"gpui.highlight" => {
				let k = key("key");
				on_main(move || inspect::highlight(k, true))
			}
			"gpui.hit" => {
				let x = params.get("x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
				let y = params.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
				main_thread::call(move || inspect::hit(x, y))
					.ok_or_else(|| "the main thread didn't answer".to_string())
					.and_then(|r| r)
			}
			// (the node picker: touches pick a view instead of reaching Phoenix)
			"pick.start" => on_main(pick::start),
			"pick.stop" => on_main(|| {
				pick::stop(true, false);
				Ok(())
			}),
			_ => return None,
		})
	}
}
