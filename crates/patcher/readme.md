# crates/patcher

Library used by `launcher` (BetterDiscord.app) and `cli` to turn a stock
Phoenix bundle into an isolated, injected BetterDiscord copy:

1. APFS-clone the source bundle (copy-on-write, ~0 extra disk)
2. copy the runtime dylib into `Contents/Frameworks/`
3. insert `LC_LOAD_DYLIB @executable_path/../Frameworks/<dylib>` into the
   main executable (uses header padding, no addresses)
4. rebrand `Info.plist` (bundle id, name, icon, LSEnvironment, drop URL
   schemes/services so we don't steal `discord://`)
5. sanitise entitlements (drop team-scoped ones) and ad-hoc sign inside-out
   without the hardened runtime

The result is cached per (Phoenix build, runtime hash, patcher version).
