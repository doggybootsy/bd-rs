use bd_css::a11y;
use bd_css::owned::OwnedTree;
use bd_css::query::*;

/// The access screen as Phoenix exposes it through AccessKit.
fn access_screen() -> (OwnedTree, [usize; 5]) {
	let mut t = OwnedTree::default();
	let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
	let view = t.add(None, a11y::node("AXUnknown", None, None, None, None, &[], None));
	let group = t.add(Some(view), a11y::node("AXGroup", None, None, None, None, &[], None));
	let h = t.add(
		Some(group),
		a11y::node(
			"AXStaticText",
			Some("This app isn't available for your account"),
			None,
			None,
			None,
			&[],
			None,
		),
	);
	let body = t.add(
		Some(group),
		a11y::node(
			"AXStaticText",
			Some("This client is only available for select users. Log out to use another account."),
			None,
			None,
			None,
			&[],
			None,
		),
	);
	let btn = t.add(
		Some(group),
		a11y::node("AXButton", Some("Log Out"), None, None, None, &s(&["focused"]), None),
	);
	(t, [view, group, h, body, btn])
}

#[test]
fn phase_a_mapping() {
	assert_eq!(a11y::role_name("AXStaticText"), "static-text");
	assert_eq!(a11y::tag_for_role("AXStaticText"), "text");
	assert_eq!(a11y::tag_for_role("AXButton"), "div");
	assert_eq!(a11y::tag_for_role("AXImage"), "img");
	let (t, [.., btn]) = access_screen();
	assert_eq!(compound(&t, btn), r#"div[role=button][aria-label="Log Out"]"#);
}

#[test]
fn unique_selectors_are_verified() {
	let (t, [view, group, h, body, btn]) = access_screen();
	let (sel, n) = unique_selector(&t, btn);
	assert_eq!((sel.as_str(), n), (r#"div[role=button][aria-label="Log Out"]"#, 1));
	let (sel, n) = unique_selector(&t, h);
	assert_eq!(n, 1, "{sel}");
	assert!(sel.starts_with("text[role=static-text][aria-label=\"This app"), "{sel}");
	// long labels use a prefix match
	let (sel, n) = unique_selector(&t, body);
	assert!(sel.contains("[aria-label^="), "{sel}");
	assert_eq!(n, 1);
	// nodes with nothing distinctive get ancestor context / nth-child, still unique
	for i in [view, group] {
		let (sel, n) = unique_selector(&t, i);
		assert_eq!(n, 1, "{sel}");
		assert_eq!(query_all(&t, &parse(&sel).unwrap()), vec![i], "{sel}");
	}
}

#[test]
fn queries_count_and_report_errors() {
	let (t, [.., h, body, btn]) = access_screen();
	assert_eq!(query_all(&t, &parse("text").unwrap()), vec![h, body]);
	assert_eq!(count(&t, "[role=button]").unwrap(), 1);
	assert_eq!(count(&t, "div[role=group] > text + text").unwrap(), 1);
	assert_eq!(count(&t, ":focus").unwrap(), 1);
	assert_eq!(query_all(&t, &parse(r#"[aria-label*="Log"]"#).unwrap()), vec![body, btn]);
	assert!(parse("div[[").is_err());
	assert!(parse("div::before").is_err());
}

#[test]
fn tracked_views_become_classes() {
	let mut t = OwnedTree::default();
	let root = t.add(
		None,
		a11y::node("AXGroup", None, None, None, None, &[], Some("discord_desktop::workspace::Workspace")),
	);
	let btn = t.add(
		Some(root),
		a11y::node(
			"AXButton",
			Some("Inbox"),
			None,
			None,
			None,
			&[],
			Some("discord_desktop_chat::chat::toolbar::ChatToolbar"),
		),
	);
	assert_eq!(t.nodes[btn].classes, ["chat-toolbar"]);
	assert_eq!(compound(&t, btn), r#"div.chat-toolbar[role=button][aria-label="Inbox"]"#);
	assert_eq!(count(&t, ".workspace .chat-toolbar[role=button]").unwrap(), 1);
	assert_eq!(count(&t, r#"[view$="::ChatToolbar"]"#).unwrap(), 1);
	let (sel, n) = unique_selector(&t, btn);
	assert_eq!((sel.as_str(), n), (r#"div.chat-toolbar[role=button][aria-label="Inbox"]"#, 1));
}

#[test]
fn has_child_id_matches_only_the_box_holding_it() {
	use bd_css::owned::{NodeData, OwnedTree};
	let mut t = OwnedTree::default();
	let list = t.add(None, NodeData::new("div"));
	for id in ["dm-nitro-row-anchor", "dm-shop-row-anchor"] {
		let b = t.add(Some(list), NodeData::new("box"));
		let mut a = NodeData::new("div");
		a.id = Some(id.into());
		t.add(Some(b), a);
		t.add(Some(b), NodeData::new("div"));
	}
	assert_eq!(bd_css::query::count(&t, "box:has(> #dm-nitro-row-anchor)").unwrap(), 1);
}

/// Phoenix iOS: unnamed text deep in one of many `#dm.row`s, under a long
/// chain of containers. The selector starts at the row, not the window.
#[test]
fn unique_selectors_start_at_the_nearest_id() {
	use bd_css::owned::{NodeData, OwnedTree};
	let mut t = OwnedTree::default();
	let mut at = t.add(None, NodeData::new("div"));
	for _ in 0..8 {
		at = t.add(Some(at), NodeData::new("div"));
	}
	for id in ["main-screen", "panels-home", "channel-list-panel"] {
		let mut d = NodeData::new("div");
		d.id = Some(id.into());
		at = t.add(Some(at), d);
		at = t.add(Some(at), NodeData::new("div"));
	}
	let list = t.add(Some(at), NodeData::new("list"));
	let mut targets = vec![];
	for k in 0..5 {
		let mut row = NodeData::new("div");
		row.id = Some("dm.row".into());
		row.attrs.push(("gpui-index".into(), format!("{}", 1000 + k)));
		let row = t.add(Some(list), row);
		let inner = t.add(Some(row), NodeData::new("div"));
		t.add(Some(inner), NodeData::new("img"));
		let col = t.add(Some(inner), NodeData::new("div"));
		let line = t.add(Some(col), NodeData::new("div"));
		targets.push(t.add(Some(line), NodeData::new("text")));
		t.add(Some(line), NodeData::new("text"));
		let line2 = t.add(Some(col), NodeData::new("div"));
		t.add(Some(line2), NodeData::new("text"));
	}
	let (sel, n) = unique_selector(&t, targets[2]);
	println!("{sel}");
	assert_eq!(n, 1, "{sel}");
	assert_eq!(query_all(&t, &parse(&sel).unwrap()), vec![targets[2]], "{sel}");
	assert!(sel.starts_with(r#"#dm\.row[gpui-index="1002"]"#), "{sel}");
	assert!(!sel.contains("main-screen") && sel.matches('>').count() <= 2, "{sel}");
}
