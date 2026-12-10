//! `position: absolute` against its containing block (regression: a popout
//! in a `position: relative` box was placed against the window size and then
//! offset by its parent again, off-screen), and painted above later in-flow
//! content.

use bd_css::Origin;
use bd_ui::reactive::State;
use bd_ui::tags::div;
use bd_ui::{Component, El, Font, PaintOp, Rect, TextMeasure, Ui};

struct Mono;
impl TextMeasure for Mono {
	fn measure(&self, text: &str, font: &Font, _: Option<f32>) -> (f32, f32) {
		(text.chars().count() as f32 * font.size * 0.5, font.line_height)
	}
}

struct App;
impl Component for App {
	type Props = ();
	const PATH: &'static str = "tests::App";
	fn create(_: State<()>) -> Self {
		App
	}
	fn render(&self) -> El {
		div().class("app").children([
			div()
				.class("bar")
				.children([div().class("anchor").child(div().class("pop").child(El::text("Hello")))]),
			div().class("body"),
		])
	}
}

fn mount(css: &str) -> Ui {
	let mut ui = Ui::new(El::component::<App>(()));
	ui.set_viewport(400.0, 300.0);
	assert!(ui.add_stylesheet(Origin::Base, "t.css", css).is_empty());
	ui.frame(&Mono);
	ui
}

fn rect(ui: &Ui, sel: &str) -> Rect {
	ui.rect(ui.find(sel).unwrap()).unwrap()
}

const BASE: &str = "
.app { display: flex; flex-direction: column; width: 100%; height: 100%; font-size: 10px; line-height: 10px; }
.bar { display: flex; flex-direction: row; justify-content: flex-end; height: 30px; padding: 0px 10px; }
.anchor { width: 20px; height: 20px; margin-top: 5px; }
.body { flex: 1; background-color: #000000; }
.pop { position: absolute; width: 50px; height: 40px; }
";

#[test]
fn against_the_nearest_positioned_ancestor() {
	// anchor at (370, 5) 20×20
	let ui = mount(&format!("{BASE} .anchor {{ position: relative; }} .pop {{ right: 0px; top: 100%; }}"));
	assert_eq!(
		rect(&ui, ".anchor"),
		Rect {
			x: 370.0,
			y: 5.0,
			w: 20.0,
			h: 20.0
		}
	);
	assert_eq!(
		rect(&ui, ".pop"),
		Rect {
			x: 340.0,
			y: 25.0,
			w: 50.0,
			h: 40.0
		}
	);
	let ui = mount(&format!("{BASE} .anchor {{ position: relative; }} .pop {{ right: 0; bottom: 8px; }}"));
	assert_eq!(
		rect(&ui, ".pop"),
		Rect {
			x: 340.0,
			y: -23.0,
			w: 50.0,
			h: 40.0
		}
	);
}

#[test]
fn without_one_against_the_window() {
	let ui = mount(&format!("{BASE} .pop {{ right: 0px; bottom: 0px; }}"));
	assert_eq!(
		rect(&ui, ".pop"),
		Rect {
			x: 350.0,
			y: 260.0,
			w: 50.0,
			h: 40.0
		}
	);
	// (a positioned ancestor further up)
	let ui = mount(&format!("{BASE} .bar {{ position: relative; }} .pop {{ left: 0px; top: 0px; }}"));
	assert_eq!(
		rect(&ui, ".pop"),
		Rect {
			x: 0.0,
			y: 0.0,
			w: 50.0,
			h: 40.0
		}
	);
}

#[test]
fn above_later_content() {
	let ui = mount(&format!("{BASE} .anchor {{ position: relative; }} .pop {{ right: 0px; top: 100%; }}"));
	// over .body, which comes after it in the tree
	assert_eq!(ui.hit(360.0, 50.0), ui.find(".pop"));
	assert_eq!(ui.hit(100.0, 50.0), ui.find(".body"));
}

#[test]
fn painted_above_later_content() {
	let mut ui = mount(&format!(
		"{BASE} .anchor {{ position: relative; }} .pop {{ right: 0px; top: 100%; background-color: #ff0000; }}"
	));
	let pop = ui.find(".pop").unwrap();
	let body = ui.find(".body").unwrap();
	let ops = ui.frame(&Mono).to_vec();
	let at = |n| ops.iter().position(|o| matches!(o, PaintOp::Quad { node, .. } if *node == n));
	assert!(at(pop).unwrap() > at(body).unwrap(), "{ops:#?}");
}

#[test]
fn clipped_only_by_its_containing_block_chain() {
	let depth = |ops: &[PaintOp], n| -> i32 {
		let at = ops.iter().position(|o| matches!(o, PaintOp::Quad { node, .. } if *node == n)).unwrap();
		ops[..at]
			.iter()
			.map(|o| match o {
				PaintOp::PushClip { .. } => 1,
				PaintOp::PopClip => -1,
				_ => 0,
			})
			.sum()
	};
	let css = format!("{BASE} .bar {{ overflow: hidden; }} .pop {{ top: 40px; left: 0px; background-color: #ff0000; }}");
	// containing block inside the clipping bar: clipped (as in CSS)
	let mut ui = mount(&format!("{css} .anchor {{ position: relative; }}"));
	let pop = ui.find(".pop").unwrap();
	assert_eq!(depth(&ui.frame(&Mono).to_vec(), pop), 1);
	assert_ne!(ui.hit(375.0, 50.0), Some(pop));
	// containing block outside it (.app): not clipped
	let mut ui = mount(&format!("{css} .app {{ position: relative; }}"));
	let pop = ui.find(".pop").unwrap();
	assert_eq!(depth(&ui.frame(&Mono).to_vec(), pop), 0);
	assert_eq!(ui.hit(10.0, 50.0), Some(pop));
}

#[test]
fn fixed_covers_the_window() {
	// (regression: `fixed` didn't parse, so the backdrop stayed static, 0×0)
	let ui = mount(&format!(
		"{BASE} .anchor {{ position: relative; }} .pop {{ position: fixed; left: 0; top: 0; right: 0; bottom: 0; width: auto; height: auto; }}"
	));
	assert_eq!(
		rect(&ui, ".pop"),
		Rect {
			x: 0.0,
			y: 0.0,
			w: 400.0,
			h: 300.0
		}
	);
	assert_eq!(ui.hit(10.0, 200.0), ui.find(".pop"));
}

#[test]
fn static_is_not_a_containing_block() {
	// (regression: `static` was read as `relative`)
	let ui = mount(&format!("{BASE} .anchor {{ position: static; }} .pop {{ left: 0px; top: 0px; }}"));
	assert_eq!(
		rect(&ui, ".pop"),
		Rect {
			x: 0.0,
			y: 0.0,
			w: 50.0,
			h: 40.0
		}
	);
}
