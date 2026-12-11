//! Java from Rust: the process's VM, and the classes and methods BD calls,
//! looked up once (a lookup per call would cost more than the call).
//!
//! Only framework classes (`android.*`, `java.*`): BD's calls come from the
//! main looper, where `FindClass` sees the boot class loader, not the app's.

use jni::JNIEnv;
use jni::objects::{GlobalRef, JClass, JFieldID, JMethodID, JObject, JStaticMethodID, JValue};
use jni::signature::{Primitive, ReturnType};
use jni::sys::jvalue;
use std::sync::OnceLock;

pub type Result<T> = jni::errors::Result<T>;

/// The process's JavaVM (BD isn't loaded by `System.loadLibrary`, so it
/// never gets `JNI_OnLoad`: it asks ART for the VM instead).
pub fn vm() -> Option<&'static jni::JavaVM> {
	static VM: OnceLock<Option<jni::JavaVM>> = OnceLock::new();
	VM.get_or_init(|| unsafe {
		type GetVms = unsafe extern "C" fn(*mut *mut jni::sys::JavaVM, jni::sys::jsize, *mut jni::sys::jsize) -> jni::sys::jint;
		let lib = libc::dlopen(c"libnativehelper.so".as_ptr(), libc::RTLD_NOW);
		let lib = if lib.is_null() {
			libc::dlopen(c"libart.so".as_ptr(), libc::RTLD_NOW)
		} else {
			lib
		};
		if lib.is_null() {
			return None;
		}
		let f = libc::dlsym(lib, c"JNI_GetCreatedJavaVMs".as_ptr());
		if f.is_null() {
			return None;
		}
		let f: GetVms = std::mem::transmute(f);
		let mut vm = std::ptr::null_mut();
		let mut n = 0;
		if f(&mut vm, 1, &mut n) != 0 || n < 1 || vm.is_null() {
			return None;
		}
		jni::JavaVM::from_raw(vm).ok()
	})
	.as_ref()
}

/// A pending Java exception, cleared (so the next call works).
pub fn clear(env: &mut JNIEnv) {
	if env.exception_check().unwrap_or(false) {
		let _ = env.exception_clear();
	}
}

/// The classes and methods BD uses.
pub struct Java {
	pub system: GlobalRef,
	pub identity_hash: JStaticMethodID,
	pub inspector: GlobalRef,
	pub window_views: JStaticMethodID,
	pub list_size: JMethodID,
	pub list_get: JMethodID,
	pub get_class: JMethodID,
	pub class_name: JMethodID,
	pub superclass: JMethodID,
	pub child_count: JMethodID,
	pub child_at: JMethodID,
	pub visibility: JMethodID,
	pub set_visibility: JMethodID,
	pub width: JMethodID,
	pub height: JMethodID,
	pub pressed: JMethodID,
	pub focused: JMethodID,
	pub node_info: JMethodID,
	pub resource_name: JMethodID,
	pub background: JMethodID,
	pub set_background: JMethodID,
	pub alpha: JMethodID,
	pub set_alpha: JMethodID,
	pub resources: JMethodID,
	pub display_metrics: JMethodID,
	pub density: JFieldID,
	pub text_color: JMethodID,
	pub text_colors: JMethodID,
	pub set_text_color: JMethodID,
	pub set_text_colors: JMethodID,
	pub gradient: GlobalRef,
	pub gradient_new: JMethodID,
	pub gradient_color: JMethodID,
	pub gradient_radii: JMethodID,
	pub gradient_stroke: JMethodID,
	pub color_drawable: GlobalRef,
	pub color_drawable_color: JMethodID,
	pub left: JMethodID,
	pub top: JMethodID,
	pub location_in_window: JMethodID,
	pub overlay: JMethodID,
	pub overlay_add: JMethodID,
	pub overlay_remove: JMethodID,
	pub invalidate: JMethodID,
	pub set_bounds: JMethodID,
	pub text: JMethodID,
	pub to_string: JMethodID,
	pub root_view: JMethodID,
	pub clickable: JMethodID,
}

// (method and field ids stay valid while their class is loaded: these are
// framework classes, never unloaded)
unsafe impl Send for Java {}
unsafe impl Sync for Java {}

/// The table, looked up on first use.
pub fn java(env: &mut JNIEnv) -> Option<&'static Java> {
	static J: OnceLock<Option<Java>> = OnceLock::new();
	J.get_or_init(|| {
		let j = lookup(env);
		if let Err(e) = &j {
			clear(env);
			crate::log(&format!("JNI lookup failed: {e}"));
		}
		j.ok()
	})
	.as_ref()
}

fn lookup(env: &mut JNIEnv) -> Result<Java> {
	let class = |env: &mut JNIEnv, name: &str| -> Result<GlobalRef> {
		let c = env.find_class(name)?;
		let g = env.new_global_ref(&c)?;
		env.delete_local_ref(c)?;
		Ok(g)
	};
	let system = class(env, "java/lang/System")?;
	let inspector = class(env, "android/view/inspector/WindowInspector")?;
	let list = class(env, "java/util/List")?;
	let object = class(env, "java/lang/Object")?;
	let jclass = class(env, "java/lang/Class")?;
	let view = class(env, "android/view/View")?;
	let view_group = class(env, "android/view/ViewGroup")?;
	let info = class(env, "android/view/accessibility/AccessibilityNodeInfo")?;
	let resources = class(env, "android/content/res/Resources")?;
	let metrics = class(env, "android/util/DisplayMetrics")?;
	let text = class(env, "android/widget/TextView")?;
	let gradient = class(env, "android/graphics/drawable/GradientDrawable")?;
	let color_drawable = class(env, "android/graphics/drawable/ColorDrawable")?;
	let drawable = class(env, "android/graphics/drawable/Drawable")?;
	let overlay = class(env, "android/view/ViewOverlay")?;
	Ok(Java {
		identity_hash: env.get_static_method_id(&system, "identityHashCode", "(Ljava/lang/Object;)I")?,
		window_views: env.get_static_method_id(&inspector, "getGlobalWindowViews", "()Ljava/util/List;")?,
		list_size: env.get_method_id(&list, "size", "()I")?,
		list_get: env.get_method_id(&list, "get", "(I)Ljava/lang/Object;")?,
		get_class: env.get_method_id(&object, "getClass", "()Ljava/lang/Class;")?,
		class_name: env.get_method_id(&jclass, "getName", "()Ljava/lang/String;")?,
		superclass: env.get_method_id(&jclass, "getSuperclass", "()Ljava/lang/Class;")?,
		child_count: env.get_method_id(&view_group, "getChildCount", "()I")?,
		child_at: env.get_method_id(&view_group, "getChildAt", "(I)Landroid/view/View;")?,
		visibility: env.get_method_id(&view, "getVisibility", "()I")?,
		set_visibility: env.get_method_id(&view, "setVisibility", "(I)V")?,
		width: env.get_method_id(&view, "getWidth", "()I")?,
		height: env.get_method_id(&view, "getHeight", "()I")?,
		pressed: env.get_method_id(&view, "isPressed", "()Z")?,
		focused: env.get_method_id(&view, "isFocused", "()Z")?,
		node_info: env.get_method_id(
			&view,
			"createAccessibilityNodeInfo",
			"()Landroid/view/accessibility/AccessibilityNodeInfo;",
		)?,
		resource_name: env.get_method_id(&info, "getViewIdResourceName", "()Ljava/lang/String;")?,
		background: env.get_method_id(&view, "getBackground", "()Landroid/graphics/drawable/Drawable;")?,
		set_background: env.get_method_id(&view, "setBackground", "(Landroid/graphics/drawable/Drawable;)V")?,
		alpha: env.get_method_id(&view, "getAlpha", "()F")?,
		set_alpha: env.get_method_id(&view, "setAlpha", "(F)V")?,
		resources: env.get_method_id(&view, "getResources", "()Landroid/content/res/Resources;")?,
		display_metrics: env.get_method_id(&resources, "getDisplayMetrics", "()Landroid/util/DisplayMetrics;")?,
		density: env.get_field_id(&metrics, "density", "F")?,
		text_color: env.get_method_id(&text, "getCurrentTextColor", "()I")?,
		text_colors: env.get_method_id(&text, "getTextColors", "()Landroid/content/res/ColorStateList;")?,
		set_text_color: env.get_method_id(&text, "setTextColor", "(I)V")?,
		set_text_colors: env.get_method_id(&text, "setTextColor", "(Landroid/content/res/ColorStateList;)V")?,
		gradient_new: env.get_method_id(&gradient, "<init>", "()V")?,
		gradient_color: env.get_method_id(&gradient, "setColor", "(I)V")?,
		gradient_radii: env.get_method_id(&gradient, "setCornerRadii", "([F)V")?,
		gradient_stroke: env.get_method_id(&gradient, "setStroke", "(II)V")?,
		color_drawable_color: env.get_method_id(&color_drawable, "getColor", "()I")?,
		left: env.get_method_id(&view, "getLeft", "()I")?,
		top: env.get_method_id(&view, "getTop", "()I")?,
		location_in_window: env.get_method_id(&view, "getLocationInWindow", "([I)V")?,
		overlay: env.get_method_id(&view, "getOverlay", "()Landroid/view/ViewOverlay;")?,
		overlay_add: env.get_method_id(&overlay, "add", "(Landroid/graphics/drawable/Drawable;)V")?,
		overlay_remove: env.get_method_id(&overlay, "remove", "(Landroid/graphics/drawable/Drawable;)V")?,
		invalidate: env.get_method_id(&view, "invalidate", "()V")?,
		set_bounds: env.get_method_id(&drawable, "setBounds", "(IIII)V")?,
		text: env.get_method_id(&text, "getText", "()Ljava/lang/CharSequence;")?,
		to_string: env.get_method_id(&object, "toString", "()Ljava/lang/String;")?,
		root_view: env.get_method_id(&view, "getRootView", "()Landroid/view/View;")?,
		clickable: env.get_method_id(&view, "isClickable", "()Z")?,
		system,
		inspector,
		gradient,
		color_drawable,
	})
}

/// A global ref as the class it is.
pub fn class(g: &GlobalRef) -> &JClass<'static> {
	<&JClass>::from(g.as_obj())
}

pub fn obj(o: &JObject) -> jvalue {
	JValue::Object(o).as_jni()
}

pub fn int(i: i32) -> jvalue {
	JValue::Int(i).as_jni()
}

pub fn float(f: f32) -> jvalue {
	JValue::Float(f).as_jni()
}

// (the `unchecked` calls: the ids above were looked up with these
// signatures, and each call passes what its signature says)

pub fn call_int(env: &mut JNIEnv, o: &JObject, m: JMethodID, args: &[jvalue]) -> Result<i32> {
	unsafe { env.call_method_unchecked(o, m, ReturnType::Primitive(Primitive::Int), args) }?.i()
}

pub fn call_bool(env: &mut JNIEnv, o: &JObject, m: JMethodID) -> Result<bool> {
	unsafe { env.call_method_unchecked(o, m, ReturnType::Primitive(Primitive::Boolean), &[]) }?.z()
}

pub fn call_float(env: &mut JNIEnv, o: &JObject, m: JMethodID) -> Result<f32> {
	unsafe { env.call_method_unchecked(o, m, ReturnType::Primitive(Primitive::Float), &[]) }?.f()
}

pub fn call_void(env: &mut JNIEnv, o: &JObject, m: JMethodID, args: &[jvalue]) -> Result<()> {
	unsafe { env.call_method_unchecked(o, m, ReturnType::Primitive(Primitive::Void), args) }?;
	Ok(())
}

pub fn call_obj<'l>(env: &mut JNIEnv<'l>, o: &JObject, m: JMethodID, args: &[jvalue]) -> Result<JObject<'l>> {
	unsafe { env.call_method_unchecked(o, m, ReturnType::Object, args) }?.l()
}

/// `System.identityHashCode(o)`: what BD keeps a view's style by.
pub fn identity(env: &mut JNIEnv, j: &Java, o: &JObject) -> Result<i32> {
	unsafe { env.call_static_method_unchecked(class(&j.system), j.identity_hash, ReturnType::Primitive(Primitive::Int), &[obj(o)]) }?.i()
}

/// A Java string as Rust's (null: None).
pub fn string(env: &mut JNIEnv, s: JObject) -> Result<Option<String>> {
	if s.is_null() {
		return Ok(None);
	}
	let js = jni::objects::JString::from(s);
	let out: String = env.get_string(&js)?.into();
	env.delete_local_ref(js)?;
	Ok(Some(out))
}

/// Run `f` with the thread's JNIEnv in a local frame (refs it makes are
/// freed after); a Java exception is cleared and comes back as an error.
pub fn with_env<R>(f: impl FnOnce(&mut JNIEnv, &'static Java) -> Result<R>) -> std::result::Result<R, String> {
	let vm = vm().ok_or("no JavaVM")?;
	let mut env = vm.get_env().map_err(|e| format!("JNI env: {e}"))?;
	let j = java(&mut env).ok_or("JNI lookup failed")?;
	let r = env.with_local_frame(1024, |env| f(env, j));
	r.map_err(|e| {
		clear(&mut env);
		format!("JNI: {e}")
	})
}
