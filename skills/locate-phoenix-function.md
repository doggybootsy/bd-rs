# Skill: locate a Phoenix function without hardcoded addresses

Use when you need to hook/call a Rust function inside Phoenix.

## 1. Pick an anchor (offline)
```sh
strings -n 6 phoenix-builds/2233.app/Contents/MacOS/Discord > /tmp/s.txt
grep -a "your message" /tmp/s.txt
```
Good anchors: log/panic/format strings unique to the function, present in
**every** build:
```sh
for b in phoenix-builds/*.app; do strings -n 6 "$b/Contents/MacOS/Discord" | grep -ac "ANCHOR"; done
```
Source-file paths (`.../gpui-pre-macos/src/window.rs`) narrow down the area but are
referenced by many functions (panic locations).

## 2. Resolve at runtime
`runtime-desktop/src/macos/gpui.rs::functions_referencing(&Image::main(), anchor)`:
1. find the literal in `__TEXT` (non-code) sections
2. xref with `arm64::find_code_refs_in(code, base, lit-16 .. lit+1)` — the range is
   needed because rustc's **inline fmt templates** put a length byte (and possibly a
   header) before the literal and code points at the template start
3. also old-style `&[&str]` pieces tables: `scan::find_pointers` in `__DATA*`, then xref
4. map each hit to `Image::function_containing` (LC_FUNCTION_STARTS)
Require **exactly one** candidate; otherwise refuse to hook and log.

## 3. Verify the candidate
The runtime logs the unslid address. Disassemble the reference build:
```sh
xcrun llvm-objdump -d --start-address=0x<addr> --stop-address=0x<addr+0x80> \
  phoenix-builds/2233.app/Contents/MacOS/Discord
```
Check it's a real prologue (`stp ... [sp, #-N]!`) and that it's the function you
expect, then run on all builds (`bd run --build <n>`). Different addresses per build
are expected and are the point.

## 4. Hook
- Unknown signature → `hook::probe(target, cb, user)` (saves x0-x8, q0-q7; read args
  from `Regs`).
- Known ABI → `hook::replace(target, detour)` returns the original trampoline.
Install from the `ctor` (before Phoenix threads start). Never unwind out of callbacks.
