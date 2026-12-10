//! TEMP (iOS exploration): with `BD_IOS_DUMP=<file>`, writes the app's live
//! UIView tree there a few seconds after launch (and again every 10 s).

use betterdiscord::apple::objc::{self, Id};
use betterdiscord::msg;
use std::fmt::Write;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGRect {
	x: f64,
	y: f64,
	w: f64,
	h: f64,
}

unsafe extern "C" {
	fn class_copyIvarList(cls: objc::Class, count: *mut u32) -> *mut *mut std::ffi::c_void;
	fn ivar_getName(v: *mut std::ffi::c_void) -> *const std::ffi::c_char;
	fn ivar_getOffset(v: *mut std::ffi::c_void) -> isize;
	fn ivar_getTypeEncoding(v: *mut std::ffi::c_void) -> *const std::ffi::c_char;
	fn free(p: *mut std::ffi::c_void);
}

/// Methods and ivars of the host's view classes (`BD_IOS_CLASSES=<file>`).
fn classes() {
	let Some(path) = std::env::var_os("BD_IOS_CLASSES") else { return };
	let cstr = |p: *const std::ffi::c_char| {
		if p.is_null() {
			String::new()
		} else {
			unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned()
		}
	};
	let mut out = String::new();
	for n in std::env::var("BD_IOS_CLASS_NAMES").unwrap_or_default().split(',') {
		let mut c = objc::class(n);
		let _ = writeln!(out, "== {n}");
		while !c.is_null() {
			let cn = cstr(unsafe { objc::class_getName(c) });
			if cn == "UIView" || cn == "CALayer" || cn == "NSObject" || cn == "UIResponder" {
				break;
			}
			let _ = writeln!(out, "-- {cn}");
			unsafe {
				let mut k = 0u32;
				let ms = objc::class_copyMethodList(c, &mut k);
				for i in 0..k as usize {
					let m = *ms.add(i);
					let _ = writeln!(
						out,
						"  m {} {}",
						cstr(objc::sel_getName(objc::method_getName(m))),
						cstr(objc::method_getTypeEncoding(m))
					);
				}
				free(ms as _);
				let vs = class_copyIvarList(c, &mut k);
				for i in 0..k as usize {
					let v = *vs.add(i);
					let _ = writeln!(
						out,
						"  v +{} {} {}",
						ivar_getOffset(v),
						cstr(ivar_getName(v)),
						cstr(ivar_getTypeEncoding(v))
					);
				}
				free(vs as _);
				c = objc::class_getSuperclass(c);
			}
		}
	}
	let _ = std::fs::write(path, out);
}

pub fn start() {
	std::thread::spawn(|| {
		std::thread::sleep(std::time::Duration::from_secs(3));
		classes();
	});
	let Some(path) = std::env::var_os("BD_IOS_DUMP") else { return };
	std::thread::spawn(move || {
		loop {
			std::thread::sleep(std::time::Duration::from_secs(10));
			let out = objc::on_main(|| unsafe { dump_all() });
			let _ = std::fs::write(&path, out);
		}
	});
}

unsafe fn name(o: Id) -> String {
	unsafe {
		let c: Id = msg!(o, "class"; -> Id);
		let s: Id = msg!(c, "description"; -> Id);
		objc::nsstring_to_string(s).unwrap_or_default()
	}
}

unsafe fn desc(o: Id) -> String {
	if o.is_null() {
		return "nil".into();
	}
	unsafe { objc::nsstring_to_string(msg!(o, "description"; -> Id)).unwrap_or_default() }
}

unsafe fn dump_all() -> String {
	let mut out = String::new();
	unsafe {
		let app: Id = msg!(objc::class("UIApplication"), "sharedApplication"; -> Id);
		let windows: Id = msg!(app, "windows"; -> Id);
		let n: usize = msg!(windows, "count"; -> usize);
		for i in 0..n {
			let w: Id = msg!(windows, "objectAtIndex:", i => usize; -> Id);
			walk(w, 0, &mut out);
		}
	}
	out
}

unsafe fn walk(v: Id, depth: usize, out: &mut String) {
	unsafe {
		let f: CGRect = msg!(v, "frame"; -> CGRect);
		let hidden: bool = msg!(v, "isHidden"; -> bool);
		let bg: Id = msg!(v, "backgroundColor"; -> Id);
		let layer: Id = msg!(v, "layer"; -> Id);
		let node = node_info(v);
		let aid = objc::nsstring_to_string(msg!(v, "accessibilityIdentifier"; -> Id))
			.map(|s| format!(" #{s}"))
			.unwrap_or_default();
		let alabel = objc::nsstring_to_string(msg!(v, "accessibilityLabel"; -> Id))
			.map(|s| format!(" label={:?}", s.chars().take(30).collect::<String>()))
			.unwrap_or_default();
		let at = if name(v).ends_with("TextBox") {
			let a: Id = msg!(v, "attributedText"; -> Id);
			format!(" attr={:?}", desc(a).chars().take(400).collect::<String>())
		} else {
			String::new()
		};
		let mask: Id = msg!(layer, "mask"; -> Id);
		let radius: f64 = msg!(layer, "cornerRadius"; -> f64);
		let sl: Id = msg!(layer, "sublayers"; -> Id);
		let mut subl = vec![];
		if !sl.is_null() {
			let k: usize = msg!(sl, "count"; -> usize);
			for j in 0..k {
				let l: Id = msg!(sl, "objectAtIndex:", j => usize; -> Id);
				let n = name(l);
				if !n.contains("Layer") {
					continue;
				}
				// (a subview's own layer: its view prints it)
				let d: Id = msg!(l, "delegate"; -> Id);
				if !d.is_null() && msg!(d, "isKindOfClass:", objc::class("UIView") => Id; -> bool) {
					subl.push("UIView".into());
					continue;
				}
				let lf: CGRect = msg!(l, "frame"; -> CGRect);
				let lr: f64 = msg!(l, "cornerRadius"; -> f64);
				let lc: bool = msg!(l, "masksToBounds"; -> bool);
				let lb: usize = msg!(l, "backgroundColor"; -> usize);
				let lbs = if lb == 0 {
					String::new()
				} else {
					let c: Id = msg!(objc::class("UIColor"), "colorWithCGColor:", lb => usize; -> Id);
					format!(" bg={}", desc(c))
				};
				let ln: usize = {
					let s: Id = msg!(l, "sublayers"; -> Id);
					if s.is_null() { 0 } else { msg!(s, "count"; -> usize) }
				};
				subl.push(format!(
					"{}[{:.0},{:.0} {:.0}x{:.0}]{}{}{}{}",
					n.replace("LibdiscordHost.", ""),
					lf.x,
					lf.y,
					lf.w,
					lf.h,
					if lr > 0.0 { format!(" r={lr}") } else { String::new() },
					if lc { " clip" } else { "" },
					lbs,
					if ln > 0 { format!(" sub={ln}") } else { String::new() }
				));
			}
		}
		let extra = format!(
			"{}{}{}",
			if radius > 0.0 { format!(" r={radius}") } else { String::new() } + if msg!(layer, "masksToBounds"; -> bool) { " CLIP" } else { "" },
			if mask.is_null() {
				String::new()
			} else {
				format!(" mask={}", name(mask).replace("LibdiscordHost.", ""))
			},
			if subl.iter().any(|s| s != "_UILabelLayer" && !s.starts_with("UIView")) {
				format!(" sub={subl:?}")
			} else {
				String::new()
			}
		);
		let node = format!("{aid}{alabel}{extra}{at}{node}");
		let _ = writeln!(
			out,
			"{}{} [{:.0},{:.0} {:.0}x{:.0}]{} layer={} bg={}{node}",
			"  ".repeat(depth),
			name(v),
			f.x,
			f.y,
			f.w,
			f.h,
			if hidden { " hidden" } else { "" },
			name(layer),
			if bg.is_null() { "-".into() } else { desc(bg) }
		);
		let subs: Id = msg!(v, "subviews"; -> Id);
		let n: usize = msg!(subs, "count"; -> usize);
		for i in 0..n {
			walk(msg!(subs, "objectAtIndex:", i => usize; -> Id), depth + 1, out);
		}
	}
}

/// The Swift `node` of a host view (ivar `node`): its class and first words,
/// with printable small strings and C strings they point at.
unsafe fn node_info(v: Id) -> String {
	use std::ffi::CString;
	unsafe extern "C" {
		fn class_getInstanceVariable(cls: objc::Class, name: *const std::ffi::c_char) -> *mut std::ffi::c_void;
		fn ivar_getOffset(v: *mut std::ffi::c_void) -> isize;
	}
	unsafe {
		let cls = objc::object_getClass(v);
		let n = CString::new("node").unwrap();
		let iv = class_getInstanceVariable(cls, n.as_ptr());
		if iv.is_null() {
			return String::new();
		}
		let off = ivar_getOffset(iv) as usize;
		let mut w = [0u8; 8];
		if !betterdiscord::hook::safe_read(v as usize + off, &mut w) {
			return String::new();
		}
		let p = u64::from_le_bytes(w) as usize;
		if p < 0x1000 {
			return format!(" node={p:#x}");
		}
		let mut buf = [0u8; 256];
		if !betterdiscord::hook::safe_read(p, &mut buf) {
			return format!(" node={p:#x}?");
		}
		let words: Vec<u64> = buf.chunks(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect();
		let mut s = format!(" node={p:#x}");
		for (i, &x) in words.iter().enumerate() {
			let b = x.to_le_bytes();
			let txt: String = b.iter().take_while(|&&c| c != 0).map(|&c| c as char).collect();
			if txt.len() >= 3 && txt.chars().all(|c| c.is_ascii_graphic()) {
				let _ = write!(s, " w{i}='{txt}'");
				continue;
			}
			// pointer to a C string / Swift string storage (+32 for native strings)
			for skew in [0usize, 32] {
				let mut c = [0u8; 48];
				if x > 0x1000_0000 && x < 0x7fff_ffff_ffff && betterdiscord::hook::safe_read((x as usize & 0x00ff_ffff_ffff_ffff) + skew, &mut c) {
					let t: String = c.iter().take_while(|&&ch| ch != 0).map(|&ch| ch as char).collect();
					if t.len() >= 4 && t.chars().all(|ch| ch.is_ascii_graphic() || ch == ' ') {
						let _ = write!(s, " w{i}+{skew}->'{t}'");
					}
				}
			}
		}
		let hex: Vec<String> = words.iter().take(12).map(|x| format!("{x:x}")).collect();
		let _ = write!(s, " [{}]", hex.join(" "));
		s
	}
}
