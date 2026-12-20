use super::{Scope, paint};
mod picker;
use devtools_protocol::{GpuiIdPart, GpuiNode, GpuiWindow, server};
use serde_json::{Value, json};
use std::{
	collections::{BTreeMap, HashMap, hash_map::RandomState},
	hash::BuildHasher,
	sync::{
		LazyLock, Mutex,
		atomic::{AtomicBool, AtomicU64, Ordering},
	},
	time::{Duration, Instant},
};

static HASH: LazyLock<RandomState> = LazyLock::new(RandomState::new);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static CAPTURE: AtomicBool = AtomicBool::new(false);
static HIGHLIGHT: AtomicU64 = AtomicU64::new(0);
static SEQUENCE: AtomicU64 = AtomicU64::new(0);
static RECORDS: LazyLock<Mutex<BTreeMap<u64, Record>>> = LazyLock::new(Default::default);
static PENDING: LazyLock<Mutex<BTreeMap<u64, Record>>> = LazyLock::new(Default::default);
static REQUEST: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug)]
struct Hit {
	bounds: [f32; 4],
	mask: [f32; 4],
}
pub(super) fn rect(addr: usize, offset: usize) -> Option<[f32; 4]> {
	let mut bytes = [0; 16];
	super::copy_local(addr.checked_add(offset)?, &mut bytes)?;
	let r: [f32; 4] = std::array::from_fn(|i| f32::from_ne_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()));
	(r.iter().all(|v| v.is_finite() && v.abs() < 100000.) && r[2] >= 0.5 && r[3] >= 0.5).then_some(r)
}
fn hit(addr: usize) -> Option<Hit> {
	if addr == 0 {
		return None;
	}
	Some(Hit {
		bounds: rect(addr, std::mem::offset_of!(gpui::Hitbox, bounds))?,
		mask: rect(addr, std::mem::offset_of!(gpui::Hitbox, content_mask))?,
	})
}
struct Record {
	hit: Option<Hit>,
	window: usize,
	path: Vec<Scope>,
	style: Vec<(&'static str, String)>,
}

pub(super) fn private_key(value: impl std::hash::Hash) -> u64 {
	HASH.hash_one(value)
}
pub(super) fn observing() -> bool {
	ACTIVE.load(Ordering::Relaxed) && (CAPTURE.load(Ordering::Acquire) || HIGHLIGHT.load(Ordering::Relaxed) != 0)
}
pub(super) unsafe fn anonymous(window: usize, scopes: &[Scope], out: *mut u8, addr: usize) {
	let Some(h) = hit(addr) else { return };
	// Anonymous targets have no persistent ID. Keep their key local to this placement.
	let mut path = scopes[..scopes.len() - 1].to_vec();
	path.push(Scope {
		private_id: Some(private_key(("anonymous", h.bounds.map(f32::to_bits)))),
		anonymous: true,
		..Default::default()
	});
	unsafe { observe(window, path_key(window, &path), &path, out, addr) };
}
pub(super) fn key(window: usize, path: &[Scope]) -> u64 {
	if !observing() {
		return 0;
	}
	path_key(window, path)
}
fn path_key(window: usize, path: &[Scope]) -> u64 {
	(HASH.hash_one((window, path)) & ((1 << 53) - 1)).max(1)
}

pub(super) unsafe fn observe(window: usize, key: u64, path: &[Scope], out: *mut u8, hitbox: usize) {
	if key == 0 {
		return;
	}
	if CAPTURE.load(Ordering::Acquire)
		&& path.len() <= 56
		&& let Ok(mut records) = PENDING.try_lock()
		&& records.len() < 2048
	{
		let record = records.entry(key).or_insert_with(|| Record {
			hit: None,
			window,
			path: path.to_vec(),
			style: unsafe { paint::describe(out) },
		});
		if let Some(h) = hit(hitbox) {
			record.hit = Some(h);
			record.style = unsafe { paint::describe(out) };
		}
	}
	if HIGHLIGHT.load(Ordering::Relaxed) == key {
		unsafe { paint::highlight(out) };
	}
}

fn node(key: u64, id: Vec<GpuiIdPart>) -> GpuiNode {
	GpuiNode {
		key,
		tag: "div".into(),
		id,
		groups: vec![],
		views: vec![],
		components: vec![],
		elements: vec![],
		bounds: None,
		text: None,
		reused: false,
		children: vec![],
	}
}

fn tree(records: &BTreeMap<u64, Record>, frame: u64) -> Vec<GpuiWindow> {
	let start = Instant::now();
	let mut windows = Vec::new();
	let mut by_window = HashMap::new();
	let mut remaining = 4096;
	for record in records.values() {
		if remaining < record.path.len() + 1 {
			break;
		}
		let window = record.window;
		let index = *by_window.entry(window).or_insert_with(|| {
			remaining -= 1;
			let index = windows.len();
			windows.push(GpuiWindow {
				ns_window: None,
				title: Some(format!("Phoenix {}", index + 1)),
				ordinal: index as u32,
				frame,
				elements: 0,
				build_us: 0,
				stats: "GPUI ID scopes".into(),
				root: node(path_key(window, &[]), vec![]),
			});
			index
		});
		let w = &mut windows[index];
		let mut current = &mut w.root;
		for (i, scope) in record.path.iter().enumerate() {
			let k = path_key(window, &record.path[..=i]);
			let pos = current.children.iter().position(|n| n.key == k).unwrap_or_else(|| {
				let mut id = current.id.clone();
				let name = scope
					.name
					.as_ref()
					.filter(|s| {
						s.chars()
							.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
					})
					.cloned();
				let index = scope.index.filter(|i| *i < 1_000_000);
				let other = (name.is_none() && index.is_none()).then(|| {
					if scope.anonymous {
						"anonymous".into()
					} else {
						"scope".into()
					}
				});
				id.push(GpuiIdPart { name, index, other });
				current.children.push(node(k, id));
				remaining -= 1;
				w.elements += 1;
				current.children.len() - 1
			});
			current = &mut current.children[pos];
		}
		current.bounds = record.hit.map(|h| h.bounds);
	}
	for window in &mut windows {
		window.build_us = start.elapsed().as_micros() as u64;
	}
	windows
}

fn picked_tree(key: u64) -> Result<Value, String> {
	let records = RECORDS.lock().map_err(|_| "snapshot unavailable")?;
	if !records.contains_key(&key) {
		drop(records);
		return snapshot();
	}
	serde_json::to_value(tree(&records, SEQUENCE.load(Ordering::Relaxed))).map_err(|e| e.to_string())
}
fn snapshot() -> Result<Value, String> {
	let _request = REQUEST.lock().map_err(|_| "inspector busy")?;
	PENDING.lock().map_err(|_| "snapshot unavailable")?.clear();
	// Phoenix coalesces adjacent size notifications and then reuses virtual rows.
	// Let the first layout finish. Capture only the restored client size.
	crate::cursor::refresh_inner(true, || {
		std::thread::sleep(Duration::from_millis(55));
		CAPTURE.store(true, Ordering::Release);
	});
	std::thread::sleep(Duration::from_millis(220));
	// A cached frame can contain only the outer language and root scopes.
	if PENDING.lock().is_ok_and(|r| r.len() < 8) {
		crate::cursor::refresh(true);
		std::thread::sleep(Duration::from_millis(220));
	}
	CAPTURE.store(false, Ordering::Release);
	let records = std::mem::take(&mut *PENDING.lock().map_err(|_| "snapshot unavailable")?);
	let windows = tree(&records, SEQUENCE.fetch_add(1, Ordering::Relaxed) + 1);
	*RECORDS.lock().map_err(|_| "snapshot unavailable")? = records;
	serde_json::to_value(windows).map_err(|e| e.to_string())
}

pub(super) fn start() -> std::io::Result<()> {
	let Some(path) = std::env::var_os("BD_NATIVE_INSPECTOR") else {
		return Ok(());
	};
	ensure(std::path::Path::new(&path))
}
pub(super) fn ensure(path: &std::path::Path) -> std::io::Result<()> {
	if ACTIVE.load(Ordering::Acquire) {
		return Ok(());
	}
	server::start(path, json!({"renderer":true}), |req, writer, started| {
		let id = req.params["key"].as_u64().unwrap_or_default();
		match req.method.as_str() {
			"gpui.tree" if id != 0 => picked_tree(id),
			"gpui.tree" => snapshot(),
			"pick.start" => picker::start(writer),
			"pick.stop" => {
				picker::stop();
				Ok(Value::Null)
			}
			"gpui.at" => {
				let point = |k: &str| {
					req.params[k]
						.as_f64()
						.filter(|n| n.is_finite())
						.map(|n| n as f32)
						.ok_or("expected logical coordinates")
				};
				Ok(picker::at([point("x")?, point("y")?]).unwrap_or(Value::Null))
			}
			"gpui.style" => {
				let records = RECORDS.lock().map_err(|_| "snapshot unavailable")?;
				Ok(match records.get(&id) {
					Some(r) => json!({"style":r.style}),
					None => json!({"style":[]}),
				})
			}
			"gpui.highlight" => {
				if HIGHLIGHT.swap(id, Ordering::Relaxed) != id {
					crate::cursor::refresh(true);
				}
				Ok(Value::Null)
			}
			"css.set" => {
				crate::style::inspector_css(req.params["css"].as_str().ok_or("expected css")?)?;
				crate::cursor::refresh(true);
				Ok(Value::Null)
			}
			"settings.frames" => Ok(super::sidebar::stats()),
			"settings.appearance" => Ok(super::settings::appearance_info()),
			"runtime.info" => Ok(
				json!({"version":env!("CARGO_PKG_VERSION"),"pid":std::process::id(),"phoenix_build":null,"exe":std::env::current_exe().ok(),"uptime_ms":started.elapsed().as_millis() as u64,"frames":0,"hooks":[{"name":"GPUI styles","ok":true,"detail":"Windows native element scopes"}]}),
			),
			"logs.recent" | "views.tree" => Ok(json!([])),
			"views.highlight" | "logs.subscribe" => Ok(Value::Null),
			_ => Err(format!("{} is unavailable in this session", req.method)),
		}
	})?;
	ACTIVE.store(true, Ordering::Release);
	Ok(())
}

#[test]
fn shared_scopes_and_dynamic_ids() {
	let mut records = BTreeMap::new();
	for index in [1, 2, 123456789] {
		let path = vec![
			Scope::named("list"),
			Scope {
				index: Some(index),
				..Scope::named("row")
			},
		];
		records.insert(
			path_key(1, &path),
			Record {
				window: 1,
				hit: None,
				path,
				style: vec![],
			},
		);
	}
	let windows = tree(&records, 1);
	assert_eq!(windows[0].elements, 4);
	let rows = &windows[0].root.children[0].children;
	assert_eq!(rows.len(), 3);
	for row in rows {
		assert!(records.contains_key(&row.key));
		assert!(row.key < 1 << 53);
		assert!(row.id[1].index.is_none_or(|i| i <= 2));
	}
}
