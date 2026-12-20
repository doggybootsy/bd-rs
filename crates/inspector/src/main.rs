//! BetterDiscord inspector: a bd_ui app (`ui/*.svelte`) on the standalone
//! gpui-pre backend, laid out like Chrome DevTools. The previous egui UI:
//! `--features egui --bin bd-inspector-egui`.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod android;
mod phoenix_settings;
mod client;
mod session;
#[cfg(test)]
mod tests;
mod wake;

mod ui {
	bd_ui::include_ui!();
}

use bd_ui::El;
use std::path::PathBuf;

/// App-wide look: Chrome DevTools' dark palette as variables (lowest origin,
/// so themes and live edits override it).
const THEME: &str = r#"
.app {
	--bg: #202124;
	--toolbar: #292a2d;
	--field: #202124;
	--border: #494c50;
	--border-soft: #34373a;
	--text: #e8eaed;
	--muted: #9aa0a6;
	--icon: #9aa0a6;
	--hover: #35363a;
	--active: #45474b;
	--row-hover: #2c3237;
	--selected: #073655;
	--accent: #8ab4f8;
	--accent-bg: #1f3352;
	--link: #8ab4f8;
	--ok: #81c995;
	--warn: #fdd663;
	--warn-bg: #413c26;
	--warn-border: #665500;
	--err: #f28b82;
	--err-bg: #4e3534;
	--err-border: #5c3636;
	--tag: #5db0d7;
	--attr: #9bbbdc;
	--value: #f29766;
	--punct: #a8acb0;
	--box-outer: #2a2c30;
	--box-content: #2f4a5c;
	--box-border: #5db0d7;
	background-color: var(--bg);
	color: var(--text);
	font-family: system-ui;
	font-size: 12px;
	scrollbar-color: rgba(154, 160, 166, 0.45) transparent;
}
"#;

/// Running from `BetterDiscord Inspector.app` (macOS draws the bundle's
/// `.icon` itself, with its light/dark/tinted appearances).
fn in_app_bundle() -> bool {
	cfg!(target_os = "macos")
		&& std::env::current_exe().ok().and_then(|p| p.canonicalize().ok()).is_some_and(|p| {
			p.parent().is_some_and(|d| d.ends_with("Contents/MacOS")) && p.ancestors().any(|a| a.extension().is_some_and(|e| e == "app"))
		})
}

const APP_ICON_DEFAULT: &[u8] = include_bytes!("../assets/icon.png");
const APP_ICON_DARK: &[u8] = include_bytes!("../assets/icon-dark.png");

fn main() {
	#[cfg(windows)]
	if std::env::args().nth(1).as_deref() == Some("--phoenix-settings") {
		return phoenix_settings::run();
	}
	let discovery = std::env::args()
		.nth(1)
		.map(PathBuf::from)
		.or_else(devtools_protocol::default_discovery_path)
		.expect("cannot determine discovery file path");

	// (BetterDiscord on an Android device: reached over adb)
	android::start(discovery.with_file_name(session::Target::Android.file()));

	bd_ui_gpui::run(inspector_options(), move || inspector_root(discovery));
}

fn inspector_root(discovery: PathBuf) -> El {
	El::component::<ui::App>(ui::App::props().discovery(discovery).build())
}

fn inspector_options() -> bd_ui_gpui::Options {
	let in_app_bundled = in_app_bundle();

	bd_ui_gpui::Options {
		title: "BetterDiscord Inspector".into(),
		width: 1200.0,
		height: 760.0,
		// rendered from assets/BetterDiscordInspector.icon on the macOS icon grid (see readme)
		icon_png: (!in_app_bundled).then_some(APP_ICON_DEFAULT),
		icon_png_dark: (!in_app_bundled).then_some(APP_ICON_DARK),
		// the tab strip is the title bar (macOS keeps its traffic lights)
		custom_titlebar: true,
		stylesheets: vec![("theme.css".into(), THEME.into())],
	}
}
