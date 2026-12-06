pub mod elements;
mod gateway_helper;
pub mod generated;
pub mod gpui;
pub mod gpuitree;
pub mod input;
mod interpose;
pub mod paint;
pub mod vdisplay;
pub mod views;
pub mod viewtrack;

pub fn init() {
	let t = std::time::Instant::now();
	gpui::init();
	let (baked, runtime) = betterdiscord::hook::hook_counts();
	tracing::info!(target: "bd::hook", baked, runtime, "hooks installed");
	betterdiscord::status::set(
		"hook.install",
		runtime == 0,
		format!("{baked} hooks on baked sites, {runtime} patched at runtime"),
	);
	gateway_helper::improve();
	tracing::info!(target: "bd", ms = t.elapsed().as_millis() as u64, "macOS runtime initialised");
}

/// A plan run (`bd patch`, `BD_HOOK_PLAN=<file>`): find every function the
/// runtime hooks at startup without hooking any, write them to `path` as
/// `{"build": …, "targets": [vmaddr, …]}` and exit before Phoenix starts.
/// The patcher bakes a site for each (see `betterdiscord::hook`).
pub fn write_hook_plan(path: &std::path::Path) -> ! {
	use betterdiscord::apple::image::Image;
	betterdiscord::hook::plan_begin();
	gpui::init();
	let targets = betterdiscord::hook::plan_end();
	let (code, out) = match Image::main() {
		Some(img) => {
			let text = img.text().range();
			let mut v: Vec<u64> = targets.iter().filter(|a| text.contains(a)).map(|&a| img.unslide(a) as u64).collect();
			v.sort_unstable();
			tracing::info!(target: "bd", targets = v.len(), outside = targets.len() - v.len(), "hook plan");
			(0, serde_json::json!({ "version": 1, "targets": v }))
		}
		None => (1, serde_json::json!({ "error": "no main image" })),
	};
	let code = match std::fs::write(path, out.to_string()) {
		Ok(()) => code,
		Err(e) => {
			tracing::error!(target: "bd", "writing the hook plan: {e}");
			1
		}
	};
	unsafe { libc::_exit(code) }
}
