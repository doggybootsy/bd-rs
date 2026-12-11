//! Putting a look on an Android view, and Phoenix's own back.
//!
//! - background, border, radius: a `GradientDrawable` of BD's as the view's
//!   background (Phoenix's kept to put back; a plain colour of Phoenix's
//!   stays the fill when a rule sets only a border or radius)
//! - `opacity`: the view's alpha
//! - `display: none` / `visibility: hidden`: `INVISIBLE` (Phoenix lays its
//!   views out itself, so `GONE` would only leave a hole)
//! - `color` on text: the text view's colour
//!
//! Lengths in a sheet are CSS px, which Phoenix's layout treats as dp.
//! Each pass checks what Phoenix may have set since (a new background, a
//! text colour) and puts BD's back.

use crate::java::{self, Java, Result, call_float, call_int, call_obj, call_void, float, int, obj};
use jni::JNIEnv;
use jni::objects::{GlobalRef, JObject, WeakRef};
use mobile_core::Kind;
use mobile_core::look::{Look, Rgba4};
use std::cell::RefCell;
use std::collections::HashMap;

const INVISIBLE: i32 = 4;

/// A view BD styled: its look, and Phoenix's values from before.
pub struct Styled {
	pub look: Look,
	pub kind: Kind,
	view: WeakRef,
	/// Phoenix's background (it may have none), while BD's is on
	orig_bg: Option<Option<GlobalRef>>,
	ours_bg: Option<GlobalRef>,
	orig_alpha: Option<f32>,
	orig_visibility: Option<i32>,
	orig_text: Option<GlobalRef>,
}

impl Styled {
	fn holds_nothing(&self) -> bool {
		self.orig_bg.is_none() && self.orig_alpha.is_none() && self.orig_visibility.is_none() && self.orig_text.is_none()
	}
}

thread_local! {
	/// Styled views (main thread), by key
	pub static STYLED: RefCell<HashMap<usize, Styled>> = RefCell::new(HashMap::new());
}

/// BD hid this view (it stays in the style tree, so its rule keeps matching).
pub fn is_hidden(key: usize) -> bool {
	STYLED.with(|m| m.borrow().get(&key).is_some_and(|s| s.look.hidden))
}

/// `[r, g, b, a]` (0–1) as Android's ARGB.
pub fn argb(c: Rgba4) -> i32 {
	let b = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u32;
	((b(c[3]) << 24) | (b(c[0]) << 16) | (b(c[1]) << 8) | b(c[2])) as i32
}

/// The part of a look BD's background drawable draws.
fn shape(l: &Look) -> (Option<Rgba4>, Option<mobile_core::look::Border>, Option<[f32; 4]>) {
	(l.background, l.border, l.radius)
}

/// Put `look` on the view (an empty look: Phoenix's own back).
pub fn apply(env: &mut JNIEnv, j: &Java, v: &JObject, key: usize, kind: Kind, look: &Look, density: f32) -> Result<()> {
	let prev = STYLED.with(|m| m.borrow_mut().remove(&key));
	let mut s = match prev {
		Some(s) => s,
		None if *look == Look::default() => return Ok(()),
		None => Styled {
			look: Look::default(),
			kind,
			view: match env.new_weak_ref(v)? {
				Some(w) => w,
				None => return Ok(()),
			},
			orig_bg: None,
			ours_bg: None,
			orig_alpha: None,
			orig_visibility: None,
			orig_text: None,
		},
	};
	let r = put(env, j, v, &mut s, kind, look, density);
	s.look = look.clone();
	if !(s.holds_nothing() && *look == Look::default()) {
		STYLED.with(|m| m.borrow_mut().insert(key, s));
	}
	r
}

fn put(env: &mut JNIEnv, j: &Java, v: &JObject, s: &mut Styled, kind: Kind, look: &Look, density: f32) -> Result<()> {
	// background, border, radius
	if look.background.is_some() || look.border.is_some() || look.radius.is_some() {
		let cur = call_obj(env, v, j.background, &[])?;
		let ours_on = match &s.ours_bg {
			Some(o) => env.is_same_object(o.as_obj(), &cur)?,
			None => false,
		};
		if !ours_on {
			// (first time, or Phoenix set a background since: that one's its own)
			s.orig_bg = Some(if cur.is_null() { None } else { Some(env.new_global_ref(&cur)?) });
		}
		env.delete_local_ref(cur)?;
		if !ours_on || shape(&s.look) != shape(look) {
			let d = drawable(env, j, look, s.orig_bg.as_ref().and_then(|o| o.as_ref()), density)?;
			call_void(env, v, j.set_background, &[obj(&d)])?;
			s.ours_bg = Some(env.new_global_ref(&d)?);
			env.delete_local_ref(d)?;
		}
	} else if let Some(orig) = s.orig_bg.take() {
		let null = JObject::null();
		call_void(env, v, j.set_background, &[obj(orig.as_ref().map(|g| g.as_obj()).unwrap_or(&null))])?;
		s.ours_bg = None;
	}
	// opacity
	match look.opacity {
		Some(o) => {
			let cur = call_float(env, v, j.alpha)?;
			if s.orig_alpha.is_none() {
				s.orig_alpha = Some(cur);
			}
			if cur != o {
				call_void(env, v, j.set_alpha, &[float(o)])?;
			}
		}
		None => {
			if let Some(a) = s.orig_alpha.take() {
				call_void(env, v, j.set_alpha, &[float(a)])?;
			}
		}
	}
	// hidden
	if look.hidden {
		let cur = call_int(env, v, j.visibility, &[])?;
		if s.orig_visibility.is_none() {
			s.orig_visibility = Some(cur);
		}
		if cur != INVISIBLE {
			call_void(env, v, j.set_visibility, &[int(INVISIBLE)])?;
		}
	} else if let Some(vis) = s.orig_visibility.take() {
		call_void(env, v, j.set_visibility, &[int(vis)])?;
	}
	// text colour
	match look.text.color.filter(|_| matches!(kind, Kind::Text | Kind::Input)) {
		Some(c) => {
			if s.orig_text.is_none() {
				let cs = call_obj(env, v, j.text_colors, &[])?;
				if !cs.is_null() {
					s.orig_text = Some(env.new_global_ref(&cs)?);
				}
				env.delete_local_ref(cs)?;
			}
			let c = argb(c);
			if call_int(env, v, j.text_color, &[])? != c {
				call_void(env, v, j.set_text_color, &[int(c)])?;
			}
		}
		None => {
			if let Some(cs) = s.orig_text.take() {
				call_void(env, v, j.set_text_colors, &[obj(cs.as_obj())])?;
			}
		}
	}
	Ok(())
}

/// BD's background for a look: its colour (else Phoenix's plain colour, if
/// it had one), radii and border.
fn drawable<'l>(env: &mut JNIEnv<'l>, j: &Java, look: &Look, orig: Option<&GlobalRef>, density: f32) -> Result<JObject<'l>> {
	let d = unsafe { env.new_object_unchecked(java::class(&j.gradient), j.gradient_new, &[]) }?;
	let fill = match (look.background, orig) {
		(Some(c), _) => argb(c),
		(None, Some(o)) if env.is_instance_of(o.as_obj(), java::class(&j.color_drawable))? => call_int(env, o.as_obj(), j.color_drawable_color, &[])?,
		_ => 0,
	};
	call_void(env, &d, j.gradient_color, &[int(fill)])?;
	if let Some(r) = look.radius {
		// (top-left, top-right, bottom-right, bottom-left; x and y each)
		let radii: Vec<f32> = r.iter().flat_map(|x| [x * density, x * density]).collect();
		let a = env.new_float_array(8)?;
		env.set_float_array_region(&a, 0, &radii)?;
		call_void(env, &d, j.gradient_radii, &[obj(&a)])?;
		env.delete_local_ref(a)?;
	}
	if let Some(b) = look.border {
		// (one width and colour all round: the widest side's)
		let side = (0..4).max_by(|&x, &y| b.width[x].total_cmp(&b.width[y])).unwrap_or(0);
		let w = (b.width[side] * density).round() as i32;
		if w > 0 {
			call_void(env, &d, j.gradient_stroke, &[int(w), int(argb(b.color[side]))])?;
		}
	}
	Ok(d)
}

/// Phoenix's look back on every styled view not in `seen` (gone from the
/// windows, or hidden by Phoenix), and forget them.
pub fn forget_except(env: &mut JNIEnv, j: &Java, seen: &std::collections::HashSet<usize>) {
	let gone: Vec<(usize, Kind)> = STYLED.with(|m| m.borrow().iter().filter(|(k, _)| !seen.contains(k)).map(|(k, s)| (*k, s.kind)).collect());
	for (key, kind) in gone {
		let view = STYLED.with(|m| m.borrow().get(&key).map(|s| s.view.upgrade_local(env)));
		match view {
			Some(Ok(Some(v))) => {
				if apply(env, j, &v, key, kind, &Look::default(), 1.0).is_err() {
					java::clear(env);
					STYLED.with(|m| m.borrow_mut().remove(&key));
				}
				let _ = env.delete_local_ref(v);
			}
			_ => {
				java::clear(env);
				STYLED.with(|m| m.borrow_mut().remove(&key));
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn argb_packs() {
		assert_eq!(argb([1.0, 0.0, 0.0, 1.0]) as u32, 0xffff0000);
		assert_eq!(argb([0.0, 0.0, 1.0, 0.5]) as u32, 0x800000ff);
	}
}
