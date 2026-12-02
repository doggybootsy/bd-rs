//! Rest of the runtime core: blocks, bindings, context, async tasks, inputs,
//! scrolling, z-index, Tab order, images/SVG, and frames doing only the
//! work that changed.

use bd_css::Origin;
use bd_ui::reactive::{self, State};
use bd_ui::tags::{div, image, input, svg};
use bd_ui::{Bindable, Component, El, Font, Modifiers, NodeId, PaintOp, Rect, TextMeasure, Ui, get_context, set_context, spawn};
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

/// Monospace fake: 0.5em per char; images: `icon.svg` is 24×24.
struct Mono;
impl TextMeasure for Mono {
	fn measure(&self, text: &str, font: &Font, _: Option<f32>) -> (f32, f32) {
		(text.chars().count() as f32 * font.size * 0.5, font.line_height)
	}
	fn image_size(&self, src: &str) -> Option<(f32, f32)> {
		(src == "icon.svg").then_some((24.0, 24.0))
	}
}

/// A component whose render is a plain function (one-off test UIs).
struct App;
thread_local! {
	static BODY: Cell<Option<fn() -> El>> = const { Cell::new(None) };
}
impl Component for App {
	type Props = ();
	const PATH: &'static str = "tests::App";
	fn create(_: State<()>) -> Self {
		App
	}
	fn render(&self) -> El {
		(BODY.with(|b| b.get()).unwrap())()
	}
}

fn ui(body: fn() -> El, css: &str) -> Ui {
	BODY.with(|b| b.set(Some(body)));
	let mut ui = Ui::new(El::component::<App>(()));
	ui.set_viewport(400.0, 300.0);
	let errs = ui.add_stylesheet(Origin::Theme, "t.css", css);
	assert!(errs.is_empty(), "{errs:?}");
	ui.frame(&Mono);
	ui
}

fn press(ui: &mut Ui, x: f32, y: f32) {
	ui.pointer_down(x, y);
	ui.pointer_up(x, y);
}

// ------------------------------------------------------------------ blocks

thread_local! {
	static A: Cell<Option<State<u32>>> = const { Cell::new(None) };
	static B: Cell<Option<State<u32>>> = const { Cell::new(None) };
	static RENDERS: RefCell<Vec<&'static str>> = const { RefCell::new(vec![]) };
}

struct Blocks;
impl Component for Blocks {
	type Props = ();
	const PATH: &'static str = "tests::Blocks";
	fn create(_: State<()>) -> Self {
		A.with(|c| c.set(Some(State::new(0))));
		B.with(|c| c.set(Some(State::new(0))));
		Blocks
	}
	fn render(&self) -> El {
		RENDERS.with(|r| r.borrow_mut().push("component"));
		let (a, b) = (A.with(|c| c.get()).unwrap(), B.with(|c| c.get()).unwrap());
		div().children([
			El::block(move || {
				RENDERS.with(|r| r.borrow_mut().push("a"));
				div().id("a").child(El::text(format!("a={a}")))
			}),
			El::block(move || {
				RENDERS.with(|r| r.borrow_mut().push("b"));
				div().id("b").child(El::text(format!("b={b}")))
			}),
		])
	}
}

#[test]
fn blocks_rerender_alone() {
	let mut ui = Ui::new(El::component::<Blocks>(()));
	ui.set_viewport(100.0, 100.0);
	ui.frame(&Mono);
	RENDERS.with(|r| r.borrow_mut().clear());
	A.with(|c| c.get()).unwrap().set(5);
	ui.frame(&Mono);
	assert_eq!(RENDERS.with(|r| r.borrow().clone()), ["a"], "only the block that read `a`");
	assert_eq!(ui.text(ui.find("#a").unwrap()), "a=5");
	assert_eq!(ui.text(ui.find("#b").unwrap()), "b=0");
}

// ------------------------------------------------------------------ frames

#[test]
fn idle_frames_do_no_work() {
	let mut ui = ui(|| div().id("x"), "#x { width: 10px; height: 10px; background-color: #ff0000; }");
	let passes = ui.style_passes;
	assert!(!ui.needs_frame());
	for _ in 0..5 {
		ui.frame(&Mono);
	}
	assert_eq!(ui.style_passes, passes, "nothing changed → cached");
	ui.pointer_move(5.0, 5.0); // :hover may change styles
	assert!(ui.needs_frame());
	ui.frame(&Mono);
	assert_eq!(ui.style_passes, passes, "no :hover rule changes layout → no layout pass");
}

#[test]
fn hover_relayouts_only_when_layout_changes() {
	let mut u = ui(
		|| div().id("x"),
		"#x { width: 10px; height: 10px; } #x:hover { background-color: #00ff00; }",
	);
	let passes = u.style_passes;
	u.pointer_move(5.0, 5.0);
	u.frame(&Mono);
	assert_eq!(u.style_passes, passes, "colour only: restyle + repaint");
	let mut u = ui(|| div().id("x"), "#x { width: 10px; height: 10px; } #x:hover { width: 30px; }");
	let passes = u.style_passes;
	u.pointer_move(5.0, 5.0);
	u.frame(&Mono);
	assert_eq!(u.style_passes, passes + 1, "size changed: laid out again");
	assert_eq!(u.rect(u.find("#x").unwrap()).unwrap().w, 30.0);
}

// ------------------------------------------------------------------ scrolling

#[test]
fn wheel_scrolls_clamped_and_clips_hits() {
	let mut ui = ui(
		|| {
			div()
				.id("list")
				.children((0..10).map(|i| div().class("row").attr("data-i", i.to_string())))
		},
		"#list { height: 100px; overflow-y: auto; } .row { height: 40px; }",
	);
	let list = ui.find("#list").unwrap();
	let row = |ui: &Ui, i: u32| ui.find(&format!(r#".row[data-i="{i}"]"#)).unwrap();
	ui.wheel(10.0, 10.0, 0.0, 50.0);
	ui.frame(&Mono);
	assert_eq!(ui.scroll_offset(list), (0.0, 50.0));
	assert_eq!(ui.rect(row(&ui, 2)).unwrap().y, 30.0, "row 2 at 80 - 50");
	// clamped to content (400) - viewport (100)
	ui.wheel(10.0, 10.0, 0.0, 10_000.0);
	ui.frame(&Mono);
	assert_eq!(ui.scroll_offset(list), (0.0, 300.0));
	// rows scrolled out are clipped: below the list nothing is hit
	assert_eq!(ui.hit(10.0, 150.0), None);
	assert_eq!(ui.hit(10.0, 10.0), Some(row(&ui, 7)));
	// not scrollable horizontally
	ui.wheel(10.0, 10.0, 100.0, 0.0);
	assert_eq!(ui.scroll_offset(list).0, 0.0);
}

// ------------------------------------------------------------------ z-index

#[test]
fn z_index_orders_paint_and_hits() {
	let mut ui = ui(
		|| div().id("wrap").children([div().id("top"), div().id("under")]),
		"#wrap { position: relative; width: 100px; height: 100px; }
         #top, #under { position: absolute; left: 0; top: 0; width: 50px; height: 50px; background-color: #ff0000; }
         #top { z-index: 2; }",
	);
	let top = ui.find("#top").unwrap();
	assert_eq!(ui.hit(10.0, 10.0), Some(top), "higher z-index is on top despite tree order");
	let quads: Vec<NodeId> = ui
		.frame(&Mono)
		.iter()
		.filter_map(|o| if let PaintOp::Quad { node, .. } = o { Some(*node) } else { None })
		.collect();
	assert_eq!(quads.last(), Some(&top), "painted last");
}

// ------------------------------------------------------------------ focus

#[test]
fn tab_moves_focus_in_order() {
	let mut ui = ui(
		|| {
			div().children([
				div().id("a").attr("tabindex", "0"),
				input().id("in"),
				div().id("skip"),
				div().id("first").attr("tabindex", "1"),
			])
		},
		"div, input { height: 10px; }",
	);
	let id = |ui: &Ui, s: &str| ui.find(s).unwrap();
	let tab = |ui: &mut Ui, shift| ui.key_down("Tab", Modifiers { shift, ..Default::default() });
	tab(&mut ui, false);
	assert_eq!(ui.focused(), Some(id(&ui, "#first")), "positive tabindex first");
	tab(&mut ui, false);
	assert_eq!(ui.focused(), Some(id(&ui, "#a")));
	tab(&mut ui, false);
	assert_eq!(ui.focused(), Some(id(&ui, "#in")));
	tab(&mut ui, false);
	assert_eq!(ui.focused(), Some(id(&ui, "#first")), "wraps");
	tab(&mut ui, true);
	assert_eq!(ui.focused(), Some(id(&ui, "#in")), "shift-tab");
}

// ------------------------------------------------------------------ inputs

thread_local! {
	static NAME: Cell<Option<State<String>>> = const { Cell::new(None) };
	static EVENTS: RefCell<Vec<String>> = const { RefCell::new(vec![]) };
}

struct Form;
impl Component for Form {
	type Props = ();
	const PATH: &'static str = "tests::Form";
	fn create(_: State<()>) -> Self {
		NAME.with(|n| n.set(Some(State::new("hi".to_string()))));
		Form
	}
	fn render(&self) -> El {
		let name = NAME.with(|n| n.get()).unwrap();
		div().children([
			input()
				.id("name")
				.attr("placeholder", "Name")
				.bind_value(name)
				.oninput(|e| EVENTS.with(|v| v.borrow_mut().push(format!("input {}", e.value.as_deref().unwrap_or("")))))
				.onchange(|e| EVENTS.with(|v| v.borrow_mut().push(format!("change {}", e.value.as_deref().unwrap_or(""))))),
			div().id("echo").child(El::text(format!("Hello {name}"))),
		])
	}
}

#[test]
fn inputs_edit_and_bind() {
	let mut ui = Ui::new(El::component::<Form>(()));
	ui.set_viewport(400.0, 300.0);
	ui.add_stylesheet(Origin::Theme, "t.css", "#name { padding: 4px; font-size: 10px; width: 200px; }");
	ui.frame(&Mono);
	let name = NAME.with(|n| n.get()).unwrap();
	let field = ui.find("input#name").unwrap();
	assert_eq!(ui.text(field), "hi", "value from bind:value");
	// click at the end of "hi" (2 chars × 5px, after 4px padding)
	press(&mut ui, 4.0 + 10.0 + 1.0, 8.0);
	assert_eq!(ui.focused(), Some(field));
	assert_eq!(ui.input_caret(field), Some((2, 2)));
	ui.text_input(" there");
	ui.key_down("Backspace", Modifiers::default());
	ui.key_down("Left", Modifiers::default());
	ui.key_down(
		"Left",
		Modifiers {
			shift: true,
			..Default::default()
		},
	);
	ui.text_input("X");
	ui.frame(&Mono);
	// "hi there" → Backspace "hi ther" → Left, Shift-Left selects "e" → "X"
	assert_eq!(name.get(), "hi thXr", "bind:value written back");
	assert_eq!(ui.text(ui.find("#echo").unwrap()), "Hello hi thXr", "readers re-render");
	ui.key_down(
		"a",
		Modifiers {
			platform: true,
			..Default::default()
		},
	);
	ui.key_down("Delete", Modifiers::default());
	ui.key_down("Enter", Modifiers::default());
	assert_eq!(name.get(), "");
	let ev = EVENTS.with(|v| v.borrow().clone());
	assert_eq!(ev.first().map(String::as_str), Some("input hi there"));
	assert_eq!(ev.last().map(String::as_str), Some("change "));
	// placeholder painted when empty; caret painted while focused
	let ops = ui.frame(&Mono).to_vec();
	// with its own width (regression: it got the empty value's 0 and wrapped per letter)
	assert!(
		ops.iter()
			.any(|o| matches!(o, PaintOp::Text { text, rect, .. } if text == "Name" && rect.w > 10.0))
	);
	assert!(ops.iter().any(|o| matches!(o, PaintOp::Quad { rect, .. } if rect.w == 1.0)), "caret");
	// a parent setting the state updates the field
	name.set("reset".into());
	ui.frame(&Mono);
	assert_eq!(ui.text(field), "reset");
}

// ------------------------------------------------------------------ bindings, context, bindable

thread_local! {
	static THIS: Cell<Option<State<Option<NodeId>>>> = const { Cell::new(None) };
	static SHOW: Cell<Option<State<bool>>> = const { Cell::new(None) };
}

#[derive(Clone, PartialEq)]
struct Theme(&'static str);

#[derive(Clone, PartialEq)]
struct ChildProps {
	count: Bindable<i32>,
}

struct Child {
	props: State<ChildProps>,
	theme: Option<Theme>,
}
impl Component for Child {
	type Props = ChildProps;
	const PATH: &'static str = "tests::Child";
	fn create(props: State<ChildProps>) -> Self {
		Child {
			props,
			theme: get_context::<Theme>(),
		}
	}
	fn render(&self) -> El {
		let count = self.props.get().count;
		div()
			.id("child")
			.attr("data-theme", self.theme.as_ref().map(|t| t.0).unwrap_or("none"))
			.onclick(move |_| count.update(|c| *c += 1))
	}
}

struct Parent {
	count: State<i32>,
}
impl Component for Parent {
	type Props = ();
	const PATH: &'static str = "tests::Parent";
	fn create(_: State<()>) -> Self {
		set_context(Theme("dark"));
		THIS.with(|t| t.set(Some(State::new(None))));
		SHOW.with(|t| t.set(Some(State::new(true))));
		Parent { count: State::new(0) }
	}
	fn render(&self) -> El {
		let this = THIS.with(|t| t.get()).unwrap();
		let show = SHOW.with(|t| t.get()).unwrap().get();
		let mut d = div().children([
			El::text(format!("count {}", self.count)),
			El::component::<Child>(ChildProps { count: self.count }),
		]);
		if show {
			d = d.child(div().id("ref").bind_this(this));
		}
		d
	}
}

#[test]
fn context_bindable_and_bind_this() {
	let mut ui = Ui::new(El::component::<Parent>(()));
	ui.set_viewport(200.0, 200.0);
	ui.add_stylesheet(Origin::Theme, "t.css", "#child { width: 20px; height: 20px; }");
	ui.frame(&Mono);
	assert_eq!(ui.query(r#"#child[data-theme="dark"]"#).unwrap().len(), 1, "context from an ancestor");
	let r = ui.rect(ui.find("#child").unwrap()).unwrap();
	press(&mut ui, r.x + 1.0, r.y + 1.0);
	ui.frame(&Mono);
	assert!(
		ui.query("div").unwrap().iter().any(|&n| ui.text(n).starts_with("count 1")),
		"child wrote the parent's state"
	);
	let this = THIS.with(|t| t.get()).unwrap();
	assert_eq!(this.get(), ui.find("#ref"));
	SHOW.with(|t| t.get()).unwrap().set(false);
	ui.frame(&Mono);
	assert_eq!(this.get(), None, "cleared on unmount");
}

// ------------------------------------------------------------------ async

/// A one-shot channel whose receiver is a future (sender on any thread).
#[derive(Default)]
struct Slot {
	value: Option<String>,
	waker: Option<Waker>,
}
struct Recv(Arc<Mutex<Slot>>);
impl Future for Recv {
	type Output = String;
	fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<String> {
		let mut s = self.0.lock().unwrap();
		match s.value.take() {
			Some(v) => Poll::Ready(v),
			None => {
				s.waker = Some(cx.waker().clone());
				Poll::Pending
			}
		}
	}
}

thread_local! {
	static CHAN: RefCell<Option<Arc<Mutex<Slot>>>> = const { RefCell::new(None) };
}

struct Loader {
	data: State<String>,
}
impl Component for Loader {
	type Props = ();
	const PATH: &'static str = "tests::Loader";
	fn create(_: State<()>) -> Self {
		let data = State::new("loading".to_string());
		let slot = Arc::new(Mutex::new(Slot::default()));
		CHAN.with(|c| *c.borrow_mut() = Some(slot.clone()));
		spawn(async move {
			let v = Recv(slot).await;
			data.set(v);
		});
		Loader { data }
	}
	fn render(&self) -> El {
		div().id("data").child(El::text(self.data.get()))
	}
}

#[test]
fn spawned_tasks_update_state_and_die_with_the_component() {
	let woke = Arc::new(Mutex::new(0));
	let w = woke.clone();
	bd_ui::task::set_wake_hook(move || *w.lock().unwrap() += 1);
	let before = bd_ui::task::live_tasks();
	let mut ui = Ui::new(El::component::<Loader>(()));
	ui.set_viewport(100.0, 100.0);
	ui.frame(&Mono);
	assert_eq!(ui.text(ui.find("#data").unwrap()), "loading");
	let slot = CHAN.with(|c| c.borrow().clone()).unwrap();
	std::thread::spawn(move || {
		let mut s = slot.lock().unwrap();
		s.value = Some("done".into());
		if let Some(w) = s.waker.take() {
			w.wake();
		}
	})
	.join()
	.unwrap();
	assert!(*woke.lock().unwrap() >= 1, "backend asked for a frame");
	assert!(ui.needs_frame());
	ui.frame(&Mono);
	assert_eq!(ui.text(ui.find("#data").unwrap()), "done");
	// a pending task is cancelled on unmount
	let mut ui2 = Ui::new(El::component::<Loader>(()));
	ui2.frame(&Mono);
	assert_eq!(bd_ui::task::live_tasks(), before + 1);
	drop(ui2);
	assert_eq!(bd_ui::task::live_tasks(), before);
	drop(ui);
	let _ = reactive::live_values();
}

// ------------------------------------------------------------------ images

#[test]
fn images_and_svgs_are_painted_at_their_size() {
	let mut ui = ui(
		|| div().id("row").children([svg("icon.svg").id("icon"), image("avatar.png").id("avatar")]),
		"#row { display: flex; align-items: flex-start; color: #ff0000; } #avatar { width: 32px; height: 32px; }",
	);
	assert_eq!(
		ui.rect(ui.find("#icon").unwrap()).unwrap(),
		Rect {
			x: 0.0,
			y: 0.0,
			w: 24.0,
			h: 24.0
		},
		"intrinsic size from the backend"
	);
	let ops = ui.frame(&Mono).to_vec();
	assert!(
		ops.iter()
			.any(|o| matches!(o, PaintOp::Svg { src, color, .. } if src == "icon.svg" && color.r == 1.0)),
		"tinted with `color`"
	);
	assert!(
		ops.iter()
			.any(|o| matches!(o, PaintOp::Image { src, rect, .. } if src == "avatar.png" && rect.w == 32.0))
	);
}

#[test]
fn rc_handlers_do_not_leak_state() {
	let before = reactive::live_values();
	{
		let _ui = ui(|| div().onclick(|_| {}), "");
	}
	assert_eq!(reactive::live_values(), before);
	let _ = Rc::new(());
}

// ------------------------------------------------------------------ overlap

#[test]
fn overlapping_write_explains_itself() {
	let items = State::new(vec![1, 2, 3]);
	let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
		let reader = items.access();
		let _len = reader.len();
		let mut writer = items.access();
		writer.push(4);
	}));
	let msg = *r.unwrap_err().downcast::<String>().unwrap();
	assert!(msg.contains("written while it's being read"), "{msg}");
	assert!(msg.contains("step1.rs"), "points at the call site: {msg}");
}

// ------------------------------------------------------------------ code editor

#[test]
fn multiline_input_edits_like_a_code_editor() {
	let mut ui = ui(
		|| input().id("ed").attr("multiline", "").attr("lang", "css").attr("line-numbers", ""),
		"#ed { padding: 0px; font-size: 10px; line-height: 10px; width: 300px; height: 100px; }",
	);
	let ed = ui.find("input#ed").unwrap();
	press(&mut ui, 30.0, 5.0);
	assert_eq!(ui.focused(), Some(ed));
	// newlines and tabs survive typing/paste; Enter and Tab insert
	ui.text_input("a {\n\tcolor: red;");
	ui.key_down("Enter", Modifiers::default());
	ui.text_input("}");
	ui.frame(&Mono);
	assert_eq!(ui.text(ed), "a {\n\tcolor: red;\n}");
	let line_of = |ui: &Ui| {
		let (c, _) = ui.input_caret(ed).unwrap();
		ui.text(ed).chars().take(c).filter(|&ch| ch == '\n').count()
	};
	// up keeps the x: from the end of "}" to line 2
	ui.key_down("Up", Modifiers::default());
	assert_eq!(line_of(&ui), 1);
	// cmd+left: line start; option+right: end of the next word
	ui.key_down(
		"Left",
		Modifiers {
			platform: true,
			..Default::default()
		},
	);
	assert_eq!(ui.input_caret(ed), Some((4, 4)));
	ui.key_down(
		"Right",
		Modifiers {
			alt: true,
			..Default::default()
		},
	);
	assert_eq!(ui.input_caret(ed), Some((10, 10)), "after `color`");
	// option+backspace deletes the word
	ui.key_down(
		"Backspace",
		Modifiers {
			alt: true,
			..Default::default()
		},
	);
	assert_eq!(ui.text(ed), "a {\n\t: red;\n}");
	ui.key_down("Tab", Modifiers::default());
	assert_eq!(ui.text(ed), "a {\n\t\t: red;\n}", "Tab inserts");
	assert_eq!(ui.focused(), Some(ed), "and keeps focus");
	// cmd+down: end of the document
	ui.key_down(
		"Down",
		Modifiers {
			platform: true,
			..Default::default()
		},
	);
	assert_eq!(ui.input_caret(ed).unwrap().0, ui.text(ed).chars().count());
	// painted: highlighted spans and line numbers; a click picks line and column
	let ops = ui.frame(&Mono).to_vec();
	let sel = bd_ui::highlight::Tok::Selector.color();
	assert!(
		ops.iter()
			.any(|o| matches!(o, PaintOp::Text { text, color, .. } if text == "a" && *color == sel)),
		"selector colour"
	);
	assert!(ops.iter().any(|o| matches!(o, PaintOp::Text { text, .. } if text == "3")), "line numbers");
	// gutter: 1 digit × 5px + 14; line 3 is y 20..30, its first char at x = gutter
	press(&mut ui, 19.0 + 5.0 + 1.0, 25.0);
	let (c, _) = ui.input_caret(ed).unwrap();
	assert_eq!(c, ui.text(ed).chars().count(), "click after the brace on line 3");
}

#[test]
fn code_editor_pairs_indents_and_undoes() {
	let mut ui = ui(
		|| input().id("ed").attr("multiline", "").attr("lang", "css"),
		"#ed { padding: 0px; font-size: 10px; line-height: 10px; width: 300px; height: 100px; }",
	);
	let ed = ui.find("input#ed").unwrap();
	press(&mut ui, 5.0, 5.0);
	for c in ".a {".chars() {
		ui.text_input(&c.to_string());
	}
	assert_eq!(ui.text(ed), ".a {}", "brace closed");
	ui.key_down("Enter", Modifiers::default());
	assert_eq!(ui.text(ed), ".a {\n\t\n}", "an indented line between the braces");
	for c in "color: red;".chars() {
		ui.text_input(&c.to_string());
	}
	ui.key_down("Enter", Modifiers::default());
	assert_eq!(ui.text(ed), ".a {\n\tcolor: red;\n\t\n}", "indentation kept");
	// typing a closer that's already there steps over it
	ui.text_input("(");
	ui.text_input(")");
	assert_eq!(ui.text(ed), ".a {\n\tcolor: red;\n\t()\n}");
	// backspace inside an empty pair removes both
	ui.key_down("Left", Modifiers::default());
	ui.key_down("Backspace", Modifiers::default());
	assert_eq!(ui.text(ed), ".a {\n\tcolor: red;\n\t\n}");
	// undo: the pair, then the typing of "color: red;" as words, … ; redo back
	let cmd = Modifiers {
		platform: true,
		..Default::default()
	};
	ui.key_down("z", cmd);
	assert_eq!(ui.text(ed), ".a {\n\tcolor: red;\n\t()\n}");
	for _ in 0..20 {
		ui.key_down("z", cmd);
	}
	assert_eq!(ui.text(ed), "", "all the way back");
	ui.key_down(
		"z",
		Modifiers {
			platform: true,
			shift: true,
			..Default::default()
		},
	);
	assert_ne!(ui.text(ed), "", "redo");
}

#[test]
fn code_editor_completes_properties_and_selectors() {
	let mut ui = ui(
		|| {
			input()
				.id("ed")
				.attr("multiline", "")
				.attr("lang", "css")
				.attr("complete-properties", "background-color\nborder\nborder-radius")
				.attr("complete-selectors", ".dm-row-view\n.dm-list\n#app")
		},
		"#ed { padding: 0px; font-size: 10px; line-height: 10px; width: 300px; height: 100px; }",
	);
	let ed = ui.find("input#ed").unwrap();
	press(&mut ui, 5.0, 5.0);
	for c in ".dm-r".chars() {
		ui.text_input(&c.to_string());
	}
	ui.key_down("Tab", Modifiers::default());
	assert_eq!(ui.text(ed), ".dm-row-view", "selector completed");
	for c in " {".chars() {
		ui.text_input(&c.to_string());
	}
	ui.key_down("Enter", Modifiers::default());
	for c in "bord".chars() {
		ui.text_input(&c.to_string());
	}
	// popup painted: two candidates
	let ops = ui.frame(&Mono).to_vec();
	assert!(
		ops.iter().any(|o| matches!(o, PaintOp::Text { text, .. } if text == "border-radius")),
		"popup"
	);
	ui.key_down("Down", Modifiers::default());
	ui.key_down("Enter", Modifiers::default());
	assert_eq!(ui.text(ed), ".dm-row-view {\n\tborder-radius: \n}", "second candidate, with `: `");
	// Escape closes without inserting
	for c in "x;\n\tba".chars() {
		ui.text_input(&c.to_string());
	}
	ui.key_down("Escape", Modifiers::default());
	ui.key_down("Enter", Modifiers::default());
	assert!(ui.text(ed).contains("\tba\n"), "{}", ui.text(ed));
}
