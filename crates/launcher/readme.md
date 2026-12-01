# crates/launcher

The executable inside the thin `BetterDiscord.app` wrapper (built by
`bd app`). On launch it:

1. reads `Contents/Resources/bd-config.json`
2. finds Phoenix (`BD_PHOENIX_APP` or `phoenix_search`, highest build wins)
3. asks `patcher` for an up-to-date patched clone in
   `~/Library/Application Support/BetterDiscord Phoenix/app/<build>/`
4. opens it through LaunchServices and exits

Phoenix updates are picked up automatically: a new build number means a new
clone.
