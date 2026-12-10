# VS Code: bd_ui `.svelte` files

Svelte 5 markup with Rust in `<script lang="rust">` and `{…}`. The official Svelte
extension would read the Rust as TypeScript, so this repo maps `*.svelte` to the
`bd-svelte` language (`.vscode/settings.json`).

- **Highlighting**: Rust in scripts and every `{…}`, CSS in `<style>`, runes, blocks,
  components, directives.
- **IntelliSense** (needs rust-analyzer and a built `bd`: `cargo build -p cli`):
  completion, hover, go to definition, signature help, and rust-analyzer's errors as you
  type. How: `bd ide-gen` writes a shadow Rust file per component
  (`<crate>/.bd-ui/…rs`, gitignored) holding all of its Rust verbatim, declared in the
  crate as a `#[cfg(rust_analyzer)] #[path = …] mod` (rustc never sees it; rust-analyzer
  only treats real module files, not `include!`d ones, as part of a crate); requests are
  forwarded there and mapped back, inlay type hints included.
  Runes are identities there, so `count` in `let mut count = $state(0)` is an `i32`.
- **Build errors**: rust-analyzer's check runs `bd check`, which maps rustc errors in
  compiled `.svelte` code back to the `.svelte` line; saving a `.svelte` re-runs it.

Install (once; edits apply after **Developer: Reload Window**):
```sh
ln -sfn "$PWD/editors/vscode" ~/.vscode/extensions/betterdiscord.bd-svelte-0.2.0
```
After adding the first `.svelte` to a crate (or if IntelliSense stays empty), run
**rust-analyzer: Rebuild build scripts** once so it sees the shadow files.

Also forwarded: **auto-imports** (a completion's `use` goes into the component's
`<script lang="rust" module>`, created if missing), **rename** (across `.svelte` files and
`.rs` files; generated code is never edited) and **find all references**. Props names in
`let Props { … } = $props()` and `{@render x(…)}` are analysed too.

**Live as you type** (no build needed): each component's shadow declares its own props
builder (`Name::__ide_props()`) from its current `struct Props`, and other components' shadows
use it, so adding or retyping a prop in `Row.svelte` immediately changes completion, types and
errors for `<Row …>` everywhere; the props maps for markup completion are rewritten as you type;
rust-analyzer's **inlay hints** (`count: i32`, parameter names) are shown in `.svelte` and refresh
with every change.

**Markup**: completion for element names and the crate's components after `<`, attributes
(`class`, `on…` events, `bind:value`, `class:`, `window-control`, …) and, on components, their
props with types (required first, from `.bd-ui/*.map.json`); block keywords after `{`. Hover
explains elements, attributes and components' props. **Go to definition / Cmd+hover** work on
component tags (→ the component's `.svelte`) and prop names (→ the field in `struct Props`):
generated code carries `/// bd-svelte: file:line:col` markers the extension follows.

**`<style>`**: CSS completion from VS Code's own CSS service (on a virtual `.css` copy of the
file with everything else blanked), with property names trimmed to what bd_ui supports
(`css-properties.json`; `cargo test -p css --test vscode_data` rewrites it after a property is
added). After `.` in a selector, the classes this component's markup uses come first.
Warnings as you type: declarations bd_css rejects (`bd ide-gen`'s `css`, the same check the
build prints as `cargo:warning`) and property names bd_ui doesn't support (silently ignored
otherwise).

The shadow files' own diagnostics also reach the Problems panel (rust-analyzer reports on
every open file, and the shadows must be open for unsaved text to count). `.bd-ui` is in
`files.exclude`, and the extension turns on the Problems panel's **Exclude Files** filter
once per workspace (if that doesn't take, enable it in the filter menu); the same problems
are shown on the `.svelte`.
