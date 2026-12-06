//! Plugin host tests. `hello_plugin_roundtrip` needs the example built:
//! `cd plugins && cargo build --release` (skipped otherwise).

use betterdiscord::plugins::PluginHost;
use std::path::{Path, PathBuf};

fn tmp(name: &str) -> PathBuf {
	let d = std::env::temp_dir().join(format!("bd-plugin-test-{name}-{}", std::process::id()));
	let _ = std::fs::remove_dir_all(&d);
	std::fs::create_dir_all(&d).unwrap();
	d
}

/// Minimal ABI-v1 plugin in WAT with a custom `bd_start` body.
fn wat_plugin(name: &str, start_body: &str, extra: &str) -> Vec<u8> {
	let manifest = format!(r#"{{"name":"{name}","version":"1"}}"#);
	wat::parse_str(format!(
		r#"(module
          (import "bd" "log" (func $log (param i32 i32 i32)))
          (memory (export "memory") 1)
          (data (i32.const 1024) "{m}")
          (global $heap (mut i32) (i32.const 4096))
          (func (export "bd_abi") (result i32) i32.const 1)
          (func (export "bd_alloc") (param i32) (result i32)
            global.get $heap global.get $heap local.get 0 i32.add global.set $heap)
          (func (export "bd_free") (param i32 i32))
          (func (export "bd_manifest") (result i64)
            i64.const 1024 i64.const 32 i64.shl i64.const {ml} i64.or)
          (func (export "bd_start") {start_body})
          {extra}
        )"#,
		m = manifest.replace('"', "\\\""),
		ml = manifest.len(),
	))
	.unwrap()
}

#[test]
fn infinite_loop_runs_out_of_fuel_and_is_disabled() {
	let mut host = PluginHost::new(tmp("fuel"));
	host.load(Path::new("spin.wasm"), &wat_plugin("spin", "(loop $l br $l)", "")).unwrap();
	host.start_all(); // must return
	let info = host.list();
	assert!(info[0].failed, "spinning plugin should be disabled");
}

#[test]
fn memory_growth_is_capped() {
	let mut host = PluginHost::new(tmp("mem"));
	// try to grow by 2048 pages (128 MiB) > 64 MiB cap; trap if grow fails
	let body = "(if (i32.eq (memory.grow (i32.const 2048)) (i32.const -1)) (then unreachable))";
	host.load(Path::new("grow.wasm"), &wat_plugin("grow", body, "")).unwrap();
	host.start_all();
	assert!(host.list()[0].failed, "memory growth past the cap must fail");
}

#[test]
fn rejects_non_plugins_and_bad_names() {
	let mut host = PluginHost::new(tmp("bad"));
	let plain = wat::parse_str("(module)").unwrap();
	assert!(host.load(Path::new("x.wasm"), &plain).is_err());
	assert!(host.load(Path::new("y.wasm"), &wat_plugin("../evil", "", "")).is_err());
	assert!(host.load(Path::new("z.wasm"), b"not wasm").is_err());
}

#[test]
fn hello_plugin_roundtrip() {
	let wasm = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/target/wasm32-unknown-unknown/release/hello.wasm");
	let Ok(bytes) = std::fs::read(&wasm) else {
		eprintln!("skipping: {wasm:?} not built");
		return;
	};
	let data = tmp("hello");
	for launch in 1..=2 {
		let mut host = PluginHost::new(&data);
		let m = host.load(&wasm, &bytes).unwrap();
		assert_eq!(m.name, "hello");
		host.start_all();
		assert!(host.wants("frame") && host.wants("window"));
		host.emit("window", r#"{"id":1}"#);
		for i in 0..1000 {
			host.emit("frame", &format!(r#"{{"n":{i}}}"#));
		}
		host.stop_all();
		assert!(!host.list()[0].failed);
		let id = host.list()[0].id.clone();
		let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(data.join(format!("{id}.json"))).unwrap()).unwrap();
		assert_eq!(stored["launches"], launch.to_string(), "storage persists across hosts");
	}
}

#[test]
fn storage_is_keyed_by_identity_not_name() {
	let data = tmp("identity");
	let (a, b) = (data.join("a.wasm"), data.join("b.wasm"));
	let wasm = wat_plugin("weather", "", "");
	std::fs::write(&a, &wasm).unwrap();
	std::fs::write(&b, &wasm).unwrap();
	let mut h1 = PluginHost::new(&data);
	h1.load(&a, &wasm).unwrap();
	let mut h2 = PluginHost::new(&data);
	h2.load(&b, &wasm).unwrap();
	assert_ne!(h1.list()[0].id, h2.list()[0].id, "two files claiming the same name get different ids");
	// reloading the same file keeps the id
	let mut h3 = PluginHost::new(&data);
	h3.load(&a, &wasm).unwrap();
	assert_eq!(h3.list()[0].id, h1.list()[0].id);
}

#[test]
fn disabled_plugins_load_but_only_start_when_switched_on() {
	let dir = tmp("toggle");
	// (its bd_start traps: started or not shows as `failed`)
	std::fs::write(dir.join("t.wasm"), wat_plugin("toggled", "unreachable", "")).unwrap();
	std::fs::write(dir.join("plugins.json"), r#"{"disabled":["toggled"]}"#).unwrap();
	let mut host = PluginHost::new(dir.join("data"));
	assert_eq!(host.load_dir(&dir), 0, "nothing switched on");
	host.start_all();
	let p = &host.list()[0];
	assert!(!p.enabled && !p.failed, "a disabled plugin is listed, not started");
	let id = p.id.clone();
	let disabled = |d: &Path| -> Vec<String> {
		let v: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join("plugins.json")).unwrap()).unwrap();
		serde_json::from_value(v["disabled"].clone()).unwrap()
	};
	host.set_enabled(&dir, &id, true).unwrap();
	assert!(host.list()[0].enabled && host.list()[0].failed, "switching on starts it");
	assert!(disabled(&dir).is_empty());
	host.set_enabled(&dir, &id, false).unwrap();
	assert!(!host.list()[0].enabled);
	assert_eq!(disabled(&dir), vec!["toggled".to_string()]);
}
