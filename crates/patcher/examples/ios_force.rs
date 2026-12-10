//! `cargo run -p patcher --example ios_force -- <Discord.app> [libbetterdiscord_mobile.dylib]`
//!
//! Makes an iOS app start Phoenix, forces the Phoenix access experiment in
//! its `PhoenixFatClient` framework, and (given the runtime) loads the runtime
//! at launch. Blanks every Sentry DSN so nothing reaches Discord's crash
//! reporting. Re-sign afterwards.
use std::path::Path;

fn main() -> anyhow::Result<()> {
	let app = std::env::args().nth(1).expect("path to Discord.app");
	let app = Path::new(&app);
	let p = patcher::ios::force_phoenix_file(&app.join("Discord"))?;
	println!("launch_client getter at {:#x}", p.address);
	let fw = app.join("Frameworks/PhoenixFatClient.framework/PhoenixFatClient");
	let e = patcher::experiment::patch_file(&fw)?;
	println!("{} evaluator at {:#x}", patcher::experiment::EXPERIMENT, e.address);
	let mut bytes = std::fs::read(&fw)?;
	for p in patcher::ios::force_staff(&mut bytes)? {
		println!("staff predicate at {:#x}", p.address);
	}
	std::fs::write(&fw, bytes)?;
	for (f, n) in patcher::sentry::disable_tree(app)? {
		println!("crash reports off: {n} Sentry DSN(s) in {}", f.strip_prefix(app).unwrap_or(&f).display());
	}
	if let Some(runtime) = std::env::args().nth(2) {
		let name = "libbetterdiscord_mobile.dylib";
		std::fs::create_dir_all(app.join("Frameworks"))?;
		std::fs::copy(&runtime, app.join("Frameworks").join(name))?;
		patcher::macho::insert_load_dylib(&app.join("Discord"), &format!("@executable_path/Frameworks/{name}"))?;
		println!("loads {name}");
	}
	Ok(())
}
