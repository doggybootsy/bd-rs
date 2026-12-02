//! Tiny ObjC runtime layer (raw FFI, works on macOS and iOS).
//!
//! GPUI registers its ObjC classes (`GPUIView`, `GPUIWindow`, ...) at runtime
//! with `objc_allocateClassPair`/`objc_registerClassPair`. The platform
//! runtime interposes `objc_registerClassPair` and forwards to
//! [`class_registered`], which fires callbacks registered via
//! [`on_class_registered`]. That gives us a stable, address-free hook point.

use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::Mutex;

pub type Id = *mut c_void;
pub type Class = *mut c_void;
pub type Sel = *const c_void;
pub type Imp = *const c_void;
pub type Method = *mut c_void;

#[link(name = "objc")]
unsafe extern "C" {
	pub fn objc_getClass(name: *const c_char) -> Class;
	pub fn sel_registerName(name: *const c_char) -> Sel;
	pub fn sel_getName(sel: Sel) -> *const c_char;
	pub fn class_getName(cls: Class) -> *const c_char;
	pub fn class_getSuperclass(cls: Class) -> Class;
	pub fn class_getInstanceMethod(cls: Class, sel: Sel) -> Method;
	pub fn class_getMethodImplementation(cls: Class, sel: Sel) -> Imp;
	pub fn class_replaceMethod(cls: Class, sel: Sel, imp: Imp, types: *const c_char) -> Imp;
	pub fn class_copyMethodList(cls: Class, count: *mut u32) -> *mut Method;
	pub fn method_getName(m: Method) -> Sel;
	pub fn method_getTypeEncoding(m: Method) -> *const c_char;
	pub fn object_getClass(obj: Id) -> Class;
	pub fn objc_msgSend();
	pub fn objc_registerClassPair(cls: Class);
	pub fn objc_allocateClassPair(superclass: Class, name: *const c_char, extra: usize) -> Class;
	pub fn class_addMethod(cls: Class, sel: Sel, imp: Imp, types: *const c_char) -> bool;
}

/// Get or create an ObjC subclass `name` of `superclass`, adding `methods`
/// `(selector, imp, type encoding)` on creation.
///
/// # Safety
/// IMPs must match their type encodings.
pub unsafe fn subclass(name: &str, superclass: &str, methods: &[(&str, Imp, &str)]) -> Class {
	let existing = class(name);
	if !existing.is_null() {
		return existing;
	}
	let n = CString::new(name).unwrap();
	unsafe {
		let cls = objc_allocateClassPair(class(superclass), n.as_ptr(), 0);
		if cls.is_null() {
			return class(name);
		}
		for (s, imp, ty) in methods {
			let ty = CString::new(*ty).unwrap();
			class_addMethod(cls, sel(s), *imp, ty.as_ptr());
		}
		objc_registerClassPair(cls);
		cls
	}
}

/// `NSString` -> Rust (nil -> None).
///
/// # Safety
/// `s` must be nil or an NSString.
pub unsafe fn nsstring_to_string(s: Id) -> Option<String> {
	if s.is_null() {
		return None;
	}
	unsafe {
		let f: unsafe extern "C" fn(Id, Sel) -> *const c_char = std::mem::transmute(objc_msgSend as *const ());
		let p = f(s, sel("UTF8String"));
		(!p.is_null()).then(|| CStr::from_ptr(p).to_string_lossy().into_owned())
	}
}

/// Rust -> autoreleased `NSString`.
pub fn nsstring(s: &str) -> Id {
	let c = CString::new(s.replace('\0', "")).unwrap();
	unsafe {
		let f: unsafe extern "C" fn(Id, Sel, *const c_char) -> Id = std::mem::transmute(objc_msgSend as *const ());
		f(class("NSString"), sel("stringWithUTF8String:"), c.as_ptr())
	}
}

#[link(name = "System")]
unsafe extern "C" {
	static _dispatch_main_q: c_void;
	fn dispatch_sync_f(queue: *const c_void, ctx: *mut c_void, work: extern "C" fn(*mut c_void));
	fn dispatch_async_f(queue: *const c_void, ctx: *mut c_void, work: extern "C" fn(*mut c_void));
	fn pthread_main_np() -> i32;
}

/// True on the process's main thread.
pub fn is_main_thread() -> bool {
	unsafe { pthread_main_np() != 0 }
}

/// Run `f` on the main thread (AppKit/UIKit are main-thread only) and return
/// its result. Runs inline when already on the main thread.
pub fn on_main<F: FnOnce() -> R + Send, R: Send>(f: F) -> R {
	if unsafe { pthread_main_np() } != 0 {
		return f();
	}
	struct Ctx<F, R> {
		f: Option<F>,
		r: Option<R>,
	}
	extern "C" fn tramp<F: FnOnce() -> R, R>(p: *mut c_void) {
		let ctx = unsafe { &mut *(p as *mut Ctx<F, R>) };
		let f = ctx.f.take().unwrap();
		ctx.r = Some(f());
	}
	let mut ctx = Ctx { f: Some(f), r: None };
	unsafe {
		dispatch_sync_f(&_dispatch_main_q, &mut ctx as *mut _ as *mut c_void, tramp::<F, R>);
	}
	ctx.r.expect("main-thread closure did not run")
}

/// Queue `f` to run on the main thread later (after whatever the main thread
/// is doing now, e.g. drawing, has returned).
pub fn later_on_main<F: FnOnce() + Send + 'static>(f: F) {
	extern "C" fn tramp<F: FnOnce()>(p: *mut c_void) {
		let f = unsafe { Box::from_raw(p as *mut F) };
		f();
	}
	let p = Box::into_raw(Box::new(f));
	unsafe { dispatch_async_f(&_dispatch_main_q, p as *mut c_void, tramp::<F>) };
}

pub fn class(name: &str) -> Class {
	let c = CString::new(name).unwrap();
	unsafe { objc_getClass(c.as_ptr()) }
}

pub fn sel(name: &str) -> Sel {
	let c = CString::new(name).unwrap();
	unsafe { sel_registerName(c.as_ptr()) }
}

pub fn class_name(cls: Class) -> String {
	if cls.is_null() {
		return "<nil>".into();
	}
	unsafe { CStr::from_ptr(class_getName(cls)).to_string_lossy().into_owned() }
}

/// Selector names (+type encodings) defined directly on `cls`.
pub fn methods(cls: Class) -> Vec<(String, String)> {
	let mut out = Vec::new();
	unsafe {
		let mut n = 0u32;
		let list = class_copyMethodList(cls, &mut n);
		for i in 0..n as usize {
			let m = *list.add(i);
			let name = CStr::from_ptr(sel_getName(method_getName(m))).to_string_lossy().into_owned();
			let ty = method_getTypeEncoding(m);
			let ty = if ty.is_null() {
				String::new()
			} else {
				CStr::from_ptr(ty).to_string_lossy().into_owned()
			};
			out.push((name, ty));
		}
		if !list.is_null() {
			libc::free(list as *mut c_void);
		}
	}
	out
}

/// Replace (or add, if only inherited) `selector` on `cls`. Returns the IMP
/// that was in effect before (own or inherited), to be called by the hook.
///
/// # Safety
/// `imp` must match the method's type encoding `types`.
pub unsafe fn swizzle(cls: Class, selector: &str, imp: Imp, types: &str) -> Imp {
	let s = sel(selector);
	let types_c = CString::new(types).unwrap();
	unsafe {
		let m = class_getInstanceMethod(cls, s);
		let ty = if m.is_null() { types_c.as_ptr() } else { method_getTypeEncoding(m) };
		let prev = class_getMethodImplementation(cls, s);
		let replaced = class_replaceMethod(cls, s, imp, ty);
		if replaced.is_null() { prev } else { replaced }
	}
}

/// Typed `objc_msgSend`. Example: `msg!(obj, "window" => Id)`.
#[macro_export]
macro_rules! msg {
    ($obj:expr, $sel:literal $(, $arg:expr => $aty:ty)* ; -> $ret:ty) => {{
        let f: unsafe extern "C" fn($crate::apple::objc::Id, $crate::apple::objc::Sel $(, $aty)*) -> $ret =
            std::mem::transmute($crate::apple::objc::objc_msgSend as *const ());
        f($obj as $crate::apple::objc::Id, $crate::apple::objc::sel($sel) $(, $arg)*)
    }};
}

type ClassCb = std::sync::Arc<dyn Fn(Class) + Send + Sync>;
static CLASS_CBS: Mutex<Vec<(String, ClassCb)>> = Mutex::new(Vec::new());

/// Run `cb` once the ObjC class `name` exists (immediately if it already does).
pub fn on_class_registered(name: &str, cb: impl Fn(Class) + Send + Sync + 'static) {
	let existing = class(name);
	if !existing.is_null() {
		cb(existing);
		return;
	}
	CLASS_CBS.lock().unwrap().push((name.to_owned(), std::sync::Arc::new(cb)));
}

/// Called by the platform runtime's `objc_registerClassPair` interposer,
/// after the real registration.
pub fn class_registered(cls: Class) {
	let name = class_name(cls);
	if name.starts_with("GPUI") {
		tracing::debug!(target: "bd::objc", class = %name, "GPUI class registered");
	}
	// clone out matching callbacks so they may register further callbacks
	let matching: Vec<ClassCb> = CLASS_CBS
		.lock()
		.unwrap()
		.iter()
		.filter(|(n, _)| *n == name)
		.map(|(_, cb)| cb.clone())
		.collect();
	for cb in matching {
		cb(cls);
	}
}
