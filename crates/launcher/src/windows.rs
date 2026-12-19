//! Run the out-of-process plugin host for an existing or managed Windows Phoenix session.
use super::package;
use super::process::{Session, visible_windows};
use anyhow::{Context, Result, bail};
use betterdiscord::plugins::PluginHost;
use clap::Parser;
use std::collections::HashSet;
use std::fs::{self, File};
use std::os::windows::io::OwnedHandle;
use std::path::Path;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::sync::{Arc, Mutex};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
#[derive(Parser)]
#[command(name = "BetterDiscord", about = "Run Windows Discord Phoenix with BetterDiscord plugins")]
struct Args {
	/// Download the latest stable Phoenix for this architecture and print its path, without starting it.
	#[arg(long)]
	prepare: bool,
	/// Start the cached copy with a separate data directory. Phoenix registers discord:// in this Windows account.
	#[arg(long, conflicts_with = "prepare")]
	launch: bool,
	/// Start the installed Phoenix directly (bypassing the Discord.exe stub, which can fall back to Electron).
	#[arg(long, conflicts_with_all = ["prepare", "launch", "pid"])]
	start: bool,
	/// Use the visible windows of this already running Phoenix process.
	#[arg(long, conflicts_with_all = ["prepare", "launch"])]
	pid: Option<u32>,
	/// Allow the local BD inspector to view native windows and manage this session's plugins.
	#[arg(long, conflicts_with = "prepare")]
	inspector: bool,
	/// Keep the executable cache, data, plugins and logs in this directory.
	#[arg(long, value_name = "DIRECTORY")]
	profile: Option<PathBuf>,
	/// Show the CSS frame on the active installed Phoenix window until Ctrl+C or Phoenix exits.
	#[arg(long, value_name = "CSS_FILE", conflicts_with_all = ["launch", "prepare", "profile", "inspector"])]
	frame_theme: Option<PathBuf>,
	/// Identify the Phoenix accessibility control under the pointer and its ancestors.
	#[arg(long, conflicts_with_all = ["launch", "prepare", "profile", "inspector", "frame_theme"])]
	pick_control: bool,
	/// Report structural control geometry and known theme IDs without reading labels.
	#[arg(long, requires = "pid", conflicts_with_all = ["launch", "start", "prepare", "profile", "inspector", "frame_theme", "pick_control", "runtime", "probe"])]
	layout_controls: bool,
	/// Load the BD runtime (themes restyle Phoenix's channel rows) into Phoenix once its window is up.
	#[arg(long, conflicts_with_all = ["prepare", "frame_theme", "pick_control", "probe"])]
	runtime: bool,
	/// Load the read-only BD runtime probe into the running Phoenix. It logs resolved function anchors and changes nothing.
	#[arg(long, conflicts_with_all = ["launch", "prepare", "profile", "inspector", "frame_theme", "pick_control"])]
	probe: bool,
}

pub fn run() -> Result<ExitCode> {
	let args = Args::parse();
	if args.layout_controls {
		super::controls::layout_controls(args.pid.context("--layout-controls requires --pid")?)?;
		return Ok(ExitCode::SUCCESS);
	}
	if args.pick_control {
		super::controls::pick(args.pid)?;
		return Ok(ExitCode::SUCCESS);
	}
	if args.probe {
		super::inject::probe(args.pid)?;
		return Ok(ExitCode::SUCCESS);
	}
	if let Some(path) = args.frame_theme {
		super::frame_theme::run(&path, args.pid)?;
		return Ok(ExitCode::SUCCESS);
	}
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
	if args.prepare {
		println!("{}", package::prepare(&cache, arch)?.display());
		return Ok(ExitCode::SUCCESS);
	}
	let plugins = profile.join("plugins");
	let themes = profile.join("themes");
	let storage = profile.join("plugin-data");
	for dir in [&local, &plugins, &storage, &themes] {
		fs::create_dir_all(dir)?;
	}
	let lock = File::options()
		.write(true)
		.create(true)
		.truncate(false)
		.open(local.join("session.lock"))?;
	lock.try_lock().context("another BD launcher is using this profile")?;
	let damage_overridden = std::env::var_os("DISCORD_GPUI_DAMAGE").is_some();
	let session = if args.launch {
		let exe = match package::cached(&cache, arch) {
			Some(exe) => exe,
			None => package::prepare(&cache, arch)?,
		};
		check_protocol_owner(&exe)?;
		let data = local.join("data");
		fs::create_dir_all(&data)?;
		let child = phoenix_command(&exe, args.runtime, &themes, damage_overridden)
			.current_dir(exe.parent().context("missing Phoenix directory")?)
			.env("LIBDISCORD_DATA_DIR", &data)
			.env("BD_THEMES_DIR", &themes)
			.spawn()
			.with_context(|| format!("starting {}", exe.display()))?;
		Session {
			image: exe,
			pid: child.id(),
			handle: OwnedHandle::from(child),
		}
	} else if args.start {
		let exe = installed_phoenix()?;
		let active_themes = std::env::var_os("BD_THEMES_DIR").map(PathBuf::from).unwrap_or(themes);
		let child = phoenix_command(&exe, args.runtime, &active_themes, damage_overridden)
			.current_dir(exe.parent().context("missing Phoenix directory")?)
			.env("BD_THEMES_DIR", active_themes)
			.spawn()
			.with_context(|| format!("starting {}", exe.display()))?;
		Session {
			image: exe,
			pid: child.id(),
			handle: OwnedHandle::from(child),
		}
	} else {
		Session::running(args.pid)?
	};
	tracing::info!(pid = session.pid, "observing Windows Phoenix");
	let host = Arc::new(Mutex::new(PluginHost::new(storage)));
	let mut started = false;
	let mut previous = HashSet::new();
	let result = loop {
		match session.wait(150) {
			Ok(Some(code)) => break Ok(code),
			Err(e) => break Err(e),
			Ok(None) => (),
		}
		let current = match visible_windows(session.pid) {
			Ok(windows) => windows,
			Err(e) => break Err(e),
		};
		if !current.is_empty() && !started {
			if args.runtime
				&& let Err(e) = super::inject::autoload(session.pid)
			{
				tracing::warn!("loading the BD runtime failed: {e:#}");
			}
			{
				let mut h = host.lock().unwrap();
				h.load_dir(&plugins);
				h.start_all();
			}
			if args.inspector
				&& let Err(e) = super::inspector::start(&profile, plugins.clone(), host.clone(), session.pid, session.image.clone())
			{
				tracing::warn!("inspector startup failed: {e}");
			}
			started = true;
		}
		let mut h = host.lock().unwrap();
		if h.wants("window") {
			for window in current.difference(&previous) {
				h.emit("window", &format!(r#"{{"id":{window}}}"#));
			}
		}
		previous = current;
	};
	if started {
		host.lock().unwrap().stop_all();
	}
	let status = result.context("waiting for Windows Phoenix")?;
	tracing::info!(%status, "Windows Phoenix exited");
	if status != 0 || !started {
		bail!("Phoenix exited with code {status}; client window observed: {started}");
	}
	Ok(ExitCode::SUCCESS)
}

fn phoenix_command(exe: &Path, runtime: bool, themes: &Path, damage_overridden: bool) -> Command {
	let mut command = Command::new(exe);
	if runtime && !damage_overridden && fs::read_dir(themes).into_iter().flatten().flatten()
		.filter(|entry| entry.file_name().to_string_lossy().ends_with(".theme.css"))
		.any(|entry| fs::read_to_string(entry.path()).is_ok_and(|css| css.contains("#message-card")))
	{
		tracing::info!("requesting full GPUI frames for message cards");
		command.env("DISCORD_GPUI_DAMAGE", "0");
	}
	command
}

/// The newest `%LOCALAPPDATA%\\Discord\\phoenix-*\\Discord.exe`. Clears the crash counter first: after a few killed
/// runs the Discord.exe stub falls back to the Electron client.
fn installed_phoenix() -> Result<PathBuf> {
	let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is missing")?).join("Discord");
	let mut builds: Vec<PathBuf> = fs::read_dir(&root)
		.with_context(|| format!("reading {}", root.display()))?
		.filter_map(|e| e.ok())
		.map(|e| e.path())
		.filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("phoenix-")))
		.map(|p| p.join(package::EXE))
		.filter(|exe| package::is_phoenix_exe(exe))
		.collect();
	builds.sort_by_key(|p| p.parent().and_then(|d| d.metadata().ok()).and_then(|m| m.modified().ok()));
	let exe = builds.pop().with_context(|| format!("no Phoenix build under {}", root.display()))?;
	let _ = fs::remove_file(root.join("phoenix").join("boot-state"));
	Ok(exe)
}

/// Phoenix registers its own URL handler on Windows startup. Preserve a pre-existing handler.
fn check_protocol_owner(exe: &Path) -> Result<()> {
	use windows_sys::Win32::System::Registry::{KEY_READ, RegCloseKey, RegOpenKeyExW};
	let scheme: Vec<u16> = r"Software\Classes\discord".encode_utf16().chain(Some(0)).collect();
	let command: Vec<u16> = r"shell\open\command".encode_utf16().chain(Some(0)).collect();
	let want = format!(r#""{}" --url -- "%1""#, exe.display());
	// Phoenix writes HKCU directly. Check that hive explicitly, including when the merged view omits it.
	for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
		let mut key = std::ptr::null_mut();
		match unsafe { RegOpenKeyExW(root, scheme.as_ptr(), 0, KEY_READ, &mut key) } {
			ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => continue,
			ERROR_SUCCESS => (),
			code => return Err(std::io::Error::from_raw_os_error(code as i32)).context("checking the discord:// association"),
		}
		let mut buf = vec![0u16; 32768];
		let mut bytes = (buf.len() * 2) as u32;
		let result = unsafe {
			RegGetValueW(
				key,
				command.as_ptr(),
				std::ptr::null(),
				RRF_RT_REG_SZ,
				std::ptr::null_mut(),
				buf.as_mut_ptr().cast(),
				&mut bytes,
			)
		};
		unsafe { RegCloseKey(key) };
		if result == ERROR_SUCCESS && String::from_utf16_lossy(&buf[..(bytes as usize / 2).saturating_sub(1)]).eq_ignore_ascii_case(&want) {
			return Ok(());
		}
		bail!(
			"This account already has a discord:// registration. Open Phoenix normally and run BetterDiscord without --launch, or launch the cached copy in a separate Windows test account."
		);
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn only_runtime_card_launches_request_full_frames() {
		let themes = tempfile::tempdir().unwrap();
		let full_frames = |runtime, overridden| {
			let command = phoenix_command(Path::new("Discord.exe"), runtime, themes.path(), overridden);
			let enabled = command.get_envs().any(|(key, value)| key == "DISCORD_GPUI_DAMAGE" && value == Some(std::ffi::OsStr::new("0")));
			enabled
		};
		fs::write(themes.path().join("ignored.css"), "#message-card {}").unwrap();
		fs::write(themes.path().join("base.theme.css"), "#chat-panel {}").unwrap();
		assert!(!full_frames(true, false));
		fs::write(themes.path().join("cards.theme.css"), "#message-card {background-color: black}").unwrap();
		assert!(full_frames(true, false));
		assert!(!full_frames(false, false));
		assert!(!full_frames(true, true));
	}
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
		assert!(!visible_windows(pid).unwrap().contains(&(hwnd as usize)));
		unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
		assert!(visible_windows(pid).unwrap().contains(&(hwnd as usize)));
		assert!(!visible_windows(0).unwrap().contains(&(hwnd as usize)));
		unsafe { ShowWindow(hwnd, SW_HIDE) };
		assert!(!visible_windows(pid).unwrap().contains(&(hwnd as usize)));
		unsafe { DestroyWindow(hwnd) };
	}
}
