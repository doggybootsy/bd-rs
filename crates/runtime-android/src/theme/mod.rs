//! Themes on Phoenix for Android.
//!
//! Phoenix's Android client draws with Android views (its "leyline" layer)
//! carrying the same element ids as on iOS, so the style tree is built the
//! same way (`tree`), styles are worked out by `mobile_core`, and each view
//! gets its look as its own properties (`apply`). Everything is found by
//! Android class and accessibility id: nothing depends on Phoenix's
//! (minified) class names or addresses.
//!
//! The sheets: `custom.css` and the themes switched on in `themes/`, in the
//! app's external files folder:
//! `/sdcard/Android/data/com.discord/files/BetterDiscord` (adb can write
//! there).
//!
//! When styles go on (main thread): a pass every quarter second, which only
//! works out styles for views that are new or changed; everything from
//! scratch every five seconds and when a sheet changes. While no Phoenix
//! view is up (logged out, the old app), a look every two seconds.

mod apply;
pub mod inspect;
pub mod pick;
mod tree;

use crate::java::{self, Java};
use bd_css::{MediaContext, Platform};
use jni::JNIEnv;
use mobile_core::look::Look;
use mobile_core::sheets::{self, ENGINE};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

thread_local! {
	/// Every Phoenix view's style from the last pass, by key
	pub(crate) static CACHE: RefCell<mobile_core::style::Cache> = RefCell::new(Default::default());
	/// The media the cache was worked out for (width, height, density)
	pub(crate) static MEDIA: Cell<(f32, f32, f32)> = const { Cell::new((0.0, 0.0, 0.0)) };
}

/// A pass is queued on the main thread
static QUEUED: AtomicBool = AtomicBool::new(false);
/// The next pass works every style out again
static FULL: AtomicBool = AtomicBool::new(true);
/// The last pass found no Phoenix view
static IDLE: AtomicBool = AtomicBool::new(true);

/// The app's `files/BetterDiscord` on shared storage (no permission needed:
/// it's the app's own).
pub fn bd_dir() -> Option<PathBuf> {
	let cmdline = std::fs::read("/proc/self/cmdline").ok()?;
	let pkg = String::from_utf8_lossy(cmdline.split(|b| *b == 0).next()?).into_owned();
	// (a process like `com.discord:remote` is still the app's)
	let pkg = pkg.split(':').next()?.to_owned();
	if pkg.is_empty() || pkg.contains('/') {
		return None;
	}
	Some(PathBuf::from(format!("/storage/emulated/0/Android/data/{pkg}/files/BetterDiscord")))
}

/// Start: load the sheets, then passes as described above.
pub fn start() {
	let Some(dir) = bd_dir() else {
		crate::log("theme: no BetterDiscord folder");
		return;
	};
	let _ = std::fs::create_dir_all(dir.join("themes"));
	let spawned = std::thread::Builder::new().name("bd-theme".into()).spawn(move || {
		crate::log(&format!("theme: sheets from {}", dir.display()));
		let mut ticks = 0u64;
		loop {
			if sheets::reload_if_changed(&dir) {
				FULL.store(true, Ordering::Release);
				let errors = sheets::all_errors();
				let n: usize = errors.iter().map(|(_, e)| e.len()).sum();
				crate::log(&format!(
					"theme: sheets loaded ({}), {n} errors",
					errors.iter().map(|(f, _)| f.as_str()).collect::<Vec<_>>().join(", ")
				));
				for (f, es) in &errors {
					for e in es.iter().take(5) {
						crate::log(&format!("theme: {f}:{e}"));
					}
				}
			}
			ticks += 1;
			if ticks.is_multiple_of(20) {
				FULL.store(true, Ordering::Release);
			}
			if !QUEUED.swap(true, Ordering::AcqRel) {
				crate::main_thread::run(|| {
					QUEUED.store(false, Ordering::Release);
					pass();
				});
			}
			let idle = IDLE.load(Ordering::Acquire);
			std::thread::sleep(Duration::from_millis(if idle { 2000 } else { 250 }));
		}
	});
	if let Err(e) = spawned {
		crate::log(&format!("theme: no thread: {e}"));
	}
}

/// The sheets were loaded again elsewhere (the inspector): style everything
/// with them now.
pub fn restyle() {
	FULL.store(true, Ordering::Release);
	if !QUEUED.swap(true, Ordering::AcqRel) {
		crate::main_thread::run(|| {
			QUEUED.store(false, Ordering::Release);
			pass();
		});
	}
}

/// One pass (main thread).
fn pass() {
	if !crate::main_thread::is_main() {
		return;
	}
	let Some(vm) = java::vm() else { return };
	let Ok(mut env) = vm.get_env() else { return };
	let Some(j) = java::java(&mut env) else { return };
	let full = FULL.swap(false, Ordering::AcqRel);
	let r = env.with_local_frame(1024, |env| pass_in(env, j, full));
	if let Err(e) = r {
		java::clear(&mut env);
		static FAILS: AtomicUsize = AtomicUsize::new(0);
		if FAILS.fetch_add(1, Ordering::Relaxed) % 50 == 0 {
			crate::log(&format!("theme: pass failed: {e}"));
		}
	}
}

fn pass_in(env: &mut JNIEnv, j: &Java, full: bool) -> java::Result<()> {
	let t0 = Instant::now();
	let Ok(mut g) = ENGINE.lock() else { return Ok(()) };
	let Some(e) = g.as_mut() else {
		drop(g);
		// (no sheet: Phoenix's look everywhere)
		apply::forget_except(env, j, &HashSet::new());
		CACHE.with(|c| c.borrow_mut().clear());
		return Ok(());
	};
	let b = tree::build(env, j, &apply::is_hidden)?;
	IDLE.store(b.nodes.is_empty(), Ordering::Release);
	let t_build = t0.elapsed();
	let media = MediaContext {
		platform: Platform::Android,
		coarse_pointer: true,
		can_hover: false,
		width: b.size.0,
		height: b.size.1,
		resolution: b.density,
		..Default::default()
	};
	let m = (b.size.0, b.size.1, b.density);
	let mut full = full;
	if MEDIA.with(|c| c.replace(m)) != m {
		e.set_media(media.clone());
		full = true;
	}
	let e: &bd_css::StyleEngine = e;
	let keys: Vec<usize> = b.nodes.iter().map(|n| n.key).collect();
	let kinds: Vec<mobile_core::Kind> = b.nodes.iter().map(|n| n.kind).collect();
	let st = CACHE.with(|c| c.borrow_mut().compute(e, &b.tree, &keys, &kinds, &b.sigs, &media, full));
	drop(g);
	let t_compute = t0.elapsed();
	let mut seen = HashSet::with_capacity(b.nodes.len());
	let mut failed = 0;
	for (node, look) in b.nodes.iter().zip(&st.looks) {
		seen.insert(node.key);
		if apply::apply(env, j, &node.view, node.key, node.kind, look, b.density).is_err() {
			java::clear(env);
			failed += 1;
		}
	}
	apply::forget_except(env, j, &seen);
	CACHE.with(|c| c.borrow_mut().retain(&seen));
	let ms = t0.elapsed().as_secs_f64() * 1000.0;
	let styled = apply::STYLED.with(|m| m.borrow().len());
	// (a line now and then: how long passes take, what they style)
	static PASSES: AtomicUsize = AtomicUsize::new(0);
	let at = PASSES.fetch_add(1, Ordering::Relaxed);
	if !b.nodes.is_empty() && (at % 120 == 0 || failed > 0 && at % 20 == 0) {
		let with_look = st.looks.iter().filter(|l| **l != Look::default()).count();
		crate::log(&format!(
			"theme: pass {:.1} ms (build {:.1}, compute {:.1}): {} views, {} computed, {with_look} with a look, {styled} styled, {failed} failed{}",
			ms,
			t_build.as_secs_f64() * 1000.0,
			(t_compute - t_build).as_secs_f64() * 1000.0,
			b.nodes.len(),
			st.computed,
			if full { ", full" } else { "" }
		));
	}
	Ok(())
}
