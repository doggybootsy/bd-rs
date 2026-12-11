# crates/runtime-macos

BetterDiscord's desktop runtime for macOS. Built as a `cdylib`
(`libbetterdiscord_desktop.dylib`) and loaded into a patched Phoenix copy via
an inserted `LC_LOAD_DYLIB` (see `crates/patcher`).

The GPUI-level work (hooks, element tree, CSS painting, inspector, plugins) is
`crates/desktop-core`'s, the same on every desktop. This crate is the macOS
side of it: `platform.rs` implements desktop-core's `Platform` (AppKit: main
thread, windows, scale, the platform inspector methods) and `Binary` (the
loaded Mach-O image).

On load (`ctor`) it:
1. hands desktop-core its platform
2. initialises logging (`BD_LOG`, `BD_LOG_FILE`)
3. installs dyld `__interpose` tuples (keychain shim, `objc_registerClassPair`)
4. hooks GPUI's ObjC classes by name and probes the Metal frame function,
   located from a string anchor (no hardcoded addresses)

Windows and Linux will be sibling crates (`runtime-windows`, `runtime-linux`)
implementing the same two traits.
