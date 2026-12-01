# crates/css (`bd_css`)

BetterDiscord's CSS engine core: platform-agnostic, no Phoenix code. Design:
[docs/css-engine.md](../../docs/css-engine.md).

- `stylesheet`: rules, declarations, `@media` `@supports` `@layer` `@import`, rename table (old Phoenix names → new),
  browser-style error recovery (errors + "not supported yet" warnings with line:col)
- `selector`: Servo `selectors` 0.43 integration, BD pseudo-classes (`:selected`, `:expanded`, `:view(Name)`)
- `naming`: view type path → classes (`…::a11y::Panel` → `panel a11y panels …`) + `view` attribute
- `tree`: `StyleNode` trait: what a tree must provide (AccessKit-backed now, GPUI later)
- `properties` / `values`: typed registry, shorthands, colors (hex/named/rgb/hsl), lengths + `calc/min/max/clamp`
- `style_attr`: canonical strings for Discord's node styles exposed as attributes (`[display=flex]`)
- `var`: `var()` substitution with fallbacks, cycle detection
- `cascade`: `StyleEngine` with origins, layers, specificity, `!important`, inheritance, `ComputedStyle`

`cargo test -p css` covers selectors, node-style attributes, cascade, layers, var(), shorthands, colors, calc, media, supports, errors.
