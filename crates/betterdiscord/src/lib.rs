//! BetterDiscord runtime core.
//!
//! This crate is linked into the platform runtimes (`runtime-desktop`,
//! `runtime-mobile`). It must never contain hardcoded addresses or offsets
//! into Phoenix: everything is located at runtime from stable anchors
//! (exported/imported symbols, ObjC class names, string literals, function
//! starts), so a new Phoenix build keeps working as long as the anchors exist.

pub mod addons;
pub mod log;
pub mod netpolicy;
pub mod plugins;
pub mod scan;
pub mod status;
pub mod themes;

#[cfg(target_arch = "aarch64")]
pub mod arm64;

#[cfg(target_arch = "aarch64")]
pub mod gpui_abi;

#[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
pub mod hook;

#[cfg(target_vendor = "apple")]
pub mod apple;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
