//! Themes on Phoenix for iOS.
//!
//! Phoenix's iOS client draws with UIKit: its Swift host (`LibdiscordHost`)
//! turns gpui-native's element tree into views (`FlexBox`/`StackBox` for
//! divs, `TextBox` a `UILabel`, `ImageBox` a `UIImageView`, …) and puts each
//! element's `.id()` in the view's `accessibilityIdentifier`. So the style
//! tree is the tree of host views, with the same ids desktop has, and a
//! style goes on as the view's own properties, or as layers of BD's own on
//! top (per-side borders, `::before`/`::after`). Everything is found by
//! Objective-C name: nothing depends on addresses in Phoenix.
//!
//! The sheets: `custom.css` and the themes switched on in `themes/`, in
//! `Documents/BetterDiscord` (`BD_DIR` overrides it).
//!
//! When styles go on (main thread):
//! - before a frame is shown, when something changed: a view was laid out
//!   that BD hasn't seen, or a finger went down or up (a run-loop observer
//!   just ahead of Core Animation's commit), so new views are styled in the
//!   frame they first show in
//! - Phoenix's own writes of a styled property are swapped for the sheet's
//!   as they happen (background colours, new text in a label: see `hooks`)
//! - every second, everything again from scratch (what a view's signature
//!   doesn't cover: `:has()` deeper than its children, later siblings)

mod apply;
mod collapse;
mod hooks;
pub(crate) mod inspect;
mod look;
mod reflow;
mod text;
mod tree;

use bd_css::selector::PseudoElement;
use bd_css::{ComputedStyle, MediaContext, Origin, Platform, StyleEngine};
use betterdiscord::apple::objc::{self, Id};
use betterdiscord::msg;
use look::{Look, TextLook};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// Swift class names of the host's views start with this.
pub(crate) const HOST: &str = "_TtC14LibdiscordHost";

/// A view BD styled: its look, and Phoenix's values from before.
#[derive(Default)]
pub(crate) struct Styled {
	pub look: Look,
	pub orig: apply::Orig,
	pub kind: tree::Kind,
}

/// Last pass's style of a view, reused while its signature and the sheets
/// stay the same.
struct Cached {
	sig: u64,
	generation: u64,
	style: Rc<ComputedStyle>,
	/// its text properties' raw values, and those a rule set
	text_raw: TextLook,
	text_set: TextLook,
	look: Look,
}

thread_local! {
	/// Styled views (main thread), by address
	pub(crate) static STYLED: RefCell<HashMap<usize, Styled>> = RefCell::new(HashMap::new());
	/// BD itself is writing (not Phoenix): what's set isn't Phoenix's own
	pub(crate) static AT_WRITE: Cell<bool> = const { Cell::new(false) };
	/// Every host view's style from the last pass, by address
	static CACHE: RefCell<HashMap<usize, Cached>> = RefCell::new(HashMap::new());
	/// The media the cache was worked out for (width, height, scale)
	static MEDIA: Cell<(f64, f64, f64)> = const { Cell::new((0.0, 0.0, 0.0)) };
}

static ENGINE: Mutex<Option<StyleEngine>> = Mutex::new(None);
/// Bumped when the sheets change (cached styles are stale)
static GENERATION: AtomicU64 = AtomicU64::new(1);
/// (file, modified) of every sheet styles came from
static SOURCES: Mutex<Vec<(PathBuf, Option<SystemTime>)>> = Mutex::new(Vec::new());
static HAS_SHEET: AtomicBool = AtomicBool::new(false);
/// A pass is wanted before the next frame
static DIRTY: AtomicBool = AtomicBool::new(false);
/// A newer copy of BD styles now (while developing): this one does nothing
static STOPPED: AtomicBool = AtomicBool::new(false);
static FULL_QUEUED: AtomicBool = AtomicBool::new(false);
/// A pass since the last full one found new or changed views
static CHANGED: AtomicBool = AtomicBool::new(false);

/// `Documents/BetterDiscord` (or `BD_DIR`).
pub fn bd_dir() -> Option<PathBuf> {
	std::env::var_os("BD_DIR")
		.map(PathBuf::from)
		.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join("Documents/BetterDiscord")))
}

fn has_sheet() -> bool {
	HAS_SHEET.load(Ordering::Acquire) && !STOPPED.load(Ordering::Acquire)
}

/// Style before the next frame (waking the main thread if it's idle).
fn dirty() {
	if !DIRTY.swap(true, Ordering::AcqRel) {
		unsafe { CFRunLoopWakeUp(CFRunLoopGetMain()) };
	}
}

fn uicolor(c: [f32; 4]) -> Id {
	unsafe {
		msg!(objc::class("UIColor"), "colorWithRed:green:blue:alpha:",
			c[0] as f64 => f64, c[1] as f64 => f64, c[2] as f64 => f64, c[3] as f64 => f64; -> Id)
	}
}

/// BD hid this view (it stays in the style tree, so its rule keeps matching).
fn is_styled_hidden(v: Id) -> bool {
	STYLED.with(|m| {
		m.try_borrow()
			.ok()
			.and_then(|m| m.get(&(v as usize)).map(|s| s.look.hidden))
			.unwrap_or(false)
	})
}

/// Start: hooks once Phoenix's host is loaded, then styles as described
/// above.
pub fn start() {
	if let Some(d) = bd_dir() {
		let _ = std::fs::create_dir_all(d.join("themes"));
	}
	std::thread::Builder::new()
		.name("bd-theme".into())
		.spawn(|| {
			// (Phoenix's framework is loaded after launch, and only when the
			// app runs Phoenix)
			while objc::class(&format!("{HOST}7BoxView")).is_null() {
				std::thread::sleep(Duration::from_millis(200));
			}
			// (a newer copy of BD loaded into the same process, while
			// developing: the newest one styles, older ones stop)
			static MINE: u8 = 0;
			let me = format!("{:p}", &MINE);
			// SAFETY: a string variable only BD reads
			unsafe { std::env::set_var("BD_THEME_OWNER", &me) };
			// (an older copy notices within a second and puts Phoenix's look
			// back first: what this one finds is then Phoenix's own)
			std::thread::sleep(Duration::from_millis(1500));
			reload_if_changed();
			objc::on_main(|| unsafe {
				hooks::install();
				collapse::install();
				reflow::install();
				observe_run_loop();
			});
			tracing::info!(target: "bd::theme", dir = ?bd_dir(), "theming Phoenix's views");
			let mut ticks = 0u64;
			loop {
				if std::env::var("BD_THEME_OWNER").ok().as_deref() != Some(me.as_str()) {
					STOPPED.store(true, Ordering::Release);
					objc::on_main(|| unsafe { restore_all() });
					tracing::info!(target: "bd::theme", "a newer BD styles now; stopping");
					return;
				}
				reload_if_changed();
				// (a full pass only when the views changed since the last
				// one, else every 10 s)
				ticks += 1;
				let due = CHANGED.swap(false, Ordering::AcqRel) || ticks % 10 == 0;
				if due && !FULL_QUEUED.swap(true, Ordering::AcqRel) {
					objc::later_on_main(|| {
						FULL_QUEUED.store(false, Ordering::Release);
						if !STOPPED.load(Ordering::Acquire) {
							unsafe { pass(true) };
						}
					});
				}
				std::thread::sleep(Duration::from_secs(1));
			}
		})
		.ok();
}

// ------------------------------------------------------------------ run loop

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
	fn CFRunLoopGetMain() -> *mut c_void;
	fn CFRunLoopObserverCreate(
		alloc: *const c_void,
		activities: usize,
		repeats: bool,
		order: isize,
		callout: extern "C" fn(*mut c_void, usize, *mut c_void),
		ctx: *const c_void,
	) -> *mut c_void;
	fn CFRunLoopAddObserver(rl: *mut c_void, obs: *mut c_void, mode: *const c_void);
	fn CFRunLoopWakeUp(rl: *mut c_void);
	static kCFRunLoopCommonModes: *const c_void;
}

/// Run a pass, if one is wanted, each time the main run loop is about to
/// sleep: just before Core Animation commits the frame (its observer is at
/// order 2000000), so what a pass changes shows in the same frame.
unsafe fn observe_run_loop() {
	extern "C" fn before_commit(_: *mut c_void, _: usize, _: *mut c_void) {
		if STOPPED.load(Ordering::Acquire) {
			return;
		}
		if DIRTY.swap(false, Ordering::AcqRel) {
			unsafe { pass(false) };
		}
		// (Phoenix may have moved a view without laying it out: what BD
		// draws beside it follows)
		if apply::has_outsets() {
			unsafe { apply::follow_all() };
		}
	}
	// (kCFRunLoopBeforeWaiting | kCFRunLoopExit)
	unsafe {
		let o = CFRunLoopObserverCreate(std::ptr::null(), (1 << 5) | (1 << 7), true, 1_999_000, before_commit, std::ptr::null());
		CFRunLoopAddObserver(CFRunLoopGetMain(), o, kCFRunLoopCommonModes);
	}
}

// ------------------------------------------------------------------ sheets

fn sheet_files() -> Vec<(Origin, String, PathBuf)> {
	let Some(dir) = bd_dir() else { return vec![] };
	let mut v: Vec<(Origin, String, PathBuf)> = betterdiscord::themes::scan(&dir.join("themes"))
		.into_iter()
		.filter(|t| t.enabled)
		.map(|t| {
			let p = dir.join("themes").join(&t.file);
			(Origin::Theme, t.file, p)
		})
		.collect();
	v.push((Origin::Custom, "custom.css".into(), dir.join("custom.css")));
	v
}

/// Each sheet's errors from its last load (by file name)
static ERRORS: Mutex<Vec<(String, Vec<String>)>> = Mutex::new(Vec::new());

/// The errors of a sheet (`custom.css` or a theme's file).
pub fn sheet_errors(name: &str) -> Vec<String> {
	ERRORS
		.lock()
		.ok()
		.and_then(|e| e.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone()))
		.unwrap_or_default()
}

/// Load the sheets again now (a theme switched on or off).
pub fn reload_now() {
	if let Ok(mut s) = SOURCES.lock() {
		s.clear();
	}
	reload_if_changed();
}

/// The inspector's live edit: saved as `custom.css` and styled with now.
/// Returns the sheet's errors.
pub fn set_custom(css: &str) -> Vec<String> {
	let Some(dir) = bd_dir() else {
		return vec!["no BetterDiscord folder".into()];
	};
	let p = dir.join("custom.css");
	if std::fs::read_to_string(&p).ok().as_deref() != Some(css) {
		let _ = std::fs::write(&p, css);
	}
	reload_now();
	sheet_errors("custom.css")
}

fn reload_if_changed() {
	let files = sheet_files();
	let stamps: Vec<(PathBuf, Option<SystemTime>)> = files
		.iter()
		.map(|(_, _, p)| (p.clone(), std::fs::metadata(p).and_then(|m| m.modified()).ok()))
		.collect();
	{
		let Ok(mut s) = SOURCES.lock() else { return };
		if *s == stamps {
			return;
		}
		*s = stamps;
	}
	let mut e = StyleEngine::new();
	let mut any = false;
	let mut errors = vec![];
	for (origin, name, p) in &files {
		let Ok(css) = std::fs::read_to_string(p) else { continue };
		if css.trim().is_empty() {
			errors.push((name.clone(), vec![]));
			continue;
		}
		any = true;
		let (_, errs) = e.add_sheet(*origin, name, &css);
		for er in &errs {
			tracing::warn!(target: "bd::theme", sheet = %name, "{}:{}: {}", er.line, er.column, er.message);
		}
		errors.push((
			name.clone(),
			errs.iter().map(|er| format!("{}:{}: {}", er.line, er.column, er.message)).collect(),
		));
	}
	if let Ok(mut g) = ERRORS.lock() {
		*g = errors;
	}
	tracing::info!(target: "bd::theme", sheets = files.len(), any, "stylesheets loaded");
	if let Ok(mut g) = ENGINE.lock() {
		*g = any.then_some(e);
	}
	GENERATION.fetch_add(1, Ordering::AcqRel);
	HAS_SHEET.store(any, Ordering::Release);
	dirty();
}

// ------------------------------------------------------------------ the pass

/// Style every host view (main thread). `full`: work every style out again
/// (else a view whose signature hasn't changed keeps last pass's).
unsafe fn pass(full: bool) {
	let t0 = Instant::now();
	let Ok(mut g) = ENGINE.lock() else { return };
	let Some(e) = g.as_mut() else {
		drop(g);
		if STYLED.with(|m| !m.borrow().is_empty()) {
			unsafe { restore_all() };
		}
		CACHE.with(|c| c.borrow_mut().clear());
		return;
	};
	let b = unsafe { tree::build() };
	let t_build = t0.elapsed();
	let mut t_pseudo = Duration::ZERO;
	let media = MediaContext {
		platform: Platform::Ios,
		coarse_pointer: true,
		can_hover: false,
		width: b.size.0 as f32,
		height: b.size.1 as f32,
		resolution: b.scale as f32,
		..Default::default()
	};
	let m = (b.size.0, b.size.1, b.scale);
	let mut full = full;
	if MEDIA.with(|c| c.replace(m)) != m {
		e.set_media(media.clone());
		full = true;
	}
	let e: &StyleEngine = e;
	let generation = GENERATION.load(Ordering::Acquire);
	let pseudo = e.has_pseudo_rules();
	let n = b.nodes.len();
	let mut styles: Vec<Rc<ComputedStyle>> = Vec::with_capacity(n);
	let mut raws: Vec<TextLook> = Vec::with_capacity(n);
	let mut sets: Vec<TextLook> = Vec::with_capacity(n);
	let mut looks: Vec<Look> = Vec::with_capacity(n);
	let mut computed = 0usize;
	CACHE.with(|c| {
		let mut cache = c.borrow_mut();
		for i in 0..n {
			let key = b.nodes[i].key;
			let sig = b.sigs[i];
			if !full
				&& let Some(c) = cache.get(&key)
				&& c.sig == sig
				&& c.generation == generation
			{
				styles.push(c.style.clone());
				raws.push(c.text_raw.clone());
				sets.push(c.text_set.clone());
				looks.push(c.look.clone());
				continue;
			}
			computed += 1;
			let pi = b.tree.nodes[i].parent();
			let parent = pi.map(|p| &*styles[p]);
			let s = e.compute_in(b.tree.node(i), parent, &media);
			let ctx = e.length_ctx(&s);
			let raw = look::text_values(&s, &ctx);
			let set = look::text_set(&raw, pi.map(|p| &raws[p]), pi.map(|p| &sets[p]));
			let kind = b.nodes[i].kind;
			let text = if matches!(kind, tree::Kind::Text | tree::Kind::Input) {
				set.clone()
			} else {
				TextLook::default()
			};
			let mut look = look::box_look(&s, &ctx, text);
			if pseudo {
				let tp = Instant::now();
				for (pe, after) in [(PseudoElement::Before, false), (PseudoElement::After, true)] {
					if let Some(ps) = e.compute_pseudo_in(b.tree.node(i), pe, &s, &media)
						&& let Some(g) = look::generated(e, &ps, after)
					{
						look.generated.push(g);
					}
				}
				t_pseudo += tp.elapsed();
			}
			let s = Rc::new(s);
			cache.insert(
				key,
				Cached {
					sig,
					generation,
					style: s.clone(),
					text_raw: raw.clone(),
					text_set: set.clone(),
					look: look.clone(),
				},
			);
			styles.push(s);
			raws.push(raw);
			sets.push(set);
			looks.push(look);
		}
	});
	drop(g);
	let t_compute = t0.elapsed();
	if !full && computed > 0 {
		CHANGED.store(true, Ordering::Release);
	}
	let mut seen = HashSet::with_capacity(n);
	let mut lists: Vec<collapse::Seen> = vec![];
	let mut hidden: Vec<Id> = vec![];
	for (node, look) in b.nodes.iter().zip(&looks) {
		seen.insert(node.key);
		if let Some((cv, row, on_screen)) = node.row {
			// (one entry per list: a list inside another's row comes between
			// that one's rows)
			match lists.iter_mut().find(|l| l.cv == cv) {
				Some(l) => l.rows.push((row, on_screen, look.hidden)),
				None => lists.push(collapse::Seen {
					cv,
					rows: vec![(row, on_screen, look.hidden)],
				}),
			}
		}
		if look.hidden && !node.view.is_null() {
			hidden.push(node.view);
		}
		// (a placeholder has no view to style)
		if !node.view.is_null() {
			unsafe { apply::apply(node.view, node.kind, look) };
		}
	}
	unsafe { collapse::update(&lists) };
	unsafe { reflow::update(&hidden) };
	// (views gone from the windows: Phoenix's look back on them, and forget
	// them)
	CACHE.with(|c| c.borrow_mut().retain(|k, _| seen.contains(k)));
	let gone: Vec<(usize, tree::Kind)> = STYLED.with(|m| m.borrow().iter().filter(|(k, _)| !seen.contains(k)).map(|(k, s)| (*k, s.kind)).collect());
	for (k, kind) in gone {
		unsafe { apply::apply(k as Id, kind, &Look::default()) };
	}
	let ms = t0.elapsed().as_secs_f64() * 1000.0;
	static SLOW: AtomicUsize = AtomicUsize::new(0);
	if ms > 16.0 && SLOW.fetch_add(1, Ordering::Relaxed) % 20 == 0 {
		tracing::warn!(target: "bd::theme", ms, views = n, computed, full, "slow style pass");
	}
	if std::env::var_os("BD_THEME_TRACE").is_some() {
		tracing::info!(
			target: "bd::theme",
			ms,
			build = t_build.as_secs_f64() * 1000.0,
			compute = (t_compute - t_build).as_secs_f64() * 1000.0,
			pseudo = t_pseudo.as_secs_f64() * 1000.0,
			views = n,
			computed,
			full,
			styled = STYLED.with(|m| m.borrow().len()),
			"pass"
		);
	}
}

/// Every styled view back to Phoenix's own look (main thread).
unsafe fn restore_all() {
	let views: Vec<(usize, tree::Kind)> = STYLED.with(|m| m.borrow().iter().map(|(k, s)| (*k, s.kind)).collect());
	for (k, kind) in views {
		unsafe { apply::apply(k as Id, kind, &Look::default()) };
	}
	let left: Vec<Styled> = STYLED.with(|m| m.borrow_mut().drain().map(|(_, s)| s).collect());
	for mut s in left {
		unsafe { apply::drop_orig(&mut s.orig) };
	}
	CACHE.with(|c| c.borrow_mut().clear());
}
