# Skill: hooking GPUI's ObjC classes

GPUI creates its ObjC classes at runtime (`objc_allocateClassPair` →
`objc_registerClassPair`), so they don't exist when our ctor runs.

- `runtime-desktop` interposes `objc_registerClassPair` and calls
  `betterdiscord::apple::objc::class_registered(cls)`.
- Register interest with `objc::on_class_registered("GPUIView", |cls| ...)`
  (fires immediately if the class already exists).
- Swizzle with `objc::swizzle(cls, "selector:", imp, "types")`: returns the previous IMP
  (own or inherited); call it from your IMP. Works for selectors the class only inherits
  (e.g. `viewDidMoveToWindow` on GPUIView).
- Send messages with `betterdiscord::msg!(obj, "sel:", arg => Ty; -> Ret)`.
  CGRect/NSRect (4×f64 HFA) pass fine through objc_msgSend on arm64.
- GPUIView is a layer-hosting view (`makeBackingLayer`): don't add subviews to it. Add
  native views to `window.contentView.superview` (NSThemeFrame) instead — see
  `attach_badge` in `runtime-desktop/src/macos/gpui.rs`.
- Known classes: GPUIApplication, GPUIApplicationDelegate, GPUIView, GPUIWindow, GPUIPanel,
  GPUIWindowStateArchiverDelegate, GPUIWindowStateKeyedUnarchiver.
  `GPUIView registered` log line dumps all selectors.
