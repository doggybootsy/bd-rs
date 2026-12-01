# plugins/
WASM plugins for BetterDiscord (own cargo workspace, target `wasm32-unknown-unknown`).
- `sdk/`: guest SDK (`bd-plugin-sdk`), ABI v1
- `hello/`: example plugin
Build + install: `./target/debug/bd plugins` from the repo root. See `skills/write-a-plugin.md`.
