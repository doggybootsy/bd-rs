pub mod elements;
mod gateway_helper;
pub mod gpui;
pub mod gpuitree;
mod interpose;
pub mod paint;
pub mod views;
pub mod viewtrack;

pub fn init() {
	let t = std::time::Instant::now();
	gpui::init();
	gateway_helper::improve();
	tracing::info!(target: "bd", ms = t.elapsed().as_millis() as u64, "macOS runtime initialised");
}
