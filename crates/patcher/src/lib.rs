//! Turn a stock Phoenix bundle into an isolated BetterDiscord copy.

pub mod android;
pub mod bake;
pub mod elf;
pub mod experiment;
#[cfg(target_os = "macos")]
pub mod gates;
pub mod ios;
pub mod macho;
pub mod macho_file;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod sentry;
pub mod symbols;

pub const PATCHER_VERSION: u32 = 6;
pub mod profile;
