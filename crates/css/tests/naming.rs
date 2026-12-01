use bd_css::naming::*;

#[test]
fn the_example_from_the_spec() {
    let n = view_names("discord_desktop_devtools::ui::devtools::panels::a11y::Panel").unwrap();
    assert_eq!(n.class_attr(), "panel a11y panels devtools ui discord-desktop-devtools");
    assert_eq!(n.view, "discord_desktop_devtools::ui::devtools::panels::a11y::Panel");
}

#[test]
fn real_phoenix_type_names() {
    // taken from Phoenix build 2233's binary
    for (path, classes) in [
        ("discord_desktop::workspace::Workspace", "workspace discord-desktop"),
        ("discord_desktop_profile::nav::profile::ProfileView", "profile-view profile nav discord-desktop-profile"),
        ("discord_desktop_chat::chat::dialogs::text_transforms::TextTransformsDialog",
         "text-transforms-dialog text-transforms dialogs chat discord-desktop-chat"),
        ("discord_desktop_guild_settings::ui::viewing_roles_notice::SelectorState",
         "selector-state viewing-roles-notice ui discord-desktop-guild-settings"),
        ("discord_desktop::chat::lottie_sticker::State", "state lottie-sticker chat discord-desktop"),
        ("discord_desktop_overlay::overlay::OverlayView", "overlay-view overlay discord-desktop-overlay"),
    ] {
        assert_eq!(view_names(path).unwrap().class_attr(), classes, "{path}");
    }
}

#[test]
fn kebab_case_rules() {
    assert_eq!(camel_to_kebab("MessageView"), "message-view");
    assert_eq!(camel_to_kebab("HTTPClient"), "http-client");
    assert_eq!(camel_to_kebab("A11yPanel"), "a11y-panel");
    assert_eq!(camel_to_kebab("GPUIView"), "gpui-view");
    assert_eq!(camel_to_kebab("Vec2D"), "vec2-d");
    assert_eq!(camel_to_kebab("Panel"), "panel");
    assert_eq!(snake_to_kebab("discord_desktop_devtools"), "discord-desktop-devtools");
    assert_eq!(snake_to_kebab("_private_mod_"), "private-mod");
}

#[test]
fn generics_dedup_and_odd_paths() {
    let n = view_names("discord_desktop::list::ListView<discord_desktop::chat::Message>").unwrap();
    assert_eq!(n.class_attr(), "list-view list discord-desktop", "generic args never become classes");
    assert_eq!(n.view, "discord_desktop::list::ListView<discord_desktop::chat::Message>", "exact path kept");
    // module named like the type: one class, not two
    assert_eq!(view_names("app::message::Message").unwrap().class_attr(), "message app");
    assert_eq!(view_names("app::r#type::Foo").unwrap().class_attr(), "foo type app");
    for bad in ["", "&app::Foo", "(app::A, app::B)", "[u8]", "app::foo::{{closure}}"] {
        assert!(view_names(bad).is_none(), "{bad:?}");
    }
}

#[test]
fn names_work_in_selectors() {
    use bd_css::properties::PropertyId as P;
    use bd_css::*;
    // root: devtools crate element; child: the a11y Panel's root element
    #[derive(Clone, Copy, Debug)]
    struct N(usize);
    static TREE: std::sync::OnceLock<Vec<(Option<usize>, Vec<String>, String)>> = std::sync::OnceLock::new();
    let tree = TREE.get_or_init(|| {
        let a = view_names("discord_desktop_devtools::ui::devtools::Root").unwrap();
        let b = view_names("discord_desktop_devtools::ui::devtools::panels::a11y::Panel").unwrap();
        let c = view_names("discord_desktop_devtools::ui::devtools::panels::affinity::Panel").unwrap();
        vec![(None, a.classes(), a.view), (Some(0), b.classes(), b.view), (Some(0), c.classes(), c.view)]
    });
    impl StyleNode for N {
        fn key(&self) -> usize { self.0 + 1 }
        fn parent(&self) -> Option<Self> { TREE.get().unwrap()[self.0].0.map(N) }
        fn prev_sibling(&self) -> Option<Self> { (self.0 == 2).then_some(N(1)) }
        fn next_sibling(&self) -> Option<Self> { (self.0 == 1).then_some(N(2)) }
        fn first_child(&self) -> Option<Self> { (self.0 == 0).then_some(N(1)) }
        fn tag(&self) -> &str { "div" }
        fn id(&self) -> Option<&str> { None }
        fn has_class(&self, c: &str) -> bool { TREE.get().unwrap()[self.0].1.iter().any(|x| x == c) }
        fn attr(&self, n: &str) -> Option<&str> { (n == "view").then(|| TREE.get().unwrap()[self.0].2.as_str()) }
        fn state(&self) -> ElementState { ElementState::default() }
    }
    let mut e = StyleEngine::new();
    e.add_sheet(Origin::Theme, "t", r#"
        .panel { opacity: 0.5 }
        .a11y.panel { width: 1px }
        .devtools > .panel { height: 2px }
        [view$="::affinity::Panel"] { min-width: 3px }
    "#);
    let root = e.compute(N(0), None);
    let a11y = e.compute(N(1), Some(&root));
    let aff = e.compute(N(2), Some(&root));
    assert_eq!(root.get(P::Opacity), None);
    assert!(a11y.get(P::Opacity).is_some() && aff.get(P::Opacity).is_some(), ".panel = every panel");
    assert!(a11y.get(P::Width).is_some() && aff.get(P::Width).is_none(), ".a11y.panel = just that one");
    assert!(a11y.get(P::Height).is_some() && aff.get(P::Height).is_some());
    assert!(aff.get(P::MinWidth).is_some() && a11y.get(P::MinWidth).is_none());
}

/// Run against a real type list: `BD_TYPE_NAMES=/path/to/types.txt cargo test -p css --test naming -- --nocapture`
#[test]
fn every_real_type_name_gives_valid_classes() {
    let Some(path) = std::env::var_os("BD_TYPE_NAMES") else { return };
    let list = std::fs::read_to_string(path).unwrap();
    let (mut ok, mut skipped) = (0, 0);
    let mut shorts = std::collections::HashMap::<String, usize>::new();
    let mut pairs = std::collections::HashMap::<String, usize>::new();
    for line in list.lines().filter(|l| !l.is_empty()) {
        let Some(n) = view_names(line) else {
            skipped += 1;
            continue;
        };
        for c in n.classes() {
            assert!(is_css_ident(&c), "{line} → invalid class {c:?}");
        }
        *shorts.entry(n.short.clone()).or_default() += 1;
        let pair = format!("{}.{}", n.modules.first().cloned().unwrap_or_default(), n.short);
        *pairs.entry(pair).or_default() += 1;
        ok += 1;
    }
    let dup_short = shorts.values().filter(|&&c| c > 1).count();
    let dup_pair = pairs.values().filter(|&&c| c > 1).count();
    println!("{ok} types, {skipped} skipped; short classes shared: {dup_short}; still shared after one module class: {dup_pair}");
}
