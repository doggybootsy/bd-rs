//! Pass-through sniffer on `ID3D11DeviceContext::Map` and `Unmap`.
//!
//! The D3D11 runtime shares one vtable between contexts of a class, so patching
//! two slots reaches Phoenix's contexts without knowing any Phoenix address.
//! Structured buffers (what GPUI uploads its quads as) are logged by shape.
#![allow(non_snake_case, non_camel_case_types)]
use std::collections::HashMap;
use std::ffi::c_void;
use std::io::Write;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, MEM_COMMIT, VirtualQuery};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

const D3D_DRIVER_TYPE_HARDWARE: i32 = 1;
const D3D_FEATURE_LEVEL_11_0: i32 = 0xB000;
const D3D11_SDK_VERSION: u32 = 7;

#[repr(C)]
struct D3D11_MAPPED_SUBRESOURCE {
	pData: *mut c_void,
	row_pitch: u32,
	depth_pitch: u32,
}

#[link(name = "d3d11", kind = "raw-dylib")]
unsafe extern "system" {
	fn D3D11CreateDevice(
		adapter: *mut c_void,
		driver_type: i32,
		software: *mut c_void,
		flags: u32,
		levels: *const i32,
		level_count: u32,
		sdk_version: u32,
		device: *mut *mut c_void,
		level: *mut i32,
		context: *mut *mut c_void,
	) -> i32;
}

const MAP: usize = 14;
const UNMAP: usize = 15;
const UPDATE_SUBRESOURCE: usize = 48;
const DRAW_INSTANCED: usize = 21;
static UNMAP_CALLS: AtomicUsize = AtomicUsize::new(0);
static UNMAP_DATA: AtomicUsize = AtomicUsize::new(0);
static UPDATE_CALLS: AtomicUsize = AtomicUsize::new(0);
static OWN: Mutex<Vec<usize>> = Mutex::new(Vec::new());
const RESOURCE_GET_TYPE: usize = 7;
const BUFFER_GET_DESC: usize = 10;
const DIMENSION_BUFFER: u32 = 1;
const MISC_STRUCTURED: u32 = 0x40;

static MAP_CALLS: AtomicUsize = AtomicUsize::new(0);

pub fn log_line(line: &str) {
	let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("BetterDiscord Phoenix/logs");
	if let Ok(mut log) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("d3d-sniff.log")) {
		let _ = writeln!(log, "{line}");
	}
}
static MAPPED: Mutex<Option<HashMap<usize, usize>>> = Mutex::new(None);
static SEEN: Mutex<Option<HashMap<(u32, u32), u32>>> = Mutex::new(None);

#[repr(C)]
#[derive(Default)]
struct BufferDesc {
	byte_width: u32,
	usage: u32,
	bind_flags: u32,
	cpu_access: u32,
	misc_flags: u32,
	stride: u32,
}

type MapFn = unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32, *mut D3D11_MAPPED_SUBRESOURCE) -> i32;
type UpdateFn = unsafe extern "system" fn(*mut c_void, *mut c_void, u32, *const c_void, *const c_void, u32, u32);
type UnmapFn = unsafe extern "system" fn(*mut c_void, *mut c_void, u32);
type DrawFn = unsafe extern "system" fn(*mut c_void, u32, u32, u32, u32);

unsafe fn slot(object: *mut c_void, index: usize) -> usize {
	unsafe { *(*(object as *const *const usize)).add(index) }
}

/// The resource dimension, and the buffer description if it is a buffer.
unsafe fn shape(resource: *mut c_void) -> (u32, Option<BufferDesc>) {
	unsafe {
		let get_type: unsafe extern "system" fn(*mut c_void, *mut u32) = std::mem::transmute(slot(resource, RESOURCE_GET_TYPE));
		let mut dimension = 0;
		get_type(resource, &mut dimension);
		if dimension != DIMENSION_BUFFER {
			return (dimension, None);
		}
		let get_desc: unsafe extern "system" fn(*mut c_void, *mut BufferDesc) = std::mem::transmute(slot(resource, BUFFER_GET_DESC));
		let mut desc = BufferDesc::default();
		get_desc(resource, &mut desc);
		(dimension, Some(desc))
	}
}

unsafe fn map_with(real: MapFn, this: *mut c_void, resource: *mut c_void, sub: u32, kind: u32, flags: u32, out: *mut D3D11_MAPPED_SUBRESOURCE) -> i32 {
	unsafe {
		let hr = real(this, resource, sub, kind, flags, out);
		// the first calls show whether Phoenix reaches this vtable at all
		let n = MAP_CALLS.fetch_add(1, Ordering::Relaxed);
		if n < 6 {
			let (dimension, desc) = shape(resource);
			match desc {
				Some(d) => log_line(&format!(
					"Map #{n}: buffer bytes {} stride {} misc {:#x} usage {} bind {:#x} kind {kind}",
					d.byte_width, d.stride, d.misc_flags, d.usage, d.bind_flags
				)),
				None => log_line(&format!("Map #{n}: resource dimension {dimension} kind {kind}")),
			}
		}
		if hr >= 0 && !out.is_null() && !(*out).pData.is_null() {
			MAPPED.lock().unwrap().get_or_insert_default().insert(resource as usize, (*out).pData as usize);
		}
		hr
	}
}

unsafe fn unmap_with(real: UnmapFn, this: *mut c_void, resource: *mut c_void, sub: u32) {
	unsafe {
		UNMAP_CALLS.fetch_add(1, Ordering::Relaxed);
		let data = MAPPED.lock().unwrap().get_or_insert_default().remove(&(resource as usize));
		if data.is_some() {
			UNMAP_DATA.fetch_add(1, Ordering::Relaxed);
		}
		if let Some(data) = data
			&& let (_, Some(desc)) = shape(resource)
		{
			if desc.misc_flags & MISC_STRUCTURED != 0 && desc.stride == 160 && desc.byte_width % 160 == 0 {
				recolor_rows(data as *mut u32, desc.byte_width as usize / 160);
			}
			if desc.misc_flags & MISC_STRUCTURED != 0 && desc.stride == 112 && desc.byte_width % 112 == 0 {
				recolor_glyphs(data as *mut u32, desc.byte_width as usize / 112);
			}
			if desc.misc_flags & MISC_STRUCTURED != 0 && desc.stride != 0 {
				if matches!(desc.stride, 96 | 112 | 120 | 160) && desc.byte_width % desc.stride == 0
					&& let Some(clips) = crate::background::list_clips() {
					let words = std::slice::from_raw_parts_mut(data as *mut u32, desc.byte_width as usize / 4);
					if desc.stride == 96 {
						crate::background::images(words);
					}
					clips.apply_batch(words, desc.stride as usize / 4);
				}
				sniff(&desc, data as *const u8);
			} else if desc.bind_flags & 0x4 != 0 {
				if matches!(desc.byte_width, 48 | 64) {
					let words = &*(data as *const [u32; 12]);
					crate::background::draw_constants(this, [words[4], words[5]], words[10]);
				}
				sniff_constants(&desc, data as *const u8);
			}
		}
		real(this, resource, sub)
	}
}

unsafe fn update_with(real: UpdateFn, this: *mut c_void, resource: *mut c_void, sub: u32, dst_box: *const c_void, src: *const c_void, row: u32, depth: u32) {
	unsafe {
		real(this, resource, sub, dst_box, src, row, depth);
		let n = UPDATE_CALLS.fetch_add(1, Ordering::Relaxed);
		let (dimension, desc) = shape(resource);
		if n < 6 {
			match &desc {
				Some(d) => log_line(&format!("UpdateSubresource #{n}: buffer bytes {} stride {} misc {:#x} usage {} bind {:#x} box {}", d.byte_width, d.stride, d.misc_flags, d.usage, d.bind_flags, !dst_box.is_null())),
				None => log_line(&format!("UpdateSubresource #{n}: resource dimension {dimension}")),
			}
		}
		if let Some(d) = desc
			&& d.misc_flags & MISC_STRUCTURED != 0
			&& d.stride != 0
			&& dst_box.is_null()
			&& !src.is_null()
		{
			sniff(&d, src as *const u8);
		}
	}
}

/// Constant buffers: hex/float rows of the first uploads, plus a few later ones
/// so a hover change shows up between dumps.
static FRAME: AtomicUsize = AtomicUsize::new(0);
static SURVEY: Mutex<Vec<[u32; 8]>> = Mutex::new(Vec::new());
static ROWS_SEEN: Mutex<Vec<[u32; 5]>> = Mutex::new(Vec::new());

/// Logs each distinct visible quad in the sidebar column, with the frame it first appeared in.
unsafe fn survey(q: *const u32, frame: usize) {
	unsafe {
		let f = |i: usize| f32::from_bits(*q.add(i));
		let (x, w, h) = (f(2), f(4), f(5));
		if w < 40.0 || h < 24.0 || *q.add(10) != 0 || f(15) < 0.5 {
			return;
		}
		let key = [*q.add(2), *q.add(3), *q.add(4), *q.add(5), *q.add(12), *q.add(13), *q.add(14), *q.add(15)];
		let mut seen = SURVEY.lock().unwrap();
		if seen.len() >= 300 || seen.contains(&key) {
			return;
		}
		seen.push(key);
		log_line(&format!(
			"quad f{frame} x {x} y {} w {w} h {h} hsla {:.3} {:.3} {:.3} {:.3} radii {} mask {} {} {} {}",
			f(3), f(12), f(13), f(14), f(15), f(32), f(6), f(7), f(8), f(9)
		));
	}
}

static TALL_SEEN: Mutex<Vec<[u32; 6]>> = Mutex::new(Vec::new());

/// Logs each distinct tall panel-like quad (before and after restyling) with its border words,
/// to see which quads make up the members column.
unsafe fn log_tall(q: *const u32, stage: &str) {
	unsafe {
		let f = |i: usize| f32::from_bits(*q.add(i));
		if f(4) < 150.0 || f(5) < 200.0 || f(15) <= 0.0 || *q.add(10) != 0 {
			return;
		}
		let key = [*q.add(2), *q.add(3), *q.add(4), *q.add(5), *q.add(12 + (stage.len() as usize % 4)), stage.len() as u32];
		let mut seen = TALL_SEEN.lock().unwrap();
		if seen.len() >= 120 || seen.contains(&key) {
			return;
		}
		seen.push(key);
		log_line(&format!(
			"tall {stage} x {} y {} w {} h {} fill {:.3} {:.3} {:.3} {:.2} border {:.3} {:.3} {:.3} {:.2} widths {} {} {} {} radii {} {} {} {} mask {} {} {} {}",
			f(2), f(3), f(4), f(5), f(12), f(13), f(14), f(15), f(28), f(29), f(30), f(31), f(36), f(37), f(38), f(39),
			f(32), f(33), f(34), f(35), f(6), f(7), f(8), f(9)
		));
	}
}

static POINT_SEEN: Mutex<Vec<[u32; 7]>> = Mutex::new(Vec::new());

/// Every quad (in draw order) covering a point just inside the members column's left edge.
unsafe fn log_point(q: *const u32, index: usize) {
	unsafe {
		let f = |i: usize| f32::from_bits(*q.add(i));
		let (px, py) = (1220.0, 300.0);
		if !(f(2) <= px && px < f(2) + f(4) && f(3) <= py && py < f(3) + f(5)) || f(15) <= 0.0 {
			return;
		}
		let key = [index as u32, *q.add(2), *q.add(4), *q.add(12), *q.add(13), *q.add(14), *q.add(15)];
		let mut seen = POINT_SEEN.lock().unwrap();
		if seen.len() >= 150 || seen.contains(&key) {
			return;
		}
		seen.push(key);
		log_line(&format!(
			"point #{index} type {:#x} x {} y {} w {} h {} fill {:.3} {:.3} {:.3} {:.2} border {:.3} {:.3} {:.3} {:.2} widths {} {} radii {} words10 {:#x} {:#x} 11 {:#x} 16-19 {:.2} {:.2} {:.2} {:.2} 20-27 {:.2} {:.2} {:.2} {:.2}",
			*q, f(2), f(3), f(4), f(5), f(12), f(13), f(14), f(15), f(28), f(29), f(30), f(31), f(36), f(37), f(32),
			*q.add(10), *q.add(11), *q.add(1), f(16), f(17), f(18), f(19), f(20), f(21), f(22), f(23)
		));
	}
}

static MAP_KEYS: Mutex<Vec<[u32; 6]>> = Mutex::new(Vec::new());

static MAP_ON: AtomicBool = AtomicBool::new(false);

/// While `quad-map.flag` exists in the profile's log folder, every solid quad is painted its
/// own colour, to see what is what. Checked on each rescan.
fn map_mode() -> bool {
	MAP_ON.load(Ordering::Relaxed)
}

fn check_map_flag() {
	let flag = std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join("BetterDiscord Phoenix").join("logs").join("quad-map.flag"));
	let on = flag.is_some_and(|f| f.exists());
	if MAP_ON.swap(on, Ordering::Relaxed) != on {
		log_line(&format!("quad map mode {}", if on { "on" } else { "off" }));
		crate::cursor::force_redraw();
	}
}

pub(crate) fn hsl_hex(h: f32, s: f32, l: f32) -> String {
	let a = s * l.min(1.0 - l);
	let k = |n: f32| {
		let k = (n + h * 12.0) % 12.0;
		let c = l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
		(c * 255.0).round() as u8
	};
	format!("#{:02x}{:02x}{:02x}", k(0.0), k(8.0), k(4.0))
}

/// Each position and size gets its own map colour; the log names each one.
unsafe fn map_quad(q: *mut u32) {
	unsafe {
		let f = |k: usize| f32::from_bits(*q.add(k));
		let key = [*q.add(2), *q.add(3), *q.add(4), *q.add(5), 0, 0];
		let index = {
			let mut keys = MAP_KEYS.lock().unwrap();
			match keys.iter().position(|k| *k == key) {
				Some(i) => i,
				None => {
					keys.push(key);
					let i = keys.len() - 1;
					let (h, l) = palette(i);
					log_line(&format!(
						"map #{i} {} x {} y {} w {} h {} was hsla {:.3} {:.3} {:.3} {:.2} radius {}",
						hsl_hex(h, 1.0, l), f(2), f(3), f(4), f(5), f(12), f(13), f(14), f(15), f(32)
					));
					i
				}
			}
		};
		let (h, l) = palette(index);
		for (k, v) in [h, 1.0, l, 1.0].iter().enumerate() {
			*q.add(12 + k) = v.to_bits();
		}
	}
}

/// Hues spread by the golden ratio, in three lightnesses.
fn palette(i: usize) -> (f32, f32) {
	((i as f32 * 0.381_966).fract(), [0.5, 0.32, 0.68][(i / 12) % 3])
}

static TOKENS_SEEN: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// Phoenix reuses a few colours for everything: surface greys, its blurple (solid and
/// translucent), mention gold, and one translucent grey laid over things for every hover
/// and press. The theme names each.
fn token_id(hsla: [f32; 4], w: f32, h: f32) -> Option<&'static str> {
	let is = |h: f32, s: f32, l: f32| (hsla[0] - h).abs() < 0.004 && (hsla[1] - s).abs() < 0.004 && (hsla[2] - l).abs() < 0.004;
	if hsla[3] <= 0.0 {
		return None;
	}
	if is(0.667, 0.040, 0.608) {
		Some("overlay")
	} else if is(0.108, 1.0, 0.459) && w == 2.0 && h >= 16.0 {
		Some("mention-bar")
	} else if is(0.110, 1.000, 0.486) {
		Some(if hsla[3] >= 0.99 { "mention-bar" } else { "mention" })
	} else if is(0.653, 0.856, 0.647) {
		Some(if hsla[3] >= 0.99 { "accent" } else { "accent-soft" })
	} else if hsla[2] > 0.93 && hsla[3] < 0.5 {
		Some("overlay-light")
	} else if (0.64..0.66).contains(&hsla[0]) && (0.03..0.09).contains(&hsla[1]) && (0.28..0.45).contains(&hsla[2]) && hsla[3] >= 0.99 && h <= 5.0 && w >= 40.0 {
		Some("divider")
	} else if (0.64..0.66).contains(&hsla[0]) && (0.03..0.09).contains(&hsla[1]) && (0.28..0.45).contains(&hsla[2]) && hsla[3] >= 0.99 && w <= 9.0 && h >= 40.0 {
		Some("scrollbar")
	} else if is(0.633, 0.068, 0.143) {
		Some("bg-profile")
	} else if is(0.639, 0.064, 0.184) {
		Some("bg-profile-card")
	} else if is(0.667, 0.053, 0.075) {
		Some("bg-tertiary")
	} else if is(0.667, 0.071, 0.110) {
		Some("bg-primary")
	} else if is(0.667, 0.059, 0.133) {
		Some("bg-secondary")
	} else if is(0.667, 0.059, 0.167) {
		Some("bg-menu")
	} else if is(0.667, 0.065, 0.151) {
		Some("bg-floating")
	} else {
		None
	}
}

fn inset_mention([left, top, width, height]: [f32; 4], margins: [u32; 4]) -> [f32; 4] {
	let [above, right, below, start] = margins.map(|value| value as f32);
	let above = above.min((height - below - 22.0).max(0.0));
	if width <= start + right || height <= above + below {
		return [left, top, width, height];
	}
	[left + start, top + above, width - start - right, height - above - below]
}

#[test]
fn mention_highlight_leaves_avatar_and_short_messages_visible() {
	let gold = [0.108, 1.0, 0.459, 1.0];
	assert_eq!(token_id(gold, 2.0, 240.0), Some("mention-bar"));
	assert_eq!(token_id(gold, 24.0, 24.0), None);
	let margins = [24, 16, 0, 72];
	assert_eq!(inset_mention([375.0, 381.0, 730.0, 402.0], margins), [447.0, 405.0, 642.0, 378.0]);
	assert_eq!(inset_mention([375.0, 381.0, 730.0, 22.0], margins), [447.0, 381.0, 642.0, 22.0]);
}

/// Paints a quad by its original colour. The translucent tokens keep Discord's alpha unless
/// the theme gives its own.
unsafe fn restyle_token(q: *mut u32) {
	unsafe {
		let hsla = [f32::from_bits(*q.add(12)), f32::from_bits(*q.add(13)), f32::from_bits(*q.add(14)), f32::from_bits(*q.add(15))];
		let width = f32::from_bits(*q.add(4));
		let height = f32::from_bits(*q.add(5));
		let Some(id) = fill_token(hsla, width, height) else {
			log_unmapped(q, hsla);
			return;
		};
		let Some(style) = crate::style::node_style(id, 0) else { return };
		if id == "mention" && style.margins != [0; 4] {
			let bounds = [2, 3, 4, 5].map(|index| f32::from_bits(*q.add(index)));
			for (index, value) in inset_mention(bounds, style.margins).into_iter().enumerate() {
				*q.add(2 + index) = value.to_bits();
			}
		}
		{
			let mut seen = TOKENS_SEEN.lock().unwrap();
			if !seen.contains(&id) {
				seen.push(id);
				log_line(&format!("token #{id} was hsla {hsla:?} -> {:?}", style.hsla));
			}
		}
		// Fading quads and the translucent tokens keep Discord's alpha unless the theme gives its own.
		let translucent = (hsla[3] < 0.99 && id != "profile-backdrop") || matches!(id, "overlay" | "accent-soft" | "mention" | "overlay-light");
		let alpha = if translucent && style.hsla[3] >= 0.999 { hsla[3] } else { style.hsla[3] };
		for (k, value) in [style.hsla[0], style.hsla[1], style.hsla[2], alpha].iter().enumerate() {
			*q.add(12 + k) = value.to_bits();
		}
		if let Some(radius) = style.radius {
			for corner in 32..36 {
				*q.add(corner) = radius.to_bits();
			}
		}
		if matches!(id, "overlay" | "overlay-light") && width > 20.0 && height > 20.0 {
			crate::hover::event(|| format!("{id} {},{} {width}x{height} alpha {} -> {alpha}", f32::from_bits(*q.add(2)), f32::from_bits(*q.add(3)), hsla[3]));
		}
	}
}

fn fill_token(hsla: [f32; 4], width: f32, height: f32) -> Option<&'static str> {
	if width == 300.0 && height >= 350.0 && hsla == [0.0, 0.0, 0.0, 0.6] {
		Some("profile-backdrop")
	} else {
		token_id(hsla, width, height)
	}
}

type PaintedPanels = Vec<(&'static str, [u32; 8])>;

/// Phoenix repeats a panel's quad many times (and nests several for one panel); stacked translucent
/// copies would add up to opaque, so each look (same id, bounds and clip) is painted once per frame.
unsafe fn dedupe_translucent(q: *mut u32, id: &'static str, painted: &mut PaintedPanels) {
	unsafe {
		if crate::background::baked_fill(id, f32::from_bits(*q.add(14)), f32::from_bits(*q.add(15))) {
			*q.add(15) = 0;
			return;
		}
		if f32::from_bits(*q.add(15)) >= 0.99 {
			return;
		}
		let key = (id, [2, 3, 4, 5, 6, 7, 8, 9].map(|k| *q.add(k)));
		if painted.contains(&key) {
			crate::hover::event(|| format!("suppressed {id} {:?}", key.1.map(f32::from_bits)));
			*q.add(15) = 0f32.to_bits();
		} else if painted.len() < 400 {
			painted.push(key);
		}
	}
}

#[test]
fn repeated_panel_is_suppressed_only_within_the_same_upload() {
	let mut quad = [0u32; 40];
	quad[14] = 0.1f32.to_bits();
	for _ in 0..3 {
		let mut painted = PaintedPanels::new();
		for expected in [0.5, 0.0] {
			quad[15] = 0.5f32.to_bits();
			unsafe { dedupe_translucent(quad.as_mut_ptr(), "sidebar-nav", &mut painted) };
			assert_eq!(f32::from_bits(quad[15]), expected);
		}
	}
}

static UNMAPPED_SEEN: Mutex<Vec<[i32; 4]>> = Mutex::new(Vec::new());

/// Logs each colour no token claims, once, with one example quad, so browsing the app
/// lists what still needs a name.
unsafe fn log_unmapped(q: *mut u32, hsla: [f32; 4]) {
	unsafe {
		let f = |k: usize| f32::from_bits(*q.add(k));
		if hsla[3] < 0.02 || f(4) < 2.0 || f(5) < 2.0 {
			return;
		}
		let key = [(hsla[0] * 500.0) as i32, (hsla[1] * 200.0) as i32, (hsla[2] * 200.0) as i32, (hsla[3] * 20.0) as i32];
		let mut seen = UNMAPPED_SEEN.lock().unwrap();
		if seen.len() < 600 && !seen.contains(&key) {
			seen.push(key);
			log_line(&format!(
				"unmapped hsla {:.3} {:.3} {:.3} {:.2} x {} y {} w {} h {} radius {}",
				hsla[0], hsla[1], hsla[2], hsla[3], f(2), f(3), f(4), f(5), f(32)
			));
		}
	}
}

static SURFACES_SEEN: Mutex<Vec<(&'static str, u32)>> = Mutex::new(Vec::new());

/// Names the big solid quads Phoenix paints for each region, by where and how big they are.
/// Each name is the id Nocturne's rules use for that region.
fn surface_id(x: f32, y: f32, w: f32, h: f32, radius: f32, token: Option<&str>) -> Option<&'static str> {
	if matches!(token, Some("bg-floating" | "bg-menu")) {
		return None;
	}
	let near = |a: f32, b: f32| (a - b).abs() <= 1.5;
	let panel_top = |top: f32| near(y, top) || (matches!(token, Some("bg-primary" | "bg-tertiary")) && near(y, top + 37.0));
	if x == 0.0 && y == 0.0 && w >= 800.0 && h >= 500.0 {
		Some("root")
	} else if (60.0..=80.0).contains(&x) && panel_top(33.0) && (240.0..=420.0).contains(&w) && h >= 400.0 {
		Some("sidebar-nav")
	} else if (300.0..=500.0).contains(&x) && (panel_top(33.0) || panel_top(82.0)) && w >= 440.0 && h >= 400.0 {
		Some("chat-messages-section")
	} else if x >= 600.0 && panel_top(82.0) && (200.0..=420.0).contains(&w) && h >= 400.0 {
		Some("members-list")
	} else if token == Some("bg-profile") && (308.0..=510.0).contains(&x) && y >= 300.0 && w >= 320.0 && (h == 56.0 || h == 58.0) {
		Some(if h >= 57.0 { "composer-edge" } else { "composer-field" })
	} else if (2.0..=14.0).contains(&x) && (300.0..=480.0).contains(&w) && (50.0..=66.0).contains(&h) && (radius > 0.0 || token == Some("bg-secondary")) {
		Some("user-panels")
	} else {
		None
	}
}

#[test]
fn streamer_banner_shifts_panel_origins() {
	assert_eq!(surface_id(73.0, 70.0, 302.0, 803.0, 0.0, Some("bg-tertiary")), Some("sidebar-nav"));
	for (top, token) in [(69.0, "bg-tertiary"), (70.0, "bg-primary"), (119.0, "bg-primary")] {
		assert_eq!(surface_id(375.0, top, 1011.0, 873.0 - top, 0.0, Some(token)), Some("chat-messages-section"));
	}
	assert_eq!(surface_id(1026.0, 119.0, 360.0, 754.0, 0.0, Some("bg-primary")), Some("members-list"));
	assert_eq!(surface_id(1026.0, 119.0, 360.0, 754.0, 0.0, Some("bg-floating")), None);
}

#[test]
fn compact_and_wide_chat_layouts() {
	for (left, width) in [(375.0, 624.0), (432.0, 771.0)] {
		assert_eq!(surface_id(73.0, 33.0, left - 73.0, 767.0, 0.0, Some("bg-tertiary")), Some("sidebar-nav"));
		assert_eq!(surface_id(left, 82.0, width + 16.0, 718.0, 0.0, Some("bg-primary")), Some("chat-messages-section"));
		assert_eq!(surface_id(left + 8.0, 734.0, width, 58.0, 0.0, Some("bg-profile")), Some("composer-edge"));
		assert_eq!(surface_id(left + 9.0, 735.0, width - 2.0, 56.0, 8.0, Some("bg-profile")), Some("composer-field"));
	}
	assert_eq!(surface_id(447.0, 519.0, 280.0, 56.0, 0.0, Some("bg-floating")), None);
}

#[test]
fn popup_fills_are_not_wallpaper_panels() {
	for (left, top, width, height, token) in [
		(662.0, 81.0, 420.0, 683.0, "bg-floating"),
		(592.0, 353.0, 496.0, 426.0, "bg-primary"),
		(600.0, 113.0, 500.0, 680.0, "bg-primary"),
		(40.0, 40.0, 1306.0, 774.0, "bg-primary"),
		(114.0, 86.0, 220.0, 499.0, "bg-menu"),
		(824.0, 720.0, 200.0, 70.0, "bg-menu"),
	] {
		assert_eq!(surface_id(left, top, width, height, 0.0, Some(token)), None);
	}
	assert_eq!(surface_id(1121.0, 82.0, 265.0, 772.0, 0.0, Some("bg-primary")), Some("members-list"));
	assert_eq!(surface_id(8.0, 788.0, 359.0, 58.0, 0.0, Some("bg-secondary")), Some("user-panels"));
	assert_eq!(fill_token([0.0, 0.0, 0.0, 0.6], 300.0, 578.0), Some("profile-backdrop"));
	assert_ne!(fill_token([0.0, 0.0, 0.0, 0.6], 1386.0, 854.0), Some("profile-backdrop"));
}

fn inset_surface([x, y, w, h]: [f32; 4], margins: [u32; 4]) -> [f32; 4] {
	let [top, right, bottom, left] = margins.map(|n| n as f32);
	[x + left, y + top, (w - left - right).max(0.), (h - top - bottom).max(0.)]
}

#[test]
fn members_surface_preserves_gutters_across_widths() {
	for width in [265., 360.] {
		let [x, y, w, h] = inset_surface([1461. - width, 82., width, 791.], [0, 5, 10, 5]);
		assert_eq!((x + w, y + h), (1456., 863.));
	}
}

unsafe fn restyle_surface(q: *mut u32, id: &'static str, bounds: [f32; 4]) {
	unsafe {
		let Some(style) = crate::style::surface_style(id, 0) else { return };
		let tag = (id, bounds[2].to_bits() ^ bounds[0].to_bits());
		{
			let mut seen = SURFACES_SEEN.lock().unwrap();
			if seen.len() < 40 && !seen.contains(&tag) {
				seen.push(tag);
				log_line(&format!("surface #{id} x {} y {} w {} h {} -> hsla {:?}", bounds[0], bounds[1], bounds[2], bounds[3], style.hsla));
			}
		}
		if style.has_fill {
			for (k, value) in style.hsla.iter().enumerate() {
				*q.add(12 + k) = value.to_bits();
			}
		}
		// `border-radius` rounds the panel; the window colour shows in the corners
		if let Some(radius) = style.radius {
			for k in 32..36 {
				*q.add(k) = radius.to_bits();
			}
		}
		apply_border(q, &style);
		if id == "members-list" && std::env::var_os("BD_DEBUG_MEMBERS").is_some() {
			// debug: tint each members quad's border by its x so a screenshot shows which one is visible
			let colour: [f32; 4] = if bounds[0] < 1150.0 { [0.0, 1.0, 0.5, 1.0] } else if bounds[0] < 1200.0 { [0.333, 1.0, 0.5, 1.0] } else { [0.167, 1.0, 0.5, 1.0] };
			for (k, v) in colour.iter().enumerate() {
				*q.add(28 + k) = v.to_bits();
			}
			for k in 36..40 {
				*q.add(k) = 3.0f32.to_bits();
			}
		}
	}
}

/// Writes the theme's border onto a quad: colour in words 28-31, widths in 36-39.
unsafe fn apply_border(q: *mut u32, style: &crate::style::RowStyle) {
	unsafe {
		let Some((colour, width)) = style.border else { return };
		for (k, v) in colour.iter().enumerate() {
			*q.add(28 + k) = v.to_bits();
		}
		for k in 36..40 {
			*q.add(k) = width.to_bits();
		}
	}
}

fn row_alpha(native: f32, themed: f32) -> f32 {
	themed * (native / 0.16).clamp(0.0, 1.0)
}

#[test]
fn overlapping_row_fades_preserve_animation_progress() {
	for hz in [60, 120, 240] {
		let frames = hz / 10;
		for frame in 0..=frames {
			let incoming = 0.16 * frame as f32 / frames as f32;
			let outgoing = 0.16 - incoming;
			assert!((row_alpha(incoming, 0.8) + row_alpha(outgoing, 0.8) - 0.8).abs() < 0.00001);
			assert_eq!(row_alpha(0.2, 0.8), 0.8);
		}
	}
}

#[test]
fn friends_body_tracks_window_and_theme_insets() {
	for width in [1461, 1463, 1100] {
		let column = [370, 33, width, 873];
		let fits = |r| friends_body(column, r, [0, 10, 0, 5], [5, 0, 10, 0]);
		assert!(fits([375., 87., width as f32 - 385., 776.]));
		assert!(!fits([375., 87., 360., 776.]));
		assert!(!fits([375., 38., width as f32 - 385., 49.]));
	}
}

fn friends_body([left, top, right, bottom]: [u32; 4], [x, y, w, h]: [f32; 4], margins: [u32; 4], padding: [u32; 4]) -> bool {
	let near = |a: f32, b: u32| (a - b as f32).abs() <= 1.0;
	y > top as f32 + padding[0] as f32 && y < bottom as f32
		&& near(x - margins[3] as f32 - padding[3] as f32, left)
		&& near(x + w + margins[1] as f32 + padding[1] as f32, right)
		&& near(y + h + margins[2] as f32 + padding[2] as f32, bottom)
}

fn composer_fade([x, y, w, h]: [f32; 4], [left, top, width, height]: [f32; 4], padding: [u32; 4]) -> bool {
	let [_, east, _, west] = padding.map(|v| v as f32);
	// The backing can extend into the field. Its outer edges follow the
	// composer padding, even when the scroll viewport has a different origin.
	h > 0. && h < height && y <= top + 1. && y + h >= top - 1.
		&& x >= left - west - 1. && x <= left + 1.
		&& x + w >= left + width - 1. && x + w <= left + width + east + 1.
}

#[test]
fn composer_fade_tracks_field_instead_of_scroll_mask() {
	let field = [375., 684., 593., 58.];
	let matches = |rect| composer_fade(rect, field, [5, 5, 10, 5]);
	assert!(matches([370., 679., 603., 16.]));
	assert!(matches([375., 674., 593., 16.]));
	assert!(!matches([370., 630., 603., 16.]));
	assert!(!matches([370., 679., 96., 16.]));
	assert!(!matches([370., 679., 603., 78.]));
}

// Coalesce a run into one background draw when its viewport is shared.
// With split damage, retain each mask and draw disjoint slices instead.
fn round_message_groups(words: &mut [u32], field: [f32; 4], gap: u32, fill: [f32; 4], corners: [f32; 4]) -> usize {
	let mut rows = Vec::new();
	let limit = field[1] - gap as f32;
	for (i, q) in words.chunks_exact(40).enumerate() {
		if q[10] != 0 || !q[12..16].iter().zip(fill).all(|(&bits, value)| (f32::from_bits(bits) - value).abs() < 0.0001) { continue; }
		let [x, y, w, h] = [2, 3, 4, 5].map(|k| f32::from_bits(q[k]));
		if (x - field[0]).abs() <= 0.5 && (w - field[2]).abs() <= 0.5 && h > 0. && y < field[1] {
			rows.push((i, y, y + h));
		}
	}
	rows.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
	let mut joins = 0;
	let mut i = 0;
	while i < rows.len() {
		let (_, top, mut bottom) = rows[i];
		let mut end = i + 1;
		while end < rows.len() {
			let (_, y, next) = rows[end];
			if y == rows[end - 1].1 && next == bottom {
				// Duplicate geometry with disjoint damage masks.
			} else if (bottom - y).abs() <= 0.5 {
				bottom = next;
				joins += 1;
			} else {
				break;
			}
			end += 1;
		}
		let run = &rows[i..end];
		let first = run.iter().map(|r| r.0).min().unwrap();
		let shared = run.len() > 1 && run.iter().all(|&(index, _, _)| {
			words[index * 40 + 6..index * 40 + 10] == words[first * 40 + 6..first * 40 + 10]
		});
		for &(index, y, row_end) in run {
			let q = &mut words[index * 40..][..40];
			if shared && index != first {
				q[5] = 0;
				q[15] = 0;
				continue;
			}
			let (y, row_end) = if shared { (top, bottom) } else { (y, row_end) };
			let mask_top = f32::from_bits(q[7]);
			let mask_end = mask_top + f32::from_bits(q[9]);
			let start = mask_top.max(y);
			q[3] = top.to_bits();
			q[5] = (bottom - top).to_bits();
			q[7] = start.to_bits();
			q[9] = (mask_end.min(row_end).min(limit) - start).max(0.).to_bits();
			q[32..36].copy_from_slice(&corners.map(f32::to_bits));
		}
		i = end;
	}
	joins
}

#[test]
fn shared_viewport_submits_one_background_per_native_group() {
	let mut words = [0; 40 * 4];
	let fill = [0., 0., 0., 0.8f32];
	for (q, (y, h)) in words.chunks_exact_mut(40).zip([(389., 92.), (481., 26.), (524., 70.), (594., 52.)]) {
		q[2..10].copy_from_slice(&[375., y, 593., h, 375., 82., 593., 613.].map(f32::to_bits));
		q[12..16].copy_from_slice(&fill.map(f32::to_bits));
	}
	assert_eq!(round_message_groups(&mut words, [375., 684., 593., 58.], 5, fill, [10.; 4]), 2);
	let visible: Vec<_> = words.chunks_exact(40).filter(|q| q[5] != 0)
		.map(|q| [q[3], q[5], q[7], q[9]].map(f32::from_bits)).collect();
	assert_eq!(visible, [[389., 118., 389., 118.], [524., 122., 524., 122.]]);
}

#[test]
fn message_groups_share_bounds_but_never_overlap_their_masks() {
	let mut words = [0; 40 * 5];
	let fill = [0., 0., 0., 0.8f32];
	for (q, (y, h)) in words.chunks_exact_mut(40).zip([(381., 26.), (289., 92.), (424., 70.), (672., 48.), (381., 26.)]) {
		q[2..10].copy_from_slice(&[375., y, 593., h, 375., 82., 593., 613.].map(f32::to_bits));
		q[12..16].copy_from_slice(&fill.map(f32::to_bits));
	}
	words[9] = 310f32.to_bits();
	words[167] = 392f32.to_bits();
	assert_eq!(round_message_groups(&mut words, [375., 684., 593., 58.], 5, fill, [10.; 4]), 1);
	for (q, expected) in words.chunks_exact(40).zip([
		[289., 118., 381., 11.], [289., 118., 289., 92.], [424., 70., 424., 70.],
		[672., 48., 672., 7.], [289., 118., 392., 15.],
	]) {
		assert_eq!([q[3], q[5], q[7], q[9]], expected.map(f32::to_bits));
		assert_eq!(q[32..36], [10f32.to_bits(); 4]);
	}
}

unsafe fn recolor_rows(quads: *mut u32, count: usize) {
	unsafe {
		let frame = FRAME.fetch_add(1, Ordering::Relaxed);
		let pointer = crate::cursor::logical();
		crate::hover::event(|| format!("upload {frame}"));
		let mut painted = PaintedPanels::new();
		let mut panels = crate::background::Panels::default();
		let mut messages = Vec::new();
		let mut composer = None;
		let mut field = None;
		for i in 0..count {
			let q = quads.add(i * 40);
			survey(q, frame);
			log_tall(q, "before");
			log_point(q, i);
			let f = |k: usize| f32::from_bits(*q.add(k));
			let (x, y, w, h) = (f(2), f(3), f(4), f(5));
			if w == h && f(32) > 0. {
				crate::background::welcome_icon([x, y, w, h], f(32));
			}
			if *q.add(10) == 0 && token_id([f(12), f(13), f(14), f(15)], w, h) == Some("mention") {
				messages.push([x, y, x + w, y + h].map(|value| value.round() as u32));
			}
			if map_mode() && *q.add(10) == 0 && f(15) > 0.0 && w >= 2.0 && h >= 2.0 {
				map_quad(q);
				continue;
			}
			// GPUI may have already applied the translucent account fill.
			// Read its live position without recolouring it or applying alpha twice.
			if *q.add(10) == 0 && (0.0..0.99).contains(&f(15))
				&& surface_id(x, y, w, h, f(32), None) == Some("user-panels")
				&& let Some(style) = crate::style::node_style("user-panels", 0)
				&& style.hsla.iter().enumerate().all(|(k, value)| (f(12 + k) - value).abs() < 0.0001)
			{
				panels.record("user-panels", [x, y, w, h], f(14), f(15));
			}
			if *q.add(10) == 0 && f(15) >= 0.99 {
				let token = token_id([f(12), f(13), f(14), f(15)], w, h);
				if token == Some("bg-primary")
					&& let Some(column) = panels.friends_column()
					&& let Some(parent) = crate::style::node_style("friends-main", 0)
					&& friends_body(column, [x, y, w, h], parent.margins, parent.padding)
					&& let Some(body) = crate::style::node_style("friends-body", 0)
				{
					if crate::background::bake_friends([x, y, w, h]) {
						*q.add(15) = 0;
						continue;
					}
					restyle_surface(q, "friends-body", [x, y, w, h]);
					for (k, radius) in body.corners.iter().enumerate() {
						*q.add(32 + k) = radius.to_bits();
					}
					continue;
				}
				if let Some(id) = surface_id(x, y, w, h, f(32), token) {
					if id == "composer-edge" && composer.is_none() {
						composer = Some([x, w].map(|value| value.round() as u32));
						field = Some([x, y, w, h]);
					}
					// The native member surface is drawn over its parent. Keep
					// the original bounds for content clipping and inset only the fill.
					if id == "members-list"
						&& let Some(style) = crate::style::node_style(id, 0)
						&& style.margins != [0; 4]
					{
						panels.record(id, [x, y, w, h], 0., 0.);
						if crate::background::is_friends() {
							// Active Now shares the already tinted Friends body.
							*q.add(15) = 0;
							continue;
						}
						restyle_surface(q, id, [x, y, w, h]);
						let rect = inset_surface([x, y, w, h], style.margins);
						for k in 0..4 {
							*q.add(2 + k) = rect[k].to_bits();
							*q.add(32 + k) = style.corners[k].to_bits();
						}
						dedupe_translucent(q, id, &mut painted);
						log_tall(q, "after");
						continue;
					}
					restyle_surface(q, id, [x, y, w, h]);
					if panels.record(id, [x, y, w, h], f(14), f(15)) {
						*q.add(15) = 0;
						continue;
					}
					if id == "root" {
						painted.clear();
						crate::background::root_uploaded(w, h);
					}
					dedupe_translucent(q, id, &mut painted);
					log_tall(q, "after");
					continue;
				}
			}
			if !(60.0..=440.0).contains(&x) || !(300.0..=440.0).contains(&w) || !(28.0..=40.0).contains(&h) || *q.add(10) != 0
				|| token_id([f(12), f(13), f(14), f(15)], w, h) != Some("overlay") {
				if *q.add(10) == 0 {
					restyle_token(q);
				}
				continue;
			}
			// Discord paints the open channel at alpha 0.2; a hover only animates up to about 0.16.
			let selected = f(15) >= 0.19;
			let hovered = !selected || pointer.is_some_and(|[px, py]| px >= x && px < x + w && py >= y && py < y + h);
			crate::hover::event(|| format!("row {x},{y} {w}x{h} alpha {} hover {hovered} selected {selected}", f(15)));
			let key = [*q.add(2), *q.add(3), *q.add(4), *q.add(5), hovered as u32 | (selected as u32) << 1];
			{
				let mut seen = ROWS_SEEN.lock().unwrap();
				if seen.len() < 60 && !seen.contains(&key) {
					seen.push(key);
					log_line(&format!(
						"row quad x {x} y {y} w {w} h {h} hovered {hovered} selected {selected} was hsla {} {} {} {}",
						f(12), f(13), f(14), f(15)
					));
				}
			}
			let Some(mut style) = crate::style::row_style(hovered, selected) else { continue };
			style.hsla[3] = row_alpha(f(15), style.hsla[3]);
			for (k, value) in style.hsla.iter().enumerate() {
				*q.add(12 + k) = value.to_bits();
			}
			if let Some(radius) = style.radius {
				for k in 32..36 {
					*q.add(k) = radius.to_bits();
				}
			}
			apply_border(q, &style);
		}
		if let Some(field) = field
			&& let Some(group) = crate::style::node_style("message-group", 0)
		{
			let gap = crate::style::node_style("chat-panel", 0).map_or(0, |s| s.margins[2]);
			let joins = round_message_groups(std::slice::from_raw_parts_mut(quads, count * 40), field, gap, group.hsla, group.corners);
			if joins > 0 {
				static FIRST: std::sync::Once = std::sync::Once::new();
				FIRST.call_once(|| log_line(&format!("messages: joined {joins} adjacent rows")));
			}
		}
		if let Some([_, span]) = composer.as_mut()
			&& let Some(area) = crate::style::node_style("composer-area", 0)
		{
			// The message column includes the gutter reserved for its scrollbar.
			*span = span.saturating_add(area.margins[1]);
		}
		if let Some(field) = field
			&& crate::style::node_style("composer-backing", 0).is_some_and(|s| s.hsla[3] == 0.)
			&& let Some(area) = crate::style::node_style("composer-area", 0)
		{
			for quad in std::slice::from_raw_parts_mut(quads, count * 40).chunks_exact_mut(40) {
				if quad[10] != 1 { continue; }
				let rect = [2, 3, 4, 5].map(|i| f32::from_bits(quad[i]));
				if composer_fade(rect, field, area.padding) {
					static FIRST: std::sync::Once = std::sync::Once::new();
					FIRST.call_once(|| log_line(&format!("composer: removed backing gradient {rect:?} at {field:?}")));
					quad[5] = 0;
				}
			}
		}
		panels.publish();
		crate::background::composer(composer);
		crate::background::message_rects(messages);
		if std::env::var_os("BD_TRACE_DRAWS").is_some() && frame < 40 {
			for i in 0..count {
				let q = quads.add(i * 40);
				let f = |k: usize| f32::from_bits(*q.add(k));
				let covers = [(700.0, 300.0), (20.0, 500.0), (1300.0, 500.0), (200.0, 500.0)].iter().any(|&(px, py)| px >= f(2) && px < f(2) + f(4) && py >= f(3) && py < f(3) + f(5));
				if covers && f(15) > 0.0 {
					log_line(&format!(
						"final f{frame} #{i} word10 {} x {} y {} w {} h {} mask {} {} {} {} hsla {:.3} {:.3} {:.3} {:.2}",
						*q.add(10), f(2), f(3), f(4), f(5), f(6), f(7), f(8), f(9), f(12), f(13), f(14), f(15)
					));
				}
			}
		}
	}
}

static TEXT_SEEN: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// Text and icon sprites (112-byte elements, type 1, colour in words 18-21). Near-white glyphs are
/// `#text`, grey ones `#text-muted`; coloured ones (links, statuses) stay native. Alpha is kept.
unsafe fn recolor_glyphs(sprites: *mut u32, count: usize) {
	unsafe {
		for i in 0..count {
			let q = sprites.add(i * 28);
			if *q != 1 {
				continue;
			}
			let [h, s, l, a] = [f32::from_bits(*q.add(18)), f32::from_bits(*q.add(19)), f32::from_bits(*q.add(20)), f32::from_bits(*q.add(21))];
			if a <= 0.0 || !(0.0..=1.0).contains(&l) {
				continue;
			}
			let id = if l >= 0.85 && s < 0.2 {
				"text"
			} else if s < 0.15 && (0.45..0.85).contains(&l) {
				"text-muted"
			} else {
				continue;
			};
			let Some(style) = crate::style::node_style(id, 0) else { continue };
			{
				let mut seen = TEXT_SEEN.lock().unwrap();
				if !seen.contains(&id) {
					seen.push(id);
					log_line(&format!("glyph #{id} was hsla {:?} -> {:?}", [h, s, l, a], style.hsla));
				}
			}
			for (k, v) in style.hsla[..3].iter().enumerate() {
				*q.add(18 + k) = v.to_bits();
			}
		}
	}
}

unsafe fn sniff_constants(desc: &BufferDesc, data: *const u8) {
	let mut seen = SEEN.lock().unwrap();
	let count = seen.get_or_insert_default().entry((0, desc.byte_width)).or_insert(0);
	*count += 1;
	let count = *count;
	if count > 1 {
		return;
	}
	let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("BetterDiscord Phoenix/logs");
	let Ok(mut log) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("d3d-sniff.log")) else {
		return;
	};
	let _ = writeln!(log, "constant buffer bytes {} upload #{count}", desc.byte_width);
	let dump = (desc.byte_width as usize).min(if desc.byte_width <= 64 { 64 } else { 800 });
	let bytes = unsafe { std::slice::from_raw_parts(data, dump) };
	for (row, chunk) in bytes.chunks(16).enumerate() {
		let words: Vec<String> = chunk
			.chunks_exact(4)
			.map(|w| {
				let u = u32::from_le_bytes(w.try_into().unwrap());
				let f = f32::from_bits(u);
				if u == 0 { "0".into() } else if f.is_finite() && f.abs() > 1e-6 && f.abs() < 1e6 { format!("{f}") } else { format!("{u:#x}") }
			})
			.collect();
		let _ = writeln!(log, "  +{:03}: {}", row * 16, words.join(" "));
	}
}

unsafe fn sniff(desc: &BufferDesc, data: *const u8) {
	let mut seen = SEEN.lock().unwrap();
	let count = seen.get_or_insert_default().entry((desc.stride, desc.byte_width)).or_insert(0);
	*count += 1;
	let count = *count;
	// the first few uploads of each shape, then a sparse sample
	if count > 1 {
		return;
	}
	let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("BetterDiscord Phoenix/logs");
	let Ok(mut log) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("d3d-sniff.log")) else {
		return;
	};
	let _ = writeln!(
		log,
		"structured buffer stride {} bytes {} elements {} usage {} upload #{count}",
		desc.stride,
		desc.byte_width,
		desc.byte_width / desc.stride,
		desc.usage,
	);
	if (96..=256).contains(&desc.stride) && count <= 3 {
		for i in 0..(desc.byte_width / desc.stride).min(3) {
			let element = unsafe { std::slice::from_raw_parts(data.add((i * desc.stride) as usize), desc.stride as usize) };
			let words: Vec<String> = element
				.chunks_exact(4)
				.map(|w| {
					let u = u32::from_le_bytes(w.try_into().unwrap());
					let f = f32::from_bits(u);
					if f.is_finite() && f.abs() > 1e-6 && f.abs() < 1e6 { format!("{f}") } else { format!("{u:#x}") }
				})
				.collect();
			let _ = writeln!(log, "  [{i}] {}", words.join(" "));
		}
	}
}

type Reference = [usize; 64];

fn references() -> Vec<Reference> {
	let mut found: Vec<Reference> = Vec::new();
	// 0: default (thread-safe layer), 1: SINGLETHREADED, 0x20: BGRA support
	for flags in [0u32, 1, 0x20, 0x21] {
		unsafe {
			let (mut device, mut context) = (std::ptr::null_mut(), std::ptr::null_mut());
			let level = D3D_FEATURE_LEVEL_11_0;
			let hr = D3D11CreateDevice(
				std::ptr::null_mut(),
				D3D_DRIVER_TYPE_HARDWARE,
				std::ptr::null_mut(),
				flags,
				&level,
				1,
				D3D11_SDK_VERSION,
				&mut device,
				std::ptr::null_mut(),
				&mut context,
			);
			if hr < 0 || context.is_null() {
				log_line(&format!("flags {flags:#x}: D3D11CreateDevice {hr:#x}"));
				continue;
			}
			// The device and context stay alive: their vtables are patched too.
			let vtable = *(context as *const *const usize);
			OWN.lock().unwrap().push(vtable as usize);
			let reference: Reference = std::array::from_fn(|i| *vtable.add(i));
			if !found.contains(&reference) {
				found.push(reference);
			}
		}
	}
	found
}

fn is_code(address: usize) -> bool {
	if address == 0 {
		return false;
	}
	let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
	unsafe { VirtualQuery(address as *const c_void, &mut info, std::mem::size_of_val(&info)) != 0 && info.State == MEM_COMMIT && info.Protect & 0xF0 != 0 }
}

/// Logs every table that starts like a context vtable, whether or not Map matches.
fn find_tables(reference: &Reference, verbose: bool) -> Vec<[usize; 4]> {
	let mut tables: Vec<[usize; 4]> = Vec::new();
	let mut pattern = [0u8; 24];
	for i in 0..3 {
		pattern[i * 8..i * 8 + 8].copy_from_slice(&reference[i].to_le_bytes());
	}
	let process = unsafe { GetCurrentProcess() };
	let mut buffer = vec![0u8; (4 << 20) + 32];
	let (mut address, mut logged) = (0usize, 0);
	let own = OWN.lock().unwrap().clone();
	loop {
		let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
		if unsafe { VirtualQuery(address as *const c_void, &mut info, std::mem::size_of_val(&info)) } == 0 {
			break;
		}
		let (base, size) = (info.BaseAddress as usize, info.RegionSize);
		address = base.saturating_add(size);
		if info.State != MEM_COMMIT || info.Protect & 0x0E == 0 || info.Protect & 0x100 != 0 {
			continue;
		}
		let mut offset = 0;
		while offset < size {
			let want = (size - offset).min(buffer.len());
			let mut read = 0;
			if unsafe { ReadProcessMemory(process, (base + offset) as *const c_void, buffer.as_mut_ptr().cast(), want, &mut read) } != 0 {
				for hit in memchr::memmem::find_iter(&buffer[..read], &pattern) {
					let at = base + offset + hit;
					if at % 8 != 0 || hit + 8 * 50 > read || (buffer.as_ptr() as usize..buffer.as_ptr() as usize + buffer.len()).contains(&at) {
						continue;
					}
					let slots: Vec<usize> = (0..50).map(|i| usize::from_le_bytes(buffer[hit + i * 8..hit + i * 8 + 8].try_into().unwrap())).collect();
					let same = (0..50).filter(|&i| i < 16 && slots[i] == reference[i]).count();
					if (4..7).all(|i| slots[i] == reference[i]) && [MAP, UNMAP, UPDATE_SUBRESOURCE, DRAW_INSTANCED].iter().all(|&i| is_code(slots[i])) {
						tables.push([slots[MAP], slots[UNMAP], slots[UPDATE_SUBRESOURCE], slots[DRAW_INSTANCED]]);
					}
					if !verbose || logged >= 40 {
						continue;
					}
					log_line(&format!(
						"diag: table {at:#x} own={} first16-equal={same}/16 map={:#x} (ref {:#x}) unmap={:#x} update={:#x}",
						own.contains(&at),
						slots[MAP],
						reference[MAP],
						slots[UNMAP],
						slots[UPDATE_SUBRESOURCE]
					));
					logged += 1;
				}
			}
			offset += buffer.len() - 32;
		}
	}
	if verbose {
		log_line(&format!("diag: {logged} candidate table(s)"));
	}
	tables
}

const SLOTS: usize = 64;
static ORIGINALS: [[AtomicUsize; SLOTS]; 4] = [const { [const { AtomicUsize::new(0) }; SLOTS] }; 4];
static HOOKED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static NEXT: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

macro_rules! entry_points {
	($($i:literal),*) => {
		const MAP_HOOKS: [MapFn; SLOTS] = [$({
			unsafe extern "system" fn f(this: *mut c_void, resource: *mut c_void, sub: u32, kind: u32, flags: u32, out: *mut D3D11_MAPPED_SUBRESOURCE) -> i32 {
				unsafe { map_with(std::mem::transmute(ORIGINALS[0][$i].load(Ordering::Acquire)), this, resource, sub, kind, flags, out) }
			}
			f as MapFn
		}),*];
		const UNMAP_HOOKS: [UnmapFn; SLOTS] = [$({
			unsafe extern "system" fn f(this: *mut c_void, resource: *mut c_void, sub: u32) {
				unsafe { unmap_with(std::mem::transmute(ORIGINALS[1][$i].load(Ordering::Acquire)), this, resource, sub) }
			}
			f as UnmapFn
		}),*];
		const DRAW_HOOKS: [DrawFn; SLOTS] = [$({
			unsafe extern "system" fn f(this: *mut c_void, a: u32, b: u32, c: u32, d: u32) {
				unsafe {
					let (issue, restore) = crate::background::before_draw(this, [a, b, c, d]);
					let real: DrawFn = std::mem::transmute(ORIGINALS[3][$i].load(Ordering::Acquire));
					if issue {
						real(this, a, b, c, d);
						#[cfg(all(target_arch = "x86_64", feature = "phoenix-layout"))]
						crate::phoenix_layout::drawn();
						crate::background::after_draw(this, [a, b, c, d], restore.is_some());
						if let Some(state) = restore {
							crate::background::restore_blend(this, state);
						}
					}
				}
			}
			f as DrawFn
		}),*];
		const UPDATE_HOOKS: [UpdateFn; SLOTS] = [$({
			unsafe extern "system" fn f(this: *mut c_void, resource: *mut c_void, sub: u32, dst_box: *const c_void, src: *const c_void, row: u32, depth: u32) {
				unsafe { update_with(std::mem::transmute(ORIGINALS[2][$i].load(Ordering::Acquire)), this, resource, sub, dst_box, src, row, depth) }
			}
			f as UpdateFn
		}),*];
	};
}
entry_points!(0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32,33,34,35,36,37,38,39,40,41,42,43,44,45,46,47,48,49,50,51,52,53,54,55,56,57,58,59,60,61,62,63);


const SPY_SLOTS: [usize; 5] = [12, 13, 20, 47, 50];
const SPY_NAMES: [&str; 5] = ["DrawIndexed", "Draw", "DrawIndexedInstanced", "CopyResource", "ClearRenderTargetView"];
static SPY_ORIG: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];
pub static SPY_COUNT: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];
type SpyFn = unsafe extern "system" fn(*mut c_void, usize, usize, usize, usize, usize);
macro_rules! spy_hooks {
	($($i:literal),*) => {
		const SPY_HOOKS: [SpyFn; 5] = [$({
			unsafe extern "system" fn f(this: *mut c_void, a: usize, b: usize, c: usize, d: usize, e: usize) {
				unsafe {
					SPY_COUNT[$i].fetch_add(1, Ordering::Relaxed);
					let real: SpyFn = std::mem::transmute(SPY_ORIG[$i].load(Ordering::Acquire));
					real(this, a, b, c, d, e);
				}
			}
			f as SpyFn
		}),*];
	};
}
spy_hooks!(0, 1, 2, 3, 4);

fn hook_spies(reference: &Reference) {
	static DONE: AtomicUsize = AtomicUsize::new(0);
	if DONE.swap(1, Ordering::Relaxed) != 0 || std::env::var_os("BD_TRACE_DRAWS").is_none() {
		return;
	}
	for (i, slot) in SPY_SLOTS.iter().enumerate() {
		let target = unsafe { crate::hook::resolve_thunks(reference[*slot]) };
		let result = unsafe { crate::hook::detour(target, SPY_HOOKS[i] as usize, &SPY_ORIG[i]) };
		log_line(&format!("spy {} {target:#x}: {}", SPY_NAMES[i], if result.is_ok() { "ok" } else { "failed" }));
	}
}

const ROLES: [&str; 4] = ["Map", "Unmap", "UpdateSubresource", "DrawInstanced"];

/// Detours one function behind a context slot. `role` is 0 Map, 1 Unmap, 2 UpdateSubresource.
fn hook_role(role: usize, raw: usize) -> bool {
	let target = unsafe { crate::hook::resolve_thunks(raw) };
	// An already detoured slot starts with our own jump; following it would hook the hook.
	let ours = MAP_HOOKS.iter().map(|f| *f as usize).chain(UNMAP_HOOKS.iter().map(|f| *f as usize)).chain(UPDATE_HOOKS.iter().map(|f| *f as usize)).chain(DRAW_HOOKS.iter().map(|f| *f as usize));
	if ours.into_iter().any(|f| f == target) {
		return false;
	}
	let mut hooked = HOOKED.lock().unwrap();
	if hooked.contains(&target) {
		return false;
	}
	hooked.push(target);
	let index = NEXT[role].fetch_add(1, Ordering::Relaxed);
	if index >= SLOTS {
		log_line("detour: out of hook slots");
		return false;
	}
	let hook = [MAP_HOOKS[index] as usize, UNMAP_HOOKS[index] as usize, UPDATE_HOOKS[index] as usize, DRAW_HOOKS[index] as usize][role];
	match unsafe { crate::hook::detour(target, hook, &ORIGINALS[role][index]) } {
		Ok(()) => {
			log_line(&format!("detour {} {target:#x} (slot held {raw:#x})", ROLES[role]));
			true
		}
		Err(error) => {
			log_line(&format!("detour {} {target:#x} failed: {error}", ROLES[role]));
			false
		}
	}
}

/// Hooks every context implementation reachable from the vtables found in memory.
fn hook_targets(reference: &Reference, verbose: bool) -> usize {
	let mut added = 0;
	for [map, unmap, update, draw] in find_tables(reference, verbose) {
		for (role, address) in [map, unmap, update, draw].into_iter().enumerate() {
			if hook_role(role, address) {
				added += 1;
			}
		}
	}
	added
}

pub fn install() -> Result<(), String> {
	let references = references();
	let Some(reference) = references.first().copied() else {
		return Err("could not create any D3D11 device to learn the context layout".into());
	};
	crate::style::refresh();
	crate::cursor::find_window();
	let started = std::time::Instant::now();
	hook_spies(&reference);
	let first = hook_targets(&reference, true);
	log_line(&format!("install: hooked {first} function(s), scan took {} ms", started.elapsed().as_millis()));
	// Phoenix creates devices later; their vtable copies can point at more implementations.
	std::thread::spawn(move || {
		let mut tick = 0u32;
		loop {
			std::thread::sleep(std::time::Duration::from_secs(2));
			check_map_flag();
			#[cfg(all(target_arch = "x86_64", feature = "phoenix-layout"))]
			let watch = crate::phoenix_layout::settings::watch();
			#[cfg(not(all(target_arch = "x86_64", feature = "phoenix-layout")))]
			let watch = true;
			let changed = watch && crate::style::refresh();
			crate::cursor::find_window();
			let n = hook_targets(&reference, false);
			tick += 1;
			// Repaint what was drawn before the hooks (a few times, as devices appear late) and after theme edits.
			if changed || tick == 1 || (tick <= 5 && FRAME.load(Ordering::Relaxed) == 0) {
				crate::cursor::force_redraw();
				crate::cursor::force_full_redraw();
			}
			log_line(&format!(
				"calls: map {} unmap {} unmap-with-data {} update {}",
				MAP_CALLS.load(Ordering::Relaxed),
				UNMAP_CALLS.load(Ordering::Relaxed),
				UNMAP_DATA.load(Ordering::Relaxed),
				UPDATE_CALLS.load(Ordering::Relaxed)
			));
			if std::env::var_os("BD_TRACE_DRAWS").is_some() {
				log_line(&format!("spy counts: {:?}", SPY_COUNT.iter().map(|c| c.load(Ordering::Relaxed)).collect::<Vec<_>>()));
			}
			if n > 0 {
				log_line(&format!("rescan: hooked {n} new function(s)"));
			}
		}
	});
	Ok(())
}
