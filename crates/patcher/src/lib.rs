//! Turn a stock Phoenix bundle into an isolated BetterDiscord copy.

pub mod bake;
pub mod experiment;
#[cfg(target_os = "macos")]
pub mod gates;
pub mod macho;
#[cfg(target_os = "macos")]
pub mod macos;

pub const PATCHER_VERSION: u32 = 5;
pub mod profile;
