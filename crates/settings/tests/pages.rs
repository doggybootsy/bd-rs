//! The settings, headless, on a BetterDiscord folder of their own.

use bd_settings::{BASE_CSS, BackendRef, FileBackend, InDiscord, Placement, SECTION_HEIGHT, Settings};
use bd_ui::State;
use bd_ui::{El, Font, Modifiers, TextMeasure, Ui};
use std::path::{Path, PathBuf};
use std::rc::Rc;

struct Mono;
impl TextMeasure for Mono {
	fn measure(&self, text: &str, font: &Font, _: Option<f32>) -> (f32, f32) {
		(text.chars().count() as f32 * font.size * 0.5, font.line_height)
	}
}

fn folder(name: &str) -> PathBuf {
	let d = std::env::temp_dir().join(format!("bd-settings-ui-{}-{name}", std::process::id()));
	let _ = std::fs::remove_dir_all(&d);
	std::fs::create_dir_all(d.join("themes")).unwrap();
	std::fs::write(
		d.join("themes/night.theme.css"),
		"/**\n * @name Night\n * @version 1.2\n * @author Someone\n * @description Dark.\n */\n.x { color: red; }\n",
	)
	.unwrap();
	d
}

fn open(dir: &Path, w: f32, h: f32) -> Ui {
	let backend = BackendRef(Rc::new(FileBackend { dir: dir.to_path_buf() }));
	let mut ui = Ui::new(El::component::<Settings>(Settings::props().backend(backend).build()));
	ui.add_stylesheet(bd_css::Origin::Base, "settings.css", BASE_CSS);
	ui.set_viewport(w, h);
	settle(&mut ui);
	ui
}

fn settle(ui: &mut Ui) {
	for _ in 0..3 {
		ui.update();
		ui.frame(&Mono);
	}
}

fn click(ui: &mut Ui, sel: &str, n: usize) {
	let id = ui.query(sel).unwrap()[n];
	let r = ui.rect(id).unwrap();
	let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
	ui.pointer_down(x, y);
	ui.pointer_up(x, y);
	settle(ui);
}

fn page(ui: &mut Ui, name: &str) {
	let navs = ui.query(".nav").unwrap();
	let i = navs.iter().position(|&n| ui.text(n) == name).unwrap_or_else(|| panic!("no page {name}"));
	click(ui, ".nav", i);
}

#[test]
fn switching_a_theme_saves_it() {
	let d = folder("theme");
	let mut ui = open(&d, 900.0, 640.0);
	page(&mut ui, "Themes");
	let cards = ui.query(".card").unwrap();
	assert_eq!(cards.len(), 1);
	assert!(ui.text(cards[0]).contains("Night"));
	assert!(ui.text(cards[0]).contains("v1.2 by Someone"));
	click(&mut ui, ".card .switch", 0);
	let cfg = std::fs::read_to_string(d.join("themes/themes.json")).unwrap();
	assert!(cfg.contains("night.theme.css"), "{cfg}");
	assert_eq!(ui.query(".card .switch.on").unwrap().len(), 1);
	// and off again
	click(&mut ui, ".card .switch", 0);
	assert_eq!(ui.query(".card .switch.on").unwrap().len(), 0);
}

#[test]
fn general_toggles_are_saved() {
	let d = folder("general");
	let mut ui = open(&d, 900.0, 640.0);
	// Custom CSS on, developer mode off by default
	assert_eq!(ui.query(".switch.on").unwrap().len(), 1);
	assert!(ui.query(".mono").unwrap().is_empty());
	click(&mut ui, ".switch", 0);
	click(&mut ui, ".switch", 1);
	let g = betterdiscord::settings::load(&d);
	assert!(!g.custom_css && g.developer_mode);
	// developer mode shows the folder
	assert!(ui.text(ui.query(".mono").unwrap()[0]).contains("bd-settings-ui"));
	// and Custom CSS says it's off
	page(&mut ui, "Custom CSS");
	assert_eq!(ui.query(".note").unwrap().len(), 1);
}

#[test]
fn custom_css_is_saved_and_checked_as_typed() {
	let d = folder("css");
	let mut ui = open(&d, 900.0, 640.0);
	page(&mut ui, "Custom CSS");
	let editor = ui.query(".editor").unwrap()[0];
	ui.focus(Some(editor));
	ui.text_input(".a { color: red; }");
	settle(&mut ui);
	assert_eq!(std::fs::read_to_string(d.join("custom.css")).unwrap(), ".a { color: red; }");
	assert!(ui.query(".err").unwrap().is_empty());
	ui.key_down("Enter", Modifiers::default());
	ui.text_input(".b { color: ; }");
	settle(&mut ui);
	assert!(std::fs::read_to_string(d.join("custom.css")).unwrap().contains(".b"));
	assert!(!ui.query(".err").unwrap().is_empty(), "an error is shown");
}

#[test]
fn plugins_say_when_they_dont_run() {
	let d = folder("plugins");
	let mut ui = open(&d, 900.0, 640.0);
	page(&mut ui, "Plugins");
	let e = ui.query(".empty").unwrap();
	assert!(ui.text(e[0]).contains("don't run on preview"));
}

#[test]
fn phones_get_tabs_on_top() {
	let d = folder("narrow");
	let ui = open(&d, 390.0, 800.0);
	let side = ui.rect(ui.query(".sidebar").unwrap()[0]).unwrap();
	let content = ui.rect(ui.query(".content").unwrap()[0]).unwrap();
	assert!(side.w > 300.0, "tabs span the width: {side:?}");
	assert!(content.y >= side.y + side.h - 1.0, "pages under the tabs: {side:?} {content:?}");
	let wide = open(&d, 900.0, 640.0);
	let side = wide.rect(wide.query(".sidebar").unwrap()[0]).unwrap();
	assert!(side.w < 260.0 && side.h > 500.0, "a sidebar on wide screens: {side:?}");
}

/// Inside Discord: the section sits in the sidebar's room, a row opens its
/// page over Discord's, and nothing else of the window is BD's.
#[test]
fn in_discord_rows_open_pages() {
	let d = folder("discord");
	let backend = BackendRef(Rc::new(FileBackend { dir: d.clone() }));
	let place = State::new(Placement {
		sidebar: Some([53.0, 169.0, 236.0, 591.0]),
		// (the room at the top of the list, not scrolled)
		section_top: 12.0,
		page: Some([294.0, 90.0, 945.0, 670.0]),
	});
	let open = State::new(false);
	let mut ui = Ui::new(El::component::<InDiscord>(InDiscord::props().backend(backend).place(place).open(open).build()));
	ui.add_stylesheet(bd_css::Origin::Base, "settings.css", BASE_CSS);
	ui.set_viewport(1280.0, 801.0);
	settle(&mut ui);
	let rows = ui.query(".row").unwrap();
	assert_eq!(rows.len(), 4);
	let first = ui.rect(rows[0]).unwrap();
	let last = ui.rect(rows[3]).unwrap();
	assert!(first.x >= 53.0 && first.y >= 169.0 + 12.0, "{first:?}");
	assert!(last.y + last.h <= 169.0 + 12.0 + SECTION_HEIGHT, "the rows fit the room: {last:?}");
	// nothing covers Discord's page until a row is picked
	assert!(ui.query(".page").unwrap().is_empty());
	click(&mut ui, ".row", 2);
	assert!(open.get());
	let p = ui.rect(ui.query(".page").unwrap()[0]).unwrap();
	assert_eq!((p.x, p.y, p.w, p.h), (294.0, 90.0, 945.0, 670.0));
	assert_eq!(ui.query(".row.active").unwrap().len(), 1);
	assert!(!ui.query(".card").unwrap().is_empty(), "the Themes page");
	// the window's root paints nothing of its own
	let ops = ui.frame(&Mono).to_vec();
	let outside = ops.iter().any(|op| match op {
		bd_ui::PaintOp::Quad { rect, .. } => rect.w >= 1280.0 && rect.h >= 801.0,
		_ => false,
	});
	assert!(!outside, "no window-sized box");
	// the section's text in its own colours (the variables reach it)
	let heading = ops.iter().find_map(|op| match op {
		bd_ui::PaintOp::Text { text, color, .. } if text == "BetterDiscord" => Some(*color),
		_ => None,
	});
	let c = heading.expect("the heading is drawn");
	assert!(c.r > 0.5 && c.g > 0.5 && c.b > 0.5, "muted grey, not black: {c:?}");
}
