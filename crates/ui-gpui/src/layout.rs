use bd_css::{ComputedStyle, PropertyId as Prop, Value, values::LengthCtx};
use gpui::{AlignItems, DefiniteLength, Display, FlexDirection, JustifyContent, Length, Refineable, Style, StyleRefinement, Styled, Window, px};

pub fn apply_layout<Element: Styled>(mut element: Element, css: &ComputedStyle, window: &Window) -> Element {
	set_layout(element.style(), css, window);
	element
}

pub fn refine_layout(style: &mut Style, css: &ComputedStyle, window: &Window) {
	let mut refinement = StyleRefinement::default();
	set_layout(&mut refinement, css, window);
	style.refine(&refinement);
}

pub fn set_layout(style: &mut StyleRefinement, css: &ComputedStyle, window: &Window) {
	let viewport = window.viewport_size();
	let context = LengthCtx {
		font_size: css.font_size,
		root_font_size: window.rem_size().into(),
		viewport_w: viewport.width.into(),
		viewport_h: viewport.height.into(),
	};
	let definite = |property| {
		let Value::Length(length) = css.get(property)? else { return None };
		let resolved = length.resolve(&context);
		if !resolved.px.is_finite() || !resolved.percent.is_finite() { return None; }
		if resolved.percent == 0.0 {
			Some(DefiniteLength::from(px(resolved.px)))
		} else if resolved.px == 0.0 {
			Some(DefiniteLength::Fraction(resolved.percent / 100.0))
		} else {
			None
		}
	};
	for (property, target) in [
		(Prop::Width, &mut style.size.width), (Prop::Height, &mut style.size.height),
		(Prop::MinWidth, &mut style.min_size.width), (Prop::MinHeight, &mut style.min_size.height),
		(Prop::MaxWidth, &mut style.max_size.width), (Prop::MaxHeight, &mut style.max_size.height),
		(Prop::MarginLeft, &mut style.margin.left), (Prop::MarginRight, &mut style.margin.right),
		(Prop::MarginTop, &mut style.margin.top), (Prop::MarginBottom, &mut style.margin.bottom),
		(Prop::FlexBasis, &mut style.flex_basis),
	] {
		match css.get(property) {
			Some(Value::Auto) => *target = Some(Length::Auto),
			Some(Value::None) if matches!(property, Prop::MaxWidth | Prop::MaxHeight) => *target = Some(Length::Auto),
			_ => if let Some(value) = definite(property) { *target = Some(Length::Definite(value)); },
		}
	}
	for (property, target) in [
		(Prop::PaddingLeft, &mut style.padding.left), (Prop::PaddingRight, &mut style.padding.right),
		(Prop::PaddingTop, &mut style.padding.top), (Prop::PaddingBottom, &mut style.padding.bottom),
		(Prop::ColumnGap, &mut style.gap.width), (Prop::RowGap, &mut style.gap.height),
	] {
		if let Some(value) = definite(property) { *target = Some(value); }
	}
	for (property, target) in [(Prop::FlexGrow, &mut style.flex_grow), (Prop::FlexShrink, &mut style.flex_shrink)] {
		if let Some(Value::Number(value)) = css.get(property) { *target = Some(*value); }
	}
	style.display = match css.get(Prop::Display) {
		Some(Value::Keyword("flex")) => Some(Display::Flex),
		Some(Value::Keyword("block")) => Some(Display::Block),
		Some(Value::None | Value::Keyword("none")) => Some(Display::None),
		_ => style.display,
	};
	style.flex_direction = match css.get(Prop::FlexDirection) {
		Some(Value::Keyword("row")) => Some(FlexDirection::Row),
		Some(Value::Keyword("column")) => Some(FlexDirection::Column),
		Some(Value::Keyword("row-reverse")) => Some(FlexDirection::RowReverse),
		Some(Value::Keyword("column-reverse")) => Some(FlexDirection::ColumnReverse),
		_ => style.flex_direction,
	};
	style.align_items = match css.get(Prop::AlignItems) {
		Some(Value::Keyword("center")) => Some(AlignItems::Center),
		Some(Value::Keyword("flex-start")) => Some(AlignItems::FlexStart),
		Some(Value::Keyword("flex-end")) => Some(AlignItems::FlexEnd),
		Some(Value::Keyword("stretch")) => Some(AlignItems::Stretch),
		_ => style.align_items,
	};
	style.justify_content = match css.get(Prop::JustifyContent) {
		Some(Value::Keyword("center")) => Some(JustifyContent::Center),
		Some(Value::Keyword("flex-start")) => Some(JustifyContent::FlexStart),
		Some(Value::Keyword("flex-end")) => Some(JustifyContent::FlexEnd),
		Some(Value::Keyword("space-between")) => Some(JustifyContent::SpaceBetween),
		Some(Value::Keyword("space-around")) => Some(JustifyContent::SpaceAround),
		Some(Value::Keyword("space-evenly")) => Some(JustifyContent::SpaceEvenly),
		_ => style.justify_content,
	};
}

#[cfg(test)]
mod tests {
	use super::*;
	use bd_css::{Origin, StyleEngine, media::{MediaContext, Platform}, owned::{NodeData, OwnedTree}};
	use gpui::{Bounds, ParentElement, Pixels, TestAppContext, VisualTestContext, div, point, size};
	use std::{cell::RefCell, rc::Rc};

	fn draw(cx: &mut VisualTestContext, sheet: &str, width: f32) -> Vec<Bounds<Pixels>> {
		let mut engine = StyleEngine::new();
		engine.set_media(MediaContext { width, height: 100.0, platform: Platform::Windows, ..Default::default() });
		engine.add_sheet(Origin::Theme, "theme", sheet);
		let mut tree = OwnedTree::default();
		let mut root = NodeData::new("div");
		root.classes.push("theme-dark".into());
		let root = tree.add(None, root);
		let mut sidebar = NodeData::new("div");
		sidebar.id = Some("sidebar-panel".into());
		let sidebar = tree.add(Some(root), sidebar);
		let parent = engine.compute(tree.node(root), None);
		let panel = engine.compute(tree.node(sidebar), Some(&parent));
		let output = Rc::new(RefCell::new(Vec::new()));
		let children = output.clone();
		let siblings = output.clone();
		cx.draw(point(px(0.), px(0.)), size(px(width), px(100.)), |window, _| {
			let sidebar = div().flex().flex_none().w(px(100.)).child(div().size_full())
				.on_children_prepainted(move |bounds, _, _| children.borrow_mut().extend(bounds));
			apply_layout(div().size_full().flex(), &parent, window)
				.child(apply_layout(sidebar, &panel, window))
				.child(div().flex_grow(1.0))
				.on_children_prepainted(move |bounds, _, _| siblings.borrow_mut().extend(bounds))
		});
		let mut bounds = output.take();
		assert_eq!(bounds.len(), 3);
		bounds.sort_by_key(|rect| rect.origin.x);
		bounds
	}

	#[gpui::test]
	fn native_siblings_and_children_reflow(cx: &mut TestAppContext) {
		let window = cx.add_empty_window();
		let sheet = ".theme-dark { --side: 30%; gap: 8px; } #sidebar-panel { width: var(--side); padding: 2px 10px; margin: 4px; }";
		for width in [400., 600.] {
			let bounds = draw(window, sheet, width);
			assert_eq!(bounds[0].origin, point(px(4.), px(4.)));
			assert_eq!(bounds[1].origin, point(px(14.), px(6.)));
			assert_eq!(bounds[1].size, size(px(width * 3. / 10. - 20.), px(88.)));
			assert_eq!(bounds[2].origin.x, px(width * 3. / 10. + 16.));
			assert_eq!(bounds[2].right(), px(width));
		}
		assert_eq!(draw(window, "", 400.)[2].origin.x, px(100.));
	}

	#[gpui::test]
	fn native_theme_preserves_unspecified_width(cx: &mut TestAppContext) {
		let bounds = draw(cx.add_empty_window(), include_str!("../../../themes/midnight.native.theme.css"), 500.);
		assert_eq!(bounds[0].size.width, px(100.));
		assert_eq!(bounds[1].origin.x, px(10.));
		assert_eq!(bounds[1].size.width, px(92.));
		assert_eq!(bounds[2].origin.x, px(112.));
	}
}
