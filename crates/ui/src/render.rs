//! Computed styles → layout (taffy) → paint list. Backend-independent: a
//! backend only measures text and draws the [`PaintOp`]s.
//!
//! The CSS → layout/paint mapping here is meant to be shared with the
//! Phoenix layout/paint tiers (docs/css-engine.md §5).

use crate::tree::{Flat, NodeId, Tree};
use bd_css::element::ElementKind;
use bd_css::properties::{PropertyId as P, Value};
use bd_css::values::{Color, Length, LengthCtx, Rgba};
use bd_css::{ComputedStyle, MediaContext, StyleEngine};
use taffy::prelude::*;
use taffy::{Overflow, Point};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
	pub x: f32,
	pub y: f32,
	pub w: f32,
	pub h: f32,
}

impl Rect {
	pub fn contains(&self, x: f32, y: f32) -> bool {
		x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
	}
}

#[derive(Clone, Debug, PartialEq)]
pub struct Font {
	pub families: Vec<String>,
	pub size: f32,
	pub weight: f32,
	pub italic: bool,
	pub line_height: f32,
	/// `text-decoration-line`: through / under the text
	pub strike: bool,
	pub underline: bool,
}

/// Horizontal text placement (`text-align`; `start`/`justify` → left,
/// `end` → right for now: no RTL yet).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextAlign {
	#[default]
	Left,
	Center,
	Right,
}

pub(crate) fn text_align(s: &ComputedStyle) -> TextAlign {
	match kw(s, P::TextAlign) {
		Some("center") => TextAlign::Center,
		Some("right") | Some("end") => TextAlign::Right,
		_ => TextAlign::Left,
	}
}

/// Measuring, provided by the backend (its fonts, shaping and image loader).
pub trait TextMeasure {
	/// (width, height) of `text` in `font`, wrapped at `max_width` if given.
	fn measure(&self, text: &str, font: &Font, max_width: Option<f32>) -> (f32, f32);
	/// Intrinsic size of an image/SVG source, if known (loaded).
	fn image_size(&self, _src: &str) -> Option<(f32, f32)> {
		None
	}
}

#[derive(Clone, Debug, PartialEq)]
pub struct BoxShadow {
	pub x: f32,
	pub y: f32,
	pub blur: f32,
	pub spread: f32,
	pub color: Rgba,
	pub inset: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PaintOp {
	Shadow {
		node: NodeId,
		rect: Rect,
		radii: [f32; 4],
		shadow: BoxShadow,
	},
	/// background and border of one element; radii top-left, top-right,
	/// bottom-right, bottom-left; border widths/colors top, right, bottom, left
	Quad {
		node: NodeId,
		rect: Rect,
		background: Option<Rgba>,
		border_widths: [f32; 4],
		border_colors: [Rgba; 4],
		radii: [f32; 4],
	},
	/// `align`: each line's horizontal placement in `rect` (`text-align`)
	Text {
		node: NodeId,
		rect: Rect,
		text: String,
		color: Rgba,
		font: Font,
		align: TextAlign,
	},
	/// `<img src>` in its content box
	Image {
		node: NodeId,
		rect: Rect,
		src: String,
	},
	/// `<svg src>`; monochrome icons are tinted with `color` (CSS `color`)
	Svg {
		node: NodeId,
		rect: Rect,
		src: String,
		color: Rgba,
	},
	PushClip {
		rect: Rect,
		radii: [f32; 4],
	},
	PopClip,
	PushOpacity(f32),
	PopOpacity,
}

const BLACK: Rgba = Rgba {
	r: 0.0,
	g: 0.0,
	b: 0.0,
	a: 1.0,
};

// ------------------------------------------------------------------ styles

/// Cascade for every element (parents before children), then inline `style`.
pub(crate) fn compute_styles(flat: &Flat, tree: &Tree, engine: &StyleEngine, media: &MediaContext) -> Vec<ComputedStyle> {
	let mut out: Vec<ComputedStyle> = Vec::with_capacity(flat.tree.len());
	for i in 0..flat.tree.len() {
		let parent = flat.tree.nodes[i].parent().map(|p| &out[p]);
		let mut s = engine.compute_in(flat.tree.node(i), parent, media);
		if let Some(inline) = tree.inline_style(flat.ids[i]) {
			apply_inline(&mut s, inline, engine, parent);
		}
		out.push(s);
	}
	out
}

/// Restyle only what a state change can affect: the changed elements, their
/// descendants (inheritance, `:hover x` selectors) and their following
/// siblings (`+`, `~`). `styles` holds the previous cascade; returns true if
/// a recomputed style differs in layout (not only paint).
pub(crate) fn restyle(flat: &Flat, tree: &Tree, engine: &StyleEngine, media: &MediaContext, styles: &mut [ComputedStyle], changed: &[usize]) -> bool {
	let n = flat.tree.len();
	let mut redo = vec![false; n];
	let mut relayout = false;
	let siblings = engine.has_sibling_selectors();
	for &i in changed {
		if i >= n {
			continue;
		}
		redo[i] = true;
		if !siblings {
			continue;
		}
		if let Some(p) = flat.tree.nodes[i].parent() {
			let sibs = flat.tree.nodes[p].children();
			if let Some(pos) = sibs.iter().position(|&c| c == i) {
				for &s in &sibs[pos + 1..] {
					redo[s] = true;
				}
			}
		}
	}
	for i in 0..n {
		let parent = flat.tree.nodes[i].parent();
		if !redo[i] && !parent.is_some_and(|p| redo[p]) {
			continue;
		}
		redo[i] = true;
		let mut s = engine.compute_in(flat.tree.node(i), parent.map(|p| &styles[p]), media);
		if let Some(inline) = tree.inline_style(flat.ids[i]) {
			apply_inline(&mut s, inline, engine, parent.map(|p| &styles[p]));
		}
		relayout |= !same_layout(&s, &styles[i]);
		styles[i] = s;
	}
	relayout
}

/// `style="a: b; c: d"`: highest priority, like the web's inline styles.
fn apply_inline(s: &mut ComputedStyle, inline: &str, engine: &StyleEngine, parent: Option<&ComputedStyle>) {
	for decl in inline.split(';') {
		let Some((name, value)) = decl.split_once(':') else { continue };
		let Ok(vals) = bd_css::properties::parse_declaration_str(name.trim(), value.trim()) else {
			continue;
		};
		for (p, v) in vals {
			if p == P::FontSize {
				if let Value::Length(l) = &v {
					let parent_font = parent.map(|p| p.font_size).unwrap_or(s.font_size);
					let ctx = LengthCtx {
						font_size: parent_font,
						..engine.length_ctx(s)
					};
					let r = l.resolve(&ctx);
					s.font_size = r.px + parent_font * r.percent / 100.0;
				}
			}
			s.props.insert(p, v);
		}
	}
}

// ------------------------------------------------------------------ layout

fn px(l: &Length, ctx: &LengthCtx) -> (f32, f32) {
	let r = l.resolve(ctx);
	(r.px, r.percent)
}

fn lp(v: Option<&Value>, ctx: &LengthCtx) -> LengthPercentage {
	match v {
		Some(Value::Length(l)) => match px(l, ctx) {
			(p, pc) if pc != 0.0 && p == 0.0 => LengthPercentage::percent(pc / 100.0),
			(p, _) => LengthPercentage::length(p),
		},
		_ => LengthPercentage::length(0.0),
	}
}

fn lpa(v: Option<&Value>, ctx: &LengthCtx, default: LengthPercentageAuto) -> LengthPercentageAuto {
	match v {
		Some(Value::Length(l)) => match px(l, ctx) {
			(p, pc) if pc != 0.0 && p == 0.0 => LengthPercentageAuto::percent(pc / 100.0),
			(p, _) => LengthPercentageAuto::length(p),
		},
		Some(Value::Auto) => LengthPercentageAuto::auto(),
		_ => default,
	}
}

fn dim(v: Option<&Value>, ctx: &LengthCtx) -> Dimension {
	match v {
		Some(Value::Length(l)) => match px(l, ctx) {
			(p, pc) if pc != 0.0 && p == 0.0 => Dimension::percent(pc / 100.0),
			(p, _) => Dimension::length(p),
		},
		_ => Dimension::auto(),
	}
}

fn kw(s: &ComputedStyle, p: P) -> Option<&'static str> {
	match s.get(p) {
		Some(Value::Keyword(k)) => Some(k),
		_ => None,
	}
}

fn num(s: &ComputedStyle, p: P) -> Option<f32> {
	match s.get(p) {
		Some(Value::Number(n)) => Some(*n),
		_ => None,
	}
}

/// A border side counts only when its style isn't `none`/`hidden` (CSS).
fn border_width(s: &ComputedStyle, w: P, st: P, ctx: &LengthCtx) -> f32 {
	match kw(s, st) {
		None | Some("none") | Some("hidden") => 0.0,
		_ => match s.get(w) {
			Some(Value::Length(l)) => l.resolve(ctx).px,
			_ => 3.0, // `medium`
		},
	}
}

fn align_items(k: Option<&str>) -> Option<AlignItems> {
	Some(match k? {
		"flex-start" | "start" => AlignItems::FLEX_START,
		"flex-end" | "end" => AlignItems::FLEX_END,
		"center" => AlignItems::CENTER,
		"baseline" => AlignItems::BASELINE,
		"stretch" => AlignItems::STRETCH,
		_ => return None,
	})
}

fn align_content(k: Option<&str>) -> Option<AlignContent> {
	Some(match k? {
		"flex-start" | "start" => AlignContent::FLEX_START,
		"flex-end" | "end" => AlignContent::FLEX_END,
		"center" => AlignContent::CENTER,
		"stretch" => AlignContent::STRETCH,
		"space-between" => AlignContent::SPACE_BETWEEN,
		"space-around" => AlignContent::SPACE_AROUND,
		"space-evenly" => AlignContent::SPACE_EVENLY,
		_ => return None,
	})
}

/// CSS computed style → taffy style.
pub fn taffy_style(s: &ComputedStyle, ctx: &LengthCtx) -> Style {
	let mut t = Style {
		display: Display::Block,
		..Style::default()
	};
	match kw(s, P::Display) {
		Some("none") => t.display = Display::None,
		Some("flex") => t.display = Display::Flex,
		_ => {}
	}
	t.position = match kw(s, P::Position) {
		Some("relative") => Position::Relative,
		Some("absolute") => Position::Absolute,
		Some("fixed") => Position::Fixed,
		Some("sticky") => Position::Sticky,
		_ => Position::Static,
	};
	let auto = LengthPercentageAuto::auto();
	t.inset = taffy::Rect {
		top: lpa(s.get(P::Top), ctx, auto),
		right: lpa(s.get(P::Right), ctx, auto),
		bottom: lpa(s.get(P::Bottom), ctx, auto),
		left: lpa(s.get(P::Left), ctx, auto),
	};
	t.size = Size {
		width: dim(s.get(P::Width), ctx),
		height: dim(s.get(P::Height), ctx),
	};
	t.min_size = Size {
		width: lpa(s.get(P::MinWidth), ctx, auto),
		height: lpa(s.get(P::MinHeight), ctx, auto),
	};
	t.max_size = Size {
		width: lpa(s.get(P::MaxWidth), ctx, auto),
		height: lpa(s.get(P::MaxHeight), ctx, auto),
	};
	let zero = LengthPercentageAuto::length(0.0);
	t.margin = taffy::Rect {
		top: lpa(s.get(P::MarginTop), ctx, zero),
		right: lpa(s.get(P::MarginRight), ctx, zero),
		bottom: lpa(s.get(P::MarginBottom), ctx, zero),
		left: lpa(s.get(P::MarginLeft), ctx, zero),
	};
	t.padding = taffy::Rect {
		top: lp(s.get(P::PaddingTop), ctx),
		right: lp(s.get(P::PaddingRight), ctx),
		bottom: lp(s.get(P::PaddingBottom), ctx),
		left: lp(s.get(P::PaddingLeft), ctx),
	};
	t.border = taffy::Rect {
		top: LengthPercentage::length(border_width(s, P::BorderTopWidth, P::BorderTopStyle, ctx)),
		right: LengthPercentage::length(border_width(s, P::BorderRightWidth, P::BorderRightStyle, ctx)),
		bottom: LengthPercentage::length(border_width(s, P::BorderBottomWidth, P::BorderBottomStyle, ctx)),
		left: LengthPercentage::length(border_width(s, P::BorderLeftWidth, P::BorderLeftStyle, ctx)),
	};
	t.flex_direction = match kw(s, P::FlexDirection) {
		Some("row-reverse") => FlexDirection::RowReverse,
		Some("column") => FlexDirection::Column,
		Some("column-reverse") => FlexDirection::ColumnReverse,
		_ => FlexDirection::Row,
	};
	t.flex_wrap = match kw(s, P::FlexWrap) {
		Some("wrap") => FlexWrap::Wrap,
		Some("wrap-reverse") => FlexWrap::WrapReverse,
		_ => FlexWrap::NoWrap,
	};
	t.flex_grow = num(s, P::FlexGrow).unwrap_or(0.0);
	t.flex_shrink = num(s, P::FlexShrink).unwrap_or(1.0);
	t.flex_basis = dim(s.get(P::FlexBasis), ctx);
	t.gap = Size {
		width: lp(s.get(P::ColumnGap), ctx),
		height: lp(s.get(P::RowGap), ctx),
	};
	if let Some(a) = align_items(kw(s, P::AlignItems)) {
		t.align_items = a;
	}
	t.align_self = align_items(kw(s, P::AlignSelf));
	if let Some(a) = align_content(kw(s, P::AlignContent)) {
		t.align_content = a;
	}
	if let Some(a) = align_content(kw(s, P::JustifyContent)) {
		t.justify_content = a;
	}
	let overflow = |p| match kw(s, p) {
		Some("hidden") | Some("clip") => Overflow::Hidden,
		Some("scroll") | Some("auto") => Overflow::Scroll,
		_ => Overflow::Visible,
	};
	t.overflow = Point {
		x: overflow(P::OverflowX),
		y: overflow(P::OverflowY),
	};
	t.aspect_ratio = num(s, P::AspectRatio);
	t
}

pub(crate) fn font_of(s: &ComputedStyle) -> Font {
	let families = match s.get(P::FontFamily) {
		Some(Value::FontFamily(f)) => f.clone(),
		_ => vec![],
	};
	let line_height = match s.get(P::LineHeight) {
		Some(Value::Number(n)) => n * s.font_size,
		Some(Value::Length(Length::Px(p))) => *p,
		_ => s.font_size * 1.2,
	};
	let deco = kw(s, P::TextDecorationLine);
	Font {
		families,
		size: s.font_size,
		weight: num(s, P::FontWeight).unwrap_or(400.0),
		italic: kw(s, P::FontStyle) == Some("italic"),
		line_height,
		strike: deco == Some("line-through"),
		underline: deco == Some("underline"),
	}
}

/// Layout of the last frame: relative boxes (from taffy) and content sizes.
/// Absolute positions are derived with scroll offsets by [`position`], so
/// scrolling doesn't re-run layout.
#[derive(Clone, Debug, Default)]
pub(crate) struct Layout {
	/// (x, y) relative to the parent's border box, (w, h)
	pub rel: Vec<Rect>,
	/// scrollable content size (w, h)
	pub content: Vec<(f32, f32)>,
}

fn is_measured(tree: &Tree, id: NodeId) -> bool {
	tree.text_of(id).is_some() || matches!(tree.kind_of(id), Some(ElementKind::Img | ElementKind::Svg | ElementKind::Input))
}

pub(crate) fn layout(
	flat: &Flat,
	tree: &Tree,
	styles: &[ComputedStyle],
	engine: &StyleEngine,
	viewport: (f32, f32),
	text: &dyn TextMeasure,
) -> Layout {
	// node context: Some(flat index) for measured leaves
	let mut t: TaffyTree<usize> = TaffyTree::new();
	let n = flat.tree.len();
	let mut ids: Vec<Option<taffy::NodeId>> = vec![None; n];
	// children before parents
	for i in (0..n).rev() {
		let s = &styles[i];
		let ctx = engine.length_ctx(s);
		let style = taffy_style(s, &ctx);
		let node = if is_measured(tree, flat.ids[i]) {
			t.new_leaf_with_context(style, i)
		} else {
			let kids: Vec<taffy::NodeId> = flat.tree.nodes[i].children().iter().filter_map(|&c| ids[c]).collect();
			t.new_with_children(style, &kids)
		};
		ids[i] = node.ok();
	}
	let roots: Vec<taffy::NodeId> = (0..n).filter(|&i| flat.tree.nodes[i].parent().is_none()).filter_map(|i| ids[i]).collect();
	let viewport_style = Style {
		display: Display::Block,
		size: Size {
			width: Dimension::length(viewport.0),
			height: Dimension::length(viewport.1),
		},
		..Style::default()
	};
	let Ok(root) = t.new_with_children(viewport_style, &roots) else {
		return Layout {
			rel: vec![Rect::default(); n],
			content: vec![(0.0, 0.0); n],
		};
	};
	let avail = Size {
		width: AvailableSpace::Definite(viewport.0),
		height: AvailableSpace::Definite(viewport.1),
	};
	// every leaf goes through taffy's leaf layout (it applies the style);
	// measured leaves supply their content size from the backend
	let _ = t.compute_layout_with_measure(root, avail, |input, _, ctx, style| {
		let leaf = ctx.map(|i| *i);
		taffy::compute_leaf_layout(
			input,
			style,
			|_, _| 0.0,
			|known, available| {
				let Some(i) = leaf else { return Size::ZERO };
				let id = flat.ids[i];
				let font = font_of(&styles[i]);
				let (w, h) = if let Some(s) = tree.text_of(id) {
					let max_w = known.width.or(match available.width {
						AvailableSpace::Definite(w) => Some(w),
						_ => None,
					});
					text.measure(s, &font, max_w)
				} else if tree.kind_of(id) == Some(ElementKind::Input) {
					// like browsers: about 20 characters wide, one line high
					(font.size * 10.0, font.line_height)
				} else {
					tree.attr(id, "src").and_then(|src| text.image_size(src)).unwrap_or((0.0, 0.0))
				};
				Size {
					width: known.width.unwrap_or(w),
					height: known.height.unwrap_or(h),
				}
			},
		)
	});
	let mut rel = vec![Rect::default(); n];
	let mut content = vec![(0.0, 0.0); n];
	for i in 0..n {
		let Some(id) = ids[i] else { continue };
		let Ok(l) = t.layout(id) else { continue };
		rel[i] = Rect {
			x: l.location.x,
			y: l.location.y,
			w: l.size.width,
			h: l.size.height,
		};
		content[i] = (l.scrollable_overflow_rect.right, l.scrollable_overflow_rect.bottom);
	}
	Layout { rel, content }
}

pub(crate) fn scrolls(s: &ComputedStyle) -> (bool, bool) {
	let sc = |p| matches!(kw(s, p), Some("scroll") | Some("auto"));
	(sc(P::OverflowX), sc(P::OverflowY))
}

fn clips(s: &ComputedStyle) -> bool {
	let c = |p| matches!(kw(s, p), Some("hidden") | Some("clip") | Some("scroll") | Some("auto"));
	c(P::OverflowX) || c(P::OverflowY)
}

/// `position: absolute` or `fixed`: out of flow, placed against a containing
/// block rather than the parent.
fn out_of_flow(s: &ComputedStyle) -> bool {
	matches!(kw(s, P::Position), Some("absolute" | "fixed"))
}

/// The containing block of an out-of-flow box: its nearest positioned
/// ancestor (`fixed`: none), or none for the window.
fn containing_block(flat: &Flat, styles: &[ComputedStyle], i: usize) -> Option<usize> {
	if kw(&styles[i], P::Position) == Some("fixed") {
		return None;
	}
	let mut p = flat.tree.nodes[i].parent();
	while let Some(a) = p {
		if matches!(kw(&styles[a], P::Position), Some("relative" | "absolute" | "fixed" | "sticky")) {
			return Some(a);
		}
		p = flat.tree.nodes[a].parent();
	}
	None
}

/// Absolute rects (scroll offsets applied) and each element's visible clip
/// (intersection of its clipping ancestors), for paint and hit-testing.
pub(crate) fn position(flat: &Flat, tree: &Tree, styles: &[ComputedStyle], l: &Layout) -> (Vec<Rect>, Vec<Option<Rect>>) {
	let n = flat.tree.len();
	let mut rects = vec![Rect::default(); n];
	let mut clip: Vec<Option<Rect>> = vec![None; n];
	for i in 0..n {
		let r = l.rel[i];
		// taffy places an out-of-flow box relative to its containing block,
		// and only that block's clipping applies to it
		let origin = if out_of_flow(&styles[i]) {
			containing_block(flat, styles, i)
		} else {
			flat.tree.nodes[i].parent()
		};
		let (ox, oy, parent_clip) = match origin {
			Some(p) => {
				let (sx, sy) = tree.get(flat.ids[p]).scroll;
				let pc = if clips(&styles[p]) {
					Some(intersect(clip[p], rects[p]))
				} else {
					clip[p]
				};
				(rects[p].x - sx, rects[p].y - sy, pc)
			}
			None => (0.0, 0.0, None),
		};
		rects[i] = Rect {
			x: ox + r.x,
			y: oy + r.y,
			w: r.w,
			h: r.h,
		};
		clip[i] = parent_clip;
	}
	(rects, clip)
}

fn intersect(a: Option<Rect>, b: Rect) -> Rect {
	let Some(a) = a else { return b };
	let x = a.x.max(b.x);
	let y = a.y.max(b.y);
	Rect {
		x,
		y,
		w: ((a.x + a.w).min(b.x + b.w) - x).max(0.0),
		h: ((a.y + a.h).min(b.y + b.h) - y).max(0.0),
	}
}

/// Paint order: tree order, siblings sorted by `z-index` (stable); out-of-flow
/// (`absolute`/`fixed`) boxes after everything in flow, like CSS's
/// positioned layer, so a popout isn't covered by later siblings of its
/// ancestors (hit-testing uses the same order).
pub(crate) fn paint_order(flat: &Flat, styles: &[ComputedStyle]) -> Vec<usize> {
	fn z(s: &ComputedStyle) -> i32 {
		match s.get(P::ZIndex) {
			Some(Value::Number(n)) => *n as i32,
			_ => 0,
		}
	}
	fn walk(i: usize, flat: &Flat, styles: &[ComputedStyle], out: &mut Vec<usize>, later: &mut Vec<usize>) {
		out.push(i);
		let mut kids = flat.tree.nodes[i].children().to_vec();
		kids.sort_by_key(|&c| z(&styles[c]));
		for c in kids {
			if out_of_flow(&styles[c]) {
				later.push(c);
			} else {
				walk(c, flat, styles, out, later);
			}
		}
	}
	let mut roots: Vec<usize> = (0..flat.tree.len()).filter(|&i| flat.tree.nodes[i].parent().is_none()).collect();
	roots.sort_by_key(|&r| z(&styles[r]));
	let mut out = vec![];
	let mut later = vec![];
	for r in roots {
		walk(r, flat, styles, &mut out, &mut later);
	}
	// each out-of-flow layer may hold more of its own: paint them in turn
	while !later.is_empty() {
		let mut layer = std::mem::take(&mut later);
		layer.sort_by_key(|&i| z(&styles[i]));
		for i in layer {
			walk(i, flat, styles, &mut out, &mut later);
		}
	}
	out
}

// ------------------------------------------------------------------ paint

fn color(v: Option<&Value>, current: Rgba) -> Option<Rgba> {
	match v {
		Some(Value::Color(Color::Rgba(c))) => Some(*c),
		Some(Value::Color(Color::CurrentColor)) => Some(current),
		_ => None,
	}
}

fn text_color(s: &ComputedStyle) -> Rgba {
	color(s.get(P::Color), BLACK).unwrap_or(BLACK)
}

const SELECTION: Rgba = Rgba {
	r: 0.345,
	g: 0.396,
	b: 0.949,
	a: 0.35,
};

/// Inputs' char boundaries measured while painting (for caret placement).
pub(crate) type Boundaries = Vec<(NodeId, Vec<f32>, f32)>;

/// Multi-line inputs' geometry from the last paint: per line its first char
/// and char boundaries; the vertical scroll; the line height.
pub(crate) type LineGeometry = Vec<(NodeId, Vec<(usize, Vec<f32>)>, f32, f32)>;

/// Paint list (siblings ordered by `z-index`) + input caret geometry.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint(
	flat: &Flat,
	tree: &Tree,
	styles: &[ComputedStyle],
	rects: &[Rect],
	clip: &[Option<Rect>],
	content: &[(f32, f32)],
	engine: &StyleEngine,
	focused: Option<NodeId>,
	hot_bar: Option<(NodeId, bool)>,
	text: &dyn TextMeasure,
) -> (Vec<PaintOp>, Boundaries, Vec<Bar>, LineGeometry) {
	let mut cx = Paint {
		flat,
		tree,
		styles,
		rects,
		content,
		engine,
		focused,
		hot_bar,
		text,
		ops: vec![],
		boundaries: vec![],
		bars: vec![],
		lines: vec![],
		later: vec![],
	};
	let mut roots: Vec<usize> = (0..flat.tree.len()).filter(|&i| flat.tree.nodes[i].parent().is_none()).collect();
	roots.sort_by_key(|&r| z_of(&styles[r]));
	for r in roots {
		cx.node(r);
	}
	// out-of-flow boxes on top (the same order as `paint_order`, which
	// hit-testing uses), clipped only by their containing block's clip
	while !cx.later.is_empty() {
		let mut layer = std::mem::take(&mut cx.later);
		layer.sort_by_key(|&i| z_of(&styles[i]));
		for i in layer {
			if let Some(rect) = clip[i] {
				cx.ops.push(PaintOp::PushClip { rect, radii: [0.0; 4] });
				cx.node(i);
				cx.ops.push(PaintOp::PopClip);
			} else {
				cx.node(i);
			}
		}
	}
	(cx.ops, cx.boundaries, cx.bars, cx.lines)
}

/// Two styles lay out the same: they differ at most in paint-only
/// properties (a `:hover` that only recolours needs no new layout).
pub(crate) fn same_layout(a: &ComputedStyle, b: &ComputedStyle) -> bool {
	fn paint_only(p: P) -> bool {
		matches!(
			p,
			P::Color
				| P::BackgroundColor
				| P::BorderTopColor
				| P::BorderRightColor
				| P::BorderBottomColor
				| P::BorderLeftColor
				| P::Opacity
				| P::BoxShadow
				| P::Visibility
				| P::Cursor
				| P::ScrollbarThumbColor
				| P::ScrollbarTrackColor
		)
	}
	if a.font_size != b.font_size {
		return false;
	}
	a.props
		.iter()
		.filter(|(p, _)| !paint_only(**p))
		.eq(b.props.iter().filter(|(p, _)| !paint_only(**p)))
}

// ------------------------------------------------------------------ scrollbars

/// An overlay scrollbar of a scroll container (from the last paint; also
/// what hit-testing and dragging use).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
	pub node: NodeId,
	pub vertical: bool,
	pub track: Rect,
	pub thumb: Rect,
	/// largest scroll offset on this axis
	pub max: f32,
}

/// Scrollbars of an element: one per axis that scrolls and overflows.
/// `scrollbar-width: auto | thin | none`.
pub(crate) fn scrollbars(node: NodeId, rect: Rect, content: (f32, f32), scroll: (f32, f32), s: &ComputedStyle) -> Vec<Bar> {
	let w = match kw(s, P::ScrollbarWidth) {
		Some("none") => return vec![],
		Some("thin") => 6.0,
		_ => 9.0,
	};
	let (sx, sy) = scrolls(s);
	let over_y = sy && content.1 > rect.h + 0.5;
	let over_x = sx && content.0 > rect.w + 0.5;
	let inset = 2.0;
	let mut out = vec![];
	let bar = |vertical: bool| {
		let (len, total, off, max) = if vertical {
			(rect.h, content.1, scroll.1, content.1 - rect.h)
		} else {
			(rect.w, content.0, scroll.0, content.0 - rect.w)
		};
		// leave the corner free when both bars show
		let other = if vertical { over_x } else { over_y };
		let track_len = (len - 2.0 * inset - if other { w } else { 0.0 }).max(0.0);
		let thumb_len = (track_len * len / total).clamp(20.0_f32.min(track_len), track_len);
		let pos = if max > 0.0 {
			(track_len - thumb_len) * (off / max).clamp(0.0, 1.0)
		} else {
			0.0
		};
		let track = if vertical {
			Rect {
				x: rect.x + rect.w - w - inset,
				y: rect.y + inset,
				w,
				h: track_len,
			}
		} else {
			Rect {
				x: rect.x + inset,
				y: rect.y + rect.h - w - inset,
				w: track_len,
				h: w,
			}
		};
		let thumb = if vertical {
			Rect {
				y: track.y + pos,
				h: thumb_len,
				..track
			}
		} else {
			Rect {
				x: track.x + pos,
				w: thumb_len,
				..track
			}
		};
		Bar {
			node,
			vertical,
			track,
			thumb,
			max,
		}
	};
	if over_y {
		out.push(bar(true));
	}
	if over_x {
		out.push(bar(false));
	}
	out
}

fn z_of(s: &ComputedStyle) -> i32 {
	match s.get(P::ZIndex) {
		Some(Value::Number(n)) => *n as i32,
		_ => 0,
	}
}

struct Paint<'a> {
	flat: &'a Flat,
	tree: &'a Tree,
	styles: &'a [ComputedStyle],
	rects: &'a [Rect],
	/// scrollable content size per element (scrollbars)
	content: &'a [(f32, f32)],
	engine: &'a StyleEngine,
	focused: Option<NodeId>,
	/// scrollbar under the pointer or being dragged
	hot_bar: Option<(NodeId, bool)>,
	text: &'a dyn TextMeasure,
	ops: Vec<PaintOp>,
	boundaries: Boundaries,
	bars: Vec<Bar>,
	lines: LineGeometry,
	/// out-of-flow boxes met on the way: painted after the rest
	later: Vec<usize>,
}

impl Paint<'_> {
	fn node(&mut self, i: usize) {
		let s = &self.styles[i];
		if kw(s, P::Display) == Some("none") {
			return;
		}
		let node = self.flat.ids[i];
		let rect = self.rects[i];
		let ctx = self.engine.length_ctx(s);
		let visible = !matches!(kw(s, P::Visibility), Some("hidden") | Some("collapse"));
		let opacity = num(s, P::Opacity).unwrap_or(1.0);
		if opacity <= 0.0 {
			return;
		}
		if opacity < 1.0 {
			self.ops.push(PaintOp::PushOpacity(opacity));
		}
		let current = text_color(s);
		let radius = |p| match s.get(p) {
			Some(Value::Length(l)) => {
				let r = l.resolve(&ctx);
				r.px + rect.w.min(rect.h) * r.percent / 100.0
			}
			_ => 0.0,
		};
		let radii = [
			radius(P::BorderTopLeftRadius),
			radius(P::BorderTopRightRadius),
			radius(P::BorderBottomRightRadius),
			radius(P::BorderBottomLeftRadius),
		];
		let border_widths = [
			border_width(s, P::BorderTopWidth, P::BorderTopStyle, &ctx),
			border_width(s, P::BorderRightWidth, P::BorderRightStyle, &ctx),
			border_width(s, P::BorderBottomWidth, P::BorderBottomStyle, &ctx),
			border_width(s, P::BorderLeftWidth, P::BorderLeftStyle, &ctx),
		];
		if visible {
			if let Some(Value::Shadows(list)) = s.get(P::BoxShadow) {
				for sh in list.iter().rev() {
					self.ops.push(PaintOp::Shadow {
						node,
						rect,
						radii,
						shadow: BoxShadow {
							x: sh.x.resolve(&ctx).px,
							y: sh.y.resolve(&ctx).px,
							blur: sh.blur.resolve(&ctx).px,
							spread: sh.spread.resolve(&ctx).px,
							color: sh
								.color
								.as_ref()
								.map(|c| match c {
									Color::Rgba(c) => *c,
									Color::CurrentColor => current,
								})
								.unwrap_or(current),
							inset: sh.inset,
						},
					});
				}
			}
			let background = color(s.get(P::BackgroundColor), current).filter(|c| c.a > 0.0);
			let border_colors = [P::BorderTopColor, P::BorderRightColor, P::BorderBottomColor, P::BorderLeftColor]
				.map(|p| color(s.get(p), current).unwrap_or(current));
			if background.is_some() || border_widths.iter().any(|&w| w > 0.0) {
				self.ops.push(PaintOp::Quad {
					node,
					rect,
					background,
					border_widths,
					border_colors,
					radii,
				});
			}
			let content = content_box(rect, s, &ctx, border_widths);
			if let Some(t) = self.tree.text_of(node) {
				if !t.is_empty() {
					self.ops.push(PaintOp::Text {
						node,
						rect,
						text: t.to_owned(),
						color: current,
						font: font_of(s),
						align: text_align(s),
					});
				}
			}
			match self.tree.kind_of(node) {
				Some(ElementKind::Img) => {
					if let Some(src) = self.tree.attr(node, "src") {
						self.ops.push(PaintOp::Image {
							node,
							rect: content,
							src: src.to_owned(),
						});
					}
				}
				Some(ElementKind::Svg) => {
					if let Some(src) = self.tree.attr(node, "src") {
						self.ops.push(PaintOp::Svg {
							node,
							rect: content,
							src: src.to_owned(),
							color: current,
						});
					}
				}
				Some(ElementKind::Input) => self.input(node, content, s, current),
				_ => {}
			}
		}
		let clip = clips(s);
		if clip {
			self.ops.push(PaintOp::PushClip { rect, radii });
		}
		let mut kids = self.flat.tree.nodes[i].children().to_vec();
		kids.sort_by_key(|&c| z_of(&self.styles[c]));
		for c in kids {
			if out_of_flow(&self.styles[c]) {
				self.later.push(c);
			} else {
				self.node(c);
			}
		}
		if clip {
			self.ops.push(PaintOp::PopClip);
		}
		// overlay scrollbars, above the content
		if visible && scrolls(s) != (false, false) {
			let scroll = self.tree.get(node).scroll;
			let content = self.content.get(i).copied().unwrap_or_default();
			for bar in scrollbars(node, rect, content, scroll, s) {
				let hot = self.hot_bar == Some((node, bar.vertical));
				let r = if bar.vertical { bar.track.w } else { bar.track.h } / 2.0;
				if let Some(track) = color(s.get(P::ScrollbarTrackColor), current).filter(|c| c.a > 0.0) {
					self.ops.push(PaintOp::Quad {
						node,
						rect: bar.track,
						background: Some(track),
						border_widths: [0.0; 4],
						border_colors: [track; 4],
						radii: [r; 4],
					});
				}
				let base = color(s.get(P::ScrollbarThumbColor), current).unwrap_or(Rgba {
					r: 0.6,
					g: 0.62,
					b: 0.66,
					a: 0.45,
				});
				let thumb = if hot {
					Rgba {
						a: (base.a * 1.6).min(1.0),
						..base
					}
				} else {
					base
				};
				self.ops.push(PaintOp::Quad {
					node,
					rect: bar.thumb,
					background: Some(thumb),
					border_widths: [0.0; 4],
					border_colors: [thumb; 4],
					radii: [r; 4],
				});
				self.bars.push(bar);
			}
		}
		if opacity < 1.0 {
			self.ops.push(PaintOp::PopOpacity);
		}
	}

	/// Value (or placeholder), selection and caret, scrolled so the caret
	/// is visible.
	fn input(&mut self, node: NodeId, content: Rect, s: &ComputedStyle, current: Rgba) {
		if self.tree.attr(node, "multiline").is_some() {
			return self.input_multiline(node, content, s, current);
		}
		let Some(st) = &self.tree.get(node).input else { return };
		let font = font_of(s);
		let chars: Vec<(usize, char)> = st.value.char_indices().collect();
		let mut bounds = Vec::with_capacity(chars.len() + 1);
		bounds.push(0.0);
		for k in 1..=chars.len() {
			let end = chars.get(k).map(|c| c.0).unwrap_or(st.value.len());
			bounds.push(self.text.measure(&st.value[..end], &font, None).0);
		}
		let caret_x = bounds.get(st.caret).copied().unwrap_or(0.0);
		// keep the caret inside the content box
		let mut offset = st.offset;
		if caret_x - offset > content.w {
			offset = caret_x - content.w;
		}
		if caret_x < offset {
			offset = caret_x;
		}
		self.boundaries.push((node, bounds.clone(), offset));
		self.ops.push(PaintOp::PushClip {
			rect: content,
			radii: [0.0; 4],
		});
		let focused = self.focused == Some(node);
		let (a, b) = st.selection();
		if focused && a != b {
			let (x0, x1) = (bounds[a], bounds[b]);
			self.ops.push(PaintOp::Quad {
				node,
				rect: Rect {
					x: content.x + x0 - offset,
					y: content.y,
					w: x1 - x0,
					h: font.line_height,
				},
				background: Some(SELECTION),
				border_widths: [0.0; 4],
				border_colors: [current; 4],
				radii: [0.0; 4],
			});
		}
		let text_rect = Rect {
			x: content.x - offset,
			y: content.y,
			w: bounds.last().copied().unwrap_or(0.0),
			h: font.line_height,
		};
		if st.value.is_empty() {
			if let Some(p) = self.tree.attr(node, "placeholder") {
				let dim = Rgba {
					a: current.a * 0.5,
					..current
				};
				// its own width: the empty value's is 0, which would wrap it per letter
				let w = self.text.measure(p, &font, None).0;
				self.ops.push(PaintOp::Text {
					node,
					rect: Rect {
						x: content.x,
						w,
						..text_rect
					},
					text: p.to_owned(),
					color: dim,
					font: font.clone(),
					align: TextAlign::Left,
				});
			}
		} else {
			self.ops.push(PaintOp::Text {
				node,
				rect: text_rect,
				text: st.value.clone(),
				color: current,
				font: font.clone(),
				align: TextAlign::Left,
			});
		}
		if focused {
			self.ops.push(PaintOp::Quad {
				node,
				rect: Rect {
					x: content.x + caret_x - offset,
					y: content.y,
					w: 1.0,
					h: font.line_height,
				},
				background: Some(current),
				border_widths: [0.0; 4],
				border_colors: [current; 4],
				radii: [0.0; 4],
			});
		}
		self.ops.push(PaintOp::PopClip);
	}
}

impl Paint<'_> {
	/// A multi-line input (`<input multiline>`, a code editor with
	/// `line-numbers` and `lang="css"`): lines, gutter, highlighted spans,
	/// selection, caret, scrolled so the caret stays in view.
	fn input_multiline(&mut self, node: NodeId, content: Rect, s: &ComputedStyle, current: Rgba) {
		let Some(st) = &self.tree.get(node).input else { return };
		let font = font_of(s);
		let lh = font.line_height.max(1.0);
		let focused = self.focused == Some(node);
		// lines: (first char, text)
		let mut lines: Vec<(usize, &str)> = vec![];
		let mut start_ch = 0;
		for l in st.value.split('\n') {
			lines.push((start_ch, l));
			start_ch += l.chars().count() + 1;
		}
		let caret_line = lines.iter().rposition(|(c, _)| *c <= st.caret).unwrap_or(0);
		// gutter with line numbers
		let numbers = self.tree.attr(node, "line-numbers").is_some();
		let digits = lines.len().to_string();
		let gutter = if numbers {
			self.text.measure(&digits, &font, None).0 + 14.0
		} else {
			0.0
		};
		let text_x = content.x + gutter;
		let text_w = (content.w - gutter).max(0.0);
		// keep the caret line in view
		let mut scroll_y = st.scroll_y;
		let cy = caret_line as f32 * lh;
		if focused && st.reveal {
			if cy - scroll_y > content.h - lh {
				scroll_y = cy - (content.h - lh);
			}
			if cy < scroll_y {
				scroll_y = cy;
			}
		}
		scroll_y = scroll_y.clamp(0.0, (lines.len() as f32 * lh - content.h).max(0.0));
		let spans = (self.tree.attr(node, "lang") == Some("css"))
			.then(|| crate::highlight::css(&st.value))
			.unwrap_or_default();
		// `diagnostics="line,col,error|warning\n…"` (1-based line)
		let diags: Vec<(usize, u32, bool)> = self
			.tree
			.attr(node, "diagnostics")
			.map(|d| {
				d.lines()
					.filter_map(|l| {
						let mut p = l.split(',');
						Some((
							p.next()?.trim().parse().ok()?,
							p.next()?.trim().parse().ok()?,
							p.next().is_some_and(|k| k.trim() == "error"),
						))
					})
					.collect()
			})
			.unwrap_or_default();
		let (sa, sb) = st.selection();
		let mut geometry: Vec<(usize, Vec<f32>)> = Vec::with_capacity(lines.len());
		// byte offset of each line's start in the value
		let mut line_byte = 0;
		self.ops.push(PaintOp::PushClip {
			rect: content,
			radii: [0.0; 4],
		});
		let caret_x_line = {
			// horizontal scroll: from the caret line
			let (c0, l) = lines[caret_line];
			let col = st.caret - c0;
			let end = l.char_indices().nth(col).map(|(b, _)| b).unwrap_or(l.len());
			self.text.measure(&l[..end], &font, None).0
		};
		let mut offset = st.offset;
		if focused && st.reveal {
			if caret_x_line - offset > text_w - 2.0 {
				offset = caret_x_line - text_w + 2.0;
			}
			if caret_x_line < offset {
				offset = caret_x_line;
			}
		}
		for (li, (c0, l)) in lines.iter().enumerate() {
			let y = content.y + li as f32 * lh - scroll_y;
			let chars: Vec<(usize, char)> = l.char_indices().collect();
			let visible = y + lh >= content.y && y <= content.y + content.h;
			// boundaries only for visible lines (clicks and caret need them)
			let mut bounds = Vec::with_capacity(chars.len() + 1);
			if visible || li == caret_line {
				bounds.push(0.0);
				for k in 1..=chars.len() {
					let end = chars.get(k).map(|c| c.0).unwrap_or(l.len());
					bounds.push(self.text.measure(&l[..end], &font, None).0);
				}
			}
			if visible {
				let x0 = text_x - offset;
				// selection on this line
				let (lo, hi) = (sa.max(*c0), sb.min(c0 + chars.len() + 1));
				if focused && sa != sb && lo < hi {
					let a = bounds[(lo - c0).min(chars.len())];
					let b = if hi > c0 + chars.len() {
						bounds[chars.len()] + 6.0
					} else {
						bounds[hi - c0]
					};
					self.ops.push(PaintOp::Quad {
						node,
						rect: Rect {
							x: x0 + a,
							y,
							w: (b - a).max(0.0),
							h: lh,
						},
						background: Some(SELECTION),
						border_widths: [0.0; 4],
						border_colors: [current; 4],
						radii: [0.0; 4],
					});
				}
				// text, highlighted or plain
				let lbytes = (line_byte, line_byte + l.len());
				let col_x = |byte: usize| -> f32 {
					let rel = byte.saturating_sub(lbytes.0).min(l.len());
					let k = l[..rel].chars().count();
					bounds.get(k).copied().unwrap_or(0.0)
				};
				if spans.is_empty() {
					if !l.is_empty() {
						self.ops.push(PaintOp::Text {
							node,
							rect: Rect {
								x: x0,
								y,
								w: bounds.last().copied().unwrap_or(0.0),
								h: lh,
							},
							text: (*l).to_owned(),
							color: current,
							font: font.clone(),
							align: TextAlign::Left,
						});
					}
				} else {
					for &(a, b, tok) in spans.iter().filter(|(a, b, _)| *b > lbytes.0 && *a < lbytes.1) {
						let (a, b) = (a.max(lbytes.0), b.min(lbytes.1));
						let text = &st.value[a..b];
						if text.trim().is_empty() {
							continue;
						}
						let xa = col_x(a);
						let xb = col_x(b);
						self.ops.push(PaintOp::Text {
							node,
							rect: Rect {
								x: x0 + xa,
								y,
								w: xb - xa,
								h: lh,
							},
							text: text.to_owned(),
							color: tok.color(),
							font: font.clone(),
							align: TextAlign::Left,
						});
					}
				}
				// diagnostics on this line: a gutter mark and an underline from the column
				for (dl, dc, err) in &diags {
					if *dl != li + 1 {
						continue;
					}
					let col = if *err { 0xf28b82 } else { 0xfdd663 };
					let c = Rgba {
						r: ((col >> 16) & 0xff) as f32 / 255.0,
						g: ((col >> 8) & 0xff) as f32 / 255.0,
						b: (col & 0xff) as f32 / 255.0,
						a: 0.9,
					};
					let from = bounds.get((*dc as usize).min(chars.len())).copied().unwrap_or(0.0);
					let to = bounds.last().copied().unwrap_or(0.0).max(from + 6.0);
					self.ops.push(PaintOp::Quad {
						node,
						rect: Rect {
							x: x0 + from,
							y: y + lh - 2.0,
							w: to - from,
							h: 1.5,
						},
						background: Some(c),
						border_widths: [0.0; 4],
						border_colors: [c; 4],
						radii: [0.0; 4],
					});
					self.ops.push(PaintOp::Quad {
						node,
						rect: Rect {
							x: content.x,
							y: y + 2.0,
							w: 3.0,
							h: lh - 4.0,
						},
						background: Some(c),
						border_widths: [0.0; 4],
						border_colors: [c; 4],
						radii: [1.5; 4],
					});
				}
				// line number
				if numbers {
					let n = (li + 1).to_string();
					let w = self.text.measure(&n, &font, None).0;
					let dim = Rgba {
						a: current.a * if li == caret_line && focused { 0.9 } else { 0.45 },
						..current
					};
					self.ops.push(PaintOp::Text {
						node,
						rect: Rect {
							x: content.x + gutter - 8.0 - w,
							y,
							w,
							h: lh,
						},
						text: n,
						color: dim,
						font: font.clone(),
						align: TextAlign::Left,
					});
				}
				if focused && li == caret_line {
					let cx = bounds.get(st.caret - c0).copied().unwrap_or(0.0);
					self.ops.push(PaintOp::Quad {
						node,
						rect: Rect {
							x: x0 + cx,
							y,
							w: 1.0,
							h: lh,
						},
						background: Some(current),
						border_widths: [0.0; 4],
						border_colors: [current; 4],
						radii: [0.0; 4],
					});
				}
			}
			geometry.push((*c0, bounds));
			line_byte += l.len() + 1;
		}
		if st.value.is_empty()
			&& let Some(p) = self.tree.attr(node, "placeholder")
		{
			let dim = Rgba {
				a: current.a * 0.5,
				..current
			};
			let w = self.text.measure(p, &font, None).0;
			self.ops.push(PaintOp::Text {
				node,
				rect: Rect {
					x: text_x,
					y: content.y,
					w,
					h: lh,
				},
				text: p.to_owned(),
				color: dim,
				font: font.clone(),
				align: TextAlign::Left,
			});
		}
		self.ops.push(PaintOp::PopClip);
		// completion popup under the caret (outside the clip)
		if focused && let Some(c) = &st.completion {
			let (c0, _) = lines[caret_line];
			let cx = geometry
				.get(caret_line)
				.and_then(|(_, b)| b.get(c.start.saturating_sub(c0)))
				.copied()
				.unwrap_or(0.0);
			let x = text_x - offset + cx - 4.0;
			let y = content.y + (caret_line + 1) as f32 * lh - scroll_y + 2.0;
			let w = c.items.iter().map(|i| self.text.measure(i, &font, None).0).fold(120.0_f32, f32::max) + 16.0;
			let h = c.items.len() as f32 * lh + 6.0;
			let hex = |v: u32| Rgba {
				r: ((v >> 16) & 0xff) as f32 / 255.0,
				g: ((v >> 8) & 0xff) as f32 / 255.0,
				b: (v & 0xff) as f32 / 255.0,
				a: 1.0,
			};
			self.ops.push(PaintOp::Quad {
				node,
				rect: Rect { x, y, w, h },
				background: Some(hex(0x252526)),
				border_widths: [1.0; 4],
				border_colors: [hex(0x454545); 4],
				radii: [4.0; 4],
			});
			for (k, item) in c.items.iter().enumerate() {
				let iy = y + 3.0 + k as f32 * lh;
				if k == c.selected {
					self.ops.push(PaintOp::Quad {
						node,
						rect: Rect {
							x: x + 1.0,
							y: iy,
							w: w - 2.0,
							h: lh,
						},
						background: Some(hex(0x04395e)),
						border_widths: [0.0; 4],
						border_colors: [current; 4],
						radii: [2.0; 4],
					});
				}
				let col = if c.property {
					crate::highlight::Tok::Property.color()
				} else {
					crate::highlight::Tok::Selector.color()
				};
				let tw = self.text.measure(item, &font, None).0;
				self.ops.push(PaintOp::Text {
					node,
					rect: Rect {
						x: x + 8.0,
						y: iy,
						w: tw,
						h: lh,
					},
					text: item.clone(),
					color: col,
					font: font.clone(),
					align: TextAlign::Left,
				});
			}
		}
		self.boundaries.push((node, vec![], offset));
		self.lines.push((node, geometry, scroll_y, lh));
	}
}

/// The box inside borders and padding.
fn content_box(r: Rect, s: &ComputedStyle, ctx: &LengthCtx, b: [f32; 4]) -> Rect {
	let p = |prop| match s.get(prop) {
		Some(Value::Length(l)) => {
			let v = l.resolve(ctx);
			v.px + r.w * v.percent / 100.0
		}
		_ => 0.0,
	};
	let (t, rr, bb, l) = (
		b[0] + p(P::PaddingTop),
		b[1] + p(P::PaddingRight),
		b[2] + p(P::PaddingBottom),
		b[3] + p(P::PaddingLeft),
	);
	Rect {
		x: r.x + l,
		y: r.y + t,
		w: (r.w - l - rr).max(0.0),
		h: (r.h - t - bb).max(0.0),
	}
}
