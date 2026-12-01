# Network allowlist (BetterDiscord "CSP") — design

Status: policy engine built (`crates/betterdiscord/src/netpolicy.rs`, 6 tests); no
fetcher, prompt UI or addon network API yet. Decided by the user 2026-11-29: one
global list that every BetterDiscord request goes through, plugins included.

## Scope
Every request BetterDiscord makes: theme `url()` images and fonts, plugin HTTP and
WebSocket requests (future plugin API), BD's own updater and addon store. Phoenix's
own traffic is not touched. WASM plugins have no other network path (no WASI, no
sockets), so the policy check in the host's fetch API cannot be bypassed.

## Model
- **Declare.** Addons list what they need in CSP syntax: a theme meta key
  `@csp img-src i.imgur.com *.githubusercontent.com`, a plugin manifest field
  `"csp": "connect-src https://api.example.com; img-src cdn.example.com"`.
  Directives: `img-src`, `font-src`, `media-src`, `connect-src` (fetch + WebSocket).
  Declaring is not granting.
- **Grant.** The user grants entries in one global list (`network-policy.json`):
  `{requester: plugin/theme (by AddonId) / core, or all addons, directive, source, allow|deny}`.
  Deny wins over allow. "All addons" entries never cover BD core.
- **Unlisted requests** are denied or asked about (setting `unlisted: ask|deny`). The
  prompt offers: allow once, always for this addon (default), for all addons, never.
- **Source syntax:** `[https://|wss://]host[:port][/path]`; `*.example.com` matches
  subdomains but not the apex; a path ending in `/` is a prefix, otherwise exact; no
  port = 443. Bare `*`, scheme-only sources, `'keywords'`, IP literals and local
  names are rejected.

## Identity
Addon names are self-declared and not unique, so they are never identities. Grants
(and plugin storage) are keyed by a BD-assigned `AddonId` (128 random bits) from the
addon registry (`crates/betterdiscord/src/addons.rs`, `addons.json`): a new file gets
a new id; the same file with the same name and new content is an update and keeps it;
a file that now declares a different name is a different addon and gets a new id with
nothing inherited. Names are shown in UI only (with the id to tell duplicates apart).
Future: bind ids to author signing keys so store updates prove continuity.

## Hard rules (no entry overrides them)
- https and wss only; `data:` is allowed for img/font/media (no network)
- no credentials in URLs
- no loopback, private, link-local, CGNAT or unique-local addresses, no
  `localhost` / `.local` / `.internal`; the fetcher must re-check the **resolved**
  IP (`is_private_ip`) to stop DNS rebinding
- redirects are re-checked hop by hop

## Still to build
1. Fetcher in the runtime (async, HTTPS, size caps, disk cache) calling `Policy::check`
   on every request and redirect, and `is_private_ip` after DNS.
2. Plugin ABI: `fetch`/`ws_*` imports gated by the policy; theme `@csp` meta parsing.
3. Prompt UI (needs BD UI in Phoenix; until then the inspector).
4. Inspector **Network** panel: every BD request with requester, directive, decision
   and the matching entry.
