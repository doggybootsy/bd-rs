//! Working out a tree's styles, reusing last pass's where nothing changed.
//!
//! A node's signature covers what its style can depend on (see
//! [`signatures`]): the same signature and the same sheets give the same
//! style, so a pass only computes the nodes that are new or changed.

use crate::look::{self, Look, TextLook};
use bd_css::owned::OwnedTree;
use bd_css::selector::PseudoElement;
use bd_css::{ComputedStyle, MediaContext, StyleEngine};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// What a view is, for what of a look it can show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
	#[default]
	Box,
	/// a view that draws text (it takes the text's look)
	Text,
	Image,
	/// a text field / view the user types in
	Input,
	Other,
}

/// Each node's signature: what it is (tag, id, attributes, state), where
/// (its parent's signature, its place among its siblings and theirs), how
/// many children it has, and which ids are anywhere below it. The same
/// signature as last pass, and the same sheet: the same style.
///
/// (The ids below are for `:has()` that looks deeper than the children,
/// e.g. `:has(> * > * > #chat-body)`: kept as a set, so more rows with an id
/// already there, like another message, change nothing, but new content
/// does)
pub fn signatures(t: &OwnedTree) -> Vec<u64> {
	let below = ids_below(t);
	let mut sigs = vec![0u64; t.len()];
	for i in 0..t.len() {
		let d = &t.nodes[i];
		let mut h = std::collections::hash_map::DefaultHasher::new();
		d.tag.hash(&mut h);
		d.id.hash(&mut h);
		d.attrs.hash(&mut h);
		d.state.hash(&mut h);
		d.children().len().hash(&mut h);
		if let Some(p) = d.parent() {
			sigs[p].hash(&mut h);
			let sib = t.nodes[p].children();
			sib.len().hash(&mut h);
			let at = sib.iter().position(|&c| c == i).unwrap_or(0);
			at.hash(&mut h);
			// (the siblings before it, for `+` and `~`)
			for &s in &sib[..at] {
				t.nodes[s].id.hash(&mut h);
				t.nodes[s].tag.hash(&mut h);
			}
		}
		// (its children's ids, for `:has(> …)`)
		for &c in d.children() {
			t.nodes[c].id.hash(&mut h);
		}
		below[i].hash(&mut h);
		sigs[i] = h.finish();
	}
	sigs
}

/// Per node, the ids anywhere below it as a 256-bit set (two bits per id;
/// a collision only misses a change until the next full pass).
fn ids_below(t: &OwnedTree) -> Vec<[u64; 4]> {
	let mut below = vec![[0u64; 4]; t.len()];
	// (children come after their parent: from the end, each node is done
	// before its parent takes it in)
	for i in (0..t.len()).rev() {
		let mut m = below[i];
		for &c in t.nodes[i].children() {
			if let Some(id) = &t.nodes[c].id {
				let mut h = std::collections::hash_map::DefaultHasher::new();
				id.hash(&mut h);
				let x = h.finish();
				for bit in [x & 255, (x >> 8) & 255] {
					m[(bit / 64) as usize] |= 1 << (bit % 64);
				}
			}
			for k in 0..4 {
				m[k] |= below[c][k];
			}
		}
		below[i] = m;
	}
	below
}

/// Last pass's style of a node, reused while its signature and the sheets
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

/// One pass's styles, per node of the tree.
pub struct Styles {
	pub styles: Vec<Rc<ComputedStyle>>,
	pub looks: Vec<Look>,
	/// how many were worked out (not reused)
	pub computed: usize,
	/// time spent on `::before`/`::after`
	pub pseudo: Duration,
}

/// Every node's style from the last pass, by the key the platform keeps it
/// by (a view's address, or a placeholder's own).
#[derive(Default)]
pub struct Cache {
	map: HashMap<usize, Cached>,
}

impl Cache {
	pub fn contains(&self, key: usize) -> bool {
		self.map.contains_key(&key)
	}

	pub fn clear(&mut self) {
		self.map.clear();
	}

	/// Forget nodes that weren't in the last tree.
	pub fn retain(&mut self, seen: &HashSet<usize>) {
		self.map.retain(|k, _| seen.contains(k));
	}

	/// The styles of every node in `tree` (`keys`, `kinds` and `sigs` are per
	/// node). `full`: work every style out again (else a node whose signature
	/// hasn't changed keeps last pass's).
	pub fn compute(
		&mut self,
		e: &StyleEngine,
		tree: &OwnedTree,
		keys: &[usize],
		kinds: &[Kind],
		sigs: &[u64],
		media: &MediaContext,
		full: bool,
	) -> Styles {
		let generation = crate::sheets::generation();
		let pseudo = e.has_pseudo_rules();
		let n = tree.len();
		let mut styles: Vec<Rc<ComputedStyle>> = Vec::with_capacity(n);
		let mut raws: Vec<TextLook> = Vec::with_capacity(n);
		let mut sets: Vec<TextLook> = Vec::with_capacity(n);
		let mut looks: Vec<Look> = Vec::with_capacity(n);
		let mut computed = 0usize;
		let mut t_pseudo = Duration::ZERO;
		for i in 0..n {
			let key = keys[i];
			let sig = sigs[i];
			if !full
				&& let Some(c) = self.map.get(&key)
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
			let pi = tree.nodes[i].parent();
			let parent = pi.map(|p| &*styles[p]);
			let s = e.compute_in(tree.node(i), parent, media);
			let ctx = e.length_ctx(&s);
			let raw = look::text_values(&s, &ctx);
			let set = look::text_set(&raw, pi.map(|p| &raws[p]), pi.map(|p| &sets[p]));
			let text = if matches!(kinds[i], Kind::Text | Kind::Input) {
				set.clone()
			} else {
				TextLook::default()
			};
			let mut look = look::box_look(&s, &ctx, text);
			if pseudo {
				let tp = Instant::now();
				for (pe, after) in [(PseudoElement::Before, false), (PseudoElement::After, true)] {
					if let Some(ps) = e.compute_pseudo_in(tree.node(i), pe, &s, media)
						&& let Some(g) = look::generated(e, &ps, after)
					{
						look.generated.push(g);
					}
				}
				t_pseudo += tp.elapsed();
			}
			let s = Rc::new(s);
			self.map.insert(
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
		Styles {
			styles,
			looks,
			computed,
			pseudo: t_pseudo,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use bd_css::owned::NodeData;

	fn tree() -> OwnedTree {
		let mut t = OwnedTree::default();
		let root = t.add(None, NodeData::new("div"));
		let mut a = NodeData::new("div");
		a.id = Some("chat-body".into());
		t.add(Some(root), a);
		t.add(Some(root), NodeData::new("text"));
		t
	}

	#[test]
	fn same_tree_same_signatures() {
		assert_eq!(signatures(&tree()), signatures(&tree()));
	}

	#[test]
	fn a_new_id_below_changes_the_parents_signature() {
		let a = signatures(&tree());
		let mut t = tree();
		let mut d = NodeData::new("div");
		d.id = Some("composer".into());
		t.add(Some(2), d);
		let b = signatures(&t);
		assert_ne!(a[0], b[0]);
	}

	#[test]
	fn unchanged_nodes_are_reused() {
		let mut e = StyleEngine::new();
		e.add_sheet(bd_css::Origin::Custom, "custom.css", "#chat-body { background: red }");
		let t = tree();
		let sigs = signatures(&t);
		let keys = [1, 2, 3];
		let kinds = [Kind::Box; 3];
		let media = MediaContext::default();
		let mut c = Cache::default();
		let first = c.compute(&e, &t, &keys, &kinds, &sigs, &media, false);
		assert_eq!(first.computed, 3);
		assert_eq!(first.looks[1].background, Some([1.0, 0.0, 0.0, 1.0]));
		let again = c.compute(&e, &t, &keys, &kinds, &sigs, &media, false);
		assert_eq!(again.computed, 0);
		assert_eq!(again.looks[1].background, Some([1.0, 0.0, 0.0, 1.0]));
	}
}
