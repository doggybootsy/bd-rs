# Skill: re-signing Phoenix (ad-hoc)

Implemented in `crates/patcher/src/macos.rs`. Facts behind it:
- Stock Phoenix: Developer ID (team 53Q6R32WPB), hardened runtime, entitlements incl.
  `keychain-access-groups`, `com.apple.security.application-groups`,
  `com.apple.developer.associated-domains`, `com.apple.application-identifier`.
  Ad-hoc signatures cannot carry these (AMFI kills the app) → dropped by
  `DROP_ENTITLEMENTS` prefix list. Device entitlements (camera/mic/network) are kept.
- **No hardened runtime** (`--options runtime` omitted): needed for inline `__TEXT`
  patches and to load our ad-hoc dylib.
- Sign inside-out: loose Mach-Os (CEF `Libraries/*.dylib`, `Helpers/discord_media`) →
  nested bundles deepest-first (CEF helper apps, CEF framework, crash handler) → app.
  Each keeps its own (sanitised) entitlements, read with
  `codesign -d --entitlements - --xml <path>`.
- Run `xattr -cr` on the clone first (codesign rejects Finder info / resource forks;
  quarantine would trigger Gatekeeper).
- Remove `embedded.provisionprofile`.
- Header edits (LC_LOAD_DYLIB) must happen **before** signing; anything written into
  the bundle afterwards (e.g. `bd-stamp.json`) requires re-signing the outer app.
- Verify: `codesign -vvv --deep <app>`; `codesign -d --entitlements - <app>`.
- Side effects: Krisp refuses to load (signature check); passkeys/associated domains off.
