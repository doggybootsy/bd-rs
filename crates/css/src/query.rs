//! Selector queries over an [`OwnedTree`]: count matches, and build the
//! shortest selector that matches exactly one node ("Copy selector").

use crate::owned::OwnedTree;
use crate::selector::{BdImpl, SelParser, SelectorList};
use crate::tree::{El, ElementState};
use selectors::context::{MatchingContext, MatchingForInvalidation, MatchingMode, NeedsSelectorFlags, QuirksMode, SelectorCaches};
use selectors::matching::matches_selector_list;

pub fn parse(selector: &str) -> Result<SelectorList, String> {
	let mut p = cssparser::Parser::new(selector);
	let list =
		SelectorList::parse(&SelParser, &mut p, selectors::parser::ParseRelative::No).map_err(|e| format!("invalid selector: {:?}", e.kind))?;
	if !p.is_exhausted() {
		return Err("invalid selector: unexpected trailing input".into());
	}
	// generated boxes aren't nodes a query can return
	if let Some(pe) = list.slice().iter().find_map(|s| s.pseudo_element()) {
		return Err(format!("invalid selector: ::{} can't be queried", pe.name()));
	}
	Ok(list)
}

/// Indices of every node matching `sel`, in tree order.
pub fn query_all(tree: &OwnedTree, sel: &SelectorList) -> Vec<usize> {
	let mut caches = SelectorCaches::default();
	let mut ctx: MatchingContext<BdImpl> = MatchingContext::new(
		MatchingMode::Normal,
		None,
		&mut caches,
		QuirksMode::NoQuirks,
		NeedsSelectorFlags::No,
		MatchingForInvalidation::No,
	);
	(0..tree.len())
		.filter(|&i| matches_selector_list(sel, El(tree.node(i)), &mut ctx))
		.collect()
}

pub fn count(tree: &OwnedTree, selector: &str) -> Result<usize, String> {
	Ok(query_all(tree, &parse(selector)?).len())
}

fn quote(v: &str) -> String {
	let mut s = String::new();
	let _ = cssparser::serialize_string(v, &mut s);
	s
}

fn ident(v: &str) -> String {
	let mut s = String::new();
	let _ = cssparser::serialize_identifier(v, &mut s);
	s
}

const LABEL_MAX: usize = 48;

/// The node's own compound selector: `#id` or `tag`, then
/// `.class[role=…][aria-label="…"]:state`.
pub fn compound(tree: &OwnedTree, i: usize) -> String {
	let n = &tree.nodes[i];
	// (an id says enough: `#message-list`, not `div#message-list`)
	let mut s = match &n.id {
		Some(id) => format!("#{}", ident(id)),
		None => n.tag.clone(),
	};
	for c in n.classes.iter().take(2) {
		s += &format!(".{}", ident(c));
	}
	if let Some(r) = n.attr("role") {
		s += &format!("[role={}]", ident(r));
	}
	// the element's text: aria-label, else title (Phoenix puts button text in title)
	if let Some((attr, l)) = n
		.attr("aria-label")
		.map(|l| ("aria-label", l))
		.or_else(|| n.attr("title").map(|t| ("title", t)))
	{
		if l.chars().count() <= LABEL_MAX {
			s += &format!("[{attr}={}]", quote(l));
		} else {
			let head: String = l.chars().take(LABEL_MAX).collect();
			s += &format!("[{attr}^={}]", quote(&head));
		}
	}
	let st = ElementState(n.state);
	for (bit, name) in [
		(ElementState::SELECTED, ":selected"),
		(ElementState::EXPANDED, ":expanded"),
		(ElementState::CHECKED, ":checked"),
		(ElementState::DISABLED, ":disabled"),
	] {
		if st.has(bit) {
			s += name;
		}
	}
	s
}

/// Shortest readable selector matching only node `i`, verified against the
/// tree. Returns the selector and how many nodes it matches (1 = unique).
///
/// In order, the first that's unique:
/// - the node's own compound (`tag#id.class[role…]`)
/// - under its nearest ancestors with an id: `#list text`, then with the
///   ancestor's index for a repeated one (`#row[gpui-index="42"] text`),
///   then with the node's place (`text:nth-child(2)`)
/// - the steps between that ancestor and the node, from the node up, each
///   pinned with `:nth-child` (only as many as it takes)
/// - the same under the next ancestor with an id out
///
/// So never the whole chain from the window down: ids carry it.
pub fn unique_selector(tree: &OwnedTree, i: usize) -> (String, usize) {
	let unique = |sel: &str| count(tree, sel).unwrap_or(usize::MAX);
	let own = compound(tree, i);
	if unique(&own) == 1 {
		return (own, 1);
	}
	let nth = |n: usize| -> String {
		match tree.nodes[n].parent() {
			Some(p) => format!(":nth-child({})", tree.nodes[p].children().iter().position(|&x| x == n).unwrap_or(0) + 1),
			None => String::new(),
		}
	};
	// ancestors, nearest first; those with an id are anchors
	let mut up = vec![];
	let mut c = i;
	while let Some(p) = tree.nodes[c].parent() {
		up.push(p);
		c = p;
	}
	let anchors: Vec<usize> = up.iter().copied().filter(|&a| tree.nodes[a].id.is_some()).collect();
	let with_index = |a: usize| -> Option<String> {
		tree.nodes[a]
			.attr("gpui-index")
			.map(|x| format!("{}[gpui-index={}]", compound(tree, a), quote(x)))
	};
	let own_nth = format!("{own}{}", nth(i));
	for &a in anchors.iter().take(3) {
		let plain = compound(tree, a);
		let forms: Vec<String> = std::iter::once(plain).chain(with_index(a)).collect();
		for t in [&own, &own_nth] {
			for f in &forms {
				let sel = format!("{f} {t}");
				if unique(&sel) == 1 {
					return (sel, 1);
				}
			}
		}
	}
	// the whole path pinned (unique), then everything it can do without
	// (steps from the root, each its compound, `:nth-child` and index)
	let mut path: Vec<Step> = up
		.iter()
		.rev()
		.copied()
		.chain(std::iter::once(i))
		.enumerate()
		.map(|(at, n)| Step {
			at,
			base: compound(tree, n),
			index: tree.nodes[n].attr("gpui-index").map(|x| format!("[gpui-index={}]", quote(x))),
			nth: nth(n),
			id: tree.nodes[n].id.is_some(),
		})
		.collect();
	let full = render(&path);
	if unique(&full) != 1 {
		let n = unique(&full);
		return (full, n);
	}
	// (a node without an id keeps its nearest ancestor with one: what the
	// selector reads from)
	let keep = if tree.nodes[i].id.is_some() {
		None
	} else {
		path.iter().rposition(|s| s.id)
	};
	minimize(&mut path, keep, |sel| unique(sel) == 1);
	(render(&path), 1)
}

/// One step of a selector path.
#[derive(Clone)]
struct Step {
	/// its depth in the path (steps next to each other join with `>`)
	at: usize,
	base: String,
	index: Option<String>,
	nth: String,
	id: bool,
}

fn render(path: &[Step]) -> String {
	let mut s = String::new();
	for (k, st) in path.iter().enumerate() {
		if k > 0 {
			s += if st.at == path[k - 1].at + 1 { " > " } else { " " };
		}
		s += &st.base;
		if let Some(x) = &st.index {
			s += x;
		}
		s += &st.nth;
	}
	s
}

/// Drop what `path` doesn't need to stay unique: steps without an id (the
/// outermost first), then steps with one, then each `:nth-child` and index.
/// The last step (the node itself) always stays, and the one at `keep`.
fn minimize(path: &mut Vec<Step>, keep: Option<usize>, ok: impl Fn(&str) -> bool) {
	let keep_at = keep.map(|k| path[k].at);
	for ids in [false, true] {
		let mut k = 0;
		while k + 1 < path.len() {
			if path[k].id == ids && Some(path[k].at) != keep_at {
				let mut t = path.clone();
				t.remove(k);
				if ok(&render(&t)) {
					*path = t;
					continue;
				}
			}
			k += 1;
		}
	}
	for k in 0..path.len() {
		for which in 0..2 {
			let mut t = path.clone();
			match which {
				0 => t[k].nth.clear(),
				_ => t[k].index = None,
			}
			if render(&t) != render(path) && ok(&render(&t)) {
				*path = t;
			}
		}
	}
}
