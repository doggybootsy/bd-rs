# bd_ui — BetterDiscord's UI framework — design

Status: design v2 (2026-11-29), agreed with the user. Step 1 (runtime) done in
`crates/ui` (`bd_ui`, no GPUI); step 2 (standalone backend) done in `crates/ui-gpui`;
step 3 (compiler) first version in `crates/ui-build`. Related: [css-engine.md](css-engine.md),
[agent.md](../agent.md).

## 1. Goals and decisions

- One UI framework for the Inspector, BD's UI **inside Discord**, and later plugin UI.
- The **same component code runs inside Discord and outside it** (standalone apps,
  dev, tests), with the same look and behaviour.
- Components are written as **Svelte 5 `.svelte` files** with a Rust script
  (`<script lang="rust">`). No proc-macro front end (considered and dropped).
- Styling is **CSS only**, through `bd_css` (the engine used for Phoenix).
- Elements share the Phoenix style tree's model (`bd_css::element`), so the
  inspector, themes and the CSS engine treat BD UI and Phoenix UI alike.
- GPUI line: `gpui-pre`, a weekly snapshot of Zed's main, which Discord vendors in
  Phoenix (2208/2233 contain files first in 0.3.13). Standalone backend pins `=0.3.15`
  with `font-kit` (needed for text, as in Phoenix).
- The app's own stylesheets (and compiled `<style>` blocks) use `Origin::Base`, the
  lowest origin, so themes and Custom CSS override BD UI like Phoenix's own styles.

| Decided | |
|---|---|
| Syntax | Svelte 5: runes, `onclick` event attributes, callback props named `on…`, snippets |
| Files | `.svelte` (editor support for markup/CSS); shared state in `.svelte.rs` |
| Props | `struct Props` + destructuring with defaults (§4) |
| Imports | Rust `use` (§5) |
| Rust addition | `{#if let PATTERN = expr}` |
| Architecture | portable runtime + two small backends (§8) |
| Order | runtime + standalone backend + compiler → inspector → Discord backend (§11) |

## 2. Files and layout

```
crates/inspector/
  build.rs                 bd_ui_build::compile("ui")
  ui/
    App.svelte             → crate::ui::App
    elements/
      ElementTree.svelte   → crate::ui::elements::ElementTree
      ElementRow.svelte    → crate::ui::elements::ElementRow
    stores/
      connection.svelte.rs → crate::ui::stores::connection   (shared reactive state)
  src/main.rs              mod ui;  (one line opts in to the generated module tree)
```

- Component name = file name; module path = folder path.
- `build.rs` recompiles only changed files.

## 3. Component anatomy

```svelte
<script lang="rust" module>
  // once per component type; `use` is allowed in either script and is hoisted here
  use super::ElementRow;
  use crate::protocol::ElementNode;
</script>

<script lang="rust">
  struct Props {
      nodes: Vec<ElementNode>,
      selected: Option<u64>,
      onselect: Callback<u64>,
  }
  let Props { nodes, selected, onselect } = $props();

  let mut filter = $state(String::new());
  let shown = $derived(nodes.iter().filter(|n| n.matches(&filter)).cloned().collect::<Vec<_>>());
</script>

<div class="tree">
  <input placeholder="Filter" bind:value={filter} />
  {#each shown as node (node.id)}
    <ElementRow {node} depth={0} selected={selected == Some(node.id)} {onselect} />
  {:else}
    <text class="empty">No elements</text>
  {/each}
</div>

<style>
  .tree { display: flex; flex-direction: column; gap: 2px; }
  .empty { color: var(--text-muted); }
</style>
```

- `<script lang="rust" module>`: `use`, types, consts, helpers (once per type).
- `<script lang="rust">`: per instance: props, state, derived values, effects, handlers.
- Generic components: `<script lang="rust" generics="T: Display + Clone + 'static">`.
- Markup, then `<style>` (scoped).

## 4. Props

```rust
struct Props {
    node: ElementNode,
    depth: u32,
    selected: bool,
    label: Option<String>,
    onselect: Callback<u64>,
    children: Option<Snippet>,
}
let Props { node, depth = 0, selected = false, label, onselect, children, ..rest } = $props();
```

- **Required** unless it has a default in the destructuring (`depth = 0`) or is an
  `Option<T>` (defaults to `None`).
- **Callbacks** follow Svelte 5 naming (`onselect`, `onchange`) and are used like DOM
  events: `<ElementRow onselect={|id| selected = Some(id)} />`.
- **`$bindable(default)`**: `let Props { value = $bindable(String::new()) } = $props();`
  allows `bind:value={x}` in the parent.
- **Snippets**: `children: Snippet` is the content between the tags; other snippet props
  take arguments (`row: Snippet<ElementNode>` → `{@render row(node)}`). Optional:
  `Option<Snippet>` → `{#if let Some(c) = children}{@render c()}{/if}`.
- **Rest**: `..rest` collects undeclared attributes (`class`, `id`, `style`, events);
  `<div {...rest}>` forwards them.
- **Read-only, reactive**: reading a prop in `$derived`/`$effect` tracks it; changing it
  goes through `$bindable` or a callback. Props compare with `PartialEq`; unchanged
  props don't re-render the child.
- **Checked at compile time**: the compiler generates a typed builder per component
  (required props tracked in the type). A parent's `<X a={1} />` becomes builder calls,
  so a missing, unknown or wrong-typed prop is a rustc error at that attribute. The
  parent never needs the child's source.
- From plain Rust: `Inspector::props().build()`, `ElementRow::props().node(n).onselect(cb).build()`.

## 5. Imports

Rust `use`, one system for components, types, functions and other crates:

```rust
use super::ElementRow;                         // sibling component
use crate::ui::shared::{Panel, Splitter};      // elsewhere in this crate
use bd_ui::components::{Button, Tabs, Tooltip};// library components
use crate::protocol::ElementNode;              // ordinary types
```

- A tag (`<ElementRow>`) resolves like any Rust name; a missing `use` is a normal error.
- Components are `pub` by default (`<script lang="rust" module visibility="crate">`
  restricts it).
- `.svelte.rs` files are in the same module tree.

## 6. Reactivity (Svelte 5 runes)

| Rune | Meaning |
|---|---|
| `let mut x = $state(v)` | reactive value |
| `$state.raw(v)` | only reassignment is a change (large data) |
| `$derived(expr)`, `$derived.by(\|\| { … })` | recomputed when something it read changes |
| `$effect(\|\| { …; move \|\| cleanup })` | after render when inputs change; cleanup before rerun and on destroy (covers mount/destroy) |
| `$props()`, `$bindable(v)` | §4 |

- State handles are `Copy` (indices into the component's state storage), so closures
  such as `onclick={|_| count += 1}` capture them without borrow fights.
- **Writes**: assignment and any mutable access (`items.push(x)`, `node.label = …`) mark
  the state changed (deep reactivity without method analysis).
- **Reads** are tracked at runtime inside `$derived`/`$effect`/markup, so dependencies
  work through function calls and shared `.svelte.rs` state.
- Async: `spawn(async move { … })`, cancelled when the component is destroyed.
- Context: `set_context(v)` / `get_context::<T>()` (keyed by type).

## 7. Template

- **Elements**: `div`, `text`, `img`/`svg` (`src`), `input`, later `textarea`, `list`
  (virtualized), `canvas` — the same tags as the Phoenix style tree (`input` added to
  `bd_css::element::ElementKind` for BD's own inputs). Bare text is allowed in any
  element; `<text>` only to style a run separately.
- **`{expr}`**: any Rust expression implementing `Display`.
- **Blocks**: `{#if}{:else if}{:else}{/if}`, **`{#if let P = e}`**,
  `{#each items as item, i (key)}…{:else}…{/each}` (key → element id, so hover/scroll
  state survives reordering), `{#await f}{:then v}{:catch e}{/await}`, `{#key v}`.
- **Tags**: `{#snippet name(args)}…{/snippet}`, `{@render name(x)}`, `{@const v = e}`,
  `{@debug x}`, `{@native expr}` (escape hatch for backend-native content; standalone only
  at first).
- **Attributes/directives**: `onclick`, `onkeydown`, `oninput`, `onscroll`, `onfocus`…
  (closures in Rust syntax: `|e| …`), `bind:value|checked|this`, `class:name={c}`,
  `style:prop={v}`, `use:action={args}`, later `transition:`/`animate:`.
- **Keyboard shortcuts (both, user decision 2026-11-29)**: `onkeydown` for one-off local
  keys, and declared shortcuts scoped to focus (innermost wins, then bubbles), listed and
  rebindable in settings, never silently overriding Discord's own. Exact syntax: decide at
  the inspector components step.

## 8. Architecture: one runtime, two backends

```
.svelte ──compiler──▶ Rust against the bd_ui runtime API
                         │
   bd_ui runtime (portable; identical in and out of Discord)
     components, props, runes          retained UI tree (bd_css identities)
     CSS cascade (bd_css)              layout (own taffy)
     events: hit-test, focus, hover    inspection: tree + bounds (gpui.tree model)
                         │ Backend trait
        ┌────────────────┴───────────────────┐
   Standalone (our gpui-pre)        In Discord (Phoenix's own GPUI)
   inspector, dev, tests            functions found by name, layouts derived at
                                    runtime, fails closed (Runtime tab)
```

Why not compile straight to GPUI calls: Rust has no stable ABI, so our compiled GPUI
types differ from Phoenix's; and a second GPUI can't run in Phoenix's process (it would
re-register `GPUIApplication`/`GPUIView`). The runtime therefore owns everything but
drawing and input plumbing.

**Backend trait (small):**
1. **Host element**: a box in the backend's element tree owned by bd_ui; receives bounds,
   paint calls, mouse/keyboard events.
2. **Paint**: rects (background, border, radius, shadow), text, images/SVG, clip, opacity.
3. **Text**: measure and shape lines (backend's text system and fonts).
4. **Scheduling**: request redraw, timers, async tasks.

**Standalone backend**: the host element fills a `gpui-pre` window.

**Discord backend**: host elements inserted into Phoenix's tree (via hooks found by name,
placed relative to Phoenix elements identified by the Phase B tree: `#id`, view class);
painting through Phoenix's own paint/text functions, layouts derived as in
`betterdiscord::gpui_abi`. Same functions the CSS paint tier needs. If any check fails,
BD UI is off and the Runtime tab says why.

**Where BD UI appears in Discord**: injected sections (settings pages, toolbar buttons),
overlay layer (modals, toasts, popouts), separate windows later.

## 9. Styling

- `<style>` is scoped by a generated component class; `:global(...)` escapes.
- Parsed by `bd_css` at build time; errors at `file.svelte:line:col`.
- Runtime cascade = Phoenix's: theme variables, themes, Custom CSS, inspector live edit
  all apply to BD UI.
- The runtime computes layout (box model, flex, sizes via taffy) and paint from computed
  styles. This property mapping is shared with the Phoenix paint/layout tiers.
- Dynamic classes: `class="row {extra}"`, `class:selected`; inline `style:prop`.

## 10. Compilation, errors, tooling

- `bd_ui_build` (build.rs): parse `.svelte` (Rust-native parser; check for an existing
  crate first), check `<style>` with `bd_css`, emit Rust. No Node.js needed.
- A component compiles to: a struct (props + state handles), its props builder, and a
  render function that builds the retained tree. No wrapper node: its root element gets
  the component class (as Phoenix's views get theirs). Keyed `{#each}` rows and
  `{#await}` blocks become separately updated sub-trees (Svelte-like granularity).
- **Errors in Rust code**: Rust has no `#line`, so rustc points at generated code. The
  generated code wraps each user expression in `::bd_ui::__at!("File.svelte", line, col,
  expr)` (no-op; `@tag` variant for compiler glue), and `bd build` rewrites rustc's JSON
  diagnostics back to `.svelte` positions (`bd_ui_build::sourcemap`). Done 2026-11-29.
  Plain `cargo build` works; its errors point at the generated file, next to the marker.
- **Editor**: the Svelte extension handles markup/CSS; it must be configured to leave
  `lang="rust"` alone (to verify). Later: a language server forwarding script/expression
  content to rust-analyzer (as Svelte's forwards TypeScript).
- **Hot reload (dev)**: `<style>` changes reload live; markup changes need a rebuild at first.

## 11. Plan

1. **Runtime** (done 2026-11-29, see STATUS): retained tree + identities, runes, components,
   blocks, context, bindings, `spawn`, CSS cascade, taffy layout, paint list, scrolling,
   z-index, events, Tab order, `<input>`; frames skip work that didn't change. Per-element
   invalidation is a later perf step.
2. **Standalone backend** on `gpui-pre` (host element, paint, text, scheduling). Done
   2026-11-29 (`crates/ui-gpui`, `examples/demo.rs`); gaps listed in STATUS.
3. **Compiler** (`bd_ui_build`): parser, codegen, `<style>` checks, error remapping in `bd build`.
   First version done 2026-11-29 (`crates/ui-build`, end-to-end tests in
   `crates/ui-build-tests`); unsupported syntax listed in STATUS. State access compiles
   to `(*x.access())`: a guard whose `Deref` tracks and `DerefMut` notifies, so Rust's
   own method resolution decides what's a write. Overlapping access to one value in a
   single expression is avoided by the compiler for writes: the value side of `x = …`,
   `x += …` and the arguments of `x.method(…)` are evaluated first into `let`s.
4. **Built-in components** for the inspector: list (virtualized), tree, tabs, split panes,
   input, button, scroll area, menu, tooltip.
5. **Inspector port** from egui (tab by tab; egui stays until parity), then new panes
   (Styles, GPUI tree, layout/paint overlays). Port done 2026-11-29 (all five tabs, verified
   live); egui kept behind `--features egui`. Library components (step 4) were written
   inside the inspector for now (`ui/widgets`); virtualised list etc. still to do.
6. **Discord backend**, together with the CSS paint/layout tiers; then `bd_ui::phoenix`
   wrappers (§12).
7. Later: `<script lang="ts">` components for plugins, transitions, accessibility
   (AccessKit nodes; inside Discord via Phoenix's tree), language server.

## 12. Discord's own components in BD UI (`bd_ui::phoenix`)

User decision 2026-11-29: BD UI can use Phoenix's real components through typed
wrappers, one per supported component.

```svelte
<script lang="rust" module>
  use bd_ui::phoenix::Button;   // exact Phoenix type, verified when BD starts
</script>

<Button variant="primary" onclick={|_| save()}>Save</Button>
```

- Each wrapper names Phoenix's **full type path** (`mana_gpui::components::button::Button`),
  never a short name, so same-named types can't collide.
- **Typed props** like any component (compile-time checked); the wrapper maps them to
  Phoenix's own constructor/props, found by name and with layouts derived and verified
  at startup (as in `betterdiscord::gpui_abi`).
- **Inside Discord**: renders Discord's real component (through the Discord backend).
- **Outside Discord, or if verification fails** after a Discord update: renders a BD
  look-alike with the same props, so the same code runs everywhere; the Runtime tab says
  which wrappers are live.
- Which components get wrappers is decided per need (buttons, inputs, switches, modals,
  tooltips are likely first). Depends on the Discord backend (§11 step 6).
- A string lookup (`phoenix::find("…")`) may exist for exploring/debugging only; it can't
  check props at compile time.

## 12b. Scrolling and pointer extras

- Overlay scrollbars on `overflow: scroll|auto` when content overflows; styled with
  `scrollbar-width: auto|thin|none` and `scrollbar-color: <thumb> <track>`.
- `stick-to-bottom` (attribute): a log-like container follows new content until the user
  scrolls up. `reveal="<token>"`: when the token changes, the element is scrolled into view.
- Events: `onmouseenter`/`onmouseleave` (don't bubble), `onmousemove` (to the pressed element
  during a drag; `e.pressed`).

## 12c. Windows (standalone backend)

- `Options::custom_titlebar`: no native title bar. Regions: `window-control="drag"` (move,
  double-click zooms; interactive children stay clickable), `close`/`min`/`max`. CSS gets
  `--titlebar-inset-left` and `--titlebar-height` (macOS: clear of the traffic lights).
- Cmd/Ctrl+Q quits, Cmd/Ctrl+W closes, the last window closing ends the process.
- Components don't get GPUI's `Window`/`Context` (they also run inside Discord, on
  Phoenix's GPUI); window actions will come through a backend-implemented handle.

## 13. Text editing

Our own implementation, in both backends (user decision 2026-11-29): single-line
`<input>` first, then multi-line, selection and IME, built on the backend's text shaping.

## 14. Open

- iOS/Android are **pre-patched** (user decision 2026-11-29): hooks are resolved by name
  and written into the binary at patch time, then the app is re-signed, so placing host
  elements uses the same hooks as desktop (no runtime code patching needed on device).
- Decided: Phoenix's custom element types appear to CSS as classes like views
  (`div.clickable.components.mana-gpui`, `text.one-text`), see css-engine.md §3.
