//! Phase B style tree: Phoenix's real GPUI elements, per window.
//!
//! Hooks GPUI's own element functions, found **by name** in the orphaned
//! export trie (`betterdiscord::apple::symbols`), each verified to resolve
//! to exactly one function start:
//!
//! - `Window::draw` (pre/post): one frame of one window. Every element
//!   callback outside a draw is ignored.
//! - `<E as Element>::request_layout` for GPUI's element types (pre/post):
//!   a shadow stack gives the tree. `self` is the element's slot in the
//!   frame arena, which pairs the later phases with it (frame-local only).
//!   Argument 1 is `Option<&GlobalElementId>`: the element's id path.
//! - `<E as Element>::prepaint`: bounds (argument slot discovered by
//!   sampling, see [`BoundsSource`]).
//! - `<Div as Element>::paint` + `GroupHitboxes::push`: the `.group()` name
//!   of the div being painted.
//! - `<ViewElement<AnyView> as Element>::request_layout`: view type, via the
//!   AnyView signature (`viewtrack::view_name_in`).
//!
//! Id/string layouts come from `betterdiscord::gpui_abi` (derived from
//! Phoenix's `Display` impls). Any failed check turns the affected part off
//! and says why in the Runtime tab (`gpui.elements`, `gpui.element_ids`,
//! `gpui.bounds`). Keys are derived from names (`bd_css::element::child_key`).

use bd_css::element::{ElementKind, IdPart, root_key};
use bd_css::live::{Frame, LayoutNode, LiveTree, Record, RecordKind, regroup};
use betterdiscord::apple::image::Image;
use betterdiscord::apple::symbols::{RenderKind, SymbolTable, mangled_has_ident};
use betterdiscord::gpui_abi::{self, ElementIdAbi, GlobalIdAbi, RawId, SharedStringAbi, StrRef};
use betterdiscord::hook;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

const DRAW: &str = "<gpui::window::Window>::draw";
const GROUP_PUSH: &str = "<gpui::elements::div::GroupHitboxes>::push";
const DIV_PAINT: &str = "<gpui::elements::div::Div as gpui::element::Element>::paint";
const STATEFUL_PAINT: &str = "<gpui::elements::div::Stateful<gpui::elements::div::Div> as gpui::element::Element>::paint";
const SHARED_FMT: &str = "<gpui_shared_string::SharedString as core::fmt::Display>::fmt";
const GLOBAL_FMT: &str = "<gpui::element::GlobalElementId as core::fmt::Display>::fmt";
const ID_FMT: &str = "<gpui::window::ElementId as core::fmt::Display>::fmt";
const WINDOW_REFRESH: &str = "<gpui::window::Window>::refresh";
const CONTENT_MASK: &str = "<gpui::window::Window>::content_mask";
/// a `Style` turned into Taffy's: where it reads `display` from
const TO_TAFFY: &str = "<gpui::style::Style as gpui::taffy::ToTaffy<taffy::style::Style>>::to_taffy";
/// a `StyleRefinement` onto a `Style`: where it keeps `position`
const REFINE: &str = "<gpui::style::Style as refineable::Refineable>::refine";
/// GPUI's insert into a window's set of dirty views
const DIRTY_SET_INSERT: &str = "<hashbrown::map::HashMap<gpui::app::entity_map::EntityId, (), rustc_hash::FxBuildHasher>>::insert";
/// the window's text style: where it keeps its stack of them
const TEXT_STYLE: &str = "<gpui::window::Window>::text_style";
/// a `TextStyleRefinement` onto a `TextStyle`: where it keeps font size/weight
const TEXT_REFINE: &str = "<gpui::style::TextStyle as refineable::Refineable>::refine";
/// a div's style, computed right before it lays out / paints (returned
/// through x8): CSS goes into it, so GPUI draws it as the element's own
const COMPUTE_STYLE: &str = "<gpui::elements::div::Interactivity>::compute_style_internal";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum K {
	El(ElementKind),
	View,
	/// `ViewElement<T>` for one view type (index into `TYPE_NAMES`)
	TypedView(u32),
	/// any other `impl Element` (index into `TYPE_NAMES`)
	Custom(u32),
}

/// (Rust type implementing `Element`, kind). `&str`/`SharedString` are text
/// children; they have no prepaint of their own.
const TYPES: &[(&str, K)] = &[
	("gpui::elements::div::Div", K::El(ElementKind::Div)),
	// `.id(…)` makes a div `Stateful<Div>`: its own monomorph with Div's code inlined
	("gpui::elements::div::Stateful<gpui::elements::div::Div>", K::El(ElementKind::Div)),
	("gpui::elements::text::StyledText", K::El(ElementKind::Text)),
	("gpui::elements::text::InteractiveText", K::El(ElementKind::Text)),
	("&str", K::El(ElementKind::Text)),
	("gpui_shared_string::SharedString", K::El(ElementKind::Text)),
	("gpui::elements::img::Img", K::El(ElementKind::Img)),
	("gpui::elements::svg::Svg", K::El(ElementKind::Svg)),
	("gpui::elements::anchored::Anchored", K::El(ElementKind::Anchored)),
	("gpui::elements::deferred::Deferred", K::El(ElementKind::Deferred)),
	("gpui::elements::surface::Surface", K::El(ElementKind::Surface)),
	("gpui::view::ViewElement<gpui::view::AnyView>", K::View),
];

fn method(ty: &str, m: &str) -> String {
	format!("<{ty} as gpui::element::Element>::{m}")
}

struct Abi {
	s: SharedStringAbi,
	g: GlobalIdAbi,
	e: ElementIdAbi,
}

static ABI: OnceLock<Abi> = OnceLock::new();
/// Hook user data → kind
static KINDS: OnceLock<Vec<K>> = OnceLock::new();
/// Type paths for `K::TypedView` / `K::Custom`
static TYPE_NAMES: OnceLock<Vec<String>> = OnceLock::new();
/// Hooked `render` functions: (Rust type path, component or view), by hook user data
static RENDERS: OnceLock<Vec<(String, RenderKind)>> = OnceLock::new();
/// tracking on (inspector or styles need it); hooks are cheap no-ops otherwise
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn set_active(on: bool) {
	ACTIVE.store(on, Ordering::Relaxed);
}

fn status(name: &str, ok: bool, detail: impl Into<String>) {
	betterdiscord::status::set(name, ok, detail);
}

pub fn init(img: &Image) {
	let t = std::time::Instant::now();
	let Some(trie) = img.exports_trie_bytes() else {
		status("gpui.elements", false, "no export trie in the main image");
		return;
	};
	let mut wanted: Vec<String> = vec![
		DRAW.into(),
		GROUP_PUSH.into(),
		DIV_PAINT.into(),
		STATEFUL_PAINT.into(),
		SHARED_FMT.into(),
		GLOBAL_FMT.into(),
		ID_FMT.into(),
		WINDOW_REFRESH.into(),
		CONTENT_MASK.into(),
		TO_TAFFY.into(),
		REFINE.into(),
		TEXT_STYLE.into(),
		TEXT_REFINE.into(),
		DIRTY_SET_INSERT.into(),
		COMPUTE_STYLE.into(),
	];
	for (ty, _) in TYPES {
		wanted.push(method(ty, "request_layout"));
		wanted.push(method(ty, "prepaint"));
		wanted.push(method(ty, "paint"));
	}
	let refs: Vec<&str> = wanted.iter().map(String::as_str).collect();
	let syms = match SymbolTable::for_names(trie, &refs) {
		Ok(s) => s,
		Err(e) => {
			status("gpui.symbols", false, e.clone());
			status("gpui.elements", false, format!("symbols unavailable: {e}"));
			return;
		}
	};
	status(
		"gpui.symbols",
		true,
		format!(
			"{} of {} names resolved ({} Rust symbols, {} ms)",
			syms.len(),
			refs.len(),
			syms.rust_symbols,
			t.elapsed().as_millis()
		),
	);
	// a name counts only if it is unique and a real function start
	let resolve = |name: &str| -> Result<usize, String> {
		let off = syms.unique(name)?;
		let addr = img.header + off;
		if !img.is_function_start(addr) {
			return Err(format!("{name}: not a function start"));
		}
		Ok(addr)
	};
	// hooks patch the first 16 bytes: smaller functions (tail-call thunks)
	// would have their neighbour overwritten
	let hookable = |name: &str| -> Result<usize, String> {
		let addr = resolve(name)?;
		match img.function_len(addr) {
			Some(l) if l >= hook::PATCH_LEN => Ok(addr),
			l => Err(format!("{name}: too small to hook ({} bytes)", l.unwrap_or(0))),
		}
	};

	// id layouts (optional: without them elements still get kinds and bounds)
	let code = |a: usize, out: &mut [u8]| hook::safe_read(a, out);
	let abi = (|| -> Result<Abi, String> {
		let (sf, gf, ef) = (resolve(SHARED_FMT)?, resolve(GLOBAL_FMT)?, resolve(ID_FMT)?);
		let len = |f: usize| img.function_len(f).ok_or("no function length");
		let s = gpui_abi::shared_string_abi(&code, sf)?;
		let g = gpui_abi::global_id_abi(&code, gf, len(gf)?)?;
		let e = gpui_abi::element_id_abi(&code, ef, len(ef)?, sf, g.stride)?;
		Ok(Abi { s, g, e })
	})();
	match abi {
		Ok(a) => {
			status(
				"gpui.element_ids",
				true,
				format!(
					"ElementId {}B (Name={} NamedInteger={} Integer={}), SharedString inline≤{}",
					a.e.size, a.e.name_tag, a.e.named_int_tag, a.e.int_tag, a.s.inline_max
				),
			);
			let _ = ABI.set(a);
		}
		Err(e) => status("gpui.element_ids", false, format!("ids off: {e}")),
	}

	match resolve(WINDOW_REFRESH) {
		Ok(a) => match refreshing_flag_offset(a) {
			Some(off) => {
				let _ = REFRESH.set(a);
				let _ = REFRESHING_FLAG.set(off);
				if let Some(inv) = invalidator_of_refresh(a) {
					let _ = INVALIDATOR.set(inv);
				}
				status(
					"gpui.refresh",
					true,
					format!("Window::refresh found (refreshing flag +{off:#x}): the tree is rebuilt from full frames on request"),
				);
			}
			None => status(
				"gpui.refresh",
				false,
				"Window::refresh not recognised (no refreshing flag store): no full frames on request",
			),
		},
		Err(e) => status("gpui.refresh", false, format!("no full frames on request: {e}")),
	}
	let draw = match hookable(DRAW) {
		Ok(a) => a,
		Err(e) => {
			status("gpui.elements", false, format!("no frame boundary: {e}"));
			return;
		}
	};
	let mut kinds = vec![];
	let mut plan: Vec<(usize, Phase, usize)> = vec![]; // (addr, phase, kind index)
	let mut missing = vec![];
	for (ty, k) in TYPES {
		kinds.push(*k);
		let ki = kinds.len() - 1;
		match hookable(&method(ty, "request_layout")) {
			Ok(a) => plan.push((a, Phase::Layout, ki)),
			Err(e) => missing.push(e),
		}
		if let Ok(a) = hookable(&method(ty, "prepaint")) {
			plan.push((a, Phase::Prepaint, ki));
		}
		// (Div's and Stateful<Div>'s paint are hooked below, with groups)
		if !ty.starts_with("gpui::elements::div::")
			&& let Ok(a) = hookable(&method(ty, "paint"))
		{
			plan.push((a, Phase::Paint, ki));
		}
	}
	// the clip GPUI paints under (CSS backgrounds BD adds are clipped like
	// the element's own)
	match hookable(COMPUTE_STYLE) {
		Ok(a) => {
			plan.push((a, Phase::Style, 0));
			// (where `Style` keeps `visibility` and `display`: read off the
			// code that tests them after computing a style)
			let text = img.text();
			let (base, size) = (text.addr, text.size);
			std::thread::spawn(move || {
				let code = unsafe { std::slice::from_raw_parts(base as *const u8, size) };
				let found = style_flag_offsets(code, base, a);
				super::paint::set_style_flag_offsets(found);
			});
		}
		Err(e) => status("css.style", false, format!("CSS can't go onto elements: {e}")),
	}
	// (where `Style` keeps `display` and `position`: what `display: none`
	// takes out of layout goes `position: absolute`)
	let read = |f: usize, n: usize| {
		let mut code = vec![0u8; n];
		hook::safe_read(f, &mut code).then_some(code)
	};
	let display = resolve(TO_TAFFY).ok().and_then(|f| read(f, 4 * 512)).and_then(|c| display_field(&c));
	let position = display.and_then(|d| {
		let f = resolve(REFINE).ok()?;
		position_field(&read(f, 4 * 1024)?, f, d)
	});
	if let Ok(f) = resolve(DIRTY_SET_INSERT) {
		let _ = DIRTY_INSERT.set(f);
	}
	let lengths = resolve(REFINE).ok().and_then(|f| layout_fields(&read(f, 4 * 1024)?, f));
	let stack = resolve(TEXT_STYLE).ok().and_then(|f| text_stack_fields(&read(f, 4 * 64)?));
	let fields = resolve(TEXT_REFINE).ok().and_then(|f| text_fields(&read(f, 4 * 256)?, f));
	match (stack, fields) {
		(Some(st), Some(tf)) => {
			let _ = TEXT_STACK.set(st);
			let _ = TEXT_FIELDS.set(tf);
			status(
				"css.fonts",
				true,
				format!(
					"font-size, font-weight and font-family go into text layout (Window text styles at +{:#x}, {} bytes each; size +{:#x}, weight +{:#x}, family {:?})",
					st.ptr,
					st.size,
					tf.size,
					tf.weight,
					tf.family.map(|o| format!("+{o:#x}"))
				),
			);
		}
		(st, _) => status(
			"css.fonts",
			false,
			format!(
				"{} not recognised: fonts aren't applied",
				if st.is_none() { "Window::text_style" } else { "TextStyle::refine" }
			),
		),
	}
	match resolve(REFINE).ok().and_then(|f| flex_fields(&read(f, 4 * 1024)?, f)) {
		Some(fl) => super::paint::set_flex_fields(fl),
		None => status(
			"css.flex",
			false,
			"Style::refine's flex settings not recognised: flex and alignment aren't applied",
		),
	}
	match lengths {
		Some(l) => super::paint::set_length_fields(l),
		None => status(
			"css.lengths",
			false,
			"Style::refine's lengths not recognised: sizes, margins, padding and gaps aren't applied",
		),
	}
	match (display, position) {
		(Some(d), Some(p)) => super::paint::set_layout_offsets(d, p),
		(d, _) => status(
			"css.layout_fields",
			false,
			format!(
				"{} not recognised: display: none keeps its room",
				if d.is_none() {
					"Style::to_taffy (display)"
				} else {
					"Style::refine (position)"
				}
			),
		),
	}
	match resolve(CONTENT_MASK).ok().and_then(content_mask_fields) {
		Some(f) => super::paint::set_content_mask_fields(f),
		None => status(
			"css.clip",
			false,
			"Window::content_mask not recognised: added backgrounds are clipped to their own box only",
		),
	}
	// every other `impl Element` (Phoenix's own, typed view elements, GPUI's
	// animations/canvases): without them, a component's element is invisible
	// and its names fall through to some descendant
	let mut extra: Vec<hook::AroundSpec> = vec![];
	let mut type_names: Vec<String> = vec![];
	let extra_note;
	match SymbolTable::element_impls(trie) {
		Ok(all) => {
			let mut by_type: HashMap<String, usize> = HashMap::new();
			let known: Vec<usize> = plan.iter().map(|p| p.0).chain([draw]).collect();
			let mut small = 0;
			for e in all {
				if e.ty == "gpui::element::AnyElement"
					|| e.ty == "gpui::view::ViewElement<gpui::view::AnyView>"
					|| TYPES.iter().any(|(t, _)| *t == e.ty)
				{
					continue;
				}
				let addr = img.header + e.offset;
				if known.contains(&addr) || !img.is_function_start(addr) || img.function_len(addr).is_none_or(|l| l < hook::PATCH_LEN) {
					small += 1;
					continue;
				}
				let ki = *by_type.entry(e.ty.clone()).or_insert_with(|| {
					let ni = type_names.len() as u32;
					let k = match e.ty.strip_prefix("gpui::view::ViewElement<").and_then(|v| v.strip_suffix('>')) {
						Some(v) => {
							// `ViewElement<Entity<T>>`: the view is `T`
							let v = v.split_once("::Entity<").and_then(|(_, t)| t.strip_suffix('>')).unwrap_or(v);
							type_names.push(v.to_owned());
							K::TypedView(ni)
						}
						None => {
							type_names.push(e.ty.clone());
							K::Custom(ni)
						}
					};
					kinds.push(k);
					kinds.len() - 1
				});
				let (pre, post): (hook::ProbeFn, hook::PostFn) = if e.layout {
					(layout_pre, layout_post)
				} else if e.paint {
					(paint_pre, paint_post)
				} else {
					(prepaint_pre, prepaint_post)
				};
				extra.push(hook::AroundSpec {
					target: addr,
					pre: Some(pre),
					post,
					user: ki,
				});
			}
			extra_note = format!("; {} more element types ({} hooks, {small} skipped)", by_type.len(), extra.len());
		}
		Err(e) => extra_note = format!("; other element types not found: {e}"),
	}
	let _ = TYPE_NAMES.set(type_names);
	let _ = KINDS.set(kinds);
	let mut installed = 0;
	let mut failed = vec![];
	let mut hook_one =
		|addr: usize, pre: hook::ProbeFn, post: hook::PostFn, user: usize, what: &str| match unsafe { hook::around(addr, Some(pre), post, user) } {
			Ok(()) => installed += 1,
			Err(e) => failed.push(format!("{what}: {e}")),
		};
	hook_one(draw, draw_pre, draw_post, 0, DRAW);
	for &(addr, phase, ki) in &plan {
		match phase {
			Phase::Layout => hook_one(addr, layout_pre, layout_post, ki, "request_layout"),
			Phase::Prepaint => hook_one(addr, prepaint_pre, prepaint_post, ki, "prepaint"),
			Phase::Paint => hook_one(addr, paint_pre, paint_post, ki, "paint"),
			Phase::Style => hook_one(addr, style_pre, style_post, 0, COMPUTE_STYLE),
		}
	}
	match (hookable(DIV_PAINT), hookable(GROUP_PUSH)) {
		(Ok(p), Ok(g)) => {
			hook_one(p, paint_pre, paint_post, 0, DIV_PAINT);
			hook_one(g, group_pre, noop_post, 0, GROUP_PUSH);
			match hookable(STATEFUL_PAINT) {
				Ok(sp) => hook_one(sp, paint_pre, paint_post, 0, STATEFUL_PAINT),
				Err(e) => missing.push(e),
			}
		}
		(a, b) => missing.extend([a.err(), b.err()].into_iter().flatten()),
	}
	// the layout engine: boxes and their children (finds containers that
	// have no element, like mana_html's list rows)
	match SymbolTable::for_names(trie, &["<gpui::taffy::TaffyLayoutEngine>::request_layout"])
		.ok()
		.and_then(|t| t.unique("<gpui::taffy::TaffyLayoutEngine>::request_layout").ok())
	{
		Some(off) if img.is_function_start(img.header + off) && img.function_len(img.header + off).is_some_and(|l| l >= hook::PATCH_LEN) => {
			extra.push(hook::AroundSpec {
				target: img.header + off,
				pre: Some(taffy_pre),
				post: taffy_post,
				user: 0,
			});
			let mut leaves = 0;
			if let Ok(t) = SymbolTable::from_trie(
				trie,
				|m| mangled_has_ident(m, "TaffyLayoutEngine"),
				|d| d.starts_with("<gpui::taffy::TaffyLayoutEngine>::request_measured_layout"),
			) {
				for (_, offs) in t.iter() {
					for &o in offs {
						let a = img.header + o;
						if img.is_function_start(a) && img.function_len(a).is_some_and(|l| l >= hook::PATCH_LEN) {
							extra.push(hook::AroundSpec {
								target: a,
								pre: Some(noop_pre),
								post: taffy_leaf_post,
								user: 0,
							});
							leaves += 1;
						}
					}
				}
			}
			status(
				"gpui.layout",
				false,
				format!("learning the children argument ({leaves} measured-layout variants hooked)"),
			);
		}
		_ => status(
			"gpui.layout",
			false,
			"TaffyLayoutEngine::request_layout not found: containers without elements stay flat",
		),
	}
	// text without a prepaint of its own (`SharedString`: inlined into
	// `Drawable<SharedString>::prepaint`): bounds from `Window::layout_bounds`,
	// checked against `StyledText` first
	{
		const LB: &str = "<gpui::window::Window>::layout_bounds";
		const SS: &str = "gpui_shared_string::SharedString";
		const ST: &str = "gpui::elements::text::StyledText";
		let names: Vec<String> = [SS, ST]
			.iter()
			.flat_map(|t| {
				[
					format!("<gpui::element::Drawable<{t}>>::request_layout"),
					format!("<gpui::element::Drawable<{t}>>::prepaint"),
				]
			})
			.chain([LB.to_owned()])
			.collect();
		let refs: Vec<&str> = names.iter().map(String::as_str).collect();
		let found = SymbolTable::for_names(trie, &refs).ok();
		let addr = |n: &str| {
			found
				.as_ref()
				.and_then(|t| t.unique(n).ok())
				.map(|o| img.header + o)
				.filter(|&a| img.is_function_start(a) && img.function_len(a).is_some_and(|l| l >= hook::PATCH_LEN))
		};
		// `BD_TEXT_BOUNDS=off` skips this; `nocall` hooks without measuring
		let mode = std::env::var("BD_TEXT_BOUNDS").unwrap_or_default();
		if mode == "nocall" {
			LB_OFF.store(true, Ordering::Relaxed);
		}
		match addr(LB).and_then(|f| engine_field(f).map(|e| (f, e))).filter(|_| mode != "off") {
			Some((f, e)) => {
				let _ = LAYOUT_BOUNDS.set(LayoutBounds { f, engine_field: e });
				let mut n = 0;
				let mut failed = vec![];
				for (t, check) in [(SS, 0usize), (ST, 1usize)] {
					let (ln, pn) = (
						format!("<gpui::element::Drawable<{t}>>::request_layout"),
						format!("<gpui::element::Drawable<{t}>>::prepaint"),
					);
					let (Some(l), Some(p)) = (addr(&ln), addr(&pn)) else {
						let why = |n: &str| match found.as_ref().map(|t| t.unique(n)) {
							Some(Ok(o)) => format!("{n}: at +{o:#x}, not hookable"),
							Some(Err(e)) => e,
							None => format!("{n}: no symbols"),
						};
						failed.push(if addr(&ln).is_none() { why(&ln) } else { why(&pn) });
						continue;
					};
					extra.push(hook::AroundSpec {
						target: l,
						pre: Some(text_drawable_layout_pre),
						post: text_drawable_layout_post,
						user: 0,
					});
					if check == 1 {
						extra.push(hook::AroundSpec {
							target: p,
							pre: Some(text_drawable_prepaint_pre),
							post: text_drawable_prepaint_check,
							user: check,
						});
					} else {
						// pre only: nothing to do after it (view discovery
						// hooks this function too; hooks chain)
						if let Err(e) = unsafe { hook::probe(p, text_drawable_prepaint_pre, check) } {
							failed.push(format!("{t}: {e:?}"));
							continue;
						}
					}
					n += 1;
				}
				status(
					"gpui.text_bounds",
					n == 2,
					if failed.is_empty() {
						format!("verifying layout_bounds against StyledText (engine field +{e:#x}; {n} of 2 text types hooked)")
					} else {
						format!("{n} of 2 text types hooked: {}", failed.join(", "))
					},
				);
			}
			None if mode == "off" => status("gpui.text_bounds", true, "off (BD_TEXT_BOUNDS=off)"),
			None => status(
				"gpui.text_bounds",
				false,
				"Window::layout_bounds not found or not recognised: text without its own prepaint has no bounds",
			),
		}
	}
	// the paint tier: quads as GPUI records them
	const QUAD: &str = "<gpui::scene::Scene>::insert_primitive::<gpui::scene::Quad>";
	const GLYPH: &str = "<gpui::scene::Scene>::insert_primitive::<gpui::scene::MonochromeSprite>";
	const IMAGE: &str = "<gpui::scene::Scene>::insert_primitive::<gpui::scene::PolychromeSprite>";
	// (what `Scene::replay` re-inserts cached views' primitives with)
	const ANY_PRIM: &str = "<gpui::scene::Scene>::insert_primitive::<gpui::scene::Primitive>";
	let prims = SymbolTable::from_trie(
		trie,
		|m| mangled_has_ident(m, "insert_primitive"),
		|d| d == QUAD || d == GLYPH || d == IMAGE || d == ANY_PRIM,
	)
	.ok();
	let prim = |n: &str| {
		prims
			.as_ref()
			.and_then(|t| t.unique(n).ok())
			.map(|o| img.header + o)
			.filter(|&a| img.is_function_start(a) && img.function_len(a).is_some_and(|l| l >= hook::PATCH_LEN))
	};
	match prim(QUAD) {
		Some(a) => {
			super::paint::set_quad_fn(a);
			extra.push(hook::AroundSpec {
				target: a,
				pre: Some(super::paint::quad_pre),
				post: noop_post,
				user: 0,
			});
			let mut what = vec!["quads"];
			if let Some(g) = prim(GLYPH) {
				extra.push(hook::AroundSpec {
					target: g,
					pre: Some(super::paint::glyph_pre),
					post: noop_post,
					user: 0,
				});
				what.push("text");
			}
			if let Some(p) = prim(ANY_PRIM) {
				extra.push(hook::AroundSpec {
					target: p,
					pre: Some(super::paint::replay_pre),
					post: noop_post,
					user: 0,
				});
			}
			if let Some(i) = prim(IMAGE) {
				extra.push(hook::AroundSpec {
					target: i,
					pre: Some(super::paint::image_pre),
					post: noop_post,
					user: 0,
				});
				what.push("images");
			}
			status(
				"css.paint",
				true,
				format!(
					"Scene::insert_primitive hooked ({}): background (added where none is drawn), border, radius, opacity, text colour",
					what.join(", ")
				),
			);
		}
		None => status("css.paint", false, "Scene::insert_primitive::<Quad> not found: CSS isn't painted"),
	}
	let res = unsafe { hook::around_many(&extra) };
	for (r, sp) in res.iter().zip(&extra) {
		match r {
			Ok(()) => installed += 1,
			Err(e) => failed.push(format!("{:#x}: {e}", sp.target - img.header)),
		}
	}
	let ok = failed.len() <= extra.len() / 10;
	let mut detail = format!(
		"{installed} hooks{extra_note}; tracking {}",
		if ACTIVE.load(Ordering::Relaxed) { "on" } else { "off until requested" }
	);
	if !missing.is_empty() {
		detail += &format!("; unresolved: {}", missing.join("; "));
	}
	if !failed.is_empty() {
		detail += &format!("; FAILED: {}", failed.join("; "));
	}
	status("gpui.elements", ok, detail.clone());
	status("gpui.bounds", false, "discovering prepaint bounds argument");
	tracing::info!(target: "bd::elements", ms = t.elapsed().as_millis() as u64, "{detail}");
	hook_renders(img, trie);
}

/// Hook every component's and view's `render` (found by name, ~1,800 on
/// 2233), so the element each returns carries the type as classes.
fn hook_renders(img: &Image, trie: &[u8]) {
	let t = std::time::Instant::now();
	let impls = match SymbolTable::render_impls(trie) {
		Ok(v) => v,
		Err(e) => {
			status("gpui.components", false, format!("render functions not found: {e}"));
			return;
		}
	};
	let mut names = vec![];
	let mut specs = vec![];
	let mut small = 0;
	for r in &impls {
		let addr = img.header + r.offset;
		if !img.is_function_start(addr) || img.function_len(addr).is_none_or(|l| l < hook::PATCH_LEN) {
			small += 1;
			continue;
		}
		specs.push(hook::AroundSpec {
			target: addr,
			pre: None,
			post: render_post,
			user: names.len(),
		});
		names.push((r.ty.clone(), r.kind));
	}
	let comps = names.iter().filter(|n| n.1 == RenderKind::Component).count();
	let views = names.len() - comps;
	// names first: hooks may fire as soon as they're in
	let _ = RENDERS.set(names);
	let res = unsafe { hook::around_many(&specs) };
	let failed: Vec<String> = res
		.iter()
		.zip(&specs)
		.filter_map(|(r, s)| r.as_ref().err().map(|e| format!("{:#x}: {e}", s.target - img.header)))
		.collect();
	let detail = format!(
		"{} render hooks ({comps} components, {views} views; {small} too small to hook, {} failed) in {} ms{}",
		specs.len() - failed.len(),
		failed.len(),
		t.elapsed().as_millis(),
		if failed.is_empty() {
			String::new()
		} else {
			format!(": {}", failed.iter().take(5).cloned().collect::<Vec<_>>().join("; "))
		}
	);
	status("gpui.components", failed.len() < specs.len() / 10, detail.clone());
	tracing::info!(target: "bd::elements", "{detail}");
}

#[derive(Clone, Copy)]
enum Phase {
	Layout,
	Prepaint,
	Paint,
	Style,
}

// ------------------------------------------------------------------ frame state

/// An element whose prepaint/paint is running: laid out this frame (record
/// index) or in an earlier one (arena slot of the persisted node).
#[derive(Clone, Copy)]
enum Painting {
	Rec(u32),
	Persisted(usize),
}

struct Building {
	window: usize,
	els: Vec<Record>,
	moved: Vec<(usize, [f32; 4])>,
	groups: Vec<(usize, String)>,
	groups_dropped: u32,
	layout: Vec<u32>,
	/// (element, a child's prepaint/paint has started under it)
	paint: Vec<(Painting, bool)>,
	by_this: HashMap<usize, u32>,
	/// components/views whose `render` returned, waiting for the element it
	/// returned: (layout depth at the time, index into `RENDERS`)
	/// (with the context it ran in: `render_ctx`)
	pending: Vec<(usize, u32, usize)>,
	/// how each record got its parent (diagnostics: `gpui.records`)
	origin: Vec<&'static str>,
	/// layout nodes created this frame (`TaffyLayoutEngine`), in order
	nodes: Vec<LayoutNode>,
	known_nodes: std::collections::HashSet<u64>,
	/// per record: the layout node it created
	el_node: Vec<Option<u64>>,
	/// per record: how many layout nodes existed when it started
	nodes_at_start: Vec<usize>,
	/// argument registers of the `request_layout` calls in progress
	taffy_args: Vec<[u64; 8]>,
	/// layout node → the record whose own node it is
	node_rec: HashMap<u64, u32>,
	/// layout node → the id'd elements in it (itself included), id paths
	/// hashed
	node_desc: HashMap<u64, Vec<u64>>,
	/// layout node → its signature ([`layout_sig`])
	node_sig: HashMap<u64, u64>,
	/// layout node → how many layout nodes its subtree has (itself included;
	/// measured leaves count 1)
	node_size: HashMap<u64, u32>,
	/// layout nodes holding something laid out in an earlier frame
	unsure_nodes: std::collections::HashSet<u64>,
	/// (taffy_pre → taffy_post) what the node being created holds, its
	/// signature, its subtree's size
	desc_stack: Vec<(Vec<u64>, u64, u32, bool)>,
	/// text records laid out with CSS fonts in the window's text style: the
	/// bytes to put back when each ends
	text_saved: Vec<(u32, Vec<(usize, [u8; 8])>)>,
	/// while the children argument is being learned: every candidate list,
	/// per node index, so this frame can still be grouped once it locks
	taffy_cands: Vec<(usize, Vec<Option<Vec<u64>>>)>,
	/// GPUI's refreshing flag was set when this frame began: it lays out everything
	full_refresh: bool,
	/// text `Drawable`s being laid out: (drawable, records before it)
	drawable_stack: Vec<(usize, usize)>,
	/// text `Drawable` → the record of the element inside it
	drawable_rec: HashMap<usize, u32>,
	/// `StyledText` bounds computed by `Window::layout_bounds`, to compare
	/// with what its prepaint receives
	checking: Vec<(u32, [f32; 4])>,
	/// the tree was built from this frame's records when painting began
	/// (CSS is worked out before anything paints); only `.group()` names
	/// are left for the end of the frame
	published: bool,
}

impl Building {
	/// What the tree is built from, moved out (painting goes on with `self`).
	fn take_for_publish(&mut self) -> Building {
		use std::mem::take;
		Building {
			window: self.window,
			els: take(&mut self.els),
			moved: take(&mut self.moved),
			groups: vec![],
			groups_dropped: 0,
			layout: vec![],
			paint: vec![],
			by_this: take(&mut self.by_this),
			pending: take(&mut self.pending),
			origin: take(&mut self.origin),
			nodes: take(&mut self.nodes),
			known_nodes: take(&mut self.known_nodes),
			el_node: take(&mut self.el_node),
			nodes_at_start: take(&mut self.nodes_at_start),
			taffy_args: take(&mut self.taffy_args),
			node_rec: take(&mut self.node_rec),
			node_desc: take(&mut self.node_desc),
			node_sig: take(&mut self.node_sig),
			node_size: take(&mut self.node_size),
			unsure_nodes: take(&mut self.unsure_nodes),
			desc_stack: vec![],
			text_saved: vec![],
			taffy_cands: take(&mut self.taffy_cands),
			full_refresh: self.full_refresh,
			drawable_stack: take(&mut self.drawable_stack),
			drawable_rec: take(&mut self.drawable_rec),
			checking: take(&mut self.checking),
			published: true,
		}
	}
}

/// A layout node's signature: the id'd elements in it (id paths hashed,
/// sorted), its number of children and of layout nodes under it (a box that
/// holds a hidden one beside content with no ids is not the hidden one); 0
/// when it holds no id'd element.
pub fn layout_sig(desc: &[u64], children: usize, size: u32) -> u64 {
	if desc.is_empty() {
		return 0;
	}
	use std::hash::{Hash, Hasher};
	let mut h = std::collections::hash_map::DefaultHasher::new();
	desc.hash(&mut h);
	children.hash(&mut h);
	size.hash(&mut h);
	h.finish().clamp(1, u64::MAX - 1)
}

pub fn hash_str(s: &str) -> u64 {
	use std::hash::{Hash, Hasher};
	let mut h = std::collections::hash_map::DefaultHasher::new();
	s.hash(&mut h);
	// (the top bit marks texts: never an id's)
	h.finish() & !TEXT_MARK
}

/// After each call to `compute_style_internal` (the `Style` written through
/// x8, set up from sp/fp + an offset or another register), the byte loads
/// from that `Style` compared with a constant: (field offset, constant) and
/// how many call sites do it. `visibility == Hidden` is a compare with 1,
/// `display == None` with 3.
fn style_flag_offsets(code: &[u8], base: usize, target: usize) -> Vec<((usize, u32), u32)> {
	use betterdiscord::arm64 as a;
	let n = code.len() / 4;
	let mut seen: HashMap<(usize, u32), u32> = HashMap::new();
	for i in 0..n {
		let pc = base + i * 4;
		let insn = a::read(code, i * 4);
		let Some((true, t)) = a::decode_b(insn, pc) else { continue };
		if t != target {
			continue;
		}
		// x8 before the call: (base register, offset)
		let mut out: Option<(u32, usize)> = None;
		for j in (i.saturating_sub(16)..i).rev() {
			let w = a::read(code, j * 4);
			if let Some((8, rn, imm)) = a::decode_add_imm(w) {
				out = Some((rn, imm));
				break;
			}
			if let Some((8, rm)) = a::decode_mov_x(w) {
				out = Some((rm, 0));
				break;
			}
		}
		let Some((breg, boff)) = out else { continue };
		// (a register x8 was copied from may be reused after the call: only
		// sp/fp-based styles are trusted, or the register it came from)
		for j in i + 1..(i + 80).min(n) {
			let w = a::read(code, j * 4);
			if let Some((true, t2)) = a::decode_b(w, base + j * 4)
				&& t2 == target
			{
				break;
			}
			if w == 0xd65f_03c0 {
				break; // ret
			}
			let Some((rt, rn, off)) = a::decode_ldrb_uimm(w) else { continue };
			if rn != breg || off < boff {
				continue;
			}
			// the loaded byte compared with a constant within the next few
			for k in j + 1..(j + 4).min(n) {
				let w2 = a::read(code, k * 4);
				if let Some((r, imm)) = a::decode_cmp_w_imm(w2)
					&& r == rt
				{
					*seen.entry((off - boff, imm)).or_default() += 1;
					break;
				}
				if let Some((r, 0)) = a::decode_tb_bit(w2)
					&& r == rt
				{
					*seen.entry((off - boff, 1)).or_default() += 1;
					break;
				}
			}
		}
	}
	let mut v: Vec<((usize, u32), u32)> = seen.into_iter().collect();
	v.sort_by(|x, y| y.1.cmp(&x.1));
	v
}

/// Painting has begun: build the tree from this frame's layout now (once),
/// so CSS is known before the first primitive. (Everything was laid out and
/// prepainted by now; GPUI paints after.)
pub fn ensure_published() {
	let parts = BUILD.with(|b| {
		let mut v = b.try_borrow_mut().ok()?;
		let top = v.last_mut()?;
		if top.published {
			return None;
		}
		top.published = true;
		// paints after this find their element by slot (`Persisted`)
		top.paint.clear();
		Some(top.take_for_publish())
	});
	if let Some(p) = parts {
		publish(p);
	}
}

/// Records laid out after the tree was built this frame: into the tree now
/// (a partial frame: they hang under the element painting them).
fn publish_late() {
	let parts = BUILD.with(|b| {
		let mut v = b.try_borrow_mut().ok()?;
		let top = v.last_mut()?;
		if top.els.is_empty() {
			return None;
		}
		// (painting entries pointing into the records taken: by slot now)
		let slots: Vec<usize> = top.paint.iter().map(|&(p, _)| top.painting_slot(p)).collect();
		for (e, s) in top.paint.iter_mut().zip(slots) {
			e.0 = Painting::Persisted(s);
		}
		let mut late = top.take_for_publish();
		late.full_refresh = false;
		Some(late)
	});
	if let Some(p) = parts {
		LATE_PUBLISHES.fetch_add(1, Ordering::Relaxed);
		publish(p);
	}
}
static LATE_PUBLISHES: AtomicU64 = AtomicU64::new(0);

pub fn late_publishes() -> u64 {
	LATE_PUBLISHES.load(Ordering::Relaxed)
}

impl Building {
	/// Where a `render` runs, and where the element it returned is laid out:
	/// inside the element being laid out, else the one being prepainted or
	/// painted (lists render their items then).
	fn render_ctx(&self) -> usize {
		match (self.layout.last(), self.paint.last()) {
			(Some(&i), _) => i as usize + 1,
			(None, Some(&(p, _))) => self.painting_slot(p) | 1 << 63,
			(None, None) => 0,
		}
	}

	fn painting_slot(&self, p: Painting) -> usize {
		match p {
			Painting::Rec(i) => self.els[i as usize].slot,
			Painting::Persisted(s) => s,
		}
	}
}

/// GPUI window → the GPUIView that was drawing it
static VIEW_OF: Mutex<Option<HashMap<usize, usize>>> = Mutex::new(None);

pub fn view_of(window: usize) -> Option<usize> {
	VIEW_OF.lock().ok()?.as_ref()?.get(&window).copied()
}

thread_local! {
	static BUILD: RefCell<Vec<Building>> = const { RefCell::new(Vec::new()) };
}

fn with_build<R>(f: impl FnOnce(&mut Building) -> R) -> Option<R> {
	BUILD.with(|b| b.try_borrow_mut().ok().and_then(|mut v| v.last_mut().map(f)))
}

thread_local! {
	static DRAW_T0: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

fn draw_pre(regs: &mut hook::Regs, _: usize) {
	DRAW_T0.with(|t| t.set(Some(std::time::Instant::now())));
	if !ACTIVE.load(Ordering::Relaxed) {
		return;
	}
	let window = regs.x[0] as usize;
	let view = super::gpui::drawing_view();
	if view != 0 {
		if let Ok(mut m) = VIEW_OF.lock() {
			m.get_or_insert_with(HashMap::new).insert(window, view);
		}
	}
	// a full frame was asked for: refresh this window before GPUI draws it
	// (not inside another draw: the invalidator is borrowed there)
	let nested = BUILD.with(|b| b.try_borrow().map(|v| !v.is_empty()).unwrap_or(true));
	if !nested
		&& REFRESH_WANTED.swap(false, Ordering::Relaxed)
		&& let Some(&f) = REFRESH.get()
	{
		let refresh: extern "C" fn(usize) = unsafe { std::mem::transmute(f) };
		refresh(window);
	}
	super::paint::frame_start(window);
	// keep the window's invalidator handle (to ask for frames later)
	if let Some(&(field, _)) = INVALIDATOR.get() {
		let mut h = [0u8; 8];
		if hook::safe_read(window + field, &mut h) {
			let h = usize::from_le_bytes(h);
			if h != 0
				&& let Ok(mut v) = HANDLES.lock()
				&& !v.contains(&h)
			{
				v.push(h);
			}
			if h != 0
				&& let Ok(mut m) = HANDLE_OF.lock()
			{
				m.insert(window, h);
			}
		}
	}
	let full_refresh = REFRESHING_FLAG.get().is_some_and(|&off| {
		let mut f = [0u8; 1];
		hook::safe_read(window + off, &mut f) && f[0] == 1
	});
	BUILD.with(|b| {
		if let Ok(mut v) = b.try_borrow_mut() {
			v.push(Building {
				window,
				els: Vec::with_capacity(1024),
				moved: vec![],
				groups: vec![],
				groups_dropped: 0,
				layout: vec![],
				paint: vec![],
				by_this: HashMap::with_capacity(1024),
				pending: vec![],
				origin: vec![],
				nodes: Vec::with_capacity(1024),
				known_nodes: Default::default(),
				el_node: Vec::with_capacity(1024),
				nodes_at_start: vec![],
				taffy_args: vec![],
				node_rec: HashMap::new(),
				node_desc: HashMap::new(),
				node_sig: HashMap::new(),
				node_size: HashMap::new(),
				unsure_nodes: Default::default(),
				desc_stack: vec![],
				text_saved: vec![],
				taffy_cands: vec![],
				full_refresh,
				drawable_stack: vec![],
				drawable_rec: HashMap::new(),
				checking: vec![],
				published: false,
			});
		}
	});
}

fn draw_post(window: usize, u: usize) {
	if let Some(t) = DRAW_T0.with(|t| t.take()) {
		draw_post_inner(window, u);
		super::paint::time_add(4, t.elapsed());
		super::paint::report_draws();
		return;
	}
	draw_post_inner(window, u);
}

fn draw_post_inner(window: usize, _: usize) {
	let Some(b) = BUILD.with(|b| {
		let mut v = b.try_borrow_mut().ok()?;
		if v.last().is_some_and(|x| x.window == window) { v.pop() } else { None }
	}) else {
		return;
	};
	super::paint::frame_end();
	if b.published {
		publish_groups(b);
	} else {
		publish(b);
	}
}

/// The end of a frame whose tree was built when painting began: the
/// `.group()` names painting found.
fn publish_groups(b: Building) {
	let Ok(mut ws) = WINDOWS.lock() else { return };
	let Some((_, w)) = ws.iter_mut().find(|(w, _)| *w == b.window) else {
		return;
	};
	w.groups_dropped += b.groups_dropped as u64;
	if !b.groups.is_empty() {
		w.tree.apply(&Frame {
			records: vec![],
			moved: vec![],
			groups: b.groups,
			full: false,
		});
	}
}

fn layout_pre(regs: &mut hook::Regs, ki: usize) {
	layout_start(regs.x[0] as usize, regs.x[1] as usize, ki);
}

fn layout_start(this: usize, gid: usize, ki: usize) {
	if !ACTIVE.load(Ordering::Relaxed) {
		return;
	}
	let Some(&kind) = KINDS.get().and_then(|k| k.get(ki)) else { return };
	let any_view = kind == K::View;
	with_build(|b| {
		// nested layout during prepaint/paint (layout_as_root: lists,
		// anchored, measuring) hangs off the element being prepainted
		let origin = match (b.layout.last(), b.paint.last()) {
			(Some(_), _) => "layout",
			(None, Some((Painting::Rec(_), _))) => "painting",
			(None, Some((Painting::Persisted(_), _))) => "painting-persisted",
			(None, None) => "none",
		};
		b.origin.push(origin);
		let parent = b.layout.last().copied().or_else(|| match b.paint.last() {
			Some((Painting::Rec(i), _)) => Some(*i),
			_ => None,
		});
		let id_path = if gid != 0 { read_global_id(gid) } else { vec![] };
		let kind = match kind {
			K::View => {
				// (only from an AnyView that reads whole, its entity too: a
				// cached view's element can sit where this frame has put
				// another view's since, and that one's name is no name for it)
				let name = super::viewtrack::view_name_in(this).filter(|_| super::viewtrack::view_entity_in(this).is_some());
				if name.is_none() {
					static DUMPED: AtomicUsize = AtomicUsize::new(0);
					if DUMPED.fetch_add(1, Ordering::Relaxed) < 2 {
						let mut buf = [0u8; 0x100];
						if hook::safe_read(this, &mut buf) {
							let words: Vec<String> = buf
								.chunks(8)
								.enumerate()
								.map(|(i, c)| format!("{:#x}:{:x}", i * 8, u64::from_le_bytes(c.try_into().unwrap())))
								.collect();
							tracing::debug!(target: "bd::elements", ?words, "ViewElement without AnyView signature");
						}
					}
				}
				RecordKind::View(name.map(str::to_owned))
			}
			K::El(k) => RecordKind::Element(k),
			K::TypedView(n) => RecordKind::View(TYPE_NAMES.get().and_then(|t| t.get(n as usize)).cloned()),
			K::Custom(n) => RecordKind::Custom(TYPE_NAMES.get().and_then(|t| t.get(n as usize)).cloned().unwrap_or_default()),
		};
		// the element a component's/view's `render` just returned is the next
		// one laid out at the depth `render` ran at
		let depth = b.layout.len();
		let ctx = b.render_ctx();
		let (mut components, mut views) = (vec![], vec![]);
		if !b.pending.is_empty() {
			let names = RENDERS.get();
			b.pending.retain(|&(d, ri, c)| {
				if d == depth
					&& c == ctx
					&& let Some((name, kind)) = names.and_then(|n| n.get(ri as usize))
				{
					match kind {
						RenderKind::Component => components.push(name.clone()),
						RenderKind::View => views.push(name.clone()),
					}
				}
				// (another context's: kept until that one ends)
				d < depth || c != ctx
			});
		}
		let text = match TYPES.get(ki).map(|t| t.0) {
			Some("&str") => read_str_slice(this),
			Some("gpui_shared_string::SharedString") => ABI.get().and_then(|a| read_shared_string(&a.s, this)).filter(|t| is_text(t)),
			Some("gpui::elements::text::StyledText") => styled_text(this),
			_ => None,
		}
		.map(|t| {
			if t.chars().count() > 300 {
				t.chars().take(300).collect::<String>() + "…"
			} else {
				t
			}
		});
		let i = b.els.len() as u32;
		// (a view's entity: `AnyView`s carry it after their name, typed view
		// elements at a fixed place)
		let entity = if any_view {
			super::viewtrack::view_entity_in(this)
		} else if matches!(kind, RecordKind::View(_)) {
			typed_view_entity(this)
		} else {
			None
		};
		b.els.push(Record {
			kind,
			slot: this,
			parent,
			id_path,
			groups: vec![],
			bounds: None,
			components,
			views,
			text,
			entity,
			// (laid out while a kept element prepaints/paints: a list's items)
			layout_sig: 0,
			parent_slot: match (parent, b.layout.last(), b.paint.last()) {
				(None, None, Some((Painting::Persisted(s), _))) => Some(*s),
				_ => None,
			},
		});
		b.el_node.push(None);
		b.nodes_at_start.push(b.nodes.len());
		b.by_this.insert(this, i);
		b.layout.push(i);
		// (the view it's in: the nearest view, itself included, if its
		// entity is known; a nearer view without one would replay from cache)
		if let Some(e) = b.layout.iter().rev().map(|&r| &b.els[r as usize]).find_map(|r| r.entity)
			&& let Ok(mut m) = VIEW_ENTITY_OF.try_lock()
		{
			if m.len() > 50_000 {
				m.clear();
			}
			m.insert(this, e);
		}
		// (CSS fonts: text is shaped from the window's text style now, at
		// its layout; the shaped lines are what it paints)
		if let Some(t) = b.els[i as usize].text.as_deref() {
			let anchor = text_anchor(b);
			let key = text_key(t, anchor);
			if let Ok(mut m) = TEXT_KEYS.try_lock() {
				if m.len() > 20_000 {
					m.clear();
				}
				m.insert(this, key);
			}
			if let Some(f) = super::paint::text_font(b.window, key)
				&& let Some(saved) = set_text_font(b.window, f)
			{
				b.text_saved.push((i, saved));
			}
		}
	});
}

/// The nearest element around the text being laid out that is the same
/// across frames: a GPUI id path (named parts) or a view's entity; 0 if
/// none. (Texts are often laid out alone under their view, e.g. a status
/// line, so the view's entity is what tells the same words in two places
/// apart.)
fn text_anchor(b: &Building) -> u64 {
	b.layout
		.iter()
		.rev()
		.skip(1)
		.find_map(|&r| {
			let rec = b.els.get(r as usize)?;
			let parts: Vec<&str> = rec.id_path.iter().filter_map(IdPart::name).collect();
			if !parts.is_empty() {
				return Some(hash_str(&parts.join("/")));
			}
			rec.entity.map(|e| hash_str(&format!("entity:{e}")))
		})
		.unwrap_or(0)
}

/// A text told apart by what it says and where (see `text_anchor`).
pub fn text_key(text: &str, anchor: u64) -> u64 {
	hash_str(text) ^ anchor.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

/// Text elements (their address this frame) → their key (`text_key`)
static TEXT_KEYS: std::sync::LazyLock<Mutex<HashMap<usize, u64>>> = std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

/// The key of the text element laid out at `slot` (this frame's address).
pub fn text_key_of(slot: usize) -> Option<u64> {
	TEXT_KEYS.try_lock().ok()?.get(&slot).copied()
}

/// the layout signature whose `Style` the inspector wants (0: none)
static WANT_STYLE: AtomicU64 = AtomicU64::new(0);
/// layout signature → Phoenix's own style there (`paint::describe_style`)
static NATIVE_STYLES: std::sync::LazyLock<Mutex<HashMap<u64, Vec<(String, String)>>>> = std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

/// `gpui.style {key}`: Phoenix's own style of the element with this key, as
/// last laid out (asks for it: the next frame that lays it out records it).
pub fn style_json(key: u64) -> serde_json::Value {
	fn find(n: &bd_css::live::Node, key: u64) -> Option<u64> {
		if n.key == key {
			return Some(n.layout_sig);
		}
		n.children.iter().find_map(|c| find(c, key))
	}
	let sig = with_trees(|ts| ts.iter().find_map(|(_, _, t, _, _)| find(t.root(), key)));
	let Some(sig) = sig else {
		return serde_json::json!({ "error": "no such element" });
	};
	if sig == 0 {
		return serde_json::json!({ "error": "this element's layout box can't be identified" });
	}
	let had = NATIVE_STYLES.lock().ok().and_then(|m| m.get(&sig).cloned());
	if WANT_STYLE.swap(sig, Ordering::Relaxed) != sig || had.is_none() {
		nudge_redraw();
	}
	match had {
		Some(d) => serde_json::json!({ "style": d.into_iter().map(|(k, v)| serde_json::json!([k, v])).collect::<Vec<_>>() }),
		None => serde_json::json!({ "pending": true }),
	}
}

/// Where `Window` keeps its text style stack (`Vec<TextStyleRefinement>`):
/// (pointer field, length field, entry size), off `Window::text_style`'s
/// code: `ldr xL, [w, #len]`, `cbz xL`, `ldr xP, [w, #len - 8]`, `mov w,
/// #size`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextStack {
	pub ptr: usize,
	pub len: usize,
	pub size: usize,
}

pub fn text_stack_fields(code: &[u8]) -> Option<TextStack> {
	use betterdiscord::arm64::decode_ldr_x_uimm;
	let w: Vec<u32> = code.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
	(0..w.len().saturating_sub(3)).find_map(|i| {
		let (lt, base, len) = decode_ldr_x_uimm(w[i])?;
		// cbz xL
		(w[i + 1] & 0xff00_001f == 0xb400_0000 | lt).then_some(())?;
		let (_, pbase, ptr) = decode_ldr_x_uimm(w[i + 2])?;
		// mov wN, #size (movz)
		let m = w[i + 3];
		(m & 0xffe0_0000 == 0x5280_0000).then_some(())?;
		let size = ((m >> 5) & 0xffff) as usize;
		(pbase == base && ptr + 8 == len && (0x40..0x400).contains(&size)).then_some(TextStack { ptr, len, size })
	})
}

/// Where a `TextStyleRefinement` keeps `font_size` (`Option<AbsoluteLength>`:
/// tag None 2, Pixels 0, Rems 1, then an f32) and `font_weight`
/// (`Option<FontWeight>`: tag Some 1, then an f32), off `<TextStyle as
/// Refineable>::refine`: `ldr w, [r, #o]`, `cmp w, #2` / `#1`, a branch,
/// `ldr s, [r, #o + 4]` (font size comes first, in declared order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextFields {
	pub size: usize,
	pub weight: usize,
	/// `font_family` (`Option<SharedString>`, its tag byte 0xff for None):
	/// loaded with `ldrb w, [r, #o]!`, then `cmp w, #0xff`
	pub family: Option<usize>,
}

pub fn text_fields(code: &[u8], pc: usize) -> Option<TextFields> {
	use betterdiscord::arm64::{decode_cmp_w_imm, decode_cond19};
	let w: Vec<u32> = code.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
	let ldr_w = |x: u32| (x & 0xffc0_0000 == 0xb940_0000).then(|| (x & 31, (x >> 5) & 31, (((x >> 10) & 0xfff) as usize) << 2));
	let ldr_s = |x: u32| (x & 0xffc0_0000 == 0xbd40_0000).then(|| ((x >> 5) & 31, (((x >> 10) & 0xfff) as usize) << 2));
	let (mut size, mut weight, mut family) = (None, None, None);
	for i in 0..w.len().saturating_sub(3).min(512) {
		// ldrb wT, [xN, #o]! (pre-indexed), cmp wT, #0xff: the family
		let x = w[i];
		if family.is_none() && size.is_none() && x & 0xffe0_0c00 == 0x3840_0c00 && decode_cmp_w_imm(w[i + 1]) == Some((x & 31, 0xff)) {
			let imm = ((x >> 12) & 0x1ff) as i32;
			let imm = if imm & 0x100 != 0 { imm - 0x200 } else { imm };
			if imm > 0 {
				family = Some(imm as usize);
			}
		}
		let Some((rt, rn, o)) = ldr_w(w[i]) else { continue };
		let Some((cn, k)) = decode_cmp_w_imm(w[i + 1]) else { continue };
		if cn != rt || decode_cond19(w[i + 2], pc + (i + 2) * 4).is_none() || ldr_s(w[i + 3]) != Some((rn, o + 4)) {
			continue;
		}
		match k {
			2 if size.is_none() => size = Some(o),
			1 if size.is_some() && weight.is_none() => weight = Some(o),
			_ => {}
		}
	}
	Some(TextFields {
		size: size?,
		weight: weight?,
		family,
	})
}

static TEXT_STACK: OnceLock<TextStack> = OnceLock::new();
static TEXT_FIELDS: OnceLock<TextFields> = OnceLock::new();

/// Put the CSS font of a text about to be laid out into the top of the
/// window's text style stack; the bytes replaced, to put back after.
fn set_text_font(window: usize, f: super::paint::FontSet) -> Option<Vec<(usize, [u8; 8])>> {
	let (st, tf) = (TEXT_STACK.get()?, TEXT_FIELDS.get()?);
	let word = |a: usize| {
		let mut b = [0u8; 8];
		hook::safe_read(a, &mut b).then(|| usize::from_le_bytes(b))
	};
	let (ptr, len) = (word(window + st.ptr)?, word(window + st.len)?);
	if len == 0 || len > 1024 || ptr < 0x1_0000_0000 {
		return None;
	}
	let top = ptr + (len - 1) * st.size;
	let mut saved = vec![];
	let mut put = |off: usize, tag: u32, v: f32, ok: &dyn Fn(u32) -> bool| {
		let mut cur = [0u8; 8];
		if hook::safe_read(top + off, &mut cur) && ok(u32::from_le_bytes(cur[0..4].try_into().unwrap())) {
			saved.push((top + off, cur));
			unsafe {
				*((top + off) as *mut u32) = tag;
				*((top + off + 4) as *mut f32) = v;
			}
		}
	};
	if let Some(px) = f.size {
		put(tf.size, 0, px, &|t| t <= 2);
	}
	if let Some(wt) = f.weight {
		put(tf.weight, 1, wt, &|t| t <= 1);
	}
	// the family, as an inline SharedString (tag = length, bytes at +1),
	// when the name fits inline; 24 bytes saved and put back whole
	if let (Some(off), Some((name, len))) = (tf.family, f.family)
		&& let Some(abi) = ABI.get()
		&& len as usize <= abi.s.inline_max as usize
		&& abi.s.inline_off == 1
	{
		let mut cur = [0u8; 24];
		if hook::safe_read(top + off, &mut cur) && (cur[0] == 0xff || cur[0] <= 0x40) {
			for k in 0..3 {
				saved.push((top + off + k * 8, cur[k * 8..k * 8 + 8].try_into().unwrap()));
			}
			let mut v = [0u8; 24];
			v[0] = len;
			v[1..1 + len as usize].copy_from_slice(&name[..len as usize]);
			unsafe { std::ptr::copy_nonoverlapping(v.as_ptr(), (top + off) as *mut u8, 24) };
		}
	}
	(!saved.is_empty()).then_some(saved)
}

/// A component's or view's `render` returned (it runs inside the layout of
/// its parent element, or of its `ViewElement<AnyView>`).
fn render_post(_: usize, ri: usize) {
	if !ACTIVE.load(Ordering::Relaxed) {
		return;
	}
	let Some((name, kind)) = RENDERS.get().and_then(|n| n.get(ri)) else {
		return;
	};
	with_build(|b| {
		// a view rendered by the hooked view element being laid out: that
		// record gets its name (no need to read it out of the AnyView)
		if *kind == RenderKind::View
			&& let Some(&top) = b.layout.last()
			&& let RecordKind::View(v) = &mut b.els[top as usize].kind
		{
			if v.is_none() {
				*v = Some(name.clone());
			}
			return;
		}
		let ctx = b.render_ctx();
		b.pending.push((b.layout.len(), ri as u32, ctx));
	});
}

fn layout_post(this: usize, _: usize) {
	with_build(|b| {
		if let Some(&i) = b.layout.last()
			&& b.els[i as usize].slot == this
		{
			b.layout.pop();
			if b.text_saved.last().is_some_and(|(r, _)| *r == i)
				&& let Some((_, saved)) = b.text_saved.pop()
			{
				for (a, bytes) in saved {
					unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), a as *mut u8, 8) };
				}
			}
			// renders that ran inside it and whose element was never laid
			// out (not one we record): their names go nowhere
			b.pending.retain(|&(_, _, c)| c != i as usize + 1);
			// its own layout node is the last one created while it ran
			let start = b.nodes_at_start.get(i as usize).copied().unwrap_or(usize::MAX);
			if b.nodes.len() > start {
				b.el_node[i as usize] = b.nodes.last().map(|n| n.id);
				if let Some(n) = b.nodes.last() {
					b.node_rec.insert(n.id, i);
					let sig = b.node_sig.get(&n.id).copied().unwrap_or(0);
					b.els[i as usize].layout_sig = sig;
				}
			}
		}
	});
}

// ------------------------------------------------------------------ layout nodes

/// Which argument registers of `TaffyLayoutEngine::request_layout` hold the
/// children slice (pointer, length): learned. A candidate pair counts when
/// every id it points at is one the layout engine returned earlier in the
/// frame; the only candidate that (almost) never fails locks.
struct ChildrenArg {
	ok: [u32; 7],
	bad: [u32; 7],
	locked: Option<usize>,
	gave_up: bool,
}

static CHILDREN_ARG: Mutex<ChildrenArg> = Mutex::new(ChildrenArg {
	ok: [0; 7],
	bad: [0; 7],
	locked: None,
	gave_up: false,
});

fn read_ids(ptr: u64, len: u64) -> Option<Vec<u64>> {
	if len > 4096 || (len > 0 && ptr < 0x1000) {
		return None;
	}
	let mut v = vec![0u8; len as usize * 8];
	if len > 0 && !hook::safe_read(ptr as usize, &mut v) {
		return None;
	}
	Some(v.chunks(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect())
}

fn taffy_pre(regs: &mut hook::Regs, _: usize) {
	if !ACTIVE.load(Ordering::Relaxed) {
		return;
	}
	let mut a = [0u64; 8];
	for (k, v) in a.iter_mut().enumerate() {
		*v = regs.x[k];
	}
	// what the node holds (the id'd elements in it: GPUI ids are stable
	// across frames) and how many children: its signature, which the tree
	// keeps. `display: none` from the stylesheet: a node whose signature is
	// a hidden one leaves layout (its `Style`, passed by reference in x1,
	// says `Display::None`)
	if super::paint::has_sheet() {
		let k = CHILDREN_ARG.lock().ok().and_then(|c| c.locked);
		let hide = with_build(|b| {
			// (the element laying it out, by its id; a view without one by its
			// entity, which stays the same across frames: rows of a list)
			// (or, with neither, the one around it: a list row's own view
			// under the row's view)
			let named = |r: u32| {
				let rec = b.els.get(r as usize)?;
				let parts: Vec<&str> = rec.id_path.iter().filter_map(IdPart::name).collect();
				if !parts.is_empty() {
					return Some(hash_str(&parts.join("/")));
				}
				rec.entity.map(|e| hash_str(&format!("entity:{e}")))
			};
			let own = b.layout.iter().rev().take(2).find_map(|&r| named(r));
			let kids = k.and_then(|k| read_ids(a[k], a[k + 1])).unwrap_or_default();
			let mut desc: Vec<u64> = kids.iter().filter_map(|id| b.node_desc.get(id)).flatten().copied().collect();
			desc.extend(own);
			desc.sort_unstable();
			desc.dedup();
			// (a child laid out in an earlier frame (a cached view's), or one
			// holding such: what it holds isn't known, nor then what this
			// node holds. No signature: never hidden by mistake)
			let unsure = kids.iter().any(|id| !b.known_nodes.contains(id) || b.unsure_nodes.contains(id));
			let size = 1 + kids.iter().map(|id| b.node_size.get(id).copied().unwrap_or(1)).sum::<u32>();
			// (unsure: by the element laying it out alone, its own id, as
			// what's in it isn't known; salted, never a full signature)
			let sig = match (unsure, own) {
				(false, _) => layout_sig(&desc, kids.len(), size),
				(true, Some(o)) => layout_sig(&[o], kids.len(), size) ^ 0x5bd1_e995_0000_0001,
				(true, None) => 0,
			};
			let ids: &[u64] = if unsure { own.as_slice() } else { &desc };
			let hide = sig != 0 && super::paint::layout_hidden(b.window, sig, ids, own);
			// (the inspector asked for this node's own style: as Phoenix set it,
			// before BD writes anything)
			if sig != 0 && WANT_STYLE.load(Ordering::Relaxed) == sig {
				let d = super::paint::describe_style(regs.x[1] as usize);
				if let Ok(mut m) = NATIVE_STYLES.lock() {
					if m.len() > 256 {
						m.clear();
					}
					m.insert(sig, d);
				}
			}
			if sig != 0
				&& let Some(lb) = super::paint::layout_box(b.window, sig)
			{
				super::paint::write_lengths(regs.x[1] as usize, &lb);
			}
			b.desc_stack.push((desc, sig, size, unsure));
			hide
		})
		.unwrap_or(false);
		if hide {
			super::paint::take_out_of_flow(regs.x[1] as usize);
		}
	}
	with_build(|b| b.taffy_args.push(a));
}

fn taffy_post(_: usize, _: usize) {
	let id = hook::last_return() as u64;
	with_build(|b| {
		let Some(a) = b.taffy_args.pop() else { return };
		let children = {
			let Ok(mut c) = CHILDREN_ARG.lock() else { return };
			match c.locked {
				Some(k) => read_ids(a[k], a[k + 1]).unwrap_or_default(),
				None if c.gave_up => vec![],
				None => {
					let cands: Vec<Option<Vec<u64>>> = (0..7).map(|k| if k == 0 { None } else { read_ids(a[k], a[k + 1]) }).collect();
					b.taffy_cands.push((b.nodes.len(), cands));
					for k in 1..7 {
						match read_ids(a[k], a[k + 1]) {
							Some(ids) if !ids.is_empty() => {
								if ids.iter().all(|i| b.known_nodes.contains(i)) {
									c.ok[k] += 1;
								} else {
									c.bad[k] += 1;
								}
							}
							Some(_) => {}
							None => c.bad[k] += 1,
						}
					}
					// (≤2% misses: a cached subtree can keep last frame's ids)
					let good: Vec<usize> = (1..7).filter(|&k| c.ok[k] >= 60 && c.bad[k] * 50 <= c.ok[k]).collect();
					if let [k] = good.as_slice() {
						c.locked = Some(*k);
						status(
							"gpui.layout",
							true,
							format!("layout children in x{}/x{} ({} samples)", k, k + 1, c.ok[*k]),
						);
					} else if (1..7).map(|k| c.ok[k] + c.bad[k]).max().unwrap_or(0) > 20_000 {
						c.gave_up = true;
						status(
							"gpui.layout",
							false,
							format!("layout children argument not found (ok {:?}, bad {:?})", c.ok, c.bad),
						);
					}
					vec![]
				}
			}
		};
		b.known_nodes.insert(id);
		let mut sig = 0;
		if let Some((desc, s, size, unsure)) = b.desc_stack.pop() {
			b.node_size.insert(id, size);
			if unsure {
				b.unsure_nodes.insert(id);
			}
			sig = s;
			if sig != 0 {
				b.node_sig.insert(id, sig);
			}
			if !desc.is_empty() {
				b.node_desc.insert(id, desc);
			}
		}
		b.nodes.push(LayoutNode { id, children, sig });
	});
}

/// `request_measured_layout`: a leaf (text and other measured content).
fn taffy_leaf_post(_: usize, _: usize) {
	if !ACTIVE.load(Ordering::Relaxed) {
		return;
	}
	let id = hook::last_return() as u64;
	with_build(|b| {
		b.known_nodes.insert(id);
		// (text measured here goes into what its boxes hold: rows with no
		// ids are told apart by their text; marked, as no id it is)
		if let Some(t) = b.layout.last().and_then(|&r| b.els.get(r as usize)).and_then(|r| r.text.as_deref()) {
			b.node_desc.insert(id, vec![hash_str(t) | TEXT_MARK]);
		}
		b.nodes.push(LayoutNode {
			id,
			children: vec![],
			sig: 0,
		});
	});
}

/// Marks a text's hash among a layout node's ids (see `taffy_leaf_post`).
pub const TEXT_MARK: u64 = 1 << 63;

fn noop_pre(_: &mut hook::Regs, _: usize) {}

// ------------------------------------------------------------------ text bounds

/// `Window::layout_bounds(&mut self, LayoutId) -> Bounds<Pixels>` (result via
/// x8, checked on 2233 by disassembly), and the `Window` field it reads
/// first: `None` there means no layout engine (it would panic), so it is
/// checked before every call. Derived from the function's code.
struct LayoutBounds {
	f: usize,
	engine_field: usize,
}

static LAYOUT_BOUNDS: OnceLock<LayoutBounds> = OnceLock::new();
/// (agreeing, disagreeing) comparisons with `StyledText`'s own bounds; text
/// without its own prepaint is only measured once these agree
static LB_CHECKS: Mutex<(u32, u32)> = Mutex::new((0, 0));
static LB_TRUSTED: AtomicBool = AtomicBool::new(false);
static LB_OFF: AtomicBool = AtomicBool::new(false);

#[repr(C)]
struct BoundsOut {
	b: [f32; 4],
	// > 16 bytes: the C ABI passes a result pointer in x8, like Rust does here
	_pad: u64,
}

/// `Window::layout_bounds` for a layout node of this frame.
fn layout_bounds(window: usize, node: u64) -> Option<[f32; 4]> {
	if LB_OFF.load(Ordering::Relaxed) {
		return None;
	}
	let lb = LAYOUT_BOUNDS.get()?;
	let mut engine = [0u8; 8];
	if window == 0 || !hook::safe_read(window + lb.engine_field, &mut engine) || u64::from_le_bytes(engine) == u64::MAX {
		return None;
	}
	let f: extern "C" fn(usize, u64) -> BoundsOut = unsafe { std::mem::transmute(lb.f) };
	let b = f(window, node).b;
	b.iter().all(|v| v.is_finite()).then_some(b)
}

/// Find `ldr xN, [x0, #imm]; cmn xN, #1` in the first instructions of
/// `Window::layout_bounds`: the layout engine field.
fn engine_field(f: usize) -> Option<usize> {
	let mut code = [0u8; 48];
	if !hook::safe_read(f, &mut code) {
		return None;
	}
	let w: Vec<u32> = code.chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
	w.windows(2).find_map(|p| {
		let (rt, rn, imm) = betterdiscord::arm64::decode_ldr_x_uimm(p[0])?;
		(rn == 0 && p[1] == (0xb100_041f | (rt << 5))).then_some(imm)
	})
}

fn text_drawable_layout_pre(regs: &mut hook::Regs, _: usize) {
	if !ACTIVE.load(Ordering::Relaxed) {
		return;
	}
	let d = regs.x[0] as usize;
	with_build(|b| {
		let n = b.els.len();
		b.drawable_stack.push((d, n));
	});
}

fn text_drawable_layout_post(d: usize, _: usize) {
	with_build(|b| {
		if b.drawable_stack.last().is_some_and(|x| x.0 == d) {
			let (_, start) = b.drawable_stack.pop().unwrap();
			// the element inside is the first record laid out under it
			if b.els.len() > start {
				b.drawable_rec.insert(d, start as u32);
			}
		}
	});
}

/// GPUI is about to prepaint a text element: its bounds are what
/// `layout_bounds` says now (the same call GPUI makes next).
fn text_drawable_prepaint_pre(regs: &mut hook::Regs, check: usize) {
	if !ACTIVE.load(Ordering::Relaxed) {
		return;
	}
	let d = regs.x[0] as usize;
	if check == 0 && !LB_TRUSTED.load(Ordering::Relaxed) {
		return;
	}
	with_build(|b| {
		let Some(&i) = b.drawable_rec.get(&d) else { return };
		let Some(node) = b.el_node.get(i as usize).copied().flatten() else {
			return;
		};
		if !b.known_nodes.contains(&node) {
			return;
		}
		let Some(bounds) = layout_bounds(b.window, node) else { return };
		if check == 1 {
			b.checking.push((i, bounds));
		} else {
			b.els[i as usize].bounds = Some(bounds);
		}
	});
}

/// After a `StyledText` prepainted (its own hook recorded the bounds GPUI
/// passed): compare.
fn text_drawable_prepaint_check(_: usize, _: usize) {
	with_build(|b| {
		let Some((i, computed)) = b.checking.pop() else { return };
		let Some(real) = b.els.get(i as usize).and_then(|r| r.bounds) else {
			return;
		};
		let Ok(mut c) = LB_CHECKS.lock() else { return };
		if (0..4).all(|k| (real[k] - computed[k]).abs() <= 0.5) {
			c.0 += 1;
		} else {
			c.1 += 1;
			if c.1 <= 3 {
				tracing::warn!(target: "bd::elements", ?real, ?computed, "layout_bounds disagrees with StyledText's bounds");
			}
		}
		if !LB_TRUSTED.load(Ordering::Relaxed) && c.0 >= 30 && c.1 == 0 {
			LB_TRUSTED.store(true, Ordering::Relaxed);
			status(
				"gpui.text_bounds",
				true,
				format!("layout_bounds agrees with StyledText ({} samples): measuring other text", c.0),
			);
		} else if c.1 > 0 && c.1 * 50 > c.0 {
			LB_TRUSTED.store(false, Ordering::Relaxed);
			LB_OFF.store(true, Ordering::Relaxed);
			status(
				"gpui.text_bounds",
				false,
				format!("layout_bounds disagrees ({} of {}): off", c.1, c.0 + c.1),
			);
		}
	});
}

fn prepaint_pre(regs: &mut hook::Regs, _: usize) {
	if !ACTIVE.load(Ordering::Relaxed) {
		return;
	}
	let this = regs.x[0] as usize;
	let rect = bounds_arg(regs);
	with_build(|b| {
		match b.by_this.get(&this) {
			Some(&i) => {
				if let Some(r) = rect {
					b.els[i as usize].bounds = Some(r);
				}
				push_painting(b, Painting::Rec(i));
			}
			// laid out in an earlier frame (GPUI reused its layout)
			None => {
				if let Some(r) = rect {
					b.moved.push((this, r));
				}
				push_painting(b, Painting::Persisted(this));
			}
		}
	});
}

fn prepaint_post(this: usize, _: usize) {
	with_build(|b| {
		if b.paint.last().is_some_and(|&(p, _)| b.painting_slot(p) == this) {
			b.paint.pop();
			b.pending.retain(|&(_, _, c)| c != this | 1 << 63);
		}
	});
}

fn paint_pre(regs: &mut hook::Regs, ki: usize) {
	let this = regs.x[0] as usize;
	// the main paint pass: the first element laid out this frame to paint
	// (things painted before it, image layers, are outside the tree)
	match with_build(|b| (b.published, b.by_this.contains_key(&this))) {
		Some((false, true)) => ensure_published(),
		// laid out while painting (a list lays out its items as it paints
		// them), after the tree was built: those records go in now, before
		// it paints, so its CSS is known for this frame
		Some((true, true)) => publish_late(),
		_ => {}
	}
	// (paint gets its bounds where prepaint does)
	let src = BOUNDS_SRC.load(Ordering::Relaxed);
	let bounds = (src != SRC_UNDECIDED).then(|| candidate(regs, src).filter(|q| plausible(*q))).flatten();
	// (a view's element wraps what its `render` returned, which has its
	// classes: the view itself takes no style)
	let view = matches!(KINDS.get().and_then(|k| k.get(ki)), Some(K::View | K::TypedView(_)));
	super::paint::element_paint_start(this, bounds, kind_hint(ki), view);
	if !ACTIVE.load(Ordering::Relaxed) {
		return;
	}
	with_build(|b| {
		let p = match b.by_this.get(&this) {
			Some(&i) => Painting::Rec(i),
			None => Painting::Persisted(this),
		};
		push_painting(b, p);
	});
}

fn push_painting(b: &mut Building, p: Painting) {
	if let Some(top) = b.paint.last_mut() {
		top.1 = true;
	}
	b.paint.push((p, false));
}

/// A typed `ViewElement<Entity<T>>`'s entity id: the word at +0x18 when it
/// has the shape of one (a slot index, a small non-zero version). It keeps
/// a cached view's subtree findable when the view moves (scrolling) or
/// draws nothing (cached).
fn typed_view_entity(this: usize) -> Option<u64> {
	let mut b = [0u8; 8];
	if !hook::safe_read(this + 0x18, &mut b) {
		return None;
	}
	let v = u64::from_le_bytes(b);
	let (idx, version) = (v & 0xffff_ffff, v >> 32);
	((1..1 << 16).contains(&version) && idx < 1 << 24).then_some(v)
}

thread_local! {
	/// where each `compute_style_internal` in progress writes its `Style`
	static STYLE_OUT: RefCell<Vec<(usize, usize, usize)>> = const { RefCell::new(Vec::new()) };
}

fn style_pre(regs: &mut hook::Regs, _: usize) {
	// (the `Style` written through x8; `self`, the div's `Interactivity`)
	// (and x1, its `Option<&Hitbox>`: the element's bounds)
	STYLE_OUT.with(|v| v.borrow_mut().push((regs.x[8] as usize, regs.x[0] as usize, regs.x[1] as usize)));
}

fn style_post(_: usize, _: usize) {
	if let Some((out, inter, hitbox)) = STYLE_OUT.with(|v| v.borrow_mut().pop()) {
		super::paint::style_computed(out, inter, hitbox);
	}
}

/// What a painting element of kind `ki` looks like in the tree: its tag
/// (GPUI's own elements) or the class its type gives (Phoenix's).
fn kind_hint(ki: usize) -> Option<&'static str> {
	static HINTS: OnceLock<Vec<Option<String>>> = OnceLock::new();
	let hints = HINTS.get_or_init(|| {
		let names = TYPE_NAMES.get();
		KINDS
			.get()
			.map(|ks| {
				ks.iter()
					.map(|k| match k {
						K::El(e) => Some(e.tag().to_owned()),
						K::Custom(n) | K::TypedView(n) => names
							.and_then(|t| t.get(*n as usize))
							.and_then(|t| bd_css::naming::view_names(t))
							.map(|v| v.short),
						K::View => None,
					})
					.collect()
			})
			.unwrap_or_default()
	});
	hints.get(ki).and_then(|h| h.as_deref())
}

fn paint_post(this: usize, u: usize) {
	super::paint::element_paint_end(this);
	prepaint_post(this, u);
}

fn group_pre(regs: &mut hook::Regs, _: usize) {
	if !ACTIVE.load(Ordering::Relaxed) {
		return;
	}
	let Some(abi) = ABI.get() else { return };
	let Some(name) = read_shared_string(&abi.s, regs.x[0] as usize) else {
		return;
	};
	// Interactivity::paint pushes its group before painting children: once a
	// child has started, the push belongs to an element we don't hook
	super::paint::element_group(&name);
	with_build(|b| match b.paint.last().copied() {
		Some((_, true)) | None => b.groups_dropped += 1,
		Some((Painting::Rec(i), false)) => {
			let g = &mut b.els[i as usize].groups;
			if !g.contains(&name) {
				g.push(name);
			}
		}
		Some((Painting::Persisted(s), false)) => b.groups.push((s, name)),
	});
}

fn noop_post(_: usize, _: usize) {}

// ------------------------------------------------------------------ decoding

fn read_shared_string(abi: &SharedStringAbi, at: usize) -> Option<String> {
	let mut b = [0u8; 24];
	if abi.size > b.len() || !hook::safe_read(at, &mut b[..abi.size]) {
		return None;
	}
	str_ref(abi.classify(&b[..abi.size])?)
}

/// Plausible UI text: non-empty, no control characters but newlines/tabs.
fn is_text(t: &str) -> bool {
	!t.is_empty() && t.chars().all(|c| !c.is_control() || c == '\n' || c == '\t')
}

/// `&str` element: `self` points at the (ptr, len) pair.
fn read_str_slice(at: usize) -> Option<String> {
	let mut b = [0u8; 16];
	if !hook::safe_read(at, &mut b) {
		return None;
	}
	let ptr = usize::from_le_bytes(b[..8].try_into().ok()?);
	let len = usize::from_le_bytes(b[8..].try_into().ok()?);
	if ptr == 0 || len == 0 || len > 64 * 1024 {
		return None;
	}
	let mut v = vec![0u8; len.min(4096)];
	if !hook::safe_read(ptr, &mut v) {
		return None;
	}
	String::from_utf8(v).ok().filter(|t| is_text(t))
}

/// Where `StyledText` keeps its `SharedString`: learned, not assumed. Every
/// 8-byte-aligned offset in the first 128 bytes is tried on the first
/// samples; the one that holds plausible text in nearly all of them (and
/// is the only one) is locked. Until then (or if none qualifies) no text.
struct TextField {
	samples: u32,
	hits: [u32; 16],
	locked: Option<usize>,
	gave_up: bool,
}

static STYLED_TEXT: Mutex<TextField> = Mutex::new(TextField {
	samples: 0,
	hits: [0; 16],
	locked: None,
	gave_up: false,
});

fn styled_text(this: usize) -> Option<String> {
	let abi = &ABI.get()?.s;
	let mut f = STYLED_TEXT.lock().ok()?;
	if let Some(off) = f.locked {
		drop(f);
		return read_shared_string(abi, this + off).filter(|t| is_text(t));
	}
	if f.gave_up {
		return None;
	}
	f.samples += 1;
	for k in 0..16 {
		if read_shared_string(abi, this + k * 8).is_some_and(|t| is_text(&t)) {
			f.hits[k] += 1;
		}
	}
	if f.samples >= 200 {
		let n = f.samples;
		let good: Vec<usize> = (0..16).filter(|&k| f.hits[k] * 100 >= n * 97).collect();
		match good.as_slice() {
			[k] => {
				f.locked = Some(k * 8);
				status(
					"gpui.text",
					true,
					format!("StyledText text at +{:#x} ({}/{n} samples)", k * 8, f.hits[*k]),
				);
			}
			_ if n >= 2000 => {
				f.gave_up = true;
				status(
					"gpui.text",
					false,
					format!("StyledText text field not found ({n} samples; candidates {good:?})"),
				);
			}
			_ => {}
		}
	}
	None
}

fn str_ref(r: StrRef<'_>) -> Option<String> {
	let bytes = match r {
		StrRef::Inline(b) => b.to_vec(),
		StrRef::Static { ptr, len } | StrRef::Arc { ptr, len } => {
			let mut v = vec![0u8; len];
			if !hook::safe_read(ptr, &mut v) {
				return None;
			}
			v
		}
	};
	String::from_utf8(bytes).ok()
}

const VARIANTS: [&str; 10] = [
	"view",
	"integer",
	"name",
	"uuid",
	"focus-handle",
	"named-integer",
	"path",
	"code-location",
	"named-child",
	"discord",
];

fn read_global_id(gid: usize) -> Vec<IdPart> {
	let Some(abi) = ABI.get() else { return vec![] };
	let mut hdr = [0u8; 16];
	if !hook::safe_read(gid, &mut hdr) {
		return vec![];
	}
	let word = |o: usize| usize::from_le_bytes(hdr[o..o + 8].try_into().unwrap());
	let (arc, len) = (word(abi.g.ptr_off), word(abi.g.len_off));
	if arc == 0 || len == 0 || len > 128 {
		return vec![];
	}
	let mut data = vec![0u8; len * abi.g.stride];
	if !hook::safe_read(arc + abi.g.data_off, &mut data) {
		return vec![];
	}
	data.chunks_exact(abi.g.stride)
		.map(|c| match abi.e.classify(&abi.s, c) {
			Some(RawId::Name(s)) => str_ref(s).map(IdPart::Name).unwrap_or(IdPart::Other("name?".into())),
			Some(RawId::Integer(i)) => IdPart::Integer(i),
			Some(RawId::NamedInteger(s, i)) => str_ref(s).map(|n| IdPart::NamedInteger(n, i)).unwrap_or(IdPart::Integer(i)),
			Some(RawId::Other(t)) => IdPart::Other(VARIANTS.get(t as usize).map(|s| s.to_string()).unwrap_or_else(|| format!("tag-{t}"))),
			None => IdPart::Other("?".into()),
		})
		.collect()
}

// ------------------------------------------------------------------ bounds

// Where `prepaint` receives its `Bounds<Pixels>` (four f32): 1 = s0..s3,
// 2..=4 = 16 bytes behind x2..x4. Decided by sampling: the source whose
// values are plausible rects ≥95% of the time and whose first prepaint of a
// frame (the window root) starts at (0,0).
const SRC_UNDECIDED: u8 = 0;
const SRC_FAILED: u8 = 255;

static BOUNDS_SRC: AtomicU8 = AtomicU8::new(SRC_UNDECIDED);
static SAMPLES: Mutex<[u32; 5]> = Mutex::new([0; 5]); // calls, plausible per source 1..=4
static ROOT_HITS: Mutex<[u32; 5]> = Mutex::new([0; 5]);
static SAMPLED: AtomicUsize = AtomicUsize::new(0);
const SAMPLE_CALLS: u32 = 120;
/// no source with 3 window-root samples by then: bounds off
const SAMPLE_GIVE_UP: u32 = 5000;

fn plausible(q: [f32; 4]) -> bool {
	q.iter().all(|v| v.is_finite())
		&& (0.0..16384.0).contains(&q[2])
		&& (0.0..16384.0).contains(&q[3])
		&& q[0].abs() < 16384.0
		&& q[1].abs() < 16384.0
}

fn candidate(regs: &hook::Regs, src: u8) -> Option<[f32; 4]> {
	match src {
		1 => Some([regs.f32(0), regs.f32(1), regs.f32(2), regs.f32(3)]),
		2..=4 => {
			let p = regs.x[src as usize] as usize;
			let mut b = [0u8; 16];
			(p != 0 && hook::safe_read(p, &mut b)).then(|| {
				let f = |k: usize| f32::from_le_bytes(b[k..k + 4].try_into().unwrap());
				[f(0), f(4), f(8), f(12)]
			})
		}
		_ => None,
	}
}

fn bounds_arg(regs: &hook::Regs) -> Option<[f32; 4]> {
	let src = BOUNDS_SRC.load(Ordering::Relaxed);
	if src != SRC_UNDECIDED {
		return candidate(regs, src).filter(|q| plausible(*q));
	}
	// first prepaint of this frame = window root
	let is_root = with_build(|b| b.paint.is_empty() && b.els.iter().all(|e| e.bounds.is_none())).unwrap_or(false);
	let mut s = SAMPLES.lock().ok()?;
	s[0] += 1;
	for src in 1..=4u8 {
		if let Some(q) = candidate(regs, src) {
			if plausible(q) {
				s[src as usize] += 1;
				if is_root && q[0] == 0.0 && q[1] == 0.0 && q[2] >= 100.0 && q[3] >= 100.0 {
					if let Ok(mut r) = ROOT_HITS.lock() {
						r[src as usize] += 1;
					}
				}
			}
		}
	}
	let roots = ROOT_HITS.lock().map(|r| *r).unwrap_or_default();
	let best = (1..=4u8)
		.filter(|&i| s[i as usize] * 100 >= s[0] * 95 && roots[i as usize] >= 3)
		.max_by_key(|&i| (roots[i as usize], s[i as usize]));
	if (s[0] >= SAMPLE_CALLS && best.is_some()) || s[0] >= SAMPLE_GIVE_UP {
		let names = ["", "s0-s3", "*x2", "*x3", "*x4"];
		let summary = (1..=4)
			.map(|i| format!("{} {}/{} root {}", names[i], s[i], s[0], roots[i]))
			.collect::<Vec<_>>()
			.join(", ");
		match best {
			Some(i) => {
				BOUNDS_SRC.store(i, Ordering::Relaxed);
				status("gpui.bounds", true, format!("prepaint bounds in {} ({summary})", names[i as usize]));
				tracing::info!(target: "bd::elements", source = names[i as usize], %summary, "prepaint bounds found");
			}
			None => {
				BOUNDS_SRC.store(SRC_FAILED, Ordering::Relaxed);
				status("gpui.bounds", false, format!("no consistent bounds argument ({summary}); bounds off"));
				tracing::warn!(target: "bd::elements", %summary, "prepaint bounds not found");
			}
		}
	}
	SAMPLED.fetch_add(1, Ordering::Relaxed);
	None
}

// ------------------------------------------------------------------ snapshots

struct Win {
	ordinal: u32,
	tree: LiveTree,
	build_us: u64,
	groups_dropped: u64,
	/// the largest frame so far, as recorded (`gpui.records`): records,
	/// parent origins, each record's layout node, layout nodes
	last_big: Option<(Vec<Record>, Vec<&'static str>, Vec<Option<u64>>, Vec<LayoutNode>)>,
	/// the latest frame that started at the window root, after grouping
	last_root: Option<Vec<Record>>,
	/// the latest large frame recorded before the layout children argument
	/// was learned (records, their nodes, nodes, candidate children): once
	/// it is, the tree is rebuilt from it, grouped like every later frame
	ungrouped: Option<(Vec<Record>, Vec<Option<u64>>, Vec<LayoutNode>, Vec<(usize, Vec<Option<Vec<u64>>>)>)>,
	/// a full redraw was requested (`Window::refresh`): the next frame that
	/// starts at the root lays out everything, and the tree starts over from it
	expect_full: bool,
}

/// GPUI window → its live tree (ordinal = order first seen this session)
static WINDOWS: Mutex<Vec<(usize, Win)>> = Mutex::new(Vec::new());

fn publish(b: Building) {
	let t = std::time::Instant::now();
	let Ok(mut ws) = WINDOWS.lock() else { return };
	let i = match ws.iter().position(|(w, _)| *w == b.window) {
		Some(i) => i,
		None => {
			let ordinal = ws.len() as u32;
			ws.push((
				b.window,
				Win {
					ordinal,
					tree: LiveTree::new(root_key(ordinal as u64)),
					build_us: 0,
					groups_dropped: 0,
					last_big: None,
					last_root: None,
					ungrouped: None,
					expect_full: false,
				},
			));
			ws.len() - 1
		}
	};
	let w = &mut ws[i].1;
	w.groups_dropped += b.groups_dropped as u64;
	if tracing::enabled!(target: "bd::elements", tracing::Level::DEBUG) && w.tree.stats.frames < 40 {
		let mut desc = vec![0u32; b.els.len()];
		let mut top = vec![0usize; b.els.len()];
		for (j, r) in b.els.iter().enumerate() {
			top[j] = match r.parent {
				Some(p) if (p as usize) < j => top[p as usize],
				_ => j,
			};
			if top[j] != j {
				desc[top[j]] += 1;
			}
		}
		let tops: Vec<String> = b
			.els
			.iter()
			.enumerate()
			.filter(|(j, _)| top[*j] == *j)
			.take(12)
			.map(|(j, r)| {
				let k = match &r.kind {
					RecordKind::View(v) => format!("view:{}", v.as_deref().unwrap_or("?").rsplit("::").next().unwrap_or("")),
					RecordKind::Element(k) => k.tag().to_string(),
					RecordKind::Custom(t) => format!("el:{}", t.rsplit("::").next().unwrap_or("")),
				};
				format!(
					"{k} ids={} desc={} b={:?}",
					r.id_path.len(),
					desc[j],
					r.bounds.map(|b| b.map(|x| x as i32))
				)
			})
			.collect();
		tracing::debug!(target: "bd::elements", window = w.ordinal, frame = w.tree.stats.frames, records = b.els.len(), moved = b.moved.len(), ?tops, "frame");
	}
	// (diagnostics: `BD_LAST_FRAME` keeps the latest frame instead of the largest)
	static LAST_FRAME: OnceLock<bool> = OnceLock::new();
	let latest = *LAST_FRAME.get_or_init(|| std::env::var_os("BD_LAST_FRAME").is_some());
	if (latest && !b.els.is_empty()) || (b.els.len() >= 40 && w.last_big.as_ref().is_none_or(|l| b.els.len() >= l.0.len())) {
		w.last_big = Some((b.els.clone(), b.origin.clone(), b.el_node.clone(), b.nodes.clone()));
	}
	// nest records the way their layout boxes nest (boxes without elements:
	// Discord's mana_html rows), once the children argument is known
	let locked = CHILDREN_ARG.lock().ok().and_then(|c| c.locked);
	let fill = |nodes: &mut Vec<LayoutNode>, cands: Vec<(usize, Vec<Option<Vec<u64>>>)>, k: usize| {
		// nodes recorded while still learning
		for (ni, c) in cands {
			if let (Some(n), Some(Some(ids))) = (nodes.get_mut(ni), c.get(k)) {
				n.children = ids.clone();
			}
		}
	};
	let mut nodes = b.nodes;
	match locked {
		Some(k) => {
			fill(&mut nodes, b.taffy_cands, k);
			if let Some((els, el_node, mut un, cands)) = w.ungrouped.take() {
				// start over from the large frame drawn before learning finished
				fill(&mut un, cands, k);
				w.tree = LiveTree::new(root_key(w.ordinal as u64));
				w.tree.apply(&Frame {
					records: regroup(els, &un, &el_node),
					moved: vec![],
					groups: vec![],
					full: false,
				});
			}
		}
		None if b.els.len() >= 100 => {
			w.ungrouped = Some((b.els.clone(), b.el_node.clone(), nodes.clone(), b.taffy_cands.clone()));
		}
		None => {}
	}
	let records = if locked.is_some() { regroup(b.els, &nodes, &b.el_node) } else { b.els };
	if records
		.first()
		.is_some_and(|r| r.parent.is_none() && r.bounds.is_some_and(|b| b[0] == 0.0 && b[1] == 0.0 && b[2] >= 100.0))
		&& w.last_big.as_ref().is_some_and(|l| l.0.len() != records.len())
	{
		w.last_root = Some(records.clone());
	}
	// a refresh frame holds the whole window: the tree is rebuilt from it
	// (cached views grafted from the tree before)
	let full = b.full_refresh && !records.is_empty();
	if full {
		w.expect_full = false;
	}
	let before = (w.tree.stats.unmatched, w.tree.stats.contained);
	let ta = std::time::Instant::now();
	w.tree.apply(&Frame {
		records,
		moved: b.moved,
		groups: b.groups,
		full,
	});
	super::paint::time_add(0, ta.elapsed());
	// (a partial frame whose content couldn't be put in place used to ask
	// for a full redraw here: animations made that one a second, which made
	// scrolling unusable; off until styles go onto the elements themselves)
	let _ = before;
	let ta = std::time::Instant::now();
	super::paint::after_frame(b.window, &w.tree);
	super::paint::time_add(1, ta.elapsed());
	w.build_us = t.elapsed().as_micros() as u64;
}

/// Visit every window's tree: (GPUI window, ordinal, tree, last apply µs,
/// group pushes dropped as unattributable).
pub fn with_trees<R>(f: impl FnOnce(&[(usize, u32, &LiveTree, u64, u64)]) -> R) -> R {
	ACTIVE.store(true, Ordering::Relaxed);
	let ws = WINDOWS.lock().unwrap();
	let v: Vec<_> = ws.iter().map(|(w, x)| (*w, x.ordinal, &x.tree, x.build_us, x.groups_dropped)).collect();
	f(&v)
}

/// A GPUI element found by key or position: its GPUI window, bounds
/// (content coords, top-left origin), keys from the window root down to it,
/// and a short `div#id.class` label.
pub struct Located {
	pub window: usize,
	pub bounds: [f32; 4],
	pub path: Vec<u64>,
	pub label: String,
}

fn label_of(n: &bd_css::live::Node) -> String {
	let css = n.identity.to_node();
	let mut s = css.tag.clone();
	if let Some(i) = &css.id {
		s += &format!("#{i}");
	}
	for c in css.classes.iter().take(2) {
		s += &format!(".{c}");
	}
	s
}

/// The element with this key (any window).
pub fn locate(key: u64) -> Option<Located> {
	fn walk(n: &bd_css::live::Node, key: u64, path: &mut Vec<u64>) -> Option<([f32; 4], String)> {
		path.push(n.key);
		if n.key == key {
			return Some((n.bounds?, label_of(n)));
		}
		for c in &n.children {
			if let Some(r) = walk(c, key, path) {
				return Some(r);
			}
		}
		path.pop();
		None
	}
	with_trees(|ts| {
		ts.iter().find_map(|(w, _, t, _, _)| {
			let mut path = vec![];
			walk(t.root(), key, &mut path).map(|(bounds, label)| Located {
				window: *w,
				bounds,
				path,
				label,
			})
		})
	})
}

/// The element under (`x`, `y`) (content coords) in the GPUI windows drawn
/// into `ns_window`: the smallest whose bounds contain it, the deepest of
/// equals (full-window layers sit deep in the tree; area keeps them from
/// winning every hit).
pub fn hit(ns_window: usize, x: f32, y: f32) -> Option<Located> {
	let gpui_windows: Vec<usize> = WINDOWS.lock().map(|ws| ws.iter().map(|(w, _)| *w).collect()).unwrap_or_default();
	let mine: Vec<usize> = gpui_windows
		.into_iter()
		.filter(|&w| super::gpui::ns_window_for(w) == Some(ns_window))
		.collect();
	// (-area, depth) of the best so far, its bounds, path, label
	type Best = Option<((f32, usize), [f32; 4], Vec<u64>, String)>;
	fn walk(n: &bd_css::live::Node, x: f32, y: f32, path: &mut Vec<u64>, best: &mut Best) {
		path.push(n.key);
		if let Some(b) = n
			.bounds
			.filter(|b| b[2] > 0.0 && b[3] > 0.0 && x >= b[0] && y >= b[1] && x < b[0] + b[2] && y < b[1] + b[3])
		{
			let score = (-(b[2] * b[3]), path.len());
			if best.as_ref().is_none_or(|(s, ..)| score.0 > s.0 || (score.0 == s.0 && score.1 > s.1)) {
				*best = Some((score, b, path.clone(), label_of(n)));
			}
		}
		// children can overflow their parent (popovers, anchored): always look
		for c in &n.children {
			walk(c, x, y, path, best);
		}
		path.pop();
	}
	with_trees(|ts| {
		let mut found: Option<Located> = None;
		let mut best_score = None;
		for (w, _, t, _, _) in ts.iter().filter(|(w, ..)| mine.contains(w)) {
			let mut best: Best = None;
			walk(t.root(), x, y, &mut vec![], &mut best);
			if let Some((score, bounds, path, label)) = best
				&& best_score.is_none_or(|s: (f32, usize)| score.0 > s.0)
			{
				best_score = Some(score);
				found = Some(Located {
					window: *w,
					bounds,
					path,
					label,
				});
			}
		}
		found
	})
}

/// Diagnostics: each window's last large frame as recorded, before it
/// was merged into the live tree (no addresses: parents are indices).
pub fn records_json() -> serde_json::Value {
	let Ok(ws) = WINDOWS.lock() else { return serde_json::Value::Null };
	let short = |v: &[String]| {
		v.iter()
			.map(|x| x.split('<').next().unwrap_or(x).rsplit("::").next().unwrap_or(x).to_owned())
			.collect::<Vec<_>>()
	};
	serde_json::Value::Array(
        ws.iter()
            .filter_map(|(_, w)| {
                let (recs, origin, el_node, nodes) = w.last_big.as_ref()?;
                let list: Vec<serde_json::Value> = recs
                    .iter()
                    .enumerate()
                    .map(|(i, r)| {
                        let kind = match &r.kind {
                            RecordKind::Element(k) => k.tag().to_owned(),
                            RecordKind::View(v) => format!("view:{}", v.as_deref().map(|v| v.rsplit("::").next().unwrap_or(v)).unwrap_or("?")),
                            RecordKind::Custom(t) => format!("el:{}", t.split('<').next().unwrap_or(t).rsplit("::").next().unwrap_or(t)),
                        };
                        serde_json::json!({
                            "i": i, "kind": kind, "parent": r.parent, "origin": origin.get(i),
                            "id": r.id_path.last().and_then(IdPart::name),
                            "id_path": format!("{:?}", r.id_path),
                            "bounds": r.bounds, "components": short(&r.components), "views": short(&r.views), "text": r.text,
                            "node": el_node.get(i).copied().flatten(),
                            "entity": r.entity,
                        })
                    })
                    .collect();
                let nodes: Vec<serde_json::Value> = nodes.iter().map(|n| serde_json::json!([n.id, n.children])).collect();
                let root: Vec<serde_json::Value> = w.last_root.iter().flatten().enumerate().map(|(i, r)| {
                    let kind = match &r.kind {
                        RecordKind::Element(k) => k.tag().to_owned(),
                        RecordKind::View(v) => format!("view:{}", v.as_deref().map(|v| v.rsplit("::").next().unwrap_or(v)).unwrap_or("?")),
                        RecordKind::Custom(t) => format!("el:{}", t.split('<').next().unwrap_or(t).rsplit("::").next().unwrap_or(t)),
                    };
                    serde_json::json!({ "i": i, "kind": kind, "parent": r.parent, "id": r.id_path.last().and_then(IdPart::name), "bounds": r.bounds, "entity": r.entity })
                }).collect();
                Some(serde_json::json!({ "window": w.ordinal, "records": list, "nodes": nodes, "root_frame": root }))
            })
            .collect(),
    )
}

/// `Window::refresh(&mut self)` (2233: checks the window's invalidator
/// `RefCell`, sets the refreshing flag, marks the window dirty): the next
/// frame lays out every view, cached ones included.
static REFRESH: OnceLock<usize> = OnceLock::new();
/// `Window`'s "refreshing" flag (a byte), read from `refresh`'s code
/// (`mov wN, #off; strb wM, [x0, xN]`): a frame drawn with it set lays out
/// every view.
static REFRESHING_FLAG: OnceLock<usize> = OnceLock::new();
/// (`Window`'s invalidator field, `WindowInvalidator::set_dirty`), read from
/// `refresh`'s code (its first load, its tail branch)
static INVALIDATOR: OnceLock<(usize, usize)> = OnceLock::new();
/// each window's invalidator handle (the `Rc` inside it: stays put while the
/// `Window` itself is moved around for drawing)
static HANDLES: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// GPUI window → its invalidator handle (the `Rc` inside `WindowInvalidator`)
static HANDLE_OF: std::sync::LazyLock<Mutex<HashMap<usize, usize>>> = std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));
/// `HashMap<EntityId, (), FxBuildHasher>::insert` (GPUI's own, for its
/// set of dirty views)
static DIRTY_INSERT: OnceLock<usize> = OnceLock::new();
static VIEWS_INVALIDATED: AtomicU64 = AtomicU64::new(0);

/// Mark views of `window` dirty, as GPUI's `WindowInvalidator::invalidate_view`
/// does (inlined in 2233, so done here the same way): take the invalidator's
/// `RefCell` borrow (only if free), bump its counter (+0x30 into the inner
/// value), put each entity into its dirty set with GPUI's own `insert`,
/// give the borrow back, then mark the window dirty. The next frame
/// renders those views again and replays every other one from cache.
/// False (nothing done) when anything isn't as expected: the caller then
/// asks for a full frame instead.
pub fn invalidate_views(window: usize, entities: &[u64]) -> bool {
	if entities.is_empty() || std::env::var_os("BD_NO_VIEW_INVALIDATE").is_some() {
		return false;
	}
	let (Some(&insert), Some(&(_, set_dirty))) = (DIRTY_INSERT.get(), INVALIDATOR.get()) else {
		return false;
	};
	// (not inside a draw)
	if BUILD.with(|b| b.try_borrow().map(|v| !v.is_empty()).unwrap_or(true)) {
		return false;
	}
	let Some(h) = HANDLE_OF.lock().ok().and_then(|m| m.get(&window).copied()) else {
		return false;
	};
	let word = |a: usize| {
		let mut b = [0u8; 8];
		hook::safe_read(a, &mut b).then(|| u64::from_le_bytes(b))
	};
	// RefCell free, not mid-paint (phase 1, 2), a hashbrown table at +0x18
	let (Some(flag), Some(phase), Some(ctrl), Some(mask), Some(growth), Some(items)) = (
		word(h + 0x10),
		word(h + 0x70),
		word(h + 0x18),
		word(h + 0x20),
		word(h + 0x28),
		word(h + 0x30),
	) else {
		return false;
	};
	let phase = phase as u8;
	let buckets = mask.wrapping_add(1);
	if flag != 0 || phase == 1 || phase == 2 || ctrl < 0x1_0000 || !buckets.is_power_of_two() || items > buckets || growth > buckets {
		status(
			"gpui.view_invalidate",
			false,
			format!("not now: borrow {flag:#x}, phase {phase}, set ctrl {ctrl:#x} mask {mask:#x} growth {growth} items {items}"),
		);
		return false;
	}
	let ins: extern "C" fn(usize, u32, u32) -> u8 = unsafe { std::mem::transmute(insert) };
	unsafe {
		*((h + 0x10) as *mut i64) = -1;
		*((h + 0x48) as *mut u64) += 1;
	}
	for &e in entities {
		ins(h + 0x18, e as u32, (e >> 32) as u32);
	}
	unsafe { *((h + 0x10) as *mut i64) = 0 };
	let f: extern "C" fn(*const usize, bool) = unsafe { std::mem::transmute(set_dirty) };
	f(&h, true);
	let n = VIEWS_INVALIDATED.fetch_add(entities.len() as u64, Ordering::Relaxed);
	if n % 50 == 0 {
		status(
			"gpui.view_invalidate",
			true,
			format!("views re-rendered for CSS state changes: {}", n + entities.len() as u64),
		);
	}
	true
}

/// Elements (this frame's address) → the entity of the view they're in
static VIEW_ENTITY_OF: std::sync::LazyLock<Mutex<HashMap<usize, u64>>> = std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

/// The entity of the view the element laid out at `slot` is in.
pub fn view_entity_of(slot: usize) -> Option<u64> {
	VIEW_ENTITY_OF.try_lock().ok()?.get(&slot).copied()
}

/// `Window::content_mask`: (stack length field, stack pointer field) — it
/// starts `ldr x9, [x0, #len]; cbz x9; ldr x10, [x0, #ptr]`, 16-byte entries.
/// Where a `Style` keeps `display`, off `Style::to_taffy`: it loads that
/// byte (`ldrb wY, [x0, #off]`, kept at `[sp, #k]`) and maps it to Taffy's
/// display through a byte table in a register: `ldr wX, [sp, #k]`, `lsl wS,
/// wX, #3`, `lsr wD, wT, wS` with wT = 0x04030200 (Block, Flex, Grid, None →
/// 0, 2, 3, 4).
pub fn display_field(code: &[u8]) -> Option<usize> {
	let w: Vec<u32> = code.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
	let rd = |x: u32| x & 31;
	let rn = |x: u32| (x >> 5) & 31;
	for (i, &x) in w.iter().enumerate() {
		// movz wT, #0x200 ; movk wT, #0x403, lsl #16
		if x & 0xffe0_0000 != 0x5280_0000 || (x >> 5) & 0xffff != 0x200 {
			continue;
		}
		let t = rd(x);
		let Some(j) = (i + 1..(i + 8).min(w.len())).find(|&j| w[j] & 0xffe0_0000 == 0x72a0_0000 && (w[j] >> 5) & 0xffff == 0x403 && rd(w[j]) == t)
		else {
			continue;
		};
		// lsr wD, wT, wS
		let Some(s) = (j + 1..(j + 24).min(w.len())).find_map(|k| (w[k] & 0xffe0_fc00 == 0x1ac0_2400 && rn(w[k]) == t).then_some((w[k] >> 16) & 31))
		else {
			continue;
		};
		// lsl wS, wX, #3 (ubfm wS, wX, #29, #28), shortly before
		let Some((at, xr)) = (i.saturating_sub(16)..j + 24)
			.filter(|&k| k < w.len())
			.find_map(|k| (w[k] & 0xffff_fc00 == 0x531d_7000 && rd(w[k]) == s).then_some((k, rn(w[k]))))
		else {
			continue;
		};
		// ldr wX, [sp, #k]
		let Some(slot) = (at.saturating_sub(8)..at)
			.rev()
			.find_map(|k| (w[k] & 0xffc0_03e0 == 0xb940_03e0 && rd(w[k]) == xr).then_some((w[k] >> 10) & 0xfff))
		else {
			continue;
		};
		// str wY, [sp, #k] right after ldrb wY, [x0, #off]
		for k in 1..at {
			if w[k] & 0xffc0_03e0 == 0xb900_03e0 && (w[k] >> 10) & 0xfff == slot {
				let y = rd(w[k]);
				if let Some(off) = (k.saturating_sub(4)..k)
					.rev()
					.find_map(|m| betterdiscord::arm64::decode_ldrb_uimm(w[m]).and_then(|(rt, base, off)| (rt == y && base == 0).then_some(off)))
				{
					return Some(off);
				}
			}
		}
	}
	None
}

/// Where a `Style` keeps `position`, off `<Style as Refineable>::refine`
/// (`code` read from `pc`): it copies the set fields of a refinement in their
/// declared order (display, visibility, overflow, the scroll flags,
/// scrollbar width, position, inset, ...), single-byte ones as `ldrb w,
/// [refinement, #r]`, `cmp w, #none`, a branch, and `strb w, [style, #s]`
/// (inline, or where the branch goes). `position` is the last single-byte
/// field before the lengths of `inset` (checked with `cmn w, #2`). The first
/// field must be `display` at `display` (else: not the code expected).
pub fn position_field(code: &[u8], pc: usize, display: usize) -> Option<usize> {
	use betterdiscord::arm64::{decode_cmp_w_imm, decode_cond19, decode_ldrb_uimm};
	let w: Vec<u32> = code.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
	let at = |a: usize| a.checked_sub(pc).map(|o| o / 4).and_then(|i| w.get(i).copied());
	// (`mov xd, xn` = `orr xd, xzr, xn`)
	let mov = |x: u32| (x & 0xffe0_ffe0 == 0xaa00_03e0).then(|| (x & 31, (x >> 16) & 31));
	let strb = |x: u32| (x & 0xffc0_0000 == 0x3900_0000).then(|| (x & 31, (x >> 5) & 31, ((x >> 10) & 0xfff) as usize));
	let (mut style, mut refinement) = (vec![0u32], vec![1u32]);
	let mut fields: Vec<usize> = vec![];
	let mut i = 0;
	while i < w.len().min(256) {
		let x = w[i];
		if let Some((d, n)) = mov(x) {
			if n == 0 {
				style.push(d);
			} else if n == 1 {
				refinement.push(d);
			}
		}
		// cmn wN, #2 (adds wzr, wN, #2): the inset lengths begin
		if x & 0xffc0_001f == 0x3100_001f && (x >> 10) & 0xfff == 2 {
			break;
		}
		if let Some((rt, rn, _)) = decode_ldrb_uimm(x)
			&& refinement.contains(&rn)
			&& let (Some(c), Some(b)) = (w.get(i + 1), w.get(i + 2))
			&& decode_cmp_w_imm(*c).is_some_and(|(r, _)| r == rt)
			&& let Some(t) = decode_cond19(*b, pc + (i + 2) * 4)
		{
			// inline: the store follows; else where the branch goes
			let s = w
				.get(i + 3)
				.and_then(|&y| strb(y))
				.filter(|&(r, b, _)| r == rt && style.contains(&b))
				.or_else(|| at(t).and_then(strb).filter(|&(r, b, _)| r == rt && style.contains(&b)));
			if let Some((_, _, off)) = s {
				fields.push(off);
			}
			i += 3;
			continue;
		}
		i += 1;
	}
	(fields.first() == Some(&display) && fields.len() >= 3).then(|| *fields.last().unwrap())
}

/// Where a `Style` keeps its lengths (each 8 bytes: a tag, Pixels 0, Rems
/// 1, Fraction 2, `Length::Auto` -1, and an f32).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayoutFields {
	pub size: [usize; 2],
	pub min: [usize; 2],
	pub max: [usize; 2],
	/// top, right, bottom, left
	pub margin: [usize; 4],
	pub padding: [usize; 4],
	/// column (width), row (height)
	pub gap: [usize; 2],
}

/// The lengths `<Style as Refineable>::refine` copies, in declared order:
/// each `ldr wT, [refinement, #r]`, `cmn wT, #k` (k 2: an `Option<Length>`,
/// k 1: an `Option<DefiniteLength>`), a branch, and `ldr x, [refinement,
/// #r]`, `str x, [style, #s]` (inline, or where the branch goes). Expected:
/// inset ×4, size ×2, min ×2, max ×2, margin ×4 (k 2), padding ×4, gap ×2
/// (k 1), each run 8 apart.
pub fn layout_fields(code: &[u8], pc: usize) -> Option<LayoutFields> {
	let w: Vec<u32> = code.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
	let ldr_w = |x: u32| (x & 0xffc0_0000 == 0xb940_0000).then(|| (x & 31, (x >> 5) & 31, (((x >> 10) & 0xfff) as usize) << 2));
	let cmn = |x: u32| (x & 0xffc0_001f == 0x3100_001f).then(|| ((x >> 5) & 31, (x >> 10) & 0xfff));
	let str_x = |x: u32| (x & 0xffc0_0000 == 0xf900_0000).then(|| (x & 31, (x >> 5) & 31, (((x >> 10) & 0xfff) as usize) << 3));
	let copy_at = |i: usize, r: usize| -> Option<usize> {
		let (rt, _, off) = betterdiscord::arm64::decode_ldr_x_uimm(*w.get(i)?)?;
		let (st, _, s) = str_x(*w.get(i + 1)?)?;
		(off == r && st == rt).then_some(s)
	};
	let mut found: Vec<(usize, u32)> = vec![];
	for i in 0..w.len().saturating_sub(4).min(1024) {
		let Some((rt, rn, r)) = ldr_w(w[i]) else { continue };
		let Some((cn, k)) = cmn(w[i + 1]) else { continue };
		if cn != rt || !(k == 1 || k == 2) || rn == 31 {
			continue;
		}
		let Some(t) = betterdiscord::arm64::decode_cond19(w[i + 2], pc + (i + 2) * 4) else {
			continue;
		};
		let s = copy_at(i + 3, r).or_else(|| t.checked_sub(pc).and_then(|o| copy_at(o / 4, r)));
		if let Some(s) = s
			&& !found.iter().any(|&(f, _)| f == s)
		{
			found.push((s, k));
		}
	}
	// (the first run of 14 Option<Length>s 8 apart, then 6 DefiniteLengths)
	let start = (0..found.len()).find(|&i| {
		found.len() >= i + 20
			&& (0..14).all(|j| found[i + j].1 == 2 && (j == 0 || j == 10 || found[i + j].0 == found[i + j - 1].0 + 8))
			&& (14..20).all(|j| found[i + j].1 == 1 && (j == 14 || j == 18 || found[i + j].0 == found[i + j - 1].0 + 8))
	})?;
	let f = |j: usize| found[start + j].0;
	Some(LayoutFields {
		size: [f(4), f(5)],
		min: [f(6), f(7)],
		max: [f(8), f(9)],
		margin: [f(10), f(11), f(12), f(13)],
		padding: [f(14), f(15), f(16), f(17)],
		gap: [f(18), f(19)],
	})
}

/// Where a `Style` keeps its flex settings: `align_items`, `align_self`,
/// `align_content`, `justify_content` (bytes: Taffy's variant, None 0xff),
/// `flex_direction` (Row 0, Column 1, RowReverse 2, ColumnReverse 3),
/// `flex_grow`, `flex_shrink` (f32).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlexFields {
	pub align: [usize; 4],
	pub direction: usize,
	pub grow: usize,
	pub shrink: usize,
}

/// Off `<Style as Refineable>::refine`: its single-byte copies (`ldrb w,
/// [refinement, #r]`, `cmp w, #0xff`, `b.eq`, `strb w, [style, #s]`) hold a
/// run of four at consecutive offsets (the alignments, in declared order);
/// `flex_direction` is the byte copied next; then come the two `Option<f32>`s
/// (`ldr w, [r]`, `cmp w, #1`, a branch, `ldr s, [r + 4]`, `str s, [style,
/// #s]`): grow, shrink.
pub fn flex_fields(code: &[u8], pc: usize) -> Option<FlexFields> {
	use betterdiscord::arm64::{decode_cmp_w_imm, decode_cond19, decode_ldrb_uimm};
	let w: Vec<u32> = code.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
	let strb = |x: u32| (x & 0xffc0_0000 == 0x3900_0000).then(|| (x & 31, ((x >> 10) & 0xfff) as usize));
	let ldr_w = |x: u32| (x & 0xffc0_0000 == 0xb940_0000).then(|| (x & 31, (x >> 5) & 31, (((x >> 10) & 0xfff) as usize) << 2));
	let ldr_s = |x: u32| (x & 0xffc0_0000 == 0xbd40_0000).then(|| (x & 31, (((x >> 10) & 0xfff) as usize) << 2));
	let str_s = |x: u32| (x & 0xffc0_0000 == 0xbd00_0000).then(|| (x & 31, (((x >> 10) & 0xfff) as usize) << 2));
	let n = w.len().saturating_sub(3).min(1024);
	let (mut bytes, mut floats) = (vec![], vec![]);
	for i in 0..n {
		if let Some((rt, rn, _)) = decode_ldrb_uimm(w[i])
			&& rn != 31
			&& decode_cmp_w_imm(w[i + 1]) == Some((rt, 0xff))
			&& decode_cond19(w[i + 2], pc + (i + 2) * 4).is_some()
			&& let Some((st, s)) = w.get(i + 3).and_then(|&x| strb(x))
			&& st == rt
		{
			bytes.push((i, s));
		}
		if let Some((rt, rn, r)) = ldr_w(w[i])
			&& rn != 31
			&& decode_cmp_w_imm(w[i + 1]) == Some((rt, 1))
			&& let Some(t) = decode_cond19(w[i + 2], pc + (i + 2) * 4)
		{
			let copy = |k: usize| -> Option<usize> {
				let (lt, off) = ldr_s(*w.get(k)?)?;
				let (st, s) = str_s(*w.get(k + 1)?)?;
				(off == r + 4 && lt == st).then_some(s)
			};
			if let Some(s) = copy(i + 3).or_else(|| t.checked_sub(pc).and_then(|o| copy(o / 4))) {
				floats.push((i, s));
			}
		}
	}
	let run = (0..bytes.len().saturating_sub(3)).find(|&k| (1..4).all(|j| bytes[k + j].1 == bytes[k].1 + j))?;
	let end = bytes[run + 3].0;
	let align = [bytes[run].1, bytes[run + 1].1, bytes[run + 2].1, bytes[run + 3].1];
	let &(di, direction) = bytes.iter().find(|&&(i, s)| i > end && !align.contains(&s))?;
	let mut after = floats.iter().filter(|&&(i, _)| i > di);
	let (&(_, grow), &(_, shrink)) = (after.next()?, after.next()?);
	Some(FlexFields {
		align,
		direction,
		grow,
		shrink,
	})
}

fn content_mask_fields(f: usize) -> Option<(usize, usize)> {
	let mut code = [0u8; 12];
	if !hook::safe_read(f, &mut code) {
		return None;
	}
	let w: Vec<u32> = code.chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
	let (_, rn1, len) = betterdiscord::arm64::decode_ldr_x_uimm(w[0])?;
	let (_, rn2, ptr) = betterdiscord::arm64::decode_ldr_x_uimm(w[2])?;
	(rn1 == 0 && rn2 == 0 && ptr + 8 == len).then_some((len, ptr))
}

fn invalidator_of_refresh(f: usize) -> Option<(usize, usize)> {
	let mut code = [0u8; 96];
	if !hook::safe_read(f, &mut code) {
		return None;
	}
	let w: Vec<u32> = code.chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
	let (_, rn, field) = betterdiscord::arm64::decode_ldr_x_uimm(w[0])?;
	if rn != 0 {
		return None;
	}
	let target = w
		.iter()
		.enumerate()
		.find_map(|(i, &insn)| match betterdiscord::arm64::decode_b(insn, f + i * 4) {
			Some((false, t)) => Some(t),
			_ => None,
		})?;
	Some((field, target))
}

fn refreshing_flag_offset(f: usize) -> Option<usize> {
	let mut code = [0u8; 64];
	if !hook::safe_read(f, &mut code) {
		return None;
	}
	let w: Vec<u32> = code.chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
	w.iter().enumerate().find_map(|(i, &insn)| {
		// strb wt, [x0, xm] (register offset, no shift)
		if insn & 0xffe0_fc00 != 0x3820_6800 || (insn >> 5) & 0x1f != 0 {
			return None;
		}
		let rm = (insn >> 16) & 0x1f;
		// the movz that set xm, before it
		w[..i]
			.iter()
			.rev()
			.find_map(|&m| (m & 0xff80_001f == 0x5280_0000 | rm).then(|| ((m >> 5) & 0xffff) as usize))
	})
}
static LAST_REFRESH: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// A full frame was asked for: the next `Window::draw` starts with
/// `Window::refresh` on that window. (Only there is the pointer valid: GPUI
/// moves a window out of its storage to draw it, so `draw`'s `self` is gone
/// afterwards.)
static REFRESH_WANTED: AtomicBool = AtomicBool::new(false);

/// Ask for one complete frame (at most every 3 s), so the tree is rebuilt
/// from a frame with no cached views.
pub fn request_full_frame() {
	if REFRESH.get().is_none() {
		return;
	}
	let Ok(mut last) = LAST_REFRESH.lock() else { return };
	if last.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(3)) {
		return;
	}
	*last = Some(std::time::Instant::now());
	if let Ok(mut ws) = WINDOWS.lock() {
		ws.iter_mut().for_each(|(_, w)| w.expect_full = true);
	}
	REFRESH_WANTED.store(true, Ordering::Relaxed);
}

/// Ask for a full frame soon (at most once a second), from anywhere (queued
/// on the main thread: callers may hold tracker locks).
#[allow(dead_code)]
fn repair_soon() {
	static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
	if let Ok(mut l) = LAST.try_lock() {
		if l.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(1)) {
			return;
		}
		*l = Some(std::time::Instant::now());
	}
	nudge_redraw();
}

/// Make Phoenix draw now, with a full frame (a change of CSS): marks each
/// window dirty through its invalidator handle (`set_dirty`, as `refresh`
/// does) so GPUI draws on its next display tick, where the full-frame
/// request runs.
///
/// Everything runs queued on the main thread, after whatever it is doing now
/// (safe to call mid-frame, with tracker locks held).
pub fn nudge_redraw() {
	betterdiscord::apple::objc::later_on_main(|| {
		if let Ok(mut last) = LAST_REFRESH.lock() {
			*last = None;
		}
		request_full_frame();
		let Some(&(field, set_dirty)) = INVALIDATOR.get() else {
			status("gpui.redraw", false, "invalidator not found in Window::refresh");
			return;
		};
		let handles: Vec<usize> = HANDLES.lock().map(|v| v.clone()).unwrap_or_default();
		// not while drawing (the invalidator is borrowed then)
		if BUILD.with(|b| b.try_borrow().map(|v| !v.is_empty()).unwrap_or(true)) {
			status("gpui.redraw", true, "skipped: inside a draw");
			return;
		}
		let f: extern "C" fn(*const usize, bool) = unsafe { std::mem::transmute(set_dirty) };
		let free = |h: usize| {
			// `RefCell` borrow flag: only when nobody holds it
			let mut flag = [0u8; 8];
			hook::safe_read(h + 0x10, &mut flag) && u64::from_le_bytes(flag) == 0
		};
		let (mut done, mut busy) = (0, 0);
		for &h in &handles {
			if !free(h) {
				busy += 1;
				continue;
			}
			let byte = |a: usize| {
				let mut b = [0u8; 8];
				hook::safe_read(a, &mut b).then(|| u64::from_le_bytes(b))
			};
			let before = byte(h + 0x71).map(|b| b & 0xff);
			f(&h, true);
			let after = byte(h + 0x71).map(|b| b & 0xff);
			let cb = byte(h + 0x38);
			done += 1;
			let detail = format!("dirty {before:?} -> {after:?}, wake callback {:?}", cb.map(|c| c != 0));
			status("gpui.redraw.inner", true, detail.clone());
			std::thread::spawn(move || {
				std::thread::sleep(std::time::Duration::from_millis(1000));
				let later = byte(h + 0x71).map(|b| b & 0xff);
				status("gpui.redraw.inner", true, format!("{detail}; 1 s later {later:?}"));
			});
		}
		status(
			"gpui.redraw",
			true,
			format!(
				"invalidator at +{field:#x}, set_dirty {set_dirty:#x}; {} windows, marked {done}, busy {busy}; occlusion {:?}",
				handles.len(),
				occlusion()
			),
		);
	});
}

/// Each app window's `occlusionState` (bit 2: visible on screen).
fn occlusion() -> Vec<usize> {
	use betterdiscord::apple::objc::{self, Id};
	use betterdiscord::msg;
	unsafe {
		let app: Id = msg!(objc::class("NSApplication"), "sharedApplication"; -> Id);
		let arr: Id = msg!(app, "windows"; -> Id);
		let n: usize = msg!(arr, "count"; -> usize);
		(0..n)
			.map(|i| msg!(msg!(arr, "objectAtIndex:", i => usize; -> Id), "occlusionState"; -> usize))
			.collect()
	}
}

/// Diagnostics: what the picker would pick at (`x`, `y`) in each window.
pub fn hit_json(x: f32, y: f32) -> serde_json::Value {
	let wins: Vec<usize> = WINDOWS.lock().map(|ws| ws.iter().map(|(w, _)| *w).collect()).unwrap_or_default();
	let mut ns: Vec<usize> = wins.into_iter().filter_map(super::gpui::ns_window_for).collect();
	ns.dedup();
	serde_json::Value::Array(
		ns.into_iter()
			.filter_map(|n| hit(n, x, y))
			.map(|l| serde_json::json!({ "label": l.label, "bounds": l.bounds, "depth": l.path.len() }))
			.collect(),
	)
}

/// Protocol form of every window's tree.
pub fn wire() -> Vec<devtools_protocol::GpuiWindow> {
	fn node(n: &bd_css::live::Node) -> devtools_protocol::GpuiNode {
		devtools_protocol::GpuiNode {
			key: n.key,
			tag: n.identity.kind.tag().into(),
			id: n.identity.id_path.iter().map(Into::into).collect(),
			groups: n.identity.groups.clone(),
			views: n.identity.views.clone(),
			components: n.identity.components.clone(),
			elements: n.identity.elements.clone(),
			text: n.text.clone(),
			bounds: n.bounds,
			reused: n.reused,
			children: n.children.iter().map(node).collect(),
		}
	}
	let mut out: Vec<(usize, devtools_protocol::GpuiWindow)> = with_trees(|ts| {
		ts.iter()
			.map(|(w, ordinal, t, us, dropped)| {
				let s = t.stats;
				let gw = devtools_protocol::GpuiWindow {
					ns_window: None,
					title: None,
					ordinal: *ordinal,
					frame: s.frames,
					elements: t.len(),
					build_us: *us,
					stats: format!(
						"full {} · partial {} (patched {}, attached {}, contained {}, unmatched {}, items lost {}) · moved {} · groups on persisted {}, dropped {}",
						s.full, s.partial, s.patched, s.attached, s.contained, s.unmatched, s.under_lost, s.moved, s.grouped, dropped
					) + &format!(" · lost: {}", t.lost.join(" ; ")),
					root: node(t.root()),
				};
				(*w, gw)
			})
			.collect()
	});
	// outside the lock: asks the main thread
	for (w, gw) in &mut out {
		gw.ns_window = super::gpui::ns_window_for(*w).map(|x| x as u64);
		gw.title = gw
			.ns_window
			.and_then(|ns| super::gpui::window_title(ns as usize))
			.filter(|t| !t.trim().is_empty());
	}
	out.into_iter().map(|(_, g)| g).collect()
}

/// Every bounded element of the GPUI windows drawn into `ns_window`:
/// (bounds, depth, match). For tying AccessKit nodes to GPUI elements.
pub fn flat_for_ns_window(ns_window: usize) -> Vec<([f32; 4], usize, devtools_protocol::GpuiMatch)> {
	let gpui_windows: Vec<usize> = WINDOWS.lock().map(|ws| ws.iter().map(|(w, _)| *w).collect()).unwrap_or_default();
	let mine: Vec<usize> = gpui_windows
		.into_iter()
		.filter(|&w| super::gpui::ns_window_for(w) == Some(ns_window))
		.collect();
	fn walk(n: &bd_css::live::Node, depth: usize, out: &mut Vec<([f32; 4], usize, devtools_protocol::GpuiMatch)>) {
		if let Some(b) = n.bounds.filter(|b| b[2] > 0.0 && b[3] > 0.0) {
			let i = &n.identity;
			out.push((
				b,
				depth,
				devtools_protocol::GpuiMatch {
					key: n.key,
					tag: i.kind.tag().into(),
					id: i.id_path.iter().map(Into::into).collect(),
					groups: i.groups.clone(),
					views: i.views.clone(),
					components: i.components.clone(),
					elements: i.elements.clone(),
				},
			));
		}
		n.children.iter().for_each(|c| walk(c, depth + 1, out));
	}
	let mut out = vec![];
	with_trees(|ts| {
		for (w, _, t, _, _) in ts {
			if mine.contains(w) {
				walk(t.root(), 0, &mut out);
			}
		}
	});
	out
}

#[cfg(test)]
mod display_field_tests {
	fn bytes(w: &[u32]) -> Vec<u8> {
		w.iter().flat_map(|x| x.to_le_bytes()).collect()
	}
	const NOP: u32 = 0xd503_201f;

	/// as in Phoenix 2233's `Style::to_taffy`
	#[test]
	fn reads_display_off_the_taffy_table() {
		let code = [
			0x3949_bc08, // ldrb w8, [x0, #0x26f]
			0xb900_83e8, // str w8, [sp, #0x80]
			NOP,
			NOP,
			0xb940_83ec, // ldr w12, [sp, #0x80]
			0x531d_718c, // lsl w12, w12, #3
			0x5280_400d, // mov w13, #0x200
			0x72a0_806d, // movk w13, #0x403, lsl #16
			NOP,
			0x1acc_25ac, // lsr w12, w13, w12
		];
		assert_eq!(super::display_field(&bytes(&code)), Some(0x26f));
	}

	/// as in Phoenix 2233's `<Style as Refineable>::refine`
	#[test]
	fn reads_position_off_refine() {
		let main: [u32; 46] = [
			0xd101_83ff,
			0xa902_5ff8,
			0xa903_57f6,
			0xa904_4ff4,
			0xa905_7bfd,
			0x9101_43fd,
			0xaa01_03f4,
			0xaa00_03f3,
			0x3949_dc28,
			0x7103_fd1f,
			0x5400_0040,
			0x3909_be68,
			0x3949_ca88,
			0x7100_091f,
			0x5400_0040,
			0x3909_aa68,
			0x3949_c288,
			0x7103_fd1f,
			0x5400_0040,
			0x3909_a268,
			0x3949_c688,
			0x7103_fd1f,
			0x5400_0040,
			0x3909_a668,
			0xb941_0a88,
			0x7100_091f,
			0x5400_17c1,
			0x3949_ce88,
			0x7100_091f,
			0x5400_1821,
			0x3949_d288,
			0x7100_091f,
			0x5400_1841,
			0x3949_d688,
			0x7100_091f,
			0x5400_1861,
			0xb941_ca88,
			0x3100_091f,
			0x5400_1881,
			0xb941_d288,
			0x3100_091f,
			0x5400_18c1,
			0xb941_da88,
			0x3100_091f,
			0x5400_1901,
			0xb941_e288,
		];
		let base = 0x1_0821_f620usize;
		let mut code = vec![NOP; (0x1_0821_f9c8 - base) / 4];
		code[..main.len()].copy_from_slice(&main);
		// the out-of-line stores (at 0x...f998, f9a8, f9b8)
		for (a, x) in [
			(0x1_0821_f998usize, 0x3909_ae68u32),
			(0x1_0821_f9a8, 0x3909_b268),
			(0x1_0821_f9b8, 0x3909_b668),
		] {
			code[(a - base) / 4] = x;
		}
		assert_eq!(super::position_field(&bytes(&code), base, 0x26f), Some(0x26d));
		// (another display: not the code expected)
		assert_eq!(super::position_field(&bytes(&code), base, 0x270), None);
	}

	/// `refine`'s length copies (inline form): `ldr w8, [x20, #r]`, `cmn w8,
	/// #k`, `b.eq` past the copy, `ldr x8, [x20, #r]`, `str x8, [x19, #s]`
	fn length_copy(r: usize, k: u32, s: usize) -> [u32; 5] {
		[
			0xb940_0000 | (((r / 4) as u32) << 10) | (20 << 5) | 8,
			0x3100_001f | (k << 10) | (8 << 5),
			0x5400_0000 | (3 << 5),
			0xf940_0000 | (((r / 8) as u32) << 10) | (20 << 5) | 8,
			0xf900_0000 | (((s / 8) as u32) << 10) | (19 << 5) | 8,
		]
	}

	/// as in Phoenix 2233's `<Style as Refineable>::refine`
	#[test]
	fn reads_lengths_off_refine() {
		let mut code: Vec<u32> = vec![NOP; 4];
		let fields: Vec<(u32, usize)> = (0..14)
			.map(|j| (2, 0x1b8 + j * 8))
			.chain((0..4).map(|j| (1, 0x140 + j * 8)))
			.chain((0..2).map(|j| (1, 0x160 + j * 8)))
			.collect();
		for (n, &(k, s)) in fields.iter().enumerate() {
			code.extend(length_copy(0x100 + n * 8, k, s));
			if n == 13 {
				// (other fields between margin and padding)
				code.extend([NOP; 3]);
			}
		}
		let f = super::layout_fields(&bytes(&code), 0x1_0000_0000).expect("recognised");
		assert_eq!(f.size, [0x1d8, 0x1e0]);
		assert_eq!(f.min, [0x1e8, 0x1f0]);
		assert_eq!(f.max, [0x1f8, 0x200]);
		assert_eq!(f.margin, [0x208, 0x210, 0x218, 0x220]);
		assert_eq!(f.padding, [0x140, 0x148, 0x150, 0x158]);
		assert_eq!(f.gap, [0x160, 0x168]);
		// (a field missing: not the code expected)
		let short: Vec<u32> = code[..code.len() - 5].to_vec();
		assert_eq!(super::layout_fields(&bytes(&short), 0x1_0000_0000), None);
	}

	/// `refine`'s byte copy: `ldrb w8, [x20, #r]`, `cmp w8, #0xff`, `b.eq`
	/// past it, `strb w8, [x19, #s]`
	fn byte_copy(r: u32, s: u32) -> [u32; 4] {
		[
			0x3940_0000 | (r << 10) | (20 << 5) | 8,
			0x7103_fd1f,
			0x5400_0040,
			0x3900_0000 | (s << 10) | (19 << 5) | 8,
		]
	}

	/// its `Option<f32>` copy: `ldr w8, [x20, #r]`, `cmp w8, #1`, `b.ne` past
	/// it, `ldr s0, [x20, #r + 4]`, `str s0, [x19, #s]`
	fn float_copy(r: u32, s: u32) -> [u32; 5] {
		[
			0xb940_0000 | ((r / 4) << 10) | (20 << 5) | 8,
			0x7100_051f,
			0x5400_0061,
			0xbd40_0000 | (((r + 4) / 4) << 10) | (20 << 5),
			0xbd00_0000 | ((s / 4) << 10) | (19 << 5),
		]
	}

	#[test]
	fn reads_flex_settings_off_refine() {
		let mut code: Vec<u32> = vec![NOP; 2];
		code.extend(byte_copy(0x277, 0x26f));
		for k in 0..4 {
			code.extend(byte_copy(0x279 + k, 0x271 + k));
		}
		code.extend([NOP; 4]);
		code.extend(byte_copy(0x276, 0x270));
		code.extend(float_copy(0xf0, 0x260));
		code.extend(float_copy(0xf8, 0x264));
		let f = super::flex_fields(&bytes(&code), 0x1_0000_0000).expect("recognised");
		assert_eq!(f.align, [0x271, 0x272, 0x273, 0x274]);
		assert_eq!(f.direction, 0x270);
		assert_eq!((f.grow, f.shrink), (0x260, 0x264));
	}

	/// as in Phoenix 2233's `Window::text_style`
	#[test]
	fn reads_the_text_style_stack() {
		let code = [NOP, 0xf952_f688, 0xb400_0148, 0xf952_f294, 0x5280_1a09, NOP];
		let st = super::text_stack_fields(&bytes(&code)).expect("recognised");
		assert_eq!((st.ptr, st.len, st.size), (0x25e0, 0x25e8, 0xd0));
	}

	/// as in Phoenix 2233's `<TextStyle as Refineable>::refine`
	#[test]
	fn reads_font_fields_off_text_refine() {
		let code = [
			0xaa00_03e0 | 20, // mov x0, x20
			0x3846_0c08,      // ldrb w8, [x0, #0x60]!
			0x7103_fd1f,      // cmp w8, #0xff
			0x5400_0040,      // b.eq
			NOP,
			0xb940_3a88, // ldr w8, [x20, #0x38]
			0x7100_091f, // cmp w8, #2
			0x5400_0080, // b.eq
			0xbd40_3e80, // ldr s0, [x20, #0x3c]
			0xb900_3268,
			0xbd00_3660,
			0xb940_5a88, // ldr w8, [x20, #0x58]
			0x3100_051f, // cmn w8, #1
			0x5400_0060,
			0xf940_2e88,
			0xf900_1e68,
			0xb940_3288, // ldr w8, [x20, #0x30]
			0x7100_051f, // cmp w8, #1
			0x5400_0061, // b.ne
			0xbd40_3680, // ldr s0, [x20, #0x34]
			0xbd00_c260,
			NOP,
		];
		let f = super::text_fields(&bytes(&code), 0x1_0000_0000).expect("recognised");
		assert_eq!((f.size, f.weight, f.family), (0x38, 0x30, Some(0x60)));
	}

	#[test]
	fn no_table_no_offset() {
		let code = [0x3949_bc08, 0xb900_83e8, 0xb940_83ec, 0x531d_718c, NOP, 0x1acc_25ac];
		assert_eq!(super::display_field(&bytes(&code)), None);
	}
}
