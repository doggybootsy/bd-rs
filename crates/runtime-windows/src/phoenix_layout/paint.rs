use super::{ComputedStyle, Length, P, Value};
use bd_css::values::Color;

use std::mem::offset_of;
const TEXT: usize = offset_of!(gpui::Style, text.color);
const SIZE: usize = offset_of!(gpui::Style, text.font_size);
const WEIGHT: usize = offset_of!(gpui::Style, text.font_weight);
const _: () = assert!(std::mem::size_of::<gpui::Style>() == super::STYLE_SIZE);
const BACKGROUND: usize = 0x170;
const BORDER: usize = 0x240;
const OPACITY: usize = 0x138;
const CORNERS: usize = 0x118;
const WIDTHS: usize = 0xf8;

fn color(css: &ComputedStyle, property: P) -> Option<[f32; 4]> {
	let Value::Color(Color::Rgba(c)) = css.get(property)? else {
		return None;
	};
	let hsla = crate::style::hsla(*c);
	hsla.iter().all(|v| v.is_finite()).then_some(hsla)
}

fn fill(words: &mut Vec<(usize, u32)>, hsla: [f32; 4]) {
	let mut solid = [0u32; 18];
	solid[2..6].copy_from_slice(&hsla.map(f32::to_bits));
	words.extend(solid.into_iter().enumerate().map(|(i, v)| (BACKGROUND + i * 4, v)));
}

pub(super) fn compile(css: &ComputedStyle, words: &mut Vec<(usize, u32)>) {
	if let Some(c) = color(css, P::Color) {
		words.push((TEXT, 1));
		words.extend(c.into_iter().enumerate().map(|(i, v)| (TEXT + 4 + i * 4, v.to_bits())));
	}
	if let Some(Value::Number(w)) = css.get(P::FontWeight)
		&& (1.0..=1000.).contains(w)
	{
		words.extend([(WEIGHT, 1), (WEIGHT + 4, w.to_bits())]);
	}
	if let Some(Value::Length(l)) = css.get(P::FontSize) {
		let size = match l {
			Length::Px(v) => Some((0, *v)),
			Length::Rem(v) => Some((1, *v)),
			_ => None,
		};
		if let Some((unit, v)) = size
			&& v.is_finite()
			&& v >= 0.
		{
			words.extend([(SIZE, unit), (SIZE + 4, v.to_bits())]);
		}
	}
	if let Some(c) = color(css, P::BackgroundColor) {
		fill(words, c);
	}
	if let Some(c) = color(css, P::BorderTopColor) {
		words.push((BORDER, 1));
		words.extend(
			c.into_iter()
				.enumerate()
				.map(|(i, v)| (BORDER + 4 + i * 4, v.to_bits())),
		);
	}
	if let Some(Value::Number(a)) = css.get(P::Opacity)
		&& a.is_finite()
	{
		words.extend([(OPACITY, 1), (OPACITY + 4, a.clamp(0., 1.).to_bits())]);
	}
	for (base, props) in [
		(
			WIDTHS,
			[
				P::BorderTopWidth,
				P::BorderRightWidth,
				P::BorderBottomWidth,
				P::BorderLeftWidth,
			],
		),
		(
			CORNERS,
			[
				P::BorderTopLeftRadius,
				P::BorderTopRightRadius,
				P::BorderBottomRightRadius,
				P::BorderBottomLeftRadius,
			],
		),
	] {
		for (i, prop) in props.into_iter().enumerate() {
			let (unit, value) = match css.get(prop) {
				Some(Value::Length(Length::Px(v))) => (0, *v),
				Some(Value::Length(Length::Rem(v))) => (1, *v),
				_ => continue,
			};
			if value.is_finite() && value >= 0. {
				words.extend([(base + i * 8, unit), (base + i * 8 + 4, value.to_bits())]);
			}
		}
	}
}

pub(super) unsafe fn highlight(out: *mut u8) {
	let mut words = Vec::new();
	fill(&mut words, [0.51, 1., 0.54, 0.65]);
	for (offset, value) in words {
		unsafe { out.add(offset).cast::<u32>().write_unaligned(value) };
	}
}

/// Solid GPUI fill before any BetterDiscord style writes.
pub(super) unsafe fn solid_background(out: *const u8) -> Option<[f32; 4]> {
	let word = |i: usize| unsafe { out.add(BACKGROUND + i * 4).cast::<u32>().read_unaligned() };
	if word(0) != 0 || word(1) != 0 {
		return None;
	}
	let hsla = [2, 3, 4, 5].map(|i| f32::from_bits(word(i)));
	(hsla[3] >= 0.99 && hsla.iter().all(|v| (0.0..=1.0).contains(v))).then_some(hsla)
}

pub(super) unsafe fn describe(out: *const u8) -> Vec<(&'static str, String)> {
	let word = |offset: usize| unsafe { out.add(offset).cast::<u32>().read_unaligned() };
	let number = |offset| f32::from_bits(word(offset));
	let mut style = Vec::new();
	let hsla = |offset| {
		format!(
			"hsla({:.1}, {:.1}%, {:.1}%, {:.3})",
			number(offset) * 360.,
			number(offset + 4) * 100.,
			number(offset + 8) * 100.,
			number(offset + 12)
		)
	};
	if word(TEXT) == 1 {
		style.push(("color", hsla(TEXT + 4)));
	}
	if word(WEIGHT) == 1 {
		style.push(("font-weight", number(WEIGHT + 4).to_string()));
	}
	if word(SIZE) < 2 {
		style.push((
			"font-size",
			format!("{}{}", number(SIZE + 4), if word(SIZE) == 0 { "px" } else { "rem" }),
		));
	}
	if word(BACKGROUND + 4) < 2 && word(BACKGROUND) == 0 {
		style.push(("background-color", hsla(BACKGROUND + 8)));
	}
	if word(BORDER) == 1 {
		style.push(("border-color", hsla(BORDER + 4)));
	}
	if word(OPACITY) == 1 {
		style.push(("opacity", number(OPACITY + 4).to_string()));
	}
	for (offset, names) in [
		(
			WIDTHS,
			&[
				"border-top-width",
				"border-right-width",
				"border-bottom-width",
				"border-left-width",
			][..],
		),
		(
			CORNERS,
			&[
				"border-top-left-radius",
				"border-top-right-radius",
				"border-bottom-right-radius",
				"border-bottom-left-radius",
			],
		),
		(
			0x140,
			&[
				"padding-top",
				"padding-right",
				"padding-bottom",
				"padding-left",
				"column-gap",
				"row-gap",
			],
		),
		(
			0x1d8,
			&[
				"width",
				"height",
				"min-width",
				"min-height",
				"max-width",
				"max-height",
				"margin-top",
				"margin-right",
				"margin-bottom",
				"margin-left",
				"flex-basis",
			],
		),
	] {
		for (i, &name) in names.iter().enumerate() {
			let pos = offset + i * 8;
			let repr = match word(pos) {
				0 => format!("{}px", number(pos + 4)),
				1 => format!("{}rem", number(pos + 4)),
				2 => format!("{}%", number(pos + 4) * 100.),
				u32::MAX => "auto".into(),
				_ => continue,
			};
			style.push((name, repr));
		}
	}
	style.push(("flex-grow", number(0x260).to_string()));
	style.push(("flex-shrink", number(0x264).to_string()));
	for (offset, name, values) in [
		(0x26f, "display", &["block", "flex", "grid", "none"][..]),
		(
			0x270,
			"flex-direction",
			&["row", "column", "row-reverse", "column-reverse"],
		),
		(
			0x271,
			"align-items",
			&[
				"start",
				"end",
				"flex-start",
				"flex-end",
				"center",
				"baseline",
				"stretch",
			],
		),
		(
			0x274,
			"justify-content",
			&[
				"start",
				"end",
				"flex-start",
				"flex-end",
				"center",
				"stretch",
				"space-between",
				"space-evenly",
				"space-around",
			],
		),
	] {
		if let Some(value) = values.get(unsafe { *out.add(offset) } as usize) {
			style.push((name, value.to_string()));
		}
	}
	style
}

#[test]
fn sparse_paint_round_trip() {
	let mut engine = bd_css::StyleEngine::new();
	let mut tree = bd_css::owned::OwnedTree::default();
	let index = tree.add(None, bd_css::owned::NodeData::new("div"));
	let mut words = vec![];
	compile(&engine.compute(tree.node(index), None), &mut words);
	assert!(words.is_empty());
	engine.add_sheet(
		bd_css::Origin::Inspector,
		"test",
		"div { color: #ff00ff; font-weight:bold; font-size:18px; background-color: #145040; border: 3px solid #ffbd45; border-radius: 18px; opacity: .85; }",
	);
	compile(&engine.compute(tree.node(index), None), &mut words);
	let mut bytes = [0u8; super::STYLE_SIZE];
	for (offset, word) in words {
		bytes[offset..offset + 4].copy_from_slice(&word.to_ne_bytes());
	}
	let fields: std::collections::HashMap<_, _> = unsafe { describe(bytes.as_ptr()) }.into_iter().collect();
	assert_eq!(fields["color"], "hsla(300.0, 100.0%, 50.0%, 1.000)");
	assert_eq!(fields["font-weight"], "700");
	assert_eq!(fields["font-size"], "18px");
	assert_eq!(fields["opacity"], "0.85");
	assert_eq!(fields["border-left-width"], "3px");
	assert_eq!(fields["border-bottom-right-radius"], "18px");
	assert_ne!(fields["background-color"], fields["border-color"]);
}

pub(super) unsafe fn has_color(out: *const u8) -> bool {
	unsafe { out.add(TEXT).cast::<u32>().read_unaligned() == 1 }
}
pub(super) unsafe fn inherit_color(out: *mut u8, words: &[(usize, u32)]) {
	for &(offset, value) in words {
		if (TEXT + 4..TEXT + 20).contains(&offset) {
			unsafe { out.add(offset).cast::<u32>().write_unaligned(value) };
		}
	}
}

#[test]
fn foreground_only_preserves_the_child_box() {
	let mut child = [0u8; super::STYLE_SIZE];
	let patch = [
		(TEXT + 4, 0.5f32.to_bits()),
		(WIDTHS, 1),
		(BACKGROUND, 1),
		(OPACITY, 1),
		(SIZE, 1),
	];
	unsafe { inherit_color(child.as_mut_ptr(), &patch) };
	let mut expected = [0u8; super::STYLE_SIZE];
	expected[TEXT + 4..TEXT + 8].copy_from_slice(&0.5f32.to_ne_bytes());
	assert_eq!(child, expected);
}
