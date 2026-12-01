# crates/runtime-desktop

The BetterDiscord desktop runtime. Built as a `cdylib`
(`libbetterdiscord_desktop.dylib` on macOS) and loaded into a patched
Phoenix copy via an inserted `LC_LOAD_DYLIB` (see `crates/patcher`).

On load (`ctor`) it:
1. initialises logging (`BD_LOG`, `BD_LOG_FILE`)
2. installs dyld `__interpose` tuples (keychain shim, `objc_registerClassPair`)
3. hooks GPUI's ObjC classes by name and probes the Metal frame function,
   located from a string anchor (no hardcoded addresses)

Only macOS is implemented so far; Windows/Linux modules are TODO.
