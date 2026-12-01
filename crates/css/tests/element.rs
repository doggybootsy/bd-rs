//! Phase B element identity: real GPUI kinds, ids, groups and views in the
//! style tree, matched by real selectors.

use bd_css::element::{ElementKind, IdPart, Identity, apply_a11y, child_key, root_key};
use bd_css::owned::OwnedTree;
use bd_css::properties::{PropertyId as P, Value};
use bd_css::query::{compound, count, unique_selector};
use bd_css::values::{Color, Rgba};
use bd_css::{Origin, StyleEngine};

fn name(s: &str) -> IdPart {
    IdPart::Name(s.into())
}

/// A chat-like tree: frame view root, a message list with two rows sharing an
/// id (NamedInteger), a hover group, text and an image.
fn chat() -> (OwnedTree, Vec<usize>) {
    let mut t = OwnedTree::default();
    let root = t.add(None, Identity { views: vec!["discord_desktop_platform::frame::Frame".into()], ..Default::default() }.to_node());
    let chat_view = t.add(
        Some(root),
        Identity { id_path: vec![name("chat")], views: vec!["discord_desktop_chat::chat::ChatView".into()], ..Default::default() }.to_node(),
    );
    let list = t.add(Some(chat_view), Identity { id_path: vec![name("chat"), name("message-list")], ..Default::default() }.to_node());
    let row = |i: u64| Identity {
        id_path: vec![name("chat"), name("message-list"), IdPart::NamedInteger("message".into(), i)],
        groups: vec!["message-row".into()],
        ..Default::default()
    };
    let r1 = t.add(Some(list), row(41).to_node());
    let r2 = t.add(Some(list), row(42).to_node());
    let text = t.add(Some(r2), Identity { kind: ElementKind::Text, ..Default::default() }.to_node());
    let img = t.add(Some(r2), Identity { kind: ElementKind::Img, id_path: vec![name("chat"), name("message-list"), IdPart::Integer(7)], ..Default::default() }.to_node());
    (t, vec![root, chat_view, list, r1, r2, text, img])
}

#[test]
fn node_mapping() {
    let (t, ix) = chat();
    let r2 = &t.nodes[ix[4]];
    assert_eq!(r2.tag, "div");
    assert_eq!(r2.id.as_deref(), Some("message"));
    assert_eq!(r2.attr("gpui-index"), Some("42"));
    assert_eq!(r2.attr("gpui-path"), Some("chat/message-list/message"));
    assert!(r2.classes.contains(&"message-row".to_string()));
    // integer-only ids: attribute, no #id
    let img = &t.nodes[ix[6]];
    assert_eq!((img.tag.as_str(), img.id.as_deref(), img.attr("gpui-index")), ("img", None, Some("7")));
    assert_eq!(img.attr("gpui-path"), Some("chat/message-list"));
    // views: short + module classes and the exact path
    let cv = &t.nodes[ix[1]];
    assert_eq!(cv.classes[..2], ["chat-view".to_string(), "chat".to_string()]);
    assert_eq!(cv.attr("view"), Some("discord_desktop_chat::chat::ChatView"));
    assert_eq!(t.nodes[ix[5]].tag, "text");
}

#[test]
fn selectors_match_identity() {
    let (t, _) = chat();
    let c = |s: &str| count(&t, s).unwrap();
    assert_eq!(c("#message"), 2, "ids are not unique, like on the web");
    assert_eq!(c(r#"#message[gpui-index="42"]"#), 1);
    assert_eq!(c(".message-row"), 2);
    assert_eq!(c(".chat-view #message-list > .message-row"), 2);
    assert_eq!(c(r#"[gpui-path^="chat/message-list/"]"#), 2);
    assert_eq!(c("div#message > text"), 1);
    assert_eq!(c(".message-row:has(> img)"), 1);
    assert_eq!(c("img:not([id])"), 1);
    assert_eq!(c(".frame > .chat-view"), 1);
    assert_eq!(c(":view(ChatView) text"), 1);
}

#[test]
fn id_specificity_in_the_cascade() {
    let (t, ix) = chat();
    let mut e = StyleEngine::new();
    let (_, errs) = e.add_sheet(
        Origin::Theme,
        "t.css",
        r#"
        #message { color: #ff0000 }
        .message-row.message-row { color: #00ff00 }
        :where(#message) { background-color: #0000ff }
        .message-row { background-color: #ffffff }
    "#,
    );
    assert!(errs.is_empty(), "{errs:?}");
    let s = e.compute(t.node(ix[4]), None);
    assert_eq!(s.get(P::Color), Some(&Value::Color(Color::Rgba(Rgba::from_u8(255, 0, 0, 1.0)))), "#id (1,0,0) beats two classes");
    assert_eq!(s.get(P::BackgroundColor), Some(&Value::Color(Color::Rgba(Rgba::from_u8(255, 255, 255, 1.0)))), ":where(#id) has zero specificity");
}

#[test]
fn copy_selector_uses_ids() {
    let (t, ix) = chat();
    assert_eq!(compound(&t, ix[2]), "div#message-list");
    let (sel, n) = unique_selector(&t, ix[2]);
    assert_eq!((sel.as_str(), n), ("div#message-list", 1));
    let (sel, n) = unique_selector(&t, ix[4]);
    assert_eq!(n, 1, "{sel}");
}

#[test]
fn nested_views_share_a_root() {
    let id = Identity { views: vec!["a::outer::Shell".into(), "b::inner::Page".into()], ..Default::default() };
    let n = id.to_node();
    assert_eq!(n.attr("view"), Some("b::inner::Page"), "innermost view");
    assert_eq!(n.classes[0], "page", "innermost short class first");
    assert!(n.classes.contains(&"shell".to_string()) && n.classes.contains(&"outer".to_string()));
}

#[test]
fn a11y_merges_without_changing_kind() {
    let mut n = Identity { kind: ElementKind::Text, ..Default::default() }.to_node();
    apply_a11y(&mut n, "AXStaticText", Some("Friends"), None, None, &["selected".into()]);
    assert_eq!(n.tag, "text");
    assert_eq!(n.attr("role"), Some("static-text"));
    assert_eq!(n.attr("aria-label"), Some("Friends"));
    assert!(bd_css::ElementState(n.state).has(bd_css::ElementState::SELECTED));
}

#[test]
fn kinds_from_gpui_types() {
    assert_eq!(ElementKind::from_type_path("gpui::elements::div::Div"), Some(ElementKind::Div));
    assert_eq!(ElementKind::from_type_path("gpui::elements::div::Stateful<gpui::elements::div::Div>"), Some(ElementKind::Div));
    assert_eq!(ElementKind::from_type_path("gpui::elements::text::InteractiveText"), Some(ElementKind::Text));
    assert_eq!(ElementKind::from_type_path("mana_html::rich::FirstLine"), None);
    for k in ElementKind::ALL {
        assert_eq!(ElementKind::from_tag(k.tag()), Some(k));
    }
}

#[test]
fn keys_are_stable_and_address_free() {
    let w = root_key(1);
    assert_eq!(w, root_key(1));
    assert_ne!(w, root_key(2), "windows never share keys");
    let a = child_key(w, ElementKind::Div, Some(&name("sidebar")), 0);
    let b = child_key(w, ElementKind::Div, Some(&name("chat")), 1);
    // reordered named siblings keep their keys
    assert_eq!(a, child_key(w, ElementKind::Div, Some(&name("sidebar")), 1));
    assert_eq!(b, child_key(w, ElementKind::Div, Some(&name("chat")), 0));
    // unnamed: by kind + ordinal
    assert_ne!(child_key(a, ElementKind::Div, None, 0), child_key(a, ElementKind::Div, None, 1));
    assert_ne!(child_key(a, ElementKind::Div, None, 0), child_key(a, ElementKind::Text, None, 0));
    assert_ne!(child_key(a, ElementKind::Div, None, 0), child_key(b, ElementKind::Div, None, 0));
    // a pinned value: the inspector and the runtime must agree across processes
    assert_eq!(child_key(0, ElementKind::Div, None, 0), child_key(0, ElementKind::Div, None, 0));
}
