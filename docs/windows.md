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

`border-radius` on a surface id (`#sidebar-nav`, `#members-list`, `#chat-messages-section`, ...) rounds that panel's quad; the window colour shows in the corners. Nocturne uses 12px on the sidebar, members list and chat. Phoenix draws the channel header into the chat quad. Wallpaper themes can paint a separate `#channel-header` backdrop.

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

### Partial redraw regression test

The saved Phoenix trace from shots26, frame 9, shows one 1504×1024 texture receiving three disjoint clips. The old per-texture flag skipped the second and third background copies. The renderer now tracks coverage per target between draw-constant uploads. It copies only uncovered pixels and ignores empty clips. Run `cargo test -p runtime-windows --lib damage` to check coverage, signed offsets and clipping.

Phoenix packs damage rectangles into textures that can be larger or smaller than the window. On x64 2.0.101321 the 48-byte draw constants contain target dimensions as floats at bytes 16 and 20 and what appears to be a pair of signed 16-bit offsets at byte 40 (x low, y high). Add those offsets to the texture scissor to locate the source in the window-sized image. For example, shots31 maps (1, 1) to (0, 0) with `0xffffffff`; shots39 maps (65, 1) to (1230, 533) with `0x0214048d`. The layout is inferred, not a stable API.

Windows x64 check (2026-12-13): the MSVC release runtime built and all three damage tests passed. The Phoenix profile's background and sole theme matched the repository's ClearVision sapphire JPEG and background CSS by SHA-256. All 375 recorded draws with viewport data in shots26, shots36 and shots39 had viewport origin (0, 0), so the viewport alone cannot recover a packed region's screen offset.

Live Phoenix 2.0.101321, Friends view: the runtime loaded the 1920×1080 sapphire JPEG. For a 1280×800 root, the log reported paints on 1312×832 and 1216×768 targets (format 87). Neither proves the image reached the displayed surface. The sidebar was flat light gray before hovering; the main area was dark with no recognizable image. A server tooltip appeared and cleared. A DM row label became readable on hover and disappeared on leave. Scrolling the activity panel briefly exposed a gray strip. No server channel was opened. The coverage fix alone is insufficient.

Retest: window-relative sampling restored the sapphire image across Friends, including after server tooltip hover, DM row hover/leave and Online → All → Online. Scrolling Active Now down and back still left a large gray block. After resetting coverage on each 48-byte upload instead of waiting for a root quad, the same scroll sequence, hovers and tab switches showed no large gray block. A short bright strip behind changing status text appeared and cleared on a later redraw. Check whether these small updates omit the shading pass. Server channel navigation and other window sizes remain unverified.

### Hover trails and root shading

Rapid movement left bright rectangular trails even though individual hover checks looked clean. At the same Friends list position, two captures averaged RGB (34, 50, 89) and (57, 84, 148); the scaled sapphire JPEG measured (57, 83, 147). The bright region had the correct image coordinates but lacked the 40% black shade. This also occurred on channel and member rows.

When a wallpaper is loaded and the theme specifies translucent black on `#root`, the runtime now bakes that shade into the window-sized texture. The cache key includes the shade. Matching black panel and base palette fills skip the duplicate shading; distinct colors, other opacities, overlays and borders remain separate. The Friends retest used immediate captures on adjacent rows and scrolled the list down and back. No bright bands appeared in those samples. This is not a continuous physical cursor sweep or a server-channel retest. Run `cargo test -p runtime-windows --lib background::tests` for the pixel and simulated row-damage cases.

### Transparent hover layers (2026-12-13)

The wallpaper copy ran even for blended overlay draws. A tooltip could therefore replace transparent margins with opaque wallpaper, hiding avatars or labels underneath. Restricting copies to inferred root batches alone left black rectangles on partial Friends and Active Now updates. In one diagnostic sample, all 75 inferred root batches had blending disabled, but nine other unblended draws had no inferred root. Server tooltip animation draws were blended.

The runtime now checks the original blend state before copying. Blended draws keep their existing content and never seed wallpaper coverage. Unblended draws still use the window-relative damage path, including partial updates without a root. This is a renderer-specific heuristic, not a guaranteed layer identifier.

Phoenix x64 2.0.101321, ClearVision sapphire: the sampled DM avatar stayed visible, the Active Now card returned to its idle shade on leave, and server and Shop tooltips showed no surrounding rectangular cutout. The first Friends row returned intact after dismissal. Discrete pointer moves and snapshots cannot exclude single-frame flicker during continuous mouse movement. Server channel views and click transitions were not retested in this pass.

### Blended partial redraws and menus

The blanket blended-draw exclusion above left a reproducible 40×40 white square behind a hovered DM avatar. The trace alternated between a 38×38 blended sprite starting at (0, 0) in a 64×64 texture and a blended window update at (1, 1) or (43, 1) in a 1312×896 atlas. Both used the same scale. The first draw after each 48-byte upload can now seed the wallpaper even with blending enabled if the scissor has padding on all four sides. Origin-aligned sprites and tooltip layers stay transparent. This padding distinction is inferred, not a renderer contract.

Repeating the same first-to-lower DM row transition on the release build showed the avatar without the white square. The two-row white strip during rapid continuous motion was not independently reproduced. The ClearVision background theme now supplies translucent navy for both menu and floating tokens; user and server context menus were visually checked in Phoenix. Runtime tests: 11 passed, one ignored.

### ClearVision panel contrast and composer

The native sapphire theme uses a 40% black wallpaper dim. The sidebar, chat and member panels add 50%, 40% and 30% black respectively (70%, 64% and 58% total dim). The runtime bakes rectangular panel shades into the window-sized image, using the member region instead of stacking it on top of chat. The texture key includes panel bounds and opacity so partial updates reuse the same contrast. These are native approximations, not a DOM cascade.

On the compact layout, the sidebar is 302 px wide and chat begins at x=375. The 58 px composer edge starts at x=383 and the inset 56 px field at x=384. The old x=430–450 check missed both. The theme sets a dark translucent edge and a 5% white field. Friends panel shading was verified in Phoenix; composer geometry was tested against recorded compact and wide layouts, not visually checked in a live channel.

### Solid controls and floating surfaces

ClearVision now keeps wallpaper dimming on the window and structural panels only. The composer, user panel, settings surfaces, picker bodies, menus and profile backdrop have opaque fills. The 300 px profile backdrop is identified by its original 60% black fill and height; this is a heuristic. Popup fades no longer use duplicate panel suppression. Floating and menu fills cannot become structural panels: a pinned-messages popup at (662, 81), 420×683, previously matched the member column. Only the native hover tint qualifies for channel-row handling.

Windows release check: 15 tests passed, one ignored. Tests cover recorded bounds and computed CSS, not rendered animation frames. The bottom user panel and server right-click menu were visually checked in Friends. Composer alpha was confirmed by the runtime log. Still check a cold profile open, settings, server header dropdown, attachment menu, GIF, emoji and game pickers, and pinned messages in a live channel. Check both first open and scroll/hover without selecting or sending content.

### Hover discovery (Phoenix x64 2.0.101321, 2026-12-13)

Set `BD_HOVER_LOG` to a new local file in the isolated test runtime's environment before startup. Do not enable pixel dumps. The optional trace records microseconds since initialization, quad uploads, overlay geometry and opacity, blend descriptors, damage, layout decisions, texture rebuilds and copies. It does not record chat text, pixels or cursor coordinates. The queue is bounded and may drop events under load; tracing stops after ten minutes or 100,000 lines. Use a fresh path for each run.

Reproduce on the compact layout: enter and leave a DM row, move between adjacent text channels, then cross from a channel to its server icon and back to empty sidebar space. Check that the avatar remains visible, the tooltip clears, and `layout` and `rebuild` do not follow a small `pass`. Repeat with continuous fast motion. `copy` marks the start of issuing copies, not GPU completion or presentation.

The channel-to-server transition omitted the member panel from the upload even though the sidebar damage was only `[65, 32, 376, 873]`. The gap between `pass` and `copy` was 121,884 µs. Panel changes now require damage covering the old and new bounds, or a full redraw. In the retest the same transition logged `layout-retained` and a 6 µs gap. The only two rebuilds in that sample were full-window Friends and server layouts. This comparison is not a frame-time benchmark.

Opaque wallpaper draws now use source-alpha blending rather than inheriting the last enabled state, which could be dual-source text blending. Restoration belongs to the individual draw. Duplicate suppression is local to structural fills in an upload, not animated overlay tokens. The compact 286×32 channel overlay retained native alpha 0.12156863 on hover and 0.2 when selected. The wider CSS row path scales fades instead of discarding them when the pointer leaves.

The sampled DM avatar and channel text remained visible, and the server tooltip cleared. Discrete cursor moves and synthetic fade tests cannot certify every presented frame during a fast sweep.

### Discord+ panel separation (Phoenix x64 2.0.101321)

Use `themes/discordplus-background.native.theme.css` with `BD_BACKGROUND` pointing to a local Moonlit Dusk image (not bundled). The theme makes the root and native structural fills transparent. The wallpaper renderer composites `#titlebar`, `#server-rail`, `#sidebar-panel`, `#channel-header`, `#chat-panel` and `#members-panel` once per cached layout. Each accepts a background colour including alpha, uniform corner radius and inset margins. Adjacent 5px insets expose 10px of unshaded wallpaper.

For conversion, add `--panels` to `theme-convert` and supply the wallpaper separately. The default remains palette-only. The opt-in mode needs a primary or secondary colour. It accepts nonnegative pixel values for `--panel-gap`, `--app-padding`, `--panel-padding`, `--panel-radius` and a unitless `--panel-opacity` from 0 to 1. Discord+ aliases are `--dplus-spacing-ui`, `--dplus-spacing-app`, `--dplus-radius-ui`, and `--dplus-background-color-alpha`. Explicit `--radius` wins. Without an opacity override the panel retains its source alpha. Check the conversion report and edit the emitted selectors for per-panel control; arbitrary DOM rules and layout are not translated.

Server rail, sidebar, chat and member/activity list masks intersect their measured column with CSS margin and then padding. Scoped quads (including gradients), text, shadows and images use those clips. A chat-width gradient anchored at the chat's left edge can also have a window-wide mask; it stops at the composer gutter. The rail shifts small items toward the inset column center. Title-bar padding constrains small icons within their existing masks. Backdrops accept individual corner radii so adjoining surfaces can meet flush. These are paint-time adjustments after GPUI layout, not native reflow: wrapping, hit targets and scroll extents stay native. Large insets can cut off controls.

The member column marks the bottom of the header when present; otherwise the compact layout falls back to 49px below the sidebar top. Streamer Mode shifts structural origins by 37px. Partial repaints retain the previous control boundaries. The composer edge is hollow: set both `#composer-edge` and `#composer-field`. `#mention` margins inset the native highlight without moving its damage clips. `#mention-bar` also covers the darker 2px gold stripe.

The Discord+ sample paints native `#chat-item #msg` rows with square corners. Set `#message-group` to the same fill and give it the desired outer radius. Touching rows matching the composer span in one upload share a rounded rectangle. Rows sharing a viewport use a single background draw. Split damage masks retain separate slices of the group. Native vertical gaps separate groups. The composer’s right margin reserves the scrollbar gutter. The native `#members-list` owns the tint and corner radius. Give the transparent `#members-panel` matching margins and padding to clip scrolling content to the measured list.

The desktop rule controls opacity, corner rounding, spacing and the distance above the avatar or reply anchor:

```css
#message-card {
	background-color: rgba(31, 10, 24, 0.8);
	border-radius: var(--half-gap);
	margin: 0 var(--half-gap) var(--half-gap);
	padding-top: var(--app-padding);
}
```

### Native GPUI layout (source builds only)

With `runtime-windows` feature `native-gpui`, call `refresh_themes()` at startup and on stylesheet changes, then rebuild affected views. Wrap each freshly built `Element + Styled` with `themed_element(element, state)` when adding it to its parent. The wrapper receives GPUI's `GlobalElementId` in `Element::request_layout`, updates the inner style before child measurement and forwards the original identity, accessibility methods and frame state. It creates no extra layout box. It does not recursively wrap descendants. GPUI's `accessibility_id` sets a separate author ID, not a layout selector. Do not infer a selector from UI Automation alone.

If the host needs an explicit semantic alias instead, use `apply_native_layout(element, id, state, window)` with the ID without `#` and the CSS state bits. The Windows cascade evaluates a node under `.theme-dark` using the window viewport and scale. Layout-only rules do not need a background colour. For a caller with an existing computed style, use `bd_ui_gpui::apply_layout` directly.

The adapter refines sizes, margins, padding, gaps, display, flex direction, grow/shrink/basis and common alignment values before GPUI requests layout. Unspecified fields stay native. Percentages stay relative; mixed percentage and pixel lengths are skipped. This is not a full DOM or a replacement for the host's element identity mapping.

For a source host that already resolved `gpui::Style`, call `refine_native_layout(&mut style, global_id, state, window)` once before `window.request_layout(style, children, cx)` instead of applying builder styles. Keep the same refined style for prepaint. This uses the named segments of GPUI's `GlobalElementId` as a CSS ancestor chain under `.theme-dark`. Named integers use their label, not the instance number. Missing IDs and unnamed leaves are skipped. These are ID scopes, not necessarily direct visual parents. Only the leaf gets the supplied state bits. The test passes existing child layout IDs through GPUI at two widths and verifies ancestor-scoped padding, inherited variables, native height and anonymous-child isolation.

Run `cargo test --locked -p ui-gpui --lib` for GPUI prepaint bounds at different widths and `cargo test --locked -p runtime-windows --lib --features native-gpui-tests` for the Windows cascade and simulated clicks in GPUI's test window. These tests use `gpui-pre` 0.3.15, not Discord. The isolated Windows 2.0.101321 executable had no exported layout entry point or adjacent PDB. The default DLL does not include GPUI, and enabling the feature alone does not connect the installed client to this Rust API.

#### Checking a Phoenix build against GPUI source

Run `py -3 scripts/locate-phoenix-win-function.py Discord.exe --layout-source path/to/gpui-pre/src/taffy.rs` offline. It compares Rust source-location records for the vendored file with `expect` sites. It recognizes both `gpui-pre/src` and `gpui/src` under the Windows x64 file's `external/` source prefix in `.rdata`. Missing records are inconclusive.

On 2026-12-19 the Windows x64 stable manifest served 2.0.101989 (executable SHA-256 `12419BC30B7ED74ED5D02DBBF6DA0A9AE6DF7266C8D2153A9C93F461B2737085`). The vendor path changed to `gpui/src`. Ten distinct Taffy source locations were found. None matched the same line and column in gpui-pre 0.3.15. Both `user-panels-host` and `user-panels-card` occur in one builder. Their correspondence to the accessibility group remains unresolved.

The Windows inspector connected to this build via `--pid` and an empty plugin profile. Under **Native views**, expand **Accessibility layout** to inspect the available panel geometry. Three consecutive snapshots of the 1473×874 content pane returned `user-panels` at x=8, y=808, width=354, height=58. These rows have synthetic inspector keys and content-relative physical pixel coordinates. The Windows server advertises `renderer: false`, so native style inspection and live CSS editing remain unavailable.

For isolated 2.0.101321 (SHA-256 `FAC6BD3E5632A0A7F4CD810A9B1DB23590EDA81123A78BDD0446C4794746D1BC`), the CodeView entry names `discord-desktop.pdb`, GUID `986811C1-D255-0AB4-4C4C-44205044422E`, age 1. No matching local symbols were found. The common Taffy error string has 22 referring functions. The unique parent-origin error belongs to bounds lookup, too late to change layout.

Observed `taffy.rs` locations: `89:18` once, `121:14` four times and `391:22` once. None is an exact `expect` match in 0.3.15. The columns resemble 0.3.14's ordinary request (`74:18` or `80:18`), measured request (`105:14`) and bounds lookup (`373:22`), respectively. These are hypotheses: the offsets differ, column 14 is also used during compute, and the records do not identify a callable function or its arguments. Do not bind a Rust function pointer from these matches. A matching source build or symbols and a verified mapping from element IDs to pre-layout styles are still needed.

The upstream 0.3.14 and 0.3.15 `Div` request paths both have the global ID before handing the style and child IDs to `Window::request_layout`. That window method does not receive an explicit semantic ID. The lower Taffy signatures differ: 0.3.14 takes `Style` by value; 0.3.15 adds a scope hash and borrows the style. A shared error column cannot distinguish those interfaces.

Run `py -3 scripts/locate-phoenix-win-function.py Discord.exe --layout-callers 89:18` on this build to trace the exact Rust source-location record and candidate direct calls. The scanner finds byte patterns. Disassemble from the containing function boundary to confirm each instruction. In 2.0.101321 the record has one reference in the function at RVA `0x9d84770`. That function branches on the child count and constructs a Taffy node. The caller at `0x9aa5e10` collects 8-byte child layout IDs, reads rem and scale from the window and calls that function at `0x9aa600f`. This is consistent with the slice-iterator path through `Window::request_layout`. Other callers bypass that specialization.

The user panel builder uses `user-panels-card` and `user-panels-host` in 16-byte name values. The latter is stored through a builder helper at RVA `0x9a43900`. The two names share a prefix with the live UI Automation ID `user-panels`. The machine-code references do not establish which request carries either ID or the full GPUI ancestor path. A Windows binding still needs to verify the identity and style together at the native request before writing overrides.

The isolated app was relaunched on 2026-12-15. The first 32 loaded bytes matched the disk image at each of the window request, Taffy request and panel ID builder RVAs. The read-only launcher measured a 1473×874 content pane and `user-panels` at `[8, 808, 362, 866]` in Friends. Execution of those routines and CSS reflow remain unverified.

In the same isolated executable, four geometry-derived panel names (`titlebar`, `sidebar-panel`, `members-panel`, `composer-edge`) were absent as literal UTF-8 byte sequences. The other four occurred as substrings, including `server-rail-top` and `app-channel-chat-panel-overflow`. This neither rules out dynamically constructed names nor proves that a substring is a real panel ID. Do not assume the paint selectors are native IDs or apply prefix matches to descendants.

On 2.0.101989 the five source references at `373:40`, `387:50`, `395:44`, `411:50` and `417:20` share one function (RVA `0xcfa5f40`). The `350:39` record appears across 20 functions. The shared function is consistent with layout cache management. Neither gpui-pre 0.3.15 nor 0.3.16 matches these source positions. A cache scope can contain multiple requests, including anonymous children. Treating every request in a scope as its named parent would apply padding repeatedly.

### Same-request check on Windows x64 2.0.101989

On 2026-12-19 the isolated Friends view produced three requests with the same `friends-main` scope hash and distinct style addresses. Their child counts were 0, 3 and 2. The element's own string ID at the computed style handoff identified the two-child request. A separate trace of `friends-list` identified a three-child request. Both comparisons matched all 79 eight-byte words of the computed style on two runs each.

At RVA `0xb8899bc` the element in R13 carries a string ID and R8 points to a computed style followed by request state. The ordinary path copies 0x290 bytes, processes children, then copies 0x278 bytes for layout. The diagnostic checks the original stack frame and both return sites at `0xcfa8c50` before comparing those 0x278 bytes. Returning from the original call invalidates the candidate. A pointer match or the next chronological request alone would be insufficient.

To reproduce, use an isolated Friends window and verify its PID, image path and current module base. Run `py -3 scripts/verify-phoenix-layout.py IMAGE BASE friends-main` or substitute `friends-list`. Save stdout as ASCII and run the command file in a dedicated CDB session attached to that PID. The file assumes default hexadecimal radix, clears all breakpoints and detaches. Allow the debugger to detach normally. The sample limit counts calls, so an idle client may need a redraw. Two earlier diagnostic sessions ended with client status `0xC000041D`. The final bounded comparisons detached cleanly.

The read-only check now reports fractional width and height after an exact style match. It does not establish the user-panel IDs, full GlobalElementId ancestry or measured layout path.

### Live percentage reflow on 2.0.101989

The CSS example resolves an isolated ID selector through the project cascade. Run `cargo run --locked -p css --example layout-percent -- friends-main probe.css` with a local stylesheet. It prints fractions for percentage dimensions. It does not attach to Phoenix.

On the verified x64 build, width and height start at style offsets 0x1d8 and 0x1e0. A 32-bit tag of 2 precedes a single-precision fraction. Both were 1.0 on the Friends container. A separate bounded CDB experiment temporarily applied the CSS result to the computed style on repeated matching requests before layout. A single-frame change was too brief to verify visually.

| Rule on `#friends-main` | Observed geometry in the 1473×874 content pane |
|---|---|
| `width: 75%` | Active Now divider moved from x≈1114 to x≈838. Search and row controls followed. The sidebar stayed fixed. |
| `height: 20%` | Content ended around y=200, consistent with 32 + 0.20 × 842. Width returned to baseline. |

After detach the original geometry returned and a fresh trace showed both fractions at 1.0. The debugger experiment was temporary. Never reuse these offsets across builds.

### Opt-in native layout runtime

Build with `cargo build --locked --release -p runtime-windows --features phoenix-layout`. The adapter requires the exact x64 image hash above and a `bd-layout-themes` directory beside the isolated Phoenix executable. Put the native stylesheet there before loading the runtime. Both painting and layout use this directory while the adapter is active. The default build leaves this experimental path disabled.

The adapter applies sparse CSS overrides at style computation. It resolves the GPUI ID stack under a synthetic dark root, checking that the final scope matches the element's own ID. Unrecognized scopes remain unnamed nodes so child selectors cannot jump across them. This is the identity stack, not a DOM with anonymous visual elements or siblings. Interaction states and viewport-dependent lengths remain unsupported here. Supported lengths are px, rem and percentages, plus auto where applicable.

An indexed row matches `#row[data-index="9"]` and `[data-id="row-9"]`. A named child matches its label and can be qualified with `[data-parent-id="3"]`. Numeric IDs expose both data attributes. Names may be inline, static or heap-backed. The adapter limits names to 128 bytes, stack depth to 128 and nested child decoding to eight parent links. It caches up to 2048 paths per thread and invalidates on stylesheet changes. Dynamic values stay out of diagnostic logs.

Live x64 check on 2026-12-19 matched `#friends-main #friends-list` at depth 14 and `[data-index]` at several depths. Temporary rules were removed. The renderer accepts both 48-byte and 64-byte draw constants. With the latter, ClearVision's sapphire image and 40% dim were visible in Friends after navigation. BetterDirect member visibility, pins, emoji and GIF pickers and the DM profile were checked through accessibility. Individual animation frames were not checked. Selecting Appearance via accessibility returned to Friends, so that panel remains unverified.

The live Friends test with Midnight on 2026-12-19 moved the search box 12 pixels on each axis when padding changed from 6 to 18 pixels. A 16-pixel row gap moved it down 16 pixels. A combined margin, flex and maximum-width test narrowed the list. Reversing the column moved the Friends header to the bottom and removing the rule restored it. These tests do not independently verify every property, panel or selector. Transparent sidebar surfaces exposed white areas, so Midnight uses its dark panel fill there.

The first combined test exited during D3D initialization after two relocation failures. The allocator now checks distance before sharing an arena across modules. The final release run loaded both paths. The local GPUI crate agrees on style size and length offsets but its display, direction and alignment offsets differ by two bytes. Run `cargo test --locked -p runtime-windows --features phoenix-layout,native-gpui-tests --lib` for the typed checks and verify geometry independently on the client.

The source GPUI regression in `check_scoped_reflow` uses identical leaf names and accessibility IDs under two distinct parent IDs. It verifies child bounds after reordering the parents, replacing a scoped rule and removing the stylesheet. This runs in the GPUI test window. Establishing the relationship in the installed client requires an observation of the full element ID, the associated style and the returned layout ID during one request.

### Live accessibility layout check

Run `BetterDiscord.exe --pid <Phoenix PID> --layout-controls` against one visible Phoenix window. This read-only launcher mode needs no DLL, symbols or cursor movement. It requests UI Automation process IDs, control types, bounds and automation IDs, not names, text or values. Only allowlisted IDs are printed. Coordinates are physical pixel edges relative to the enclosing content pane, not the outer window frame. Compare snapshots after transitions settle. A `candidate` is an accessibility match, not a GPUI layout ID. Ambiguous documents or composers suppress chat-dependent results.

Live Windows 2.0.101321, 2026-12-14, isolated client, native Friends and BetterDirect, 1473×874 content inside a 1489×882 window. The content origin was 8 px inside the window on the left. With members shown, the document was `[370,82,1208,824]`, the `chat-composer` edit `[442,809,985,865]`, and the right group/list `[1209,82,1473,874]`. With members hidden, the document and edit right edges increased to 1473 and 1250 respectively and the right list disappeared. Both returned to their original bounds on restoration. The header group `[370,33,1473,82]` and `user-panels` `[8,808,362,866]` did not move. Friends matched only the user panel, not a chat or members list. The edit overlaps the document vertically; it is not the whole composer backdrop. `sidebar-channel` was shared by several links and a button, so it is not a unique row identifier.

This verifies the visible layout relationships only. The accessibility provider does not establish that its IDs equal GPUI IDs or expose the associated pre-layout style. The check did not run theme overrides or validate an animated intermediate frame.

### Windows panel layout trace

Set `BD_LAYOUT_TRACE=1` and `BD_HOVER_LOG` to a new log path before starting Phoenix with the runtime. On complete redraws with changed panel geometry or theme edits, a worker runs the portable UI layout engine against the active stylesheets. `reflow` records native edges (left, top, right, bottom) and proposed panel/content boxes (x, y, width, height). It does not read message text. No theme-specific dimensions are required.

The model places the title above a workspace with navigation and main columns. The rail and sidebar share a user footer. The header spans chat and optional members; only chat reserves the composer. Measured sizes are base CSS; theme width, margin, padding, gap and flex rules participate in layout. The content boxes are placeholders, not captured GPUI descendants. Tests use synthetic text to check wrapping and the portable UI's hit testing.

This is a comparison path, not a live replacement for Phoenix layout. D3D uploads arrive after GPUI measures text, computes scroll limits and registers hits. Applying the proposed positions only to those uploads would leave clicks at the old coordinates. Windows still needs a verified mapping of native elements to their layout requests before applying overrides there. Do not apply both native and paint-time insets to the same element.

### Native scroll synchronization

Start Phoenix with `BetterDiscord.exe --start --runtime` or `--launch --runtime` after installing the theme. If a `*.theme.css` file contains `#message-card`, the launcher sets `DISCORD_GPUI_DAMAGE=0` on the child process unless the caller already set it. This requests full native frames, not a separate animation timer. The renderer can then repaint all gaps from the current sprite positions before drawing the corresponding text. Full redraws can cost more GPU time, including outside chat. Detection is a literal startup scan, not a CSS cascade. Restart after adding the first card theme. Attaching with `--pid` cannot change a running client's startup environment.

On isolated Phoenix x64 2.0.101321 (2026-12-14), all 1,245 sampled wallpaper copies with the setting covered the window. This is an internal Phoenix option; recheck on updates. With `BD_HOVER_LOG` enabled before startup, scroll in both directions and check that `copy` spans the window on every `message groups` change without `card refresh`. The full-frame test checks three gaps at both edges and the center through a direction reversal. The initial live trace did not include a chat scroll; visual confirmation remains pending.

### Partial redraw fallback

Cards composite from a clean wallpaper crop. Stationary native mentions take precedence over avatar and reply anchors; translated masks use local sprite positions instead. In BetterDirect on Phoenix 2.0.101321, reverse scrolling repainted a middle row only to x=957 while the themed card reached x=1101. Do not widen copies outside the native scissor: adjacent packed regions can be unrelated.

On a translated frame with changed avatar positions, update the wallpaper source before copying the first chat strip. Keep uncovered dividers pending for later strips at the same avatar positions. Each divider needs one repaint covering its margins and rounded corners. Never expand a packed copy beyond the native scissor. Unpainted edges can still show part of an older gap and adjacent cards can temporarily join. Adjacent messages without separate anchors can also share a card at rest.

Recording review (2026-12-14): separators visible at 3.975 s disappeared by 3.992 s and returned by 4.117 s. Missing body lines at 4.250 s returned by 4.317 s. Nested glyph masks now require a matching bottom from an unshifted viewport in the same batch before trimming. In BetterDirect, rendering every separator regardless of damage produced repeated stripes on both edges during a short scroll. That experiment was discarded. Split-strip recovery is unit tested, not a verified fix for frames without full-width damage.

A complete repaint cancels pending repair. Otherwise, after 35 ms without another anchor change, a worker sends Phoenix a pair of WM_SIZE notifications (one logical pixel narrower, then actual client size). This does not move the window. An unchanged size alone did not invalidate the cached scene. Avoid periodic size messages: intermediate widths sometimes reached the renderer. This is a workaround, not a frame-synchronous scroll layer.

Live check (2026-12-14): tested BetterDirect with Discord+ using -100, -375, then +500. Four, seven and three cards respectively aligned after settling. The short-scroll capture during motion still showed a stale right-hand divider segment beyond the text damage. Wide nested text masks crossing the composer now stop at the chat panel inset. A durable animation fix needs to include card bounds in native damage before packing or composite the cards separately from retained text.

Live check (2026-12-13): text could still reach the composer gutter during scroll. With members hidden, a mask spanning the header and footer can be as wide as chat. Treating it as a scrolling viewport clipped the composer. The runtime now excludes those masks and checks the original primitive's horizontal extent before applying column clips to split overlay fragments.

On retest, the composer icons remained visible with members hidden, the profile covered the input, and search stayed inside the header. The Friends footer gutter was clear. BetterDirect and Hide Member List tooltips crossed column boundaries intact. The voice-participant tooltip and individual frames during the slide remain unverified. Regression tests cover split masks, repeated clipping, split damage and composer-driven widths, not presentation.

### Resize checks for wallpaper themes

When the root changes size, the renderer moves cached account and composer edges with the bottom of the window and the member column with its right side. This covers partial paints that contain only a newly exposed strip. A translucent native account panel can also supply its current position. The wallpaper cache keeps at most four scaled entries, with in-flight copies retaining their textures until the copy is submitted.

For a resize regression check, compare the account and composer positions on the `background: painting` lines before and after growing, shrinking and restoring Phoenix. With unchanged controls, their distances from the bottom should stay constant. Check that the channel background reaches the account gutter, the member background follows the right edge, and neither list draws through the bottom gutter.

### Windows native inspector and paint (experimental)

Build runtime-windows with the phoenix-layout feature. The same executable hash and
bd-layout-themes directory checks as native layout apply. Before starting the isolated
Phoenix client, set BD_NATIVE_INSPECTOR to an absolute path ending in inspector.json
in a private, dedicated directory. Pass that path to bd-inspector.exe after loading
the runtime. Keep it separate from the launcher endpoint and keep its token private.
Use Elements for GPUI scopes. Native views is empty on this endpoint.

The tree samples style requests during a forced refresh, with one retry for sparse
frames. It records at most 2048 paths up to 56 scopes deep and limits the assembled
tree to 4096 nodes. Cached content can be missing. Shared prefixes are synthetic
unless observed directly. Identical paths collapse and large indices are hidden.
Keys are local to the process. There is no text capture, pointer picking or measured
geometry here. A 0 × 0 diagram can mean that bounds are unavailable.

The adapter applies solid backgrounds, a single border color (top color), per-edge
widths, corner radii and opacity to GPUI styles before rendering. GPUI text color, font size (px and rem) and numeric
font weight use the pinned GPUI Style text refinement. Icons that use this
foreground follow color. Independent artwork and background images use other paths. Inspector CSS is temporary.
Clear the editor and highlight before disconnecting to remove overrides immediately.

Live check on isolated Phoenix 2.0.101989 with ClearVision, Friends view, 2026-12-19.
The release build reported 471 nodes including the root. A scoped friends-list rule
returned the expected green fill, gold 3px border, 18px corners, 0.85 opacity and
12px left padding. Clearing the rule restored the 0px border. The desktop Elements
panel displayed native fields for frame-drag. Other views remain unverified.


Picker follow-up on the same release build of Phoenix. The internal style call
receives the optional hitbox before element state. Only paint calls with a hitbox
supply bounds. The inspector arrow selected #inbox #glyph at (1287, 7), 18 by
18 logical pixels, inside the 24 by 24 button. A scoped magenta rule changed
that glyph alone. The Friends tab panel took green text, 18px and weight 700.
Active Now and the title bar round-tripped through pick.done and a fresh tree.
Before anonymous foreground support, the group DM glyph stayed gray even
with yellow computed color. Treat style readback
as evidence of the style request only. The debug probe exited during graphics
startup in one run. Live validation used the release runtime.


### Anonymous foregrounds and virtual rows

On the verified x64 build, an unnamed child may supply the foreground used
by an icon. It inherits CSS color through its active scope path. An explicit
rule such as `#friends-new-gdm [gpui-anonymous] { color: #00ffaa; }` can
target these children. Only foreground color is applied to anonymous children
that already paint a foreground. Container layout and background stay separate.

The inspector exposes anonymous hitboxes with placement-dependent keys.
A moving anonymous target can require picking again. UUID and opaque IDs
use process-local hashes. View and focus handles are excluded from keys
because they can differ across layout and paint. The desktop inspector
requests the captured tree by picked key, falling back to a new snapshot
when the record is gone.

Phoenix coalesces back-to-back size notifications. During inspection only,
the runtime waits 55 ms between the temporary one-pixel size notification
and restoration, then samples the restored layout. This is timing-dependent
and may cause visible reflow. Wheel events during picking trigger a refresh.
Friends testing on 2.0.101989 found 66 row targets at the top after refresh.
The first visible message icon center moved from y=223 to y=196 after
scrolling, matching the measured boxes. Group DM changed to yellow through
its parent and mint through the anonymous selector. Clearing CSS restored gray.

### Windows settings host

With the verified x64 layout adapter enabled, place the matching
`bd-inspector.exe` beside `betterdiscord_windows.dll`. The runtime reserves
space before Developer in the settings scroller. The sidebar and page are
GPUI windows owned by Phoenix and rendered by one console-free
`bd-inspector.exe --phoenix-settings` process. Open Inspector reuses that
process. Closing the inspector window leaves the settings windows alive.
The standalone inspector can still be started separately. Set
`BD_PRELOAD_SETTINGS=1` before launching an isolated test client to check
the hidden host at startup. The runtime logs its PID and console state. They are
separate from Phoenix's private GPUI tree. The runtime forwards the visible
row bounds and observes native navigation without consuming the click.

Before applying BD rules, the Windows adapter observes opaque GPUI fills
on `user-panels` (page) and `friends-main`, `friends-active-now` or
`chat-messages-section` (cards). These are proxies for Discord's palette.
The inspector method `settings.appearance` returns the sampled RGB colors,
or null for a role that has not been painted yet. The host chooses its
light or dark class from the page fill. This does not read the user's
Appearance preference directly.

The settings palette maps `#bg-secondary` to the page and selected row,
`#bg-primary` to cards and fields, and `#accent` to actions. Explicit theme,
Custom CSS and inspector styles take precedence in that order. For example,

```css
#user-settings-content.bd-settings {
  --bd-bg: #122139;
  --bd-card: #0b162a;
  --bd-accent: #2780e6;
}
#user-settings-sidebar #us-bd-themes:hover {
  background-color: #122139;
}
```

Other row IDs are `us-bd-settings` and `us-bd-custom-css`. Use `.active`
for the open page. Each window has its own CSS tree. A selector spanning
the sidebar and page cannot match across those trees.

For a live comparison, open Clips and then Themes. Check the header, card
backgrounds and selected row, scroll through the bottom of the list, and
click Clips again. Opening a native page must hide the BD page even when
Phoenix stayed in the foreground. Test a temporary inspector override
and clear it before leaving the profile.

Windows 2.0.101989 verification, 2026-12-20. With both BD themes disabled,
the inspector reported page #202024 and card #1a1a1e. Temporary overrides
on the source nodes changed their computed styles without changing the
captured native colors. Clearing the overrides restored both original fills.
The host coalesces queued placement messages. It still presents separately
from Phoenix, so a scroll frame can diverge. Live Appearance switching and
fast scrolling remain unverified on this revision.

The runtime sends changed sidebar bounds to the host during the native
Developer row callback. A 2 ms timeout switches placement to the coalesced
queue until motion pauses for 250 ms. This bounds the wait on the Phoenix
thread. It does not guarantee both surfaces present on the same frame.
The DirectX test below uses hidden GPUI windows to exercise placement and
clipping and then closes and reopens the inspector in the same process.

```powershell
cargo test --locked -p inspector --bin bd-inspector inspector_lifetime -- --ignored --test-threads=1
```

### Windows settings frame diagnostics and theme images

The sidebar reserves space in Phoenix layout above the Developer row. Its final paint position is submitted at the first native draw on the UI thread, with a window message fallback if no draw occurs. A busy settings host gets coalesced updates and a synchronous retry after 250 ms, even during a continuous gesture. The sidebar and page still use owned GPUI windows in the shared inspector helper. Their presentation is independent of the Phoenix swap chain.

The authenticated inspector method `settings.frames` reports cumulative placement counts. `native_draw` and `message_fallback` describe where a placement was committed. `async_host` counts placements queued to the helper. These counters do not measure display latency.

For `example.native.theme.css` (also when enabled from a `.disabled` file), place `example.native.png`, `.jpg` or `.jpeg` beside it. The last active stylesheet with a companion wins, in that extension order. Without a companion the existing background configuration applies. Replacing the image in place requires a restart or switching away and back to reload the source. Cached textures can persist until restart.

On Phoenix 2.0.101989 the Friends navigation fill is on `#friends-main > * > #el`. The named header selector alone misses it. Discord+ keeps the full-height Friends container transparent and applies its vertical padding there. The header and the shared Friends body each paint one 0.8 alpha fill. The list and Active Now remain transparent over that body. Padding the shared app body also shifted the user panel and sidebar. At 1461×873 the corrected user panel starts at y=807 and Active Now ends at (1451, 863). Hit testing returned the workspace in both outer gaps.

On Friends, omit the synthetic conversation backdrops and message masks so the native panels own their corners and tint. The GPUI Friends and chat roles select the view. Phoenix reported sidebar bounds [73, 33, 370, 807] at 1461×873. Discord+ reserves a 10px bottom gutter, so nested DM masks must stop at y=797. The inspector exposed the dm-list-box path without a computed style in the test snapshot. Verify the last visible row while scrolling before treating the visual result as confirmed.

The Friends body is an unnamed primary quad. Match its sides and bottom against the measured main column and the CSS insets on the Friends page. The Discord+ rule for `#friends-body` sets the lower corner radii. On the 1461×873 test window the quad was at (375, 87) with size 1076×776. The account panel and body reported the same tint and alpha. Phoenix also uploaded 120-byte monochrome sprites for DM text. The scroll replay exercises their mask against the bottom gutter in both directions. Live scroll appearance still needs visual confirmation.

Live DM scrolling on Phoenix 2.0.101989 exposed two separate issues. The first word of the 120-byte sprite is draw order. Adjacent letters with different orders need the same mask. The native viewport also extended to y=813 while the themed panel ended at y=797. The channels container now reserves the measured space below the account host’s top edge plus the sidebar gutter, preserving larger native padding. At 1461×873 the observed viewport settled at y=797. A cold frame before measurement and seven shifted masks during movement exceeded that edge before the final clip. Regression tests replay those masks. This trace measures draw inputs and cannot verify presented frames.

Discord+ styles the empty channel with `#welcome-section`. Its background, side margins, top padding and corner radii apply to the shared panel. The renderer uses the chat section bounds and the leading circular emblem while `empty-message-header` is present. This is a geometric heuristic because the heading and edit action have no named shared container below the message viewport. The first message row or a return to Friends clears the panel.
