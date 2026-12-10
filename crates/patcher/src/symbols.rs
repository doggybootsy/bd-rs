//! `bd symbols`: give a stripped Phoenix build the function names BD hooks by.
//!
//! BD finds GPUI functions by name in Phoenix's orphaned export trie
//! (`betterdiscord::apple::symbols`). Some builds ship without it. For those,
//! functions are matched against a build that has names (the reference) by the
//! shape of their code, and the names that match are written as an export
//! trie in the same format. The patcher copies it into the clone as
//! `Contents/Resources/bd-symbols.trie`; the runtime reads it when the binary
//! has no trie of its own.
//!
//! Matching, in order (a match must be unique in both builds):
//! 1. **exact**: the first 32 instructions (fewer for short functions), with
//!    branch, `adrp`/`adr`, literal-load and page-offset immediates masked
//!    (those move whenever anything else moves);
//! 2. **coarse**: also field offsets of loads/stores, `mov` immediates and
//!    compare immediates masked (struct layouts change between builds);
//! 3. **calls**: when a matched function's whole body has the same shape in
//!    both builds, its n-th call goes to the same function in both.
//!
//! Nothing here is trusted blindly at runtime: every hook still checks the
//! code it lands on, as it does with real names.

use crate::macho_file::MachO;
use anyhow::{Context, Result, bail};
use betterdiscord::apple::symbols::{self, SymbolTable};
use std::collections::HashMap;
use std::path::Path;

/// Instructions in a fingerprint.
const WINDOW: usize = 32;

/// Branch targets, `adrp`/`adr` pages, literal loads and `add` page offsets
/// masked: what changes when code or data elsewhere moves.
fn exact(w: u32) -> u32 {
	if w & 0x7c00_0000 == 0x1400_0000 {
		return w & 0xfc00_0000; // b / bl
	}
	if w & 0x1f00_0000 == 0x1000_0000 {
		return w & 0x9f00_001f; // adr / adrp
	}
	if w & 0xff00_0010 == 0x5400_0000 {
		return w & 0xff00_001f; // b.cond
	}
	if w & 0x7e00_0000 == 0x3400_0000 {
		return w & 0xff00_001f; // cbz / cbnz
	}
	if w & 0x7e00_0000 == 0x3600_0000 {
		return w & 0xfff8_001f; // tbz / tbnz
	}
	if w & 0x3b00_0000 == 0x1800_0000 {
		return w & 0xff00_001f; // ldr (literal)
	}
	if w & 0x7f80_0000 == 0x1100_0000 {
		return w & 0xffc0_03ff; // add (immediate): page offsets after adrp
	}
	w
}

/// [`exact`] plus field offsets and constants masked: what changes when a
/// struct's layout changes.
fn coarse(w: u32) -> u32 {
	let w = exact(w);
	if w & 0x3b00_0000 == 0x3900_0000 {
		return w & 0xffc0_03ff; // ldr/str (unsigned offset)
	}
	if w & 0x3b20_0c00 == 0x3800_0400 || w & 0x3b20_0c00 == 0x3800_0c00 {
		return w & 0xffe0_0fff; // ldr/str (pre/post-index)
	}
	if w & 0x3a00_0000 == 0x2800_0000 {
		return w & 0xffc0_7fff; // ldp/stp
	}
	if w & 0x1f80_0000 == 0x1280_0000 {
		return w & 0xff80_001f; // movn / movz / movk
	}
	if w & 0x7f00_0000 == 0x7100_0000 || w & 0x7f00_0000 == 0x3100_0000 {
		return w & 0xffc0_03ff; // cmp / cmn (immediate)
	}
	w
}

fn mix(h: u64, v: u64) -> u64 {
	(h.rotate_left(5) ^ v).wrapping_mul(0x51_7cc1_b727_220a_95)
}

/// Constant data a function's code points at, keyed by content so the same
/// constant has the same key in both builds.
struct Consts<'a> {
	m: &'a MachO,
	/// read-only data in `__TEXT` (strings, constants): (start, end)
	text: Vec<(u64, u64)>,
	/// `__DATA_CONST`: (start, end)
	data: Vec<(u64, u64)>,
	rebases: HashMap<u64, u64>,
}

fn hash_bytes(b: &[u8]) -> u64 {
	b.iter().fold(mix(7, b.len() as u64), |h, &x| mix(h, x as u64))
}

impl<'a> Consts<'a> {
	fn new(m: &'a MachO) -> Consts<'a> {
		let range = |seg: &str, skip: &[&str]| -> Vec<(u64, u64)> {
			m.sections
				.iter()
				.filter(|s| s.seg == seg && !skip.contains(&s.name.as_str()))
				.map(|s| (s.addr, s.addr + s.size))
				.collect()
		};
		Consts {
			m,
			text: range(
				"__TEXT",
				&["__text", "__stubs", "__stub_helper", "__unwind_info", "__eh_frame", "__auth_stubs"],
			),
			data: range("__DATA_CONST", &["__got", "__auth_got"]),
			rebases: m.rebases().into_iter().collect(),
		}
	}

	fn within(r: &[(u64, u64)], a: u64) -> bool {
		r.iter().any(|&(s, e)| a >= s && a < e)
	}

	/// (exact, loose) key of the constant at `t`:
	/// - a struct starting with a `&str` (a panic `Location`: file, line,
	///   column): the string, plus the next 8 bytes in the exact key;
	/// - a pointer to read-only bytes: their first 16;
	/// - read-only bytes: up to 16, to the first NUL (at least 4).
	fn key(&self, t: u64) -> Option<(u64, u64)> {
		if Self::within(&self.data, t) {
			let p = *self.rebases.get(&t)?;
			if !Self::within(&self.text, p) {
				return None;
			}
			let len = u64::from_le_bytes(self.m.bytes_at(t + 8, 8)?.try_into().ok()?);
			if (1..4096).contains(&len) {
				let h = hash_bytes(self.m.bytes_at(p, len as usize)?);
				let tail = u64::from_le_bytes(self.m.bytes_at(t + 16, 8)?.try_into().ok()?);
				return Some((mix(h, tail), h));
			}
			let h = hash_bytes(self.m.bytes_at(p, 16)?);
			return Some((h, h));
		}
		if Self::within(&self.text, t) {
			let b = self.m.bytes_at(t, 16)?;
			let b = &b[..b.iter().position(|&c| c == 0).unwrap_or(16)];
			if b.len() < 4 {
				return None;
			}
			let h = hash_bytes(b);
			return Some((h, h));
		}
		None
	}

	/// Keys of every constant the function at `s` reaches with `adrp` +
	/// `add`, combined (sorted, deduplicated) into one exact and one loose hash.
	fn signature(&self, s: u64, size: u64) -> (u64, u64) {
		let n = (size as usize / 4).min(16 << 10);
		let Some(words) = self.m.words(s, n) else { return (0, 0) };
		let mut page = [u64::MAX; 32];
		let (mut ex, mut lo) = (vec![], vec![]);
		for (k, w) in words.enumerate() {
			let pc = s + 4 * k as u64;
			if w & 0x9f00_0000 == 0x9000_0000 {
				let imm = (((w >> 29) & 3) | (((w >> 5) & 0x7_ffff) << 2)) as u64;
				let imm = ((imm << 43) as i64 >> 43) << 12;
				page[(w & 31) as usize] = (pc & !0xfff).wrapping_add_signed(imm);
			} else if w & 0xffc0_0000 == 0x9100_0000 {
				let src = ((w >> 5) & 31) as usize;
				if page[src] != u64::MAX {
					let t = page[src] + ((w >> 10) & 0xfff) as u64;
					if let Some((e, l)) = self.key(t) {
						ex.push(e);
						lo.push(l);
					}
					page[src] = u64::MAX;
				}
			}
		}
		let fold = |mut v: Vec<u64>| {
			if v.is_empty() {
				return 0;
			}
			v.sort_unstable();
			v.dedup();
			v.iter().fold(mix(11, v.len() as u64), |h, &x| mix(h, x)) | 1
		};
		(fold(ex), fold(lo))
	}
}

/// Rust vtables in constant data: a pointer to a function (drop), a size, a
/// power-of-two alignment, then pointers to functions (the methods), up to
/// the next thing that isn't one (or the next vtable's start).
fn find_vtables(m: &MachO, starts: &[u64]) -> (Vec<u64>, Vec<Vec<u32>>) {
	let reb: HashMap<u64, u64> = m.rebases().into_iter().collect();
	let func = |a: u64| reb.get(&a).and_then(|t| starts.binary_search(t).ok()).map(|i| i as u32);
	let plain = |a: u64| {
		if reb.contains_key(&a) {
			None
		} else {
			m.bytes_at(a, 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()))
		}
	};
	let head =
		|a: u64| func(a).is_some() && plain(a + 8).is_some_and(|s| s < 1 << 32) && plain(a + 16).is_some_and(|al| al.is_power_of_two() && al <= 4096);
	let mut addrs: Vec<u64> = reb.keys().copied().collect();
	addrs.sort_unstable();
	let (mut at, mut out) = (vec![], vec![]);
	for &a in &addrs {
		if !head(a) {
			continue;
		}
		let mut v = vec![func(a).unwrap()];
		let mut k = a + 24;
		while let Some(f) = func(k) {
			if head(k) {
				break;
			}
			v.push(f);
			k += 8;
		}
		if v.len() >= 2 {
			at.push(a);
			out.push(v);
		}
	}
	(at, out)
}

/// Addresses the function at `s` forms with `adrp` + `add`, in order.
fn adrp_add_targets(m: &MachO, s: u64, size: u64) -> Vec<u64> {
	let n = (size as usize / 4).min(16 << 10);
	let Some(words) = m.words(s, n) else { return vec![] };
	let mut page = [u64::MAX; 32];
	let mut out = vec![];
	for (k, w) in words.enumerate() {
		let pc = s + 4 * k as u64;
		if w & 0x9f00_0000 == 0x9000_0000 {
			let imm = (((w >> 29) & 3) | (((w >> 5) & 0x7_ffff) << 2)) as u64;
			let imm = ((imm << 43) as i64 >> 43) << 12;
			page[(w & 31) as usize] = (pc & !0xfff).wrapping_add_signed(imm);
		} else if w & 0xffc0_0000 == 0x9100_0000 {
			let src = ((w >> 5) & 31) as usize;
			if page[src] != u64::MAX {
				out.push(page[src] + ((w >> 10) & 0xfff) as u64);
				page[src] = u64::MAX;
			}
		}
	}
	out
}

/// Histogram intersection over the larger total: 1 for the same mix and size.
fn similarity(a: &[u16; 256], b: &[u16; 256]) -> f64 {
	let (mut both, mut ta, mut tb) = (0u64, 0u64, 0u64);
	for k in 0..256 {
		both += a[k].min(b[k]) as u64;
		ta += a[k] as u64;
		tb += b[k] as u64;
	}
	both as f64 / ta.max(tb).max(1) as f64
}

/// The functions of one build: starts, sizes and fingerprints.
struct Funcs<'a> {
	m: &'a MachO,
	starts: Vec<u64>,
	sizes: Vec<u64>,
	exact: Vec<u64>,
	coarse: Vec<u64>,
	/// [`exact`] / [`coarse`] over the whole body (up to 4096 instructions)
	body_exact: Vec<u64>,
	body_coarse: Vec<u64>,
	/// what the function's constants say (see [`data_keys`]): hash of the
	/// sorted keys, exact (with panic line/column) and loose; 0 = none
	data_exact: Vec<u64>,
	data_loose: Vec<u64>,
	/// call graph (direct calls and tail calls), as index ranges into `edges`
	callees: Csr,
	callers: Csr,
	/// Rust vtables (`[drop, size, align, methods…]`): the function index of
	/// each function slot (drop, then methods)
	vtables: Vec<Vec<u32>>,
	/// vtables each function's code points at, in code order
	vt_refs: Csr,
}

/// Adjacency lists, packed: node `i`'s are `edges[at[i]..at[i + 1]]`.
struct Csr {
	at: Vec<u32>,
	edges: Vec<u32>,
}

impl Csr {
	fn of(&self, i: usize) -> &[u32] {
		&self.edges[self.at[i] as usize..self.at[i + 1] as usize]
	}

	fn from_pairs(n: usize, pairs: &mut [(u32, u32)]) -> Csr {
		pairs.sort_unstable();
		let mut at = vec![0u32; n + 1];
		for &(a, _) in pairs.iter() {
			at[a as usize + 1] += 1;
		}
		for i in 0..n {
			at[i + 1] += at[i];
		}
		Csr {
			at,
			edges: pairs.iter().map(|p| p.1).collect(),
		}
	}
}

impl<'a> Funcs<'a> {
	fn new(m: &'a MachO) -> Result<Funcs<'a>> {
		let text = m.section("__TEXT", "__text").context("no __text section")?;
		let end = text.addr + text.size;
		let mut starts: Vec<u64> = m.function_starts.iter().copied().filter(|&a| a >= text.addr && a < end).collect();
		starts.sort_unstable();
		starts.dedup();
		if starts.is_empty() {
			bail!("no LC_FUNCTION_STARTS");
		}
		let sizes: Vec<u64> = starts
			.iter()
			.enumerate()
			.map(|(i, &s)| starts.get(i + 1).copied().unwrap_or(end) - s)
			.collect();
		let cap = starts.len();
		let (mut ex, mut co, mut bex, mut bco) = (
			Vec::with_capacity(cap),
			Vec::with_capacity(cap),
			Vec::with_capacity(cap),
			Vec::with_capacity(cap),
		);
		for (&s, &size) in starts.iter().zip(&sizes) {
			let n = (size as usize / 4).min(4096);
			let (mut a, mut b) = (mix(0, n.min(WINDOW) as u64), mix(1, n.min(WINDOW) as u64));
			let (mut c, mut d) = (mix(2, n as u64), mix(3, n as u64));
			for (k, w) in m.words(s, n).into_iter().flatten().enumerate() {
				let (e, f) = (exact(w) as u64, coarse(w) as u64);
				if k < WINDOW {
					a = mix(a, e);
					b = mix(b, f);
				}
				c = mix(c, e);
				d = mix(d, f);
			}
			ex.push(a);
			co.push(b);
			bex.push(c);
			bco.push(d);
		}
		let mut pairs: Vec<(u32, u32)> = vec![];
		for (i, (&s, &size)) in starts.iter().zip(&sizes).enumerate() {
			let n = (size as usize / 4).min(64 << 10);
			let mut mine: Vec<u32> = vec![];
			for (k, w) in m.words(s, n).into_iter().flatten().enumerate() {
				if w & 0x7c00_0000 != 0x1400_0000 {
					continue;
				}
				let t = (s + 4 * k as u64).wrapping_add_signed((((w << 6) as i32) >> 4) as i64);
				if let Ok(c) = starts.binary_search(&t)
					&& c != i
				{
					mine.push(c as u32);
				}
			}
			// functions whose address it takes (callbacks, `AnyView`'s render
			// pointer, …): as good a link as a call
			if std::env::var_os("BD_SYMBOLS_NO_FNREFS").is_none() {
				for t in adrp_add_targets(m, s, size) {
					if let Ok(c) = starts.binary_search(&t)
						&& c != i
					{
						mine.push(c as u32);
					}
				}
			}
			mine.sort_unstable();
			mine.dedup();
			pairs.extend(mine.into_iter().map(|c| (i as u32, c)));
		}
		let consts = Consts::new(m);
		let (mut dex, mut dlo) = (Vec::with_capacity(cap), Vec::with_capacity(cap));
		for (&s, &size) in starts.iter().zip(&sizes) {
			let (e, l) = consts.signature(s, size);
			dex.push(e);
			dlo.push(l);
		}
		let (vt_at, vtables) = find_vtables(m, &starts);
		let mut refs: Vec<(u32, u32)> = vec![];
		for (i, (&s, &size)) in starts.iter().zip(&sizes).enumerate() {
			let mut seen = vec![];
			for t in adrp_add_targets(m, s, size) {
				if let Ok(v) = vt_at.binary_search(&t)
					&& !seen.contains(&v)
				{
					seen.push(v);
					refs.push((i as u32, v as u32));
				}
			}
		}
		// (keep each function's references in code order: from_pairs sorts by
		// (function, vtable), so order by position instead)
		let vt_refs = {
			let n = starts.len();
			let mut at = vec![0u32; n + 1];
			for &(a, _) in &refs {
				at[a as usize + 1] += 1;
			}
			for i in 0..n {
				at[i + 1] += at[i];
			}
			Csr {
				at,
				edges: refs.iter().map(|r| r.1).collect(),
			}
		};
		let callees = Csr::from_pairs(starts.len(), &mut pairs);
		let mut rev: Vec<(u32, u32)> = pairs.iter().map(|&(a, b)| (b, a)).collect();
		let callers = Csr::from_pairs(starts.len(), &mut rev);
		Ok(Funcs {
			m,
			starts,
			sizes,
			exact: ex,
			coarse: co,
			body_exact: bex,
			body_coarse: bco,
			data_exact: dex,
			data_loose: dlo,
			callees,
			callers,
			vtables,
			vt_refs,
		})
	}

	/// Instruction mix of a function (top byte of each instruction).
	fn histogram(&self, i: usize) -> [u16; 256] {
		let mut h = [0u16; 256];
		let n = (self.sizes[i] as usize / 4).min(16 << 10);
		for w in self.m.words(self.starts[i], n).into_iter().flatten() {
			let b = (coarse(w) >> 24) as usize;
			h[b] = h[b].saturating_add(1);
		}
		h
	}

	fn index_of(&self, addr: u64) -> Option<usize> {
		self.starts.binary_search(&addr).ok()
	}

	/// fingerprint → (how many functions have it, the first one)
	fn census(fps: &[u64]) -> HashMap<u64, (u32, usize)> {
		let mut m: HashMap<u64, (u32, usize)> = HashMap::with_capacity(fps.len());
		for (i, &f) in fps.iter().enumerate() {
			m.entry(f).and_modify(|e| e.0 += 1).or_insert((1, i));
		}
		m
	}

	/// Targets of the function's direct calls and tail calls, in order, if
	/// its whole body has the same shape (`exact`) as `other`'s.
	fn calls_if_same_body(&self, i: usize, other: &Funcs, j: usize) -> Option<(Vec<u64>, Vec<u64>)> {
		let (size, osize) = (self.sizes[i], other.sizes[j]);
		if size != osize || size > 64 << 10 {
			return None;
		}
		let n = size as usize / 4;
		let (a, b) = (self.starts[i], other.starts[j]);
		let (mut ca, mut cb) = (vec![], vec![]);
		for (k, (x, y)) in self.m.words(a, n)?.zip(other.m.words(b, n)?).enumerate() {
			if exact(x) != exact(y) {
				return None;
			}
			if x & 0x7c00_0000 == 0x1400_0000 {
				let t = |w: u32, at: u64| at.wrapping_add_signed((((w << 6) as i32) >> 4) as i64);
				ca.push(t(x, a + 4 * k as u64));
				cb.push(t(y, b + 4 * k as u64));
			}
		}
		Some((ca, cb))
	}
}

/// How a function was matched (for the report).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum How {
	Body,
	Exact,
	Coarse,
	Calls,
	Order,
	Graph,
	/// one of several identical functions the target's linker folded into one
	Fold,
	/// the constants it uses (strings, panic locations)
	Data,
	/// the same slot of a matched vtable
	Vtable,
}
const HOWS: [How; 9] = [
	How::Vtable,
	How::Body,
	How::Exact,
	How::Coarse,
	How::Calls,
	How::Order,
	How::Graph,
	How::Fold,
	How::Data,
];

struct Matcher<'a, 'b> {
	old: &'a Funcs<'b>,
	new: &'a Funcs<'b>,
	/// old function index → (new function index, how)
	map: HashMap<usize, (usize, How)>,
	taken: Vec<bool>,
}

impl Matcher<'_, '_> {
	fn add(&mut self, i: usize, j: usize, how: How) -> bool {
		if self.map.contains_key(&i) || self.taken[j] {
			return false;
		}
		self.taken[j] = true;
		self.map.insert(i, (j, how));
		true
	}

	/// Pair functions whose fingerprint is unique in both builds.
	fn unique(&mut self, o: &[u64], n: &[u64], how: How) {
		let (oc, nc) = (Funcs::census(o), Funcs::census(n));
		for (i, f) in o.iter().enumerate() {
			if *f != 0
				&& oc[f].0 == 1
				&& let Some(&(1, j)) = nc.get(f)
			{
				self.add(i, j, how);
			}
		}
	}

	/// Calls of matched functions with identical bodies: the n-th call goes
	/// to the same function in both builds (all votes must agree).
	fn calls(&mut self, mut work: Vec<(usize, usize)>) {
		let mut vote: HashMap<usize, Option<usize>> = HashMap::new();
		while !work.is_empty() {
			for (i, j) in std::mem::take(&mut work) {
				let Some((ca, cb)) = self.old.calls_if_same_body(i, self.new, j) else {
					continue;
				};
				for (ta, tb) in ca.into_iter().zip(cb) {
					let (Some(ti), Some(tj)) = (self.old.index_of(ta), self.new.index_of(tb)) else {
						continue;
					};
					if self.map.contains_key(&ti) {
						continue;
					}
					vote.entry(ti)
						.and_modify(|v| {
							if *v != Some(tj) {
								*v = None;
							}
						})
						.or_insert(Some(tj));
				}
			}
			let mut votes: Vec<(usize, Option<usize>)> = vote.drain().collect();
			votes.sort_unstable();
			for (ti, v) in votes {
				if let Some(tj) = v
					&& self.add(ti, tj, How::Calls)
				{
					work.push((ti, tj));
				}
			}
		}
	}

	/// Did the target's linker fold identical functions (ICF)? Then groups
	/// of identical bodies in the reference mostly have one copy in the
	/// target, rather than as many as before.
	fn folded(&self) -> bool {
		let (oc, nc) = (Funcs::census(&self.old.body_exact), Funcs::census(&self.new.body_exact));
		let (mut one, mut same) = (0usize, 0usize);
		for (f, &(k, _)) in &oc {
			match nc.get(f) {
				Some(&(1, _)) if k >= 2 => one += 1,
				Some(&(n, _)) if k >= 2 && n == k => same += 1,
				_ => {}
			}
		}
		one > same
	}

	/// Under ICF: every function of a group of identical bodies in the
	/// reference → the one copy left in the target (both builds agree the
	/// group's members are interchangeable).
	fn fold(&mut self) -> usize {
		let (oc, nc) = (Funcs::census(&self.old.body_exact), Funcs::census(&self.new.body_exact));
		let mut n = 0;
		for (i, f) in self.old.body_exact.iter().enumerate() {
			if oc[f].0 >= 2
				&& let Some(&(1, j)) = nc.get(f)
				&& !self.map.contains_key(&i)
				&& self.old.sizes[i] >= 16
			{
				self.map.insert(i, (j, How::Fold));
				self.taken[j] = true;
				n += 1;
			}
		}
		n
	}

	/// Is the match old i → new j backed by a neighbour (within `R` functions
	/// in the old build) that moved the same way (within `R` in the new one)?
	fn supported(&self, i: usize, j: usize) -> bool {
		const R: usize = 4;
		(i.saturating_sub(R)..=i + R).any(|a| {
			a != i
				&& self.map.get(&a).is_some_and(|&(b, _)| {
					let (da, db) = (a as i64 - i as i64, b as i64 - j as i64);
					db.signum() == da.signum() && (db - da).abs() <= R as i64
				})
		})
	}

	/// Drop matches of functions shorter than `min_size` bytes that no
	/// neighbour backs: a short function that changed in the new build can
	/// leave an unrelated one with its old shape. Returns how many went.
	fn prune(&mut self, min_size: u64) -> usize {
		let weak: Vec<(usize, usize)> = self
			.map
			.iter()
			.filter(|&(&i, &(j, how))| how != How::Data && self.old.sizes[i] < min_size && !self.supported(i, j))
			.map(|(&i, &(j, _))| (i, j))
			.collect();
		for &(i, j) in &weak {
			self.map.remove(&i);
			self.taken[j] = false;
		}
		weak.len()
	}

	/// The function in `to` whose matched callees and callers best agree
	/// with `i`'s in `from` (through `map`): (candidate, votes, evidence).
	/// `None` unless the best is clear: at least two votes, half the
	/// evidence, and more than the runner-up.
	fn best_by_graph(from: &Funcs, to: &Funcs, i: usize, map: &dyn Fn(usize) -> Option<usize>, free: &dyn Fn(usize) -> bool) -> Option<usize> {
		/// callees with more callers than this (allocators, drops) say little
		const FANOUT: usize = 64;
		let mut votes: HashMap<u32, u32> = HashMap::new();
		let mut evidence = 0u32;
		for (mine, theirs) in [(&from.callees, &to.callers), (&from.callers, &to.callees)] {
			for &c in mine.of(i) {
				let Some(cj) = map(c as usize) else { continue };
				let near = theirs.of(cj);
				if near.len() > FANOUT {
					continue;
				}
				evidence += 1;
				for &g in near {
					if free(g as usize) {
						*votes.entry(g).or_default() += 1;
					}
				}
			}
		}
		let top = votes.values().copied().max().unwrap_or(0);
		if top < 2 || top * 2 < evidence {
			return None;
		}
		let mut tied: Vec<usize> = votes.iter().filter(|e| *e.1 == top).map(|e| *e.0 as usize).collect();
		tied.sort_unstable();
		let size_ok = |g: usize| {
			let (a, b) = (from.sizes[i] as f64, to.sizes[g] as f64);
			a / b < 4.0 && b / a < 4.0
		};
		let g = match tied[..] {
			[g] => g,
			// look-alike neighbours (`Drawable<Div>` and `Drawable<Stateful<Div>>`
			// call the same helpers): the one whose code is clearly closest
			_ if tied.len() <= 8 => {
				let me = from.histogram(i);
				let mut sims: Vec<(f64, usize)> = tied.iter().map(|&g| (similarity(&me, &to.histogram(g)), g)).collect();
				sims.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
				if sims[0].0 < 0.75 || sims[0].0 - sims[1].0 < 0.1 {
					return None;
				}
				sims[0].1
			}
			_ => return None,
		};
		size_ok(g).then_some(g)
	}

	/// Vtables: an old and a new vtable of the same length whose matched
	/// slots agree (at least two, none disagreeing, no other new vtable as
	/// good) are the same; their other slots then match too.
	fn vtables(&mut self) -> Vec<(usize, usize)> {
		/// a (slot, function) in more vtables than this says little
		const FANOUT: usize = 16;
		let mut index: HashMap<(usize, u32), Vec<u32>> = HashMap::new();
		for (w, v) in self.new.vtables.iter().enumerate() {
			for (k, &f) in v.iter().enumerate() {
				index.entry((k, f)).or_default().push(w as u32);
			}
		}
		let mut added = vec![];
		for v in &self.old.vtables {
			if v.iter().all(|&f| self.map.contains_key(&(f as usize))) {
				continue;
			}
			let mut votes: HashMap<u32, u32> = HashMap::new();
			for (k, &f) in v.iter().enumerate() {
				let Some(&(j, _)) = self.map.get(&(f as usize)) else { continue };
				let Some(ws) = index.get(&(k, j as u32)) else { continue };
				if ws.len() > FANOUT {
					continue;
				}
				for &w in ws {
					if self.new.vtables[w as usize].len() == v.len() {
						*votes.entry(w).or_default() += 1;
					}
				}
			}
			let top = votes.values().copied().max().unwrap_or(0);
			let best: Vec<u32> = votes.iter().filter(|e| *e.1 == top).map(|e| *e.0).collect();
			if top < 2 || best.len() != 1 {
				continue;
			}
			let w = &self.new.vtables[best[0] as usize];
			let agree = v
				.iter()
				.zip(w)
				.all(|(&f, &g)| self.map.get(&(f as usize)).is_none_or(|&(j, how)| j == g as usize || how == How::Fold));
			if !agree {
				continue;
			}
			for (&f, &g) in v.iter().zip(w) {
				if self.add(f as usize, g as usize, How::Vtable) {
					added.push((f as usize, g as usize));
				}
			}
		}
		added
	}

	/// Vtables by the code that uses them: matched functions that point at
	/// the same number of vtables vote, position by position, for which new
	/// vtable each old one is. A clear winner (2+ votes, 2/3 of them) is the
	/// same vtable; its slots then match ([`Self::slots`]).
	fn vtable_refs(&mut self) -> Vec<(usize, usize)> {
		let mut votes: HashMap<u32, HashMap<u32, u32>> = HashMap::new();
		let mut pairs: Vec<(usize, usize)> = self.map.iter().filter(|e| e.1.1 != How::Fold).map(|(&i, &(j, _))| (i, j)).collect();
		pairs.sort_unstable();
		let (mut same, mut differ) = (0, 0);
		for (i, j) in pairs {
			let (a, b) = (self.old.vt_refs.of(i), self.new.vt_refs.of(j));
			if a.is_empty() && b.is_empty() {
				continue;
			}
			if a.len() != b.len() {
				differ += 1;
				continue;
			}
			same += 1;
			for (&x, &y) in a.iter().zip(b) {
				*votes.entry(x).or_default().entry(y).or_default() += 1;
			}
		}
		let mut chosen: Vec<(u32, u32, u32)> = vec![]; // (old, new, votes)
		for (x, ys) in &votes {
			let total: u32 = ys.values().sum();
			let (&y, &top) = ys.iter().max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0))).unwrap();
			// (one vote is enough when it's the only one: a vtable used by one
			// function, like `AnyElement::new::<Div>`'s)
			if (top >= 2 && top * 3 >= total * 2) || (top == total) {
				chosen.push((*x, y, top));
			}
		}
		// one old per new: the best-backed
		chosen.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
		let mut used = std::collections::HashSet::new();
		chosen.retain(|c| used.insert(c.1));
		chosen.sort_unstable();
		let pairs: Vec<(usize, usize)> = chosen.iter().map(|c| (c.0 as usize, c.1 as usize)).collect();
		if std::env::var_os("BD_SYMBOLS_VT").is_some() {
			eprintln!("vtable refs: {same} pairs vote, {differ} differ in count; {} vtables chosen", pairs.len());
		}
		self.slots(&pairs)
	}

	/// Match the slots of matched vtables (old index, new index). Same
	/// length: slot by slot. One slot more or fewer (a trait method added
	/// or removed): where it went is read from slots already matched in this
	/// vtable, or else from what most such vtable pairs of these lengths say.
	fn slots(&mut self, vts: &[(usize, usize)]) -> Vec<(usize, usize)> {
		// gap position votes per (old len, new len)
		let mut gap_votes: HashMap<(usize, usize), HashMap<usize, u32>> = HashMap::new();
		let gap_of = |m: &Self, v: &[u32], w: &[u32]| -> Option<usize> {
			// slots before the gap keep their index; after it they shift by one
			let (mut lo, mut hi) = (1usize, v.len().min(w.len()));
			let shift_new = w.len() > v.len();
			for (k, &f) in v.iter().enumerate() {
				let Some(&(j, how)) = m.map.get(&(f as usize)) else { continue };
				if how == How::Fold {
					continue;
				}
				let l = w.iter().position(|&g| g as usize == j)?;
				if l == k {
					lo = lo.max(k + 1);
				} else if (shift_new && l == k + 1) || (!shift_new && l + 1 == k) {
					hi = hi.min(if shift_new { k } else { l });
				} else {
					return None;
				}
			}
			(lo == hi).then_some(lo)
		};
		for &(a, b) in vts {
			let (v, w) = (&self.old.vtables[a], &self.new.vtables[b]);
			if v.len().abs_diff(w.len()) == 1
				&& let Some(g) = gap_of(self, v, w)
			{
				*gap_votes.entry((v.len(), w.len())).or_default().entry(g).or_default() += 1;
			}
		}
		let usual: HashMap<(usize, usize), usize> = gap_votes
			.iter()
			.filter_map(|(k, gs)| {
				let total: u32 = gs.values().sum();
				let (&g, &n) = gs.iter().max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))?;
				(n >= 3 && n * 4 >= total * 3).then_some((*k, g))
			})
			.collect();
		let mut added = vec![];
		for &(a, b) in vts {
			let (v, w) = (self.old.vtables[a].clone(), self.new.vtables[b].clone());
			let pairs: Vec<(u32, u32)> = if v.len() == w.len() {
				v.iter().copied().zip(w.iter().copied()).collect()
			} else if v.len().abs_diff(w.len()) == 1 {
				let Some(g) = gap_of(self, &v, &w).or_else(|| usual.get(&(v.len(), w.len())).copied()) else {
					continue;
				};
				if w.len() > v.len() {
					v.iter().enumerate().map(|(k, &f)| (f, w[if k < g { k } else { k + 1 }])).collect()
				} else {
					v.iter()
						.enumerate()
						.filter(|&(k, _)| k != g)
						.map(|(k, &f)| (f, w[if k < g { k } else { k - 1 }]))
						.collect()
				}
			} else {
				continue;
			};
			for (f, g) in pairs {
				if self.add(f as usize, g as usize, How::Vtable) {
					added.push((f as usize, g as usize));
				}
			}
		}
		added
	}

	/// Match by call graph: old i ↔ new j when each is the other's best
	/// candidate by matched neighbours.
	fn graph(&mut self) -> Vec<(usize, usize)> {
		// new → old; a folded copy (several old functions) answers nothing
		const NONE: usize = usize::MAX;
		const MANY: usize = usize::MAX - 1;
		let mut back = vec![NONE; self.new.starts.len()];
		for (&i, &(j, _)) in &self.map {
			back[j] = if back[j] == NONE { i } else { MANY };
		}
		let fwd = |c: usize| self.map.get(&c).filter(|m| m.1 != How::Fold).map(|m| m.0);
		let rev = |c: usize| (back[c] < MANY).then_some(back[c]);
		let mut found = vec![];
		for i in 0..self.old.starts.len() {
			if self.map.contains_key(&i) {
				continue;
			}
			let Some(j) = Self::best_by_graph(self.old, self.new, i, &fwd, &|g| !self.taken[g]) else {
				continue;
			};
			let Some(i2) = Self::best_by_graph(self.new, self.old, j, &rev, &|g| !self.map.contains_key(&g)) else {
				continue;
			};
			if i2 == i {
				found.push((i, j));
			}
		}
		found.retain(|&(i, j)| self.add(i, j, How::Graph));
		found
	}

	/// Link order is kept between builds: between two matched neighbours
	/// (old i→j, old k→l, nothing matched in between) with the same number of
	/// functions in between, pair them in order where sizes and coarse shapes
	/// agree.
	fn order(&mut self) -> Vec<(usize, usize)> {
		let mut anchors: Vec<(usize, usize)> = self.map.iter().map(|(&i, &(j, _))| (i, j)).collect();
		anchors.sort_unstable();
		let mut added = vec![];
		for w in anchors.windows(2) {
			let ((i, j), (k, l)) = (w[0], w[1]);
			if l <= j || k - i != l - j || k - i < 2 {
				continue;
			}
			// (look-alikes in one gap can swap places between builds, but
			// requiring them to be unique in the gap loses far more right
			// matches than wrong ones: 2208→2233, ~40k right vs ~400 wrong)
			for d in 1..k - i {
				let (a, b) = (i + d, j + d);
				if self.old.sizes[a] == self.new.sizes[b] && self.old.coarse[a] == self.new.coarse[b] && self.add(a, b, How::Order) {
					added.push((a, b));
				}
			}
		}
		added
	}
}

/// Old function index → (new function index, how).
fn match_functions(old: &Funcs, new: &Funcs) -> HashMap<usize, (usize, How)> {
	let mut m = Matcher {
		old,
		new,
		map: HashMap::new(),
		taken: vec![false; new.starts.len()],
	};
	m.unique(&old.body_exact, &new.body_exact, How::Body);
	m.unique(&old.exact, &new.exact, How::Exact);
	m.unique(&old.body_coarse, &new.body_coarse, How::Body);
	m.unique(&old.coarse, &new.coarse, How::Coarse);
	if std::env::var_os("BD_SYMBOLS_NO_DATA").is_none() {
		m.unique(&old.data_exact, &new.data_exact, How::Data);
		if std::env::var_os("BD_SYMBOLS_NO_LOOSE").is_none() {
			m.unique(&old.data_loose, &new.data_loose, How::Data);
		}
	}
	// (before propagation: a wrong seed spreads through calls and order)
	let pruned = m.prune(1024);
	if m.folded() {
		eprintln!("the target's linker folded identical functions: {} names share a copy", m.fold());
	}
	let mut work: Vec<(usize, usize)> = m.map.iter().map(|(&i, &(j, _))| (i, j)).collect();
	loop {
		let before = m.map.len();
		m.calls(work);
		work = m.order();
		if m.map.len() == before {
			work = m.vtables();
			work.extend(m.vtable_refs());
		}
		if m.map.len() == before {
			work = m.graph();
		}
		if m.map.len() == before {
			break;
		}
	}
	eprintln!("dropped {pruned} short matches no neighbour backs");
	m.map
}

/// Names the runtime hooks by (`runtime-desktop/src/macos/gpuitree.rs`),
/// reported one by one. Keep in step with it.
const KEY_NAMES: &[&str] = &[
	"<gpui::window::Window>::draw",
	"<gpui::elements::div::GroupHitboxes>::push",
	"<gpui_shared_string::SharedString as core::fmt::Display>::fmt",
	"<gpui::element::GlobalElementId as core::fmt::Display>::fmt",
	"<gpui::window::ElementId as core::fmt::Display>::fmt",
	"<gpui::window::Window>::refresh",
	"<gpui::window::Window>::content_mask",
	"<gpui::style::Style as gpui::taffy::ToTaffy<taffy::style::Style>>::to_taffy",
	"<gpui::style::Style as refineable::Refineable>::refine",
	"<hashbrown::map::HashMap<gpui::app::entity_map::EntityId, (), rustc_hash::FxBuildHasher>>::insert",
	"<gpui::window::Window>::text_style",
	"<gpui::style::TextStyle as refineable::Refineable>::refine",
	"<gpui::elements::div::Interactivity>::compute_style_internal",
	"<gpui::taffy::TaffyLayoutEngine>::request_layout",
	"<gpui::window::Window>::layout_bounds",
	"<gpui::scene::Scene>::insert_primitive::<gpui::scene::Quad>",
	"<gpui::scene::Scene>::insert_primitive::<gpui::scene::MonochromeSprite>",
	"<gpui::scene::Scene>::insert_primitive::<gpui::scene::PolychromeSprite>",
	"<gpui::scene::Scene>::insert_primitive::<gpui::scene::Primitive>",
	"<gpui::elements::div::Div as gpui::element::Element>::paint",
	"<gpui::elements::div::Div as gpui::element::Element>::request_layout",
	"<gpui::elements::div::Div as gpui::element::Element>::prepaint",
	"<gpui::elements::div::Stateful<gpui::elements::div::Div> as gpui::element::Element>::paint",
	"<gpui::elements::div::Stateful<gpui::elements::div::Div> as gpui::element::Element>::request_layout",
	"<gpui::elements::div::Stateful<gpui::elements::div::Div> as gpui::element::Element>::prepaint",
	"<gpui::elements::text::StyledText as gpui::element::Element>::request_layout",
	"<gpui::elements::text::StyledText as gpui::element::Element>::prepaint",
	"<gpui::elements::img::Img as gpui::element::Element>::request_layout",
	"<gpui::elements::svg::Svg as gpui::element::Element>::request_layout",
	"<gpui::view::ViewElement<gpui::view::AnyView> as gpui::element::Element>::request_layout",
	"<gpui::element::Drawable<gpui_shared_string::SharedString>>::request_layout",
	"<gpui::element::Drawable<gpui_shared_string::SharedString>>::prepaint",
];

fn table_counts(trie: &[u8]) -> [(&'static str, usize); 3] {
	[
		("render impls", SymbolTable::render_impls(trie).map(|v| v.len()).unwrap_or(0)),
		("element impls", SymbolTable::element_impls(trie).map(|v| v.len()).unwrap_or(0)),
		("drawable layouts", SymbolTable::drawable_layouts(trie).map(|v| v.len()).unwrap_or(0)),
	]
}

/// Match `target` against `reference` (both Phoenix executables) and write
/// the names found to `out`.
/// `reference_names`: names for a stripped reference (its own `.symbols`),
/// so each build can be named from the one before it.
pub fn generate(reference: &Path, reference_names: Option<&Path>, target: &Path, out: &Path) -> Result<()> {
	let t0 = std::time::Instant::now();
	let (rm, tm) = (MachO::open(reference)?, MachO::open(target)?);
	let given = match reference_names {
		Some(p) => Some(std::fs::read(p).with_context(|| format!("read {}", p.display()))?),
		None => None,
	};
	let rtrie = match &given {
		Some(t) => t.as_slice(),
		None => rm.exports_trie_bytes().context("the reference has no export trie")?,
	};
	let mut named: HashMap<u64, Vec<Vec<u8>>> = HashMap::new();
	symbols::walk(rtrie, |name, off| named.entry(rm.text_vm + off).or_default().push(name.to_vec()))
		.map_err(|e| anyhow::anyhow!("reference {}: {e}", reference.display()))?;
	let (old, new) = (Funcs::new(&rm)?, Funcs::new(&tm)?);
	eprintln!(
		"functions: reference {}, target {}; named in the reference: {}",
		old.starts.len(),
		new.starts.len(),
		named.len()
	);
	let map = match_functions(&old, &new);
	let by: Vec<String> = HOWS
		.iter()
		.map(|h| format!("{} {h:?}", map.values().filter(|v| v.1 == *h).count()))
		.collect();
	eprintln!(
		"matched {} functions ({}) in {:.1}s",
		map.len(),
		by.join(", "),
		t0.elapsed().as_secs_f64()
	);

	if std::env::var_os("BD_SYMBOLS_VT").is_some() {
		for (name, f) in [("old", &old), ("new", &new)] {
			let mut h: std::collections::BTreeMap<usize, usize> = Default::default();
			for v in &f.vtables {
				*h.entry(v.len()).or_default() += 1;
			}
			eprintln!("{name} vtables {}: {h:?}", f.vtables.len());
		}
	}
	if let Ok(want) = std::env::var("BD_SYMBOLS_WHY") {
		why(&rm, rtrie, &old, &new, &map, &want);
	}
	let mut entries: Vec<(Vec<u8>, u64)> = vec![];
	let mut entry_how: Vec<How> = vec![];
	let (mut named_funcs, mut named_matched) = (0, 0);
	for (&addr, names) in &named {
		let Some(i) = old.index_of(addr) else { continue };
		named_funcs += 1;
		let Some(&(j, how)) = map.get(&i) else { continue };
		named_matched += 1;
		entries.extend(names.iter().map(|n| (n.clone(), new.starts[j] - tm.text_vm)));
		entry_how.extend(names.iter().map(|_| how));
	}
	eprintln!(
		"named functions matched: {named_matched} / {named_funcs} ({:.1}%), {} names",
		named_matched as f64 * 100.0 / named_funcs.max(1) as f64,
		entries.len()
	);
	let trie = symbols::build_trie(&entries).map_err(|e| anyhow::anyhow!(e))?;

	for ((what, before), (_, after)) in table_counts(rtrie).into_iter().zip(table_counts(&trie)) {
		eprintln!("  {what}: {after} / {before}");
	}

	let (before, after) = (SymbolTable::for_names(rtrie, KEY_NAMES), SymbolTable::for_names(&trie, KEY_NAMES));
	if let (Ok(before), Ok(after)) = (before, after) {
		let missing: Vec<&str> = KEY_NAMES
			.iter()
			.copied()
			.filter(|n| !before.offsets(n).is_empty() && after.offsets(n).is_empty())
			.collect();
		let known = KEY_NAMES.iter().filter(|n| !before.offsets(n).is_empty()).count();
		eprintln!("  hooked names: {} / {known}", known - missing.len());
		for n in missing {
			eprintln!("    missing {n}");
		}
	}

	// a target with names of its own (a test run): how many agree
	if let Some(own) = tm.exports_trie_bytes().filter(|t| symbols::find_orphan_root(t).is_some()) {
		let mut truth: HashMap<Vec<u8>, u64> = HashMap::new();
		let _ = symbols::walk(own, |n, o| {
			truth.insert(n.to_vec(), o);
		});
		let (mut right, mut wrong, mut unknown) = (0, 0, 0);
		let mut wrong_by: HashMap<How, usize> = HashMap::new();
		for ((n, o), how) in entries.iter().zip(&entry_how) {
			match truth.get(n) {
				Some(t) if t == o => right += 1,
				Some(_) => {
					wrong += 1;
					*wrong_by.entry(*how).or_default() += 1;
				}
				None => unknown += 1,
			}
		}
		eprintln!("check against the target's own names: {right} right, {wrong} wrong {wrong_by:?}, {unknown} not in the target");
	}

	if let Some(dir) = out.parent() {
		std::fs::create_dir_all(dir)?;
	}
	std::fs::write(out, &trie).with_context(|| format!("write {}", out.display()))?;
	eprintln!("wrote {} ({} MB)", out.display(), trie.len() >> 20);
	Ok(())
}

/// Debugging (`BD_SYMBOLS_WHY=<demangled name>`): what the matcher knows about
/// one reference function and its neighbours.
fn why(rm: &MachO, rtrie: &[u8], old: &Funcs, new: &Funcs, map: &HashMap<usize, (usize, How)>, want: &str) {
	let mut names: HashMap<usize, String> = HashMap::new();
	let _ = symbols::walk(rtrie, |n, off| {
		if let Some(i) = old.index_of(rm.text_vm + off)
			&& let Ok(m) = std::str::from_utf8(&n[1..])
			&& let Ok(d) = rustc_demangle::try_demangle(m)
		{
			names.entry(i).or_insert_with(|| format!("{d:#}"));
		}
	});
	let short = |i: usize| {
		names
			.get(&i)
			.map(|n| n.chars().take(150).collect::<String>())
			.unwrap_or_else(|| "?".into())
	};
	let mut hits: Vec<usize> = names.iter().filter(|(_, n)| n.contains(want)).map(|(&i, _)| i).collect();
	hits.sort_unstable();
	for &i in hits.iter().take(6) {
		eprintln!(
			"{}: old #{i} @{:#x} size {} → {:?}",
			short(i),
			old.starts[i],
			old.sizes[i],
			map.get(&i).map(|&(j, h)| (new.starts[j], h))
		);
		let thunks: Vec<u32> = old
			.callers
			.of(i)
			.iter()
			.copied()
			.filter(|&c| old.sizes[c as usize] <= 8)
			.chain([i as u32])
			.collect();
		for v in old.vtables.iter().filter(|v| v.iter().any(|f| thunks.contains(f))) {
			let slots: Vec<String> = v
				.iter()
				.map(|&f| match map.get(&(f as usize)) {
					Some(&(j, h)) => format!("{:x}{}", new.starts[j], if h == How::Fold { "F" } else { "" }),
					None => "-".into(),
				})
				.collect();
			let vi = old.vtables.iter().position(|x| std::ptr::eq(x, v)).unwrap() as u32;
			let users: Vec<usize> = (0..old.starts.len()).filter(|&f| old.vt_refs.of(f).contains(&vi)).collect();
			let matched = users.iter().filter(|u| map.contains_key(u)).count();
			eprintln!(
				"  in vtable of {}: [{}]; referenced by {} functions ({matched} matched)",
				v.len(),
				slots.join(" "),
				users.len()
			);
			for &u in users.iter().take(5) {
				eprintln!(
					"    user @{:#x} size {} {:?} refs {} {}",
					old.starts[u],
					old.sizes[u],
					map.get(&u).map(|m| (new.starts[m.0], new.vt_refs.of(m.0).len())),
					old.vt_refs.of(u).len(),
					short(u)
				);
			}
		}
		for (what, list) in [("callee", old.callees.of(i)), ("caller", old.callers.of(i))] {
			for &c in list.iter().take(25) {
				let c = c as usize;
				let m = map.get(&c).map(|&(j, h)| (new.starts[j], h, new.callers.of(j).len()));
				eprintln!("  {what} @{:#x} size {} {m:x?}  {}", old.starts[c], old.sizes[c], short(c));
			}
		}
	}
}
