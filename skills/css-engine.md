# Skill: working on the CSS engine

Design and milestones: `docs/css-engine.md`. Core: `crates/css` (pure Rust, `cargo test -p css`).

Add a property:
1. `crates/css/src/properties.rs`: add `Name = "css-name"[, inherited];` to `props!`, a parse arm in
   `single()` (or a shorthand in `longhands()` + `shorthand()`).
2. Test it in `crates/css/tests/engine.rs`.
3. Map it in the runtime tier that applies it (paint/layout, milestones 3–4); until then it's
   parsed but has no effect. Don't put it in the docs as "supported" before that.

API gotchas:
- `cssparser` 0.38: `Parser::new(&str)` (no `ParserInput`), `ParseError<E>` (no lifetime), build
  custom errors with `ParseError::<()>::custom(())`. Only hash/named colors are built in; rgb/hsl are ours.
- `selectors` 0.43: `SelectorImpl` types need `Clone + Eq + From<&str> + ToCss` (+ `PrecomputedHash`
  for identifiers); `Parser` error type `SelectorParseErrorKind` (no lifetime); match with
  `matches_selector(sel, 0, None, El(node), &mut MatchingContext::new(Normal, None, &mut caches, NoQuirks, No, No))`.
  `sel.specificity()` is packed `ids<<20 | classes<<10 | types`.
- Origin priority (user decision, high → low): inspector, Custom CSS, themes, plugins, node styles
  (compat sheet just above node styles). Defined by the order of `cascade::Origin`; don't reorder it.
  `!important` beats every normal declaration unless a higher origin also has `!important`
  (no spec-style inversion). Test: `origin_priority_order`.
  Layers do invert for `!important` (per spec). Unlayered beats layered.
- An unbalanced `[`/`(`/`{` in a selector swallows the rest of the sheet. That's spec-correct, not a bug.
- Node-style attributes (`[display=flex]`): the tree's `attr("<css property>")` must return
  Discord's ORIGINAL style formatted with `bd_css::style_attr::value`, never BD's computed style.
- Test CSS containing `"#` (e.g. `[background-color="#fff"]`) needs `r##"..."##` raw strings.
- View class names come only from `bd_css::naming::view_names` (short class + module classes,
  innermost first). Validate changes against a real type list:
  `strings -n 6 <Discord binary> | grep -aoE "discord_desktop[a-z_]*(::[a-z_0-9]+)+::[A-Z][A-Za-z0-9]+" | sort -u > types.txt`
  then `BD_TYPE_NAMES=types.txt cargo test -p css --test naming -- --nocapture`
  (strip run-together suffixes like `Paneldiscord` first).
