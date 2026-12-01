mod gateway_helper;
pub mod elements;
pub mod gpuitree;
pub mod gpui;
mod interpose;
pub mod views;
pub mod viewtrack;

pub fn init() {
    let t = std::time::Instant::now();
    gpui::init();
    gateway_helper::improve();
    tracing::info!(target: "bd", ms = t.elapsed().as_millis() as u64, "macOS runtime initialised");
}
