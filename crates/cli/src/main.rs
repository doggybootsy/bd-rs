//! `bd` — BetterDiscord developer CLI.
//!
//! ```text
//! cargo run -p cli -- app                 # build dist/BetterDiscord.app
//! cargo run -p cli -- run --build 2208    # patch phoenix-builds/2208.app and run it in this terminal
//! cargo run -p cli -- patch               # patch newest Phoenix, print path
//! cargo run -p cli -- plugins             # build + install WASM plugins
//! cargo run -p cli -- inspect             # open the inspector (desktop's or the iOS Simulator's)
//! ```

mod android;
mod download;
mod mcp;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use patcher::macos::{DYLIB_NAME, PatchOptions};
use patcher::profile::{self, Config};
use patcher::{macho_file, symbols};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Parser)]
#[command(name = "bd", about = "BetterDiscord developer CLI")]
struct Cli {
	/// Build the runtime in debug mode instead of release
	#[arg(long, global = true)]
	debug: bool,
	#[command(subcommand)]
	cmd: Cmd,
}

#[derive(clap::Args, Clone)]
struct Target {
	/// Phoenix .app to patch (default: newest in ./phoenix-builds)
	#[arg(long)]
	phoenix: Option<PathBuf>,
	/// Shortcut for --phoenix phoenix-builds/<BUILD>.app
	#[arg(long, conflicts_with = "phoenix")]
	build: Option<String>,
}

#[derive(Subcommand)]
enum Cmd {
	/// Build dist/BetterDiscord.app (thin wrapper that patches + launches Phoenix)
	App,
	/// Patch Phoenix into the BetterDiscord clone and print its path
	Patch(Target),
	/// Patch and run Phoenix attached to this terminal
	Run(Target),
	/// Build the WASM plugins in ./plugins and install them into the plugins dir
	Plugins,
	/// Build and open the inspector (connects to the running BetterDiscord:
	/// desktop, or Phoenix in the iOS Simulator)
	Inspect,
	/// MCP server (stdio) driving the running BetterDiscord: screenshots,
	/// the GPUI tree, styles, addons, and (with --allow-input) pointer and
	/// keyboard input made for its window, not the Mac's. Launch BD with
	/// `BD_BACKGROUND=ghost` to keep it on a display of its own.
	Mcp {
		/// Offer the input tools (click, type, …): they act on a real account
		#[arg(long)]
		allow_input: bool,
		/// Let Return and newlines through (they send what's typed)
		#[arg(long, requires = "allow_input")]
		allow_send: bool,
	},
	/// Download the latest Phoenix from Discord's update server into
	/// phoenix-builds/<build>.app ("Discord Development" or "Discord Phoenix")
	Download {
		/// Update channel
		#[arg(long, default_value = "development")]
		channel: String,
		/// A specific host version (e.g. 2.0.1) instead of the latest
		#[arg(long)]
		version: Option<String>,
		/// Replace the build if it's already there
		#[arg(long)]
		force: bool,
	},
	/// Download Discord for Android (split APKs) from the Vendetta tracker
	/// into phoenix-builds/android-<version code>/
	DownloadAndroid {
		/// Channel: stable, beta or alpha
		#[arg(long, default_value = "stable")]
		channel: String,
		/// A specific version (359208 or 359.208) instead of the latest
		#[arg(long)]
		version: Option<String>,
		/// Splits to fetch (comma-separated)
		#[arg(long, value_delimiter = ',', default_values_t = android::DEFAULT_SPLITS.map(String::from))]
		splits: Vec<String>,
		/// Replace the build if it's already there
		#[arg(long)]
		force: bool,
	},
	/// Patch Discord for Android with BD into dist/android-<…>/: build the
	/// runtime with the NDK, load it from Discord's first library, point
	/// Sentry nowhere, align and sign every split (.dev/android.keystore, made
	/// on first use; the same key keeps the app's login across builds)
	AndroidPatch {
		/// The download folder (default: the newest phoenix-builds/android-*)
		src: Option<PathBuf>,
		/// Then install it on the connected device or emulator
		#[arg(long)]
		install: bool,
	},
	/// Format with tabs (rustfmt.toml): `cargo fmt` for both workspaces and
	/// every `.svelte` (scripts through rustfmt, markup/style re-indented).
	/// With paths, only those `.rs`/`.svelte` files.
	Fmt {
		/// Report files that would change; exit 1 if any
		#[arg(long)]
		check: bool,
		paths: Vec<PathBuf>,
	},
	/// `cargo build` with rustc errors in compiled `.svelte` code reported at
	/// their `.svelte` file:line:col (extra args go to cargo, e.g. `-p inspector`)
	Build {
		#[arg(trailing_var_arg = true, allow_hyphen_values = true)]
		args: Vec<String>,
	},
	/// Write rust-analyzer's view of a `.svelte` file (for the VS Code
	/// extension's IntelliSense); with `--stdin`, from the editor's unsaved
	/// text. Prints {shadow, map, code} as JSON.
	IdeGen {
		file: PathBuf,
		#[arg(long)]
		stdin: bool,
		/// Only print (the editor updates the shadow document itself)
		#[arg(long)]
		no_write: bool,
	},
	/// `cargo check --message-format=json` with spans in compiled `.svelte`
	/// code moved to the `.svelte` file (for rust-analyzer's
	/// `check.overrideCommand`, so errors show in `.svelte` files)
	Check {
		#[arg(trailing_var_arg = true, allow_hyphen_values = true)]
		args: Vec<String>,
	},
	/// Find which functions reference a string in a Phoenix binary (anchor work)
	Xref {
		/// Phoenix build in ./phoenix-builds (e.g. 2233), or a path to an .app / binary
		build: String,
		/// Literal strings to look up
		#[arg(required = true)]
		strings: Vec<String>,
		/// Bytes before each literal that still count as a reference (fmt templates)
		#[arg(long, default_value_t = 16)]
		slack: u64,
	},
	/// Name a stripped Phoenix build's functions by matching its code against
	/// a build that has names; writes phoenix-symbols/<build>.symbols, which
	/// `bd patch`/`bd run` put into the clone
	Symbols {
		/// Phoenix build in ./phoenix-builds (e.g. 2498), or a path to an .app / binary
		build: String,
		/// Build with names to match against (default: the newest one in ./phoenix-builds)
		#[arg(long)]
		from: Option<String>,
		/// Output file
		#[arg(long)]
		out: Option<PathBuf>,
		/// Instead: list the build's names (its own, or the generated ones)
		/// whose demangled form contains this text, with their offsets
		#[arg(long)]
		find: Option<String>,
	},
}

fn repo() -> PathBuf {
	Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// A Phoenix build number in ./phoenix-builds, an .app, or an executable → the executable.
fn phoenix_exe(build: &str) -> Result<PathBuf> {
	let p = PathBuf::from(build);
	if p.is_file() {
		return Ok(p);
	}
	let app = if p.exists() {
		p
	} else {
		repo().join("phoenix-builds").join(format!("{build}.app"))
	};
	let exe = patcher::macos::read_plist(&app.join("Contents/Info.plist"))?
		.get("CFBundleExecutable")
		.and_then(|v| v.as_string())
		.context("no exe")?
		.to_owned();
	Ok(app.join("Contents/MacOS").join(exe))
}

/// The .app an executable is in.
fn app_of(exe: &Path) -> Option<PathBuf> {
	exe.ancestors().find(|a| a.extension().is_some_and(|e| e == "app")).map(Path::to_path_buf)
}

/// Where `bd symbols` writes, and `bd patch` looks for, a build's names.
fn symbols_path(build: &str) -> PathBuf {
	repo().join("phoenix-symbols").join(format!("{build}.symbols"))
}

/// The newest build in ./phoenix-builds, other than `target`, whose binary has names.
fn default_reference(target: &Path) -> Result<PathBuf> {
	let mut builds: Vec<(u64, PathBuf)> = std::fs::read_dir(repo().join("phoenix-builds"))?
		.flatten()
		.map(|e| e.path())
		.filter(|p| p.extension().is_some_and(|e| e == "app"))
		.filter_map(|app| Some((patcher::macos::bundle_build(&app).ok()?.parse().ok()?, app)))
		.collect();
	builds.sort();
	for (_, app) in builds.into_iter().rev() {
		let Ok(exe) = phoenix_exe(&app.display().to_string()) else { continue };
		if exe.canonicalize().ok() == target.canonicalize().ok() {
			continue;
		}
		let named = macho_file::MachO::open(&exe)
			.ok()
			.and_then(|m| {
				m.exports_trie_bytes()
					.map(|t| betterdiscord::apple::symbols::find_orphan_root(t).is_some())
			})
			.unwrap_or(false);
		if named {
			return Ok(exe);
		}
	}
	bail!("no build with names in ./phoenix-builds; pass --from")
}

/// The BetterDiscord to inspect: desktop's or the iOS Simulator's (its
/// discovery file next to desktop's), whichever is running; the one
/// started last if both are. None: the inspector's own default.
fn inspect_target() -> Option<PathBuf> {
	let desktop = devtools_protocol::default_discovery_path()?;
	let ios = desktop.with_file_name("inspector-ios.json");
	let mut live: Vec<(std::time::SystemTime, PathBuf)> = [desktop, ios]
		.into_iter()
		.filter_map(|p| {
			let d: devtools_protocol::Discovery = serde_json::from_slice(&std::fs::read(&p).ok()?).ok()?;
			// (the Simulator's apps are processes on this Mac)
			let alive = Command::new("/bin/kill")
				.args(["-0", &d.pid.to_string()])
				.stderr(std::process::Stdio::null())
				.status()
				.is_ok_and(|s| s.success());
			alive.then(|| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p))).flatten()
		})
		.collect();
	live.sort();
	live.pop().map(|(_, p)| p)
}

fn dev_config() -> Config {
	Config {
		// the Canary Discord keeps up to date; a new build is patched (and
		// named from the last one) at the next launch
		phoenix_search: vec![profile::canary_dir()],
		references: vec![repo().join("phoenix-builds")],
		keychain_shim: Some(repo().join(".dev/keychain.json")),
		debuggable: true,
		// dev builds expose the inspector server (127.0.0.1 + token)
		env: [("BD_INSPECTOR".to_string(), "1".to_string())].into(),
	}
}

fn sh(cmd: &mut Command) -> Result<()> {
	let st = cmd.status().with_context(|| format!("spawn {cmd:?}"))?;
	if !st.success() {
		bail!("{cmd:?} failed ({st})");
	}
	Ok(())
}

fn profile_dir(debug: bool) -> &'static str {
	if debug { "debug" } else { "release" }
}

fn cargo_build(debug: bool, pkgs: &[&str]) -> Result<()> {
	let mut c = Command::new(std::env::var("CARGO").unwrap_or("cargo".into()));
	c.current_dir(repo()).arg("build");
	if !debug {
		c.arg("--release");
	}
	for p in pkgs {
		c.args(["-p", p]);
	}
	sh(&mut c)
}

/// Compile assets/BetterDiscord.icon -> target/bd-icon/{Assets.car,BetterDiscord.icns}
fn compile_icon() -> Result<PathBuf> {
	compile_named_icon("BetterDiscord", profile::ICON_NAME, "bd-icon")
}

/// Compile assets/<name>.icon -> target/<out>/{Assets.car,<icon_name>.icns}, cached by mtime.
fn compile_named_icon(name: &str, icon_name: &str, out: &str) -> Result<PathBuf> {
	let out = repo().join("target").join(out);
	std::fs::create_dir_all(&out)?;
	let src = repo().join(format!("assets/{name}.icon"));
	let car = out.join("Assets.car");
	let newest_src = std::fs::read_dir(src.join("Assets"))?
		.flatten()
		.filter_map(|e| e.metadata().ok()?.modified().ok())
		.chain(std::fs::metadata(src.join("icon.json")).and_then(|m| m.modified()).ok())
		.max();
	let built = std::fs::metadata(&car).and_then(|m| m.modified()).ok();
	if built.is_some() && built >= newest_src {
		return Ok(out);
	}
	sh(Command::new("xcrun")
		.arg("actool")
		.arg(&src)
		.arg("--compile")
		.arg(&out)
		.args(["--app-icon", icon_name, "--platform", "macosx", "--target-device", "mac"])
		.args(["--minimum-deployment-target", "13.0", "--output-format", "human-readable-text"])
		.arg("--output-partial-info-plist")
		.arg(out.join("partial.plist"))
		.stdout(std::process::Stdio::null()))?;
	Ok(out)
}

/// dist/BetterDiscord Inspector.app: a real bundle so macOS renders the icon's
/// light/dark/tinted/clear appearances from Assets.car.
fn build_inspector_app(debug: bool) -> Result<PathBuf> {
	cargo_build(debug, &["inspector"])?;
	let icon = compile_named_icon("BetterDiscordInspector", "BetterDiscordInspector", "bd-inspector-icon")?;
	let app = repo().join("dist/BetterDiscord Inspector.app");
	if app.exists() {
		std::fs::remove_dir_all(&app)?;
	}
	let (macos, res) = (app.join("Contents/MacOS"), app.join("Contents/Resources"));
	std::fs::create_dir_all(&macos)?;
	std::fs::create_dir_all(&res)?;
	std::fs::copy(
		repo().join("target").join(profile_dir(debug)).join("bd-inspector"),
		macos.join("bd-inspector"),
	)?;
	std::fs::copy(icon.join("Assets.car"), res.join("Assets.car"))?;
	std::fs::copy(icon.join("BetterDiscordInspector.icns"), res.join("BetterDiscordInspector.icns"))?;
	let mut info = plist::Dictionary::new();
	for (k, v) in [
		("CFBundleExecutable", "bd-inspector"),
		("CFBundleIdentifier", "app.betterdiscord.inspector"),
		("CFBundleName", "BetterDiscord Inspector"),
		("CFBundleDisplayName", "BetterDiscord Inspector"),
		("CFBundlePackageType", "APPL"),
		("CFBundleShortVersionString", betterdiscord::VERSION),
		("CFBundleVersion", betterdiscord::VERSION),
		("CFBundleIconFile", "BetterDiscordInspector"),
		("CFBundleIconName", "BetterDiscordInspector"),
		("LSApplicationCategoryType", "public.app-category.developer-tools"),
		("LSMinimumSystemVersion", "13.0"),
	] {
		info.insert(k.into(), v.into());
	}
	info.insert("NSHighResolutionCapable".into(), true.into());
	// it polls BetterDiscord (reconnects after a restart, sends the
	// stylesheet): App Nap would stall that while it's in the background
	info.insert("NSAppSleepDisabled".into(), true.into());
	plist::Value::Dictionary(info).to_file_xml(app.join("Contents/Info.plist"))?;
	sh(Command::new("codesign").args(["--force", "--sign", "-", "--timestamp=none"]).arg(&app))?;
	Ok(app)
}

fn resolve_target(t: &Target, cfg: &Config) -> Result<PathBuf> {
	if let Some(p) = &t.phoenix {
		return Ok(p.clone());
	}
	if let Some(b) = &t.build {
		return Ok(repo().join("phoenix-builds").join(format!("{b}.app")));
	}
	profile::find_phoenix(cfg)
}

fn patch(t: &Target, debug: bool) -> Result<(PathBuf, Config)> {
	cargo_build(debug, &["runtime-macos"])?;
	let icon = compile_icon()?;
	let cfg = dev_config();
	let opts = PatchOptions {
		source_app: resolve_target(t, &cfg)?,
		out_root: profile::clones_dir(),
		dylib: repo().join("target").join(profile_dir(debug)).join(DYLIB_NAME),
		icon_dir: Some(icon),
		icon_name: profile::ICON_NAME.into(),
		bundle_id: profile::BD_BUNDLE_ID.into(),
		display_name: profile::BD_NAME.into(),
		env: profile::phoenix_env(&cfg),
		debuggable: cfg.debuggable,
		symbols_dir: Some(repo().join("phoenix-symbols")),
		references: cfg.references.clone(),
	};
	Ok((patcher::macos::prepare(&opts)?, cfg))
}

fn build_app(debug: bool) -> Result<PathBuf> {
	cargo_build(debug, &["runtime-macos", "launcher"])?;
	let icon = compile_icon()?;
	let bin = repo().join("target").join(profile_dir(debug));
	let app = repo().join("dist/BetterDiscord.app");
	if app.exists() {
		std::fs::remove_dir_all(&app)?;
	}
	let (macos, res) = (app.join("Contents/MacOS"), app.join("Contents/Resources"));
	std::fs::create_dir_all(&macos)?;
	std::fs::create_dir_all(&res)?;
	std::fs::copy(bin.join("BetterDiscord"), macos.join("BetterDiscord"))?;
	std::fs::copy(bin.join(DYLIB_NAME), res.join(DYLIB_NAME))?;
	std::fs::copy(icon.join("Assets.car"), res.join("Assets.car"))?;
	let icns = format!("{}.icns", profile::ICON_NAME);
	std::fs::copy(icon.join(&icns), res.join(&icns))?;
	std::fs::write(res.join("bd-config.json"), serde_json::to_vec_pretty(&dev_config())?)?;
	// names for stripped builds (`bd symbols`), picked by build when patching
	if let Ok(rd) = std::fs::read_dir(repo().join("phoenix-symbols")) {
		std::fs::create_dir_all(res.join("symbols"))?;
		for p in rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "symbols")) {
			std::fs::copy(&p, res.join("symbols").join(p.file_name().unwrap()))?;
		}
	}

	let mut info = plist::Dictionary::new();
	for (k, v) in [
		("CFBundleExecutable", "BetterDiscord"),
		("CFBundleIdentifier", profile::BD_LAUNCHER_BUNDLE_ID),
		("CFBundleName", profile::BD_NAME),
		("CFBundleDisplayName", profile::BD_NAME),
		("CFBundlePackageType", "APPL"),
		("CFBundleShortVersionString", betterdiscord::VERSION),
		("CFBundleVersion", betterdiscord::VERSION),
		("CFBundleIconFile", profile::ICON_NAME),
		("CFBundleIconName", profile::ICON_NAME),
		("LSMinimumSystemVersion", "13.0"),
	] {
		info.insert(k.into(), v.into());
	}
	info.insert("NSHighResolutionCapable".into(), true.into());
	info.insert("LSUIElement".into(), true.into()); // the patched clone owns the Dock icon
	plist::Value::Dictionary(info).to_file_xml(app.join("Contents/Info.plist"))?;
	sh(Command::new("codesign").args(["--force", "--sign", "-", "--timestamp=none"]).arg(&app))?;
	Ok(app)
}

/// The latest Phoenix of `channel` from Discord's update server, into
/// phoenix-builds/<build>.app (see `download`).
fn download_phoenix(channel: &str, version: Option<&str>, force: bool) -> Result<PathBuf> {
	download::download(&repo().join("phoenix-builds"), channel, version, force)
}

fn main() -> Result<()> {
	betterdiscord::log::init();
	let cli = Cli::parse();

	match &cli.cmd {
		Cmd::Fmt { check, paths } => {
			if !format_repo(*check, paths)? {
				std::process::exit(1);
			}
		}
		Cmd::IdeGen { file, stdin, no_write } => ide_gen(file, *stdin, !*no_write)?,
		Cmd::Check { args } => {
			let ok = svelte_check_json(args)?;
			if !ok {
				std::process::exit(1);
			}
		}
		Cmd::Build { args } => {
			let ok = svelte_build(args)?;
			if !ok {
				std::process::exit(1);
			}
		}
		Cmd::App => {
			let app = build_app(cli.debug)?;
			println!("{}", app.display());
		}
		Cmd::Download { channel, version, force } => {
			let app = download_phoenix(channel, version.as_deref(), *force)?;
			println!("{}", app.display());
		}
		Cmd::DownloadAndroid {
			channel,
			version,
			splits,
			force,
		} => {
			let dir = android::download(&repo().join("phoenix-builds"), channel, version.as_deref(), splits, *force)?;
			println!("{}", dir.display());
		}
		Cmd::AndroidPatch { src, install } => {
			let out = android::patch(&repo(), src.as_deref(), cli.debug, *install)?;
			println!("{}", out.display());
		}
		Cmd::Mcp { allow_input, allow_send } => mcp::run(mcp::Options {
			allow_input: *allow_input,
			allow_send: *allow_send,
		})?,
		Cmd::Inspect => {
			let app = build_inspector_app(cli.debug)?;
			let target = inspect_target();
			let mut open = Command::new("/usr/bin/open");
			open.arg(&app);
			if let Some(t) = &target {
				// (a new instance: one already open stays on what it inspects)
				open.arg("-n").arg("--args").arg(t);
				println!("inspecting {}", t.display());
			} else {
				println!(
					"no BetterDiscord running to inspect (desktop, or the iOS Simulator app with a BD that has the inspector): the inspector will connect when one starts"
				);
			}
			sh(&mut open)?;
			println!("{}", app.display());
		}
		Cmd::Symbols {
			build,
			find: Some(text),
			out,
			..
		} => {
			let target = phoenix_exe(build)?;
			let m = macho_file::MachO::open(&target)?;
			let own = m
				.exports_trie_bytes()
				.filter(|t| betterdiscord::apple::symbols::find_orphan_root(t).is_some())
				.map(<[u8]>::to_vec);
			let trie = match own {
				Some(t) => t,
				None => {
					let p = match out {
						Some(o) => o.clone(),
						None => symbols_path(&patcher::macos::bundle_build(&app_of(&target).context("pass --out")?)?),
					};
					std::fs::read(&p).with_context(|| format!("{} (run `bd symbols {build}` first)", p.display()))?
				}
			};
			let t = betterdiscord::apple::symbols::SymbolTable::from_trie(&trie, |_| true, |d| d.contains(text.as_str()))
				.map_err(|e| anyhow::anyhow!(e))?;
			let mut all: Vec<(usize, &str)> = t.iter().flat_map(|(n, offs)| offs.iter().map(move |&o| (o, n))).collect();
			all.sort();
			for (o, n) in all {
				println!("{:#x} {n}", m.text_vm + o as u64);
			}
		}
		Cmd::Symbols { build, from, out, .. } => {
			let target = phoenix_exe(build)?;
			let reference = match from {
				Some(f) => phoenix_exe(f)?,
				None => default_reference(&target)?,
			};
			let out = match out {
				Some(o) => o.clone(),
				None => symbols_path(&patcher::macos::bundle_build(
					&app_of(&target).context("target isn't inside an .app; pass --out")?,
				)?),
			};
			eprintln!("reference: {}\ntarget:    {}", reference.display(), target.display());
			// a stripped reference uses the names made for it earlier
			let names = symbols_path(&patcher::macos::bundle_build(
				&app_of(&reference).context("reference isn't inside an .app")?,
			)?);
			let named = macho_file::MachO::open(&reference)?
				.exports_trie_bytes()
				.is_some_and(|t| betterdiscord::apple::symbols::find_orphan_root(t).is_some());
			let names = (!named && names.is_file()).then_some(names);
			if let Some(n) = &names {
				eprintln!("names:     {}", n.display());
			}
			symbols::generate(&reference, names.as_deref(), &target, &out)?;
			println!("{}", out.display());
		}
		Cmd::Xref { build, strings, slack } => {
			let bin = phoenix_exe(build)?;
			let m = macho_file::MachO::open(&bin)?;
			for s in strings.iter() {
				let hits = m.find_string(s.as_bytes());
				println!("{s:?}: {} occurrence(s)", hits.len());
				for h in hits {
					let refs = m.code_refs(h, *slack);
					println!("  string @ {h:#x}: {} code ref(s)", refs.len());
					let mut funcs: Vec<u64> = refs.iter().map(|r| r.1).collect();
					funcs.sort_unstable();
					funcs.dedup();
					for f in funcs {
						let at: Vec<String> = refs.iter().filter(|r| r.1 == f).map(|r| format!("{:#x}", r.0)).collect();
						println!("    fn {f:#x}  (refs at {})", at.join(", "));
					}
				}
			}
		}
		Cmd::Plugins => {
			let ws = repo().join("plugins");
			let mut c = Command::new(std::env::var("CARGO").unwrap_or("cargo".into()));
			sh(c.current_dir(&ws).args(["build", "--release"]))?;
			let out = profile::plugins_dir();
			std::fs::create_dir_all(&out)?;
			for e in std::fs::read_dir(ws.join("target/wasm32-unknown-unknown/release"))?.flatten() {
				let p = e.path();
				if p.extension().is_some_and(|x| x == "wasm") {
					let dst = out.join(p.file_name().unwrap());
					std::fs::copy(&p, &dst)?;
					println!("installed {}", dst.display());
				}
			}
		}
		Cmd::Patch(t) => {
			let (app, _) = patch(t, cli.debug)?;
			println!("{}", app.display());
		}
		Cmd::Run(t) => {
			let (app, cfg) = patch(t, cli.debug)?;
			let info = patcher::macos::read_plist(&app.join("Contents/Info.plist"))?;
			let exe = info.get("CFBundleExecutable").and_then(|v| v.as_string()).context("no exe")?;
			let mut c = Command::new(app.join("Contents/MacOS").join(exe));
			c.envs(profile::phoenix_env(&cfg));
			if std::env::var_os("BD_LOG").is_none() {
				c.env("BD_LOG", "info");
			}
			let st = c.status()?;
			println!("phoenix exited: {st}");
		}
	}
	Ok(())
}

// ------------------------------------------------------------------ bd build

/// Run `cargo build --message-format=json` in the current directory and print
/// diagnostics, mapping spans in generated `.svelte` code (`…/out/bd_ui.rs`)
/// back to the `.svelte` source through its `__at!` markers.
fn svelte_build(args: &[String]) -> Result<bool> {
	use std::io::BufRead;
	let mut child = Command::new(std::env::var("CARGO").unwrap_or("cargo".into()))
		.arg("build")
		.arg("--message-format=json-diagnostic-rendered-ansi")
		.args(args)
		.stdout(std::process::Stdio::piped())
		.spawn()
		.context("spawn cargo")?;
	let stdout = child.stdout.take().unwrap();
	let mut cache: std::collections::HashMap<String, String> = Default::default();
	let mut errors = 0usize;
	for line in std::io::BufReader::new(stdout).lines() {
		let line = line?;
		let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
			println!("{line}");
			continue;
		};
		if v["reason"] != "compiler-message" {
			continue;
		}
		let msg = &v["message"];
		if msg["level"] == "error" {
			errors += 1;
		}
		match map_diagnostic(msg, &mut cache) {
			Some(text) => eprint!("{text}"),
			None => eprint!("{}", msg["rendered"].as_str().unwrap_or("")),
		}
	}
	let status = child.wait()?;
	if !status.success() && errors > 0 {
		eprintln!("bd build: {errors} error(s)");
	}
	Ok(status.success())
}

/// A diagnostic whose primary span is in generated `.svelte` code, rendered
/// at the `.svelte` position; `None` for anything else.
fn map_diagnostic(msg: &serde_json::Value, cache: &mut std::collections::HashMap<String, String>) -> Option<String> {
	let spans = msg["spans"].as_array()?;
	let primary = spans.iter().find(|s| s["is_primary"] == true)?;
	let file = primary["file_name"].as_str()?;
	if !file.ends_with("bd_ui.rs") {
		return None;
	}
	let text = match cache.get(file) {
		Some(t) => t,
		None => {
			let t = std::fs::read_to_string(file).ok()?;
			cache.entry(file.to_string()).or_insert(t)
		}
	};
	let loc = bd_ui_build::sourcemap::locate(text, primary["byte_start"].as_u64()? as usize)?;
	let level = msg["level"].as_str().unwrap_or("error");
	let code = msg["code"]["code"].as_str().map(|c| format!("[{c}]")).unwrap_or_default();
	let mut out = format!(
		"{level}{code}: {}\n  --> {}:{}:{}\n",
		msg["message"].as_str().unwrap_or(""),
		loc.file,
		loc.line,
		loc.col
	);
	if let Some(src) = bd_ui_build::sourcemap::source_line(&loc.file, loc.line) {
		let gutter = " ".repeat(loc.line.to_string().len());
		let label = primary["label"].as_str().unwrap_or("");
		let caret_pad: String = src
			.chars()
			.take(loc.col.saturating_sub(1))
			.map(|c| if c == '\t' { '\t' } else { ' ' })
			.collect();
		out.push_str(&format!("{gutter} |\n{} | {src}\n{gutter} | {caret_pad}^ {label}\n", loc.line));
	}
	for c in msg["children"].as_array().into_iter().flatten() {
		let m = c["message"].as_str().unwrap_or("");
		if !m.is_empty() {
			out.push_str(&format!("  = {}: {m}\n", c["level"].as_str().unwrap_or("note")));
		}
	}
	out.push_str(&format!("  (generated: {file}:{})\n\n", primary["line_start"]));
	Some(out)
}

// ------------------------------------------------------------------ bd fmt

/// rustfmt one Rust source text with the repo's config.
fn rustfmt_text(code: &str) -> Option<String> {
	use std::io::Write;
	let mut child = Command::new("rustfmt")
		.args(["--edition", "2024", "--emit", "stdout", "--config-path"])
		.arg(repo().join("rustfmt.toml"))
		.stdin(std::process::Stdio::piped())
		.stdout(std::process::Stdio::piped())
		.stderr(std::process::Stdio::null())
		.spawn()
		.ok()?;
	child.stdin.take()?.write_all(code.as_bytes()).ok()?;
	let out = child.wait_with_output().ok()?;
	out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Other code `bd fmt` re-indents with tabs (Rust goes through cargo fmt;
/// Markdown/TOML/JSON keep spaces, see `.editorconfig`).
const OTHER_CODE: &[&str] = &[".py", ".css", ".js", ".ts", ".sh"];

fn svelte_files(dir: &Path, out: &mut Vec<PathBuf>) {
	let Ok(rd) = std::fs::read_dir(dir) else { return };
	for e in rd.flatten() {
		let p = e.path();
		let name = e.file_name();
		let name = name.to_string_lossy();
		if p.is_dir() {
			if name != "target" && !name.starts_with('.') && name != "phoenix-builds" && name != "dist" {
				svelte_files(&p, out);
			}
		} else if name.ends_with(".svelte") || OTHER_CODE.iter().any(|e| name.ends_with(e)) {
			out.push(p);
		}
	}
}

/// Format one file; true if it was (or, with `check`, would be) changed.
fn format_file(p: &Path, check: bool) -> Result<bool> {
	let text = std::fs::read_to_string(p).with_context(|| format!("read {}", p.display()))?;
	let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
	let new = match ext {
		"rs" => rustfmt_text(&text).with_context(|| format!("rustfmt failed on {}", p.display()))?,
		"svelte" => bd_ui_build::format::format_svelte(&text, &rustfmt_text),
		_ => bd_ui_build::format::retab(&text, bd_ui_build::format::indent_unit(&text)),
	};
	if new == text {
		return Ok(false);
	}
	if check {
		println!("would reformat {}", p.display());
	} else {
		std::fs::write(p, new)?;
		println!("formatted {}", p.display());
	}
	Ok(true)
}

/// Returns false if `check` found unformatted files.
fn format_repo(check: bool, paths: &[PathBuf]) -> Result<bool> {
	let mut changed = false;
	if paths.is_empty() {
		for ws in [repo(), repo().join("plugins")] {
			let mut c = Command::new(std::env::var("CARGO").unwrap_or("cargo".into()));
			c.current_dir(&ws).args(["fmt", "--all"]);
			if check {
				c.args(["--", "--check"]);
			}
			changed |= !c.status().context("cargo fmt")?.success();
		}
		let mut files = vec![];
		svelte_files(&repo().join("crates"), &mut files);
		svelte_files(&repo().join("assets"), &mut files);
		svelte_files(&repo().join("plugins"), &mut files);
		for f in files {
			changed |= format_file(&f, check)?;
		}
	} else {
		for p in paths {
			changed |= format_file(p, check)?;
		}
	}
	Ok(!(check && changed))
}

/// `bd check`: cargo's JSON messages on stdout, unchanged except that spans
/// in generated `.svelte` code point at the `.svelte` source.
fn svelte_check_json(args: &[String]) -> Result<bool> {
	use std::io::{BufRead, Write};
	let mut child = Command::new(std::env::var("CARGO").unwrap_or("cargo".into()))
		.arg("check")
		.arg("--message-format=json")
		.args(args)
		.stdout(std::process::Stdio::piped())
		.spawn()
		.context("spawn cargo")?;
	let stdout = child.stdout.take().unwrap();
	let mut cache: std::collections::HashMap<String, String> = Default::default();
	let out = std::io::stdout();
	let mut out = out.lock();
	for line in std::io::BufReader::new(stdout).lines() {
		let line = line?;
		let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&line) else {
			writeln!(out, "{line}")?;
			continue;
		};
		if v["reason"] == "compiler-message" {
			let human = map_diagnostic(&v["message"], &mut cache);
			if remap_message(&mut v["message"], &mut cache) {
				if let Some(h) = human {
					v["message"]["rendered"] = serde_json::Value::String(h);
				}
			}
		}
		writeln!(out, "{v}")?;
	}
	Ok(child.wait()?.success())
}

/// Rewrite every span (and child span) in generated `.svelte` code to its
/// `.svelte` position. Returns true if any span changed.
fn remap_message(msg: &mut serde_json::Value, cache: &mut std::collections::HashMap<String, String>) -> bool {
	let mut changed = false;
	if let Some(spans) = msg["spans"].as_array_mut() {
		for sp in spans.iter_mut() {
			changed |= remap_span(sp, cache);
		}
	}
	if let Some(children) = msg["children"].as_array_mut() {
		for c in children.iter_mut() {
			changed |= remap_message(c, cache);
		}
	}
	changed
}

fn remap_span(sp: &mut serde_json::Value, cache: &mut std::collections::HashMap<String, String>) -> bool {
	let Some(file) = sp["file_name"].as_str().map(str::to_owned) else {
		return false;
	};
	if !file.ends_with("bd_ui.rs") {
		return false;
	}
	let text = match cache.get(&file) {
		Some(t) => t,
		None => match std::fs::read_to_string(&file) {
			Ok(t) => cache.entry(file.clone()).or_insert(t),
			Err(_) => return false,
		},
	};
	let (Some(bs), Some(be)) = (sp["byte_start"].as_u64(), sp["byte_end"].as_u64()) else {
		return false;
	};
	let Some(start) = bd_ui_build::sourcemap::locate(text, bs as usize) else {
		return false;
	};
	let end = bd_ui_build::sourcemap::locate(text, be as usize).filter(|e| e.file == start.file && e.line == start.line && e.col > start.col);
	let end_col = end.map(|e| e.col).unwrap_or(start.col + 1);
	let src = bd_ui_build::sourcemap::source_line(&start.file, start.line).unwrap_or_default();
	sp["file_name"] = start.file.clone().into();
	sp["line_start"] = start.line.into();
	sp["line_end"] = start.line.into();
	sp["column_start"] = start.col.into();
	sp["column_end"] = end_col.into();
	sp["byte_start"] = 0.into();
	sp["byte_end"] = 0.into();
	sp["text"] = serde_json::json!([{ "text": src, "highlight_start": start.col, "highlight_end": end_col }]);
	// the `__at!` macro isn't something to show
	sp["expansion"] = serde_json::Value::Null;
	true
}

// ------------------------------------------------------------------ bd ide-gen

fn ide_gen(file: &Path, stdin: bool, write: bool) -> Result<()> {
	use std::io::Read;
	let file = file.canonicalize().with_context(|| format!("{}", file.display()))?;
	let text = if stdin {
		let mut t = String::new();
		std::io::stdin().read_to_string(&mut t)?;
		t
	} else {
		std::fs::read_to_string(&file)?
	};
	let crate_dir = file
		.ancestors()
		.skip(1)
		.find(|d| d.join("Cargo.toml").is_file())
		.context("no Cargo.toml above the file")?;
	let (rs, map) = bd_ui_build::shadow_paths(crate_dir, &file);
	let name = file.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_owned();
	// what bd_css drops from `<style>` (the editor shows these as warnings)
	let css: Vec<String> = bd_ui_build::css_errors(&text, &name)
		.into_iter()
		.map(|(line, col, m)| format!("{line}:{col}: {m}"))
		.collect();
	match bd_ui_build::ide::shadow_for(&text, &name, &file.display().to_string()) {
		Ok(sh) => {
			if write {
				bd_ui_build::write_shadow(&rs, Some(&map), &file, &sh);
			}
			println!(
				"{}",
				serde_json::json!({ "shadow": rs, "map": sh.map, "code": sh.code, "props": sh.props, "rest": sh.rest, "css": css })
			);
		}
		// a syntax error mid-edit: keep the last good shadow, say why
		Err(e) => println!("{}", serde_json::json!({ "shadow": rs, "error": e.to_string(), "css": css })),
	}
	Ok(())
}
