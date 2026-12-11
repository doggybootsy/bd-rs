//! Reaching BetterDiscord on an Android device or emulator.
//!
//! The runtime there listens on the device's own 127.0.0.1 and writes its
//! discovery file into Discord's BetterDiscord folder. Every two seconds this
//! reads that file over adb and, while the process it names is running,
//! forwards a local port to it (`adb forward`) and writes
//! `inspector-android.json` beside the other discovery files with the local
//! port. The file is rewritten each time, so a fresh one means "running"
//! ([`fresh`]); it's removed when the app is gone.
//!
//! adb: `ANDROID_HOME` / `ANDROID_SDK_ROOT`, Android Studio's SDK, or `PATH`.
//! With several devices, `ANDROID_SERIAL` picks one (adb reads it itself).

use devtools_protocol::Discovery;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

/// Discord's package (the patched app keeps it).
const PACKAGE: &str = "com.discord";
/// Within this long of its last write, `inspector-android.json` is live.
const FRESH: Duration = Duration::from_secs(8);

fn adb() -> Option<PathBuf> {
	let sdk = std::env::var_os("ANDROID_HOME")
		.or_else(|| std::env::var_os("ANDROID_SDK_ROOT"))
		.map(PathBuf::from)
		.or_else(|| {
			let home = PathBuf::from(std::env::var_os("HOME")?);
			[home.join("Library/Android/sdk"), home.join("Android/Sdk")]
				.into_iter()
				.find(|p| p.is_dir())
		});
	if let Some(p) = sdk.map(|s| s.join("platform-tools/adb")).filter(|p| p.exists()) {
		return Some(p);
	}
	let found = Command::new("adb").arg("version").output().is_ok_and(|o| o.status.success());
	found.then(|| PathBuf::from("adb"))
}

/// Whether the bridge wrote `path` recently (the app is running).
pub fn fresh(path: &Path) -> bool {
	std::fs::metadata(path)
		.and_then(|m| m.modified())
		.ok()
		.and_then(|t| SystemTime::now().duration_since(t).ok())
		.is_some_and(|age| age < FRESH)
}

/// Start the bridge (a thread), writing `out` (`inspector-android.json`).
pub fn start(out: PathBuf) {
	let _ = std::thread::Builder::new().name("android-bridge".into()).spawn(move || {
		let Some(adb) = adb() else { return };
		// (device port → local port, forwarded)
		let mut fwd: Option<(u16, u16)> = None;
		loop {
			let up = step(&adb, &out, &mut fwd);
			if !up {
				let _ = std::fs::remove_file(&out);
				if let Some((_, local)) = fwd.take() {
					let _ = Command::new(&adb).args(["forward", "--remove", &format!("tcp:{local}")]).output();
				}
			}
			std::thread::sleep(Duration::from_secs(2));
		}
	});
}

/// One look: true while the app's server is up and forwarded.
fn step(adb: &Path, out: &Path, fwd: &mut Option<(u16, u16)>) -> bool {
	let disc = format!("/sdcard/Android/data/{PACKAGE}/files/BetterDiscord/inspector.json");
	let Ok(o) = Command::new(adb)
		.args(["shell", &format!("cat {disc} 2>/dev/null; echo; echo @@; pidof {PACKAGE}")])
		.output()
	else {
		return false;
	};
	if !o.status.success() {
		return false;
	}
	let text = String::from_utf8_lossy(&o.stdout);
	let Some((json, pids)) = text.split_once("@@") else { return false };
	let Ok(d) = serde_json::from_str::<Discovery>(json.trim()) else {
		return false;
	};
	// (the file outlives the app: only a running process's counts)
	if !pids.split_whitespace().any(|p| p == d.pid.to_string()) {
		return false;
	}
	let local = match *fwd {
		Some((remote, local)) if remote == d.port => local,
		_ => {
			if let Some((_, old)) = fwd.take() {
				let _ = Command::new(adb).args(["forward", "--remove", &format!("tcp:{old}")]).output();
			}
			let Ok(o) = Command::new(adb).args(["forward", "tcp:0", &format!("tcp:{}", d.port)]).output() else {
				return false;
			};
			let Ok(local) = String::from_utf8_lossy(&o.stdout).trim().parse::<u16>() else {
				return false;
			};
			*fwd = Some((d.port, local));
			local
		}
	};
	let here = Discovery { port: local, ..d };
	let Ok(body) = serde_json::to_vec_pretty(&here) else { return false };
	// (written whole, then renamed: a reader never sees half of it)
	let tmp = out.with_extension("json.tmp");
	{
		use std::io::Write;
		#[cfg(unix)]
		use std::os::unix::fs::OpenOptionsExt;
		let mut opts = std::fs::OpenOptions::new();
		opts.write(true).create(true).truncate(true);
		#[cfg(unix)]
		opts.mode(0o600);
		if opts.open(&tmp).and_then(|mut f| f.write_all(&body)).is_err() {
			return false;
		}
	}
	std::fs::rename(&tmp, out).is_ok()
}
