//! What BetterDiscord's mobile runtimes share: Phoenix on iOS and on Android
//! is native views carrying the same element ids, so theming is the same
//! up to the views themselves.
//!
//! - [`sheets`]: `custom.css` and the themes switched on, loaded into one
//!   style engine (reloaded when a file changes), and each sheet's errors
//! - [`style`]: each node's signature, and the styles worked out for a tree,
//!   reusing last pass's for nodes whose signature didn't change
//! - [`inspector`]: the inspector server (a platform adds its views)
//! - [`look`]: what a computed style asks of one view (colours, borders,
//!   radii, shadow, opacity, text, `::before`/`::after`)
//!
//! A platform crate builds the style tree from its views, asks for the looks
//! and puts them on its views: `runtime-mobile` (UIKit) and
//! `runtime-android` (Android views over JNI).

pub mod inspector;
pub mod look;
pub mod sheets;
pub mod style;

pub use style::Kind;
