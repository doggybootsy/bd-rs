use anyhow::{Context, Result};
use patcher::macos::{DYLIB_NAME, PatchOptions};
use patcher::profile::{self, Config};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::Command;

/// launchd label of the agent that re-patches when Discord installs a new Phoenix
const WATCHER: &str = "app.betterdiscord.repatch";

pub fn main() {
	betterdiscord::log::init_with_file(Some(profile::log_dir().join("launcher.log")));
	// `--prepare`: patch only (the watcher, after a Discord update)
	let prepare_only = std::env::args().any(|a| a == "--prepare");
	if let Err(e) = run(prepare_only) {
		tracing::error!(target: "launcher", "{e:#}");
		if prepare_only {
			std::process::exit(1);
		}
		let msg = format!("{e:#}").replace('"', "'");
		let _ = Command::new("osascript")
			.args([
				"-e",
				&format!("display alert \"BetterDiscord failed to start\" message \"{msg}\" as critical"),
			])
			.status();
		std::process::exit(1);
	}
}

fn resources() -> Result<PathBuf> {
	let exe = std::env::current_exe()?.canonicalize()?;
	Ok(exe.parent().and_then(|p| p.parent()).context("bad exe location")?.join("Resources"))
}

fn run(prepare_only: bool) -> Result<()> {
	let res = resources()?;
	let cfg: Config = serde_json::from_slice(&std::fs::read(res.join("bd-config.json")).context("read bd-config.json")?)?;
	if !prepare_only && let Err(e) = install_watcher(&cfg) {
		tracing::warn!(target: "launcher", "no update watcher: {e:#}");
	}
	let source = profile::find_phoenix(&cfg)?;
	tracing::info!(target: "launcher", source = %source.display(), prepare_only, "using Phoenix");
	let opts = PatchOptions {
		source_app: source,
		out_root: profile::clones_dir(),
		dylib: res.join(DYLIB_NAME),
		icon_dir: Some(res.clone()),
		icon_name: profile::ICON_NAME.into(),
		bundle_id: profile::BD_BUNDLE_ID.into(),
		display_name: profile::BD_NAME.into(),
		env: profile::phoenix_env(&cfg),
		debuggable: cfg.debuggable,
		symbols_dir: Some(res.join("symbols")),
		references: cfg.references.clone(),
	};
	// a build not patched yet (the watcher didn't get to it): naming a
	// stripped build's functions can take minutes, so say so
	if !prepare_only
		&& let Ok(build) = patcher::macos::bundle_build(&opts.source_app)
		&& !opts.out_root.join(&build).join(format!("{}.app", opts.display_name)).exists()
	{
		let _ = Command::new("osascript")
			.args([
				"-e",
				&format!(
					"display notification \"Patching Discord {build}; the first launch of a new build can take a few minutes.\" with title \"BetterDiscord\""
				),
			])
			.status();
	}
	// one patch at a time (the watcher and a launch can overlap)
	std::fs::create_dir_all(&opts.out_root)?;
	let lock = std::fs::File::create(opts.out_root.join(".patch.lock"))?;
	if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
		return Err(std::io::Error::last_os_error()).context("lock the clones folder");
	}
	let app = patcher::macos::prepare(&opts)?;
	drop(lock);
	if prepare_only {
		return Ok(());
	}
	let st = Command::new("/usr/bin/open").arg(&app).status()?;
	anyhow::ensure!(st.success(), "open {app:?} failed");
	Ok(())
}

/// A LaunchAgent that runs `BetterDiscord --prepare` whenever a Discord
/// install folder in `phoenix_search` records a new Phoenix, so the patch
/// (and naming a stripped build's functions) is done before the next launch.
/// Rewritten when it changes (e.g. the app moved).
fn install_watcher(cfg: &Config) -> Result<()> {
	let watch: Vec<PathBuf> = cfg
		.phoenix_search
		.iter()
		.map(|d| d.join("install-state/phoenix.toml"))
		.filter(|p| p.is_file())
		.collect();
	let plist_path = profile::home().join(format!("Library/LaunchAgents/{WATCHER}.plist"));
	if watch.is_empty() {
		return Ok(());
	}
	let exe = std::env::current_exe()?.canonicalize()?;
	let mut d = plist::Dictionary::new();
	d.insert("Label".into(), WATCHER.into());
	d.insert(
		"ProgramArguments".into(),
		plist::Value::Array(vec![exe.display().to_string().into(), "--prepare".into()]),
	);
	d.insert(
		"WatchPaths".into(),
		plist::Value::Array(watch.iter().map(|p| p.display().to_string().into()).collect()),
	);
	d.insert("ProcessType".into(), "Background".into());
	d.insert("LowPriorityIO".into(), true.into());
	let mut want = Vec::new();
	plist::Value::Dictionary(d).to_writer_xml(&mut want)?;
	if std::fs::read(&plist_path).ok().as_deref() == Some(want.as_slice()) {
		return Ok(());
	}
	std::fs::create_dir_all(plist_path.parent().context("no LaunchAgents dir")?)?;
	let target = format!("gui/{}", unsafe { libc::getuid() });
	let _ = Command::new("launchctl").args(["bootout", &format!("{target}/{WATCHER}")]).status();
	std::fs::write(&plist_path, &want)?;
	let st = Command::new("launchctl").args(["bootstrap", &target]).arg(&plist_path).status()?;
	anyhow::ensure!(st.success(), "launchctl bootstrap {} failed", plist_path.display());
	tracing::info!(target: "launcher", watching = ?watch, "update watcher installed");
	Ok(())
}
