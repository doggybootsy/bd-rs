use bd_css::properties::{PropertyId as P, Value};
use bd_css::stylesheet::Renames;
use bd_css::values::{Color, Length, LengthCtx, Rgba};
use bd_css::*;
use std::fmt;

// ------------------------------------------------------------------ mock tree

#[derive(Default)]
struct Data {
	tag: &'static str,
	id: Option<&'static str>,
	classes: Vec<&'static str>,
	attrs: Vec<(&'static str, &'static str)>,
	state: u32,
	parent: Option<usize>,
	children: Vec<usize>,
}

#[derive(Default)]
struct Tree(Vec<Data>);

impl Tree {
	fn add(&mut self, parent: Option<usize>, tag: &'static str, f: impl FnOnce(&mut Data)) -> usize {
		let mut d = Data {
			tag,
			parent,
			..Default::default()
		};
		f(&mut d);
		self.0.push(d);
		let i = self.0.len() - 1;
		if let Some(p) = parent {
			self.0[p].children.push(i);
		}
		i
	}
	fn n(&self, i: usize) -> N<'_> {
		N { t: self, i }
	}
}

#[derive(Clone, Copy)]
struct N<'a> {
	t: &'a Tree,
	i: usize,
}
impl fmt::Debug for N<'_> {
	fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
		write!(f, "N({}:{})", self.i, self.d().tag)
	}
}
impl<'a> N<'a> {
	fn d(&self) -> &'a Data {
		&self.t.0[self.i]
	}
	fn sib(&self, delta: isize) -> Option<Self> {
		let p = self.d().parent?;
		let sibs = &self.t.0[p].children;
		let pos = sibs.iter().position(|&c| c == self.i)? as isize + delta;
		sibs.get(usize::try_from(pos).ok()?).map(|&i| N { t: self.t, i })
	}
}
impl StyleNode for N<'_> {
	fn key(&self) -> usize {
		self.i + 1
	}
	fn parent(&self) -> Option<Self> {
		self.d().parent.map(|i| N { t: self.t, i })
	}
	fn prev_sibling(&self) -> Option<Self> {
		self.sib(-1)
	}
	fn next_sibling(&self) -> Option<Self> {
		self.sib(1)
	}
	fn first_child(&self) -> Option<Self> {
		self.d().children.first().map(|&i| N { t: self.t, i })
	}
	fn tag(&self) -> &str {
		self.d().tag
	}
	fn id(&self) -> Option<&str> {
		self.d().id
	}
	fn has_class(&self, c: &str) -> bool {
		self.d().classes.contains(&c)
	}
	fn attr(&self, name: &str) -> Option<&str> {
		self.d().attrs.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
	}
	fn state(&self) -> ElementState {
		ElementState(self.d().state)
	}
}

/// root(div.app[view=…::Workspace])
///   aside#sidebar.sidebar
///     div.row[role=button][aria-label="Friends"]   (selected)
///     div.row[role=button][aria-label="Nitro"]     (hover)
///     div.row.muted
///   main.chat[view=…::ChatView]
///     text.message
///     text.message.mention
fn fixture() -> (Tree, [usize; 9]) {
	let mut t = Tree::default();
	let root = t.add(None, "div", |d| {
		d.classes = vec!["app"];
		d.attrs = vec![("view", "discord_desktop::workspace::Workspace")];
	});
	let side = t.add(Some(root), "aside", |d| {
		d.id = Some("sidebar");
		d.classes = vec!["sidebar"];
	});
	let r1 = t.add(Some(side), "div", |d| {
		d.classes = vec!["row"];
		d.attrs = vec![("role", "button"), ("aria-label", "Friends")];
		d.state = ElementState::SELECTED;
	});
	let r2 = t.add(Some(side), "div", |d| {
		d.classes = vec!["row"];
		d.attrs = vec![("role", "button"), ("aria-label", "Nitro")];
		d.state = ElementState::HOVER;
	});
	let r3 = t.add(Some(side), "div", |d| d.classes = vec!["row", "muted"]);
	let chat = t.add(Some(root), "main", |d| {
		d.classes = vec!["chat"];
		d.attrs = vec![("view", "discord_desktop_chat::chat::ChatView")];
	});
	let m1 = t.add(Some(chat), "text", |d| d.classes = vec!["message"]);
	let m2 = t.add(Some(chat), "text", |d| d.classes = vec!["message", "mention"]);
	(t, [root, side, r1, r2, r3, chat, m1, m2, 0])
}

/// Compute styles top-down; returns style of `target`.
fn style_of(e: &StyleEngine, t: &Tree, target: usize) -> ComputedStyle {
	let mut chain = vec![target];
	while let Some(p) = t.0[*chain.last().unwrap()].parent {
		chain.push(p);
	}
	let mut parent: Option<ComputedStyle> = None;
	for &i in chain.iter().rev() {
		parent = Some(e.compute(t.n(i), parent.as_ref()));
	}
	parent.unwrap()
}

fn engine(css: &str) -> StyleEngine {
	let mut e = StyleEngine::new();
	let (_, errs) = e.add_sheet(Origin::Theme, "test", css);
	assert!(errs.is_empty(), "unexpected errors: {errs:?}");
	e
}

fn rgb(r: u8, g: u8, b: u8) -> Value {
	Value::Color(Color::Rgba(Rgba::from_u8(r, g, b, 1.0)))
}
fn px(v: f32) -> Value {
	Value::Length(Length::Px(v))
}
fn bg(s: &ComputedStyle) -> Option<&Value> {
	s.get(P::BackgroundColor)
}

// ------------------------------------------------------------------ selectors

#[test]
fn selectors_match_generated_tree() {
	let (t, [root, side, r1, r2, r3, chat, m1, m2, _]) = fixture();
	let e = engine(
		r#"
        .row { background-color: red }
        #sidebar > .row[role=button] { background-color: blue }
        [aria-label^="Fri"] { color: lime }
        .row:selected { opacity: 0.5 }
        .row:hover { opacity: 0.25 }
        .row:nth-child(3) { width: 3px }
        .row + .row { height: 1px }
        .row:not(.muted) { padding: 2px }
        :is(.message, .nope).mention { font-weight: bold }
        .sidebar:has(> .muted) { gap: 4px }
        text:view(ChatView) { letter-spacing: 1px }
        .row:first-child { min-width: 7px }
        main ~ * { z-index: 9 }
        "#,
	);
	let s1 = style_of(&e, &t, r1);
	assert_eq!(bg(&s1), Some(&rgb(0, 0, 255)));
	assert_eq!(s1.get(P::Color), Some(&rgb(0, 255, 0)));
	assert_eq!(s1.get(P::Opacity), Some(&Value::Number(0.5)));
	assert_eq!(s1.get(P::MinWidth), Some(&px(1.0 * 7.0)));
	assert_eq!(s1.get(P::Height), None, "first row has no previous .row sibling");
	assert_eq!(s1.get(P::PaddingTop), Some(&px(2.0)));

	let s2 = style_of(&e, &t, r2);
	assert_eq!(s2.get(P::Opacity), Some(&Value::Number(0.25)));
	assert_eq!(s2.get(P::Height), Some(&px(1.0)));

	let s3 = style_of(&e, &t, r3);
	assert_eq!(bg(&s3), Some(&rgb(255, 0, 0)), ".muted has no role → only .row");
	assert_eq!(s3.get(P::Width), Some(&px(3.0)));
	assert_eq!(s3.get(P::PaddingTop), None);

	assert_eq!(style_of(&e, &t, side).get(P::RowGap), Some(&px(4.0)));
	assert_eq!(style_of(&e, &t, m2).get(P::FontWeight), Some(&Value::Number(700.0)));
	assert_eq!(style_of(&e, &t, m1).get(P::FontWeight), None);
	assert_eq!(style_of(&e, &t, m1).get(P::LetterSpacing), Some(&px(1.0)));
	assert_eq!(style_of(&e, &t, root).get(P::LetterSpacing), None);
	assert_eq!(style_of(&e, &t, chat).get(P::ZIndex), None, "main itself is not its own sibling");
}

#[test]
fn rename_table_keeps_old_themes_working() {
	// Phoenix renamed MessageView → ChatMessageView and the element id
	// "message" → "chat-message"; the theme still uses the old names.
	let mut t = Tree::default();
	let root = t.add(None, "div", |d| d.classes = vec!["chat-view"]);
	let msg = t.add(Some(root), "div", |d| {
		d.id = Some("chat-message");
		d.classes = vec!["chat-message-view", "message-row"];
		d.attrs = vec![("background-color", "#5865f2")];
	});
	let mut e = StyleEngine::new();
	let (_, errs) = e.add_sheet(
		Origin::Theme,
		"old-theme",
		r##".message-view#message { color: red }
            .chat-view .message-view[background-color="#5865f2"] { opacity: 0.5 }
            .message-view.message-row { width: 2px }"##,
	);
	assert!(errs.is_empty());
	assert_eq!(
		style_of(&e, &t, msg).get(P::Color),
		None,
		"old names don't match before the table is installed"
	);
	let mut r = Renames::new();
	r.insert(".message-view".into(), ".chat-message-view".into());
	r.insert("#message".into(), "#chat-message".into());
	r.insert("#5865f2".into(), "#nope".into()); // must not touch quoted strings
	e.set_renames(r);
	let s = style_of(&e, &t, msg);
	assert_eq!(s.get(P::Color), Some(&rgb(255, 0, 0)));
	assert_eq!(s.get(P::Opacity), Some(&Value::Number(0.5)), "quoted attribute value untouched");
	assert_eq!(s.get(P::Width), Some(&px(2.0)), "other classes in the compound untouched");

	// a component split in two: the old name maps to a selector list
	let mut r = Renames::new();
	r.insert(".message-view".into(), ".chat-message-view, .system-message-view".into());
	e.set_renames(r);
	assert_eq!(style_of(&e, &t, msg).get(P::Width), Some(&px(2.0)));
}

// ------------------------------------------------------------------ cascade

#[test]
fn specificity_then_source_order() {
	let (t, ids) = fixture();
	let e = engine("#sidebar .row { color: red } .row { color: blue } .row { color: lime }");
	assert_eq!(style_of(&e, &t, ids[2]).get(P::Color), Some(&rgb(255, 0, 0)));
	let e = engine(".row { color: blue } .row { color: lime }");
	assert_eq!(style_of(&e, &t, ids[2]).get(P::Color), Some(&rgb(0, 255, 0)));
}

#[test]
fn important_and_origins() {
	let (t, ids) = fixture();
	let mut e = StyleEngine::new();
	e.add_sheet(Origin::Theme, "theme", "#sidebar .row { color: red } .row { opacity: 0.1 !important }");
	e.add_sheet(Origin::Custom, "custom", ".row { color: blue } div { opacity: 0.9 !important }");
	let s = style_of(&e, &t, ids[2]);
	// later origin beats higher specificity for normal declarations
	assert_eq!(s.get(P::Color), Some(&rgb(0, 0, 255)));
	// !important: later origin still wins (no origin inversion between author sources)
	assert_eq!(s.get(P::Opacity), Some(&Value::Number(0.9)));

	let e = engine("#sidebar .row { color: red } .row { color: blue !important }");
	assert_eq!(style_of(&e, &t, ids[2]).get(P::Color), Some(&rgb(0, 0, 255)));
}

/// Origin order (high → low): inspector, custom, theme, plugin, node styles.
/// `!important` wins over every normal declaration unless a higher origin
/// also has `!important`.
#[test]
fn origin_priority_order() {
	let (t, ids) = fixture();
	let mut e = StyleEngine::new();
	// added in "wrong" order on purpose: origin, not insertion, decides
	e.add_sheet(Origin::Inspector, "inspector", ".row { width: 6px }");
	e.add_sheet(Origin::Custom, "custom", ".row { width: 5px; height: 5px }");
	e.add_sheet(
		Origin::Theme,
		"theme",
		"#sidebar .row { width: 4px; height: 4px; min-width: 4px } .row { opacity: 0.4 !important }",
	);
	e.add_sheet(
		Origin::Plugin,
		"plugin",
		"#sidebar > .row { min-width: 3px; min-height: 3px } .row { color: red !important; opacity: 0.3 !important }",
	);
	e.add_sheet(
		Origin::Base,
		"node",
		"#sidebar > div.row[role] { min-height: 1px; max-width: 1px; color: blue }",
	);
	let s = style_of(&e, &t, ids[2]);
	assert_eq!(s.get(P::Width), Some(&px(6.0)), "inspector beats everything");
	assert_eq!(s.get(P::Height), Some(&px(5.0)), "custom beats theme despite lower specificity");
	assert_eq!(s.get(P::MinWidth), Some(&px(4.0)), "theme beats plugin despite lower specificity");
	assert_eq!(s.get(P::MinHeight), Some(&px(3.0)), "plugin beats node styles");
	assert_eq!(s.get(P::MaxWidth), Some(&px(1.0)), "node styles apply when nothing overrides");
	assert_eq!(s.get(P::Color), Some(&rgb(255, 0, 0)), "plugin !important beats node normal");
	assert_eq!(s.get(P::Opacity), Some(&Value::Number(0.4)), "theme !important beats plugin !important");

	let mut e = StyleEngine::new();
	e.add_sheet(Origin::Inspector, "inspector", ".row { color: blue }");
	e.add_sheet(Origin::Theme, "theme", ".row { color: red !important }");
	assert_eq!(
		style_of(&e, &t, ids[2]).get(P::Color),
		Some(&rgb(255, 0, 0)),
		"!important beats a higher origin's normal"
	);
	e.add_sheet(Origin::Inspector, "inspector2", ".row { color: lime !important }");
	assert_eq!(
		style_of(&e, &t, ids[2]).get(P::Color),
		Some(&rgb(0, 255, 0)),
		"unless that origin is also !important"
	);
}

#[test]
fn cascade_layers() {
	let (t, ids) = fixture();
	let e = engine(
		r#"
        @layer base, theme;
        @layer theme { .row { color: blue } .row { opacity: 0.2 !important } }
        @layer base  { #sidebar .row { color: red } .row { opacity: 0.8 !important } }
        .row { width: 1px }
        @layer theme { .row { width: 2px } }
        "#,
	);
	let s = style_of(&e, &t, ids[2]);
	assert_eq!(s.get(P::Color), Some(&rgb(0, 0, 255)), "later layer beats specificity");
	assert_eq!(s.get(P::Opacity), Some(&Value::Number(0.8)), "!important reverses layer order");
	assert_eq!(s.get(P::Width), Some(&px(1.0)), "unlayered beats layered");
}

#[test]
fn inheritance_and_global_keywords() {
	let (t, ids) = fixture();
	let e = engine(
		r#"
        .app { color: red; background-color: blue; font-size: 20px }
        .chat { background-color: inherit }
        .message { color: initial }
        .mention { color: unset; font-size: 1.5em }
        "#,
	);
	let side = style_of(&e, &t, ids[1]);
	assert_eq!(side.get(P::Color), Some(&rgb(255, 0, 0)), "color inherits");
	assert_eq!(bg(&side), None, "background does not inherit");
	assert_eq!(bg(&style_of(&e, &t, ids[5])), Some(&rgb(0, 0, 255)), "explicit inherit");
	assert_eq!(style_of(&e, &t, ids[6]).get(P::Color), None, "initial resets");
	let m = style_of(&e, &t, ids[7]);
	assert_eq!(m.get(P::Color), Some(&rgb(255, 0, 0)), "unset on inherited prop = inherit");
	assert_eq!(m.font_size, 30.0, "em relative to inherited 20px");
}

// ------------------------------------------------------------------ var()

#[test]
fn custom_properties_and_var() {
	let (t, ids) = fixture();
	let e = engine(
		r#"
        :root, .app { --brand: #5865f2; --pad: 4px; --a: var(--b); --b: var(--a); }
        .sidebar { --pad: 8px; --accent: var(--brand) }
        .row { background-color: var(--accent); padding: var(--pad) var(--pad2, 1px) }
        .muted { background-color: var(--missing) }
        .chat { color: var(--missing, var(--brand)) }
        .message { color: var(--a, red) }
        "#,
	);
	let r = style_of(&e, &t, ids[2]);
	assert_eq!(bg(&r), Some(&rgb(0x58, 0x65, 0xf2)), "var inherited through custom prop");
	assert_eq!(r.get(P::PaddingTop), Some(&px(8.0)));
	assert_eq!(r.get(P::PaddingRight), Some(&px(1.0)), "fallback");
	assert_eq!(bg(&style_of(&e, &t, ids[4])), None, "missing var, no fallback → unset");
	assert_eq!(style_of(&e, &t, ids[5]).get(P::Color), Some(&rgb(0x58, 0x65, 0xf2)), "nested fallback");
	// --a/--b are a cycle → guaranteed-invalid → fallback used
	assert_eq!(style_of(&e, &t, ids[6]).get(P::Color), Some(&rgb(255, 0, 0)));
	assert!(!style_of(&e, &t, ids[6]).custom.contains_key("--a"));
}

// ------------------------------------------------------------------ values

#[test]
fn shorthands_expand() {
	let (t, ids) = fixture();
	let e = engine(
		r#".row {
            padding: 1px 2px 3px;
            margin: 0 auto;
            border: 2px solid red;
            border-radius: 4px 8px;
            flex: 2 1 10px;
            gap: 3px 5px;
            overflow: hidden;
        }"#,
	);
	let s = style_of(&e, &t, ids[2]);
	assert_eq!(s.get(P::PaddingTop), Some(&px(1.0)));
	assert_eq!(s.get(P::PaddingRight), Some(&px(2.0)));
	assert_eq!(s.get(P::PaddingBottom), Some(&px(3.0)));
	assert_eq!(s.get(P::PaddingLeft), Some(&px(2.0)));
	assert_eq!(s.get(P::MarginLeft), Some(&Value::Auto));
	assert_eq!(s.get(P::BorderLeftWidth), Some(&px(2.0)));
	assert_eq!(s.get(P::BorderTopStyle), Some(&Value::Keyword("solid")));
	assert_eq!(s.get(P::BorderBottomColor), Some(&rgb(255, 0, 0)));
	assert_eq!(s.get(P::BorderTopLeftRadius), Some(&px(4.0)));
	assert_eq!(s.get(P::BorderTopRightRadius), Some(&px(8.0)));
	assert_eq!(s.get(P::BorderBottomRightRadius), Some(&px(4.0)));
	assert_eq!(s.get(P::FlexGrow), Some(&Value::Number(2.0)));
	assert_eq!(s.get(P::FlexBasis), Some(&px(10.0)));
	assert_eq!(s.get(P::ColumnGap), Some(&px(5.0)));
	assert_eq!(s.get(P::OverflowY), Some(&Value::Keyword("hidden")));
}

#[test]
fn colors() {
	use bd_css::properties::parse_declaration_str as p;
	let c = |v: &str| match &p("color", v).unwrap()[0].1 {
		Value::Color(Color::Rgba(c)) => (
			(c.r * 255.0).round() as u8,
			(c.g * 255.0).round() as u8,
			(c.b * 255.0).round() as u8,
			(c.a * 100.0).round() as u8,
		),
		v => panic!("{v:?}"),
	};
	assert_eq!(c("#5865F2"), (0x58, 0x65, 0xf2, 100));
	assert_eq!(c("#fff8"), (255, 255, 255, 53));
	assert_eq!(c("rgb(255, 0, 128)"), (255, 0, 128, 100));
	assert_eq!(c("rgba(255,0,0,.5)"), (255, 0, 0, 50));
	assert_eq!(c("rgb(0 128 255 / 25%)"), (0, 128, 255, 25));
	assert_eq!(c("hsl(120deg 100% 50%)"), (0, 255, 0, 100));
	assert_eq!(c("hsla(240, 100%, 50%, 0.5)"), (0, 0, 255, 50));
	assert_eq!(c("rebeccapurple"), (102, 51, 153, 100));
	assert_eq!(c("transparent").3, 0);
	assert!(p("color", "rgb(1,2)").is_err());
	assert!(p("color", "notacolor").is_err());
}

#[test]
fn calc_and_lengths() {
	use bd_css::properties::parse_declaration_str as p;
	let len = |v: &str| match &p("width", v).unwrap()[0].1 {
		Value::Length(l) => l.clone(),
		v => panic!("{v:?}"),
	};
	let ctx = LengthCtx {
		font_size: 10.0,
		root_font_size: 16.0,
		viewport_w: 1000.0,
		viewport_h: 500.0,
	};
	let r = len("calc(100% - 2rem)").resolve(&ctx);
	assert_eq!((r.px, r.percent), (-32.0, 100.0));
	assert_eq!(len("calc((1em + 2px) * 3)").resolve(&ctx).px, 36.0);
	assert_eq!(len("min(10vw, 50px)").resolve(&ctx).px, 50.0);
	assert_eq!(len("clamp(10px, 50vh, 100px)").resolve(&ctx).px, 100.0);
	assert_eq!(len("2rem").resolve(&ctx).px, 32.0);
	assert!(p("width", "-4px").is_err(), "negative width invalid");
	assert!(p("margin-top", "-4px").is_ok(), "negative margin ok");
}

// ------------------------------------------------------------------ at-rules & errors

#[test]
fn media_and_supports() {
	let (t, ids) = fixture();
	let mut e = engine(
		r#"
        @media (max-width: 600px) { .row { color: red } }
        @media (prefers-color-scheme: dark) and (min-width: 800px) { .row { opacity: 0.5 } }
        @media (width >= 2000px), print { .row { width: 9px } }
        @supports (display: grid) { .row { height: 2px } }
        @supports (frobnicate: yes) or (not (display: flex)) { .row { height: 99px } }
        @supports selector(:has(> .x)) { .row { min-height: 1px } }
        "#,
	);
	let s = style_of(&e, &t, ids[2]);
	assert_eq!(s.get(P::Color), None);
	assert_eq!(s.get(P::Opacity), Some(&Value::Number(0.5)));
	assert_eq!(s.get(P::Width), None);
	assert_eq!(s.get(P::Height), Some(&px(2.0)));
	assert_eq!(s.get(P::MinHeight), Some(&px(1.0)));
	e.set_media(MediaContext {
		width: 500.0,
		height: 800.0,
		resolution: 1.0,
		theme: DiscordTheme::Light,
		..Default::default()
	});
	let s = style_of(&e, &t, ids[2]);
	assert_eq!(s.get(P::Color), Some(&rgb(255, 0, 0)));
	assert_eq!(s.get(P::Opacity), None);
}

#[test]
fn errors_are_recovered_like_browsers() {
	let (t, ids) = fixture();
	let mut e = StyleEngine::new();
	let (id, errs) = e.add_sheet(
		Origin::Theme,
		"broken",
		r#"
        .row { color: red; width: banana; color: nope; }
        .row > > .x { color: blue }
        .row:frobnicate { color: blue }
        .row { text-shadow: 1px 1px red; height: 4px }
        @keyframes spin { from { opacity: 0 } }
        .row::marker { color: blue }
        "#,
	);
	let s = style_of(&e, &t, ids[2]);
	assert_eq!(s.get(P::Color), Some(&rgb(255, 0, 0)), "invalid later value dropped, earlier kept");
	assert_eq!(s.get(P::Width), None);
	assert_eq!(s.get(P::Height), Some(&px(4.0)), "unknown property doesn't break the block");
	let msgs: Vec<_> = errs.iter().map(|e| e.message.as_str()).collect();
	assert!(msgs.iter().any(|m| m.contains("width")), "{msgs:?}");
	assert!(
		msgs.iter().any(|m| m.contains("invalid selector") && m.contains("frobnicate")),
		"{msgs:?}"
	);
	assert!(msgs.iter().any(|m| m.contains("::marker")), "{msgs:?}");
	let warns = e.warnings(id);
	assert!(warns.iter().any(|w| w.message.contains("text-shadow")), "{warns:?}");
	assert!(warns.iter().any(|w| w.message.contains("@keyframes")), "{warns:?}");
	assert!(errs.iter().all(|e| e.line > 0));
}

#[test]
fn hot_reload_replace_and_remove() {
	let (t, ids) = fixture();
	let mut e = StyleEngine::new();
	let (id, _) = e.add_sheet(Origin::Theme, "t", ".row { color: red }");
	assert_eq!(style_of(&e, &t, ids[2]).get(P::Color), Some(&rgb(255, 0, 0)));
	e.replace_sheet(id, ".row { color: blue }");
	assert_eq!(style_of(&e, &t, ids[2]).get(P::Color), Some(&rgb(0, 0, 255)));
	e.set_enabled(id, false);
	assert_eq!(style_of(&e, &t, ids[2]).get(P::Color), None);
	e.set_enabled(id, true);
	assert!(e.remove_sheet(id));
	assert_eq!(style_of(&e, &t, ids[2]).get(P::Color), None);
}

#[test]
fn nocturne_channel_hover_restores_the_base_background() {
	let mut t = Tree::default();
	let root = t.add(None, "div", |_| {});
	let picked = t.add(Some(root), "div", |d| d.id = Some("ch-wrap"));
	let neighbor = t.add(Some(root), "div", |d| d.id = Some("ch-wrap"));
	let mut e = StyleEngine::new();
	e.set_media(MediaContext {
		platform: Platform::Windows,
		..Default::default()
	});
	e.add_sheet(Origin::Base, "fixture", "#ch-wrap { background-color: #313338; }");
	let (theme, _) = e.add_sheet(Origin::Theme, "Nocturne", include_str!("../../../themes/nocturne.theme.css"));

	let base = rgb(0x31, 0x33, 0x38);
	let hover = rgb(0x22, 0x28, 0x42);
	t.0[picked].state = ElementState::HOVER;
	assert_eq!(bg(&style_of(&e, &t, picked)), Some(&hover));
	assert_eq!(bg(&style_of(&e, &t, neighbor)), Some(&base));
	t.0[picked].state = 0;
	assert_eq!(bg(&style_of(&e, &t, picked)), Some(&base));
	t.0[picked].state = ElementState::HOVER;
	assert!(e.remove_sheet(theme));
	assert_eq!(bg(&style_of(&e, &t, picked)), Some(&base));
}

#[test]
fn nocturne_native_separates_hover_from_selected() {
	let mut t = Tree::default();
	let root = t.add(None, "div", |_| {});
	let row = t.add(Some(root), "div", |d| d.id = Some("ch-wrap"));
	let mut e = StyleEngine::new();
	e.set_media(MediaContext {
		platform: Platform::Windows,
		..Default::default()
	});
	e.add_sheet(Origin::Theme, "Nocturne Native", include_str!("../../../themes/nocturne-native.theme.css"));

	t.0[row].state = ElementState::HOVER;
	assert_eq!(bg(&style_of(&e, &t, row)), Some(&rgb(0x22, 0x28, 0x42)));
	t.0[row].state = ElementState::SELECTED;
	assert_eq!(bg(&style_of(&e, &t, row)), Some(&rgb(0x2e, 0x3a, 0x6b)));
	t.0[row].state = ElementState::SELECTED | ElementState::HOVER;
	assert_eq!(bg(&style_of(&e, &t, row)), Some(&rgb(0x2e, 0x3a, 0x6b)));
}

fn bridge_bg(theme: &str, id: &'static str, state: u32) -> Option<Value> {
	let mut t = Tree::default();
	let root = t.add(None, "div", |d| d.classes = vec!["theme-dark"]);
	let n = t.add(Some(root), "div", |d| d.id = Some(id));
	t.0[n].state = state;
	let mut e = StyleEngine::new();
	e.set_media(MediaContext {
		platform: Platform::Windows,
		..Default::default()
	});
	e.add_sheet(Origin::Theme, "bridge", include_str!("../../../themes/native-bridge.css"));
	e.add_sheet(Origin::Theme, "user", theme);
	bg(&style_of(&e, &t, n)).cloned()
}

#[test]
fn bridge_reads_clearvision_settings() {
	let cv = ":root { --main-color: #2780e6; --hover-color: #1e63b3; }";
	assert_eq!(bridge_bg(cv, "accent", 0), Some(rgb(0x27, 0x80, 0xe6)));
	assert_eq!(bridge_bg(cv, "ch-wrap", ElementState::HOVER), Some(rgb(0x1e, 0x63, 0xb3)));
	assert_eq!(bridge_bg(cv, "bg-primary", 0), None);
}

#[test]
fn bridge_reads_discord_plus_settings() {
	let dp = ":root { --dplus-accent-color-hue: 320; --dplus-accent-color-saturation: 60%; --dplus-accent-color-lightness: 31%; --dplus-background-color-hue: 320; }";
	let accent = bridge_bg(dp, "accent", 0);
	assert!(accent.is_some(), "{accent:?}");
	assert!(bridge_bg(dp, "bg-primary", 0).is_some());
	assert_eq!(bridge_bg("", "accent", 0), None);
	let scoped = bridge_bg(".theme-dark { --dplus-accent-color-hue: 320; --dplus-accent-color-saturation: 60%; --dplus-accent-color-lightness: 31%; }", "accent", 0);
	assert_eq!(scoped, accent);
}

// ------------------------------------------------------------------ node styles as attributes

#[test]
fn discord_node_styles_as_attributes() {
	use bd_css::properties::parse_declaration_str as p;
	use bd_css::style_attr::value as fmt;
	let f = |name: &str, v: &str| fmt(&p(name, v).unwrap()[0].1);
	// canonical serialization
	assert_eq!(f("display", "FLEX"), "flex");
	assert_eq!(f("padding-left", "8.000px"), "8px");
	assert_eq!(f("padding-left", "0.50rem"), "0.5rem");
	assert_eq!(f("background-color", "#5865F2"), "#5865f2");
	assert_eq!(f("background-color", "rgb(0 0 0 / 50%)"), "#00000080");
	assert_eq!(f("opacity", "0.25"), "0.25");
	assert_eq!(f("box-shadow", "0 2px 4px rgba(0,0,0,1)"), "0px 2px 4px 0px #000000");

	// a tree whose nodes expose Discord's styles as attributes
	let mut t = Tree::default();
	let root = t.add(None, "div", |d| d.attrs = vec![("display", "flex"), ("flex-direction", "column")]);
	let a = t.add(Some(root), "div", |d| {
		d.attrs = vec![("display", "flex"), ("background-color", "#5865f2"), ("padding-left", "8px")]
	});
	let b = t.add(Some(root), "div", |d| d.attrs = vec![("display", "block"), ("padding-left", "12px")]);
	let e = engine(
		r##"
        [display=flex] { opacity: 0.5 }
        [flex-direction=column] > [display=flex] { width: 10px }
        [background-color^="#5865"] { color: red }
        [padding-left$="px"]:not([display=flex]) { height: 3px }
        "##,
	);
	let sa = style_of(&e, &t, a);
	assert_eq!(sa.get(P::Opacity), Some(&Value::Number(0.5)));
	assert_eq!(sa.get(P::Width), Some(&px(10.0)));
	assert_eq!(sa.get(P::Color), Some(&rgb(255, 0, 0)));
	assert_eq!(sa.get(P::Height), None);
	let sb = style_of(&e, &t, b);
	assert_eq!(sb.get(P::Opacity), None);
	assert_eq!(sb.get(P::Height), Some(&px(3.0)));
	assert_eq!(style_of(&e, &t, root).get(P::Width), None);
}

#[test]
fn discord_media_features_and_per_window_media() {
	let (t, ids) = fixture();
	let e = engine(
		r#"
        @media (discord-theme: onyx) { .row { color: black } }
        @media (discord-theme: light) { .row { color: white } }
        @media (prefers-color-scheme: dark) { .row { opacity: 0.9 } }
        @media (discord-gradient) { .row { width: 1px } }
        @media (discord-gradient: neon-nights) { .row { width: 2px } }
        @media (discord-gradient: none) { .row { height: 7px } }
        @media (prefers-reduced-motion: reduce) { .row { min-width: 3px } }
        @media (prefers-reduced-motion) { .row { min-height: 3px } }
        @media (discord-message-display: compact) and (max-width: 600px) { .row { max-width: 4px } }
        "#,
	);
	let row = |m: &MediaContext| {
		let mut parent = None;
		for i in [ids[0], ids[1]] {
			parent = Some(e.compute_in(t.n(i), parent.as_ref(), m));
		}
		e.compute_in(t.n(ids[2]), parent.as_ref(), m)
	};
	// main window: Onyx, aurora gradient, wide
	let main = MediaContext {
		theme: DiscordTheme::Onyx,
		gradient: Some("aurora".into()),
		..Default::default()
	};
	let s = row(&main);
	assert_eq!(s.get(P::Color), Some(&rgb(0, 0, 0)));
	assert_eq!(s.get(P::Opacity), Some(&Value::Number(0.9)), "onyx counts as dark");
	assert_eq!(s.get(P::Width), Some(&px(1.0)), "any gradient");
	assert_eq!(s.get(P::Height), None);
	assert_eq!(s.get(P::MinWidth), None);

	// a narrow popout window in light theme, compact, reduced motion, neon gradient
	let popout = MediaContext {
		width: 400.0,
		theme: DiscordTheme::Light,
		gradient: Some("neon-nights".into()),
		reduced_motion: true,
		compact: true,
		..Default::default()
	};
	let s = row(&popout);
	assert_eq!(s.get(P::Color), Some(&rgb(255, 255, 255)));
	assert_eq!(s.get(P::Opacity), None, "light is not dark");
	assert_eq!(s.get(P::Width), Some(&px(2.0)), "named gradient beats boolean (later rule)");
	assert_eq!(s.get(P::MinWidth), Some(&px(3.0)));
	assert_eq!(s.get(P::MinHeight), Some(&px(3.0)));
	assert_eq!(s.get(P::MaxWidth), Some(&px(4.0)));

	// no gradient at all
	let plain = MediaContext::default();
	assert_eq!(row(&plain).get(P::Height), Some(&px(7.0)));
	assert_eq!(row(&plain).get(P::Width), None);
}

#[test]
fn platform_media_features() {
	let (t, ids) = fixture();
	let e = engine(
		r#"
        @media (platform: desktop) { .row { width: 1px } }
        @media (platform: mobile) { .row { width: 2px } }
        @media (platform: ios) { .row { height: 3px } }
        @media (platform: macos) { .row { height: 4px } }
        @media (pointer: coarse) and (hover: none) { .row { padding: 8px } }
        @media (platform: playstation) { .row { color: red } }
        "#,
	);
	let row = |m: &MediaContext| {
		let mut parent = None;
		for i in [ids[0], ids[1]] {
			parent = Some(e.compute_in(t.n(i), parent.as_ref(), m));
		}
		e.compute_in(t.n(ids[2]), parent.as_ref(), m)
	};
	let mac = MediaContext {
		platform: Platform::MacOs,
		coarse_pointer: false,
		can_hover: true,
		..Default::default()
	};
	let s = row(&mac);
	assert_eq!(s.get(P::Width), Some(&px(1.0)));
	assert_eq!(s.get(P::Height), Some(&px(4.0)));
	assert_eq!(s.get(P::PaddingTop), None);
	let iphone = MediaContext {
		platform: Platform::Ios,
		coarse_pointer: true,
		can_hover: false,
		..Default::default()
	};
	let s = row(&iphone);
	assert_eq!(s.get(P::Width), Some(&px(2.0)));
	assert_eq!(s.get(P::Height), Some(&px(3.0)));
	assert_eq!(s.get(P::PaddingTop), Some(&px(8.0)));
	assert_eq!(s.get(P::Color), None, "unknown platform never matches");
	// this build's default
	assert_eq!(MediaContext::default().platform, Platform::current());
	#[cfg(target_os = "macos")]
	assert!(Platform::current().is_desktop() && !MediaContext::default().coarse_pointer);
}

#[test]
fn text_decoration_draws_through_what_is_inside() {
	let (t, [_, side, r1, _, _, _, m1, _, _]) = fixture();
	let e = engine(
		r#"
        #sidebar { text-decoration: line-through red solid }
        .message { text-decoration-line: underline }
        "#,
	);
	assert_eq!(style_of(&e, &t, side).get(P::TextDecorationLine), Some(&Value::Keyword("line-through")));
	// (inside it too)
	assert_eq!(style_of(&e, &t, r1).get(P::TextDecorationLine), Some(&Value::Keyword("line-through")));
	assert_eq!(style_of(&e, &t, m1).get(P::TextDecorationLine), Some(&Value::Keyword("underline")));
}

#[test]
fn has_child_id_hides_only_its_own_box() {
	use bd_css::owned::{NodeData, OwnedTree};
	let e = engine("#dm-nitro-row-anchor { display: none; }\nbox:has(> #dm-nitro-row-anchor) { display: none; }");
	let mut t = OwnedTree::default();
	let mut list = NodeData::new("div");
	list.id = Some("dm-list".into());
	let list = t.add(None, list);
	let mut boxes = vec![];
	for (anchor, first) in [("dm-nitro-row-anchor", true), ("dm-shop-row-anchor", false)] {
		let b = t.add(Some(list), NodeData::new("box"));
		let mut a = NodeData::new("div");
		a.id = Some(anchor.into());
		// (the shop box lists its row first, the anchor second)
		if first {
			t.add(Some(b), a);
			t.add(Some(b), NodeData::new("div"));
		} else {
			t.add(Some(b), NodeData::new("div"));
			t.add(Some(b), a);
		}
		boxes.push(b);
	}
	let root = e.compute(t.node(list), None);
	let nitro = e.compute(t.node(boxes[0]), Some(&root));
	let shop = e.compute(t.node(boxes[1]), Some(&root));
	assert_eq!(nitro.get(P::Display), Some(&Value::Keyword("none")));
	assert_ne!(shop.get(P::Display), Some(&Value::Keyword("none")), "shop box stays");
}

#[test]
fn convert_turns_a_web_palette_into_a_native_theme() {
	let web = ".theme-dark { --background-primary: #101820; --background-secondary: rgba(0, 0, 0, 0.5); --brand-experiment: hsl(200, 80%, 50%); --background-modifier-hover: rgba(255, 255, 255, 0.1); --text-normal: #ffcc00; }
	.chatContent_a { background: red; }";
	let c = bd_css::convert::convert(web, "Fixture");
	assert!(c.css.contains("#chat-messages-section"), "{}", c.css);
	assert!(c.css.contains("#101820"));
	assert!(c.css.contains("#text {") && c.css.contains("color: #ffcc00"), "{}", c.css);
	assert!(c.report.iter().any(|l| l.contains("--background-secondary is translucent")), "{:?}", c.report);
	assert!(c.report.iter().any(|l| l.contains("no window colour")));

	let mut t = Tree::default();
	let root = t.add(None, "div", |_| {});
	let chat = t.add(Some(root), "div", |d| d.id = Some("bg-primary"));
	let hover = t.add(Some(root), "div", |d| {
		d.id = Some("ch-wrap");
		d.state = ElementState::HOVER;
	});
	let mut e = StyleEngine::new();
	e.set_media(MediaContext {
		platform: Platform::Windows,
		..Default::default()
	});
	e.add_sheet(Origin::Theme, "converted", &c.css);
	assert_eq!(bg(&style_of(&e, &t, chat)), Some(&rgb(0x10, 0x18, 0x20)));
	assert!(bg(&style_of(&e, &t, hover)).is_some());
}

#[test]
fn convert_reports_themes_without_a_palette() {
	let c = bd_css::convert::convert(".foo { color: red; }", "Plain");
	assert!(c.report.iter().any(|l| l.contains("nothing to convert")));
}

#[test]
fn convert_can_round_the_panels() {
	let c = bd_css::convert::convert_with(".theme-dark { --background-primary: #101820; }", "R", Some(12.0));
	assert!(c.css.contains("border-radius: 12px"), "{}", c.css);
}
