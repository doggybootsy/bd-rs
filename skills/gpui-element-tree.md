# Skill: the real GPUI element tree (CSS Phase B)

Design: docs/css-engine.md §3.1. Code: `betterdiscord::apple::symbols` (names),
`betterdiscord::gpui_abi` (id layouts), `bd_css::element` (element → style node),
`bd_css::live` (per-window tree), `runtime-desktop/src/macos/gpuitree.rs` (hooks).

## Find a Phoenix function by Rust name (no addresses)
- Offline: list names → `cargo test -p betterdiscord --test symbols` shows the loader; to browse,
  demangle the trie once (scratch tool: walk the trie from `symbols::find_orphan_root`, demangle with
  `rustc-demangle` `{:#}`) and grep, e.g. `<gpui::window::Window>::draw`.
- Runtime: add the exact name to `wanted` in `gpuitree::init`, resolve with `hookable()` (unique,
  function start, ≥16 bytes). Non-generic functions only (`for_names` prefilter); a name may end
  with a crate backref (`…14request_layoutB10_`), handled.
- Add it to `tests/symbols.rs` / `tests/gpui_abi.rs` (`nothing_branches_into_patched_bytes`) so
  every reference build is checked offline.

## Reading GPUI values
Never hardcode a layout. Derive it from code that formats the type (`Display` impls, see
`gpui_abi`), test the derivation on both builds, and turn the feature off with a status when
the shape doesn't match.

## Isolated runtime test (read-only)
```sh
./target/debug/bd patch --build 2233          # refuses if an instance runs from the clone
S=<scratch>; env LIBDISCORD_DATA_DIR=$S/data BD_KEYCHAIN_SHIM=$S/keychain.json \
  BD_PLUGINS_DIR=$S/plugins BD_PLUGIN_DATA_DIR=$S/plugin-data BD_INSPECTOR=1 \
  BD_LOG=info,bd::elements=debug SENTRY_DSN= \
  ".../app/2233/BetterDiscord.app/Contents/MacOS/Discord" -ApplePersistenceIgnoreState YES
```
- `-ApplePersistenceIgnoreState YES` skips AppKit's modal "reopen windows?" after a crash (it
  looks like a hang).
- Phoenix's crash handler records crashes in `<data>/errmon-native-crash.json` (no macOS .ips).
- It may log into the real account (handoff from a running Discord): never click or send.
  Delete the scratch data + keychain file afterwards (plaintext session).
- Query: newline JSON to the port in `inspector.json` (`hello` {token}, then `gpui.tree`,
  `elements.tree`, `runtime.info`). The first `elements.tree` may be a 2-node placeholder
  (AccessKit lazy activation): ask twice.

## Reading the Runtime tab
`gpui.symbols` (names resolved), `gpui.element_ids` (derived layouts), `gpui.bounds` (prepaint
arg), `gpui.elements` (hooks). `gpui.tree` `stats`: full rebuilds, partial patches (patched /
attached by id path / contained by bounds / unmatched), moved, groups dropped.
