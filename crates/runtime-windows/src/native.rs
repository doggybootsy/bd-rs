use bd_ui_gpui::gpui::{
	A11ySubtreeBuilder, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId,
	LayoutId, Pixels, Styled, Window, accesskit,
};

pub fn themed_element<Inner: Element + Styled>(inner: Inner, state: u32) -> impl Element {
	Themed { inner, state }
}

struct Themed<Inner> {
	inner: Inner,
	state: u32,
}

impl<Inner: Element + Styled> Element for Themed<Inner> {
	type RequestLayoutState = Inner::RequestLayoutState;
	type PrepaintState = Inner::PrepaintState;

	fn id(&self) -> Option<ElementId> {
		self.inner.id()
	}

	fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
		self.inner.source_location()
	}

	fn request_layout(
		&mut self, id: Option<&GlobalElementId>, inspector: Option<&InspectorElementId>,
		window: &mut Window, app: &mut App,
	) -> (LayoutId, Self::RequestLayoutState) {
		if let Some(css) = crate::style::request_style(id, self.state, window) {
			bd_ui_gpui::set_layout(self.inner.style(), &css, window);
		}
		self.inner.request_layout(id, inspector, window, app)
	}

	fn prepaint(
		&mut self, id: Option<&GlobalElementId>, inspector: Option<&InspectorElementId>,
		bounds: Bounds<Pixels>, request: &mut Self::RequestLayoutState, window: &mut Window, app: &mut App,
	) -> Self::PrepaintState {
		self.inner.prepaint(id, inspector, bounds, request, window, app)
	}

	fn paint(
		&mut self, id: Option<&GlobalElementId>, inspector: Option<&InspectorElementId>,
		bounds: Bounds<Pixels>, request: &mut Self::RequestLayoutState, prepaint: &mut Self::PrepaintState,
		window: &mut Window, app: &mut App,
	) {
		self.inner.paint(id, inspector, bounds, request, prepaint, window, app);
	}

	fn a11y_role(&self) -> Option<accesskit::Role> {
		self.inner.a11y_role()
	}

	fn write_a11y_info(&self, node: &mut accesskit::Node) {
		self.inner.write_a11y_info(node);
	}

	fn a11y_synthetic_children(&mut self, prepaint: &mut Self::PrepaintState, builder: &mut A11ySubtreeBuilder) {
		self.inner.a11y_synthetic_children(prepaint, builder);
	}
}
