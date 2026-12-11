//! What the pages show and change, and the platform behind it.

use bd_ui::State;
use betterdiscord::settings::General;
use devtools_protocol::{AddonsList, PluginEntry};
use std::path::PathBuf;
use std::rc::Rc;

/// One thing BD blocks or limits (General page; read-only).
#[derive(Clone, Debug, PartialEq)]
pub struct Blocked {
	pub what: String,
	pub how: String,
	/// in effect in this install
	pub active: bool,
}

/// What a platform gives the settings.
pub trait Backend {
	/// "macOS", "iOS", "Android", …
	fn platform(&self) -> &'static str;
	/// The BetterDiscord folder (`settings.json`, `custom.css`, `themes/`).
	fn folder(&self) -> Option<PathBuf>;
	/// Themes and plugins, each with whether it's on.
	fn addons(&self) -> AddonsList;
	fn set_theme(&self, file: &str, on: bool) -> Result<(), String>;
	/// None: plugins don't run here yet (the page says so).
	fn plugins_supported(&self) -> bool {
		true
	}
	fn set_plugin(&self, id: &str, on: bool) -> Result<(), String>;
	fn custom_css(&self) -> String;
	/// Save and apply `css`; its errors (`line:col: message`).
	fn set_custom_css(&self, css: &str) -> Vec<String>;
	/// The general settings were saved: apply them (e.g. sheets again).
	fn general_changed(&self, g: &General);
	fn blocking(&self) -> Vec<Blocked>;
}

/// A backend as a prop (compares by identity).
#[derive(Clone)]
pub struct BackendRef(pub Rc<dyn Backend>);

impl PartialEq for BackendRef {
	fn eq(&self, o: &Self) -> bool {
		Rc::ptr_eq(&self.0, &o.0)
	}
}

impl std::fmt::Debug for BackendRef {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(f, "Backend({})", self.0.platform())
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
	General,
	Plugins,
	Themes,
	CustomCss,
}

pub const PAGES: [(Page, &str); 4] = [
	(Page::General, "General"),
	(Page::Plugins, "Plugins"),
	(Page::Themes, "Themes"),
	(Page::CustomCss, "Custom CSS"),
];

/// The pages' state (shared through context).
#[derive(Clone)]
pub struct Store {
	backend: BackendRef,
	pub page: State<Page>,
	pub general: State<General>,
	pub addons: State<AddonsList>,
	pub css: State<String>,
	pub css_errors: State<Vec<String>>,
	/// the last action that failed, shown at the top
	pub error: State<Option<String>>,
}

impl PartialEq for Store {
	fn eq(&self, o: &Self) -> bool {
		self.backend == o.backend && self.page == o.page
	}
}

impl Store {
	/// (inside a component: states belong to it)
	pub fn new(backend: BackendRef) -> Store {
		let b = &backend.0;
		let general = b.folder().map(|d| betterdiscord::settings::load(&d)).unwrap_or_default();
		let css = b.custom_css();
		Store {
			page: State::new(Page::General),
			general: State::new(general),
			addons: State::new(b.addons()),
			css: State::new(css),
			css_errors: State::new(vec![]),
			error: State::new(None),
			backend,
		}
	}

	pub fn platform(&self) -> &'static str {
		self.backend.0.platform()
	}

	pub fn folder(&self) -> String {
		self.backend.0.folder().map(|d| d.display().to_string()).unwrap_or_default()
	}

	pub fn plugins_supported(&self) -> bool {
		self.backend.0.plugins_supported()
	}

	pub fn blocking(&self) -> Vec<Blocked> {
		self.backend.0.blocking()
	}

	fn result(&self, r: Result<(), String>) {
		self.error.set(r.err());
	}

	/// Read everything again (files changed outside the settings).
	pub fn refresh(&self) {
		self.addons.set(self.backend.0.addons());
		if let Some(d) = self.backend.0.folder() {
			self.general.set(betterdiscord::settings::load(&d));
		}
	}

	pub fn update_general(&self, f: impl FnOnce(&mut General)) {
		let mut g = self.general.get();
		f(&mut g);
		let Some(dir) = self.backend.0.folder() else {
			self.error.set(Some("no BetterDiscord folder".into()));
			return;
		};
		let r = betterdiscord::settings::save(&dir, &g);
		if r.is_ok() {
			self.backend.0.general_changed(&g);
			self.general.set(g);
		}
		self.result(r);
	}

	pub fn set_theme(&self, file: String, on: bool) {
		let r = self.backend.0.set_theme(&file, on);
		self.result(r);
		self.addons.set(self.backend.0.addons());
	}

	pub fn set_plugin(&self, id: String, on: bool) {
		let r = self.backend.0.set_plugin(&id, on);
		self.result(r);
		self.addons.set(self.backend.0.addons());
	}

	/// Save and apply the Custom CSS as it is now.
	pub fn apply_css(&self) {
		let errors = self.backend.0.set_custom_css(&self.css.get());
		self.css_errors.set(errors);
	}
}

/// `line:col: message` → the editor's `line,col,error` marks.
pub fn diagnostics(errors: &[String]) -> String {
	errors
		.iter()
		.filter_map(|e| {
			let mut it = e.splitn(3, ':');
			let (l, c) = (it.next()?.trim().parse::<u32>().ok()?, it.next()?.trim().parse::<u32>().ok()?);
			Some(format!("{l},{c},error"))
		})
		.collect::<Vec<_>>()
		.join("\n")
}

pub fn plugin_status(p: &PluginEntry) -> (&'static str, &'static str) {
	if p.failed {
		("stopped (crashed)", "err")
	} else if p.enabled {
		("running", "ok")
	} else {
		("off", "off")
	}
}

/// The settings on a BetterDiscord folder alone, with nothing running:
/// for the preview window (and tests). Themes and Custom CSS are files;
/// plugins are only known to a running BetterDiscord.
pub struct FileBackend {
	pub dir: PathBuf,
}

impl Backend for FileBackend {
	fn platform(&self) -> &'static str {
		"preview"
	}

	fn folder(&self) -> Option<PathBuf> {
		Some(self.dir.clone())
	}

	fn addons(&self) -> AddonsList {
		let themes_dir = self.dir.join("themes");
		AddonsList {
			plugins: vec![],
			themes: betterdiscord::themes::scan(&themes_dir)
				.into_iter()
				.map(|t| devtools_protocol::ThemeEntry {
					errors: if t.enabled { css_errors(&t.css) } else { vec![] },
					file: t.file,
					name: t.meta.name,
					version: t.meta.version,
					author: t.meta.author,
					description: t.meta.description,
					enabled: t.enabled,
				})
				.collect(),
			themes_dir: themes_dir.display().to_string(),
		}
	}

	fn set_theme(&self, file: &str, on: bool) -> Result<(), String> {
		betterdiscord::themes::set_enabled(&self.dir.join("themes"), file, on)
	}

	fn plugins_supported(&self) -> bool {
		false
	}

	fn set_plugin(&self, _: &str, _: bool) -> Result<(), String> {
		Err("plugins are switched by a running BetterDiscord".into())
	}

	fn custom_css(&self) -> String {
		std::fs::read_to_string(self.dir.join("custom.css")).unwrap_or_default()
	}

	fn set_custom_css(&self, css: &str) -> Vec<String> {
		let p = self.dir.join("custom.css");
		if std::fs::read_to_string(&p).ok().as_deref() != Some(css) {
			let _ = std::fs::write(&p, css);
		}
		css_errors(css)
	}

	fn general_changed(&self, _: &General) {}

	fn blocking(&self) -> Vec<Blocked> {
		standard_blocking()
	}
}

/// A sheet's errors, as `line:col: message`.
pub fn css_errors(css: &str) -> Vec<String> {
	let mut e = bd_css::StyleEngine::new();
	let (_, errs) = e.add_sheet(bd_css::Origin::Custom, "custom.css", css);
	errs.iter().map(|er| format!("{}:{}: {}", er.line, er.column, er.message)).collect()
}

/// What every BetterDiscord blocks (the General page's list).
pub fn standard_blocking() -> Vec<Blocked> {
	vec![
	Blocked {
		what: "Discord's crash reports (Sentry)".into(),
		how: "Patched out of Discord when BetterDiscord installs: reports go nowhere.".into(),
		active: true,
	},
	Blocked {
		what: "Plugins on the network".into(),
		how: "Plugins have no network access of their own; anything they fetch goes through BetterDiscord's allowlist.".into(),
		active: true,
	},
]
}
