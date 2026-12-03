//! Offline checks of the orphaned-export-trie symbol table against the
//! reference builds in `phoenix-builds/` (skipped when a build is missing).
#![cfg(target_vendor = "apple")]

use betterdiscord::apple::symbols::{RenderKind, SymbolTable, mangled_has_ident, parse_element_impl, parse_render_impl};

mod common;
use common::load;

const WANTED: &[&str] = &[
	"<gpui::elements::div::Div as gpui::element::Element>::request_layout",
	"<gpui::elements::div::Div as gpui::element::Element>::prepaint",
	"<gpui::elements::img::Img as gpui::element::Element>::request_layout",
	"<gpui::elements::svg::Svg as gpui::element::Element>::request_layout",
	"<gpui::elements::text::StyledText as gpui::element::Element>::request_layout",
	"<gpui::elements::div::GroupHitboxes>::push",
	"<gpui::window::ElementId as core::fmt::Display>::fmt",
	"<gpui_shared_string::SharedString as core::fmt::Display>::fmt",
	"<gpui::taffy::TaffyLayoutEngine>::request_layout",
	"<gpui::window::Window>::paint_quad",
	// generic impl type instantiated in another crate (trailing crate backref)
	"<gpui::view::ViewElement<gpui::view::AnyView> as gpui::element::Element>::request_layout",
	// `&str` is a v0 basic type, not an identifier
	"<&str as gpui::element::Element>::request_layout",
];

#[test]
fn gpui_functions_resolve_uniquely_on_every_build() {
	let mut tested = 0;
	for build in ["2208", "2233"] {
		let Some((trie, starts)) = load(build) else { continue };
		let t = std::time::Instant::now();
		let table = SymbolTable::from_trie(
			&trie,
			|m| mangled_has_ident(m, "gpui") || mangled_has_ident(m, "gpui_shared_string"),
			|d| WANTED.contains(&d),
		)
		.expect("orphaned trie");
		eprintln!("{build}: {} rust symbols, {} kept, {:?}", table.rust_symbols, table.len(), t.elapsed());
		assert!(table.rust_symbols > 400_000, "{build}: only {} rust symbols", table.rust_symbols);
		for name in WANTED {
			let off = table.unique(name).unwrap_or_else(|e| panic!("{build}: {e}"));
			assert!(starts.binary_search(&off).is_ok(), "{build}: {name} at {off:#x} is not a function start");
		}
		tested += 1;
	}
	if tested == 0 {
		eprintln!("no reference builds present; skipped");
	}
}

#[test]
fn most_rust_symbols_are_function_starts() {
	let Some((trie, starts)) = load("2233") else { return };
	let table = SymbolTable::from_trie(&trie, |m| mangled_has_ident(m, "gpui"), |_| true).unwrap();
	let (mut hit, mut all) = (0, 0);
	for (_, offs) in table.iter() {
		for o in offs {
			all += 1;
			hit += starts.binary_search(o).is_ok() as usize;
		}
	}
	assert!(all > 10_000 && hit * 100 >= all * 98, "{hit}/{all}");
}

#[test]
fn ident_prefilter() {
	assert!(mangled_has_ident(b"_RNvXs_NtNtCsabc_4gpui8elements3divNtB4_3Div", "gpui"));
	assert!(mangled_has_ident(b"_RNvXs_NtNtCsabc_4gpui8elements3divNtB4_3Div", "Div"));
	assert!(!mangled_has_ident(b"_RNvXs_NtNtCsabc_4gpui8elements3divNtB4_3Div", "Img"));
}

#[test]
fn for_names_matches_full_scan() {
	let Some((trie, _)) = load("2233") else { return };
	let t = std::time::Instant::now();
	let fast = SymbolTable::for_names(&trie, WANTED).unwrap();
	eprintln!("for_names: {:?}", t.elapsed());
	let full = SymbolTable::from_trie(&trie, |_| true, |d| WANTED.contains(&d)).unwrap();
	for name in WANTED {
		assert_eq!(fast.offsets(name), full.offsets(name), "{name}");
		assert!(!fast.offsets(name).is_empty(), "{name}");
	}
}

#[test]
fn component_and_view_render_functions_are_found() {
	assert_eq!(
		parse_render_impl("<mana_gpui::components::slider::Slider as gpui::element::RenderOnce>::render"),
		Some(("mana_gpui::components::slider::Slider", RenderKind::Component))
	);
	assert_eq!(
		parse_render_impl("<a::List<b::Row> as gpui::element::Render>::render"),
		Some(("a::List<b::Row>", RenderKind::View))
	);
	assert_eq!(
		parse_render_impl("<a::Foo>::new::{closure#0} as gpui::element::RenderOnce>::render"),
		None
	);
	assert_eq!(parse_render_impl("<&str as gpui::element::RenderOnce>::render"), None);
	for build in ["2208", "2233"] {
		let Some((trie, starts)) = load(build) else { continue };
		let t = std::time::Instant::now();
		let all = SymbolTable::render_impls(&trie).unwrap();
		let comps = all.iter().filter(|r| r.kind == RenderKind::Component).count();
		eprintln!("{build}: {comps} component + {} view render fns in {:?}", all.len() - comps, t.elapsed());
		assert!(
			comps > 800 && all.len() - comps > 800,
			"{build}: {comps} components, {} views",
			all.len() - comps
		);
		let bad = all.iter().filter(|r| starts.binary_search(&r.offset).is_err()).count();
		assert_eq!(bad, 0, "{build}: render fns that aren't function starts");
		assert!(all.iter().any(|r| r.ty == "mana_gpui::components::slider::Slider"));
	}
}

#[test]
fn every_element_impl_is_found() {
	assert_eq!(
		parse_element_impl("<mana_html::one_text::OneText as gpui::element::Element>::request_layout"),
		Some(("mana_html::one_text::OneText", true))
	);
	assert_eq!(
		parse_element_impl("<gpui::view::ViewElement<a::B> as gpui::element::Element>::prepaint"),
		Some(("gpui::view::ViewElement<a::B>", false))
	);
	for build in ["2208", "2233"] {
		let Some((trie, starts)) = load(build) else { continue };
		let t = std::time::Instant::now();
		let all = SymbolTable::element_impls(&trie).unwrap();
		let layouts = all.iter().filter(|e| e.layout).count();
		let custom = all.iter().filter(|e| e.layout && !e.ty.starts_with("gpui::")).count();
		eprintln!(
			"{build}: {layouts} request_layout ({custom} outside gpui) + {} prepaint in {:?}",
			all.len() - layouts,
			t.elapsed()
		);
		assert!(custom > 60, "{build}: {custom} custom elements");
		assert!(all.iter().any(|e| e.ty == "mana_html::one_text::OneText" && e.layout));
		assert_eq!(
			all.iter().filter(|e| starts.binary_search(&e.offset).is_err()).count(),
			0,
			"{build}: not function starts"
		);
	}
}

#[test]
fn inlined_element_layouts_are_found_through_drawable() {
	for build in ["2208", "2233"] {
		let Some((trie, starts)) = load(build) else { continue };
		let own: std::collections::HashSet<String> = SymbolTable::element_impls(&trie)
			.unwrap()
			.into_iter()
			.filter(|e| e.layout)
			.map(|e| e.ty)
			.collect();
		let d = SymbolTable::drawable_layouts(&trie).unwrap();
		let inlined: Vec<&(String, usize)> = d.iter().filter(|(t, _)| !own.contains(t)).collect();
		eprintln!("{build}: {} Drawable layouts, {} for types without their own", d.len(), inlined.len());
		assert!(inlined.len() > 40, "{build}: {}", inlined.len());
		assert!(
			inlined
				.iter()
				.any(|(t, _)| t == "mana_gpui::components::a11y_state::A11yState<gpui::elements::div::Stateful<gpui::elements::div::Div>>")
		);
		assert_eq!(d.iter().filter(|(_, o)| starts.binary_search(o).is_err()).count(), 0);
	}
}

/// (exploration) `BD_SYMS=<substring>` lists matching symbols of build 2233.
#[test]
#[ignore]
fn list_symbols_matching() {
	let Ok(pat) = std::env::var("BD_SYMS") else { return };
	let Some((trie, _)) = load("2233") else { return };
	let pats: Vec<&str> = pat.split(',').collect();
	let table = SymbolTable::from_trie(&trie, |_| true, |d| pats.iter().all(|p| d.contains(p))).expect("orphaned trie");
	let mut names: Vec<&str> = table.iter().map(|(n, _)| n).collect();
	names.sort();
	for n in names
		.iter()
		.take(std::env::var("BD_SYMS_MAX").ok().and_then(|v| v.parse().ok()).unwrap_or(400))
	{
		println!("{n} @ {:x?}", table.offsets(n));
	}
	println!("({} total)", names.len());
}
