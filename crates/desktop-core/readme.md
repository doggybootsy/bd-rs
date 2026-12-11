# crates/desktop-core

BetterDiscord's desktop runtime, the part that is the same on every desktop:
Phoenix is one GPUI app on macOS, Windows and Linux.

- `gpuitree`: GPUI's functions found by name, hooked, and each frame's
  element tree recorded (what CSS selectors match)
- `paint`, `generated`: CSS applied where GPUI paints
- `viewtrack`: which part of the screen belongs to which view
- `inspector`: the devtools server; `plugins`: the plugin host

What differs per platform is behind two traits in `platform.rs`, implemented
by a platform crate (`runtime-macos`, later `runtime-windows`,
`runtime-linux`) that also owns the entry point:

- `Platform`: main thread, windows, scale, and the inspector methods only
  the platform has (native views, input, the element picker)
- `Binary`: Discord's executable as loaded (code, constants, function
  starts, function names as an export trie)

No `#[cfg(target_os)]` in here: a platform difference goes in a trait.
(CPU differences are `betterdiscord`'s: the arm64 decoder and hooks.)
