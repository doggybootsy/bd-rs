# crates/betterdiscord
The BetterDiscord runtime core for Discord Phoenix, shared by
`desktop-core` / `runtime-macos` and `runtime-mobile`.

- `plugins`: sandboxed WASM plugin host (wasmi, ABI v1)
- `log`: tracing to stderr + `BD_LOG_FILE`
- `scan`: byte patterns, literal and pointer search
- `arm64`: AArch64 decoding, code xrefs (`ADRP+ADD/LDR`, `ADR`)
- `hook` (apple/aarch64): inline `probe`/`replace` hooks with trampolines
- `apple::image`: loaded Mach-O sections + `LC_FUNCTION_STARTS`
- `apple::objc`: ObjC runtime FFI, swizzling, class-registered callbacks
- `apple::keychain`: TEMPORARY dev keychain shim

Rule: no hardcoded Phoenix addresses. Everything is found from anchors at runtime.
