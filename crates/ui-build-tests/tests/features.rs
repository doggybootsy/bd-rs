//! $bindable, ..rest / {...rest}, attributes and events on components,
//! {#snippet}, {#key}, {#await}, implicit format captures, .svelte.rs runes.

use bd_ui::{El, Font, TextMeasure, Ui};
use ui_build_tests::ui::extra::Showcase;

struct Mono;
impl TextMeasure for Mono {
    fn measure(&self, text: &str, font: &Font, _: Option<f32>) -> (f32, f32) {
        (text.chars().count() as f32 * font.size * 0.5, font.line_height)
    }
}

fn mount() -> Ui {
    let mut ui = Ui::new(El::component::<Showcase>(Showcase::props().build()));
    ui.set_viewport(800.0, 1200.0);
    ui.frame(&Mono);
    ui
}

fn click(ui: &mut Ui, selector: &str) {
    let id = ui.query(selector).unwrap().into_iter().next().unwrap_or_else(|| panic!("nothing matches {selector}"));
    let r = ui.rect(id).unwrap();
    let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    ui.pointer_down(x, y);
    ui.pointer_up(x, y);
    ui.frame(&Mono);
}

fn texts(ui: &Ui, selector: &str) -> Vec<String> {
    ui.query(selector).unwrap().into_iter().map(|n| ui.text(n)).collect()
}

#[test]
fn bindable_two_way_and_fallback() {
    let mut ui = mount();
    // bound: child shows the parent's value; implicit `{value}` capture in format!
    assert_eq!(texts(&ui, ".echo"), ["Ada (3 chars)", "unbound (7 chars)"]);
    // typing in the child's input writes the parent's state
    let input = ui.query(".field-input").unwrap()[0];
    ui.focus(Some(input));
    ui.key_down("end", Default::default());
    ui.text_input("!");
    ui.frame(&Mono);
    assert_eq!(texts(&ui, ".name"), ["hello Ada!"]);
    assert_eq!(texts(&ui, ".echo")[0], "Ada! (4 chars)");
    // unbound instance keeps its own state
    let free = ui.query(".field-input").unwrap()[1];
    ui.focus(Some(free));
    ui.key_down("end", Default::default());
    ui.text_input("?");
    ui.frame(&Mono);
    assert_eq!(texts(&ui, ".echo")[1], "unbound? (8 chars)");
    assert_eq!(texts(&ui, ".name"), ["hello Ada!"]);
}

#[test]
fn rest_spread_and_root_attributes() {
    let ui = mount();
    // {...rest} on the input: class + undeclared attribute from the parent
    let named = ui.find(".field-input.named").expect("class forwarded through ..rest");
    assert!(ui.find(".field-input[placeholder=\"type\"]").is_some());
    assert_eq!(ui.query(".named").unwrap(), [named]);
    // class/style/onclick through the Button's ..rest onto its root
    let btn = ui.find(".btn.primary").expect("class forwarded through ..rest");
    let s = ui.computed(btn).unwrap();
    assert!(format!("{:?}", s.get(bd_css::PropertyId::PaddingTop)).contains('4'), "inline style applied");
}

#[test]
fn forwarded_dom_event_and_store_runes() {
    let mut ui = mount();
    assert_eq!(texts(&ui, ".clicks"), ["0 clicks"]);
    click(&mut ui, ".btn");
    click(&mut ui, ".btn");
    assert_eq!(texts(&ui, ".clicks"), ["2 clicks"]);
}

#[test]
fn snippets_as_props_and_children() {
    let ui = mount();
    assert_eq!(texts(&ui, ".cell"), ["#1", "#2", "#3"]);
    assert_eq!(texts(&ui, ".no-rows"), ["no rows"], "snippet declared inside the component's tags");
}

#[test]
fn key_recreates_content() {
    let mut ui = mount();
    click(&mut ui, ".ticker");
    click(&mut ui, ".ticker");
    assert_eq!(texts(&ui, ".ticker"), ["ticks 2"]);
    click(&mut ui, ".regen");
    assert_eq!(texts(&ui, ".ticker"), ["ticks 0"], "new instance after the key changed");
}

#[test]
fn await_then_catch() {
    let mut ui = mount();
    // the future is ready on its first poll; one more update shows it
    ui.frame(&Mono);
    assert_eq!(texts(&ui, ".loaded"), ["value 42"]);
    assert!(texts(&ui, ".loading").is_empty());
    click(&mut ui, ".toggle-fail");
    ui.frame(&Mono);
    assert_eq!(texts(&ui, ".failed"), ["error nope"]);
    assert!(texts(&ui, ".loaded").is_empty());
}
