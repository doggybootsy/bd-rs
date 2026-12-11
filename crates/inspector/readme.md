# crates/inspector

Cross-platform devtools for a running BetterDiscord (think Chrome DevTools).
Connects to the runtime's inspector server (`BD_INSPECTOR=1`, on by default in
dev builds) using the discovery file the runtime writes
(`~/Library/Application Support/BetterDiscord Phoenix/inspector.json` on macOS;
`inspector-ios.json` beside it for the iOS Simulator).

Android: the runtime listens on the device's 127.0.0.1 and writes its
discovery file into Discord's `files/BetterDiscord`. While the inspector runs,
`src/android.rs` reads that over adb every 2 s, `adb forward`s a local port to
it and writes `inspector-android.json` (fresh = running). Needs adb (Android
SDK, or `PATH`); `ANDROID_SERIAL` picks a device.

```sh
cargo run -p inspector            # or: ./target/debug/bd inspect
cargo run -p inspector -- /path/to/inspector.json
```

UI: Svelte-style components in `ui/` (bd_ui, compiled by `build.rs`), state and
connection in `src/session.rs`, drawn with the standalone gpui-pre backend. The previous
egui UI is kept for comparison: `cargo run -p inspector --features egui --bin bd-inspector-egui`.

Panels:
- **Elements**: Phoenix's UI (AccessKit + GPUI identity): pick, find, CSS selector query,
  unique selector + copy, details
- **Views**: native window/view hierarchy (incl. `GPUIView` + its Metal layer);
  select a node to highlight it live in Phoenix
- **Console**: live BetterDiscord runtime logs with level/text filters
- **Addons**: themes (the themes folder) and WASM plugins, each switched on or off
  live (`addons.set`; kept in `themes.json` / `plugins.json`)
- **Runtime**: version, Phoenix build, frames, hook status

Planned: GPUI element tree view, network requests, style editing.

Protocol: `crates/devtools-protocol`.

## Icon
`../../assets/BetterDiscordInspector.icon` = the BetterDiscord icon plus a green glass
magnifier group; the magnifier (+ a gap) is knocked out of the B/D layers as real
geometry (Icon Composer ignores SVG masks) by `assets/tools/inspector_icon_knockout.py`.

- `bd inspect` builds `dist/BetterDiscord Inspector.app` with the actool-compiled
  `Assets.car`, so macOS renders light / dark / tinted / clear appearances itself.
- Bare binaries (`cargo run -p inspector`, other OSes) use the embedded
  `assets/icon.png` (light rendition).
- Bare binaries (`cargo run -p inspector`) set the Dock icon from `assets/icon.png`
  (rendered from the `.icon`); inside the bundle macOS uses `Assets.car` itself.
- Keys: Cmd+Q quits, Cmd+W closes; closing the window ends the process.

After editing the `.icon` or the lens geometry:
```sh
python3 -m venv /tmp/v && /tmp/v/bin/pip install skia-pathops
/tmp/v/bin/python assets/tools/inspector_icon_knockout.py
ICT="/Applications/Xcode.app/Contents/Applications/Icon Composer.app/Contents/Executables/ictool"
# Dock icons for bare binaries: light + dark, on the macOS grid (824 of 1024, 100px margin), 512px
for r in Default Dark; do
  "$ICT" assets/BetterDiscordInspector.icon --export-image --output-file /tmp/icon-$r.png \
    --platform macOS --rendition $r --width 1024 --height 1024 --scale 1
done
swift assets/tools/pad_app_icon.swift /tmp/icon-Default.png crates/inspector/assets/icon.png
swift assets/tools/pad_app_icon.swift /tmp/icon-Dark.png crates/inspector/assets/icon-dark.png
sips -z 512 512 crates/inspector/assets/icon.png crates/inspector/assets/icon-dark.png
# preview other appearances: --rendition Dark | TintedDark | ClearLight ...
```
