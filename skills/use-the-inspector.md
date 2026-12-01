# Skill: inspector (devtools) — use it and extend it

Run: `./target/debug/bd inspect` (or `cargo run -p inspector`) while BetterDiscord runs.
The runtime only serves it when `BD_INSPECTOR=1` (dev `Config.env` sets it).

Architecture:
- Protocol types: `crates/devtools-protocol` (NDJSON over 127.0.0.1, token from the
  discovery file `.../BetterDiscord Phoenix/inspector.json`, mode 600; first request `hello`).
- Server: `crates/runtime-desktop/src/inspector.rs` (thread per connection; never touch
  AppKit off-main — use `betterdiscord::apple::objc::on_main`).
- macOS views: `runtime-desktop/src/macos/views.rs` (tree walk with depth/node caps,
  click-through highlight overlay `BDInspectorHighlightView` on the theme frame).
- App: `crates/inspector` — bd_ui components in `ui/` (`.svelte`, Rust scripts; see
  docs/ui-framework.md), state + connection in `src/session.rs` (`Session` with `State`
  fields, shared via `get_context::<Session>()`; add a request: a `Pending` kind + a
  handler in `pump`, a method, then use it from a component). Build errors in `.svelte`
  code: `bd build -p inspector`. The old egui UI: `--features egui --bin bd-inspector-egui`.

Script access (quick checks without the GUI):
```python
import json,socket,os
d=json.load(open(os.path.expanduser("~/Library/Application Support/BetterDiscord Phoenix/inspector.json")))
f=socket.create_connection(("127.0.0.1",d["port"])).makefile("rw")
def call(i,m,p=None):
    f.write(json.dumps({"id":i,"method":m,"params":p})+"\n"); f.flush()
    while True:
        r=json.loads(f.readline())
        if r.get("type")=="response" and r["id"]==i: return r
call(1,"hello",{"token":d["token"]}); print(call(2,"runtime.info"))
```

Adding a method: add types to `devtools-protocol` (+ doc line in its header), handle it in
`inspector.rs::handle`, add the UI. Ids sent by clients must be validated by lookup (see
`views::find`), never dereferenced. Report feature health via `betterdiscord::status::set`
so it shows under Runtime → Hooks & features.

Elements tab (Phoenix's real UI): `runtime-desktop/src/macos/elements.rs` reads the GPUI
tree through AccessKit's NSAccessibility bridge (`accessibilityChildren/Role/Label/Frame`,
public API). AccessKit activates lazily: the **first** query returns a 2-node placeholder,
later queries return the real tree (~200 nodes on the friends page, ~5 ms).
Picker: `pick.start` arms swizzles on GPUIView `mouseMoved:/mouseDown:/mouseUp:/keyDown:`;
hover uses `accessibilityHitTest:` (screen coords) and emits `pick.hover`, click is swallowed
and emits `pick.done` with the root→node `path`, Esc emits `pick.cancelled`.

Facts: Phoenix's main view is `AccessKitSubclassOfGPUIView` (AccessKit isa-swizzles
GPUIView; swizzles on GPUIView still apply), backed by `CAMetalLayer`, inside an
`NSView` in `NSThemeFrame`.

Picker gotchas (verified 2026-11-29 on 2208 + 2233):
- Mouse moves reach `GPUIView mouseMoved:` only while Phoenix's window is **key**. In scripted
  tests, activate it first (`NSRunningApplication(processIdentifier:).activate(...)`); `osascript
  … activate` was not enough while the editor had focus.
- Keys do NOT reliably reach `GPUIView keyDown:` (Phoenix has `GPUIApplication sendEvent:`, a
  local event monitor and `performKeyEquivalent:`). Esc is caught in the `GPUIApplication
  sendEvent:` swizzle (`install_app_hook`), which sees every event first.
- Window frames from `views.tree` are AppKit screen coords (bottom-left origin); CGEvent uses
  top-left: `cg_y = main_screen_height - (y + h)`.
- Never synthesize a click on an interactive element while testing (the picker swallows it, but
  if picking failed, a click on "Log Out" logs the user out). Click plain text instead.
- Python test clients: a socket read timeout poisons `makefile()`; reconnect instead of reusing.
