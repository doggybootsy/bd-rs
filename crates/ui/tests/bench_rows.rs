//! Frame cost with a big tree (the inspector's DOM tree): run with
//! `cargo test -p ui --release --test bench_rows -- --ignored --nocapture`.

use bd_css::Origin;
use bd_ui::reactive::State;
use bd_ui::tags::div;
use bd_ui::{Component, El, Font, TextMeasure, Ui};
use std::cell::Cell;
use std::time::Instant;

struct Counting(Cell<u32>);
impl TextMeasure for Counting {
	fn measure(&self, text: &str, font: &Font, _: Option<f32>) -> (f32, f32) {
		self.0.set(self.0.get() + 1);
		(text.chars().count() as f32 * font.size * 0.5, font.line_height)
	}
}

thread_local! {
	static GEN: std::cell::RefCell<Option<State<u32>>> = const { std::cell::RefCell::new(None) };
}

struct Tree;
impl Component for Tree {
	type Props = ();
	const PATH: &'static str = "bench::Tree";
	fn create(_: State<()>) -> Self {
		GEN.with(|g| *g.borrow_mut() = Some(State::new(0)));
		Tree
	}
	fn render(&self) -> El {
		let g = GEN.with(|g| g.borrow().unwrap()).get();
		div().class("tree").children((0..300u32).map(|i| {
			let mut row = div().key(i).class("row").onclick(|_| {});
			for k in 0..3 {
				row = row.child(div().class("attr").child(El::text(format!("attr{k}="))));
				row = row.child(div().class("value").child(El::text(format!("\"value {i} {k} {g}\""))));
			}
			row.child(div().class("text").child(El::text(format!("Row {i} text content"))))
		}))
	}
}

const CSS: &str = ".tree { display: flex; flex-direction: column; overflow: scroll; height: 100%; }
.row { display: flex; flex-direction: row; padding: 1px 8px; font-size: 11px; }
.row:hover { background-color: #333; }
.attr { color: #9bbbdc; padding-left: 6px; }
.value { color: #f29766; }";

#[test]
#[ignore]
fn frame_costs() {
	let m = Counting(Cell::new(0));
	let mut ui = Ui::new(El::component::<Tree>(()));
	ui.set_viewport(1200.0, 760.0);
	ui.add_stylesheet(Origin::Base, "t.css", CSS);
	let t = Instant::now();
	ui.frame(&m);
	println!("first frame: {:?}, {} measures", t.elapsed(), m.0.get());
	let rows = ui.query(".row").unwrap();
	let mut hover_total = std::time::Duration::ZERO;
	m.0.set(0);
	let passes = ui.style_passes;
	for k in 0..20 {
		let r = ui.rect(rows[k + 5]).unwrap();
		ui.pointer_move(r.x + 20.0, r.y + r.h / 2.0);
		let t = Instant::now();
		ui.frame(&m);
		hover_total += t.elapsed();
	}
	println!(
		"hover change: {:?} per frame, {} measures per frame, {} full style passes",
		hover_total / 20,
		m.0.get() / 20,
		ui.style_passes - passes
	);
	let t = Instant::now();
	for _ in 0..20 {
		let _ = ui.paint_list().len();
		ui.pointer_move(5.0, 5.0);
	}
	println!("pointer_move alone: {:?}", t.elapsed() / 20);
	m.0.set(0);
	let t = Instant::now();
	for _ in 0..20 {
		ui.wheel(100.0, 100.0, 0.0, 30.0);
		ui.frame(&m);
	}
	println!("scroll: {:?} per frame, {} measures per frame", t.elapsed() / 20, m.0.get() / 20);
	m.0.set(0);
	let t = Instant::now();
	GEN.with(|g| g.borrow().unwrap()).set(1);
	ui.frame(&m);
	println!("data refresh (re-render): {:?}, {} measures", t.elapsed(), m.0.get());
}
