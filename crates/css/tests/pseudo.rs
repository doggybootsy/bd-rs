//! `::before` / `::after`: parsing, matching and the generated content.
use bd_css::owned::{NodeData, OwnedTree};
use bd_css::properties::{PropertyId as P, Value};
use bd_css::selector::PseudoElement::{After, Before};
use bd_css::{Origin, StyleEngine};

fn engine(css: &str) -> StyleEngine {
	let mut e = StyleEngine::new();
	let (_, errs) = e.add_sheet(Origin::Theme, "t.css", css);
	assert!(errs.is_empty(), "{errs:?}");
	e
}

/// root div#sidebar-nav > div.row
fn tree() -> OwnedTree {
	let mut t = OwnedTree::default();
	let mut nav = NodeData::new("div");
	nav.id = Some("sidebar-nav".into());
	let nav = t.add(None, nav);
	let mut row = NodeData::new("div");
	row.classes = vec!["row".into()];
	t.add(Some(nav), row);
	t
}

fn content(e: &StyleEngine, t: &OwnedTree, i: usize, pe: bd_css::selector::PseudoElement) -> Option<String> {
	let own = e.compute(t.node(i), None);
	let s = e.compute_pseudo(t.node(i), pe, &own)?;
	match s.get(P::Content) {
		Some(Value::Text(t)) => Some(t.clone()),
		_ => None,
	}
}

#[test]
fn after_gets_its_content_and_style() {
	let e = engine(r#"#sidebar-nav::after { content: "channels"; color: #808080; top: -10px; }"#);
	let t = tree();
	assert_eq!(content(&e, &t, 0, After).as_deref(), Some("channels"));
	let own = e.compute(t.node(0), None);
	let s = e.compute_pseudo(t.node(0), After, &own).unwrap();
	assert!(matches!(s.get(P::Color), Some(Value::Color(_))));
	assert!(s.get(P::Top).is_some());
	// the element itself isn't styled by the pseudo rule
	assert!(own.get(P::Color).is_none());
	// nor are its other pseudo-element and other elements
	assert_eq!(content(&e, &t, 0, Before), None);
	assert_eq!(content(&e, &t, 1, After), None);
}

#[test]
fn single_colon_and_joined_strings() {
	let e = engine(r#".row:before { content: "a" "b"; }"#);
	let t = tree();
	assert_eq!(content(&e, &t, 1, Before).as_deref(), Some("ab"));
}

#[test]
fn no_content_means_no_box() {
	let e = engine(
		r#"
		#sidebar-nav::after { color: red; }
		.row::after { content: "x"; }
		.row::after { content: none; }
		"#,
	);
	let t = tree();
	assert_eq!(content(&e, &t, 0, After), None);
	assert_eq!(content(&e, &t, 1, After), None);
}

#[test]
fn pseudo_inherits_from_its_element() {
	let e = engine(
		r#"
		#sidebar-nav { color: rgb(1, 2, 3); font-size: 20px; }
		#sidebar-nav::before { content: "nav"; }
		"#,
	);
	let t = tree();
	let own = e.compute(t.node(0), None);
	let s = e.compute_pseudo(t.node(0), Before, &own).unwrap();
	assert_eq!(s.get(P::Color), own.get(P::Color));
	assert_eq!(s.font_size, 20.0);
}

#[test]
fn ancestors_and_states_of_the_element_count() {
	let e = engine(
		r#"
		#sidebar-nav > .row::after { content: "in nav"; }
		.row:hover::after { content: "hovered"; }
		"#,
	);
	let t = tree();
	assert_eq!(content(&e, &t, 1, After).as_deref(), Some("in nav"));
}
