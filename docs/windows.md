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
