# Nocturne channel-row test on Windows x64

This test measures the channel row’s background before applying the bd-rs rule, after applying it, and after clearing it. Start with a bd-rs build that can set and clear the background in Phoenix’s renderer. The current launcher can identify rows and style the window frame. Native channel-row styling is pending.

1. Open a channel in Phoenix and leave the channel list visible. Close any frame demo. Keep the same rows visible and the window at its original size and position throughout the test.
2. Extract the test ZIP and double-click `test-nocturne-row.cmd`. Follow the countdowns to pick a flat background pixel on the target row and one on the adjacent row. Avoid text, icons, and rounded edges.
3. Follow the prompts to sample with the style off, apply it using bd-rs, and clear it. For each of these captures, return to Phoenix and leave the pointer on its title bar so Phoenix’s ordinary hover style stays out of the samples.

`PASS` means the target reached `#222842` and returned to its original color. The adjacent row’s sample must stay the same. The console prints the six colors. Share those lines and any error.

The PowerShell test flow passed eight simulated cases. A Win32 window under Wine also verified the foreground check and captured the expected three pixel colors. A live run against Phoenix still requires bd-rs native channel-row styling.

The Windows x64 baseline run on 2026-12-11 captured `#121214` at both points in all three phases. The sampler completed, and the run recorded no style change.
