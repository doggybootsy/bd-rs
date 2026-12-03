# CSS performance: what is cached, what could be

Goal: Discord must feel as fast with a theme as without one. BD's CSS work runs inside Phoenix's frame, so every millisecond it spends is a millisecond Phoenix doesn't get.

## Where it stands (2026-12-02)

| Measure | Value |
|---|---|
| Full restyle, 2,000 rules × 1,000 elements (release, `bench_match`) | 1.2–2.6 ms (was 29.5 ms) |
| BD's CSS work per frame in the app (small sheet) | ~0.5 ms average, 1.7 ms worst, none over 4 ms |
| Phoenix's own frame | ~7 ms average |

Run the benchmark with:

```
cargo test -p css --release --test bench_match -- --ignored --nocapture
```

## Already cached or skipped

- **Same tree, same sheet:** the index and every computed style are reused (`paint::after_frame` returns early).
- **Same shape:** when only bounds or arena addresses changed (hover, scroll), styles are kept and only the slot/bounds lookups are rebuilt (`shape_of`).
- **Lazy styles:** a node's style is computed the first time something needs it in that index.
- **Unchanged sheet:** a new sheet that styles every element as the old one did causes no redraw.
- **Rule buckets** (`bd_css::cascade::RuleBuckets`): rules are filed under the id, class or tag their selector's rightmost compound needs. An element tests only its own buckets plus the few rules with none of these.
- **Ancestor Bloom filter** (`ancestor_bloom`): each element gets a filter of its ancestors' tags, ids and classes. Rules whose ancestor parts can't be there are rejected without walking up (the `selectors` crate's `AncestorHashes`).
- **Pointer invalidation:** a hover or press change restyles only the nodes whose state flipped and their descendants (all nodes when the sheet uses `+` or `~`).

## Ideas, in order of felt impact

### 1. Hover without a full refresh frame (done 2026-12-02, route a)

Built: `gpuitree::invalidate_views` repeats GPUI's inlined `invalidate_view` (borrow the invalidator's `RefCell` at +0x10 only if free, bump +0x48, GPUI's own `HashMap<EntityId, (), Fx>::insert` into the set at +0x18, release, `set_dirty`). It refuses mid-paint (phase byte +0x70 is 1 or 2) or when the set doesn't look like a hashbrown table, and the caller then asks for a full frame. Each node knows the entity of the view it's in (`gpuitree::view_entity_of`, layout boxes take their children's). Kill switch: `BD_NO_VIEW_INVALIDATE=1`. Checked: a 60 s cursor sweep with a `:hover` rule re-rendered 1,501 views, needed no full frame, and lost nothing.

Original notes:

Today every hover change asks Phoenix for a full frame (`gpuitree::nudge_redraw`), so every cached view lays out and paints again. A full frame is needed because cached views replay last frame's primitives, and BD's `Scene::insert_primitive` hooks don't see replayed ones.

This is the biggest win for hover-heavy themes. Two routes, investigated 2026-12-02:

**a. Mark only the affected view dirty (preferred).** GPUI re-renders a view whose entity id is in the window's dirty set and replays the rest. BD knows the entity of the view around a hovered element (records carry `entity`). There is no standalone `WindowInvalidator::invalidate_view` in 2233: it is inlined into `<App::notify::{closure#0}>` (0x82ed75c on 2233). That closure:
1. looks the window up in an `FxHashMap<WindowId, WindowInvalidator>` (hashbrown probe, hasher constant `0xf1357aea2e62a9c5`);
2. borrows the `Rc<RefCell<WindowInvalidatorInner>>`;
3. inserts the `EntityId` into the inner `dirty_views` set and wakes the platform.

Doing this from BD means finding the invalidator (BD already has the per-window handle `nudge_redraw` uses: `INVALIDATOR` field in `Window`), borrowing its `RefCell` (flag at +0x10), and inserting into GPUI's `HashSet<EntityId>` with GPUI's own insert function (the `HashMap<EntityId, …>::insert` monomorph, found by name), never by hand. Everything must be checked first: the borrow flag, that the set looks like a hashbrown table. A mistake corrupts GPUI's state, so build it with a kill switch and a test on both builds.

**b. Restyle replayed primitives.** Replays go through `insert_primitive::<Primitive>` (hooked as `paint::replay_pre`; `Quad` inside `Primitive` at a learned offset). A replayed quad carries last frame's colour, BD's override included. When a rule stops applying (hover ends), Phoenix's own colour must come back, so BD would have to remember each original colour per (device bounds, kind) the first time it overrides one. Text colour (`MonochromeSprite`) and images need the same. Workable, but the bookkeeping is error-prone.

### 2. Style sharing / matched-rules cache

Rows in DM lists, member lists and chats are long runs of near-identical elements. Two elements with the same tag, id, classes, attributes, state and the same parent style get the same result. Key a cache on that signature (as Chromium's style sharing and Firefox's sharing cache do) and skip matching and cascade for repeats.

Expected: 50–90% less style work in long lists.

### 3. Cheaper per-element work

- Inherited properties are cloned from the parent into a new `BTreeMap` for every element. Share them (`Arc`, copy-on-write) and copy only on change.
- The ancestor Bloom filter is rebuilt by walking all ancestors for every element. Extend the parent's filter instead (keep it per parent while computing top-down).
- `compute_in` sorts declarations and resolves `var()` for every element; skip both when no matched rule has declarations of that kind.

Expected: 20–40% off the per-element base cost.

### 4. Incremental indexing

When the tree's shape changes, BD rebuilds its owned copy (`to_owned_tree`), rehashes the whole tree (`shape_of`) and re-resolves every node for the hidden/layout/font sets (`index_gone`). Update only the changed subtrees instead. This matters most while chat messages stream in.

### 5. Invalidation sets

The pointer path already restyles only flipped nodes. Extend this to every state change (selection, expansion, accessibility states) and to class/attribute changes, using per-rule invalidation sets (which selectors can be affected by a change of class `.x`). Then only subtrees a rule can reach are restyled.

### 6. Parallel restyle

Independent subtrees can be styled on several cores, as Firefox's Stylo does. This is the most work, and less needed once 2 and 3 are in.

### 7. Smaller items

- Skip text-key bookkeeping (`TEXT_KEYS`) when no rule sets a font.
- Skip `shape_of` hashing when no stylesheet is active.
- Cache `has_sibling_selectors` instead of scanning rule texts on every hover.
