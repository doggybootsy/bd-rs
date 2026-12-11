//! What a computed style asks of one view (the properties a native view can show).
//!
//! Sizes, margins, padding and flex aren't here: Phoenix lays its views out
//! in Rust before they reach UIKit or Android, so they'd only fight its layout.

use bd_css::values::{Color, LengthCtx, Rgba};
use bd_css::{ComputedStyle, PropertyId as P, StyleEngine, Value};

pub type Rgba4 = [f32; 4];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
	pub background: Option<Rgba4>,
	pub border: Option<Border>,
	/// top-left, top-right, bottom-right, bottom-left
	pub radius: Option<[f32; 4]>,
	pub shadow: Option<Shadow>,
	pub opacity: Option<f32>,
	/// `overflow: hidden | clip` (true) or `visible` (false)
	pub clip: Option<bool>,
	pub z: Option<f32>,
	/// `display: none` or `visibility: hidden`
	pub hidden: bool,
	pub text: TextLook,
	pub generated: Vec<Generated>,
}

impl Look {
	/// Something here changes the view's own text.
	pub fn styles_text(&self) -> bool {
		self.text != TextLook::default()
	}
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Border {
	/// top, right, bottom, left (px)
	pub width: [f32; 4],
	pub color: [Rgba4; 4],
}

impl Border {
	/// The same on every side (a view's own border can draw it).
	pub fn uniform(&self) -> bool {
		self.width.iter().all(|w| *w == self.width[0]) && self.color.iter().all(|c| *c == self.color[0])
	}
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
	pub x: f32,
	pub y: f32,
	pub blur: f32,
	pub color: Rgba4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
	Left,
	Center,
	Right,
	Justify,
}

/// A text's own look. Each field is set where a rule set it, here or on an
/// ancestor (an inherited value nobody set stays Phoenix's).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextLook {
	pub color: Option<Rgba4>,
	pub size: Option<f32>,
	pub weight: Option<f32>,
	pub family: Option<String>,
	pub italic: Option<bool>,
	pub letter_spacing: Option<f32>,
	/// (underline, line-through)
	pub decoration: Option<(bool, bool)>,
	pub align: Option<Align>,
	pub line_height: Option<f32>,
}

/// One `::before` / `::after` box.
#[derive(Clone, Debug, PartialEq)]
pub struct Generated {
	pub after: bool,
	pub text: String,
	pub background: Option<Rgba4>,
	pub radius: f32,
	pub text_look: TextLook,
	/// top, right, bottom, left from the element's box (absolute; none: its
	/// top-left corner)
	pub at: [Option<f32>; 4],
	/// top, right, bottom, left
	pub padding: [f32; 4],
	pub opacity: Option<f32>,
}

pub fn rgba(c: Rgba) -> Rgba4 {
	[c.r, c.g, c.b, c.a]
}

fn color(s: &ComputedStyle, p: P) -> Option<Rgba4> {
	match s.get(p) {
		Some(Value::Color(Color::Rgba(c))) => Some(rgba(*c)),
		_ => None,
	}
}

fn len(s: &ComputedStyle, ctx: &LengthCtx, p: P) -> Option<f32> {
	match s.get(p) {
		Some(Value::Length(l)) => Some(l.resolve(ctx).px),
		_ => None,
	}
}

/// The text properties this style has, as their raw values (to tell which
/// ones a rule set here: those that differ from the parent's).
pub fn text_values(s: &ComputedStyle, ctx: &LengthCtx) -> TextLook {
	TextLook {
		color: color(s, P::Color),
		size: len(s, ctx, P::FontSize).filter(|v| *v > 0.0 && *v < 400.0),
		weight: match s.get(P::FontWeight) {
			Some(Value::Number(n)) if (1.0..=1000.0).contains(n) => Some(*n),
			Some(Value::Keyword("bold")) => Some(700.0),
			Some(Value::Keyword("normal")) | Some(Value::Normal) => Some(400.0),
			_ => None,
		},
		family: match s.get(P::FontFamily) {
			Some(Value::FontFamily(f)) => f.iter().find(|f| !is_generic(f)).cloned(),
			_ => None,
		},
		italic: match s.get(P::FontStyle) {
			Some(Value::Keyword("italic" | "oblique")) => Some(true),
			Some(Value::Keyword("normal")) | Some(Value::Normal) => Some(false),
			_ => None,
		},
		letter_spacing: match s.get(P::LetterSpacing) {
			Some(Value::Normal) => Some(0.0),
			_ => len(s, ctx, P::LetterSpacing),
		},
		decoration: match s.get(P::TextDecorationLine) {
			Some(Value::None) | Some(Value::Keyword("none")) => Some((false, false)),
			Some(Value::Keyword(k)) => Some((k.contains("underline"), k.contains("line-through"))),
			Some(Value::Text(t)) => Some((t.contains("underline"), t.contains("line-through"))),
			_ => None,
		},
		align: match s.get(P::TextAlign) {
			Some(Value::Keyword("left" | "start")) => Some(Align::Left),
			Some(Value::Keyword("center")) => Some(Align::Center),
			Some(Value::Keyword("right" | "end")) => Some(Align::Right),
			Some(Value::Keyword("justify")) => Some(Align::Justify),
			_ => None,
		},
		line_height: match s.get(P::LineHeight) {
			// (a number multiplies the font size)
			Some(Value::Number(n)) => len(s, ctx, P::FontSize).map(|f| f * n),
			_ => len(s, ctx, P::LineHeight),
		},
	}
}

fn is_generic(f: &str) -> bool {
	f.is_empty()
		|| matches!(
			f.to_ascii_lowercase().as_str(),
			"serif" | "sans-serif" | "monospace" | "cursive" | "fantasy" | "system-ui" | "ui-sans-serif" | "ui-serif" | "ui-monospace" | "inherit"
		)
}

/// Fields set here (`mine` differs from the parent's value) or set on an
/// ancestor (`inherited`, and still the same value).
pub fn text_set(mine: &TextLook, parent: Option<&TextLook>, inherited: Option<&TextLook>) -> TextLook {
	fn pick<T: PartialEq + Clone>(m: &Option<T>, p: Option<&Option<T>>, i: Option<&Option<T>>) -> Option<T> {
		if m.is_some() && Some(m) != p {
			m.clone()
		} else {
			i.and_then(|i| i.as_ref().and(m.clone()))
		}
	}
	TextLook {
		color: pick(&mine.color, parent.map(|p| &p.color), inherited.map(|i| &i.color)),
		size: pick(&mine.size, parent.map(|p| &p.size), inherited.map(|i| &i.size)),
		weight: pick(&mine.weight, parent.map(|p| &p.weight), inherited.map(|i| &i.weight)),
		family: pick(&mine.family, parent.map(|p| &p.family), inherited.map(|i| &i.family)),
		italic: pick(&mine.italic, parent.map(|p| &p.italic), inherited.map(|i| &i.italic)),
		letter_spacing: pick(
			&mine.letter_spacing,
			parent.map(|p| &p.letter_spacing),
			inherited.map(|i| &i.letter_spacing),
		),
		decoration: pick(&mine.decoration, parent.map(|p| &p.decoration), inherited.map(|i| &i.decoration)),
		align: pick(&mine.align, parent.map(|p| &p.align), inherited.map(|i| &i.align)),
		line_height: pick(&mine.line_height, parent.map(|p| &p.line_height), inherited.map(|i| &i.line_height)),
	}
}

/// The box properties of a style (`text`: the text look worked out by the
/// caller).
pub fn box_look(s: &ComputedStyle, ctx: &LengthCtx, text: TextLook) -> Look {
	let widths = [P::BorderTopWidth, P::BorderRightWidth, P::BorderBottomWidth, P::BorderLeftWidth];
	let styles = [P::BorderTopStyle, P::BorderRightStyle, P::BorderBottomStyle, P::BorderLeftStyle];
	let colors = [P::BorderTopColor, P::BorderRightColor, P::BorderBottomColor, P::BorderLeftColor];
	let w: Vec<Option<f32>> = (0..4)
		.map(|k| {
			let none = matches!(s.get(styles[k]), Some(Value::None) | Some(Value::Keyword("none" | "hidden")));
			len(s, ctx, widths[k]).map(|w| if none { 0.0 } else { w })
		})
		.collect();
	// (`currentColor`, the default: the text colour, else Phoenix's white)
	let current = color(s, P::Color).unwrap_or([1.0, 1.0, 1.0, 1.0]);
	let border = w.iter().any(Option::is_some).then(|| Border {
		width: [0, 1, 2, 3].map(|k| w[k].unwrap_or(0.0)),
		color: [0, 1, 2, 3].map(|k| color(s, colors[k]).unwrap_or(current)),
	});
	let radii = [
		P::BorderTopLeftRadius,
		P::BorderTopRightRadius,
		P::BorderBottomRightRadius,
		P::BorderBottomLeftRadius,
	];
	let r: Vec<Option<f32>> = radii.iter().map(|p| len(s, ctx, *p)).collect();
	let radius = r.iter().any(Option::is_some).then(|| [0, 1, 2, 3].map(|k| r[k].unwrap_or(0.0).max(0.0)));
	let shadow = match s.get(P::BoxShadow) {
		Some(Value::Shadows(v)) => v.iter().find(|sh| !sh.inset).map(|sh| Shadow {
			x: sh.x.resolve(ctx).px,
			y: sh.y.resolve(ctx).px,
			blur: sh.blur.resolve(ctx).px,
			color: match sh.color {
				Some(Color::Rgba(c)) => rgba(c),
				_ => [0.0, 0.0, 0.0, 0.5],
			},
		}),
		// (`box-shadow: none`: no shadow, Phoenix's too)
		Some(Value::None) => Some(Shadow {
			x: 0.0,
			y: 0.0,
			blur: 0.0,
			color: [0.0; 4],
		}),
		_ => None,
	};
	let clip = [P::OverflowX, P::OverflowY].iter().find_map(|p| match s.get(*p) {
		Some(Value::Keyword("hidden" | "clip" | "scroll" | "auto")) => Some(true),
		Some(Value::Keyword("visible")) => Some(false),
		_ => None,
	});
	Look {
		background: color(s, P::BackgroundColor),
		border,
		radius,
		shadow,
		opacity: match s.get(P::Opacity) {
			Some(Value::Number(n)) => Some(n.clamp(0.0, 1.0)),
			_ => None,
		},
		clip,
		z: match s.get(P::ZIndex) {
			Some(Value::Number(n)) => Some(*n),
			_ => None,
		},
		hidden: matches!(s.get(P::Display), Some(Value::Keyword("none")) | Some(Value::None))
			|| matches!(s.get(P::Visibility), Some(Value::Keyword("hidden" | "collapse"))),
		text,
		generated: vec![],
	}
}

/// A `::before` / `::after` box from its computed style (it has `content`).
pub fn generated(e: &StyleEngine, s: &ComputedStyle, after: bool) -> Option<Generated> {
	let Some(Value::Text(t)) = s.get(P::Content) else { return None };
	if matches!(s.get(P::Display), Some(Value::Keyword("none")) | Some(Value::None))
		|| matches!(s.get(P::Visibility), Some(Value::Keyword("hidden" | "collapse")))
	{
		return None;
	}
	let ctx = e.length_ctx(s);
	let mut text = text_values(s, &ctx);
	// (its own colour, inherited from its element's too)
	text.color = color(s, P::Color);
	let b = box_look(s, &ctx, TextLook::default());
	Some(Generated {
		after,
		text: t.clone(),
		background: b.background,
		radius: b.radius.map(|r| r[0]).unwrap_or(0.0),
		text_look: text,
		at: [P::Top, P::Right, P::Bottom, P::Left].map(|p| len(s, &ctx, p)),
		padding: [P::PaddingTop, P::PaddingRight, P::PaddingBottom, P::PaddingLeft].map(|p| len(s, &ctx, p).unwrap_or(0.0)),
		opacity: b.opacity,
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	fn c(r: f32) -> Option<Rgba4> {
		Some([r, 0.0, 0.0, 1.0])
	}

	#[test]
	fn text_set_keeps_only_what_a_rule_set() {
		// nobody set a colour: the inherited default stays Phoenix's
		let root = TextLook {
			color: c(1.0),
			..Default::default()
		};
		let none = text_set(&root, None, None);
		assert_eq!(none.color, c(1.0), "set on the root itself");
		let child = text_set(&root, Some(&root), Some(&TextLook::default()));
		assert_eq!(child.color, None, "same as its parent, and the parent's wasn't set");
		// a rule on the parent: inherited by the child
		let set = TextLook {
			color: c(0.5),
			..Default::default()
		};
		let child = text_set(&set, Some(&set), Some(&set));
		assert_eq!(child.color, c(0.5));
		// a rule on the child itself
		let mine = TextLook {
			color: c(0.2),
			size: Some(20.0),
			..Default::default()
		};
		let child = text_set(&mine, Some(&set), Some(&TextLook::default()));
		assert_eq!(child.color, c(0.2));
		assert_eq!(child.size, Some(20.0));
	}

	#[test]
	fn border_uniform() {
		let b = Border {
			width: [1.0; 4],
			color: [[1.0; 4]; 4],
		};
		assert!(b.uniform());
		let b = Border {
			width: [1.0, 2.0, 1.0, 1.0],
			..b
		};
		assert!(!b.uniform());
	}
}
