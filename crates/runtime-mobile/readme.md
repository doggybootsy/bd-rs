# crates/runtime-mobile

Skeleton for the mobile runtime. iOS target: sideloaded IPA with an inserted
`LC_LOAD_DYLIB` (same patcher approach as macOS).

iOS constraints that shape the design (see `agent.md`):
- no unsigned executable memory -> no inline `__TEXT` hooks, no wasm JIT.
  Use ObjC swizzling + dyld `__interpose`, and an interpreter (wasmi) for plugins.
- the sideload signing identity gives a real keychain access group, so the
  keychain shim should not be needed.
