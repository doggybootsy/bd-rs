//! BetterDiscord CSS engine core (see `docs/css-engine.md`).
//!
//! Platform-agnostic: parsing (`cssparser`), selector matching (`selectors`,
//! Servo/Firefox), cascade, `var()`, `@media`/`@supports`/`@layer`. The
//! runtime supplies a tree via [`tree::StyleNode`] and applies the resulting
//! [`cascade::ComputedStyle`]s to GPUI.

pub mod a11y;
pub mod cascade;
pub mod convert;
pub mod element;
pub mod live;
pub mod media;
pub mod naming;
pub mod owned;
pub mod properties;
pub mod query;
pub mod selector;
pub mod style_attr;
pub mod stylesheet;
pub mod tree;
pub mod values;
pub mod var;

pub use cascade::{ComputedStyle, MatchedRule, Origin, SheetId, StyleEngine};
pub use media::{DiscordTheme, MediaContext, Platform};
pub use properties::{PropertyId, Value};
pub use stylesheet::{CssError, Stylesheet};
pub use tree::{ElementState, StyleNode};
