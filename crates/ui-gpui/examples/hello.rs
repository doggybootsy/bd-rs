//! Smoke test: open a GPUI window with the pinned gpui-pre.
use gpui::{App, AppContext, Context, IntoElement, ParentElement, Render, Styled, Window, WindowOptions, div, rgb};

struct Hello;

impl Render for Hello {
	fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
		div()
			.size_full()
			.flex()
			.items_center()
			.justify_center()
			.bg(rgb(0x1e1f22))
			.text_color(rgb(0xffffff))
			.font_family(".SystemUIFont")
			.text_xl()
			.child("bd_ui on gpui-pre")
	}
}

fn main() {
	gpui_platform::application().run(|cx: &mut App| {
		cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Hello)).unwrap();
		cx.activate(true);
	});
}
