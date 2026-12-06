# `bd mcp`: driving BetterDiscord from an agent

`bd mcp` is an MCP server (stdio). It talks to a running BetterDiscord through
the inspector (`inspector.json` in the support folder) and gives an agent:

| Tool | What it does |
|---|---|
| `bd_status` | version, Phoenix build, uptime, failed hooks |
| `bd_windows` | BD's windows: index, size, drawn or not, the default one |
| `bd_screenshot` | PNG of a window or a region of it |
| `bd_hit` | the GPUI elements under a point |
| `bd_tree`, `bd_style` | the GPUI tree as the CSS engine sees it; Phoenix's own style of one element |
| `bd_css_set` | replace the live custom stylesheet |
| `bd_addons`, `bd_addon_set` | list themes and plugins, switch them on or off |
| `bd_logs` | recent runtime log lines |
| `bd_move`, `bd_click`, `bd_drag`, `bd_scroll`, `bd_key`, `bd_type` | input, only with `--allow-input` |

Coordinates are window points from the window's top-left corner, the same in
screenshots, input and the GPUI tree.

## Input

Input is made for BD's window and handed to its GPUI view (`input.*` in the
runtime, `crates/runtime-desktop/src/macos/input.rs`). It never goes through
the Mac's pointer or keyboard, so whoever uses the Mac keeps them.

The account BD runs is a real one, so input is off unless `--allow-input` is
given. Return, and newlines in typed text, send messages: they are refused
unless `--allow-send` is given as well.

## Running BD out of the way

Launch BD with `BD_BACKGROUND=ghost`:

```sh
BD_BACKGROUND=ghost bd run --build <build>
```

BD then makes a virtual display of its own (`CGVirtualDisplay`, 1920x1200,
off a corner of the real displays) and keeps its windows on it. They never
cover anything, never take focus and ignore the real pointer, but macOS
counts them as visible, so Phoenix keeps drawing and screenshots work. The
display goes away when BD quits.

Input and screenshots count as someone using the Mac: the displays wake if
they slept and stay on while an agent is working.

Nothing is drawn while the Mac is locked. The lock screen hides every app's
windows on every display, BD's own included. `bd_screenshot` says so instead
of returning a stale image.

## Claude Code

```sh
claude mcp add betterdiscord -- /path/to/bd-rs/target/debug/bd mcp --allow-input
```
