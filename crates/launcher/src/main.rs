#[cfg(windows)]
mod controls;
#[cfg(windows)]
mod frame_theme;
#[cfg(windows)]
mod inject;
#[cfg(windows)]
mod inspector;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(windows, all(test, not(target_os = "macos"))))]
mod package;
#[cfg(windows)]
mod process;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
fn main() {
	macos::main();
}

#[cfg(windows)]
fn main() -> anyhow::Result<std::process::ExitCode> {
	windows::run()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn main() {
	eprintln!("The BetterDiscord desktop launcher supports macOS and Windows.");
	std::process::exit(1);
}
