//! Compiled `.svelte` components behave like their source says.

use bd_ui::{El, Font, Modifiers, TextMeasure, Ui};
use ui_build_tests::ui::{Counter, Picker, picker::Item};

struct Mono;
impl TextMeasure for Mono {
    fn measure(&self, text: &str, font: &Font, _: Option<f32>) -> (f32, f32) {
        (text.chars().count() as f32 * font.size * 0.5, font.line_height)
    }
}

fn mount(root: El) -> Ui {
    let mut ui = Ui::new(root);
    ui.set_viewport(600.0, 800.0);
    ui.frame(&Mono);
    ui
}

fn click(ui: &mut Ui, selector: &str) {
    let id = ui.query(selector).unwrap().into_iter().next().unwrap_or_else(|| panic!("nothing matches {selector}"));
    click_node(ui, id);
}

fn click_node(ui: &mut Ui, id: bd_ui::NodeId) {
    let r = ui.rect(id).unwrap();
    let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    ui.pointer_down(x, y);
    ui.pointer_up(x, y);
    ui.frame(&Mono);
}

fn text(ui: &Ui, selector: &str) -> String {
    ui.text(ui.find(selector).unwrap_or_else(|| panic!("no single {selector}")))
}

#[test]
fn counter_state_derived_effect_props() {
    let mut ui = mount(El::component::<Counter>(Counter::props().start(5).label("Clicks").build()));
    assert_eq!(text(&ui, ".label"), "Clicks: 5 (x2 = 10)");
    // default prop: step = 1
    assert_eq!(text(&ui, ".inc"), "+1");
    assert_eq!(text(&ui, ".log"), "1 effects");
    click(&mut ui, ".inc");
    click(&mut ui, ".inc");
    assert_eq!(text(&ui, ".label"), "Clicks: 7 (x2 = 14)");
    assert_eq!(text(&ui, ".log"), "3 effects", "the effect re-ran per change");
    // a plain local closure (`let reset = || count = 0`) used from markup
    click(&mut ui, ".reset");
    assert_eq!(text(&ui, ".label"), "Clicks: 0 (x2 = 0)");
}

#[test]
fn counter_classes_and_scoped_css() {
    let ui = mount(El::component::<Counter>(Counter::props().start(0).step(3).build()));
    // root gets the component's classes (crate::ui::Counter)
    assert!(ui.find("div.counter.ui.ui-build-tests").is_some());
    // scoped style applied: .counter is a flex column
    let c = ui.find(".counter").unwrap();
    let s = ui.computed(c).unwrap();
    assert_eq!(format!("{:?}", s.get(bd_css::PropertyId::Display)), "Some(Keyword(\"flex\"))");
    assert_eq!(text(&ui, ".label"), "Count: 0 (x2 = 0)", "Option prop defaults to None");
    assert_eq!(text(&ui, ".inc"), "+3");
}

fn items() -> Vec<Item> {
    ["apple", "banana", "cherry", "blueberry"].iter().enumerate().map(|(i, n)| Item { id: 10 + i as u64, name: n.to_string() }).collect()
}

#[test]
fn picker_each_if_snippets_callbacks_bind() {
    let mut ui = mount(El::component::<Picker>(Picker::props().items(items()).build()));
    // children snippet rendered inside Panel
    assert_eq!(text(&ui, ".panel-title"), "Pick one");
    assert!(ui.find(".panel-body").is_some());
    assert!(ui.find(".empty").is_none());
    // {#each} rows with index + {@const} + nested {#if}
    let rows = ui.query(".row").unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(ui.text(rows[1]), "1: banana");
    assert_eq!(ui.query(".odd").unwrap().len(), 2);
    assert!(ui.find(".status").is_none());

    // callback prop from a child, closure capturing the each item
    click_node(&mut ui, rows[1]);
    let sel = ui.query(".row.selected").unwrap();
    assert_eq!(sel.len(), 1);
    assert_eq!(text(&ui, ".status"), "selected #11");

    // bind:value → $derived filter → {#each} re-renders (keyed)
    let f = ui.find(".filter").unwrap();
    ui.focus(Some(f));
    ui.text_input("berry");
    ui.frame(&Mono);
    let rows = ui.query(".row").unwrap();
    assert_eq!(rows.iter().map(|r| ui.text(*r)).collect::<Vec<_>>(), ["0: blueberry"]);
    // {:else}
    ui.key_down("backspace", Modifiers::default());
    ui.text_input("zzz");
    ui.frame(&Mono);
    assert!(ui.query(".row").unwrap().is_empty());
    assert_eq!(text(&ui, ".none"), "No matches for \"berrzzz\"");
}
