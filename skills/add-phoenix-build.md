# Skill: validate a new Phoenix build

1. Copy the bundle to `phoenix-builds/<CFBundleVersion>.app` (read-only reference).
2. Static checks:
   ```sh
   B=phoenix-builds/<n>.app/Contents/MacOS/Discord
   otool -h $B; otool -l $B | grep -E "LC_DYLD_CHAINED|LC_FUNCTION_STARTS"   # thin arm64, chained fixups
   nm -u $B | grep -E "SecItem|objc_registerClassPair|SecKeyCreateRandomKey" # interposed imports still imported
   strings -n 6 $B | grep -c "failed to retrieve next drawable, drawable size: "  # anchors (=1)
   strings -n 6 $B | grep -E "^GPUI(View|Window)$"
   ```
3. `./target/debug/bd run --build <n>` and confirm in the log:
   `frame anchor candidates ... ["0x..."]` (exactly one), `frame probe installed`,
   `GPUIView registered`, `attached BetterDiscord badge`, `metal frame probe frames=...`,
   `secrets: keychain item read outcome=found` (login persisted).
4. If an anchor broke: find a replacement with [locate-phoenix-function](locate-phoenix-function.md)
   and keep both anchors (try in order) so older builds keep working.
5. Record the build + any changed facts in agent.md ("Phoenix facts").
