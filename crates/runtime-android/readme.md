# crates/runtime-android

BetterDiscord's runtime for Phoenix on Android: `libbetterdiscord_android.so`.

Phoenix on Android is native Android views (Discord's "leyline" layer) with
the same element ids as iOS, exposed as accessibility ids. So BD works the iOS
way: read the views, build the CSS tree from them, style them.

## Getting it into Discord

```
bd download-android --channel alpha   # Discord's split APKs → phoenix-builds/android-<code>/
bd android-patch --install            # → dist/android-<code>/, installed on the device/emulator
```

`bd android-patch` builds this crate with the NDK (Android Studio's SDK, or
`ANDROID_HOME`), then (`crates/patcher/src/android.rs`):

- adds the library to the arm64 split (stored: Android maps it from the APK)
  and to the dependencies of `liblibdiscord_wasm_host.so`, the first library
  Discord loads (`patcher::elf::add_needed`); Discord's Java code is untouched
- points the Sentry DSNs (manifest, dex) at a host in `.invalid`, keeping them
  valid DSNs (Discord's Java Sentry throws on one that isn't) and keeping the
  dex's sorted strings in order; dex checksums are recomputed
- aligns (`zipalign -P 16`) and signs every split with `.dev/android.keystore`
  (made on first use). The same key every time means a new build installs
  over the last and keeps the login; the first install over the stock app
  needs `adb uninstall com.discord`, which logs you out.

## Inside

- `main_thread.rs`: the main thread's `ALooper` (BD loads on the main thread)
  plus a pipe: `run(f)` queues work there.
- `java.rs`: the JavaVM (`JNI_GetCreatedJavaVMs`) and every framework class
  and method BD calls, looked up once.
- `inspector.rs`: the inspector server (`mobile_core::inspector`) with
  `theme/inspect.rs` for the views: element tree, raw view tree, a view's
  properties and matched rules, an outline (`ViewOverlay`), hit-testing, and
  the picker (`theme/pick.rs`): `java/com/betterdiscord/PickerView.java`, a
  see-through view over each window that catches touches while picking.
  `bd android-patch` compiles `java/` to dex (javac + d8 from the SDK) and
  `build.rs` embeds it; the runtime loads it with `InMemoryDexClassLoader`
  (Discord's own dex is untouched). On
  127.0.0.1; its discovery file (mode 660, so adb can read it) goes in the
  BetterDiscord folder; the inspector forwards to it over adb.
- `theme/`: themes. `tree.rs` builds the style tree from every window's views
  (`WindowInspector.getGlobalWindowViews()`, public API): tag from the Android
  class a view is built on (`TextView` → `text`, `ImageView` → `img`,
  `EditText` → `input`, `RecyclerView` → `list`, else `div`), id from its
  accessibility id, the same attributes as iOS. Never text. Styles come from
  `mobile-core`; `apply.rs` puts them on (a `GradientDrawable` background for
  colour/border/radius, alpha, `INVISIBLE`, text colour) and Phoenix's own
  back when a rule stops matching.

## Themes

Sheets live in the app's own external folder (adb can write there):

```
/sdcard/Android/data/com.discord/files/BetterDiscord/custom.css
/sdcard/Android/data/com.discord/files/BetterDiscord/themes/<name>.theme.css
/sdcard/Android/data/com.discord/files/BetterDiscord/themes/themes.json   {"enabled": ["<name>.theme.css"]}
```

Changes load within a quarter second. `@media (platform: android)` matches
only Android; `(platform: mobile)` matches iOS and Android (same ids).
`adb logcat -s BetterDiscord` shows sheet errors and, every ~30 s, a pass's
timing and how many views it styled.

Loading must never crash: Discord can fall back from Phoenix after failed
launches. Panics in main-thread work are caught.
