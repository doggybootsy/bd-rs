# Skill: patch & run Phoenix with BetterDiscord

```sh
cargo build -p cli
./target/debug/bd run --build 2233          # patch + run attached; Ctrl-C to quit
./target/debug/bd run --phoenix "/Applications/Discord Phoenix.app"
./target/debug/bd --debug run --build 2208  # debug-profile runtime
./target/debug/bd app && open dist/BetterDiscord.app   # end-user path
```
- Log filter: `BD_LOG=info,bd::scan=debug,bd::keychain=debug`
- Logs: terminal (bd run) or `~/Library/Logs/BetterDiscord/runtime.log` (app launch),
  launcher: `~/Library/Logs/BetterDiscord/launcher.log`. Phoenix's own logs:
  `~/Library/Application Support/BetterDiscord Phoenix/data/logs/`.
- Clone path: `~/Library/Application Support/BetterDiscord Phoenix/app/<build>/BetterDiscord.app`.
  Delete it to force a full re-patch (normally the stamp handles it).
- Quit an instance you started: `osascript -e 'tell application id "app.betterdiscord.phoenix" to quit'`.
- Debugger: clones carry `get-task-allow`, so `lldb -p $(pgrep -f "BetterDiscord Phoenix/app/")` works.
- Screenshot only the window (agent verification):
  get the window number via `CGWindowListCopyWindowInfo` (swift -e) for the clone's pid,
  then `screencapture -x -o -l<wid> out.png`.
- Note: Phoenix re-execs itself once at start; runtime logs appear twice per launch.
