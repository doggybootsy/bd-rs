//! BD UI (bd_ui) drawn inside Phoenix: every box and text of a frame
//! becomes a GPUI div of its own, built with Phoenix's functions, laid out
//! by Phoenix's text system and painted by GPUI (see [`crate::generated`]).
//! BD paints nothing itself.
//!
//! bd_ui does the layout (taffy) and gives a paint list; each item is
//! placed where bd_ui put it: a box as a div of that size with its
//! background, border and corners, a text as a div holding the text, wrapped
//! at the width bd_ui gave it. Text sizes for bd_ui's layout come from GPUI
//! laying the same text out ([`Measure`]), so both agree.
//!
//! Not drawn yet: shadows, images and SVG icons.

use crate::generated::{draw_div, intern, measure_text};
use crate::paint::{FontSet, Len, LayoutBox, Overrides, hsla, with_clip};
use bd_ui::{Font, PaintOp, TextAlign, TextMeasure};

/// Text sizes from Phoenix's text system (within a draw).
pub struct Measure;

impl TextMeasure for Measure {
	fn measure(&self, text: &str, font: &Font, max_width: Option<f32>) -> (f32, f32) {
		let line = font.line_height.max(1.0);
		if text.is_empty() {
			return (0.0, line);
		}
		let (t, fs) = (intern(text), Some(font_set(font)));
		// (on one line when it fits: wrapping at a width a hair under the
		// text's own breaks a line that fits)
		let one = measure_text(t, fs, None);
		let size = match (one, max_width) {
			(Some((w, _)), Some(mw)) if w > mw + 0.5 => measure_text(t, fs, Some(mw)),
			_ => one,
		};
		match size {
			Some((w, h)) => (w.ceil(), h.max(line)),
			// (outside a draw: a guess, put right by the next frame)
			None => (text.chars().count() as f32 * font.size * 0.55, line),
		}
	}
}

/// A bd_ui font as the CSS font BD puts on Phoenix's text: a generic family
/// (`system-ui`, `sans-serif`, …) leaves Discord's own.
fn font_set(f: &Font) -> FontSet {
	const GENERIC: &[&str] = &[
		"system-ui",
		"-apple-system",
		"blinkmacsystemfont",
		"sans-serif",
		"serif",
		"monospace",
		"ui-monospace",
		"ui-sans-serif",
		"cursive",
		"fantasy",
	];
	let family = f
		.families
		.iter()
		.find(|n| !GENERIC.contains(&n.to_ascii_lowercase().as_str()))
		.filter(|n| n.len() <= 23)
		.map(|n| {
			let mut b = [0u8; 23];
			b[..n.len()].copy_from_slice(n.as_bytes());
			(b, n.len() as u8)
		});
	FontSet {
		size: Some(f.size),
		weight: Some(f.weight),
		family,
		color: None,
	}
}

fn intersect(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
	let x = a[0].max(b[0]);
	let y = a[1].max(b[1]);
	let r = (a[0] + a[2]).min(b[0] + b[2]);
	let btm = (a[1] + a[3]).min(b[1] + b[3]);
	[x, y, (r - x).max(0.0), (btm - y).max(0.0)]
}

fn faded(c: bd_css::values::Rgba, opacity: f32) -> [f32; 4] {
	let mut h = hsla(c);
	h[3] *= opacity;
	h
}

/// Draw a frame's paint list now (window px), clipped to `clip`. Within a
/// draw only. Divs drawn, and ones GPUI wouldn't lay out.
pub fn draw(ops: &[PaintOp], clip: [f32; 4]) -> (usize, usize) {
	let (mut drawn, mut failed) = (0, 0);
	let mut count = |r: Option<(f32, f32)>| {
		if r.is_some() {
			drawn += 1
		} else {
			failed += 1
		}
	};
	let mut clips = vec![clip];
	let mut opacity = vec![1.0f32];
	for op in ops {
		let top = *clips.last().unwrap_or(&clip);
		let alpha = *opacity.last().unwrap_or(&1.0);
		match op {
			PaintOp::Quad {
				rect,
				background,
				border_widths,
				border_colors,
				radii,
				..
			} => {
				if rect.w <= 0.0 || rect.h <= 0.0 || top[2] <= 0.0 || top[3] <= 0.0 {
					continue;
				}
				let bordered = border_widths.iter().any(|w| *w > 0.0);
				let bg = background.filter(|c| c.a > 0.0);
				if bg.is_none() && !bordered {
					continue;
				}
				let look = Overrides {
					background: bg.map(|c| faded(c, alpha)),
					// (GPUI's quads have one border colour: the first drawn edge's)
					border_color: (0..4).find(|&k| border_widths[k] > 0.0).map(|k| faded(border_colors[k], alpha)),
					border_width: bordered.then_some(*border_widths),
					radius: radii.iter().any(|r| *r > 0.0).then_some(*radii),
					layout: Some(LayoutBox {
						size: [Some(Len::Px(rect.w)), Some(Len::Px(rect.h))],
						..Default::default()
					}),
					..Default::default()
				};
				with_clip(Some(top), || count(draw_div(None, look, [rect.x, rect.y], None)));
			}
			PaintOp::Text {
				rect,
				text,
				color,
				font,
				align,
				..
			} => {
				if text.is_empty() || top[2] <= 0.0 || top[3] <= 0.0 {
					continue;
				}
				// (outside the clip: nothing to lay out)
				if rect.y > top[1] + top[3] || rect.y + rect.h < top[1] {
					continue;
				}
				let t = intern(text);
				let fs = font_set(font);
				// (wrapped only if bd_ui laid it out narrower than one line)
				let one = measure_text(t, Some(fs), None).map(|s| s.0).unwrap_or(rect.w);
				let width = (one > rect.w + 0.5).then_some(rect.w + 0.5);
				let x = match align {
					TextAlign::Left => rect.x,
					a => {
						let spare = (rect.w - one.min(rect.w)).max(0.0);
						rect.x + if *a == TextAlign::Center { spare / 2.0 } else { spare }
					}
				};
				let look = Overrides {
					font: Some(fs),
					color: Some(faded(*color, alpha)),
					..Default::default()
				};
				with_clip(Some(top), || count(draw_div(Some(t), look, [x, rect.y], width)));
			}
			PaintOp::PushClip { rect, .. } => clips.push(intersect(top, [rect.x, rect.y, rect.w, rect.h])),
			PaintOp::PopClip => {
				if clips.len() > 1 {
					clips.pop();
				}
			}
			PaintOp::PushOpacity(o) => opacity.push(alpha * o),
			PaintOp::PopOpacity => {
				if opacity.len() > 1 {
					opacity.pop();
				}
			}
			PaintOp::Shadow { .. } | PaintOp::Image { .. } | PaintOp::Svg { .. } => {}
		}
	}
	(drawn, failed)
}
