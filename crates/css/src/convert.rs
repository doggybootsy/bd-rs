//! Converts a web BetterDiscord theme into a native (Phoenix) theme.
//!
//! Web themes style Discord's DOM, which the native client does not have, so their rules
//! cannot be carried over. What can is their palette: the custom properties they set on
//! `:root` (`--background-primary`, `--brand-experiment`, `--main-color`, ...). The
//! converter cascades the theme, reads those properties, and writes a native sheet that
//! paints the same palette onto the ids the runtime knows (see `docs/windows.md`).

use crate::cascade::{Origin, StyleEngine};
use crate::media::{MediaContext, Platform};
use crate::owned::{NodeData, OwnedTree};
use crate::values::{Color, Rgba, parse_color};
use cssparser::Parser;
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Debug, Default)]
pub struct Converted {
	pub css: String,
	pub report: Vec<String>,
}

const TERTIARY: &[&str] = &["--background-tertiary", "--background-base-lowest", "--bg-overlay-3", "--bg-overlay-app-frame"];
const SECONDARY: &[&str] = &["--background-secondary", "--background-base-lower", "--bg-overlay-2", "--background-surface-high"];
const SECONDARY_ALT: &[&str] = &["--background-secondary-alt", "--background-surface-higher", "--bg-overlay-1"];
const PRIMARY: &[&str] = &["--background-primary", "--background-base-low", "--bg-overlay-chat", "--background-surface"];
const FLOATING: &[&str] = &["--background-floating", "--background-mod-strong", "--background-surface-highest"];
const ACCENT: &[&str] = &[
	"--brand-experiment",
	"--brand-500",
	"--brand-experiment-500",
	"--main-color",
	"--accent-color",
	"--accent",
	"--bd-accent",
	"--dplus-accent",
];
const HOVER: &[&str] = &["--background-modifier-hover", "--hover-color"];
const SELECTED: &[&str] = &["--background-modifier-selected", "--background-modifier-active"];
const TEXT: &[&str] = &["--text-normal", "--header-primary", "--interactive-active"];
const MUTED: &[&str] = &["--text-muted", "--header-secondary", "--interactive-normal"];
const BORDER: &[&str] = &["--background-modifier-accent", "--border-color"];

pub fn convert(source: &str, name: &str) -> Converted {
	convert_with(source, name, None)
}

/// `radius` (px) rounds the sidebar, members list and chat panels.
pub fn convert_with(source: &str, name: &str, radius: Option<f32>) -> Converted {
	convert_theme(source, name, radius, false)
}

pub fn convert_theme(source: &str, name: &str, radius: Option<f32>, panels: bool) -> Converted {
	let mut out = Converted::default();
	let mut vars = cascade_root(source);
	add_known_theme_vars(&mut vars);
	if vars.is_empty() {
		out.report.push("no custom properties found on :root; nothing to convert".into());
	}

	let find = |names: &[&str], report: &mut Vec<String>| -> Option<(String, Rgba)> {
		for n in names {
			if let Some(raw) = vars.get(*n) {
				if let Some(c) = parse(raw) {
					return Some(((*n).to_owned(), c));
				}
				report.push(format!("{n}: could not read `{raw}` as a colour"));
			}
		}
		None
	};

	let mut r = Vec::new();
	let tertiary = find(TERTIARY, &mut r);
	let secondary = find(SECONDARY, &mut r);
	let secondary_alt = find(SECONDARY_ALT, &mut r);
	let primary = find(PRIMARY, &mut r);
	let floating = find(FLOATING, &mut r);
	let accent = find(ACCENT, &mut r);
	let hover = find(HOVER, &mut r);
	let selected = find(SELECTED, &mut r);
	let border = find(BORDER, &mut r);
	let text = find(TEXT, &mut r);
	let muted = find(MUTED, &mut r);
	out.report.extend(r);

	// Translucent backgrounds are flattened onto black; translucent hover/selection onto the chat colour.
	let flat = |c: Rgba, base: Rgba| Rgba {
		r: c.r * c.a + base.r * (1.0 - c.a),
		g: c.g * c.a + base.g * (1.0 - c.a),
		b: c.b * c.a + base.b * (1.0 - c.a),
		a: 1.0,
	};
	let black = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
	let bg = |p: &Option<(String, Rgba)>| p.as_ref().map(|(_, c)| flat(*c, black));
	let chat = bg(&primary).or(bg(&secondary)).unwrap_or(black);

	let mut css = String::new();
	let _ = writeln!(css, "/**\n * @name {name} (native)\n * @description Converted by `bd theme-convert` from the web theme {name}.");
	let _ = writeln!(css, " * Rules aimed at Discord's DOM, images and glass effects do not carry over.\n */\n");

	let mut used = Vec::new();
	let mut group = |css: &mut String, picked: &Option<(String, Rgba)>, fallbacks: &[&Option<(String, Rgba)>], selectors: &str, base: Rgba, role: &str| {
		let hit = picked.as_ref().or_else(|| fallbacks.iter().find_map(|f| f.as_ref()));
		let Some((from, c)) = hit else { return };
		if c.a < 1.0 {
			used.push(format!("{role}: {from} is translucent ({:.0}%), flattened", c.a * 100.0));
		} else {
			used.push(format!("{role}: {from}"));
		}
		let _ = writeln!(css, "\t{selectors} {{\n\t\tbackground-color: {};\n\t}}\n", hex(flat(*c, base)));
	};

	css.push_str("@media (platform: desktop) {\n");
	group(&mut css, &tertiary, &[], "#root,\n\t#bg-tertiary", black, "window");
	group(&mut css, &secondary, &[&primary], "#sidebar-nav,\n\t#members-list", black, "sidebar and members");
	group(&mut css, &primary, &[&secondary], "#chat-messages-section,\n\t#bg-primary", black, "chat");
	group(
		&mut css,
		&secondary_alt,
		&[&secondary, &primary],
		"#bg-secondary,\n\t#bg-profile,\n\t#composer-field,\n\t#user-panels",
		black,
		"cards, message box, user panel",
	);
	group(
		&mut css,
		&floating,
		&[&secondary_alt, &secondary],
		"#bg-floating,\n\t#bg-menu,\n\t#bg-profile-card,\n\t#scrollbar",
		black,
		"menus, popouts, scrollbars",
	);
	group(&mut css, &border, &[], "#composer-edge,\n\t#divider", chat, "borders");
	group(&mut css, &hover, &[], "#ch-wrap:hover", chat, "row hover");
	group(
		&mut css,
		&selected,
		&[&accent],
		"#ch-wrap:selected",
		chat,
		"selected row",
	);
	group(
		&mut css,
		&accent,
		&[],
		"#accent,\n\t#accent-soft,\n\t#mention-bar,\n\t#overlay,\n\t#overlay-light",
		black,
		"accent",
	);
	if let Some(r) = radius {
		let edge = border.as_ref().or(hover.as_ref()).or(accent.as_ref());
		let line = edge.map(|(_, c)| format!("\n\t\tborder: 1px solid {};", hex(flat(*c, chat)))).unwrap_or_default();
		let _ = writeln!(css, "\t#sidebar-nav,\n\t#members-list,\n\t#chat-messages-section {{\n\t\tborder-radius: {r}px;{line}\n\t}}\n");
		used.push(format!("panels: rounded {r}px (--radius){}", edge.map(|(n, _)| format!(", 1px border from {n}")).unwrap_or_default()));
	}
	for (picked, id, role) in [(&text, "#text", "text"), (&muted, "#text-muted", "muted text and icons")] {
		let Some((from, c)) = picked else { continue };
		if c.a < 1.0 {
			used.push(format!("{role}: {from} is translucent, flattened onto the chat colour"));
		} else {
			used.push(format!("{role}: {from}"));
		}
		let _ = writeln!(css, "\t{id} {{\n\t\tcolor: {};\n\t}}\n", hex(flat(*c, chat)));
	}
	if panels {
		if let Some((_, body)) = primary.as_ref().or(secondary.as_ref()) {
			let side = secondary.as_ref().or(tertiary.as_ref()).map_or(*body, |entry| entry.1);
			let frame = tertiary.as_ref().map_or(side, |entry| entry.1);
			let setting = |names: &[&str], suffix: &str| names.iter().find_map(|name| {
				let raw = vars.get(*name)?.trim();
				let value = if raw == "0" { raw } else { raw.strip_suffix(suffix)? };
				value.parse::<f32>().ok().filter(|number| number.is_finite() && *number >= 0.0)
			});
			let gap = setting(&["--panel-gap", "--dplus-spacing-ui"], "px").unwrap_or_default().round();
			let outer = setting(&["--app-padding", "--dplus-spacing-app"], "px").unwrap_or(gap).round();
			let padding = setting(&["--panel-padding"], "px").unwrap_or_default();
			let corner = radius.or_else(|| setting(&["--panel-radius", "--dplus-radius-ui"], "px")).unwrap_or_default();
			let alpha = setting(&["--panel-opacity", "--dplus-background-color-alpha"], "").filter(|value| *value <= 1.0);
			let before = (gap / 2.0).floor();
			let after = gap - before;
			css.push_str("\t#root, #sidebar-nav, #members-list, #chat-messages-section { background-color: rgba(0,0,0,0); }\n");
			for (id, color, margins) in [
				("titlebar", frame, [before, outer, before, outer]),
				("server-rail", frame, [after, before, gap, outer]),
				("sidebar-panel", side, [after, before, gap, after]),
				("channel-header", frame, [after, outer, 0.0, after]),
				("chat-panel", *body, [0.0, before, gap, after]),
				("members-panel", side, [0.0, outer, outer, after]),
			] {
				let [red, green, blue] = [color.r, color.g, color.b].map(|value| (value * 255.0).round() as u8);
				let margin = margins.map(|value| format!("{value}px")).join(" ");
				let opacity = alpha.unwrap_or(color.a);
				let _ = writeln!(css, "\t#{id} {{ background-color: rgba({red}, {green}, {blue}, {opacity}); border-radius: {corner}px; margin: {margin}; padding: {padding}px; }}");
			}
			used.push(format!("wallpaper panels: gap {gap}px, outer {outer}px, padding {padding}px, radius {corner}px; supply a local background image"));
		} else {
			used.push("panels skipped: no primary or secondary colour".into());
		}
	}
	css.push_str("}\n");

	if used.is_empty() {
		out.report.push("no palette variables recognised; the native client would look unchanged".into());
	} else {
		out.report.extend(used);
	}
	for (label, found) in [
		("window", &tertiary),
		("sidebar", &secondary),
		("chat", &primary),
		("accent", &accent),
	] {
		if found.is_none() {
			out.report.push(format!("no {label} colour in the theme: left native"));
		}
	}
	out.css = css;
	out
}

/// Cascades the sheet against a `:root` carrying Discord's theme classes and returns its custom properties.
fn cascade_root(source: &str) -> BTreeMap<String, String> {
	let mut engine = StyleEngine::new();
	engine.set_media(MediaContext {
		platform: Platform::Windows,
		..Default::default()
	});
	engine.add_sheet(Origin::Theme, "input", source);
	let mut tree = OwnedTree::default();
	let mut root = NodeData::new("html");
	root.classes = ["theme-dark", "visual-refresh", "platform-win"].map(String::from).to_vec();
	let id = tree.add(None, root);
	engine.compute(tree.node(id), None).custom.as_ref().clone()
}

/// Themes that expose settings instead of Discord's own variable names.
fn add_known_theme_vars(vars: &mut BTreeMap<String, String>) {
	let known = vars.clone();
	let get = |k: &str| known.get(k).cloned();
	// Discord+
	if let (Some(h), Some(s), Some(l)) = (
		get("--dplus-accent-color-hue"),
		get("--dplus-accent-color-saturation"),
		get("--dplus-accent-color-lightness"),
	) {
		vars.entry("--dplus-accent".into()).or_insert(format!("hsl({h}, {s}, {l})"));
	}
	if let Some(h) = get("--dplus-background-color-hue") {
		for (name, s, l) in [
			("--background-tertiary", 55, 5),
			("--background-secondary", 52, 8),
			("--background-primary", 52, 8),
			("--background-secondary-alt", 50, 12),
			("--background-floating", 48, 16),
		] {
			vars.entry(name.into()).or_insert(format!("hsl({h}, {s}%, {l}%)"));
		}
	}
}

fn parse(raw: &str) -> Option<Rgba> {
	let mut p = Parser::new(raw.trim());
	match parse_color(&mut p).ok()? {
		Color::Rgba(c) => Some(c),
		Color::CurrentColor => None,
	}
}

fn hex(c: Rgba) -> String {
	let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
	format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b))
}
