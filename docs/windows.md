# Windows port

The target is BetterDiscord inside Discord Phoenix on Windows x64 and ARM64. This branch provides a launcher, the WASM plugin lifecycle, and an inspector connection for Windows.

## Try the Nocturne frame on Windows x64

1. Open the installed Phoenix app and leave its main window visible. Its login screen works too.
2. Extract the x64 test kit and double-click `try-nocturne.cmd`.
3. Click Phoenix. A four-pixel periwinkle outline should appear around its active window. Move or resize the window to see the outline follow it.
4. Switch to another app to hide the outline, then click Phoenix to show it again. Close the Nocturne console to turn the theme off. Phoenix can stay open.

The command in the kit is `BetterDiscord.exe --frame-theme nocturne.theme.css`. It also accepts `--pid <number>` if you have several Phoenix instances. To try a different color, edit `--nt-accent` in the extracted CSS file and restart the command.

The launcher uses the BD CSS engine to resolve a single `#bd-window-frame` node. The rule accepts a uniform solid border with a width in CSS pixels and a color. BD draws four click-through strips along the visible edges of Phoenix and scales the width for the monitor. This milestone covers the window frame. Chat and sidebar rules still require renderer integration.

## Implementation plan

1. Acquire the official stable Phoenix package for each CPU. Verify the download against Discord's manifest, publish complete builds into a per-user cache, and support subsequent offline launches.
2. Observe an already running Phoenix through Win32, or launch a managed copy with a dedicated data directory. Run the existing WASM plugin host for that session, deliver window events from Win32, and stop plugins when the client exits.
3. Connect the desktop inspector to the session. Show the Win32 window tree, stream logs, and enable or disable WASM plugins while Phoenix is running.
4. Verify each architecture on native Windows. Observe a visible Phoenix client over two launches, check window and stop callbacks on each launch, and verify that the plugin's launch count persists. Test the inspector against the same client.
5. Integrate the Phoenix renderer when a Windows host interface becomes available. The first check is a reversible change to a real channel-row background drawn by Phoenix. Renderer frame events and working input in the embedded settings UI follow that check.

## Running the launcher

From a Windows checkout with the Rust MSVC toolchain and Visual Studio C++ build tools:

```powershell
cargo build --locked --release -p launcher -p inspector
.\target\release\BetterDiscord.exe
```

Open the installed Windows Phoenix normally before running BetterDiscord. The launcher finds visible Phoenix windows, checks the owning executable's packaging metadata, and runs BD plugins for that process. If more than one instance is open, select its PID with `--pid <number>`. This mode only reads the process identity and window handles. It stores BD plugin data in the BD profile.

For a separate test installation, `BetterDiscord.exe --prepare` fetches the official stable package for the launcher's architecture without starting it. `--launch` starts the newest complete cached build, downloading one first if necessary. It sets a dedicated Phoenix data directory. Phoenix also registers its own `discord://` handler at startup. The launcher checks the existing handler and refuses to replace another app's registration. Use a separate Windows test account or Windows Sandbox for this mode. Subsequent launches of the same cached copy work offline.

With default paths, builds, managed Phoenix data and the launcher log live under `%LOCALAPPDATA%\BetterDiscord Phoenix`. Plugins and their persistent storage live under `%APPDATA%\BetterDiscord Phoenix`. With `--profile "C:\path to\test profile"`, those directories share the root you specify. Enabled WASM plugins start on the first visible client window. Plugins receive a `window` event with a numeric `id` for each newly observed visible client window. After Phoenix exits the launcher stops the plugins and reports the exit status.

## Native smoke test

The Phoenix login window is sufficient for both the smoke test and the inspector. You can stay signed out throughout. If your normal Windows profile automatically signs into Discord, a separate Windows user lets you keep that session untouched.

Extract the test kit for your CPU and run `.\test-windows.ps1` from PowerShell. It downloads and verifies the official package, then watches your installed Phoenix for two launches. On each launch, keep the Phoenix window visible until PowerShell confirms its architecture and the hello plugin logs a window event. Then quit Phoenix, including its system tray icon. A pass requires the launcher and the observed Phoenix executable to match the PC's native Windows architecture, window events and plugin shutdown on both launches, and a persistent launch count. The script prints the new temporary BD profile path. In a separate Windows test account, `.\test-windows.ps1 -LaunchCached` exercises the managed build instead.

## Inspector

Open Phoenix and leave its window visible. From PowerShell in the extracted kit, run both lines below. The first opens the graphical inspector in its own window. The second connects the plugin host to Phoenix. Leave that PowerShell window open while inspecting.

```powershell
Start-Process .\bd-inspector.exe
.\BetterDiscord.exe --inspector
```

If a launcher already shows `Windows inspector listening`, leave it open and run only the first line in another PowerShell window in the kit folder. In **BetterDiscord Inspector**, click **Native views**. A green **Desktop** indicator and a row for the visible Phoenix window confirm that the connection works. Selecting that row shows its Win32 class and dimensions. **Console** streams BD logs, **Addons** toggles installed WASM plugins, and **Runtime** identifies the observed process. The connection stays on the local machine and requires a token.

To inspect the hello plugin after a smoke test, reuse the profile path printed by the script. In the first terminal run `.\BetterDiscord.exe --inspector --profile 'C:\path to\test profile'`. In the second run `.\bd-inspector.exe 'C:\path to\test profile\inspector.json'`.

## Verification

On 2026-12-11 the Nocturne frame passed its live Windows x64 check. In the user's screenshot of the installed Phoenix client, all four edges measured four pixels of `#7b8cff` at their midpoints, matching the stylesheet. The user confirmed that closing the Nocturne console removed the outline.

Under Wine, a separate Win32 test window received a click through the colored edge. The outline followed moves and resizes, disappeared on minimize or focus loss, and returned on restore and focus. Stopping the launcher removed the outline while the test window stayed open. All seven x64 launcher tests passed, including the Nocturne stylesheet test.

On 2026-12-11 the two-launch test passed on native Windows x64. Package preparation selected stable 2.0.101321. The launcher observed two separate sessions of the installed Phoenix. The hello plugin received window events, stopped on each exit, and persisted launch counts 1 and 2.

The graphical inspector also passed its native Windows x64 check. The user opened the packaged inspector with PowerShell `Start-Process`. It connected to the observed Phoenix process, listed the live window under **Native views**, and displayed its `Zed::Window` class and 1722 × 1074 bounds. Win32 reported zero child windows for that view.

Both Windows architectures cross-compiled, and the installer hash-checked and unpacked both official packages on Linux. The x64 inspector connection was tested under Wine with a Win32 test application. The inspector returned the parent and child window, streamed plugin logs and toggled the hello plugin live. A separate Wine test confirmed that starting a managed copy with a different existing `discord://` registration fails and leaves that registration intact.

The Win32 window tree is available outside the renderer. In-client CSS, GPUI element inspection, per-frame plugin events and embedded settings still need a Windows renderer integration. A live Phoenix session on native Windows ARM64 is pending verification.

On 2026-12-11 the x64 picker (`pick-channel.cmd`, or `BetterDiscord.exe --pick-control`) identified a channel row in the installed Windows Phoenix client. From the pointer outward, Windows UI Automation returned text (50020, 247 × 20 px), link (50005, 283 × 32 px), list item (50007, 359 × 34 px), list (50008, 359 × 829 px), navigation (50026, 359 × 1033 px), and region (50033, 1706 × 1066 px). These dimensions are from one window at one point.

The picker now maps the list, list-item and hyperlink control types on that path to CSS roles using their numeric IDs. It prints the nearest row matching `[role=list] > [role=list-item]:has(> [role=link])`. A replay of the captured path checks the selector against the bd-rs CSS engine. Other lists of links can share this structure. The picker reads the path under the pointer and does not paint it.

The [Windows channel-row acceptance test](windows-row-test.md) checks the pixel color of the target and its neighbor before applying a native bd-rs style, after applying it, and after clearing it. Run it with a bd-rs build that can style the native row.

The next native x64 acceptance check is for **Phoenix itself** to draw Nocturne’s `#222842` on one hovered channel row. A neighboring unhovered row must keep its background. Moving the pointer away or disabling the theme while hovering must restore the original background. The CSS engine test `nocturne_channel_hover_restores_the_base_background` exercises these transitions with the shipped Nocturne CSS and a fixture using its desktop `ch-wrap` ID. The Windows UI Automation capture establishes the row’s role and bounds. Its GPUI ID and a Windows renderer interface for applying that computed color are still unverified.

The Windows x64 cross-check of `desktop-core` found dependencies on the Apple ARM64 hook module and the ARM64 GPUI ABI. The CSS engine is available to the Windows launcher independently. Reusing the current desktop paint code requires a Windows integration with the GPUI ABI, access to the paint state for the target element, and a way to redraw after removing the rule.

On 2026-12-11 the packaged x64 picker ran under Wine 11.23 against a local Win32 fixture with a child button. Picking the button and picking the surrounding window both returned `E_NOTIMPL`. This Wine version lacks the UI Automation raw view walker and point lookup used by the picker. Neither run produced a control inventory.

## Locating Phoenix functions on x64

`scripts/locate-phoenix-win-function.py Discord.exe "<literal>"` resolves a string literal to the function that loads it. It scans `.text` for RIP-relative `lea` instructions and maps each hit to a function through `.pdata`. On Phoenix 2.0.101321 x64, three DirectX anchors (`Creating DirectX renderer`, `Creating DirectX render pipelines`, `Setting swap chain for DirectComposition`) each resolve to exactly one function, so a runtime locator is feasible without hardcoded addresses. The binary is a single static executable with `.pdata` unwind data, which gives function bounds. Hooking those functions and reading the GPUI scene still need an x64 hook engine and the Windows GPUI layouts, and the paint path needs an in-process runtime, neither of which exists yet.

## Runtime probe result

On 2026-12-11 `BetterDiscord.exe --probe` loaded `betterdiscord_windows.dll` into the installed Windows x64 Phoenix. The DLL resolved `Creating DirectX renderer`, `Creating DirectX render pipelines` and `Setting swap chain for DirectComposition` to one function each, over 1,892,614 `.pdata` entries, in 860 ms, and hooked nothing. Injection with `CreateRemoteThread` and the in-process anchor scan both work.

The Windows `Quad` layout comes from the shipped HLSL (`shaders.hlsl` in gpui-pre-windows): order, border style, bounds, content mask, background, border color, corner radii, border widths. It matches the `scene.rs` field order in gpui-pre. Offsets still need confirming against Phoenix's fork. Phoenix's binary has no `insert_primitive` symbol or string, so the Quad paint hook needs a different anchor, for example the renderer function that uploads the quad buffer.

## D3D11 quad rewrite in Phoenix (verified)

On 2026-12-11 the injected DLL recolored Phoenix's own channel rows to `#222842`, on both the hovered row and the selected row, with no crash. The method:

- GPUI uploads its scene through D3D11 dynamic structured buffers. The `Quad` buffer has stride 160 (1024 elements). Other strides (112, 96, 64, 56, 40) are sprites, shadows and other primitives.
- Every `ID3D11DeviceContext` has its own heap copy of the vtable, and Phoenix resets patched vtable slots, so vtable patching is unreliable. The probe instead finds context vtables in memory (the first 24 bytes match a reference context, slots 4..6 match, and slots 14, 15 and 48 point at executable code), follows `jmp` thunks, and puts inline detours (`hook.rs`, iced-x86) on the `Map`, `Unmap` and `UpdateSubresource` bodies. Each target gets its own trampoline and its original pointer is stored before the jump goes live. The rescan skips the probe's own hook stubs; hooking them stacks detours.
- Quad layout (40 u32 words): 0 order, 1 border style, 2..5 bounds, 6..9 content mask, 10 background tag (0 solid), 12..15 solid HSLA, 28..31 border color, 32..35 corner radii, 36..39 border widths. Coordinates are logical pixels and match UIA bounds.
- Channel rows are solid quads about 343x32 at x=80 with alpha 0.122 (idle), animating through 0.161 to 0.2 on hover. Recoloring rewrites words 12..15 in place at `Unmap`, so a row returns to its original colour when the quad stops matching.
- The match is a size filter (width 300..440, height 28..40). The pointer position tells the hovered row from the selected one (see below).

## CSS-driven rows and autoloading

`BetterDiscord.exe --runtime` (with `--launch`, `--start`, or attached to a running Phoenix) loads `betterdiscord_windows.dll` into Phoenix once its window is visible, so no separate injector run is needed. The runtime reads `*.theme.css` from the themes folder (`<profile>\themes`, `%APPDATA%\BetterDiscord Phoenix\themes` by default, or `BD_THEMES_DIR`), falls back to the bundled Nocturne when there are none, and re-reads the folder every 2 seconds. `--start` runs the installed `%LOCALAPPDATA%\Discord\phoenix-*\Discord.exe` directly and clears Phoenix's `boot-state` crash counter, so a few killed runs can't make the `Discord.exe` stub fall back to the Electron client.

Each solid sidebar quad of row size is computed as a `#ch-wrap` node. It is `:hover` when the pointer (`GetCursorPos`, in logical pixels) is inside the quad, and `:selected` when Discord draws it at alpha 0.19 or more (selected rows are drawn at 0.2, hover overlays at 0.16 at most). A computed `background-color` replaces the quad's colour and `border-top-left-radius` its corner radii. With no matching rule the quad keeps Phoenix's colour. A hover-fade quad with the pointer outside and not selected is made transparent. DM rows also use `#ch-wrap` for now. Text colour is not restyled yet.

### Surfaces

The big regions are solid quads too, told apart by position and size (window at 0,0; sidebar at x about 73; chat at x about 432; member list at the right; message box as two quads of height 58 and 56; user card with radius at the bottom left). The runtime names each with the id Nocturne's rules use (`#root`, `#sidebar-nav`, `#chat-messages-section`, `#members-list`, `#composer-edge`, `#composer-field`, `#user-panels`) and paints its computed `background-color`. The channel header is part of the chat quad and cannot be painted apart from it yet.

### Palette tokens

Phoenix draws almost everything from a small palette, so a quad that is not a surface or a row is classified by its original colour: `#bg-tertiary` (window grey), `#bg-primary` (main surface), `#bg-secondary` (cards), `#bg-floating` (popups and inputs), `#accent` (blurple), `#bg-profile` and `#bg-profile-card` (the DM profile column and its cards), `#bg-menu` (menus and popouts), and the translucent ones: `#overlay-light` (the pale hover tint over messages), `#divider` (4 px hairlines) and `#scrollbar` (thin thumbs), `#overlay` (grey behind every hover and press state), `#accent-soft` (blurple behind @mention chips) and `#mention` (gold behind messages that mention you; `#mention-bar` is its solid left edge). Quads that are still fading in, and the translucent tokens, keep Discord's alpha unless the theme colour has an alpha below 1. Phoenix repaints only damaged regions, so after the first quads are rewritten (and after any theme change) the runtime forces a redraw with an unchanged `WM_SIZE` plus `InvalidateRect`; the redraw repeats for the first ten seconds, so the full theme can take a few seconds to appear after injection.

### Map mode

To find out what a quad is, create `%LOCALAPPDATA%\BetterDiscord Phoenix\logs\quad-map.flag`. The runtime checks for it every 2 seconds and paints every quad a distinct colour keyed by its geometry, logging `map #N #hex x y w h was hsla ... radius ...` to `d3d-sniff.log`. Delete the flag to go back to the theme. The flag file is used because environment variables set by the launcher do not reach an already running Phoenix.

## Web themes (native bridge)

Web themes such as ClearVision and Discord+ target Discord's DOM, which Phoenix does not have, so their selectors match nothing. `themes/native-bridge.css` is always loaded before the user's themes and reads their well-known settings instead: `--main-color` and `--hover-color` (ClearVision) and the `--dplus-*` accent and background hues (Discord+, scoped to `.theme-dark`, which the runtime's root node carries). A bridge rule only applies when the theme defines the variable it reads. Remote `@import`s are not followed and background images are not supported.

### Rounded panels

`border-radius` on a surface id (`#sidebar-nav`, `#members-list`, `#chat-messages-section`, ...) rounds that panel's quad; the window colour shows in the corners. Nocturne uses 12px on the sidebar, members list and chat. Phoenix draws the channel header into the chat quad, so it can't be coloured separately.

`border` (`border-color` + `border-width`, top edge for all four) works the same way on surface ids and rows.

### Text and icon colours

Glyph sprites (text and icons) are recoloured by lightness: near-white ones are `#text`, grey ones `#text-muted`. Set them with `color` (`#text { color: #e6e9f5; }`). Coloured glyphs (links, statuses, accent text) stay native, and alpha is kept. The converter fills both from `--text-normal` / `--header-primary` and `--text-muted` / `--header-secondary`.

### Converting a web theme

`cargo run -p css --features fetch --bin theme-convert -- Theme.theme.css --fetch` writes `Theme.native.theme.css`, a native theme built from the web theme's palette. It cascades the theme against a `.theme-dark` root, reads Discord's colour variables (`--background-primary`/`secondary`/`tertiary`/`floating`, `--brand-experiment`, `--background-modifier-hover`/`selected`, ...) and a few theme-specific ones (ClearVision's `--main-color`, Discord+'s `--dplus-*`), and emits rules for the matching palette ids. `--fetch` downloads remote `@import`s first. `--radius 12` also rounds the sidebar, members list and chat panels. Translucent colours are flattened, and anything the theme doesn't define is left native. The report on stderr lists what was used. Put the result in `%APPDATA%\BetterDiscord Phoenix\themes`.

### Members-list border (open finding)

On ClearVision-rounded the sidebar border is exactly `#1e63b3`, but the members list shows it at only
about 12-16% strength: the edge pixels are `(28,38,54)` over a `(26,26,30)` fill. What the logs showed
(`d3d-sniff.log` with `tall before/after` and `point #N` lines):

- The members panel is an opaque quad (`x 1124 w 360`, same fill as the chat, `bg-primary`) that Phoenix
  draws many times per frame. Some copies are clipped to thin strips by their content mask. All of them
  get the theme's border (alpha 1, width 1) and radius.
- A 12%-alpha light quad (`0.667 0.040 0.608 0.12`) is drawn over the same column, and another over the
  whole chat area (`x 432 y 32 w 1052 h 860`). They are classed as translucent tokens and recoloured.
- The visible edge in screenshots is at canvas x + 8 and y - 1 (window frame offset).
- The user bar does not overlap the members column; it sits over the bottom of the sidebar.

Probe `shots15` (`BD_DEBUG_MEMBERS=1` paints each members quad's border red, green or yellow by its x at
3px): none of those colours appear anywhere. The only line at the column's edge is the same 1px
`(28,38,54)` at x=1220 and y=81. So the border we write on the members quads is never visible, and that
faint line is probably Phoenix's own divider, not ours. Next ideas: find which later quad covers the
members quads (log the draw order with indices of the buffer they come from), or check whether those
quads come through a path other than `Unmap` (e.g. `UpdateSubresource`) so our rewrite is replaced.

### Background image (prototype)

The hook now also detours `DrawInstanced`. When a frame's root quad is uploaded, the next draw first
copies a pre-scaled picture into the render target with `CopySubresourceRegion` (no shaders). Panels
that have an alpha below 1 show it through. The picture is `background.png`/`.jpg` in
`%APPDATA%\BetterDiscord Phoenix`, or the file in `BD_BACKGROUND`. `themes/background-demo.native.theme.css`
makes the root transparent and the panels about 50% opaque. Repeated copies of a translucent panel quad
are zeroed after the first, so they don't stack up to opaque. Limits: the render target must be a
BGRA/RGBA 8-bit format, it only covers the main window, and there is no blur or per-panel image.

### Background image: findings so far

- Phoenix (Zed's GPUI) draws into about 21 render targets per session: the window's own buffers plus many offscreen targets, several the same size as the window. Copying the picture into "the first target after the root quad" hit the wrong ones and glitched the sidebar; copying only into targets seen with a full-window scissor stopped that but not the glitches.
- Phoenix only redraws damaged regions (scissor set per draw), so a full-target copy on a partial frame stomps on what was not repainted.
- With every panel and palette fill at alpha 0 the chat, members, title bar and rail stay flat dark. Skipping any single `DrawInstanced` (or all of them) changes none of those regions, so they are not painted by the draws seen through the hooked context. The sidebar picture only comes from our own copy.
- Debug switches: `BD_TRACE_DRAWS` (logs draws, render targets, scissor and viewport; `logs\skip-draw.txt` skips one draw index, 999 skips all).
- Open: find what paints chat/members/rail/title (another context or command list, or another draw call type) before the copy approach can work; a robust version probably needs to composite the picture in a shader at the root quad instead of copying.

### Background image: state at the pause

What works: the picture shows behind the title bar, rail, sidebar, chat and members on full frames. A pre-scaled copy goes into every window-sized target once per frame (clipped to the scissor on partial frames), and `fix_blend` re-applies Phoenix's alpha-blend state on unblended passes. Phoenix paints only with `DrawInstanced`.

Findings:
- The first draw of a full frame (about 54 instances) runs with blending off. Unblended passes write the source rgb and alpha unchanged, so translucent panels overwrite the picture (`0x7f131622`) instead of blending. Re-applying a cached blend state (`OMSetBlendState`) fixes full frames in steady state.
- Partial (damage) frames draw into a window-sized target whose probes read a uniform value (white, then grey `0xff7b7c80` after panels blend onto it), even outside the scissor. This points to an offscreen layer cleared white or transparent and later composited opaquely over the picture. That causes the remaining glitches: dark opaque patches in chat and members, grey bands in the sidebar, stale hover patches and a white edge on the rail.
- Not yet found: the composite step (maybe `CopySubresourceRegion`, not spied), or whether the probe readback is wrong. `BD_TRACE_DRAWS` now also dumps quarter-size BMPs of that target to `logs\dump` for partial frames after frame 400, and logs spy counts. The shots37 to shots39 runs produced no dumps for flag-file reasons, so the dump is unverified.
- Untried: compositing the picture in a shader at the root quad.

Treat the background as experimental: idle is mostly right, hover redraws glitch. `themes/clearvision-background.native.theme.css` combines the ClearVision palette with the translucent panels.
