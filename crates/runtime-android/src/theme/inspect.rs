//! What the inspector sees of Phoenix's views (main thread): Phoenix's views
//! as an element tree (`gpui.tree`), one view's properties and the rules
//! that matched it (`gpui.style`), an outline over one (`gpui.highlight`),
//! the view under a point (`gpui.hit`). The Android view tree as it is
//! (`views.tree`) too. The picker is in `pick`.
//!
//! An element's key is its view's `System.identityHashCode`: only ever
//! looked up among the views in the windows now. Positions are in dp from
//! the window's top-left, like a sheet's lengths.

use super::apply::{self, STYLED};
use super::tree::{self, MAX_DEPTH};
use super::{CACHE, MEDIA};
use crate::java::{self, Java, Result, call_float, call_int, call_obj, call_void, int, obj};
use bd_css::{MediaContext, Platform};
use devtools_protocol::{GpuiIdPart, GpuiNode, GpuiWindow, ViewNode, WindowNode};
use jni::JNIEnv;
use jni::objects::{GlobalRef, JIntArray, JObject};
use mobile_core::Kind;
use mobile_core::inspector::id_part;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::time::Instant;

thread_local! {
	/// The outline on screen: (the window's root view, the drawable)
	static HIGHLIGHT: RefCell<Option<(GlobalRef, GlobalRef)>> = const { RefCell::new(None) };
}

/// px per dp (from the last pass).
pub(super) fn density() -> f32 {
	let d = MEDIA.with(|m| m.get().2);
	if d > 0.0 { d } else { 1.0 }
}

fn key_of(env: &mut JNIEnv, j: &Java, v: &JObject) -> Result<u64> {
	Ok(java::identity(env, j, v)? as u32 as u64)
}

/// Every window's root view.
pub(super) fn roots<'l>(env: &mut JNIEnv<'l>, j: &Java) -> Result<Vec<JObject<'l>>> {
	let list =
		unsafe { env.call_static_method_unchecked(java::class(&j.inspector), j.window_views, jni::signature::ReturnType::Object, &[]) }?.l()?;
	let n = call_int(env, &list, j.list_size, &[])?;
	let mut out = vec![];
	for i in 0..n {
		let r = call_obj(env, &list, j.list_get, &[int(i)])?;
		if !r.is_null() {
			out.push(r);
		}
	}
	env.delete_local_ref(list)?;
	Ok(out)
}

fn children<'l>(env: &mut JNIEnv<'l>, j: &Java, v: &JObject, group: bool) -> Result<Vec<JObject<'l>>> {
	if !group {
		return Ok(vec![]);
	}
	let n = call_int(env, v, j.child_count, &[])?;
	let mut out = vec![];
	for i in 0..n {
		let c = call_obj(env, v, j.child_at, &[int(i)])?;
		if !c.is_null() {
			out.push(c);
		}
	}
	Ok(out)
}

/// The view's box in its window, in dp.
fn in_window(env: &mut JNIEnv, j: &Java, v: &JObject) -> Result<[f32; 4]> {
	let a: JIntArray = env.new_int_array(2)?;
	call_void(env, v, j.location_in_window, &[obj(&a)])?;
	let mut xy = [0i32; 2];
	env.get_int_array_region(&a, 0, &mut xy)?;
	env.delete_local_ref(a)?;
	let (w, h) = (call_int(env, v, j.width, &[])?, call_int(env, v, j.height, &[])?);
	let d = density();
	Ok([xy[0] as f32 / d, xy[1] as f32 / d, w as f32 / d, h as f32 / d])
}

fn class_name(env: &mut JNIEnv, j: &Java, v: &JObject) -> Result<String> {
	let c = call_obj(env, v, j.get_class, &[])?;
	let n = call_obj(env, &c, j.class_name, &[])?;
	let s = java::string(env, n)?.unwrap_or_default();
	env.delete_local_ref(c)?;
	Ok(s)
}

fn shown(env: &mut JNIEnv, j: &Java, v: &JObject, key: u64) -> Result<bool> {
	Ok(call_int(env, v, j.visibility, &[])? == 0 || apply::is_hidden(key as usize))
}

/// A text view's text, for the element tree (as iOS shows it).
fn text_of(env: &mut JNIEnv, j: &Java, v: &JObject) -> Result<Option<String>> {
	let cs = call_obj(env, v, j.text, &[])?;
	if cs.is_null() {
		return Ok(None);
	}
	let s = call_obj(env, &cs, j.to_string, &[])?;
	let t = java::string(env, s)?;
	env.delete_local_ref(cs)?;
	Ok(t)
}

// ------------------------------------------------------------------ trees

/// Every window's Phoenix views, as elements.
pub fn wire() -> std::result::Result<Vec<GpuiWindow>, String> {
	fn walk(
		env: &mut JNIEnv,
		j: &Java,
		v: JObject,
		path: &mut Vec<GpuiIdPart>,
		out: &mut Vec<GpuiNode>,
		count: &mut usize,
		depth: usize,
	) -> Result<()> {
		let key = key_of(env, j, &v)?;
		if !shown(env, j, &v, key)? || depth > MAX_DEPTH {
			env.delete_local_ref(v)?;
			return Ok(());
		}
		let info = tree::class_info(env, j, &v)?;
		let kids = children(env, j, &v, info.group)?;
		if !info.phoenix {
			for c in kids {
				walk(env, j, c, path, out, count, depth + 1)?;
			}
			env.delete_local_ref(v)?;
			return Ok(());
		}
		*count += 1;
		let own = tree::element_id(env, j, &v)?.map(|i| id_part(&i));
		if let Some(p) = &own {
			path.push(p.clone());
		}
		let mut nodes = vec![];
		for c in kids {
			walk(env, j, c, path, &mut nodes, count, depth + 1)?;
		}
		let text = if info.kind == Kind::Text { text_of(env, j, &v)? } else { None };
		out.push(GpuiNode {
			key,
			tag: info.tag.into(),
			id: if own.is_some() { path.clone() } else { vec![] },
			groups: vec![],
			views: vec![],
			components: vec![],
			elements: vec![info.native.into()],
			bounds: Some(in_window(env, j, &v)?),
			text,
			reused: false,
			children: nodes,
		});
		if own.is_some() {
			path.pop();
		}
		env.delete_local_ref(v)?;
		Ok(())
	}
	java::with_env(|env, j| {
		let mut out = vec![];
		for (i, r) in roots(env, j)?.into_iter().enumerate() {
			let t0 = Instant::now();
			let key = key_of(env, j, &r)?;
			let title = class_name(env, j, &r)?;
			let bounds = in_window(env, j, &r)?;
			let mut children = vec![];
			let mut count = 0;
			let info = tree::class_info(env, j, &r)?;
			for c in self::children(env, j, &r, info.group)? {
				walk(env, j, c, &mut vec![], &mut children, &mut count, 1)?;
			}
			out.push(GpuiWindow {
				ns_window: Some(key),
				title: Some(title),
				ordinal: i as u32,
				frame: 0,
				elements: count,
				build_us: t0.elapsed().as_micros() as u64,
				stats: String::new(),
				root: GpuiNode {
					key,
					tag: "window".into(),
					id: vec![],
					groups: vec![],
					views: vec![],
					components: vec![],
					elements: vec![],
					bounds: Some(bounds),
					text: None,
					reused: false,
					children,
				},
			});
			env.delete_local_ref(r)?;
		}
		Ok(out)
	})
}

/// The Android view tree as it is.
pub fn views() -> std::result::Result<Vec<WindowNode>, String> {
	fn node(env: &mut JNIEnv, j: &Java, v: &JObject, depth: usize) -> Result<ViewNode> {
		let d = density();
		let info = tree::class_info(env, j, v)?;
		let frame = [
			call_int(env, v, j.left, &[])? as f64 / d as f64,
			call_int(env, v, j.top, &[])? as f64 / d as f64,
			call_int(env, v, j.width, &[])? as f64 / d as f64,
			call_int(env, v, j.height, &[])? as f64 / d as f64,
		];
		let mut kids = vec![];
		if depth < MAX_DEPTH {
			for c in children(env, j, v, info.group)? {
				kids.push(node(env, j, &c, depth + 1)?);
				env.delete_local_ref(c)?;
			}
		}
		Ok(ViewNode {
			id: key_of(env, j, v)?,
			class: class_name(env, j, v)?,
			frame,
			hidden: call_int(env, v, j.visibility, &[])? != 0,
			flipped: true,
			layer_class: None,
			identifier: if info.phoenix { tree::element_id(env, j, v)? } else { None },
			children: kids,
		})
	}
	java::with_env(|env, j| {
		let mut out = vec![];
		for r in roots(env, j)? {
			let root = node(env, j, &r, 0)?;
			out.push(WindowNode {
				id: root.id,
				title: root.class.clone(),
				frame: root.frame,
				key: false,
				root,
			});
			env.delete_local_ref(r)?;
		}
		Ok(out)
	})
}

/// A view in the windows now, by key (any view; `phoenix`: Phoenix's only).
fn find<'l>(env: &mut JNIEnv<'l>, j: &Java, key: u64, phoenix: bool) -> Result<Option<JObject<'l>>> {
	fn walk<'l>(env: &mut JNIEnv<'l>, j: &Java, v: JObject<'l>, key: u64, phoenix: bool, depth: usize) -> Result<Option<JObject<'l>>> {
		let info = tree::class_info(env, j, &v)?;
		if key_of(env, j, &v)? == key && (!phoenix || info.phoenix) {
			return Ok(Some(v));
		}
		if depth < MAX_DEPTH {
			for c in children(env, j, &v, info.group)? {
				if let Some(f) = walk(env, j, c, key, phoenix, depth + 1)? {
					return Ok(Some(f));
				}
			}
		}
		env.delete_local_ref(v)?;
		Ok(None)
	}
	for r in roots(env, j)? {
		if let Some(f) = walk(env, j, r, key, phoenix, 0)? {
			return Ok(Some(f));
		}
	}
	Ok(None)
}

/// How a text view draws its text: the text's class and the kinds of spans
/// in it (never the text), its typeface and size.
fn text_props(env: &mut JNIEnv, j: &Java, v: &JObject) -> Result<Vec<(String, String)>> {
	let mut out = vec![];
	let cs = call_obj(env, v, j.text, &[])?;
	if !cs.is_null() {
		out.push(("text class".into(), class_name(env, j, &cs)?));
		if env.is_instance_of(&cs, "android/text/Spanned")? {
			let len = env.call_method(&cs, "length", "()I", &[])?.i()?;
			let object = env.find_class("java/lang/Object")?;
			let spans = env
				.call_method(
					&cs,
					"getSpans",
					"(IILjava/lang/Class;)[Ljava/lang/Object;",
					&[jni::objects::JValue::Int(0), jni::objects::JValue::Int(len), jni::objects::JValue::Object(&object)],
				)?
				.l()?;
			let arr = jni::objects::JObjectArray::from(spans);
			let n = env.get_array_length(&arr)?;
			let mut kinds = std::collections::BTreeMap::<String, usize>::new();
			for i in 0..n {
				let sp = env.get_object_array_element(&arr, i)?;
				*kinds.entry(class_name(env, j, &sp)?).or_default() += 1;
				env.delete_local_ref(sp)?;
			}
			out.push(("spans".into(), kinds.iter().map(|(k, n)| format!("{k}×{n}")).collect::<Vec<_>>().join(", ")));
		}
		env.delete_local_ref(cs)?;
	}
	let tf = env.call_method(v, "getTypeface", "()Landroid/graphics/Typeface;", &[])?.l()?;
	if !tf.is_null() {
		let w = env.call_method(&tf, "getWeight", "()I", &[])?.i()?;
		let it = env.call_method(&tf, "isItalic", "()Z", &[])?.z()?;
		out.push(("typeface".into(), format!("weight {w}{}", if it { ", italic" } else { "" })));
	}
	let size = env.call_method(v, "getTextSize", "()F", &[])?.f()?;
	out.push(("textSize".into(), format!("{size} px ({:.1} dp)", size / density())));
	Ok(out)
}

fn hex(c: i32) -> String {
	format!("#{:08x}", c as u32)
}

// ------------------------------------------------------------------ one view

/// One view: its Android properties, BD's look on it, the rules that matched.
pub fn style(key: u64) -> std::result::Result<Value, String> {
	java::with_env(|env, j| {
		let Some(v) = find(env, j, key, true)? else {
			return Ok(json!({ "error": "no such element" }));
		};
		let r = in_window(env, j, &v)?;
		let mut s: Vec<(String, String)> = vec![
			("class".into(), class_name(env, j, &v)?),
			("frame".into(), format!("{:.1} {:.1} {:.1}×{:.1} dp", r[0], r[1], r[2], r[3])),
		];
		let bg = call_obj(env, &v, j.background, &[])?;
		let bg_desc = if bg.is_null() {
			"none".into()
		} else if env.is_instance_of(&bg, java::class(&j.color_drawable))? {
			format!("ColorDrawable {}", hex(call_int(env, &bg, j.color_drawable_color, &[])?))
		} else {
			class_name(env, j, &bg)?
		};
		env.delete_local_ref(bg)?;
		s.push(("background".into(), bg_desc));
		s.push(("alpha".into(), format!("{}", call_float(env, &v, j.alpha)?)));
		s.push((
			"visibility".into(),
			match call_int(env, &v, j.visibility, &[])? {
				0 => "visible".into(),
				4 => "invisible".into(),
				8 => "gone".into(),
				x => x.to_string(),
			},
		));
		let info = tree::class_info(env, j, &v)?;
		if matches!(info.kind, Kind::Text | Kind::Input) {
			s.push(("textColor".into(), hex(call_int(env, &v, j.text_color, &[])?)));
			s.extend(text_props(env, j, &v)?);
		}
		let k = key as usize;
		if let Some(l) = STYLED.with(|m| m.borrow().get(&k).map(|s| format!("{:?}", s.look))) {
			s.push(("bd look".into(), l));
		}
		env.delete_local_ref(v)?;
		// (the rules that matched, from the sheets on now)
		let b = tree::build(env, j, &apply::is_hidden)?;
		let at = b.nodes.iter().position(|n| n.key == k);
		let rules: Vec<Value> = match (at, mobile_core::sheets::ENGINE.lock()) {
			(Some(i), Ok(g)) => match g.as_ref() {
				Some(e) => {
					let media = MediaContext {
						platform: Platform::Android,
						coarse_pointer: true,
						can_hover: false,
						width: b.size.0,
						height: b.size.1,
						resolution: b.density,
						..Default::default()
					};
					mobile_core::inspector::matched_rules(e, b.tree.node(i), &media)
				}
				None => vec![],
			},
			_ => vec![],
		};
		for r in &rules {
			s.push((
				format!("rule {}", r["selector"].as_str().unwrap_or_default()),
				r["decls"]
					.as_array()
					.map(|d| d.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; "))
					.unwrap_or_default(),
			));
		}
		let attrs: Vec<String> = at
			.map(|i| b.tree.nodes[i].attrs.iter().map(|(a, v)| format!("{a}=\"{v}\"")).collect())
			.unwrap_or_default();
		s.push(("attributes".into(), attrs.join(" ")));
		s.push(("styled by bd".into(), format!("{}", STYLED.with(|m| m.borrow().contains_key(&k)))));
		s.push(("style cached".into(), format!("{}", CACHE.with(|c| c.borrow().contains(k)))));
		Ok(json!({ "style": s.into_iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(), "rules": rules }))
	})
}

/// Outline a view (None: take the outline off).
pub fn highlight(key: Option<u64>, phoenix: bool) -> std::result::Result<(), String> {
	java::with_env(|env, j| {
		if let Some((root, d)) = HIGHLIGHT.with(|h| h.borrow_mut().take()) {
			let o = call_obj(env, root.as_obj(), j.overlay, &[])?;
			call_void(env, &o, j.overlay_remove, &[obj(d.as_obj())])?;
			call_void(env, root.as_obj(), j.invalidate, &[])?;
		}
		let Some(key) = key else { return Ok(Ok(())) };
		let Some(v) = find(env, j, key, phoenix)? else {
			return Ok(Err("no such element".into()));
		};
		let r = in_window(env, j, &v)?;
		let dn = density();
		let root = call_obj(env, &v, j.root_view, &[])?;
		let d = unsafe { env.new_object_unchecked(java::class(&j.gradient), j.gradient_new, &[]) }?;
		call_void(env, &d, j.gradient_color, &[int(0x40598cffu32 as i32)])?;
		call_void(env, &d, j.gradient_stroke, &[int((1.5 * dn).round() as i32), int(0xff598cffu32 as i32)])?;
		let px = |x: f32| int((x * dn).round() as i32);
		call_void(env, &d, j.set_bounds, &[px(r[0]), px(r[1]), px(r[0] + r[2]), px(r[1] + r[3])])?;
		let o = call_obj(env, &root, j.overlay, &[])?;
		call_void(env, &o, j.overlay_add, &[obj(&d)])?;
		call_void(env, &root, j.invalidate, &[])?;
		let kept = (env.new_global_ref(&root)?, env.new_global_ref(&d)?);
		HIGHLIGHT.with(|h| *h.borrow_mut() = Some(kept));
		Ok(Ok(()))
	})
	.and_then(|r| r)
}

/// A Phoenix view under a point: the keys from its window down to it, its
/// box (dp), tag and `tag#id`.
pub struct Hit {
	pub path: Vec<u64>,
	pub bounds: [f32; 4],
	pub tag: &'static str,
	pub label: String,
}

/// A container that draws (a background) or takes taps.
fn takes_touches(env: &mut JNIEnv, j: &Java, v: &JObject) -> Result<bool> {
	let bg = call_obj(env, v, j.background, &[])?;
	let drawn = !bg.is_null();
	env.delete_local_ref(bg)?;
	Ok(drawn || crate::java::call_bool(env, v, j.clickable)?)
}

/// The deepest Phoenix view under the point in `v` (front-most first) that
/// a finger is on: a leaf (text, image, …), or a container that draws or
/// takes taps.
fn down(env: &mut JNIEnv, j: &Java, v: &JObject, x: f32, y: f32, depth: usize) -> Result<Option<Hit>> {
	let key = key_of(env, j, v)?;
	if !shown(env, j, v, key)? || call_float(env, v, j.alpha)? < 0.01 || depth > MAX_DEPTH {
		return Ok(None);
	}
	let info = tree::class_info(env, j, v)?;
	for c in children(env, j, v, info.group)?.into_iter().rev() {
		let found = down(env, j, &c, x, y, depth + 1)?;
		env.delete_local_ref(c)?;
		if let Some(mut h) = found {
			if info.phoenix {
				h.path.insert(0, key);
			}
			return Ok(Some(h));
		}
	}
	if !info.phoenix || !(!info.group || takes_touches(env, j, v)?) {
		// (a layer that draws nothing and takes no taps, like a full-window
		// container for overlays: what's behind it is what the finger is on)
		return Ok(None);
	}
	let r = in_window(env, j, v)?;
	if x < r[0] || y < r[1] || x >= r[0] + r[2] || y >= r[1] + r[3] {
		return Ok(None);
	}
	let label = match tree::element_id(env, j, v)? {
		Some(i) => format!("{}#{i}", info.tag),
		None => info.tag.into(),
	};
	Ok(Some(Hit {
		path: vec![key],
		bounds: r,
		tag: info.tag,
		label,
	}))
}

/// The Phoenix view at a point (dp, window coordinates) in each window,
/// front window first.
pub fn hits(env: &mut JNIEnv, j: &Java, x: f32, y: f32) -> Result<Vec<Hit>> {
	let mut out = vec![];
	for r in roots(env, j)?.into_iter().rev() {
		let rk = key_of(env, j, &r)?;
		if let Some(mut h) = down(env, j, &r, x, y, 0)? {
			h.path.insert(0, rk);
			out.push(h);
		}
		env.delete_local_ref(r)?;
	}
	Ok(out)
}

/// `gpui.hit`: [`hits`] as the inspector wants them.
pub fn hit(x: f32, y: f32) -> std::result::Result<Value, String> {
	java::with_env(|env, j| {
		let out = hits(env, j, x, y)?
			.into_iter()
			.map(|h| json!({ "key": h.path.last(), "label": h.label, "bounds": h.bounds, "depth": h.path.len(), "path": h.path }))
			.collect();
		Ok(Value::Array(out))
	})
}
