//! The settings in a window of their own, on the desktop BetterDiscord
//! folder (or the one given): `cargo run -p settings --example preview [DIR]`.
//! What's changed here is saved there, as BetterDiscord would.

use bd_settings::{BASE_CSS, BackendRef, FileBackend, Settings};
use bd_ui::El;
use std::path::PathBuf;
use std::rc::Rc;

fn main() {
	let dir = std::env::args()
		.nth(1)
		.map(PathBuf::from)
		.or_else(|| Some(devtools_protocol::default_discovery_path()?.parent()?.to_path_buf()))
		.expect("no BetterDiscord folder");
	let opts = bd_ui_gpui::Options {
		title: "BetterDiscord Settings".into(),
		width: 900.0,
		height: 640.0,
		icon_png: None,
		icon_png_dark: None,
		custom_titlebar: false,
		stylesheets: vec![("settings.css".into(), BASE_CSS.into())],
	};
	bd_ui_gpui::run(opts, move || {
		let backend = BackendRef(Rc::new(FileBackend { dir }));
		El::component::<Settings>(Settings::props().backend(backend).build())
	});
}
