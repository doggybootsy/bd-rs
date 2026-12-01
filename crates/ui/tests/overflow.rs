//! Overflowing scroll containers start at the top (regression: a flex:1
//! scroll list in a column showed its last rows first).

use bd_css::Origin;
use bd_ui::reactive::State;
use bd_ui::tags::div;
use bd_ui::{Component, El, Font, TextMeasure, Ui};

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
            div().class("header").child(El::text("Hello")),
            div().class("list").children((0..40).map(|i| div().key(i).class("item").child(El::text(format!("Row {i}"))))),
        ])
    }
}

const CSS: &str = "
.app { display: flex; flex-direction: column; gap: 12px; padding: 20px; width: 100%; height: 100%; font-size: 14px; }
.list { display: flex; flex-direction: column; gap: 2px; overflow-y: scroll; flex: 1; padding: 6px; }
.item { padding: 6px 10px; }
";

#[test]
fn scroll_list_starts_at_top() {
    let mut ui = Ui::new(El::component::<App>(()));
    ui.set_viewport(520.0, 530.0);
    assert!(ui.add_stylesheet(Origin::Base, "t.css", CSS).is_empty());
    ui.frame(&Mono);
    let list = ui.rect(ui.find(".list").unwrap()).unwrap();
    let items = ui.query(".item").unwrap();
    let first = ui.rect(items[0]).unwrap();
    let last = ui.rect(*items.last().unwrap()).unwrap();
    eprintln!("list {list:?}\nfirst {first:?}\nlast {last:?}\nscroll {:?}", ui.scroll_offset(ui.find(".list").unwrap()));
    assert!(list.h < 530.0, "list fits the window: {list:?}");
    assert!((first.y - (list.y + 6.0)).abs() < 0.5, "first row at the top of the list: {first:?} in {list:?}");
    assert!(last.y > list.y + list.h, "last row below the fold: {last:?}");
}

// ------------------------------------------------------------------ scrollbars

fn list_ui(extra_css: &str) -> Ui {
	let mut ui = Ui::new(El::component::<App>(()));
	ui.set_viewport(520.0, 530.0);
	assert!(ui.add_stylesheet(Origin::Base, "t.css", &format!("{CSS}{extra_css}")).is_empty());
	ui.frame(&Mono);
	ui
}

/// The thumb quad: the last quad inside the list's right edge.
fn thumb(ui: &mut Ui) -> bd_ui::Rect {
	let list = ui.rect(ui.find(".list").unwrap()).unwrap();
	ui.frame(&Mono)
		.iter()
		.filter_map(|o| match o {
			bd_ui::PaintOp::Quad { rect, .. } if rect.x > list.x + list.w - 14.0 && rect.w < 12.0 => Some(*rect),
			_ => None,
		})
		.last()
		.expect("a scrollbar thumb")
}

#[test]
fn scrollbar_painted_dragged_and_paged() {
	let mut ui = list_ui("");
	let list_id = ui.find(".list").unwrap();
	let t = thumb(&mut ui);
	assert!(t.h >= 20.0 && t.h < 400.0, "thumb sized by the visible fraction: {t:?}");
	// drag the thumb down by 100px
	let (x, y) = (t.x + t.w / 2.0, t.y + 5.0);
	ui.pointer_down(x, y);
	ui.pointer_move(x, y + 100.0);
	ui.pointer_up(x, y + 100.0);
	ui.frame(&Mono);
	let after_drag = ui.scroll_offset(list_id).1;
	assert!(after_drag > 100.0, "content scrolls more than the thumb moved: {after_drag}");
	// click the track below the thumb: one page further
	let t = thumb(&mut ui);
	let list = ui.rect(list_id).unwrap();
	let below = (t.y + t.h + list.y + list.h) / 2.0;
	if below > t.y + t.h + 2.0 {
		ui.pointer_down(t.x + t.w / 2.0, below);
		ui.pointer_up(t.x + t.w / 2.0, below);
		ui.frame(&Mono);
		assert!(ui.scroll_offset(list_id).1 > after_drag, "paged down");
	}
}

#[test]
fn scrollbar_width_none_and_no_overflow() {
	let mut ui = list_ui(".list { scrollbar-width: none; }");
	let list = ui.rect(ui.find(".list").unwrap()).unwrap();
	let quads = ui.frame(&Mono).iter().filter(|o| matches!(o, bd_ui::PaintOp::Quad { rect, .. } if rect.x > list.x + list.w - 14.0 && rect.w < 12.0)).count();
	assert_eq!(quads, 0, "scrollbar-width: none");
	// a list that fits shows no scrollbar
	let mut ui = list_ui(".item { padding: 0px; font-size: 1px; line-height: 1px; }");
	let list = ui.rect(ui.find(".list").unwrap()).unwrap();
	let quads = ui.frame(&Mono).iter().filter(|o| matches!(o, bd_ui::PaintOp::Quad { rect, .. } if rect.x > list.x + list.w - 14.0 && rect.w < 12.0)).count();
	assert_eq!(quads, 0, "no overflow, no scrollbar");
}

// ------------------------------------------------------------------ stick-to-bottom, reveal, enter/leave

use bd_ui::reactive::State as S;
use std::cell::RefCell;

thread_local! {
	static ROWS: RefCell<Option<S<u32>>> = const { RefCell::new(None) };
	static SEL: RefCell<Option<S<u32>>> = const { RefCell::new(None) };
	static HOVERS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

struct Log;
impl Component for Log {
	type Props = ();
	const PATH: &'static str = "tests::Log";
	fn create(_: S<()>) -> Self {
		ROWS.with(|r| *r.borrow_mut() = Some(S::new(10)));
		SEL.with(|r| *r.borrow_mut() = Some(S::new(0)));
		Log
	}
	fn render(&self) -> El {
		let n = ROWS.with(|r| r.borrow().unwrap()).get();
		let sel = SEL.with(|r| r.borrow().unwrap()).get();
		div().class("app").children([div().class("list").attr("stick-to-bottom", "").children((0..n).map(|i| {
			let row = div().key(i).class("item").child(El::text(format!("Row {i}")));
			let row = row
				.onmouseenter(move |_| HOVERS.with(|h| h.borrow_mut().push(format!("enter {i}"))))
				.onmouseleave(move |_| HOVERS.with(|h| h.borrow_mut().push(format!("leave {i}"))));
			if i == sel { row.class("sel").attr("reveal", format!("{sel}")) } else { row.attr("reveal", "") }
		}))])
	}
}

fn log_ui() -> Ui {
	let mut ui = Ui::new(El::component::<Log>(()));
	ui.set_viewport(520.0, 530.0);
	assert!(ui.add_stylesheet(Origin::Base, "t.css", CSS).is_empty());
	ui.frame(&Mono);
	ui
}

#[test]
fn stick_to_bottom_follows_until_scrolled_up() {
	let mut ui = log_ui();
	let list = ui.find(".list").unwrap();
	let rows = ROWS.with(|r| r.borrow().unwrap());
	rows.set(60);
	ui.frame(&Mono);
	let bottom = ui.scroll_offset(list).1;
	assert!(bottom > 0.0, "followed new rows to the end");
	rows.set(80);
	ui.frame(&Mono);
	assert!(ui.scroll_offset(list).1 > bottom, "still following");
	// the user scrolls up: stop following
	let r = ui.rect(list).unwrap();
	ui.wheel(r.x + 10.0, r.y + 10.0, 0.0, -200.0);
	ui.frame(&Mono);
	let up = ui.scroll_offset(list).1;
	rows.set(100);
	ui.frame(&Mono);
	assert_eq!(ui.scroll_offset(list).1, up, "stays where the user put it");
}

#[test]
fn reveal_scrolls_a_row_into_view() {
	let mut ui = log_ui();
	let list = ui.find(".list").unwrap();
	ROWS.with(|r| r.borrow().unwrap()).set(80);
	ui.frame(&Mono);
	let r = ui.rect(list).unwrap();
	ui.wheel(r.x + 10.0, r.y + 10.0, 0.0, -100000.0); // to the top, unpinned
	ui.frame(&Mono);
	assert_eq!(ui.scroll_offset(list).1, 0.0);
	SEL.with(|s| s.borrow().unwrap()).set(70);
	ui.frame(&Mono);
	let row = ui.rect(ui.find(".sel").unwrap()).unwrap();
	let view = ui.rect(list).unwrap();
	assert!(row.y >= view.y && row.y + row.h <= view.y + view.h, "row {row:?} inside {view:?}");
}

#[test]
fn empty_reveal_tokens_do_not_scroll() {
	// every row carries `reveal=""` except the selected one: mounting must
	// not scroll to each row in turn (regression: ended at the last row)
	let mut ui = log_ui();
	let list = ui.find(".list").unwrap();
	ROWS.with(|r| r.borrow().unwrap()).set(80);
	SEL.with(|s| s.borrow().unwrap()).set(999); // nothing selected
	ui.frame(&Mono);
	let r = ui.rect(list).unwrap();
	ui.wheel(r.x + 10.0, r.y + 10.0, 0.0, -100000.0);
	ui.frame(&Mono);
	ROWS.with(|r| r.borrow().unwrap()).set(81);
	ui.frame(&Mono);
	assert_eq!(ui.scroll_offset(list).1, 0.0, "stayed at the top");
}

#[test]
fn enter_and_leave() {
	let mut ui = log_ui();
	HOVERS.with(|h| h.borrow_mut().clear());
	let items = ui.query(".item").unwrap();
	let a = ui.rect(items[1]).unwrap();
	let b = ui.rect(items[2]).unwrap();
	ui.pointer_move(a.x + 5.0, a.y + a.h / 2.0);
	ui.pointer_move(b.x + 5.0, b.y + b.h / 2.0);
	assert_eq!(HOVERS.with(|h| h.borrow().clone()), ["enter 1", "leave 1", "enter 2"]);
}

// ------------------------------------------------------------------ wrapping in a flex row

/// Monospace that wraps at `max_width`: 5px per char, 10px lines.
struct Wrapping;
impl TextMeasure for Wrapping {
	fn measure(&self, text: &str, _: &Font, max_width: Option<f32>) -> (f32, f32) {
		let w = text.chars().count() as f32 * 5.0;
		match max_width {
			Some(m) if w > m && m > 0.0 => (m, (w / m).ceil() * 10.0),
			_ => (w, 10.0),
		}
	}
}

struct Row;
impl Component for Row {
	type Props = ();
	const PATH: &'static str = "tests::Row";
	fn create(_: S<()>) -> Self {
		Row
	}
	fn render(&self) -> El {
		div().class("row").children([
			div().class("msg").child(El::text("a very long message ".repeat(10))),
			div().class("time").child(El::text("12:00:00")),
		])
	}
}

#[test]
fn flex_text_with_min_width_zero_wraps() {
	let mut ui = Ui::new(El::component::<Row>(()));
	ui.set_viewport(300.0, 400.0);
	let css = ".row { display: flex; flex-direction: row; width: 300px; gap: 10px; } .msg { flex: 1; min-width: 0px; } .time { flex-shrink: 0; }";
	assert!(ui.add_stylesheet(Origin::Base, "t.css", css).is_empty());
	ui.frame(&Wrapping);
	let msg = ui.rect(ui.find(".msg").unwrap()).unwrap();
	let time = ui.rect(ui.find(".time").unwrap()).unwrap();
	assert!(msg.w <= 300.0 - 40.0 - 10.0 + 0.5, "message shrinks to the space left: {msg:?}");
	assert!(msg.h > 10.0, "and wraps onto several lines: {msg:?}");
	assert_eq!(time.w, 40.0, "the time keeps its width");
	assert!(time.x + time.w <= 300.5, "nothing overflows: {time:?}");
}
