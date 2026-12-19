//! Paint a stock GPUI row with the shipped Nocturne CSS on hover.
use bd_css::owned::{NodeData, OwnedTree};
use bd_css::{ElementState, Origin, SheetId, StyleEngine};
use bd_ui_gpui::{apply_background, apply_layout, gpui, gpui_platform};
use gpui::{
	App, AppContext, Bounds, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, Styled,
	Window, WindowBounds, WindowOptions, div, point, px, rgb, size,
};

const NOCTURNE: &str = include_str!("../../../themes/nocturne.theme.css");

struct RowTest {
	engine: StyleEngine,
	sheet: SheetId,
	enabled: bool,
	nodes: OwnedTree,
	target: usize,
	focus: FocusHandle,
}

impl RowTest {
	fn new(cx: &mut Context<Self>) -> Self {
		let mut engine = StyleEngine::new();
		let (sheet, _) = engine.add_sheet(Origin::Theme, "Nocturne", NOCTURNE);
		let mut nodes = OwnedTree::default();
		let root = nodes.add(None, NodeData::new("div"));
		let mut row = NodeData::new("div");
		row.id = Some("ch-wrap".to_owned());
		let target = nodes.add(Some(root), row);
		Self {
			engine,
			sheet,
			enabled: true,
			nodes,
			target,
			focus: cx.focus_handle(),
		}
	}
}

impl Render for RowTest {
	fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		let row = self.nodes.node(self.target);
		let parent = self.engine.compute(self.nodes.node(row.d().parent().unwrap()), None);
		let base = self.engine.compute(row, Some(&parent));
		self.nodes.nodes[self.target].state = ElementState::HOVER;
		let hovered = self.engine.compute(self.nodes.node(self.target), Some(&parent));
		self.nodes.nodes[self.target].state = 0;

		div()
			.id("row-theme-test")
			.track_focus(&self.focus)
			.on_key_down(cx.listener(|test, event: &gpui::KeyDownEvent, _, cx| {
				if event.keystroke.key == "space" {
					test.enabled = !test.enabled;
					test.engine.set_enabled(test.sheet, test.enabled);
					cx.notify();
				}
			}))
			.size_full()
			.p(px(16.0))
			.bg(rgb(0x282c32))
			.text_color(rgb(0xe9ecf7))
			.child("Press Space to toggle Nocturne")
			.child(apply_layout(
				div()
					.id("target")
					.mt(px(16.0))
					.h(px(48.0))
					.pl(px(12.0))
					.bg(rgb(0x121214))
					.hover(|style| apply_background(style.bg(rgb(0x313338)), &hovered))
					.flex()
					.items_center()
					.child("Target row"),
				&base,
				window,
			))
			.child(
				div()
					.mt(px(8.0))
					.h(px(48.0))
					.pl(px(12.0))
					.bg(rgb(0x121214))
					.flex()
					.items_center()
					.child("Adjacent row"),
			)
	}
}

fn main() {
	gpui_platform::application().run(|cx: &mut App| {
		cx.open_window(
			WindowOptions {
				window_bounds: Some(WindowBounds::Windowed(Bounds {
					origin: point(px(60.0), px(60.0)),
					size: size(px(380.0), px(205.0)),
				})),
				titlebar: Some(gpui::TitlebarOptions {
					title: Some("bd-rs native channel-row style test".into()),
					..Default::default()
				}),
				..Default::default()
			},
			|window, cx| {
				let test = cx.new(RowTest::new);
				let focus = test.read(cx).focus.clone();
				window.focus(&focus, cx);
				test
			},
		)
		.unwrap();
		cx.activate(true);
	});
}
