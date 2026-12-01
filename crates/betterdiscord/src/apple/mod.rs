//! Apple (macOS / iOS) helpers: loaded Mach-O introspection, ObjC runtime,
//! keychain shim, Rust symbol names from the orphaned export trie.

pub mod image;
pub mod keychain;
pub mod objc;
pub mod symbols;
