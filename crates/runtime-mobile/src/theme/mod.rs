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
mod reflow;
mod text;
mod tree;

use bd_css::{MediaContext, Platform};
use betterdiscord::apple::objc::{self, Id};
use betterdiscord::msg;
use look::Look;
use mobile_core::look;
use mobile_core::sheets::{self, ENGINE};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Swift class names of the host's views start with this.
pub(crate) const HOST: &str = "_TtC14LibdiscordHost";

/// A view BD styled: its look, and Phoenix's values from before.
#[derive(Default)]
pub(crate) struct Styled {
	pub look: Look,
	pub orig: apply::Orig,
	pub kind: tree::Kind,
}

thread_local! {
	/// Styled views (main thread), by address
	pub(crate) static STYLED: RefCell<HashMap<usize, Styled>> = RefCell::new(HashMap::new());
	/// BD itself is writing (not Phoenix): what's set isn't Phoenix's own
	pub(crate) static AT_WRITE: Cell<bool> = const { Cell::new(false) };
	/// Every host view's style from the last pass, by address
	static CACHE: RefCell<mobile_core::style::Cache> = RefCell::new(Default::default());
	/// The media the cache was worked out for (width, height, scale)
	static MEDIA: Cell<(f64, f64, f64)> = const { Cell::new((0.0, 0.0, 0.0)) };
}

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
	sheets::has_sheet() && !STOPPED.load(Ordering::Acquire)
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
			// (polled often: until the hooks are in, Phoenix shows its own look)
			while objc::class(&format!("{HOST}7BoxView")).is_null() {
				std::thread::sleep(Duration::from_millis(10));
			}
			// (a newer copy of BD loaded into the same process, while
			// developing: the newest one styles, older ones stop)
			static MINE: u8 = 0;
			let me = format!("{:p}", &MINE);
			let older = std::env::var_os("BD_THEME_OWNER").is_some();
			// SAFETY: a string variable only BD reads
			unsafe { std::env::set_var("BD_THEME_OWNER", &me) };
			// (an older copy notices within a second and puts Phoenix's look
			// back first: what this one finds is then Phoenix's own. Only
			// then: on launch there is none, and waiting showed Phoenix's look)
			if older {
				std::thread::sleep(Duration::from_millis(1500));
			}
			reload_if_changed();
			objc::on_main(|| unsafe {
				hooks::install();
				collapse::install();
				reflow::install();
				observe_run_loop();
				// (what's on screen already: styled now, not when it next lays
				// out or at the next full pass)
				pass(true);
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

/// The sheets were loaded again elsewhere (the inspector): style with them.
pub fn restyle() {
	dirty();
}

fn reload_if_changed() {
	if let Some(d) = bd_dir()
		&& sheets::reload_if_changed(&d)
	{
		dirty();
	}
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
	let e: &bd_css::StyleEngine = e;
	let keys: Vec<usize> = b.nodes.iter().map(|n| n.key).collect();
	let kinds: Vec<tree::Kind> = b.nodes.iter().map(|n| n.kind).collect();
	let n = b.nodes.len();
	let st = CACHE.with(|c| c.borrow_mut().compute(e, &b.tree, &keys, &kinds, &b.sigs, &media, full));
	let (looks, computed) = (st.looks, st.computed);
	let t_pseudo = st.pseudo;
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
	CACHE.with(|c| c.borrow_mut().retain(&seen));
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
