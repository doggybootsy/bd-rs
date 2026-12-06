//! Live style tree under Phoenix-style incremental frames.

use bd_css::element::{ElementKind as E, IdPart, root_key};
use bd_css::live::{Frame, LayoutNode, LiveTree, Record, RecordKind, regroup};
use bd_css::query::count;

fn el(kind: E, slot: usize, parent: Option<u32>, id: &[&str]) -> Record {
	Record {
		kind: RecordKind::Element(kind),
		slot,
		parent,
		id_path: id.iter().map(|s| IdPart::Name((*s).into())).collect(),
		groups: vec![],
		bounds: None,
		components: vec![],
		views: vec![],
		text: None,
		entity: None,
		parent_slot: None,
		layout_sig: 0,
	}
}
fn view(name: &str, slot: usize, parent: Option<u32>) -> Record {
	Record {
		kind: RecordKind::View(Some(name.into())),
		slot,
		parent,
		id_path: vec![IdPart::Other("view".into())],
		groups: vec![],
		bounds: None,
		components: vec![],
		views: vec![],
		text: None,
		entity: None,
		parent_slot: None,
		layout_sig: 0,
	}
}
fn frame(records: Vec<Record>) -> Frame {
	Frame {
		records,
		moved: vec![],
		groups: vec![],
		full: false,
	}
}

const ROOT: &str = "discord_desktop_platform::frame::Root";
const SIDEBAR: &str = "discord_desktop::ui::sidebar::Sidebar";

/// Root view → div#app → [Sidebar view → div#sidebar → text, svg]; base = slot offset.
fn full(base: usize, sidebar_cached: bool) -> Frame {
	let mut r = vec![
		view(ROOT, base, None),
		el(E::Div, base + 1, Some(0), &["app"]),
		view(SIDEBAR, base + 2, Some(1)),
	];
	if !sidebar_cached {
		r.push(el(E::Div, base + 3, Some(2), &["app", "sidebar"]));
		r.push(el(E::Text, base + 4, Some(3), &[]));
		r.push(el(E::Svg, base + 5, Some(3), &[]));
	}
	frame(r)
}

fn keys(t: &LiveTree) -> Vec<u64> {
	fn walk(n: &bd_css::live::Node, v: &mut Vec<u64>) {
		v.push(n.key);
		n.children.iter().for_each(|c| walk(c, v));
	}
	let mut v = vec![];
	walk(t.root(), &mut v);
	v
}

#[test]
fn full_frame_builds_the_tree_and_folds_views() {
	let mut t = LiveTree::new(root_key(0));
	t.apply(&full(100, false));
	assert_eq!(t.len(), 5, "window root + app + sidebar + text + svg");
	let o = t.to_owned_tree();
	assert_eq!(count(&o, "div#app.root").unwrap(), 1, "Root view's classes on its root element");
	assert_eq!(count(&o, "#app > #sidebar.sidebar > text + svg").unwrap(), 1);
	assert_eq!(count(&o, r#"[view$="::Sidebar"]"#).unwrap(), 1);
	assert_eq!(t.stats.full, 1);
}

#[test]
fn keys_survive_new_arena_slots() {
	let mut a = LiveTree::new(root_key(0));
	a.apply(&full(100, false));
	let mut b = LiveTree::new(root_key(0));
	b.apply(&full(9000, false));
	assert_eq!(keys(&a), keys(&b));
	let mut c = LiveTree::new(root_key(1));
	c.apply(&full(100, false));
	assert!(keys(&a).iter().all(|k| !keys(&c).contains(k)), "windows never share keys");
}

#[test]
fn partial_frames_patch_in_place() {
	let mut t = LiveTree::new(root_key(0));
	t.apply(&full(100, false));
	let before = keys(&t);
	// an animation frame re-lays-out the svg leaf only
	let mut leaf = el(E::Svg, 105, None, &[]);
	leaf.bounds = Some([1.0, 2.0, 3.0, 4.0]);
	t.apply(&frame(vec![leaf]));
	assert_eq!(keys(&t), before, "structure and keys unchanged");
	assert_eq!((t.stats.partial, t.stats.patched, t.stats.unmatched), (1, 1, 0));
	let svg = &t.root().children[0].children[0].children[1];
	assert_eq!((svg.identity.kind, svg.bounds), (E::Svg, Some([1.0, 2.0, 3.0, 4.0])));
	// a re-laid-out subtree with a new child
	t.apply(&frame(vec![
		el(E::Div, 103, None, &["app", "sidebar"]),
		el(E::Text, 200, Some(0), &[]),
		el(E::Img, 201, Some(0), &[]),
	]));
	let o = t.to_owned_tree();
	assert_eq!(count(&o, "#sidebar > img").unwrap(), 1);
	assert_eq!(count(&o, "#sidebar > svg").unwrap(), 0);
	assert_eq!(count(&o, ".sidebar#sidebar").unwrap(), 1, "keeps the views it is the root of");
}

#[test]
fn reused_slots_of_other_elements_are_ignored() {
	let mut t = LiveTree::new(root_key(0));
	t.apply(&full(100, false));
	let before = keys(&t);
	// slot 104 was a text; now an img lives there (arena reused): ignore
	t.apply(&frame(vec![el(E::Img, 104, None, &[])]));
	// an unknown slot
	t.apply(&frame(vec![el(E::Div, 7777, None, &["x"])]));
	assert_eq!(keys(&t), before);
	assert_eq!(t.stats.unmatched, 2);
}

#[test]
fn cached_views_keep_their_subtree() {
	let mut t = LiveTree::new(root_key(0));
	t.apply(&full(100, false));
	let before = keys(&t);
	// full frame with new slots, Sidebar cached (drew nothing)
	t.apply(&full(500, true));
	assert_eq!(keys(&t), before, "same keys after grafting");
	let side = &t.root().children[0].children[0];
	assert!(side.reused);
	assert_eq!(side.children.len(), 2);
	let o = t.to_owned_tree();
	assert_eq!(count(&o, "#app > #sidebar > text").unwrap(), 1);
}

#[test]
fn moved_elements_update_bounds() {
	let mut t = LiveTree::new(root_key(0));
	t.apply(&full(100, false));
	t.apply(&Frame {
		records: vec![],
		moved: vec![(101, [0.0, 0.0, 800.0, 600.0]), (424242, [1.0; 4])],
		groups: vec![(103, "side".into()), (103, "side".into())],
		full: false,
	});
	assert_eq!(t.root().children[0].bounds, Some([0.0, 0.0, 800.0, 600.0]));
	assert_eq!(t.stats.moved, 1);
	assert_eq!(count(&t.to_owned_tree(), "#sidebar.side").unwrap(), 1, "groups of painted-only elements");
	assert_eq!(t.stats.grouped, 1);
}

#[test]
fn a_cached_root_view_is_not_a_full_frame() {
	let mut t = LiveTree::new(root_key(0));
	t.apply(&full(100, false));
	let before = keys(&t);
	// the root view is cached (draws nothing) and one leaf is re-laid-out
	t.apply(&frame(vec![view(ROOT, 900, None), el(E::Text, 104, None, &[])]));
	assert_eq!(keys(&t), before);
	assert_eq!((t.stats.full, t.stats.partial, t.stats.patched), (1, 1, 1));
}

#[test]
fn standalone_views_deep_in_the_tree_patch_by_id_path() {
	let mut t = LiveTree::new(root_key(0));
	t.apply(&full(100, false));
	let before = keys(&t);
	// an animation leaf view drawn on its own, new arena slots, found by id path
	let mut v = view("mana_foundation::leaf::Leaf", 900, None);
	v.id_path = vec![IdPart::Other("view".into()), IdPart::Name("app".into()), IdPart::Other("view".into())];
	let mut d = el(E::Div, 901, Some(0), &["app", "sidebar"]);
	d.bounds = Some([5.0; 4]);
	t.apply(&frame(vec![v, d, el(E::Text, 902, Some(1), &[]), el(E::Svg, 903, Some(1), &[])]));
	assert_eq!((t.stats.full, t.stats.partial, t.stats.patched), (1, 1, 1));
	assert_eq!(keys(&t), before);
	assert_eq!(t.root().children[0].children[0].bounds, Some([5.0; 4]));
}

#[test]
fn a_new_window_root_element_rebuilds() {
	let mut t = LiveTree::new(root_key(0));
	t.apply(&full(100, false));
	// root element re-laid-out with a new arena slot and no id: fills the window
	let mut r = el(E::Div, 700, Some(0), &[]);
	r.bounds = Some([0.0, 0.0, 1200.0, 800.0]);
	t.apply(&frame(vec![view(ROOT, 699, None), r, el(E::Text, 701, Some(1), &[])]));
	assert_eq!(t.stats.full, 2);
	assert_eq!(count(&t.to_owned_tree(), "div.root > text").unwrap(), 1);
	// a window-sized deferred overlay is not a rebuild
	let mut d = el(E::Deferred, 750, Some(0), &[]);
	d.bounds = Some([0.0, 0.0, 1200.0, 800.0]);
	t.apply(&frame(vec![view(ROOT, 749, None), d]));
	assert_eq!((t.stats.full, t.stats.unmatched), (2, 1));
	// an unknown small leaf is not a rebuild: it goes into the div holding it
	let mut leaf = el(E::Div, 800, Some(0), &[]);
	leaf.bounds = Some([10.0, 10.0, 20.0, 20.0]);
	t.apply(&frame(vec![view(ROOT, 799, None), leaf]));
	assert_eq!((t.stats.full, t.stats.unmatched, t.stats.contained), (2, 1, 1));
}

#[test]
fn id_paths_place_subtrees_under_their_ancestors() {
	// frame nesting lost: #nav-back laid out at top level, but its id path
	// says it's inside #app-title
	let mut t = LiveTree::new(root_key(0));
	let mut title = el(E::Div, 2, Some(0), &["app-title"]);
	title.bounds = Some([0.0, 0.0, 1280.0, 32.0]);
	t.apply(&frame(vec![
		view(ROOT, 1, None),
		title,
		el(E::Div, 3, None, &["app-title", "nav-back"]),
		el(E::Svg, 4, Some(2), &[]),
	]));
	let o = t.to_owned_tree();
	assert_eq!(count(&o, "#app-title > #nav-back > svg").unwrap(), 1);
	// a later frame lays out a new id'd button at top level: attached, once
	for _ in 0..3 {
		t.apply(&frame(vec![view(ROOT, 9, None), el(E::Div, 10, Some(0), &["app-title", "help"])]));
	}
	assert_eq!(count(&t.to_owned_tree(), "#app-title > #help").unwrap(), 1);
	assert_eq!((t.stats.attached, t.stats.patched), (1, 2));
}

#[test]
fn idless_subtrees_go_into_the_div_containing_them_once() {
	let mut t = LiveTree::new(root_key(0));
	let mut body = el(E::Div, 2, Some(0), &["app-body"]);
	body.bounds = Some([0.0, 33.0, 1280.0, 768.0]);
	let mut btn = el(E::Div, 3, Some(1), &["app-body", "settings"]);
	btn.bounds = Some([322.0, 748.0, 32.0, 32.0]);
	t.apply(&frame(vec![view(ROOT, 1, None), body, btn]));
	for slot in [50, 60, 70] {
		// a new arena slot every frame, same element
		let mut icon = el(E::Svg, slot, None, &[]);
		icon.bounds = Some([330.0, 756.0, 16.0, 16.0]);
		t.apply(&frame(vec![view(ROOT, slot - 1, None), icon]));
	}
	assert_eq!(count(&t.to_owned_tree(), "#settings > svg").unwrap(), 1);
	// (placed once, then found in place)
	assert_eq!((t.stats.contained, t.stats.patched), (1, 2));
}

#[test]
fn components_are_attributes_on_the_element_they_render() {
	let mut t = LiveTree::new(root_key(0));
	// Root view → div#app → [div rendered by Sidebar (a typed view) and two
	// nested components: ListRow renders Avatar renders img]
	let mut row = el(E::Div, 0x20, Some(1), &[]);
	row.views = vec![SIDEBAR.into()];
	let mut img = el(E::Img, 0x30, Some(2), &[]);
	img.components = vec![
		"mana_gpui::components::list_row::ListRow".into(),
		"mana_gpui::components::avatar::Avatar".into(),
	];
	t.apply(&frame(vec![view(ROOT, 0x01, None), el(E::Div, 0x10, Some(0), &["app"]), row, img]));
	let tree = t.to_owned_tree();
	// views give a short class; components only the attribute (innermost)
	assert_eq!(count(&tree, "div.sidebar > img[component$=\"::Avatar\"]"), Ok(1));
	assert_eq!(count(&tree, ".avatar, .list-row, .components, .ui"), Ok(0));
	assert_eq!(count(&tree, "img[component=\"mana_gpui::components::avatar::Avatar\"]"), Ok(1));
}

fn custom(ty: &str, slot: usize, parent: Option<u32>) -> Record {
	Record {
		kind: RecordKind::Custom(ty.into()),
		slot,
		parent,
		id_path: vec![],
		groups: vec![],
		bounds: None,
		components: vec![],
		views: vec![],
		text: None,
		entity: None,
		parent_slot: None,
		layout_sig: 0,
	}
}

#[test]
fn custom_wrappers_fold_and_names_land_on_their_own_elements() {
	// like a DM row (2233): a typed view whose render returns a ListItem
	// component, drawn as a one-child wrapper around a hosted container with
	// an Avatar (img) and a DisplayName (text)
	let mut t = LiveTree::new(root_key(0));
	let mut press = custom("mana_html::gpui_backend::PressHost", 0x20, Some(1));
	press.views = vec!["discord_desktop::ui::sidebar::dm_row_view::DmRowView".into()];
	press.components = vec!["mana_html::hosted::ListItem".into()];
	let host = custom("mana_html::hosted::Hosted", 0x21, Some(2));
	let mut img = el(E::Img, 0x30, Some(3), &[]);
	img.components = vec!["mana_gpui::components::avatar::Avatar".into()];
	let mut txt = custom("mana_html::one_text::OneText", 0x31, Some(3));
	txt.components = vec!["discord_desktop_features_ui::features_ui::display_name::DisplayName".into()];
	t.apply(&frame(vec![
		view(ROOT, 0x01, None),
		el(E::Div, 0x10, Some(0), &["app"]),
		press,
		host,
		img,
		txt,
	]));
	let tree = t.to_owned_tree();
	// the wrapper folded into the hosted container: one node with both
	assert_eq!(count(&tree, "div.dm-row-view[component$=\"::ListItem\"]"), Ok(1));
	assert_eq!(count(&tree, ".dm-row-view > img[component$=\"::Avatar\"]"), Ok(1));
	// a custom leaf is a node, tagged from its type
	assert_eq!(count(&tree, ".dm-row-view > text[component$=\"::DisplayName\"]"), Ok(1));
	assert_eq!(count(&tree, "[element=\"mana_html::hosted::Hosted\"] > [element$=\"::OneText\"]"), Ok(1));
}

#[test]
fn components_never_count_as_views() {
	let mut t = LiveTree::new(root_key(0));
	let mut wrap = custom("mana_gpui::components::selectable::DocScope", 0x20, Some(2));
	wrap.components = vec!["mana_gpui::components::clickable::Clickable".into()];
	let mut txt = el(E::Text, 0x30, Some(3), &[]);
	txt.components = vec!["mana_gpui::components::text::Text".into()];
	t.apply(&frame(vec![
		view(ROOT, 0x01, None),
		el(E::Div, 0x10, Some(0), &["app"]),
		view(SIDEBAR, 0x11, Some(1)),
		wrap,
		el(E::Div, 0x21, Some(3), &[]),
		txt,
	]));
	fn walk(n: &bd_css::live::Node, out: &mut Vec<(Vec<String>, Vec<String>)>) {
		out.push((n.identity.views.clone(), n.identity.components.clone()));
		n.children.iter().for_each(|c| walk(c, out));
	}
	let mut all = vec![];
	walk(t.root(), &mut all);
	for (v, c) in &all {
		assert!(!v.iter().any(|x| c.contains(x)), "views {v:?} vs components {c:?}");
	}
	assert!(all.iter().any(|(_, c)| c.iter().any(|x| x.ends_with("::Clickable"))), "{all:?}");
}

#[test]
fn a_component_wrapped_in_an_any_view_is_a_component() {
	let mut t = LiveTree::new(root_key(0));
	let mut d = el(E::Div, 0x20, Some(1), &[]);
	d.components = vec!["mana_gpui::components::clickable::Clickable".into()];
	t.apply(&frame(vec![
		view(ROOT, 0x01, None),
		view("mana_gpui::components::clickable::Clickable", 0x02, Some(0)),
		d,
	]));
	let n = &t.root().children[0];
	assert_eq!(n.identity.components, ["mana_gpui::components::clickable::Clickable"]);
	assert_eq!(n.identity.views, [ROOT], "{:?}", n.identity);
}

#[test]
fn layout_boxes_without_elements_group_their_content() {
	// like the DM list (2233): a VirtualList element lays out rows on its
	// own; each row is only a layout box (mana_html) around an icon wrapper
	// and a label, and the records hang flat off the list
	let svg_wrap = custom("mana_html::gpui_backend::IdScope", 0x40, Some(2));
	let mut svg = el(E::Svg, 0x41, Some(3), &[]);
	svg.bounds = Some([89.0, 149.0, 20.0, 20.0]);
	let mut label = el(E::Text, 0x42, Some(2), &[]);
	label.text = Some("Friends".into());
	let mut svg2 = el(E::Svg, 0x51, Some(2), &[]);
	svg2.bounds = Some([89.0, 189.0, 20.0, 20.0]);
	let mut label2 = el(E::Text, 0x52, Some(2), &[]);
	label2.text = Some("Nitro".into());
	let mut list = custom("mana_html::virtual_list::VirtualList", 0x20, Some(1));
	list.id_path = vec![IdPart::Name("dm-list".into())];
	let recs = vec![
		view(ROOT, 0x01, None),
		el(E::Div, 0x10, Some(0), &["app"]),
		list,
		svg_wrap,
		svg,
		label,
		svg2,
		label2,
	];
	// layout ids: list 100; row boxes 200 (Friends) and 300 (Nitro), each a
	// layout root of its own (laid out by the list); IdScope shares the
	// svg's node
	let nodes = vec![
		LayoutNode {
			id: 11,
			children: vec![],
			sig: 0,
		},
		LayoutNode {
			id: 12,
			children: vec![],
			sig: 0,
		},
		LayoutNode {
			id: 200,
			children: vec![11, 12],
			sig: 0,
		},
		LayoutNode {
			id: 21,
			children: vec![],
			sig: 0,
		},
		LayoutNode {
			id: 22,
			children: vec![],
			sig: 0,
		},
		LayoutNode {
			id: 300,
			children: vec![21, 22],
			sig: 0,
		},
		LayoutNode {
			id: 100,
			children: vec![],
			sig: 0,
		},
		LayoutNode {
			id: 1,
			children: vec![100],
			sig: 0,
		},
	];
	let el_node = vec![None, Some(1), Some(100), Some(11), Some(11), Some(12), Some(21), Some(22)];
	let recs = regroup(recs, &nodes, &el_node);
	let mut t = LiveTree::new(root_key(0));
	t.apply(&frame(recs));
	let tree = t.to_owned_tree();
	// one box per row (no element of its own), holding its icon and its label
	assert_eq!(count(&tree, "#dm-list > box"), Ok(2), "{:#?}", t.root());
	assert_eq!(count(&tree, "#dm-list > box > svg"), Ok(2));
	assert_eq!(count(&tree, "#dm-list > box > text"), Ok(2));
	assert_eq!(count(&tree, "#dm-list > svg, #dm-list > text"), Ok(0));
	// the row's bounds: what it contains
	let row = &t.root().children[0].children[0].children[0];
	assert_eq!(row.bounds, Some([89.0, 149.0, 20.0, 20.0]), "{row:#?}");
}

#[test]
fn anonymous_boxes_around_one_thing_fold_away() {
	// list > box > box > [icon, label]: the outer box wraps one thing
	let mut list = el(E::Div, 0x20, Some(1), &["list"]);
	list.id_path = vec![IdPart::Name("list".into())];
	let icon = el(E::Svg, 0x41, Some(2), &[]);
	let label = el(E::Text, 0x42, Some(2), &[]);
	let recs = vec![view(ROOT, 0x01, None), el(E::Div, 0x10, Some(0), &["app"]), list, icon, label];
	let nodes = vec![
		LayoutNode {
			id: 11,
			children: vec![],
			sig: 0,
		},
		LayoutNode {
			id: 12,
			children: vec![],
			sig: 0,
		},
		LayoutNode {
			id: 201,
			children: vec![11, 12],
			sig: 0,
		},
		LayoutNode {
			id: 200,
			children: vec![201],
			sig: 0,
		},
		LayoutNode {
			id: 100,
			children: vec![],
			sig: 0,
		},
	];
	let recs = regroup(recs, &nodes, &[None, None, Some(100), Some(11), Some(12)]);
	let mut t = LiveTree::new(root_key(0));
	t.apply(&frame(recs));
	let tree = t.to_owned_tree();
	assert_eq!(count(&tree, "#list > box > svg + text"), Ok(1), "{:#?}", t.root());
	assert_eq!(count(&tree, "#list > box > box"), Ok(0));
}

#[test]
fn a_view_with_several_children_is_their_container() {
	// like the Friends row (2233): ListItem wrapped in an AnyView; its root
	// is a layout box (no element) holding the icon and the label
	let mut list = el(E::Div, 0x20, Some(1), &["dm-list"]);
	list.id_path = vec![IdPart::Name("dm-list".into())];
	let row = view("mana_html::hosted::list_item::ListItem", 0x30, Some(2));
	let wrap = custom("mana_html::gpui_backend::IdScope", 0x31, Some(3));
	let icon = el(E::Svg, 0x32, Some(4), &[]);
	let mut label = el(E::Text, 0x33, Some(3), &[]);
	label.text = Some("Friends".into());
	let recs = vec![view(ROOT, 0x01, None), el(E::Div, 0x10, Some(0), &["app"]), list, row, wrap, icon, label];
	let nodes = vec![
		LayoutNode {
			id: 26,
			children: vec![],
			sig: 0,
		},
		LayoutNode {
			id: 25,
			children: vec![26],
			sig: 0,
		},
		LayoutNode {
			id: 24,
			children: vec![],
			sig: 0,
		},
		LayoutNode {
			id: 23,
			children: vec![24],
			sig: 0,
		},
		LayoutNode {
			id: 22,
			children: vec![23],
			sig: 0,
		},
		LayoutNode {
			id: 21,
			children: vec![25, 22],
			sig: 0,
		},
		LayoutNode {
			id: 42,
			children: vec![],
			sig: 0,
		},
	];
	let recs = regroup(recs, &nodes, &[None, None, Some(42), Some(21), Some(25), Some(26), Some(24)]);
	let mut t = LiveTree::new(root_key(0));
	t.apply(&frame(recs));
	let tree = t.to_owned_tree();
	assert_eq!(count(&tree, "#dm-list > div.list-item > svg"), Ok(1), "{:#?}", t.root());
	assert_eq!(count(&tree, "#dm-list > div.list-item > text"), Ok(1));
	assert_eq!(count(&tree, "#dm-list > svg, #dm-list > text"), Ok(0));
}

#[test]
fn children_go_into_the_innermost_of_a_wrapper_chain() {
	// a header button (2233): Clickable (AnyView) → DocScope → div#more, all
	// one layout node; the icon's node is that node's child
	let mut list = el(E::Div, 0x20, Some(1), &["hdr"]);
	list.id_path = vec![IdPart::Name("hdr".into())];
	let v = view("mana_gpui::components::clickable::Clickable", 0x30, Some(2));
	let w = custom("mana_gpui::components::selectable::DocScope", 0x31, Some(3));
	let mut d = el(E::Div, 0x32, Some(4), &[]);
	d.id_path = vec![IdPart::Name("more".into())];
	let icon = el(E::Svg, 0x33, Some(3), &[]); // hung off the view by the hooks
	let recs = vec![view(ROOT, 0x01, None), el(E::Div, 0x10, Some(0), &["app"]), list, v, w, d, icon];
	let nodes = vec![
		LayoutNode {
			id: 51,
			children: vec![],
			sig: 0,
		},
		LayoutNode {
			id: 50,
			children: vec![51],
			sig: 0,
		},
		LayoutNode {
			id: 40,
			children: vec![50],
			sig: 0,
		},
	];
	let recs = regroup(recs, &nodes, &[None, None, Some(40), Some(50), Some(50), Some(50), Some(51)]);
	let mut t = LiveTree::new(root_key(0));
	t.apply(&frame(recs));
	let tree = t.to_owned_tree();
	assert_eq!(count(&tree, "#hdr > div#more > svg"), Ok(1), "{:#?}", t.root());
}

#[test]
fn a_partial_frame_still_patches_after_regrouping() {
	// full frame: root view > div#app > div#side > svg
	let mut side = el(E::Div, 0x20, Some(1), &["app", "side"]);
	side.bounds = Some([0.0, 0.0, 100.0, 100.0]);
	let mut t = LiveTree::new(root_key(0));
	let full = vec![
		view(ROOT, 0x01, None),
		el(E::Div, 0x10, Some(0), &["app"]),
		side,
		el(E::Svg, 0x30, Some(2), &[]),
	];
	let nodes = vec![
		LayoutNode {
			id: 3,
			children: vec![],
			sig: 0,
		},
		LayoutNode {
			id: 2,
			children: vec![3],
			sig: 0,
		},
		LayoutNode {
			id: 1,
			children: vec![2],
			sig: 0,
		},
		LayoutNode {
			id: 9,
			children: vec![1],
			sig: 0,
		},
	];
	t.apply(&frame(regroup(full, &nodes, &[None, Some(1), Some(2), Some(3)])));
	// partial frame: only div#side again (its layout node now sits under a
	// fresh layout root with no element), with new bounds
	let mut side2 = el(E::Div, 0x20, None, &["app", "side"]);
	side2.bounds = Some([5.0, 5.0, 90.0, 90.0]);
	let part = vec![side2, el(E::Svg, 0x30, Some(0), &[])];
	let nodes2 = vec![
		LayoutNode {
			id: 13,
			children: vec![],
			sig: 0,
		},
		LayoutNode {
			id: 12,
			children: vec![13],
			sig: 0,
		},
		LayoutNode {
			id: 77,
			children: vec![12],
			sig: 0,
		},
	];
	t.apply(&frame(regroup(part, &nodes2, &[Some(12), Some(13)])));
	assert_eq!(t.stats.unmatched, 0, "{:?}", t.stats);
	let tree = t.to_owned_tree();
	assert_eq!(count(&tree, "#side > svg"), Ok(1));
	assert_eq!(count(&tree, "box"), Ok(0), "{:#?}", t.root());
}

#[test]
fn a_root_view_holding_boxes_patches_in_later_frames() {
	// the window's root view lays out several layout boxes; the first frame
	// knows its name, later (cached) frames don't
	let mk = |name: Option<&str>, sb: f32| {
		let mut v = Record {
			kind: RecordKind::View(name.map(str::to_owned)),
			slot: 0x01,
			parent: None,
			id_path: vec![],
			groups: vec![],
			bounds: Some([0.0, 0.0, 800.0, 600.0]),
			components: vec![],
			views: vec![],
			text: None,
			entity: None,
			parent_slot: None,
			layout_sig: 0,
		};
		v.bounds = Some([0.0, 0.0, 800.0, 600.0]);
		let mut a = el(E::Div, 0x10, Some(0), &["a"]);
		a.bounds = Some([0.0, 0.0, 100.0, sb]);
		let mut b = el(E::Div, 0x11, Some(0), &["b"]);
		b.bounds = Some([100.0, 0.0, 100.0, 100.0]);
		let nodes = vec![
			LayoutNode {
				id: 2,
				children: vec![],
				sig: 0,
			},
			LayoutNode {
				id: 3,
				children: vec![],
				sig: 0,
			},
			LayoutNode {
				id: 5,
				children: vec![2],
				sig: 0,
			},
			LayoutNode {
				id: 6,
				children: vec![3],
				sig: 0,
			},
			LayoutNode {
				id: 1,
				children: vec![5, 6],
				sig: 0,
			},
		];
		regroup(vec![v, a, b], &nodes, &[Some(1), Some(2), Some(3)])
	};
	let mut t = LiveTree::new(root_key(0));
	t.apply(&frame(mk(Some(ROOT), 50.0)));
	t.apply(&frame(mk(None, 70.0)));
	assert_eq!(t.stats.unmatched, 0, "{:?}", t.stats);
	let tree = t.to_owned_tree();
	assert_eq!(count(&tree, "#a"), Ok(1), "{:#?}", t.root());
	// the later frame's bounds arrived
	fn find<'a>(n: &'a bd_css::live::Node, id: &str) -> Option<&'a bd_css::live::Node> {
		if n.identity.own_id().and_then(IdPart::name) == Some(id) {
			return Some(n);
		}
		n.children.iter().find_map(|c| find(c, id))
	}
	assert_eq!(find(t.root(), "a").and_then(|n| n.bounds), Some([0.0, 0.0, 100.0, 70.0]));
}

#[test]
fn a_cached_view_container_is_grafted_back() {
	// frame 1: root > div#app > Sidebar view laying out two things
	let mut t = LiveTree::new(root_key(0));
	let side = view(SIDEBAR, 0x20, Some(1));
	let a = el(E::Svg, 0x21, Some(2), &[]);
	let b = el(E::Text, 0x22, Some(2), &[]);
	t.apply(&frame(vec![view(ROOT, 0x01, None), el(E::Div, 0x10, Some(0), &["app"]), side, a, b]));
	assert_eq!(count(&t.to_owned_tree(), "#app > div.sidebar > svg + text"), Ok(1), "{:#?}", t.root());
	// frame 2: the root is laid out again, the sidebar is cached (draws nothing)
	t.apply(&frame(vec![
		view(ROOT, 0x01, None),
		el(E::Div, 0x10, Some(0), &["app"]),
		view(SIDEBAR, 0x20, Some(1)),
	]));
	assert_eq!(count(&t.to_owned_tree(), "#app > div.sidebar > svg + text"), Ok(1), "{:#?}", t.root());
}

#[test]
fn a_cached_view_without_a_readable_name_is_grafted_back() {
	let mut t = LiveTree::new(root_key(0));
	t.apply(&frame(vec![
		view(ROOT, 0x01, None),
		el(E::Div, 0x10, Some(0), &["app"]),
		view(SIDEBAR, 0x20, Some(1)),
		el(E::Div, 0x21, Some(2), &["side"]),
	]));
	assert_eq!(count(&t.to_owned_tree(), "#side"), Ok(1));
	// the root is laid out again; the sidebar is cached and its name unknown
	let mut cached = view(SIDEBAR, 0x20, Some(1));
	cached.kind = RecordKind::View(None);
	t.apply(&frame(vec![view(ROOT, 0x01, None), el(E::Div, 0x10, Some(0), &["app"]), cached]));
	assert_eq!(count(&t.to_owned_tree(), "#side"), Ok(1), "{:#?}", t.root());
}

#[test]
fn an_outer_cached_view_of_a_chain_is_grafted_back() {
	// Frame → Workspace → div#body (views nest over one element)
	let ws = "discord_desktop::workspace::Workspace";
	let mut t = LiveTree::new(root_key(0));
	t.apply(&frame(vec![
		view(ROOT, 0x01, None),
		view(ws, 0x02, Some(0)),
		el(E::Div, 0x10, Some(1), &["body"]),
		el(E::Div, 0x11, Some(2), &["side"]),
	]));
	assert_eq!(count(&t.to_owned_tree(), "#body > #side"), Ok(1));
	// later: the root is laid out again and the OUTER view (ROOT) is cached
	let mut cached = view(ROOT, 0x01, None);
	cached.kind = RecordKind::View(None);
	let mut t2 = t;
	t2.apply(&frame(vec![cached]));
	assert_eq!(count(&t2.to_owned_tree(), "#body > #side"), Ok(1), "{:#?}", t2.root());
}

#[test]
fn a_partial_redraw_from_the_root_view_does_not_wipe_the_window() {
	let mut t = LiveTree::new(root_key(0));
	let mut a = el(E::Div, 0x10, Some(0), &["a"]);
	a.bounds = Some([0.0, 0.0, 800.0, 600.0]);
	let full = vec![
		view(ROOT, 0x01, None),
		a,
		el(E::Div, 0x11, Some(1), &["side"]),
		el(E::Div, 0x12, Some(1), &["panel"]),
		el(E::Div, 0x13, Some(1), &["chat"]),
	];
	t.apply(&frame(full));
	assert_eq!(count(&t.to_owned_tree(), "#side, #panel, #chat"), Ok(3));
	// a redraw that starts at the root view but re-lays out two areas only
	let mut v = view(ROOT, 0x01, None);
	v.kind = RecordKind::View(None);
	let part = vec![v, el(E::Div, 0x12, Some(0), &["panel"]), el(E::Div, 0x13, Some(0), &["chat"])];
	t.apply(&frame(part));
	assert_eq!(count(&t.to_owned_tree(), "#side, #panel, #chat"), Ok(3), "{:#?}", t.root());
}

#[test]
fn a_layout_box_under_folded_wrappers_takes_the_innermost_ones_bounds() {
	// a DM row (2233): view DmRowView > ListItem wrapper > layout box
	// (content, sized to a short name) > avatar + label
	let mut list = el(E::Div, 0x20, Some(1), &["list"]);
	list.bounds = Some([73.0, 131.0, 302.0, 620.0]);
	let mut row = view("discord_desktop::ui::sidebar::dm_row_view::DmRowView", 0x30, Some(2));
	row.bounds = Some([73.0, 436.0, 294.0, 44.0]);
	let mut item = custom("mana_html::hosted::list_item::ListItem", 0x31, Some(3));
	item.bounds = Some([81.0, 437.0, 286.0, 42.0]);
	let mut content = el(E::Box, 0x32, Some(4), &[]);
	content.bounds = Some([89.0, 440.0, 159.0, 36.0]);
	let mut avatar = el(E::Img, 0x33, Some(5), &[]);
	avatar.bounds = Some([89.0, 442.0, 32.0, 32.0]);
	let mut label = el(E::Text, 0x34, Some(5), &[]);
	label.bounds = Some([133.0, 440.0, 115.0, 20.0]);
	let recs = vec![
		view(ROOT, 0x01, None),
		el(E::Div, 0x10, Some(0), &["app"]),
		list,
		row,
		item,
		content,
		avatar,
		label,
	];
	let mut t = LiveTree::new(root_key(0));
	t.apply(&frame(recs));
	fn find(n: &bd_css::live::Node, kind: E) -> Option<&bd_css::live::Node> {
		if n.identity.kind == kind {
			return Some(n);
		}
		n.children.iter().find_map(|c| find(c, kind))
	}
	let row = find(t.root(), E::Box).unwrap_or_else(|| panic!("{:#?}", t.root()));
	assert_eq!(row.bounds, Some([81.0, 437.0, 286.0, 42.0]), "{row:#?}");
	// an element keeps its own
	assert_eq!(find(row, E::Img).and_then(|n| n.bounds), Some([89.0, 442.0, 32.0, 32.0]));
}

#[test]
fn a_cached_view_grafts_onto_the_content_it_drew_inside_its_box() {
	// full frame: list > DmRowView (folded) > ListItem (folded) > box row
	let row = |slot: usize, y: f32| {
		let mut v = view("discord_desktop::ui::sidebar::dm_row_view::DmRowView", slot, Some(2));
		v.bounds = Some([73.0, y, 294.0, 44.0]);
		let mut item = custom("mana_html::hosted::list_item::ListItem", slot + 1, None);
		item.bounds = Some([81.0, y + 1.0, 286.0, 42.0]);
		let mut content = el(E::Box, slot + 2, None, &[]);
		content.bounds = Some([89.0, y + 4.0, 159.0, 36.0]);
		let mut a = el(E::Img, slot + 3, None, &[]);
		a.bounds = Some([89.0, y + 6.0, 32.0, 32.0]);
		let mut t = el(E::Text, slot + 4, None, &[]);
		t.bounds = Some([133.0, y + 4.0, 115.0, 20.0]);
		vec![v, item, content, a, t]
	};
	let mut list = el(E::Div, 0x20, Some(1), &["list"]);
	list.bounds = Some([73.0, 131.0, 302.0, 620.0]);
	let mut recs = vec![view(ROOT, 0x01, None), el(E::Div, 0x10, Some(0), &["app"]), list];
	for (k, y) in [(0x100usize, 348.0f32), (0x200, 392.0)] {
		let base = recs.len() as u32;
		let mut r = row(k, y);
		r[1].parent = Some(base);
		r[2].parent = Some(base + 1);
		r[3].parent = Some(base + 2);
		r[4].parent = Some(base + 2);
		recs.extend(r);
	}
	let mut t = LiveTree::new(root_key(0));
	t.apply(&frame(recs.clone()));
	let before = t.to_owned_tree();
	assert_eq!(count(&before, "#list > box > img"), Ok(2), "{:#?}", t.root());
	// partial frame from the root: both rows cached (their view elements
	// draw nothing)
	let mut recs2 = vec![view(ROOT, 0x01, None), el(E::Div, 0x10, Some(0), &["app"])];
	let mut list = el(E::Div, 0x20, Some(1), &["list"]);
	list.bounds = Some([73.0, 131.0, 302.0, 620.0]);
	recs2.push(list);
	for (k, y) in [(0x300usize, 348.0f32), (0x400, 392.0)] {
		let mut v = view("discord_desktop::ui::sidebar::dm_row_view::DmRowView", k, Some(2));
		v.bounds = Some([73.0, y, 294.0, 44.0]);
		recs2.push(v);
	}
	t.apply(&frame(recs2));
	let after = t.to_owned_tree();
	// the rows keep their content and their box
	assert_eq!(count(&after, "#list > box > img"), Ok(2), "{:#?}", t.root());
	fn boxes(n: &bd_css::live::Node, out: &mut Vec<Option<[f32; 4]>>) {
		if n.identity.kind == E::Box {
			out.push(n.bounds);
		}
		n.children.iter().for_each(|c| boxes(c, out));
	}
	let mut rows = vec![];
	boxes(t.root(), &mut rows);
	assert_eq!(
		rows,
		vec![Some([81.0, 349.0, 286.0, 42.0]), Some([81.0, 393.0, 286.0, 42.0])],
		"{:#?}",
		t.root()
	);
}

#[test]
fn an_unnamed_cached_view_grafts_onto_what_was_drawn_in_its_box() {
	// full frame: list > row (a view whose name isn't known) > div > text
	let mut list = el(E::Div, 0x20, Some(1), &["list"]);
	list.bounds = Some([375.0, 131.0, 905.0, 620.0]);
	let mut row = Record {
		kind: RecordKind::View(None),
		..view("x", 0x30, Some(2))
	};
	row.bounds = Some([375.0, 436.0, 905.0, 30.0]);
	let mut d = el(E::Div, 0x31, Some(3), &[]);
	d.bounds = Some([375.0, 436.0, 889.0, 30.0]);
	d.components = vec!["discord_desktop_message_row::chat::tree_row::Lowered".into()];
	let mut t1 = el(E::Text, 0x32, Some(4), &[]);
	t1.bounds = Some([450.0, 440.0, 100.0, 22.0]);
	let mut d2 = el(E::Div, 0x33, Some(3), &[]);
	d2.bounds = Some([375.0, 436.0, 10.0, 30.0]);
	let recs = vec![view(ROOT, 0x01, None), el(E::Div, 0x10, Some(0), &["app"]), list, row, d, t1, d2];
	let mut t = LiveTree::new(root_key(0));
	t.apply(&frame(recs));
	assert_eq!(count(&t.to_owned_tree(), "[component$=\"::Lowered\"]"), Ok(1), "{:#?}", t.root());
	// partial frame: the row is cached (its view element draws nothing)
	let mut list = el(E::Div, 0x20, Some(1), &["list"]);
	list.bounds = Some([375.0, 131.0, 905.0, 620.0]);
	let mut row = Record {
		kind: RecordKind::View(None),
		..view("x", 0x40, Some(2))
	};
	row.bounds = Some([375.0, 436.0, 905.0, 30.0]);
	t.apply(&frame(vec![view(ROOT, 0x01, None), el(E::Div, 0x10, Some(0), &["app"]), list, row]));
	assert_eq!(count(&t.to_owned_tree(), "[component$=\"::Lowered\"]"), Ok(1), "{:#?}", t.root());
}

#[test]
fn a_kept_list_laying_out_its_items_again_gets_them_as_its_children() {
	// full frame: list > two rows
	let mut list = el(E::Div, 0x20, Some(1), &["list"]);
	list.bounds = Some([375.0, 131.0, 905.0, 620.0]);
	let row = |slot: usize, y: f32, parent: Option<u32>| {
		let mut r = el(E::Div, slot, parent, &[]);
		r.bounds = Some([375.0, y, 889.0, 30.0]);
		r.components = vec!["discord_desktop_message_row::chat::tree_row::Lowered".into()];
		r
	};
	let recs = vec![
		view(ROOT, 0x01, None),
		el(E::Div, 0x10, Some(0), &["app"]),
		list,
		row(0x30, 406.0, Some(2)),
		row(0x31, 436.0, Some(2)),
	];
	let mut t = LiveTree::new(root_key(0));
	t.apply(&frame(recs));
	assert_eq!(count(&t.to_owned_tree(), "#list > [component$=\"::Lowered\"]"), Ok(2), "{:#?}", t.root());
	// scrolled a little: the list (kept) lays out its items again, lower
	for k in 1..4 {
		let dy = 6.0 * k as f32;
		let mut a = row(0x40, 406.0 + dy, None);
		a.parent_slot = Some(0x20);
		let mut b = row(0x41, 436.0 + dy, None);
		b.parent_slot = Some(0x20);
		t.apply(&frame(vec![a, b]));
	}
	let tree = t.to_owned_tree();
	assert_eq!(count(&tree, "[component$=\"::Lowered\"]"), Ok(2), "{:#?}", t.root());
	assert_eq!(count(&tree, "#list > [component$=\"::Lowered\"]"), Ok(2));
	// one item changes (hover): only it is laid out again; the other stays
	let mut a = row(0x50, 424.0, None);
	a.parent_slot = Some(0x20);
	t.apply(&frame(vec![a]));
	assert_eq!(count(&t.to_owned_tree(), "#list > [component$=\"::Lowered\"]"), Ok(2), "{:#?}", t.root());
}

#[test]
fn a_patched_subtree_keeps_the_component_that_rendered_it() {
	// a message row: a component's div, re-laid out on its own later (an
	// animation inside it) without the component rendering again
	let mut list = el(E::Div, 0x20, Some(1), &["list"]);
	list.bounds = Some([375.0, 131.0, 905.0, 620.0]);
	let mut row = el(E::Div, 0x30, Some(2), &["list", "row-1"]);
	row.components = vec!["discord_desktop_message_row::chat::tree_row::Lowered".into()];
	row.bounds = Some([375.0, 34.0, 889.0, 330.0]);
	let mut t = LiveTree::new(root_key(0));
	t.apply(&frame(vec![view(ROOT, 0x01, None), el(E::Div, 0x10, Some(0), &["app"]), list, row]));
	assert_eq!(count(&t.to_owned_tree(), "[component$=\"::Lowered\"]"), Ok(1), "{:#?}", t.root());
	// partial frame: the row's div again, no component around it
	let mut again = el(E::Div, 0x40, None, &["list", "row-1"]);
	again.bounds = Some([375.0, 34.0, 889.0, 330.0]);
	t.apply(&frame(vec![again]));
	assert_eq!(count(&t.to_owned_tree(), "[component$=\"::Lowered\"]"), Ok(1), "{:#?}", t.root());
}

#[test]
fn a_row_redrawn_at_a_new_size_replaces_itself() {
	const ROW: &str = "discord_desktop::chat::row_view::RowView";
	let mut t = LiveTree::new(root_key(0));
	let mut f = full(100, false);
	let mut list = el(E::Div, 110, Some(1), &[]);
	list.bounds = Some([0.0, 100.0, 900.0, 600.0]);
	f.records.push(list);
	let li = f.records.len() as u32 - 1;
	f.records.push(view(ROW, 111, Some(li)));
	let mut row = el(E::Div, 112, Some(li + 1), &[]);
	row.bounds = Some([0.0, 100.0, 900.0, 300.0]);
	f.records.push(row);
	t.apply(&f);
	let rows = |t: &LiveTree| count(&t.to_owned_tree(), "div.row-view").unwrap();
	assert_eq!(rows(&t), 1);
	// hovered: redrawn on its own, taller and starting above the list
	let mut tall = el(E::Div, 212, Some(0), &[]);
	tall.bounds = Some([0.0, 82.0, 900.0, 318.0]);
	t.apply(&frame(vec![view(ROW, 211, None), tall]));
	assert_eq!(rows(&t), 1, "the row took its old place");
	// and back
	let mut back = el(E::Div, 312, Some(0), &[]);
	back.bounds = Some([0.0, 100.0, 900.0, 300.0]);
	t.apply(&frame(vec![view(ROW, 311, None), back]));
	assert_eq!(rows(&t), 1);
	assert_eq!(count(&t.to_owned_tree(), "div#app div.row-view").unwrap(), 1, "still inside the app");
	assert_eq!(t.stats.unmatched, 0);
}

#[test]
fn a_list_item_laid_out_again_from_a_cached_view_keeps_its_names() {
	const ROW: &str = "discord_desktop::ui::sidebar::dm_row_view::DmRowView";
	let mut t = LiveTree::new(root_key(0));
	let mut f = full(100, false);
	let mut list = el(E::Div, 110, Some(1), &[]);
	list.bounds = Some([0.0, 100.0, 300.0, 600.0]);
	f.records.push(list);
	let li = f.records.len() as u32 - 1;
	f.records.push(view(ROW, 111, Some(li)));
	let mut row = el(E::Div, 112, Some(li + 1), &[]);
	row.bounds = Some([0.0, 100.0, 300.0, 42.0]);
	f.records.push(row);
	t.apply(&f);
	assert_eq!(count(&t.to_owned_tree(), "div.dm-row-view").unwrap(), 1);
	// hover ends: the list lays the item out again; its view is cached, so
	// no render names it this time
	let mut again = el(E::Div, 212, None, &[]);
	again.bounds = Some([0.0, 100.0, 300.0, 42.0]);
	again.parent_slot = Some(110);
	t.apply(&frame(vec![again]));
	assert_eq!(count(&t.to_owned_tree(), "div.dm-row-view").unwrap(), 1, "still the DM row");
}

#[test]
fn a_cached_row_drawn_again_as_a_plain_box_replaces_itself() {
	const ROW: &str = "discord_desktop::ui::sidebar::dm_row_view::DmRowView";
	let mut t = LiveTree::new(root_key(0));
	let mut f = full(100, false);
	let mut list = el(E::Div, 110, Some(1), &[]);
	list.bounds = Some([0.0, 100.0, 300.0, 600.0]);
	f.records.push(list);
	let li = f.records.len() as u32 - 1;
	f.records.push(view(ROW, 111, Some(li)));
	let mut row = el(E::Div, 112, Some(li + 1), &[]);
	row.bounds = Some([0.0, 100.0, 300.0, 42.0]);
	row.components = vec!["mana_html::hosted::list_item::ListItem".into()];
	f.records.push(row);
	t.apply(&f);
	let before = t.len();
	// drawn on its own, a layout box with fewer names this time
	let mut again = el(E::Box, 212, None, &[]);
	again.bounds = Some([0.0, 100.0, 300.0, 42.0]);
	t.apply(&frame(vec![again]));
	let o = t.to_owned_tree();
	assert_eq!(count(&o, ".dm-row-view").unwrap(), 1, "still the DM row");
	assert_eq!(t.len(), before, "one row, not two");
	let mut named = el(E::Box, 312, None, &[]);
	named.bounds = Some([0.0, 100.0, 300.0, 42.0]);
	named.components = vec!["mana_html::hosted::list_item::ListItem".into()];
	t.apply(&frame(vec![named]));
	let o = t.to_owned_tree();
	assert_eq!(
		count(&o, ".dm-row-view[component$=\"::ListItem\"]").unwrap(),
		1,
		"named by fewer of its views: still the DM row"
	);
	assert_eq!(t.len(), before, "one row, not two");
	let o = t.to_owned_tree();
	assert_eq!(count(&o, ".dm-row-view").unwrap(), 1, "still the DM row");
	assert_eq!(t.len(), before, "one row, not two");
}

#[test]
fn a_refresh_that_draws_one_small_thing_keeps_the_tree() {
	let mut t = LiveTree::new(root_key(0));
	let mut f = full(100, false);
	for k in 0..20u32 {
		let mut c = el(E::Div, 200 + k as usize, Some(1), &[]);
		c.bounds = Some([0.0, k as f32 * 30.0, 300.0, 30.0]);
		f.records.push(c);
	}
	t.apply(&f);
	let before = t.len();
	// a refresh frame holding only an animated image
	let mut img = el(E::Img, 900, None, &[]);
	img.bounds = Some([5.0, 5.0, 20.0, 20.0]);
	t.apply(&Frame {
		records: vec![img],
		moved: vec![],
		groups: vec![],
		full: true,
	});
	assert!(t.len() >= before, "the tree is still there");
	assert_eq!(count(&t.to_owned_tree(), "div#app").unwrap(), 1);
}

#[test]
fn refreshes_that_each_draw_a_bit_less_dont_wear_the_tree_away() {
	let mut t = LiveTree::new(root_key(0));
	// a window root with 20 children
	let mut recs = vec![view(ROOT, 1, None), el(E::Div, 2, Some(0), &["app"])];
	for k in 0..20u32 {
		let mut c = el(E::Div, 10 + k as usize, Some(1), &[]);
		c.bounds = Some([0.0, k as f32 * 30.0, 300.0, 30.0]);
		recs.push(c);
	}
	t.apply(&frame(recs.clone()));
	let before = t.len();
	// refreshes holding the root and fewer children each time
	for keep in (8..20).rev() {
		let mut r = recs[..2 + keep].to_vec();
		for (i, x) in r.iter_mut().enumerate() {
			x.slot += 1000 * (21 - keep) + i;
		}
		t.apply(&Frame {
			records: r,
			moved: vec![],
			groups: vec![],
			full: true,
		});
	}
	assert!(t.len() * 2 >= before, "tree kept most of itself: {} of {before}", t.len());
}

#[test]
fn a_moved_address_now_used_by_another_element_moves_nothing() {
	let mut t = LiveTree::new(root_key(0));
	let mut f = full(100, false);
	let mut btn = el(E::Div, 150, Some(1), &[]);
	btn.bounds = Some([10.0, 700.0, 32.0, 32.0]);
	f.records.push(btn);
	t.apply(&f);
	// slot 150 is a 286×42 row this frame (GPUI reused the address)
	t.apply(&Frame {
		records: vec![],
		moved: vec![(150, [81.0, 437.0, 286.0, 42.0])],
		groups: vec![],
		full: false,
	});
	fn find(n: &bd_css::live::Node, slot: usize) -> Option<&bd_css::live::Node> {
		if n.slot == slot {
			return Some(n);
		}
		n.children.iter().find_map(|c| find(c, slot))
	}
	assert_eq!(find(t.root(), 150).and_then(|n| n.bounds), Some([10.0, 700.0, 32.0, 32.0]));
	// the same element moving (scrolled) does move
	t.apply(&Frame {
		records: vec![],
		moved: vec![(150, [10.0, 650.0, 32.0, 32.0])],
		groups: vec![],
		full: false,
	});
	assert_eq!(find(t.root(), 150).and_then(|n| n.bounds), Some([10.0, 650.0, 32.0, 32.0]));
}

#[test]
fn a_row_moved_up_is_put_back_where_it_was() {
	const ROW: &str = "discord_desktop::ui::sidebar::dm_row_view::DmRowView";
	let mut t = LiveTree::new(root_key(0));
	let mut f = full(100, false);
	let mut list = el(E::Div, 110, Some(1), &["app", "dm-list"]);
	list.bounds = Some([0.0, 100.0, 300.0, 600.0]);
	f.records.push(list);
	let li = f.records.len() as u32 - 1;
	f.records.push(view(ROW, 111, Some(li)));
	let mut row = el(E::Div, 112, Some(li + 1), &[]);
	row.bounds = Some([0.0, 400.0, 300.0, 42.0]);
	f.records.push(row);
	t.apply(&f);
	// redrawn 80pt higher (rows above it hidden), same address
	let mut up = el(E::Div, 112, Some(0), &[]);
	up.bounds = Some([0.0, 320.0, 300.0, 42.0]);
	t.apply(&frame(vec![view(ROW, 211, None), up]));
	let o = t.to_owned_tree();
	assert_eq!(count(&o, "#dm-list > .dm-row-view").unwrap(), 1, "still in the list");
}

#[test]
fn a_view_drawn_again_does_not_take_another_views_name_from_its_box() {
	const ROW: &str = "discord_desktop::ui::sidebar::dm_row_view::DmRowView";
	const REGION: &str = "discord_desktop::workspace::Region";
	let mut t = LiveTree::new(root_key(0));
	// a frame that named the page wrongly (a row's view on it)
	let mut f = full(100, false);
	f.records.push(view(REGION, 110, Some(1)));
	f.records.push(view(ROW, 111, Some(2)));
	let mut page = el(E::Div, 112, Some(3), &[]);
	page.bounds = Some([300.0, 80.0, 900.0, 700.0]);
	f.records.push(page);
	t.apply(&f);
	assert_eq!(count(&t.to_owned_tree(), ".dm-row-view").unwrap(), 1);
	// drawn again, named by its own view: the row's name goes
	let mut f = full(200, false);
	f.records.push(view(REGION, 210, Some(1)));
	let mut page = el(E::Div, 212, Some(2), &[]);
	page.bounds = Some([300.0, 80.0, 900.0, 700.0]);
	f.records.push(page);
	t.apply(&f);
	let o = t.to_owned_tree();
	assert_eq!(count(&o, ".region").unwrap(), 1, "still the region");
	assert_eq!(count(&o, ".dm-row-view").unwrap(), 0, "not a DM row");
}

#[test]
fn ids_sharing_a_prefix_name_their_closest_common_ancestor() {
	// div#app → div (modal) → [div → button#activity-feedback-help,
	// button#activity-feedback-back], and a lone #activity-feedback-note
	// elsewhere; plus #dm-item / #dm-wrap (one segment in common: no class)
	let mut t = LiveTree::new(root_key(0));
	t.apply(&frame(vec![
		view(ROOT, 0x01, None),
		el(E::Div, 0x10, Some(0), &["app"]),
		el(E::Div, 0x20, Some(1), &[]),
		el(E::Div, 0x21, Some(2), &[]),
		el(E::Div, 0x22, Some(3), &["app", "activity-feedback-help"]),
		el(E::Div, 0x23, Some(3), &["app", "activity-feedback-back"]),
		el(E::Div, 0x30, Some(1), &["app", "activity-feedback-note"]),
		el(E::Div, 0x40, Some(1), &["app", "dm-wrap"]),
		el(E::Div, 0x41, Some(7), &["app", "dm-wrap", "dm-item"]),
	]));
	let tree = t.to_owned_tree();
	// the box holding both buttons, not its wrapper (one child) or #app
	assert_eq!(count(&tree, ".activity-feedback"), Ok(1), "{:#?}", t.root());
	assert_eq!(count(&tree, ".activity-feedback > #activity-feedback-help"), Ok(1));
	assert_eq!(count(&tree, ".activity-feedback > #activity-feedback-back"), Ok(1));
	assert_eq!(count(&tree, ".dm"), Ok(0), "one shared segment is too generic");
}
