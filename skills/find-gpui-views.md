# Skill: linking GPUI views to elements (for real class names)

Goal: know which GPUI view type drew which element, so the style tree / inspector get
`.chat-view.chat.discord-desktop-chat` (via `bd_css::naming`) instead of only AccessKit data.

## Tool
`./target/release/bd xref <build|path> "<string>" …` — offline Mach-O cross-references:
every copy of a string literal and the functions (unslid vmaddr) that reference it.
`--slack N` widens the match before each literal (fmt templates). Disassemble with
`xcrun llvm-objdump -d --no-show-raw-insn --start-address=… --stop-address=… <binary>`.

## Facts (2208 + 2233, verified statically 2026-11-29)
- Discord's GPUI fork adds `view_type_name: &'static str` to `AnyView`
  (`Debug` impl prints `AnyView { entity, render, view_type_name }`; 38 copies of the
  Debug fn, one per codegen unit). Field offsets in both builds: `entity` 0x00,
  `render` (fn ptr) 0x20, `view_type_name` (ptr,len) 0x28. **Do not hardcode**: at runtime
  find the (ptr,len) pair inside an AnyView whose bytes are a valid Rust path
  (`bd_css::naming::view_names` accepts it) next to a fn pointer into `__text`.
- Why the field exists: the devtools hang detector reports `Drawing {view}`
  (`DESKTOP_DEVTOOLS_PERF_HANG_VIEW`), so GPUI records the view being drawn.
- GPUI's core codegen unit is the one whose `"must call request_layout before prepaint"`
  copy sits right before an `"AnyView"` copy in `__TEXT` (2233: string 0x110fc9c20,
  2208: 0x110daa644). It holds 5 `Drawable<E>::prepaint` monomorphizations; one is for
  `AnyView`. Candidates in 2233 with the expected shape (319 insns, 1 indirect call, loads
  at +0x20/+0x28): 0x1081edc6c, 0x1081f0474.

## Implemented (2026-11-29, compiled, NOT yet run)
- `betterdiscord::hook::around` (pre + post hook, no stack args) and `hook::safe_read`.
- `runtime-desktop/src/macos/viewtrack.rs`: anchor candidates → around-hook all →
  discovery (AnyView signature in `self`, ≥95/100 calls at one offset) → bounds
  discovery (root view's `(0,0,w,h)` quad, agreeing over 3 root samples) → per-frame
  (type, depth, rect) with cache-aware merging → `snapshot()` / `view_at()`.
  Status: `gpui.views` in the inspector's Runtime tab.
- `elements.rs` sets `ElementNode.view` (innermost view under the element centre, in
  content-view coords); `bd_css::a11y::node(…, view)` adds view + module classes and
  `[view]`; inspector Details shows classes; Copy selector uses them.

## WORKING (2208 + 2233, 2026-11-29): element arena scan
How classes reach the inspector now:
1. Discovery (above) locks the view-drawing candidate (2233: #3, 2208: #1; AnyView at self+184
   in both). Its `self` is a stack temporary with no bounds, and only the root view goes
   through it, so it is used for **signature validation + arena hints only**.
2. Other candidates' `self` pointers are heap objects in GPUI's **element arena**
   (`hook::vm_region` → one 4 MB region). `scan_views()` reads it (fault-safe) and finds every
   AnyView by signature `[render fn in __text][type-name ptr][len]` (strict: whole Rust path,
   lowercase crate, CamelCase type) — children included (`FriendsPage`, `WindowToasts`, …).
3. Bounds offsets are **learned from `…::Root` views only** (they fill the window): the
   `(0,0,w,h)` f32 quad's offset from the signature (2233 seen: +88 and +272 — two element
   layouts). Offsets are ranked by how many views they give a plausible in-window rect.
4. Nesting = rect containment. Stale arena leftovers are filtered by plausibility and
   de-duplicated by (type, rect). Scanned on demand (inspector), cached 250 ms, main thread.
5. `elements.rs` gives each AccessKit element the innermost view under its centre (content-
   view coords) → `bd_css::a11y` classes → inspector shows `div.root.gpui-base[role=button]
   [title="Log Out"]`, classes and `[view]`.
Caveats: stale arena data can survive if it looks plausible; window size comes from the key/
main window or the largest visible one (multi-window: TODO per-window scans). The full UI has
only been seen through the access screen; verify on a real Friends/chat screen.

## First runtime results (2233, release build, 2026-11-29)
- Anchor finds 8 candidates (3 in other codegen units are never called). Discovery locks
  **candidate #3** (`0x1081ecda8` unslid): ~20% of its calls carry an AnyView at `self+0xb8`
  (render) — the linker folded several element types into this function, so the
  signature is checked on every call.
- **Live type names work**: root view = `discord_desktop_platform::frame::Frame`.
- But `self` is a **stack temporary** (x0 → 0x16e…): layout around the AnyView:
  0x88/0x90 a second copy of the name (ptr,len), 0x98 entity id, 0xa8/0xb0 TypeId,
  0xb8 render, 0xc0/0xc8 view_type_name. No bounds anywhere in 0x200 bytes after the
  call, and s0–s7 at entry hold no bounds either.
- **Only the root `Frame` view ever reaches this function** (depth 0, every call). Child
  views are drawn through another path (likely `view.rs` / `div/discord_cached_views.rs`
  / `view/discord_cached.rs`), not yet found.
- Result: `gpui.views` correctly reports "bounds not found; view tracking off" (fails
  closed). Diagnostics are at debug level: `BD_LOG=info,bd::views=debug`.

## Next leads
1. Child views: find functions that read `view_type_name` (+0x28 of an AnyView) for the
   devtools hang detector ("Drawing {view}"); that write site runs for every view being
   drawn. `bd xref` the hang-detector strings, follow writes of (ptr,len) to a global/TLS.
2. Bounds: hook GPUI's layout lookup (`Window::layout_bounds`, taffy) while a view is on
   our stack, or match views to AccessKit nodes created during that view's draw.

## What to check on first run
1. Log `view tracking: found Drawable<AnyView>::prepaint` with an offset (expect 0x20 if
   the AnyView sits at the start of the Drawable; any stable value is fine).
2. Log `found bounds; tracking views`; Runtime tab `gpui.views` OK.
3. Inspector Elements → Details shows classes like `.workspace` for the root group.
4. If discovery fails: the log lists per-candidate hit maps; the anchor may have
   picked the wrong functions, or `self` layout puts AnyView beyond 0x200 bytes.

## Next steps (original plan)
1. Runtime discovery: probe the 5 candidates found by the
   anchor above; in each probe scan `*x0` (first ~0x200 bytes) for the AnyView signature
   [fn ptr in __text][ptr → type-name string][len]. The candidate whose instances always
   carry it is `Drawable<AnyView>::prepaint`. Lock it in, log the found offset.
2. Bounds: capture the view's bounds at prepaint (window coords), keep a per-frame list of
   (view type, bounds, depth).
3. Attach to the AccessKit tree: each element gets the classes of the innermost view whose
   bounds contain it (`elements.tree` → new `classes` + `view` fields; Phase A tree in
   `bd_css::a11y` adds them; inspector shows them; Copy selector prefers them).
4. Later (Phase B proper): real GPUI elements, element ids, groups.
