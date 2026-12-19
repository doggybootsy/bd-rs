//! The whole app, headless, against fake BetterDiscord servers: switching
//! targets.

use super::ui;
use bd_ui::{El, Font, TextMeasure, Ui};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Mono;
impl TextMeasure for Mono {
	fn measure(&self, text: &str, font: &Font, _: Option<f32>) -> (f32, f32) {
		(text.chars().count() as f32 * font.size * 0.5, font.line_height)
	}
}

/// What a fake server saw: one entry per connection, its methods in order
/// and whether the inspector closed it.
#[derive(Default)]
struct Seen {
	conns: Vec<(Vec<String>, bool)>,
}

/// A fake runtime: answers everything with an empty result; writes its
/// discovery file.
fn server(discovery: &Path) -> Arc<Mutex<Seen>> {
	server_with_views(discovery, None)
}

fn server_with_views(discovery: &Path, views: Option<Value>) -> Arc<Mutex<Seen>> {
	let l = TcpListener::bind("127.0.0.1:0").unwrap();
	let port = l.local_addr().unwrap().port();
	let d = json!({ "port": port, "token": "t", "pid": std::process::id(), "protocol": devtools_protocol::PROTOCOL_VERSION });
	std::fs::write(discovery, d.to_string()).unwrap();
	let seen = Arc::new(Mutex::new(Seen::default()));
	let s = seen.clone();
	std::thread::spawn(move || {
		for c in l.incoming() {
			let Ok(c) = c else { break };
			let n = {
				let mut s = s.lock().unwrap();
				s.conns.push((vec![], false));
				s.conns.len() - 1
			};
			let s = s.clone();
			let views = views.clone();
			std::thread::spawn(move || {
				let mut w = c.try_clone().unwrap();
				for line in BufReader::new(c).lines() {
					let Ok(line) = line else { break };
					let r: Value = serde_json::from_str(&line).unwrap();
					let m = r["method"].as_str().unwrap().to_owned();
					let result = match m.as_str() {
						"hello" => json!({ "protocol": devtools_protocol::PROTOCOL_VERSION, "pid": 1, "renderer": views.is_none() }),
						"views.tree" if views.is_some() => views.clone().unwrap(),
						"gpui.tree" | "views.tree" | "logs.recent" => json!([]),
						_ => Value::Null,
					};
					s.lock().unwrap().conns[n].0.push(m);
					let _ = writeln!(w, "{}", json!({ "type": "response", "id": r["id"], "result": result }));
				}
				s.lock().unwrap().conns[n].1 = true;
			});
		}
	});
	seen
}

#[test]
fn windows_accessibility_views() {
	let profile = std::env::temp_dir().join(format!("bd-inspector-views-{}", std::process::id()));
	std::fs::create_dir_all(&profile).unwrap();
	let discovery = profile.join("inspector.json");
	let panel = json!({
		"id": (1u64 << 63) + 1, "class": "user-panels", "identifier": "user-panels",
		"frame": [8, 808, 354, 58], "hidden": false, "flipped": false, "children": []
	});
	let views = json!([{
		"id": 1, "title": "Phoenix", "frame": [0, 0, 1473, 874], "key": true,
		"root": {
			"id": 1u64 << 63, "class": "Accessibility layout", "frame": [0, 0, 1473, 874],
			"hidden": false, "flipped": false, "children": [panel]
		}
	}]);
	let seen = server_with_views(&discovery, Some(views));
	let mut ui = Ui::new(El::component::<ui::App>(ui::App::props().discovery(discovery.clone()).build()));
	ui.set_viewport(1200.0, 760.0);
	run_until(&mut ui, "Windows panel", |ui| ui.query(".ident").unwrap().iter().any(|id| ui.text(*id) == "#user-panels"));
	click(&mut ui, ".row", 1);
	run_until(&mut ui, "panel frame", |ui| ui.query(".side").unwrap().iter().any(|id| ui.text(*id).contains("354")));
	assert!(!seen.lock().unwrap().conns[0].0.iter().any(|method| method.starts_with("gpui.")));
	std::fs::remove_file(discovery).unwrap();
}

fn run_until(ui: &mut Ui, what: &str, mut f: impl FnMut(&mut Ui) -> bool) {
	let t = Instant::now();
	while t.elapsed() < Duration::from_secs(8) {
		ui.update();
		ui.frame(&Mono);
		if f(ui) {
			return;
		}
		std::thread::sleep(Duration::from_millis(20));
	}
	panic!("timed out: {what}");
}

fn click(ui: &mut Ui, sel: &str, n: usize) {
	let id = ui.query(sel).unwrap()[n];
	let r = ui.rect(id).unwrap();
	let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
	ui.pointer_down(x, y);
	ui.pointer_up(x, y);
}

fn dir() -> PathBuf {
	let d = std::env::temp_dir().join(format!("bd-inspector-test-{}", std::process::id()));
	let _ = std::fs::remove_dir_all(&d);
	std::fs::create_dir_all(&d).unwrap();
	d
}

#[test]
fn switching_targets() {
	fn open_targets(ui: &mut Ui) {
		if ui.query(".target").unwrap().is_empty() {
			click(ui, ".connection", 0);
			run_until(ui, "target menu", |ui| !ui.query(".target").unwrap().is_empty());
		}
	}
	let d = dir();
	let desktop = server(&d.join("inspector.json"));
	let ios = server(&d.join("inspector-ios.json"));
	let hellos = |s: &Arc<Mutex<Seen>>| {
		s.lock()
			.unwrap()
			.conns
			.iter()
			.filter(|c| c.0.first().is_some_and(|m| m == "hello"))
			.count()
	};
	let open = |s: &Arc<Mutex<Seen>>| s.lock().unwrap().conns.iter().filter(|c| !c.1).count();

	let mut ui = Ui::new(El::component::<ui::App>(ui::App::props().discovery(d.join("inspector.json")).build()));
	ui.set_viewport(1200.0, 760.0);
	run_until(&mut ui, "desktop hello", |_| hellos(&desktop) == 1);
	// pick on desktop, then switch to iOS
	click(&mut ui, ".tabstrip > *", 0);
	run_until(&mut ui, "pick.start", |_| {
		desktop.lock().unwrap().conns[0].0.iter().any(|m| m == "pick.start")
	});
	open_targets(&mut ui);
	// running: desktop and iOS (both name this pid), not Android
	run_until(&mut ui, "running dots", |ui| ui.query(".live.on").unwrap().len() == 2);
	assert_eq!(ui.text(ui.query(".target.active").unwrap()[0]), "Desktop");

	click(&mut ui, ".target", 1);
	run_until(&mut ui, "ios hello", |_| hellos(&ios) == 1);
	open_targets(&mut ui);
	assert_eq!(ui.text(ui.query(".target.active").unwrap()[0]), "iOS");
	// the desktop connection is let go (and its pick ended)
	run_until(&mut ui, "desktop closed", |_| open(&desktop) == 0);
	{
		let s = desktop.lock().unwrap();
		let m = &s.conns[0].0;
		let start = m.iter().rposition(|m| m == "pick.start").unwrap();
		assert!(m[start..].iter().any(|m| m == "pick.stop"), "{m:?}");
	}
	// stays on iOS: no reconnects to it, none to desktop
	let t = Instant::now();
	run_until(&mut ui, "settle", |_| t.elapsed() > Duration::from_secs(4));
	assert_eq!(hellos(&ios), 1);
	assert_eq!(hellos(&desktop), 1);
	assert!(ui.query(".dot.on").unwrap().len() == 1);

	// Android: nothing running; not connected, keeps trying
	open_targets(&mut ui);
	click(&mut ui, ".target", 2);
	run_until(&mut ui, "ios closed", |_| open(&ios) == 0);
	run_until(&mut ui, "dot off", |ui| ui.query(".dot.on").unwrap().is_empty());

	// and back to desktop
	open_targets(&mut ui);
	click(&mut ui, ".target", 0);
	run_until(&mut ui, "desktop again", |_| hellos(&desktop) == 2);
	let _ = std::fs::remove_dir_all(&d);
}
