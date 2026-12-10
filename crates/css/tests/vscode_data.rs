//! The VS Code extension's list of properties bd_ui supports (it trims
//! VS Code's CSS completions in `.svelte` `<style>` blocks to these). Run
//! `cargo test -p css --test vscode_data` after adding a property: it
//! rewrites the file, and fails if it was out of date.

use bd_css::properties::{SHORTHANDS, longhands};

#[test]
fn shorthands_expand() {
	for s in SHORTHANDS {
		assert!(longhands(s).is_some(), "{s}");
	}
}

#[test]
fn extension_property_list_is_current() {
	let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../editors/vscode/css-properties.json");
	let want = format!("{}\n", serde_json_list(&bd_css::properties::author_property_names()));
	let have = std::fs::read_to_string(&path).unwrap_or_default();
	if have != want {
		std::fs::write(&path, &want).unwrap();
		panic!("{} was out of date: rewritten, run again", path.display());
	}
}

fn serde_json_list(v: &[&str]) -> String {
	let items: Vec<String> = v.iter().map(|n| format!("\t\"{n}\"")).collect();
	format!("[\n{}\n]", items.join(",\n"))
}
