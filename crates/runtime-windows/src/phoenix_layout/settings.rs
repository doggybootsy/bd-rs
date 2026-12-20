//! Windows sidebar entry for the verified GPUI settings scroller.
use super::{THEMES, inspector, sidebar};
use serde_json::{Value, json};
use std::{
	fs, io,
	os::windows::ffi::OsStringExt,
	path::{Path, PathBuf},
	process::{Child, Command},
	ptr::null_mut,
	sync::{
		LazyLock, Mutex,
		atomic::{AtomicBool, Ordering},
	},
	time::{Duration, Instant, SystemTime},
};
use windows_sys::Win32::{
	Foundation::*,
	Graphics::Gdi::*,
	System::LibraryLoader::*,
	UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

pub(super) const ROOM: f32 = 162.;
static PREFS: LazyLock<Mutex<Value>> = LazyLock::new(|| Mutex::new(json!({})));
static READY: AtomicBool = AtomicBool::new(false);
static INSPECTOR: Mutex<Option<Child>> = Mutex::new(None);
static ANCHOR: Mutex<Option<[f32; 4]>> = Mutex::new(None);
static POSITION: Mutex<Option<([f32; 4], Instant)>> = Mutex::new(None);

static ROOT: Mutex<Option<Instant>> = Mutex::new(None);

// These are native GPUI roles, sampled before CSS refinement. Keep
// their revision separate so changing Appearance never reloads theme files.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct Appearance {
	pub page: Option<[f32; 4]>,
	pub card: Option<[f32; 4]>,
}
static APPEARANCE: Mutex<Appearance> = Mutex::new(Appearance { page: None, card: None });
pub(super) fn appearance_info() -> Value {
	let native = *APPEARANCE.lock().unwrap();
	let rgb = |[h, s, l, _]: [f32; 4]| crate::d3d::hsl_hex(h, s, l);
	json!({"page":native.page.map(rgb),"card":native.card.map(rgb)})
}
pub(super) unsafe fn appearance(name: &str, out: *const u8) {
	let page = match name {
		"user-panels" => true,
		"friends-main" | "friends-active-now" | "chat-messages-section" => false,
		_ => return,
	};
	let Some(fill) = (unsafe { super::paint::solid_background(out) }) else {
		return;
	};
	let mut state = APPEARANCE.lock().unwrap();
	if page {
		state.page = Some(fill)
	} else {
		state.card = Some(fill)
	}
}

fn dir() -> &'static Path {
	THEMES.get().unwrap()
}
fn enabled(p: &Value, name: &str) -> bool {
	p["themes"][name].as_bool().unwrap_or(!name.ends_with(".disabled"))
}
fn files(folder: &Path) -> Vec<String> {
	let mut files: Vec<_> = fs::read_dir(folder)
		.into_iter()
		.flatten()
		.flatten()
		.filter_map(|e| {
			let name = e.file_name().into_string().ok()?;
			((name.ends_with(".theme.css") || name.ends_with(".theme.css.disabled")) && e.path().is_file())
				.then_some(name)
		})
		.collect();
	files.sort();
	files
}
pub(crate) fn watch() -> bool {
	PREFS.lock().unwrap()["watch"].as_bool().unwrap_or(true)
}
pub(crate) fn selection() -> Option<(Vec<(PathBuf, SystemTime)>, bool)> {
	let folder = THEMES.get()?;
	let mut names = files(folder);
	let prefs = PREFS.lock().ok()?;
	let fallback = names.is_empty() && enabled(&prefs, "bundled");
	names.retain(|name| enabled(&prefs, name));
	if prefs["custom"].as_bool().unwrap_or(false) {
		names.push("custom.css".into());
	}
	Some((
		names
			.into_iter()
			.filter_map(|name| {
				let p = folder.join(name);
				let stamp = p.metadata().ok()?.modified().ok()?;
				Some((p, stamp))
			})
			.collect(),
		fallback,
	))
}
fn save(p: Value) -> io::Result<()> {
	let path = dir().join("windows-settings.json");
	let temp = dir().join("windows-settings.json.tmp");
	fs::write(&temp, serde_json::to_vec_pretty(&p)?)?;
	fs::rename(temp, path)?;
	*PREFS.lock().unwrap() = p;
	crate::style::refresh();
	crate::cursor::refresh(true);
	Ok(())
}
pub(super) fn module() -> HINSTANCE {
	let mut m = null_mut();
	unsafe {
		GetModuleHandleExW(
			GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
			init as *const () as _,
			&mut m,
		)
	};
	m
}
fn launch() -> io::Result<()> {
	let mut process = INSPECTOR.lock().unwrap();
	if let Some(child) = process.as_mut()
		&& child.try_wait()?.is_none()
	{
		unsafe extern "system" fn focus(hwnd: HWND, pid: LPARAM) -> i32 {
			let mut owner = 0;
			unsafe {
				GetWindowThreadProcessId(hwnd, &mut owner);
				if owner == pid as u32 && IsWindowVisible(hwnd) != 0 && GetWindow(hwnd, GW_OWNER).is_null() {
					ShowWindowAsync(hwnd, SW_RESTORE);
					SetForegroundWindow(hwnd);
					return 0;
				}
			}
			1
		}
		unsafe { EnumWindows(Some(focus), child.id() as isize) };
		return Ok(());
	}
	let exe = inspector_exe()?;
	let discovery = std::env::var_os("BD_NATIVE_INSPECTOR")
		.map(PathBuf::from)
		.unwrap_or_else(|| dir().join(".inspector").join("inspector.json"));
	super::inspector::ensure(&discovery)?;
	*process = Some(Command::new(exe).arg(discovery).spawn()?);
	Ok(())
}
fn windows_tool(name: &str) -> io::Result<PathBuf> {
	Ok(
		PathBuf::from(std::env::var_os("SystemRoot").ok_or_else(|| io::Error::other("SystemRoot is missing"))?)
			.join(name),
	)
}
fn reload() {
	crate::style::refresh();
	crate::cursor::refresh(true);
}
fn custom_css() -> io::Result<String> {
	match fs::read_to_string(dir().join("custom.css")) {
		Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
		result => result,
	}
}
fn edit_css(request: &Value) -> io::Result<String> {
	let current = custom_css()?;
	if request["op"] == "read-css" {
		return Ok(current);
	}
	if request["previous"].as_str() != Some(current.as_str()) {
		return Err(io::Error::other("custom.css changed on disk. Reload it before saving."));
	}
	let css = request["css"].as_str().ok_or_else(|| io::Error::other("Missing CSS"))?;
	let temp = dir().join("custom.css.tmp");
	fs::write(&temp, css)?;
	fs::rename(temp, dir().join("custom.css"))?;
	reload();
	Ok(css.into())
}
// The renderer runs GPUI on its own event loop. Only the runtime touches
// the theme directory or changes styles. No inspector endpoint is required.
static CONTENT: Mutex<Option<[f32; 4]>> = Mutex::new(None);
static CLOSE: Mutex<Option<[f32; 4]>> = Mutex::new(None);
fn model() -> Value {
	let mut names = files(dir());
	if names.is_empty() {
		names.push("bundled".into())
	}
	let prefs = PREFS.lock().unwrap().clone();
	let themes: Vec<_> = names.iter().map(|file| theme_info(file, &prefs)).collect();
	json!({"themes":themes,"watch":watch(),"custom":prefs["custom"].as_bool().unwrap_or(false)})
}
fn command(input: &Value) -> io::Result<()> {
	let op = input["op"].as_str().unwrap_or("");
	let file = input["file"].as_str().unwrap_or("");
	let names = files(dir());
	let mut prefs = PREFS.lock().unwrap().clone();
	match op {
		"watch" => {
			prefs["watch"] = json!(!watch());
			save(prefs)
		}
		"custom" => {
			prefs["custom"] = json!(!prefs["custom"].as_bool().unwrap_or(false));
			save(prefs)
		}
		"folder" => {
			Command::new(windows_tool("explorer.exe")?).arg(dir()).spawn()?;
			Ok(())
		}
		"refresh" => {
			reload();
			Ok(())
		}
		"inspect" => launch(),
		"store" => {
			Command::new(windows_tool("explorer.exe")?)
				.arg("https://betterdiscord.app/themes")
				.spawn()?;
			Ok(())
		}
		"all" => {
			let on = input["on"].as_bool().unwrap_or_default();
			for name in &names {
				prefs["themes"][name] = json!(on)
			}
			if names.is_empty() {
				prefs["themes"]["bundled"] = json!(on)
			}
			save(prefs)
		}
		"toggle" if file == "bundled" && names.is_empty() || names.iter().any(|n| n == file) => {
			prefs["themes"][file] = json!(!enabled(&prefs, file));
			save(prefs)
		}
		"edit" if names.iter().any(|n| n == file) => {
			Command::new(windows_tool("System32/notepad.exe")?)
				.arg(dir().join(file))
				.spawn()?;
			Ok(())
		}
		"archive" if names.iter().any(|n| n == file) => {
			let dest = dir().join("Removed");
			fs::create_dir_all(&dest)?;
			let target = dest.join(file);
			if target.exists() {
				return Err(io::Error::other("A copy already exists in Removed."));
			}
			fs::rename(dir().join(file), target)?;
			reload();
			Ok(())
		}
		_ => Err(io::Error::other("Theme list changed. Reload and try again.")),
	}
}
fn placement(owner: HWND) -> Option<Value> {
	let (_, stamp) = (*POSITION.lock().ok()?)?;

	let [_, _, w, _] = (*ANCHOR.lock().ok()?)?;
	let [left, top, width, height] = (*CONTENT.lock().ok()?)?;
	let [cx, cy, cw, ch] = (*CLOSE.lock().ok()?)?;
	let root = *ROOT.lock().ok()?;
	if root.is_some_and(|t| t.saturating_duration_since(stamp) > Duration::from_millis(220)) {
		crate::cursor::refresh(true);
		std::thread::sleep(Duration::from_millis(90));
		let mut position = POSITION.lock().ok()?;
		if position.is_some_and(|(_, last)| last == stamp) {
			*position = None;
			*ANCHOR.lock().ok()? = None;
			return None;
		}
	}
	let mut origin = POINT::default();
	let scale = unsafe {
		if IsIconic(owner) != 0 || IsWindowVisible(owner) == 0 || ClientToScreen(owner, &mut origin) == 0 {
			return None;
		}
		GetDpiForWindow(owner).max(96) as f32 / 96.
	};
	let header = (top - cy - ch / 2.) * 2.;
	if !(24.0..=96.).contains(&header) || w < 80. || height < 100. || width < 180. {
		return None;
	}

	Some(
		json!({"owner":owner as usize,"scale":scale,"origin":[origin.x,origin.y],"body":[left,top-header,width,height+header],"close":[cx,cy,cw,ch],"header":header}),
	)
}
fn serve(owner: HWND) -> io::Result<()> {
	use std::io::{BufRead, BufReader, Write};
	use std::process::Stdio;
	let mut child = Command::new(inspector_exe()?)
		.arg("--phoenix-settings")
		.stdin(Stdio::piped())
		.stdout(Stdio::piped())
		.spawn()?;
	let mut writer = child.stdin.take().unwrap();
	let reader = child.stdout.take().unwrap();
	let (tx, rx) = std::sync::mpsc::channel();
	std::thread::spawn(move || {
		for line in BufReader::new(reader).lines().map_while(Result::ok) {
			if let Ok(request) = serde_json::from_str::<Value>(&line)
				&& tx.send(request).is_err()
			{
				break;
			}
		}
	});
	let mut last = Value::Null;
	let mut revision = None;
	let mut updated = Instant::now();
	let mut previous = Value::Null;
	while unsafe { IsWindow(owner) != 0 } && child.try_wait()?.is_none() {
		let place = placement(owner).unwrap_or(Value::Null);
		let mut refresh = last.is_null() && !place.is_null();
		if place != last {
			if place.is_null() {
				sidebar::hide();
			}
			writeln!(writer, "{}", json!({"position":place}))?;
			last = place;
		}
		if sidebar::dismissed() && !last.is_null() {
			writeln!(writer, "{}", json!({"page":0}))?;
		}
		let appearance = *APPEARANCE.lock().unwrap();
		let version = (super::VERSION.load(Ordering::Acquire), appearance);
		if !last.is_null()
			&& revision != Some(version)
			&& let Some(sheets) = crate::style::settings_sheets(appearance)
		{
			writeln!(
				writer,
				"{}",
				json!({"sheets":sheets,"light":appearance.page.is_some_and(|p|p[2]>0.5)})
			)?;
			revision = Some(version);
		}
		for request in rx.try_iter() {
			if let Some(hwnd) = request["sidebar"].as_u64() {
				sidebar::attach(hwnd as HWND, child.id());
				continue;
			}
			if matches!(request["op"].as_str(), Some("read-css" | "save-css")) {
				match edit_css(&request) {
					Ok(css) => writeln!(writer, "{}", json!({"css":css}))?,
					Err(e) => writeln!(writer, "{}", json!({"error":e.to_string()}))?,
				}
				continue;
			}
			if let Err(e) = command(&request) {
				writeln!(writer, "{}", json!({"error":e.to_string()}))?;
			}
			refresh = true;
		}
		if refresh || (!last.is_null() && updated.elapsed() > Duration::from_secs(2)) {
			let next = model();
			if refresh || next != previous {
				writeln!(writer, "{}", json!({"model":next}))?;
				previous = next;
			}
			updated = Instant::now();
		}
		std::thread::sleep(Duration::from_millis(if last.is_null() { 100 } else { 8 }));
	}
	Ok(())
}
pub(super) fn observe(name: &str, addr: usize, out: *mut u8) {
	if !READY.load(Ordering::Acquire) {
		return;
	}
	if name == "workspace" && addr != 0 {
		*ROOT.lock().unwrap() = Some(Instant::now());
	}
	if name.starts_with("user-settings-")
		&& let Some((_, stamp)) = POSITION.lock().unwrap().as_mut()
	{
		*stamp = Instant::now();
	}
	if addr != 0 && matches!(name, "user-settings-content" | "user-settings-close") {
		let dst = if name == "user-settings-content" {
			&CONTENT
		} else {
			&CLOSE
		};
		*dst.lock().unwrap() = inspector::rect(addr, std::mem::offset_of!(gpui::Hitbox, bounds));
	}
	if name == "user-settings-sidebar-scroller"
		&& addr != 0
		&& let Some(bounds) = inspector::rect(addr, std::mem::offset_of!(gpui::Hitbox, bounds))
	{
		*POSITION.lock().unwrap() = Some((bounds, Instant::now()));
	}
	if name != "us-Developer" {
		return;
	}
	// Reserve a layout slot independently of user theme enablement.
	let margin = std::mem::offset_of!(gpui::Style, margin.top);
	unsafe {
		out.add(margin).cast::<u32>().write_unaligned(0);
		out.add(margin + 4).cast::<f32>().write_unaligned(ROOM);
	}
	if addr != 0
		&& let Some(bounds) = inspector::rect(addr, std::mem::offset_of!(gpui::Hitbox, bounds))
	{
		*ANCHOR.lock().unwrap() = Some(bounds);
		let viewport = *POSITION.lock().unwrap();
		if let Some((side, _)) = viewport {
			sidebar::place(bounds, side)
		}
	}
}
pub(super) fn init() {
	if let Ok(bytes) = fs::read(dir().join("windows-settings.json"))
		&& let Ok(p) = serde_json::from_slice::<Value>(&bytes)
		&& p.is_object()
		&& (p["themes"].is_null() || p["themes"].is_object())
	{
		*PREFS.lock().unwrap() = p;
	}
	crate::cursor::find_window();
	let parent = crate::cursor::main_window() as isize;
	if parent == 0 {
		return;
	}
	std::thread::spawn(move || {
		if inspector_exe().is_err() {
			return;
		}
		READY.store(true, Ordering::Release);
		while unsafe { IsWindow(parent as HWND) != 0 } {
			if POSITION.lock().unwrap().is_some() {
				if let Err(e) = serve(parent as HWND) {
					crate::d3d::log_line(&format!("settings host: {e}"));
				}
				sidebar::hide();
				READY.store(false, Ordering::Release);
				crate::cursor::refresh(true);
				break;
			}
			std::thread::sleep(Duration::from_millis(100));
		}
	});
}
#[test]
fn respects_disabled_files_and_explicit_choices() {
	let mut p = json!({});
	assert!(enabled(&p, "a.theme.css"));
	assert!(!enabled(&p, "b.theme.css.disabled"));
	p["themes"]["a.theme.css"] = json!(false);
	p["themes"]["b.theme.css.disabled"] = json!(true);
	assert!(!enabled(&p, "a.theme.css"));
	assert!(enabled(&p, "b.theme.css.disabled"));
}

fn inspector_exe() -> io::Result<PathBuf> {
	let mut buf = vec![0u16; 32768];
	let len = unsafe { GetModuleFileNameW(module(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
	if len == 0 || len >= buf.len() {
		return Err(io::Error::last_os_error());
	}
	let exe = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len])).with_file_name("bd-inspector.exe");
	if !exe.is_file() {
		return Err(io::Error::other(
			"Place bd-inspector.exe beside betterdiscord_windows.dll.",
		));
	}
	Ok(exe)
}

fn theme_info(file: &str, prefs: &Value) -> Value {
	use std::io::Read;
	let name = file
		.trim_end_matches(".disabled")
		.trim_end_matches(".theme.css")
		.trim_end_matches(".native");
	let mut theme = json!({"name":name,"file":file,"enabled":enabled(prefs,file)});
	if file == "bundled" {
		theme["name"] = json!("Nocturne (bundled)");
		return theme;
	}
	let Ok(f) = fs::File::open(dir().join(file)) else {
		return theme;
	};
	let mut header = Vec::new();
	let _ = f.take(16384).read_to_end(&mut header);
	for line in String::from_utf8_lossy(&header).lines().take(64) {
		let line = line.trim().trim_start_matches(['/', '*']).trim();
		if let Some((key, value)) = line.strip_prefix('@').and_then(|l| l.split_once(char::is_whitespace))
			&& matches!(key, "name" | "author" | "version" | "description")
			&& !value.trim().is_empty()
		{
			theme[key] = json!(value.trim().trim_end_matches("*/").trim());
		}
	}
	theme
}
