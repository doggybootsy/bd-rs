//! The style tree: Phoenix's views, in window order.
//!
//! - tag: `div`, `text`, `img`, `list`, `canvas`, `input`, from the Android
//!   class the view is built on, and `native="FrameLayout"` (that class's
//!   name: Phoenix's own class names are minified and change every build)
//! - id: the element's `.id()` (the view's accessibility id);
//!   `navigation.server:8642…` → id `navigation.server`, `gpui-index="8642…"`
//! - `gpui-path`: the ids of it and its ancestors joined with `/`
//! - state: `:active` while pressed, `:focus` when focused
//!
//! The same as iOS, so a theme's selectors work on both. Other views
//! (Android's own, wrappers) fold into their nearest Phoenix parent.

use crate::java::{self, Java, Result, call_bool, call_int, call_obj, int};
use bd_css::ElementState;
use bd_css::owned::{NodeData, OwnedTree};
use jni::JNIEnv;
use jni::objects::{GlobalRef, JObject};
use mobile_core::Kind;
use std::cell::RefCell;

/// What BD makes of a view class.
#[derive(Clone, Copy)]
pub(super) struct ClassInfo {
	/// one of Phoenix's (`com.discord.nativeapp.…`)
	pub phoenix: bool,
	/// a `ViewGroup` (has children)
	pub group: bool,
	pub kind: Kind,
	pub tag: &'static str,
	/// the Android class it's built on (`FrameLayout`, `TextView`, …)
	pub native: &'static str,
}

thread_local! {
	/// every view class seen (main thread)
	static CLASSES: RefCell<Vec<(GlobalRef, ClassInfo)>> = const { RefCell::new(Vec::new()) };
}

pub struct Node<'l> {
	pub view: JObject<'l>,
	pub kind: Kind,
	/// what its style is kept by (`System.identityHashCode`)
	pub key: usize,
}

#[derive(Default)]
pub struct Built<'l> {
	pub tree: OwnedTree,
	pub nodes: Vec<Node<'l>>,
	pub sigs: Vec<u64>,
	/// the largest window, in dp
	pub size: (f32, f32),
	/// px per dp
	pub density: f32,
}

/// Walk every window (main thread). Views BD hid stay in (`hidden` says
/// which keys), so their rules keep matching.
pub fn build<'l>(env: &mut JNIEnv<'l>, j: &Java, hidden: &dyn Fn(usize) -> bool) -> Result<Built<'l>> {
	let mut b = Built {
		density: 1.0,
		..Default::default()
	};
	let list =
		unsafe { env.call_static_method_unchecked(java::class(&j.inspector), j.window_views, jni::signature::ReturnType::Object, &[]) }?.l()?;
	let n = call_int(env, &list, j.list_size, &[])?;
	let mut px = (0, 0);
	for i in 0..n {
		let root = call_obj(env, &list, j.list_get, &[int(i)])?;
		if root.is_null() {
			continue;
		}
		let (w, h) = (call_int(env, &root, j.width, &[])?, call_int(env, &root, j.height, &[])?);
		if w * h > px.0 * px.1 {
			px = (w, h);
			let res = call_obj(env, &root, j.resources, &[])?;
			let m = call_obj(env, &res, j.display_metrics, &[])?;
			b.density = env
				.get_field_unchecked(&m, j.density, jni::signature::ReturnType::Primitive(jni::signature::Primitive::Float))?
				.f()?;
			env.delete_local_ref(m)?;
			env.delete_local_ref(res)?;
		}
		walk(env, j, root, None, &mut b, &mut vec![], hidden, 0)?;
	}
	env.delete_local_ref(list)?;
	if b.density <= 0.0 {
		b.density = 1.0;
	}
	b.size = (px.0 as f32 / b.density, px.1 as f32 / b.density);
	b.sigs = mobile_core::style::signatures(&b.tree);
	Ok(b)
}

/// The view's class: what BD makes of it (cached per class).
pub(super) fn class_info(env: &mut JNIEnv, j: &Java, v: &JObject) -> Result<ClassInfo> {
	let c = call_obj(env, v, j.get_class, &[])?;
	let known = CLASSES.with(|k| {
		k.borrow()
			.iter()
			.find(|(g, _)| env.is_same_object(g.as_obj(), &c).unwrap_or(false))
			.map(|(_, i)| *i)
	});
	if let Some(i) = known {
		env.delete_local_ref(c)?;
		return Ok(i);
	}
	// (its name, then its superclasses' up to Object)
	let mut chain = vec![];
	let mut at = env.new_local_ref(&c)?;
	while !at.is_null() {
		let name = call_obj(env, &at, j.class_name, &[])?;
		chain.push(java::string(env, name)?.unwrap_or_default());
		let up = call_obj(env, &at, j.superclass, &[])?;
		env.delete_local_ref(at)?;
		at = up;
	}
	let has = |n: &str| chain.iter().any(|c| c == n);
	let (kind, tag) = if has("android.widget.EditText") {
		(Kind::Input, "input")
	} else if has("android.widget.TextView") {
		(Kind::Text, "text")
	} else if has("android.widget.ImageView") {
		(Kind::Image, "img")
	} else if has("androidx.recyclerview.widget.RecyclerView") {
		(Kind::Other, "list")
	} else if has("android.view.TextureView") || has("android.view.SurfaceView") {
		(Kind::Other, "canvas")
	} else {
		(Kind::Box, "div")
	};
	let native = chain
		.iter()
		.find(|c| c.starts_with("android.") || c.starts_with("androidx."))
		.map(|c| c.rsplit('.').next().unwrap_or(c))
		.unwrap_or("View");
	let info = ClassInfo {
		phoenix: chain.first().is_some_and(|c| c.starts_with("com.discord.nativeapp.")),
		group: has("android.view.ViewGroup"),
		kind,
		tag,
		native: Box::leak(native.to_owned().into_boxed_str()),
	};
	let g = env.new_global_ref(&c)?;
	env.delete_local_ref(c)?;
	CLASSES.with(|k| k.borrow_mut().push((g, info)));
	Ok(info)
}

/// The view's accessibility id: Phoenix's element id.
pub(super) fn element_id(env: &mut JNIEnv, j: &Java, v: &JObject) -> Result<Option<String>> {
	let info = call_obj(env, v, j.node_info, &[])?;
	if info.is_null() {
		return Ok(None);
	}
	let s = call_obj(env, &info, j.resource_name, &[])?;
	let id = java::string(env, s)?;
	env.delete_local_ref(info)?;
	Ok(id.filter(|i| !i.is_empty()))
}

/// How deep the walk goes (Phoenix's trees run ~90 deep; this stops a cycle).
pub(super) const MAX_DEPTH: usize = 256;

fn walk<'l>(
	env: &mut JNIEnv<'l>,
	j: &Java,
	v: JObject<'l>,
	parent: Option<usize>,
	b: &mut Built<'l>,
	path: &mut Vec<String>,
	hidden: &dyn Fn(usize) -> bool,
	depth: usize,
) -> Result<()> {
	let key = java::identity(env, j, &v)? as u32 as usize;
	if call_int(env, &v, j.visibility, &[])? != 0 && !hidden(key) {
		// (hidden by Phoenix: nothing in it shows)
		env.delete_local_ref(v)?;
		return Ok(());
	}
	let info = class_info(env, j, &v)?;
	let mut here = parent;
	let mut pushed = false;
	if info.phoenix {
		let mut d = NodeData::new(info.tag);
		d.attrs.push(("native".into(), info.native.into()));
		if let Some(id) = element_id(env, j, &v)? {
			let own = match id.rsplit_once(':') {
				Some((name, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
					d.attrs.push(("gpui-index".into(), n.to_owned()));
					name.to_owned()
				}
				_ => id,
			};
			path.push(own.clone());
			d.id = Some(own);
			pushed = true;
		}
		if !path.is_empty() {
			d.attrs.push(("gpui-path".into(), path.join("/")));
		}
		let mut state = 0;
		if call_bool(env, &v, j.pressed)? {
			state |= ElementState::ACTIVE;
		}
		if call_bool(env, &v, j.focused)? {
			state |= ElementState::FOCUS | ElementState::FOCUS_VISIBLE;
		}
		d.state = state;
		here = Some(b.tree.add(parent, d));
		b.nodes.push(Node {
			view: env.new_local_ref(&v)?,
			kind: info.kind,
			key,
		});
	}
	if info.group && depth < MAX_DEPTH {
		let n = call_int(env, &v, j.child_count, &[])?;
		for i in 0..n {
			let c = call_obj(env, &v, j.child_at, &[int(i)])?;
			if !c.is_null() {
				walk(env, j, c, here, b, path, hidden, depth + 1)?;
			}
		}
	}
	if pushed {
		path.pop();
	}
	env.delete_local_ref(v)?;
	Ok(())
}
