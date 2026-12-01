//! The portable runtime without any backend: components, runes, CSS, layout,
//! paint list and events. Components are written by hand the way compiled
//! `.svelte` files will look.

use bd_css::values::Rgba;
use bd_css::Origin;
use bd_ui::reactive::{self, Derived, State, effect};
use bd_ui::tags::div;
use bd_ui::{Component, El, Font, Modifiers, PaintOp, Rect, TextMeasure, Ui};
use std::cell::Cell;
use std::rc::Rc;

/// Monospace fake: 0.5em per char, one line per `line_height`, wraps at max width.
struct Mono;
impl TextMeasure for Mono {
    fn measure(&self, text: &str, font: &Font, max_width: Option<f32>) -> (f32, f32) {
        let w = text.chars().count() as f32 * font.size * 0.5;
        match max_width {
            Some(m) if w > m && m > 0.0 => (m, (w / m).ceil() * font.line_height),
            _ => (w, font.line_height),
        }
    }
}

fn rgb(r: u8, g: u8, b: u8) -> Rgba {
    Rgba::from_u8(r, g, b, 1.0)
}

fn quad_at(ops: &[PaintOp], r: Rect) -> Option<Rgba> {
    ops.iter().find_map(|o| match o {
        PaintOp::Quad { rect, background, .. } if *rect == r => *background,
        _ => None,
    })
}

// ------------------------------------------------------------------ Counter

#[derive(Clone, PartialEq)]
struct CounterProps {
    label: String,
}

/// `Counter.svelte`:
/// ```svelte
/// <script lang="rust">
///   struct Props { label: String }
///   let Props { label } = $props();
///   let mut count = $state(0);
///   let doubled = $derived(count * 2);
/// </script>
/// <div id="counter" onclick={|_| count += 1}>{label}: {count} ({doubled})</div>
/// ```
struct Counter {
    props: State<CounterProps>,
    count: State<i32>,
    doubled: Derived<i32>,
}

impl Component for Counter {
    type Props = CounterProps;
    const PATH: &'static str = "tests::ui::Counter";
    fn create(props: State<CounterProps>) -> Self {
        let count = State::new(0);
        Counter { props, count, doubled: Derived::new(move || count.get() * 2) }
    }
    fn render(&self) -> El {
        let count = self.count;
        div()
            .id("counter")
            .onclick(move |_| count.update(|c| *c += 1))
            .child(El::text(format!("{}: {} ({})", self.props.with(|p| p.label.clone()), count, self.doubled)))
    }
}

const COUNTER_CSS: &str = r##"
    #counter { width: 100px; height: 40px; background-color: #ff0000; }
    #counter:hover { background-color: #00ff00; }
    #counter:active { background-color: #0000ff; }
"##;

fn counter_ui() -> Ui {
    let mut ui = Ui::new(El::component::<Counter>(CounterProps { label: "Clicks".into() }));
    ui.set_viewport(800.0, 600.0);
    assert!(ui.add_stylesheet(Origin::Theme, "counter.css", COUNTER_CSS).is_empty());
    ui
}

#[test]
fn renders_styles_and_paints() {
    let mut ui = counter_ui();
    let ops = ui.frame(&Mono).to_vec();
    let c = ui.find("#counter").unwrap();
    assert_eq!(ui.rect(c), Some(Rect { x: 0.0, y: 0.0, w: 100.0, h: 40.0 }));
    assert_eq!(quad_at(&ops, Rect { x: 0.0, y: 0.0, w: 100.0, h: 40.0 }), Some(rgb(255, 0, 0)));
    assert_eq!(ui.text(c), "Clicks: 0 (0)");
    assert!(ops.iter().any(|o| matches!(o, PaintOp::Text { text, .. } if text == "Clicks: 0 (0)")));
}

#[test]
fn components_get_classes_like_views() {
    let mut ui = counter_ui();
    ui.frame(&Mono);
    assert_eq!(ui.query("div#counter.counter.ui.tests").unwrap().len(), 1, "short + module classes");
    assert_eq!(ui.query(r#"[view="tests::ui::Counter"]"#).unwrap().len(), 1);
}

#[test]
fn click_updates_state_and_rerenders() {
    let mut ui = counter_ui();
    ui.frame(&Mono);
    let before = ui.find("#counter").unwrap();
    for _ in 0..3 {
        ui.pointer_down(10.0, 10.0);
        ui.pointer_up(10.0, 10.0);
    }
    assert!(ui.needs_frame());
    ui.frame(&Mono);
    let c = ui.find("#counter").unwrap();
    assert_eq!(c, before, "the node survives re-renders");
    assert_eq!(ui.text(c), "Clicks: 3 (6)");
    // released outside: no click
    ui.pointer_down(10.0, 10.0);
    ui.pointer_up(500.0, 500.0);
    ui.frame(&Mono);
    assert_eq!(ui.text(c), "Clicks: 3 (6)");
}

#[test]
fn hover_and_active_states_restyle() {
    let mut ui = counter_ui();
    ui.frame(&Mono);
    let r = Rect { x: 0.0, y: 0.0, w: 100.0, h: 40.0 };
    ui.pointer_move(5.0, 5.0);
    assert_eq!(quad_at(ui.frame(&Mono), r), Some(rgb(0, 255, 0)), ":hover");
    ui.pointer_down(5.0, 5.0);
    assert_eq!(quad_at(ui.frame(&Mono), r), Some(rgb(0, 0, 255)), ":active");
    ui.pointer_up(5.0, 5.0);
    ui.pointer_move(300.0, 300.0);
    assert_eq!(quad_at(ui.frame(&Mono), r), Some(rgb(255, 0, 0)), "back to normal");
}

// ------------------------------------------------------------------ runes

#[test]
fn derived_recomputes_only_when_inputs_change() {
    let owner = reactive::Owner::new();
    let (a, b, d, runs) = owner.scope(|| {
        let a = State::new(1);
        let b = State::new(10);
        let runs = Rc::new(Cell::new(0));
        let r = runs.clone();
        let d = Derived::new(move || {
            r.set(r.get() + 1);
            a.get() * 2
        });
        (a, b, d, runs)
    });
    assert_eq!(d.get(), 2);
    assert_eq!(d.get(), 2);
    assert_eq!(runs.get(), 1, "cached");
    b.set(11);
    assert_eq!(d.get(), 2);
    assert_eq!(runs.get(), 1, "unrelated state");
    a.set(5);
    assert_eq!(d.get(), 10);
    assert_eq!(runs.get(), 2);
    owner.dispose();
}

#[test]
fn effects_run_after_flush_with_cleanup() {
    let owner = reactive::Owner::new();
    let log = Rc::new(std::cell::RefCell::new(vec![]));
    let s = owner.scope(|| {
        let s = State::new(0);
        let l = log.clone();
        effect(move || {
            let v = s.get();
            l.borrow_mut().push(format!("run {v}"));
            let l2 = l.clone();
            Some(Box::new(move || l2.borrow_mut().push(format!("cleanup {v}"))))
        });
        s
    });
    assert!(log.borrow().is_empty(), "effects wait for flush");
    reactive::flush();
    s.set(1);
    reactive::flush();
    reactive::flush();
    owner.dispose();
    assert_eq!(*log.borrow(), ["run 0", "cleanup 0", "run 1", "cleanup 1"]);
}

// ------------------------------------------------------------------ lists, props, lifecycle

#[derive(Clone, PartialEq)]
struct RowProps {
    id: u32,
    label: String,
}

struct Row {
    props: State<RowProps>,
    _local: State<u32>,
}

thread_local! {
    static ROW_RENDERS: Cell<u32> = const { Cell::new(0) };
}

impl Component for Row {
    type Props = RowProps;
    const PATH: &'static str = "tests::ui::Row";
    fn create(props: State<RowProps>) -> Self {
        Row { props, _local: State::new(0) }
    }
    fn render(&self) -> El {
        ROW_RENDERS.with(|c| c.set(c.get() + 1));
        let p = self.props.get();
        div().class("row").attr("data-id", p.id.to_string()).child(El::text(p.label))
    }
}

/// `{#each items as item (item.id)}<Row …/>{/each}`
struct List {
    items: State<Vec<(u32, String)>>,
}

thread_local! {
    static LIST_ITEMS: Cell<Option<State<Vec<(u32, String)>>>> = const { Cell::new(None) };
}

impl Component for List {
    type Props = ();
    const PATH: &'static str = "tests::ui::List";
    fn create(_: State<()>) -> Self {
        let items = State::new(vec![(1, "a".to_string()), (2, "b".to_string()), (3, "c".to_string())]);
        LIST_ITEMS.with(|c| c.set(Some(items)));
        List { items }
    }
    fn render(&self) -> El {
        div().id("list").children(self.items.get().into_iter().map(|(id, label)| El::component::<Row>(RowProps { id, label }).key(id)))
    }
}

#[test]
fn keyed_lists_keep_nodes_and_free_removed_state() {
    let mut ui = Ui::new(El::component::<List>(()));
    ui.set_viewport(400.0, 400.0);
    ui.frame(&Mono);
    let items = LIST_ITEMS.with(|c| c.get()).unwrap();
    let node_of = |ui: &Ui, id: u32| ui.find(&format!(r#".row[data-id="{id}"]"#)).unwrap();
    let n3 = node_of(&ui, 3);
    let live = reactive::live_values();
    let renders = ROW_RENDERS.with(|c| c.get());

    // reorder: same nodes, no re-render of unchanged rows
    items.update(|v| v.reverse());
    ui.frame(&Mono);
    assert_eq!(node_of(&ui, 3), n3);
    assert_eq!(ROW_RENDERS.with(|c| c.get()), renders, "props unchanged → no re-render");
    assert_eq!(ui.query(".row").unwrap().iter().map(|&n| ui.text(n)).collect::<Vec<_>>(), ["c", "b", "a"]);

    // changed props re-render that row only
    items.update(|v| v[0].1 = "C".into());
    ui.frame(&Mono);
    assert_eq!(ROW_RENDERS.with(|c| c.get()), renders + 1);
    assert_eq!(ui.text(node_of(&ui, 3)), "C");

    // removing a row frees its state
    items.update(|v| v.retain(|(id, _)| *id != 2));
    ui.frame(&Mono);
    assert!(ui.query(r#".row[data-id="2"]"#).unwrap().is_empty());
    assert!(reactive::live_values() < live, "removed component's state freed");
}

// ------------------------------------------------------------------ layout, styles, events

/// Renders whatever `STATIC_BODY` holds (one-off layouts for tests).
struct Static;
impl Component for Static {
    type Props = ();
    const PATH: &'static str = "tests::ui::Static";
    fn create(_: State<()>) -> Self {
        Static
    }
    fn render(&self) -> El {
        STATIC_BODY.with(|b| (b.get().unwrap())())
    }
}

thread_local! {
    static STATIC_BODY: Cell<Option<fn() -> El>> = const { Cell::new(None) };
}

fn static_ui(body: fn() -> El, css: &str) -> Ui {
    STATIC_BODY.with(|b| b.set(Some(body)));
    let mut ui = Ui::new(El::component::<Static>(()));
    ui.set_viewport(800.0, 600.0);
    let errs = ui.add_stylesheet(Origin::Theme, "t.css", css);
    assert!(errs.is_empty(), "{errs:?}");
    ui
}

#[test]
fn flex_layout() {
    let mut ui = static_ui(
        || div().id("bar").children([div().class("a"), div().class("b"), div().class("c")]),
        "#bar { display: flex; gap: 10px; padding: 5px; height: 50px; }
         .a { width: 100px; } .b { flex-grow: 1; } .c { width: 2rem; }",
    );
    ui.frame(&Mono);
    let r = |s: &str| ui.rect(ui.find(s).unwrap()).unwrap();
    assert_eq!(r("#bar"), Rect { x: 0.0, y: 0.0, w: 800.0, h: 50.0 });
    assert_eq!(r(".a"), Rect { x: 5.0, y: 5.0, w: 100.0, h: 40.0 });
    assert_eq!(r(".c").w, 32.0, "rem = 16px");
    assert_eq!(r(".b"), Rect { x: 115.0, y: 5.0, w: 800.0 - 10.0 - 100.0 - 32.0 - 20.0, h: 40.0 });
}

#[test]
fn text_is_measured_by_the_backend() {
    let mut ui = static_ui(|| div().id("t").child(El::text("hello")), "#t { font-size: 20px; width: 400px; }");
    ui.frame(&Mono);
    let t = ui.find("#t").unwrap();
    assert_eq!(ui.rect(t).unwrap().h, 24.0, "1.2 line height");
    // in a block container a text run fills the line; its height is measured
    let ops = ui.paint_list();
    assert!(ops.iter().any(|o| matches!(o, PaintOp::Text { rect, font, .. } if rect.w == 400.0 && rect.h == 24.0 && font.size == 20.0)));
    // in a flex row it shrinks to the measured width (5 chars × 10px)
    let mut ui = static_ui(|| div().id("t").child(El::text("hello")), "#t { display: flex; font-size: 20px; }");
    ui.frame(&Mono);
    assert!(ui.paint_list().iter().any(|o| matches!(o, PaintOp::Text { rect, .. } if rect.w == 50.0 && rect.h == 24.0)));
}

#[test]
fn inline_style_beats_stylesheets() {
    let mut ui = static_ui(|| div().id("x").style("background-color: #00ff00; width: 10px; height: 10px"), "#x { background-color: #ff0000 !important; }");
    let r = Rect { x: 0.0, y: 0.0, w: 10.0, h: 10.0 };
    assert_eq!(quad_at(ui.frame(&Mono), r), Some(rgb(0, 255, 0)));
}

#[test]
fn hidden_elements_are_not_painted_or_hit() {
    let mut ui = static_ui(
        || div().children([div().id("gone").class("box"), div().id("ghost").class("box")]),
        ".box { width: 10px; height: 10px; background-color: #ff0000; } #gone { display: none; } #ghost { visibility: hidden; }",
    );
    let ops = ui.frame(&Mono).to_vec();
    assert!(ops.iter().all(|o| !matches!(o, PaintOp::Quad { .. })));
    // `visibility: hidden` keeps its space (`display: none` doesn't)
    assert_eq!(ui.rect(ui.find("#ghost").unwrap()).unwrap().y, 0.0);
}

#[test]
fn borders_radius_shadow_opacity_clip() {
    let mut ui = static_ui(
        || div().id("b").child(div().id("inner")),
        "#b { width: 50px; height: 50px; border: 2px solid #112233; border-radius: 8px;
              box-shadow: 0 4px 8px #00000080; opacity: 0.5; overflow: hidden; }
         #inner { width: 10px; height: 10px; background-color: #ffffff; }",
    );
    let ops = ui.frame(&Mono).to_vec();
    let kinds: Vec<&str> = ops
        .iter()
        .map(|o| match o {
            PaintOp::PushOpacity(_) => "opacity",
            PaintOp::Shadow { .. } => "shadow",
            PaintOp::Quad { .. } => "quad",
            PaintOp::PushClip { .. } => "clip",
            PaintOp::PopClip => "/clip",
            PaintOp::PopOpacity => "/opacity",
            PaintOp::Text { .. } => "text",
            PaintOp::Image { .. } => "img",
            PaintOp::Svg { .. } => "svg",
        })
        .collect();
    assert_eq!(kinds, ["opacity", "shadow", "quad", "clip", "quad", "/clip", "/opacity"]);
    let PaintOp::Quad { border_widths, border_colors, radii, .. } = &ops[2] else { panic!() };
    assert_eq!((*border_widths, border_colors[0], *radii), ([2.0; 4], rgb(0x11, 0x22, 0x33), [8.0; 4]));
    // the inner box sits inside the border
    assert_eq!(ui.rect(ui.find("#inner").unwrap()).unwrap(), Rect { x: 2.0, y: 2.0, w: 10.0, h: 10.0 });
}

thread_local! {
    static LOG: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(vec![]) };
}

fn log(s: &str) {
    LOG.with(|l| l.borrow_mut().push(s.into()));
}

#[test]
fn events_bubble_stop_and_focus() {
    let mut ui = static_ui(
        || {
            div()
                .id("outer")
                .onclick(|_| log("outer"))
                .onkeydown(|e| log(&format!("key {}", e.key.as_deref().unwrap_or(""))))
                .child(div().id("inner").onclick(|_| log("inner")).child(div().id("stop").onclick(|e| {
                    log("stop");
                    e.stop();
                })))
        },
        "#outer { width: 300px; height: 300px; } #inner { width: 200px; height: 200px; } #stop { width: 50px; height: 50px; }",
    );
    ui.frame(&Mono);
    ui.pointer_down(100.0, 100.0);
    ui.pointer_up(100.0, 100.0);
    ui.pointer_down(10.0, 10.0);
    ui.pointer_up(10.0, 10.0);
    // clicking inside #outer focused it (it handles keys)
    ui.key_down("k", Modifiers { platform: true, ..Default::default() });
    assert_eq!(LOG.with(|l| l.borrow().clone()), ["inner", "outer", "stop", "key k"]);
    ui.frame(&Mono);
    assert_eq!(ui.query("#outer:focus").unwrap().len(), 1);
}

#[test]
fn shortcut_matching() {
    let mut e_mods = Modifiers::default();
    e_mods.platform = true;
    let mut ui = static_ui(
        || {
            div().id("k").attr("tabindex", "0").onkeydown(|e| {
                if e.is("cmd-c") {
                    log("copy");
                }
                if e.is("escape") {
                    log("close");
                }
            })
        },
        "#k { width: 10px; height: 10px; }",
    );
    ui.frame(&Mono);
    LOG.with(|l| l.borrow_mut().clear());
    ui.pointer_down(1.0, 1.0);
    ui.pointer_up(1.0, 1.0);
    ui.key_down("c", e_mods);
    ui.key_down("C", Modifiers::default());
    ui.key_down("Escape", Modifiers::default());
    assert_eq!(LOG.with(|l| l.borrow().clone()), ["copy", "close"]);
}

#[test]
fn unmounting_frees_all_state() {
    let before = reactive::live_values();
    {
        let mut ui = counter_ui();
        ui.frame(&Mono);
        assert!(reactive::live_values() > before);
    }
    assert_eq!(reactive::live_values(), before);
}

