//! Apple (macOS / iOS) helpers: loaded Mach-O introspection, ObjC runtime,
//! keychain shim. (Rust symbol names: [`crate::symbols`], re-exported here.)

pub mod image;
pub mod keychain;
pub mod objc;
pub use crate::symbols;
