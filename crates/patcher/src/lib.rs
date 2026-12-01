//! Turn a stock Phoenix bundle into an isolated BetterDiscord copy.

pub mod macho;
#[cfg(target_os = "macos")]
pub mod macos;

pub const PATCHER_VERSION: u32 = 1;
pub mod profile;
