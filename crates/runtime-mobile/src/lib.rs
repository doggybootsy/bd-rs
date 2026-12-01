//! BetterDiscord mobile runtime entry point (skeleton).

#[ctor::ctor]
fn bd_init() {
    betterdiscord::log::init();
    tracing::info!(target: "bd", version = betterdiscord::VERSION, "BetterDiscord mobile runtime loaded");
    // TODO(ios): GPUI class hooks via betterdiscord::apple::objc (no inline hooks on iOS).
}
