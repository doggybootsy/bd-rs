//! Rust function names for a stripped Phoenix binary, from its orphaned
//! export trie.
//!
//! Phoenix's `LC_DYLD_EXPORTS_TRIE` is ~57 MB but dyld only reaches ~15 KB of
//! it (239 exports). The rest is a complete earlier trie that the final link
//! left in place: ~515k v0-mangled Rust symbols with their offsets from the
//! image header. On 2208 and 2233, >99% of them land exactly on an
//! `LC_FUNCTION_STARTS` entry (the rest are statics).
//!
//! Names are anchors, not addresses: they are resolved per build at runtime,
//! and every caller must check the result (unique match, function start, and
//! its own instruction-shape checks) before hooking anything. If a future
//! build strips this data, [`SymbolTable::from_trie`] finds no root and every
//! feature that depends on it reports itself off.
//!
//! Names are stored demangled without crate hashes
//! (`<gpui::elements::div::Div as gpui::element::Element>::request_layout`).

use std::collections::HashMap;

#[derive(Debug, Default)]
pub struct SymbolTable {
	/// demangled name → offsets from the image header (several for
	/// duplicated monomorphizations)
	names: HashMap<String, Vec<usize>>,
	/// Rust symbols seen in the trie (before filtering)
	pub rust_symbols: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Node {
	pub terminal: Option<(u64, u64)>, // (flags, offset)
	pub end: usize,
	pub children: usize,
}

fn uleb(t: &[u8], mut p: usize) -> Option<(u64, usize)> {
	let (mut v, mut shift) = (0u64, 0u32);
	loop {
		let b = *t.get(p)?;
		p += 1;
		if shift < 64 {
			v |= ((b & 0x7f) as u64) << shift;
		}
		if b & 0x80 == 0 {
			return Some((v, p));
		}
		shift += 7;
		if shift > 70 {
			return None;
		}
	}
}

/// Parse one trie node at `p`; `each_child(label, child_offset)`.
fn node(t: &[u8], p: usize, mut each_child: impl FnMut(&[u8], usize)) -> Option<Node> {
	let (ts, q) = uleb(t, p)?;
	let mut terminal = None;
	if ts > 0 {
		if ts > 32 {
			return None;
		}
		let (flags, r) = uleb(t, q)?;
		let (off, _) = uleb(t, r)?;
		terminal = Some((flags, off));
	}
	let mut q = q + ts as usize;
	let count = *t.get(q)? as usize;
	q += 1;
	for _ in 0..count {
		let rest = t.get(q..)?;
		let len = memchr::memchr(0, &rest[..rest.len().min(4096)])?;
		let label = &rest[..len];
		q += len + 1;
		let (child, r) = uleb(t, q)?;
		q = r;
		if child as usize >= t.len() {
			return None;
		}
		each_child(label, child as usize);
	}
	Some(Node {
		terminal,
		end: q,
		children: count,
	})
}

/// Ends a trie written by [`build_trie`], after the root's offset (u64 LE).
const BAKED_MAGIC: &[u8; 8] = b"BDSYMS01";

/// The orphaned trie's top node: the last node in the region, with several
/// children, all in range, ending at the region's end. A trie written by
/// [`build_trie`] names its root in a trailer instead.
pub fn find_orphan_root(t: &[u8]) -> Option<usize> {
	if let Some(rest) = t.strip_suffix(BAKED_MAGIC) {
		let root = u64::from_le_bytes(rest.get(rest.len().checked_sub(8)?..)?.try_into().ok()?) as usize;
		return node(t, root, |_, _| {}).is_some().then_some(root);
	}
	let from = t.len().saturating_sub(64 << 10);
	(from..t.len())
		.find(|&s| node(t, s, |_, _| {}).is_some_and(|n| n.terminal.is_none() && n.children >= 4 && n.end + 8 >= t.len() && n.end <= t.len()))
}

/// Every regular export (no re-exports or resolvers) of the orphaned trie in
/// `trie`: `each(name, offset from the image header)`, names with Mach-O's
/// leading `_` (`__R…` for Rust).
pub fn walk(trie: &[u8], mut each: impl FnMut(&[u8], u64)) -> Result<(), String> {
	let root = find_orphan_root(trie).ok_or("no orphaned export trie (symbols stripped?)")?;
	let mut name: Vec<u8> = b"_".to_vec(); // the root node is below Mach-O's leading '_'
	// (node offset, prefix length of the parent, label start, label len)
	let mut stack: Vec<(usize, usize, usize, usize)> = vec![(root, 1, 0, 0)];
	let mut seen = vec![0u64; trie.len().div_ceil(64)];
	let base = trie.as_ptr() as usize;
	while let Some((p, plen, lstart, llen)) = stack.pop() {
		let (w, b) = (p / 64, p % 64);
		if seen[w] & (1 << b) != 0 {
			continue;
		}
		seen[w] |= 1 << b;
		name.truncate(plen);
		name.extend_from_slice(&trie[lstart..lstart + llen]);
		let here = name.len();
		let Some(n) = node(trie, p, |label, child| {
			stack.push((child, here, label.as_ptr() as usize - base, label.len()));
		}) else {
			continue;
		};
		let Some((flags, off)) = n.terminal else { continue };
		if flags & 0x18 == 0 {
			each(&name, off);
		}
	}
	Ok(())
}

fn put_uleb(out: &mut Vec<u8>, mut v: u64) {
	loop {
		let b = (v & 0x7f) as u8;
		v >>= 7;
		if v == 0 {
			out.push(b);
			return;
		}
		out.push(b | 0x80);
	}
}

/// Write an export trie that [`walk`] (and so [`SymbolTable`]) reads back:
/// `entries` are (name with Mach-O's leading `_`, offset from the image
/// header). Nodes are written children first, so the root is the last node;
/// a trailer (root offset, [`BAKED_MAGIC`]) tells [`find_orphan_root`] where
/// it is. Duplicate names keep their first offset.
pub fn build_trie(entries: &[(Vec<u8>, u64)]) -> Result<Vec<u8>, String> {
	let mut keys: Vec<(&[u8], u64)> = entries.iter().filter_map(|(n, o)| Some((n.strip_prefix(b"_")?, *o))).collect();
	if keys.iter().any(|(k, _)| k.contains(&0)) {
		return Err("a name contains NUL".into());
	}
	keys.sort_by(|a, b| a.0.cmp(b.0));
	keys.dedup_by(|a, b| a.0 == b.0);
	let mut out = Vec::with_capacity(keys.iter().map(|k| k.0.len()).sum::<usize>() / 2);
	fn lcp(a: &[u8], b: &[u8]) -> usize {
		a.iter().zip(b).take_while(|(x, y)| x == y).count()
	}
	fn write_node(out: &mut Vec<u8>, terminal: Option<u64>, children: &[(&[u8], usize)]) -> Result<usize, String> {
		if children.len() > 255 {
			return Err("trie node with more than 255 children".into());
		}
		let at = out.len();
		match terminal {
			Some(off) => {
				let mut t = vec![0u8]; // flags: regular
				put_uleb(&mut t, off);
				put_uleb(out, t.len() as u64);
				out.extend_from_slice(&t);
			}
			None => out.push(0),
		}
		out.push(children.len() as u8);
		for (label, child) in children {
			out.extend_from_slice(label);
			out.push(0);
			put_uleb(out, *child as u64);
		}
		Ok(at)
	}
	/// `keys` share their first `depth` bytes; group them by `split(key)`
	/// bytes past `depth` (at least one) and write the subtree.
	fn build<'a>(out: &mut Vec<u8>, keys: &[(&'a [u8], u64)], depth: usize, root: bool) -> Result<usize, String> {
		let mut terminal = None;
		let mut rest = keys;
		if let Some((k, off)) = rest.first()
			&& k.len() == depth
		{
			terminal = Some(*off);
			rest = &rest[1..];
		}
		let mut children: Vec<(&'a [u8], usize)> = vec![];
		while let Some((first, _)) = rest.first() {
			let width = if root { 4.min(first.len() - depth).max(1) } else { 1 };
			let head = &first[depth..depth + width];
			let n = rest
				.iter()
				.take_while(|(k, _)| k.len() >= depth + width && &k[depth..depth + width] == head)
				.count();
			let group = &rest[..n];
			let end = depth + lcp(&group[0].0[depth..], &group[n - 1].0[depth..]);
			let child = build(out, group, end, false)?;
			children.push((&first[depth..end], child));
			rest = &rest[n..];
		}
		write_node(out, terminal, &children)
	}
	let root = build(&mut out, &keys, 0, true)?;
	out.extend_from_slice(&(root as u64).to_le_bytes());
	out.extend_from_slice(BAKED_MAGIC);
	if find_orphan_root(&out) != Some(root) {
		return Err("the written trie's root can't be found".into());
	}
	Ok(out)
}

impl SymbolTable {
	/// Walk the orphaned trie in `trie` (the whole `LC_DYLD_EXPORTS_TRIE`
	/// payload) and keep Rust symbols for which `keep_mangled` (cheap
	/// prefilter on the mangled name) and then `keep` (on the demangled,
	/// hash-free name) return true.
	pub fn from_trie(trie: &[u8], keep_mangled: impl Fn(&[u8]) -> bool, keep: impl Fn(&str) -> bool) -> Result<SymbolTable, String> {
		let mut table = SymbolTable::default();
		walk(trie, |name, off| {
			if !name.starts_with(b"__R") {
				return;
			}
			table.rust_symbols += 1;
			if !keep_mangled(name) {
				return;
			}
			let Ok(mangled) = std::str::from_utf8(&name[1..]) else { return };
			let Ok(d) = rustc_demangle::try_demangle(mangled) else { return };
			let demangled = format!("{d:#}");
			if keep(&demangled) {
				table.names.entry(demangled).or_default().push(off as usize);
			}
		})?;
		for v in table.names.values_mut() {
			v.sort_unstable();
			v.dedup();
		}
		Ok(table)
	}

	/// Only the symbols named in `wanted`: exact demangled names of
	/// **non-generic** functions (a v0 name then ends with the function's own
	/// identifier, optionally followed by the instantiating crate as a
	/// backref, `…14request_layoutB10_`). Mangled names are prefiltered on
	/// that suffix and then on every identifier of the wanted name, so only
	/// real candidates are demangled.
	pub fn for_names(trie: &[u8], wanted: &[&str]) -> Result<SymbolTable, String> {
		// v0 encodes these as basic types (`Re` = `&str`), not identifiers
		const PRIMITIVES: &[&str] = &[
			"as", "str", "bool", "char", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32", "f64", "mut",
			"dyn",
		];
		let enc = |s: &str| format!("{}{s}", s.len());
		let filters: Vec<(String, Vec<String>)> = wanted
			.iter()
			.map(|w| {
				let mut ids: Vec<&str> = w
					.split(|c: char| !(c.is_alphanumeric() || c == '_'))
					.filter(|s| !s.is_empty() && !PRIMITIVES.contains(s) && s.parse::<u64>().is_err())
					.collect();
				// (a generic instance, `f::<T>`, ends in its arguments: `T`
				// isn't the name it ends with, and only its identifiers are
				// checked; the demangled name is compared exactly after)
				let last = if w.ends_with('>') && w.contains("::<") {
					String::new()
				} else {
					enc(ids.last().copied().unwrap_or_default())
				};
				ids.sort_unstable();
				ids.dedup();
				(last, ids.into_iter().map(enc).collect())
			})
			.collect();
		let pre = |m: &[u8]| {
			filters
				.iter()
				.any(|(last, ids)| ends_with_ident(m, last.as_bytes()) && ids.iter().all(|id| memchr::memmem::find(m, id.as_bytes()).is_some()))
		};
		Self::from_trie(trie, pre, |d| wanted.contains(&d))
	}

	/// Every `<T as gpui::element::RenderOnce>::render` (a component) and
	/// `<T as gpui::element::Render>::render` (a view) whose `T` is a named
	/// type (generic arguments allowed; closures, references and tuples
	/// skipped). Only symbols ending in `render` that mention one of the two
	/// traits are demangled.
	pub fn render_impls(trie: &[u8]) -> Result<Vec<RenderImpl>, String> {
		let pre = |m: &[u8]| {
			ends_with_ident(m, b"6render") && (mangled_has_ident(m, "RenderOnce") || mangled_has_ident(m, "Render")) && mangled_has_ident(m, "gpui")
		};
		let table = Self::from_trie(trie, pre, |d| parse_render_impl(d).is_some())?;
		let mut out: Vec<RenderImpl> = vec![];
		for (name, offs) in table.iter() {
			let Some((ty, kind)) = parse_render_impl(name) else { continue };
			// a symbol name with several copies (identical generic instances): keep each
			for &offset in offs {
				out.push(RenderImpl {
					ty: ty.to_owned(),
					kind,
					offset,
				});
			}
		}
		Ok(one_type_per_offset(out, |r| (r.offset, r.ty.as_str())))
	}

	/// Every `<T as gpui::element::Element>::request_layout`, `::prepaint`
	/// and `::paint` (GPUI's own element types, Phoenix's custom ones, typed
	/// view elements).
	pub fn element_impls(trie: &[u8]) -> Result<Vec<ElementImpl>, String> {
		let pre = |m: &[u8]| {
			(ends_with_ident(m, b"14request_layout") || ends_with_ident(m, b"8prepaint") || ends_with_ident(m, b"5paint"))
				&& mangled_has_ident(m, "Element")
				&& mangled_has_ident(m, "gpui")
		};
		let table = Self::from_trie(trie, pre, |d| parse_element_method(d).is_some())?;
		let mut out = vec![];
		for (name, offs) in table.iter() {
			let Some((ty, method)) = parse_element_method(name) else { continue };
			for &offset in offs {
				out.push(ElementImpl {
					ty: ty.to_owned(),
					layout: method == ElementMethod::RequestLayout,
					paint: method == ElementMethod::Paint,
					offset,
				});
			}
		}
		Ok(one_type_per_offset(out, |e| (e.offset, e.ty.as_str())))
	}

	/// Every `<gpui::element::Drawable<E>>::request_layout`: GPUI's per-type
	/// wrapper, into which the compiler inlines `E::request_layout` when `E`
	/// has none of its own (`A11yState<Stateful<Div>>`, `Stateful<Img>`, …).
	/// Returns (`E`, offset).
	pub fn drawable_layouts(trie: &[u8]) -> Result<Vec<(String, usize)>, String> {
		let pre = |m: &[u8]| mangled_has_ident(m, "request_layout") && mangled_has_ident(m, "Drawable") && mangled_has_ident(m, "gpui");
		let table = Self::from_trie(trie, pre, |d| {
			d.starts_with("<gpui::element::Drawable<") && d.ends_with(">>::request_layout")
		})?;
		let mut out = vec![];
		for (name, offs) in table.iter() {
			let ty = &name["<gpui::element::Drawable<".len()..name.len() - ">>::request_layout".len()];
			out.extend(offs.iter().map(|&o| (ty.to_owned(), o)));
		}
		Ok(one_type_per_offset(out, |e| (e.1, e.0.as_str())))
	}

	/// Offsets (from the image header) of every symbol with this exact name.
	pub fn offsets(&self, name: &str) -> &[usize] {
		self.names.get(name).map(Vec::as_slice).unwrap_or(&[])
	}

	/// The single offset for `name`, or why there isn't one.
	pub fn unique(&self, name: &str) -> Result<usize, String> {
		match self.offsets(name) {
			[one] => Ok(*one),
			[] => Err(format!("symbol not found: {name}")),
			many => Err(format!("symbol not unique ({} copies): {name}", many.len())),
		}
	}

	pub fn len(&self) -> usize {
		self.names.len()
	}

	pub fn is_empty(&self) -> bool {
		self.names.is_empty()
	}

	pub fn iter(&self) -> impl Iterator<Item = (&str, &[usize])> {
		self.names.iter().map(|(k, v)| (k.as_str(), v.as_slice()))
	}
}

/// Which GPUI trait a `render` belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderKind {
	/// `RenderOnce`: a component (`#[derive(IntoElement)]`), drawn by value
	Component,
	/// `Render`: a view (an entity)
	View,
}

/// One `render` function of a Phoenix component or view.
#[derive(Clone, Debug)]
pub struct RenderImpl {
	/// Rust type path, generics included (`mana_gpui::components::slider::Slider`)
	pub ty: String,
	pub kind: RenderKind,
	/// From the image header
	pub offset: usize,
}

/// One `request_layout` (`layout`) or `prepaint` of an `Element` impl.
#[derive(Clone, Debug)]
pub struct ElementImpl {
	pub ty: String,
	/// `request_layout` (else `prepaint`, or `paint` when `paint`)
	pub layout: bool,
	pub paint: bool,
	pub offset: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElementMethod {
	RequestLayout,
	Prepaint,
	Paint,
}

/// `<T as gpui::element::Element>::request_layout` → (`T`, true); `::prepaint` → false.
pub fn parse_element_impl(demangled: &str) -> Option<(&str, bool)> {
	match parse_element_method(demangled)? {
		(ty, ElementMethod::RequestLayout) => Some((ty, true)),
		(ty, ElementMethod::Prepaint) => Some((ty, false)),
		(_, ElementMethod::Paint) => None,
	}
}

/// `<T as gpui::element::Element>::{request_layout,prepaint,paint}` → (`T`, method).
pub fn parse_element_method(demangled: &str) -> Option<(&str, ElementMethod)> {
	let inner = demangled.strip_prefix('<')?;
	let (ty, m) = if let Some(t) = inner.strip_suffix(" as gpui::element::Element>::request_layout") {
		(t, ElementMethod::RequestLayout)
	} else if let Some(t) = inner.strip_suffix(" as gpui::element::Element>::prepaint") {
		(t, ElementMethod::Prepaint)
	} else if let Some(t) = inner.strip_suffix(" as gpui::element::Element>::paint") {
		(t, ElementMethod::Paint)
	} else {
		return None;
	};
	(!ty.contains('{')).then_some((ty, m))
}

/// `<a::B<c::D> as gpui::element::RenderOnce>::render` → (`a::B<c::D>`, Component).
pub fn parse_render_impl(demangled: &str) -> Option<(&str, RenderKind)> {
	let inner = demangled.strip_prefix('<')?;
	let (ty, kind) = if let Some(t) = inner.strip_suffix(" as gpui::element::RenderOnce>::render") {
		(t, RenderKind::Component)
	} else if let Some(t) = inner.strip_suffix(" as gpui::element::Render>::render") {
		(t, RenderKind::View)
	} else {
		return None;
	};
	// a named type: `crate::path::Type` (+ generics); not a closure, reference, tuple, …
	let base = ty.split('<').next()?;
	let ident = |s: &str| {
		let mut c = s.chars();
		matches!(c.next(), Some(f) if f.is_alphabetic() || f == '_') && c.all(|x| x.is_alphanumeric() || x == '_')
	};
	let segs: Vec<&str> = base.split("::").collect();
	if segs.len() < 2 || !segs.iter().all(|s| ident(s)) || ty.contains('{') {
		return None;
	}
	Some((ty, kind))
}

/// `m` ends with `ident`, then optionally one backref (`B<base62>_`) or
/// the instantiating crate of a generic function (`C[s<base62>_]<n><crate>`).
fn ends_with_ident(m: &[u8], ident: &[u8]) -> bool {
	if m.ends_with(ident) {
		return true;
	}
	if let Some(rest) = m.strip_suffix(b"_")
		&& let Some(b) = rest.iter().rposition(|&c| c == b'B')
		&& rest[b + 1..].iter().all(u8::is_ascii_alphanumeric)
		&& rest[..b].ends_with(ident)
	{
		return true;
	}
	strip_crate_suffix(m).is_some_and(|r| r.ends_with(ident))
}

/// `m` without a trailing crate root `C[s<base62>_]<n><ident>`.
fn strip_crate_suffix(m: &[u8]) -> Option<&[u8]> {
	m.iter().enumerate().rev().filter(|&(_, &c)| c == b'C').find_map(|(at, _)| {
		let mut p = &m[at + 1..];
		if let Some(r) = p.strip_prefix(b"s") {
			let u = r.iter().position(|&c| c == b'_')?;
			if !r[..u].iter().all(u8::is_ascii_alphanumeric) {
				return None;
			}
			p = &r[u + 1..];
		}
		let digits = p.iter().take_while(|c| c.is_ascii_digit()).count();
		let n: usize = std::str::from_utf8(&p[..digits]).ok()?.parse().ok()?;
		let id = &p[digits..];
		(digits > 0 && id.len() == n && id.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')).then_some(&m[..at])
	})
}

/// One entry per offset, sorted by offset. An offset named for several types
/// (identical functions the linker folded into one) is dropped: a hook there
/// can't tell which type it is running for.
fn one_type_per_offset<T>(mut v: Vec<T>, key: impl Fn(&T) -> (usize, &str)) -> Vec<T> {
	v.sort_by(|a, b| key(a).cmp(&key(b)));
	let mut out: Vec<usize> = Vec::with_capacity(v.len());
	let mut i = 0;
	while i < v.len() {
		let (off, ty) = key(&v[i]);
		let n = v[i..].iter().take_while(|e| key(e).0 == off).count();
		let mixed = v[i..i + n].iter().any(|e| key(e).1 != ty);
		i += n;
		if !mixed {
			out.push(i - n);
		}
	}
	let keep: std::collections::HashSet<usize> = out.into_iter().collect();
	v.into_iter().enumerate().filter(|(i, _)| keep.contains(i)).map(|(_, e)| e).collect()
}

/// Mangled-name prefilter: true if the v0 name contains the identifier
/// `ident` (encoded `<len><ident>`).
pub fn mangled_has_ident(mangled: &[u8], ident: &str) -> bool {
	let enc = format!("{}{}", ident.len(), ident);
	memchr::memmem::find(mangled, enc.as_bytes()).is_some()
}

#[cfg(test)]
mod tests {
	use super::{build_trie, ends_with_ident, walk};

	#[test]
	fn written_trie_reads_back() {
		let mut names: Vec<(Vec<u8>, u64)> = [
			"__RNvNtCs1_4gpui6window10text_style",
			"__RNvNtCs1_4gpui6window4text",
			"__RNvNtCs1_4gpui6window",
			"__RINvNtCs1_4core3ptr13drop_in_placeE",
			"__RNCNvCs1_3app4main0",
			"__RNvMs_Cs1_3app3Foo3new",
			"_OBJC_CLASS_x",
		]
		.iter()
		.enumerate()
		.map(|(i, n)| (n.as_bytes().to_vec(), 0x1000 + i as u64 * 0x1234567))
		.collect();
		for i in 0..400u64 {
			names.push((format!("__RNvCs1_3app{}f{i}", 1 + i.to_string().len()).into_bytes(), i * 4));
		}
		let trie = build_trie(&names).unwrap();
		let mut back = vec![];
		walk(&trie, |n, o| back.push((n.to_vec(), o))).unwrap();
		back.sort();
		names.sort();
		assert_eq!(back, names);
	}

	#[test]
	fn ident_at_the_end_of_a_mangled_name() {
		let generic =
			b"_RNvMs8_NtCsg2Kmr5HHcx0_4gpui7elementINtB5_8DrawableNtNtNtB7_8elements4text10StyledTextE14request_layoutCshGdI1A0E62X_9gpui_base";
		assert!(ends_with_ident(generic, b"14request_layout"));
		assert!(!ends_with_ident(generic, b"8prepaint"));
		assert!(ends_with_ident(b"_RNvXs_NtCs1_4gpui4text14request_layout", b"14request_layout"));
		assert!(ends_with_ident(b"_RNvXs_NtCs1_4gpui4text14request_layoutB5_", b"14request_layout"));
		assert!(!ends_with_ident(b"_RNvXs_NtCs1_4gpui4text14request_layoutX", b"14request_layout"));
	}
}
