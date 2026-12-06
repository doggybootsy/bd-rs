# BetterDiscord CSS engine for Phoenix — design

Status: draft v1 (2026-11-29). Owner: bd-rs. Related: [agent.md](../agent.md),
[goal.md](../goal.md).

## 1. Goal

Real CSS for a client that has no DOM. Theme authors write normal stylesheets:
selectors with combinators, pseudo-classes and specificity; the cascade and
`!important`; custom properties, `var()` and `calc()`; `@media`; layout as well as
paint. BetterDiscord makes that work on Phoenix's GPUI UI by:

1. building a **style tree**: a DOM-like mirror of GPUI's element tree whose tag
   names, ids, classes and attributes are **generated** from what Phoenix's code
   already names (see §3)
2. **matching and cascading** stylesheets against that tree (Servo's `selectors` +
   `cssparser`, the same code Firefox uses)
3. **applying** the computed values inside GPUI's pipeline at two tiers that are
   built in parallel: **layout** (taffy styles) and **paint** (GPU scene primitives)

Non-goals for v1: web-DOM compatibility (classic BD themes' `.container_abc12`
selectors) and `@font-face` downloads. `::before/::after` with text `content` are
drawn by GPUI as absolutely placed boxes (§6.2).
Discord **CSS variables** are supported (§6).

## 2. Constraints

- **No hardcoded addresses** (agent.md rule 1). Every GPUI hook is found from anchors
  and verified on every build in `phoenix-builds/`.
- **Rust struct layout is not stable across builds.** Only these are knowable:
  - `#[repr(C)]` scene primitives (Quad, Shadow, Underline, sprites). They are shared
    with the Metal shaders, so their layout must match the shader structs.
  - `taffy::Style`: Phoenix pins taffy 0.15.1. Both builds use rustc `73dc9167…`, so
    compiling the same crate with the same compiler gives the same layout, which we
    then **verify** at runtime (§5.4).
  - Everything else (gpui `Style`, `StyleRefinement`, `TextStyle`) needs per-build
    offset discovery, or is not touched.
- **Hooks are baked into the binary.** `bd patch` runs the clone once with
  `BD_HOOK_PLAN=<file>`: the runtime finds every function it hooks at startup,
  writes their addresses and exits before Phoenix's `main`. The patcher
  (`crates/patcher/src/bake.rs`) then bakes a site at each one:
  - the function's first 12 bytes jump to a dispatcher in a new `__BD_TEXT`
    segment;
  - the dispatcher jumps through the site's slot (in a zero-filled `__BD_DATA`)
    or, while the slot is 0, runs the replaced instructions and continues.

  At runtime, hooking a baked site only stores the stub's address in its slot.
  Phoenix's code pages are never written. `hook::safe_read` shows the original
  bytes, so code analysis is unchanged. A target without a site (a hook learned
  later, or an unbaked copy) falls back to patching code at runtime. Status
  `hook.install` counts both.
- **Backgrounds go in where a div paints them.** On 2498, writing CSS into the
  style computed at prepaint isn't enough: what the div paints with doesn't
  carry it. `Style::paint` for `Div` is hooked as well (x0 is the `Style`, x1
  points at its bounds). CSS goes into that style for the element on top of the
  paint stack. When that element isn't tracked, it goes to the styled element
  whose box is exactly those bounds (outermost of a wrapper chain, once per
  frame). GPUI then draws the background itself, in the right place, order and
  clip. Status `css.applied` reports "div style paints".
- **Must not break Phoenix.** Unknown property or offset means skip it; a hook that
  fails to resolve disables its tier and is logged (`betterdiscord::status`).
- **Fast.** Matching runs when the tree changes, not per frame. Per-frame work is
  lookups.
- **Cross-platform core.** Parser, cascade and matching are pure Rust in `crates/css`.
  Only the hooks are per OS.

## 3. The style tree and generated selectors

GPUI has no classes. We generate them from identifiers that Phoenix's own source
gives its UI. These are far more stable across updates than web Discord's hashed
class names. All of them exist in both reference builds:

| Source in Phoenix | Count (2233) | Becomes | Example |
|---|---|---|---|
| GPUI element kind (`Div`/`Stateful<Div>`, `StyledText`/`&str`, `Img`, `Svg`, `Anchored`, `Deferred`, `Surface`, …) | — | **tag name** (`bd_css::element::ElementKind`) | `div`, `text`, `img`, `svg`, `anchored` |
| Named `ElementId`s (`div().id("…")`): local, NOT unique (§3.0) | ~10k kebab-case names | **`#id`** + `[gpui-index]` + `[gpui-path]` | `#message[gpui-index="42"]` |
| GPUI groups (`.group("…")`, used by `group_hover`) | subset of the above | **class** | `.friend-row` |
| View / entity type (`std::any::type_name`, read from the running app, so it holds on stripped builds) | 3,141 | **class**: kebab of the last segment only, + exact attribute | `.profile-view`, `[view="discord_desktop_profile::nav::profile::ProfileView"]` |
| Ids sharing a prefix: the closest common ancestor of two or more different ids whose first two or more hyphen segments match | per frame (3 on the 2498 Friends page) | **class** = the shared prefix | `.active-now`, `.guild-badge` |
| **Components** (`impl RenderOnce`) | 922 types with their own `render` (2233) | **attribute only**: exact innermost type in `[component=…]`, for debugging (no class, see below) | `[component$="::Slider"]` |
| Phoenix's own element types (`impl Element`, e.g. `Clickable`, `OneText`) | ~120 | **attribute only**: `[element="…"]`. Wrappers still fold onto their child; leaves become a node tagged with the closest kind | `[element$="::Clickable"]` |
| AccessKit role / state (**being removed from CSS**, 2026-11-30: roles and labels describe accessibility, not Discord's UI; the GPUI tree replaces them) | per node | **attributes** + pseudo-classes | `[role=button]`, `[aria-label="Friends"]`, `:checked`, `:disabled`, `[aria-selected=true]` |
| Discord's own node style (original, pre-cascade) | per node | **attributes** named after CSS properties | `[display=flex]`, `[background-color^="#5865"]` |
| Interactivity state | per node | **pseudo-classes** | `:hover`, `:active`, `:focus`, `:focus-visible` |
| Tree position | per node | structural | `>`, `+`, `~`, `:nth-child()`, `:has()` |

**Which names become classes (decision 2026-12-05).** A class exists only if
the running app hands BD the name, with no symbols and no matching: view types
(GPUI keeps their type name), `.group("…")` names, and the id-prefix rule above.
Not classes any more:

- **Module and crate segments.** 255 types changed crate between 2233 and 2498,
  and canary 2.0.100809 keeps only 544 of 997 component paths.
- **Component and `impl Element` types.** Their names come only from the symbols
  file on stripped builds. A one-hook runtime reader was tried on 2498: it named
  5 of 51 components, 3 of them wrongly.

The full paths stay as `[view]`, `[component]` and `[element]` attributes for
the inspector. They are not a theme API. `docs/class-naming-proposal.md` has
the measurements.

### 3.0 Element ids are not unique

A GPUI element id is a local name, unique only among its parent's children: every
row of a list shares one, and many carry a number (list index, entity id) that
changes between sessions. Only the full id path from the window root is unique.

- `#message` matches every element with that id (as on the web).
- Numbers become `[gpui-index="42"]`, never part of a name; integer-only ids get
  only the attribute.
- `[gpui-path="chat/message-list/message"]` (named parts only) for `^=`/`*=`.
- Inspector "Copy selector" = shortest selector unique in the current tree, built
  bottom-up: view class (+ the fewest module classes needed), named `#id` qualified
  by ancestors, then `:nth-child`; otherwise it reports how many elements match.
- `#id` keeps id specificity (1,0,0); use `:where(#message)` for less.
- Phoenix's fork has 10 `ElementId` variants (upstream's 9 + one Discord addition). `Name`, `Integer` and `NamedInteger` become selectors; the rest (`View`, `FocusHandle`, `Uuid`, `Path`, `CodeLocation`, `NamedChild`, …) only appear in the inspector.

Node style attributes always reflect Discord's **original** style, never BD's
cascade result (otherwise `[display=flex] { display: grid }` would change what it
matches on). Values are canonical (`crate::style_attr`): lowercase keywords, trimmed
numbers, lengths in Phoenix's unit (`8px`, `0.5rem`), colours `#rrggbb`/`#rrggbbaa`.

Rules for the generated names (user decision 2026-11-29: Phoenix's own names only,
no invented vocabulary, no hash classes):
- Class names are lowercase kebab-case, and the same type always yields the same name
  (`ProfileView` → `profile-view`). The exact Rust path is in the `view` attribute.
- **Short names can collide** (build 2233: 56 of 2,153 distinct view types share a
  short class, mostly generic ones: ~115 devtools `Panel`s, ~30 `State`s). Module
  classes used to tell them apart (`.a11y.panel`); since 2026-12-05 they're
  gone, because module paths move between builds. Use the exact attribute
  instead: `[view$="::a11y::Panel"]`. Generator: `bd_css::naming`
  (CamelCase/snake_case → kebab, generics dropped from classes but kept in
  `view`). Validated against every real type name in build 2233.
- **Rename migration.** When Discord renames or moves something, BD ships a rename
  table per Phoenix build (`.message-view` → `.chat-message-view`, `#message` →
  `#chat-message`, a split → `.a, .b`). It is applied to theme selectors at parse
  time (quoted strings untouched; `bd_css::stylesheet::Renames`), so themes keep
  using the names they were written against. Candidates come from diffing the type
  and id lists between builds (same module + source file ⇒ likely rename), confirmed
  by a person.
- Custom BD pseudo-classes where CSS has no equivalent: `:view(ProfileView)` (matches
  any element inside that view) and `:selected` / `:expanded` from AccessKit state.

### 3.1 How identity is captured

- **Phase A (available now): AccessKit.** The inspector already reads Phoenix's
  AccessKit tree, which provides roles, labels, states and screen frames. This gives
  a usable style tree for paint-tier styling (match a node, then style the
  primitives inside its bounds).
- **Phase B: GPUI hooks (built, partial coverage; 2026-11-29).**
  - **Finding functions.** Phoenix's export trie contains an orphaned full
    trie with ~515k Rust symbols (`betterdiscord::apple::symbols`). Hooks
    are found by demangled path (`<gpui::elements::div::Div as
    gpui::element::Element>::request_layout`), must be unique, a function
    start and ≥16 bytes. String anchors remain the fallback for anything
    the trie lacks; if a build ships without it, Phase B reports itself off.
  - **Reading ids.** `SharedString`, `GlobalElementId` and `ElementId`
    layouts are derived from their `Display` impls at startup
    (`betterdiscord::gpui_abi`), never assumed.
  - **Recording a frame** (`runtime-desktop/src/macos/gpuitree.rs`):
    `Window::draw` brackets a frame; element `request_layout` pre/post hooks
    give nesting (kind from the hooked type, id path from argument 1);
    `prepaint` gives bounds (the argument slot is found by sampling: `*x3`
    on 2208/2233); `Div`/`Stateful<Div>` `paint` + `GroupHitboxes::push`
    give `.group()` names (only while the div hasn't painted children yet,
    otherwise dropped and counted); `ViewElement<AnyView>` marks views.
  - **The live tree** (`bd_css::live`). Phoenix's GPUI fork draws
    incrementally: cached views draw nothing and most frames re-lay-out a
    few leaves from the root view. The tree therefore persists per window:
    it is rebuilt when the window's root element is re-laid-out, and
    otherwise patched: a frame's subtree replaces the node with the same
    global id path (exact) or arena slot (kind and id checked); unknown id'd
    subtrees go under their id-path parent, id-less ones under the deepest
    div containing their bounds; cached views are grafted by view scope.
    Arena slots are session-local lookups only; keys come from names
    (`bd_css::element::child_key`).
  - **Components and views by `render`** (2026-11-30): every
    `<T as RenderOnce>::render` and `<T as Render>::render` with a named `T`
    is hooked (`SymbolTable::render_impls`, ~31 ms; 922 + 870 on 2233,
    installed in one batch by `hook::around_many`). `render` runs inside the
    layout of its parent (or its `ViewElement<AnyView>`), so the next element
    laid out at that depth is the one it returned: it gets the type as
    classes. A view's `render` also names its `ViewElement<AnyView>` record,
    so view names no longer depend on reading the AnyView.
  - **Elements BD doesn't hook** (typed `ViewElement<Entity<T>>`, Phoenix's
    own `mana_*` elements) are transparent: their children attach to the
    nearest hooked ancestor. Id paths still place id'd elements exactly.
  - **AccessKit** nodes get the identity of the GPUI element with the same
    bounds, so selectors can mix `#settings` with `[aria-label="User Settings"]`.
  - Open: coverage of parts drawn before tracking started (force one full
    re-layout), view names (`ViewElement` holds the AnyView behind a pointer),
    `:hover`/`:active` from GPUI, matching the cascade against the live tree.

## 4. Parsing and the cascade (`crates/css`)

- **Tokenizing**: `cssparser` 0.38. **Selectors**: `selectors` 0.43 with our
  `SelectorImpl`:
  - `LocalName`, `Identifier` and `AttrValue` are interned strings.
  - Non-tree-structural pseudo-classes: `:hover :active :focus :focus-visible
    :disabled :checked :selected :expanded :view()`.
  - Pseudo-elements: `::before` and `::after` (also with one colon), matched with
    `MatchingMode::ForStatelessPseudoElement`; their rules sit in a bucket of
    their own and `StyleEngine::compute_pseudo` works them out from the element's
    style (they inherit it). A box exists only with a `content` string. Others
    (`::marker`, `::placeholder` …) are rejected with an error, and `bd_css::query`
    rejects all of them (a query returns nodes).
- **At-rules**:
  - `@media`, evaluated **per window** (main, popouts and overlay each have their own size):
    `width`/`height` (incl. range syntax), `orientation`, `resolution`,
    `prefers-color-scheme` (follows Discord's theme: light vs Ash/dark/Onyx),
    `prefers-reduced-motion` (Discord's setting), and Discord features
    `(discord-theme: light|ash|dark|onyx)`, `(discord-gradient)` /
    `(discord-gradient: aurora|neon-nights|…|none)` (names from Phoenix's
    `CLIENT_THEMES_GRADIENT_*`, kebab-case), `(discord-message-display: compact|cozy)`,
    `(platform: macos|windows|linux|ios|android|web|desktop|mobile)` (default from the
    build target), standard `(pointer: coarse|fine)` and `(hover: hover|none)`.
    The same state is on the root node for selectors: `.theme-onyx`, `.theme-gradient`,
    `[discord-gradient="aurora"]`.
  - `@supports`, and `@layer` (cascade layers).
  - `@import`: local, relative to the theme file only, never URLs.
  - `@keyframes`: parsed in v1, run in v2.
  - `@font-face`: v2.
- **Declarations**: a typed property registry. Every supported property has a parser
  into a `Value` enum. Unsupported properties are kept as raw tokens, so the inspector
  can show them greyed out with "not supported in Phoenix yet".
- **Values**:
  - lengths: `px`, `rem` (GPUI's native unit), `em`, `%`, `vw`/`vh`
  - colors: all CSS Color 4 syntaxes; angles; numbers
  - `calc()`/`min()`/`max()`/`clamp()`: kept as expressions, resolved at compute time
  - `var()` with fallbacks: resolved at compute time with cycle detection
- **Cascade**:
  - Origins, highest priority first (user decision, 2026-11-29): **inspector live
    edits, Custom CSS, saved theme settings (§6.1), themes, plugins, node styles**
    (Phoenix's own styles). The BD
    compat sheet (Discord variable mapping) sits just above node styles, so
    everything can override it.
  - `!important` lifts a declaration above every normal declaration, unless an origin
    above it also uses `!important`. Unlike spec CSS, origin order is never
    inverted for `!important`.
  - Then cascade layers, then specificity (from `selectors`), then source order.
  - Inheritance follows CSS for inherited properties (color, font-*, line-height,
    visibility, cursor, custom properties).
- **Output**: `ComputedStyle` per style-tree node, with only the properties that differ
  from "no override". Nodes with no matching rules cost nothing.
- **Invalidation**: the same as browsers, simplified:
  - Rematch a node when its identity, attributes, state bits or children change.
  - The `selectors` bloom filter keeps descendant combinators cheap.
  - A stylesheet change rematches everything, which is the hot-reload path.

## 5. Applying styles: two tiers, in parallel

### 5.1 Layout tier (taffy)
- Hook GPUI's layout engine where it creates or updates taffy nodes
  (`TaffyLayoutEngine::request_layout`, inside `gpui-pre/src/taffy.rs`). Find it by
  anchoring on taffy calls and the gpui-pre `taffy.rs` panic locations.
- Before the node is created, look up the style-tree node for the current element and
  patch the `taffy::Style` in place for these properties:
  - `display` (flex, grid, block, none)
  - `position`, `inset`
  - size: `width`/`height`, min/max, `aspect-ratio`
  - box model: `margin`, `padding`, `border-width`, `box-sizing`, `overflow`
  - flex: all `flex-*` properties, `gap`
  - alignment: all `align-*` and `justify-*` properties
  - grid: all `grid-*` properties
- `display:none` uses taffy's `Display::None`, so the element takes no space. GPUI then
  skips painting it.
- Relayout happens naturally: GPUI lays out every frame it redraws.

### 5.2 Paint tier (scene primitives)
- Hook the scene's `insert` / `paint_*` path. Each primitive carries `bounds` and an
  order. Map primitives to the style-tree node being painted: by the shadow element
  stack in Phase B, or by bounds containment against AccessKit frames in Phase A.
- These properties can be overridden on the `#[repr(C)]` primitives:
  - `background-color` and `background` (solid and linear gradients, the kinds GPUI
    supports): Quad background
  - `border-color`, `border-*-width`: written into the div's `Style` when it is
    computed (`border_widths`, `border_color`), so taffy lays the border out and
    GPUI draws it. Their offsets are learnt at runtime, matching the widths and
    colour of quads painted from known styles (status `css.border`).
  - `border-radius`: Quad, including fills no element owns (translucent tints,
    or ones Phoenix's own elements draw), which take the radius of the element
    whose box they fill, else of the innermost painting element around them.
    Images too: `PolychromeSprite`'s corner radii (+80, after the content mask
    in the shader's order), written only over values that read as radii.
    Shapes baked into an image or mask (server icons, avatars) can't be
    squared this way.
  - `border-style`: Quad
  - `box-shadow`: Shadow primitive
  - `opacity`: alpha multiplied into every primitive in the subtree
  - `color`: goes into the text style the text is laid out with (`TextStyleRefinement`'s
    `color`, found from its `Debug` impl), so Phoenix draws the glyphs in it. Only
    where that field isn't found are glyph colours changed on the MonochromeSprite.
  - `visibility:hidden`: drop the subtree's primitives but keep its layout
  - `filter: brightness()`/`grayscale()` and `mix-blend` subsets: color math on primitives
- Primitive layouts are verified once per build against the Metal shader's struct
  sizes. The shader source and pipeline vertex descriptors are anchors.

### 5.3 Text tier (v2)
`font-family`, `font-size`, `font-weight`, `font-style`, `line-height`,
`letter-spacing`, `text-decoration`, `text-transform` and `white-space` need GPUI's
`TextStyle`. That requires per-build offset discovery (see §5.4), so it lands after
the first two tiers.

### 5.4 Layout discovery and verification
- For each struct we write to, we keep a **layout table**: field to offset and type,
  cached per Phoenix build.
- `taffy::Style`: compile taffy 0.15.1 with the matching rustc (pinned in
  `rust-toolchain.toml` for the runtime). Then verify at runtime by calling Phoenix's
  own `taffy::Style::default()` (found by anchor) and comparing it byte for byte with
  ours.
- If verification fails, that tier switches itself off and the inspector shows why.

## 6. Discord variables (BD compat)

- Phoenix has its own theme-token system (colors in `phoenix_Assets`, design tokens
  in code). We expose them as **CSS custom properties on `:root`**, using Discord's
  web names where an equivalent exists: `--background-primary`, `--text-normal`,
  `--interactive-hover`, `--brand-500`, and so on.
- The mapping lives in `crates/css/compat/discord-vars.css` plus a table of Phoenix
  token to variable.
- **Overriding** a variable on `:root` (or on any selector, with normal inheritance)
  restyles every element whose token resolves to it. This uses a paint-tier hook on
  the token lookup, and in Phase A, color substitution on primitives.
- So classic color themes mostly work, while real selectors target Phoenix's generated
  classes. That's the "mix" the user asked for.

### 6.1 Theme settings (`@property`, BetterDiscord PR #2324)

Themes declare settings as top-level `@property` rules with BD descriptors, the
same format as web BetterDiscord ([PR #2324](https://github.com/BetterDiscord/BetterDiscord/pull/2324)),
so a theme's settings block is shared between web and Phoenix; only selectors differ.

```css
@property --mytheme-accent {
    syntax: "<color>";
    inherits: true;
    initial-value: #5865f2;
    name: "Accent color";
    note: "Used for buttons and links";
}
```

- Parse `syntax`, `inherits`, `initial-value` + `name`, `note`, `group`, `palette`,
  `min`, `max`, `step`. A rule with a `name` is a setting; invalid ones warn with
  theme, property and line.
- Registered-property semantics in the cascade: `initial-value` when unset,
  `inherits: false`, values validated against `syntax` with our value parsers.
- Saved per theme in `theme-settings.json`, only values that differ from the
  computed default (so updated defaults reach users who never changed them);
  values that stop fitting are ignored but kept.
- Applied as one `:root { … }` sheet per theme in a **theme settings** origin
  between themes and Custom CSS; writes debounced 100 ms (a `:root` change
  recomputes every element).
- Panel (controls per `syntax`) needs BD UI inside Phoenix; until then values are
  editable from the inspector. `<url>` image settings (a file the user picks,
  copied into BD's data folder) need `background-image` in the paint tier.

### 6.2 Pseudo-elements

| Stage | How | Covers | Depends on |
|---|---|---|---|
| 1. Painted | extra shapes in the element's box, outside layout (like `position: absolute`) | `content: ""` boxes: overlays, glows, dividers, badge dots | paint tier |
| 1b. Painted text/icons | `content: "text"` via GPUI's text system, `content: url()` as an image | labels, icon glyphs, image icons | text tier (v2), §6.3 |
| 2. Real elements | injected GPUI children that take part in layout | in-flow pseudo-elements, as on the web | element injection |

**Built (2026-12-05): text boxes drawn by GPUI** (between 1b and 2). For each box,
`macos/generated.rs` builds `div().child(SharedString)` with Phoenix's own functions
(`div`, `Div::child::<AnyElement>`, `AnyElement::new::<Div>`,
`SharedString::into_any_element`), all resolved by name:

1. When its element ends painting, BD lays the box out as a root of its own
   (`AnyElement::layout_as_root`, MaxContent both ways) under the text style in
   effect there, with the box's font and colour written on top. Then it prepaints
   the box at the element's box plus `top`/`left` (or `right`/`bottom`) with
   `prepaint_at`.
2. When the view the element is in ends, BD paints the box (`AnyElement::paint`)
   under the clip the element started with. A view GPUI keeps cached replays it
   with the rest. This is the same split GPUI uses for deferred elements.

The div's CSS (background, padding, corners …) goes into its `Style` at
`compute_style_internal`, the one hook not muted while BD calls into GPUI
(`hook::muted`; other hooks don't see the box, which isn't in the tree). The box
takes no room in its element's layout.

Phoenix-specific parts (`::placeholder`, `::selection`, scrollbars) can later map
to real GPUI parts as BD pseudo-elements.

### 6.3 Images

Any `url()` works (`background-image`, `content`, image settings), not only local files:
- relative to the theme file (`url(./bg.png)`, ships with the theme), `data:` URIs,
  remote `https://` (downloaded and cached on disk, keyed by URL)
- loading: reuse Phoenix's own image pipeline (already downloads, decodes and caches
  avatars and attachments; one more hook); fallback: BD's own downloader
- safeguards: HTTPS only, type from the first bytes (PNG, JPEG, GIF, WebP, AVIF,
  SVG), 20 MB cap, offline-capable disk cache
- privacy: remote images expose the user's IP to the host; a setting chooses allow /
  ask per host / block, and the inspector lists hosts each theme contacts
- animated GIF/APNG/WebP animate only while on screen
- painted as image sprites with `background-size/position/repeat`, clipped to the
  element's radius

## 7. Sources, hot reload and tooling

| Source | Where | Notes |
|---|---|---|
| Theme settings | `theme-settings.json` | per-theme `:root` sheet from `@property` settings (§6.1), above themes, below Custom CSS |
| Theme files | `…/BetterDiscord Phoenix/themes/*.css` (`.theme.css` by convention; `BD_THEMES_DIR` overrides) | BD meta header `/** @name … @author … @version … @description … */`; told apart by file name. Switched on in `themes.json` (`{"enabled": [files]}`; a new theme starts off), live from the inspector's Addons tab (`addons.set`). Applied at the theme origin, under custom.css. Hot reload with fs notify: not yet (switching one on or off rereads them) |
| Custom CSS box | settings UI (later) → `custom.css` | highest normal origin |
| Plugins | ABI v2 imports `style_add(css) -> handle`, `style_remove(handle)`, `selector_for(node)` | scoped per plugin, removed on unload |
| Inspector | new **Styles** pane | matched rules with specificity and origin, computed values, live edit (temporary origin), "Copy selector", "not supported" hints |

Parse errors never take the app down. A bad rule is skipped, as in browsers, and
reported with file:line:col in the inspector console.

## 8. Crates and files

```
crates/css/                 platform-agnostic: parser, values, properties, cascade, matching
  src/lib.rs                Stylesheet, Origin, StyleEngine
  src/selector.rs           SelectorImpl + parser for selectors 0.43
  src/tree.rs               StyleNode trait (what the engine needs from a tree)
  src/element.rs            Phase B element model: kinds, ids, groups, views → style node; keys
  src/live.rs               per-window live tree from incremental GPUI frames
  src/values/               length, color, calc, var()
  src/properties.rs         registry: name → parser → Value
  src/cascade.rs            origins, layers, specificity, inheritance → ComputedStyle
  compat/discord-vars.css   Discord var mapping
crates/runtime-desktop/src/macos/gpuitree.rs   Phase B hooks → bd_css::live (built)
crates/betterdiscord/src/apple/symbols.rs      Rust names from the orphaned export trie (built)
crates/betterdiscord/src/gpui_abi.rs           id layouts from Phoenix's Display impls (built)
crates/runtime-desktop/src/style/ (planned)
  layout.rs                 taffy tier
  paint.rs                  scene tier
  sources.rs                themes dir, custom.css, plugin sheets, hot reload
crates/devtools-protocol    + styles.* methods
crates/inspector            + Styles pane
```

## 9. Milestones

1. **Core** (no Phoenix needed): parse, match and cascade against a mock tree, with
   tests from the WPT selector cases we care about. Discord var sheet.
2. **Style tree, Phase A**: build it from AccessKit in the runtime. The inspector shows
   each element's generated selector and matched rules.
3. **Paint tier**: find and hook the scene insert path, verify primitive layouts, and
   apply background/border/radius/opacity/color/visibility. *(Parallel with 4.)*
4. **Layout tier**: hook taffy node creation, verify `taffy::Style`, apply box
   model/flex/grid/display. *(Parallel with 3.)*
5. **Style tree, Phase B**: real GPUI ids, groups, view types and module classes; rename table.
6. Sources: themes dir and hot reload, plugin ABI v2, inspector live edit, Custom CSS.
7. v2: text tier, transitions/animations, `@font-face`.

Each milestone must pass on every build in `phoenix-builds/`.

## 10. Risks

- **Element identity (Phase B)** is the hardest reverse-engineering part. Phase A
  (AccessKit) means themes work for anything accessible before Phase B lands.
- **Paint mapping by bounds** (Phase A) can misattribute overlapping primitives.
  Phase B's element stack fixes that.
- **AccessKit lazy activation**: the first query returns a placeholder. The runtime
  must activate it at startup and keep it active, which costs some per-frame work.
  This needs measuring.
- **Struct layouts drift**: verification on every launch and failing closed contain
  the damage.
