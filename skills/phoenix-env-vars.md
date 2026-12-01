# Skill/reference: env vars Phoenix reads

Found with `strings | grep -oE "(LIBDISCORD|DISCORD)_[A-Z0-9_]+"` (present in 2208 & 2233).

Verified:
- `LIBDISCORD_DATA_DIR`: relocates **all** libdiscord state (accounts, store, logs, locks).
  This is how BD is isolated from stock Phoenix (`~/Library/Application Support/libdiscord`).

Verified ignored in release builds (logs `libdiscord_dev: a debug env knob is set but this
release build ignores it`): `DISCORD_DESKTOP_DEVTOOLS_OPEN` (2233). Expect the other
`DISCORD_DESKTOP_*` debug knobs to behave the same.

Seen, unverified (test before relying on them):
- `DISCORD_STORAGE_PATH`, `DISCORD_DESKTOP_LOG_DIR`, `DISCORD_DESKTOP_MULTI_INSTANCE`,
  `DISCORD_INSTANCE_ID`, `DISCORD_DESKTOP_UPDATER`, `DISCORD_DESKTOP_CEF_DIR`,
  `DISCORD_DESKTOP_CEF_DEBUG_PORT`, `DISCORD_DESKTOP_DEVTOOLS_OPEN`, `DISCORD_DESKTOP_NO_TRAY`,
  `DISCORD_DESKTOP_MALLOC_REEXEC` (cause of the startup re-exec), `LIBDISCORD_ENV`,
  `LIBDISCORD_LOG_FORMAT`, `DISCORD_GPUI_DAMAGE`, `DISCORD_DEBUG_FPS`.

BD's own vars: `BD_LOG` (filter), `BD_LOG_FILE`, `BD_KEYCHAIN_SHIM`, `BD_PHOENIX_APP`
(launcher/cli override of the Phoenix bundle).
