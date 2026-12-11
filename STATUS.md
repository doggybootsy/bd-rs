# bd-rs status

Updated 2026-11-29 (UI framework session). Tests: 119 (`cargo test --workspace`). Targets: macOS first, then iOS. Reference builds: 2208, 2233.
**Test on**: *offline* = unit tests / mock trees · *login* = logged-out Phoenix screens
(runnable without access, throwaway data dir) · *real UI* = needs a build or account with
Phoenix access (the user's build, or a legitimately allowlisted account).

## Done

### Injection and app (macOS) — verified on 2208 + 2233
- [x] `BetterDiscord.app` thin wrapper: APFS clone, `LC_LOAD_DYLIB`, rebrand, entitlements, ad-hoc sign, launch; picks highest build
- [x] Full isolation: own bundle id, `LIBDISCORD_DATA_DIR`, lock, Dock icon; runs beside stock Phoenix
- [x] `BetterDiscord.icon` compiled with actool (all appearances)
- [x] **Temporary** keychain shim → `.dev/keychain.json` (login persists)
- [x] Runtime: dyld `__interpose` (SecItem*, SecKeyCreateRandomKey, objc_registerClassPair), GPUIView swizzle, native badge, frame probe by string anchor — no hardcoded addresses
- [x] Hook engine (pure Rust arm64): `probe`, `replace`, `around`, `safe_read`, `vm_region`

### Plugins
- [x] WASM host (wasmi, no JIT → iOS-ready), sandbox (fuel, 64 MiB), ABI v1
- [x] Rust SDK + `hello` example; `window` / `frame` events; per-plugin storage
- [x] 5 tests

### Security
- [x] Addon identity registry: BD-assigned ids, never self-declared names (1 test)
- [x] Global network allowlist engine (CSP syntax, per-addon scopes, deny wins, https/wss only, no private/local addresses) (6 tests)

### Inspector (`bd inspect`)
- [x] Protocol + localhost token server
- [x] Elements: AccessKit tree, picker (hover / click / Esc), highlight, Selector query box, Copy selector, details, view classes
- [x] Native views, Console, Plugins, Runtime/status tabs
- [x] App bundle; magnifier icon with geometric knockout, dark/tinted/clear aware

### CSS engine core (`crates/css`, 27 tests)
- [x] Servo `cssparser` + `selectors`; browser-style error recovery with line:col
- [x] Cascade: inspector > Custom CSS > theme settings > themes > plugins > node styles; `!important` wins unless a higher origin also uses it; layers, specificity, inheritance
- [x] `var()` (fallbacks, cycles), ~60 properties + shorthands, all colour syntaxes, `calc/min/max/clamp`
- [x] `@media` per window: size, theme (light/ash/dark/onyx), gradients, reduced motion, compact, `platform`, `pointer`, `hover`; `@supports`; `@layer`
- [x] Discord node styles as attributes (`[display=flex]`)
- [x] View-type class generator (validated on all 2,153 real type names) + rename table
- [x] Phase A AccessKit → style tree mapping; queries; unique selectors

### CSS Phase B: real GPUI element tree — partly done (see To do #1)
Verified on 2208 + 2233 (offline tests, plus runtime against the real UI, read-only, 2026-11-29)
- [x] **Rust symbol names** (`betterdiscord::apple::symbols`): Phoenix's export trie is 57 MB but dyld reaches only 15 KB; the rest is an orphaned full trie with ~515k v0 Rust symbols (>99% land on `LC_FUNCTION_STARTS`). Looked up by demangled path at runtime (~40-90 ms), each must be unique and a function start. No addresses. Tests: `symbols` (4)
- [x] **Id layouts derived from Phoenix's code** (`betterdiscord::gpui_abi`): `SharedString` (SSO enum), `GlobalElementId` (`Arc<[ElementId]>`, stride), `ElementId` Name/Integer/NamedInteger tags + offsets, read from their `Display` impls (jump table + mini interpreter). Same results on both builds. Tests: `gpui_abi` (3)
- [x] **Element model** (`bd_css::element`): kinds as tags (`div text img svg canvas anchored surface deferred list video`), `#id`, `[gpui-index]`, `[gpui-path]`, `.group`, view + module classes, nested views, AccessKit merge, address-free keys. Tests: `element` (8)
- [x] **Live tree** (`bd_css::live`): Phoenix's GPUI redraws incrementally (cached views, leaves re-laid-out alone), so the tree persists per window: rebuild when the window root is re-laid-out; otherwise patch by global id path, then arena slot (kind/id checked); new subtrees placed by id-path ancestry or bounds containment; cached views grafted by view scope; prepaint-only bounds and groups applied by slot. Tests: `live` (11)
- [x] **Runtime tracker** (`desktop-core/src/gpuitree.rs`): 24 hooks found by name (`Window::draw`, `request_layout`/`prepaint` of Div, `Stateful<Div>`, StyledText, `&str`, SharedString, Img, Svg, Anchored, Deferred, Surface, `ViewElement<AnyView>`; `Div`/`Stateful` `paint` + `GroupHitboxes::push`). Bounds argument discovered by sampling (`*x3` on both builds). Per-window trees; Runtime tab: `gpui.symbols`, `gpui.element_ids`, `gpui.bounds`, `gpui.elements`
- [x] Protocol `gpui.tree`; `elements.tree` nodes carry the matching GPUI identity (`gpui`), and the inspector's style tree applies it (real tag, `#id`, groups) → Copy selector uses them
- [x] **Components as classes** (2026-11-30, offline; not yet run against the real UI): every component's/view's `render` found by name (`SymbolTable::render_impls`: 922 components + 870 views on 2233, all function starts, ~31 ms) and hooked in one batch (`hook::around_many`: one executable mapping, one re-protect per page run). The element a `render` returns gets the type's classes + `[component]`/`[view]` (`div.slider.components.mana-gpui`); nested components stack. Tests: `symbols` (render fns on both builds), `hook` (40 hooks in one batch), `live` (components → classes)
- [x] **Every element type hooked** (2026-11-30): besides GPUI's basic elements, all other `Element` impls by name (`SymbolTable::element_impls`: Phoenix's `mana_*` elements, typed `ViewElement<Entity<T>>` named after `T`, animations, canvases; ~2,550 hooks). Tried and reverted: hooking `Drawable<E>::request_layout` for the 172 types whose layout is inlined there (added `Empty`/canvas noise, didn't produce row containers). Discord's list rows are `mana_html` boxes, laid out by mana_html itself; only their leaves are GPUI elements (each in an `IdScope`), so rows need mana_html's own tree (open). One-child wrappers fold into their child (decision 2026-11-29); `[element]` names the type. Containers BD sees no prepaint for take the union of their children's bounds
- [x] **Nesting from the layout engine** (2026-11-30, verified live on 2233's DM sidebar): Discord's `mana_html` rows are layout boxes without elements, so records hung flat off the list. `TaffyLayoutEngine::request_layout` (children argument learned: x2/x3, ids checked against this frame's) and its `request_measured_layout` variants are hooked; each element is paired with the node it created and `bd_css::live::regroup` nests records the way their boxes nest (boxes without an element → tag `box`, decision 2026-11-30: selectable, not styled through GPUI, dimmed in the inspector, "Hide layout boxes" setting; one-child boxes fold; a view whose render returned several things is their container; children go into the innermost of a wrapper chain). Hook engine: post-hooks see the return value (`hook::last_return`). Fixed after it broke selection (no bounds: partial frames stopped patching): the top of a frame gets no boxes above it, a view record with several children is a container whether its name is known or not (cached frames have none) and records its view scope (so a cached container is grafted back), text bounds that don't overlap their container are dropped (slot reuse). Tests: `live` (22). Open: one DM row showed a stale duplicate `ListItem` after partial frames; bounds of `SharedString` text (the `Drawable<SharedString>` hooks overflow Phoenix's main stack at the first frame even without calling into it; opt-in `BD_TEXT_BOUNDS=on|nocall` until understood); crash on quit (thread-local access in a tracing layer during shutdown, 18:55 report)
- [x] **Cached views kept** (2026-12-01, verified live: 497 nodes stay, sidebar/DM list/rail/Friends page all matched by selectors after minutes of redraws). Cause: Phoenix starts every redraw at the root view; when a redraw re-laid out several areas, the root view became a container and replaced the whole window with just those areas. Now the top of a frame is never a container and gets no layout boxes right under it. Also: view scopes recorded for whole view chains (`Node::outer_scopes`), entity ids where the AnyView is inline (`viewtrack::view_entity_in`, few views), pre-learning frames regrouped once the layout argument locks. Open: id-less partial redraws placed by bounds (`contained`) can land in the wrong spot (3 stray `DmRowView` pieces seen). Diagnostics: `gpui.records` (largest frame + `root_frame`, with entity ids), `crates/inspector/tests/zz_live_query.rs`.
- [x] **Full frames on request** (2026-12-01, verified live on 2233: picker lands on the right element — badge text, DM avatar/name, friend name, icons): grafting cached views back after partial redraws stays fragile, so a `gpui.tree` request or starting the picker sets a flag, and the next `Window::draw` begins with `Window::refresh` (found by name; its refreshing-flag offset read from its code, +0x38ee) — that frame lays out every view and the tree starts over from it. Called only from the draw pre-hook: GPUI moves a window out of its storage to draw it, so the pointer is valid only there (calling it later crashed Phoenix once). Graft fallback by (view type, bounds) when scopes don't match. `gpui.hit` diagnostic (what the picker picks at a point).
- [x] **Paint tier, first light** (2026-12-01, verified live on 2233: `.list-item { background-color: #8e24aa }` turned the selected Friends row purple): the inspector's CSS tab sends its stylesheet (`css.set`, on edit and on connect); the runtime cascades it over the live element tree (`macos::paint::after_frame`, on change or every 200 ms) into per-element overrides keyed by the element's bounds; `<gpui::scene::Scene>::insert_primitive::<gpui::scene::Quad>` (found by name) is hooked and the quad (layout from Phoenix's own shader header: bounds +8, background +40/Hsla +48, border colour +112, radii +128, border widths +144; sanity-checked) is rewritten when its device bounds ÷ scale match a styled element: background-color, border-color, border-width, border-radius, opacity. A change of rules requests a full frame so cached views repaint. Limits: only elements that paint a quad (a row without hover/selection paints none: needs inserting quads), text colour/fonts not yet, matching by bounds (an element sharing its box with a child takes the deeper one's style). Runtime tab: `css.paint`, `css.applied`.
- [x] **CSS editor** (2026-12-01): bd_ui multi-line input (`<input multiline lang="css" line-numbers>`): lines with gutter, CSS highlighting (`bd_ui::highlight::css`), selection across lines, caret kept in view (wheel scroll kept otherwise), Enter/Tab insert, up/down keep the x, Home/End and cmd+←/→ line ends, cmd+↑/↓ document ends, option+←/→ words, option+⌫ word delete, click/drag by line and column; copy/cut/paste in the gpui backend (`Ui::selected_text`/`cut_selection`). The inspector's CSS tab is one stylesheet in it (saved as `css_text`; old one-line rules migrated), with Problems (line:col) and Rules (match counts, show matches). The inspector reopens on the last tab. Undo/redo (cmd+Z, cmd+shift+Z; typing runs are one step), auto-indent (Enter keeps indentation, `{|}` opens an indented line, `}` on an indentation-only line outdents), auto-closing `{ ( [ " '` (step over a typed closer, Backspace removes an empty pair). Decision 2026-12-01: custom editor, not Zed's `editor` crate (GPL-3.0 would apply to the inspector; huge dependency); swappable behind `<input multiline>`. Completion popup (`complete-properties` / `complete-selectors` attributes, newline-separated; context from the highlighter; ↑/↓, Enter/Tab, Esc; properties get `: `): the inspector feeds the engine's property names + shorthands and the live tree's tags/#ids/.classes. Inline diagnostics (`diagnostics="line,col,error|warning"`: gutter mark + underline) from the Problems list. Tests: `step1::multiline_input_edits_like_a_code_editor`, `step1::code_editor_pairs_indents_and_undoes`, `step1::code_editor_completes_properties_and_selectors`. Not drawn into Phoenix yet (paint tier).
- [x] **Text content** (2026-11-30): `&str`/`SharedString` read directly, `StyledText`'s field offset learned from samples (+0x48 on 2233, 200/200). Open: bounds of `SharedString` text (its prepaint is inlined into `Drawable<SharedString>::prepaint`, no bounds argument)
- [x] Inspector Elements tab on the GPUI tree (no AccessKit): picker/highlight by GPUI bounds (`gpui.highlight`), view/component boundary rows (stacked or one line: setting), Component pane; `gpui.records` diagnostic (last large frame as recorded, with how each parent was chosen)
- [x] Real UI result (2233, Friends page): `#app-title > #nav-back.nav-back`, `#app-body`, `#mute-button.mute-button`, `#settings.settings-button` …, plausible bounds; AX `Mute` ↔ `div#mute-button`

### Fixed this session
- [x] **Hook engine**: conditional branches (`cbz/tbz/b.cond`) in a hooked function's first 16 bytes jumped into the trampoline's literal (SIGILL). Fixed + regression test `hook` (fails with SIGILL before the fix)
- [x] Hooks refuse functions shorter than the 16-byte patch (`hook::PATCH_LEN`; e.g. `InteractiveText::request_layout` is an 8-byte thunk)
- [x] **Patcher** refuses to replace a clone while a process runs from it (re-patching under a running instance crashed it). Test `in_use`

### View tracking — live on 2208 + 2233
- [x] Anchor-found view-draw candidates, runtime signature lock (handles linker-folded functions)
- [x] Element-arena scan → every view (children included), bounds offsets learned from `Root`, element → innermost view → classes in inspector

### Tools and docs
- [x] `bd` CLI: `app`, `patch`, `run`, `plugins`, `inspect`, `xref`
- [x] `agent.md`, 13 skills in `skills/`, `docs/css-engine.md`, `docs/network-policy.md`, shared spec doc

## To do

### CSS — the main remaining work
| # | Item | Test on |
|---|---|---|
| 1 | **Phase B, remaining**: coverage (36 of 143 AccessKit nodes matched on Friends: Phoenix only re-lays-out what changes, so parts of the UI drawn before tracking stay unseen → force one full re-layout, e.g. on inspector connect); custom Phoenix elements (`mana_gpui`/`mana_html`, ~120 `Element` impls) are transparent, so id-less leaves can sit under the wrong ancestor → decided: hook them and expose them as classes like views (`div.clickable.components.mana-gpui`, `text.one-text`, `[element="…"]`; docs/css-engine.md §3); groups pushed from unhooked paint paths are dropped (counted), one misattribution seen (`rail-home` on `#app-body`); view names unread (`ViewElement` holds the AnyView behind a pointer); `:hover/:active` from GPUI; inspector GPUI tree view; incremental cascade on the live tree | real UI |
| 2 | Paint tier: colour, background, border, radius, opacity, shadow, visibility | login |
| 3 | Layout tier: padding, margin, flex, size, `display` via taffy | login |
| 4 | Text tier: font family/size/weight, line-height | login |
| 5 | Discord variables: extract Phoenix colour tokens, map to `--background-primary` etc. | real UI |
| 6 | Sources: ~~themes dir~~ (done: `themes/`, `themes.json`, inspector Addons tab switches themes and plugins live), hot reload, Custom CSS box, plugin style API, inspector live edit, theme settings (`@property`) | offline → login |
| 7 | `::before/::after` (staged), images (+ downloader), CSS nesting, `not` in `@media`, root theme/platform classes | offline → login |

### View tracking
- [ ] Verify on multi-view screens (login, then real UI)
- [ ] Better stale-arena filtering; per-window scans for popouts

### Plugins
- [ ] UI APIs (needs BD UI inside Phoenix), settings UI
  - [x] Settings pages (2026-12-10): `crates/settings` (General: Custom CSS on/off, developer mode, what BD blocks; Plugins; Themes; Custom CSS editor), one `Backend` trait per platform, `settings.json` (`betterdiscord::settings`, honoured by desktop + mobile sheet loaders), preview window (`cargo run -p settings --example preview`), 5 headless tests. Phone layout under 600px
  - [ ] Shown inside Discord: macOS (Phoenix GPUI backend) next, then iOS/Android; entry in Discord's settings + shortcut/gesture
- [ ] fetch / WebSocket API through the network allowlist
- [ ] JS/TS plugins, hot reload

### Network
- [ ] Downloader (redirect + resolved-IP checks), `@csp` theme meta, approval prompt, inspector Network panel

### Experiments
- [ ] Setting to enable developer mode to enable experiments and other dev utils

### Platforms
- [ ] iOS / Android: pre-patched app (hooks resolved by name and baked in at patch time, then re-signed; user decision 2026-11-29) + `runtime-mobile`
- [x] Nocturne CSS window frame on Windows x64. The installed Phoenix window showed the four-pixel periwinkle border, and closing the launcher removed it.
- [x] Windows x64 channel row discovery. UI Automation identified the link and its enclosing list item on the live Phoenix sidebar. The Windows picker can match that structure with the bd-rs CSS selector engine.
- [ ] Windows renderer integration for the chat and sidebar. Native ARM64 verification is deferred. On 2026-12-11 the Windows x64 launcher, WASM plugin lifecycle and storage passed a native two-launch test. The graphical inspector also connected to the installed Phoenix and displayed its live window and dimensions. See [the Windows port](docs/windows.md).
- [x] Read-only Linux control inspection. The official x64 Phoenix 2.0.101321 login screen exposed fields, buttons, headings and screen bounds over AT-SPI. See [the Linux probe](docs/linux.md).
- [ ] Linux renderer integration for in-client CSS. Android and web support are also pending.

- [ ] Pre-patch macOS / windows / linux – Later until we figure out how discord updates

### Discrepancies found (2026-11-29)
- STATUS/agent.md list a "theme settings" cascade origin; `bd_css::cascade::Origin` has none yet (Base, Compat, Plugin, Theme, Custom, Inspector). Belongs to CSS #6
- agent.md said Phoenix exports ~239 symbols: true for dyld, but the export trie holds ~515k (see Phase B)
- Test instances: Phoenix logged the isolated (fresh data dir) instance into the real account, apparently via handoff from the running Discord client, so "logged-out" testing wasn't logged out

### Signing and cleanup
- [ ] Real code signing → retire the plaintext keychain shim; likely fixes Krisp
- [ ] Remove debug diagnostics in `viewtrack.rs`; fix the `flag` warning in `macos/mod.rs`
- [ ] **Formatting with tabs** (user, 2026-11-29): `rustfmt.toml` (`hard_tabs`, width 150), `.editorconfig`, `bd fmt [--check] [paths]` (cargo fmt for both workspaces + `.svelte`: scripts through rustfmt with runes/`$props()` preserved, markup/style re-indented; idempotent, tested), generated code tabbed; `bd fmt` also re-indents `.py/.css/.js/.ts/.sh`. Done: the 9 `.svelte` fixtures and `assets/tools/inspector_icon_knockout.py` (tests pass, script compiles). Kept with spaces on purpose: Markdown/TOML/JSON (`.editorconfig`; `icon.json` is written by Icon Composer). **Remaining: the one-time repo-wide `bd fmt` run** (≈1,000 files) — blocked by the agent's permission classifier as a mass rewrite; the user runs it or allows it

### UI framework (`crates/ui`, plan: docs/ui-framework.md)
- [x] GPUI version: Phoenix vendors `gpui-pre` (weekly snapshot of Zed main, ≥0.3.13 per both builds); `bd_ui` pins `gpui-pre`/`gpui-pre-platform` `=0.3.15` with `font-kit`; smoke example opens a window and renders text (verified by screenshot)
- [x] Design agreed (2026-11-29): Svelte 5 `.svelte` files with `<script lang="rust">`, props as `struct Props` + destructuring, Rust `use` imports, CSS via bd_css, one portable runtime + standalone (gpui-pre) and Discord (Phoenix's GPUI by name) backends. Macro front end dropped
- [x] **Runtime (step 1) complete** — `crates/ui` = `bd_ui`, no GPUI; 25 tests, backend-free, stable over repeated runs:
  - runes: `State` (Copy handles, deep writes, identity equality), `Derived` (lazy, cached), `effect` (flush + cleanup), `on_cleanup`; owners free a component's state on unmount
  - components (`Component` trait = what compiled `.svelte` will implement), reactive props, `$bindable` props (`Bindable<T>` = the parent's `State`), `set_context`/`get_context`
  - retained tree with keyed reconciliation (nodes and state survive re-renders), fragments, **blocks** (`El::block`: `{#each}` rows / `{#if}` bodies re-render alone)
  - components get classes like Phoenix views (`div.counter.ui.tests`, `[view]`)
  - CSS: `bd_css` cascade + inline `style`; `:hover`/`:active`/`:focus` from input
  - layout: taffy 0.15, CSS → taffy mapping; text and image sizes from the backend (`TextMeasure`)
  - paint list: quads (background, per-side borders, radii), shadows, text, images, SVGs (tinted by `color`), clip, opacity; siblings in `z-index` order
  - scrolling: wheel → innermost scrollable element (clamped to content), clipped hit-testing
  - events: click, keydown to focus, bubbling, `stop()` also skips the default action, `"cmd-c"` matching, Tab/Shift-Tab order (tabindex)
  - `<input>`: own single-line editing (typing/IME commit via `text_input`, Backspace/Delete, arrows + Shift selection, Home/End, Cmd-A, Enter → `onchange`, blur commits), click/drag caret placement, placeholder, caret + selection painting, horizontal scroll to caret, `bind:value`, `bind:this`
  - async: `spawn` (UI-thread executor, cancelled with its component, wakers from any thread call the backend's wake hook)
  - frames only do what changed: nothing when idle (cached paint list), re-position + repaint for scroll/caret, full restyle + relayout when tree/state/stylesheets/viewport change
- [ ] Later (perf, measured first): per-element style/layout invalidation instead of a full restyle on any change; clipboard and IME composition need the backend (step 2)
- [x] **Standalone backend (step 2)** — `crates/ui-gpui` (`bd_ui_gpui::run`, `Host` view) on gpui-pre 0.3.15: draws the paint list (quads, drop/inset shadows, wrapped shaped text, SVG from files, clips, opacity via alpha), measures text with GPUI's shaper, feeds pointer/wheel/keys/typed text, redraws on task wake-ups (channel → `cx.notify`) and while the runtime has pending work; `BD_UI_TRACE=1` logs input and frames. `examples/demo.rs` verified by screenshot and by the user using it (click counter, `bind:value` input with caret/focus ring, hover, scrolling list). App stylesheets use `Origin::Base` so themes/Custom CSS override BD UI
  - not yet: raster `<img>`, rounded clip corners (GPUI masks are rectangles), per-side border colours (GPUI quads take one), IME composition, clipboard, cursor shapes
- [x] **Compiler (step 3), first version** — `crates/ui-build` (`bd_ui_build::compile("ui")` in build.rs, `mod ui { bd_ui::include_ui!(); }` in the crate). Rust-native (syn), no Node. Supports: `<script lang="rust" module>` + instance script, `struct Props` + `let Props { a, b = default } = $props()`, `$state`/`$state.raw`/`$derived`/`$derived.by`/`$effect` (with optional cleanup), elements `div`/`text`/`input`/`img`/`svg`, components (capitalised tags, `use` imports), text with `{expr}`, `class`/`id`/`style`/other attrs incl. `"a {b}"` interpolation, `class:x`, `style:prop`, `on*` handlers, `bind:value`/`bind:this`, `{#if}`/`{:else if}`/`{:else}`, `{#if let}`, `{#each … as pat, i (key)}…{:else}`, `{@const}`, `{@render}`, children snippets, scoped `<style>` (scope class per component, `:global()`, @media) checked by bd_css (warnings with file:line:col), typed props builder (a missing required prop is a compile error; closures infer their types for `Callback` props). Every mention of state compiles to a guard (`(*x.access())`): reads track, `DerefMut` (assignment, `+=`, `push`) notifies — no method analysis. Folders → modules, `.svelte.rs` → plain modules. Tests: 11 unit + 3 end-to-end in `crates/ui-build-tests` (real `.svelte` files through build.rs and rustc, driven headless)
  - **added 2026-11-29**: `$bindable` (parent's `bind:x={state}` passes its handle; unbound instances get their own state, created once), `..rest` + `{...rest}` (undeclared `class`/`id`/`style`/common HTML attrs/`aria-*`/DOM events; only for a component that takes `..rest`, as in Svelte: since 2026-11-30 a component without it accepts only its declared props, so `<IconButton onclick={…}>` on a component with no `onclick` prop is a type error (live in the editor too) instead of silently landing on its root element), `class`/`style`/`class:`/`style:`/`bind:` on components, `{#snippet name(params)}` (local, passed as a prop, or declared inside a component's tags), `{#key}`, `{#await}`/`{:then}`/`{:catch}` (+ `{#await f then v}`; future starts on mount), implicit `{x}` captures in `format!`-style strings, rune call sugar in `.svelte.rs`. Writes whose value side reads state (`n = n + 1`, `flag = !flag`, `v.push(v.len())`) evaluate the value first, so they don't overlap guards. Tests: 13 unit + 9 end-to-end
  - **rustc errors at `.svelte` positions** (2026-11-29): every user expression/statement is wrapped in `::bd_ui::__at!("File.svelte", line, col, expr)` (a no-op macro; `@tag` form for compiler glue such as component construction). `bd build [cargo args]` runs cargo with JSON diagnostics and prints errors in generated code at `File.svelte:line:col` with the source line and caret (`bd_ui_build::sourcemap`). Verified on a scratch crate: type mismatch in script, wrong type in a handler, unknown component, missing required prop (now named: `PropsBuilder<name_is_missing>`). Plain `cargo build` still points at the generated file, where the marker shows the origin
  - overlap panics now explain the fix and name the call site (generated code; position via the marker next to it)
  - not yet: reads in `.svelte.rs` stay explicit (`.get()`); arbitrary undeclared attributes beyond the common list need a dash name or `..rest` forwarding from an element; columns inside multi-line expressions fall back to the expression's start
- [x] **IntelliSense in `.svelte`** (2026-11-30): shadow Rust file per component (`bd_ui_build::ide`: every piece of the author's Rust verbatim in the right scopes, runes as identities, component props through the typed builders, snippets as `Snippet`s) + offset map (UTF-16), written to `<crate>/.bd-ui/` by build.rs and declared as a `#[cfg(rust_analyzer)] #[path = "<relative to $OUT_DIR/bd_ui.rs>"] mod` (rust-analyzer maps `include!`d files to no module, so completion of locals and inlay hints failed; verified with a headless rust-analyzer: `let foo = 123;` → `foo` completes, `: i32` hint); `bd ide-gen --stdin` regenerates from unsaved text; the VS Code extension forwards completion/hover/definition/signature help to rust-analyzer and maps its diagnostics back. Verified: all shadow files of the inspector and the test fixtures type-check (`--cfg rust_analyzer`, borrowck aside). Also forwarded: auto-imports (into the module script), rename (shadow edits mapped, generated code skipped), find references; props names and `{@render}` mapped; `{#each}` items and `{#if let}` bindings owned like the compiled code. Markup completion/hover (elements, attributes, components' props from `.bd-ui/*.map.json`, blocks; tested with a fake `vscode` module), go-to-definition/Cmd+hover on component tags and prop names via `/// bd-svelte: file:line:col` markers in generated code; Problems duplicates hidden via `files.exclude` + the panel's Exclude Files filter. Live across files: each shadow declares `Name::__ide_props()` from its current `struct Props` and other shadows use it (prop changes reach every `<Name>` without a build; all shadows type-check), maps rewritten while typing, inlay hints forwarded and refreshed. Not verified inside VS Code by me (no GUI access). Fixed on the way: block heads (`{#each x as …}`, `{#if …}`) reported positions one character early
- [x] **Performance, title bar, icon, text-align** (2026-11-30):
  - hover/active/focus changes restyle only the elements that changed (+ descendants; + later siblings only if a rule uses `+`/`~`) and skip layout unless a layout property changed; the backend caches text measurements. 300-row tree, release: hover frame 5.3 ms → 0.5 ms (0 text measures); `BD_UI_PROFILE=1` prints a per-frame breakdown; `crates/ui/tests/bench_rows.rs` (ignored benchmark). The inspector skips identical tree refreshes
  - `text-align` (left/center/right; start/end/justify mapped) reaches the backend's line painter
  - custom title bar: `Options::custom_titlebar` (macOS keeps the traffic lights; Windows control hit-testing; Linux client decorations), `window-control="drag|close|min|max"` regions (interactive children stay clickable; double-click zooms), `--titlebar-inset-left` / `--titlebar-height` from the real traffic-light frame. Inspector: the tab strip is the title bar (drag verified)
  - Dock icon: light + dark renditions of `BetterDiscordInspector.icon` on the macOS icon grid (824/1024), picked by system appearance at launch; `assets/tools/pad_app_icon.swift`
  - console messages and sidebar values wrap (`min-width: 0` flex items; tested)
- [x] **Scrollbars + DevTools-style inspector** (2026-11-29):
  - runtime: overlay scrollbars on `overflow: scroll|auto` (drag thumb, page on track click, hover highlight; `scrollbar-width: auto|thin|none`, `scrollbar-color: <thumb> <track>` added to bd_css), `onmouseenter`/`onmouseleave` (non-bubbling), `onmousemove` (to the pressed element while dragging, `e.pressed`), `stick-to-bottom` attribute (follows new content until scrolled up), `reveal="<token>"` (scrolls into view when the token changes; empty tokens never scroll). Tests in `crates/ui/tests/overflow.rs`
  - backend: Cmd+Q quits, Cmd+W closes the window (app menu with both), closing the last window ends the process; Dock icon from a PNG (`Options::icon_png`)
  - inspector: Chrome DevTools layout and dark palette: tab strip with the inspect arrow, DOM-style rows (`<div id class role …>` + text, `…</div>` when collapsed, closing tags, `== $0`), hover a row → highlighted in Discord, resizable sidebar (Properties / Accessibility / Layout), breadcrumb bar, console with level buttons, warning/error rows with icons, sticks to the bottom; Dock icon from `BetterDiscordInspector.icon` (rendered `assets/icon.png`) when not run from the app bundle. Verified live (2233)
- [x] **VS Code support** (2026-11-29): `editors/vscode` extension (`bd-svelte` grammar: Rust in scripts and `{…}`, CSS in `<style>`, runes/blocks/components/directives; save re-runs rust-analyzer's check), `.vscode/settings.json` (maps `*.svelte`, tabs, rust-analyzer `check.overrideCommand` = `bd check`, which remaps JSON diagnostics to `.svelte` files; verified on the error-demo crate). Installed by symlink. Not yet: completion/hover in `.svelte` (needs an LSP proxy)
- [x] **Inspector ported to bd_ui** (2026-11-29): `crates/inspector/ui/*.svelte` (App, widgets Button/Check/TextField/Field, tabs Elements/ElementRow/ElementDetails, Views/ViewRow, Console, Plugins, Runtime) on the gpui-pre backend; logic in `src/session.rs` (reactive `State`s shared via context; network reader thread wakes a bd_ui task; auto-refresh via a `sleep` future). All five tabs, pick, find, selector query with match count/errors, unique selector + Copy (pbcopy), details, collapse/expand, auto-refresh, reconnect. Verified live against BetterDiscord on 2233 (Elements tree, Native views). The egui UI stays as `--features egui --bin bd-inspector-egui`
  - not yet: console shows the newest 400 lines first (no virtualised list / stick-to-bottom), no scroll-to-selection after a pick, window icon only inside the app bundle, full tree re-render on each refresh
  - found and fixed on the way: input placeholders wrapped per letter (given the empty value's width); `bind:` now takes any `State` handle expression; `{#if let}` bindings are owned like `{#each}` items; script `move` closures clone plain locals
- [ ] Built-in library components (virtualised list, tabs, split panes, menu, tooltip) → Discord backend (with CSS paint/layout tiers)
- [ ] `bd_ui::phoenix`: typed wrappers for Discord's own components (exact type paths, verified at startup, BD look-alike fallback outside Discord)

### From goal.md, not started
- [x] MCP integration: `bd mcp` (docs/mcp.md): screenshots, GPUI tree/hit/style, CSS, addons; `--allow-input` for pointer/keyboard made for BD's window (`input.*`), `BD_BACKGROUND=ghost` puts BD on a virtual display of its own
- [ ] "Full developer suite"
- [ ] Monorepo decision (installers / bdcli in this repo)

### Developer goals, not started, wait later
- [ ] Discord HTTP request inspector
