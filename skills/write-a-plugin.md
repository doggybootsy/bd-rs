# Skill: write / test a BetterDiscord WASM plugin

Plugins are `wasm32-unknown-unknown` cdylibs in the `plugins/` workspace (separate
from the root workspace). Host: `crates/betterdiscord/src/plugins/mod.rs` (wasmi
interpreter, so it works on iOS too). Guest SDK: `plugins/sdk`.

```sh
cp -r plugins/hello plugins/my-plugin      # rename package + add to plugins/Cargo.toml members
./target/debug/bd plugins                  # build all + install into ~/Library/Application Support/BetterDiscord Phoenix/plugins
./target/debug/bd run --build 2233         # watch `bd::plugin` log lines
cargo test -p betterdiscord --test plugins # host tests (hello test needs `bd plugins` / plugins build first)
```

Plugin skeleton:
```rust
use bd_plugin_sdk::*;
#[derive(Default)] struct P;
impl Plugin for P {
    fn start(&mut self) { subscribe("window"); info!("started"); }
    fn event(&mut self, kind: &str, payload: &str) { /* payload is JSON */ }
}
plugin!(P, name: "my-plugin", version: "0.1.0", author: "me", description: "...");
```
- Names: `[A-Za-z0-9_-]+`, unique. Storage: `storage::get/set/delete` (strings), persisted
  to `.../plugin-data/<name>.json`.
- Events today: `window` `{"id"}` (first window also triggers plugin start), `frame` `{"n"}`
  (render thread; keep it cheap, may be dropped if the host is busy).
- Disable without deleting: `plugins/plugins.json` in the install dir: `{"disabled":["name"]}`.
- Sandbox: no WASI/fs/net (a future fetch API must go through `betterdiscord::netpolicy`, see
  docs/network-policy.md); 50M fuel per call, 64 MiB memory. Trap/out-of-fuel disables the
  plugin for the session (`bd::plugins` error log).
- Adding a host API: add `l.func_wrap("bd", ...)` in `PluginHost::linker`, the extern in
  `plugins/sdk/src/lib.rs` `sys`, a safe wrapper, a test in `crates/betterdiscord/tests/plugins.rs`,
  and bump `ABI_VERSION` (both sides) only for breaking changes.
- `bd_stop` runs at normal exit (atexit), not when Phoenix is killed by a signal.
