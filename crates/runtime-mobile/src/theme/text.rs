//! Text styles: a `TextBox` draws its attributed text itself (each run's
//! font and colour, not the label's `textColor`/`font`), so a style goes on
//! as a restyled copy of Phoenix's attributed text. Text fields take
//! `textColor` and `font`.

use super::look::{Align, TextLook};
use betterdiscord::apple::objc::{self, Id};
use betterdiscord::msg;
use std::cell::RefCell;
use std::collections::HashMap;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NSRange {
	pub loc: usize,
	pub len: usize,
}

fn ns(s: &str) -> Id {
	objc::nsstring(s)
}

/// A copy of `text` in `t` (retained, +1).
pub unsafe fn restyled(text: Id, t: &TextLook) -> Id {
	unsafe {
		let m: Id = msg!(text, "mutableCopy"; -> Id);
		let len: usize = msg!(m, "length"; -> usize);
		if len == 0 {
			return m;
		}
		let all = NSRange { loc: 0, len };
		if let Some(c) = t.color {
			let _: () = msg!(m, "addAttribute:value:range:", ns("NSColor") => Id, super::uicolor(c) => Id, all => NSRange; -> ());
		}
		if t.size.is_some() || t.weight.is_some() || t.family.is_some() || t.italic.is_some() {
			// (run by run: a bold word stays bold unless the weight is set)
			let key = ns("NSFont");
			let mut at = 0;
			while at < len {
				let mut r = NSRange { loc: 0, len: 0 };
				let f: Id = msg!(m, "attribute:atIndex:effectiveRange:", key => Id, at => usize, &mut r as *mut NSRange => *mut NSRange; -> Id);
				let run = NSRange {
					loc: at,
					len: (r.loc + r.len).saturating_sub(at).max(1),
				};
				let nf = font(f, t);
				if !nf.is_null() {
					let _: () = msg!(m, "addAttribute:value:range:", key => Id, nf => Id, run => NSRange; -> ());
				}
				at = run.loc + run.len;
			}
		}
		if let Some(k) = t.letter_spacing {
			let n: Id = msg!(objc::class("NSNumber"), "numberWithDouble:", k as f64 => f64; -> Id);
			let _: () = msg!(m, "addAttribute:value:range:", ns("NSKern") => Id, n => Id, all => NSRange; -> ());
		}
		if let Some((under, through)) = t.decoration {
			for (key, on) in [("NSUnderline", under), ("NSStrikethrough", through)] {
				if on {
					let n: Id = msg!(objc::class("NSNumber"), "numberWithInteger:", 1isize => isize; -> Id);
					let _: () = msg!(m, "addAttribute:value:range:", ns(key) => Id, n => Id, all => NSRange; -> ());
				} else {
					let _: () = msg!(m, "removeAttribute:range:", ns(key) => Id, all => NSRange; -> ());
				}
			}
		}
		if t.align.is_some() || t.line_height.is_some() {
			let key = ns("NSParagraphStyle");
			let cur: Id =
				msg!(m, "attribute:atIndex:effectiveRange:", key => Id, 0usize => usize, std::ptr::null_mut::<NSRange>() => *mut NSRange; -> Id);
			let p: Id = if cur.is_null() {
				msg!(msg!(objc::class("NSMutableParagraphStyle"), "alloc"; -> Id), "init"; -> Id)
			} else {
				msg!(cur, "mutableCopy"; -> Id)
			};
			if let Some(a) = t.align {
				// (NSTextAlignment on iOS: left 0, center 1, right 2, justified 3)
				let v: isize = match a {
					Align::Left => 0,
					Align::Center => 1,
					Align::Right => 2,
					Align::Justify => 3,
				};
				let _: () = msg!(p, "setAlignment:", v => isize; -> ());
			}
			if let Some(h) = t.line_height {
				let _: () = msg!(p, "setMinimumLineHeight:", h as f64 => f64; -> ());
				let _: () = msg!(p, "setMaximumLineHeight:", h as f64 => f64; -> ());
			}
			let _: () = msg!(m, "addAttribute:value:range:", key => Id, p => Id, all => NSRange; -> ());
			let _: () = msg!(p, "release"; -> ());
		}
		m
	}
}

thread_local! {
	/// (font name, size, the look's font fields) → font (retained, kept)
	static FONTS: RefCell<HashMap<(String, u32, Option<u32>, Option<String>, Option<bool>), usize>> = RefCell::new(HashMap::new());
}

/// `f` with the look's font size, weight, family and style.
pub unsafe fn font(f: Id, t: &TextLook) -> Id {
	unsafe {
		let (name, size) = if f.is_null() {
			(String::new(), 17.0)
		} else {
			(
				objc::nsstring_to_string(msg!(f, "fontName"; -> Id)).unwrap_or_default(),
				msg!(f, "pointSize"; -> f64),
			)
		};
		let size = t.size.map(f64::from).unwrap_or(size);
		let key = (
			name.clone(),
			size.to_bits() as u32 ^ (size.to_bits() >> 32) as u32,
			t.weight.map(|w| w as u32),
			t.family.clone(),
			t.italic,
		);
		if let Some(c) = FONTS.with(|c| c.borrow().get(&key).copied()) {
			return c as Id;
		}
		let r = resolve(f, &name, size, t);
		if !r.is_null() {
			let _: Id = msg!(r, "retain"; -> Id);
			FONTS.with(|c| c.borrow_mut().insert(key, r as usize));
		}
		r
	}
}

unsafe fn resolve(f: Id, name: &str, size: f64, t: &TextLook) -> Id {
	unsafe {
		let ui = objc::class("UIFont");
		// the family: its faces by name, else the font itself
		let family: Option<String> = match &t.family {
			Some(fam) => {
				let direct: Id = msg!(ui, "fontWithName:size:", ns(fam) => Id, size => f64; -> Id);
				if !direct.is_null() && t.weight.is_none() && t.italic.is_none() {
					return direct;
				}
				Some(fam.clone())
			}
			None if !f.is_null() => objc::nsstring_to_string(msg!(f, "familyName"; -> Id)),
			None => None,
		};
		let weight = t.weight.unwrap_or_else(|| weight_of(name));
		let italic = t.italic.unwrap_or_else(|| name.to_ascii_lowercase().contains("italic"));
		if let Some(fam) = &family {
			let names: Id = msg!(ui, "fontNamesForFamilyName:", ns(fam) => Id; -> Id);
			let n: usize = if names.is_null() { 0 } else { msg!(names, "count"; -> usize) };
			let faces: Vec<String> = (0..n)
				.filter_map(|i| objc::nsstring_to_string(msg!(names, "objectAtIndex:", i => usize; -> Id)))
				.collect();
			if let Some(best) = faces
				.iter()
				.filter(|f| f.to_ascii_lowercase().contains("italic") == italic)
				.min_by_key(|f| (weight_of(f) - weight).abs() as i32)
			{
				return msg!(ui, "fontWithName:size:", ns(best) => Id, size => f64; -> Id);
			}
		}
		if t.size.is_some() && t.weight.is_none() && t.family.is_none() && t.italic.is_none() && !f.is_null() {
			return msg!(f, "fontWithSize:", size => f64; -> Id);
		}
		// (the system font: by weight)
		msg!(ui, "systemFontOfSize:weight:", size => f64, ui_weight(weight) => f64; -> Id)
	}
}

/// A face's weight from its name (`ggsans-Semibold` → 600).
fn weight_of(name: &str) -> f32 {
	let n = name.to_ascii_lowercase();
	let n = n.rsplit_once('-').map(|(_, s)| s.to_owned()).unwrap_or(n);
	for (k, w) in [
		("extralight", 200.0),
		("ultralight", 200.0),
		("extrabold", 800.0),
		("ultrabold", 800.0),
		("semibold", 600.0),
		("demibold", 600.0),
		("thin", 100.0),
		("light", 300.0),
		("medium", 500.0),
		("bold", 700.0),
		("heavy", 800.0),
		("black", 900.0),
	] {
		if n.contains(k) {
			return w;
		}
	}
	400.0
}

/// CSS weight → `UIFontWeight`.
fn ui_weight(w: f32) -> f64 {
	match w as u32 {
		0..=150 => -0.8,
		151..=250 => -0.6,
		251..=350 => -0.4,
		351..=450 => 0.0,
		451..=550 => 0.23,
		551..=650 => 0.3,
		651..=750 => 0.4,
		751..=850 => 0.56,
		_ => 0.62,
	}
}
