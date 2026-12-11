# Windows port

The target is BetterDiscord inside Discord Phoenix on Windows x64 and ARM64. This branch starts with the launcher and the WASM plugin lifecycle.

## Implementation plan

1. Acquire the official stable Phoenix package for each CPU. Verify the download against Discord's manifest, publish complete builds into a per-user cache, and support subsequent offline launches.
2. Launch Phoenix with a dedicated data directory. Run the existing WASM plugin host for that session, deliver window events from Win32, and stop plugins when the client exits.
3. Exercise both architectures, the package cache and plugin persistence. On native Windows verify the client displays, a second launch preserves plugin storage, and the stock profile stays separate.
4. Connect the inspector, styles, frame events, and settings to the actual Phoenix renderer using a Windows host integration. Acceptance requires a visible style change on a selected element in a real Windows client and correct input to the embedded settings UI.

## Running the launcher

From a Windows checkout with the Rust MSVC toolchain and Visual Studio C++ build tools:

```powershell
cargo build --locked --release -p launcher
.\target\release\BetterDiscord.exe
```

The first launch fetches stable Phoenix from Discord. Subsequent launches use the newest complete cached build for the launcher's architecture. Run `BetterDiscord.exe --prepare` to fetch an update without starting Discord. Existing builds remain available. To run a test in a separate directory, pass `--profile "C:\path to\test profile"` on every invocation.

With default paths, builds, Phoenix data and the launcher log live under `%LOCALAPPDATA%\BetterDiscord Phoenix`. Plugins and their persistent storage live under `%APPDATA%\BetterDiscord Phoenix`. With `--profile`, those directories share the root you specify. The launcher starts the enabled WASM plugins on the first visible window owned by its Phoenix process. Plugins receive a `window` event with a numeric `id` for each newly observed visible window. The launcher waits for Phoenix to exit, then calls the plugin stop callbacks.

The macOS renderer integration uses Apple-specific code. Windows in-client CSS, frame events, inspector attachment and embedded settings are outstanding.
