//! The inspector's picker (`pick.start`): while it's on, touches don't reach
//! Phoenix; the Phoenix view under the finger is outlined (`pick.hover`),
//! and the one under it when the finger lifts is picked (`pick.done`).
//!
//! Touches are caught by `com.betterdiscord.PickerView` (`java/`), a
//! see-through view put on top of every window while picking. It comes from
//! BD's own dex, embedded in this library and loaded with
//! `InMemoryDexClassLoader`; its `touch` is [`touch`] here.

use super::inspect::{self, Hit};
use crate::java::{self, Java, Result, call_obj, call_void, float, int, obj};
use devtools_protocol::PickEvent;
use jni::JNIEnv;
use jni::NativeMethod;
use jni::objects::{GlobalRef, JClass, JMethodID, JObject, JValue};
use jni::sys::{jfloat, jint};
use serde_json::Value;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// BD's dex (empty when the library was built without it: see `build.rs`)
static DEX: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/bd.dex"));

static PICKING: AtomicBool = AtomicBool::new(false);
static LAST_HOVER: AtomicU64 = AtomicU64::new(0);

struct Picker {
	class: GlobalRef,
	new: JMethodID,
	add_view: JMethodID,
	remove_view: JMethodID,
	params: GlobalRef,
	params_new: JMethodID,
	context: JMethodID,
	translation_z: JMethodID,
}

thread_local! {
	/// The class and what it's used with (loaded on first pick; main thread)
	static PICKER: RefCell<Option<std::result::Result<std::rc::Rc<Picker>, String>>> = const { RefCell::new(None) };
	/// The overlays on screen: (window root, overlay)
	static OVERLAYS: RefCell<Vec<(GlobalRef, GlobalRef)>> = const { RefCell::new(Vec::new()) };
}

pub fn picking() -> bool {
	PICKING.load(Ordering::Acquire)
}

/// Load `PickerView` from BD's dex and give it its native method.
fn load(env: &mut JNIEnv) -> Result<std::result::Result<Picker, String>> {
	if DEX.is_empty() {
		return Ok(Err("this build has no picker (build it with `bd android-patch`)".into()));
	}
	// (the loader reads the dex from a direct buffer: one that stays)
	let bytes: &'static mut [u8] = Box::leak(DEX.to_vec().into_boxed_slice());
	let buf = unsafe { env.new_direct_byte_buffer(bytes.as_mut_ptr(), bytes.len()) }?;
	// (no parent: the boot class loader, which has Android's classes)
	let loader = env.new_object(
		"dalvik/system/InMemoryDexClassLoader",
		"(Ljava/nio/ByteBuffer;Ljava/lang/ClassLoader;)V",
		&[JValue::Object(&buf), JValue::Object(&JObject::null())],
	)?;
	let name = env.new_string("com.betterdiscord.PickerView")?;
	let class = env
		.call_method(&loader, "loadClass", "(Ljava/lang/String;)Ljava/lang/Class;", &[JValue::Object(&name)])?
		.l()?;
	let class = JClass::from(class);
	env.register_native_methods(
		&class,
		&[NativeMethod {
			name: "touch".into(),
			sig: "(IFF)V".into(),
			fn_ptr: touch as *mut std::ffi::c_void,
		}],
	)?;
	let group = env.find_class("android/view/ViewGroup")?;
	let params = env.find_class("android/view/ViewGroup$LayoutParams")?;
	let view = env.find_class("android/view/View")?;
	Ok(Ok(Picker {
		new: env.get_method_id(&class, "<init>", "(Landroid/content/Context;)V")?,
		add_view: env.get_method_id(&group, "addView", "(Landroid/view/View;Landroid/view/ViewGroup$LayoutParams;)V")?,
		remove_view: env.get_method_id(&group, "removeView", "(Landroid/view/View;)V")?,
		params_new: env.get_method_id(&params, "<init>", "(II)V")?,
		context: env.get_method_id(&view, "getContext", "()Landroid/content/Context;")?,
		translation_z: env.get_method_id(&view, "setTranslationZ", "(F)V")?,
		class: env.new_global_ref(&class)?,
		params: env.new_global_ref(&params)?,
	}))
}

fn picker(env: &mut JNIEnv) -> std::result::Result<std::rc::Rc<Picker>, String> {
	if let Some(p) = PICKER.with(|p| p.borrow().clone()) {
		return p;
	}
	let p = match load(env) {
		Ok(r) => r.map(std::rc::Rc::new),
		Err(e) => {
			java::clear(env);
			Err(format!("loading the picker: {e}"))
		}
	};
	PICKER.with(|c| *c.borrow_mut() = Some(p.clone()));
	p
}

/// Picking on: an overlay on every window (main thread).
pub fn start() -> std::result::Result<(), String> {
	if picking() {
		return Ok(());
	}
	java::with_env(|env, j| {
		let p = match picker(env) {
			Ok(p) => p,
			Err(e) => return Ok(Err(e)),
		};
		for root in inspect::roots(env, j)? {
			if !env.is_instance_of(&root, "android/view/ViewGroup")? {
				continue;
			}
			let ctx = call_obj(env, &root, p.context, &[])?;
			let v = unsafe { env.new_object_unchecked(java::class(&p.class), p.new, &[obj(&ctx)]) }?;
			// (MATCH_PARENT both ways, and above everything in the window)
			let lp = unsafe { env.new_object_unchecked(java::class(&p.params), p.params_new, &[int(-1), int(-1)]) }?;
			call_void(env, &v, p.translation_z, &[float(1.0e6)])?;
			call_void(env, &root, p.add_view, &[obj(&v), obj(&lp)])?;
			OVERLAYS.with(|o| -> Result<()> {
				o.borrow_mut().push((env.new_global_ref(&root)?, env.new_global_ref(&v)?));
				Ok(())
			})?;
		}
		Ok(Ok(()))
	})
	.and_then(|r| r)?;
	LAST_HOVER.store(0, Ordering::Relaxed);
	PICKING.store(true, Ordering::Release);
	crate::log("inspector: picking, touch a view");
	Ok(())
}

/// Picking off: the overlays come off (`cancelled`: the inspector asked, it
/// hears back; `keep_outline`: the picked view stays outlined).
pub fn stop(cancelled: bool, keep_outline: bool) {
	let was = PICKING.swap(false, Ordering::AcqRel);
	let overlays = OVERLAYS.with(|o| std::mem::take(&mut *o.borrow_mut()));
	if !overlays.is_empty() {
		let _ = java::with_env(|env, _| {
			let Ok(p) = picker(env) else { return Ok(()) };
			for (root, v) in &overlays {
				if call_void(env, root.as_obj(), p.remove_view, &[obj(v.as_obj())]).is_err() {
					java::clear(env);
				}
			}
			Ok(())
		});
	}
	if was && cancelled {
		mobile_core::inspector::broadcast("pick.cancelled", Value::Null);
	}
	if !keep_outline {
		let _ = inspect::highlight(None, true);
	}
}

fn event(h: &Hit, with_path: bool) -> PickEvent {
	PickEvent {
		id: h.path.last().copied().unwrap_or(0),
		role: h.tag.into(),
		label: Some(h.label.clone()),
		frame: h.bounds.map(f64::from),
		path: if with_path { h.path.clone() } else { vec![] },
	}
}

/// `PickerView.touch`: a touch on an overlay (main thread).
extern "system" fn touch(_env: JNIEnv, _class: JClass, action: jint, x: jfloat, y: jfloat) {
	// (a panic must never unwind into Java)
	let _ = std::panic::catch_unwind(|| on_touch(action, x, y));
}

fn on_touch(action: i32, x: f32, y: f32) {
	if !picking() {
		return;
	}
	let d = inspect::density();
	let (x, y) = (x / d, y / d);
	let hit = java::with_env(|env, j: &Java| Ok(inspect::hits(env, j, x, y)?.into_iter().next()));
	let Ok(Some(h)) = hit else { return };
	let key = h.path.last().copied().unwrap_or(0);
	match action {
		// (down, move)
		0 | 2 => {
			if LAST_HOVER.swap(key, Ordering::Relaxed) != key {
				let _ = inspect::highlight(Some(key), true);
				mobile_core::inspector::broadcast("pick.hover", serde_json::to_value(event(&h, false)).unwrap_or_default());
			}
		}
		// (up)
		1 => {
			PICKING.store(false, Ordering::Release);
			let ev = event(&h, true);
			crate::log(&format!("inspector: picked a {}", h.tag));
			mobile_core::inspector::broadcast("pick.done", serde_json::to_value(ev).unwrap_or_default());
			// (the overlays come off after this touch is over, not inside it)
			crate::main_thread::run(move || {
				stop(false, true);
				let _ = inspect::highlight(Some(key), true);
			});
		}
		_ => {}
	}
}
