//! Which GPUI view drew what, and where.
//!
//! Discord's GPUI `AnyView` carries `view_type_name: &'static str` next to its
//! `render` fn pointer (skills/find-gpui-views.md). We:
//!
//! 1. **Find candidates by anchor**: the `Drawable<E>::prepaint` functions in
//!    the codegen units whose "must call request_layout before prepaint"
//!    literal sits right before an "AnyView" literal (GPUI's view code).
//! 2. **Discover at runtime** which candidate draws views: hook all of them
//!    and look inside `self` for the AnyView signature
//!    `[fn ptr into __text][ptr → Rust type path][len]`. The candidate whose
//!    calls carry it consistently, at one offset, is `Drawable<AnyView>`.
//! 3. **Discover the bounds field**: after the original prepaint returns, the
//!    root view's bounds equal the window content size; find the offset of
//!    that `(0, 0, w, h)` f32 quad in `self`.
//! 4. **Track**: pre pushes (type, depth), post pops and records the bounds.
//!    Frames are merged so views GPUI reused from cache keep their children.
//!
//! Nothing here is a hardcoded address or offset. Every discovery step must
//! agree on many samples before it locks, and fails closed (status registry).

use crate::platform::Binary;
use betterdiscord::{arm64, hook, scan};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

const SCAN: usize = 0x200;
const DISCOVERY_CALLS: u32 = 400;
const MAX_NAME: usize = 400;

/// One drawn view in window coordinates (logical px, top-left origin).
#[derive(Clone, Debug)]
pub struct ViewRect {
	pub name: &'static str,
	pub depth: usize,
	pub rect: [f32; 4],
}

struct Ranges {
	text: std::ops::Range<usize>,
	/// non-code __TEXT sections (where type names live)
	consts: Vec<std::ops::Range<usize>>,
}

static RANGES: OnceLock<Ranges> = OnceLock::new();
static CANDIDATES: OnceLock<Vec<usize>> = OnceLock::new();

/// usize::MAX = undecided, usize::MAX-1 = failed
static LOCKED_FN: AtomicUsize = AtomicUsize::new(usize::MAX);
static SIG_OFF: AtomicUsize = AtomicUsize::new(usize::MAX);
/// a second place the signature sits (Canary 2.0.101396's `ViewElement` has
/// two layouts, 16 bytes apart), usize::MAX if one
static SIG_OFF2: AtomicUsize = AtomicUsize::new(usize::MAX);
/// usize::MAX = undecided, usize::MAX-1 = not inline; else found, at
/// `BOUNDS_REL` from where the call's signature was
static BOUNDS_OFF: AtomicUsize = AtomicUsize::new(usize::MAX);
static BOUNDS_REL: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

struct Discovery {
	calls: Vec<u32>,
	/// per candidate: offset → hits
	hits: Vec<std::collections::BTreeMap<usize, u32>>,
	/// bounds offsets consistent with every root sample so far
	bounds_candidates: Option<Vec<usize>>,
	root_samples: u32,
}

static DISCOVERY: Mutex<Option<Discovery>> = Mutex::new(None);
/// heap `self` pointers seen in non-view candidates (they live in GPUI's element arena)
static ARENA_HINTS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static FRAMES_SINCE_LOCK: AtomicU32 = AtomicU32::new(0);
static TOTAL_CALLS: AtomicU32 = AtomicU32::new(0);

struct Frame {
	/// (self ptr, view type, depth, signature offset) of views whose
	/// prepaint is in progress
	stack: Vec<(usize, &'static str, usize, usize)>,
	/// (name, depth, rect) in completion order
	done: Vec<ViewRect>,
}

static FRAME: Mutex<Frame> = Mutex::new(Frame { stack: vec![], done: vec![] });
static SNAPSHOT: Mutex<Option<Arc<Vec<ViewRect>>>> = Mutex::new(None);

fn status(ok: bool, detail: impl Into<String>) {
	betterdiscord::status::set("gpui.views", ok, detail);
}

pub fn init(img: &dyn Binary) {
	let text = img.code();
	let consts = img.constants();
	let _ = RANGES.set(Ranges { text, consts });
	let mut cands = find_candidates(img);
	// (by name too, where this build has names: the anchor literals move
	// between builds. Discovery below still has to confirm it)
	if let Some(f) = crate::gpuitree::named_function(img, "<gpui::element::Drawable<gpui::view::ViewElement<gpui::view::AnyView>>>::prepaint")
		&& !cands.contains(&f)
	{
		cands.push(f);
	}
	if cands.is_empty() {
		status(false, "no Drawable<AnyView>::prepaint candidates found (anchor changed?)");
		return;
	}
	*DISCOVERY.lock().unwrap() = Some(Discovery {
		calls: vec![0; cands.len()],
		hits: vec![Default::default(); cands.len()],
		bounds_candidates: None,
		root_samples: 0,
	});
	let mut installed = 0;
	for (i, &f) in cands.iter().enumerate() {
		match unsafe { hook::around(f, Some(pre), post, i) } {
			Ok(()) => installed += 1,
			Err(e) => tracing::warn!(target: "bd::views", at = format!("{:#x}", img.unslide(f)), "hook failed: {e}"),
		}
	}
	tracing::info!(target: "bd::views", candidates = ?cands.iter().map(|f| format!("{:#x}", img.unslide(*f))).collect::<Vec<_>>(),
        installed, "view tracking: discovering Drawable<AnyView>::prepaint");
	status(false, format!("discovering among {installed} candidates"));
	let _ = CANDIDATES.set(cands);
}

/// Step 1: anchor-based candidates.
fn find_candidates(img: &dyn Binary) -> Vec<usize> {
	let mut must = vec![];
	let mut anyview = vec![];
	for r in img.constants() {
		let b = crate::platform::bytes(r.clone());
		must.extend(scan::find_bytes(b, r.start, b"must call request_layout before prepaint"));
		anyview.extend(scan::find_bytes(b, r.start, b"AnyView"));
	}
	let text = img.code();
	let code = crate::platform::bytes(text.clone());
	let mut fns = vec![];
	for &m in &must {
		// same codegen unit as GPUI's view code: an "AnyView" literal shortly after
		// (0x217 on Canary 2.0.101396; runtime discovery confirms the one that is)
		if !anyview.iter().any(|&a| a > m && a - m < 0x400) {
			continue;
		}
		for (at, _) in arm64::find_code_refs_in(code, text.start, m.saturating_sub(16)..m + 1) {
			if let Some(f) = img.function_containing(at) {
				fns.push(f);
			}
		}
	}
	fns.sort_unstable();
	fns.dedup();
	fns
}

fn in_consts(p: usize, len: usize) -> bool {
	RANGES.get().is_some_and(|r| r.consts.iter().any(|c| c.contains(&p) && p + len <= c.end))
}

/// A `&'static str` that is a Rust type path, at `p`/`len` (no faults: the
/// pointer is range-checked against the image first).
fn type_name_at(p: usize, len: usize) -> Option<&'static str> {
	if !(3..=MAX_NAME).contains(&len) || !in_consts(p, len) {
		return None;
	}
	let s = std::str::from_utf8(unsafe { std::slice::from_raw_parts(p as *const u8, len) }).ok()?;
	// must be a whole type path: lowercase crate first, every segment an identifier
	let base = s.split('<').next().unwrap_or(s);
	let segs: Vec<&str> = base.split("::").collect();
	let ident = |x: &str| {
		let mut c = x.chars();
		matches!(c.next(), Some(f) if f.is_ascii_alphabetic() || f == '_') && c.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
	};
	let ok = segs.len() >= 2
		&& segs.iter().all(|x| ident(x))
		&& segs[0].starts_with(|c: char| c.is_ascii_lowercase())
		&& segs.last().is_some_and(|l| l.starts_with(|c: char| c.is_ascii_uppercase()));
	(ok && bd_css::naming::view_names(s).is_some()).then_some(s)
}

/// The view's GPUI entity id, from the object at `this`: in an `AnyView`
/// the `AnyEntity` follows the type name (`[name ptr][len][entity id]
/// [entity map][TypeId]` on 2233, read from dumps of known views), so the
/// word after the first type-name pair is taken when it has an id's shape
/// (slotmap key: small index, small nonzero version).
pub fn view_entity_in(this: usize) -> Option<u64> {
	let mut buf = [0u8; SCAN];
	if !hook::safe_read(this, &mut buf) {
		return None;
	}
	let word = |o: usize| usize::from_le_bytes(buf[o..o + 8].try_into().unwrap());
	(0..SCAN.saturating_sub(24)).step_by(8).find_map(|o| {
		type_name_at(word(o), word(o + 8))?;
		let v = word(o + 16) as u64;
		let (idx, ver) = (v as u32, (v >> 32) as u32);
		Some((idx > 0 && idx < 1 << 24 && ver > 0 && ver < 1 << 24).then_some(v))
	})?
}

/// Every `[ptr → Rust type path][len]` pair in `bytes` (8-aligned), with
/// its offset.
pub fn type_names_in(bytes: &[u8]) -> Vec<(usize, &'static str)> {
	let word = |o: usize| usize::from_le_bytes(bytes[o..o + 8].try_into().unwrap());
	(0..bytes.len().saturating_sub(16))
		.step_by(8)
		.filter_map(|o| type_name_at(word(o), word(o + 8)).map(|n| (o, n)))
		.collect()
}

/// The type path at `[ptr][len]` (`p`, `len`), if it is one.
pub fn type_name_pair(p: usize, len: usize) -> Option<&'static str> {
	type_name_at(p, len)
}

/// The signature at exactly the start of `bytes` (24 bytes).
pub fn find_signature_exact(bytes: &[u8]) -> Option<(usize, &'static str)> {
	let text = &RANGES.get()?.text;
	let word = |o: usize| usize::from_le_bytes(bytes[o..o + 8].try_into().unwrap());
	text.contains(&word(0)).then(|| type_name_at(word(8), word(16)).map(|n| (0, n))).flatten()
}

/// Rust type path of the AnyView inside the object at `this` (first
/// `SCAN` bytes), found by its signature. Fault-safe.
pub fn view_name_in(this: usize) -> Option<&'static str> {
	let mut buf = [0u8; SCAN];
	if !hook::safe_read(this, &mut buf) {
		return None;
	}
	// once learned, only where view elements keep it: scanning further finds
	// another view's (a child's, or the next object in the arena)
	let learned = NAME_OFF.load(Ordering::Relaxed);
	if learned != usize::MAX {
		let text = &RANGES.get()?.text;
		let word = |o: usize| usize::from_le_bytes(buf[o..o + 8].try_into().unwrap());
		let (f, p, l) = (word(learned), word(learned + 8), word(learned + 16));
		return text.contains(&f).then(|| type_name_at(p, l)).flatten();
	}
	let r = find_signature(&buf);
	if let Some((o, _)) = r
		&& let Ok(mut h) = NAME_OFFSETS.lock()
	{
		*h.entry(o).or_insert(0) += 1;
		let total: u32 = h.values().sum();
		if let Some((&best, &n)) = h.iter().max_by_key(|x| *x.1)
			&& total >= 20
			&& n * 10 >= total * 9
			&& best + 24 <= SCAN
		{
			NAME_OFF.store(best, Ordering::Relaxed);
			betterdiscord::status::set(
				"gpui.view_names",
				true,
				format!("view element names at +{best:#x} ({n} of {total} samples)"),
			);
		}
	}
	r.map(|(_, n)| n)
}

/// where `ViewElement<AnyView>` keeps its view's name signature (learned)
static NAME_OFF: AtomicUsize = AtomicUsize::new(usize::MAX);
static NAME_OFFSETS: Mutex<std::collections::BTreeMap<usize, u32>> = Mutex::new(std::collections::BTreeMap::new());

/// Find `[fn ptr in __text][type name ptr][len]` in `bytes` (8-aligned).
pub fn find_signature(bytes: &[u8]) -> Option<(usize, &'static str)> {
	let text = &RANGES.get()?.text;
	let word = |o: usize| usize::from_le_bytes(bytes[o..o + 8].try_into().unwrap());
	(0..bytes.len().saturating_sub(24)).step_by(8).find_map(|o| {
		let (f, p, l) = (word(o), word(o + 8), word(o + 16));
		(text.contains(&f)).then(|| type_name_at(p, l).map(|n| (o, n))).flatten()
	})
}

fn pre(regs: &mut hook::Regs, idx: usize) {
	let this = regs.x[0] as usize;
	let locked = LOCKED_FN.load(Ordering::Relaxed);
	// collect a few heap pointers from other element types (arena hints);
	// stack addresses (0x16…) are skipped by requiring a non-stack region below
	if locked != idx && this > 0x1_0000_0000 && (this >> 32) != 0x1 {
		if let Ok(mut h) = ARENA_HINTS.try_lock() {
			if h.len() < 32 && !h.contains(&this) {
				h.push(this);
			}
		}
	}
	if locked == usize::MAX {
		discover(idx, this);
		return;
	}
	if locked != idx {
		return;
	}
	// The linker folds identical monomorphizations, so this function also
	// runs for other element types: check the AnyView signature on every call
	// (a handful per frame) with a fault-safe read.
	let found = [SIG_OFF.load(Ordering::Relaxed), SIG_OFF2.load(Ordering::Relaxed)]
		.into_iter()
		.filter(|&o| o != usize::MAX)
		.find_map(|off| {
			let mut sig = [0u8; 24];
			if !hook::safe_read(this + off, &mut sig) {
				return None;
			}
			find_signature_exact(&sig).map(|(_, n)| (off, n))
		});
	let Some((off, name)) = found else { return };
	if let Ok(mut f) = FRAME.lock() {
		let depth = f.stack.len();
		f.stack.push((this, name, depth, off));
		static LOGGED: AtomicU32 = AtomicU32::new(0);
		if LOGGED.fetch_add(1, Ordering::Relaxed) < 12 {
			let q: Vec<String> = (0..8).map(|i| format!("{:.1}", regs.f32(i))).collect();
			tracing::debug!(target: "bd::views", depth, name, float_args = ?q, "view tracking: prepaint args");
		}
	}
}

fn discover(idx: usize, this: usize) {
	let mut g = DISCOVERY.lock().unwrap();
	let Some(d) = g.as_mut() else { return };
	if d.calls[idx] >= DISCOVERY_CALLS {
		return;
	}
	d.calls[idx] += 1;
	let mut buf = [0u8; SCAN];
	if hook::safe_read(this, &mut buf) {
		if let Some((off, _)) = find_signature(&buf) {
			*d.hits[idx].entry(off).or_default() += 1;
		}
	}
	let total = TOTAL_CALLS.fetch_add(1, Ordering::Relaxed) + 1;
	if total % 25 == 0 {
		// progress for the inspector's Runtime tab: calls and best (offset: hits) per candidate
		let summary: Vec<String> = (0..d.calls.len())
			.map(|i| {
				let best = d.hits[i]
					.iter()
					.max_by_key(|(_, n)| **n)
					.map(|(o, n)| format!(" @{o:#x}:{n}"))
					.unwrap_or_default();
				format!("#{i} {}{best}", d.calls[i])
			})
			.collect();
		status(false, format!("discovering: {}", summary.join(", ")));
	}
	// Decide: folded functions serve several element types, so require a
	// consistent offset (≥95% of this candidate's hits) and enough hits, and
	// that no other candidate competes.
	let hits_of = |i: usize| d.hits[i].values().sum::<u32>();
	if d.calls[idx] % 50 == 0 {
		if let Some((off, off2, n)) = best_offsets(&d.hits[idx]) {
			let consistent = n * 100 >= hits_of(idx) * 95;
			let rivals = (0..d.calls.len()).filter(|&i| i != idx && hits_of(i) >= 5).count();
			if n >= 20 && consistent && rivals == 0 {
				SIG_OFF.store(off, Ordering::Relaxed);
				SIG_OFF2.store(off2, Ordering::Relaxed);
				LOCKED_FN.store(idx, Ordering::Relaxed);
				let f = CANDIDATES.get().and_then(|c| c.get(idx)).copied().unwrap_or(0);
				tracing::info!(target: "bd::views", candidate = idx, fn_addr = format!("{f:#x}"), anyview_offset = off,
                    "view tracking: found Drawable<AnyView>::prepaint");
				status(false, format!("locked candidate {idx}; discovering bounds"));
			}
		}
	}
	// every candidate that is called at all has had its calls: the clear
	// winner (most hits at one offset, mostly consistent, no close rival)
	if LOCKED_FN.load(Ordering::Relaxed) == usize::MAX && d.calls.iter().all(|&c| c == 0 || c >= DISCOVERY_CALLS) && d.calls.iter().any(|&c| c > 0) {
		let best = (0..d.calls.len())
			.filter_map(|i| best_offsets(&d.hits[i]).map(|(o, o2, n)| (i, o, o2, n, hits_of(i))))
			.max_by_key(|x| x.3);
		if let Some((i, off, off2, n, all)) = best {
			let rival = (0..d.calls.len()).filter(|&j| j != i).map(hits_of).max().unwrap_or(0);
			if n >= 20 && n * 100 >= all * 80 && rival * 2 < n {
				SIG_OFF.store(off, Ordering::Relaxed);
				SIG_OFF2.store(off2, Ordering::Relaxed);
				LOCKED_FN.store(i, Ordering::Relaxed);
				status(false, format!("locked candidate {i}; discovering bounds"));
				return;
			}
		}
	}
	if d.calls.iter().all(|&c| c == 0 || c >= DISCOVERY_CALLS) && d.calls.iter().any(|&c| c > 0) && LOCKED_FN.load(Ordering::Relaxed) == usize::MAX {
		LOCKED_FN.store(usize::MAX - 1, Ordering::Relaxed);
		status(false, "no candidate carries an AnyView; view tracking off");
		tracing::warn!(target: "bd::views", hits = ?d.hits, "view tracking: discovery failed");
	}
}

/// The offset most hits are at, and a second one within 32 bytes of it
/// with a real share (else usize::MAX), with their hits together.
fn best_offsets(h: &std::collections::BTreeMap<usize, u32>) -> Option<(usize, usize, u32)> {
	let (&off, &n) = h.iter().max_by_key(|(_, n)| **n)?;
	let second = h
		.iter()
		.filter(|&(&o, &m)| o != off && o.abs_diff(off) <= 32 && m * 10 >= n)
		.max_by_key(|(_, m)| **m)
		.map(|(&o, &m)| (o, m));
	Some(match second {
		Some((o2, m)) => (off, o2, n + m),
		None => (off, usize::MAX, n),
	})
}

fn content_size() -> Option<(f32, f32)> {
	// only sample on the main thread: never block the render path on a
	// dispatch to main (that could deadlock if GPUI ever drew elsewhere)
	let p = crate::platform::get();
	if !p.is_main_thread() {
		return None;
	}
	p.content_size()
}

fn f32_quad(b: &[u8], o: usize) -> [f32; 4] {
	let f = |k: usize| f32::from_le_bytes(b[o + k..o + k + 4].try_into().unwrap());
	[f(0), f(4), f(8), f(12)]
}

fn post(this: usize, idx: usize) {
	if LOCKED_FN.load(Ordering::Relaxed) != idx {
		return;
	}
	let Ok(mut f) = FRAME.lock() else { return };
	// only finish what our pre-callback started (other folded element types
	// never pushed)
	if f.stack.last().is_none_or(|(t, _, _, _)| *t != this) {
		return;
	}
	let Some((_, name, depth, sig)) = f.stack.pop() else { return };
	let boff = BOUNDS_OFF.load(Ordering::Relaxed);
	if boff == usize::MAX {
		if depth != 0 {
			return;
		}
		// root view: its bounds are (0, 0, content w, content h)
		drop(f);
		let Some((w, h)) = content_size() else { return };
		let mut buf = [0u8; SCAN];
		if !hook::safe_read(this, &mut buf) {
			return;
		}
		let close = |a: f32, b: f32| (a - b).abs() < 1.0;
		let here: Vec<usize> = (0..SCAN - 16)
			.step_by(4)
			.filter(|&o| {
				let q = f32_quad(&buf, o);
				close(q[0], 0.0) && close(q[1], 0.0) && close(q[2], w) && close(q[3], h)
			})
			.collect();
		{
			// diagnostics: every plausible rect in the root sample
			let plausible: Vec<String> = (0..SCAN - 16)
				.step_by(4)
				.filter_map(|o| {
					let q = f32_quad(&buf, o);
					let ok = q.iter().all(|v| v.is_finite())
						&& (-1.0..10000.0).contains(&q[0])
						&& (-1.0..10000.0).contains(&q[1])
						&& (40.0..20000.0).contains(&q[2])
						&& (40.0..20000.0).contains(&q[3]);
					ok.then(|| format!("@{o:#x}={:.0},{:.0},{:.0},{:.0}", q[0], q[1], q[2], q[3]))
				})
				.collect();
			// where do the window's dimensions appear at all (f32 / f64 / u32, 1x or 2x)?
			let mut dims = vec![];
			for o in (0..SCAN - 8).step_by(4) {
				let f = f32::from_le_bytes(buf[o..o + 4].try_into().unwrap());
				let u = u32::from_le_bytes(buf[o..o + 4].try_into().unwrap());
				let d = f64::from_le_bytes(buf[o..o + 8].try_into().unwrap());
				for (label, target) in [("w", w), ("h", h), ("2w", 2.0 * w), ("2h", 2.0 * h)] {
					if (f - target).abs() < 1.0 {
						dims.push(format!("f32 {label}@{o:#x}"));
					}
					if (u as f32 - target).abs() < 1.0 {
						dims.push(format!("u32 {label}@{o:#x}"));
					}
					if (d as f32 - target).abs() < 1.0 && o % 8 == 0 {
						dims.push(format!("f64 {label}@{o:#x}"));
					}
				}
			}
			let words: Vec<String> = (0..0x100)
				.step_by(8)
				.map(|o| format!("{o:#x}:{:016x}", u64::from_le_bytes(buf[o..o + 8].try_into().unwrap())))
				.collect();
			tracing::debug!(target: "bd::views", root = name, content = format!("{w}x{h}"), matches = ?here, plausible = ?plausible,
                dims = ?dims, words = ?words, "view tracking: bounds sample");
		}
		let mut g = DISCOVERY.lock().unwrap();
		let Some(d) = g.as_mut() else { return };
		// (relative to this call's signature: the other layout has both 16 on)
		let here: Vec<usize> = here.iter().map(|&o| o.wrapping_sub(sig)).collect();
		let c = d.bounds_candidates.get_or_insert(here.clone());
		c.retain(|o| here.contains(o));
		d.root_samples += 1;
		if d.root_samples >= 3 {
			if let Some(&o) = c.first() {
				BOUNDS_REL.store(o as isize, Ordering::Relaxed);
				BOUNDS_OFF.store(0, Ordering::Relaxed);
				tracing::info!(target: "bd::views", bounds_offset = o, "view tracking: found bounds; tracking views");
				status(
					true,
					format!(
						"tracking views (AnyView @{:#x}{}, bounds {:+#x} from it)",
						SIG_OFF.load(Ordering::Relaxed),
						match SIG_OFF2.load(Ordering::Relaxed) {
							usize::MAX => String::new(),
							o => format!(" or @{o:#x}"),
						},
						o as isize
					),
				);
			} else {
				// bounds are not inline in this (stack) object; the arena scan
				// provides them instead
				BOUNDS_OFF.store(usize::MAX - 1, Ordering::Relaxed);
				status(true, "locked: views are read from the element arena when asked for");
			}
		}
		return;
	}
	if boff == usize::MAX - 1 {
		return;
	}
	let at = (sig as isize + BOUNDS_REL.load(Ordering::Relaxed)).clamp(0, (SCAN - 16) as isize) as usize;
	let mut raw = [0u8; 16];
	if !hook::safe_read(this + at, &mut raw) {
		return;
	}
	let q = f32_quad(&raw, 0);
	if q.iter().all(|v| v.is_finite()) && q[2] >= 0.0 && q[3] >= 0.0 {
		f.done.push(ViewRect { name, depth, rect: q });
	}
}

/// Diagnostic: scan GPUI's element arena for AnyView signatures and log what
/// is found (types, and where a root-sized rect sits relative to the signature).
fn arena_scan_diagnostic() {
	let hints: Vec<usize> = ARENA_HINTS.lock().map(|h| h.clone()).unwrap_or_default();
	let mut regions: Vec<(usize, usize)> = hints.iter().filter_map(|&p| hook::vm_region(p)).collect();
	regions.sort_unstable();
	regions.dedup();
	tracing::info!(target: "bd::views", hints = hints.len(), regions = ?regions.iter().map(|(a, l)| format!("{a:#x}+{l:#x}")).collect::<Vec<_>>(),
        "view tracking: arena scan start");
	let size = content_size();
	for (start, len) in regions.iter().copied().take(4) {
		if len > 512 << 20 {
			continue;
		}
		let mut buf = vec![0u8; len];
		if !hook::safe_read(start, &mut buf) {
			continue;
		}
		let mut found: Vec<(usize, &'static str)> = vec![];
		let mut o = 0;
		while o + 24 <= len {
			if let Some((_, n)) = find_signature_exact(&buf[o..o + 24]) {
				found.push((o, n));
				o += 24;
			} else {
				o += 8;
			}
		}
		let mut names: Vec<&str> = found.iter().map(|f| f.1).collect();
		names.sort_unstable();
		names.dedup();
		// relative offsets of a (0,0,w,h) quad near root-ish views
		let mut rel = std::collections::BTreeMap::<isize, u32>::new();
		if let Some((w, h)) = size {
			for &(o, _) in &found {
				for d in (-0x200isize..0x200).step_by(4) {
					let q = o as isize + d;
					if q < 0 || q as usize + 16 > len {
						continue;
					}
					let v = f32_quad(&buf, q as usize);
					if v[0].abs() < 1.0 && v[1].abs() < 1.0 && (v[2] - w).abs() < 1.0 && (v[3] - h).abs() < 1.0 {
						*rel.entry(d).or_default() += 1;
					}
				}
			}
		}
		for &(o, n) in &found {
			let at = |d: usize| {
				if o + d + 16 <= len {
					let q = f32_quad(&buf, o + d);
					format!("{:.0},{:.0},{:.0},{:.0}", q[0], q[1], q[2], q[3])
				} else {
					"-".into()
				}
			};
			tracing::debug!(target: "bd::views", view = n, at_off = format!("{o:#x}"), plus88 = at(88), plus272 = at(272), "view tracking: arena view");
		}
		tracing::debug!(target: "bd::views", region = format!("{start:#x}+{len:#x}"), anyviews = found.len(), distinct = names.len(),
            root_rect_offsets = ?rel, types = ?names.iter().take(40).collect::<Vec<_>>(), "view tracking: arena scan");
	}
}

/// Called once per rendered frame (from the Metal frame probe).
pub fn end_frame() {
	if LOCKED_FN.load(Ordering::Relaxed) < usize::MAX - 1 && FRAMES_SINCE_LOCK.fetch_add(1, Ordering::Relaxed) == 3 {
		if tracing::enabled!(target: "bd::views", tracing::Level::DEBUG) {
			arena_scan_diagnostic();
		}
	}
	let Ok(mut f) = FRAME.lock() else { return };
	if f.done.is_empty() {
		return;
	}
	f.stack.clear();
	let fresh = std::mem::take(&mut f.done);
	drop(f);
	let mut snap = SNAPSHOT.lock().unwrap();
	let merged = match snap.as_ref() {
		// a frame that re-prepainted the root replaces the snapshot, keeping
		// children of views GPUI reused from cache (visited, but no children)
		Some(prev) if fresh.iter().any(|v| v.depth == 0) => merge(prev, &fresh),
		Some(prev) => {
			// partial frame: update matching entries in place
			let mut out = prev.as_ref().clone();
			for v in &fresh {
				if let Some(e) = out
					.iter_mut()
					.find(|e| e.name == v.name && e.depth == v.depth && overlaps(e.rect, v.rect))
				{
					e.rect = v.rect;
				}
			}
			out
		}
		None => fresh,
	};
	*snap = Some(Arc::new(merged));
}

fn overlaps(a: [f32; 4], b: [f32; 4]) -> bool {
	a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

fn contains(outer: [f32; 4], inner: [f32; 4]) -> bool {
	inner[0] >= outer[0] - 0.5
		&& inner[1] >= outer[1] - 0.5
		&& inner[0] + inner[2] <= outer[0] + outer[2] + 0.5
		&& inner[1] + inner[3] <= outer[1] + outer[3] + 0.5
}

/// New frame + descendants of reused (childless this frame) views from `prev`.
fn merge(prev: &[ViewRect], fresh: &[ViewRect]) -> Vec<ViewRect> {
	let mut out = fresh.to_vec();
	for v in fresh {
		let has_children = fresh.iter().any(|c| c.depth == v.depth + 1 && contains(v.rect, c.rect));
		if has_children {
			continue;
		}
		if prev.iter().any(|p| p.name == v.name && p.depth == v.depth && p.rect == v.rect) {
			out.extend(prev.iter().filter(|p| p.depth > v.depth && contains(v.rect, p.rect)).cloned());
		}
	}
	out
}

/// Bounds offsets relative to an AnyView signature, learned from views whose
/// bounds equal the window content size (GPUI has several element layouts).
static LEARNED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static CACHE: Mutex<Option<(std::time::Instant, Arc<Vec<ViewRect>>)>> = Mutex::new(None);

fn arena_region() -> Option<(usize, usize)> {
	let hints: Vec<usize> = ARENA_HINTS.lock().ok()?.clone();
	let mut regions: Vec<(usize, usize)> = hints.iter().filter_map(|&p| hook::vm_region(p)).filter(|r| r.1 <= 512 << 20).collect();
	regions.sort_unstable();
	regions.dedup();
	// the element arena is the region most hints fall into
	regions
		.into_iter()
		.max_by_key(|r| hints.iter().filter(|&&h| h >= r.0 && h < r.0 + r.1).count())
}

/// All views GPUI laid out, from its element arena (main thread).
fn scan_views() -> Vec<ViewRect> {
	if LOCKED_FN.load(Ordering::Relaxed) >= usize::MAX - 1 {
		status(false, "scan: view function not locked");
		return vec![];
	}
	let Some((start, len)) = arena_region() else {
		status(
			false,
			format!("scan: no arena region ({} hints)", ARENA_HINTS.lock().map(|h| h.len()).unwrap_or(0)),
		);
		return vec![];
	};
	let Some((w, h)) = content_size() else {
		status(false, "scan: no key/main window");
		return vec![];
	};
	let mut buf = vec![0u8; len];
	if !hook::safe_read(start, &mut buf) {
		status(false, format!("scan: unreadable arena {start:#x}+{len:#x}"));
		return vec![];
	}
	let mut found: Vec<(usize, &'static str)> = vec![];
	let mut o = 0;
	while o + 24 <= len {
		match find_signature_exact(&buf[o..o + 24]) {
			Some((_, n)) => {
				found.push((o, n));
				o += 24;
			}
			None => o += 8,
		}
	}
	// learn bounds offsets from GPUI's root view (it always fills the window);
	// other views may sit next to unrelated window-sized rects
	{
		let mut learned = LEARNED.lock().unwrap();
		let roots: Vec<(usize, &'static str)> = found.iter().copied().filter(|(_, n)| n.ends_with("::Root")).collect();
		for &(o, _) in &roots {
			for d in (0..0x200usize).step_by(4) {
				if o + d + 16 > len || learned.contains(&d) {
					continue;
				}
				let q = f32_quad(&buf, o + d);
				if q[0].abs() < 0.5 && q[1].abs() < 0.5 && (q[2] - w).abs() < 0.5 && (q[3] - h).abs() < 0.5 {
					learned.push(d);
				}
			}
		}
	}
	let mut learned = LEARNED.lock().unwrap().clone();
	let plausible = |q: [f32; 4]| {
		q.iter().all(|v| v.is_finite())
			&& q[2] >= 1.0
			&& q[3] >= 1.0
			&& q[0] >= -0.5
			&& q[1] >= -0.5
			&& q[0] + q[2] <= w + 0.5
			&& q[1] + q[3] <= h + 0.5
	};
	// try offsets in order of how many views they give a sensible rect
	let score = |d: usize| {
		found
			.iter()
			.filter(|&&(o, _)| o + d + 16 <= len && plausible(f32_quad(&buf, o + d)))
			.count()
	};
	learned.sort_by_key(|&d| std::cmp::Reverse(score(d)));
	let mut views: Vec<ViewRect> = found
		.iter()
		.filter_map(|&(o, name)| {
			learned
				.iter()
				.filter(|&&d| o + d + 16 <= len)
				.map(|&d| f32_quad(&buf, o + d))
				.find(|&q| plausible(q))
				.map(|rect| ViewRect { name, depth: 0, rect })
		})
		.collect();
	// stale duplicates from earlier frames: keep one per (name, rect)
	views.sort_by(|a, b| a.name.cmp(b.name).then(a.rect.partial_cmp(&b.rect).unwrap_or(std::cmp::Ordering::Equal)));
	views.dedup_by(|a, b| a.name == b.name && a.rect == b.rect);
	// nesting from containment
	let rects: Vec<[f32; 4]> = views.iter().map(|v| v.rect).collect();
	for v in &mut views {
		v.depth = rects.iter().filter(|&&r| r != v.rect && contains(r, v.rect)).count();
	}
	status(
		true,
		format!("tracking {} views via element arena (bounds offsets {:?})", views.len(), learned),
	);
	views
}

/// Views of the current frame (cached briefly; scanned on demand).
pub fn snapshot() -> Arc<Vec<ViewRect>> {
	if let Some((t, v)) = CACHE.lock().unwrap().as_ref() {
		if t.elapsed() < std::time::Duration::from_millis(250) {
			return v.clone();
		}
	}
	let v = Arc::new(crate::platform::on_main(scan_views));
	*CACHE.lock().unwrap() = Some((std::time::Instant::now(), v.clone()));
	v
}

/// Innermost view containing the point (window coords).
pub fn view_at(snap: &[ViewRect], x: f32, y: f32) -> Option<&'static str> {
	snap.iter()
		.filter(|v| x >= v.rect[0] && y >= v.rect[1] && x < v.rect[0] + v.rect[2] && y < v.rect[1] + v.rect[3])
		.max_by_key(|v| (v.depth, -(v.rect[2] * v.rect[3]) as i64))
		.map(|v| v.name)
}
