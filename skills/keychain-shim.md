# Skill: the TEMPORARY dev keychain shim

Why: ad-hoc copies can't use Discord's keychain access group, so every real
`SecItem*` call fails with `errSecMissingEntitlement` and you'd be logged out on every
launch.

How: `BD_KEYCHAIN_SHIM=<path>` (set by `patcher::profile::phoenix_env` from
`Config.keychain_shim`, dev default `./.dev/keychain.json`) makes the `__interpose`d
`SecItemAdd/CopyMatching/Update/Delete` use a JSON store (chmod 600, plaintext,
base64 values). Implementation: `crates/betterdiscord/src/apple/keychain.rs`.
- Classes `genp`/`inet` are stored; `keys` items are accepted and dropped;
  `SecKeyCreateRandomKey` is made ephemeral (no `perm`, `agrp`, `tkid`, `accc`).
- Stored attrs exclude control keys (`r_*`, `m_*`, `u_*`, `nleg`, `accc`, `v_*`).
  `agrp`/`pdmn`/`sync` are stored but never matched on (Phoenix's self-test changes
  `pdmn` and reads attrs back).
- Logs (`bd::keychain`) show class + service only. Never log values.

Inspect safely (structure only):
```sh
python3 -c "import json;[print(i['attrs'].get('svce'),sorted(i['attrs'])) for i in json.load(open('.dev/keychain.json'))['items']]"
```
Reset = delete `.dev/keychain.json` (**logs the user out**; ask first).
Remove the shim once BetterDiscord is signed with a real identity + own access group.
