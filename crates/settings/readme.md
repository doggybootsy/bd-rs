# crates/settings

BetterDiscord's settings pages, shared by every platform: **General**,
**Plugins**, **Themes**, **Custom CSS**. bd_ui components (`ui/*.svelte`).

```sh
cargo run -p settings --example preview          # a window of its own, on the desktop BD folder
cargo run -p settings --example preview -- DIR   # on another folder
cargo test -p settings                           # the pages, headless
```

- `Store` (`src/store.rs`): what the pages show and change, shared through
  context. A platform gives it a `Backend`: where the BetterDiscord folder is,
  the themes and plugins, saving Custom CSS (and its errors), what to do when
  the general settings change, what BD blocks.
- `FileBackend`: the folder alone (preview, tests). Plugins show only when
  BetterDiscord runs.
- General settings live in `settings.json` (`betterdiscord::settings`):
  `custom_css` (applied or not: honoured by the desktop and mobile sheet
  loaders) and `developer_mode`.
- Look: CSS variables on `.bd-settings` (`BASE_CSS`, lowest origin), so
  themes and Custom CSS restyle the settings too. Under 600px wide the pages
  are tabs on top (phones).

Shown inside Discord: not yet. Each platform needs bd_ui drawn inside Phoenix
(docs/ui-framework.md §8, "Discord backend"): macOS first (Phoenix's GPUI),
then iOS (UIKit) and Android (Android views). Entry points (decided
2026-12-10): a BetterDiscord section in Discord's own settings, plus a
shortcut (desktop) / gesture (mobile) that opens it anywhere.
