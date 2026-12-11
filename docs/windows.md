# Windows port

The target is BetterDiscord inside Discord Phoenix on Windows x64 and ARM64. This branch provides a launcher, the WASM plugin lifecycle, and an inspector connection for Windows.

## Implementation plan

1. Acquire the official stable Phoenix package for each CPU. Verify the download against Discord's manifest, publish complete builds into a per-user cache, and support subsequent offline launches.
2. Observe an already running Phoenix through Win32, or launch a managed copy with a dedicated data directory. Run the existing WASM plugin host for that session, deliver window events from Win32, and stop plugins when the client exits.
3. Connect the desktop inspector to the session. Show the Win32 window tree, stream logs, and enable or disable WASM plugins while Phoenix is running.
4. Verify each architecture on native Windows. Observe a visible Phoenix client over two launches, check window and stop callbacks on each launch, and verify that the plugin's launch count persists. Test the inspector against the same client.
5. Integrate the Phoenix renderer when a Windows host interface becomes available. Acceptance requires a visible style change on a selected element in a real Windows client, frame events from the renderer, and working input in the embedded settings UI.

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

Extract the test kit for your CPU and run `.\test-windows.ps1` from PowerShell. It downloads and verifies the official package, then watches your installed Phoenix for two launches. It checks window events, plugin shutdown and a persistent launch count. The script prints the new temporary BD profile path. In a separate Windows test account, `.\test-windows.ps1 -LaunchCached` exercises the managed build instead. Confirm that the actual Phoenix main window renders during the test.

## Inspector

Open Phoenix, then start `.\BetterDiscord.exe --inspector` in the extracted kit. Once it prints `Windows inspector listening`, start `.\bd-inspector.exe` in a second terminal in the same directory. **Native views** shows window handles, titles, classes, bounds, and children. **Console** streams BD logs, **Addons** toggles installed WASM plugins, and **Runtime** identifies the observed process. The connection stays on the local machine and requires a token.

To inspect the hello plugin after a smoke test, reuse the profile path printed by the script. In the first terminal run `.\BetterDiscord.exe --inspector --profile 'C:\path to\test profile'`. In the second run `.\bd-inspector.exe 'C:\path to\test profile\inspector.json'`.

## Verification

On 2026-12-11 the two-launch test passed on native Windows x64. Package preparation selected stable 2.0.101321. The launcher observed two separate sessions of the installed Phoenix. The hello plugin received window events, stopped on each exit, and persisted launch counts 1 and 2.

Both Windows architectures cross-compiled, and the installer hash-checked and unpacked both official packages on Linux. The x64 inspector connection was tested under Wine with a Win32 test application. The inspector returned the parent and child window, streamed plugin logs and toggled the hello plugin live. A separate Wine test confirmed that starting a managed copy with a different existing `discord://` registration fails and leaves that registration intact.

The Win32 window tree is available outside the renderer. In-client CSS, GPUI element inspection, per-frame plugin events and embedded settings still need a Windows renderer integration. Wine returned `E_NOTIMPL` while initializing DirectX for the graphical inspector. The inspector UI on native Windows x64 and a native ARM64 Phoenix session are pending verification.
