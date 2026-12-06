//! The live style tree of one window, kept up to date from GPUI frames.
//!
//! Phoenix's GPUI fork draws incrementally: a frame lays out only what was
//! invalidated. Cached views draw nothing, and animation frames re-lay-out a
//! few leaves with no ancestors. So the tree persists across frames:
//!
//! Every frame is a walk from the window's root view, but only through what
//! changed: typed views (`ViewElement<Entity<T>>`) aren't hooked, so dirty
//! leaves appear right under the root view.
//!
//! - **Rebuild** (first frame, or the window's root element was laid out
//!   anew: an unknown top-level element filling the window from (0,0)).
//!   Cached views that drew nothing keep their subtree, matched by view
//!   scope.
//! - **Patch**: each top-level subtree replaces the node with the
//!   same global id path (elements with an id), else the same arena slot,
//!   if kind and own id agree (else it is counted as unmatched and
//!   ignored: the slot was reused by another element). Subtrees that
//!   aren't in the tree yet go under their id-path parent (exact), or, for
//!   id-less ones with bounds, under the deepest div containing them.
//! - **Moved**: prepaint-only elements update the bounds of their node.
//!
//! Arena slots are session-local pointers used only to find nodes between
//! frames; keys come from names ([`crate::element::child_key`]).

use crate::element::{ElementKind, IdPart, Identity, child_key};
use crate::owned::{NodeData, OwnedTree};
/// (FxHash: these maps are rebuilt every frame; SipHash showed up in profiles)
type HashMap<K, V> = std::collections::HashMap<K, V, rustc_hash::FxBuildHasher>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordKind {
	Element(ElementKind),
	/// `ViewElement<AnyView>` with its view type (if read)
	View(Option<String>),
	/// any other `impl Element` (Phoenix's own, animations, …), by type
	/// path: folded into its child when it wraps exactly one, else a node
	Custom(String),
}

/// What one element's hooks saw in one frame.
#[derive(Clone, Debug)]
pub struct Record {
	pub kind: RecordKind,
	/// arena address of the element (session-local; pairs phases and frames)
	pub slot: usize,
	/// index of the parent record in this frame
	pub parent: Option<u32>,
	pub id_path: Vec<IdPart>,
	pub groups: Vec<String>,
	pub bounds: Option<[f32; 4]>,
	/// Components (`RenderOnce` types) whose `render` returned this element,
	/// outermost first
	pub components: Vec<String>,
	/// Views whose `render` returned this element without a hooked view
	/// element around it (typed `ViewElement<Entity<T>>`), outermost first
	pub views: Vec<String>,
	/// the string a text element draws (`&str`, `SharedString`, `StyledText`)
	pub text: Option<String>,
	/// a view's GPUI entity id: stable for as long as the view exists, so a
	/// cached view (which draws nothing) finds the subtree it drew before
	pub entity: Option<u64>,
	/// laid out (with no parent record) while an element from an earlier
	/// frame was being prepainted/painted: that element's slot. A list that
	/// keeps itself lays out its visible items this way every frame; they
	/// replace its children.
	pub parent_slot: Option<usize>,
	/// signature of its own layout node (what it holds), 0: none. Ties a
	/// node of the tree to the layout node of a later frame
	pub layout_sig: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Frame {
	pub records: Vec<Record>,
	/// prepaint-only elements: (slot, bounds)
	pub moved: Vec<(usize, [f32; 4])>,
	/// `.group()` names of elements painted but not laid out this frame
	pub groups: Vec<(usize, String)>,
	/// GPUI drew the whole window (a refresh): the tree is rebuilt from it
	/// (cached views grafted from the tree before)
	pub full: bool,
}

#[derive(Clone, Debug)]
pub struct Node {
	pub key: u64,
	pub identity: Identity,
	pub bounds: Option<[f32; 4]>,
	/// subtree kept from an earlier frame (cached view)
	pub reused: bool,
	pub slot: usize,
	/// key of the innermost view this element is the root of
	pub view_scope: Option<u64>,
	/// scopes of the views around that one whose root this also is
	/// (`Frame → DiscordApp → Workspace`): any of them may be cached later
	pub outer_scopes: Vec<u64>,
	/// what a text element draws (inspector display)
	pub text: Option<String>,
	/// its layout node's signature (see [`Record::layout_sig`])
	pub layout_sig: u64,
	pub children: Vec<Node>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
	pub frames: u64,
	pub full: u64,
	pub partial: u64,
	/// partial-frame subtrees put in place
	pub patched: u64,
	/// partial-frame subtrees with no (matching) node
	pub unmatched: u64,
	/// new id'd subtrees placed under their id-path parent
	pub attached: u64,
	/// new id-less subtrees placed under the deepest div containing them
	pub contained: u64,
	pub moved: u64,
	/// groups applied to persisted nodes
	pub grouped: u64,
	/// items laid out by a kept element the tree has no node for
	pub under_lost: u64,
	/// refresh frames too small to be the whole window (applied as partial)
	pub small_refreshes: u64,
}

pub struct LiveTree {
	root: Node,
	/// slot → child-index path from the root
	index: HashMap<usize, Vec<u32>>,
	/// global id path → child-index path (elements with an id)
	by_id: HashMap<Vec<IdPart>, Vec<u32>>,
	pub stats: Stats,
	/// the latest partial-frame subtrees that found no place (diagnostics)
	pub lost: Vec<String>,
	/// changes whenever the tree does (unique across trees)
	pub revision: u64,
}

fn next_revision() -> u64 {
	static REV: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
	REV.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn changes(s: &Stats) -> u64 {
	s.full + s.patched + s.attached + s.contained + s.moved + s.grouped
}

impl LiveTree {
	pub fn new(root_key: u64) -> Self {
		LiveTree {
			root: empty(root_key),
			index: HashMap::default(),
			by_id: HashMap::default(),
			stats: Stats::default(),
			lost: vec![],
			revision: next_revision(),
		}
	}

	pub fn root(&self) -> &Node {
		&self.root
	}

	pub fn len(&self) -> usize {
		count(&self.root)
	}

	pub fn is_empty(&self) -> bool {
		self.root.children.is_empty()
	}

	pub fn apply(&mut self, frame: &Frame) {
		let before = changes(&self.stats);
		self.apply_inner(frame);
		if changes(&self.stats) != before {
			self.revision = next_revision();
		}
	}

	fn apply_inner(&mut self, frame: &Frame) {
		self.stats.frames += 1;
		let (tops, under) = {
			let root = &self.root;
			let index = &self.index;
			forest_split(&frame.records, self.root.key, &|s| {
				let path = index.get(&s)?;
				path.iter().try_fold(root, |n, &i| n.children.get(i as usize)).map(|n| n.key)
			})
		};
		// the window's root element was laid out anew (or this is the first
		// frame): the frame holds the whole tree, except cached views
		let new_root = self.root.children.is_empty() || tops.iter().any(|t| self.locate(t).is_none() && is_window_root(t));
		let mut rebuild = !tops.is_empty() && (frame.full || new_root);
		// cached views (placeholders) get what they drew before, from the
		// tree as it is now, before anything in it changes. Only what is
		// used is copied
		let (mut tops, mut under) = (tops, under);
		if tops.iter().chain(under.iter().flat_map(|u| &u.1)).any(has_placeholder) {
			let mut by_scope = HashMap::default();
			index_scopes(&self.root, &mut by_scope);
			let mut by_view = vec![];
			index_drawn_views(&self.root, &mut by_view);
			let mut by_bounds = HashMap::default();
			index_drawn_boxes(&self.root, None, &mut by_bounds);
			let refs = Prev {
				by_scope,
				by_view,
				by_bounds,
			};
			let fill = |list: &mut Vec<Node>| {
				let mut holder = empty(0);
				holder.children = std::mem::take(list);
				*list = holder.children;
			};
			if rebuild {
				fill(&mut tops);
			} else {
				// (a partial frame's top takes an old node's place itself)
				for t in &mut tops {
					graft(t, &refs);
				}
			}
			for (_, sub) in &mut under {
				fill(sub);
			}
		}
		// (a refresh that drew only a little of the window, e.g. one
		// animation, isn't the whole window: it goes in where it belongs)
		// (a refresh with nothing in it the tree doesn't have, and less of
		// it: what it didn't draw is still there, e.g. one animation
		// redrawn. A window that changed brings elements of its own)
		if rebuild && self.len() >= 20 {
			let new: usize = tops.iter().map(count).sum();
			if new < self.len() {
				let mut known = rustc_hash::FxHashSet::default();
				signatures(&self.root, &mut known);
				let mut fresh = rustc_hash::FxHashSet::default();
				for t in &tops {
					signatures(t, &mut fresh);
				}
				// (or under half of it: not the whole window either)
				if fresh.is_subset(&known) || new * 2 < self.len() {
					rebuild = false;
					tops.clear();
					self.stats.small_refreshes += 1;
				}
			}
		}
		if rebuild {
			self.stats.full += 1;
			let mut root = empty(self.root.key);
			root.children = tops;
			reparent_by_id_prefix(&mut root);
			rekey_children(&mut root);
			self.root = root;
			self.reindex();
		} else if !tops.is_empty() {
			self.stats.partial += 1;
			let mut patched = false;
			// (a frame's top that is only a layout box around what was drawn,
			// with no name or id to place it by: what is in it goes in on its
			// own, each where it is found)
			let mut placed_tops = vec![];
			let mut todo = tops;
			while let Some(t) = todo.pop() {
				let bare = t.identity.kind == ElementKind::Box
					&& t.identity.id_path.is_empty()
					&& t.identity.views.is_empty()
					&& t.identity.components.is_empty()
					&& t.identity.elements.is_empty()
					&& !t.children.is_empty();
				if bare && self.locate(&t).is_none() {
					todo.extend(t.children);
				} else {
					placed_tops.push(t);
				}
			}
			placed_tops.reverse();
			for mut t in placed_tops {
				let Some(path) = self.locate(&t) else {
					// new id'd subtree: its id path says where it belongs
					if let Some(parent) = self.id_parent(&t.identity.id_path) {
						if let Some(p) = at_path_mut(&mut self.root, &parent) {
							p.children.push(t);
							rekey_children(p);
							self.reindex();
							self.stats.attached += 1;
							continue;
						}
					}
					// id-less subtree that changed size or moved a little (a row
					// redrawn taller on hover and back): it takes the place of
					// the node of its kind and names it mostly overlaps
					if t.identity.id_path.is_empty()
						&& let Some(path) = similar(&self.root, &t)
						&& let Some((_, old)) = at_mut(&mut self.root, &path)
					{
						inherit_names(&mut t, old);
						t.key = old.key;
						t.view_scope = old.view_scope;
						t.outer_scopes = old.outer_scopes.clone();
						rekey_children(&mut t);
						*old = t;
						patched = true;
						self.stats.patched += 1;
						continue;
					}
					// id-less subtree with bounds: under the deepest div that
					// contains it, replacing a same-kind child with the same
					// bounds (id-less elements get new arena slots each time)
					if t.identity.id_path.is_empty() {
						if let Some(b) = t.bounds.filter(|b| b[2] > 0.0 && b[3] > 0.0) {
							if let Some(parent) = deepest_containing(&self.root, b, vec![]) {
								if let Some(p) = at_path_mut(&mut self.root, &parent) {
									// (or of another kind when it has no names: the same
									// item laid out again from a cached view, as a
									// plain layout box this time)
									match p
										.children
										.iter()
										.position(|c| c.identity.kind == t.identity.kind && c.bounds == t.bounds)
										.or_else(|| p.children.iter().position(|c| same_box(c.bounds, t.bounds) && names_within(&t, c)))
									{
										Some(i) => {
											inherit_names(&mut t, &p.children[i]);
											p.children[i] = t
										}
										None => p.children.push(t),
									}
									rekey_children(p);
									self.reindex();
									self.stats.contained += 1;
									continue;
								}
							}
						}
					}
					self.stats.unmatched += 1;
					note_lost(&mut self.lost, "no place", &t);
					continue;
				};
				let Some((_, old)) = at_mut(&mut self.root, &path) else {
					self.stats.unmatched += 1;
					note_lost(&mut self.lost, "path gone", &t);
					continue;
				};
				if old.identity.kind != t.identity.kind || old.identity.own_id() != t.identity.own_id() {
					self.stats.unmatched += 1;
					note_lost(&mut self.lost, "kind/id differ", &t);
					continue;
				}
				// the subtree takes the old node's place: its key and the views
				// it is the root of (a partial frame's view records are those
				// of whatever view started the walk, usually the window root)
				t.key = old.key;
				t.identity.views = old.identity.views.clone();
				// (and the components/wrappers that rendered it: their render
				// didn't run again this frame, so the frame doesn't name them)
				if t.identity.components.is_empty() {
					t.identity.components = old.identity.components.clone();
				}
				if t.identity.elements.is_empty() {
					t.identity.elements = old.identity.elements.clone();
				}
				t.view_scope = old.view_scope;
				t.outer_scopes = old.outer_scopes.clone();
				rekey_children(&mut t);
				*old = t;
				patched = true;
				self.stats.patched += 1;
			}
			if patched {
				self.reindex();
			}
		}
		// a kept element's newly laid out content (a list's visible items):
		// its children now
		if !under.is_empty() {
			let mut changed = false;
			for (slot, mut sub) in under {
				let Some(path) = self.index.get(&slot).cloned() else {
					self.stats.under_lost += 1;
					continue;
				};
				let Some(n) = at_path_mut(&mut self.root, &path) else {
					self.stats.under_lost += 1;
					continue;
				};
				let mut holder = empty(n.key);
				holder.children = std::mem::take(&mut sub);
				// each one takes the place of what it overlaps (the same item
				// before, or what was where it is now); the rest stay (a list
				// lays out only the items that changed)
				for mut new in holder.children {
					let old = n
						.children
						.iter()
						.position(|c| (c.view_scope.is_some() && c.view_scope == new.view_scope) || overlap_half(c.bounds, new.bounds));
					// (the same item laid out again without its view rendering
					// (cached): it keeps the names that view gave it)
					if let Some(o) = old.map(|i| &n.children[i])
						&& same_box(o.bounds, new.bounds)
					{
						inherit_names(&mut new, o);
					}
					n.children
						.retain(|c| !((c.view_scope.is_some() && c.view_scope == new.view_scope) || overlap_half(c.bounds, new.bounds)));
					match old {
						Some(at) => n.children.insert(at.min(n.children.len()), new),
						None => n.children.push(new),
					}
				}
				rekey_children(n);
				self.stats.attached += 1;
				changed = true;
			}
			if changed {
				self.reindex();
			}
		}
		for (slot, g) in &frame.groups {
			if let Some(path) = self.index.get(slot).cloned() {
				if let Some((_, n)) = at_mut(&mut self.root, &path) {
					if !n.identity.groups.contains(g) {
						n.identity.groups.push(g.clone());
						self.stats.grouped += 1;
					}
				}
			}
		}
		// (an element prepainted where it was laid out before: it moved. Its
		// address can be another element's by now, as GPUI reuses its arena:
		// only a node of the same size takes the new place)
		for &(slot, b) in &frame.moved {
			if let Some(path) = self.index.get(&slot).cloned() {
				if let Some((_, n)) = at_mut(&mut self.root, &path) {
					// (or collapsed: `display: none` took it out of layout)
					if n.bounds.is_none_or(|o| (o[2] - b[2]).abs() < 1.0 && (o[3] - b[3]).abs() < 1.0) || b[2] <= 0.0 || b[3] <= 0.0 {
						n.bounds = Some(b);
						self.stats.moved += 1;
					}
				}
			}
		}
	}

	/// Where a frame's top-level subtree belongs: by global id path
	/// (unique within the window), else by arena slot.
	fn locate(&self, t: &Node) -> Option<Vec<u32>> {
		(!t.identity.id_path.is_empty())
			.then(|| self.by_id.get(&t.identity.id_path))
			.flatten()
			.or_else(|| {
				// (by address only where the node there is this element: about
				// its box, or with no box to tell. GPUI reuses its arena)
				self.index.get(&t.slot).filter(|path| {
					path.iter()
						.try_fold(&self.root, |n, &i| n.children.get(i as usize))
						.is_some_and(|n| match (n.bounds, t.bounds) {
							// (about its box, or the same size moved elsewhere: a
							// list row moved up when one above it is hidden)
							(Some(o), Some(b)) => {
								(overlap_half(Some(o), Some(b)) && (o[2] - b[2]).abs() <= o[2].max(b[2]) * 0.5)
									|| ((o[2] - b[2]).abs() < 1.0 && (o[3] - b[3]).abs() < 1.0)
							}
							_ => true,
						})
				})
			})
			.cloned()
	}

	/// Path of the deepest node whose id path is a proper prefix of `ids`.
	fn id_parent(&self, ids: &[IdPart]) -> Option<Vec<u32>> {
		(1..ids.len()).rev().find_map(|k| self.by_id.get(&ids[..k]).cloned())
	}

	fn reindex(&mut self) {
		let (index, by_id) = (&mut self.index, &mut self.by_id);
		index.clear();
		by_id.clear();
		walk_paths(&self.root, &mut vec![], &mut |n, path| {
			if n.slot != 0 {
				index.insert(n.slot, path.to_vec());
			}
			if !n.identity.id_path.is_empty() {
				by_id.insert(n.identity.id_path.clone(), path.to_vec());
			}
		});
	}

	/// The tree as an [`OwnedTree`] for selector matching, with each node's
	/// key in `NodeData::external`.
	pub fn to_owned_tree(&self) -> OwnedTree {
		let mut t = OwnedTree::default();
		fn add(t: &mut OwnedTree, parent: Option<usize>, n: &Node) {
			let mut d: NodeData = n.identity.to_node();
			d.external = n.key;
			let i = t.add(parent, d);
			for c in &n.children {
				add(t, Some(i), c);
			}
		}
		add(&mut t, None, &self.root);
		id_prefix_classes(&self.root, &mut t, &mut 0);
		t
	}
}

fn note_lost(lost: &mut Vec<String>, why: &str, t: &Node) {
	let mut names: Vec<&str> = t
		.identity
		.views
		.iter()
		.chain(&t.identity.components)
		.chain(&t.identity.elements)
		.map(|v| v.rsplit("::").next().unwrap_or(v))
		.collect();
	names.truncate(4);
	lost.push(format!(
		"{why}: {} {:?} {:?} ids {} children {}",
		t.identity.kind.tag(),
		names,
		t.bounds.map(|b| b.map(|v| v as i32)),
		t.identity.id_path.len(),
		t.children.len()
	));
	if lost.len() > 8 {
		lost.remove(0);
	}
}

fn empty(key: u64) -> Node {
	Node {
		key,
		identity: Identity::default(),
		bounds: None,
		reused: false,
		slot: 0,
		view_scope: None,
		outer_scopes: vec![],
		text: None,
		layout_sig: 0,
		children: vec![],
	}
}

/// Looks like the window's root element: a div filling the window from
/// (0,0) (deferred/anchored overlays can be window-sized too; they are not).
fn is_window_root(t: &Node) -> bool {
	t.identity.kind == ElementKind::Div && t.bounds.is_some_and(|b| b[0] == 0.0 && b[1] == 0.0 && b[2] >= 100.0 && b[3] >= 100.0)
}

fn count(n: &Node) -> usize {
	1 + n.children.iter().map(count).sum::<usize>()
}

/// What a subtree's element ids have in common, for [`id_prefix_classes`].
struct IdsBelow {
	/// hyphen segments every id below shares (from the first one seen)
	common: Vec<String>,
	/// a second, different id was seen
	several: bool,
	first: String,
}

/// Classes from the ids Discord gives elements: a node that is the closest
/// common ancestor of two or more different ids sharing their first two or
/// more hyphen segments gets that prefix as a class. The box around
/// `#activity-feedback-help` and `#activity-feedback-back` becomes
/// `.activity-feedback`. Read at runtime from names Phoenix needs to work,
/// so it holds on stripped builds (decision 2026-12-05). `next` walks
/// `tree`'s nodes in the order `to_owned_tree` added them.
fn id_prefix_classes(n: &Node, tree: &mut OwnedTree, next: &mut usize) -> Option<IdsBelow> {
	let me = *next;
	*next += 1;
	let mut acc: Option<IdsBelow> = None;
	let mut sources = 0;
	let merge = |acc: &mut Option<IdsBelow>, b: IdsBelow| match acc {
		None => *acc = Some(b),
		Some(a) => {
			if b.several || b.first != a.first {
				a.several = true;
			}
			let k = a.common.iter().zip(&b.common).take_while(|(x, y)| x == y).count();
			a.common.truncate(k);
		}
	};
	if let Some(name) = n.identity.own_id().and_then(IdPart::name) {
		sources += 1;
		let b = IdsBelow {
			common: name.split('-').map(str::to_owned).collect(),
			several: false,
			first: name.to_owned(),
		};
		merge(&mut acc, b);
	}
	for c in &n.children {
		if let Some(b) = id_prefix_classes(c, tree, next) {
			sources += 1;
			merge(&mut acc, b);
		}
	}
	if let Some(a) = &acc
		&& a.several
		&& sources >= 2
		&& a.common.len() >= 2
		&& a.common.iter().all(|s| !s.is_empty())
	{
		let class = a.common.join("-");
		let d = &mut tree.nodes[me];
		if !d.classes.contains(&class) {
			d.classes.push(class);
		}
	}
	acc
}

/// Every node below `n` with its path (child indices from `n`), depth
/// first, parents before children. One path buffer for the whole walk.
fn walk_paths(n: &Node, path: &mut Vec<u32>, f: &mut impl FnMut(&Node, &[u32])) {
	if !path.is_empty() {
		f(n, path);
	}
	for (i, c) in n.children.iter().enumerate() {
		path.push(i as u32);
		walk_paths(c, path, f);
		path.pop();
	}
}

/// Path of the deepest div whose bounds strictly contain `b` (not equal:
/// an element with the same bounds is more likely a sibling or itself).
/// Every name `new` has, `old` has too (it is `old` with fewer of its
/// views/components rendering this frame).
fn names_within(new: &Node, old: &Node) -> bool {
	let all = |n: &Node| {
		n.identity
			.views
			.iter()
			.chain(&n.identity.components)
			.chain(&n.identity.elements)
			.cloned()
			.collect::<Vec<_>>()
	};
	let o = all(old);
	all(new).iter().all(|x| o.contains(x))
}

/// `new` takes `old`'s place: names it lacks come from `old` (a view or
/// component that didn't render again this frame). Only of the same box: a
/// wrapper around it is another element.
fn inherit_names(new: &mut Node, old: &Node) {
	if !names_within(new, old) || !same_box(new.bounds, old.bounds) {
		return;
	}
	let fill = |n: &mut Vec<String>, o: &Vec<String>| {
		if n.iter().all(|x| o.contains(x)) && n.len() < o.len() {
			*n = o.clone();
		}
	};
	// (views only into a node no render named this time, a cached one: one
	// a view rendered is named by that view; else a name taken once, from a
	// frame that named it wrongly, would stay on it for good)
	if new.identity.views.is_empty() {
		new.identity.views = old.identity.views.clone();
	}
	fill(&mut new.identity.components, &old.identity.components);
	fill(&mut new.identity.elements, &old.identity.elements);
	if new.view_scope.is_none() {
		new.view_scope = old.view_scope;
	}
	if new.outer_scopes.is_empty() {
		new.outer_scopes = old.outer_scopes.clone();
	}
}

/// What each node is, apart from where: kind, id path and names.
fn signatures(n: &Node, out: &mut rustc_hash::FxHashSet<u64>) {
	use std::hash::{Hash, Hasher};
	let mut h = rustc_hash::FxHasher::default();
	n.identity.kind.hash(&mut h);
	n.identity.id_path.hash(&mut h);
	n.identity.views.hash(&mut h);
	n.identity.components.hash(&mut h);
	n.identity.elements.hash(&mut h);
	out.insert(h.finish());
	n.children.iter().for_each(|c| signatures(c, out));
}

fn same_box(a: Option<[f32; 4]>, b: Option<[f32; 4]>) -> bool {
	matches!((a, b), (Some(a), Some(b)) if (0..4).all(|k| (a[k] - b[k]).abs() < 0.5))
}

/// The node most like `t` (same kind, same names, at least half of it
/// overlapping): `t` redrawn at a new size or place.
fn similar(root: &Node, t: &Node) -> Option<Vec<u32>> {
	let tb = t.bounds.filter(|b| b[2] > 0.0 && b[3] > 0.0)?;
	// (with no names at all: only exactly where a node is)
	let nameless = t.identity.views.is_empty() && t.identity.components.is_empty() && t.identity.elements.is_empty();
	let area = |a: [f32; 4], b: [f32; 4]| {
		let w = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
		let h = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
		if w > 0.0 && h > 0.0 { w * h } else { 0.0 }
	};
	fn walk(n: &Node, t: &Node, path: &mut Vec<u32>, best: &mut Option<(f32, Vec<u32>)>, score: &dyn Fn(&Node) -> Option<f32>) {
		for (i, c) in n.children.iter().enumerate() {
			path.push(i as u32);
			if let Some(s) = score(c)
				&& best.as_ref().is_none_or(|b| s > b.0)
			{
				*best = Some((s, path.clone()));
			}
			walk(c, t, path, best, score);
			path.pop();
		}
	}
	let score = |c: &Node| -> Option<f32> {
		// (its names, or more: the same item with some of its views
		// cached this frame; then any kind, as the item is laid out as a
		// plain box)
		let same_names =
			c.identity.views == t.identity.views && c.identity.components == t.identity.components && c.identity.elements == t.identity.elements;
		if !c.identity.id_path.is_empty()
			|| !names_within(t, c)
			|| (same_names && c.identity.kind != t.identity.kind)
			|| (!same_names && !same_box(c.bounds, Some(tb)))
			|| (nameless && !same_box(c.bounds, Some(tb)))
			|| (nameless && c.children.is_empty() && t.children.is_empty() && c.identity.kind != t.identity.kind)
		{
			return None;
		}
		// (overlapping at least half of the larger of the two: about the
		// same box, not one inside the other)
		let cb = c.bounds?;
		let o = area(cb, tb);
		(o * 2.0 >= (cb[2] * cb[3]).max(tb[2] * tb[3])).then_some(o)
	};
	let mut best = None;
	walk(root, t, &mut vec![], &mut best, &score);
	best.map(|b| b.1)
}

fn deepest_containing(n: &Node, b: [f32; 4], path: Vec<u32>) -> Option<Vec<u32>> {
	for (i, c) in n.children.iter().enumerate() {
		if c.identity.kind == ElementKind::Div && c.bounds.is_some_and(|cb| contains(cb, b) && cb != b) {
			let mut p = path.clone();
			p.push(i as u32);
			return deepest_containing(c, b, p.clone()).or(Some(p));
		}
	}
	None
}

fn contains(o: [f32; 4], i: [f32; 4]) -> bool {
	i[0] >= o[0] - 0.5 && i[1] >= o[1] - 0.5 && i[0] + i[2] <= o[0] + o[2] + 0.5 && i[1] + i[3] <= o[1] + o[3] + 0.5
}

fn at_path_mut<'a>(n: &'a mut Node, path: &[u32]) -> Option<&'a mut Node> {
	path.iter().try_fold(n, |n, &i| n.children.get_mut(i as usize))
}

/// Move top-level id'd subtrees under the deepest node whose id path is a
/// proper prefix of theirs (GPUI's id paths are exact ancestry; the frame
/// nesting misses elements BD doesn't hook).
fn reparent_by_id_prefix(root: &mut Node) {
	// One index per round, not per move: every top that can move to a parent
	// in a top that isn't moving this round moves together. A round whose
	// moves all land in moving tops moves just the first, as one move at a
	// time always did (then the next round sees where it went).
	loop {
		let mut by_id: HashMap<Vec<IdPart>, Vec<u32>> = HashMap::default();
		walk_paths(root, &mut vec![], &mut |n, path| {
			let ids = &n.identity.id_path;
			if !ids.is_empty() && !by_id.contains_key(ids) {
				by_id.insert(ids.clone(), path.to_vec());
			}
		});
		let moves: Vec<(usize, Vec<u32>)> = root
			.children
			.iter()
			.enumerate()
			.filter_map(|(i, t)| {
				let ids = &t.identity.id_path;
				(1..ids.len())
					.rev()
					.find_map(|k| by_id.get(&ids[..k]))
					.filter(|p| p.first() != Some(&(i as u32)))
					.map(|p| (i, p.clone()))
			})
			.collect();
		if moves.is_empty() {
			break;
		}
		let moving: std::collections::HashSet<u32> = moves.iter().map(|m| m.0 as u32).collect();
		let mut batch: Vec<(usize, Vec<u32>)> = moves.iter().filter(|(_, p)| !moving.contains(&p[0])).cloned().collect();
		if batch.is_empty() {
			batch = vec![moves[0].clone()];
		}
		// take the moving tops out (last first, so indices hold), then
		// shift each target's top index past the ones taken out before it
		let removed: Vec<u32> = batch.iter().map(|m| m.0 as u32).collect();
		let mut taken: Vec<(usize, Node)> = vec![];
		for &(i, _) in batch.iter().rev() {
			taken.push((i, root.children.remove(i)));
		}
		taken.reverse();
		let mut stuck = false;
		for ((i, t), (_, mut parent)) in taken.into_iter().zip(batch) {
			let _ = i;
			parent[0] -= removed.iter().filter(|&&r| r < parent[0]).count() as u32;
			match at_path_mut(root, &parent) {
				Some(p) => p.children.push(t),
				None => {
					root.children.push(t);
					stuck = true;
				}
			}
		}
		if stuck {
			break;
		}
	}
}

/// (parent key, node) at `path`.
fn at_mut<'a>(n: &'a mut Node, path: &[u32]) -> Option<(u64, &'a mut Node)> {
	let (&last, init) = path.split_last()?;
	let parent = init.iter().try_fold(n, |n, &i| n.children.get_mut(i as usize))?;
	let key = parent.key;
	parent.children.get_mut(last as usize).map(|c| (key, c))
}

fn index_scopes<'a>(n: &'a Node, m: &mut HashMap<u64, &'a Node>) {
	for s in n.view_scope.iter().chain(&n.outer_scopes) {
		m.insert(*s, n);
	}
	n.children.iter().for_each(|c| index_scopes(c, m));
}

/// Cached views draw no elements; reuse the node they had before (keys are
/// recomputed by the caller).
/// What a cached view can be grafted back from: subtrees by view scope, and
/// drawn views by (view type, bounds) for when the scope doesn't match
/// (keys shift when siblings come and go between frames).
struct Prev<'a> {
	by_scope: HashMap<u64, &'a Node>,
	by_view: Vec<(&'a [String], [f32; 4], &'a Node)>,
	/// nodes with content, by box (the outermost of a same-box chain)
	by_bounds: HashMap<[i32; 4], &'a Node>,
}

fn index_drawn_boxes<'a>(n: &'a Node, parent: Option<[f32; 4]>, out: &mut HashMap<[i32; 4], &'a Node>) {
	if let Some(b) = n.bounds
		&& b[2] > 0.0
		&& b[3] > 0.0
		&& !n.children.is_empty()
		&& parent != Some(b)
	{
		out.entry(b.map(|v| (v * 4.0).round() as i32)).or_insert(n);
	}
	n.children.iter().for_each(|c| index_drawn_boxes(c, n.bounds, out));
}

/// The two boxes overlap by at least half of the smaller one.
fn overlap_half(a: Option<[f32; 4]>, b: Option<[f32; 4]>) -> bool {
	let (Some(a), Some(b)) = (a, b) else { return false };
	let w = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
	let h = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
	w > 0.0 && h > 0.0 && w * h * 2.0 >= (a[2] * a[3]).min(b[2] * b[3])
}

fn has_placeholder(n: &Node) -> bool {
	(n.reused && n.children.is_empty()) || n.children.iter().any(has_placeholder)
}

fn index_drawn_views<'a>(n: &'a Node, out: &mut Vec<(&'a [String], [f32; 4], &'a Node)>) {
	if let Some(b) = n.bounds
		&& !n.identity.views.is_empty()
		&& !(n.reused && n.children.is_empty())
	{
		out.push((&n.identity.views, b, n));
	}
	n.children.iter().for_each(|c| index_drawn_views(c, out));
}

impl Prev<'_> {
	fn find(&self, c: &Node) -> Option<&Node> {
		if let Some(p) = c.view_scope.and_then(|s| self.by_scope.get(&s)) {
			return Some(p);
		}
		// same view type at the same place: the same view
		let b = c.bounds?;
		let Some(v) = c.identity.views.last() else {
			// a cached view with no name: what was drawn in exactly its box
			return self.by_bounds.get(&b.map(|v| (v * 4.0).round() as i32)).copied();
		};
		// (any view of the chain: a view can render straight into another)
		let same = self
			.by_view
			.iter()
			.find(|(ov, ob, _)| ov.contains(v) && (0..4).all(|k| (ob[k] - b[k]).abs() <= 1.0));
		// or drawn inside it: the cached view's element is its own box, the
		// node it drew may be the content within (a row inside its padding);
		// the largest such one
		same.or_else(|| {
			self.by_view
				.iter()
				.filter(|(ov, ob, _)| ov.contains(v) && ob[2] > 0.0 && ob[3] > 0.0 && contains([b[0] - 1.0, b[1] - 1.0, b[2] + 2.0, b[3] + 2.0], *ob))
				.max_by(|x, y| (x.1[2] * x.1[3]).total_cmp(&(y.1[2] * y.1[3])))
		})
		// or where it mostly was (its box shifted a little between layouts)
		.or_else(|| self.by_view.iter().find(|(ov, ob, _)| ov.contains(v) && overlap_half(Some(*ob), Some(b))))
		.map(|(_, _, n)| *n)
	}
}

fn graft(n: &mut Node, prev: &Prev<'_>) {
	for c in &mut n.children {
		if c.reused && c.children.is_empty() {
			if let Some(p) = prev.find(c) {
				let bounds = c.bounds;
				*c = (*p).clone();
				c.reused = true;
				// where the view is now (it may have moved), unless what it
				// drew is still there inside it (its content, in padding)
				if let Some(b) = bounds
					&& !p.bounds.is_some_and(|o| contains([b[0] - 1.0, b[1] - 1.0, b[2] + 2.0, b[3] + 2.0], o))
				{
					c.bounds = Some(b);
				}
			}
		} else {
			graft(c, prev);
		}
	}
}

/// Recompute children's keys under `n.key` (same rule as [`forest`]).
fn rekey_children(n: &mut Node) {
	let mut ord: HashMap<ElementKind, u32> = HashMap::default();
	for c in &mut n.children {
		let own = c.identity.own_id().filter(|p| !matches!(p, IdPart::Other(_))).cloned();
		let o = if own.is_some() { 0 } else { next(&mut ord, c.identity.kind) };
		c.key = child_key(n.key, c.identity.kind, own.as_ref(), o);
		rekey_children(c);
	}
}

fn next<K: std::hash::Hash + Eq>(m: &mut HashMap<K, u32>, k: K) -> u32 {
	let e = m.entry(k).or_insert(0);
	*e += 1;
	*e - 1
}

/// One layout node GPUI's layout engine (taffy) created this frame: its id
/// and its children's ids, as passed to `TaffyLayoutEngine::request_layout`.
#[derive(Clone, Debug)]
pub struct LayoutNode {
	pub id: u64,
	pub children: Vec<u64>,
	/// what it holds, hashed (0: unknown)
	pub sig: u64,
}

/// Slot of a box that only exists as a layout node (no element of its own).
pub const LAYOUT_BOX_SLOT: usize = 1 << 62;

/// Nest records the way the layout engine nests their boxes. Elements hang
/// off whatever element was laying them out, but frameworks on top of GPUI
/// (Discord's `mana_html`) create layout boxes for containers without any
/// element: a list row's icon and label are elements, the row is only a
/// layout node. Every such box becomes a `box` record between the elements
/// it contains and the element (or the record's old parent) above it.
/// `el_node[i]` is the layout node record `i` created, if known. Records
/// come back in tree order (parents before children).
pub fn regroup(recs: Vec<Record>, nodes: &[LayoutNode], el_node: &[Option<u64>]) -> Vec<Record> {
	if nodes.is_empty() {
		return recs;
	}
	let mut parent_of: HashMap<u64, u64> = HashMap::default();
	for n in nodes {
		for &c in &n.children {
			parent_of.insert(c, n.id);
		}
	}
	// records sharing a layout node are a chain of wrappers around one
	// element (view → DocScope → div): the outermost is what moves, the
	// innermost is what the node's children go into
	let mut node_rec: HashMap<u64, u32> = HashMap::default();
	let mut node_inner: HashMap<u64, u32> = HashMap::default();
	for (i, n) in el_node.iter().enumerate() {
		if let Some(n) = n {
			node_rec.entry(*n).or_insert(i as u32);
			node_inner.insert(*n, i as u32);
		}
	}
	let mut recs = recs;
	let mut boxes: HashMap<u64, u32> = HashMap::default();
	let n_el = recs.len();
	for i in 0..n_el {
		let Some(Some(mut node)) = el_node.get(i).copied() else { continue };
		if node_rec.get(&node) != Some(&(i as u32)) {
			continue; // a wrapper's child: stays under the wrapper
		}
		let old_parent = recs[i].parent;
		// the top of a (partial) frame stays the top, and nothing goes in
		// between it and its children: boxes there would carry this frame's
		// layout ids and never match the persisted tree
		if old_parent.is_none_or(|p| recs.get(p as usize).is_none_or(|pr| pr.parent.is_none())) {
			continue;
		}
		let mut child = i as u32;
		loop {
			let Some(&p) = parent_of.get(&node) else {
				// a layout root (laid out on its own): keep the old parent
				if child as usize != i {
					recs[child as usize].parent = old_parent;
				}
				break;
			};
			if let Some(&e) = node_inner.get(&p) {
				// the next box up is an element's: nest under it
				if child as usize != i || recs[i].parent != Some(e) {
					recs[child as usize].parent = Some(e);
				}
				break;
			}
			match boxes.get(&p) {
				Some(&b) => {
					recs[child as usize].parent = Some(b);
					break;
				}
				None => {
					let b = recs.len() as u32;
					recs.push(Record {
						kind: RecordKind::Element(ElementKind::Box),
						slot: LAYOUT_BOX_SLOT | (p as usize & (LAYOUT_BOX_SLOT - 1)),
						parent: None,
						id_path: vec![],
						groups: vec![],
						bounds: None,
						components: vec![],
						views: vec![],
						text: None,
						entity: None,
						parent_slot: recs[child as usize].parent_slot,
						layout_sig: nodes.iter().find(|n| n.id == p).map(|n| n.sig).unwrap_or(0),
					});
					boxes.insert(p, b);
					recs[child as usize].parent = Some(b);
					child = b;
					node = p;
				}
			}
		}
	}
	reorder(recs)
}

/// Parents before children, siblings in the order their first record came
/// (layout boxes sit where their first content was).
fn reorder(recs: Vec<Record>) -> Vec<Record> {
	let n = recs.len();
	// earliest original index in each subtree: sibling order
	let mut first: Vec<usize> = (0..n).collect();
	let mut kids: Vec<Vec<usize>> = vec![vec![]; n];
	let mut tops = vec![];
	for (i, r) in recs.iter().enumerate() {
		match r.parent {
			Some(p) if (p as usize) < n && p as usize != i => kids[p as usize].push(i),
			_ => tops.push(i),
		}
	}
	fn first_of(i: usize, kids: &[Vec<usize>], first: &mut [usize], seen: &mut [bool]) -> usize {
		if seen[i] {
			return first[i];
		}
		seen[i] = true;
		let mut m = first[i];
		for &k in &kids[i] {
			m = m.min(first_of(k, kids, first, seen));
		}
		first[i] = m;
		m
	}
	let mut seen = vec![false; n];
	for i in 0..n {
		first_of(i, &kids, &mut first, &mut seen);
	}
	for k in &mut kids {
		k.sort_by_key(|&c| first[c]);
	}
	tops.sort_by_key(|&t| first[t]);
	let mut order = Vec::with_capacity(n);
	let mut stack: Vec<usize> = tops.into_iter().rev().collect();
	let mut placed = vec![false; n];
	while let Some(i) = stack.pop() {
		if std::mem::replace(&mut placed[i], true) {
			continue;
		}
		order.push(i);
		stack.extend(kids[i].iter().rev());
	}
	let mut new_index = vec![0u32; n];
	for (ni, &oi) in order.iter().enumerate() {
		new_index[oi] = ni as u32;
	}
	let mut old: Vec<Option<Record>> = recs.into_iter().map(Some).collect();
	order
		.iter()
		.map(|&oi| {
			let mut r = old[oi].take().unwrap();
			r.parent = r
				.parent
				.filter(|&p| (p as usize) < n && placed[p as usize])
				.map(|p| new_index[p as usize]);
			r
		})
		.collect()
}

/// One frame's records → top-level nodes. View records fold into their
/// first element (the view's root element); keys are relative to
/// `root_key` (fixed up for partial frames by the caller).
pub fn forest(recs: &[Record], root_key: u64) -> Vec<Node> {
	forest_split(recs, root_key, &|_| None).0
}

/// The frame's subtrees; those laid out under an element kept from an
/// earlier frame (`parent_slot`) whose node `known` gives (its key) come
/// apart, per element, keyed under it.
fn forest_split(recs: &[Record], root_key: u64, known: &dyn Fn(usize) -> Option<u64>) -> (Vec<Node>, Vec<(usize, Vec<Node>)>) {
	let mut kids: Vec<Vec<u32>> = vec![vec![]; recs.len()];
	let mut tops = vec![];
	let mut under: Vec<(usize, u64, Vec<u32>)> = vec![];
	for (i, r) in recs.iter().enumerate() {
		match r.parent {
			Some(p) if (p as usize) < i => kids[p as usize].push(i as u32),
			_ => match r.parent_slot.and_then(|s| known(s).map(|k| (s, k))) {
				Some((s, k)) => match under.iter_mut().find(|u| u.0 == s) {
					Some(u) => u.2.push(i as u32),
					None => under.push((s, k, vec![i as u32])),
				},
				None => tops.push(i as u32),
			},
		}
	}
	let mut out = vec![];
	let mut cx = Level {
		parent_key: root_key,
		ordinals: HashMap::default(),
		view_ordinals: HashMap::default(),
	};
	collect(recs, &kids, &tops, &mut cx, &mut Carry::default(), None, &mut out);
	let mut groups = vec![];
	for (s, key, list) in under {
		let mut sub = vec![];
		let mut cx = Level {
			parent_key: key,
			ordinals: HashMap::default(),
			view_ordinals: HashMap::default(),
		};
		collect(recs, &kids, &list, &mut cx, &mut Carry::default(), None, &mut sub);
		groups.push((s, sub));
	}
	(out, groups)
}

/// Text whose bounds don't even overlap its container's got them from some
/// other element (arena slots are reused); without bounds it can't be picked
/// where it isn't.
fn drop_stray_text(children: &mut [Node], parent: Option<[f32; 4]>) {
	let Some(p) = parent else { return };
	for c in children.iter_mut().filter(|c| c.identity.kind == ElementKind::Text) {
		if let Some(b) = c.bounds
			&& (b[0] >= p[0] + p[2] || b[0] + b[2] <= p[0] || b[1] >= p[1] + p[3] || b[1] + b[3] <= p[1])
		{
			c.bounds = None;
		}
	}
}

fn union(mut it: impl Iterator<Item = [f32; 4]>) -> Option<[f32; 4]> {
	let first = it.next()?;
	let (mut x0, mut y0, mut x1, mut y1) = (first[0], first[1], first[0] + first[2], first[1] + first[3]);
	for b in it {
		x0 = x0.min(b[0]);
		y0 = y0.min(b[1]);
		x1 = x1.max(b[0] + b[2]);
		y1 = y1.max(b[1] + b[3]);
	}
	Some([x0, y0, x1 - x0, y1 - y0])
}

/// Key of the next view under this parent, by position among its views
/// only: a cached view's name often can't be read (it doesn't render), and
/// its scope must be the same as when it last drew, to graft that back.
fn view_scope(cx: &mut Level<'_>, entity: Option<u64>) -> u64 {
	if let Some(e) = entity {
		// GPUI's own identity for the view: the same whatever shape the tree has
		return child_key(0x5c0e_0000_0000_0001, ElementKind::Div, Some(&IdPart::Integer(e)), 0);
	}
	let n = next(&mut cx.view_ordinals, "view");
	child_key(
		child_key(cx.parent_key, ElementKind::Div, Some(&IdPart::Name("view".into())), 0),
		ElementKind::Div,
		None,
		n,
	)
}

/// Names passed down to the next element node: views and wrapper elements
/// fold into their content.
#[derive(Default)]
struct Carry {
	/// scopes of enclosing views whose root is the next element
	scopes: Vec<u64>,
	views: Vec<String>,
	components: Vec<String>,
	elements: Vec<String>,
	/// the innermost folded wrapper's bounds: a layout box it lands on is
	/// only its content (the row is the wrapper)
	bounds: Option<[f32; 4]>,
}

/// Sibling numbering for one parent (views are folded, so their elements
/// count as the parent's children).
struct Level<'a> {
	parent_key: u64,
	ordinals: HashMap<ElementKind, u32>,
	view_ordinals: HashMap<&'a str, u32>,
}

fn collect<'a>(recs: &'a [Record], kids: &[Vec<u32>], list: &[u32], cx: &mut Level<'a>, carry: &mut Carry, scope: Option<u64>, out: &mut Vec<Node>) {
	let mut scope = scope;
	for &i in list {
		let r = &recs[i as usize];
		match &r.kind {
			// an anonymous layout box around one thing: nothing to show or style
			RecordKind::Element(ElementKind::Box) if kids[i as usize].len() == 1 => {
				collect(recs, kids, &kids[i as usize], cx, carry, scope.take(), out);
			}
			RecordKind::Custom(ty) if kids[i as usize].len() == 1 => {
				// a wrapper: its names go to what it wraps
				let mut c = std::mem::take(carry);
				c.views.extend(r.views.iter().cloned());
				c.components.extend(r.components.iter().cloned());
				c.elements.push(ty.clone());
				c.bounds = r.bounds.or(c.bounds);
				collect(recs, kids, &kids[i as usize], cx, &mut c, scope.take(), out);
			}
			// a view whose render returned several things (Phoenix wraps some
			// components in an AnyView, and their root may be a layout box with
			// no element): the view's record is that container
			// (named or not: a cached view's record has no name, and it must
			// come out the same in every frame to patch onto the same node)
			// (not at the top of a frame: Phoenix starts every redraw at the
			// root view, and a container there would stand for the whole
			// window while holding only what this frame redrew)
			RecordKind::View(v) if kids[i as usize].len() > 1 && matches!(r.parent, Some(p) if p < i) => {
				// its scope, as a cached frame of this view will name it (graft)
				let own_scope = Some(view_scope(cx, r.entity));
				let outer = scope.take();
				let kind = ElementKind::Div;
				let ord = next(&mut cx.ordinals, kind);
				let key = child_key(cx.parent_key, kind, None, ord);
				let c = std::mem::take(carry);
				let mut views = c.views;
				views.extend(v.iter().cloned());
				views.extend(r.views.iter().cloned());
				let mut components = c.components;
				components.extend(r.components.iter().cloned());
				views.retain(|x| !components.contains(x));
				let identity = Identity {
					kind,
					id_path: vec![],
					groups: r.groups.clone(),
					views,
					components,
					elements: c.elements,
				};
				let mut sub = vec![];
				let mut level = Level {
					parent_key: key,
					ordinals: HashMap::default(),
					view_ordinals: HashMap::default(),
				};
				collect(recs, kids, &kids[i as usize], &mut level, &mut Carry::default(), None, &mut sub);
				drop_stray_text(&mut sub, r.bounds);
				let bounds = r.bounds.or_else(|| union(sub.iter().filter_map(|c| c.bounds)));
				let mut outer_scopes = c.scopes;
				outer_scopes.extend(outer);
				out.push(Node {
					key,
					identity,
					bounds,
					reused: false,
					slot: r.slot,
					view_scope: own_scope,
					outer_scopes,
					text: None,
					layout_sig: r.layout_sig,
					children: sub,
				});
			}
			RecordKind::View(v) => {
				let mut vs = Carry {
					scopes: std::mem::take(&mut carry.scopes),
					views: std::mem::take(&mut carry.views),
					components: std::mem::take(&mut carry.components),
					elements: std::mem::take(&mut carry.elements),
					bounds: r.bounds.or(carry.bounds.take()),
				};
				// an enclosing view's scope: this view's root is its root too
				vs.scopes.extend(scope.take());
				if let Some(v) = v {
					vs.views.push(v.clone());
				}
				let sc = Some(view_scope(cx, r.entity));
				let before = out.len();
				collect(recs, kids, &kids[i as usize], cx, &mut vs, sc, out);
				if out.len() == before {
					if let Some(sc) = sc {
						// nothing drawn: GPUI reused the cached view; graft later
						out.push(Node {
							key: sc,
							identity: Identity {
								views: vs.views,
								components: vs.components,
								elements: vs.elements,
								..Default::default()
							},
							bounds: r.bounds,
							reused: true,
							slot: 0,
							view_scope: Some(sc),
							outer_scopes: vs.scopes,
							text: None,
							layout_sig: 0,
							children: vec![],
						});
					}
				}
			}
			RecordKind::Element(_) | RecordKind::Custom(_) => {
				let (kind, own_type) = match &r.kind {
					RecordKind::Element(k) => (*k, None),
					RecordKind::Custom(ty) => (ElementKind::for_custom_type(ty), Some(ty.clone())),
					RecordKind::View(_) => unreachable!(),
				};
				let own = r.id_path.last().filter(|p| !matches!(p, IdPart::Other(_)));
				let ord = if own.is_some() { 0 } else { next(&mut cx.ordinals, kind) };
				let key = child_key(cx.parent_key, kind, own, ord);
				let c = std::mem::take(carry);
				let scopes = c.scopes;
				let mut views = c.views;
				views.extend(r.views.iter().cloned());
				let mut components = c.components;
				components.extend(r.components.iter().cloned());
				// Phoenix wraps some components in an `AnyView` (cached): its
				// type is the component's, which is no view
				views.retain(|v| !components.contains(v));
				let mut elements = c.elements;
				elements.extend(own_type);
				let identity = Identity {
					kind,
					id_path: r.id_path.clone(),
					groups: r.groups.clone(),
					views,
					components,
					elements,
				};
				let mut sub = vec![];
				let mut level = Level {
					parent_key: key,
					ordinals: HashMap::default(),
					view_ordinals: HashMap::default(),
				};
				collect(recs, kids, &kids[i as usize], &mut level, &mut Carry::default(), None, &mut sub);
				// containers whose prepaint BD doesn't see (inlined into
				// GPUI's `Drawable`): the union of what they contain
				drop_stray_text(&mut sub, r.bounds);
				let mut bounds = r.bounds.or_else(|| union(sub.iter().filter_map(|c| c.bounds)));
				// a layout box standing for the views/wrappers folded onto it:
				// their element's box (the box is its content area)
				if kind == ElementKind::Box
					&& let Some(w) = c.bounds
					&& bounds.is_none_or(|b| contains(w, b))
				{
					bounds = Some(w);
				}
				out.push(Node {
					key,
					identity,
					bounds,
					reused: false,
					slot: r.slot,
					view_scope: scope.take(),
					outer_scopes: scopes,
					text: r.text.clone(),
					layout_sig: r.layout_sig,
					children: sub,
				});
			}
		}
	}
}
