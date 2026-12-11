//! BetterDiscord devtools protocol (v1).
//!
//! Transport: newline-delimited JSON over TCP on 127.0.0.1. The runtime writes
//! a [`Discovery`] file (mode 600) with the port and a random token; the first
//! request must be `hello` with that token.
//!
//! Client -> server: [`Request`]. Server -> client: [`ServerMsg`].
//!
//! Methods (params -> result):
//! - `hello` {token}                  -> {protocol, pid}
//! - `runtime.info`                   -> [`RuntimeInfo`]
//! - `views.tree`                     -> `Vec<`[`WindowNode`]`>`
//! - `views.highlight` {id: u64|null} -> null      (null clears)
//! - `plugins.list`                   -> `Vec<`[`PluginEntry`]`>`
//! - `addons.list`                    -> [`AddonsList`]
//! - `addons.set` {kind: "plugin"|"theme", id, enabled} -> [`AddonsList`]
//!   (a plugin by its `id`, a theme by its `file`; kept for the next launch)
//! - `logs.recent`                    -> `Vec<`[`LogLine`]`>`
//! - `logs.subscribe`                 -> null, then `log` events with [`LogLine`]
//! - `elements.tree`                  -> `Vec<`[`ElementWindow`]`>`  (GPUI UI via AccessKit)
//! - `elements.highlight` {id|null}   -> null
//! - `gpui.tree`                      -> `Vec<`[`GpuiWindow`]`>`  (real GPUI elements, Phase B)
//! - `pick.start` / `pick.stop`       -> null. While picking, the runtime emits
//!   `pick.hover` [`PickEvent`] as the mouse moves over Phoenix, then
//!   `pick.done` [`PickEvent`] on click or `pick.cancelled` on Esc/stop.

#[cfg(feature = "server")]
pub mod server;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
	pub id: u64,
	pub method: String,
	#[serde(default)]
	pub params: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMsg {
	Response {
		id: u64,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		result: Option<Value>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		error: Option<String>,
	},
	Event {
		event: String,
		data: Value,
	},
}

/// `<support dir>/inspector.json`, written by the runtime.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Discovery {
	pub port: u16,
	pub token: String,
	pub pid: u32,
	pub protocol: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RuntimeInfo {
	pub version: String,
	pub pid: u32,
	pub phoenix_build: Option<String>,
	pub exe: String,
	pub uptime_ms: u64,
	pub frames: u64,
	pub hooks: Vec<HookStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookStatus {
	pub name: String,
	pub ok: bool,
	pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowNode {
	pub id: u64,
	pub title: String,
	/// screen coords x, y, w, h
	pub frame: [f64; 4],
	pub key: bool,
	pub root: ViewNode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ViewNode {
	pub id: u64,
	pub class: String,
	/// in superview coords x, y, w, h
	pub frame: [f64; 4],
	pub hidden: bool,
	pub flipped: bool,
	pub layer_class: Option<String>,
	pub identifier: Option<String>,
	pub children: Vec<ViewNode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginEntry {
	/// BD-assigned identity; `name` is self-declared and not unique.
	#[serde(default)]
	pub id: String,
	pub name: String,
	pub version: String,
	pub author: String,
	pub description: String,
	pub failed: bool,
	/// switched on (started); off: loaded, not started
	#[serde(default = "yes")]
	pub enabled: bool,
}

fn yes() -> bool {
	true
}

/// A theme in the themes folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeEntry {
	/// file name in the themes folder: what tells themes apart
	pub file: String,
	pub name: String,
	pub version: String,
	pub author: String,
	pub description: String,
	pub enabled: bool,
	/// CSS errors when it was last applied
	#[serde(default)]
	pub errors: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AddonsList {
	pub plugins: Vec<PluginEntry>,
	pub themes: Vec<ThemeEntry>,
	/// where themes go (empty: unknown)
	#[serde(default)]
	pub themes_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogLine {
	pub ts_ms: u64,
	pub level: String,
	pub target: String,
	pub message: String,
}

/// Default discovery file location for the current OS.
pub fn default_discovery_path() -> Option<PathBuf> {
	// (a second instance, e.g. a test launch, must not take over the
	// discovery file of the one in use)
	if let Some(p) = std::env::var_os("BD_INSPECTOR_DISCOVERY") {
		return Some(PathBuf::from(p));
	}
	#[cfg(windows)]
	return Some(PathBuf::from(std::env::var_os("APPDATA")?).join("BetterDiscord Phoenix/inspector.json"));
	#[cfg(not(windows))]
	{
		let home = PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?);
		Some(if cfg!(target_os = "macos") {
			home.join("Library/Application Support/BetterDiscord Phoenix/inspector.json")
		} else {
			home.join(".local/share/betterdiscord-phoenix/inspector.json")
		})
	}
}

/// A UI element of Phoenix's GPUI tree, as exposed through AccessKit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ElementNode {
	pub id: u64,
	/// e.g. `AXButton`, `AXStaticText`, `AXGroup`
	pub role: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub subrole: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub label: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub title: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub value: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub identifier: Option<String>,
	/// window coords, top-left origin: x, y, w, h
	pub frame: [f64; 4],
	/// `selected`, `expanded`, `disabled`, `checked`, `focused`
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub states: Vec<String>,
	/// Rust type path of the innermost GPUI view containing this element, when
	/// view tracking is active (e.g. `discord_desktop_chat::chat::ChatView`).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub view: Option<String>,
	/// The real GPUI element with the same bounds (Phase B), when tracked.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub gpui: Option<GpuiMatch>,
	pub children: Vec<ElementNode>,
}

/// Identity of the GPUI element an AccessKit node belongs to.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuiMatch {
	pub key: u64,
	pub tag: String,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub id: Vec<GpuiIdPart>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub groups: Vec<String>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub views: Vec<String>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub components: Vec<String>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub elements: Vec<String>,
}

impl GpuiMatch {
	pub fn identity(&self) -> bd_css::element::Identity {
		bd_css::element::Identity {
			kind: bd_css::element::ElementKind::from_tag(&self.tag).unwrap_or_default(),
			id_path: self.id.iter().map(Into::into).collect(),
			groups: self.groups.clone(),
			views: self.views.clone(),
			components: self.components.clone(),
			elements: self.elements.clone(),
		}
	}
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ElementWindow {
	pub window_id: u64,
	pub title: String,
	pub root: ElementNode,
	/// true if the node cap was hit and the tree is incomplete
	pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PickEvent {
	pub id: u64,
	pub role: String,
	pub label: Option<String>,
	pub frame: [f64; 4],
	/// ids from the window root down to `id` (for expanding the tree)
	pub path: Vec<u64>,
}

/// One window's real GPUI element tree (Phase B), from the last frame GPUI
/// drew for it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuiWindow {
	/// `NSWindow` of this GPUI window, same value as [`ElementWindow::window_id`]
	/// (when the runtime could tie them together)
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub ns_window: Option<u64>,
	/// the window's title (`NSWindow.title`), when it has one
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub title: Option<String>,
	/// order in which BD first saw the window this session
	pub ordinal: u32,
	/// frames drawn for this window so far
	pub frame: u64,
	pub elements: usize,
	/// time to apply the last frame to the tree, microseconds
	pub build_us: u64,
	/// how frames were applied (full rebuilds, partial patches, …)
	#[serde(default)]
	pub stats: String,
	pub root: GpuiNode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuiNode {
	/// stable across frames (derived from names, never from addresses)
	pub key: u64,
	/// `div`, `text`, `img`, `svg`, … (`bd_css::element::ElementKind::tag`)
	pub tag: String,
	/// global id path from the window root; last = the element's own id
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub id: Vec<GpuiIdPart>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub groups: Vec<String>,
	/// views this element is the root of, outermost first
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub views: Vec<String>,
	/// components (`RenderOnce` types) whose `render` returned this element, outermost first
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub components: Vec<String>,
	/// Phoenix's own element types (`impl Element`) this node is or that wrap it, outermost first
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub elements: Vec<String>,
	/// window coords (logical px, top-left origin): x, y, w, h
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub bounds: Option<[f32; 4]>,
	/// the string a text element draws
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub text: Option<String>,
	/// subtree reused from an earlier frame (GPUI kept a cached view)
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	pub reused: bool,
	pub children: Vec<GpuiNode>,
}

/// One `ElementId`: `name` for `Name`, `index` for `Integer`, both for
/// `NamedInteger`, `other` (variant tag) for the rest.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuiIdPart {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub name: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub index: Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub other: Option<String>,
}

impl From<&bd_css::element::IdPart> for GpuiIdPart {
	fn from(p: &bd_css::element::IdPart) -> Self {
		use bd_css::element::IdPart::*;
		match p {
			Name(n) => GpuiIdPart {
				name: Some(n.to_string()),
				..Default::default()
			},
			Integer(i) => GpuiIdPart {
				index: Some(*i),
				..Default::default()
			},
			NamedInteger(n, i) => GpuiIdPart {
				name: Some(n.to_string()),
				index: Some(*i),
				other: None,
			},
			Other(v) => GpuiIdPart {
				other: Some(v.to_string()),
				..Default::default()
			},
		}
	}
}

impl From<&GpuiIdPart> for bd_css::element::IdPart {
	fn from(p: &GpuiIdPart) -> Self {
		use bd_css::element::IdPart::*;
		match (&p.name, p.index) {
			(Some(n), Some(i)) => NamedInteger(n.as_str().into(), i),
			(Some(n), None) => Name(n.as_str().into()),
			(None, Some(i)) => Integer(i),
			(None, None) => Other(p.other.as_deref().unwrap_or_default().into()),
		}
	}
}

impl GpuiNode {
	/// The element's identity, as the CSS engine sees it.
	pub fn identity(&self) -> bd_css::element::Identity {
		bd_css::element::Identity {
			kind: bd_css::element::ElementKind::from_tag(&self.tag).unwrap_or_default(),
			id_path: self.id.iter().map(Into::into).collect(),
			groups: self.groups.clone(),
			views: self.views.clone(),
			components: self.components.clone(),
			elements: self.elements.clone(),
		}
	}
}
