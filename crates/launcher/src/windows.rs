//! Windows launcher and out-of-process plugin host for the Phoenix session it starts.
use super::package;
use anyhow::{Context, Result, bail};
use betterdiscord::plugins::PluginHost;
use clap::Parser;
use std::collections::HashSet;
use std::fs::{self, File};
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::time::Duration;
use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible};

#[derive(Parser)]
#[command(name = "BetterDiscord", about = "Run Windows Discord Phoenix with BetterDiscord plugins")]
struct Args {
	/// Download the latest stable Phoenix for this architecture and print its path, without starting it.
	#[arg(long)]
	prepare: bool,
	/// Keep the executable cache, data, plugins and logs in this directory.
	#[arg(long, value_name = "DIRECTORY")]
	profile: Option<PathBuf>,
}

pub fn run() -> Result<ExitCode> {
	let args = Args::parse();
	let (local, profile) = match args.profile {
		Some(p) => {
			let p = std::path::absolute(p)?;
			(p.clone(), p)
		}
		None => (
			PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is missing")?).join("BetterDiscord Phoenix"),
			PathBuf::from(std::env::var_os("APPDATA").context("APPDATA is missing")?).join("BetterDiscord Phoenix"),
		),
	};
	betterdiscord::log::init_with_file(Some(local.join("logs/launcher.log")));
	let arch = match std::env::consts::ARCH {
		"x86_64" => "x64",
		"aarch64" => "arm64",
		a => bail!("unsupported Windows architecture {a}"),
	};
	let cache = local.join("app");
	let exe = if !args.prepare
		&& let Some(exe) = package::cached(&cache, arch)
	{
		exe
	} else {
		package::prepare(&cache, arch)?
	};
	if args.prepare {
		println!("{}", exe.display());
		return Ok(ExitCode::SUCCESS);
	}

	let data = local.join("data");
	let plugins = profile.join("plugins");
	let storage = profile.join("plugin-data");
	for dir in [&data, &plugins, &storage] {
		fs::create_dir_all(dir)?;
	}
	let lock = File::options()
		.write(true)
		.create(true)
		.truncate(false)
		.open(local.join("session.lock"))?;
	lock.try_lock().context("another BD launcher is using this profile")?;
	let mut child = Command::new(&exe)
		.current_dir(exe.parent().context("missing Phoenix directory")?)
		.env("LIBDISCORD_DATA_DIR", &data)
		.spawn()
		.with_context(|| format!("starting {}", exe.display()))?;
	tracing::info!(pid = child.id(), "launched Windows Phoenix");
	let mut host = PluginHost::new(storage);
	let mut started = false;
	let mut previous = HashSet::new();
	let result = loop {
		match child.try_wait() {
			Ok(Some(status)) => break Ok(status),
			Err(e) => break Err(e),
			Ok(None) => (),
		}
		let current = visible_windows(child.id());
		if !current.is_empty() && !started {
			host.load_dir(&plugins);
			host.start_all();
			started = true;
		}
		if host.wants("window") {
			for window in current.difference(&previous) {
				host.emit("window", &format!(r#"{{"id":{window}}}"#));
			}
		}
		previous = current;
		std::thread::sleep(Duration::from_millis(150));
	};
	if started {
		host.stop_all();
	}
	let status = result.context("waiting for Windows Phoenix")?;
	tracing::info!(%status, "Windows Phoenix exited");
	if !status.success() {
		bail!("Phoenix exited with {status}");
	}
	Ok(ExitCode::SUCCESS)
}

fn visible_windows(pid: u32) -> HashSet<usize> {
	struct Scan {
		pid: u32,
		windows: HashSet<usize>,
	}
	unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> i32 {
		// EnumWindows calls this synchronously with the Scan supplied below.
		let scan = unsafe { &mut *(data as *mut Scan) };
		let mut owner = 0;
		unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
		if owner == scan.pid && unsafe { IsWindowVisible(hwnd) } != 0 {
			scan.windows.insert(hwnd as usize);
		}
		1
	}
	let mut scan = Scan {
		pid,
		windows: HashSet::new(),
	};
	unsafe { EnumWindows(Some(visit), (&mut scan as *mut Scan) as LPARAM) };
	scan.windows
}

#[cfg(test)]
mod tests {
	use super::*;
	use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow, WS_OVERLAPPEDWINDOW};

	#[test]
	fn window_events_are_scoped_to_visible_windows_of_the_launched_process() {
		// STATIC is a standard Win32 window class. This exercises the real desktop API without Phoenix or a login.
		let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
		let hwnd = unsafe {
			CreateWindowExW(
				0,
				class.as_ptr(),
				class.as_ptr(),
				WS_OVERLAPPEDWINDOW,
				0,
				0,
				80,
				80,
				std::ptr::null_mut(),
				std::ptr::null_mut(),
				std::ptr::null_mut(),
				std::ptr::null(),
			)
		};
		assert!(!hwnd.is_null());
		let pid = std::process::id();
		assert!(!visible_windows(pid).contains(&(hwnd as usize)));
		unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
		assert!(visible_windows(pid).contains(&(hwnd as usize)));
		assert!(!visible_windows(0).contains(&(hwnd as usize)));
		unsafe { ShowWindow(hwnd, SW_HIDE) };
		assert!(!visible_windows(pid).contains(&(hwnd as usize)));
		unsafe { DestroyWindow(hwnd) };
	}
}
