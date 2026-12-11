# Goal

This should work on all platforms (Windows x64/arm64, Linux x64/arm64, macOS arm64, iOS, Andriod arm64, web via wasm)

Windows implementation and acceptance criteria are tracked in [the Windows plan](docs/windows.md).

The current Windows milestone is Nocturne on the x64 Phoenix window frame. Verify the visible outline, normal window interaction, and removal with Phoenix still open. Native ARM64 testing is deferred.

Each desktop platform will basically be a wrapper for that calls Discord Phoenix. But it will act like its not the original phoenix instance.
Or atleast macOS

# Plugin Runtime
There should be a plugin runtime made that uses wasm sandbox

There should be a way to use js/ts. Dont know if it should get compiled down to wasm using porffor or what.

There should be a UI generator api. Possibly react or svelte like

Maybe for JS api have a custom react or svelte api that gets compiled down

There should be apis for adding elements essentially everywhere

Api for opening modals/popouts/settings/etc

# Theme api
There should be a CSS engine that parses css and applies it to the GPUI elements. 

# Full developer suite
idk yet

# MCP Integration?
Look into MCP integration

# Questions
Should it fully become a monorepo? i.e. having installers / bdcli here?
