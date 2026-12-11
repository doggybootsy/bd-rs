//! The macOS side of `desktop-core`: AppKit for the windowing [`Platform`],
//! the loaded Mach-O image for the [`Binary`].

use betterdiscord::apple::image::Image;
use betterdiscord::apple::objc::{self, Id};
use betterdiscord::msg;
use desktop_core::platform::{Binary, Platform};
use serde_json::Value;
use std::ops::Range;

pub struct Mac;

pub static MAC: Mac = Mac;

impl Platform for Mac {
	fn is_main_thread(&self) -> bool {
		objc::is_main_thread()
	}

	fn run_on_main(&self, f: &mut (dyn FnMut() + Send)) {
		objc::on_main(|| f());
	}

	fn later_on_main(&self, f: Box<dyn FnOnce() + Send>) {
		objc::later_on_main(f);
	}

	fn drawing_view(&self) -> usize {
		crate::gpui::drawing_view()
	}

	fn view_scale(&self, view: usize) -> Option<f64> {
		unsafe {
			let w: Id = msg!(view as Id, "window"; -> Id);
			(!w.is_null()).then(|| msg!(w, "backingScaleFactor"; -> f64))
		}
	}

	fn main_screen_scale(&self) -> Option<f64> {
		unsafe {
			let screen: Id = msg!(objc::class("NSScreen"), "mainScreen"; -> Id);
			(!screen.is_null()).then(|| msg!(screen, "backingScaleFactor"; -> f64))
		}
	}

	fn native_window(&self, gpui_window: usize) -> Option<usize> {
		crate::gpui::ns_window_for(gpui_window)
	}

	fn window_title(&self, native_window: usize) -> Option<String> {
		crate::gpui::window_title(native_window)
	}

	/// Each app window's `occlusionState` (bit 2: visible on screen).
	fn window_states(&self) -> Vec<usize> {
		unsafe {
			let app: Id = msg!(objc::class("NSApplication"), "sharedApplication"; -> Id);
			let arr: Id = msg!(app, "windows"; -> Id);
			let n: usize = msg!(arr, "count"; -> usize);
			(0..n)
				.map(|i| msg!(msg!(arr, "objectAtIndex:", i => usize; -> Id), "occlusionState"; -> usize))
				.collect()
		}
	}

	fn content_size(&self) -> Option<(f32, f32)> {
		#[repr(C)]
		#[derive(Clone, Copy)]
		struct R {
			x: f64,
			y: f64,
			w: f64,
			h: f64,
		}
		objc::on_main(|| unsafe {
			let app: Id = msg!(objc::class("NSApplication"), "sharedApplication"; -> Id);
			let mut w: Id = msg!(app, "keyWindow"; -> Id);
			if w.is_null() {
				w = msg!(app, "mainWindow"; -> Id);
			}
			if w.is_null() {
				// not frontmost: use the largest visible window
				let arr: Id = msg!(app, "windows"; -> Id);
				let n: usize = msg!(arr, "count"; -> usize);
				let mut best = (0.0f64, std::ptr::null_mut());
				for i in 0..n {
					let win: Id = msg!(arr, "objectAtIndex:", i => usize; -> Id);
					if !msg!(win, "isVisible"; -> bool) {
						continue;
					}
					let fr: R = msg!(win, "frame"; -> R);
					if fr.w * fr.h > best.0 {
						best = (fr.w * fr.h, win);
					}
				}
				w = best.1;
			}
			if w.is_null() {
				return None;
			}
			let v: Id = msg!(w, "contentView"; -> Id);
			let r: R = msg!(v, "frame"; -> R);
			Some((r.w as f32, r.h as f32))
		})
	}

	fn nudge_window_sizes(&self) {
		crate::elements::nudge_window_sizes();
	}

	fn frames(&self) -> u64 {
		crate::gpui::frames()
	}

	fn os_name(&self) -> &'static str {
		"macOS"
	}

	fn phoenix_build(&self) -> Option<String> {
		phoenix_build()
	}

	fn inspector(&self, method: &str, params: &Value) -> Option<Result<Value, String>> {
		let json = |v: serde_json::Result<Value>| v.map_err(|e| e.to_string());
		Some(match method {
			"views.tree" => json(serde_json::to_value(crate::views::tree())),
			"views.highlight" => crate::views::highlight(params.get("id").and_then(Value::as_u64)).map(|_| Value::Null),
			"elements.tree" => json(serde_json::to_value(crate::elements::tree())),
			"elements.highlight" => crate::elements::highlight(params.get("id").and_then(Value::as_u64)).map(|_| Value::Null),
			"gpui.highlight" => crate::elements::gpui_highlight(params.get("key").and_then(Value::as_u64)).map(|_| Value::Null),
			"pick.start" => {
				crate::elements::pick_start();
				Ok(Value::Null)
			}
			"pick.stop" => {
				crate::elements::pick_stop(true);
				Ok(Value::Null)
			}
			// (testing: synthetic input, straight to the window: the Mac's own
			// pointer and keyboard are left alone)
			m if m.starts_with("input.") => input(m, params),
			// (the windows `input.*` can go to, with their window numbers)
			"window.list" => Ok(crate::input::windows_json()),
			// (the displays awake, as input keeps them: before a capture)
			"display.wake" => {
				crate::input::wake();
				Ok(Value::Bool(true))
			}
			// (testing: this instance's windows to the front, un-minimised)
			"window.front" => Ok(serde_json::json!({ "windows": crate::gpui::bring_to_front() })),
			_ => return None,
		})
	}
}

/// The main executable's loaded Mach-O image.
pub struct MacBinary(pub Image);

impl MacBinary {
	/// The `__TEXT` sections other than code and stubs (string literals,
	/// constants).
	fn text_consts(&self) -> impl Iterator<Item = &betterdiscord::apple::image::Section> {
		self.0
			.sections
			.iter()
			.filter(|s| s.segment == "__TEXT" && s.name != "__text" && s.name != "__stubs")
	}
}

impl Binary for MacBinary {
	fn code(&self) -> Range<usize> {
		self.0.text().range()
	}

	fn constants(&self) -> Vec<Range<usize>> {
		self.text_consts().map(|s| s.range()).collect()
	}

	fn base(&self) -> usize {
		self.0.header
	}

	/// The binary's own (orphaned) export trie, or, for a build shipped
	/// without one, the trie `bd symbols` made for it that the patcher put in
	/// the clone (`Contents/Resources/bd-symbols.trie`).
	fn symbol_trie(&self) -> Result<&'static [u8], String> {
		let own = self.0.exports_trie_bytes();
		if let Some(t) = own.filter(|t| betterdiscord::symbols::find_orphan_root(t).is_some()) {
			return Ok(t);
		}
		let path = std::env::current_exe()
			.map_err(|e| e.to_string())?
			.parent()
			.and_then(|d| d.parent())
			.map(|c| c.join("Resources/bd-symbols.trie"))
			.ok_or("no bundle")?;
		match std::fs::read(&path) {
			Ok(bytes) if betterdiscord::symbols::find_orphan_root(&bytes).is_some() => {
				betterdiscord::status::set(
					"gpui.names",
					true,
					format!("names from {} ({} MB, matched offline)", path.display(), bytes.len() >> 20),
				);
				Ok(Vec::leak(bytes))
			}
			Ok(_) => Err(format!("{} isn't a symbol trie", path.display())),
			Err(_) if own.is_none() => Err("no export trie in the main image".into()),
			Err(_) => Err("this build has no function names (stripped), and no bd-symbols.trie for it (`bd symbols <build>`)".into()),
		}
	}

	fn is_function_start(&self, addr: usize) -> bool {
		self.0.is_function_start(addr)
	}

	fn function_containing(&self, addr: usize) -> Option<usize> {
		self.0.function_containing(addr)
	}

	fn function_len(&self, start: usize) -> Option<usize> {
		self.0.function_len(start)
	}

	fn unslide(&self, addr: usize) -> usize {
		self.0.unslide(addr)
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

/// `input.*`: synthetic pointer and keyboard input for a window (see
/// `crate::input`). Return (alone, or a newline typed) would send what's
/// typed: refused unless `allow_send` is true.
fn input(method: &str, p: &Value) -> Result<Value, String> {
	use crate::input as i;
	let num = |k: &str| p.get(k).and_then(Value::as_f64);
	let at = || -> Result<(f64, f64), String> { Ok((num("x").ok_or("x required")?, num("y").ok_or("y required")?)) };
	let window = p.get("window").and_then(Value::as_u64).map(|w| w as usize);
	let mods: Vec<String> = p
		.get("modifiers")
		.and_then(Value::as_array)
		.map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
		.unwrap_or_default();
	let mods = i::modifier_flags(&mods)?;
	let button = i::Button::parse(p.get("button").and_then(Value::as_str).unwrap_or(""))?;
	let allow_send = p.get("allow_send").and_then(Value::as_bool).unwrap_or(false);
	match method {
		"input.move" => {
			let (x, y) = at()?;
			i::pointer_move(window, x, y, mods)?;
		}
		"input.click" => {
			let (x, y) = at()?;
			let count = p.get("count").and_then(Value::as_u64).unwrap_or(1).clamp(1, 3) as isize;
			i::click(window, x, y, button, count, mods)?;
		}
		"input.down" | "input.up" => {
			let (x, y) = at()?;
			i::button(window, x, y, button, method == "input.down", 1, mods)?;
		}
		"input.scroll" => {
			let (x, y) = at()?;
			i::scroll(window, x, y, num("dx").unwrap_or(0.0), num("dy").unwrap_or(0.0), mods)?;
		}
		"input.key" => {
			let key = p.get("key").and_then(Value::as_str).ok_or("key required")?;
			if i::sends(key, mods) && !allow_send {
				return Err("Return would send what's typed: pass allow_send: true".into());
			}
			i::key(window, key, mods)?;
		}
		"input.text" => {
			let text = p.get("text").and_then(Value::as_str).ok_or("text required")?;
			if text.contains(['\n', '\r']) && !allow_send {
				return Err("a newline would send what's typed: pass allow_send: true".into());
			}
			i::text(window, text)?;
		}
		_ => return Err(format!("unknown method {method}")),
	}
	Ok(Value::Bool(true))
}
