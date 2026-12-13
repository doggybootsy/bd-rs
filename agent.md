# agent.md — BetterDiscord for Discord Phoenix (bd-rs)

Read this first. It is the working memory for agents on this repo. Keep it
current when you learn something non-obvious. Reusable procedures live in
[`skills/`](skills/) (index at the bottom).

## What this is
A client mod for **Discord Phoenix**, Discord's native Rust client (GPUI UI
fork + CEF for web views, built with Bazel). Long-term goals are in
[goal.md](goal.md): every platform (macOS, iOS, Windows, Linux, Android, wasm),
a wasm-sandboxed plugin runtime, a CSS→GPUI theme engine, a dev suite.

**Current targets:** macOS arm64 first, then iOS (sideloaded IPA).

The Windows x64 and ARM64 port has its own [implementation and verification plan](docs/windows.md). Its launcher can observe an installed Phoenix through Win32 and host WASM plugins. Managed copies use a separate data directory, but Phoenix registers `discord://` at startup. The launcher checks the account's existing registration before starting a managed copy.

## Hard rules
1. **No hardcoded addresses/offsets into Phoenix.** Locate everything at
   runtime from stable anchors: imported symbols (`__interpose`), ObjC class
   or selector names, string literals → code xrefs → `LC_FUNCTION_STARTS`.
   A change must work on **every** build in `phoenix-builds/` (currently
   2208 and 2233). See [skills/locate-phoenix-function.md](skills/locate-phoenix-function.md).
2. Never modify `phoenix-builds/*` or a user's stock Phoenix install, its
   data (`~/Library/Application Support/libdiscord`), or its keychain items.
   We work on APFS clones only.
3. `.dev/` holds the **plaintext** keychain shim store: never commit it, never
   print its values, and don't delete it casually (it logs the user out).
4. **Never re-patch a clone an instance is running from** (`bd patch`/`run`
   replace the bundle; that crashed a running instance on 2026-11-29). The
   patcher now refuses; check `pgrep -fl "BetterDiscord Phoenix/app/"` first.
5. Don't touch git in this repo unless asked (crates have their own nested
   `.git` dirs; the root is not a repo).
6. **Never commit or push screenshots, captures or debug dumps** (the repo is
   public on GitHub). Keep them in the git-ignored `shots*/` dirs (also
   `probe.png`, `bd_out.txt`, `bd_err.txt`). On 2026-12-13 the `pc-shots`
   branch, which held ~400 of them, was deleted from origin and scrubbed from
   local history. Don't recreate it or `git add -f` such files; only real
   assets (icons, theme images) belong in git.

## Decisions (from the user, 2026-11-28)
| Topic | Decision |
|---|---|
| Signing | Ad-hoc only (no Apple Developer cert) → keychain shim to `./.dev/keychain.json` (temporary) |
| macOS app | Thin `BetterDiscord.app` wrapper; it clones, patches, re-signs and launches Phoenix, so Phoenix updates are picked up automatically |
| Isolation | Fully separate from stock Phoenix: own bundle id, data dir, lock, Dock icon; both run side by side |
| Phoenix source | `./phoenix-builds` only for now (later `/Applications`) via `Config.phoenix_search` |
| Milestone 1 | inject + log + login persists; GPUI hook located without addresses, BD element drawn. Must work on 2208 and 2233 ✅ |
| iOS / Android | **Pre-patched** app (user, 2026-11-29): hooks resolved by name and written into the binary at patch time, then re-signed (no runtime code patching on device). Desktop patches at runtime today; moving it to pre-patching too is optional later (would allow hardened runtime / real signing) |
| Hooking | Pure Rust (own arm64 inline hook + scanner), no C deps |
| Crates | core `betterdiscord` + `desktop-core` + `runtime-macos` + `mobile-core` + `runtime-mobile` + `runtime-android` + `patcher` + `launcher` |
| Logs | stderr + `~/Library/Logs/BetterDiscord/{runtime,launcher}.log` |
| Skills | plain markdown in `skills/` |

## Style
- **Tabs, not spaces** (user, 2026-11-29): `rustfmt.toml` has `hard_tabs = true`, `max_width = 150`;
  `.editorconfig` sets tabs for rs/svelte/css. `.svelte` files are formatted by `bd fmt`
  (scripts via rustfmt, markup/style re-indented); generated `bd_ui.rs` is tabbed too.

## Editor
- VS Code: `editors/vscode` (bd-svelte language: Rust highlighting in `.svelte`; install by
  symlink, see its readme). rust-analyzer's check is `bd check` (`.vscode/settings.json`), so
  errors in `.svelte` Rust appear on the `.svelte` line. IntelliSense: `bd ide-gen` shadow files
  (`<crate>/.bd-ui/`, `#[cfg(rust_analyzer)]`), forwarded by the extension (editors/vscode/readme.md).

## Layout
```
crates/
  betterdiscord/    core lib: plugins (wasmi host, ABI v1), log, scan (patterns/pointers), arm64 decode, hook (inline probe/replace),
                    apple/{image (loaded Mach-O + function starts), objc (runtime FFI, class-registered cbs),
                    keychain (dev shim)}
  desktop-core/     lib: the desktop runtime shared by every desktop (GPUI hooks + element tree `gpuitree`,
                    CSS painting `paint`/`generated`, `viewtrack`, inspector server, plugins). Platform specifics
                    behind `platform::{Platform, Binary}`: no cfgs, no AppKit/Mach-O inside
  runtime-macos/    cdylib `libbetterdiscord_desktop.dylib`: ctor entry, dyld __interpose table, `platform.rs`
                    (AppKit `Platform` + Mach-O `Binary` for desktop-core), gpui.rs (GPUIView swizzle → badge;
                    Metal frame probe via string anchor), AccessKit elements, native views, input, vdisplay.
                    runtime-windows/ and runtime-linux/ will be siblings implementing the same two traits
  mobile-core/      shared by the mobile runtimes: sheets, cached style compute, looks
  runtime-mobile/   cdylib/staticlib for iOS (UIKit theming, inspector) on mobile-core
  runtime-android/  cdylib `libbetterdiscord_android.so` for Phoenix on Android (leyline views over JNI, main
                    thread via ALooper). `bd download-android` + `bd android-patch [--install]`; patcher/android.rs
                    (APK repack, Sentry → `.invalid` host, dex checksums) + patcher/elf.rs (DT_NEEDED via PT_NOTE)
  patcher/          clone + LC_LOAD_DYLIB insert + Info.plist rebrand + entitlements + ad-hoc sign; profile.rs
                    = paths/env/Phoenix discovery shared by launcher & cli
  launcher/         `BetterDiscord` executable inside dist/BetterDiscord.app
  cli/              `bd` dev CLI: app | patch | run
  css/              `bd_css`: CSS engine core (parser, Servo selectors, cascade, var(), @media/@supports/@layer),
                    element model (`element`), live per-window style tree (`live`)
  devtools-protocol/ inspector wire types (NDJSON over 127.0.0.1 + token)
  ui/               `bd_ui`: portable UI runtime (runes, components, retained tree, bd_css cascade, taffy layout,
                    paint list, events; no GPUI). Components come from Svelte 5 `.svelte` files (compiler: later)
  ui-gpui/          standalone backend on gpui-pre (step 2); docs/ui-framework.md
  inspector/        `bd-inspector` devtools app (eframe; moving to bd_ui): Elements (GPUI UI via AccessKit + picker),
                    Native views (AppKit tree + live highlight),
                    Console (live logs), Plugins, Runtime (hook status)
plugins/            separate cargo workspace (wasm32): sdk/ (guest SDK, ABI v1) + hello/ example
assets/BetterDiscord.icon   Icon Composer icon → compiled with actool
assets/BetterDiscordInspector.icon  inspector variant (+ green glass magnifier group) → crates/inspector/assets/icon.png
phoenix-builds/     reference Phoenix builds (2208, 2233) — read-only
.dev/               local dev state (gitignored)
```

## Build & run
```sh
cargo build -p cli
./target/debug/bd run --build 2233     # patch phoenix-builds/2233.app and run attached (logs in terminal)
./target/debug/bd patch --build 2208   # just patch, print clone path
./target/debug/bd app                  # build dist/BetterDiscord.app (open it like a normal app)
./target/debug/bd plugins              # build plugins/ to wasm and install them
./target/debug/bd inspect              # open the inspector against the running BetterDiscord
cargo test -p betterdiscord            # incl. plugin sandbox tests
./target/debug/bd fmt                  # format everything with TABS (rustfmt.toml + .svelte); --check for CI
./target/debug/bd build -p inspector   # cargo build, errors in .svelte code shown at the .svelte line
BD_LOG=info,bd::scan=debug ./target/debug/bd run --build 2208
```
Clones: `~/Library/Application Support/BetterDiscord Phoenix/app/<build>/BetterDiscord.app`
Data:   `~/Library/Application Support/BetterDiscord Phoenix/data` (`LIBDISCORD_DATA_DIR`)
Re-patching is cached by a stamp (build, dylib hash, icon, env, patcher version).

## How injection works (macOS)
1. `patcher` clonefile()s the bundle, copies the dylib to `Contents/Frameworks/`, inserts
   `LC_LOAD_DYLIB @executable_path/../Frameworks/libbetterdiscord_desktop.dylib` into the
   ~60 KB header padding, rebrands Info.plist (id `app.betterdiscord.phoenix`, name/icon,
   drops `CFBundleURLTypes`/`NSServices`, adds `LSEnvironment`), strips team-bound
   entitlements (+ `get-task-allow` for lldb), ad-hoc signs inside-out **without hardened
   runtime** (required for `__TEXT` patching and `__interpose`).
2. dyld applies our `__interpose` tuples (SecItem*, SecKeyCreateRandomKey,
   objc_registerClassPair) by symbol.
3. `ctor` runs before Phoenix's `main`: scans the main image and installs inline probes.
   Phoenix re-execs itself once at startup (malloc env), so you'll see the runtime load
   twice with the same pid — expected.

## Plugins (WASM)
- Host in `betterdiscord::plugins` (wasmi interpreter: same engine on desktop and iOS, no JIT).
  ABI v1 documented at the top of `crates/betterdiscord/src/plugins/mod.rs`.
- Sandbox: imports only from module `bd` (log, subscribe, storage_*, now_ms); 50M fuel per
  call; 64 MiB memory; trap ⇒ plugin disabled for the session.
- Runtime glue: `desktop-core/src/plugins.rs`. Plugins start on the **first window**
  (not at ctor / class registration — Phoenix re-execs after registering GPUI classes).
  Events: `window`, `frame` (try_lock, dropped if host busy).
- Paths: `BD_PLUGINS_DIR` = `.../BetterDiscord Phoenix/plugins` (+ `plugins.json` disabled list),
  `BD_PLUGIN_DATA_DIR` = `.../plugin-data/<name>.json`.

## CSS engine
Real CSS (selectors, cascade, layers, var(), media) against a generated style tree; classes/ids
are generated from Phoenix's own identifiers (view type names, GPUI element ids/groups,
AccessKit roles). Decisions (user, 2026-11-29): Servo `cssparser`+`selectors`; Discord variable
overrides *and* real selectors; paint + layout tiers in parallel; sources = theme files, plugins,
inspector live edit, Custom CSS box. Design: [docs/css-engine.md](docs/css-engine.md).
Origin priority (high → low): inspector, Custom CSS, theme settings, themes, plugins, node styles; `!important` wins
unless a higher origin also has `!important`. Guiding principle from the user: performant, but
above all very usable for theme authors (clear errors, copyable selectors, predictable cascade).
Theme settings follow web BD's `@property` format (BetterDiscord PR #2324) so themes share settings
across web and Phoenix; see docs/css-engine.md §6.1. Not built yet.

## Network allowlist
Every request BetterDiscord makes (theme images/fonts, plugin fetch/WebSocket, BD core) must pass
`betterdiscord::netpolicy::Policy::check`: one global list, entries scoped per addon or to all
addons, deny wins, https/wss only, no private/local addresses. Addons declare needs in CSP syntax.
Phoenix's own traffic is untouched. Design: [docs/network-policy.md](docs/network-policy.md).
Never add a network path for addons that bypasses it.
Addon names are NOT identities (self-declared, not unique): anything per-addon (network grants,
plugin storage, future settings) is keyed by the BD-assigned `AddonId` from
`betterdiscord::addons::Registry`.

## Inspector
Runtime serves it when `BD_INSPECTOR=1` (dev default): localhost TCP, random token in
`.../BetterDiscord Phoenix/inspector.json` (600). Core keeps a 2000-line log ring
(`betterdiscord::log::{recent,subscribe}`) and a status registry (`betterdiscord::status`).
Details: [skills/use-the-inspector.md](skills/use-the-inspector.md).

## Phoenix facts (verified on 2208 + 2233)
- Discord's GPUI `AnyView` carries `view_type_name: &'static str` (offsets 0x28 in both builds,
  but find it at runtime). See [skills/find-gpui-views.md](skills/find-gpui-views.md).
- Single 416 MB arm64 Mach-O, stripped (~239 symbols dyld exports) but has `LC_FUNCTION_STARTS`
  (~1.78M functions) and chained fixups. **Its 57 MB export trie also holds an orphaned full trie
  with ~515k Rust (v0) symbols → function starts**: find functions by Rust path with
  `betterdiscord::apple::symbols::SymbolTable::for_names` (see skills/gpui-element-tree.md). Built with a recent rustc: `fmt::Arguments` use
  **inline templates** (literal preceded by a length byte), so string→code xrefs must accept
  a small range before the literal, not only `&str` pointer tables.
- Source paths embedded: `external/+desktop_crates+ld_desktop_src/misc/incubator/libdiscord/...`
  GPUI fork lives in `desktop/vendor/gpui-pre{,-macos,-apple,-scheduler}`, `gpui-base`.
- Main view at runtime is `AccessKitSubclassOfGPUIView` (AccessKit isa-swizzle) with a `CAMetalLayer`.
- ObjC classes registered at runtime: `GPUIApplication`, `GPUIApplicationDelegate`, `GPUIView`
  (39 selectors incl. `displayLayer:`, `makeBackingLayer`, `setFrameSize:`), `GPUIWindow`,
  `GPUIPanel`. GPUIView is layer-hosting → add native views to the theme frame, not to it.
- Metal frame function: the only function referencing
  `"failed to retrieve next drawable, drawable size: "` (MetalRenderer::draw). Renders on
  demand (not a fixed 60 fps).
- Keychain: `libdiscord_store::apple_keychain` uses the data-protection keychain, service
  `com.discord.libdiscord.storage` (storage key), plus a probe item. Account tokens are kept
  encrypted in the data dir.
- Env vars it honours: see [skills/phoenix-env-vars.md](skills/phoenix-env-vars.md).
- GPUI draws **incrementally**: cached views draw nothing, most frames re-lay-out a few leaves from
  the root view. Element `prepaint` takes `&Bounds` in x3 (found by sampling, not assumed).
  `.id()` divs are `Stateful<Div>` (own monomorph). `InteractiveText::request_layout` is an 8-byte
  thunk (unhookable). Typed views are `ViewElement<Entity<T>>` (1270 monomorphs).
- An isolated test instance (fresh `LIBDISCORD_DATA_DIR`) still **logged into the real account**
  while Discord desktop was running (session handoff). Treat test runs as real-UI runs: read-only.

## Known issues / limitations
- Krisp noise suppression refuses to load (checks the app signature) in the ad-hoc copy.
- Team-scoped entitlements are dropped: associated domains / passkeys / app-group container won't work.
- Fat (universal) Mach-O not supported by `patcher::macho` yet (Phoenix ships thin arm64).
- Runtime `__TEXT` hooks won't work on stock iOS; mobile builds are pre-patched instead (hooks baked in at patch time).

## Roadmap (next)
0. Inspector: ✅ v1 (Elements = GPUI UI via AccessKit + picker, native views, console, plugins,
   hook status). Next: GPUI layout/style data beyond what AccessKit exposes.
1. GPUI element tree access: locate `Window::draw`/element arena via anchors, render BD UI inside GPUI
   (replace the native badge).
2. Plugin runtime: ✅ v1 (wasmi). Next: UI/element APIs, settings UI, JS/TS → wasm toolchain
   (porffor or a JS interpreter compiled to wasm), hot reload.
3. CSS engine: design in [docs/css-engine.md](docs/css-engine.md). Milestone 1 (core crate) ✅.
   Next: style tree from AccessKit (Phase A), paint tier + layout tier in parallel.
4. iOS: IPA patch flow in `patcher`, `runtime-mobile` with ObjC-only hooks.
5. Windows/Linux runtimes; `/Applications` discovery; real signing to drop the keychain shim.

## Skills index
- [locate-phoenix-function](skills/locate-phoenix-function.md): find a Rust function by anchor, verify across builds
- [patch-and-run-phoenix](skills/patch-and-run-phoenix.md): bd CLI, paths, logs, lldb, screenshots
- [add-phoenix-build](skills/add-phoenix-build.md): validate a new Phoenix build
- [resign-phoenix](skills/resign-phoenix.md): entitlements, ad-hoc signing, pitfalls
- [gpui-objc-hooks](skills/gpui-objc-hooks.md): hook GPUI's runtime-registered ObjC classes
- [keychain-shim](skills/keychain-shim.md): how the dev keychain shim works, reset, removal
- [phoenix-env-vars](skills/phoenix-env-vars.md): env vars Phoenix reads
- [write-a-plugin](skills/write-a-plugin.md): create, build, install and test a WASM plugin
- [use-the-inspector](skills/use-the-inspector.md): inspector usage, protocol, scripting, extending
- [find-gpui-views](skills/find-gpui-views.md): `bd xref`, AnyView.view_type_name, plan to attach real classes
- [css-engine](skills/css-engine.md): CSS core crate, adding properties, cssparser/selectors API notes
- [gpui-element-tree](skills/gpui-element-tree.md): Phase B: symbols by name, id layouts, live element tree, isolated test runs
