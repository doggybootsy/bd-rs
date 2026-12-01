//! BetterDiscord desktop runtime entry point.

#[cfg(target_os = "macos")]
mod macos;
mod inspector;
mod plugins;

/// Frames rendered so far (0 if the frame probe isn't installed).
pub fn frames() -> u64 {
    #[cfg(target_os = "macos")]
    return macos::gpui::frames();
    #[cfg(not(target_os = "macos"))]
    0
}

#[ctor::ctor]
fn bd_init() {
    betterdiscord::log::init();
    tracing::info!(
        target: "bd",
        version = betterdiscord::VERSION,
        pid = std::process::id(),
        "BetterDiscord runtime loaded"
    );
    #[cfg(target_os = "macos")]
    macos::init();
}
