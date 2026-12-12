//! Window background image (prototype).
//!
//! No shaders: when the root quad of a frame is uploaded, the next draw call first copies a
//! pre-scaled picture into the render target with `CopySubresourceRegion`. A theme then makes
//! the panels translucent (`background-color` with alpha) and the picture shows through.
//!
//! The picture is `background.png`, `.jpg` or `.jpeg` in `%APPDATA%\BetterDiscord Phoenix`,
//! or the file named by `BD_BACKGROUND`.
use crate::d3d::log_line;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

static FRAME_PAINTED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static PENDING: AtomicBool = AtomicBool::new(false);
/// Root quad size seen with the last upload; only a render target of this size is painted.
static ROOT: Mutex<(u32, u32)> = Mutex::new((0, 0));

struct Scaled {
	device: usize,
	width: u32,
	height: u32,
	format: u32,
	texture: usize,
}

struct State {
	source: Option<image::RgbaImage>,
	loaded: bool,
	scaled: Vec<Scaled>,
}

static STATE: Mutex<State> = Mutex::new(State { source: None, loaded: false, scaled: Vec::new() });

const FORMATS_BGRA: [u32; 3] = [87, 90, 91];
const FORMATS_RGBA: [u32; 3] = [27, 28, 29];

fn picture_path() -> Option<PathBuf> {
	if let Some(path) = std::env::var_os("BD_BACKGROUND") {
		return Some(PathBuf::from(path));
	}
	let dir = PathBuf::from(std::env::var_os("APPDATA")?).join("BetterDiscord Phoenix");
	["background.png", "background.jpg", "background.jpeg"].iter().map(|n| dir.join(n)).find(|p| p.exists())
}

fn load(state: &mut State) {
	if state.loaded {
		return;
	}
	state.loaded = true;
	let Some(path) = picture_path() else { return };
	match image::open(&path) {
		Ok(img) => {
			log_line(&format!("background: loaded {} ({}x{})", path.display(), img.width(), img.height()));
			state.source = Some(img.to_rgba8());
		}
		Err(error) => log_line(&format!("background: cannot read {}: {error}", path.display())),
	}
}

/// Called when a frame's root quad is uploaded.
pub fn root_uploaded(w: f32, h: f32) {
	read_skip();
	DRAW_NO.store(0, Ordering::Relaxed);
	FRAME_PAINTED.lock().unwrap().clear();
	TRACE_FRAMES.fetch_add(1, Ordering::Relaxed);
	TRACE_DRAWS.store(0, Ordering::Relaxed);
	let mut state = STATE.lock().unwrap();
	load(&mut state);
	if state.source.is_some() {
		*ROOT.lock().unwrap() = (w as u32, h as u32);
		PENDING.store(true, Ordering::Release);
	}
}

unsafe fn slot(object: *mut c_void, index: usize) -> usize {
	unsafe { *(*(object as *const *const usize)).add(index) }
}

unsafe fn release(object: *mut c_void) {
	unsafe {
		if object.is_null() {
			return;
		}
		let f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(slot(object, 2));
		f(object);
	}
}

#[repr(C)]
#[derive(Default)]
struct Texture2dDesc {
	width: u32,
	height: u32,
	mips: u32,
	array: u32,
	format: u32,
	sample_count: u32,
	sample_quality: u32,
	usage: u32,
	bind: u32,
	cpu: u32,
	misc: u32,
}

#[repr(C)]
struct SubresourceData {
	data: *const c_void,
	pitch: u32,
	slice: u32,
}

/// Runs in front of every draw call; cheap unless a root quad was just uploaded.
pub unsafe fn before_draw(context: *mut c_void, args: [u32; 4]) -> bool {
	trace_draw(context, args);
	let skip = SKIP.load(Ordering::Relaxed);
	let skipped = skip != 0 && (DRAW_NO.fetch_add(1, Ordering::Relaxed) + 1 == skip || skip == 999);
	if PENDING.load(Ordering::Acquire) {
		unsafe { paint(context) };
	}
	if !skipped {
		unsafe { fix_blend(context) };
	}
	!skipped
}

static BLEND: Mutex<usize> = Mutex::new(0);
static BLEND_FIXED: AtomicBool = AtomicBool::new(false);
static RESTORE: Mutex<Option<(usize, [f32; 4], u32)>> = Mutex::new(None);

/// Some of Phoenix's passes (the opaque fills) draw with blending off, which would overwrite the picture
/// with a translucent panel's own colour. Those draws into the window get an alpha-blend state borrowed from
/// one of Phoenix's own blended draws.
unsafe fn fix_blend(context: *mut c_void) {
	unsafe {
		if !STATE.lock().unwrap().source.is_some() {
			return;
		}
		let get: unsafe extern "system" fn(*mut c_void, *mut *mut c_void, *mut f32, *mut u32) = std::mem::transmute(slot(context, 91));
		let mut state = std::ptr::null_mut();
		let (mut factor, mut mask) = ([0f32; 4], 0u32);
		get(context, &mut state, factor.as_mut_ptr(), &mut mask);
		let mut enabled = false;
		if !state.is_null() {
			let get_desc: unsafe extern "system" fn(*mut c_void, *mut [u32; 66]) = std::mem::transmute(slot(state, 7));
			let mut desc = [0u32; 66];
			get_desc(state, &mut desc);
			enabled = desc[2] != 0;
		}
		let mut cache = BLEND.lock().unwrap();
		if enabled {
			let add_ref: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(slot(state, 1));
			add_ref(state);
			if *cache != 0 {
				release(*cache as *mut c_void);
			}
			*cache = state as usize;
			release(state);
			return;
		}
		if *cache == 0 {
			release(state);
			return;
		}
		let get_targets: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut *mut c_void) = std::mem::transmute(slot(context, 89));
		let mut view = std::ptr::null_mut();
		get_targets(context, 1, &mut view, std::ptr::null_mut());
		if view.is_null() {
			release(state);
			return;
		}
		let get_resource: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = std::mem::transmute(slot(view, 7));
		let mut target = std::ptr::null_mut();
		get_resource(view, &mut target);
		release(view);
		let main = !target.is_null() && FRAME_PAINTED.lock().unwrap().contains(&(target as usize));
		release(target);
		if !main {
			release(state);
			return;
		}
		let set: unsafe extern "system" fn(*mut c_void, *mut c_void, *const f32, u32) = std::mem::transmute(slot(context, 35));
		set(context, *cache as *mut c_void, factor.as_ptr(), mask);
		*RESTORE.lock().unwrap() = Some((state as usize, factor, mask));
		BLEND_FIXED.store(true, Ordering::Relaxed);
	}
}

/// Puts back the blend state `fix_blend` replaced.
pub unsafe fn restore_blend(context: *mut c_void) {
	unsafe {
		let Some((state, factor, mask)) = RESTORE.lock().unwrap().take() else { return };
		BLEND_FIXED.store(false, Ordering::Relaxed);
		let set: unsafe extern "system" fn(*mut c_void, *mut c_void, *const f32, u32) = std::mem::transmute(slot(context, 35));
		set(context, state as *mut c_void, factor.as_ptr(), mask);
		release(state as *mut c_void);
	}
}

static SKIP: AtomicU32 = AtomicU32::new(0);
static DRAW_NO: AtomicU32 = AtomicU32::new(0);

/// Debug: with `BD_TRACE_DRAWS` set, the number in `logs\skip-draw.txt` is a draw index (1-based,
/// counted from each frame's root quad) that is not issued, to find which draw covers the picture.
fn read_skip() {
	static STARTED: AtomicBool = AtomicBool::new(false);
	if std::env::var_os("BD_TRACE_DRAWS").is_none() || STARTED.swap(true, Ordering::Relaxed) {
		return;
	}
	let Some(path) = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("BetterDiscord Phoenix").join("logs").join("skip-draw.txt")) else { return };
	std::thread::spawn(move || {
		loop {
			let value = std::fs::read_to_string(&path).ok().and_then(|t| t.trim().parse::<u32>().ok()).unwrap_or(0);
			if SKIP.swap(value, Ordering::Relaxed) != value {
				log_line(&format!("skip draw {value}"));
				crate::cursor::force_redraw();
			}
			std::thread::sleep(std::time::Duration::from_millis(200));
		}
	});
}

/// The first scissor rect and viewport bound to the context, as (left, top, right, bottom) and (x, y, w, h).
unsafe fn clip_state(context: *mut c_void) -> (Option<[i32; 4]>, [f32; 4]) {
	unsafe {
		let get_scissors: unsafe extern "system" fn(*mut c_void, *mut u32, *mut [i32; 4]) = std::mem::transmute(slot(context, 96));
		let mut count = 4u32;
		let mut rects = [[0i32; 4]; 4];
		get_scissors(context, &mut count, rects.as_mut_ptr());
		let get_viewports: unsafe extern "system" fn(*mut c_void, *mut u32, *mut [f32; 6]) = std::mem::transmute(slot(context, 95));
		let mut vcount = 1u32;
		let mut viewport = [0f32; 6];
		get_viewports(context, &mut vcount, &mut viewport);
		((count > 0).then_some(rects[0]), [viewport[0], viewport[1], viewport[2], viewport[3]])
	}
}

unsafe fn paint(context: *mut c_void) -> bool {
	unsafe {
		let mut painted = false;
		let get_targets: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut *mut c_void) = std::mem::transmute(slot(context, 89));
		let mut view = std::ptr::null_mut();
		get_targets(context, 1, &mut view, std::ptr::null_mut());
		if view.is_null() {
			return false;
		}
		let get_resource: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = std::mem::transmute(slot(view, 7));
		let mut target = std::ptr::null_mut();
		get_resource(view, &mut target);
		release(view);
		if target.is_null() {
			return false;
		}
		let get_desc: unsafe extern "system" fn(*mut c_void, *mut Texture2dDesc) = std::mem::transmute(slot(target, 10));
		let mut desc = Texture2dDesc::default();
		get_desc(target, &mut desc);
		let (root_w, root_h) = *ROOT.lock().unwrap();
		static LOGGED: AtomicBool = AtomicBool::new(false);
		let fits = desc.width >= 800 && desc.height >= 500 && desc.width.abs_diff(root_w) <= 64 && desc.height.abs_diff(root_h) <= 64;
		if !fits && !LOGGED.swap(true, Ordering::Relaxed) {
			log_line(&format!("background: target {}x{} format {} does not fit root {root_w}x{root_h}", desc.width, desc.height, desc.format));
		}
		if fits && (FORMATS_BGRA.contains(&desc.format) || FORMATS_RGBA.contains(&desc.format)) {
			// Phoenix renders partial redraws into window-sized offscreen layers that are composited
			// opaquely over the window, so every such target gets the picture under its scissor, once a frame.
			let (scissor, _) = clip_state(context);
			let full = scissor.is_none_or(|[l, t, r, b]| r - l >= root_w as i32 - 2 && b - t >= root_h as i32 - 2);
			let first = {
				let mut done = FRAME_PAINTED.lock().unwrap();
				if done.contains(&(target as usize)) {
					false
				} else {
					done.push(target as usize);
					true
				}
			};
			if first {
				if let Some(texture) = scaled_texture(context, &desc) {
					let copy: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32, u32, *mut c_void, u32, *const c_void) = std::mem::transmute(slot(context, 46));
					match scissor {
						Some([l, t, r, b]) if !full && r > l && b > t => {
							let region = [l.max(0) as u32, t.max(0) as u32, 0u32, (r as u32).min(desc.width), (b as u32).min(desc.height), 1u32];
							copy(context, target, 0, region[0], region[1], 0, texture as *mut c_void, 0, region.as_ptr() as *const c_void);
						}
						_ => copy(context, target, 0, 0, 0, 0, texture as *mut c_void, 0, std::ptr::null()),
					}
					painted = true;
				}
			}
		}
		release(target);
		painted
	}
}

/// The picture scaled to cover `desc`, as a GPU texture of the same format, built once per size.
unsafe fn scaled_texture(context: *mut c_void, desc: &Texture2dDesc) -> Option<usize> {
	unsafe {
		let get_device: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = std::mem::transmute(slot(context, 3));
		let mut device = std::ptr::null_mut();
		get_device(context, &mut device);
		if device.is_null() {
			return None;
		}
		release(device);
		let mut state = STATE.lock().unwrap();
		if let Some(hit) = state.scaled.iter().find(|s| s.device == device as usize && s.width == desc.width && s.height == desc.height && s.format == desc.format) {
			return Some(hit.texture);
		}
		let source = state.source.as_ref()?;
		let (w, h) = (desc.width, desc.height);
		let scale = (w as f32 / source.width() as f32).max(h as f32 / source.height() as f32);
		let (sw, sh) = (((source.width() as f32 * scale).ceil() as u32).max(w), ((source.height() as f32 * scale).ceil() as u32).max(h));
		let resized = image::imageops::resize(source, sw, sh, image::imageops::FilterType::Triangle);
		let (ox, oy) = ((sw - w) / 2, (sh - h) / 2);
		let bgra = FORMATS_BGRA.contains(&desc.format);
		let mut pixels = Vec::with_capacity((w * h * 4) as usize);
		for y in 0..h {
			for x in 0..w {
				let p = resized.get_pixel(ox + x, oy + y).0;
				pixels.extend_from_slice(&if bgra { [p[2], p[1], p[0], 255] } else { [p[0], p[1], p[2], 255] });
			}
		}
		let spec = Texture2dDesc { width: w, height: h, mips: 1, array: 1, format: desc.format, sample_count: 1, usage: 0, ..Default::default() };
		let init = SubresourceData { data: pixels.as_ptr().cast(), pitch: w * 4, slice: 0 };
		let create: unsafe extern "system" fn(*mut c_void, *const Texture2dDesc, *const SubresourceData, *mut *mut c_void) -> i32 = std::mem::transmute(slot(device, 5));
		let mut texture = std::ptr::null_mut();
		let hr = create(device, &spec, &init, &mut texture);
		if hr < 0 || texture.is_null() {
			log_line(&format!("background: CreateTexture2D {w}x{h} format {} failed {hr:#x}", desc.format));
			return None;
		}
		log_line(&format!("background: painting {w}x{h} (format {})", desc.format));
		state.scaled.push(Scaled { device: device as usize, width: w, height: h, format: desc.format, texture: texture as usize });
		Some(texture as usize)
	}
}

static TRACE_FRAMES: AtomicU32 = AtomicU32::new(0);
static TRACE_DRAWS: AtomicU32 = AtomicU32::new(0);

/// Debug: with `BD_TRACE_DRAWS` set, lists every draw of the first frames after a root upload
/// with its render target, to find which draw paints over the picture.
unsafe fn trace_draw(context: *mut c_void, args: [u32; 4]) {
	unsafe {
		if std::env::var_os("BD_TRACE_DRAWS").is_none() {
			return;
		}
		survey_targets(context, args);
		let frame = TRACE_FRAMES.load(Ordering::Relaxed);
		if frame == 0 || frame > 40 || TRACE_DRAWS.fetch_add(1, Ordering::Relaxed) >= 120 {
			return;
		}
		let get_targets: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut *mut c_void) = std::mem::transmute(slot(context, 89));
		let mut view = std::ptr::null_mut();
		get_targets(context, 1, &mut view, std::ptr::null_mut());
		let mut size = (0, 0, 0, 0);
		if !view.is_null() {
			let get_resource: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = std::mem::transmute(slot(view, 7));
			let mut target = std::ptr::null_mut();
			get_resource(view, &mut target);
			if !target.is_null() {
				let get_desc: unsafe extern "system" fn(*mut c_void, *mut Texture2dDesc) = std::mem::transmute(slot(target, 10));
				let mut desc = Texture2dDesc::default();
				get_desc(target, &mut desc);
				size = (desc.width, desc.height, desc.format, target as usize);
				release(target);
			}
			release(view);
		}
		let (scissor, viewport) = clip_state(context);
		log_line(&format!(
			"draw f{frame} #{} scissor {scissor:?} viewport {viewport:?} args {args:?} target {}x{} fmt {} res {:#x}",
			TRACE_DRAWS.load(Ordering::Relaxed),
			size.0,
			size.1,
			size.2,
			size.3
		));
	}
}

static TARGETS: Mutex<Vec<(u32, u32, u32, usize)>> = Mutex::new(Vec::new());

/// Debug: logs each distinct render target (size, format, resource) that any draw hits, so
/// offscreen passes and extra swapchains show up with their first draw.
unsafe fn survey_targets(context: *mut c_void, args: [u32; 4]) {
	unsafe {
		let get_targets: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut *mut c_void) = std::mem::transmute(slot(context, 89));
		let mut view = std::ptr::null_mut();
		get_targets(context, 1, &mut view, std::ptr::null_mut());
		if view.is_null() {
			log_line("target none (draw without render target)");
			return;
		}
		let get_resource: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = std::mem::transmute(slot(view, 7));
		let mut target = std::ptr::null_mut();
		get_resource(view, &mut target);
		release(view);
		if target.is_null() {
			return;
		}
		let get_desc: unsafe extern "system" fn(*mut c_void, *mut Texture2dDesc) = std::mem::transmute(slot(target, 10));
		let mut desc = Texture2dDesc::default();
		get_desc(target, &mut desc);
		let key = (desc.width, desc.height, desc.format, target as usize);
		release(target);
		let mut seen = TARGETS.lock().unwrap();
		if seen.len() < 200 && !seen.contains(&key) {
			seen.push(key);
			let (scissor, viewport) = clip_state(context);
			log_line(&format!(
				"target {}x{} fmt {} bind {:#x} usage {} res {:#x} first draw args {args:?} scissor {scissor:?} viewport {viewport:?}",
				key.0, key.1, key.2, desc.bind, desc.usage, key.3
			));
		}
	}
}

const PROBES: [(u32, u32, &str); 4] = [(700, 620, "chat-grey"), (700, 200, "chat-up"), (1300, 500, "members"), (200, 450, "side-grey")];
static PROBE_LAST: Mutex<[u32; 4]> = Mutex::new([0; 4]);
static PROBE_STAGING: Mutex<(usize, usize)> = Mutex::new((0, 0));

/// Debug: after each draw into a window-sized target, reads four pixels back and logs the ones the
/// draw changed, which names the draw that paints each region.
pub unsafe fn after_draw(context: *mut c_void, args: [u32; 4]) {
	unsafe {
		if std::env::var_os("BD_TRACE_DRAWS").is_none() || TRACE_FRAMES.load(Ordering::Relaxed) == 0 || TRACE_FRAMES.load(Ordering::Relaxed) > 1_000_000 {
			return;
		}
		let get_targets: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut *mut c_void) = std::mem::transmute(slot(context, 89));
		let mut view = std::ptr::null_mut();
		get_targets(context, 1, &mut view, std::ptr::null_mut());
		if view.is_null() {
			return;
		}
		let get_resource: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = std::mem::transmute(slot(view, 7));
		let mut target = std::ptr::null_mut();
		get_resource(view, &mut target);
		release(view);
		if target.is_null() {
			return;
		}
		let get_desc: unsafe extern "system" fn(*mut c_void, *mut Texture2dDesc) = std::mem::transmute(slot(target, 10));
		let mut desc = Texture2dDesc::default();
		get_desc(target, &mut desc);
		let (root_w, root_h) = *ROOT.lock().unwrap();
		if desc.width < 800 || desc.width.abs_diff(root_w) > 64 || desc.height.abs_diff(root_h) > 64 || !FORMATS_BGRA.contains(&desc.format) {
			release(target);
			return;
		}
		let get_device: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = std::mem::transmute(slot(context, 3));
		let mut device = std::ptr::null_mut();
		get_device(context, &mut device);
		let mut staging = PROBE_STAGING.lock().unwrap();
		if staging.0 != device as usize {
			let spec = Texture2dDesc { width: 4, height: 4, mips: 1, array: 1, format: desc.format, sample_count: 1, usage: 3, cpu: 0x20000, ..Default::default() };
			let create: unsafe extern "system" fn(*mut c_void, *const Texture2dDesc, *const SubresourceData, *mut *mut c_void) -> i32 = std::mem::transmute(slot(device, 5));
			let mut texture = std::ptr::null_mut();
			if create(device, &spec, std::ptr::null(), &mut texture) < 0 || texture.is_null() {
				release(device);
				release(target);
				return;
			}
			*staging = (device as usize, texture as usize);
		}
		release(device);
		let texture = staging.1 as *mut c_void;
		let copy: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32, u32, *mut c_void, u32, *const c_void) = std::mem::transmute(slot(context, 46));
		let map: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32, *mut [usize; 3]) -> i32 = std::mem::transmute(slot(context, 14));
		let unmap: unsafe extern "system" fn(*mut c_void, *mut c_void, u32) = std::mem::transmute(slot(context, 15));
		let (scissor, _) = clip_state(context);
		dump_target(context, target, &desc, scissor);
		let mut last = PROBE_LAST.lock().unwrap();
		for (i, (x, y, name)) in PROBES.iter().enumerate() {
			let region = [*x, *y, 0u32, *x + 1, *y + 1, 1u32];
			copy(context, texture, 0, 0, 0, 0, target, 0, region.as_ptr() as *const c_void);
			let mut mapped = [0usize; 3];
			if map(context, texture, 0, 1, 0, &mut mapped) >= 0 && mapped[0] != 0 {
				let value = *(mapped[0] as *const u32);
				unmap(context, texture, 0);
				if value != last[i] {
					last[i] = value;
					log_line(&format!(
						"probe f{} draw #{} {name} ({x},{y}) bgra {:#010x} args {args:?} scissor {scissor:?} blendfix {} res {:#x}",
						TRACE_FRAMES.load(Ordering::Relaxed),
						TRACE_DRAWS.load(Ordering::Relaxed),
						value,
						BLEND_FIXED.load(Ordering::Relaxed),
						target as usize
					));
				}
			}
		}
		release(target);
	}
}

static DUMP_STAGING: Mutex<(usize, usize)> = Mutex::new((0, 0));
static DUMP_STATE: Mutex<(u32, u32, u32)> = Mutex::new((0, 0, 0));

/// Debug (while logs\\dump.flag exists, under BD_TRACE_DRAWS): writes quarter-size BMPs of the window-sized target after every draw of a few
/// partial-redraw frames. Pixels with alpha below 255 are tinted magenta.
unsafe fn dump_target(context: *mut c_void, target: *mut c_void, desc: &Texture2dDesc, scissor: Option<[i32; 4]>) {
	unsafe {
		let flag = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("BetterDiscord Phoenix").join("logs").join("dump.flag"));
		if !flag.is_some_and(|f| f.exists()) {
			return;
		}
		let frame = TRACE_FRAMES.load(Ordering::Relaxed);
		let partial = scissor.is_some_and(|[l, _, r, _]| r - l < desc.width as i32 - 100);
		let mut state = DUMP_STATE.lock().unwrap();
		if !partial || frame < 60 || state.2 >= 220 || (state.0 != frame && state.1 >= 8) {
			return;
		}
		if state.0 != frame {
			state.0 = frame;
			state.1 += 1;
		}
		state.2 += 1;
		let get_device: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = std::mem::transmute(slot(context, 3));
		let mut device = std::ptr::null_mut();
		get_device(context, &mut device);
		let mut staging = DUMP_STAGING.lock().unwrap();
		if staging.0 != device as usize {
			let spec = Texture2dDesc { width: desc.width, height: desc.height, mips: 1, array: 1, format: desc.format, sample_count: 1, usage: 3, cpu: 0x20000, ..Default::default() };
			let create: unsafe extern "system" fn(*mut c_void, *const Texture2dDesc, *const SubresourceData, *mut *mut c_void) -> i32 = std::mem::transmute(slot(device, 5));
			let mut texture = std::ptr::null_mut();
			if create(device, &spec, std::ptr::null(), &mut texture) < 0 || texture.is_null() {
				release(device);
				return;
			}
			*staging = (device as usize, texture as usize);
		}
		release(device);
		let texture = staging.1 as *mut c_void;
		let copy_resource: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) = std::mem::transmute(slot(context, 47));
		let map: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32, *mut [usize; 3]) -> i32 = std::mem::transmute(slot(context, 14));
		let unmap: unsafe extern "system" fn(*mut c_void, *mut c_void, u32) = std::mem::transmute(slot(context, 15));
		copy_resource(context, texture, target);
		let mut mapped = [0usize; 3];
		if map(context, texture, 0, 1, 0, &mut mapped) < 0 || mapped[0] == 0 {
			return;
		}
		let (w, h) = (desc.width as usize / 4, desc.height as usize / 4);
		let mut bmp = Vec::with_capacity(54 + w * h * 3);
		let size = (54 + w * h * 3) as u32;
		bmp.extend_from_slice(b"BM");
		bmp.extend_from_slice(&size.to_le_bytes());
		bmp.extend_from_slice(&[0; 4]);
		bmp.extend_from_slice(&54u32.to_le_bytes());
		bmp.extend_from_slice(&40u32.to_le_bytes());
		bmp.extend_from_slice(&(w as i32).to_le_bytes());
		bmp.extend_from_slice(&(h as i32).to_le_bytes()); // bottom-up
		bmp.extend_from_slice(&1u16.to_le_bytes());
		bmp.extend_from_slice(&24u16.to_le_bytes());
		bmp.extend_from_slice(&[0; 24]);
		for row in (0..h).rev() {
			let line = (mapped[0] + row * 4 * mapped[1]) as *const u8;
			for col in 0..w {
				let px = line.add(col * 16);
				let (mut b, mut g, mut r, a) = (*px as u32, *px.add(1) as u32, *px.add(2) as u32, *px.add(3) as u32);
				if a < 255 {
					r = (r + 255) / 2;
					g /= 2;
					b = (b + 255) / 2;
				}
				bmp.extend_from_slice(&[b as u8, g as u8, r as u8]);
			}
		}
		unmap(context, texture, 0);
		if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
			let dir = PathBuf::from(dir).join("BetterDiscord Phoenix").join("logs").join("dump");
			let _ = std::fs::create_dir_all(&dir);
			let name = format!("f{frame:04}_n{:03}_{:x}_s{}.bmp", state.2, target as usize & 0xffff, scissor.map(|s| format!("{}-{}-{}-{}", s[0], s[1], s[2], s[3])).unwrap_or_default());
			let _ = std::fs::write(dir.join(name), bmp);
		}
	}
}
