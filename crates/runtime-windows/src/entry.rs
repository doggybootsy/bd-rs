use crate::{ANCHORS, anchors::Image};
use std::io::Write;
use std::time::Instant;
use windows_sys::Win32::Foundation::{HINSTANCE, TRUE};
use windows_sys::Win32::System::LibraryLoader::{DisableThreadLibraryCalls, GetModuleHandleW};
use windows_sys::Win32::System::SystemServices::DLL_PROCESS_ATTACH;

fn probe() -> std::io::Result<()> {
	let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(std::io::ErrorKind::NotFound)?)
		.join("BetterDiscord Phoenix")
		.join("logs");
	std::fs::create_dir_all(&dir)?;
	let mut log = std::fs::File::create(dir.join("runtime-probe.log"))?;
	let base = unsafe { GetModuleHandleW(std::ptr::null()) } as *const u8;
	writeln!(log, "pid {} image base {base:p}", std::process::id())?;
	let started = Instant::now();
	let Some(image) = (unsafe { Image::from_memory(base) }) else {
		return writeln!(log, "host image is not a readable x64 PE");
	};
	writeln!(log, "{} functions in .pdata", image.functions.len())?;
	for anchor in ANCHORS {
		let found = image.functions_referencing(anchor.as_bytes());
		let list: Vec<String> = found.iter().map(|rva| format!("{:p}", base.wrapping_add(*rva as usize))).collect();
		writeln!(log, "{anchor:?}: {} function(s) {}", found.len(), list.join(" "))?;
	}
	#[cfg(all(target_arch = "x86_64", feature = "phoenix-layout"))]
	match crate::phoenix_layout::install(base, &image) {
		Ok(()) => writeln!(log, "Native layout enabled")?,
		Err(e) => writeln!(log, "Native layout skipped: {e}")?,
	}
	match crate::d3d::install() {
		Ok(()) => writeln!(log, "D3D11 sniffer installed (pass-through); buffers go to d3d-sniff.log")?,
		Err(e) => writeln!(log, "D3D11 sniffer failed: {e}")?,
	}
	writeln!(log, "done in {} ms", started.elapsed().as_millis())
}

#[unsafe(no_mangle)]
extern "system" fn DllMain(module: HINSTANCE, reason: u32, _: *mut core::ffi::c_void) -> i32 {
	if reason == DLL_PROCESS_ATTACH {
		unsafe { DisableThreadLibraryCalls(module) };
		// The loader lock is held here, so the work runs on its own thread.
		std::thread::spawn(|| {
			let _ = probe();
		});
	}
	TRUE
}
